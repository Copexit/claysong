"""The Linux window's UI keys go by the key the layout and the system's remaps make (SDL's keycode), not by the key's
place: Caps Lock remapped to Esc (XKB caps:escape, sway) is Esc to the Insert menu; the game's other keys stay by
their place (scancode), as the saved bindings are. Compiles host/posix/display_sdl.c's scancode_vk and ui_key_vk alone;
no SDL, window or game.
python -I -B tests/test_ui_keys_by_keycode.py [--cc cc]
"""
import argparse
from pathlib import Path
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cc", "{cc}"]
RUN_ALL_SKIP = {"windows": "built over host/posix (Linux)"}

ROOT = Path(__file__).resolve().parents[1]


def function(source, signature):
    start = source.index(signature)
    end = source.index("{", start) + 1
    depth = 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end]


MAIN = r"""
#include <stdio.h>
#include <stdlib.h>
#define CHECK(c) do { if (!(c)) { fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #c); exit(1); } } while (0)
int main(void) {
    CHECK(ui_key_vk(0x1B, 57) == VK_ESCAPE);        /* (Caps Lock's place, Esc's keycode: Esc) */
    CHECK(ui_key_vk(0x1B, 41) == VK_ESCAPE);        /* (Esc itself) */
    CHECK(ui_key_vk(0x40000039, 41) == 0);          /* (Esc's place remapped to Caps Lock: no Esc) */
    CHECK(ui_key_vk(0, 41) == VK_ESCAPE);           /* (no keycode, the control bridge's: by its place) */
    CHECK(ui_key_vk(0x0D, 40) == VK_RETURN);
    CHECK(ui_key_vk(0x40000052, 82) == VK_UP);
    CHECK(ui_key_vk('q', 20) == 'Q');               /* (a game key: by its place, as its binding is) */
    CHECK(ui_key_vk('a', 20) == 'Q');               /* (AZERTY's A at Q's place: Q, the saved binding's) */
    CHECK(scancode_vk(229) == VK_RSHIFT);           /* (the compact menu's key, told from the left one) */
    CHECK(scancode_vk(225) == VK_LSHIFT);
    puts("ok");
    return 0;
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cc", default="cc")
    args = parser.parse_args()
    sdl = (ROOT / "host/posix/display_sdl.c").read_text(encoding="utf-8")
    unit = "#include <windows.h>\n" + function(sdl, "static int scancode_vk(") + "\n" + \
        function(sdl, "static int ui_key_vk(") + "\n" + MAIN
    with tempfile.TemporaryDirectory(prefix="ui-keys-") as temp:
        src, exe = Path(temp) / "fixture.c", Path(temp) / "fixture"
        src.write_text(unit, encoding="utf-8")
        subprocess.run([args.cc, "-std=c11", "-I", str(ROOT / "host/posix"), "-o", str(exe), str(src)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
