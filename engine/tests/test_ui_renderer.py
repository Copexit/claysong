"""UI's drawer (gpu/vk/vk_ui.cpp, the mods' UI drawn on the renderer's painter, vk_paint.h; its contract
docs/dev/reference/ui-draw-list.md), game-free:

  - the C twins of the draw list and the input (gpu/vk/ui_draw.h) compiled as C and as C++, their static_asserts holding
    the sizes and offsets the Rust twins (game/crates/ui/src/draw.rs, input.rs) test too;
  - the wiring, in the source: nothing with a host that has no UI; the Insert menu's page asked for at UI's first tick
    with the menu open, not only by a draw of it (headless, the menu is drawn only into a shot); MkwVkHost's three members of
    version 64 after 56's, and host/rx_backend.c's table filling them; UI drawn inside the painter's frame under the menu, its
    tick first in menu_tick; only changed pages and fresh images uploaded, no pipeline of its own; the
    switch's row.

python -I -B tests/test_ui_renderer.py [--cxx g++]
"""
import argparse
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block   # noqa: E402
from vk_host_members import api_version, host_members, host_sets, host_table, in_order  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu/vk"


class Checks:
    def __init__(self):
        self.failures = []

    def true(self, what, ok, detail=""):
        if not ok:
            self.failures.append(what + ("\n    " + str(detail)[:1500] if detail else ""))

    def eq(self, what, got, want):
        self.true(what, got == want, "got %r, want %r" % (got, want))


def check_header_compiles(cxx, tmp, c):
    """ui_draw.h as C (game.h's way) and as C++, its static_asserts held; and the numbers the Rust twins test"""
    src = tmp / "ui_draw_check.c"
    src.write_text('#include "ui_draw.h"\nint main(void) { return MKW_UI_VERSION == 11u ? 0 : 1; }\n', encoding="utf-8")
    for lang, std in (("c", "c11"), ("c++", "c++17")):
        r = subprocess.run([cxx, "-x", lang, "-std=" + std, "-fsyntax-only", "-Wall", "-Wextra", "-Werror", "-I", str(VK), str(src)],
                           capture_output=True, text=True, timeout=120)
        c.true("ui_draw.h compiles as %s, its sizes held" % lang, r.returncode == 0, r.stdout + r.stderr)
    draw = (ROOT / "game/crates/ui/src/draw.rs").read_text(encoding="utf-8")
    for line in ("size_of::<Quad>(), 112", "size_of::<Vertex>(), 24", "size_of::<Clip>(), 48", "size_of::<Batch>(), 20",
                 "size_of::<Page>(), 48", "size_of::<Image>(), 24", "pub const VERSION: u32 = 11;"):
        c.true("draw.rs: its twins hold %s, as ui_draw.h" % line, line in draw)
    header = (VK / "ui_draw.h").read_text(encoding="utf-8")
    c.true("ui_draw.h: the frame is 144 bytes, as draw.rs's FrameC (24 + 9 pointers + 10 counts + the roots' pointer)",
           "sizeof(MkwUiFrame) == 144" in header and "size_of::<FrameC>(), 24 + 9 * 8 + 10 * 4 + 8" in draw)
    for name, value in (("SHAPE", "0u"), ("SHADOW", "1u"), ("MASK", "2u"), ("IMAGE", "3u"), ("GRADIENT", "4u")):
        c.true("ui_draw.h: MKW_UI_QUAD_%s is %s, as draw.rs's" % (name, value), "#define MKW_UI_QUAD_%s %s" % (name, value) in header)


