"""The Insert menu's text fields: typed text from the window to a field (the first one is Custom output size).

#2434 f: a field is the menu system mod's, through the mods' UI (gpu/vk/vk_ui.cpp), which asks the host for the typed
text (MkwVkHost.take_text); what the field takes (Custom output size's rules) is settings-host's
(settings_host::tests::a_custom_output_size_is_checked_as_its_field_did). Checked here: the host's side, cut out of
host/rx_backend.c, compiled as C (the bounded queue, focus, UTF-8 and first-line paste); the Windows focused key branch,
run with key-state stubs (paste repeats); and the wiring: vk_host setting take_text to the host's taker,
WM_CHAR, SDL's text input, the UI's field taking and giving back the keyboard. No GPU, game or window.

Each generated source opts out of Microsoft's secure-CRT deprecation annotations before any header, as the other
fixtures do. The test still treats warnings as errors and executes the same field and queue checks on Windows.

    python -I -B tests/test_menu_text_field.py [--cxx g++]
"""
import argparse
import re
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
import sys  # noqa: E402
sys.path.insert(0, str(ROOT / "tests"))
from vk_host_members import host_members, host_table  # noqa: E402


def block(text, marker):
    """The text from marker to the end of the brace block that follows it (a function, or a struct with its ;)"""
    start = text.index(marker)
    end = text.index("{", start) + 1
    depth = 1
    while depth:
        depth += (text[end] == "{") - (text[end] == "}")
        end += 1
    return text[start:end] + (";" if text[end:end + 1] == ";" else "")


def between(text, first, last):
    start = text.index(first)
    return text[start:text.index(last, start)]


def need(text, pattern, what):
    if not re.search(pattern, text, re.S):
        raise SystemExit("FAIL: " + what)


HOST_FIXTURE = r'''#define _CRT_SECURE_NO_WARNINGS
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); exit(1); } } while (0)
typedef long LONG;
typedef int SRWLOCK;
#define SRWLOCK_INIT 0
static int locked;
static void AcquireSRWLockExclusive(SRWLOCK *l) { (void)l; CHECK(!locked); locked = 1; }
static void ReleaseSRWLockExclusive(SRWLOCK *l) { (void)l; CHECK(locked); locked = 0; }
static LONG InterlockedExchange(volatile LONG *p, LONG v) { LONG o = *p; *p = v; return o; }
static LONG InterlockedCompareExchange(volatile LONG *p, LONG v, LONG cmp) { LONG o = *p; if (o == cmp) *p = v; return o; }
@@TEXT_ENUMS@@
static int pastes;
void hos_display_paste(void) { pastes++; }
int hos_keyboard_counts(int key) { (void)key; return 1; }   /* (host/rx_backend.c's drain asks the keyboard policy: here it always counts) */
@@CUT@@
static int take(int focus, uint32_t *out) { return host_take_text(focus, out, 512); }
int main(void) {
    uint32_t out[512];
    hos_text_put('a');   /* (no field has the keyboard: dropped) */
    CHECK(!hos_text_focus() && take(HOS_TEXT_OFF, out) == 0);
    CHECK(take(HOS_TEXT_ON, out) == 0 && hos_text_focus());
    hos_text_put('h'), hos_text_put('i'), hos_text_put(HOS_TEXT_KEY | 8);
    CHECK(take(HOS_TEXT_ON, out) == 3 && out[0] == 'h' && out[1] == 'i' && out[2] == (HOS_TEXT_KEY | 8));
    CHECK(take(HOS_TEXT_ON, out) == 0);
    /* (UTF-8, as SDL's text input gives it: each character's code point, whatever its length) */
    hos_text_put_utf8("a\xC3\xA9\xE4\xB8\xAD\xF0\x9F\x98\x80z", 0);
    CHECK(take(HOS_TEXT_ON, out) == 5 && out[0] == 'a' && out[1] == 0xE9 && out[2] == 0x4E2D && out[3] == 0x1F600 && out[4] == 'z');
    /* (a broken sequence left out, the byte that broke it read as a character of its own) */
    hos_text_put_utf8("\xC3(\xE4\xB8x\x80\xFFq", 0);
    CHECK(take(HOS_TEXT_ON, out) == 3 && out[0] == '(' && out[1] == 'x' && out[2] == 'q');
    /* (a paste: its first line alone; a typed line break is a character, which the menu leaves out) */
    hos_text_put_utf8("abc\r\ndef", 1);
    CHECK(take(HOS_TEXT_ON, out) == 3 && out[2] == 'c');
    hos_text_put_utf8("one\ntwo", 0);
    CHECK(take(HOS_TEXT_ON, out) == 7 && out[3] == '\n');
    hos_text_put_utf8(NULL, 1);
    CHECK(take(HOS_TEXT_ON, out) == 0);
    /* (taken in order a few at a time) */
    for (uint32_t c = 0; c < 10; c++) hos_text_put('0' + c);
    CHECK(host_take_text(HOS_TEXT_ON, out, 4) == 4 && out[3] == '3' && host_take_text(HOS_TEXT_ON, out, 64) == 6 && out[0] == '4');
    /* (the queue holds TEXT_QUEUE, the rest dropped) */
    for (int i = 0; i < TEXT_QUEUE + 50; i++) hos_text_put('x');
    CHECK(take(HOS_TEXT_ON, out) == TEXT_QUEUE);
    /* (Paste asks the window for the clipboard; the field losing the keyboard drops what was typed) */
    CHECK(take(HOS_TEXT_PASTE, out) == 0 && pastes == 1 && hos_text_focus());
    hos_text_put('q');
    CHECK(take(HOS_TEXT_OFF, out) == 0 && !hos_text_focus());
    hos_text_put('r');
    CHECK(take(HOS_TEXT_ON, out) == 0 && !locked);
    puts("PASS: the text queue: only while a field has the keyboard, in order, UTF-8 to characters, a paste's first line");
    return 0;
}
'''

