"""On Linux a key pressed in the game's window reaches the Insert menu's key press queue (MkwVkHost.take_key_press).

The renderer reads single key presses from the host's queue (host/rx_backend.c hos_vk_note_key_press and
hos_vk_take_key_press): the menu's own keys, and whatever else asks the host for one press of a key. On Windows the
window procedure (host/display.c WM_KEYDOWN) notes each press; on Linux nothing did, and the queue was left out of the
host's table, so take_key_press was NULL there. This check compiles, as Linux builds them:

- the queue, cut out of host/rx_backend.c, and what it gives the renderer as take_key_press;
- the keys' part of host/posix/display_sdl.c (SDL's scancodes as Windows' virtual keys), and the event loop's key-down
  case as it is, with stand-ins for the window's other state;

then feeds the key-down case SDL key events and asks the queue for them: a press is taken once; a key held (SDL's
repeats) is not pressed again; a letter, an arrow, Enter and Esc come as their virtual keys, Shift as VK_SHIFT; a key
pressed with Alt (Alt+Enter is fullscreen) is not a press, as on Windows (WM_SYSKEYDOWN); a key the control bridge
pushed (its event marked, HosSdlEvent.bridge) is the bridge's press, which the menu counts with the window unfocused
(gpu/vk/vk_api.h mkw_vk_key_press_counts), while a real one there it does not. No window, SDL or game.

    python -I -B tests/test_key_press_queue.py [--cc gcc]
"""
import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import between  # noqa: E402

RUN_ALL_ARGS = ["--cc", "{cc}"]
RUN_ALL_SKIP = {"windows": "host/posix/display_sdl.c and its windows.h are Linux's; Windows' WM_KEYDOWN is display.c's"}

ROOT = Path(__file__).resolve().parents[1]

FIXTURE = r'''#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <windows.h>
#include "host/hos_sdl.h"
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); exit(1); } } while (0)

/* ---- gpu/vk/vk_api.h: what take_key_press gives, and whether the menu counts a press ---- */
@API@

/* ---- host/rx_backend.c: the key press queue, as Linux compiles it ---- */
@QUEUE@

/* ---- host/posix/display_sdl.c: the window's state the key-down case reads, stood in for ---- */
volatile uint8_t hos_posix_keys[256];
volatile int hos_posix_window[4] = {1};
volatile int hos_posix_bridge_held;   /* (a key the control bridge holds: none here) */
const uint8_t *hos_sdl_keys(int *n) { *n = 0; return NULL; }   /* (no key held: the presses come from the events) */
uint32_t hos_sdl_mouse_buttons(void) { return 0; }
static volatile LONG mouse_captured;
static int menu_open, esc_had_capture, fullscreen, fullscreen_set;
static void mouse_capture(int on) { mouse_captured = on; }
static void set_fullscreen(int on) { fullscreen = on, fullscreen_set++; }
static int hos_text_focus(void) { return 0; }
static void text_key(const HosSdlEvent *e) { (void)e; }
static void hos_log(const char *fmt, ...) { (void)fmt; }   /* (the keys' part logs the bridge's presses: no log here) */
/* (host/nn_hid.c's keyboard policy, #152: the keyboard counts here, On) */
int hos_keyboard_counts(int key) { (void)key; return 1; }
void hos_keyboard_note_dropped(void) {}

@KEYS@

static void key_event(int scancode, int repeat, int mod, int bridge) {
    HosSdlEvent e;
    memset(&e, 0, sizeof e);
    e.type = HOS_SDL_EV_KEY_DOWN, e.scancode = scancode, e.repeat = repeat, e.mod = (uint16_t)mod, e.bridge = bridge;
    switch (e.type) {
        @KEY_DOWN@
    }
}
static void key_down(int scancode, int repeat, int mod) { key_event(scancode, repeat, mod, 0); }

int main(void) {
    int (*take)(int) = host_take_key_press;
    CHECK(take != NULL);                        /* the renderer has the queue on Linux (MkwVkHost.take_key_press) */
    CHECK(!take(VK_INSERT));
    key_down(73, 0, 0);                         /* Insert */
    CHECK(take(VK_INSERT));                     /* one press... */
    CHECK(!take(VK_INSERT));                    /* ...taken once */
    key_down(73, 1, 0);                         /* SDL's repeat of a held key: no new press */
    CHECK(!take(VK_INSERT));
    key_down(81, 0, 0), key_down(81, 1, 0), key_down(81, 1, 0);   /* Down, held */
    CHECK(take(VK_DOWN) && !take(VK_DOWN));
    key_down(4, 0, 0);                          /* A */
    CHECK(take('A'));
    key_down(40, 0, 0), key_down(41, 0, 0);     /* Enter, Esc */
    CHECK(take(VK_RETURN) && take(VK_ESCAPE) && !esc_had_capture);   /* (the mouse was free: none to give back) */
    key_down(229, 0, 3);                        /* right Shift: VK_SHIFT, as Windows' WM_KEYDOWN gives it */
    CHECK(take(VK_SHIFT));
    key_down(40, 0, 0x100);                     /* Alt+Enter: fullscreen, not Enter (Windows: WM_SYSKEYDOWN) */
    CHECK(fullscreen_set == 1 && !take(VK_RETURN));
    /* the control bridge's key (hos_display_push_key: SDL's event marked, read back with bridge set), the window not
       focused, as a windowed test run's: taken as the bridge's, and the menu counts it; a real press there it does not */
    hos_posix_window[0] = 0;
    key_event(73, 0, 0, 1);
    const int bridged = take(VK_INSERT);
    CHECK(bridged == MKW_VK_KEY_PRESS_BRIDGE && mkw_vk_key_press_counts(bridged, 0));
    CHECK(!take(VK_INSERT));
    key_down(73, 0, 0);
    const int own = take(VK_INSERT);
    CHECK(own == MKW_VK_KEY_PRESS_OWN && !mkw_vk_key_press_counts(own, 0) && mkw_vk_key_press_counts(own, 1));
    key_down(73, 0, 0), key_event(73, 0, 0, 1);   /* (both before a take: the bridge's, so it counts) */
    CHECK(take(VK_INSERT) == MKW_VK_KEY_PRESS_BRIDGE);
    CHECK(!mkw_vk_key_press_counts(0, 1));
    hos_posix_window[0] = 1;
    printf("PASS: SDL key-downs reach the key press queue, once each\n");
    return 0;
}
'''