def check_wiring(c):
    ui = (VK / "vk_ui.cpp").read_text(encoding="utf-8")
    for fn in ("void ui_tick() {", "void ui_draw(paint::List* dl) {"):
        body = block(ui, fn)
        c.true("vk_ui.cpp: %s does nothing with a host that has no UI (its first line)" % fn.split("(")[0],
               body.split("\n")[1].strip().startswith("if (!usable()"), body[:300])
    tex = block(ui, "void take_textures(const MkwUiFrame& f) {")
    c.true("vk_ui.cpp: a page uploads its dirty rect alone, an image only when fresh",
           "(int)p.dirty[0], (int)p.dirty[1], (int)p.dirty[2], (int)p.dirty[3], p.pixels" in tex
           and "if (!im.fresh || !im.rgba) continue;" in tex)
    draw = block(ui, "void ui_draw(paint::List* dl) {")
    c.true("vk_ui.cpp: a frame with the same lists takes no texture change again",
           "if (!f->same || f->serial != serial_taken)" in draw)
    c.true("vk_ui.cpp: with the menu closed, ui_draw draws a hosted root (and what goes over it) only for the debug page "
           "in play, and says once when it drops one for more than two presents",
           "&& (!closed || !debug)))" in draw and "debug_hosted.load(" in draw and "stray_hosted > 2 && !stray_logged" in draw,
           draw[:600])
    tick = block(ui, "void ui_tick() {")
    c.true("vk_ui.cpp: ui_tick says whether this tick hosts the debug page in play (ui_draw's one hosted root with the "
           "menu closed)", "debug_hosted.store(asked_host && !debug_now.empty()" in tick)
    c.true("vk_ui.cpp: ui_tick reads whether the menu is open once (a close on another thread mid-tick left its page "
           "asked for with the ask cleared under it)", tick.count("menu_is_open()") == 1, tick[:300])
    c.true("vk_ui.cpp: ui_draw paints nothing of its own (no fill of a bar beside a picture not the window's shape: "
           "nothing outside the menu's cards and banner)",
           "AddRect" not in draw and "PathFill" not in draw, draw[:400])
    c.true("vk_ui.cpp: no pipeline of its own (the painter's lists, vk_paint.cpp)",
           "vkCmd" not in ui and "VkPipeline" not in ui)
    menu = (VK / "vk_menu.cpp").read_text(encoding="utf-8")
    record = block(menu, "void menu_record(")
    overlays = block(menu, "void draw_overlays(")
    c.true("vk_menu.cpp: UI drawn in the overlays' frame, before the menu (under it)",
           "draw_overlays(c, ui, open);" in record
           and 0 <= overlays.index("ui_draw(c.d);") < overlays.index("if (open) draw_menu(c);"), overlays[:400])
    c.true("vk_menu.cpp: a frame of UI's begins a painter's frame (its textures are taken each present)",
           "!open && !ui) {" in record)
    tick = block(menu, "void menu_tick() {")
    c.true("vk_menu.cpp: UI's tick first (its window's keys before the menu reads its own)",
           tick[tick.index("{") + 1:].lstrip().startswith("ui_tick();"))
    api = (VK / "vk_api.h").read_text(encoding="utf-8")
    # (version 64's after version 56's, the last before them; later versions' after them: tests/vk_host_members.py)
    c.true("vk_api.h: version 64's three members together in MkwVkHost, after version 56's",
           in_order(host_members(api), ["game_world_models", "ui_present", "ui_theme", "ui_font"]))
    c.true("vk_api.h: MKWVK_API_VERSION 64 or later", api_version(api) >= 64)
    c.true("vk_api.h: version 66's input method and clipboard together, after version 65's",
           in_order(host_members(api), ["engine_text", "text_compose", "text_area", "clipboard_put"]))
    backend = (ROOT / "host/rx_backend.c").read_text(encoding="utf-8")
    c.true("host/rx_backend.c: vk_host sets them to the game side's",
           not host_sets(host_table(backend), [("ui_present", "game_ui_present"), ("ui_theme", "game_ui_theme"),
                                               ("ui_font", "game_ui_font")]))
    c.true("host/rx_backend.c: and version 65's and 66's to theirs",
           not host_sets(host_table(backend), [("engine_text", "game_engine_text"), ("text_compose", "host_text_compose"),
                                               ("text_area", "host_text_area"), ("clipboard_put", "host_clipboard_put")]))
    game = (ROOT / "game/game.h").read_text(encoding="utf-8")
    for decl in ("const struct MkwUiFrame *game_ui_present(", "void game_ui_theme(int theme);",
                 "void game_ui_font(const uint8_t *data, size_t len);"):
        c.true("game/game.h declares %s" % decl, decl in game)


