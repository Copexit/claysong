"""Mods' World roots tested against the game's scene depth (gpu/vk/world_depth.h, vk_world_depth.cpp; docs/modding/ui.md).

Labels over enemies showed through walls: the World roots were drawn over the picture with nothing to say what is in front.
The renderer now copies a few depth texels around each root's point out of the frame's scene depth at its gameplay upscale
and reads the copy a frame or more later, never waiting on the GPU. tests/world_depth_test.cpp runs the math and the copies'
ring (the depth's model against the game's projection, the formats, occlusion and its bias, the taps, the modes, the easing,
a slot a frame and none read before the GPU has done it). The source checks hold the wiring: no wait on the GPU (no fence or
timeline wait in vk_world_depth.cpp, the copy read only past vk_timeline_completed), the copy at the gameplay upscale's
dispatch before any upscaler takes it, nothing with no World root (one relaxed load: world_depth_wanted), the scene camera
taken for it with no engine too, and architecture.md's rule for it.
python -I -B tests/test_world_depth.py [--cxx c++]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block   # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


def check_sources():
    problems = []

    def check(ok, what):
        if not ok:
            problems.append(what)

    wd = read("gpu/vk/vk_world_depth.cpp")
    for wait in ("vkWaitForFences", "vk_timeline_wait", "vkWaitSemaphores", "vk_part_wait"):
        check(wait not in wd, "gpu/vk/vk_world_depth.cpp waits on the GPU (%s): the copy is read only once done" % wait)
    collect = block(wd, "bool world_depth_collect(std::vector<std::pair<uint64_t, float>>& out) {")
    check("s.ring.ready(vk_timeline_completed())" in collect and "invalidate_mapped(" in collect,
          "world_depth_collect does not read only a copy the timeline has passed, after invalidate_mapped")
    record = block(wd, "void world_depth_record(")
    check(record.index("if (!wanted.load(std::memory_order_relaxed)) return;") < record.index("std::lock_guard"),
          "world_depth_record takes its lock with no World root asking")
    check("s.ring.record(vk_retirement_value())" in record and "host_read_barrier(" in record and
          "VK_IMAGE_LAYOUT_GENERAL" in record,
          "world_depth_record does not copy from the GENERAL depth with the recording's value and a host-read barrier")
    publish = block(wd, "void world_depth_publish(const std::vector<WorldAnchor>& anchors) {")
    check("if (anchors.empty() && !wanted.load(std::memory_order_relaxed)) return;" in publish,
          "world_depth_publish takes its lock with nothing to publish")

    draw = read("gpu/vk/vk_draw.cpp")
    at = block(draw, "static void world_depth_at(VkCommandBuffer cmd, const NvnState& s, const Program& p) {")
    check(at[at.index("{") + 1:].lstrip().startswith("if (!world_depth_wanted() || p.stages.empty()) return;"),
          "vk_draw.cpp world_depth_at does more than one relaxed load with no World root")
    check("temporal_world_depth(cmd, known, in, out, level);" in at, "world_depth_at does not hand the dispatch on")
    disp = draw[draw.index("Texture* const picture = upscale_picture(s, p, &picture_level"):]   # (the screen effects' input too: gfx.md)
    check(disp.index("world_depth_at(cmd, s, p);") < disp.index("if (fsr3_stand_in(cmd, s, p))"),
          "vk_draw.cpp: the World roots' copy is not made before an upscaler takes the gameplay upscale")
    check("temporal_world_depth(cmd, false, src, dst, 0);" in draw,
          "vk_draw.cpp: the upscale networks that did not translate here get no World roots' copy")

    temporal = read("gpu/vk/vk_temporal.cpp")
    note = block(temporal, "void temporal_note_scene_draw(")
    check("!world_depth_wanted()" in note, "temporal_note_scene_draw takes no scene camera for the World roots with no engine")
    twd = block(temporal, "void temporal_world_depth(")
    check(twd[twd.index("{") + 1:].lstrip().startswith("if (!world_depth_wanted() || !in || !out) return;") and
          "note_output(out, out_level);" in twd and "c.depth_gen != texture_destroy_generation()" in twd and
          "world_depth_record(" in twd,
          "temporal_world_depth: not one load with no root, or the output not noted, or a destroyed depth copied")
    check("s.cam.valid = false" not in twd, "temporal_world_depth takes the frame's camera from the upscalers after it")

    ui = read("gpu/vk/vk_ui.cpp")
    tick = block(ui, "void occlusion_tick(const MkwUiFrame* f, bool scene_ok) {")
    check("if (!anchors.empty() || !occlusion.empty()) world_depth_publish(anchors);" in tick and
          "if (!occlusion.empty() && world_depth_collect(got))" in tick,
          "vk_ui.cpp occlusion_tick does not publish UI's World roots, or collects with none asking")

    arch = read("docs/dev/reference/architecture.md")
    check("5. **The World roots' depth test never waits" in arch, "architecture.md has no rule 5 for the World roots' test")
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    args = parser.parse_args()
    cxx = shutil.which(args.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + args.cxx)
    problems = check_sources()
    with tempfile.TemporaryDirectory(prefix="claysong-world-depth-") as folder:
        exe = Path(folder) / "t"
        r = subprocess.run([cxx, "-std=c++17", "-O0", "-Wall", "-Wextra", "-Werror",
                            str(ROOT / "tests" / "world_depth_test.cpp"), "-o", str(exe)],
                           capture_output=True, text=True, timeout=120)
        if r.returncode:
            raise SystemExit("FAIL: world_depth_test.cpp does not compile\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
        print(r.stdout, end="")
        if r.returncode:
            problems.append("world_depth_test failed")
    if problems:
        raise SystemExit("FAIL:\n  " + "\n  ".join(problems))
    print("PASS: the World roots are tested against the scene's depth without a wait, and nothing runs with none")


if __name__ == "__main__":
    main()
