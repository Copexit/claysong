"""Walking on the keyboard (host/nn_hid.c): the movement keys push the left stick to its edge, so Hero always ran; while
the Walk control's key is held (Caps Lock by default), or with the Controls tab's Walk mode on Toggle from one press of
it to the next, they tilt it to the Walk speed row's share of the way instead.

What Walk does with the key is the sprint-walk system mod's (game/game.h game_walk_read and game_walk_stick:
game/mods/sprint-walk's walk.rs and settings.rs, whose own tests check the toggle, the tilt and the row's range); the
host reads the Walk key and the movement keys and hands them over. host/nn_hid.c's read_input and its binding table are
compiled alone, with a stand-in for the mod's two functions that does what it does (as the C did, its log lines too), against fake key states, a fake
window, pad and mouse, and a fake longshot_options.ini: Caps Lock walks by default; the tilt is the row's percent
(15 to 90, anything else its default), a diagonal by its length; the camera keys, the pads and the mouse keep theirs;
Toggle switches on a press, not while the Insert menu has the keys or the window is behind another one, and a key held
as they come back counts after its release; the key can be rebound (a mouse button too) and taken by another control;
an options file from before the Walk control that gives Caps Lock to another control leaves Walk without a key. The
wiring (option ids, the renderer's answer, the menu's rows and Controls page row, both bind_names copies, the docs) is
read from the source. The compiled fixture uses the real header's option constants to answer the host's live reads.

python -I -B tests/test_walk_key.py   (needs a C compiler)
"""
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

# (env_on, the switches' rule, before the code cut out of the sources: gpu/vk/compat/claysong_env.h)
ENV_ON_H = str(Path(__file__).resolve().parents[1] / "gpu" / "vk" / "compat" / "claysong_env.h")

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))   # (python -I leaves the check's own folder off the path)
from test_sprint import compiler_command  # noqa: E402
from area_settings import HOS_SETTING_C  # noqa: E402


def block(text, marker):
    start = text.index(marker)
    end = text.index("{", start) + 1
    depth = 1
    while depth:
        depth += (text[end] == "{") - (text[end] == "}")
        end += 1
    while text[end] in ";\n":
        end += 1
        if text[end - 1] == "\n":
            break
    return text[start:end]


def between(text, first, last):
    """from the line that holds first to the end of the block or statement that starts at last"""
    start = text.rindex("\n", 0, text.index(first)) + 1
    end = text.index(last, start)
    return text[start:end] + block(text[end:], last)