def check_cursor(c):
    """UI's cursor shapes (MkwUiOutput.cursor, MkwVkHost.cursor of version 88): the C names as input.rs's numbers; the
    renderer telling the host only a change; the host's table filling it; each system's list of cursors one per shape, in
    their order, made once and set by the window's thread (SDL's system cursors, Windows' IDC_*)"""
    import re
    header = (VK / "ui_draw.h").read_text(encoding="utf-8")
    rust = (ROOT / "game/crates/ui/src/input.rs").read_text(encoding="utf-8")
    rust = rust[rust.index("pub mod cursor {"):]
    names = re.findall(r"#define MKW_UI_CURSOR_(\w+) (\d+)u", header)
    c.true("ui_draw.h: nine MKW_UI_CURSOR_* shapes", len(names) == 9, names)
    for name, value in names:
        c.true("ui_draw.h: MKW_UI_CURSOR_%s is %s, as input.rs's cursor::%s" % (name, value, name),
               "pub const %s: u32 = %s;" % (name, value) in rust)
    ui = (VK / "vk_ui.cpp").read_text(encoding="utf-8")
    tick = block(ui, "void ui_tick() {")
    c.true("vk_ui.cpp: the cursor's shape told the host only when it changed, on a host of version 88",
           "if (out.cursor != cursor_told && host->version >= 88 && host->cursor) host->cursor(cursor_told = out.cursor);"
           in tick)
    api = (VK / "vk_api.h").read_text(encoding="utf-8")
    c.true("vk_api.h: version 88's cursor after version 85's builder_bug_report",
           in_order(host_members(api), ["builder_bug_report", "cursor"]) and api_version(api) >= 88)
    backend = (ROOT / "host/rx_backend.c").read_text(encoding="utf-8")
    for windows in (True, False):
        c.true("host/rx_backend.c: vk_host's cursor is hos_display_cursor (%s)" % ("Windows" if windows else "Linux"),
               host_table(backend, windows).get("cursor") == "hos_display_cursor")
    sdl = (ROOT / "host/hos_sdl.c").read_text(encoding="utf-8")
    shape = block(sdl, "void hos_sdl_cursor_shape(int shape) {")
    # (SDL3's SDL_SystemCursor and SDL2's: DEFAULT 0, TEXT 1, CROSSHAIR 3, NWSE 5, EW 7, NS 8, MOVE 9, NOT_ALLOWED 10, POINTER 11)
    sdl_of = {"DEFAULT": 0, "POINTER": 11, "TEXT": 1, "NOT_ALLOWED": 10, "EW_RESIZE": 7, "NS_RESIZE": 8,
              "NWSE_RESIZE": 5, "MOVE": 9, "CROSSHAIR": 3}
    want = "{%s}" % ", ".join(str(sdl_of[n]) for n, _ in sorted(names, key=lambda x: int(x[1])))
    c.true("host/hos_sdl.c: SDL's system cursor for each shape, in their order", want in shape, shape[:400])
    c.true("host/hos_sdl.c: each made once (kept), set with SDL_SetCursor",
           "if (!made[shape]) made[shape] =" in shape and "SetCursor)(made[shape])" in shape)
    linux = (ROOT / "host/posix/display_sdl.c").read_text(encoding="utf-8")
    apply = block(linux, "static void cursor_apply(void) {")
    c.true("host/posix/display_sdl.c: the shape set by the window's turn only when it changed, the arrow while hidden or captured",
           "hide || mouse_captured ? 0 :" in apply and "if (shape != cursor_shape_set)" in apply, apply)
    win = (ROOT / "host/display.c").read_text(encoding="utf-8")
    of = block(win, "static HCURSOR cursor_of(LONG shape) {")
    idc = {"DEFAULT": "IDC_ARROW", "POINTER": "IDC_HAND", "TEXT": "IDC_IBEAM", "NOT_ALLOWED": "IDC_NO",
           "EW_RESIZE": "IDC_SIZEWE", "NS_RESIZE": "IDC_SIZENS", "NWSE_RESIZE": "IDC_SIZENWSE", "MOVE": "IDC_SIZEALL",
           "CROSSHAIR": "IDC_CROSS"}
    got = re.findall(r"IDC_\w+", of[:of.index("};")])
    c.eq("host/display.c: Windows' cursor for each shape, in their order", got,
         [idc[n] for n, _ in sorted(names, key=lambda x: int(x[1]))])
    c.true("host/display.c: each loaded once", "if (!loaded[shape]) loaded[shape] = LoadCursor(" in of)
    setc = win[win.index("case WM_SETCURSOR:"):]
    setc = setc[:setc.index("case WM_MOVE:")]
    c.true("host/display.c: WM_SETCURSOR hides it first, else UI's shape over the client area",
           0 <= setc.index("SetCursor(NULL);") < setc.index("SetCursor(cursor_of(cursor_shape));"), setc)


