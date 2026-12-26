"""The pipeline notes' packed records (gpu/vk/note_pack.h): a record is its runs of bytes that are not zero.

Built from the header as the game has it (tests/note_pack_test.cpp): round trips, damaged runs refused, a file of whole
records converted, a part record cut. Synthetic data only. python -I -B tests/test_note_pack.py [--cxx <compiler>]
"""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RUN_ALL_ARGS = ["--cxx", "{cxx}"]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--cxx", default="clang++")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="note-pack-") as tmp:
        exe = Path(tmp) / "check.exe"
        subprocess.run([args.cxx, "-std=c++17", "-O1", "-g", "-Wall", "-Wextra", "-Werror", "-D_CRT_SECURE_NO_WARNINGS",
                        "-I" + str(ROOT / "gpu/vk"), str(ROOT / "tests/note_pack_test.cpp"), "-o", str(exe)], check=True)
        ran = subprocess.run([str(exe), tmp], capture_output=True, text=True, timeout=60)
        if ran.returncode or "ok" not in ran.stdout:
            raise SystemExit("FAIL: the packed notes' checks:\n" + ran.stdout + ran.stderr)
    print("PASS: a note is stored as its runs and read back byte for byte")


if __name__ == "__main__":
    main()