WINDOWS_FIXTURE = r'''#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); exit(1); } } while (0)
enum { VK_CONTROL = 0x11, VK_SHIFT = 0x10, VK_INSERT = 0x2d, VK_LEFT = 0x25, VK_RIGHT = 0x27,
       VK_HOME = 0x24, VK_END = 0x23, VK_BACK = 8, VK_DELETE = 0x2e, VK_RETURN = 13, VK_ESCAPE = 0x1b };
@@TEXT_ENUMS@@
static int focused = 1, ctrl = 0, shift = 0, pastes = 0, keys = 0;
static uint32_t last_key;
static int hos_text_focus(void) { return focused; }
static int GetKeyState(int k) { return (k == VK_CONTROL ? ctrl : shift) ? -1 : 0; }
static void paste_clipboard(int w) { (void)w; pastes++; }
static void hos_text_put(uint32_t c) { last_key = c; keys++; }
int hos_keyboard_counts(int key) { (void)key; return 1; }   /* (display.c's paste shortcut asks the keyboard policy: here it always counts) */
static void keydown(uint32_t wp, intptr_t lp) {
    const int w = 0;
    @@WIN_KEYS@@
}
int main(void) {
    ctrl = 1;
    keydown('V', 0), keydown('V', (intptr_t)1 << 30);
    CHECK(pastes == 1 && keys == 0);
    ctrl = 0, shift = 1;
    keydown(VK_INSERT, 0), keydown(VK_INSERT, (intptr_t)1 << 30);
    CHECK(pastes == 2 && keys == 0);
    shift = 0;
    keydown('V', 0), keydown(VK_INSERT, 0);
    CHECK(pastes == 2 && keys == 0);
    keydown(VK_BACK, 0), keydown(VK_BACK, (intptr_t)1 << 30);
    CHECK(keys == 2 && last_key == (HOS_TEXT_KEY | VK_BACK));
    focused = 0, ctrl = 1;
    keydown('V', 0), keydown(VK_BACK, 0);
    CHECK(pastes == 2 && keys == 2);
    puts("PASS: test_windows_paste_repeats: Ctrl+V and Shift+Insert once per press; editing keys still repeat");
    return 0;
}
'''


def check_host_table(fields, table):
    """vk_host sets take_text to host_take_text and screen_size to host_screen_size, members both of MkwVkHost"""
    if "take_text" not in fields or table.get("take_text") != "host_take_text":
        raise SystemExit("FAIL: vk_api.h / rx_backend.c: vk_host does not set take_text to host_take_text (%r)"
                         % table.get("take_text"))
    if "screen_size" not in fields or table.get("screen_size") != "host_screen_size":
        raise SystemExit("FAIL: vk_api.h / rx_backend.c: vk_host does not set screen_size to host_screen_size (%r)"
                         % table.get("screen_size"))


