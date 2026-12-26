"""The Frame generation row stops at DLSS Frame Generation's runtime while DLSS FG makes the frames.

NGX tells the most frames its runtime makes between two of the game's (MultiFrameCountMax: 5 on an RTX 50's, 1 on an
RTX 40's). Past it NGX was asked for no set at all (vk_dlss.cpp dlss_fg_frames: FG_SKIP_TOO_MANY) and the renderer's own
frame generation made every frame, with DLSS FG chosen: 7x and 8x on an RTX 50 were never DLSS FG. Now the fixed
multiplier frame generation runs at, framegen_now (gpu/vk/vk_framegen.cpp), is the row's, but at most the runtime's most
+ 1 while DLSS FG makes the frames; Off and Auto as they are; a saved value past it is kept (another engine runs it) and
is shown and run as that top.

The real framegen_capped is compiled and run: 6x at most on a runtime that makes 5, 2x on one that makes 1, the row's
value while the most is not known (0: NGX not asked yet, or another engine). The text checks: vk_dlss.cpp's
dlss_fg_most gives the runtime's most only while DLSS-G is asked for and can run, from a temporal Upscaler's inputs (0 in a
build without it);
multiplier(), swapchain_framegen(), swapchain_dlssg(), create_swapchain's set_too_big and present_image's swapchain key
take framegen_now(); the multiplier's declaration stops at the capabilities' dlssFgMost, the runtime's most + 1 (#2434 f:
system/graphics' rows, api settings/decl.rs choice_top).

    python -I -B tests/test_framegen_dlss_cap.py [--cxx g++]
"""
import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from menu_model_fixture import menu_sources  # noqa: E402
from area_settings import setting  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import between, block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]

MAIN = r"""
#include <cstdio>
static int failures = 0;
#define CHECK(c) do { if (!(c)) { std::printf("FAIL line %d: %s\n", __LINE__, #c); failures++; } } while (0)
int main() {
    /* an RTX 50's runtime: 5 made frames at most, so 6x */
    CHECK(framegen_capped(8, 5) == 6 && framegen_capped(7, 5) == 6 && framegen_capped(6, 5) == 6);
    CHECK(framegen_capped(5, 5) == 5 && framegen_capped(2, 5) == 2);
    /* an RTX 40's: 1 at most, so 2x */
    CHECK(framegen_capped(8, 1) == 2 && framegen_capped(4, 1) == 2 && framegen_capped(2, 1) == 2);
    /* not known yet, or another engine: the row's */
    CHECK(framegen_capped(8, 0) == 8 && framegen_capped(3, 0) == 3);
    /* Off and Auto as they are */
    CHECK(framegen_capped(0, 5) == 0 && framegen_capped(1, 5) == 1 && framegen_capped(1, 1) == 1);
    if (failures) return 1;
    std::puts("PASS: DLSS FG's multiplier stops at its runtime's most + 1");
    return 0;
}
"""


