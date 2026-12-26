"""The scene's depth for a mod's screen effect at beforeUpscale (gfx.effect's inputs: ["depth"]; gpu/vk/fx_depth.h,
vk_effects.cpp; docs/modding/gfx.md "The scene's depth").

tests/fx_depth_test.cpp runs the game-free half: binding 1 is the depth only for an effect that asked, a depth pass is
taken only at beforeUpscale with the picture and the depth as its inputs and depthModel inside its block, an output
effect's pass asks for neither, and depthModel's model with the template's linearDepth gives back the distance a depth was
stored at (reversed or not, a far plane or none). The source checks hold the wiring: nothing is kept for the depth with no
effect asking (fx_depth_wanted, one relaxed load beside the others in temporal_note_scene_draw), the depth bound only for an
effect that asked, and the docs' template.
python -I -B tests/test_fx_depth.py [--cxx c++]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


def check_sources():
    problems = []

    def check(ok, what):
        if not ok:
            problems.append(what)

    fx = read("gpu/vk/vk_effects.cpp")
    check("fx_depth::inputs_ok(info.inputs, ef.depth.depth)" in fx,
          "vk_effects.cpp make_effect does not hold binding 1 to the effects that asked for the depth")
    check("bool fx_depth_wanted() { return any_depth.load(std::memory_order_relaxed); }" in fx,
          "fx_depth_wanted is not one relaxed load")
    check("deep ? 2 : 1" in fx, "vk_effects.cpp pushes the depth for effects that did not ask")
    temporal = read("gpu/vk/vk_temporal.cpp")
    check("!fx_depth_wanted()" in temporal, "temporal_note_scene_draw keeps no scene camera for the effects' depth")
    check("bool temporal_scene_depth(const Texture* in, TemporalScene& out) {" in temporal and
          "c.depth_gen != texture_destroy_generation()" in temporal.split("bool temporal_scene_depth(")[1][:900],
          "temporal_scene_depth hands out a depth destroyed since")
    gfx = read("docs/modding/gfx.md")
    check("float linearDepth(vec2 uv)" in gfx and "inputs: [\"depth\"]" in gfx, "gfx.md has no depth template")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    args = parser.parse_args()
    cxx = shutil.which(args.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + args.cxx)
    problems = check_sources()
    with tempfile.TemporaryDirectory(prefix="claysong-fx-depth-") as folder:
        exe = Path(folder) / "t"
        r = subprocess.run([cxx, "-std=c++17", "-O0", "-Wall", "-Wextra", "-Werror", "-I", str(ROOT / "gpu/vk"),
                            str(ROOT / "tests" / "fx_depth_test.cpp"), "-o", str(exe)],
                           capture_output=True, text=True, timeout=120)
        if r.returncode:
            raise SystemExit("FAIL: fx_depth_test.cpp does not compile\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
        print(r.stdout, end="")
        if r.returncode:
            problems.append("fx_depth_test failed")
    if problems:
        raise SystemExit("FAIL:\n  " + "\n  ".join(problems))
    print("PASS: the scene's depth is offered to the effects that ask, at beforeUpscale, and costs nothing otherwise")


if __name__ == "__main__":
    main()