def check_menu_page_asked_at_once(c):
    """The Insert menu's page is asked for at UI's first tick with the menu open, not only by a draw of the menu: headless,
    the menu is drawn only into a shot (RX_VK_SHOT_MENU), so a page asked for by the draw alone was laid out after the
    first shot, which said "The menu is starting." however long after Insert it was taken"""
    ui = (VK / "vk_ui.cpp").read_text(encoding="utf-8")
    menu = (VK / "vk_menu.cpp").read_text(encoding="utf-8")
    tick = block(ui, "void ui_tick() {")
    asks, reads = tick.find("menu_host_ask("), tick.find("const bool asked_host")
    c.true("vk_ui.cpp: ui_tick asks for the menu's page itself (menu_host_ask) while the menu is open, before it reads the ask",
           0 <= asks < reads, tick[:600])
    # (the compact key: the one the Compact menu key row binds, none when that is a key the menu itself uses)
    keys = tick[tick.find("const int bound = settings_now().compact_menu_key;"):tick.find("in.nav |= MKW_UI_NAV_COMPACT;\n        if (text_on")]
    c.true("vk_ui.cpp: the compact menu's key is the bound one alone, let go with nothing else pressed (HeldAlone)",
           "const int compact_vk = bound > 0 && bound < 0xFF && !menu_keys::menu_uses(bound) ? bound : 0;" in keys
           and "!keys.empty()" in keys and "other |= !menu_keys::same_key(vk, compact_vk) && down(vk);" in keys
           and "compact_key.tick(compact_vk && down(compact_vk), can, other)" in keys, keys)
    has = "void menu_host_ask(" in menu
    c.true("vk_menu.cpp: menu_host_ask, the hosted page asked for without a draw", has)
    if has:
        # (the page's rects are the game side's, menu_layout.rs, for both asks: the early one is not laid out again)
        ask = "ui_host(kNoRect, kNoRect, kHostedMod, 1)"
        c.true("vk_menu.cpp: menu_host_ask asks for system/menu's page", ask in block(menu, "void menu_host_ask("))
        c.true("vk_menu.cpp: the draw asks for it as menu_host_ask does", ask in block(menu, "void draw_options("))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    cxx = shutil.which(a.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + a.cxx)
    c = Checks()
    with tempfile.TemporaryDirectory(prefix="ui-renderer-") as tmp:
        check_header_compiles(cxx, Path(tmp), c)
    check_wiring(c)
    check_cursor(c)
    check_menu_page_asked_at_once(c)
    if c.failures:
        print("FAIL: " + "\n".join(c.failures))
        sys.exit(1)
    print("PASS: UI's drawer (the draw list's C twins, the wiring)")


if __name__ == "__main__":
    main()
