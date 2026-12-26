// The Insert menu's hit-test (gpu/vk/vk_menu_hit.h): the controls as recorded while drawing (Map::add), and where a mouse
// position falls on them, in the window image's pixels: the ReShade comparison's bar (its buttons and their arrows), the
// restart question's buttons; off the controls and off the menu; through a window whose pixels are not the swapchain's.
#include "../gpu/vk/vk_menu_hit.h"

#include <cmath>
#include <cstdio>

#define CHECK(name, condition) do { if (!(condition)) { std::fprintf(stderr, "FAIL %s at line %d\n", name, __LINE__); return 1; } } while (0)

using namespace mkwvk::menu_hit;

int main() {
    Map m;
    Hit h;
    // ---- the ReShade comparison's bar (gpu/vk/menu/reshade.cpp draw_comparison): a button, and one with its arrows over
    // its ends, recorded after it (drawn on top) ----
    m.clear(0, 0, 1920, 1080);
    m.add(100, 1000, 400, 1040, kButton, 0);
    m.add(420, 1000, 900, 1040, kButton, 1);
    m.add(420, 1000, 460, 1040, kButton, 1, -1);
    m.add(860, 1000, 900, 1040, kButton, 1, 1);
    h = m.at(200, 1020);
    CHECK("a button", h.part == kButton && h.index == 0 && h.side == 0);
    h = m.at(600, 1020);
    CHECK("the other button, between its arrows", h.part == kButton && h.index == 1 && h.side == 0);
    h = m.at(430, 1020);
    CHECK("its left arrow", h.part == kButton && h.index == 1 && h.side == -1);
    h = m.at(899, 1039);
    CHECK("its right arrow, to its last pixel", h.part == kButton && h.index == 1 && h.side == 1);
    h = m.at(900, 1020);
    CHECK("past it: the menu, no control", h.part == kNone && h.index == -1 && h.side == 0);
    h = m.at(410, 1020);
    CHECK("between the buttons", h.part == kNone);

    // ---- the restart question: the menu is the dialog; two buttons ----
    m.clear(680, 424, 1240, 656);
    m.add(706, 584, 916, 630, kButton, 0);
    m.add(940, 584, 1150, 630, kButton, 1);
    h = m.at(800, 600);
    CHECK("Later", h.part == kButton && h.index == 0);
    h = m.at(1000, 600);
    CHECK("Restart now", h.part == kButton && h.index == 1);
    h = m.at(900, 450);
    CHECK("the dialog, off its buttons", h.part == kNone);
    h = m.at(100, 100);
    CHECK("off the dialog", h.part == kOutside);

    // ---- what was drawn last is on top; the map holds kMax boxes and drops the rest ----
    m.clear(0, 0, 100, 100);
    m.add(0, 0, 100, 100, kNone, -1);
    m.add(10, 10, 20, 20, kButton, 1);
    h = m.at(15, 15);
    CHECK("the last drawn, on top", h.part == kButton);
    for (int i = 0; i < Map::kMax + 10; i++) m.add(0, 0, 1, 1, kButton, i);
    CHECK("no more than kMax", m.n == Map::kMax);

    // ---- a window of 1280 x 720 pixels over a 2560 x 1440 image (the swapchain not yet resized, or a scaled window) ----
    int ix = 0, iy = 0;
    to_image(640, 360, 1280, 720, 2560, 1440, &ix, &iy);
    CHECK("to the image's pixels", ix == 1280 && iy == 720);
    to_image(5, 7, 0, 0, 2560, 1440, &ix, &iy);
    CHECK("no window size: as it is", ix == 5 && iy == 7);

    // ---- a click lands where it is drawn, at any aspect: the menu's column (and the hosted page in it, UI's controls) is laid
    // out from x 0 and drawn moved over by column_of's ox; the cursor goes back by the same ox (to_column). Before, the hosted
    // page's pointer went through to_image alone, so on a window wider than 16:9 a click landed ox pixels right of the cursor.
    // Each window: its image's pixels and the desktop's scale (SDL reports the cursor in the window's points) ----
    struct Win { const char* name; int w, h; float scale; };
    const Win wins[] = {
        {"16:9", 1920, 1080, 1}, {"21:9", 2560, 1080, 1}, {"21:9 3440", 3440, 1440, 1}, {"32:9", 5120, 1440, 1},
        {"16:10", 1920, 1200, 1}, {"4:3", 1600, 1200, 1}, {"16:9 at 125 %", 1920, 1080, 1.25f},
        {"21:9 at 150 %", 3440, 1440, 1.5f}, {"16:10 at 125 %", 2560, 1600, 1.25f}, {"odd 1366 x 767", 1366, 767, 1},
        {"odd 1366 x 767 at 150 %", 1366, 767, 1.5f},
    };
    for (const Win& win : wins) {
        const Column col = column_of((float)win.w, (float)win.h);
        CHECK(win.name, col.w > 0 && col.w <= (float)win.w && col.ox >= 0 && col.ox + col.w <= (float)win.w);
        CHECK(win.name, col.ox == 0 && col.w == (float)win.w);   // (the whole window: the settings column its left third)
        // (controls in the column's pixels, as laid out: a grid of small ones over the whole column, as the hosted page's
        // tabs, rows and value halves cover it)
        Map page;
        page.clear(0, 0, col.w, (float)win.h);
        const int cols = 6, rows = 12;
        for (int r = 0; r < rows; r++)
            for (int k = 0; k < cols; k++) {
                const float x0 = col.w * (float)k / cols, y0 = (float)win.h * (float)r / rows;
                page.add(x0 + 2, y0 + 2, col.w * (float)(k + 1) / cols - 2, (float)win.h * (float)(r + 1) / rows - 2, kButton,
                         r * cols + k);
            }
        // (the window in points at that scale; the cursor in points made pixels as host/posix/display_sdl.c
        // pointer_publish_at does)
        const int ww = (int)((float)win.w / win.scale), wh = (int)((float)win.h / win.scale);
        for (int i = 0; i < page.n; i++) {
            const Map::Box& b = page.box[i];
            const double cx = (b.x0 + b.x1) * 0.5 + col.ox, cy = (b.y0 + b.y1) * 0.5;   // (its centre as drawn)
            const double pt_x = cx * ww / win.w, pt_y = cy * wh / win.h;
            const int px = (int)std::floor(pt_x * win.w / ww), py = (int)std::floor(pt_y * win.h / wh);
            int ux = 0, uy = 0;
            to_column(px, py, win.w, win.h, win.w, win.h, &ux, &uy);
            h = page.at((float)ux, (float)uy);
            if (h.part != kButton || h.index != b.index) {
                std::fprintf(stderr, "FAIL %s: control %d drawn at %.1f,%.1f, the cursor there hit %d\n", win.name, b.index, cx,
                             cy, h.index);
                return 1;
            }
        }
        // (a window resized and its image not yet: the image's column, not the window's)
        int ux = 0, uy = 0;
        to_column((int)((col.ox + col.w * 0.5f) / 2), win.h / 4, win.w / 2, win.h / 2, win.w, win.h, &ux, &uy);
        CHECK(win.name, ux >= (int)(col.w * 0.5f) - 2 && ux <= (int)(col.w * 0.5f) + 2);
    }

    std::printf("PASS: the hit-test over the controls as drawn\n");
    return 0;
}
