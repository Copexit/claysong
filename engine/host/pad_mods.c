/* The mods' controller (host/game_host.h's hos_pad_* and hos_pointer_*, host/pad_mods.h's hook; game/DESIGN.md, "The
   controller"): what the player holds each time the game reads the controller (host/nn_hid.c npad_states), and what the
   game is to read instead or as well: a replacement (the mods' filters, input.pad.intercept), buttons kept from it (an
   action's `consume`) and buttons held for it until a time (input.press). The game side's input service sets these at
   the acquire phase; npad_states applies them at every read, on whichever thread reads (the game reads the controller
   from its job workers too).

   Each side copies whole records under a sequence count (one writer at a time; readers retry a torn copy), so no lock
   is taken on the game's read. The records' bytes are atomics, 8-byte words loaded and stored relaxed, so a copy made
   while a writer writes is a torn copy, never a data race. `active` is recomputed by whoever changes what it is made of,
   on any thread, and looked at again after it is stored: a store of a value already stale (a worker's 0 after the main
   thread's press stored 1) is followed by its own fix. With nothing watched, set or pressed (no mod uses input) the
   game's read costs one load: hos_pad_hook returns at once.

   The pointer: a mod's capture (input.pointer.capture) takes the captured mouse's movement (host/display.c,
   host/posix/display_sdl.c hos_mouse_take) from the mouse look while it holds it. */
#include "game_host.h"
#include "pad_mods.h"

#include <string.h>

#define PAD_BUTTONS 16
/* What hos_pad_set set holds without being set again: the acquire phase sets it every frame while a mod wants it, so
   if the phase stops, the player's own controller is back */
#define SET_LIVE_NS 250000000LL

int hos_mouse_take(int32_t *dx, int32_t *dy);   /* display.c, posix/display_sdl.c */
extern double hos_mouse_sens;                   /* nn_hid.c: the menu's Mouse sensitivity */

typedef struct {
    int32_t replace;
    HosPad pad;
    uint32_t consume;
    int64_t at_ns;
} Set;
enum { LAST_WORDS = sizeof(HosPad) / 8, SET_WORDS = sizeof(Set) / 8, MOST_WORDS = 8 };
_Static_assert(sizeof(HosPad) % 8 == 0 && sizeof(Set) % 8 == 0, "the records are copied in 8-byte words");
_Static_assert(LAST_WORDS <= MOST_WORDS && SET_WORDS <= MOST_WORDS, "a record's copy fits its buffer");

static int active;                 /* anything watched, set or pressed: the hook does its work */
static int watching, set_any, pointer_held;
static unsigned last_seq;          /* (odd while written) */
static uint64_t last_w[LAST_WORDS];   /* a HosPad */
static int have_last;
static unsigned set_seq;
static uint64_t set_w[SET_WORDS];  /* a Set */
static int64_t press_until[PAD_BUTTONS];

static void words_out(const uint64_t *w, void *to, int n) {
    uint64_t v[MOST_WORDS];
    for (int i = 0; i < n; i++) v[i] = __atomic_load_n(&w[i], __ATOMIC_RELAXED);
    memcpy(to, v, (size_t)n * 8);
}
static void words_in(uint64_t *w, const void *from, int n) {
    uint64_t v[MOST_WORDS];
    memcpy(v, from, (size_t)n * 8);
    for (int i = 0; i < n; i++) __atomic_store_n(&w[i], v[i], __ATOMIC_RELAXED);
}

/* (any thread: atomics only, in one order across threads) what active is made of, now */
static unsigned item_use; /* custom item selected (1), or waiting for trigger release (2) */
static int active_now(void) {
    int on = __atomic_load_n(&item_use, __ATOMIC_SEQ_CST) || __atomic_load_n(&watching, __ATOMIC_SEQ_CST) || __atomic_load_n(&set_any, __ATOMIC_SEQ_CST);
    for (int i = 0; i < PAD_BUTTONS && !on; i++) on = __atomic_load_n(&press_until[i], __ATOMIC_SEQ_CST) != 0;
    return on;
}
/* (any thread) active stored, and stored again while what it is made of changed meanwhile: the last store of all is then
   one made after the last change, whichever thread made it */
static void update_active(void) {
    for (int on = active_now();;) {
        __atomic_store_n(&active, on, __ATOMIC_SEQ_CST);
        const int again = active_now();
        if (again == on) return;
        on = again;
    }
}

void hos_pad_item_use(int selected) {
    __atomic_store_n(&item_use, selected ? 1u : 2u, __ATOMIC_RELEASE);
    update_active();
}

void hos_pad_watch(int on) {
    __atomic_store_n(&watching, on != 0, __ATOMIC_SEQ_CST);
    if (!on) __atomic_store_n(&have_last, 0, __ATOMIC_RELAXED);
    update_active();
}

int hos_pad_last(HosPad *out) {
    for (int tries = 0; tries < 64; tries++) {
        const unsigned a = __atomic_load_n(&last_seq, __ATOMIC_ACQUIRE);
        if (a & 1u) continue;
        HosPad copy;
        words_out(last_w, &copy, LAST_WORDS);
        const int have = __atomic_load_n(&have_last, __ATOMIC_RELAXED);
        __atomic_thread_fence(__ATOMIC_ACQUIRE);
        if (__atomic_load_n(&last_seq, __ATOMIC_RELAXED) != a) continue;
        if (!have) return 0;
        *out = copy;
        return 1;
    }
    return -1;
}

