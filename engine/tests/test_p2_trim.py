"""RX_VK_P2_ZPRE_TRIM / RX_VK_P2_CENSUS (gpu/vk/p2_trim.h): tests/p2_trim_test.cpp runs the table and the census,
and this checks the wiring: the draw path and the replay call it, and both are live flags.
python -I -B tests/test_p2_trim.py [--cxx c++]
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
    replay = (ROOT / "gpu" / "vk" / "vk_replay.cpp").read_text(encoding="utf-8")
    flags = (ROOT / "gpu" / "vk" / "vk_live_flags.h").read_text(encoding="utf-8")
    problems = [what for what, ok in [
        ("vk_draw.cpp does not include p2_trim.h", '#include "p2_trim.h"' in draw),
        ("the replay's indexed draws do not go through p2_zpre_op", "p2_zpre_op(" in replay),
        ("the depth batch does not go through p2_zpre_batch_item", "p2_zpre_batch_item(" in replay),
        ("the presents do not end the trim's frame", replay.count("p2_frame_end(") >= 2),
        ("RX_VK_P2_ZPRE_TRIM is not a live flag", '"RX_VK_P2_ZPRE_TRIM"' in flags),
        ("RX_VK_P2_CENSUS is not a live flag", '"RX_VK_P2_CENSUS"' in flags),
    ] if not ok]
    with tempfile.TemporaryDirectory(prefix="claysong-p2-trim-") as folder:
        exe = Path(folder) / "t"
        r = subprocess.run([cxx, "-std=c++17", "-O0", "-Wall", "-Wextra", "-Werror", str(ROOT / "tests" / "p2_trim_test.cpp"),
                            "-o", str(exe)], capture_output=True, text=True, timeout=120)
        if r.returncode:
            raise SystemExit("FAIL: p2_trim_test.cpp does not compile\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
        print(r.stdout, end="")
        if r.returncode:
            problems.append("p2_trim_test failed")
    if problems:
        raise SystemExit("FAIL:\n  " + "\n  ".join(problems))
    print("PASS: the prepass trim table and the census")


if __name__ == "__main__":
    main()
