// (claysong) How the renderer's own overlays look (vk_menu.cpp's FPS counter, menu/reshade.cpp's comparison bar; the menu's
// frame and pages are the game side's, game-ui): in the style of the game's own pause and options screens, drawn on the
// painter's lists (vk_paint.h; no texture, icon or ornament of the game's). The font is the game's own menu font from the
// player's files, else Libertinus (vk_paint.cpp). Sizes are points of a 720-line window times the unit (unit()). Every text
// sits on its own background at a contrast of 4.5:1 or more (WCAG), a white game pixel behind at worst: gold only for the
// selected value, with dark text on it.
#pragma once

#include <algorithm>
#include <cfloat>
#include <cmath>
#include <cstring>

#include "vk_paint.h"
#include "vk_ui_fonts.h"

namespace mkwvk::ui {

using paint::Col;
using paint::Font;
using paint::Vec2;
using paint::rgba;

// ---- the palette: the Menu theme's (set_theme), Classic until the menu first draws ----
// (kGold, kGoldHi and kGoldInk: the selected value's fill and its ink, gold in Classic and blue in Modern dark)
inline Col kInk = rgba(240, 232, 214), kSoft = rgba(214, 204, 184), kGold = rgba(222, 152, 40), kGoldHi = rgba(238, 168, 52),
           kGoldInk = rgba(36, 24, 8), kEdge = rgba(122, 98, 64, 150), kCellName = rgba(60, 47, 32, 240),
           kBox = rgba(36, 28, 19, 248);
inline float kRound = 0;   // (cells' and boxes' corners, points: square in Classic)
enum Theme { kModernDark = 0, kClassic = 1, kModernBlue = 2 };   // (Modern dark and Modern blue: the slate palette here)
/// The Menu theme's palette (the settings' menu_theme): Modern dark, slate greys with a soft blue for the selection; Classic, the game's
/// own pause menu's tan and gold. Each text keeps its 4.5:1 on its background in both
inline void set_theme(int theme) {
    if (theme == kClassic) {
        kInk = rgba(240, 232, 214), kSoft = rgba(214, 204, 184), kGold = rgba(222, 152, 40), kGoldHi = rgba(238, 168, 52);
        kGoldInk = rgba(36, 24, 8), kEdge = rgba(122, 98, 64, 150), kCellName = rgba(60, 47, 32, 240);
        kBox = rgba(36, 28, 19, 248), kRound = 0;
        return;
    }
    kInk = rgba(226, 230, 238), kSoft = rgba(190, 197, 210), kGold = rgba(110, 148, 250), kGoldHi = rgba(138, 172, 255);
    kGoldInk = rgba(8, 14, 32), kEdge = rgba(255, 255, 255, 24), kCellName = rgba(29, 32, 41, 238);
    kBox = rgba(21, 23, 30, 250), kRound = 4;
}

/// The unit: pixels per point. By the window's height and the Menu size (1 Small, 2 Medium, 3 Large; anything else, as the
/// 0 Auto of older options files: Medium, whatever the input); *margin: the edge kept clear (5% at Large, the TV size)
inline float unit(float h, int size, float* margin) {
    if (size < 1 || size > 3) size = 2;
    const float k = size == 1 ? 0.78f : size == 3 ? 1.2f : 0.9f;
    *margin = h * (size == 3 ? 0.05f : 0.025f);
    return h / 720.0f * k;
}

struct Ctx {
    paint::List* d;
    Fonts f;
    float s;      // (pixels per point)
    float w, h;   // (the window)
    float safe;   // (the margin kept clear at each edge, pixels)
    bool pad;     // (a controller was the last input: its buttons in the prompts)
    int confirm_dot = 3, back_dot = 1;   // (the face buttons that confirm and go back: vk_menu_keys.h dot, 3 the bottom, 1 the right)
    int paste_dot = 0;   // (the spare face button for Paste in text fields or Clear in the binding grid)
};

inline Vec2 size_of(Font* font, float px, const char* t, float wrap = 0) {
    return font->CalcTextSizeA(px, FLT_MAX, wrap, t);
}
inline float text(Ctx& c, Font* font, float px, Vec2 p, Col col, const char* t, float wrap = 0) {
    c.d->AddText(font, px, p, col, t, nullptr, wrap);
    return font->CalcTextSizeA(px, FLT_MAX, wrap, t).x;
}
/// The top to draw at for capitals centred on y: from the font's own ascent (fonts differ), a cap height of 0.7 em
inline float mid_top(Font* font, float px, float y) { return y - font->ascent(px) + 0.35f * px; }
inline float text_mid(Ctx& c, Font* font, float px, float x, float y, Col col, const char* t) {
    return text(c, font, px, Vec2(x, mid_top(font, px, y)), col, t);
}
inline void text_mid_centre(Ctx& c, Font* font, float px, float cx, float y, Col col, const char* t) {
    text_mid(c, font, px, cx - size_of(font, px, t).x * 0.5f, y, col, t);
}
/// The selected value's fill: lighter at its top in Classic; one colour, its corners rounded, in Modern dark
inline void gold(Ctx& c, Vec2 a0, Vec2 b0) {
    if (kRound > 0) c.d->AddRectFilled(a0, b0, kGold, kRound * c.s);
    else c.d->AddRectFilledMultiColor(a0, b0, kGoldHi, kGoldHi, kGold, kGold);
}

/// The controller bar's top while it shows (pad mode; the game side's menu frame draws it, 48 design px: menu_frame.rs bar_h;
/// what the renderer draws above it stays clear)
inline float prompt_bar_top(const Ctx& c) { return c.h - std::round(48 * c.s / 1.35f); }

} // namespace mkwvk::ui
