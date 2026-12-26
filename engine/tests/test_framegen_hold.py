"""Frame generation turned on or off in the menu waits for a restart where its row takes one (vk_main.cpp create_device:
with the Debug tab's Game queue priority row at Low and NVIDIA's driver on Windows the replay's queue's global priority
follows frame generation at the start, and the device keeps it, device_policy.h replay_queue_priority).

The row said Restart needed when it went from a fixed multiplier (2x and up) to Off or Auto, or back, but the frames
changed at once: turned Off from 2x, the game ran without frame generation at the priority made for it until the restart,
and turned to 2x from Off, with made frames at the driver's own priority, which is the uneven pacing the low one fixed.

The real framegen_capped, framegen_now, framegen_wanted and framegen_on (gpu/vk/vk_framegen.cpp), the line of
vk_main.cpp's create_device that makes the row take a restart, and gpu/vk/menu/framegen.cpp's framegen_restart_value
(what the restart compares: a fixed multiplier, or Off and Auto) are compiled with stand-ins for the menu's
menu_row_takes_restart (whether the row got a slot), DLSS FG's runtime's most made frames and the device. Each case starts
the game at one value, then sets the row to others and checks the multiplier that runs (framegen_now) and whether the
interpolation runs (framegen_on):
- 2x at the start, the row taking a restart: Off or Auto keep the last fixed multiplier running; 3x and 8x run at once;
- Off at the start: a fixed multiplier keeps it off; Auto runs at once, and so does Off again;
- Auto at the start: Off at once, a fixed multiplier keeps Auto;
- DLSS FG's runtime still caps the multiplier that runs (8x saved, 6x made);
- the row taking no restart (the Game queue priority row at Off, as by default, another driver, or the switch's
  RX_VK_QUEUE_PRIORITY=0), or no slot left for it in the menu
  (menu_restart.h kMax): each change at once, as before;
- NVIDIA Streamline making DLSS FG's frames (vk_dlssg.h dlssg_active, a game built with it on Windows: it starts only at a
  fixed multiplier): the row at Low takes no hold. Off, Auto or another multiplier run at once (framegen_running, what the
  menu's lines, the FPS counter and the renderer read, as Streamline's own rows_now reads the row), and the row is not
  pending for the queue's restart (its restart_value in the game's build, gpu/vk/menu/framegen.cpp, compared with the
  start's as the menu's slot does): Fixed to Off asks for none, as #2456 has it. The renderer's frames are Streamline's
  then (framegen_now 0, framegen_on false);
- Streamline giving up during the run (on the GPU, or the Upscaler's engine not running here): the hold is back from what
  ran then, as without Streamline.

Steps given with five numbers also check the value frame generation runs at (framegen_running) and whether the row's
restart is pending.

    python -I -B tests/test_framegen_hold.py [--cxx clang++]
"""
import argparse
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import between  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]

