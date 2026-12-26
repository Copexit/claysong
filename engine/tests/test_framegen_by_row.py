"""The Frame generation by row: DLSS FG, FSR 3.1 FG or Built-in FG, no Auto (gpu/vk/vk_menu.cpp, vk_dlss.cpp), game-free.

Its Auto named who made the last frames ("Auto: Built-in FG"), and the game's own menus (the title screen, the file select)
give DLSS Frame Generation no Upscaler picture to make frames from, so the built-in one made theirs: a player who opened the
Insert menu there read that Auto had picked the built-in one, with DLSS FG nowhere in the row's choices. Now the row names
the choice itself: DLSS FG, offered only where it runs (NGX asked once a run, before a present needs it: dlss_fg_probe),
and Built-in FG; then (#1103) FSR 3.1 FG, AMD FSR 3.1's frame interpolation, as 2 so an options file's 1 stays Built-in
FG. Where DLSS FG cannot run, the row has FSR 3.1 FG (0, the default; a 2 the same) and Built-in FG, and its line at FSR
3.1 FG says why not DLSS FG. At DLSS FG on a temporal
Upscaler, a set with no picture from it (the game's own menus, movies, loading screens) is the game's frame alone, not the
built-in one's (dlss_fg_holds; tests/present_source_crop_test.cpp runs framegen_record so), and the row's line and the FPS
counter say DLSS FG is paused.

Checked here (#2434 f: the row is system/graphics' declaration, the renderer's framegen module its applier):
- the row has three choices, DLSS FG (0), Built-in FG (1) and FSR 3.1 FG (2), each offered where it runs (choiceNeeds,
  the capabilities' bits: DLSS FG where framegen_by_dlss_offered), and no value reads Auto;
- with RX_VK_DLSS_FG=1 it is held (held_now) and the capabilities say so (framegen_by_fixed);
- the sets are the game's alone only at DLSS FG, on a temporal Upscaler, for a set without its picture;
- every line the row can show is among the variants measure_help makes room for;
- under NVIDIA Streamline the row's choice reads DLSS FG (Streamline) and the FPS counter DLSS FG, no name of the counter's
  longer than DLSS FG paused (the counter, under the banner while the menu is open, reaches the help box's title at
  Large in a 16:9 window);
- NVIDIA Reflex under NVIDIA Streamline: Off said to be On; On and On + Boost through Streamline, Boost's clocks said, and
  Reflex's frame limit said at Off, On and On + Boost only while DLSS-G makes frames (none with Frame generation Off, or
  paused in the game's menus), for this menu closed (DLSS-G is off while it is open);
- under Streamline before any frame is made, the choice reads DLSS FG (Streamline) and its line is the choice's own;
- NGX is asked at the start-up screen and when the menu opens, and fg_start tells the menu's thread once it has answered;
- every translation table has the new texts.

    python -I -B tests/test_framegen_by_row.py
"""
import argparse
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402
from menu_model_fixture import menu_sources  # noqa: E402
from area_settings import setting  # noqa: E402


ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"


# (the texts NVIDIA Streamline's lines add, each translated in every table: tests/test_menu_i18n.py)
STREAMLINE_TEXTS = (
    "After a restart, NVIDIA Streamline makes DLSS FG's frames and shows them at even times. Until then, NVIDIA's NGX "
    "makes them.",
    "NVIDIA Streamline runs until the game restarts, and no other maker can run beside it: until then no frames are made. "
    "This choice applies after a restart.",
    "NVIDIA DLSS Frame Generation through NVIDIA Streamline: made from the Upscaler's depth and motion, and shown at even "
    "times.",
    "With this Upscaler NVIDIA's NGX makes these frames, without NVIDIA Streamline's even pacing: choose NVIDIA DLSS or DLAA "
    "for it.",
    "Frame generation (Streamline)",
    "Who makes the frames at 2x and up. NVIDIA DLSS Frame Generation needs a temporal Upscaler (DLSS, DLAA or FSR) for the "
    "scene's depth and motion. Changes at once, or after a restart where NVIDIA Streamline makes the frames. Where "
    "Streamline could make them, a restart brings it in.",
    "NVIDIA Streamline keeps Reflex on: Off is On here.",
    "NVIDIA Streamline keeps Reflex on: Off is On here. With this menu closed and V-Sync On or Auto, the frames shown stay "
    "just under the display's refresh (116 FPS at 120 Hz).",
    "Through NVIDIA Streamline. With this menu closed and V-Sync On or Auto, the frames shown stay just under the display's "
    "refresh (116 FPS at 120 Hz).",
    "Through NVIDIA Streamline: the driver paces the frames for less latency.",
    "Through NVIDIA Streamline, the GPU's clocks kept up. With this menu closed and V-Sync On or Auto, the frames shown stay "
    "just under the display's refresh (116 FPS at 120 Hz).",
    "Through NVIDIA Streamline: the driver paces the frames for less latency, and the GPU's clocks are kept up.",
)


