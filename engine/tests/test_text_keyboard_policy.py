"""Text intake drains suppressed keyboard events, but preserves asynchronous controller paste.

Compile the real host queue, keyboard policy, SDL text-key path and Windows focused
key branch; the existing menu-text fixture separately drives controller editing.
    python -I -B tests/test_text_keyboard_policy.py [--cxx g++]
"""
import argparse
import importlib.util
from pathlib import Path
import re
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    spec = importlib.util.spec_from_file_location("menu_text", ROOT / "tests/test_menu_text_field.py")
    text = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(text)
    backend = (ROOT / "host/rx_backend.c").read_text()
    api = (ROOT / "gpu/vk/vk_api.h").read_text()
    hid = (ROOT / "host/nn_hid.c").read_text()
    enums = "\n".join(re.findall(r"^enum \{ HOS_TEXT_[^\n]*\};$", api, re.M))
    policy = text.block(hid, "static int keyboard_counts(")
    queue = text.between(backend, "enum { TEXT_QUEUE", "static const MkwVkHost vk_host")
    # (main's input-recording wrappers sit at the end of this stretch of rx_backend.c, pulling host/input_movie.h and
    # its functions; neither is this fixture's subject - the text queue is - so the block is cut before them)
    queue = queue[:queue.index("/* (claysong, issue 1113) MkwVkHost's input recordings")]
    source = text.HOST_FIXTURE.split("int main(void) {")[0]
    source = source.replace("int hos_keyboard_counts(int key) { (void)key; return 1; }", "")
    source = source.replace("@@TEXT_ENUMS@@", enums).replace("@@CUT@@", """
static int mode, pad_count_now;
/* (#2434, host/game_settings.h: the game's snapshot's keyboard row; no menu holds the input here) */
static int row_mode() { return mode; }
#define HOS_SETTING(field, otherwise) ((void)sizeof #field, (void)(otherwise), row_mode())
static int hos_input_held(void) { return 0; }
volatile int hos_scene_rgba16f;   /* (host/nn_vi.c's, which rx_backend.c's stretch reads) */
/* (the window's input method and clipboard, version 66: nothing to place here) */
void hos_display_text_area(void) {}
void hos_display_clipboard(void) {}
#pragma GCC diagnostic ignored "-Wunused-function"
#ifdef __clang__   /* (clang's own: GCC's -Wall calls a clang pragma unknown) */
#pragma clang diagnostic ignored "-Wunknown-warning-option"
#pragma clang diagnostic ignored "-Wunused-but-set-global"
#endif
""" + policy + "\nint hos_keyboard_counts(int key) { return keyboard_counts(key); }\n" + queue)
    win = (ROOT / "host/display.c").read_text()
    source += r'''
typedef uint16_t WCHAR;
typedef int HWND;
typedef const void *HANDLE;
enum { CF_UNICODETEXT = 13 };
static const WCHAR clipboard[] = {'1','9','2','0','x','8','0','0',0xD83D,0xDE00,'\n','x',0};
static int OpenClipboard(HWND w) { (void)w; return 1; }
static HANDLE GetClipboardData(int kind) { (void)kind; return clipboard; }
static const void *GlobalLock(HANDLE h) { return h; }
static void GlobalUnlock(HANDLE h) { (void)h; }
static void CloseClipboard(void) {}
''' + text.block(win, "static void paste_clipboard(")
    source += r'''
int main(void) {
    uint32_t out[512];
    const int modes[] = {0, 2};
    CHECK(take(HOS_TEXT_ON, out) == 0);
    for (int k = 0; k < 2; k++) {
        mode = modes[k]; pad_count_now = 1;
        hos_text_put('9'); hos_text_put(HOS_TEXT_KEY | 27); hos_text_put(HOS_TEXT_KEY | 13);
        CHECK(take(HOS_TEXT_ON, out) == 0); /* no character, cancel or commit */
        mode = 1;
        CHECK(take(HOS_TEXT_ON, out) == 0); /* no backlog on re-enable */
        hos_text_put('8'); hos_text_put(HOS_TEXT_KEY | 13);
        CHECK(take(HOS_TEXT_ON, out) == 2 && out[0] == '8' && out[1] == (HOS_TEXT_KEY | 13));
        mode = modes[k];
        CHECK(take(HOS_TEXT_PASTE, out) == 0); /* request only, clipboard arrives later */
        hos_text_put('x'); hos_text_put(HOS_TEXT_KEY | 27);
        hos_text_put_utf8("1920x800\nnot pasted", 1);
        CHECK(take(HOS_TEXT_ON, out) == 8 && out[0] == '1' && out[7] == '0');
        /* Suppressed events never reach the queue at all, even behind a long paste: the intake checks the policy
           at the event, so a later re-enable cannot replay them and a hot-plug mid-drain cannot lose a paste. */
        for (int i = 0; i < 80; i++) hos_text_put_utf8("1", 1);
        for (int i = 0; i < 80; i++) hos_text_put(HOS_TEXT_KEY | 27);
        CHECK(host_take_text(HOS_TEXT_ON, out, 64) == 64);
        mode = 1;
        CHECK(take(HOS_TEXT_ON, out) == 16);   /* (the pasted '1's the max of 64 left over; the Escapes were never queued) */
        CHECK(take(HOS_TEXT_ON, out) == 0);
    }
    mode = 0; pad_count_now = 0;
    hos_text_put('7');
    CHECK(take(HOS_TEXT_ON, out) == 1 && out[0] == '7');
    mode = 2; pad_count_now = 1;
    hos_text_put('x'); paste_clipboard(1);
    CHECK(take(HOS_TEXT_ON, out) == 9 && out[0] == '1' && out[8] == 0x1F600);
    puts("PASS: Auto/Off text drains, On/Auto-without-pad typing, asynchronous paste and full-buffer draining");
}
'''
    sdl = (ROOT / "host/posix/display_sdl.c").read_text()
    sdl_source = r'''
#include <cassert>
#include <cstdint>
#include <cstddef>
enum { VK_LEFT=37, VK_RIGHT=39, VK_HOME=36, VK_END=35, VK_BACK=8, VK_DELETE=46,
       VK_RETURN=13, VK_ESCAPE=27, HOS_TEXT_KEY=0x40000000 };
struct HosSdlEvent { int key, mod, scancode, repeat; };
static bool allowed;
[[maybe_unused]] static int pastes, keys;
int hos_keyboard_counts(int) { return allowed; }
void paste_clipboard() { ++pastes; }
void hos_text_put(uint32_t) { ++keys; }
// (display_sdl.c's ui_key_vk by the key's place alone: the layout's remaps are not this fixture's subject)
static int ui_key_vk(int, int scancode) {
    static const int sc[][2] = {{80, VK_LEFT}, {79, VK_RIGHT}, {74, VK_HOME}, {77, VK_END}, {42, VK_BACK},
                                {76, VK_DELETE}, {40, VK_RETURN}, {88, VK_RETURN}, {41, VK_ESCAPE}};
    for (const auto& k : sc) if (k[0] == scancode) return k[1];
    return 0;
}
'''+ text.block(sdl, "static void text_key(") + r'''
int main() {
    HosSdlEvent e{'v',0xC0,0,0};
    text_key(&e); assert(pastes == 0);
    e = {0,3,73,0}; text_key(&e); assert(pastes == 0);
    allowed=true; text_key(&e); assert(pastes == 1);
    e.repeat=1; text_key(&e); assert(pastes == 1);
    e={0,0,40,0}; text_key(&e); assert(keys == 1);
}
'''
    win = (ROOT / "host/display.c").read_text()
    win_keys = text.block(win[win.index("case WM_KEYDOWN: {"):], "if (hos_text_focus()) {")
    win_source = text.WINDOWS_FIXTURE.replace("@@TEXT_ENUMS@@", enums).replace("@@WIN_KEYS@@", win_keys)
    # Run the original paste-repeat checks, then test that the policy blocks keyboard paste.
    win_source = win_source.replace("int hos_keyboard_counts(int key) { (void)key; return 1; }", "")
    win_source = win_source.replace("static int focused =", "static int allowed = 1;\nint hos_keyboard_counts(int key) { (void)key; return allowed; }\nstatic int focused =")
    win_source = win_source.replace('    return 0;\n}', '''    allowed = 0; focused = 1; ctrl = 1; shift = 0;
    const int before = pastes;
    keydown('V', 0);
    ctrl = 0; shift = 1; keydown(VK_INSERT, 0);
    CHECK(pastes == before);
    return 0;
}''')
    with tempfile.TemporaryDirectory(prefix="text-keyboard-") as tmp:
        text.compile_run(args.cxx, "c", "c11", source, "queue", tmp)
        text.compile_run(args.cxx, "c++", "c++20", sdl_source, "sdl", tmp)
        text.compile_run(args.cxx, "c", "c11", win_source, "windows", tmp)
    print("PASS: native keyboard paste follows policy; explicit controller paste remains separate")


if __name__ == "__main__":
    main()
