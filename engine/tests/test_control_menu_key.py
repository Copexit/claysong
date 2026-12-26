"""The control bridge's menu_key command, game-free: its key names (host/control_menu_key.h) as the Insert menu's
Windows virtual keys, compiled and run as tests/control_menu_key_test.c; and that host/control.c dispatches menu_key
to the game's menu_key hook, which host/control.c's game table gives hos_vk_note_bridge_key_press (the renderer's
bridge presses, which count without a window or the focus: gpu/vk/vk_api.h mkw_vk_key_press_counts).

    python -I -B tests/test_control_menu_key.py [--cc CC]
"""
import argparse
import os
import subprocess
import sys
import tempfile

RUN_ALL_ARGS = ["--cc", "{cc}"]
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--cc", default="cc")
    a = p.parse_args()
    with open(os.path.join(ROOT, "host", "control.c"), encoding="utf-8") as f:
        control = f.read()
    for needle in ('else if (!strcmp(cmd, "menu_key")) cmd_menu_key(ci, &d, req, id);',
                   ".menu_key = hos_vk_note_bridge_key_press,", "hos_menu_key_vk(name)"):
        if needle not in control:
            sys.exit("FAIL host/control.c lacks %s" % needle)
    with tempfile.TemporaryDirectory() as d:
        exe = os.path.join(d, "menu_key_test" + (".exe" if os.name == "nt" else ""))
        subprocess.run([a.cc, "-std=c11", "-Wall", "-Werror", os.path.join(ROOT, "tests", "control_menu_key_test.c"), "-o", exe],
                       check=True)
        r = subprocess.run([exe], capture_output=True, text=True)
        print(r.stdout, end="")
        sys.exit(r.returncode)


if __name__ == "__main__":
    main()
