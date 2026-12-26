/* nn::hid: one Pro Controller (FullKey style) on Npad No.1, from every XInput gamepad and the keyboard and mouse at
   once. Buttons map by position (the Xbox bottom face button is the Switch's bottom one, B).

   (claysong) What presses each button, on a gamepad and on the keyboard, is the player's: the Insert menu's Controls
   page (the controls area mod, game/mods/controls) changes it, kept in the settings file, settings.toml, read
   through the game (binds_load). The defaults:
   Keyboard (totk-pc-recomp's layout): WASD left stick, arrows or IJKL right stick (camera), Space X (jump), E A
   (action), Shift B (run/cancel), Q L (abilities), R R, Z ZL, X or F ZR (bow), Ctrl left-stick click (crouch), C
   right-stick click (first person), Tab Plus (not Enter: controller software sends Enter for a pad's A, #1992), M Minus
   (map), 1 2 3 4 d-pad left, up, right, down, Caps Lock
   walk (game_walk_read: the movement keys tilt the stick less). Only while the game's window is in front (the key state is
   global).
   Mouse (after a click in the window, display.c; Esc releases): its motion is the right stick (mouse panning,
   mouse_stick), or with the Insert menu's "Mouse camera" set to Native turns
   the camera itself (mouse_native.c); left button Y (attack), right button ZL (shield, lock on). - and = change its sensitivity (x0.8 /
   x1.25, shown in the title bar, kept by the Insert menu's Mouse sensitivity row); HOS_MOUSE_SENS=<x> sets it,
   the menu's Invert mouse vertical flips up/down, its Invert mouse horizontal left/right.

   Controllers count only while the game's window is in front, like the keyboard, unless the Insert menu's "Controller in
   background" is on (or HOS_INPUT_BACKGROUND=1; =0 keeps them to the window in front whatever the menu says): then a
   game streamed from a screen of its own, or left running behind another window, still follows the pad. The keyboard
   and mouse stay with the window in front either way.

   HOS_INPUT_SCRIPT (test runs): timed presses added to the input, "<seconds>:<button>[+<button>...][/<ms held>],..."
   with buttons A B X Y L R ZL ZR PLUS MINUS LS RS LEFT UP RIGHT DOWN and the stick directions LUP LDOWN LLEFT
   LRIGHT RUP RDOWN RLEFT RRIGHT; held 200 ms unless given. Example: "50:A,52:A,80:LUP/4000".

   Npad states share one layout (NpadCommonState): { s64 sampling; u64 buttons; s32 lx, ly; s32 rx, ry; u32 attributes;
   pad } = 0x28 bytes. */
#include "hos.h"
#include "hos_paths.h"
#include "options_path.h"
#include "control.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <xinput.h>
#include "../gpu/vk/vk_api.h"   /* (the controls' names: HOS_SW_*, HOS_PAD_*) */
#include "hos_motion.h"
#include "hold_toggle.h"
#include "input_movie.h"   /* (MoviePad, MovieMotion: input recordings) */
_Static_assert(sizeof(HosMotionState) == sizeof(((MovieMotion *)0)->v), "a motion reading is 18 floats in a recording");
#include "hos_atomic_file.h"   /* (the sensitivity is written whole or not at all) */
#ifndef CLAYSONG_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/claysong_env.h"
#endif
#include "../game/game.h"   /* (the game's hooks this file calls) */
#include "pad_mods.h"   /* (the mods' controller: hos_pad_hook, hos_pointer_held) */
#include "game_settings.h"   /* the game's settings snapshot */
/* Controller in background (system/controls), off while Pause in background (system/gameplay) is on: a held game is not
   played from behind (host/background_pause.c) */
#define PADS_IN_BACKGROUND_SETTING \
    (HOS_SETTING(controller_in_background, 0) && !HOS_SETTING(pause_in_background, 0))

enum { B_A = 0, B_B, B_X, B_Y, B_LS, B_RS, B_L, B_R, B_ZL, B_ZR, B_PLUS, B_MINUS, B_LEFT, B_UP, B_RIGHT, B_DOWN };
/* (a script's or the control bridge's SPRINT, host/control.c: Sprint's key held, for test runs; npad_states takes it out
   before the game sees the buttons, past any HidNpadButton bit) */
enum { B_SPRINT = 48 };
#define STATE_SIZE 0x28
#define NPAD_NO1 0
#define STYLE_FULLKEY 1u
#define ATTR_CONNECTED 1u

typedef DWORD(WINAPI *XInputGetStateFn)(DWORD, XINPUT_STATE *);
static XInputGetStateFn xinput_get;
static int64_t sampling;

static volatile LONG pad_count_now;   /* (the controllers connected at the last read: pads_read) */
/* (upstream) Whether the keyboard's bindings count: the Controls' Keyboard setting (keyboard), 1 On (the
   default), 0 Auto (they count only while no controller is connected), 2 Off. Steam Input's Desktop layout sends a pad's
   stick and buttons to the window in front as key presses (the left stick the arrow keys, A Enter, View Tab, Menu Esc),
   and those reached the game's camera and Plus when they were read as the keyboard's: walking moved the camera, and View
   and Menu both opened the pause menu, on a Steam Deck in Desktop Mode with the game started outside Steam. A mouse
   button is the mouse's, not the keyboard's: only the keyboard's keys go through the row. The menu shares this policy,
   except its explicit shortcuts. */
static volatile LONG keyboard_dropped_noted;   /* (Auto's note said once a run) */

static int keyboard_counts(int vk) {
    if (vk >= 0x01 && vk <= 0x06 && vk != 0x03) return 1;   /* (VK_LBUTTON to VK_XBUTTON2 but VK_CANCEL: the mouse's buttons) */
    const int mode = HOS_SETTING(keyboard, 1);   /* (On before the game's snapshot: the row's default) */
    const int no_pad = __atomic_load_n(&pad_count_now, __ATOMIC_ACQUIRE) == 0;   /* (pads_read stores it atomically) */
    /* (no controller and the menu open: the keyboard drives the menu whatever the row says, or Off would leave a player
       without a mouse unable to set it back to On. Gameplay's key() refuses the keyboard while the menu is open, so this
       is the menu's input alone.) */
    if (no_pad && hos_input_held()) return 1;
    return mode == 1 ? 1 : mode == 2 ? 0 : no_pad;
}
/* (the row is dropping the keyboard's keys: say so once a run, where a press arrives, so a bug report shows why the
   keyboard stopped working. Off is the player's own choice and says nothing) */
void hos_keyboard_note_dropped(void) {
    if (HOS_SETTING(keyboard, 1) != 0) return;
    if (InterlockedExchange(&keyboard_dropped_noted, 1) != 0) return;
    hos_log("hid: Controls > Keyboard is Auto and a controller is connected: the keyboard's keys are ignored, Steam's "
            "Desktop layout's too. Set Controls > Keyboard to On to use a keyboard beside a controller");
}
/* The menu shares gameplay's keyboard policy, even while the connected controller is idle. */
int hos_keyboard_counts(int vk) { return keyboard_counts(vk); }
/* (the Insert menu takes the keyboard while it is open) */
static int key(int vk) { return !hos_input_held() && keyboard_counts(vk) && (GetAsyncKeyState(vk) & 0x8000) != 0; }

int hos_mouse_take(int32_t *dx, int32_t *dy);   /* display.c */

/* The captured mouse's sensitivity (mouse_stick below): - and = change it, kept in <user>/mouse_sens.txt */
double hos_mouse_sens = 0;   /* (display.c shows it in the title) */
extern const char *hos_user_dir;

static void mouse_sens_save(void) {
    char path[512];
    snprintf(path, sizeof path, "%s/mouse_sens.txt", hos_user_dir ? hos_user_dir : "user");
    char text[32];
    const int n = snprintf(text, sizeof text, "%.3f\n", hos_mouse_sens);
    if (n > 0) hos_atomic_write(path, text, (size_t)n);
}

/* The game keeps the sensitivity (system/controls' mouse_sensitivity, in percent), read with each read; - and = set it
   there, as the menu's row does (game_setting_set, made at the game's next frame). HOS_MOUSE_SENS still wins, and then
   - and = keep it in <user>/mouse_sens.txt as before. A value in mouse_sens.txt from before is moved into the game's
   setting once, while it is still its default; the file is renamed mouse_sens.txt.moved then, so the setting is not
   replaced by it again at a later start */
static void mouse_sens_set(double sens) {
    /* (on the setting's steps, 10 to 500 in tens: game/mods/controls/mod.toml; the game refuses a value off them) */
    const long percent = lround(sens * 10) * 10;
    game_setting_set("mouse_sensitivity", percent < 10 ? 10 : percent > 500 ? 500 : (int)percent);
}
static int sens_from_file;   /* (mouse_setup: <user>/mouse_sens.txt was there) */
static void mouse_sens_keys(void) {
    static int prev_minus, prev_plus, from_env = -1;
    if (from_env < 0) {
        from_env = getenv("HOS_MOUSE_SENS") && atof(getenv("HOS_MOUSE_SENS")) > 0;
        if (!from_env && sens_from_file && HOS_SETTING(mouse_sensitivity, -1) >= 0) {   /* (the game is there to take it) */
            if (hos_mouse_sens > 0 && fabs(hos_mouse_sens - 1.0) > 0.01 && HOS_SETTING(mouse_sensitivity, 100) == 100)
                mouse_sens_set(hos_mouse_sens);
            char from[512], to[520];
            snprintf(from, sizeof from, "%s/mouse_sens.txt", hos_user_dir ? hos_user_dir : "user");
            snprintf(to, sizeof to, "%s.moved", from);
            remove(to);
            if (rename(from, to)) hos_log("hid: %s could not be renamed after its move into the settings", from);
        }
    }
    if (!from_env) hos_mouse_sens = HOS_SETTING(mouse_sensitivity, 100) / 100.0;
    const int minus = key(VK_OEM_MINUS) || key(VK_SUBTRACT), plus = key(VK_OEM_PLUS) || key(VK_ADD);
    if ((minus && !prev_minus) || (plus && !prev_plus)) {
        const int down = minus && !prev_minus;
        hos_mouse_sens *= down ? 0.8 : 1.25;
        if (hos_mouse_sens < 0.1) hos_mouse_sens = 0.1;
        if (hos_mouse_sens > 5) hos_mouse_sens = 5;
        if (from_env) mouse_sens_save();
        else {
            /* (on the setting's steps a press moves at least one, unless at its end: 125% of 10 rounds back to 10) */
            const int was = HOS_SETTING(mouse_sensitivity, 100);
            long percent = lround(hos_mouse_sens * 10) * 10;
            if (down ? percent >= was : percent <= was) percent = was + (down ? -10 : 10);
            mouse_sens_set(percent / 100.0);
        }
    }
    prev_minus = minus;
    prev_plus = plus;
}

/* The mouse as the right stick, "mouse panning" as MacNativeGames does it (games/totk/runtime/mouse_look.h,
   github.com/ly05010419/MacNativeGames, MIT; the idea is yuzu's): every movement adds to a held deflection, and a
   tick every 10 ms shows it to the game and then lets it decay. The camera keeps turning while the mouse moves and
   settles smoothly when it stops, whatever the mouse's report rate, the game's frame rate or how often it reads the
   pad (the old speed-per-8-ms stick jumped between reads). The decay grows with the deflection (1 - length^2 *
   decay), at least min_decay a tick; the held length is cut to 1.5 (past the stick's edge, so a steady turn is easy
   to hold) and shown at most 1. A movement that leaves less than 20% is lifted to 20%, past the game's dead zone.
   MacNativeGames' decay (18%, at least 6%) suits a trackpad: with a mouse the camera drifted on for 0.4 s after it
   stopped. Here 30%, at least 20% (system/host-settings mouse_decay_pct / mouse_min_decay_pct, HOS_MOUSE_DECAY / HOS_MOUSE_MIN_DECAY, percent): it stops within ~0.1 s, and one
   raw count moves the stick by sensitivity * 0.03, so at 1 the deflection follows 100-700 counts/s (0.2 to ~0.9)
   and is full from ~1000. */
enum { MOUSE_TICK_NS = 10000000 };
static double look_x, look_y;   /* (the held deflection, stick units, y up) */

/* A share from a percent setting of system/host-settings as the run started (`set`: 0 Auto, `fallback`; n + 1 n %) */
static double mouse_percent(int set, double fallback) {
    return set >= 1 && set <= 101 ? (set - 1) / 100.0 : fallback;
}

static void mouse_look_move(double dx, double dy) {
    const double k = hos_mouse_sens * 0.03;
    look_x += dx * k;
    look_y += dy * k;
    const double length = sqrt(look_x * look_x + look_y * look_y), least = 0.2;
    if (length > 0 && length < least) look_x *= least / length, look_y *= least / length;
}

static void mouse_look_tick(void) {
    static double decay_rate = -1, min_decay;
    if (decay_rate < 0) {
        decay_rate = mouse_percent(HOS_SETTING_START(mouse_decay_pct, 0), 0.30);
        min_decay = mouse_percent(HOS_SETTING_START(mouse_min_decay_pct, 0), 0.20);
    }
    double length = sqrt(look_x * look_x + look_y * look_y);
    if (length > 1.5) look_x *= 1.5 / length, look_y *= 1.5 / length, length = 1.5;
    const double c = length < 1 ? length : 1, decay = 1 - c * c * decay_rate, most = 1 - min_decay;
    const double keep = decay < most ? (decay > 0 ? decay : 0) : most;
    look_x *= keep;
    look_y *= keep;
    if (fabs(look_x) < 1e-6 && fabs(look_y) < 1e-6) look_x = look_y = 0;
}

/* (game-core's menus.rs) A drag of the free mouse in the game's own menus (the map, the tapestry): panned as
   the camera's mouse is (mouse_look_move, mouse_look_tick: the same sensitivity, least deflection and decay), on the
   left stick (right = 0: the map's and the tapestry's pan) or the right (1: Key Items' stones turned). The pixels it
   moved (y up) come from the game's thread; the read takes them. The camera's 0.03 a count is for raw counts, several
   to a screen pixel at a mouse's usual DPI: a pixel here is HOS_MENU_DRAG_GAIN of them (6) */
/* (display.c hides the free mouse in the game's menus while the player uses a pad or the keys) the last
   time the player's pads (a button, a stick past a third) or bound keys were used */
static volatile LONG64 player_input_ns;
int64_t hos_player_input_ns(void) { return InterlockedCompareExchange64(&player_input_ns, 0, 0); }
static void player_used(void) { InterlockedExchange64(&player_input_ns, hos_now_ns()); }
static volatile LONG drag_dx, drag_dy, drag_right;
static double drag_x, drag_y;
void hos_hid_drag(int dx, int dy, int right) {
    if (right != (int)drag_right) InterlockedExchange(&drag_right, right);
    InterlockedExchangeAdd(&drag_dx, dx);
    InterlockedExchangeAdd(&drag_dy, dy);
}
static void host_drag_read(int32_t stick[4]) {
    static int64_t next_tick;
    const int64_t now = hos_now_ns();
    const int dx = (int)InterlockedExchange(&drag_dx, 0), dy = (int)InterlockedExchange(&drag_dy, 0);
    if (dx || dy) {
        static double gain = -1;
        if (gain < 0) {
            const char *e = getenv("HOS_MENU_DRAG_GAIN");
            gain = e && atof(e) > 0 ? atof(e) : 6.0;
        }
        const double k = (hos_mouse_sens > 0 ? hos_mouse_sens : 1.0) * 0.03 * gain;
        drag_x += dx * k;
        drag_y += dy * k;
        const double length = sqrt(drag_x * drag_x + drag_y * drag_y), least = 0.2;
        if (length > 0 && length < least) drag_x *= least / length, drag_y *= least / length;
    }
    if (drag_x == 0 && drag_y == 0) { next_tick = 0; return; }
    double ox = drag_x, oy = drag_y;
    const double shown = sqrt(ox * ox + oy * oy);
    if (shown > 1) ox /= shown, oy /= shown;
    const int32_t v[2] = {(int32_t)(ox * 32767), (int32_t)(oy * 32767)};
    const int at = drag_right ? 2 : 0;
    for (int i = 0; i < 2; i++)
        if ((v[i] < 0 ? -v[i] : v[i]) > (stick[at + i] < 0 ? -stick[at + i] : stick[at + i])) stick[at + i] = v[i];
    /* (the decay, a tick each 10 ms since the last read, as the camera's) */
    int64_t ticks = next_tick ? (now - next_tick) / MOUSE_TICK_NS + 1 : 1;
    if (ticks > 10) ticks = 10;
    next_tick = now + MOUSE_TICK_NS;
    static double decay_rate = -1, min_decay;
    if (decay_rate < 0) decay_rate = mouse_percent(HOS_SETTING_START(mouse_decay_pct, 0), 0.30),
                          min_decay = mouse_percent(HOS_SETTING_START(mouse_min_decay_pct, 0), 0.20);
    for (int64_t t = 0; t < ticks; t++) {
        double length = sqrt(drag_x * drag_x + drag_y * drag_y);
        if (length > 1.5) drag_x *= 1.5 / length, drag_y *= 1.5 / length, length = 1.5;
        const double c = length < 1 ? length : 1, decay = 1 - c * c * decay_rate, most = 1 - min_decay;
        const double keep = decay < most ? (decay > 0 ? decay : 0) : most;
        drag_x *= keep, drag_y *= keep;
    }
    if (fabs(drag_x) < 1e-6 && fabs(drag_y) < 1e-6) drag_x = drag_y = 0;
}

