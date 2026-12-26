"""Sprint (host/nn_hid.c, the Controls page's line, the sprint-walk system mod's Sprint setting, gpu/vk/menu/sprint.cpp): a
control past the Switch's buttons with keys and gamepad inputs that sets the game's dash input in Hero's flags, the game's own
run after a roll, while held or from a press to the next with its Toggle. Off by default.

The bindings: host/nn_hid.c's binding table is compiled alone (C), as tests/test_bound_keys.py does, and linked with the
Sprint module's apply_sprint_layout cut out of gpu/vk/menu/sprint.cpp (C++), against a fake longshot_options.ini for each case. A new
install's defaults are the ones from before Sprint (Shift B, the left stick's press LS) and give Sprint nothing; the row
turned on gives it Shift and the press (B to V, LS keeping its other input) and turned off puts them back; a player who
rebound B, Shift or the press, or whose V is taken, or who bound Sprint, keeps theirs. The sources are checked for the
rest: read_input reads Sprint's key and gamepad input (and a test run's SPRINT, which never reaches the game), npad_states hands the
mod its input only with the row on, the setting is the mod's (sprint=, off by default) and the renderer still lays the
controls out for it, the Controls page has Sprint's line and writes its pad_ line.
What the game does with Sprint's input (the dash input while held or toggled, ended by Hero's state, ZL, standing still
or the host's reset, kept through a roll; A never added; in a conversation the left stick's press handed to the game as
LS) is the sprint-walk system mod's (game/mods/sprint-walk's machine.rs and its hooks.rs, with
their tests).

Physical review: compare ae8e78b0910d with the updated head using an Xbox controller and keyboard on Windows and a
controller on Linux or Steam Deck. With Sprint Off and On, release Sprint while steering, press A during Sprint and press the left stick in a conversation;
capture menu screenshots before and after. Report the Linux build, applicable Tier 1 coverage, lint and CI, and name
any suite failures also present on the baseline. This fixture does not exercise physical L3 or either platform's input.
python -I -B tests/test_sprint.py   (needs a C and a C++ compiler)
"""
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
sys.path.insert(0, os.path.join(ROOT, "scripts"))   # (devtools.mod_manifest: a mod's mod.toml)
from devtools import mod_manifest  # noqa: E402
from compiler_command import compiler_command, windows_arguments  # noqa: E402
import test_bound_keys  # noqa: E402  (its PRELUDE and the helpers that cut code out of a source)