FIXTURE = r"""
#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstdlib>
struct { int framegen; } opts;
struct { bool offscreen = false; } dev;
struct { bool failed = false; } fg;
namespace headset { bool on() { return false; } }   /* (vk_headset.h: no headset) */
static int most = 0;        /* (DLSS FG's runtime's most made frames: 0 when it does not make them) */
static int slot_left = 1;   /* (the menu had a slot for the row: menu_row_takes_restart's answer) */
int dlss_fg_most() { return most; }
static int sl_steps = 0;    /* (NVIDIA Streamline makes DLSS FG's frames for the first sl_steps steps, then gives up) */
static int step_at = 0;
bool dlssg_active() { return step_at < sl_steps; }
/* (Frame generation's Auto by DLSS FG, vk_framegen.cpp framegen_auto_dlss_update, in the cut but not run here: none
   settled, so Auto is the renderer's own; test_framegen_auto_dlss.py checks it) */
bool env_value_off(const char*) { return false; }
namespace framegen_rows {
struct AutoSettle { int value = -1; };
int auto_dlss_multiplier(int, int, int) { return 0; }
int auto_settle(AutoSettle& s, int, long long) { return s.value; }
}
int display_refresh_mhz() { return 60000; }
int menu_fps_cap() { return 60; }
int menu_framegen_target() { return 0; }
namespace framegen_auto { int target_fps_of(int) { return 0; } }   /* (Display Hz) */
long long now_ns() { return 0; }
void logf(const char*, ...) {}
int ROW_RESTART(int v);     /* (the row's restart_value in the game's build, gpu/vk/menu/framegen.cpp) */
static int start_kind = -1; /* (the menu's slot: the row's restart_value at the start; -1 no slot) */
bool menu_row_takes_restart(const int* value) {
    if (value != &opts.framegen || !slot_left) return false;
    start_kind = ROW_RESTART(*value);
    return true;
}
RESTART_VALUE
CAPPED
WANTED
int main(int argc, char** argv) {
    if (argc < 6) return 2;
    opts.framegen = atoi(argv[1]);   /* (as the options file had it at the start) */
    const bool fg_restart = atoi(argv[2]) != 0;   /* (the replay's queue's level follows frame generation here) */
    slot_left = atoi(argv[3]);
    most = atoi(argv[4]);
    sl_steps = atoi(argv[5]);
    START
    int fail = 0;
    for (int i = 6; i < argc; i++, step_at++) {   /* (each: the row set to a value, then the multiplier and on/off that run) */
        int menu = 0, now = 0, on = 0, running = 0, pending = 0;
        const int n = sscanf(argv[i], "%d:%d:%d:%d:%d", &menu, &now, &on, &running, &pending);
        if (n != 3 && n != 5) return 2;
        opts.framegen = menu;
        const int ran = framegen_now();
        const bool runs = framegen_on();
        const int as_runs = framegen_running();
        const int waits = start_kind >= 0 && ROW_RESTART(menu) != start_kind;
        if (ran != now || runs != (on != 0) || (n == 5 && (as_runs != running || waits != pending))) {
            fprintf(stderr, "FAIL: started at %s, %s, row set to %d: runs %d (on %d, as it runs %d, restart pending %d), "
                    "expected %d (on %d", argv[1], dlssg_active() ? "Streamline making the frames" : "no Streamline", menu,
                    ran, (int)runs, as_runs, waits, now, on);
            if (n == 5) fprintf(stderr, ", as it runs %d, restart pending %d", running, pending);
            fprintf(stderr, ")\n");
            fail = 1;
        }
    }
    return fail;
}
"""

# (name; start, the row takes a restart, a slot left, DLSS FG's most, the steps NVIDIA Streamline makes the frames for;
# then "row:multiplier that runs:interpolation on", or with ":value as it runs:restart pending" too)
ALWAYS = 99
CASES = [
    ("2x at the start, turned off and back", 2, 1, 1, 0, 0, ["2:2:1", "0:2:1", "3:3:1", "0:3:1", "1:3:1", "8:8:1", "2:2:1"]),
    ("Off at the start, turned on", 0, 1, 1, 0, 0, ["2:0:0", "1:1:1", "4:1:1", "0:0:0", "3:0:0"]),
    ("Auto at the start", 1, 1, 1, 0, 0, ["0:0:0", "2:0:0", "1:1:1", "6:1:1"]),
    ("8x at the start, DLSS FG's runtime making 6x at most", 8, 1, 1, 5, 0, ["8:6:1", "0:6:1", "3:3:1", "0:3:1"]),
    ("the row takes no restart", 2, 0, 1, 0, 0, ["0:0:0", "3:3:1", "1:1:1", "2:2:1"]),
    ("no slot left in the menu for the row", 2, 1, 0, 0, 0, ["0:0:0", "3:3:1", "1:1:1"]),
    ("Off at the start, the row takes no restart", 0, 0, 1, 0, 0, ["2:2:1", "0:0:0"]),
    ("2x at the start without Streamline, the row's restart pending while it holds", 2, 1, 1, 0, 0,
     ["2:2:1:2:0", "0:2:1:2:1", "1:2:1:2:1", "3:3:1:3:0", "0:3:1:3:1", "2:2:1:2:0"]),
    ("Off at the start without Streamline, the row's restart pending while it holds", 0, 1, 1, 0, 0,
     ["2:0:0:0:1", "1:1:1:1:0", "0:0:0:0:0"]),
    ("2x at the start, NVIDIA Streamline making the frames", 2, 1, 1, 0, ALWAYS,
     ["2:0:0:2:0", "0:0:0:0:0", "1:0:0:1:0", "4:0:0:4:0", "0:0:0:0:0", "2:0:0:2:0"]),
    ("2x at the start, Streamline giving up with the row Off", 2, 1, 1, 0, 2,
     ["0:0:0:0:0", "0:0:0:0:0", "0:0:0:0:1", "2:2:1:2:0", "0:2:1:2:1"]),
    ("3x at the start, Streamline giving up at 3x", 3, 1, 1, 0, 1, ["3:0:0:3:0", "3:3:1:3:0", "0:3:1:3:1", "1:3:1:3:1"]),
    ("2x at the start, Streamline making the frames, the row taking no restart", 2, 0, 1, 0, ALWAYS,
     ["0:0:0:0:0", "2:0:0:2:0"]),
]