/* While the ability wheel is open (L held, Q on the keyboard), the mouse points instead of panning (MacNativeGames
   2d0f0f0, MIT): the wheel picks the ability the right stick points at, and with panning the stick settled back to
   the centre as soon as the mouse stopped, taking the pick with it. The stick starts at the centre, stays where the
   mouse puts it (cut to length 1) and is centred again when L is let go, so the camera does not turn by itself after
   the wheel closes. */
static int invert = -1;
static void mouse_setup(void) {   /* (once: the sensitivity kept in <user>/mouse_sens.txt, HOS_MOUSE_SENS, the inversion) */
    if (invert < 0) {
        invert = 0;
        hos_mouse_sens = 1.0;
        char path[512];
        snprintf(path, sizeof path, "%s/mouse_sens.txt", hos_user_dir ? hos_user_dir : "user");
        FILE *f = fopen(path, "r");
        if (f) {
            double v;
            if (fscanf(f, "%lf", &v) == 1 && v > 0) hos_mouse_sens = v;
            fclose(f);
            sens_from_file = 1;
        }
        const char *e = getenv("HOS_MOUSE_SENS");
        if (e && atof(e) > 0) hos_mouse_sens = atof(e);
    }
}

/* (mouse_native.c) The sensitivity the native mouse camera turns by: hos_mouse_sens once a read went the mouse's way
   (mouse_setup and mouse_sens_keys set it up there), and before that HOS_MOUSE_SENS or the menu's, 0.1 to 5 as its keys
   keep it: a test script's MX= and MY= under HOS_INPUT_EXCLUSIVE, which returns before the mouse, turned the camera by 0
   degrees. Nothing is set up here: mouse_sens_keys still moves an old mouse_sens.txt into the menu at the first read */
double hos_mouse_sensitivity(void) {
    double s = hos_mouse_sens;
    if (s > 0) return s;
    const char *e = getenv("HOS_MOUSE_SENS");
    s = e && atof(e) > 0 ? atof(e) : HOS_SETTING(mouse_sensitivity, 100) / 100.0;
    return s < 0.1 ? 0.1 : s > 5 ? 5 : s;
}

/* (game-core's menus.rs) The item carousel, shown while L or R is held in play (Q or R on the keyboard), ran a frame: for 100 ms
   on (its frames come each one) the mouse's motion steers nothing (read_input), since a pointing stick held over runs its
   choice to the row's end; the wheel turns it. Windows tells the host so; Linux has no carousel wheel yet, so there the
   mouse still steers as before (Claysong #2672) */
static volatile LONG64 item_choice_ns;
void hos_mouse_item_choice_shown(void) { InterlockedExchange64(&item_choice_ns, hos_now_ns()); }
int hos_mouse_item_choice(void) {
    const int64_t at = InterlockedCompareExchange64(&item_choice_ns, 0, 0);
    return at && hos_now_ns() - at < 100000000;
}

static int mouse_stick(int32_t *rx, int32_t *ry, int pointing) {
    static int64_t next_tick;
    static int32_t shown[2];
    static int captured, was_pointing;
    mouse_setup();
    mouse_sens_keys();
    invert = HOS_SETTING(invert_mouse_vertical, 0);   /* (Controls' Invert mouse vertical) */
    /* (Controls' Invert mouse horizontal: left and right, as the camera's own angles take it in mouse_native.c) */
    const int invert_x = HOS_SETTING(invert_mouse_horizontal, 0);
    const int64_t now = hos_now_ns();
    if (now >= next_tick) {
        int32_t dx, dy;
        /* (a mod's pointer capture has the mouse's motion: host/pad_mods.h hos_pointer_held) */
        if (hos_pointer_held()) dx = dy = 0, captured = 1;
        else captured = hos_mouse_take(&dx, &dy);
        if (pointing != was_pointing) look_x = look_y = 0, was_pointing = pointing;
        if (!captured) look_x = look_y = 0;
        else if (pointing) {
            const double k = hos_mouse_sens * 0.03;
            look_x += (invert_x ? -dx : dx) * k;
            look_y += (invert ? dy : -dy) * k;
            const double length = sqrt(look_x * look_x + look_y * look_y);
            if (length > 1) look_x /= length, look_y /= length;
        } else if (dx || dy) mouse_look_move(invert_x ? -dx : dx, invert ? dy : -dy);
        /* (the ticks since the last read: the first shows the deflection, the rest only decay it; at most 10, a
           read after a pause starts afresh) */
        const int64_t ticks = next_tick ? (now - next_tick) / MOUSE_TICK_NS + 1 : 1;
        double ox = look_x, oy = look_y;
        const double shown_length = sqrt(ox * ox + oy * oy);
        if (shown_length > 1) ox /= shown_length, oy /= shown_length;
        shown[0] = (int32_t)lround(ox * 32767);
        shown[1] = (int32_t)lround(oy * 32767);
        if (!pointing)
            for (int64_t i = 0; i < (ticks < 10 ? ticks : 10); i++) mouse_look_tick();
        next_tick = (next_tick && ticks <= 10 ? next_tick + ticks * MOUSE_TICK_NS : now + MOUSE_TICK_NS);
    }
    if (!captured) return 0;
    *rx = shown[0];
    *ry = shown[1];
    return 1;
}

/* A bound key is down: Enter held with Alt is no button (Alt+Enter is fullscreen, host/display.c and
   host/posix/display_sdl.c). tests/test_alt_enter.py */
static int kmap_down(int vk, int (*down)(int)) { return down(vk) && !(vk == VK_RETURN && down(VK_MENU)); }

static int game_in_front(void) {
    DWORD pid = 0;
    HWND w = GetForegroundWindow();
    if (w) GetWindowThreadProcessId(w, &pid);
    int front = pid == GetCurrentProcessId();
#ifndef __EMSCRIPTEN__
    static int last_normal_was_us = 1, was_front = 1;
    if (w && !front) {
        const LONG_PTR ex = GetWindowLongPtrA(w, GWL_EXSTYLE);
        const int overlay = (ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)) != 0;
        if (overlay && last_normal_was_us) front = 1;
        else last_normal_was_us = 0;
    } else if (front) {
        last_normal_was_us = 1;
    }
    if (front != was_front) {
        char cls[64] = "";
        if (w) GetClassNameA(w, cls, sizeof cls);
        hos_log("hid: game window %s (foreground window: process %lu, class \"%s\")", front ? "in front" : "not in front",
                (unsigned long)pid, cls);
        was_front = front;
    }
#endif
    return front;
}

/* HOS_INPUT_SCRIPT, and HOS_INPUT_LIVE=<file>: lines appended to that file while the game runs are presses in the
   script's syntax, their times counted from when the line is read ("0:LUP/2000,2:A"): a test can steer the game
   by looking at its screenshots. */
typedef struct { int64_t start_ms, end_ms; uint64_t buttons; int32_t stick[4]; int32_t mouse[2]; int host; } Press;   /* (host: hos_hid_tap's) */
#define MAX_PRESSES 1024
static Press presses[MAX_PRESSES];
static int npresses = -1;
static int64_t script_t0, script_end_ms;
static int script_frame_clock;
static int64_t script_frame0;
extern volatile LONG64 hos_present_count;   /* native game presents, not generated frames or HID polls */
/* HOS_INPUT_FRAME_CLOCK=1: the existing script seconds/millisecond holds advance at 60 native frames per second.
   Live-file polling and HID diagnostics keep their wall clocks. Default/0/empty retains wall-clock scripts. */
static int64_t script_elapsed_ms(int64_t now) {
    if (!script_frame_clock) return (now - script_t0) / 1000000;
    const int64_t frames = InterlockedCompareExchange64(&hos_present_count, 0, 0) - script_frame0;
    return frames * 1000 / 60;
}

static int parse_presses(const char *s, int64_t base_ms, int live);   /* (live: 0 the script, 1 HOS_INPUT_LIVE, 2 the host's) */

static void parse_script(void) {
    {   /* start SDL's controller thread now: pads are open by the time the game window comes to the front */
        int hos_sdl_pads(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input);
        uint64_t b = 0;
        int32_t st[4] = {0};
        hos_sdl_pads(&b, st, NULL);
    }
    npresses = 0;
    script_t0 = hos_now_ns();
    {
        script_frame_clock = env_on("HOS_INPUT_FRAME_CLOCK");
        if (script_frame_clock) {
            script_frame0 = InterlockedCompareExchange64(&hos_present_count, 0, 0);
            hos_log("hid: input frame clock origin=%lld native presents; rate=60", (long long)script_frame0);
        }
    }
    parse_presses(getenv("HOS_INPUT_SCRIPT"), 0, 0);
    if (npresses)
        hos_log("hid: input script of %d presses (last at %.0f s; the player's devices count too); origin_ns=%lld", npresses,
                script_end_ms / 1000.0, (long long)script_t0);
}

static void live_input(void) {
    static const char *path;
    static int64_t next_check, offset;
    static int looked;
    if (!looked) { looked = 1; path = getenv("HOS_INPUT_LIVE"); }
    if (!path) return;
    const int64_t now = hos_now_ns();
    if (now < next_check) return;
    next_check = now + 30000000;
    FILE *f = fopen(path, "rb");
    if (!f) return;
    if (fseek(f, (long)offset, SEEK_SET) == 0) {
        char line[4096];
        while (fgets(line, sizeof line, f)) {
            const size_t n = strlen(line);
            if (!n || line[n - 1] != '\n') break;   /* a line still being written: read it next time */
            offset += (int64_t)n;
            const int64_t at = script_elapsed_ms(now);
            if (line[0] == '!') {   /* commands: !dump = a frame dump of the next frame (as RX_DUMP_AT) */
                void rx_request_frame_dump(void);   /* the WebGPU renderer's, gone: host/rx_nowgpu.c, host/posix/linux_stubs.c say so */
                if (!strncmp(line, "!dump", 5)) rx_request_frame_dump();
                extern volatile int hos_nvn_sync_log_on;   /* nvn_native.c: "!synclog" */
                if (!strncmp(line, "!synclog", 8)) hos_nvn_sync_log_on = 1;
                void rx_set_screenshot_ms(int64_t ms);   /* (as !dump): "!shots <ms>" */
                if (!strncmp(line, "!shots ", 7)) rx_set_screenshot_ms(atoll(line + 7));
                void rx_request_rdoc_capture(int frames);   /* (as !dump): "!rdoc [frames]" */
                if (!strncmp(line, "!rdoc", 5)) rx_request_rdoc_capture(atoi(line + 5));
                void rx_flash_dark_arm(void);   /* (as !dump): armed RX_FLASH_DARK_DUMP (RX_FLASH_DARK_AFTER=-1) */
                if (!strncmp(line, "!flasharm", 9)) rx_flash_dark_arm();
                if (!strncmp(line, "!cheat ", 7)) game_live_cheat(atoi(line + 7));
                void hos_bind(int set, int button, int slot, int code);   /* "!bind <HOS_SW_*> <HOS_PAD_*>", as the Controls page */
                int bind_b = -1, bind_pad = -2;
                if (!strncmp(line, "!bind ", 6) && sscanf(line + 6, "%d %d", &bind_b, &bind_pad) == 2 &&
                    bind_b >= 0 && bind_b < HOS_SW_N)
                    hos_bind(HOS_BIND_PAD, bind_b, 0, bind_pad);
                extern volatile int hos_prompts_row;   /* host/prompts.c: "!prompts <0 Auto, HOS_PROMPT_* + 1>", as the row */
                if (!strncmp(line, "!prompts ", 9)) __atomic_store_n(&hos_prompts_row, atoi(line + 9), __ATOMIC_RELAXED);
                hos_log("hid: live command at %.1f s: %.*s", at / 1000.0, (int)(n > 1 ? n - 1 : 0), line);
                continue;
            }
            const int got = parse_presses(line, at, 1);
            hos_log("hid: live input at %.1f s: %d presses (%.*s)", at / 1000.0, got, (int)(n > 1 ? n - 1 : 0), line);
        }
    }
    fclose(f);
}

static int parse_presses(const char *s, int64_t base_ms, int live) {
    static const struct { const char *name; int b; int axis; int dir; } names[] = {
        {"A", B_A}, {"B", B_B}, {"X", B_X}, {"Y", B_Y}, {"LS", B_LS}, {"RS", B_RS}, {"L", B_L}, {"R", B_R},
        {"ZL", B_ZL}, {"ZR", B_ZR}, {"PLUS", B_PLUS}, {"MINUS", B_MINUS}, {"LEFT", B_LEFT}, {"UP", B_UP},
        {"RIGHT", B_RIGHT}, {"DOWN", B_DOWN}, {"LUP", -1, 1, 1}, {"LDOWN", -1, 1, -1}, {"LLEFT", -1, 0, -1},
        {"LRIGHT", -1, 0, 1}, {"RUP", -1, 3, 1}, {"RDOWN", -1, 3, -1}, {"RLEFT", -1, 2, -1}, {"RRIGHT", -1, 2, 1},
        {"SPRINT", B_SPRINT}};
    int got = 0;
    const int64_t now_ms = script_elapsed_ms(hos_now_ns());
    while (s && *s) {
        while (*s == ' ' || *s == '\t') s++;
        Press p;
        memset(&p, 0, sizeof p);
        char *end;
        double t = strtod(s, &end);
        if (end == s || *end != ':') break;
        s = end + 1;
        int64_t hold = 200;
        for (;;) {
            size_t n = strcspn(s, "+/,\r\n");
            /* (MX=<counts>, MY=<counts>: the mouse's motion each frame while it is held, for the native mouse camera's tests:
               hos_script_mouse_take) */
            if (n > 3 && s[0] == 'M' && (s[1] == 'X' || s[1] == 'Y') && s[2] == '=')
                p.mouse[s[1] == 'Y'] = (int32_t)strtol(s + 3, NULL, 10);
            for (unsigned i = 0; i < sizeof names / sizeof *names; i++)
                if (strlen(names[i].name) == n && !strncmp(s, names[i].name, n)) {
                    if (names[i].b >= 0) p.buttons |= 1ULL << names[i].b;
                    else p.stick[names[i].axis] = names[i].dir * 32767;
                }
            s += n;
            if (*s != '+') break;
            s++;
        }
        if (*s == '/') hold = strtol(s + 1, (char **)&s, 10);
        p.start_ms = base_ms + (int64_t)(t * 1000);
        p.end_ms = p.start_ms + hold;
        p.host = live == 2;
        int slot = npresses < MAX_PRESSES ? npresses : -1;
        if (slot < 0)   /* full: reuse a press that is over */
            for (int i = 0; i < MAX_PRESSES && slot < 0; i++)
                if (presses[i].end_ms < now_ms) slot = i;
        if (slot < 0) break;
        if (!live && p.end_ms > script_end_ms) script_end_ms = p.end_ms;
        presses[slot] = p;
        if (slot == npresses) npresses++;
        got++;
        if (*s == ',') s++;
    }
    return got;
}

/* the host's own presses and stick (game-core's menus.rs: the game's menus' mouse), below: taken with the script's */
static void host_taps(void);
static void host_stick_read(int32_t stick[4]);
static void host_drag_read(int32_t stick[4]);   /* (above) */

/* (the host's taps go to *taps, not *buttons: they are the game's menus' mouse clicks, not the player's presses, so
   hold-to-toggle does not latch them) */
/* (the script's mouse motion, MX= and MY=, as counts the native mouse camera takes with the window's: host/mouse_native.c) */
static int32_t script_mouse[2];   /* (the controller's thread adds, the camera's update takes) */
int hos_script_mouse_take(int32_t *dx, int32_t *dy) {
    *dx = __atomic_exchange_n(&script_mouse[0], 0, __ATOMIC_RELAXED);
    *dy = __atomic_exchange_n(&script_mouse[1], 0, __ATOMIC_RELAXED);
    return *dx || *dy;
}

static void scripted_input(uint64_t *buttons, uint64_t *taps, int32_t stick[4]) {
    if (npresses < 0) parse_script();
    live_input();
    host_taps();
    const int64_t ms = script_elapsed_ms(hos_now_ns());
    for (int i = 0; i < npresses; i++)
        if (ms >= presses[i].start_ms && ms < presses[i].end_ms) {
            *(presses[i].host ? taps : buttons) |= presses[i].buttons;
            for (int k = 0; k < 4; k++)
                if (presses[i].stick[k]) stick[k] = presses[i].stick[k];
            if (presses[i].mouse[0]) __atomic_fetch_add(&script_mouse[0], presses[i].mouse[0], __ATOMIC_RELAXED);
            if (presses[i].mouse[1]) __atomic_fetch_add(&script_mouse[1], presses[i].mouse[1], __ATOMIC_RELAXED);
        }
    host_stick_read(stick);
    host_drag_read(stick);
}

/* (game-core's menus.rs) presses from the host, in the script's syntax ("0:A/100"), from now: the game's pause
   menu's clicks. Any thread; the next read takes them */
static SRWLOCK tap_lock = SRWLOCK_INIT;
static char tap_text[256];
void hos_hid_tap(const char *press) {
    AcquireSRWLockExclusive(&tap_lock);
    const size_t n = strlen(tap_text);
    if (n + strlen(press) + 2 < sizeof tap_text) snprintf(tap_text + n, sizeof tap_text - n, "%s%s", n ? "," : "", press);
    ReleaseSRWLockExclusive(&tap_lock);
}
/* a stick from the host (the pause menu's map: a drag pans, the wheel zooms): the four axes (left x, y,
   right x, y; +-32767) until hold_ms from now, the latest call's */
