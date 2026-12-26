"""Run the painter's texture uploader (gpu/vk/vk_paint.cpp upload) with coherent and noncoherent host caches. headless: with no window (RX_VK_SHOT_MENU's
overlays, recorded on the replay's timeline) what it lets go also waits for the timeline value past its last use. In a window
(the other cases, ring-destroy) what it lets go, a staging buffer or a texture, lives through every present that may still be
on the GPU: present_image's ring of frame slots (vk_replay.cpp present_slots_for, up to vk_internal.h's kPresentSlotsMax
while frame generation runs), whose wait for a slot is all that tells the CPU a copy is done."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block, between   # noqa: E402
from area_settings import SETTINGS_CXX   # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--source", type=Path, default=ROOT)
    p.add_argument("--headers", type=Path, required=True)
    p.add_argument("--cxx", default="g++")
    p.add_argument("--case", default="all")
    p.add_argument("--cache", choices=["all", "coherent", "noncoherent"], default="all")
    a = p.parse_args()
    source = (a.source / "gpu/vk/vk_paint.cpp").read_text(encoding="utf-8")
    texture = block(source, "struct Texture {") + ";\n"
    state = between(source, "uint64_t retired_value()", "void reap(bool all)")
    actual = "\n".join(block(source, marker) for marker in ["void pixels(", "bool give_set(", "bool upload(", "void reap(bool all)"])
    internal = (a.source / "gpu/vk/vk_internal.h").read_text(encoding="utf-8")
    replay = (a.source / "gpu/vk/vk_replay.cpp").read_text(encoding="utf-8")
    slots_max = re.search(r"constexpr int kPresentSlotsMax = (\d+);", internal)
    assert slots_max, "gpu/vk/vk_internal.h: constexpr int kPresentSlotsMax"
    ring = (f"constexpr int kPresentSlotsMax = {slots_max.group(1)};\n" +
            block(replay, "int present_slots_for(", where="gpu/vk/vk_replay.cpp"))
    fixture = SETTINGS_CXX + (ROOT / "tests/ui_texture_upload_test.cpp").read_text(encoding="utf-8")
    fixture = fixture.replace("/* RING */", ring).replace("/* TEXTURE */", texture).replace("/* STATE */", state)
    fixture = fixture.replace("/* UPLOADER */", actual)
    cases = ["rgba-create", "alpha-create", "rgba-dirty", "alpha-dirty", "failure-buffer", "failure-image", "failure-view",
             "failure-descriptor", "destroy", "ring-destroy", "idle", "headless"]
    if a.case != "all":
        assert a.case in cases
        cases = [a.case]
    with tempfile.TemporaryDirectory(prefix="ui-texture-upload-") as temp:
        cpp, exe = Path(temp) / "fixture.cpp", Path(temp) / "fixture.exe"
        cpp.write_text(fixture, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror", "-Wno-missing-field-initializers",
                        "-I" + str(a.headers),
                        str(cpp), "-o", str(exe)], check=True)
        for cache in (["coherent", "noncoherent"] if a.cache == "all" else [a.cache]):
            for case in cases:
                subprocess.run([str(exe), case, cache], check=True, timeout=10)


if __name__ == "__main__":
    main()
