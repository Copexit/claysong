"""The area mods' settings keep the renderer's keys (#2434): every key tests/test_menu_ini_keys.py's FROZEN gives to a
renderer row (a value "&...") is declared by exactly one of Claysong's own area mods (game/mods/<area>/mod.toml,
api::settings::AREA_MODS), so the game, which owns every setting, reads and writes the same line of
longshot_options.ini; no area mod declares a saved key FROZEN does not hold (a new one goes in FROZEN on purpose); a key
FROZEN names as a system mod's (MOVED, "game:...") or RETIRED is no area mod's; and the label-built keys the menu had
(@Controls, @Custom output size) have keys of their own; the Controls page's every control is a "binding" of
system/controls. Each area mod's fields are the reader's: "abi" names
"renderer" or "host", a "codec" is one the game writes, "first" goes with a choice. No game, no compiler.

    python -I -B tests/test_settings_area_keys.py
"""
import os
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))   # (python -I leaves the check's own folder off the path)
sys.path.insert(0, os.path.join(ROOT, "scripts"))   # (devtools.mod_manifest: a mod's mod.toml)
from devtools import mod_manifest  # noqa: E402
import test_menu_ini_keys as ini   # noqa: E402


def area_mods():
    """api::settings::AREA_MODS's folders (game/mods/<area> for its "system/<area>")"""
    text = (ROOT / "game/crates/api/src/settings/mod.rs").read_text()
    m = re.search(r"pub const AREA_MODS: &\[&str\] = &\[(.*?)\];", text, re.S)
    if not m:
        sys.exit("FAIL: game/crates/api/src/settings/mod.rs: AREA_MODS not found")
    return [i[len("system/"):] for i in re.findall(r'"(system/[a-z0-9-]+)"', m.group(1))]


AREAS = area_mods()
CODECS = {"int", "size", "device", "monitor", "mic", "gpu", "aspect", "view", "language", "outputText"}
# (the Controls page's controls, host/nn_hid.c bind_names: each a "binding" bind_<name>, its Toggle saved as toggle_<name>)
BINDINGS = ["a", "b", "x", "y", "ls", "rs", "l", "r", "zl", "zr", "plus", "minus", "left", "up", "right", "down",
            "move_up", "move_down", "move_left", "move_right", "cam_up", "cam_down", "cam_left", "cam_right", "note_l",
            "note_r", "note_a", "note_y", "note_x", "walk", "toggle_hud", "sprint"]
# (keys of FROZEN that are views of another row's value, never a line of their own: kept as the run's)
VIEWS = {"dynamic_resolution"}   # (frame_generation_multiplier is a line of its own since OPTIONS_VERSION 9)


def fail(message):
    print("FAIL: " + message)
    sys.exit(1)


def declared():
    """{key: (area, setting)} of every area mod's settings"""
    out = {}
    for area in AREAS:
        folder = ROOT / "game/mods" / area
        if not mod_manifest.has(folder):
            fail(f"game/mods/{area}'s manifest is missing: an area mod (api::settings::AREA_MODS)")
        m = mod_manifest.read(folder)
        if m.get("id") != f"system/{area}":
            fail(f"game/mods/{area}'s manifest: its id is not system/{area}")
        for s in m.get("settings", []):
            key = s.get("id")
            if key in out:
                fail(f"{key}: declared by system/{out[key][0]} and system/{area}")
            out[key] = (area, s)
    return out


def main():
    decls = declared()
    renderer_keys = {k for k, v in ini.FROZEN.items() if v.startswith("&") and v not in ini.MOVED}
    for key in sorted(renderer_keys):
        if key not in decls:
            fail(f"{key}: FROZEN's renderer row has no area mod's declaration")
        area, s = decls[key]
        want = "run" if key in VIEWS else "options"
        if s.get("store") != want:
            fail(f"{key} (system/{area}): \"store\" is not \"{want}\"")
    others = {k for k, v in ini.FROZEN.items() if not v.startswith("&") or v in ini.MOVED} | set(ini.RETIRED)
    for key, (area, s) in sorted(decls.items()):
        if key in others:
            fail(f"{key} (system/{area}): FROZEN gives it to a system mod of its own, or it is retired")
        if s.get("type") == "binding":
            if key[5:] not in BINDINGS or not key.startswith("bind_") or area != "controls" or "codec" in s:
                fail(f"{key} (system/{area}): a binding is system/controls' bind_<one of host/nn_hid.c's bind_names>")
            continue
        if s.get("store") == "options" and key not in renderer_keys and key not in ini.VIEWS_OF_A_LINE:
            fail(f"{key} (system/{area}): a saved key FROZEN does not hold (add it to FROZEN on purpose)")
        for r in s.get("abi", []):
            if r not in ("renderer", "host"):
                fail(f"{key}: \"abi\" names {r!r}")
        if s.get("codec", "int") not in CODECS:
            fail(f"{key}: \"codec\" {s.get('codec')!r}")
        if "first" in s and s.get("type") != "choice":
            fail(f"{key}: \"first\" is for a choice")
        if s.get("type") == "button" and ("abi" in s or "store" in s):
            fail(f"{key}: a button has no value")
    layout = (ROOT / "game/mods/menu/src/layout.ts").read_text(encoding="utf-8")
    for key in ("controls_page", "custom_output_size"):
        if key != "controls_page" and key not in decls:
            fail(f"{key}: the old label-built key's setting is missing")
        if key == "controls_page" and f'url: "{key}"' not in layout:
            fail("controls_page: the Controls tab has no url of that key (the old \"@Controls\")")
    bound = sorted(k[5:] for k, (_, s) in decls.items() if s.get("type") == "binding")
    if bound != sorted(BINDINGS):
        fail(f"the Controls page's bindings are not host/nn_hid.c's controls: {bound}")
    if any("@" in json.dumps(s.get("place", {})) for _, s in decls.values()):
        fail("a place names a label-built key (\"@...\")")
    print(f"ok: {len(decls)} area settings, every FROZEN renderer key among them")


if __name__ == "__main__":
    main()