static volatile LONG host_stick[4];
static volatile LONG64 host_stick_until;
void hos_hid_stick(int lx, int ly, int rx, int ry, int hold_ms) {
    InterlockedExchange(&host_stick[0], lx), InterlockedExchange(&host_stick[1], ly);
    InterlockedExchange(&host_stick[2], rx), InterlockedExchange(&host_stick[3], ry);
    InterlockedExchange64(&host_stick_until, hos_now_ns() + (int64_t)hold_ms * 1000000);
}
static void host_stick_read(int32_t stick[4]) {
    if (hos_now_ns() >= InterlockedCompareExchange64(&host_stick_until, 0, 0)) return;
    {   /* (HOS_MENU_TRACE: the stick as the game reads it, at most 4 a second) */
        static int trace = -1;
        static int64_t logged;
        if (trace < 0) trace = env_on("HOS_MENU_TRACE");
        if (trace && hos_now_ns() - logged > 250000000)
            logged = hos_now_ns(), hos_log("hid: the host's stick %ld %ld %ld %ld read", (long)host_stick[0], (long)host_stick[1],
                                          (long)host_stick[2], (long)host_stick[3]);
    }
    for (int i = 0; i < 4; i++) {
        const int32_t v = (int32_t)host_stick[i];
        if ((v < 0 ? -v : v) > (stick[i] < 0 ? -stick[i] : stick[i])) stick[i] = v;
    }
}
static void host_taps(void) {
    char text[sizeof tap_text];
    AcquireSRWLockExclusive(&tap_lock);
    memcpy(text, tap_text, sizeof text);
    tap_text[0] = 0;
    ReleaseSRWLockExclusive(&tap_lock);
    if (text[0]) parse_presses(text, script_elapsed_ms(hos_now_ns()), 2);
}

static void stick_max(int32_t stick[4], const int32_t v[4]) {
    for (int i = 0; i < 4; i++)
        if ((v[i] < 0 ? -v[i] : v[i]) > (stick[i] < 0 ? -stick[i] : stick[i])) stick[i] = v[i];
}

/* Android virtual/touch/gamepad pad state (claysong_android_entry.c -> nn_hid.c).
   sw_buttons uses Switch HidNpadButton bits (1ULL << B_*); sticks are Switch signed 16-bit
   range [-32767, 32767] with +X right, +Y up. Guarded by an atomic seqlock (odd while
   written) so cross-thread reads never observe torn buttons/sticks. */
static uint32_t android_vpad_seq;
static uint64_t android_vpad_buttons;
static int32_t android_vpad_stick[4];
static volatile LONG android_vpad_active;

void hos_android_submit_virtual_pad(uint64_t sw_buttons, int32_t lx, int32_t ly, int32_t rx, int32_t ry) {
    __atomic_add_fetch(&android_vpad_seq, 1u, __ATOMIC_ACQ_REL);
    __atomic_thread_fence(__ATOMIC_RELEASE);
    __atomic_store_n(&android_vpad_stick[0], lx, __ATOMIC_RELAXED);
    __atomic_store_n(&android_vpad_stick[1], ly, __ATOMIC_RELAXED);
    __atomic_store_n(&android_vpad_stick[2], rx, __ATOMIC_RELAXED);
    __atomic_store_n(&android_vpad_stick[3], ry, __ATOMIC_RELAXED);
    __atomic_store_n(&android_vpad_buttons, sw_buttons, __ATOMIC_RELAXED);
    __atomic_add_fetch(&android_vpad_seq, 1u, __ATOMIC_RELEASE);
    __atomic_store_n(&android_vpad_active, 1, __ATOMIC_RELEASE);
}

/* Persistent right-stick override from Android ctl.txt (RSTICK:<x>,<y>); 0,0 releases.
   Guarded by an atomic seqlock (odd while written) against cross-thread tearing. */
static uint32_t android_ctl_rstick_seq;
static int32_t android_ctl_rstick[2];
static volatile LONG android_ctl_rstick_active;

void hos_android_set_ctl_rstick(int32_t rx, int32_t ry) {
    if (rx < -32767) rx = -32767;
    else if (rx > 32767) rx = 32767;
    if (ry < -32767) ry = -32767;
    else if (ry > 32767) ry = 32767;
    __atomic_add_fetch(&android_ctl_rstick_seq, 1u, __ATOMIC_ACQ_REL);
    __atomic_thread_fence(__ATOMIC_RELEASE);
    __atomic_store_n(&android_ctl_rstick[0], rx, __ATOMIC_RELAXED);
    __atomic_store_n(&android_ctl_rstick[1], ry, __ATOMIC_RELAXED);
    __atomic_add_fetch(&android_ctl_rstick_seq, 1u, __ATOMIC_RELEASE);
    __atomic_store_n(&android_ctl_rstick_active, (rx || ry) ? 1 : 0, __ATOMIC_RELEASE);
}

/* Android gyro/accel samples (rad/s, m/s^2, monotonic ns) -> HosMotion ring buffer */
static SRWLOCK android_motion_lock = SRWLOCK_INIT;
static HosMotion android_motion;
static HosMotionSample android_motion_ring[HOS_MOTION_HISTORY];
static int android_motion_head, android_motion_count, android_motion_inited;
static int64_t android_motion_last_ns, android_motion_seq;

void hos_android_submit_gyro(float gx, float gy, float gz, float ax, float ay, float az, int64_t timestamp_ns) {
    const float accel[3] = {ax, ay, az};
    const float gyro[3] = {gx, gy, gz};
    AcquireSRWLockExclusive(&android_motion_lock);
    if (!android_motion_inited) {
        hos_motion_reset(&android_motion);
        android_motion_inited = 1;
    }
    const int64_t now_ns = timestamp_ns > 0 ? timestamp_ns : hos_now_ns();
    int64_t dt_ns = android_motion_last_ns > 0 ? (now_ns - android_motion_last_ns) : 5000000;
    if (dt_ns < 0 || dt_ns > 100000000) dt_ns = 5000000;
    android_motion_last_ns = now_ns;
    const float dt_s = (float)dt_ns * 1e-9f;
    if (hos_motion_update(&android_motion, accel, gyro, dt_s, 1.0f, 1.0f, 0, 0)) {
        android_motion_head = (android_motion_head + 1) % HOS_MOTION_HISTORY;
        HosMotionSample *slot = &android_motion_ring[android_motion_head];
        slot->st = android_motion.out;
        slot->n = ++android_motion_seq;
        slot->dt_ns = dt_ns > 0 ? dt_ns : 5000000;
        if (android_motion_count < HOS_MOTION_HISTORY) android_motion_count++;
    }
    ReleaseSRWLockExclusive(&android_motion_lock);
}

static int android_motion_history(HosMotionSample *out, int max) {
    if (max <= 0) return 0;
    AcquireSRWLockShared(&android_motion_lock);
    if (!android_motion_inited || android_motion_count == 0) {
        ReleaseSRWLockShared(&android_motion_lock);
        return 0;
    }
    const int n = android_motion_count < max ? android_motion_count : max;
    for (int i = 0; i < n; i++) {
        const int idx = (android_motion_head - i + HOS_MOTION_HISTORY) % HOS_MOTION_HISTORY;
        out[i] = android_motion_ring[idx];
    }
    ReleaseSRWLockShared(&android_motion_lock);
    return n;
}

/* ---- (claysong) the controls: the gamepad inputs (by position) and the keys that press each Switch button, from
   longshot_options.ini in the user folder (host/options_path.c) when it has them: pad_<button>=<position>[,<position>] (HOS_PAD_*, -1 none) and
   key_<button>=<key code>,<key code> (Windows key codes, 0 none), <button> one of bind_names. Read once, at the
   first use; what the file leaves out keeps its default. Keys only, after the Switch's buttons (HOS_KEY_*): the left
   stick's and the camera's directions, and Walk; the clayflute's five note controls take a gamepad input too, and so does
   Sprint (held, or toggled, it sets the game's dash input: game/mods/sprint-walk; none by default, the Controls tab's Sprint
   row gives it Shift and the left stick's press, gpu/vk/menu/sprint.cpp apply_sprint_layout).
   A key can be a mouse button (1 2 4 5 6: left, right, middle, 4, 5), which counts
   only while the mouse is captured; 4 and 5 also while one of the game's menus has it (mouse_buttons_arm) ---- */
static const char *const bind_names[HOS_KEY_N] = {"a", "b", "x", "y", "ls", "rs", "l", "r", "zl", "zr", "plus",
                                                  "minus", "left", "up", "right", "down", "move_up", "move_down",
                                                  "move_left", "move_right", "cam_up", "cam_down", "cam_left",
                                                  "cam_right", "note_l", "note_r", "note_a", "note_y", "note_x", "walk", "toggle_hud",
                                                  "sprint"};
static const signed char pad_default[HOS_SW_N] = {
    HOS_PAD_EAST, HOS_PAD_SOUTH, HOS_PAD_NORTH, HOS_PAD_WEST, HOS_PAD_LSTICK, HOS_PAD_RSTICK, HOS_PAD_LSHOULDER,
    HOS_PAD_RSHOULDER, HOS_PAD_LTRIGGER, HOS_PAD_RTRIGGER, HOS_PAD_START, HOS_PAD_BACK, HOS_PAD_LEFT, HOS_PAD_UP,
    HOS_PAD_RIGHT, HOS_PAD_DOWN};
static int is_note_row(int i) { return i >= HOS_KEY_OC_NOTE_L && i <= HOS_KEY_OC_NOTE_X; }
static int has_pad(int i) { return i < HOS_SW_N || is_note_row(i) || i == HOS_KEY_TOGGLE_HUD || i == HOS_KEY_SPRINT; }
/* (the Switch's buttons and Sprint trade gamepad inputs by hos_bind's slot rules; the note rows and the HUD's keep theirs) */
static int pad_swaps(int i) { return i < HOS_SW_N || i == HOS_KEY_SPRINT; }
#ifndef VK_XBUTTON1
#define VK_XBUTTON1 0x05
#define VK_XBUTTON2 0x06
#endif
/* (a mouse button bound to a note row would be seen by nobody: oc_notes never reads the mouse) */
static int is_mouse_vk(int vk) { return vk == VK_LBUTTON || vk == VK_RBUTTON || vk == VK_MBUTTON ||
                                        vk == VK_XBUTTON1 || vk == VK_XBUTTON2; }
/* (the keys of totk-pc-recomp's docs/controls.md, github.com/valentderah/totk-pc-recomp, MIT; Plus is Tab alone: see
   key_default's note; the mouse's left button Y, attack, and right button ZL, shield and lock-on, as before; WASD the left
   stick, the arrows or IJKL the camera; Caps Lock walk, beside the movement keys and no other control's) */
static const unsigned char key_default[HOS_KEY_N][2] = {
    {'E'}, {VK_SHIFT}, {VK_SPACE}, {VK_LBUTTON}, {VK_CONTROL}, {'C'}, {'Q'}, {'R'}, {'Z', VK_RBUTTON}, {'X', 'F'},
    /* (Plus: Tab alone. Enter is the key Steam Input's Desktop layout sends for a pad's A when the game is started
       outside Steam (as on the Steam Deck in Desktop Mode), so every A press also opened the game's pause menu, and a
       pad's Back or View sends Tab the same way (#1992, #1563). Enter was the second key until options_version 8:
       binds_load moves a file's old default pair away, and a player's own choice is kept) */
    {VK_TAB}, {'M'}, {'1'}, {'2'}, {'3'}, {'4'}, {'W'}, {'S'}, {'A'}, {'D'}, {VK_UP, 'I'}, {VK_DOWN, 'K'},
    {VK_LEFT, 'J'}, {VK_RIGHT, 'L'}, {0}, {0}, {0}, {0}, {0}, {VK_CAPITAL}};   /* (the five note rows start unset: oc_pad_word; the HUD's
                                                                                  and Sprint too) */
static volatile LONG toggle_reset, sprint_reset_pending, hud_bind_generation;
static HoldToggle toggles;
void hos_input_clear_toggles(void) { InterlockedExchange(&toggle_reset, 1); }
static SRWLOCK pad_bind_lock = SRWLOCK_INIT;
static SRWLOCK input_bind_lock = SRWLOCK_INIT;
static _Thread_local int sprint_layout_update;
static _Thread_local int sprint_frame, sprint_toggle_frame, sprint_excluded, input_in_front;
static int pad_bind[HOS_KEY_N][2];   /* (-1 for the keys-only controls, !has_pad) */
static volatile LONG sprint_auto;
/* Sprint and its bindings are read together under input_bind_lock. */
static volatile LONG sprint_on, sprint_toggle_mode = 1;   /* (the Toggle on by default: the menu publishes the saved one) */
static volatile LONG key_bind[HOS_KEY_N][2];   /* (the menu changes them as the game reads them) */
static _Thread_local int input_snapshot_active;
static _Thread_local int input_keys[HOS_KEY_N][2], input_pads[HOS_KEY_N][2];
static int sampled_key(int i, int k) { return input_snapshot_active ? input_keys[i][k] : (int)key_bind[i][k]; }
static int sampled_pad(int i, int k) { return input_snapshot_active ? input_pads[i][k] : pad_bind[i][k]; }

/* ---- (claysong) the clayflute's five note controls, driven by the wait the hook sites clayflute.wait* set (game/game.h game_note_wait) ---- */
volatile uint64_t hos_oc_note_bits;
static LONG oc_consumed_keys[256];
static uint64_t oc_consumed_pads;

static void binds_default(void) {
    InterlockedExchange(&sprint_auto, 0);
    hos_input_clear_toggles();
    AcquireSRWLockExclusive(&pad_bind_lock);
    for (int i = 0; i < HOS_KEY_N; i++) {
        pad_bind[i][0] = i < HOS_SW_N ? pad_default[i] : -1;   /* (the note rows and Sprint: -1, unset) */
        pad_bind[i][1] = -1;
    }
    ReleaseSRWLockExclusive(&pad_bind_lock);
    for (int i = 0; i < HOS_KEY_N; i++)
        for (int k = 0; k < 2; k++) InterlockedExchange(&key_bind[i][k], key_default[i][k]);
    __atomic_add_fetch(&hud_bind_generation, 1, __ATOMIC_RELEASE);
}

static int pad_code(const char *text) {
    char *end;
    const long code = strtol(text, &end, 10);
    return end != text && code >= 0 && code < HOS_PAD_N ? (int)code : -1;
}

static void binds_load(void) {
    static volatile LONG state;   /* 0 not read, 1 being read, 2 read */
    if (state == 2) return;
    if (InterlockedCompareExchange(&state, 1, 0) != 0) {
        while (state != 2) Sleep(0);
        return;
    }
    binds_default();
    const char *first = game_options_key(0);   /* (the game's lines, as longshot_options.ini held them: host/options_path.h) */
    int changed = 0;
    if (first) {
        char line[80];
        int walk_named = 0;   /* (an older file's controls' moves are the game's: longshot-game options_store.rs migrate_controls) */
        for (int n = 0;; n++) {
            const char *k = n ? game_options_key(n) : first;
            if (!k) break;
            char v[64];
            game_options_value(k, v, sizeof v);
            snprintf(line, sizeof line, "%s=%s", k, v);
            char *eq = strchr(line, '=');
            if (!eq) continue;
            *eq = 0;
            if (!strcmp(line, "sprint")) InterlockedExchange(&sprint_on, atoi(eq + 1) > 0);
            if (!strcmp(line, "sprint_auto_bind")) {
                const long flags = strtol(eq + 1, NULL, 10);
                if (flags >= 0 && flags < ((HOS_PAD_N + 1) << HOS_SPRINT_AUTO_LS_SHIFT))
                    InterlockedExchange(&sprint_auto, (LONG)flags);
            }
            const int pad = !strncmp(line, "pad_", 4), keys = !strncmp(line, "key_", 4);
            for (int i = 0; (pad || keys) && i < HOS_KEY_N; i++) {
                if (strcmp(line + 4, bind_names[i]) || (pad && !has_pad(i))) continue;
                changed++;
                const char *comma = strchr(eq + 1, ',');
                walk_named |= keys && i == HOS_KEY_WALK;
                if (pad) {
                    pad_bind[i][0] = pad_code(eq + 1);
                    pad_bind[i][1] = comma ? pad_code(comma + 1) : -1;
                } else {
                    const int a = atoi(eq + 1), b = comma ? atoi(comma + 1) : 0;
                    key_bind[i][0] = a > 0 && a < 256 ? a : 0;
                    key_bind[i][1] = b > 0 && b < 256 ? b : 0;
                }
            }
        }
        /* A file from before the Walk control: its default key (Caps Lock) stays off when the file gives it to another
           control, which kept it alone before */
        if (!walk_named) {
            int taken = 0;
            for (int i = 0; i < HOS_KEY_N; i++)
                for (int k = 0; k < 2; k++) taken |= i != HOS_KEY_WALK && key_bind[i][k] == key_default[HOS_KEY_WALK][0];
            if (taken) {
                key_bind[HOS_KEY_WALK][0] = 0;
                hos_log("hid: no Walk key: claysong_options.ini gives its default key (%d) to another control",
                        key_default[HOS_KEY_WALK][0]);
            }
        }
    }
    if (changed) hos_log("hid: %d controls from claysong_options.ini", changed);
    InterlockedExchange(&state, 2);
}
/* Validate saved provenance against the actual slots, including changes made by binding swaps. */
static int sprint_auto_valid(int flags) {
    if (key_bind[HOS_KEY_SPRINT][0] != VK_SHIFT) flags &= ~HOS_SPRINT_AUTO_KEY;
    /* (B's move stands on its own: B goes back to Shift while B is still on V and no control the player chose has Shift,
       Sprint's own automatic Shift aside; Sprint rebound to another key leaves B's move the layout's) */
    if (key_bind[HOS_SW_B][0] != 'V') flags &= ~HOS_SPRINT_AUTO_B;
    for (int i = 0; i < HOS_KEY_N && (flags & HOS_SPRINT_AUTO_B); i++)
        for (int k = 0; k < 2; k++)
            if (key_bind[i][k] == VK_SHIFT && !(i == HOS_KEY_SPRINT && k == 0 && (flags & HOS_SPRINT_AUTO_KEY)))
                flags &= ~HOS_SPRINT_AUTO_B;
    AcquireSRWLockShared(&pad_bind_lock);
    const int alternate = (flags >> HOS_SPRINT_AUTO_LS_SHIFT) - 1;
    if (alternate >= HOS_PAD_N || alternate == HOS_PAD_LSTICK || pad_bind[HOS_KEY_SPRINT][0] != HOS_PAD_LSTICK ||
        pad_bind[HOS_SW_LS][0] != alternate || pad_bind[HOS_SW_LS][1] != -1)
        flags &= HOS_SPRINT_AUTO_KEY | HOS_SPRINT_AUTO_B;
    ReleaseSRWLockShared(&pad_bind_lock);
    return (flags & HOS_SPRINT_AUTO_PAD) ? flags : flags & (HOS_SPRINT_AUTO_KEY | HOS_SPRINT_AUTO_B);
}
int hos_binding(int set, int button, int slot) {
    binds_load();
    if (set == HOS_BIND_SPRINT_AUTO) return sprint_auto_valid((int)sprint_auto);
    if (set == HOS_BIND_SPRINT_ON) return (int)__atomic_load_n(&sprint_on, __ATOMIC_ACQUIRE);
    if (set == HOS_BIND_SPRINT_TOGGLE) return (int)__atomic_load_n(&sprint_toggle_mode, __ATOMIC_ACQUIRE);
    if (button < 0 || button >= HOS_KEY_N || slot < 0 || slot > 1)
        return set == HOS_BIND_PAD ? -1 : 0;
    if (set != HOS_BIND_PAD) return (int)key_bind[button][slot];
    AcquireSRWLockShared(&pad_bind_lock);
    const int code = pad_bind[button][slot];
    ReleaseSRWLockShared(&pad_bind_lock);
    return code;
}
/* A gamepad input already bound to a slot trades places with the input being replaced; into an empty slot it is
   taken only from a button that keeps another gamepad input (no button left without one). A key moved to a slot
   is taken from the others. The clayflute's note rows are outside both rules: they take nothing and are not taken
   from, so one input can be a note and its other control at once (the note wait consumes it as a note, oc_notes) */
