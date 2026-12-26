"""The HDR10 swapchain's metadata (gpu/vk/hdr_metadata.h, tests/hdr_metadata_test.cpp): Rec. 2020, the peak the game is
told as the mastering peak and MaxCLL, the paper white as MaxFALL, the PQ encode; and its wiring in vk_main.cpp.
python -I -B tests/test_hdr_metadata.py [--cxx c++]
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
    problems = []
    main_cpp = (ROOT / "gpu" / "vk" / "vk_main.cpp").read_text(encoding="utf-8")
    for needle, why in [("optional(VK_EXT_HDR_METADATA_EXTENSION_NAME, hdr_metadata_ext)", "VK_EXT_hdr_metadata is not enabled"),
                        ("hdr_metadata_apply();   // (claysong: the HDR10 swapchain's metadata)", "create_swapchain sets no metadata")]:
        if needle not in main_cpp:
            problems.append(why)
    if "hdr_metadata_apply();" not in (ROOT / "gpu" / "vk" / "vk_replay.cpp").read_text(encoding="utf-8"):
        problems.append("do_present does not refresh the metadata when the peak or paper white changes")
    with tempfile.TemporaryDirectory(prefix="claysong-hdr-metadata-") as folder:
        exe = Path(folder) / "t"
        r = subprocess.run([cxx, "-std=c++17", "-O0", "-Wall", "-Wextra", "-Werror",
                            str(ROOT / "tests" / "hdr_metadata_test.cpp"), "-o", str(exe)],
                           capture_output=True, text=True, timeout=120)
        if r.returncode:
            raise SystemExit("FAIL: hdr_metadata_test.cpp does not compile\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
        print(r.stdout + r.stderr, end="")
        if r.returncode:
            problems.append("hdr_metadata_test failed")
    if problems:
        raise SystemExit("FAIL:\n  " + "\n  ".join(problems))
    print("PASS: the HDR10 metadata and its wiring")


if __name__ == "__main__":
    main()
