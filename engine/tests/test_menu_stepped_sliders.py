"""Commit-on-release rows, the Dynamic resolution toggle, and the Frame generation multiplier's top.

Checks gpu/vk/framegen_rows.h's fixed_top (the multiplier's top, which the renderer's framegen rows read) plus the rows'
declarations (system/graphics, tests/area_settings.py). No game, no Vulkan device.

    python -I -B tests/test_menu_stepped_sliders.py [--cxx g++]
"""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from area_settings import setting  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]

CPP_TEST = r'''
#include "gpu/vk/framegen_rows.h"

#include <cstdio>

static int failures = 0;
#define CHECK(cond, msg) do { if (!(cond)) { std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, msg); failures++; } } while (0)


int main() {
    namespace fgr = mkwvk::framegen_rows;

    // The Frame generation multiplier's top: 8x, or DLSS FG's most + 1 while it caps it (2x at the least)
    CHECK(fgr::fixed_top(0) == 8 && fgr::fixed_top(-1) == 8, "uncapped: 8x");
    CHECK(fgr::fixed_top(5) == 6, "RTX 50: 6x");
    CHECK(fgr::fixed_top(1) == 2, "RTX 40: 2x only");
    CHECK(fgr::fixed_top(9) == 8, "never past 8x");

    if (failures) return 1;
    std::puts("PASS: the frame generation multiplier's top");
    return 0;
}
'''

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()

    # Check required headers exist before compiling so failures on pre-PR main are concise and clear
    for rel in ("gpu/vk/framegen_rows.h",):
        if not (ROOT / rel).is_file():
            raise SystemExit("FAIL: missing %s" % rel)

    # Check the rows' declarations (#2434 f: system/graphics'): Dynamic resolution a toggle, Render resolution and the
    # Frame generation multiplier set on release
    for key, kind, commit in (
        ("dynamic_resolution", "toggle", None),
        ("resolution", "choice", True),
        ("frame_generation_multiplier", "slider", True),
    ):
        row = setting(key)
        if not row:
            raise SystemExit("FAIL: missing menu row %r" % key)
        if row.get("type") != kind:
            raise SystemExit("FAIL: row %r type is %r, expected %r" % (key, row.get("type"), kind))
        if commit is not None and row.get("commitOnRelease") is not commit:
            raise SystemExit("FAIL: row %r commitOnRelease is %r, expected %r" % (key, row.get("commitOnRelease"), commit))

    # (a slider's cell, its label fitted, is the menu mod's now: game/mods/menu, its own tests)
    with tempfile.TemporaryDirectory(prefix="menu-stepped-sliders-") as tmp:
        src = Path(tmp) / "stepped_sliders.cpp"
        exe = Path(tmp) / ("stepped_sliders.exe" if os.name == "nt" else "stepped_sliders")
        src.write_text(CPP_TEST, encoding="utf-8")
        if Path(args.cxx).name.lower() in ("cl", "cl.exe", "clang-cl", "clang-cl.exe"):
            cmd = [args.cxx, "/nologo", "/std:c++20", "/EHsc", "/I" + str(ROOT), str(src),
                   "/Fo" + str(Path(tmp) / "stepped_sliders.obj"), "/Fe" + str(exe)]
        else:
            cmd = [args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-I", str(ROOT), str(src), "-o", str(exe)]
        subprocess.run(cmd, cwd=tmp, check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