static void bind_one(int set, int button, int slot, int code) {
    binds_load();
    if (set == HOS_BIND_SPRINT_AUTO) {
        InterlockedExchange(&sprint_auto, sprint_auto_valid(code));
        return;
    }
    if (set == HOS_BIND_SPRINT_ON) {
        InterlockedExchange(&sprint_on, code != 0);
        if (!code) InterlockedExchange(&sprint_reset_pending, 1);
        return;
    }
    if (set == HOS_BIND_SPRINT_TOGGLE) {
        InterlockedExchange(&sprint_toggle_mode, code != 0);
        return;
    }
    if (button < 0) {
        binds_default();
        return;
    }
    if (button >= HOS_KEY_N || slot < 0 || slot > 1) return;
    if (set == HOS_BIND_PAD) {
        if (!has_pad(button) || code < -1 || code >= HOS_PAD_N) return;
        AcquireSRWLockExclusive(&pad_bind_lock);
        if (pad_swaps(button)) {   /* (among the Switch's buttons and Sprint: the slot rules; the note rows keep theirs) */
            const int old = pad_bind[button][slot];
            if (code >= 0 && code != old) {
                /* (the input taken from where it is: it gets the replaced input; with none (an empty Input 2), its own
                   other input moves into its Input 1; a button it is the only gamepad input of keeps it, and nothing changes) */
                for (int i = 0; i < HOS_KEY_N; i++)
                    for (int k = 0; k < 2; k++)
                        if (pad_swaps(i) && pad_bind[i][k] == code && old < 0 && pad_bind[i][1 - k] < 0) {
                            ReleaseSRWLockExclusive(&pad_bind_lock);
                            return;
                        }
                for (int i = 0; i < HOS_KEY_N; i++)
                    for (int k = 0; k < 2; k++)
                        if (pad_swaps(i) && pad_bind[i][k] == code) {
                            if (old >= 0) pad_bind[i][k] = old;
                            else if (k == 0) pad_bind[i][0] = pad_bind[i][1], pad_bind[i][1] = -1;
                            else pad_bind[i][1] = -1;
                        }
            }
        }
        pad_bind[button][slot] = code;
        ReleaseSRWLockExclusive(&pad_bind_lock);
    } else {
        if (code < 0 || code > 255) return;
        if (is_note_row(button) && is_mouse_vk(code)) return;   /* (a note is a key or a pad button, never a mouse click) */
        if (!is_note_row(button) && button != HOS_KEY_TOGGLE_HUD)
            for (int i = 0; i < HOS_KEY_N; i++)
                if (!is_note_row(i) && i != HOS_KEY_TOGGLE_HUD)
                    for (int k = 0; k < 2; k++)
                        if (code && key_bind[i][k] == code) InterlockedExchange(&key_bind[i][k], 0);
        InterlockedExchange(&key_bind[button][slot], code);
    }
    int flags = sprint_auto_valid((int)sprint_auto);
    /* An explicit edit owns the slot even if its value did not change. */
    if (set == HOS_BIND_PAD && (button == HOS_KEY_SPRINT || button == HOS_SW_LS))
        flags &= HOS_SPRINT_AUTO_KEY | HOS_SPRINT_AUTO_B;
    if (set == HOS_BIND_KEY && slot == 0) {
        if (button == HOS_KEY_SPRINT) flags &= ~HOS_SPRINT_AUTO_KEY;
        if (button == HOS_SW_B) flags &= ~HOS_SPRINT_AUTO_B;
    }
    InterlockedExchange(&sprint_auto, flags);
    if (button == HOS_KEY_TOGGLE_HUD) __atomic_add_fetch(&hud_bind_generation, 1, __ATOMIC_RELEASE);
    hos_input_clear_toggles();
}

void hos_bind(int set, int button, int slot, int code) {
    binds_load();
    if (set == HOS_BIND_SPRINT_BEGIN) {
        AcquireSRWLockExclusive(&input_bind_lock);
        sprint_layout_update = 1;
        return;
    }
    if (!sprint_layout_update) AcquireSRWLockExclusive(&input_bind_lock);
    bind_one(set, button, slot, code);
    if (sprint_layout_update) {
        if (set == HOS_BIND_SPRINT_ON) {
            sprint_layout_update = 0;
            ReleaseSRWLockExclusive(&input_bind_lock);
        }
    } else ReleaseSRWLockExclusive(&input_bind_lock);
}

int hos_rebind_control(int set, int button, int slot, int code, uint64_t approved, uint64_t *conflicts) {
    *conflicts = 0;
    if (button < 0 || button >= HOS_KEY_N || slot < 0 || slot > 1) return 0;
    if (set == HOS_BIND_PAD) {
        if (!has_pad(button) || code < 0 || code >= HOS_PAD_N) return 0;
    } else if (set != HOS_BIND_KEY || code <= 0 || code > 255 || (is_note_row(button) && is_mouse_vk(code))) return 0;

    binds_load();
    AcquireSRWLockExclusive(&input_bind_lock);
    /* Match the normal sharing rules. The Controls dialog authorizes removal, not a gamepad swap. */
    const int shared = set == HOS_BIND_PAD ? !pad_swaps(button) : is_note_row(button) || button == HOS_KEY_TOGGLE_HUD;
    if (!shared) {
        for (int i = 0; i < HOS_KEY_N; i++) {
            if (i == button) continue;
            if (set == HOS_BIND_PAD ? pad_swaps(i) && (pad_bind[i][0] == code || pad_bind[i][1] == code)
                                    : !is_note_row(i) && i != HOS_KEY_TOGGLE_HUD &&
                                      (key_bind[i][0] == code || key_bind[i][1] == code))
                *conflicts |= UINT64_C(1) << i;
        }
    }
    const uint64_t rows = approved & ~(HOS_REBIND_PROBE | HOS_REBIND_SWAP | HOS_REBIND_ONE_KEY);
    if ((approved & HOS_REBIND_PROBE) || (*conflicts && *conflicts != rows)) {
        ReleaseSRWLockExclusive(&input_bind_lock);
        return (approved & HOS_REBIND_PROBE) && !*conflicts;
    }
    /* Swap: each conflicting row's slot that had the input gets this slot's old one (none: the usual clearing). */
    const int key_slot = (approved & HOS_REBIND_ONE_KEY) ? slot : 0;
    const int old = set == HOS_BIND_PAD ? pad_bind[button][slot] : key_bind[button][key_slot];
    const int swapped =
        (approved & HOS_REBIND_SWAP) && *conflicts && (set == HOS_BIND_PAD ? old >= 0 : old > 0) && old != code;
    if (swapped) {
        if (set == HOS_BIND_PAD) AcquireSRWLockExclusive(&pad_bind_lock);
        for (int i = 0; i < HOS_KEY_N; i++)
            for (int k = 0; i != button && (*conflicts >> i & 1) && k < 2; k++)
                if (set == HOS_BIND_PAD ? pad_bind[i][k] == code : key_bind[i][k] == code) {
                    if (set == HOS_BIND_PAD) pad_bind[i][k] = old;
                    else InterlockedExchange(&key_bind[i][k], old);
                }
        if (set == HOS_BIND_PAD) ReleaseSRWLockExclusive(&pad_bind_lock);
        if (set == HOS_BIND_PAD) bind_one(set, button, slot, -1);   /* (so bind_one's own swap finds nothing to move) */
        else InterlockedExchange(&key_bind[button][key_slot], 0);
    }
    if (set == HOS_BIND_PAD) {
        for (int i = 0; i < HOS_KEY_N; i++) {
            if (swapped || !(*conflicts >> i & 1)) continue;
            if (pad_bind[i][0] == code) {
                const int alternate = pad_bind[i][1];
                bind_one(HOS_BIND_PAD, i, 0, -1);
                bind_one(HOS_BIND_PAD, i, 1, -1);
                if (alternate >= 0 && alternate != code) {
                    AcquireSRWLockExclusive(&pad_bind_lock);
                    pad_bind[i][0] = alternate;
                    ReleaseSRWLockExclusive(&pad_bind_lock);
                }
            } else bind_one(HOS_BIND_PAD, i, 1, -1);
        }
        /* Moving between slots of the same row also leaves only one copy. */
        if (!shared && pad_bind[button][1 - slot] == code)
            bind_one(HOS_BIND_PAD, button, 1 - slot, -1);
        bind_one(set, button, slot, code);
    } else if (approved & HOS_REBIND_ONE_KEY) {   /* (one key slot; the other loses the key if it had it) */
        if (key_bind[button][1 - slot] == code) bind_one(set, button, 1 - slot, 0);
        bind_one(set, button, slot, code);
    } else {   /* (the Controls grid's one key cell: the key alone) */
        bind_one(set, button, 0, code);
        bind_one(set, button, 1, 0);
    }
    ReleaseSRWLockExclusive(&input_bind_lock);
    return 1;
}

/* Call with the input and pad binding locks held. */
static void binding_defaults(int button, int flags, int *pad, int *key_first, int *key_second) {
    const int sprint = HOS_KEY_SPRINT, enabled = (int)sprint_on;
    int primary = button < HOS_SW_N ? pad_default[button] : -1;
    int first = key_default[button][0], second = key_default[button][1];
    if (enabled && button == sprint) primary = HOS_PAD_LSTICK, first = VK_SHIFT;
    if (enabled && button == HOS_SW_B &&
        ((flags & HOS_SPRINT_AUTO_B) || key_bind[sprint][0] == VK_SHIFT || key_bind[sprint][1] == VK_SHIFT))
        first = 'V';
    if (enabled && button == HOS_SW_LS &&
        (pad_bind[sprint][0] == HOS_PAD_LSTICK || pad_bind[sprint][1] == HOS_PAD_LSTICK))
        primary = -1;
    *pad = primary;
    *key_first = first;
    *key_second = second;
}

int hos_binding_is_default(int button) {
    if (button < 0 || button >= HOS_KEY_N) return 1;
    binds_load();
    AcquireSRWLockShared(&input_bind_lock);
    const int flags = button == HOS_SW_B && sprint_on ? sprint_auto_valid((int)sprint_auto) : 0;
    AcquireSRWLockShared(&pad_bind_lock);
    int primary, first, second;
    binding_defaults(button, flags, &primary, &first, &second);
    const int is_default = pad_bind[button][0] == primary && pad_bind[button][1] == -1 &&
                           key_bind[button][0] == first && key_bind[button][1] == second;
    ReleaseSRWLockShared(&pad_bind_lock);
    ReleaseSRWLockShared(&input_bind_lock);
    return is_default;
}

/* One control's inputs back to its defaults (the Controls grid's Reset on its row: game/crates/host-sys bindings.rs
   reset), each slot set as an edit sets it (bind_one: an input another control holds moves as a rebind moves it). */
void hos_binding_reset(int button) {
    if (button < 0 || button >= HOS_KEY_N) return;
    binds_load();
    AcquireSRWLockExclusive(&input_bind_lock);
    const int flags = button == HOS_SW_B && sprint_on ? sprint_auto_valid((int)sprint_auto) : 0;
    int primary, first, second;
    AcquireSRWLockShared(&pad_bind_lock);
    binding_defaults(button, flags, &primary, &first, &second);
    ReleaseSRWLockShared(&pad_bind_lock);
    if (has_pad(button)) {
        bind_one(HOS_BIND_PAD, button, 1, -1);
        bind_one(HOS_BIND_PAD, button, 0, primary);
    }
    bind_one(HOS_BIND_KEY, button, 0, first);
    bind_one(HOS_BIND_KEY, button, 1, second);
    ReleaseSRWLockExclusive(&input_bind_lock);
}

/* The shortcut owns its physical inputs. Keep the other assignments so clearing the shortcut restores them.
   Call with pad_bind_lock held. */
static uint64_t hud_pad_mask(void) {
    const int a = sampled_pad(HOS_KEY_TOGGLE_HUD, 0), b = sampled_pad(HOS_KEY_TOGGLE_HUD, 1);
    return (a >= 0 ? 1ULL << a : 0) | (b >= 0 ? 1ULL << b : 0);
}

static uint64_t bound_pad_buttons(uint64_t raw) {
    binds_load();
    uint64_t buttons = 0;
    AcquireSRWLockShared(&pad_bind_lock);
    raw &= ~hud_pad_mask();
    for (int i = 0; i < HOS_SW_N; i++) {
        const int a = sampled_pad(i, 0), alt = sampled_pad(i, 1);
        if ((a >= 0 && (raw >> a & 1) && !(oc_consumed_pads >> a & 1)) ||
            (alt >= 0 && (raw >> alt & 1) && !(oc_consumed_pads >> alt & 1))) buttons |= 1ULL << i;
    }
    ReleaseSRWLockShared(&pad_bind_lock);
    return buttons;
}

static volatile LONG pad_raw_now;   /* the gamepads' inputs at the last read, 1 << HOS_PAD_* */
static uint64_t pad_after_menu;     /* (the pads' inputs the Insert menu had, 1 << HOS_PAD_*: each waits until let go) */
static uint64_t pad_raw_game;       /* (pads_read: the last read's inputs without the menu's Back+Start chord) */
uint32_t hos_pad_raw(void) { return (uint32_t)pad_raw_now; }

/* Apply the Insert menu's Stick dead zone to each stick as a pair, for XInput and SDL.
   Keep both components outside the circle so the filter does not snap toward an axis. */
void hos_filter_stick(int16_t x, int16_t y, int zone, int32_t out[2]) {
    static const int32_t cut[6] = {7849, 1638, 3277, 4915, 6553, 9830};
    const int32_t a = x < -32767 ? -32767 : x, b = y < -32767 ? -32767 : y;
    const int32_t t = cut[(unsigned)zone < 6 ? zone : 0];
    const int active = a * a + b * b > t * t;   /* both components are clamped, so the sum fits in int32_t */
    out[0] = active ? a : 0;
    out[1] = active ? b : 0;
}

/* Apply the Insert menu's Stick range to a pad's two sticks (left x, y, right x, y), for XInput and SDL, once, after the
   dead zone: percent of the pad's own range at which a stick counts as fully tilted, 70 to 100 (100, the default: as the
   pad reports it). Some pads read short of +-32767 on an ordinary full push (a Switch Pro Controller over Bluetooth
   through SDL read 89 to 98%; why is not known), and the game needs nearly the whole way for some moves: Hero rolls only
   from a full tilt and otherwise keeps running (#88). The player lowers it for such a pad; 90% was enough there.
   Each stick is scaled along its own direction, and one past an axis's end is brought back along it, so the angle the
   player holds is the angle the game gets. The left stick as the pad gave it is kept for stick_witness. */
static volatile LONG pad_left_raw[2];
void hos_stick_range(int percent, int32_t v[4]) {
    if (v[0] || v[1])   /* (a second pad at rest leaves the moving one's, for the log's "the pad gave") */
        InterlockedExchange(&pad_left_raw[0], v[0]), InterlockedExchange(&pad_left_raw[1], v[1]);
    if (percent < 70 || percent >= 100) return;
    for (int s = 0; s < 4; s += 2) {
        const int64_t x = v[s], y = v[s + 1], ax = x < 0 ? -x : x, ay = y < 0 ? -y : y, top = ax > ay ? ax : ay;
        /* (past an axis's end at this range: from the pad's own values, so that rounding never gives less than they were) */
        const int past = top * 100 > (int64_t)32767 * percent;
        v[s] = (int32_t)(past ? x * 32767 / top : x * 100 / percent);
        v[s + 1] = (int32_t)(past ? y * 32767 / top : y * 100 / percent);
    }
}

