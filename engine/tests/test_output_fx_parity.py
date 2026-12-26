"""Pixel parity of the CRT filter's and Colour vision's output effects with the renderer's old passes, on a Vulkan device,
without the game.

The old passes are tests/fixtures/output_fx_parity (the renderer's crt_*.comp, colour_vision.frag and hdr_encode.comp with
the correction fused in, as they were); the new ones are what ships: gen/shaders/mods/crt/effects/*.glsl.spv,
gen/shaders/mods/colour-vision/effects/correct.glsl.spv (gen-shaders), gpu/vk/shaders/fx.vert, hdr_encode.comp's HDR_NITS variant and
hdr_pq.comp, hdr_encode.comp's HDR_NITS32 variant. tests/output_fx_parity_gpu.cpp draws each case both ways, as the renderer records them, over synthetic
pictures: every CRT filter at each lines setting at 720p and 1080p, a picture larger and one smaller than the window;
each colour vision mode on the SDR picture (the same size, and scaled), in Expanded HDR at 100% and 150% contrast and in
Native HDR. Each output may differ from the old by one step at most (8-bit, or a 10-bit PQ code): the passes run in
other pipeline stages (fragment, not compute); the colour vision mod's nits go through RGBA32F images (nitsFormat), as on a GPU
that is not small.

Needs glslangValidator, a Vulkan 1.3 device, loader and headers: run_vulkan_fixtures.py runs it on lavapipe.

    python -I -B tests/test_output_fx_parity.py --headers <Vulkan-Headers include> [--device llvmpipe] [--glslang glslangValidator]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]
# (a GPU)
RUN_ALL_SKIP = {
    "linux": "needs a Vulkan 1.3 device and glslangValidator",
    "windows": "needs a Vulkan 1.3 device and glslangValidator",
}

ROOT = Path(__file__).resolve().parents[1]
OLD = ROOT / "tests/fixtures/output_fx_parity"
SHADERS = ROOT / "gpu/vk/shaders"


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default=os.environ.get("CXX") or shutil.which("clang++") or "g++")
    p.add_argument("--headers", type=Path, required=True)
    p.add_argument("--glslang", default=shutil.which("glslangValidator") or "glslangValidator")
    p.add_argument("--device", help="case-insensitive device-name substring; no fallback to another device")
    a = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="output-fx-parity-") as tmp:
        t = Path(tmp)

        def glslang(src, out, *extra):
            subprocess.run([a.glslang, "-V", "--target-env", "vulkan1.2", *extra, "-o", str(t / out), str(src)],
                           check=True, capture_output=True)
        for name in ("downsample", "lottes", "hyllian", "zfast"):
            glslang(OLD / f"old_crt_{name}.comp", f"old_crt_{name}.spv")
            shutil.copy(ROOT / f"gen/shaders/mods/crt/effects/{name}.glsl.spv", t / f"new_{name}.spv")
        glslang(OLD / "old_colour_vision.frag", "old_cv.spv")
        glslang(OLD / "old_hdr_encode.comp", "old_hdr.spv")
        shutil.copy(ROOT / "gen/shaders/mods/colour-vision/effects/correct.glsl.spv", t / "new_cv.spv")
        glslang(SHADERS / "clear.vert", "clear_vert.spv")
        glslang(SHADERS / "fx.vert", "fx_vert.spv")
        glslang(SHADERS / "hdr_encode.comp", "hdr_nits32.spv", "-DHDR_NITS", "-DHDR_NITS32")
        glslang(SHADERS / "hdr_pq.comp", "hdr_pq.spv")
        exe = t / "parity.exe"
        loader = [str(Path(os.environ.get("WINDIR", "C:/Windows")) / "System32/vulkan-1.dll")] if sys.platform == "win32" else ["-lvulkan"]
        subprocess.run([a.cxx, "-std=c++17", "-O2", "-Wall", "-Wextra", "-Werror", "-Wno-missing-field-initializers",
                        "-I" + str(a.headers), str(ROOT / "tests/output_fx_parity_gpu.cpp"), *loader, "-o", str(exe)],
                       check=True, timeout=120)
        cmd = [str(exe), str(t)] + (["--device", a.device] if a.device else [])
        sys.exit(subprocess.run(cmd, timeout=1800).returncode)


if __name__ == "__main__":
    main()