PRELUDE = r"""
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include "vk_api.h"
#include "../../host/hold_toggle.h"
typedef long LONG;
typedef unsigned long DWORD;
typedef int SRWLOCK;
#define SRWLOCK_INIT 0
static void AcquireSRWLockExclusive(SRWLOCK *p) { (void)p; }
static void ReleaseSRWLockExclusive(SRWLOCK *p) { (void)p; }
static void AcquireSRWLockShared(SRWLOCK *p) { (void)p; }
static void ReleaseSRWLockShared(SRWLOCK *p) { (void)p; }
#define VK_LBUTTON 0x01
#define VK_RBUTTON 0x02
#define VK_MBUTTON 0x04
#define VK_XBUTTON1 0x05
#define VK_XBUTTON2 0x06
#define VK_TAB 0x09
#define VK_RETURN 0x0D
#define VK_SHIFT 0x10
#define VK_CONTROL 0x11
#define VK_MENU 0x12
#define VK_CAPITAL 0x14
#define VK_SPACE 0x20
#define VK_LEFT 0x25
#define VK_UP 0x26
#define VK_RIGHT 0x27
#define VK_DOWN 0x28
#define MAX_PATH 260
static LONG InterlockedExchange(volatile LONG *p, LONG v) { LONG o = *p; *p = v; return o; }
static LONG InterlockedCompareExchange(volatile LONG *p, LONG v, LONG c) { LONG o = *p; if (o == c) *p = v; return o; }
static void Sleep(int ms) { (void)ms; }
static char logs[8192];   /* (every line logged, one a line) */
static void hos_log(const char *f, ...) {
    const size_t n = strlen(logs);
    va_list a;
    va_start(a, f);
    vsnprintf(logs + n, sizeof logs - n - 1, f, a);
    va_end(a);
    strcat(logs, "\n");
}
static const char *ini_dir;
#ifdef _WIN32
#define EXE_SEP "\\"
#else
#define EXE_SEP "/"
#endif
static DWORD GetModuleFileNameA(void *m, char *b, DWORD n) { (void)m; return (DWORD)snprintf(b, n, "%s" EXE_SEP "claysong.exe", ini_dir); }
#define hos_game_path_a(b,n) GetModuleFileNameA(0,b,n)
static const char *hos_options_file(void) {   /* (host/options_path.c: here, beside the exe) */
    static char p[600];
    DWORD n = GetModuleFileNameA(0, p, 560);
    while (n && p[n - 1] != 92 && p[n - 1] != 47) n--;
    snprintf(p + n, sizeof p - n, "longshot_options.ini");
    return p;
}
#include "game_options_stub.h"   /* (the game's lines: tests/fixtures) */
/* the keys held, the Insert menu (its hold of the input), the Walk mode and Walk speed rows, the window in front */
static int held[256], menu_open, walk_mode, walk_speed, front = 1;
int setting_value(const char *field, int otherwise) {
    return !strcmp(field, "input_held") ? menu_open : otherwise;
}
/* (the clayflute's note wait, game.h: none here) */
int game_note_wait(void) { return 0; }
int game_note_wait_poll(void) { return 0; }
int game_note_kind(void) { return 0; }
static short GetAsyncKeyState(int vk) { return held[vk & 255] ? (short)0x8000 : 0; }
static int64_t hos_now_ns(void) { return 0; }
/* read_input's other sources: no script, no Skip title presses, no control bridge, the window as front says */
static int npresses;
static int64_t script_end_ms;
static int64_t script_elapsed_ms(int64_t now) { (void)now; return 0; }
static void scripted_input(uint64_t *b, uint64_t *taps, int32_t s[4]) { (void)b; (void)taps; (void)s; }
/* (the sprint-walk system mod's Walk, game.h: a stand-in doing what game/mods/sprint-walk's walk.rs does, with the
   fixture's Walk mode and Walk speed rows) */
enum { WALK_SPEED_DEFAULT = 45 };
static int walk_on, walk_was_down = 1;
int game_walk_read(int down, int readable) {
    const int toggle = walk_mode == 1;
    if (!toggle) walk_on = 0;
    if (!readable) {
        walk_was_down = 1;
        return toggle && walk_on;
    }
    if (toggle && down && !walk_was_down) walk_on = !walk_on, hos_log("hid: walking %s (Walk mode Toggle)", walk_on ? "on" : "off");
    walk_was_down = down;
    return toggle ? walk_on : down;
}
void game_walk_stick(int x, int y, int walking, int32_t *out) {
    const int percent = walking ? (walk_speed >= 15 && walk_speed <= 90 ? walk_speed : WALK_SPEED_DEFAULT) : 0;
    const int32_t tilt = percent ? (int32_t)(32767LL * percent * (x && y ? 7071 : 10000) / 1000000) : 32767;
    out[0] = x * tilt, out[1] = y * tilt;
    static int logged_at;
    if (percent && (x || y) && percent != logged_at)
        logged_at = percent, hos_log("hid: walking: the movement keys tilt the left stick to %d%% (%d, %d)", percent, out[0], out[1]);
}
int hos_control_input(uint64_t *buttons, int32_t stick[4]) { (void)buttons; (void)stick; return 0; }   /* (host/control.c: off) */
static int game_in_front(void) { return front; }
static volatile LONG pad_raw_now;
/* (#1563) key() now asks the host policy whether the keyboard counts; this fixture's cases are all keyboard-on */
static int keyboard_counts(int vk) { (void)vk; return 1; }
static uint64_t pad_after_menu, pad_raw_game;   /* (main shares this state with the clayflute note word) */
static void player_used(void) {}
void hos_gameplay_hud_toggle(void) {}
"""