/* HOS_STICK_LOG=1: a press of Action with the left stick held, as the game got it and as the pad gave it, in percent of
   the whole way: what a report of a roll that became a run needs (#88). The first 300 of a run, a press each. */
static void stick_witness(uint64_t buttons, const int32_t stick[4]) {
    static uint64_t was;
    static int logged, on = -1;
    if (on < 0) on = env_on("HOS_STICK_LOG");
    if (!on) return;
    const uint64_t pressed = buttons & ~was & (1ULL << B_A);
    was = buttons;
    if (!pressed || logged >= 300 || (!stick[0] && !stick[1])) return;
    const int32_t rx = (int32_t)pad_left_raw[0], ry = (int32_t)pad_left_raw[1];
    logged++;
    hos_log("hid: Action pressed with the left stick at %d, %d (%.0f%% of the way); the pad gave %d, %d (%.0f%%), Stick range %d%%",
            stick[0], stick[1], sqrt((double)stick[0] * stick[0] + (double)stick[1] * stick[1]) * 100 / 32767, (int)rx, (int)ry,
            sqrt((double)rx * rx + (double)ry * ry) * 100 / 32767, HOS_SETTING(stick_range, 100));
}


static volatile LONG xinput_pads_now;   /* (xinput_poll: the controllers XInput has, while it is polled) */
int hos_xinput_pads(void) { return (int)__atomic_load_n(&xinput_pads_now, __ATOMIC_ACQUIRE); }   /* (host/prompts.c: Auto's face) */

/* (claysong) XInput's controllers, read on a thread of their own (xinput_main), never on the game's: XInputGetState on
   a slot with no controller in it is slow (it looks for the device again, a millisecond or more, longer with Bluetooth
   or a virtual pad's driver installed), and with no controller SDL reads, the game's input read asked all four empty
   slots each second, in one read. Players on a keyboard and mouse got that hitch every second, and a controller
   plugged in "raised the frame rate". pads_read now takes the thread's last reading. */
