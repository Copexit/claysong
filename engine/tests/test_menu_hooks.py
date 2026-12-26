"""The Insert menu's upscaler and Quality preset hooks, by behaviour (#2434): gpu/vk/menu/upscaler.cpp and preset.cpp built as
the renderer builds them, over stand-ins for the renderer calls they make (dlss_why, fsr4_why, xess_why, upscaler(),
device_vram_bytes, ...: tests/menu_hooks/menu_hooks_test.cpp) and a little <windows.h> of their own
(tests/menu_hooks/windows.h). Checks the rows' help (hn_*: why DLSS, FSR 4 or XeSS is not offered, the Sharpness DLSS
wants, the CNN model under 7 GB), their locks (lock_*, MENU_LOCK by key) and appliers (MENU_SETTINGS), and Auto (this
PC)'s renderer part (auto_chosen). No game or GPU.

python -I -B tests/test_menu_hooks.py [--cxx g++] --headers <Vulkan-Headers/include>
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]
HOOKS = ROOT / "tests" / "menu_hooks"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    parser.add_argument("--headers", required=True, help="the Vulkan headers' include folder")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="menu-hooks-") as tmp:
        exe = Path(tmp) / "menu-hooks"
        subprocess.run([args.cxx, "-std=c++20", "-O0", "-pthread", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function",
                        "-Wno-missing-field-initializers", "-DVK_NO_PROTOTYPES",
                        "-I", str(HOOKS), "-I", args.headers, "-I", str(ROOT / "gpu" / "vk"),
                        str(HOOKS / "menu_hooks_test.cpp"), str(ROOT / "gpu" / "vk" / "menu" / "preset.cpp"),
                        "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
