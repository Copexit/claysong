"""The option ids still in use are each their own: the host's notices to the renderer (gpu/vk/vk_api.h's HOS_OPT_*), and
the system mods' settings' old numbers (their legacyId, game/mods/*/mod.toml), which input recordings name them by.

The HOS_OPT_* enums are compiled as vk_api.h has them, so an implicit enum increment counts too, into a switch with a
case for each name: two ids of one value do not compile. A legacyId is read from every mod's manifest (and the cheats
mod's command, cheat_action, which holds one of the cheats' numbers): no two the same, and none of them renumbered (a
recording made before would set another setting). Each guard is run once on a collision it must refuse.

python -I -B tests/test_option_ids.py [--cc gcc]
"""
import argparse
from pathlib import Path
import re
import subprocess
import sys
import tempfile

RUN_ALL_ARGS = ["--cc", "{cc}"]
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))   # (devtools.mod_manifest: a mod's mod.toml)
from devtools import mod_manifest  # noqa: E402

# The legacy ids input recordings hold (setting key: number). A number never changes and is never given to another
# setting; a new setting takes none.
LEGACY = {
    "system/text:text_speed": 5, "system/text:text_size": 10,
    "system/cheats:heart_protection": 32, "system/cheats:no-clip_flight": 33, "system/cheats:cheat_action": 34,
    "system/cheats:free_camera": 35, "system/cheats:movement_speed": 36,
    "system/skip-title:skip_title_screen": 44, "system/camera-centering:disable_camera_centering": 45,
    "system/sprint-walk:walk_mode": 49, "system/sprint-walk:walk_speed": 50, "system/fov:field_of_view": 51,
    "system/skip-title:skip_opening": 52, "system/damage:damage_taken": 55, "system/widescreen:hud_layout": 71,
    "system/sprint-walk:sprint": 97, "system/widescreen:ultrawide_menus": 102,
}


def legacy_ids():
    """[(mod:setting, legacyId)] of every mod's manifest, and the cheats mod's cheat_action command"""
    out = []
    for folder in mod_manifest.folders(ROOT / "game" / "mods"):
        m = mod_manifest.read(folder)
        for s in m.get("settings", []):
            if "legacyId" in s:
                out.append(("%s:%s" % (m["id"], s["id"]), s["legacyId"]))
    # (the action is a command, not a setting: game/mods/cheats/src/command.rs CHEAT_ACTION takes settings.rs's number)
    cheats = (ROOT / "game/mods/cheats/src/settings.rs").read_text(encoding="utf-8")
    command = (ROOT / "game/mods/cheats/src/command.rs").read_text(encoding="utf-8")
    assert 'key: "cheat_action", legacy_id: crate::settings::legacy::ACTION' in command, "cheat_action has no legacy id"
    out.append(("system/cheats:cheat_action", int(re.search(r"pub const ACTION: u16 = (\d+);", cheats).group(1))))
    return out


def legacy_problems(ids):
    """What is wrong with `ids`: a number two settings share, a setting named twice, or one renumbered, added or gone"""
    problems = []
    by_number = {}
    for key, n in ids:
        by_number.setdefault(n, []).append(key)
    problems += ["legacyId %d is %s's" % (n, " and ".join(keys)) for n, keys in sorted(by_number.items()) if len(keys) > 1]
    keys = [key for key, _ in ids]
    problems += ["%s has two legacyIds" % key for key in sorted(set(keys)) if keys.count(key) > 1]
    if dict(ids) != LEGACY:
        problems.append("the legacyIds are not the recordings' (LEGACY): %s" % sorted(set(dict(ids).items()) ^ set(LEGACY.items())))
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cc", default="gcc")
    args = parser.parse_args()

    ids = legacy_ids()
    problems = legacy_problems(ids)
    assert not problems, "\n".join(problems)
    # (the guard refuses a mod giving another setting a number in use, and a renumbered one)
    taken = ids + [("system/fov:field_of_view_2", 49)]
    assert any("legacyId 49 is" in p for p in legacy_problems(taken)), "missed a legacyId two settings share"
    moved = [(key, 98 if n == 97 else n) for key, n in ids]
    assert legacy_problems(moved), "missed a renumbered legacyId"

    api = (ROOT / "gpu/vk/vk_api.h").read_text(encoding="utf-8")
    api = re.sub(r"/\*.*?\*/|//[^\n]*", "", api, flags=re.S)
    enums = re.findall(r"enum\s*\{[^}]*\}\s*;", api)
    declarations = [enum for enum in enums if "HOS_OPT_" in enum]
    names = re.findall(r"\bHOS_OPT_\w+\b", "\n".join(declarations))
    assert names, "No option declarations found"
    assert len(names) == len(set(names)), "Repeated option declaration"
    for name in ("HOS_OPT_DLSS_JITTER_PHASES", "HOS_OPT_BACKGROUND_PAUSED", "HOS_OPT_VIBRATION_STATUS",
                 "HOS_OPT_RESHADE_SPLIT"):
        assert name in names, "%s is not declared in gpu/vk/vk_api.h" % name
    source = "\n".join(declarations) + "\nint option_id(int id) { switch (id) {\n"
    source += "\n".join(f"case {name}: return 0;" for name in names)
    source += "\ndefault: return -1; } }\n"
    with tempfile.TemporaryDirectory(prefix="option-ids-") as temporary:
        path = Path(temporary) / "ids.c"
        obj = Path(temporary) / "ids.o"

        def compile(text):
            path.write_text(text, encoding="utf-8")
            return subprocess.run([args.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-c", str(path), "-o", str(obj)],
                                  capture_output=True, text=True)
        result = compile(source)
        assert result.returncode == 0, result.stderr
        # (the guard catches a collision with an explicit value and with an implicit one: DLSS's jitter's H and PHASES
        # follow W, 24)
        for collision in (24, 25, 26, 171):
            broken = source.replace("HOS_OPT_VIBRATION_STATUS = 64", f"HOS_OPT_VIBRATION_STATUS = {collision}")
            assert broken != source
            assert compile(broken).returncode != 0, f"Missed ID collision at {collision}"
    print(f"PASS: {len(names)} option ids and {len(ids)} legacy ids are each their own; explicit, implicit and legacy "
          "collisions rejected")


if __name__ == "__main__":
    main()
