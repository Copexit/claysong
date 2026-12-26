"""The ReShade preset row's choices are the renderer's presets. The menu draws the row from the graphics system mod's
declaration (game/mods/graphics/mod.toml), while a choice's number selects a preset of the renderer's list
(preset_choices, gpu/vk/menu/reshade.cpp): this compiles that list from the real source and checks that the row declares
the same names in the same order, and takes nothing more from a list of the PC's (the player's INI files are the User
preset file row's, and appended to this row they would take built-in presets' numbers).

    python -I -B tests/test_reshade_preset_list.py [--cxx g++]
"""
import argparse
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "g++"]

ROOT = Path(__file__).resolve().parents[1]

PROGRAM = """
#include <array>
#include <cstdio>
#include <vector>
#include "reshade/fx_builtin.h"

namespace mkwvk {
%s
}

int main() {
    for (const char* name : mkwvk::preset_choices()) std::puts(name);
}
"""


def renderer_presets(cxx):
    source = (ROOT / "gpu" / "vk" / "menu" / "reshade.cpp").read_text(encoding="utf-8")
    function = block(source, "const std::vector<const char*>& preset_choices()")
    with tempfile.TemporaryDirectory(prefix="reshade-list-") as tmp:
        program, exe = Path(tmp) / "list.cpp", Path(tmp) / "list"
        program.write_text(PROGRAM % function, encoding="utf-8")
        subprocess.run([cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-I", str(ROOT / "gpu" / "vk"),
                        str(program), "-o", str(exe)], check=True)
        return subprocess.run([str(exe)], check=True, capture_output=True, text=True).stdout.splitlines()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    presets = renderer_presets(args.cxx)
    manifest = tomllib.loads((ROOT / "game" / "mods" / "graphics" / "mod.toml").read_text(encoding="utf-8"))
    rows = [row for row in manifest["settings"] if row["id"] == "reshade_preset"]
    if len(rows) != 1:
        raise SystemExit("game/mods/graphics/mod.toml: %d reshade_preset rows" % len(rows))
    declared = rows[0]["options"]
    if declared != presets:
        missing = [name for name in presets if name not in declared]
        raise SystemExit("the ReShade preset row declares %d choices, the renderer has %d\nrow: %s\nmissing: %s"
                         % (len(declared), len(presets), declared, missing))
    if "choicesFrom" in rows[0]:
        raise SystemExit("the ReShade preset row appends the PC's %r list after the presets" % rows[0]["choicesFrom"])
    print("ReShade preset row: the renderer's %d presets" % len(presets))


if __name__ == "__main__":
    main()
