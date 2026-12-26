"""Which square 2D images are made cube compatible (gpu/vk/cube_compat.h, used by vk_texture.cpp): an ordinary BC-compressed
2D array whose layer count is not a multiple of six is not, on AMD's Windows driver on GCN only (it sampled those wrong
with the bit set: speckled, missing foliage, issues 717 and 2520). Compile and run the rule, and check vk_texture.cpp
asks it and logs a cube view it then refuses. No game or GPU is needed.
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def check_source():
    src = (ROOT / "gpu/vk/vk_texture.cpp").read_text(encoding="utf-8")
    for needle in ('#include "cube_compat.h"',
                   "cube_compat::compatible(",
                   "dev.policy.bc_array_no_cube, d.target == NVN_TEXTURE_TARGET_2D_ARRAY, is_bc(x.format), x.layers)",
                   "made without cube compatibility"):
        if needle not in src:
            raise SystemExit("vk_texture.cpp no longer has: " + needle)
    # (the rule is the driver's, from the policy: a view's log is for those images only)
    if "if (dev.policy.bc_array_no_cube && tex->layers >= 6)" not in src:
        raise SystemExit("vk_texture.cpp logs a refused cube view on every driver")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    check_source()
    with tempfile.TemporaryDirectory(prefix="cube-compat-") as tmp:
        exe = Path(tmp) / "cube-compat"
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror",
                        str(ROOT / "tests/cube_compat_test.cpp"), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