MAIN = r"""
void sprint_layout(int on);   /* (the Sprint module's apply_sprint_layout, layout.cpp) */
int sprint_moved_while_on(void);   /* (layout.cpp: bindings it moved while the input could see Sprint on) */
static int fails;
#define CHECK(c) do { if (!(c)) { printf("FAIL %s line %d: %s\n", which, __LINE__, #c); fails++; } } while (0)
#define KEY(b) hos_binding(HOS_BIND_KEY, b, 0)
#define KEY2(b) hos_binding(HOS_BIND_KEY, b, 1)
#define PAD(b) hos_binding(HOS_BIND_PAD, b, 0)
#define PAD2(b) hos_binding(HOS_BIND_PAD, b, 1)
#define S HOS_KEY_SPRINT
int main(int argc, char **argv) {
    (void)argc;
    const char *which = argv[1];
    binds_load();
    if (!strcmp(which, "new")) {
        /* the defaults are those from before Sprint: it has nothing */
        CHECK(KEY(S) == 0 && KEY2(S) == 0 && PAD(S) == -1 && PAD2(S) == -1);
        CHECK(KEY(HOS_SW_B) == VK_SHIFT && PAD(HOS_SW_LS) == HOS_PAD_LSTICK);
        CHECK(hos_binding(HOS_BIND_SPRINT_ON, 0, 0) == 0);   /* (no sprint= line: off) */
        sprint_layout(1);
        CHECK(KEY(S) == VK_SHIFT && PAD(S) == HOS_PAD_LSTICK);
        CHECK(KEY(HOS_SW_B) == 'V' && PAD(HOS_SW_B) == HOS_PAD_SOUTH);
        CHECK(PAD(HOS_SW_LS) == -1 && PAD2(HOS_SW_LS) == -1 && KEY(HOS_SW_LS) == VK_CONTROL);
        CHECK(hos_binding(HOS_BIND_SPRINT_ON, 0, 0) == 1);   /* (on, the layout whole) */
        sprint_layout(1);   /* (on again: nothing moves) */
        CHECK(KEY(S) == VK_SHIFT && KEY(HOS_SW_B) == 'V' && PAD(S) == HOS_PAD_LSTICK && PAD(HOS_SW_LS) == -1);
        sprint_layout(0);
        CHECK(hos_binding(HOS_BIND_SPRINT_ON, 0, 0) == 0);
        CHECK(KEY(S) == 0 && KEY2(S) == 0 && PAD(S) == -1 && PAD2(S) == -1);
        CHECK(KEY(HOS_SW_B) == VK_SHIFT && PAD(HOS_SW_LS) == HOS_PAD_LSTICK);
        CHECK(!KEY2(HOS_SW_B));   /* (V gone with it) */
        /* a gamepad input bound to Sprint trades places with the Switch button that had it */
        sprint_layout(1);
        hos_bind(HOS_BIND_PAD, S, 0, HOS_PAD_SOUTH);
        CHECK(PAD(S) == HOS_PAD_SOUTH && PAD(HOS_SW_B) == HOS_PAD_LSTICK);
        hos_bind(HOS_BIND_KEY, S, 1, 'E');   /* a key bound to Sprint is taken from the button that had it */
        CHECK(KEY2(S) == 'E' && KEY(HOS_SW_A) == 0);
        hos_bind(HOS_BIND_PAD, HOS_KEY_MOVE_UP, 0, HOS_PAD_NORTH);   /* no gamepad input for a keys-only control */
        CHECK(PAD(HOS_KEY_MOVE_UP) == -1 && PAD(HOS_SW_X) == HOS_PAD_NORTH);
        hos_bind(HOS_BIND_KEY, -1, 0, 0);   /* Reset to defaults: Sprint's go (the menu then lays them out again) */
        CHECK(KEY(S) == 0 && PAD(S) == -1 && KEY(HOS_SW_B) == VK_SHIFT && PAD(HOS_SW_LS) == HOS_PAD_LSTICK);
    } else if (!strcmp(which, "ls-two")) {   /* LS has a second gamepad input: it keeps it */
        sprint_layout(1);
        CHECK(PAD(S) == HOS_PAD_LSTICK && PAD(HOS_SW_LS) == HOS_PAD_RPADDLE1 && PAD2(HOS_SW_LS) == -1);
        sprint_layout(0);
        CHECK(PAD(S) == -1 && PAD(HOS_SW_LS) == HOS_PAD_LSTICK && PAD2(HOS_SW_LS) == HOS_PAD_RPADDLE1);
    } else if (!strcmp(which, "rebound")) {   /* B on the B key, Shift on X, LS on the right stick's press: all kept */
        sprint_layout(1);
        CHECK(KEY(HOS_SW_B) == 'B' && KEY(HOS_SW_X) == VK_SHIFT && KEY(S) == 0);
        CHECK(PAD(HOS_SW_LS) == HOS_PAD_RSTICK && PAD(HOS_SW_RS) == HOS_PAD_LSTICK && PAD(S) == -1);
        sprint_layout(0);
        CHECK(KEY(HOS_SW_B) == 'B' && KEY(HOS_SW_X) == VK_SHIFT && PAD(HOS_SW_RS) == HOS_PAD_LSTICK);
    } else if (!strcmp(which, "v-taken")) {   /* V already Y's: B keeps Shift, Sprint gets no key, the press still */
        sprint_layout(1);
        CHECK(KEY(HOS_SW_B) == VK_SHIFT && KEY2(HOS_SW_Y) == 'V' && KEY(S) == 0);
        CHECK(PAD(S) == HOS_PAD_LSTICK && PAD(HOS_SW_LS) == -1);
        sprint_layout(0);
        CHECK(KEY(HOS_SW_B) == VK_SHIFT && KEY2(HOS_SW_Y) == 'V' && PAD(HOS_SW_LS) == HOS_PAD_LSTICK);
    } else if (!strcmp(which, "own")) {   /* Sprint bound by the player: the row leaves everything as it is */
        CHECK(KEY(S) == 'G' && PAD(S) == HOS_PAD_LPADDLE1);
        sprint_layout(1);
        CHECK(KEY(S) == 'G' && PAD(S) == HOS_PAD_LPADDLE1 && KEY(HOS_SW_B) == VK_SHIFT && PAD(HOS_SW_LS) == HOS_PAD_LSTICK);
        sprint_layout(0);
        CHECK(KEY(S) == 'G' && PAD(S) == HOS_PAD_LPADDLE1 && KEY(HOS_SW_B) == VK_SHIFT && PAD(HOS_SW_LS) == HOS_PAD_LSTICK);
    } else if (!strcmp(which, "save-auto") || !strcmp(which, "save-user")) {
        sprint_layout(1);
        if (!strcmp(which, "save-user")) {
            /* Same-value rebinds transfer ownership to the player, then survive a restart. */
            hos_bind(HOS_BIND_KEY, S, 0, VK_SHIFT);
            hos_bind(HOS_BIND_PAD, S, 0, HOS_PAD_LSTICK);
        }
        FILE *out = fopen("longshot_options.ini", "w");
        CHECK(out != NULL);
        if (!out) return 1;
        fprintf(out, "sprint_auto_bind=%d\nkey_b=%d,0\nkey_sprint=%d,0\npad_ls=%d,%d\npad_sprint=%d\n",
                hos_binding(HOS_BIND_SPRINT_AUTO, 0, 0), KEY(HOS_SW_B), KEY(S), PAD(HOS_SW_LS), PAD2(HOS_SW_LS), PAD(S));
        fclose(out);
    } else if (!strcmp(which, "restore-auto")) {
        sprint_layout(0);
        CHECK(KEY(S) == 0 && KEY(HOS_SW_B) == VK_SHIFT);
        CHECK(PAD(S) == -1 && PAD(HOS_SW_LS) == HOS_PAD_LSTICK && PAD2(HOS_SW_LS) == HOS_PAD_RPADDLE1);
    } else if (!strcmp(which, "restore-user")) {
        sprint_layout(0);
        CHECK(KEY(S) == VK_SHIFT && KEY(HOS_SW_B) == 'V');
        CHECK(PAD(S) == HOS_PAD_LSTICK && PAD(HOS_SW_LS) == HOS_PAD_RPADDLE1 && PAD2(HOS_SW_LS) == -1);
    } else if (!strcmp(which, "rebind-source")) {
        sprint_layout(1);
        hos_bind(HOS_BIND_KEY, HOS_SW_B, 0, 'V');   /* the player now owns V on B */
        hos_bind(HOS_BIND_PAD, HOS_SW_LS, 0, HOS_PAD_RPADDLE1);
        sprint_layout(0);
        CHECK(KEY(S) == 0 && KEY(HOS_SW_B) == 'V');
        CHECK(PAD(S) == HOS_PAD_LSTICK && PAD(HOS_SW_LS) == HOS_PAD_RPADDLE1);
    } else if (!strcmp(which, "rebound-sprint")) {
        /* Sprint's key rebound by the player after the row moved Shift: theirs stays, and B, which they left alone, goes
           back to Shift, now free */
        sprint_layout(1);
        hos_bind(HOS_BIND_KEY, S, 0, 'G');
        sprint_layout(0);
        CHECK(KEY(S) == 'G' && KEY(HOS_SW_B) == VK_SHIFT);
        CHECK(PAD(S) == -1 && PAD(HOS_SW_LS) == HOS_PAD_LSTICK);
    } else if (!strcmp(which, "shift-taken")) {
        /* Sprint rebound to G, then Shift given to X by the player: B stays on V rather than take Shift from X */
        sprint_layout(1);
        hos_bind(HOS_BIND_KEY, S, 0, 'G');
        hos_bind(HOS_BIND_KEY, HOS_SW_X, 1, VK_SHIFT);
        sprint_layout(0);
        CHECK(KEY(S) == 'G' && KEY(HOS_SW_B) == 'V' && KEY2(HOS_SW_X) == VK_SHIFT);
    } else if (!strcmp(which, "saved-positive") || !strcmp(which, "saved-negative")) {
        CHECK(hos_binding(HOS_BIND_SPRINT_ON, 0, 0) == !strcmp(which, "saved-positive"));
        CHECK(KEY(S) == 'G');
    } else if (!strcmp(which, "own-defaults")) {
        sprint_layout(1);
        sprint_layout(0);
        CHECK(KEY(S) == VK_SHIFT && PAD(S) == HOS_PAD_LSTICK);
    } else {
        CHECK(!"no such case");
    }
    CHECK(sprint_moved_while_on() == 0);   /* (every layout move was inside the update) */
    if (!fails) printf("PASS %s\n", which);
    return fails != 0;
}
"""