STUBS = r"""
/* Sprint's read (tests/test_sprint.py): none here */
static int sprint_now;
enum { SPRINT_KEY = 1, SPRINT_PAD = 2 };
static int pad_sprint_down(void) { return 0; }
static int sprint_read(void) { return sprint_now; }
static int sprint_frame_read(void) { return sprint_frame; }   /* (read_input sets it; npad_states, not cut here, reads it) */
/* a controller's sticks and the captured mouse as the right stick, as a case sets them */
static int32_t pad_stick[4], mouse_right[2];
static int mouse_captured;
static void pads_read(uint64_t *b, int32_t s[4], int *deck_builtin_input) { (void)deck_builtin_input; (void)b; stick_max(s, pad_stick); }
int hos_mouse_native(void) { return -1; }
int hos_mouse_in_game_menu(void) { return 0; }
int hos_mouse_item_choice(void) { return 0; }   /* (the item carousel not shown) */
void hos_mouse_native_free(int free) { (void)free; }
void hos_mouse_native_stick(int held) { (void)held; }
static void mouse_setup(void) {}
static void mouse_sens_keys(void) {}
static int mouse_stick(int32_t *x, int32_t *y, int pointing) {
    (void)pointing;
    if (!mouse_captured) return 0;
    *x = mouse_right[0], *y = mouse_right[1];
    return 1;
}
"""