def row_restart(module):
    """The name of what Frame generation's pending restart compares in the game (#2434: the row is system/graphics', and
    the renderer says the restart pending in its status, framegen_status_bits' LS_FG_WAITS_RESTART)."""
    bits = between(module, "unsigned framegen_status_bits() {", "\n}\n", where="gpu/vk/menu/framegen.cpp")
    named = re.search(r"(\w+)\(opts\.framegen\) != start \? LS_FG_WAITS_RESTART", bits)
    if not named:
        raise SystemExit("FAIL: gpu/vk/menu/framegen.cpp: framegen_status_bits says no restart pending for Frame generation")
    return named.group(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()

    framegen = (ROOT / "gpu/vk/vk_framegen.cpp").read_text(encoding="utf-8")
    main_cpp = (ROOT / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8")
    module = (ROOT / "gpu/vk/menu/framegen.cpp").read_text(encoding="utf-8")
    restart_value = re.search(r"^int framegen_restart_value\(int v\) \{.*\}\n", module, re.M)
    assert restart_value, "gpu/vk/menu/framegen.cpp: no framegen_restart_value"
    capped = between(framegen, "int framegen_capped(int framegen, int dlss_most) {", "FgMaker framegen_maker() {",
                     where="gpu/vk/vk_framegen.cpp")
    wanted = between(framegen, "bool framegen_wanted(int menu_value, int allow) {", "void framegen_idle(bool recorded) {",
                     where="gpu/vk/vk_framegen.cpp")
    start = between(main_cpp, "if (fg_restart && menu_row_takes_restart", "\n", where="gpu/vk/vk_main.cpp")
    # (with no slot left for the row, the device keeps the start's level while frame generation changes at once: the log
    # says so, so a run where the level and frame generation disagree can be read)
    after = between(main_cpp, start, ";\n", where="gpu/vk/vk_main.cpp")[len(start):]
    if not re.match(r"\s*else if \(fg_restart\)\s*logf\(\"vk: frame generation's row has no slot left", after):
        raise SystemExit("FAIL: create_device: where frame generation's row takes no restart for want of a slot, the log does "
                         "not say that the replay's queue keeps its level while frame generation changes at once")
    restart_fn = row_restart(module)
    if not re.search(r"^int %s\(int v\) \{" % restart_fn, restart_value.group(0) + capped, re.M):
        raise SystemExit("FAIL: Frame generation's restart_value in the game's build, %s, is neither "
                         "gpu/vk/menu/framegen.cpp's framegen_restart_value nor in vk_framegen.cpp's hold" % restart_fn)
    source_text = FIXTURE.replace("ROW_RESTART", restart_fn).replace("RESTART_VALUE", restart_value.group(0)) \
        .replace("CAPPED", capped).replace("WANTED", wanted).replace("START", start)
    with tempfile.TemporaryDirectory(prefix="framegen-hold-") as tmp:
        work = Path(tmp)
        source, exe = work / "fixture.cpp", work / "fixture.exe"
        source.write_text(source_text, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++17", "-Wall", "-Wextra", "-Werror", str(source), "-o", str(exe)], check=True)
        failed = []
        for name, *setup, steps in CASES:
            if subprocess.run([str(exe)] + [str(v) for v in setup] + steps, cwd=work).returncode:
                failed.append(name)
    if failed:
        raise SystemExit("FAIL: frame generation turned on or off where its row takes a restart: %d of %d cases: %s" %
                         (len(failed), len(CASES), "; ".join(failed)))
    print("PASS: frame generation turned on or off waits for the restart where its row takes one (a fixed multiplier "
          "against Off and Auto), changes within either at once, DLSS FG's cap still on it; with no restart or no slot, each "
          "change at once; while NVIDIA Streamline makes the frames, no hold and no restart pending for it, the hold back "
          "once Streamline gives up (%d cases)" % len(CASES))


if __name__ == "__main__":
    main()