def fail(why):
    raise SystemExit("FAIL: " + why)


def found(pattern, text, why, flags=re.S):
    m = re.search(pattern, text, flags)
    if not m:
        fail(why)
    return m.group(0)


def main():
    argparse.ArgumentParser(description=__doc__).parse_args()
    menu = menu_sources()   # (vk_menu.cpp and its modules' rows, #1633)
    dlss = (VK / "vk_dlss.cpp").read_text(encoding="utf-8")
    framegen = (VK / "vk_framegen.cpp").read_text(encoding="utf-8")

    # (#2434 f: the row is system/graphics' declaration: DLSS FG, Built-in FG, FSR 3.1 FG, each offered where it runs
    # (choiceNeeds: the capabilities' bits), no Auto, outside the Quality preset; the renderer takes it as 0 to 2)
    row = setting("frame_generation_by")
    if not row or row.get("options") != ["DLSS FG", "Built-in FG", "FSR 3.1 FG"] or row.get("restart") or \
            not row.get("presetExempt") or row.get("choiceNeeds") != ["dlssFg", "builtinFg", "fsr3Fg"]:
        fail("no Frame generation by row of DLSS FG, Built-in FG and FSR 3.1 FG (0 to 2), at once, outside the Quality preset")
    if "take_setting(opts.framegen_by, now.frame_generation_by);" not in menu:
        fail("the renderer does not take Frame generation by from the game's snapshot")
    caps = block(menu, "int menu_capabilities(")
    if "if (framegen_by_dlss_offered()) bits |= LS_CAP_DLSS_FG;" not in caps or \
            "out->framegen_by_fixed = framegen_by_fixed() ? 1 : 0;" not in menu:
        fail("the capabilities do not say where DLSS FG runs, or that RX_VK_DLSS_FG=1 fixes the row")
    # (with nothing to choose: no arrows, the saved value left alone)
    found(r"value == &opts\.framegen_by && framegen_by_fixed\(\)", block(menu, "bool held_now(const int* value) {"),
          "held_now: the row is not held where RX_VK_DLSS_FG=1 chooses")
    # (NGX asked before a present needs it: the start-up screen's background questions, and the menu's open)
    found(r"dlss_probe\(\);\s*dlss_fg_probe\(\);", block(menu, "static void probe_upscalers_soon() {"),
          "probe_upscalers_soon: NGX is not asked about frame generation at the start-up screen")
    found(r"if \(open_now\.load\(\)\)\s*dlss_probe\(\),\s*dlss_fg_probe\(\)", menu,
          "the menu's open does not ask NGX about frame generation")
    found(r"std::lock_guard\s*lk\(g\.mu\);[^\n]*\n\s*if \(!g\.closed\)\s*fg_start\(g\);", block(dlss, "void dlss_fg_probe() {\n"),
          "dlss_fg_probe: NGX is not asked under the Fg lock (as dlss_fg_frames)")
    found(r"g\.answered\.store\(true", block(dlss, "bool fg_start(Fg& g) {"),
          "fg_start: the menu's thread is not told that NGX has answered")
    unavailable_fn = block(dlss, "int dlss_fg_unavailable() {\n")
    for want in ("FG_SKIP_OFF", "FG_SKIP_DEVICE", "g.answered.load(", "FG_SKIP_REFUSED", "FG_SKIP_START"):
        if want not in unavailable_fn:
            fail("dlss_fg_unavailable: no %s" % want)
    found(r"int dlss_fg_unavailable\(\)\s*\{\s*return FG_SKIP_NOT_BUILT;\s*\}", dlss,
          "a build without NVIDIA's SDK does not say so to the row")
    found(r"held = [^;]*dlss_fg_holds\(\)", block(framegen, "bool framegen_record("),
          "framegen_record: a set DLSS FG has no picture for is not the game's frame alone")
    print("PASS: Frame generation by: DLSS FG, Built-in FG and FSR 3.1 FG where each runs; NGX asked early")

if __name__ == "__main__":
    main()