MAIN = r"""
static int fails;
#define CHECK(c) do { if (!(c)) { printf("FAIL line %d: %s\n", __LINE__, #c); fails++; } } while (0)
static uint64_t buttons;
static int32_t st[4];
static void poll(void) {
    uint64_t taps = 0;
    read_input(&buttons, &taps, st);
    CHECK(oc_consumed_pads == 0);   /* the inactive note layer must not consume the controller while walking */
    /* Sprint's Toggle as the controls left it (on by default: it does nothing with the Sprint row off, as here); no
       exclusive input in these cases */
    CHECK(sprint_toggle_frame == (int)sprint_toggle_mode && sprint_toggle_frame == 1 && !sprint_excluded);
}
static void release(void) { memset(held, 0, sizeof held); }
static int near_share(int32_t v, int percent) {   /* (a straight tilt: percent of 32767, within one step) */
    const int64_t want = 32767LL * percent / 100;
    return v >= want - 1 && v <= want + 1;
}
static int diagonal_share(int32_t x, int32_t y, int percent) {   /* (a diagonal's length: percent of 32767, within 0.5%) */
    const double want = 32767.0 * percent / 100, have2 = (double)x * x + (double)y * y;
    return x != 0 && (x == y || x == -y) && have2 > want * want * 0.99 && have2 < want * want * 1.01;
}
static int logged(const char *text) { return strstr(logs, text) != NULL; }
static void defaults(void) {
    binds_load();
    CHECK(hos_binding(HOS_BIND_KEY, HOS_KEY_WALK, 0) == VK_CAPITAL && hos_binding(HOS_BIND_KEY, HOS_KEY_WALK, 1) == 0);
    CHECK(hos_binding(HOS_BIND_PAD, HOS_KEY_WALK, 0) == -1);   /* keys only */
    CHECK(WALK_SPEED_DEFAULT >= 20 && WALK_SPEED_DEFAULT <= 90);
    /* running: W gives the stick's edge, W and D both axes' (as before) */
    release(), held['W'] = 1, poll();
    CHECK(st[0] == 0 && st[1] == 32767 && st[2] == 0 && st[3] == 0);
    held['D'] = 1, poll();
    CHECK(st[0] == 32767 && st[1] == 32767);
    /* Hold (the default): with Caps Lock held, the row's share; the row unset: its default, logged once */
    release(), held['W'] = held[VK_CAPITAL] = 1, poll();
    CHECK(st[0] == 0 && near_share(st[1], WALK_SPEED_DEFAULT));
    {
        char line[96];
        snprintf(line, sizeof line, "hid: walking: the movement keys tilt the left stick to %d%% (0, %d)", WALK_SPEED_DEFAULT, st[1]);
        CHECK(logged(line));
    }
    held['S'] = 1, held['W'] = 0, poll();
    CHECK(st[0] == 0 && near_share(-st[1], WALK_SPEED_DEFAULT));
    /* a diagonal walks too: its length is the share, not each axis */
    release(), held['W'] = held['A'] = held[VK_CAPITAL] = 1, poll();
    CHECK(st[0] < 0 && diagonal_share(st[0], st[1], WALK_SPEED_DEFAULT));
    /* Caps Lock alone moves nothing; the camera keys keep their edge */
    release(), held[VK_CAPITAL] = 1, poll();
    CHECK(st[0] == 0 && st[1] == 0 && st[2] == 0 && st[3] == 0);
    held[VK_UP] = held[VK_LEFT] = 1, poll();
    CHECK(st[0] == 0 && st[1] == 0 && st[2] == -32767 && st[3] == 32767);
    /* a controller's stick is not scaled, held alone or with a key that walks */
    release(), held[VK_CAPITAL] = 1, pad_stick[1] = 30000, poll();
    CHECK(st[1] == 30000);
    held['S'] = 1, pad_stick[1] = 0, pad_stick[0] = -32767, poll();
    CHECK(st[0] == -32767 && near_share(-st[1], WALK_SPEED_DEFAULT));
    memset(pad_stick, 0, sizeof pad_stick);
    /* nor the mouse's right stick */
    release(), mouse_captured = 1, mouse_right[0] = 12000, mouse_right[1] = -5000, held['W'] = held[VK_CAPITAL] = 1, poll();
    CHECK(st[2] == 12000 && st[3] == -5000 && near_share(st[1], WALK_SPEED_DEFAULT));
    mouse_captured = 0, mouse_right[0] = mouse_right[1] = 0;
    /* the Walk speed row: 15 to 90, anything else its default */
    const int speeds[][2] = {{60, 60}, {15, 15}, {90, 90}, {10, WALK_SPEED_DEFAULT}, {95, WALK_SPEED_DEFAULT}, {0, WALK_SPEED_DEFAULT}};
    for (unsigned i = 0; i < sizeof speeds / sizeof *speeds; i++) {
        walk_speed = speeds[i][0];
        release(), held['D'] = held[VK_CAPITAL] = 1, poll();
        CHECK(near_share(st[0], speeds[i][1]) && st[1] == 0);
        held['W'] = 1, poll();
        CHECK(diagonal_share(st[0], st[1], speeds[i][1]));
    }
    CHECK(logged("hid: walking: the movement keys tilt the left stick to 60% (19660, 0)"));
    walk_speed = 0;
    /* Toggle: a press walks until the next one */
    walk_mode = 1;
    release(), held['W'] = 1, poll();
    CHECK(st[1] == 32767);
    held[VK_CAPITAL] = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT) && logged("hid: walking on (Walk mode Toggle)"));
    held[VK_CAPITAL] = 0, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    held[VK_CAPITAL] = 1, poll();
    CHECK(st[1] == 32767 && logged("hid: walking off (Walk mode Toggle)"));
    held[VK_CAPITAL] = 0, poll();
    CHECK(st[1] == 32767);
    /* not while the Insert menu has the keys, and a key held as it closes counts after its release */
    held[VK_CAPITAL] = 1, poll(), held[VK_CAPITAL] = 0, poll();   /* (on) */
    menu_open = 1, held[VK_CAPITAL] = 1, poll();
    menu_open = 0, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));   /* (still on: the press inside the menu and the one held out of it) */
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll();
    CHECK(st[1] == 32767);   /* (off: a press of its own) */
    held[VK_CAPITAL] = 0, poll();
    /* nor while the window is behind another one (Alt+Tab back with the key held) */
    held[VK_CAPITAL] = 1, poll(), held[VK_CAPITAL] = 0, poll();   /* (on) */
    front = 0, held[VK_CAPITAL] = 1, poll();
    front = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll();
    CHECK(st[1] == 32767);
    /* Hold chosen in the Insert menu drops the toggled walk, also when Toggle is chosen again before it closes */
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll(), held[VK_CAPITAL] = 0, poll();   /* (on) */
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    menu_open = 1, walk_mode = 0, poll(), walk_mode = 1, poll();
    menu_open = 0, poll();
    CHECK(st[1] == 32767);
    held[VK_CAPITAL] = 1, poll();   /* (a press of its own after it: on again) */
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll();   /* (off) */
    CHECK(st[1] == 32767);
    held[VK_CAPITAL] = 0, poll(), held[VK_CAPITAL] = 1, poll(), held[VK_CAPITAL] = 0, poll();   /* (on, then Hold) */
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    /* back to Hold: walking only while the key is held */
    walk_mode = 0, poll();
    CHECK(st[1] == 32767);
    held[VK_CAPITAL] = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    /* rebinding: Caps Lock given to another control leaves Walk; another key walks; Reset to defaults */
    hos_bind(HOS_BIND_KEY, HOS_SW_X, 0, VK_CAPITAL);
    CHECK(hos_binding(HOS_BIND_KEY, HOS_KEY_WALK, 0) == 0);
    poll();
    CHECK(st[1] == 32767 && (buttons >> HOS_SW_X & 1));
    hos_bind(HOS_BIND_KEY, HOS_KEY_WALK, 0, 'V');
    release(), held['W'] = held['V'] = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    /* a mouse button: only while the mouse is captured, once the click that captured it was let go */
    hos_bind(HOS_BIND_KEY, HOS_KEY_WALK, 0, VK_XBUTTON1);
    release(), held['W'] = held[VK_XBUTTON1] = 1, poll();
    CHECK(st[1] == 32767);
    mouse_captured = 1, poll();
    CHECK(st[1] == 32767);   /* (held as the capture began) */
    held[VK_XBUTTON1] = 0, poll(), held[VK_XBUTTON1] = 1, poll();
    CHECK(near_share(st[1], WALK_SPEED_DEFAULT));
    mouse_captured = 0;
    hos_bind(HOS_BIND_KEY, -1, 0, 0);
    CHECK(hos_binding(HOS_BIND_KEY, HOS_KEY_WALK, 0) == VK_CAPITAL);
}
int main(int argc, char **argv) {
    if (argc != 3) return 2;
    ini_dir = argv[2];
    const char *mode = argv[1];
    if (!strcmp(mode, "defaults")) {
        defaults();
    } else if (!strcmp(mode, "taken")) {   /* key_x=20: Caps Lock is X's, and the file has no key_walk */
        binds_load();
        CHECK(hos_binding(HOS_BIND_KEY, HOS_SW_X, 0) == VK_CAPITAL && hos_binding(HOS_BIND_KEY, HOS_KEY_WALK, 0) == 0);
        CHECK(logged("hid: no Walk key: longshot_options.ini gives its default key (20) to another control"));
        release(), held['W'] = held[VK_CAPITAL] = 1, poll();
        CHECK(st[1] == 32767 && (buttons >> HOS_SW_X & 1));
    } else if (!strcmp(mode, "named")) {   /* key_x=20 and key_walk=86: both as the file says */
        binds_load();
        CHECK(hos_binding(HOS_BIND_KEY, HOS_SW_X, 0) == VK_CAPITAL && hos_binding(HOS_BIND_KEY, HOS_KEY_WALK, 0) == 'V');
        CHECK(!logged("no Walk key"));
    } else if (!strcmp(mode, "kept")) {   /* a file from before without Caps Lock in it: Walk keeps its default */
        binds_load();
        CHECK(hos_binding(HOS_BIND_KEY, HOS_SW_X, 0) == VK_SPACE && hos_binding(HOS_BIND_KEY, HOS_KEY_WALK, 0) == VK_CAPITAL);
        CHECK(!logged("no Walk key"));
    } else {
        return 2;
    }
    if (!fails) printf("PASS %s\n", mode);
    return fails != 0;
}
"""