static int xinput_poll(int64_t now, uint64_t *out_raw, int32_t s[4]) {
    static int64_t retry[XUSER_MAX_COUNT];
    static int was_connected[XUSER_MAX_COUNT];
    uint64_t raw = 0;
#ifdef __EMSCRIPTEN__
    xinput_get = XInputGetState;
#endif
    if (!xinput_get) {
        static int64_t load_retry;
        if (now >= load_retry) {
            load_retry = now + 5000000000LL;
#ifdef _WIN32   /* (claysong: System32's, not one beside the game, in the current folder or on PATH) */
            HMODULE x = LoadLibraryExA("xinput1_4.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
            if (!x) x = LoadLibraryExA("xinput9_1_0.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
#else
            HMODULE x = LoadLibraryA("xinput1_4.dll");
            if (!x) x = LoadLibraryA("xinput9_1_0.dll");
#endif
            if (x) xinput_get = (XInputGetStateFn)GetProcAddress(x, "XInputGetState");
        }
    }
    static const struct { WORD x; int b; } map[] = {
        {XINPUT_GAMEPAD_A, HOS_PAD_SOUTH}, {XINPUT_GAMEPAD_B, HOS_PAD_EAST}, {XINPUT_GAMEPAD_X, HOS_PAD_WEST},
        {XINPUT_GAMEPAD_Y, HOS_PAD_NORTH}, {XINPUT_GAMEPAD_LEFT_THUMB, HOS_PAD_LSTICK},
        {XINPUT_GAMEPAD_RIGHT_THUMB, HOS_PAD_RSTICK}, {XINPUT_GAMEPAD_LEFT_SHOULDER, HOS_PAD_LSHOULDER},
        {XINPUT_GAMEPAD_RIGHT_SHOULDER, HOS_PAD_RSHOULDER}, {XINPUT_GAMEPAD_START, HOS_PAD_START},
        {XINPUT_GAMEPAD_BACK, HOS_PAD_BACK}, {XINPUT_GAMEPAD_DPAD_LEFT, HOS_PAD_LEFT},
        {XINPUT_GAMEPAD_DPAD_UP, HOS_PAD_UP}, {XINPUT_GAMEPAD_DPAD_RIGHT, HOS_PAD_RIGHT},
        {XINPUT_GAMEPAD_DPAD_DOWN, HOS_PAD_DOWN}};
    for (int p = 0; p < XUSER_MAX_COUNT && xinput_get; p++) {
        if (now < retry[p]) continue;
        XINPUT_STATE xs;
        if (xinput_get((DWORD)p, &xs) != ERROR_SUCCESS) {
            if (was_connected[p]) hos_log("hid: controller %d disconnected", p);
            was_connected[p] = 0;
            retry[p] = now + 1000000000LL;
            continue;
        }
        if (!was_connected[p]) hos_log("hid: controller %d connected", p);
        was_connected[p] = 1;
        const WORD w = xs.Gamepad.wButtons;
        for (unsigned i = 0; i < sizeof map / sizeof *map; i++)
            if (w & map[i].x) raw |= 1ULL << map[i].b;
        if (xs.Gamepad.bLeftTrigger > 64) raw |= 1ULL << HOS_PAD_LTRIGGER;
        if (xs.Gamepad.bRightTrigger > 64) raw |= 1ULL << HOS_PAD_RTRIGGER;
        const int16_t thumb[4] = {xs.Gamepad.sThumbLX, xs.Gamepad.sThumbLY, xs.Gamepad.sThumbRX, xs.Gamepad.sThumbRY};
        int32_t v[4];
        const int zone = HOS_SETTING(stick_dead_zone, 0);   /* (the menu's Stick dead zone) */
        hos_filter_stick(thumb[0], thumb[1], zone, v);
        hos_filter_stick(thumb[2], thumb[3], zone, v + 2);
        hos_stick_range(HOS_SETTING(stick_range, 100), v);
        if (HOS_SETTING(invert_camera_x, 0)) v[2] = -v[2];
        if (HOS_SETTING(invert_camera_y, 0)) v[3] = -v[3];
        stick_max(s, v);
    }
    int live = 0;
    for (int q = 0; q < XUSER_MAX_COUNT; q++) live += was_connected[q] != 0;
    __atomic_store_n(&xinput_pads_now, (LONG)live, __ATOMIC_RELEASE);
    *out_raw |= raw;
    return live;
}

static SRWLOCK xinput_lock = SRWLOCK_INIT;
static uint64_t xinput_raw;              /* (xinput_main's last reading, by position: 1 << HOS_PAD_*) */
static int32_t xinput_stick[4];
static volatile int64_t xinput_wanted_ns;   /* (pads_read wanted XInput's pads then: SDL had none, or HOS_XINPUT=1) */
#define XINPUT_WANTED_NS 100000000LL        /* (wanted this recently: the thread reads) */

static int xinput_connected;   /* (the controllers XInput has, published with its readings) */
static void xinput_publish(uint64_t raw, const int32_t s[4], int connected) {
    AcquireSRWLockExclusive(&xinput_lock);
    xinput_raw = raw;
    memcpy(xinput_stick, s, sizeof xinput_stick);
    xinput_connected = connected;
    ReleaseSRWLockExclusive(&xinput_lock);
}

/* every 2 ms while a controller is there (pads_read's own pace), every 100 ms while none is (an empty slot is asked
   again each second); nothing while SDL has the pads */
static DWORD WINAPI xinput_main(void *arg) {
    (void)arg;
    void hos_host_thread_register_self(const char *name);   /* (mkw_glue.c: the thread's name) */
    hos_host_thread_register_self("gamepads (XInput)");
    for (;;) {
        const int64_t now = hos_now_ns();
        uint64_t raw = 0;
        int32_t s[4] = {0};
        static int last_live;
        const int wanted = now - __atomic_load_n(&xinput_wanted_ns, __ATOMIC_RELAXED) < XINPUT_WANTED_NS;
        const int live = wanted ? xinput_poll(now, &raw, s) : last_live;
        if (wanted) last_live = live;
        xinput_publish(raw, s, live);   /* (not wanted: nothing held, so a reading from before SDL took over never
                                           comes back; the count is the last one read, so it does not flap to none
                                           while nothing is asking) */
        Sleep(wanted && __atomic_load_n(&xinput_pads_now, __ATOMIC_RELAXED) ? 2 : 100);
    }
    return 0;
}

/* XInput's pads into raw and s: the thread's last reading (started at the first ask), or read here where there are
   no threads */
static void xinput_read(int64_t now, uint64_t *raw, int32_t s[4], int *pads) {
    __atomic_store_n(&xinput_wanted_ns, now, __ATOMIC_RELAXED);
#ifdef __EMSCRIPTEN__
    *pads = xinput_poll(now, raw, s);
#else
    static volatile LONG started;
    if (!started && !InterlockedExchange(&started, 1)) {
        HANDLE h = CreateThread(NULL, 0, xinput_main, NULL, 0, NULL);
        if (h) CloseHandle(h);
    }
    int32_t v[4];
    AcquireSRWLockShared(&xinput_lock);
    *raw |= xinput_raw;
    memcpy(v, xinput_stick, sizeof v);
    *pads = xinput_connected;
    ReleaseSRWLockShared(&xinput_lock);
    stick_max(s, v);
#endif
}

static void pads_read(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input) {
    static int64_t next_read;
    static uint64_t cached_buttons;
    static LONG cached_hud_generation;
    static int32_t cached_stick[4];
    static int cached_deck_builtin;
    const int64_t now = hos_now_ns();
    const LONG generation = __atomic_load_n(&hud_bind_generation, __ATOMIC_ACQUIRE);
    if (now < next_read && generation == cached_hud_generation) {
        *buttons |= bound_pad_buttons(pad_raw_game);
        stick_max(stick, cached_stick);
        if (deck_builtin_input) *deck_builtin_input = cached_deck_builtin;   /* (the same poll as the buttons) */
        return;
    }
    next_read = now + 2000000;
    uint64_t raw = 0;   /* (by position: 1 << HOS_PAD_*) */
    int32_t s[4] = {0};
    int sdl_pads = 0;
    int deck_builtin = 0;   /* (the Deck's built-in controls give gameplay input: its mouse must not) */
    int controlled = 0;   /* connected controllers, including idle ones */
    {   /* every controller SDL knows (DualSense, DualShock 4, Switch Pro, ...: hos/pad_sdl.c) */
        int hos_sdl_pads(uint64_t *buttons, int32_t stick[4], int *deck_builtin_input);
        static int was;
        const int n = hos_sdl_pads(&raw, s, &deck_builtin);
        if (n != was) hos_log("hid: %d controller%s through SDL", n, n == 1 ? "" : "s");
        was = n;
        sdl_pads = n;
        controlled = n;
    }
    /* Polling XInput alongside SDL causes double-reads and conflicting button mappings when Steam Input
       or controller wrappers emulate an XInput controller for a pad SDL is already reading.
       Only poll XInput when SDL has no open controllers, unless HOS_XINPUT=1 is explicitly requested. */
    static int poll_xinput_env = -1;
    if (poll_xinput_env < 0) poll_xinput_env = env_on("HOS_XINPUT");
    int xinput_pads = 0;
    if (!sdl_pads || poll_xinput_env) xinput_read(now, &raw, s, &xinput_pads);
    if (!sdl_pads && xinput_pads > 0) controlled = xinput_pads;   /* (XInput-only: no SDL pad to count it) */
    InterlockedExchange(&pad_raw_now, (LONG)raw);
    __atomic_store_n(&pad_count_now, (LONG)controlled, __ATOMIC_RELEASE);
    /* Back and Start together open the Insert menu (gpu/vk/vk_menu.cpp, for pads whose Home button the system
       keeps): they reach the game only one at a time */
    const uint64_t chord = 1ULL << HOS_PAD_BACK | 1ULL << HOS_PAD_START;
    if ((raw & chord) == chord) raw &= ~chord;
    pad_raw_game = raw;
    memcpy(cached_stick, s, sizeof s);
    cached_hud_generation = generation;
    cached_buttons = bound_pad_buttons(raw);
    cached_deck_builtin = deck_builtin;
    if (deck_builtin_input) *deck_builtin_input = deck_builtin;
    *buttons |= cached_buttons;
    stick_max(stick, s);
}

/* Whether the controllers count while another window is in front: HOS_INPUT_BACKGROUND=1 or 0 decides when it is set,
   otherwise the Insert menu's "Controller in background" row */
static int pads_in_background(const char *env, int menu) {
    return env ? !env_value_off(env) : menu != 0;
}

/* (claysong) Whether a pad's motion counts: when its buttons do, with the game's window in front, or behind another
   window when the player asked for the pads there. Otherwise GetSixAxisSensorStates hands out the pad at rest, so a
   gyro moved while the player is in another window does not turn the camera. tests/test_motion_background.py */
static int motion_counts(int front, const char *env, int menu) {
    return front || pads_in_background(env, menu);
}

#ifndef VK_XBUTTON1
#define VK_XBUTTON1 0x05
#define VK_XBUTTON2 0x06
#endif
/* A mouse button counts only while the mouse is captured, and one held when the capture began only after it was let go
   (the click that captures never reaches the game). menu: one of the game's menus has the mouse (host/display.c
   hos_mouse_in_game_menu; Windows). Its left, right and middle buttons are that menu's clicks there; the side buttons
   are no menu's, so they stay their controls' as a key does (Mouse 4 on A must confirm in the text box's choices) */
static int mouse_vk_slot(int vk) {
    return vk == VK_LBUTTON ? 0 : vk == VK_RBUTTON ? 1 : vk == VK_MBUTTON ? 2 : vk == VK_XBUTTON1 ? 3 : vk == VK_XBUTTON2 ? 4 : -1;
}
static int mouse_armed[5];
static void mouse_buttons_arm(int captured, int menu) {   /* (once a read) */
    static const int vks[5] = {VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2};
    for (int i = 0; i < 5; i++) mouse_armed[i] = (captured || (menu && i >= 3)) && (mouse_armed[i] || !key(vks[i]));
}
/* whether a control's key is down: a key always (kmap_down: not Enter with Alt), a mouse button only with mouse (the
   mouse captured or a game menu's, and the button armed) */
static int bound_down(int i, int mouse) {
    for (int k = 0; k < 2; k++) {
        const int vk = sampled_key(i, k);
        if (vk <= 0) continue;
        if (i != HOS_KEY_TOGGLE_HUD &&
            (oc_consumed_keys[vk] || vk == sampled_key(HOS_KEY_TOGGLE_HUD, 0) || vk == sampled_key(HOS_KEY_TOGGLE_HUD, 1)))
            continue;
        const int m = mouse_vk_slot(vk);
        if (m >= 0 ? mouse && mouse_armed[m] && key(vk) : kmap_down(vk, key)) return 1;
    }
    return 0;
}

static uint64_t flight_input;
static uint64_t free_camera_axes;
static int free_camera_height;
static int move_stick_held;   /* (the left stick pushed as the game got it: hos_move_stick_held) */
static int sprint_now;   /* (Sprint as read_input last read it, SPRINT_KEY | SPRINT_PAD | SPRINT_L3) */
enum { SPRINT_KEY = 1, SPRINT_PAD = 2, SPRINT_L3 = 4 };   /* (L3: the gamepad input held is the left stick's press) */

/* Sprint's gamepad input held at the last read of the pads (pad_raw_now): SPRINT_PAD, and SPRINT_L3 when it is the left
   stick's press. (Not an input the HUD shortcut
   has: the shortcut owns its inputs, as in bound_pad_buttons) */
static int pad_sprint_down(void) {
    int down = 0;
    AcquireSRWLockShared(&pad_bind_lock);
    const uint64_t raw = (uint64_t)(uint32_t)pad_raw_now & ~(pad_after_menu | hud_pad_mask());
    for (int k = 0; k < 2; k++) {
        const int p = sampled_pad(HOS_KEY_SPRINT, k);
        if (p >= 0 && p < HOS_PAD_N && (raw >> p & 1)) down |= SPRINT_PAD | (p == HOS_PAD_LSTICK ? SPRINT_L3 : 0);
    }
    ReleaseSRWLockShared(&pad_bind_lock);
    return down;
}

/* Sprint itself is the sprint-walk system mod's (game/mods/sprint-walk): it sets the game's dash input in Hero's flags (the run after a roll) while Sprint
   runs, and never touches A. npad_states hands it Sprint's input each read; it hands back the buttons, with LS while a
   press of the left stick that is not Sprint's (a conversation's, which hides the text box) is held. */
enum { SPRINT_BLOCKED = 1, SPRINT_AWAY = 2, SPRINT_PAUSE = 4 };   /* (its blocked: game/game.h hos_sprint_input's) */

uint64_t hos_flight_input(void) {
    return __atomic_load_n(&flight_input, __ATOMIC_RELAXED);
}

/* The left stick as the game got it is pushed (the Debug tab's Movement speed scales Hero only while the player steers him: not a
   scene's walk) */
int hos_move_stick_held(void) { return __atomic_load_n(&move_stick_held, __ATOMIC_RELAXED); }

uint64_t hos_free_camera_input(int *height) {
    *height = __atomic_load_n(&free_camera_height, __ATOMIC_RELAXED);
    return __atomic_load_n(&free_camera_axes, __ATOMIC_RELAXED);
}

/* (the cheats system mod's settings, game/game.h by key: No-clip flight 0 or 1, -1 while the Debug tools are off and its
   row is not there; the Free camera) */
static int flight_mode(void) {
    return game_setting_get("debug_tools") ? game_setting_get("no-clip_flight") != 0 : -1;
}
static int free_camera_on(void) {
    return game_setting_get("debug_tools") && game_setting_get("free_camera");
}

static int flight_jump_shortcut(uint64_t *buttons, int mode, int menu_open, int free_camera) {
    static int64_t first_press;
    static int held, consume_jump;
    const uint64_t jump = 1ULL << B_B;
    const int down = !!(*buttons & jump);
    if (mode < 0 || menu_open || free_camera || !game_flight_shortcut_ready() || !game_in_front()) {
        first_press = 0;
        held = 1;
        consume_jump = 0;
        return mode > 0;
    }
    if (down && !held) {
        const int64_t now = hos_now_ns();
        if (first_press && now - first_press <= 300000000) {
            mode = !mode;
            game_setting_set("no-clip_flight", mode);   /* (made at the game's next frame, as the menu's change) */
            first_press = 0;
            consume_jump = mode == 0;
        } else {
            first_press = now;
        }
    } else if (!down) {
        consume_jump = 0;
    }
    held = down;
    if (consume_jump) *buttons &= ~jump;
    return mode > 0;
}

/* Menu, capture, focus and rebinding can all hand back an already-held shortcut. Wait for release before toggling. */
static void hud_shortcut(int readable, int mouse) {
    static LONG last_generation;
    static int armed;
    if (!readable) {
        armed = 0;
        return;
    }
    const LONG generation = __atomic_load_n(&hud_bind_generation, __ATOMIC_ACQUIRE);
    int pad_down = 0;
    if (pad_raw_game) {
        AcquireSRWLockShared(&pad_bind_lock);
        pad_down = (pad_raw_game & hud_pad_mask()) != 0;
        ReleaseSRWLockShared(&pad_bind_lock);
    }
    const int down = pad_down || bound_down(HOS_KEY_TOGGLE_HUD, mouse);
    if (down && armed && generation == last_generation) {
        hos_gameplay_hud_toggle();
    }
    armed = !down;
    last_generation = generation;
}

/* (the clayflute's note layer, rebuilt every read_input(): the note rows' held state, then their inputs marked consumed) */
static void oc_notes(void) {
    binds_load();
    /* (the wait the game's clayflute sites left, game/game.h: a wait nobody ticks is not a wait, so an action a pause
       cancelled does not keep eating the shared keys; the game side ends it and logs the change) */
    const int wait = game_note_wait_poll();
    memset(oc_consumed_keys, 0, sizeof oc_consumed_keys);
    oc_consumed_pads = 0;
    uint64_t bits = 0;
    if (wait != 1) {
        hos_oc_note_bits = 0;
        return;
    }
    AcquireSRWLockShared(&pad_bind_lock);
    const uint64_t raw = pad_raw_now & ~(pad_after_menu | hud_pad_mask());
    for (int i = 0; i < 5; i++) {
        const int row = HOS_KEY_OC_NOTE_L + i;
        int held = bound_down(row, 0);
        for (int k = 0; k < 2 && !held; k++)
            if (sampled_pad(row, k) >= 0 && (raw >> sampled_pad(row, k) & 1)) held = 1;
        if (held) bits |= 1ULL << i;
    }
    for (int i = 0; i < 5; i++) {
        const int row = HOS_KEY_OC_NOTE_L + i;
        for (int k = 0; k < 2; k++) {
            if (sampled_pad(row, k) >= 0) oc_consumed_pads |= 1ULL << sampled_pad(row, k);
            const int vk = sampled_key(row, k);
            if (vk > 0 && mouse_vk_slot(vk) < 0) oc_consumed_keys[vk] = 1;
        }
    }
    ReleaseSRWLockShared(&pad_bind_lock);
    hos_oc_note_bits = bits;
}

/* (claysong) How the clayflute's songs are played (game/game.h game_clayflute_notes): the five note buttons of the word the game
   reads, and during a wait for the note buttons whether the game listens on the microphone (host/nn_audio_in.c). The
   controller's, the keyboard's, Claysong's note controls and a mod's presses all reach the game as these five */
int hos_mic_listening(void);   /* (host/nn_audio_in.c) */
static void oc_track(uint64_t word) {
    static const uint64_t notes = 1ULL << HOS_SW_L | 1ULL << HOS_SW_R | 1ULL << HOS_SW_A | 1ULL << HOS_SW_Y | 1ULL << HOS_SW_X;
    game_clayflute_notes(word & notes, game_note_wait() == 1 && hos_mic_listening());
}

/* (npad_states writes the game's one merged word: during a button wait its five note buttons are the note controls) */
static uint64_t oc_pad_word(uint64_t buttons) {
    if (game_note_wait() != 1) return buttons;
    /* (no notes where read_input gives the game no player input either: menu open, background; the pads' inputs
       still held after the menu are left out in oc_notes) */
    if (hos_input_held() || !game_in_front()) return buttons;
    static const uint64_t note_to[5] = {1ULL << HOS_SW_L, 1ULL << HOS_SW_R, 1ULL << HOS_SW_A,
                                        1ULL << HOS_SW_Y, 1ULL << HOS_SW_X};
    uint64_t w = buttons;
    AcquireSRWLockShared(&pad_bind_lock);
    for (int i = 0; i < 5; i++) {
        const int row = HOS_KEY_OC_NOTE_L + i;
        if (sampled_pad(row, 0) < 0 && sampled_pad(row, 1) < 0 && !sampled_key(row, 0) && !sampled_key(row, 1))
            continue;   /* (unset: that button plays on) */
        /* (kind 2, the song lesson, teaches the game's own note buttons: the remap adds to them, never replaces) */
        if (game_note_kind() != 2) w &= ~note_to[i];
        if (hos_oc_note_bits & (1ULL << i)) w |= note_to[i];
    }
    ReleaseSRWLockShared(&pad_bind_lock);
    return w;
}

/* (claysong) Walking on the keyboard: the sprint-walk system mod's (game/game.h game_walk_read, game_walk_stick). The
   movement keys push the left stick to its edge, or, while Hero walks (the Walk control's key held, or toggled with the
   Controls tab's Walk mode on Toggle), to the Walk speed row's share of the way. Only the movement keys: the camera keys,
   the mouse, the controllers and scripted input keep their tilt. The host reads the key (readable 0 while the keys are
   not the game's: the menu open, the window behind another one) and hands it over; the mod decides */
/* *taps: the host's own presses (hos_hid_tap), apart from the rest */
static void read_input(uint64_t *buttons, uint64_t *taps, int32_t stick[4]) {
    *buttons = *taps = 0;
    memset(stick, 0, 4 * sizeof *stick);
    sprint_now = 0;
    sprint_excluded = 0;
    input_in_front = 0;
    scripted_input(buttons, taps, stick);
    binds_load();
    AcquireSRWLockShared(&input_bind_lock);
    sprint_frame = (int)__atomic_load_n(&sprint_on, __ATOMIC_ACQUIRE);
    {   /* (Sprint's Toggle: the game's bind_sprint once it owns the settings; else the renderer's, published by bind) */
        const LsSettings *now = game_settings();
        sprint_toggle_frame = now ? now->bind_sprint != 0 : (int)__atomic_load_n(&sprint_toggle_mode, __ATOMIC_ACQUIRE);
    }
    for (int i = 0; i < HOS_KEY_N; i++)
        for (int k = 0; k < 2; k++) input_keys[i][k] = (int)key_bind[i][k], input_pads[i][k] = pad_bind[i][k];
    input_snapshot_active = 1;
    ReleaseSRWLockShared(&input_bind_lock);
    void hos_mouse_native_stick(int held);
    /* (claysong) HOS_CONTROL: the control bridge's presses (host/control.c); one that asked to be exclusive keeps the
       player's devices out while it lasts */
    const int control_exclusive = hos_control_input(buttons, stick);
    if (control_exclusive) {
        sprint_excluded = 1;
        hud_shortcut(0, 0);
        goto done;
    }
    oc_notes();   /* (marks the note rows' inputs consumed before the pads and keys below are read) */
    /* A scripted run (a test) takes no input from the player's devices until 5 s after its last press (a variable
       left set in a shell no longer leaves the game without controls), and otherwise the pads count only
       while the game's window is in front, like the keyboard: XInput is global, so a test run in the background
       used to follow the player's pad (and pressed things in its own menus). */
    /* (claysong) The player's devices count during a script too (the user plays along in test runs):
       the presses add to theirs. HOS_INPUT_EXCLUSIVE=1: the script alone until 5 s after its last press */
    static int exclusive = -1;
    if (exclusive < 0) exclusive = env_on("HOS_INPUT_EXCLUSIVE");
    if (exclusive && npresses > 0 && script_elapsed_ms(hos_now_ns()) < script_end_ms + 5000) {
        sprint_excluded = 1;
        hud_shortcut(0, 0);
        goto done;
    }
    /* (claysong) A scripted press (HOS_INPUT_SCRIPT, HOS_INPUT_LIVE) and the control bridge's are the test's
       own: scripted_input() and hos_control_input() put them in above, so they count with the game's window behind
       another one, and a test run can drive the game on one monitor while the player works in the front window.
       HOS_INPUT_SCRIPT_BACKGROUND=1 used to skip the gate below, which let only the player's devices through: the
       keyboard (GetAsyncKeyState, whatever window is in front) and the mouse, so typing in another window reached the
       test run. The gate now holds with it set; it is only said in the log. */
    static int scripted_background = -1;
    if (scripted_background < 0) {
        scripted_background = env_on("HOS_INPUT_SCRIPT_BACKGROUND");
        if (scripted_background)
            hos_log("hid: HOS_INPUT_SCRIPT_BACKGROUND is no longer needed: scripted and control-bridge presses count with "
                    "the game's window behind another one, and the player's keyboard and mouse stay out");
    }
    input_in_front = game_in_front();
    if (!input_in_front) {   /* (the pads alone, when the player asked for them behind other windows) */
        static const char *env;
        static int looked;
        if (!looked) looked = 1, env = getenv("HOS_INPUT_BACKGROUND");
        if (pads_in_background(env, PADS_IN_BACKGROUND_SETTING)) pads_read(buttons, stick, NULL), sprint_now = pad_sprint_down();
        hud_shortcut(0, 0);
        game_walk_read(0, 0);   /* (behind: a toggled walk is kept) */
        goto done;
    }
    int deck_builtin_input = 0;   /* (claysong) the Deck's built-in controls give gameplay input: its mouse must not */
    uint64_t down = 0;   /* (the pads' buttons and the bound keys down at this read) */
    {   /* (claysong) while the Insert menu is open the pads are its own, as the keyboard is (key()), and after it
           closed each input it had waits until it is let go (the press that closed it never reaches the game); the
           others and the sticks count again at once, so one input that stays down (a worn trigger, a second pad)
           no longer keeps the rest from the game */
        uint64_t pb = 0;
        int32_t ps[4] = {0};
        pads_read(&pb, ps, &deck_builtin_input);
        down = pb;
        static int menu_was;
        const int menu = hos_input_held();
        if (menu || menu_was) pad_after_menu |= (uint32_t)pad_raw_now;   /* (the first read after the close too) */
        else pad_after_menu &= (uint32_t)pad_raw_now;
        menu_was = menu;
        if (!menu) {
            *buttons |= pad_after_menu ? bound_pad_buttons(pad_raw_game & ~pad_after_menu) : pb;
            stick_max(stick, ps);
            sprint_now = pad_sprint_down();
        }
        if (ps[0] > 12000 || ps[0] < -12000 || ps[1] > 12000 || ps[1] < -12000 || ps[2] > 12000 || ps[2] < -12000 ||
            ps[3] > 12000 || ps[3] < -12000)
            player_used();
        if (!menu && __atomic_load_n(&android_vpad_active, __ATOMIC_ACQUIRE)) {
            uint64_t vb = 0;
            int32_t vs[4] = {0, 0, 0, 0};
            int vpad_ok = 0;
            for (int tries = 0; tries < 64; tries++) {
                const uint32_t s0 = __atomic_load_n(&android_vpad_seq, __ATOMIC_ACQUIRE);
                if (s0 & 1u) continue;
                vb = __atomic_load_n(&android_vpad_buttons, __ATOMIC_RELAXED);
                vs[0] = __atomic_load_n(&android_vpad_stick[0], __ATOMIC_RELAXED);
                vs[1] = __atomic_load_n(&android_vpad_stick[1], __ATOMIC_RELAXED);
                vs[2] = __atomic_load_n(&android_vpad_stick[2], __ATOMIC_RELAXED);
                vs[3] = __atomic_load_n(&android_vpad_stick[3], __ATOMIC_RELAXED);
                __atomic_thread_fence(__ATOMIC_ACQUIRE);
                if (__atomic_load_n(&android_vpad_seq, __ATOMIC_RELAXED) == s0) {
                    vpad_ok = 1;
                    break;
                }
            }
            if (vpad_ok) {
                if (HOS_SETTING(invert_camera_x, 0)) vs[2] = -vs[2];
                if (HOS_SETTING(invert_camera_y, 0)) vs[3] = -vs[3];
                *buttons |= vb;
                down |= vb;
                stick_max(stick, vs);
                if (vs[0] > 12000 || vs[0] < -12000 || vs[1] > 12000 || vs[1] < -12000 ||
                    vs[2] > 12000 || vs[2] < -12000 || vs[3] > 12000 || vs[3] < -12000)
                    player_used();
            }
        }
        if (!menu && __atomic_load_n(&android_ctl_rstick_active, __ATOMIC_ACQUIRE)) {
            int32_t cs[4] = {0, 0, 0, 0};
            int ctl_ok = 0;
            for (int tries = 0; tries < 64; tries++) {
                const uint32_t s0 = __atomic_load_n(&android_ctl_rstick_seq, __ATOMIC_ACQUIRE);
                if (s0 & 1u) continue;
                cs[2] = __atomic_load_n(&android_ctl_rstick[0], __ATOMIC_RELAXED);
                cs[3] = __atomic_load_n(&android_ctl_rstick[1], __ATOMIC_RELAXED);
                __atomic_thread_fence(__ATOMIC_ACQUIRE);
                if (__atomic_load_n(&android_ctl_rstick_seq, __ATOMIC_RELAXED) == s0) {
                    ctl_ok = 1;
                    break;
                }
            }
            if (ctl_ok) {
                if (HOS_SETTING(invert_camera_x, 0)) cs[2] = -cs[2];
                if (HOS_SETTING(invert_camera_y, 0)) cs[3] = -cs[3];
                stick_max(stick, cs);
            }
        }
    }
    binds_load();   /* (the keys: key_default's, or longshot_options.ini's; the mouse's buttons once its capture is known) */
    for (int i = 0; i < HOS_SW_N; i++)
        if (bound_down(i, 0)) *buttons |= 1ULL << i, down |= 1ULL << i;
    /* (a button or a key counts as the player's input when it goes down, not at every read while it stays down: held, as
       ZL is for the clayflute's song sheet, it kept the game menus' cursor hidden, which the mouse shows by moving: Claysong
       #1253) */
    static uint64_t down_was;
    if (down & ~down_was) player_used();
    down_was = down;
    int32_t mouse[4] = {0};
    /* the mouse's motion: the camera itself (mouse_native.c) with the menu's Mouse camera on Native, else the right
       stick; also the stick while the game does not give the camera free control (a menu, a lock-on, the pause menu,
       other cameras: mouse_native.c) and while a button it takes the stick for is held: ZR (the bow's aim), L (the
       item wheel) or R, where the mouse points as it does in As the stick */
    const int mode = HOS_SETTING(mouse_camera, 0);   /* (2: Off, the mouse never captured) */
    /* (claysong) The Deck's built-in controls expose a mouse as well as a pad, and Steam's Desktop layout drives it
       with their right stick too, so while those controls give gameplay input the mouse's motion must steer nothing:
       Native's camera hook is not asked for, and the stick path's motion is dropped below. The mouse is still taken
       in (mouse_stick) so its pointer stays held at the center and never flies across the window. */
    const int native = mode == 1 && !deck_builtin_input;
    int hos_mouse_native(void);
    void hos_mouse_native_free(int free);
    const uint64_t game_stick = (1ULL << B_ZR) | (1ULL << B_L) | (1ULL << B_R);
    int captured = 0, as_stick = mode == 0 || deck_builtin_input;
    if (native) {
        mouse_setup();
        mouse_sens_keys();
        hos_mouse_native_free(!((*buttons | *taps | toggles.latched) & game_stick));
        captured = hos_mouse_native();
        if (captured < 0) captured = 0, as_stick = 1;
    }
    if (as_stick) {
        captured = mouse_stick(&mouse[2], &mouse[3], (int)((*buttons | *taps | toggles.latched) >> B_L & 1));
        if (deck_builtin_input) mouse[2] = mouse[3] = 0;   /* (taken for the pointer's sake, never the camera's) */
        int hos_mouse_item_choice(void);
        if (hos_mouse_item_choice()) mouse[2] = mouse[3] = 0;   /* (the item carousel: the wheel's, not the motion's) */
        if (captured) stick_max(stick, mouse);
    }
    /* (the side buttons in the game's menus; not with Mouse camera Off, where no button of the mouse is a control) */
    int hos_mouse_in_game_menu(void);   /* display.c */
    const int menu_mouse = mode != 2 && hos_mouse_in_game_menu();
    /* (the Deck's built-in controls put gameplay actions on the mouse's buttons as well: in its desktop layout R2 is
       a left click and L2 a right one, and the pad's own buttons already carry those actions, so the mouse interface
       must not fire them too. Menus keep their pointer and clicks. Arm every read, so a button held while this
       applies is let go before counting again.) */
    mouse_buttons_arm(captured && !deck_builtin_input, menu_mouse);
    hud_shortcut(!hos_input_held(), captured || menu_mouse);
    captured |= menu_mouse;   /* (from here on: whether a mouse button can be a control; the armed ones are) */
    if (captured)
        for (int i = 0; i < HOS_SW_N; i++)
            if (bound_down(i, 1)) *buttons |= 1ULL << i;
    if (bound_down(HOS_KEY_SPRINT, captured)) sprint_now |= SPRINT_KEY, player_used();
    /* (the left stick's and the camera's keys: WASD and the arrows or IJKL by default; the movement keys tilt the stick
       less while Hero walks: game_walk_read) */
    const int walk = game_walk_read(bound_down(HOS_KEY_WALK, captured), !hos_input_held());
    int32_t move[2];
    game_walk_stick(bound_down(HOS_KEY_MOVE_RIGHT, captured) - bound_down(HOS_KEY_MOVE_LEFT, captured),
                    bound_down(HOS_KEY_MOVE_UP, captured) - bound_down(HOS_KEY_MOVE_DOWN, captured), walk, move);
    const int cx = bound_down(HOS_KEY_CAM_RIGHT, captured) - bound_down(HOS_KEY_CAM_LEFT, captured),
              cy = bound_down(HOS_KEY_CAM_UP, captured) - bound_down(HOS_KEY_CAM_DOWN, captured);
    const int32_t keys[4] = {move[0], move[1], cx * 32767, cy * 32767};
    stick_max(stick, keys);
    if (keys[0] || keys[1] || keys[2] || keys[3]) player_used();
    /* (claysong, mouse_native.c) the keys and the pads are the right stick too: while they turn the camera, its angles are
       the native mouse's new start, so the two do not undo each other */
    hos_mouse_native_stick(stick[2] != 0 || stick[3] != 0);
done:
    return;   /* (the report still needs this snapshot for oc_pad_word) */
}

static void vibration_send(uint64_t handle, uint64_t value);
volatile int64_t hos_hid_last_read;
volatile uint64_t hos_hid_buttons;   /* (the buttons the game was last given: HidNpadButton bits) */

/* GetNpadStates(State* out, int count, unsigned int const& npadId): the latest state first */
static void npad_states(Ctx *c) {
    uint64_t out = ARG(0);
    /* (claysong) at most the 16 states a console keeps, all in guest memory: a count from the game's arguments wrote
       0x28 bytes a state past any buffer, and past the guest window */
    int count = (int)ARG(1) < 0 ? 0 : (int)ARG(1) > 16 ? 16 : (int)ARG(1);
    if (!hos_guest_range(out, (uint64_t)count * STATE_SIZE) || !hos_guest_range(ARG(2), 4)) {
        RET(0);
        return;
    }
    uint32_t id = G32(ARG(2));
    uint64_t buttons = 0, taps = 0;
    int32_t stick[4] = {0};
    int connected = id == NPAD_NO1;
    {
        static int64_t last_read;
        static uint32_t seen_ids[16];
        static int nseen;
        const int64_t now = hos_now_ns();
        if (connected && last_read && now - last_read > 2000000000LL)
            hos_log("hid: the game read no controller for %.1f s (lr %#llx)", (now - last_read) / 1e9,
                    (unsigned long long)c->x[30]);
        if (connected) last_read = hos_hid_last_read = now;
        void hos_prompts_live(void);   /* (claysong, prompts.c: a new face or new controls shown at once) */
        if (connected) hos_prompts_live();
        int known = 0;
        for (int i = 0; i < nseen; i++) known |= seen_ids[i] == id;
        if (!known && nseen < 16) {
            seen_ids[nseen++] = id;
            hos_log("hid: the game reads npad %#x (%s, lr %#llx)", id, connected ? "No.1" : "not connected",
                    (unsigned long long)c->x[30]);
        }
    }
    /* (claysong, issue 1113) HOS_INPUT_PLAY: a recording's read is the recording's alone (host/input_movie.c): none of the
       merge below runs, so neither the player's devices, the script, the bridge nor the toggles reach the game.
       HOS_INPUT_RECORD: a game frame has one pad, its first read's (its later reads are given the same: an input that
       changed between two reads of a frame reached the game's jobs or not as their race went) */
    int hos_input_movie_begin(MoviePad *given);
    void hos_input_movie_end(const MoviePad *p);
    MoviePad given;
    const int played = connected && hos_input_movie_begin(&given);
    uint64_t axes = 0, flight = 0;   /* (the free camera and flight cheats' inputs, taken from the sticks) */
    int height = 0;
    if (connected && played) {   /* (a recording given to the game, or a recorded frame's later read: the pads still read for
                                    the Insert menu (hos_pad_raw), not the game's input; behind other windows only as the
                                    player's Controller in background row lets them) */
        static const char *env;
        static int looked;
        if (!looked) looked = 1, env = getenv("HOS_INPUT_BACKGROUND");
        if (game_in_front() || pads_in_background(env, PADS_IN_BACKGROUND_SETTING)) {
            uint64_t menu_buttons = 0;
            int32_t menu_stick[4] = {0, 0, 0, 0};
            pads_read(&menu_buttons, menu_stick, NULL);
        }
    }
    if (connected && !played) {
        read_input(&buttons, &taps, stick);
        const int sprint_enabled = sprint_frame;
        const int synthetic_sprint = buttons >> B_SPRINT & 1;
        buttons &= ~(1ULL << B_SPRINT);
        hos_hid_buttons = buttons;   /* (cheats.c: the cheats' button conditions) */
        stick_witness(buttons, stick);
        const int menu_open = hos_input_held();
        const uint64_t enabled = hos_hold_toggles(game_settings()) &
                                 ~((1ULL << B_PLUS) | (1ULL << B_MINUS));
        const int pads_behind = pads_in_background(getenv("HOS_INPUT_BACKGROUND"), PADS_IN_BACKGROUND_SETTING);
        const int reset = InterlockedExchange(&toggle_reset, 0) || menu_open || (enabled && !(sprint_excluded ? game_in_front() : input_in_front) &&
                          !pads_behind);
        /* Pause/map must release shield/aim before the game's menu reads input. */
        const uint64_t pause = buttons & ~toggles.previous & ((1ULL << B_PLUS) | (1ULL << B_MINUS));
        buttons = hold_toggle_apply(&toggles, buttons, enabled, reset || pause) | taps;
        const int free_camera = free_camera_on();
        const int flying = flight_jump_shortcut(&buttons, flight_mode(), menu_open, free_camera);
        if (free_camera && !menu_open) {
            for (int i = 0; i < 4; i++) axes |= (uint64_t)(uint16_t)stick[i] << (16 * i);
            height = (int)(buttons >> B_R & 1) - (int)(buttons >> B_L & 1);
            memset(stick, 0, sizeof stick);
            buttons &= ~((1ULL << B_L) | (1ULL << B_R));
        } else if (flying && !menu_open) {
            const uint64_t climb = (1ULL << B_B) | (1ULL << B_R);
            const int vertical = !!(buttons & climb) - (int)(buttons >> B_L & 1);
            flight = (uint16_t)stick[0] | (uint64_t)(uint16_t)stick[1] << 16 |
                     (uint64_t)(uint16_t)vertical << 32;
            stick[0] = stick[1] = 0;
            buttons &= ~(climb | (1ULL << B_L));
        }
        __atomic_store_n(&flight_input, flight, __ATOMIC_RELAXED);
        const int steered = abs(stick[0]) > 4096 || abs(stick[1]) > 4096;
        __atomic_store_n(&move_stick_held, steered, __ATOMIC_RELAXED);
        /* Sprint (the Controls page's line; the Controls tab's Sprint row on gives it Shift and the left stick's press):
           game/mods/sprint-walk, the game's dash input while Sprint's key or button is held, or from a press to the next with
           its Toggle (the Controls page, on by default). The Toggle's sprint is Hero's state's to end, not the buttons'
           toggles': opening Insert or the game's pause and the focus lost hold it as it is (away), and only the row turned
           off or the bindings laid out again end it here. The row off (the default): its key and button do nothing */
        const int sprint_toggle = sprint_enabled && sprint_toggle_frame;
        const int sprint_front = sprint_excluded ? game_in_front() : input_in_front;
        const int sprint_reset = InterlockedExchange(&sprint_reset_pending, 0);
        /* (away: the player's input does not reach the game, Insert open or the focus lost with no pads behind other
           windows; a test run's own input, which keeps the player out, reaches it behind them) */
        const int sprint_away = menu_open || (!sprint_excluded && !sprint_front && !pads_behind);
        const int sprint_down = (sprint_enabled ? sprint_now : 0) | (sprint_enabled && synthetic_sprint ? SPRINT_KEY : 0);
        /* (the clayflute's note wait, as oc_notes left it this read: Sprint holds nothing there) */
        const int sprint_blocked = (menu_open || game_note_wait() == 1 || (sprint_excluded && !synthetic_sprint) ? SPRINT_BLOCKED : 0) |
                                   (sprint_toggle && sprint_away ? SPRINT_AWAY : 0) | (pause ? SPRINT_PAUSE : 0);
        buttons = hos_sprint_input(buttons, sprint_enabled, sprint_down & (SPRINT_KEY | SPRINT_PAD),
                                   (sprint_down & SPRINT_L3) && !(sprint_down & SPRINT_KEY), sprint_toggle, sprint_reset,
                                   sprint_blocked);
        __atomic_store_n(&free_camera_axes, axes, __ATOMIC_RELAXED);
        __atomic_store_n(&free_camera_height, height, __ATOMIC_RELAXED);
    }
    uint64_t hos_title_input(uint64_t buttons);   /* totk_title.c: the title menu's credits entries */
    if (connected && !played) buttons = hos_title_input(buttons);
    uint64_t hos_frame_step_buttons(uint64_t buttons);   /* nn_vi.c: the frame step of the wheel and quick menus */
    if (connected && !played) buttons = hos_frame_step_buttons(buttons);
    /* (the mods' controller, host/pad_mods.c: the player's read recorded, then the mods' filters, consumed buttons and
       presses; with no mod using input, one relaxed load) */
    hos_pad_hook(connected, &buttons, stick);
    /* (no stick direction bits 16-23 in the state: the game's own controllers take bits 16-19 as the D-pad, so the left
       stick pushed forward, bit 17, held one and A pressed while running forward did not roll. They work out the
       sticks' directions from the axes themselves) */
    /* (what the game is given: recorded here, or the recording's; HOS_INPUT_RECORD / HOS_INPUT_PLAY) */
    uint64_t word = played ? 0 : oc_pad_word(buttons);   /* (while the game waits for a note button, the five are the controls: oc_notes) */
    if (played) {   /* (the frame's pad, with the cheats' inputs as it had them) */
        word = given.bits;
        memcpy(stick, given.stick, sizeof given.stick);
        __atomic_store_n(&flight_input, given.flight, __ATOMIC_RELAXED);
        __atomic_store_n(&move_stick_held, abs(stick[0]) > 4096 || abs(stick[1]) > 4096, __ATOMIC_RELAXED);
        __atomic_store_n(&free_camera_axes, given.axes, __ATOMIC_RELAXED);
        __atomic_store_n(&free_camera_height, given.height, __ATOMIC_RELAXED);
    } else if (connected) {
        const MoviePad pad = {word, {stick[0], stick[1], stick[2], stick[3]}, flight, axes, height};
        hos_input_movie_end(&pad);   /* (recording: the frame's pad) */
    }
    if (connected) oc_track(word);   /* (the note buttons of the try, for the songs: game-core's clayflute) */
    game_menu_input(word);
    int64_t s = ++sampling;
    for (int i = 0; i < count; i++) {
        uint64_t e = out + (uint64_t)i * STATE_SIZE;
        memset(GP(e), 0, STATE_SIZE);
        G64(e) = (uint64_t)(s - i);
        G64(e + 8) = word;
        memcpy(GP(e + 16), stick, 16);
        G32(e + 32) = connected ? ATTR_CONNECTED : 0;
    }
    if (connected) input_snapshot_active = 0;
    RET(count);
}
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_16NpadFullKeyStateEiRKj) { npad_states(c); }
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_17NpadHandheldStateEiRKj) { npad_states(c); }
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_16NpadJoyDualStateEiRKj) { npad_states(c); }
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_16NpadJoyLeftStateEiRKj) { npad_states(c); }
HLE(_ZN2nn3hid13GetNpadStatesEPNS0_17NpadJoyRightStateEiRKj) { npad_states(c); }
/* GetNpadStyleSet(unsigned int const&) -> BitFlagSet<32, NpadStyleTag> */
HLE(_ZN2nn3hid15GetNpadStyleSetERKj) { RET(G32(ARG(0)) == NPAD_NO1 ? STYLE_FULLKEY : 0); }