void hos_pad_set(int replace, const HosPad *pad, uint32_t consume) {
    Set s;   /* (the main thread is its one writer: the words it had, then the changes) */
    words_out(set_w, &s, SET_WORDS);
    s.replace = replace != 0;
    if (replace && pad) s.pad = *pad;
    s.consume = consume & 0xffffu;
    s.at_ns = hos_now_ns();
    __atomic_add_fetch(&set_seq, 1u, __ATOMIC_ACQ_REL);
    __atomic_thread_fence(__ATOMIC_RELEASE);   /* (the odd count before any of the words written after it) */
    words_in(set_w, &s, SET_WORDS);
    __atomic_add_fetch(&set_seq, 1u, __ATOMIC_RELEASE);
    __atomic_store_n(&set_any, (replace || s.consume) ? 1 : 0, __ATOMIC_SEQ_CST);
    update_active();
}

void hos_pad_press(int button, int64_t until_ns) {
    if (button < 0 || button >= PAD_BUTTONS) return;
    int64_t was = __atomic_load_n(&press_until[button], __ATOMIC_RELAXED);
    while (was < until_ns &&
           !__atomic_compare_exchange_n(&press_until[button], &was, until_ns, 0, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED)) {
    }
    update_active();
}

void hos_pad_press_set(int button, int64_t until_ns) {
    if (button < 0 || button >= PAD_BUTTONS) return;
    __atomic_store_n(&press_until[button], until_ns > 0 ? until_ns : 0, __ATOMIC_SEQ_CST);
    update_active();
}

void hos_pointer_hold(int on) { __atomic_store_n(&pointer_held, on != 0, __ATOMIC_RELAXED); }
int hos_pointer_held(void) { return __atomic_load_n(&pointer_held, __ATOMIC_RELAXED); }

int hos_pointer_motion(double *dx, double *dy) {
    int32_t x = 0, y = 0;
    const int captured = hos_mouse_take(&x, &y);
    const double sens = hos_mouse_sens > 0 ? hos_mouse_sens : 1.0;
    *dx = x * sens, *dy = y * sens;
    return captured != 0;
}

void hos_pad_hook(int connected, uint64_t *buttons, int32_t stick[4]) {
    if (!__atomic_load_n(&active, __ATOMIC_ACQUIRE) && !__atomic_load_n(&item_use, __ATOMIC_ACQUIRE)) return;
    const uint64_t raw_buttons = *buttons;
    if (__atomic_load_n(&watching, __ATOMIC_RELAXED)) {
        /* (several threads may read at once: the one that gets the odd count writes, the others skip this record) */
        unsigned s = __atomic_load_n(&last_seq, __ATOMIC_RELAXED);
        if (!(s & 1u) && __atomic_compare_exchange_n(&last_seq, &s, s + 1u, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) {
            __atomic_thread_fence(__ATOMIC_RELEASE);   /* (the odd count before any of the words written after it) */
            HosPad rec;
            memset(&rec, 0, sizeof rec);
            rec.connected = connected != 0;
            rec.buttons = (uint32_t)(*buttons & 0xffffu);
            memcpy(rec.stick, stick, sizeof rec.stick);
            words_in(last_w, &rec, LAST_WORDS);
            __atomic_store_n(&have_last, 1, __ATOMIC_RELAXED);
            __atomic_store_n(&last_seq, s + 2u, __ATOMIC_RELEASE);
        }
    }
    if (!connected) return;
    const int64_t now = hos_now_ns();
    if (__atomic_load_n(&set_any, __ATOMIC_RELAXED))
        for (int tries = 0; tries < 64; tries++) {
            const unsigned a = __atomic_load_n(&set_seq, __ATOMIC_ACQUIRE);
            if (a & 1u) continue;
            Set cur;
            words_out(set_w, &cur, SET_WORDS);
            __atomic_thread_fence(__ATOMIC_ACQUIRE);
            if (__atomic_load_n(&set_seq, __ATOMIC_RELAXED) != a) continue;
            if (now - cur.at_ns > SET_LIVE_NS) break;   /* (lapsed: the acquire phase no longer runs) */
            if (cur.replace) {
                *buttons = (*buttons & ~(uint64_t)0xffffu) | (cur.pad.buttons & 0xffffu);
                memcpy(stick, cur.pad.stick, sizeof cur.pad.stick);
            }
            *buttons &= ~(uint64_t)cur.consume;
            break;
        }
    for (int i = 0; i < PAD_BUTTONS; i++) {
        int64_t until = __atomic_load_n(&press_until[i], __ATOMIC_RELAXED);
        if (!until) continue;
        if (now < until) *buttons |= 1ull << i;
        else if (__atomic_compare_exchange_n(&press_until[i], &until, 0, 0, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED))
            update_active();   /* (the last press gone: the hook is one load again) */
    }
    unsigned use = __atomic_load_n(&item_use, __ATOMIC_ACQUIRE);
    if (use) {
        const uint64_t triggers = (1ull << 8) | (1ull << 9);
        int released = !((raw_buttons | *buttons) & triggers);
        *buttons &= ~triggers;
        if (use == 2 && released && __atomic_compare_exchange_n(&item_use, &use, 0u, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED))
            update_active();
    }
}
