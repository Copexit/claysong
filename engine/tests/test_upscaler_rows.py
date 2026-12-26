"""The Insert menu's scaling rows: the Upscaler (opts.dlss: the game's own, NVIDIA DLSS and DLAA, AMD FSR 3.1, AMD FSR 4 and
its native AA) and the Render resolution's steps for it (gpu/vk/upscaler_rows.h), their order on the Graphics tab, options
files from before still loading, and their help (why DLSS or FSR 4 is not offered, the Sharpness DLSS wants). No game or GPU
required.

python -I -B tests/test_upscaler_rows.py [--cxx g++]
"""
import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from menu_model_fixture import menu_sources  # noqa: E402
from area_settings import setting  # noqa: E402
sys.path.insert(0, str(ROOT / "scripts"))
from devtools import mod_manifest  # noqa: E402



def function(source, start):
    """A function's body from its first line to its closing brace at the start of a line"""
    at = source.find(start)
    if at < 0:
        raise SystemExit("%s is missing" % start.rstrip(" {("))
    body = source[at:]
    return body[:body.index("\n}\n")]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    menu = menu_sources(ROOT)
    # the picture's way, top to bottom: the output, what fills it, the 3D's size and its sharpening (Resolution and
    # upscaling); then the frame rows, Reflex with them (Frame generation and latency); then the window (Screen). (#2434 f:
    # the rows are system/graphics' declarations, each placed on the Graphics tab by its place; the order they lay out
    # in is the menu mod's test's PLACED, game/mods/menu/test/menu.test.ts, which laidOut is held to)
    order = ["output_res", "dlss", "dlss_model", "resolution", "sharpness", "frame_generation", "frame_generation_by",
             "nvidia_reflex", "upscaling"]
    off = [k for k in order if (setting(k) or {}).get("place", {}).get("tab") != "graphics"]
    if off:
        raise SystemExit("a scaling row is not placed on the Graphics tab: " + off[0])
    test = (ROOT / "game" / "mods" / "menu" / "test" / "menu.test.ts").read_text(encoding="utf-8")
    graphics = test[test.index("const PLACED"):]
    graphics = graphics[graphics.index("  graphics: ["):graphics.index("],")]
    keys = re.findall(r'"([\w:-]+)"', graphics)
    if any(k not in keys for k in order):
        raise SystemExit("menu.test.ts PLACED: a scaling row is not on the Graphics tab: "
                         + next(k for k in order if k not in keys))
    if [keys.index(k) for k in order] != sorted(keys.index(k) for k in order):
        raise SystemExit("menu.test.ts PLACED: the scaling rows are not in the picture's order")
    labels = {k: setting(k) for k in order}
    if any(v is None for v in labels.values()):
        raise SystemExit("a scaling row has no declaration: " + next(k for k, v in labels.items() if v is None))
    if setting("nvidia_dlss") or setting("amd_fsr_4"):
        raise SystemExit("DLSS or FSR has a row of its own beside the Upscaler")
    # saved options: the renamed rows keep their keys (their ids: Render resolution resolution=, the Window scaling filter
    # upscaling=, the Upscaler dlss=)
    for key, label in (("resolution", "Render resolution"), ("upscaling", "Window scaling filter"), ("dlss", "Upscaler")):
        if labels[key]["label"] != label or labels[key].get("store") != "options":
            raise SystemExit("%s is not saved as %s= (an options file from before would lose it)" % (label, key))
    # the menu's rules are upscaler_rows.h's, checked by behaviour in test_upscaler_rows.cpp, and the renderer's locks and
    # help that use them in test_menu_hooks.py: here only that a row for what does not run is hidden by its declaration's
    # needs (the capabilities' bits)
    if labels["dlss"].get("choiceNeeds") is None or labels["dlss_model"].get("needs") != "dlss":
        raise SystemExit("the Upscaler does not offer only what runs here (choiceNeeds), or the DLSS model shows without DLSS")
    for key, need in (("nvidia_reflex", "reflex"), ("amd_anti-lag_2", "antiLag")):
        if setting(key).get("needs") != need:
            raise SystemExit("%s shows where it does not run (needs %s)" % (key, need))
    for key in ("hdr_paper_white", "hdr_peak_brightness", "hdr_contrast"):
        decl = next((s for s in mod_manifest.read(ROOT / "game" / "mods" / "hdr")["settings"] if s["id"] == key), None)
        if not decl or decl.get("shownIf") != "hdr":
            raise SystemExit("%s shows with HDR off (its shownIf)" % key)
    if "Not available here" in menu:
        raise SystemExit("a row still says Not available here: its declaration's needs hide it instead")
    # (the renderer's status names the upscaler that runs, upscaler_rows.h's family, for the host and settings-host)
    if "return ur::family(upscaler());" not in function(menu, "int menu_upscaler_family() {") or \
            "const int family = menu_upscaler_family();" not in menu:
        raise SystemExit("the renderer's status does not give ur::family(upscaler())")
    # the help: why DLSS is not offered, the renderer's texts (the Upscaler's line and the capabilities give them, and
    # FSR 4's and XeSS's: test_menu_hooks.py)
    reasons = function(menu, "const char* dlss_why_text(int why) {")
    for why in ("not in this build", "RX_VK_DLSS=0", "NVIDIA RTX GPU", "newer NVIDIA driver", "runtime was not found"):
        if why not in reasons:
            raise SystemExit("the help no longer says why DLSS is not offered (%s)" % why)
    # the DLSS model row: not the Quality preset's, no restart
    if not labels["dlss_model"].get("presetExempt") or labels["dlss_model"].get("restart"):
        raise SystemExit("the DLSS model row takes a restart or turns the Quality preset to Custom")
    # the Window scaling filter's sizes: only from the game's frames. The start-up screen is drawn at the window's size
    # (present_image with no source): taken as the picture's, the row read "Not needed" while the output was another size
    replay = (ROOT / "gpu" / "vk" / "vk_replay.cpp").read_text(encoding="utf-8")
    present = function(replay, "void present_image_with_trial(VkImage src, uint32_t sw, uint32_t sh, const int crop[4], VkImageView view,\n                              bool source_srgb, bool allow_scale, OutputTrialSource trial, VkFormat framegen_format) {")
    note = present.index("menu_note_present_sizes(")
    if "if (src) {" not in present[:note] or present.rindex("if (src) {", 0, note) < present.rindex("\n    }", 0, note):
        raise SystemExit("present_image: the start-up screen's frames (no src) count as the game's picture for the filter row")
    dlss = (ROOT / "gpu" / "vk" / "vk_dlss.cpp").read_text(encoding="utf-8")
    feature = function(dlss, "int prepare(")
    if "wanted_preset()" not in feature or "s.feature_preset == preset" not in feature:
        raise SystemExit("vk_dlss.cpp: DLSS's feature is not made again for another DLSS model")
    if "upscaler_rows::dlss_preset(opts.dlss_model" not in function(dlss, "unsigned wanted_preset() {"):
        raise SystemExit("vk_dlss.cpp: the DLSS model row (and RX_VK_DLSS_PRESET over it) is not the preset asked for")
    # (the K row's CNN preset E on a card under 7 GB: DLSS, the row's text, its help and the bug report by the one rule,
    # upscaler_rows.h cnn_for_vram, checked by behaviour in test_upscaler_rows.cpp; the help's in test_menu_hooks.py)
    if "upscaler_rows::dlss_preset(opts.dlss_model, env, device_vram_bytes())" not in block(dlss, "unsigned wanted_preset() {"):
        raise SystemExit("vk_dlss.cpp wanted_preset: the card's memory is not given to dlss_preset (no CNN preset E under 7 GB)")
    temporal = (ROOT / "gpu" / "vk" / "vk_temporal.cpp").read_text(encoding="utf-8")
    mode = function(temporal, "int temporal_mode() {")
    if "dlss_why() != DLSS_OK" not in mode or "fsr4_why() != FSR_OK" not in mode:
        raise SystemExit("temporal_mode asks for an engine where it cannot run (DLAA or FSR 4's native AA would hold the 3D at "
                         "full scale for nothing)")
    if "std::clamp(" in mode:
        raise SystemExit("temporal_mode clamps the row's value: FSR 3.1 (3) would run on the chain")
    if "fsr3_wanted()" not in mode:
        raise SystemExit("temporal_mode runs DLSS or FSR 4 while FSR 3.1 upscales (two upscalers, two jitters)")
    fsr3 = (ROOT / "gpu" / "vk" / "vk_fsr3.cpp").read_text(encoding="utf-8")
    if "!temporal_env_chosen()" not in function(fsr3, "bool fsr3_chosen() {"):
        raise SystemExit("fsr3_chosen: a saved FSR 3.1 drops RX_VK_DLSS / RX_VK_FSR4, which go over the row")
    # FSR 3.1 is an engine of the chain (the skinned draws' motion), unless RX_VK_FSR3_CHAIN=0 keeps its own inputs: the chain
    # takes it before its fallback to the game's own, fsr3_wanted (its own inputs) is then off, and the chain has its slot
    if "return !fsr3_on_chain() && fsr3_chosen();" not in function(fsr3, "bool fsr3_wanted() {"):
        raise SystemExit("fsr3_wanted: FSR 3.1 would upscale with its own inputs while it draws on the chain (two upscales)")
    on_chain = "if (fsr3_on_chain() && fsr3_chosen()) return ur::FSR3;"
    if on_chain not in mode or mode.index(on_chain) > mode.index("if (!ur::is_dlss(v) && !ur::is_fsr4(v) && !ur::is_xess(v)) return ur::GAME;"):
        raise SystemExit("temporal_mode does not run the row's FSR 3.1 on the chain before falling back to the game's own")
    if "fsr3_engine()" not in function(temporal, "Engine& engine_of("):
        raise SystemExit("engine_of has no slot for FSR 3.1's engine")
    # The chain's depth is reversed for FSR 3.1 (the prep's bit 3, from fsr_flip): the frame says so, for whatever else reads it
    # (the engine's draw is draw_engine's, which temporal_upscale calls)
    if "return draw_engine(" not in function(temporal, "bool temporal_upscale("):
        raise SystemExit("temporal_upscale does not draw its engine through draw_engine")
    engine = function(temporal, "bool draw_engine(")
    if "(fsr_flip ? 8 : 0)" not in engine or "f.depth_reversed = fsr_flip;" not in engine:
        raise SystemExit("draw_engine reverses the depth without saying so in the frame (TemporalFrame::depth_reversed)")
    # DLSS Frame Generation (NGX) copies the chain's depth: it must hand NGX the depth convention the frame says
    dlss = (ROOT / "gpu" / "vk" / "vk_dlss.cpp").read_text(encoding="utf-8")
    if "g.depth_reversed = f.depth_reversed;" not in dlss or "o.depthInverted = g.depth_reversed;" not in dlss:
        raise SystemExit("DLSS Frame Generation tells NGX the chain's depth is not reversed while FSR 3.1 reverses it")
    chosen = function(temporal, "bool temporal_env_chosen() {")
    if "dlss_why() == DLSS_OK" not in chosen or "fsr4_why() == FSR_OK" not in chosen:
        raise SystemExit("temporal_env_chosen: a switch for an engine that cannot run here leaves the game's own, not the saved FSR 3.1")
    # FSR 3.1 and FSR 4 are offered where they run, and the row steps over what does not run here
    available = function(menu, "unsigned upscalers_available() {")
    if "fsr3::supported()" not in available:
        raise SystemExit("upscalers_available does not ask vk_fsr3.cpp whether FSR 3.1 runs here")
    if "fsr4_why() == FSR_OK" not in available:
        raise SystemExit("upscalers_available does not ask vk_fsr4.cpp whether FSR 4 runs here")
    # Off: offered on every PC, shown as what runs, and the game's network left out for it where DLSS's and FSR 4's are
    if "ur::bit(ur::OFF)" not in available:
        raise SystemExit("upscalers_available does not offer Off (no upscaler) everywhere")
    if "temporal_off()" not in function(menu, "int upscaler() {"):
        raise SystemExit("upscaler(): the row does not show Off while it runs")
    # (the row as it runs, temporal_row: under Streamline a change to Off waits for the restart)
    if "bool temporal_off() { return temporal_row() == ur::OFF && temporal_mode() == ur::GAME; }" not in temporal:
        raise SystemExit("temporal_off: Off is not the row's Off with no engine over it (RX_VK_DLSS, RX_VK_FSR4, FSR 3.1)")
    upscale = function(temporal, "bool temporal_upscale(")
    if "temporal_off() && stretch(" not in upscale:
        raise SystemExit("temporal_upscale: the Upscaler's Off does not stretch in place of the game's network")
    # (its recording is stretch_record's, which DLAA before the bloom shares)
    stretch = function(temporal, "bool stretch(") + function(temporal, "bool stretch_record(")
    if "stretch_record(cmd, in_view, out, out_view, ow, oh)" not in function(temporal, "bool stretch("):
        raise SystemExit("stretch does not record through stretch_record")
    for need in ("s.linear, in_view", "s.out_layout", "c.valid", "in->width != c.width",
                 "!temporal_colour_pair(in->format, out->format)", "rgba ? s.stretch_rgba : s.out"):
        if need not in stretch:
            raise SystemExit("stretch: %s is missing (Off's linear stretch of the scene only, into the picture)" % need)
    if "!temporal_wanted() && !temporal_off()" not in function(temporal, "void temporal_note_scene_draw("):
        raise SystemExit("temporal_note_scene_draw: no scene camera with Off, so the fixed shares' networks are never stretched")
    draw = (ROOT / "gpu" / "vk" / "vk_draw.cpp").read_text(encoding="utf-8")
    # (and with no engine, frame generation's inputs alone: temporal_fg_inputs)
    if "(!temporal_wanted() && !temporal_off() && !temporal_fg_inputs())" not in function(draw, "bool temporal_stand_in("):
        raise SystemExit("temporal_stand_in: the game's network runs with Off")
    if "(temporal_wanted() || temporal_off() || fsr3_inputs::wanted()) && temporal_rejected_network(" not in function(draw, "bool upscale_stub("):
        raise SystemExit("upscale_stub: a network that did not translate is not stretched with Off, or not offered to FSR 3.1")
    rejected = function(draw[draw.rindex("static bool temporal_rejected_network("):], "static bool")   # (the definition)
    fsr3 = rejected.find("fsr3_upscale(cmd, key, false, src, in_view, dst, out_view, 0)")
    if fsr3 < 0 or fsr3 > rejected.find("temporal_upscale(cmd, key, false"):
        raise SystemExit("temporal_rejected_network: FSR 3.1 is not offered a network that did not translate (before the "
                         "temporal upscaler, as fsr3_stand_in comes before temporal_stand_in): its fixed Render resolution "
                         "steps are a plain stretch on cards that leave those networks out (issue #1829)")
    # (the Upscaler's choices where they run: the capabilities' bits from upscalers_available)
    if "const unsigned up = upscalers_available();" not in function(menu, "int menu_capabilities(LsCapabilities* out) {"):
        raise SystemExit("the capabilities do not say which upscalers run here")
    with tempfile.TemporaryDirectory(prefix="upscaler-rows-") as tmp:
        exe = Path(tmp) / "upscaler-rows"
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror",
                        str(ROOT / "tests" / "test_upscaler_rows.cpp"), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