def compile_run(cxx, lang, std, source, name, tmp):
    """source compiled as lang (c++ or c, the C++ driver given -x) and run"""
    src, exe = Path(tmp) / (name + ".src"), Path(tmp) / name
    src.write_text(source, encoding="utf-8")
    subprocess.run([cxx, "-x", lang, "-std=" + std, "-Wall", "-Wextra", "-Werror", "-I" + str(ROOT), str(src), "-o", str(exe)],
                   check=True)
    subprocess.run([str(exe)], check=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    menu = (ROOT / "gpu/vk/vk_menu.cpp").read_text(encoding="utf-8")
    api = (ROOT / "gpu/vk/vk_api.h").read_text(encoding="utf-8")
    backend = (ROOT / "host/rx_backend.c").read_text(encoding="utf-8")
    hid = (ROOT / "host/nn_hid.c").read_text(encoding="utf-8")
    enums = "\n".join(re.findall(r"^enum \{ HOS_TEXT_[^\n]*\};$", api, re.M))
    if enums.count("enum") != 2:
        raise SystemExit("FAIL: vk_api.h: no HOS_TEXT_KEY and HOS_TEXT_OFF/ON/PASTE")
    # (the text queue, to its taker: what follows it in rx_backend.c, the input recordings' callbacks, is another check's)
    # (the cut holds the input method's composition buffer too, which only hos_text_compose, not cut, fills: named once
    #  here so the fixture's -Werror takes it)
    host_cut = (between(backend, "enum { TEXT_QUEUE", "static int host_take_text(") +
                block(backend, "static int host_take_text(") + "\n"
                + "char *const composition_not_cut = text_compose;\n")
    win = (ROOT / "host/display.c").read_text(encoding="utf-8")
    win_keys = block(win[win.index("case WM_KEYDOWN: {"):], "if (hos_text_focus()) {")
    with tempfile.TemporaryDirectory(prefix="menu-text-") as tmp:
        compile_run(a.cxx, "c", "c11", HOST_FIXTURE.replace("@@TEXT_ENUMS@@", enums).replace("@@CUT@@", host_cut), "host", tmp)
        compile_run(a.cxx, "c", "c11", WINDOWS_FIXTURE.replace("@@TEXT_ENUMS@@", enums).replace("@@WIN_KEYS@@", win_keys),
                    "windows", tmp)

    # ---- the wiring ----
    version = int(re.search(r"#define MKWVK_API_VERSION (\d+)", api).group(1))
    if version < 22:
        raise SystemExit("FAIL: vk_api.h: MkwVkHost grew without an MKWVK_API_VERSION bump")
    # (host/rx_backend.c's vk_host sets each MkwVkHost member by name: take_text is host_take_text's)
    fields = host_members(api)
    table = host_table(backend)
    check_host_table(fields, table)
    for member, other in (("take_text", "host_screen_size"), ("screen_size", "host_take_text")):
        try:
            check_host_table(fields, dict(table, **{member: other}))
        except SystemExit:
            pass
        else:
            raise SystemExit("FAIL: test_api_append: vk_host's %s set to %s was accepted" % (member, other))
    comment_version = re.search(r"/\* \(claysong, version (\d+)\) typed text", api)
    if not comment_version or int(comment_version.group(1)) != 22:
        raise SystemExit("FAIL: text API comment must name its introduction at version 22")
    print("PASS: test_api_append: vk_host sets take_text and screen_size to the host's own")
    need(win, r"case WM_CHAR: \{.*?hos_text_put\(c\);.*?return 0;", "display.c: WM_CHAR does not reach the menu's text field")
    need(win, r"case WM_KEYDOWN: \{.*?if \(hos_text_focus\(\)\) \{.*?paste_clipboard\(w\);.*?hos_text_put\(HOS_TEXT_KEY \| \(uint32_t\)wp\);",
         "display.c: the editing keys and Ctrl+V do not reach the menu's text field")
    need(win, r"case WM_APP \+ 12:[^\n]*\n\s*paste_clipboard\(w\);", "display.c: the menu's Paste is not WM_APP + 12")
    if len(re.findall(r"case WM_APP \+ 12:", win)) != 1:
        raise SystemExit("FAIL: display.c: WM_APP + 12 is handled twice")
    need(win, r"GetClipboardData\(CF_UNICODETEXT\)", "display.c: the clipboard is not read as Unicode")
    sdl = (ROOT / "host/posix/display_sdl.c").read_text(encoding="utf-8")
    need(sdl, r"case HOS_SDL_EV_TEXT:\s*hos_text_put_utf8\(e\.text, 0\);", "display_sdl.c: SDL's text input does not reach the field")
    need(sdl, r"if \(hos_text_focus\(\)\) text_key\(&e\);", "display_sdl.c: the editing keys do not reach the field")
    need(sdl, r"if \(hos_text_focus\(\) != text_on\) hos_sdl_text_input\(window, text_on = hos_text_focus\(\)\);",
         "display_sdl.c: SDL's text input is not on only while a field has the keyboard")
    sdl_lib = (ROOT / "host/hos_sdl.c").read_text(encoding="utf-8")
    if len(re.findall(r"case 0x303:", sdl_lib)) != 2 or "HOS_SDL_EV_TEXT" not in sdl_lib:
        raise SystemExit("FAIL: hos_sdl.c: SDL3's and SDL2's text input events are not both read")
    # (#2434 f: a text field is the menu system mod's, through the mods' UI (gpu/vk/vk_ui.cpp): it tells the host when a
    # field has the keyboard and takes what was typed; the renderer's own menu lets the keyboard go while the UI owns none)
    ui_cpp = (ROOT / "gpu/vk/vk_ui.cpp").read_text(encoding="utf-8")
    need(ui_cpp, r"host->take_text\(HOS_TEXT_ON, got_text, 64\)", "vk_ui.cpp: the UI's field does not take the typed text")
    need(ui_cpp, r"host->take_text\(HOS_TEXT_OFF, drop, 64\), text_on = false;", "vk_ui.cpp: the field's end does not give the keyboard back")
    need(menu, r"if \(host && host->take_text && !ui_owns_text\(\)\) \{", "vk_menu.cpp: the menu takes the keyboard from the UI's field")
    need(hid, r"static int key\(int vk\) \{ return !hos_input_held\(\) &&",
         "nn_hid.c: the game's keys are not held back while the menu (and so a field) has the keyboard")
    print("PASS: the text field's wiring: the interface's take_text, WM_CHAR, SDL's text input, the UI's field")


if __name__ == "__main__":
    main()