def check_sources(framegen, main_cpp, dlss, menu, replay):
    mult = block(framegen, "int multiplier() {", where="gpu/vk/vk_framegen.cpp")
    assert "framegen_now()" in mult and "opts.framegen" not in mult, \
        "multiplier: frame generation runs at framegen_now(), the row's capped by DLSS FG's runtime"
    now = block(framegen, "int framegen_now() {", where="gpu/vk/vk_framegen.cpp")
    assert "framegen_capped(framegen_running(), dlss_fg_most())" in now, \
        "framegen_now: the row's value as it runs (framegen_running), capped while DLSS FG makes them"
    sf = block(main_cpp, "int swapchain_framegen() {", where="gpu/vk/vk_main.cpp")
    assert "framegen_now()" in sf and "opts.framegen" not in sf, "swapchain_framegen: the images for the capped multiplier"
    sd = block(main_cpp, "bool swapchain_dlssg() {", where="gpu/vk/vk_main.cpp")
    assert "dlss_fg_runs(framegen_now() - 1)" in sd, "swapchain_dlssg: V-Sync Auto's FIFO for DLSS-G at the capped multiplier"
    assert "(uint32_t)std::max(framegen_now(), 0) > caps.maxImageCount" in main_cpp, \
        "create_swapchain: set_too_big is the set as it runs (a saved 8x that DLSS FG makes at 6x is a set of 6)"
    key = between(replay, "const int framegen = framegen_now();", "const bool vsync_changed")
    assert "(framegen > 4 ? framegen * 256 : 0)" in key and "opts.framegen" not in key, \
        "present_image: the swapchain is made again when the multiplier as it runs changes past 4x"
    most = [b for b in dlss.split("int dlss_fg_most() {")[1:]]
    assert len(most) == 2, "vk_dlss.cpp: dlss_fg_most with NVIDIA's SDK and without it"
    real = block(dlss, "int dlss_fg_most() {\n    //", where="gpu/vk/vk_dlss.cpp")
    # (through NVIDIA Streamline, vk_dlssg.cpp: its DLSS-G's most, which the multiplier's row stops at as at NGX's)
    for part in ("if (dlssg_active()) return fg_chosen() && temporal_wanted() ? dlssg_frames_most() : 0;",
                 "fg_asked()", "dlss_why() != DLSS_OK", "!temporal_wanted()", "start_failed", "most_known"):
        assert part in real, "dlss_fg_most: " + part
    assert "int dlss_fg_most() { return 0; }" in dlss, "vk_dlss.cpp: 0 in a build without NVIDIA's SDK"
    frames = block(dlss, "int dlss_fg_frames(VkCommandBuffer cmd,", where="gpu/vk/vk_dlss.cpp")
    too_many = frames[frames.index("if ((unsigned)count > g.most) {"):]
    assert too_many.index("if (!temporal_wanted()) return g.no_inputs++, skip(FG_SKIP_INPUTS);") < \
        too_many.index("skip(FG_SKIP_TOO_MANY)"), \
        "dlss_fg_frames: without a temporal Upscaler (no cap) the reason is the inputs, not the runtime's most"
    # (#2434 f: the rows are system/graphics' declarations: Frame generation Off, Auto or Fixed, its multiplier a slider
    # whose top is the capabilities' dlssFgMost (api settings/decl.rs choice_top: the runtime's most + 1), which the
    # renderer gives from dlss_fg_most; a saved value past it is kept and run as the top, framegen_now above)
    mode, mult_row = setting("frame_generation"), setting("frame_generation_multiplier")
    assert mode and mode.get("options") == ["Off", "Auto", "Fixed"], "Frame generation: Off, Auto or Fixed"
    assert mult_row and mult_row.get("choiceTop") == "dlssFgMost" and (mult_row["min"], mult_row["max"]) == (2, 8), \
        "Frame generation multiplier: 2x to 8x, its top DLSS FG's"
    decl = (ROOT / "game/crates/api/src/settings/decl.rs").read_text(encoding="utf-8")
    assert '"dlssFgMost" if dlss_fg_most > 0 => Some((dlss_fg_most + 1).clamp(2, 8)),' in decl, \
        "choice_top: DLSS FG's top is the runtime's most + 1, none while not known"
    assert "out->dlss_fg_most = (uint8_t)std::clamp(dlss_fg_most(), 0, 255);" in menu, \
        "the capabilities do not give dlss_fg_most"
    assert "std::min(now.frame_generation_multiplier, fgr::fixed_top(dlss_fg_most()))" in menu and \
        "take_setting(opts.framegen, v);" in menu, "the renderer does not take the game's Frame generation, at most DLSS FG's top"

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    vk = ROOT / "gpu" / "vk"
    framegen = (vk / "vk_framegen.cpp").read_text(encoding="utf-8")
    main_cpp = (vk / "vk_main.cpp").read_text(encoding="utf-8")
    dlss = (vk / "vk_dlss.cpp").read_text(encoding="utf-8")
    menu = menu_sources()   # (vk_menu.cpp and its modules' rows, #1633)
    replay = (vk / "vk_replay.cpp").read_text(encoding="utf-8")
    capped = block(framegen, "int framegen_capped(", where="gpu/vk/vk_framegen.cpp")
    fixture = "#include <algorithm>\n" + capped + MAIN
    check_sources(framegen, main_cpp, dlss, menu, replay)
    with tempfile.TemporaryDirectory(prefix="framegen-dlss-cap-") as tmp:
        for name, text in (("fixture", fixture),):
            cpp = Path(tmp) / (name + ".cpp")
            exe = Path(tmp) / name
            cpp.write_text(text, encoding="utf-8")
            subprocess.run([a.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", str(cpp), "-o", str(exe)], check=True)
            subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
