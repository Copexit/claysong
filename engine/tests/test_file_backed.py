"""HOS_FILE_BACKED_READS / HOS_FILE_BACKED_PAGES (play-memory-kill.md section 9): builds and runs tests/file_backed_test.cpp
(host/file_backed.h's range math, gpu/vk/file_backed.h's Spans, its spill on a real file, the spill cap by free storage, and no
spill file left after a kill; no game, no GPU). Linux only.

python -I -B tests/test_file_backed.py [--cxx g++]
"""
import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--cxx", default="g++")
    a = ap.parse_args()
    if not sys.platform.startswith("linux"):
        print("test_file_backed: skipped (Linux only)")
        return 0
    with tempfile.TemporaryDirectory() as d:
        exe = Path(d) / "file_backed_test"
        subprocess.run([a.cxx, "-std=c++20", "-O1", "-Wall", "-D_GNU_SOURCE", str(ROOT / "tests" / "file_backed_test.cpp"),
                        "-o", str(exe)], check=True)
        return subprocess.run([str(exe)]).returncode


if __name__ == "__main__":
    sys.exit(main())
