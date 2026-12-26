"""The Insert menu's upscale label stays inside its three names, and a run's value stays inside the row.

#2434 f: the row is system/graphics' declaration (Off, Catmull-Rom, Lanczos: the menu shows a value past them as no
choice of its own), the renderer's display module takes it held to 0..2, and a run's value (LONGSHOT_SET, which replaced
RX_VK_UPSCALE) is held to the row's range as the settings file's is: settings_now::tests::
the_runs_values_reach_the_snapshot_and_are_never_saved runs system/graphics:upscaling=9 to 2.

    python -I -B tests/test_upscale_label.py
"""
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from area_settings import setting  # noqa: E402


def main():
    row = setting("upscaling")
    if not row or row.get("options") != ["Off", "Catmull-Rom", "Lanczos"]:
        raise SystemExit("FAIL: the upscale row is not Off, Catmull-Rom and Lanczos")
    display = (ROOT / "gpu/vk/menu/display.cpp").read_text(encoding="utf-8")
    if "take_setting(opts.upscale, now.upscaling);" not in display:
        raise SystemExit("FAIL: the renderer does not take the upscale row from the game's snapshot")
    now = (ROOT / "game/crates/longshot-game/src/settings_now.rs").read_text(encoding="utf-8")
    if "system/graphics:upscaling=9" not in now:
        raise SystemExit("FAIL: a run's upscaling (LONGSHOT_SET) is not held to the row's range")
    print("PASS: the upscale row's three names; a run's value held to them")


if __name__ == "__main__":
    main()
