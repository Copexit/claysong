"""The Output resolution the run started with reaches the renderer's rows whichever comes first, the game's first settings
snapshot or menu_init (#2434). No game or GPU needed: MENU_SETTINGS(output_size) of gpu/vk/vk_menu.cpp is compiled with a
stub of what it asks.

A snapshot before menu_init is kept and applied in menu_init's start pass (menu::starting()); one after it reaches the
appliers outside that pass. The size of the start (options file output_res=1024x576, a size of the player's own that is
not one of the screen's) must be taken either way: else custom_output stays none, the capabilities list no 1024x576, and
the game's settings read the Output resolution as the game's own while the game runs at 1024x576. A snapshot later in
play leaves it alone (a size changes there through the preview, LS_PREVIEW_*).
"""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]

PREFIX = r'''
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL %d: %s\n", __LINE__, #x); exit(1); } } while (0)
struct LsSettings { int output_res_w, output_res_h; };
static struct { int output_res; } opts;
static bool start_pass = false;
namespace menu { static bool starting() { return start_pass; } }
static std::string parsed;   // (the sizes the applier parsed, in order)
static int parse_output(const char* text) { parsed += std::string(text) + ";"; return 7; }
static int synced = 0;   // (outputs_sync after menu_init: the size started with and its shape)
[[maybe_unused]] static void outputs_sync() { synced++; }
#define MENU_SETTINGS(name, ...) static void menu_settings_##name([[maybe_unused]] const LsSettings& now, [[maybe_unused]] const LsSettings& at_start)
'''

FIXTURE = r'''
int main(int argc, char** argv) {
    const LsSettings start{1024, 576}, later{1920, 1080};
    if (argc > 1 && !strcmp(argv[1], "before")) {   // (the snapshot before menu_init: its start pass)
        start_pass = true;
        menu_settings_output_size(start, start);
        start_pass = false;
    } else {                                          // (menu_init first: the snapshot reaches the appliers in play)
        menu_settings_output_size(start, start);
    }
    CHECK(parsed == "1024x576;" && opts.output_res == 7);
    CHECK(synced == (argc > 1 && !strcmp(argv[1], "before") ? 0 : 1));   // (menu_init syncs after its start pass)
    opts.output_res = 3;   // (a preview kept since)
    menu_settings_output_size(later, start);
    CHECK(parsed == "1024x576;" && opts.output_res == 3);   // (a later snapshot: the size is not taken again)
    puts("the Output resolution of the start: taken once, before or after menu_init");
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    args = p.parse_args()
    menu = (ROOT / "gpu/vk/vk_menu.cpp").read_text(encoding="utf-8")
    applier = block(menu, 'MENU_SETTINGS(output_size, "output_res")')
    with tempfile.TemporaryDirectory(prefix="output-size-start-") as tmp:
        src = Path(tmp) / "fixture.cpp"
        exe = Path(tmp) / ("fixture.exe" if sys.platform == "win32" else "fixture")
        src.write_text(PREFIX + applier + "\n" + FIXTURE, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++17", "-Wall", "-Wextra", str(src), "-o", str(exe)], check=True)
        for order in ("before", "after"):
            subprocess.run([str(exe), order], check=True)
    print("PASS: the Output resolution of the start taken once, the snapshot before or after menu_init")


if __name__ == "__main__":
    main()