HLE(_ZN2nn3hid14InitializeNpadEv) {}
HLE(_ZN2nn3hid18InitializeKeyboardEv) {}
HLE(_ZN2nn3hid15InitializeMouseEv) {}
HLE(_ZN2nn3hid14DisconnectNpadERKj) {}
HLE(_ZN2nn3hid18SetNpadJoyHoldTypeENS0_15NpadJoyHoldTypeE) {}
HLE(_ZN2nn3hid22SetSupportedNpadIdTypeEPKjm) {}
HLE(_ZN2nn3hid24SetSupportedNpadStyleSetENS_4util10BitFlagSetILi32ENS0_12NpadStyleTagEEE) {}
HLE(_ZN2nn3hid18StartSixAxisSensorERKNS0_19SixAxisSensorHandleE) {}

/* ShowControllerSupport(ControllerSupportResultInfo*, ControllerSupportArg const&) -> Result: one player, No.1 */
HLE(_ZN2nn3hid21ShowControllerSupportEPNS0_27ControllerSupportResultInfoERKNS0_20ControllerSupportArgE) {
    memset(GP(ARG(0)), 0, 8);
    *(uint8_t *)GP(ARG(0)) = 1;
    G32(ARG(0) + 4) = NPAD_NO1;
    RET(0);
}

/* Handles: six-axis ones are opaque u32s; a vibration handle is {u8 style type (3 = full key), u8 npad id, u8 device
   index (0 left, 1 right), u8 reserved}, which the SDK's vibration classes read. Vibration goes nowhere yet. */
HLE(_ZN2nn3hid23GetSixAxisSensorHandlesEPNS0_19SixAxisSensorHandleEiRKjNS_4util10BitFlagSetILi32ENS0_12NpadStyleTagEEE) {
    /* (claysong) the game asks for two (a Joy-Con pair) but runs its motion path only when three come back: at two its
       third source (the console's own, through JCMS) stays dead, and that branch is what marks motion active for the
       aim. The count says three; only the handles asked for are written, so a caller's array
       sized for two is never written past (the handles are opaque: GetSixAxisSensorStates does not read them). */
    const int asked = (int)ARG(1) < 0 ? 0 : (int)ARG(1) > 16 ? 16 : (int)ARG(1);
    static int logged;
    if (!logged) logged = 1, hos_log("hid: six-axis handles: %d asked for, %d reported", asked, asked < 3 ? 3 : asked);
    for (int i = 0; i < asked; i++) G32(ARG(0) + 4 * (uint64_t)i) = 0x100u + (uint32_t)i;
    RET(asked < 3 ? 3 : asked);
}
/* SixAxisSensorState, 0x60 bytes: {i64 delta time (ns), i64 sampling number, f32 acceleration[3] (G), angular velocity[3]
   (revolutions a second), angle[3] (revolutions), direction[3][3], u32 attributes (1 connected), pad}. Newest first.
   (claysong) With Motion controls on and a pad with a gyroscope (host/pad_sdl.c), the state the game aims with
   (host/hos_motion.h: the full state, as the console and Eden build it); else a pad lying still. */