# (the Sprint module's layout, cut out of gpu/vk/menu/sprint.cpp, with the host table above as its MkwVkHost)
LAYOUT = r"""
#include "vk_api.h"
extern "C" int hos_binding(int set, int button, int slot);
extern "C" void hos_bind(int set, int button, int slot, int code);
/* Every binding the layout moves must be inside the update. */
static int moved_while_on;
static bool updating;
static void bind_checked(int set, int button, int slot, int code) {
    if (set == HOS_BIND_SPRINT_BEGIN) updating = true;
    if ((set == HOS_BIND_KEY || set == HOS_BIND_PAD) && !updating) moved_while_on++;
    hos_bind(set, button, slot, code);
    if (set == HOS_BIND_SPRINT_ON) updating = false;
}
extern "C" int sprint_moved_while_on(void) { return moved_while_on; }
struct Host { int version; int (*binding)(int, int, int); void (*bind)(int, int, int, int); } host_value{39, hos_binding, bind_checked},
    *host = &host_value;
static bool can_bind() { return true; }
int binds_moves;   // (read by none: the layout's own checks are the host table's)
static void binds_moved() { binds_moves++; }   // (menu_module.h: the game reads the moved bindings' lines back)
%s
extern "C" void sprint_layout(int on) { apply_sprint_layout(on != 0); }
"""

