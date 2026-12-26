"""Compile and run the SIEVE eviction and VRAM size-class rules (gpu/vk/sieve_evict.h, gpu/vk/vram_size_class.h; no game/GPU required).

python -I -B tests/test_sieve_and_size_class.py [--cxx g++]
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="sieve-size-class-") as tmp:
        exe = Path(tmp) / "sieve-size-class"
        subprocess.run(
            [args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", str(ROOT / "tests/test_sieve_and_size_class.cpp"), "-o", str(exe)],
            check=True,
        )
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
