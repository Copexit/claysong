// The Insert menu's mouse: what a point over it is on. The menu records each control's rectangle as it draws it (Map::add, in
// the window image's pixels), and the next frame's mouse is tested against them (Map::at): the picture and the hit-test cannot
// drift apart, at any size. Plain arithmetic, no Vulkan or drawing: tests/test_menu_hit.cpp checks it.
#pragma once

#include <algorithm>
#include <cmath>

namespace mkwvk::menu_hit {

enum Part {
    kNone,      // off the menu's controls (still over the menu: a click does nothing)
    kOutside,   // off the menu
    kButton,    // a button: index, side -1 its left arrow, 1 its right one, 0 the button (the ReShade comparison's bar)
};
struct Hit {
    Part part = kNone;
    int index = -1;
    int side = 0;
};

/// A point in the window's pixels (the cursor's, in a window win_w x win_h pixels) in the window's image (img_w x img_h:
/// the swapchain's; the same size as a rule, but not while a resize is on its way)
inline void to_image(int x, int y, int win_w, int win_h, int img_w, int img_h, int* ix, int* iy) {
    *ix = win_w > 0 ? (int)((long long)x * img_w / win_w) : x;
    *iy = win_h > 0 ? (int)((long long)y * img_h / win_h) : y;
}
/// The menu's column in a window image w x h pixels: the whole window (its card is in it, game/crates/ui
/// menu_layout.rs, on every shape, 21:9 too), so ox is 0. draw_menu lays its pages out from x 0 in a column w wide and
/// moves what it drew over by ox, the hosted page's controls (UI, vk_ui.cpp) with them. The one transform of the menu's
/// picture, for drawing and for the mouse alike: a cursor tested against what the menu drew goes through to_column
struct Column {
    float ox = 0, w = 0;
};
inline Column column_of(float w, float h) {
    Column c;
    (void)h;
    c.w = w, c.ox = 0;
    return c;
}
/// The cursor (x, y in a window win_w x win_h pixels) in the menu column's pixels of an image img_w x img_h: to_image, then
/// back by the column's offset
inline void to_column(int x, int y, int win_w, int win_h, int img_w, int img_h, int* cx, int* cy) {
    to_image(x, y, win_w, win_h, img_w, img_h, cx, cy);
    *cx -= (int)column_of((float)img_w, (float)img_h).ox;
}
/// The controls as last drawn
struct Map {
    struct Box {
        float x0, y0, x1, y1;
        Part part;
        int index;
        int side;
    };
    static constexpr int kMax = 128;
    Box box[kMax];
    int n = 0;
    float ax0 = 0, ay0 = 0, ax1 = 0, ay1 = 0;   // (the menu's area: off it, kOutside)

    void clear(float x0, float y0, float x1, float y1) { n = 0, ax0 = x0, ay0 = y0, ax1 = x1, ay1 = y1; }
    void add(float x0, float y0, float x1, float y1, Part part, int index, int side = 0) {
        if (n < kMax) box[n++] = {x0, y0, x1, y1, part, index, side};
    }
    Hit at(float x, float y) const {
        Hit hit;
        if (x < ax0 || y < ay0 || x >= ax1 || y >= ay1) return hit.part = kOutside, hit;
        for (int i = n - 1; i >= 0; i--) {   // (the last drawn on top)
            const Box& b = box[i];
            if (x < b.x0 || y < b.y0 || x >= b.x1 || y >= b.y1) continue;
            hit.part = b.part, hit.index = b.index, hit.side = b.side;
            return hit;
        }
        return hit;
    }
};

} // namespace mkwvk::menu_hit
