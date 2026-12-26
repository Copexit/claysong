"""A run with no window (HOS_HEADLESS) starts with frame generation off, as it runs: its saved multiplier asks no global
priority for the replay's queue, and the menu's row takes no restart for it.

Frame generation runs in a window only (vk_framegen.cpp framegen_on: never offscreen), but vk_main.cpp's create_device
read the menu's saved multiplier as frame generation at the start (device_policy.h framegen_at_start) and whether the
replay's queue's level follows it (replay_priority_follows_framegen) from the menu and RX_VK_FRAMEGEN alone. A run with
no window and 2x saved, as scripted and A/B runs are (scripts/devtools/ab.py --headless, claysong_bridge.py --headless),
then made the replay's queue at global priority low with NVIDIA's driver on Windows, which a run on main does not ask,
while no frame was generated; and the menu's Frame generation row took a restart that had nothing to wait for.

create_device's lines (frame generation at the start, the Debug tab's Game queue priority row, and whether the level
follows frame generation) are cut out of the source and compiled with the real device_policy.h and claysong_env.h, on facts
for NVIDIA's driver on Windows; each case runs them with its own environment and checks frame generation at the start, the
replay's queue's level the policy asks, and whether it follows frame generation (the row's restart). With the Game queue
priority row at Low:
- in a window, 2x saved: 2x at the start, low, follows (HOS_HEADLESS=0 is a window: the switches' rule);
- with no window, 2x, Auto or Off saved: off at the start, no level asked, the row takes no restart;
- RX_VK_FRAMEGEN=0 keeps it off as before; Off saved in a window still follows (the level looked for, the row's restart).
With the row at Off, as it is by default, no level is asked and nothing follows frame generation, in a window or not.

    python -I -B tests/test_framegen_windowless_start.py --headers <Vulkan-Headers include> [--cxx clang++]
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import between  # noqa: E402
from area_settings import SETTINGS_CXX  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu/vk"

FIXTURE = r"""
/* SETTINGS */
#include <cstdio>
#include <cstdlib>
#include "claysong_env.h"
#include "device_policy.h"
using namespace mkwvk;
struct { int framegen = 0; } opts;
LsSettings& start_settings = mkwvk::test_settings();   /* (the start's snapshot, settings_start()'s) */
struct { DevicePolicy policy; } dev;   /* (no switch set: RX_VK_QUEUE_PRIORITY unset) */
int main(int argc, char** argv) {
    if (argc < 2) return 2;
    if (argc < 3) return 2;
    opts.framegen = std::atoi(argv[1]);   /* (the menu's row, and the Game queue priority as the run started) */
    start_settings.game_queue_priority = std::atoi(argv[2]);
    {
        DeviceFacts pf;
        pf.windows = true, pf.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY;
        START;
        ROW
        (void)start_settings;
        dev.policy = device_policy(pf);
        std::printf("%d %u ", pf.framegen, (unsigned)dev.policy.replay_queue_priority);
    }
    {
        DeviceFacts pf;
        pf.windows = true, pf.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY;
        ROW
        FOLLOWS;
        std::printf("%d\n", (int)follows_fg);
    }
    return 0;
}
"""

LOW = 128   # (VK_QUEUE_GLOBAL_PRIORITY_LOW_KHR)

# (name; the menu's saved Frame generation; the Game queue priority row (0 Off, 1 Low); the environment; frame generation
# at the start, the replay's queue's level, follows)
CASES = [
    ("2x in a window", 2, 1, {}, (2, LOW, 1)),
    ("2x with no window", 2, 1, {"HOS_HEADLESS": "1"}, (0, 0, 0)),
    ("2x, HOS_HEADLESS=0 (a window)", 2, 1, {"HOS_HEADLESS": "0"}, (2, LOW, 1)),
    ("Auto with no window", 1, 1, {"HOS_HEADLESS": "1"}, (0, 0, 0)),
    ("Off with no window", 0, 1, {"HOS_HEADLESS": "1"}, (0, 0, 0)),
    ("3x kept off by RX_VK_FRAMEGEN=0", 3, 1, {"RX_VK_FRAMEGEN": "0"}, (0, 0, 0)),
    ("Off in a window", 0, 1, {}, (0, 0, 1)),
    ("2x in a window, the row at Off", 2, 0, {}, (2, 0, 0)),
    ("Off in a window, the row at Off", 0, 0, {}, (0, 0, 0)),
    ("2x with no window, the row at Off", 2, 0, {"HOS_HEADLESS": "1"}, (0, 0, 0)),
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--headers", type=Path, required=True)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()

    main_cpp = (VK / "vk_main.cpp").read_text(encoding="utf-8")
    start = between(main_cpp, "pf.framegen = ", ";\n", where="gpu/vk/vk_main.cpp")
    follows = between(main_cpp, "const bool follows_fg = ", ";\n", where="gpu/vk/vk_main.cpp")
    # (the row into the facts, where create_device has it: none before, where the row's Low was every run's)
    row = ("pf.game_queue_low = " + between(main_cpp, "pf.game_queue_low = ", ";\n", where="gpu/vk/vk_main.cpp") + ";"
           if "pf.game_queue_low = " in main_cpp else "")
    source_text = FIXTURE.replace("START", start).replace("ROW", row).replace("FOLLOWS", follows).replace("/* SETTINGS */", SETTINGS_CXX)
    with tempfile.TemporaryDirectory(prefix="framegen-windowless-") as tmp:
        work = Path(tmp)
        source, exe = work / "fixture.cpp", work / "fixture.exe"
        source.write_text(source_text, encoding="utf-8")
        r = subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-I" + str(VK), "-I" + str(VK / "compat"),
                            "-I" + str(args.headers), str(source), "-o", str(exe)], capture_output=True, text=True, timeout=300)
        if r.returncode:
            print(r.stdout + r.stderr)
            raise SystemExit("the fixture did not build")
        base = {k: v for k, v in os.environ.items() if k not in ("HOS_HEADLESS", "RX_VK_FRAMEGEN", "RX_VK_QUEUE_PRIORITY")}
        failed = []
        for name, menu, row, environment, want in CASES:
            out = subprocess.run([str(exe), str(menu), str(row)], env={**base, **environment}, cwd=work, capture_output=True,
                                 text=True, timeout=30, check=True).stdout.split()
            got = tuple(int(v) for v in out)
            if got != want:
                failed.append("%s: frame generation at the start %d, level %d, follows %d; expected %d, %d, %d" %
                              ((name,) + got + want))
    if failed:
        raise SystemExit("FAIL: frame generation at the start with and without a window: %d of %d cases:\n  %s" %
                         (len(failed), len(CASES), "\n  ".join(failed)))
    print("PASS: with no window (HOS_HEADLESS) frame generation is off at the start whatever the menu saved: no global "
          "priority asked for the replay's queue, no restart for its row; in a window as before, the Game queue priority "
          "row at Low; at Off nothing asked nor followed (%d cases)" % len(CASES))


if __name__ == "__main__":
    main()