CASES = {
    "own-defaults": "key_sprint=16,0\npad_sprint=7\n",
    "new": None,
    "saved-positive": "sprint=2\nkey_sprint=71,0\n",
    "saved-negative": "sprint=-1\nkey_sprint=71,0\n",
    "ls-two": "pad_ls=7,17\n",
    "rebind-source": "pad_ls=7,17\n",
    "rebound": "key_b=66,0\nkey_x=16,0\npad_ls=8\npad_rs=7\n",
    "v-taken": "key_b=16,0\nkey_y=1,86\n",
    "own": "key_sprint=71,0\npad_sprint=18\n",
    "rebound-sprint": None,
    "shift-taken": None,
}

class SprintTests(unittest.TestCase):
    def test_windows_compiler_arguments(self):
        self.assertEqual(windows_arguments(r'clang -I"C:\Program Files\SDK"'),
                         ["clang", r"-IC:\Program Files\SDK"])
        self.assertEqual(windows_arguments(r'"C:\Program Files\LLVM\clang.exe" -DNAME="a b"'),
                         [r"C:\Program Files\LLVM\clang.exe", "-DNAME=a b"])
        self.assertEqual(windows_arguments(r'clang "C:\dir\\" "a\"b"'),
                         ["clang", "C:\\dir\\", 'a"b'])

    def test_sources(self):
        hid = (ROOT / "host" / "nn_hid.c").read_text(encoding="utf-8")
        read = test_bound_keys.block(hid, "static void read_input(")
        self.assertIn("bound_down(HOS_KEY_SPRINT, captured)", read, "read_input does not read Sprint's keys")
        self.assertEqual(read.count("sprint_now = pad_sprint_down();"), 2,
                         "read_input does not read Sprint's gamepad input, in front and behind another window")
        npad = test_bound_keys.block(hid, "static void npad_states(")
        enabled = "sprint_frame = (int)__atomic_load_n(&sprint_on, __ATOMIC_ACQUIRE);"
        self.assertLess(read.index("binds_load();"), read.index("AcquireSRWLockShared(&input_bind_lock);"))
        self.assertLess(read.index("AcquireSRWLockShared(&input_bind_lock);"), read.index(enabled))
        self.assertLess(read.index(enabled), read.index("bound_down(HOS_KEY_SPRINT, captured)"))
        self.assertLess(read.index("input_pads[i][k] = pad_bind[i][k]"), read.index("ReleaseSRWLockShared(&input_bind_lock);"))
        self.assertLess(npad.index("read_input(&buttons, &taps, stick);"), npad.index("const int sprint_enabled = sprint_frame;"))
        self.assertIn("const int sprint_down = (sprint_enabled ? sprint_now : 0) | (sprint_enabled && synthetic_sprint ? SPRINT_KEY : 0);",
                      npad, "Sprint runs without the Controls tab's Sprint row on")
        self.assertIn("buttons = hos_sprint_input(buttons, sprint_enabled,", npad,
                      "npad_states does not give Sprint the buttons as the game will get them")
        # (a script's or the bridge's SPRINT: Sprint's key for a test run, never a button the game or the cheats see)
        self.assertIn('{"SPRINT", B_SPRINT}', test_bound_keys.block(hid, "static int parse_presses(const char *s, int64_t base_ms, int live) {"),
                      "HOS_INPUT_SCRIPT has no SPRINT")
        control = (ROOT / "host" / "control.c").read_text(encoding="utf-8")
        self.assertIn('{"SPRINT", 48, 0, 0}', control, "the control bridge has no SPRINT")
        self.assertIn("enum { B_SPRINT = 48 };", hid, "the bridge's SPRINT bit is not nn_hid.c's")
        self.assertIn("& ~(pad_after_menu | hud_pad_mask());", test_bound_keys.block(hid, "static int pad_sprint_down("),
                      "Sprint's gamepad input fires with the HUD shortcut's, which owns its inputs")
        took = npad.index("const int synthetic_sprint = buttons >> B_SPRINT & 1;")
        self.assertLess(npad.index("read_input(&buttons, &taps, stick);"), took)
        self.assertLess(took, npad.index("buttons &= ~(1ULL << B_SPRINT);"))
        self.assertLess(npad.index("buttons &= ~(1ULL << B_SPRINT);"), npad.index("hos_hid_buttons = buttons;"),
                        "SPRINT reaches the game's buttons or the cheats")
        menu = (ROOT / "gpu" / "vk" / "vk_menu.cpp").read_text(encoding="utf-8")
        # (the Sprint row is the sprint-walk system mod's setting, sprint=, off by default, on the Controls tab; the
        # renderer keeps laying the controls out for it: gpu/vk/menu/sprint.cpp's apply_sprint_layout)
        module = (ROOT / "gpu" / "vk" / "menu" / "sprint.cpp").read_text(encoding="utf-8")
        self.assertIn("void apply_sprint_layout(", module, "the renderer no longer lays the controls out for Sprint")
        self.assertNotIn('"Sprint", &opts.sprint', menu, "the Sprint row is in vk_menu.cpp's table")
        rows = (ROOT / "game" / "mods" / "sprint-walk" / "src" / "settings.rs").read_text(encoding="utf-8")
        self.assertIn('pub const SPRINT: &str = "sprint";', rows, "the Sprint setting does not save as sprint=")
        self.assertIn("pub const SPRINT: u16 = 97;", rows, "the Sprint setting is not HOS_OPT_SPRINT's for input movies")
        manifest = mod_manifest.read(ROOT / "game" / "mods" / "sprint-walk")
        sprint_row = next(s for s in manifest["settings"] if s["id"] == "sprint")
        self.assertEqual((sprint_row["type"], sprint_row.get("default")), ("toggle", False), "Sprint is not off by default")
        self.assertEqual(sprint_row["legacyId"], 97)
        names = test_bound_keys.block(hid, "static const char *const bind_names[HOS_KEY_N]")
        # (#2434 f: the Controls page's bindings are system/controls' bind_<name>, the game writing their lines)
        binds = [s for s in mod_manifest.read(ROOT / "game" / "mods" / "controls")["settings"] if s.get("type") == "binding"]
        self.assertEqual(sorted(re.findall(r'"(\w+)"', names)), sorted(s["id"][5:] for s in binds),
                         "the menu's bindings are other names than host/nn_hid.c reads")
        self.assertEqual(re.findall(r'"(\w+)"', names)[-1], "sprint", "Sprint's lines are not pad_sprint and key_sprint")
        sprint_bind = next((s for s in binds if s["id"] == "bind_sprint"), None)
        self.assertTrue(sprint_bind and sprint_bind["label"] == "Sprint" and sprint_bind.get("pad") is True,
                        "the Controls page has no Sprint row with a controller column (pad_sprint)")
        api = (ROOT / "gpu" / "vk" / "vk_api.h").read_text(encoding="utf-8")
        self.assertIn("HOS_KEY_TOGGLE_HUD, HOS_KEY_SPRINT, HOS_KEY_N };", api,
                      "Sprint is not the control after the HUD shortcut")

    def test_bindings(self):
        cc = compiler_command("CC", "gcc", "clang")
        cxx = compiler_command("CXX", "g++", "clang++")
        if not cc or not cxx or not cc[0] or not cxx[0]:
            self.skipTest("no C and C++ compiler")
        hid = (ROOT / "host" / "nn_hid.c").read_text(encoding="utf-8")
        code = test_bound_keys.between(hid, "static const char *const bind_names[HOS_KEY_N]", "void hos_bind(int set, int button, int slot, int code) {")
        code = code.replace("GetModuleFileNameA(NULL,", "GetModuleFileNameA(0,")
        module = (ROOT / "gpu" / "vk" / "menu" / "sprint.cpp").read_text(encoding="utf-8")
        layout = test_bound_keys.block(module, "void apply_sprint_layout(")
        include = ["-I", str(ROOT / "gpu" / "vk"), "-I", str(ROOT / "gpu"), "-I", str(ROOT / "tests" / "fixtures")]
        with tempfile.TemporaryDirectory(prefix="claysong-sprint-") as tmp:
            tmp = Path(tmp)
            prelude = test_bound_keys.PRELUDE
            start = prelude.index("static const char *hos_options_file(void)")
            end = prelude.index("static int held[256];", start)
            prelude = prelude[:start] + 'static const char *hos_options_file(void) { return "longshot_options.ini"; }\n' \
                + '#include "game_options_stub.h"\n' + prelude[end:]
            (tmp / "t.c").write_text(prelude + code + MAIN, encoding="utf-8")
            (tmp / "layout.cpp").write_text(LAYOUT % layout, encoding="utf-8")
            binary = tmp / ("t.exe" if sys.platform == "win32" else "t")
            for command in ([*cc, "-std=gnu11", "-Wall", "-Wno-unused-function", *include, "-c", str(tmp / "t.c"),
                             "-o", str(tmp / "t.o")],
                            [*cxx, "-std=c++17", "-Wall", "-Wextra", *include, "-c", str(tmp / "layout.cpp"),
                             "-o", str(tmp / "layout.o")],
                            [*cxx, str(tmp / "t.o"), str(tmp / "layout.o"), "-o", str(binary)]):
                build = subprocess.run(command, text=True, capture_output=True)
                self.assertEqual(build.returncode, 0, build.stderr)
            for name, ini in CASES.items():
                with self.subTest(case=name):
                    folder = tmp / name
                    folder.mkdir()
                    if ini is not None:
                        (folder / "longshot_options.ini").write_text(ini, encoding="utf-8")
                    run = subprocess.run([str(binary), name], cwd=folder, text=True, capture_output=True, timeout=30)
                    self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
            for case in ("auto", "user"):
                with self.subTest(restart=case):
                    folder = tmp / case
                    folder.mkdir()
                    (folder / "longshot_options.ini").write_text(CASES["ls-two"], encoding="utf-8")
                    for action in ("save", "restore"):
                        run = subprocess.run([str(binary), f"{action}-{case}"], cwd=folder,
                                             text=True, capture_output=True, timeout=30)
                        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


