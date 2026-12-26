# SPDX-License-Identifier: GPL-3.0-or-later
"""How task and mesh programs run is a launch switch, not a menu row (gpu/vk/mesh_mode.h, gpu/vk/vk_main.cpp).

The Graphics tab's Mesh shaders row is gone: changing it made the next start translate every shader again and drop the
pipeline caches. RX_VK_MESH_SHADERS=native or compute chooses (any other value, or none: Automatic), and
RX_VK_FORCE_MESH_FALLBACK=1 is Compute over it as before. An old mesh_shaders= line in longshot_options.ini chooses nothing:
it is named in the log, and the menu's save drops it rather than keeping it. The rule is compiled and run alone; the
source checks read vk_main.cpp, vk_menu.cpp and vk_menu.h. No game or GPU is needed.

The log says the driver's answer apart from this run's choice: a Steam Deck's RADV offers mesh shaders, but Automatic runs it
on the compute path (issue 2245), and "mesh shaders no" there was read as a driver without them.

    python -I -B tests/test_mesh_mode_switch.py
"""
import sys
import os
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, os.path.join(ROOT, "scripts"))   # (devtools.mod_manifest: a mod's mod.toml)
from devtools import mod_manifest  # noqa: E402

RULE = r'''#include "mesh_mode.h"
#include <cstdio>
#include <cstring>
#include <initializer_list>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); return 1; } } while (0)
int main() {
    using mesh_rule::choose;
    // (the switch chooses; any other value, or none, is Automatic)
    CHECK(choose(nullptr, nullptr).mode == 0 && !strcmp(choose(nullptr, nullptr).why, "the default"));
    CHECK(choose("native", nullptr).mode == 1 && !strcmp(choose("native", nullptr).why, "mesh_program_path (RX_VK_MESH_SHADERS)"));
    CHECK(choose("compute", nullptr).mode == 2 && !strcmp(choose("compute", nullptr).why, "mesh_program_path (RX_VK_MESH_SHADERS)"));
    CHECK(choose("Native", nullptr).mode == 1 && choose("COMPUTE", nullptr).mode == 2);
    CHECK(choose("", nullptr).mode == 0 && !strcmp(choose("", nullptr).why, "the default"));
    for (const char* other : {"1", "2", "0", "automatic", "nativ", "compute2", " native", "fallback"}) {
        CHECK(choose(other, nullptr).mode == 0);
        CHECK(strstr(choose(other, nullptr).why, "mesh_program_path"));
    }
    // (RX_VK_FORCE_MESH_FALLBACK, set and not 0, is Compute over it; 0 leaves the switch to choose)
    CHECK(choose("native", "1").mode == 2 && !strcmp(choose("native", "1").why, "RX_VK_FORCE_MESH_FALLBACK"));
    CHECK(choose(nullptr, "1").mode == 2);
    CHECK(choose("native", "0").mode == 1 && choose(nullptr, "0").mode == 0);
    // (the device line: what the driver offers and what this run does, apart. Its readers take the text before
    // "; mesh shaders", so the note has no ';' of its own)
    using mesh_rule::device_note;
    CHECK(!strcmp(device_note(true, true, 0, false), "used"));
    CHECK(!strcmp(device_note(true, true, 1, false), "used"));
    CHECK(!strcmp(device_note(false, false, 0, false), "not offered by the driver"));
    CHECK(!strcmp(device_note(false, false, 2, false), "not offered by the driver"));
    const char* deck = device_note(true, false, 0, true);   // (a Steam Deck, Automatic)
    CHECK(!strncmp(deck, "offered by the driver but not used", 34));
    CHECK(strstr(deck, "RADV") && strstr(deck, "RX_VK_MESH_SHADERS=native"));
    const char* chosen = device_note(true, false, 2, false);   // (RX_VK_MESH_SHADERS=compute, RX_VK_FORCE_MESH_FALLBACK)
    CHECK(!strncmp(chosen, "offered by the driver but not used", 34) && strstr(chosen, "Compute") && !strstr(chosen, "RADV"));
    for (int mode = 0; mode < 3; mode++)
        for (int bits = 0; bits < 8; bits++) {
            const char* note = device_note(bits & 1, (bits & 1) && (bits & 2), mode, bits & 4);
            CHECK(note && *note && !strchr(note, ';') && strcmp(note, "yes") && strcmp(note, "no"));
        }
    puts("mesh mode: RX_VK_MESH_SHADERS chooses, RX_VK_FORCE_MESH_FALLBACK over it, the old ini line chooses nothing");
    return 0;
}
'''


def block(text, marker):
    start = text.index(marker)
    depth = 0
    for at in range(text.index("{", start), len(text)):
        depth += text[at] == "{"
        depth -= text[at] == "}"
        if depth == 0:
            return text[start:at + 1]
    raise SystemExit("unterminated: " + marker)


