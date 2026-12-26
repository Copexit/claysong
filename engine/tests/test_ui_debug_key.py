"""A mod's debug page closes with the key that opened it (#2434). No game or GPU needed: take_keys of gpu/vk/vk_ui.cpp
is compiled with a stub of the host's key queue.

With the menu closed, the hosted debug page has the input, and take_keys takes every key pressed from the window's queue
for it. The page's own key (its Open debug page keybind, vk_menu.cpp mods_debug_keys) must stay in the queue, so
mods_debug_keys sees it and toggles the page shut; with the menu open, the menu's page takes it (a Keybind listening).
Run: python3 -I tests/test_ui_debug_key.py [--cxx g++]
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
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL %d: %s\n", __LINE__, #x); exit(1); } } while (0)
enum { VK_UP = 0x26, VK_DOWN = 0x28, VK_LEFT = 0x25, VK_RIGHT = 0x27, VK_RETURN = 0x0D, VK_ESCAPE = 0x1B, VK_PRIOR = 0x21,
       VK_NEXT = 0x22, VK_DELETE = 0x2E };
enum { MKW_UI_NAV_UP = 1, MKW_UI_NAV_DOWN = 2, MKW_UI_NAV_LEFT = 4, MKW_UI_NAV_RIGHT = 8, MKW_UI_NAV_CONFIRM = 16,
       MKW_UI_NAV_BACK = 32, MKW_UI_NAV_TAB_PREV = 64, MKW_UI_NAV_TAB_NEXT = 128, MKW_UI_NAV_RESET = 256 };
struct MkwUiInput { uint32_t nav; };
static int queue[256];   // (the window's key presses)
static int take(int vk) { const int g = queue[vk]; queue[vk] = 0; return g; }
static struct { int (*take_key_press)(int); } host_v{take}, *host = &host_v;
static bool pad_last = true;
static bool menu_open = false;
static bool menu_is_open() { return menu_open; }
std::atomic<bool> ui_debug_vk[256];
#define MKW_UI_OUT_LISTENS 2048u   // (ui_draw.h's: a Keybind listens)
std::atomic<uint32_t> asked{0};    // (vk_ui.cpp's: MKW_UI_OUT_* of the last frame taken; no Keybind listens here)
'''

FIXTURE = r'''
int main() {
    ui_debug_vk['K'].store(true);   // (Enemy Names' Open debug page on K)
    MkwUiInput in{};
    std::vector<uint16_t> keys;
    queue['K'] = queue['J'] = 1;
    take_keys(in, keys, true);
    CHECK(keys.size() == 1 && keys[0] == 'J');   // (the page's other keys: its own)
    CHECK(queue['K'] == 1);                       // (its key left for mods_debug_keys: K closes the page)
    menu_open = true;                             // (the menu open: its page takes K, a Keybind listening)
    keys.clear();
    take_keys(in, keys, true);
    CHECK(keys.size() == 1 && keys[0] == 'K' && queue['K'] == 0);
    puts("a debug page's key left in the queue with the menu closed");
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    args = p.parse_args()
    src_ui = (ROOT / "gpu/vk/vk_ui.cpp").read_text(encoding="utf-8")
    fn = block(src_ui, "static void take_keys(MkwUiInput& in, std::vector<uint16_t>& keys, bool hosting)")
    with tempfile.TemporaryDirectory(prefix="ui-debug-key-") as tmp:
        src = Path(tmp) / "fixture.cpp"
        exe = Path(tmp) / ("fixture.exe" if sys.platform == "win32" else "fixture")
        src.write_text(PREFIX + fn + "\n" + FIXTURE, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++17", "-Wall", "-Wextra", str(src), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)
    print("PASS: a debug page's key closes the page it opened")


if __name__ == "__main__":
    main()