# host/hos_sdl.c's events: hos_sdl_push_key's event read back by hos_sdl_poll_event, through a stand-in SDL queue of one
# event, as SDL3 and as SDL2 lay it out: the bridge's key comes back marked (bridge), the keyboard's does not
PUSH_FIXTURE = r'''#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <windows.h>
#include "host/hos_sdl.h"
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); exit(1); } } while (0)
static int version;
static struct { void *WaitEventTimeout, *PollEvent, *PushEvent; } f;
#define CALL(type, fn) ((type)f.fn)
static uint8_t queued[128];
static int has;
static _Bool push3(void *e) { memcpy(queued, e, sizeof queued), has = 1; return 1; }
static int push2(void *e) { memcpy(queued, e, sizeof queued), has = 1; return 1; }
static _Bool poll3(void *e) { if (!has) return 0; memcpy(e, queued, sizeof queued), has = 0; return 1; }
static int poll2(void *e) { return poll3(e); }
static _Bool wait3(void *e, int32_t ms) { (void)ms; return poll3(e); }
@EVENTS@
int main(void) {
    (void)wait3;
    for (int v = 3; v >= 2; v--) {
        version = v;
        f.PushEvent = v == 3 ? (void *)push3 : (void *)push2;
        f.PollEvent = v == 3 ? (void *)poll3 : (void *)poll2;
        f.WaitEventTimeout = (void *)wait3;
        HosSdlEvent e;
        CHECK(hos_sdl_push_key(73, 1) && hos_sdl_poll_event(&e));
        CHECK(e.type == HOS_SDL_EV_KEY_DOWN && e.scancode == 73 && !e.repeat && e.bridge == 1);
        /* the keyboard's own key down: the same event, unmarked */
        const uint32_t down = 0x300;
        memset(queued, 0, sizeof queued), memcpy(queued, &down, 4), has = 1;
        if (v == 3) memcpy(queued + 24, &(int32_t){73}, 4), queued[36] = 1;
        else memcpy(queued + 16, &(int32_t){73}, 4), queued[12] = 1;
        CHECK(hos_sdl_poll_event(&e) && e.type == HOS_SDL_EV_KEY_DOWN && e.scancode == 73 && e.bridge == 0);
        CHECK(hos_sdl_push_key(73, 0) && hos_sdl_poll_event(&e) && e.type != HOS_SDL_EV_KEY_DOWN);   /* (the let go) */
    }
    printf("PASS: the bridge's key comes back marked, the keyboard's not, on SDL3 and SDL2\n");
    return 0;
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default="gcc")
    a = p.parse_args()
    rx = (ROOT / "host" / "rx_backend.c").read_text(encoding="utf-8")
    sdl = (ROOT / "host" / "posix" / "display_sdl.c").read_text(encoding="utf-8")
    queue = between(rx, "const char *hos_options_file(void);", "/* (claysong) the FPS counter's Breakdown")
    queue = queue.split("\n", 1)[1]   # (the line after hos_options_file's)
    keys = between(sdl, "/* ---- keys: SDL's scancodes", "/* ---- (claysong) typed text")
    down = between(sdl, "case HOS_SDL_EV_KEY_DOWN: {", "case HOS_SDL_EV_MOUSE_DOWN:")
    api = (ROOT / "gpu" / "vk" / "vk_api.h").read_text(encoding="utf-8")
    api_part = (re.search(r"enum \{ MKW_VK_KEY_PRESS_OWN\b.*?\};", api, re.S).group(0) + "\n" +
                re.search(r"static inline int mkw_vk_key_press_counts\(.*?\n\}", api, re.S).group(0))
    source = FIXTURE.replace("@API@", api_part).replace("@QUEUE@", queue).replace("@KEYS@", keys).replace("@KEY_DOWN@", down)
    with tempfile.TemporaryDirectory(prefix="key-press-queue-") as tmp:
        c, exe = Path(tmp) / "fixture.c", Path(tmp) / "fixture"
        c.write_text(source, encoding="utf-8")
        subprocess.run([a.cc, "-std=gnu11", "-U_WIN32", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function",
                        "-I" + str(ROOT / "host" / "posix"), "-I" + str(ROOT), str(c), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)
        hos_sdl = (ROOT / "host" / "hos_sdl.c").read_text(encoding="utf-8")
        events = between(hos_sdl, "/* ---- events ---- */", "/* ---- sound ---- */")
        c2, exe2 = Path(tmp) / "push.c", Path(tmp) / "push"
        c2.write_text(PUSH_FIXTURE.replace("@EVENTS@", events), encoding="utf-8")
        subprocess.run([a.cc, "-std=gnu11", "-U_WIN32", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function",
                        "-I" + str(ROOT / "host" / "posix"), "-I" + str(ROOT), str(c2), "-o", str(exe2)], check=True)
        subprocess.run([str(exe2)], check=True)


if __name__ == "__main__":
    main()