def check_source():
    vk = ROOT / "gpu" / "vk"
    main_cpp = (vk / "vk_main.cpp").read_text(encoding="utf-8")
    device = block(main_cpp, "bool create_device() {")
    if ('mesh_rule::choose(setting_word(settings_start().mesh_program_path, {nullptr, "native", "compute"}),'
            not in device or 'getenv("RX_VK_FORCE_MESH_FALLBACK"))' not in device):
        raise SystemExit("FAIL: create_device does not take the mode from the mesh_program_path setting (RX_VK_MESH_SHADERS) "
                         "through mesh_mode.h's rule")
    # (no line of the settings file reaches the choice: the old row's mesh_shaders= is no setting)
    if "mesh_shaders" in device.replace("mesh_shaders=native", ""):
        raise SystemExit("FAIL: create_device reads a mesh_shaders= line of the settings")
    if 'logf("vk: mesh shaders: %s, from %s: %s"' not in device or "mesh_choice.why" not in device:
        raise SystemExit("FAIL: the log line does not say where the mesh mode came from")
    # (Automatic's rule for RADV is kept. It asked for AMD off Windows; it asks the driver the deadlock is in, issue 2245,
    # so AMDVLK is no longer taken with it: device_policy.h mesh_mode, tests/test_device_policy.py. The driver is asked first)
    rule = "if (mesh_mode_used == 0 && fadd_driver.driverID == VK_DRIVER_ID_MESA_RADV) mesh_mode_used = 2;"
    if rule not in device:
        raise SystemExit("FAIL: Automatic no longer picks Compute with RADV")
    if not device.index("p2.pNext = &fadd_driver;") < device.index(rule):
        raise SystemExit("FAIL: Automatic's rule for RADV is decided before the driver is asked who it is")
    # (the log tells the driver's answer, dev.mesh_capable, apart from this run's, dev.mesh_shader: on a Steam Deck the
    # driver offers mesh shaders that Automatic leaves unused, and "no mesh shaders" read as the driver lacking them)
    if '"vk: no mesh shaders: task and mesh programs' in main_cpp:
        raise SystemExit("FAIL: the compute path's line says there are no mesh shaders where the driver offers them")
    if "mesh_rule::device_note(dev.mesh_capable, dev.mesh_shader, mesh_mode, " not in device:
        raise SystemExit("FAIL: create_device does not note what the driver offers apart from what this run uses")
    init = block(main_cpp, "static const MkwVkRenderer* init_body(const MkwVkHost* h) {")   # (mkwvk_init's work, behind its catch)
    line = init[init.index('logf("vk: %s, Vulkan %u.%u, driver %#x; mesh shaders %s'):]
    line = line[:line.index(";\n")]
    if 'dev.mesh_shader ? "yes" : "no"' in line or "mesh_note" not in line:
        raise SystemExit("FAIL: the device line says only this run's mesh path, not what the driver offers")
    if "mesh_mode_used = 2" in device[device.index(rule) + len(rule):device.index("if (mesh_mode_used == 2) dev.mesh_shader = false;")]:
        raise SystemExit("FAIL: Automatic picks Compute for an unmeasured configuration")

    menu = (vk / "vk_menu.cpp").read_text(encoding="utf-8")
    if "opts.mesh_mode" in menu or "mesh_shaders" in menu:
        raise SystemExit("FAIL: the menu still has a Mesh shaders row or reads its line")
    # (an old mesh_shaders= line is one of Claysong's own: no mod's setting takes it, nothing reads it)
    service = (ROOT / "game/crates/api/src/settings/service.rs").read_text(encoding="utf-8")
    if '"mesh_shaders",' not in service[service.index("pub const OWN_LINES"):]:
        raise SystemExit("FAIL: api settings/service.rs: an old mesh_shaders= line is not one of Claysong's own")
    # (#2434: the game owns the settings: no area mod declares a Mesh shaders row, so nothing reads or writes the line;
    # an old one is kept as any line the game does not know)
    for mod in mod_manifest.folders(ROOT / "game" / "mods"):
        if {s.get("id") for s in mod_manifest.read(mod).get("settings", [])} & {"mesh_shaders", "mesh_mode"}:
            raise SystemExit("FAIL: %s declares a Mesh shaders setting" % Path(mod).relative_to(ROOT).as_posix())
    if "mesh_mode" in (vk / "vk_menu.h").read_text(encoding="utf-8"):
        raise SystemExit("FAIL: the options still have a mesh_mode field")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    check_source()
    with tempfile.TemporaryDirectory(prefix="mesh-mode-") as tmp:
        src = Path(tmp) / "mesh_mode_test.cpp"
        src.write_text(RULE, encoding="utf-8")
        exe = Path(tmp) / "mesh-mode"
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-I", str(ROOT / "gpu" / "vk"), str(src),
                        "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True, timeout=60)
    print("PASS: mesh mode is a launch switch; the old ini line chooses nothing and is not written")


if __name__ == "__main__":
    main()
