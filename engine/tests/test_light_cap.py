"""RX_VK_LIGHT_CAP / RX_VK_LIGHT_COUNT_STATS (gpu/vk/light_cap.h): tests/light_cap_test.cpp runs the cap and the histogram,
and this checks the wiring: uniform_range lowers the cap only in its own copy of c6, and both are live flags.
python -I -B tests/test_light_cap.py [--cxx c++]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    args = parser.parse_args()
    cxx = shutil.which(args.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + args.cxx)
    draw = (ROOT / "gpu" / "vk" / "vk_draw.cpp").read_text(encoding="utf-8")
    flags = (ROOT / "gpu" / "vk" / "vk_live_flags.h").read_text(encoding="utf-8")
    problems = [what for what, ok in [
        ("vk_draw.cpp does not include light_cap.h", '#include "light_cap.h"' in draw),
        ("uniform_range does not patch its copy of c6", "light_cap::patch(cur->mapped + at, n, cap, &was)" in draw),
        ("RX_VK_LIGHT_CAP is not a live flag", '"RX_VK_LIGHT_CAP"' in flags),
        ("RX_VK_LIGHT_COUNT_STATS is not a live flag", '"RX_VK_LIGHT_COUNT_STATS"' in flags),
    ] if not ok]
    with tempfile.TemporaryDirectory(prefix="claysong-light-cap-") as folder:
        exe = Path(folder) / "t"
        r = subprocess.run([cxx, "-std=c++17", "-O0", "-Wall", "-Wextra", "-Werror", str(ROOT / "tests" / "light_cap_test.cpp"),
                            "-o", str(exe)], capture_output=True, text=True, timeout=120)
        if r.returncode:
            raise SystemExit("FAIL: light_cap_test.cpp does not compile\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
        print(r.stdout, end="")
        if r.returncode:
            problems.append("light_cap_test failed")
    if problems:
        raise SystemExit("FAIL:\n  " + "\n  ".join(problems))
    print("PASS: the light cap and the light stats")


if __name__ == "__main__":
    main()
