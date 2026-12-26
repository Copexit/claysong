"""Upscaler changes borrow a supported size without overwriting the saved render scale (#2434 f: the game's settings).

The Render resolution saved is the player's; an Upscaler that has no such step runs it at its nearest
(upscaler_rows.h snap_render, at use: the renderer's resolution_scale), so the saved scale comes back with the Upscaler
that had it, through a restart too. The game changes the Render resolution's line only for the rules that do (a Quality
preset's lines, snapped to the Upscaler: engine_rules::tests::a_preset_snaps_its_resolution_to_the_upscaler; Dynamic
resolution: dynamic_resolution_sets_the_render_resolution_and_keeps_the_last_fixed_one), never for an Upscaler change.
The renderer's upscaler module takes both lines from the snapshot as they are. Auto (this PC)'s tuning moves the Render
resolution only while the Quality preset is Auto (menu_auto_tune), and hands the change to the game as the player's.
The snap's table is upscaler_rows.h's, checked by behaviour in test_upscaler_rows.cpp and engine_rules's
the_render_resolution_tables_are_the_renderers. No game or GPU.

    python -I -B tests/test_upscaler_round_trip.py
"""
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]


def fail(why):
    raise SystemExit("FAIL: " + why)


def main():
    menu = (ROOT / "gpu/vk/vk_menu.cpp").read_text(encoding="utf-8")
    up = (ROOT / "gpu/vk/menu/upscaler.cpp").read_text(encoding="utf-8")
    scale = block(menu, "int resolution_scale() {")
    if "ur::snap_render(upscaler(), opts.resolution)" not in scale:
        fail("resolution_scale: the saved Render resolution is not snapped to the Upscaler at use")
    applier = up[up.index('MENU_SETTINGS(upscaler, "dlss", "dlss_model", "fsr4_model", "resolution") {'):]
    applier = applier[:applier.index("\n}\n")]
    dlss = applier[applier.index("if (take_setting(opts.dlss,"):applier.index("if (take_setting(opts.dlss_model,")]
    if "opts.resolution" in dlss:
        fail("the upscaler module's applier writes the Render resolution when the Upscaler changes")
    if "take_setting(opts.resolution, now.resolution, lock_resolution)" not in applier:
        fail("the upscaler module does not take the Render resolution from the snapshot as it is")
    now = (ROOT / "game/crates/longshot-game/src/settings_now.rs").read_text(encoding="utf-8")
    rules = block(now, "fn rules_after(&self, key: &str) {")
    if re.search(r'key == "dlss"', rules):
        fail("settings_now.rs rules_after: an Upscaler change moves another line")
    tune = block(menu, "void menu_auto_tune(double gpu_ms, double draws, double fps) {")
    if "opts.resolution" in tune or "s.quality_preset != kAutoPreset" not in tune:
        fail("menu_auto_tune: the renderer moves the Render resolution itself, or measures outside Auto (this PC)")
    facts = block(now, "pub fn take_facts(&self) {")
    if "on_auto" not in facts or 'self.put("resolution"' not in facts:
        fail("settings_now.rs take_facts: Auto's tuning does not move the Render resolution as the game's setting, on Auto alone")
    rules_rs = (ROOT / "game/crates/longshot-game/src/engine_rules.rs").read_text(encoding="utf-8")
    for test in ("fn a_preset_snaps_its_resolution_to_the_upscaler()", "fn the_render_resolution_tables_are_the_renderers()"):
        if test not in rules_rs:
            fail("engine_rules.rs: no %s" % test)
    print("PASS: an Upscaler change keeps the saved Render resolution; it is snapped only where it runs")


if __name__ == "__main__":
    main()