class SprintWiringTests(unittest.TestCase):
    """npad_states hands Sprint's input to game.h's hos_sprint_input (the sprint-walk system mod's: what it does with it,
    the dash input while held or toggled and ended by Hero's state, is its own tests' (machine.rs) and
    the mod's hooks.rs's)"""

    def test_wiring(self):
        hid = (ROOT / "host" / "nn_hid.c").read_text(encoding="utf-8")
        npad = test_bound_keys.block(hid, "static void npad_states(")
        self.assertIn("const int sprint_toggle = sprint_enabled && sprint_toggle_frame;", npad)
        self.assertIn("buttons = hos_sprint_input(buttons, sprint_enabled, sprint_down & (SPRINT_KEY | SPRINT_PAD),", npad,
                      "npad_states does not hand Sprint's input to the sprint-walk mod (hos_sprint_input)")
        self.assertLess(npad.index("buttons = hold_toggle_apply("), npad.index("buttons = hos_sprint_input("),
                        "Sprint must see the buttons as the game will get them")
        self.assertIn("SPRINT_L3", test_bound_keys.block(hid, "static int pad_sprint_down("),
                      "Sprint does not say when its gamepad input is the left stick's press")
        for gone in ("hos_sprint_press_mask", "sprint_step(", "sprint_toggle_step(", "SPRINT_ROLL_GAP_MS"):
            self.assertNotIn(gone, hid, "the old Sprint, A held without its press, is still in host/nn_hid.c")
        # (#2434 f: the Controls page's Toggle column is the game's: host-sys bindings.rs has_toggle, Sprint's among
        # them, its line toggle_sprint= kept by the game as the controls' own)
        bindings = (ROOT / "game" / "crates" / "host-sys" / "src" / "bindings.rs").read_text(encoding="utf-8")
        self.assertIn("|| button == SPRINT", bindings, "the Controls page has no Toggle for Sprint")
        self.assertIn("pub const SPRINT: i32 = 31;", bindings, "host-sys's Sprint is not HOS_KEY_SPRINT")
        # (#2434 d: the game owns the file: an older one (below options_version 7, toggle_sprint= not 1) gets Sprint's
        # Toggle on as it moves, longshot-game options_store.rs migrate)
        store = (ROOT / "game" / "crates" / "longshot-game" / "src" / "options_store.rs").read_text(encoding="utf-8")
        migrate = store[store.index("pub fn migrate("):]
        migrate = migrate[:migrate.index("\n}\n")]
        self.assertIn("v < 7", migrate, "the Sprint move is not tied to the files below options_version 7")
        self.assertIn('values.insert("bind_sprint".to_owned(), Saved::Int(1));', migrate,
                      "an older file does not get Sprint's Toggle on")
        # (the renderer's toggle_set tells the host Sprint's Toggle, host/nn_hid.c's hos_bind keeping it)
        menu = (ROOT / "gpu" / "vk" / "vk_menu.cpp").read_text(encoding="utf-8")
        self.assertIn("host->bind(HOS_BIND_SPRINT_TOGGLE, 0, 0, on);", menu, "the host cannot see Sprint's Toggle")


if __name__ == "__main__":
    raise SystemExit(unittest.main(verbosity=1))