HLE(_ZN2nn3hid22GetSixAxisSensorStatesEPNS0_18SixAxisSensorStateEiRKNS0_19SixAxisSensorHandleE) {
    /* (the sampling number goes up once per reading, as the hardware's does: while live it is the readings' own count,
       moved on past the last number handed out; each entry is its own reading, with the time since the one before) */
    static int64_t six_sampling, six_base;
    static int was_live;
    const uint64_t out = ARG(0);
    int count = (int)ARG(1) < 1 ? 0 : (int)ARG(1) > HOS_MOTION_HISTORY ? HOS_MOTION_HISTORY : (int)ARG(1);
    if (!hos_guest_range(out, (uint64_t)count * 0x60)) count = 0;   /* (claysong: the states in guest memory, or none) */
    static const float at_rest[18] = {0, 0, -1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1};
    int hos_sdl_motion_history(HosMotionSample *out, int max);   /* pad_sdl.c */
    HosMotionSample h[HOS_MOTION_HISTORY];
    static const char *background_env;
    static int background_looked;
    if (!background_looked) background_looked = 1, background_env = getenv("HOS_INPUT_BACKGROUND");
    int hos_input_movie_active(void);
    int hos_input_movie_playing(void);
    int hos_input_movie_gyro(MovieMotion *h, int max, int live);
    const int counts = motion_counts(game_in_front(), background_env, PADS_IN_BACKGROUND_SETTING) && !hos_input_movie_playing();
    int live = count && counts ? hos_sdl_motion_history(h, count) : 0;
    if (!live && count && counts) live = android_motion_history(h, count);
    if (hos_input_movie_active()) {   /* (HOS_INPUT_RECORD / HOS_INPUT_PLAY: the readings handed out, recorded, or the recording's) */
        MovieMotion mm[HOS_MOTION_HISTORY];
        for (int i = 0; i < live; i++) {
            mm[i].n = h[i].n, mm[i].dt = h[i].dt_ns;
            memcpy(mm[i].v, &h[i].st, sizeof mm[i].v);
        }
        const int was = live;
        live = hos_input_movie_gyro(mm, count, live);
        if (live != was || hos_input_movie_playing())
            for (int i = 0; i < live; i++) {
                h[i].n = mm[i].n, h[i].dt_ns = mm[i].dt;
                memcpy(&h[i].st, mm[i].v, sizeof mm[i].v);
            }
    }
    /* (each switch between live and at rest moves the numbers a whole history past the last ones given out, so no entry
       of one ever has a number an entry of the other had) */
    if (live) {
        if (!was_live || six_base + h[0].n < six_sampling) six_base = six_sampling + HOS_MOTION_HISTORY - h[0].n;
        six_sampling = six_base + h[0].n;
    } else {
        six_sampling += was_live ? HOS_MOTION_HISTORY : 1;
    }
    was_live = live > 0;
    const int n = live ? live : count;
    for (int i = 0; i < n; i++) {
        const uint64_t e = out + (uint64_t)i * 0x60;
        float v[18];
        memset(GP(e), 0, 0x60);
        if (live) {
            const HosMotionState *m = &h[i].st;
            memcpy(v, m->accel, 12), memcpy(v + 3, m->gyro, 12), memcpy(v + 6, m->rotation, 12), memcpy(v + 9, m->direction, 36);
            G64(e) = (uint64_t)(h[i].dt_ns > 0 ? h[i].dt_ns : 5000000);
            G64(e + 8) = (uint64_t)(six_base + h[i].n);
        } else {
            memcpy(v, at_rest, sizeof v);
            G64(e) = 5000000;
            G64(e + 8) = (uint64_t)(six_sampling - i);
        }
        memcpy(GP(e + 0x10), v, sizeof v);
        G32(e + 0x58) = 1;
    }
    RET(n);
}
/* (claysong) The mods' pad state's gyro (game_host.h): the newest live reading, by the rule GetSixAxisSensorStates hands
   it out with (Motion controls on, a pad with a gyroscope, its motion counting now); an input recording's is not
   looked at, as the mods see the player's controller, not a replay's */
int hos_pad_motion(float accel[3], float gyro[3]) {
    int hos_sdl_motion_history(HosMotionSample *out, int max);   /* pad_sdl.c */
    HosMotionSample h;
    if (!motion_counts(game_in_front(), getenv("HOS_INPUT_BACKGROUND"), PADS_IN_BACKGROUND_SETTING))
        return 0;
    if (hos_sdl_motion_history(&h, 1) != 1 && android_motion_history(&h, 1) != 1)
        return 0;
    memcpy(accel, h.st.accel, sizeof h.st.accel);
    memcpy(gyro, h.st.gyro, sizeof h.st.gyro);
    return 1;
}
HLE(_ZN2nn3hid25GetVibrationDeviceHandlesEPNS0_21VibrationDeviceHandleEiRKjNS_4util10BitFlagSetILi32ENS0_12NpadStyleTagEEE) {
    int n = (int)ARG(1) < 2 ? (int)ARG(1) : 2;
    for (int i = 0; i < n; i++) G32(ARG(0) + 4 * (uint64_t)i) = 3u | (G32(ARG(2)) & 0xFF) << 8 | (uint32_t)i << 16;
    RET(n);
}
HLE(_ZN2nn3hid25InitializeVibrationDeviceERKNS0_21VibrationDeviceHandleE) {}
HLE(_ZN2nn3hid18SendVibrationValueERKNS0_21VibrationDeviceHandleERKNS0_14VibrationValueE) { vibration_send(ARG(0), ARG(1)); }

/* nn::hid::detail vibration: what the SDK's own classes (VibrationNode, VibrationTarget, VibrationPlayer) call; on
   hardware each is an IPC to hid. A device is an LRA on its side of the controller, always mounted and permitted. */
/* A vibration value for one of the two motors of the pad (handle +2 = device index): the pads that rumble (SDL) get
   the stronger of the two sides' heavy and light motor strengths. (the game sends both sides the same values.) */
/* An HD rumble amplitude is not a motor's: the game asks for 0.02-0.06 for most effects, a few percent of a DualSense's or an
   Xbox pad's motor, nothing you feel. Eden's SDL driver's mapping (Eglantine src/input_common/drivers/sdl_driver.cpp, GPL-3.0):
   (a + a^0.35) / 2, then less for higher frequencies, to give some feel of them */
static float rumble_motor(float amp, float freq, float start, float width) {
    if (amp <= 0.0f) return 0.0f;
    float scale = 1.0f;
    if (freq > start) {
        scale = 1.0f - (freq - start) / width;
        if (scale < 0.3f) scale = 0.3f;
    }
    const float boosted = (amp + powf(amp, 0.35f)) * 0.5f;
    return boosted * scale > 1.0f ? 1.0f : boosted * scale;
}
/* How much of a band at this frequency the heavy (low-frequency) motor plays, 0 to 1; the light motor plays the rest.
   The Switch's HD rumble bands overlap (low about 41-626 Hz, high about 82-1253 Hz, 160 and 320 Hz by default; the game asks
   for about 100-130 Hz low and 250-300 Hz high), so the band a value came in says less than its frequency: up to 160 Hz
   is all heavy, from 200 Hz all light, and between them a crossfade on a log scale (log2(1.25), about a third of an
   octave). The defaults and what the game sends land on the same motors as before, with room below the game's high band; a high
   band played low reaches the heavy motor, a low band played high the light one. */
#define RUMBLE_HEAVY_TOP 160.0f
#define RUMBLE_LIGHT_BOTTOM 200.0f
static float rumble_heavy_share(float freq) {
    if (!(freq > RUMBLE_HEAVY_TOP)) return 1.0f;   /* (also a NaN or a 0 Hz value: the heavy motor, as the low band went) */
    if (freq >= RUMBLE_LIGHT_BOTTOM) return 0.0f;
    const float s = 1.0f - log2f(freq / RUMBLE_HEAVY_TOP) / log2f(RUMBLE_LIGHT_BOTTOM / RUMBLE_HEAVY_TOP);
    return s < 0.0f ? 0.0f : s > 1.0f ? 1.0f : s;   /* (rounding: sqrtf below takes 1 - s) */
}
/* One VibrationValue {amp_low, freq_low, amp_high, freq_high} -> the motors' strengths, 0 to 1: motor[0] heavy, motor[1]
   light. Each band keeps its strength (rumble_motor, with its band's falloff) and is split between the motors by its
   frequency with constant power (sqrt of the shares), so a band in the crossfade is not felt weaker; each motor takes
   the stronger of the two bands' parts. */
static void rumble_map(const float v[4], float motor[2]) {
    const float low = rumble_motor(v[0], v[1], 140.0f, 400.0f), high = rumble_motor(v[2], v[3], 200.0f, 700.0f);
    const float lh = rumble_heavy_share(v[1]), hh = rumble_heavy_share(v[3]);
    const float heavy[2] = {low * sqrtf(lh), high * sqrtf(hh)}, light[2] = {low * sqrtf(1.0f - lh), high * sqrtf(1.0f - hh)};
    motor[0] = heavy[0] > heavy[1] ? heavy[0] : heavy[1];
    motor[1] = light[0] > light[1] ? light[0] : light[1];
}
static SRWLOCK vibration_send_lock = SRWLOCK_INIT;
static volatile LONG vibration_permitted = 1;
static float vibration_amp[2][2];
static int vibration_last_nonzero[2];
typedef void (*HosAndroidRumbleCb)(int pad_index, float low, float high, int duration_ms);
static HosAndroidRumbleCb android_rumble_cb;

void hos_android_set_rumble_cb(HosAndroidRumbleCb cb) {
    __atomic_store_n(&android_rumble_cb, cb, __ATOMIC_RELEASE);
}

static int vibration_disable_flag = -1;
int hos_vibration_disable_get(void) {
    int v = __atomic_load_n(&vibration_disable_flag, __ATOMIC_RELAXED);
    if (v < 0) {
        const char *e = getenv("HOS_VIBRATION_DISABLE");
        v = (e && *e && atoi(e) != 0) ? 1 : 0;
        __atomic_store_n(&vibration_disable_flag, v, __ATOMIC_RELAXED);
    }
    return v;
}
int hos_vibration_disable_set(int val) {
    const int v = val ? 1 : 0;
    __atomic_store_n(&vibration_disable_flag, v, __ATOMIC_RELAXED);
    return v;
}

static int vibration_dedup_flag = -1;
int hos_vibration_dedup_get(void) {
    int v = __atomic_load_n(&vibration_dedup_flag, __ATOMIC_RELAXED);
    if (v < 0) {
        const char *e = getenv("HOS_VIBRATION_DEDUP");
        v = (e && *e && atoi(e) != 0) ? 1 : 0;
        __atomic_store_n(&vibration_dedup_flag, v, __ATOMIC_RELAXED);
    }
    return v;
}
int hos_vibration_dedup_set(int val) {
    const int v = val ? 1 : 0;
    __atomic_store_n(&vibration_dedup_flag, v, __ATOMIC_RELAXED);
    return v;
}

static void vibration_send(uint64_t handle, uint64_t value) {
    if (hos_vibration_disable_get()) return;
    float v[4];
    memcpy(v, GP(value), sizeof v);
    const int dev = (G32(handle) >> 16) & 1;
    if (hos_vibration_dedup_get() && v[0] <= 0.0f && v[2] <= 0.0f &&
        __atomic_load_n(&vibration_last_nonzero[dev], __ATOMIC_ACQUIRE) == 0)
        return;
    AcquireSRWLockExclusive(&vibration_send_lock);
    if (!vibration_permitted) {
        ReleaseSRWLockExclusive(&vibration_send_lock);
        return;
    }
    rumble_map(v, vibration_amp[dev]);
    const int dev_nz = (vibration_amp[dev][0] > 0.0f || vibration_amp[dev][1] > 0.0f);
    __atomic_store_n(&vibration_last_nonzero[dev], dev_nz, __ATOMIC_RELEASE);
    {   /* (claysong) what the game asks for: the first values, then a count now and then */
        static long long n, strong;
        static float peak;
        if (v[0] > peak) peak = v[0];
        if (v[2] > peak) peak = v[2];
        if ((v[0] > 0.01f || v[2] > 0.01f) && strong++ < 6)
            hos_log("hid: vibration #%lld: handle %08x, low %.2f @ %.0f Hz, high %.2f @ %.0f Hz", n, G32(handle), v[0], v[1], v[2], v[3]);
        if ((++n & 4095) == 0) hos_log("hid: %lld vibration values, strongest %.2f since the last count", n, peak), peak = 0;
    }
    void hos_sdl_rumble_hd(int side, const float value[4]);   /* pad_sdl.c: the value as it is, for HD rumble */
    hos_sdl_rumble_hd(dev, v);
    /* (claysong) the same four values, as they are, to RenHDrum's backends (host/rumble_renhdrum.c): they keep the
       bands apart, which rumble_map above has just flattened for the motors */
    void rh_push(int side, const float value[4]);
    rh_push(dev, v);
    const float low = fmaxf(vibration_amp[0][0], vibration_amp[1][0]);
    const float high = fmaxf(vibration_amp[0][1], vibration_amp[1][1]);
    void hos_sdl_rumble(float low, float high);   /* pad_sdl.c */
    hos_sdl_rumble(low, high);
    ReleaseSRWLockExclusive(&vibration_send_lock);
    HosAndroidRumbleCb rcb = __atomic_load_n(&android_rumble_cb, __ATOMIC_ACQUIRE);
    if (rcb) rcb(0, low, high, (low > 0.001f || high > 0.001f) ? 80 : 0);
}
static void vibration_value_idle(uint64_t v) {   /* VibrationValue {f32 amp_low, freq_low, amp_high, freq_high} */
    float idle[4] = {0.0f, 160.0f, 0.0f, 320.0f};
    memcpy(GP(v), idle, sizeof idle);
}
HLE(_ZN2nn3hid6detail15PermitVibrationEb) {
    const int permit = (ARG(0) & 1) != 0;
    AcquireSRWLockExclusive(&vibration_send_lock);
    if (!permit) {
        const float idle[4] = {0.0f, 160.0f, 0.0f, 320.0f};
        void hos_sdl_rumble(float low, float high);
        void hos_sdl_rumble_hd(int side, const float value[4]);
        void rh_push(int side, const float value[4]);
        memset(vibration_amp, 0, sizeof vibration_amp);
        __atomic_store_n(&vibration_last_nonzero[0], 0, __ATOMIC_RELEASE);
        __atomic_store_n(&vibration_last_nonzero[1], 0, __ATOMIC_RELEASE);
        hos_sdl_rumble(0, 0);
        for (int side = 0; side < 2; side++) {
            hos_sdl_rumble_hd(side, idle);
            rh_push(side, idle);
        }
    }
    InterlockedExchange(&vibration_permitted, permit);
    ReleaseSRWLockExclusive(&vibration_send_lock);
    if (!permit) {
        HosAndroidRumbleCb rcb = __atomic_load_n(&android_rumble_cb, __ATOMIC_ACQUIRE);
        if (rcb) rcb(0, 0.0f, 0.0f, 0);
    }
    RET(0);
}
HLE(_ZN2nn3hid6detail20IsVibrationPermittedEPb) {
    *(uint8_t *)GP(ARG(0)) = hos_vibration_disable_get() ? 0 : (uint8_t)InterlockedCompareExchange(&vibration_permitted, 0, 0);
    RET(0);
}
HLE(_ZN2nn3hid29IsOunceVibrationDeviceMountedERKNS0_21VibrationDeviceHandleE) { RET(1); }
HLE(_ZN2nn3hid6detail29IsOunceVibrationDeviceMountedEPbRKNS0_21VibrationDeviceHandleE) {
    *(uint8_t *)GP(ARG(0)) = 1;
    RET(0);
}
HLE(_ZN2nn3hid6detail27BeginPermitVibrationSessionEv) { RET(0); }
HLE(_ZN2nn3hid6detail25EndPermitVibrationSessionEv) { RET(0); }
HLE(_ZN2nn3hid6detail25InitializeVibrationDeviceERKNS0_21VibrationDeviceHandleE) { RET(0); }
/* GetVibrationDeviceInfo(VibrationDeviceInfo* {u32 type; u32 position}, handle const&): LRA (1), left 1 / right 2 */
HLE(_ZN2nn3hid6detail22GetVibrationDeviceInfoEPNS0_19VibrationDeviceInfoERKNS0_21VibrationDeviceHandleE) {
    G32(ARG(0)) = 1;
    G32(ARG(0) + 4) = ((G32(ARG(1)) >> 16) & 1) + 1;
    RET(0);
}
HLE(_ZN2nn3hid6detail18SendVibrationValueERKNS0_21VibrationDeviceHandleERKNS0_14VibrationValueE) {
    vibration_send(ARG(0), ARG(1));
    RET(0);
}
HLE(_ZN2nn3hid6detail19SendVibrationValuesEPKNS0_21VibrationDeviceHandleEPKNS0_14VibrationValueEi) {
    for (int i = 0; i < (int)ARG(2) && i < 8; i++) vibration_send(ARG(0) + 4 * (uint64_t)i, ARG(1) + 16 * (uint64_t)i);
    RET(0);
}
HLE(_ZN2nn3hid6detail23GetActualVibrationValueEPNS0_14VibrationValueERKNS0_21VibrationDeviceHandleE) {
    vibration_value_idle(ARG(0));
    RET(0);
}
HLE(_ZN2nn3hid6detail25SendVibrationGcErmCommandERKNS0_21VibrationDeviceHandleERKNS0_21VibrationGcErmCommandE) { RET(0); }
HLE(_ZN2nn3hid6detail30GetActualVibrationGcErmCommandEPNS0_21VibrationGcErmCommandERKNS0_21VibrationDeviceHandleE) {
    G32(ARG(0)) = 0;   /* Stop */
    RET(0);
}
HLE(_ZN2nn3hid6detail24IsVibrationDeviceMountedEPbRKNS0_21VibrationDeviceHandleE) { *(uint8_t *)GP(ARG(0)) = 1; RET(0); }
HLE(_ZN2nn3hid6detail21EnqueueVibrationValueERKNS0_21VibrationDeviceHandleERKNS0_14VibrationValueE) {
    vibration_send(ARG(0), ARG(1));
    RET(0);
}
HLE(_ZN2nn3hid6detail28FlushEnqueuedVibrationValuesEv) { RET(0); }

/* ---- (mkw-recomp) the touch screen: none touched. GetTouchScreenStates<16>(TouchScreenState<16>*, int count) ->
   states written: one, with no touches (the lifted SDK version read the touch screen's shared memory, which this
   runtime does not have). TouchScreenState<16>: {s64 sampling number, s32 count, s32 reserved, TouchState[16]}. */
HLE(_ZN2nn3hid21InitializeTouchScreenEv) {}
HLE(_ZN2nn3hid20GetTouchScreenStatesILm16EEEiPNS0_16TouchScreenStateIXT_EEEi) {
    static volatile LONG64 sampling;
    if ((int)ARG(1) < 1) { RET(0); return; }
    memset(GP(ARG(0)), 0, 16 + 16 * 0x28);
    G64(ARG(0)) = (uint64_t)InterlockedIncrement64(&sampling);
    RET(1);
}
