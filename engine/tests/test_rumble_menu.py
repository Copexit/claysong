"""The Insert menu's Vibration strength row (Controls): 25% to 200% in steps of 25, stopping at its ends.

The row is system/controls' declaration (game/mods/controls/mod.toml, #2434): 25 to 200 by 25, 100 by default,
stopsAtEnds, outside the quality preset, read by the host (abi host). Its line in the options file keeps the key it had
as Rumble strength (rumble_strength=), and that row's Off (0) from an options file before the Vibration row is read as
Vibration Off, a value between the steps put on them (longshot-game options_store.rs migrate, whose test
rumble_strengths_off_from_before_the_vibration_row_is_vibration_off runs it). Only the host's pads read it
(host/pad_sdl.c, from the game's settings). That a step stops at the ends is the menu's rule for stopsAtEnds
(tests/test_menu_slider_ends.py).

    python -I -B tests/test_rumble_menu.py
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))   # (devtools.mod_manifest: a mod's mod.toml)
from devtools import mod_manifest  # noqa: E402


def read(*parts):
    return ROOT.joinpath(*parts).read_text(encoding="utf-8")


def strength_read():
    """only host/pad_sdl.c reads the menu's Vibration strength, from the game's settings"""
    replay = read("gpu", "vk", "vk_replay.cpp")
    if "t.option = " in replay:   # (#2434 f, MKWVK 75: the host reads it from the game's snapshot, not by number)
        raise SystemExit("vk_replay.cpp: the renderer still answers settings by number (t.option)")
    users = []
    for folder in ("host", "gpu", "game"):
        for path in (ROOT / folder).rglob("*.c*"):
            text = path.read_text(encoding="utf-8", errors="replace")
            if re.search(r"\bHOS_SETTING\(\s*rumble_strength\s*,|\brx_option(_set)?\(\s*9\s*,", text):
                users.append(path.relative_to(ROOT).as_posix())
    if users != ["host/pad_sdl.c"]:
        raise SystemExit("Vibration strength (rumble_strength) is read or set outside host/pad_sdl.c: %s" % users)
    pad = read("host", "pad_sdl.c")
    if not re.search(r"\bHOS_SETTING\(\s*rumble_strength\s*,\s*100\s*\)", pad):
        raise SystemExit("host/pad_sdl.c does not read Vibration strength from the game's settings (rumble_strength, #2434)")
    # (#2434: the game owns the row: system/controls declares it, 25% to 200% in steps of 25, stopping at its ends)
    controls = mod_manifest.read(ROOT / "game" / "mods" / "controls")
    decl = next((s for s in controls["settings"] if s["id"] == "rumble_strength"), None)
    if not decl or (decl.get("min"), decl.get("max"), decl.get("step"), decl.get("default")) != (25, 200, 25, 100) \
            or decl.get("stopsAtEnds") is not True or "host" not in decl.get("abi", []) \
            or decl.get("presetExempt") is not True:
        raise SystemExit("system/controls: rumble_strength is not 25 to 200 by 25, 100 by default, stopping at its ends, outside the quality preset")
    store = read("game", "crates", "longshot-game", "src", "options_store.rs")
    if 'set(values, "vibration", 2);' not in store or "((r + 12).div_euclid(25) * 25).clamp(25, 200)" not in store:
        raise SystemExit("options_store.rs migrate: rumble_strength=0 is not Vibration Off, or the steps of 25 not kept")


def main():
    strength_read()
    print("PASS: the menu's Vibration strength stops at 25% and 200%, and only the pads read it")


if __name__ == "__main__":
    main()
