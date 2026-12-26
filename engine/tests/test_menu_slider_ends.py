"""Which settings of the Insert menu stop at their ends and which go round (#1633, #2434 f: the mods' declarations).

The arrows (and a click on a value's half) step a row by its step; at its last value a choice goes round to its first,
and a scale stops there: a slider (unless it says "wraps") or a setting with "stopsAtEnds". Sharpness is a slider that
has always gone round, 100% to 0%: it says so with wraps. The rows that stop are the ones that stopped before the menu
was a model (vk_menu.cpp's stops_at_ends list then: Microphone gain, Aspect ratio, Mouse sensitivity, Vibration strength,
Motion sensitivity X and Y, Volume, Camera speed, Field of view), the controller speaker's sliders, the Frame generation
multiplier and the Simulated turf page's Density, Reach and Fade start sliders (#2772). (Render
resolution stopped too while it was a slider; it is a choice of sizes now, Auto (dynamic) first.) Every mod's
declarations are read (game/mods/*/mod.toml), and the settings service hands both flags to the menu mod.

    python -I -B tests/test_menu_slider_ends.py
"""
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from devtools import mod_manifest  # noqa: E402

STOPS = {"microphone_gain", "pad_speaker_volume", "pad_speaker_sync", "pad_speaker_headphone_volume",
         "ultrawide", "mouse_sensitivity", "rumble_strength", "motion_sensitivity_x",
         "motion_sensitivity_y", "volume", "camera_speed", "field_of_view", "frame_generation_multiplier",
         "sim_turf_actor_blades", "sim_turf_actor_reach", "sim_turf_actor_fade_start",
         "dlss5_resolution", "dlss5_detail", "dlss5_colour", "dlss5_intensity", "dlss5_local_structure", "dlss5_local_tone",
         "dlss5_skin", "dlss5_highlight", "stick_range"}
WRAPS = {"sharpness"}


def fail(why):
    raise SystemExit("FAIL: " + why)


def declarations():
    out = {}
    for folder in sorted((ROOT / "game" / "mods").iterdir()):
        if mod_manifest.has(folder):
            for s in mod_manifest.read(folder).get("settings", []):
                out[s["id"]] = s
    return out


def main():
    decls = declarations()
    missing = sorted(k for k in STOPS | WRAPS if k not in decls)
    if missing:
        fail("no mod declares %s" % missing)
    stops = {k for k, s in decls.items() if (s.get("type") == "slider" and not s.get("wraps")) or s.get("stopsAtEnds")}
    wraps = {k for k, s in decls.items() if s.get("type") == "slider" and s.get("wraps")}
    if not STOPS <= stops:
        fail("settings that stopped at their ends go round now: %s" % sorted(STOPS - stops))
    if wraps != WRAPS:
        fail("sliders that go round: %s, not %s" % (sorted(wraps), sorted(WRAPS)))
    host = (ROOT / "game/crates/api/src/services/settings_host.rs").read_text(encoding="utf-8")
    if '"stopsAtEnds": r.native.stops_at_ends' not in host or '"wraps": r.native.wraps' not in host:
        fail("settings_host.rs: the menu is not handed a setting's stopsAtEnds and wraps")
    print("PASS: %d settings stop at their ends; Sharpness goes round" % len(stops))


if __name__ == "__main__":
    main()