INI = {"defaults": None, "taken": "key_x=20,0\n", "named": "key_x=20,0\nkey_walk=86,0\n", "kept": "key_x=32,0\n"}


def read(*parts):
    return ROOT.joinpath(*parts).read_text(encoding="utf-8")


def names(text):
    return re.findall(r'"([a-z_]+)"', text[text.index("bind_names[HOS_KEY_N] = {"):].split("};")[0])


class WalkKeyTests(unittest.TestCase):
    def test_walk(self):
        compiler = compiler_command("CC", "gcc", "clang")
        if not compiler[0]:
            self.skipTest("no C compiler")
        hid = read("host", "nn_hid.c")
        code = [block(hid, "enum { B_A"), block(hid, "static int key("), block(hid, "static int kmap_down("),
                between(hid, "static const char *const bind_names[HOS_KEY_N]", "void hos_bind(int set, int button, int slot, int code) {"),
                between(hid, "static int mouse_vk_slot(", "static int bound_down("), block(hid, "static void stick_max("),
                block(hid, "static uint64_t hud_pad_mask("), block(hid, "static uint64_t bound_pad_buttons("),
                block(hid, "static void hud_shortcut("), block(hid, "static void oc_notes("),
                block(hid, "static int pads_in_background(")]
        # (Controller in background as read_input asks it, off while Pause in background is on: nn_hid.c's macro)
        code.append(re.search(r"^#define PADS_IN_BACKGROUND_SETTING \\\n.*$", hid, re.M).group(0))
        source = PRELUDE + HOS_SETTING_C + "\n".join(code) + STUBS + block(hid, "static void read_input(") + MAIN
        env = {k: v for k, v in os.environ.items() if not k.startswith(("HOS_INPUT_", "HOS_MOUSE_"))}
        with tempfile.TemporaryDirectory(prefix="claysong-walk-key-") as tmp:
            tmp = Path(tmp)
            (tmp / "t.c").write_text(source, encoding="utf-8")
            binary = tmp / ("t.exe" if sys.platform == "win32" else "t")
            build = subprocess.run(compiler + ["-std=gnu11", "-D_CRT_SECURE_NO_WARNINGS", "-include", ENV_ON_H, "-Wall", "-Wextra", "-Werror",
                                    "-Wno-unused-function", "-I", str(ROOT / "gpu" / "vk"), "-I", str(ROOT / "tests" / "fixtures"), str(tmp / "t.c"), "-o", str(binary)],
                                   text=True, capture_output=True)
            self.assertEqual(build.returncode, 0, build.stderr)
            for mode, ini in INI.items():
                folder = tmp / mode
                folder.mkdir()
                if ini is not None:
                    (folder / "longshot_options.ini").write_text(ini, encoding="utf-8")
                run = subprocess.run([str(binary), mode, str(folder)], text=True, capture_output=True, timeout=30, env=env)
                self.assertEqual(run.returncode, 0, mode + ": " + run.stdout + run.stderr)

    def test_wiring(self):
        api, hid = read("gpu", "vk", "vk_api.h"), read("host", "nn_hid.c")
        rows = read("game", "mods", "sprint-walk", "src", "settings.rs")
        self.assertRegex(api, r"HOS_KEY_OC_NOTE_X, HOS_KEY_WALK, HOS_KEY_TOGGLE_HUD, HOS_KEY_SPRINT, HOS_KEY_N \};")
        # (the host's names and the Controls page's bindings, system/controls' bind_<name> (#2434 f), the same names (the
        # page has its own order): the ini's key_walk)
        sys.path.insert(0, str(ROOT / "scripts"))
        from devtools import mod_manifest
        binds = [s for s in mod_manifest.read(ROOT / "game" / "mods" / "controls").get("settings", []) if s.get("type") == "binding"]
        self.assertEqual(sorted(names(hid)), sorted(s["id"][5:] for s in binds))
        self.assertEqual(names(hid)[-3:], ["walk", "toggle_hud", "sprint"])
        self.assertTrue(any(s["id"] == "bind_walk" and s["label"] == "Walk" for s in binds), "the Controls page has no Walk row")
        # (the rows are the sprint-walk mod's settings, by their keys and old numbers; the host hands the key over)
        for text in ('pub const WALK_MODE: &str = "walk_mode";', 'pub const WALK_SPEED: &str = "walk_speed";',
                     "pub const WALK_MODE: u16 = 49;", "pub const WALK_SPEED: u16 = 50;"):
            self.assertIn(text, rows)
        lo = re.search(r"pub const WALK_SPEED_LO: i64 = (\d+);", rows).group(1)
        hi = re.search(r"pub const WALK_SPEED_HI: i64 = (\d+);", rows).group(1)
        default = int(re.search(r"pub const WALK_SPEED_DEFAULT: i64 = (\d+);", rows).group(1))
        speed = (lo, hi)
        read_input = block(hid, "static void read_input(")
        self.assertIn("game_walk_read(bound_down(HOS_KEY_WALK, captured), !hos_input_held())", read_input)
        self.assertIn("game_walk_stick(", read_input)
        self.assertIn("game_walk_read(0, 0);", read_input, "behind another window a toggled walk is not kept")
        # (documented where the rows and the ini's keys are)
        settings, development = read("docs", "user", "graphics-and-controls.md"), read("docs", "dev", "reference", "switches.md")
        lo, hi = speed
        for text in ("| | Walk mode | Hold, Toggle | Hold |",
                     "| | Walk speed | %s%% to %s%%, in steps of 5 | %d%% |" % (lo, hi, default), "`walk`"):
            self.assertIn(text, settings)
        self.assertIn("| `walk_mode` | 0 Hold, 1 Toggle |", development)


if __name__ == "__main__":
    raise SystemExit(unittest.main(verbosity=1))
