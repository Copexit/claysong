"""The Insert menu's UTF-8 text (a microphone's name can be in any script; #1389 made the old Linux menu draw it). The
painter draws UTF-8 as it is; what the menu does to text itself must keep whole characters: the saved microphone name cut
to its key (text_char_start, mic_key). The real functions from gpu/vk/vk_menu.cpp and its modules, compiled with a fixture;
no GPU or game.

    python -I -B tests/test_menu_utf8.py [--cxx g++]
"""
import argparse
import subprocess
import tempfile
from pathlib import Path
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block   # noqa: E402
from menu_model_fixture import menu_sources  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    # (vk_menu.cpp and its modules, #1633: the microphone's name functions are gpu/vk/menu/audio.cpp's)
    src = menu_sources(ROOT)
    parts = [block(src, m) for m in ("size_t text_char_start(", "std::string mic_key(")]
    fixture = r'''#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)
constexpr size_t kMicNameKept = 60;
''' + "\n".join(parts) + r'''
/// Whether s is whole UTF-8: every lead byte has all its continuation bytes
bool whole(const std::string& s) {
    for (size_t i = 0; i < s.size();) {
        const unsigned char c = (unsigned char)s[i];
        const size_t n = c < 0x80 ? 1 : c >= 0xF0 ? 4 : c >= 0xE0 ? 3 : c >= 0xC0 ? 2 : 0;
        if (!n || i + n > s.size()) return false;
        for (size_t k = 1; k < n; k++)
            if (((unsigned char)s[i + k] & 0xC0) != 0x80) return false;
        i += n;
    }
    return true;
}
int main() {
    // (the saved key: at most kMicNameKept bytes, whole characters)
    std::string name;
    for (int i = 0; i < 40; i++) name += "\xD0\x96";   // (Cyrillic, two bytes each: 80 bytes)
    const std::string key = mic_key(name.c_str());
    CHECK(key.size() <= kMicNameKept && whole(key) && key.size() == 60);
    name = "x" + name;   // (now the 60th byte is inside a character)
    const std::string key2 = mic_key(name.c_str());
    CHECK(key2.size() <= kMicNameKept && whole(key2) && key2.size() == 59);
    CHECK(mic_key(nullptr).empty() && mic_key("USB Mic") == "USB Mic");
    // (a device's name with a line break would have added lines to longshot_options.ini)
    CHECK(mic_key("Mic\noutput_res=2\r") == "Mic output_res=2");   // (the line break a space, the end trimmed)
    std::printf("PASS: the menu's text cut by whole UTF-8 characters\n");
}
'''
    with tempfile.TemporaryDirectory(prefix="menu-utf8-") as tmp:
        cpp = Path(tmp) / "fixture.cpp"
        exe = Path(tmp) / "fixture"
        cpp.write_text(fixture, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-Wno-format-truncation", str(cpp), "-o", str(exe)],
                       check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
