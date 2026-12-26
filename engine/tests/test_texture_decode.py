"""The renderer's CPU texture decoder for the game side's upscale recipes (gpu/vk/texture_decode.cpp mkwvk_texture_decode,
gpu/vk/vk_api.h): hand-built plain, BC1 to BC5, BC7 and ASTC blocks, stored block-linear, decoded and compared
(tests/test_texture_decode.cpp). Then host/rx_backend.c's hos_texture_decode by its text: the decoder looked up when the
back end loads, -2 before then and -3 when there will be none. No game, no GPU.

    python -I -B tests/test_texture_decode.py [--cxx c++]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from srccut import block

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def check_source():
    backend = (ROOT / "host/rx_backend.c").read_text(encoding="utf-8")
    load = block(backend, "static const MkwVkRenderer *load_vulkan(const char *dll) {")
    if 'GetProcAddress(m, "mkwvk_texture_decode")' not in load or load.index("mkwvk_texture_decode") > load.index("init(&vk_host)"):
        raise SystemExit("FAIL: host/rx_backend.c: load_vulkan must take the decoder when the back end loads, before its start")
    decode = block(backend, "int hos_texture_decode(")
    if "? -3 : -2" not in decode:
        raise SystemExit("FAIL: host/rx_backend.c: hos_texture_decode must answer -2 before the back end loads, -3 with none")
    if "int hos_texture_decode(uint32_t format" not in (ROOT / "host/game_host.h").read_text(encoding="utf-8"):
        raise SystemExit("FAIL: host/game_host.h must give the game side hos_texture_decode")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    args = parser.parse_args()
    check_source()
    cxx = shutil.which(args.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + args.cxx)
    vk = ROOT / "gpu" / "vk"
    with tempfile.TemporaryDirectory(prefix="claysong-texture-decode-") as folder:
        exe = Path(folder) / "t"
        r = subprocess.run([cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror", "-I", str(vk), "-I", str(ROOT / "host" / "posix"),
                            str(ROOT / "tests" / "test_texture_decode.cpp"), str(vk / "texture_decode.cpp"),
                            str(vk / "texdecode" / "block_linear.cpp"), str(vk / "texdecode" / "astc.cpp"), "-o", str(exe)],
                           capture_output=True, text=True, timeout=300)
        if r.returncode:
            raise SystemExit("FAIL: test_texture_decode.cpp does not compile\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=300)
        print(r.stdout, end="")
        if r.returncode:
            raise SystemExit("FAIL: test_texture_decode failed\n" + r.stderr)


if __name__ == "__main__":
    main()
