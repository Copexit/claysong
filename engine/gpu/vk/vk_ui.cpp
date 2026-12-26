// (claysong) UI's drawer (vk_ui.h; the contract docs/dev/reference/ui-draw-list.md, the frame's layout gpu/vk/ui_draw.h).
// The mods' UI: the game side's UI thread (game/crates/ui) lays out and paints the mods' claysong/ui trees
// into a draw list each present; the renderer only uploads what changed and draws it.
//
// Each present, ui_tick (menu_tick, first) gathers the input (the mouse through MkwVkHost.pointer, read once a present
// here; the controller's D-pad, confirm and back as the menu answers them, with its repeat; the keys from the window's
// queue, and typed text while a field is typed into, both only while the last frame said a UI window has the focus),
// hands it over (MkwVkHost.ui_present) and keeps the frame it gets back, the host's until the next call. ui_draw
// (menu_record, into the painter's frame list, over the game and under the Insert menu) then draws it on the painter
// (vk_paint.h: pipelines of the renderer's own, shaders/paint.vert, paint.frag and paint_gradient.frag):
//   1. the pages the frame drops, and its images, are given back (ui::user_texture_release: destroyed once no present in
//      flight samples them); a fresh page gets a kept texture (Alpha8 for coverage, RGBA32 for colour glyphs), its dirty rect
//      copied in and uploaded as only that rect; a fresh image a texture of its own. An idle frame uploads nothing;
//   2. each batch in order, as convex polygons with a pixel's anti-aliased fringe: a shape as its rounded rect (each corner its
//      own radius) filled inside its border's inner edge, the border a band between the two edges (each side its own width),
//      a shadow per pixel (a Gaussian in closed form) and dithered, a radial gradient per pixel and dithered, a glyph
//      as its page's part, an image (rounded), a
//      mesh's triangles with their own colours. Each is cut to its clip's scissor, and to the clip's rounded rect by
//      tessellation when it reaches one of its corners (the polygon cut by Sutherland-Hodgman, its uv and colours carried
//      along). Colours are made the painter's (sRGB, straight alpha), so the HDR and sRGB paths are the painter's own.
// While a field is typed into, the input method's composition comes from the host (MkwVkHost.text_compose, version 66) and its
// windows are placed by the field's caret (text_area); a field's selection copied or cut goes on the clipboard (clipboard_put).
// Headless (no window), the UI is ticked with no input at the shots' size and drawn into each shot by menu_record_image, as
// the overlays are. Not done: the Colour vision mod's correction (it applies, as to the painter's other vertex colours).
#include "vk_ui.h"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

#include "ui_draw.h"
#include "vk_game_font.h"   // (the game's own menu font, for the UI's fallbacks)
#include "vk_paint.h"       // (the lists; user_texture, user_texture_kept: the pages' and images' textures)
#include "vk_menu.h"        // (settings_now: the Menu theme; menu_is_open)
#include "vk_menu_hit.h"    // (to_image, to_column: the pointer in the window image's pixels, the menu column's)
#include "vk_menu_keys.h"   // (the buttons that confirm and go back)
#include "vk_world_depth.h"  // (World roots tested against the scene's depth)
#include "vk_world_layer.h"  // (World roots drawn in the scene: occlude "depth")
#include "world_depth.h"

namespace mkwvk {
namespace {

using paint::Col;
using paint::Vec2;
using paint::Vec4;

bool usable() { return host && host->ui_present; }
/// The host's input method and clipboard (version 66): the composition, the caret's place, a copy
bool ime_usable() { return host && host->text_compose && host->text_area && host->clipboard_put; }

// ---- the frame of this present, and what the UI asked ----

const MkwUiFrame* frame = nullptr;   // (the host's until the next ui_present: never kept past it)
std::atomic<uint32_t> asked{0};        // (MKW_UI_OUT_* of the last frame taken)

// ---- the input's state across presents ----

uint32_t held_buttons = 0, pad_held = 0;
int64_t last_tick = 0;
bool pad_last = false;   // (the last input was the controller's: its glyphs)
bool text_on = false;    // (take_text is given HOS_TEXT_ON: the window's text input is on)
int theme_told = -1;
bool fonts_told = false;
int64_t rep_since[4], rep_next[4];   // (the D-pad held: repeated after 0.35 s, 12 a second, as the menu's)
bool told_version = false, told_room = false;
uint32_t shot_size[2] = {1280, 720};   // (headless: the size the shots are drawn at: the replay's RX_VK_SHOT_W/H, told once they are read)
float ime_told[4] = {-1, -1, -1, -1};   // (the caret's box last given to the host: text_area once it moves)
uint32_t cursor_told = MKW_UI_CURSOR_DEFAULT;   // (the cursor's shape last given to the host: cursor once it changes)
// (the page the Insert menu hosts, as its last draw asked: ui_host; and what the page asked back since the menu read it)
struct HostAsk {
    float rect[4] = {0, 0, 0, 0};
    float bar[4] = {0, 0, 0, 0};   // (its banner: the page's top Tabs' titles drawn there; all 0 none)
    std::string mod;
    uint32_t surface = 0;
} host_ask;
std::atomic<uint32_t> host_asks{0};
std::string help_label, help_text;
std::atomic<uint32_t> host_nav{0};   // (actions handed over for the hosted page: ui_host_nav, the menu's script)
// (the debug page open in play, the menu closed: its mod's id, "" none; ui_debug_toggle, its key or the Mods tab's line)
std::mutex debug_mu;
/// (the control bridge's status: what is up, as of the last tick; read on its thread, ui_control_state)
std::mutex state_mu;
std::string state_hosted, state_focus;
bool state_window = false;
std::string debug_mod;
/// The debug page is hosted in play this tick (ui_tick: the menu closed, a mod's debug page asked for): the one case a
/// hosted root is drawn with the menu closed (ui_draw)
std::atomic<bool> debug_hosted{false};
/// Presents in a row whose frame had a hosted root while the menu was closed and no debug page asked (dropped,
/// ui_draw), and whether that was logged this run
uint32_t stray_hosted = 0;
bool stray_logged = false;

// ---- the textures: a page's or an image's, by its id ----

std::unordered_map<uint32_t, paint::Texture*> pages, images;
uint64_t serial_taken = 0;   // (the last frame whose textures were taken: a `same` frame changes none)
bool took_any = false;       // (serial_taken is one: told to the host as MkwUiInput.taken, MKW_UI_IN_TAKEN)

void let_go(std::unordered_map<uint32_t, paint::Texture*>& in, uint32_t id) {
    const auto it = in.find(id);
    if (it == in.end()) return;
    ui::user_texture_release(it->second);
    in.erase(it);
}

/// What the frame changed of the textures taken: drops, fresh pages and images, each page's dirty rect. Inside the painter's
/// frame (the textures are the painter's, uploaded by vk_paint.cpp's record)
void take_textures(const MkwUiFrame& f) {
    for (uint32_t i = 0; i < f.ndropped_pages; i++) let_go(pages, f.dropped_pages[i]);
    for (uint32_t i = 0; i < f.ndropped_images; i++) let_go(images, f.dropped_images[i]);
    for (uint32_t i = 0; i < f.npages; i++) {
        const MkwUiPage& p = f.pages[i];
        if (p.fresh) {
            let_go(pages, p.id);
            paint::Texture* t = ui::user_texture_kept((int)p.width, (int)p.height,
                                                     p.format == MKW_UI_FORMAT_RGBA8 ? paint::Format::kRgba8 : paint::Format::kAlpha8);
            if (!t) {
                if (!told_room) told_room = true, logf("vk: UI: no room for another texture (%d at most): some glyphs not drawn", ui::kUserTextures);
                continue;
            }
            pages[p.id] = t;
        }
        const auto it = pages.find(p.id);
        if (it == pages.end() || !p.dirty[2] || !p.dirty[3] || !p.pixels) continue;
        ui::user_texture_update(it->second, (int)p.dirty[0], (int)p.dirty[1], (int)p.dirty[2], (int)p.dirty[3], p.pixels);
    }
    for (uint32_t i = 0; i < f.nimages; i++) {
        const MkwUiImage& im = f.images[i];
        if (!im.fresh || !im.rgba) continue;
        let_go(images, im.id);
        if (paint::Texture* t = ui::user_texture((int)im.width, (int)im.height, im.rgba)) images[im.id] = t;
    }
}

paint::Texture* texture_of(uint32_t code) {
    if (!code) return nullptr;
    auto& in = code & MKW_UI_PAGE_BIT ? pages : images;
    const auto it = in.find(code & ~MKW_UI_PAGE_BIT);
    return it == in.end() ? nullptr : it->second;
}

// ---- drawing on the painter ----

/// A linear premultiplied colour as the painter's (sRGB-encoded, straight alpha), times k
Col col_of(const float c[4], float k = 1.0f) {
    const float a = std::clamp(c[3] * k, 0.0f, 1.0f);
    if (a <= 0.0f) return 0;
    auto enc = [&](float v) {
        const float s = std::clamp(v / c[3], 0.0f, 1.0f);
        const float e = s <= 0.0031308f ? s * 12.92f : 1.055f * std::pow(s, 1.0f / 2.4f) - 0.055f;
        return (int)(e * 255.0f + 0.5f);
    };
    return paint::rgba(enc(c[0]), enc(c[1]), enc(c[2]), (int)(a * 255.0f + 0.5f));
}

/// A linear premultiplied colour sRGB-encoded with straight alpha, in full precision (a gradient's ends)
void encoded(const float c[4], float out[4]) {
    const float a = std::clamp(c[3], 0.0f, 1.0f);
    for (int k = 0; k < 3; k++) {
        const float s = a > 0.0f ? std::clamp(c[k] / c[3], 0.0f, 1.0f) : 0.0f;
        out[k] = s <= 0.0031308f ? s * 12.92f : 1.055f * std::pow(s, 1.0f / 2.4f) - 0.055f;
    }
    out[3] = a;
}

/// The clip `i` of the frame pushed as a scissor (0: the whole window), over what the caller had
void push_clip(paint::List* dl, const MkwUiFrame& f, uint32_t i) {
    if (i == 0 || i >= f.nclips) {
        dl->PushClipRectFullScreen();
        return;
    }
    const MkwUiClip& c = f.clips[i];
    dl->PushClipRect(Vec2(c.rect[0], c.rect[1]), Vec2(c.rect[2], c.rect[3]), false);
}

// ---- the geometry: rounded rects as convex polygons, cut to a clip's rounded rect by Sutherland-Hodgman ----

/// A point of a polygon, with what is interpolated along it: its texture's place and its colour (linear, premultiplied)
struct Pt {
    float x, y, u, v;
    float c[4];
};
using Poly = std::vector<Pt>;

Pt lerp(const Pt& a, const Pt& b, float t) {
    Pt p{a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t, a.u + (b.u - a.u) * t, a.v + (b.v - a.v) * t, {}};
    for (int k = 0; k < 4; k++) p.c[k] = a.c[k] + (b.c[k] - a.c[k]) * t;
    return p;
}

/// Segments a quarter circle of radius r takes for an error under a third of a pixel
int arc_segments(float r) {
    if (r <= 0.5f) return r > 0 ? 1 : 0;
    const float step = 2.0f * std::acos(std::max(1.0f - 0.33f / r, -1.0f));
    return std::clamp((int)std::ceil(1.5707964f / std::max(step, 1e-3f)), 2, 32);
}

/// The rounded rect r (left, top, right, bottom) with radii (top-left, top-right, bottom-right, bottom-left), each held
/// to half the shorter side, as a convex polygon clockwise from its top-left corner's top; `segments` a corner (0: each
/// its own), so two rects of the same segments have points that pair up (a border's outer and inner edges)
void round_rect(const float r[4], const float radii[4], int segments, Poly& out) {
    out.clear();
    const float half = std::max(std::min(r[2] - r[0], r[3] - r[1]) * 0.5f, 0.0f);
    const float cx[4] = {r[0], r[2], r[2], r[0]}, cy[4] = {r[1], r[1], r[3], r[3]};
    const float sx[4] = {1, -1, -1, 1}, sy[4] = {1, 1, -1, -1};   // (towards the inside, from each corner)
    const float start[4] = {3.1415927f, 4.712389f, 0.0f, 1.5707964f};
    for (int k = 0; k < 4; k++) {
        const float rad = std::clamp(radii[k], 0.0f, half);
        const int n = segments > 0 ? segments : arc_segments(rad);
        const float ox = cx[k] + sx[k] * rad, oy = cy[k] + sy[k] * rad;
        for (int i = 0; i <= n; i++) {
            const float a = start[k] + 1.5707964f * (n ? (float)i / (float)n : 0.0f);
            out.push_back(Pt{ox + std::cos(a) * rad, oy + std::sin(a) * rad, 0, 0, {}});
            if (!n) break;
        }
    }
}

/// poly cut to the convex polygon `by` (clockwise, y down): Sutherland-Hodgman, an edge of `by` at a time
void clip_poly(Poly& poly, const Poly& by) {
    Poly in;
    for (size_t e = 0; e < by.size() && poly.size() >= 3; e++) {
        const Pt& a = by[e];
        const Pt& b = by[(e + 1) % by.size()];
        const float ex = b.x - a.x, ey = b.y - a.y;
        if (ex * ex + ey * ey < 1e-8f) continue;
        auto side = [&](const Pt& p) { return ex * (p.y - a.y) - ey * (p.x - a.x); };   // (>= 0: inside, clockwise)
        in.swap(poly);
        poly.clear();
        for (size_t i = 0; i < in.size(); i++) {
            const Pt& p = in[i];
            const Pt& q = in[(i + 1) % in.size()];
            const float dp = side(p), dq = side(q);
            if (dp >= 0) poly.push_back(p);
            if ((dp >= 0) != (dq >= 0)) poly.push_back(lerp(p, q, dp / (dp - dq)));
        }
    }
    if (poly.size() < 3) poly.clear();
}

/// What a quad or a mesh is cut to beyond its scissor: the clip's rounded rect, when it has radii and `box` reaches one
/// of its corners (else null: the scissor alone is exact)
const Poly* rounded_clip(const MkwUiFrame& f, uint32_t i, const float box[4]) {
    static Poly shape;
    static uint32_t made_for = UINT32_MAX;
    static uint64_t made_serial = 0;
    if (i == 0 || i >= f.nclips) return nullptr;
    const MkwUiClip& c = f.clips[i];
    if (!(c.radii[0] > 0 || c.radii[1] > 0 || c.radii[2] > 0 || c.radii[3] > 0)) return nullptr;
    const float* r = c.round;
    const bool in_tl = box[0] >= r[0] + c.radii[0] || box[1] >= r[1] + c.radii[0];
    const bool in_tr = box[2] <= r[2] - c.radii[1] || box[1] >= r[1] + c.radii[1];
    const bool in_br = box[2] <= r[2] - c.radii[2] || box[3] <= r[3] - c.radii[2];
    const bool in_bl = box[0] >= r[0] + c.radii[3] || box[3] <= r[3] - c.radii[3];
    if (in_tl && in_tr && in_br && in_bl) return nullptr;
    if (made_for != i || made_serial != f.serial) round_rect(r, c.radii, 0, shape), made_for = i, made_serial = f.serial;
    return &shape;
}

Vec2 iv(const Pt& p) { return Vec2(p.x, p.y); }

/// A convex polygon in one colour, its edges anti-aliased by the painter's fringe
void fill_poly(paint::List* dl, const Poly& poly, Col col) {
    if (poly.size() < 3 || !col) return;
    static std::vector<Vec2> pts;
    pts.clear();
    for (const Pt& p : poly) pts.push_back(iv(p));
    dl->AddConvexPolyFilled(pts.data(), (int)pts.size(), col);
}

/// A convex polygon of the texture over `box` (its uv), in col, its edges anti-aliased (AddImageRounded's way)
void image_poly(paint::List* dl, const Poly& poly, paint::Texture* tex, const float box[4], const float uv[4], Col col) {
    if (poly.size() < 3 || !col) return;
    dl->PushTexture(tex);
    const int first = dl->VtxBuffer.Size;
    fill_poly(dl, poly, col);
    paint::shade_linear_uv(*dl, first, Vec2(box[0], box[1]), Vec2(box[2], box[3]), Vec2(uv[0], uv[1]), Vec2(uv[2], uv[3]));
    dl->PopTexture();
}

/// Triangles as they are, each vertex its own colour, on the white texel (no fringe: a mesh brings its own)
void fan(paint::List* dl, const Poly& poly) {
    if (poly.size() < 3) return;
    const Vec2 white = paint::white_uv();
    const int n = (int)poly.size();
    dl->PrimReserve((n - 2) * 3, n);
    const uint32_t base = (uint32_t)dl->_VtxCurrentIdx;
    for (const Pt& p : poly) dl->PrimWriteVtx(iv(p), white, col_of(p.c));
    for (int i = 1; i + 1 < n; i++) dl->PrimWriteIdx(base), dl->PrimWriteIdx((uint32_t)(base + i)), dl->PrimWriteIdx((uint32_t)(base + i + 1));
}

/// A border's band between two rounded rects whose points pair up (outer clockwise, inner inside it): with no rounded
/// clip, a strip with a pixel's fringe each side; cut to one, each piece of it cut alone, unfringed
void ring(paint::List* dl, const Poly& outer, const Poly& inner, const float c[4], const Poly* cut) {
    const size_t n = outer.size();
    if (n < 3 || inner.size() != n) return;
    if (cut) {
        Poly piece;
        for (size_t i = 0; i < n; i++) {
            const size_t j = (i + 1) % n;
            piece = {outer[i], outer[j], inner[j], inner[i]};
            for (Pt& p : piece) std::copy(c, c + 4, p.c);
            clip_poly(piece, *cut);
            fan(dl, piece);
        }
        return;
    }
    // (each point's outward normal, its two edges' averaged: the painter's own fringe's way)
    auto normals = [](const Poly& p, std::vector<Vec2>& out) {
        const size_t m = p.size();
        out.assign(m, Vec2(0, 0));
        auto apart = [](const Pt& u, const Pt& w) { return std::fabs(u.x - w.x) + std::fabs(u.y - w.y) > 1e-4f; };
        for (size_t i = 0; i < m; i++) {
            const Pt& b = p[i];
            size_t ia = (i + m - 1) % m, id = (i + 1) % m;   // (the nearest points apart from it: a square corner's repeats)
            for (size_t k = 0; k < m && !apart(p[ia], b); k++) ia = (ia + m - 1) % m;
            for (size_t k = 0; k < m && !apart(p[id], b); k++) id = (id + 1) % m;
            const Pt& a = p[ia];
            const Pt& d = p[id];
            auto edge = [](const Pt& from, const Pt& to) {
                const float x = to.y - from.y, y = from.x - to.x;   // (outward, for a clockwise polygon, y down)
                const float l = std::sqrt(x * x + y * y);
                return l > 1e-6f ? Vec2(x / l, y / l) : Vec2(0, 0);
            };
            const Vec2 e0 = edge(a, b), e1 = edge(b, d);
            Vec2 m2((e0.x + e1.x) * 0.5f, (e0.y + e1.y) * 0.5f);
            const float l2 = m2.x * m2.x + m2.y * m2.y;
            if (l2 > 1e-6f) m2.x /= std::max(l2, 0.25f), m2.y /= std::max(l2, 0.25f);   // (held at sharp corners)
            out[i] = m2;
        }
    };
    static std::vector<Vec2> no, ni;
    normals(outer, no);
    normals(inner, ni);
    const Col col = col_of(c), clear = col & ~paint::kAlphaMask;
    const Vec2 white = paint::white_uv();
    dl->PrimReserve((int)n * 18, (int)n * 4);
    const uint32_t base = (uint32_t)dl->_VtxCurrentIdx;
    for (size_t i = 0; i < n; i++) {   // (four a point: outer's fringe, outer's solid, inner's solid, inner's fringe)
        const Pt& o = outer[i];
        const Pt& in = inner[i];
        dl->PrimWriteVtx(Vec2(o.x + no[i].x * 0.5f, o.y + no[i].y * 0.5f), white, clear);
        dl->PrimWriteVtx(Vec2(o.x - no[i].x * 0.5f, o.y - no[i].y * 0.5f), white, col);
        dl->PrimWriteVtx(Vec2(in.x + ni[i].x * 0.5f, in.y + ni[i].y * 0.5f), white, col);
        dl->PrimWriteVtx(Vec2(in.x - ni[i].x * 0.5f, in.y - ni[i].y * 0.5f), white, clear);
    }
    for (size_t i = 0; i < n; i++) {
        const uint32_t a = (uint32_t)(base + i * 4), b = (uint32_t)(base + ((i + 1) % n) * 4);
        for (int k = 0; k < 3; k++) {   // (the three strips between this point's four and the next's)
            dl->PrimWriteIdx((uint32_t)(a + k)), dl->PrimWriteIdx((uint32_t)(b + k)), dl->PrimWriteIdx((uint32_t)(b + k + 1));
            dl->PrimWriteIdx((uint32_t)(a + k)), dl->PrimWriteIdx((uint32_t)(b + k + 1)), dl->PrimWriteIdx((uint32_t)(a + k + 1));
        }
    }
}

/// A rect as a polygon (a glyph's, an image's box), its corners' radii or none
void box_poly(const float r[4], const float radii[4], Poly& out) {
    static const float none[4] = {0, 0, 0, 0};
    round_rect(r, radii ? radii : none, 0, out);
}

void draw_quad(paint::List* dl, const MkwUiFrame& f, const MkwUiQuad& q, paint::Texture* tex) {
    static Poly poly, inner;
    const Poly* cut = rounded_clip(f, q.clip, q.rect);
    switch (q.kind) {
    case MKW_UI_QUAD_SHADOW: {   // (the shape's fill blurred by a Gaussian, per pixel in closed form and dithered: the
        // painter's AddShadow, drawn over the shape grown by 3 sigma, where it fades to nothing)
        const float sigma = std::max(q.blur, 0.0f), g = 3.0f * sigma + 1.0f;
        if (sigma < 0.25f) {   // (no blur to speak of: the shape itself, as the contract says)
            round_rect(q.rect, q.radii, 0, poly);
            if (cut) clip_poly(poly, *cut);
            fill_poly(dl, poly, col_of(q.color));
            break;
        }
        const float r[4] = {q.rect[0] - g, q.rect[1] - g, q.rect[2] + g, q.rect[3] + g};
        float colour[4];
        encoded(q.color, colour);
        static std::vector<Vec2> pts;
        pts.clear();
        const Poly* rounded = rounded_clip(f, q.clip, r);
        // (its box cut out of it, a pixel in from its edge: a partly clear box shows the game through it, not its own
        //  shadow; not where a rounded clip cuts the shadow too)
        const float hole[4] = {q.uv[0] + 1, q.uv[1] + 1, q.uv[2] - 1, q.uv[3] - 1};
        if (!rounded && hole[2] > hole[0] && hole[3] > hole[1]) {
            // (the ring from the box to the whole of what the shadow covers: its corners' points all at that rect's corner)
            static std::vector<Vec2> ring_outer;
            const float none[4] = {0, 0, 0, 0};
            const float all[4] = {std::min(r[0], hole[0]), std::min(r[1], hole[1]), std::max(r[2], hole[2]), std::max(r[3], hole[3])};
            const int seg = std::max(arc_segments(std::max(std::max(q.radii[0], q.radii[1]), std::max(q.radii[2], q.radii[3]))), 1);
            round_rect(hole, q.radii, seg, poly);
            for (const Pt& p : poly) pts.push_back(iv(p));
            round_rect(all, none, seg, poly);
            ring_outer.clear();
            for (const Pt& p : poly) ring_outer.push_back(iv(p));
            dl->AddShadowAround(pts.data(), ring_outer.data(), (int)pts.size(), Vec2((q.rect[0] + q.rect[2]) * 0.5f, (q.rect[1] + q.rect[3]) * 0.5f),
                                Vec2(std::max(q.rect[2] - q.rect[0], 0.0f) * 0.5f, std::max(q.rect[3] - q.rect[1], 0.0f) * 0.5f),
                                q.radii, sigma, colour);
            break;
        }
        box_poly(r, nullptr, poly);
        if (rounded) clip_poly(poly, *rounded);
        if (poly.size() < 3) break;
        for (const Pt& p : poly) pts.push_back(iv(p));
        dl->AddShadow(pts.data(), (int)pts.size(), Vec2((q.rect[0] + q.rect[2]) * 0.5f, (q.rect[1] + q.rect[3]) * 0.5f),
                      Vec2(std::max(q.rect[2] - q.rect[0], 0.0f) * 0.5f, std::max(q.rect[3] - q.rect[1], 0.0f) * 0.5f),
                      q.radii, sigma, colour);
        break;
    }
    case MKW_UI_QUAD_MASK:
        if (!tex) break;
        if (!cut) {   // (the common case: a glyph's texels, whole pixels, no edge)
            dl->AddImage(tex, Vec2(q.rect[0], q.rect[1]), Vec2(q.rect[2], q.rect[3]), Vec2(q.uv[0], q.uv[1]),
                         Vec2(q.uv[2], q.uv[3]), col_of(q.color));
            break;
        }
        box_poly(q.rect, nullptr, poly);
        clip_poly(poly, *cut);
        image_poly(dl, poly, tex, q.rect, q.uv, col_of(q.color));
        break;
    case MKW_UI_QUAD_GRADIENT: {
        box_poly(q.rect, q.radii, poly);
        if (cut) clip_poly(poly, *cut);
        if (poly.size() < 3) break;
        static std::vector<Vec2> pts;
        pts.clear();
        for (const Pt& p : poly) pts.push_back(iv(p));
        paint::Gradient g;
        encoded(q.border_color, g.centre);
        encoded(q.color, g.outer);
        dl->AddGradient(pts.data(), (int)pts.size(), Vec2(q.uv[0], q.uv[1]), Vec2(q.uv[2], q.uv[3]), g);
        break;
    }
    case MKW_UI_QUAD_IMAGE:
        if (!tex) break;
        box_poly(q.rect, q.radii, poly);
        if (cut) clip_poly(poly, *cut);
        image_poly(dl, poly, tex, q.rect, q.uv, col_of(q.color));
        break;
    default: {   // (a shape: its fill inside its border's inner edge, then the border's band, each side its own width)
        const bool bordered = (q.border[0] > 0 || q.border[1] > 0 || q.border[2] > 0 || q.border[3] > 0) && q.border_color[3] > 0;
        if (!bordered) {
            round_rect(q.rect, q.radii, 0, poly);
            if (cut) clip_poly(poly, *cut);
            fill_poly(dl, poly, col_of(q.color));
            break;
        }
        const float in_r[4] = {q.rect[0] + q.border[0], q.rect[1] + q.border[1], q.rect[2] - q.border[2], q.rect[3] - q.border[3]};
        const float in_radii[4] = {std::max(q.radii[0] - std::max(q.border[0], q.border[1]), 0.0f),
                                   std::max(q.radii[1] - std::max(q.border[2], q.border[1]), 0.0f),
                                   std::max(q.radii[2] - std::max(q.border[2], q.border[3]), 0.0f),
                                   std::max(q.radii[3] - std::max(q.border[0], q.border[3]), 0.0f)};
        // (both edges with the same points a corner, so they pair up: the outer corner's count)
        const float most = std::max(std::max(q.radii[0], q.radii[1]), std::max(q.radii[2], q.radii[3]));
        const int seg = std::max(arc_segments(std::min(most, std::max(std::min(q.rect[2] - q.rect[0], q.rect[3] - q.rect[1]) * 0.5f, 0.0f))), 1);
        round_rect(in_r, in_radii, seg, inner);
        if (in_r[2] > in_r[0] && in_r[3] > in_r[1] && q.color[3] > 0) {
            poly = inner;
            if (cut) clip_poly(poly, *cut);
            fill_poly(dl, poly, col_of(q.color));
        }
        round_rect(q.rect, q.radii, seg, poly);
        if (in_r[2] <= in_r[0] || in_r[3] <= in_r[1]) {   // (all border: the box filled in its colour)
            if (cut) clip_poly(poly, *cut);
            fill_poly(dl, poly, col_of(q.border_color));
            break;
        }
        ring(dl, poly, inner, q.border_color, cut);
        break;
    }
    }
}

/// A mesh's triangles, each with its own colours, on the white texel; each cut to the clip's rounded rect when it
/// reaches a corner of it
void draw_mesh(paint::List* dl, const MkwUiFrame& f, const MkwUiBatch& b) {
    static Poly tri;
    for (uint32_t i = 0; i + 2 < b.count; i += 3) {
        const uint32_t at = b.first + i;
        if (at + 2 >= f.nindices) break;
        tri.clear();
        float box[4] = {1e30f, 1e30f, -1e30f, -1e30f};
        for (int k = 0; k < 3; k++) {
            const uint32_t vi = f.indices[at + k];
            const MkwUiVertex v = vi < f.nvertices ? f.vertices[vi] : MkwUiVertex{};
            Pt p{v.pos[0], v.pos[1], 0, 0, {v.color[0], v.color[1], v.color[2], v.color[3]}};
            tri.push_back(p);
            box[0] = std::min(box[0], p.x), box[1] = std::min(box[1], p.y), box[2] = std::max(box[2], p.x), box[3] = std::max(box[3], p.y);
        }
        if (const Poly* cut = rounded_clip(f, b.clip, box)) clip_poly(tri, *cut);
        fan(dl, tri);
    }
}

/// The game's own menu font from the player's files, handed to the UI's fallbacks once (Libertinus is the game side's own)
void tell_fonts() {
    if (fonts_told || !host->ui_font) return;
    fonts_told = true;
    const char* off = getenv("RX_VK_UI_GAME_FONT");   // (0: Libertinus whatever the game's files have, as the menu)
    if ((off && *off == '0') || !host->romfs_read) return;
    game_font::Reader reader;
    const bool open = reader.open([](const std::string& rel, std::vector<unsigned char>& out) {
        size_t n = 0;
        uint8_t* b = host->romfs_read(rel.c_str(), &n, 256u << 20);
        if (!b) return false;
        out.assign(b, b + n);
        host->romfs_free(b);
        return !out.empty();
    });
    int given = 0;
    for (const char* name : {"ClarimoUDPE-Regular", "ClarimoUDPE-DemiBold", "CetraDisplayPro-Medium"}) {
        const std::vector<unsigned char> bytes = open ? reader.read(name) : std::vector<unsigned char>{};
        if (!bytes.empty()) host->ui_font(bytes.data(), bytes.size()), given++;   // (copied: in memory only, never written)
    }
    logf("vk: UI: %d of the game's menu fonts given to the UI%s", given, given ? "" : " (its files have none: Libertinus alone)");
}

void utf8_put(std::string& out, uint32_t c) {
    if (c < 0x80) out += (char)c;
    else if (c < 0x800) out += (char)(0xC0 | c >> 6), out += (char)(0x80 | (c & 0x3F));
    else if (c < 0x10000) out += (char)(0xE0 | c >> 12), out += (char)(0x80 | (c >> 6 & 0x3F)), out += (char)(0x80 | (c & 0x3F));
    else out += (char)(0xF0 | c >> 18), out += (char)(0x80 | (c >> 12 & 0x3F)), out += (char)(0x80 | (c >> 6 & 0x3F)), out += (char)(0x80 | (c & 0x3F));
}

}  // namespace

bool ui_captures_input() {
    const uint32_t a = asked.load(std::memory_order_relaxed);
    return (a & MKW_UI_OUT_FOCUS) && !(a & MKW_UI_OUT_PASS_INPUT);
}
bool ui_window_focused() { return ui_captures_input(); }
bool ui_owns_text() { return (asked.load(std::memory_order_relaxed) & MKW_UI_OUT_TEXT) != 0; }

/// The keys pressed since the last present, taken from the window's queue (so neither the menu nor the game sees them;
/// but F1 and Insert, the menu's own, and the modifiers unless a Keybind listens: MKW_UI_OUT_LISTENS, which takes them
/// as its key), into keys and as in's moves. A headless run's too: the control bridge's menu_key presses come through the
/// same queue (l8: its headless walks never left their first tab)
static void take_keys(MkwUiInput& in, std::vector<uint16_t>& keys, bool hosting) {
    (void)hosting;   // (the menu's letters and Space are UI's own now: Core::wasd)
    const bool listens = (asked.load(std::memory_order_relaxed) & MKW_UI_OUT_LISTENS) != 0;
    for (int vk = 0x08; vk <= 0xFE; vk++) {
        if (vk == 0x70 || vk == 0x2D) continue;
        if (!listens && ((vk >= 0x10 && vk <= 0x12) || (vk >= 0xA0 && vk <= 0xA5))) continue;
        if (!menu_is_open() && ui_debug_vk[vk].load(std::memory_order_relaxed)) continue;   // (mods_debug_keys': it toggles the page)
        if (!host->take_key_press(vk)) continue;
        keys.push_back((uint16_t)vk);
        pad_last = false;
        switch (vk) {
        case VK_UP: in.nav |= MKW_UI_NAV_UP; break;
        case VK_DOWN: in.nav |= MKW_UI_NAV_DOWN; break;
        case VK_LEFT: in.nav |= MKW_UI_NAV_LEFT; break;
        case VK_RIGHT: in.nav |= MKW_UI_NAV_RIGHT; break;
        case VK_RETURN: in.nav |= MKW_UI_NAV_CONFIRM; break;
        case VK_ESCAPE: in.nav |= MKW_UI_NAV_BACK; break;
        case VK_DELETE: in.nav |= MKW_UI_NAV_RESET; break;
        // (Q and E, Home and End, the menu's tab keys, W, A, S and D (Core::menu_keys), Page Up and Page Down
        //  (Core::page_keys): UI's own, not while a text field is typed into or a Keybind listens)
        default: break;
        }
    }
}

void ui_tick() {
    if (!usable()) return;
    tell_fonts();
    if (const int theme = settings_now().menu_theme; theme_told != theme && host->ui_theme) host->ui_theme(theme), theme_told = theme;
    const uint32_t last = asked.load(std::memory_order_relaxed);
    MkwUiInput in{};
    in.version = MKW_UI_VERSION;
    const int64_t now = prof_now();
    in.dt = last_tick ? (float)std::min((now - last_tick) / 1e9, 0.25) : 1.0f / 60.0f;
    in.now_ns = host->now_ns ? host->now_ns() : 0;   // (the present on the host's clock: what a style's drift moves by)
    last_tick = now;
    std::vector<uint16_t> keys;
    std::string typed;
    char compose[256];
    int compose_caret = -1, ncompose = 0;
    static menu_keys::HeldAlone compact_key;   // (the compact menu's key: below)
    const auto glyphs = [] {
        if (!pad_last) return 0u;
        switch (host->prompt_face ? host->prompt_face() : -1) {
        case HOS_PROMPT_XBOX: return 1u;
        case HOS_PROMPT_PS4: case HOS_PROMPT_PS5: return 2u;
        case HOS_PROMPT_SWITCH: return 3u;
        case HOS_PROMPT_STEAMDECK: return 4u;
        default: return 0u;
        }
    };
    // (whether the menu is open, read once: it may close on another thread meanwhile, and a tick that saw it open and then
    //  closed asked for its page and cleared the ask it points into, or told UI the menu was open with no page hosted)
    const bool menu_open = menu_is_open();
    // (the menu opened by the controller's button (Home, a back button), still held: the controller's look, its glyphs
    //  and its focus, from its first present, not from the first D-pad press)
    static bool was_open = false;
    if (menu_open && !was_open && host->pad_raw && host->pad_raw() != 0) pad_last = true;
    was_open = menu_open;
    // (the menu open over a page of the UI's it hosts: the menu's input is the page's)
    // (or, the menu closed, the debug page open in play: in the middle of the picture, its input the page's)
    std::string debug_now;
    if (!menu_open) {
        std::lock_guard lk(debug_mu);
        debug_now = debug_mod;
    }
    const uint32_t tw = dev.offscreen ? shot_size[0] : dev.swap_extent.width, th = dev.offscreen ? shot_size[1] : dev.swap_extent.height;
    // (the menu open and its draw not asked yet: its page asked for here, at the rects the draw asks, so it is laid out from
    // this tick; headless the menu is drawn only into a shot, and a page asked by the draw alone came after the first one)
    if (menu_open && host_ask.mod.empty()) menu_host_ask();
    const bool asked_host = (menu_open && host_ask.surface && !host_ask.mod.empty()) || !debug_now.empty();
    const bool hosting = asked_host && ui_hosted();
    debug_hosted.store(asked_host && !debug_now.empty(), std::memory_order_relaxed);
    if (asked_host && !debug_now.empty()) {
        const float w = (float)tw, h = (float)th;   // (headless: the shots' size, as the rest of the frame)
        const float debug_rect[4] = {w * 0.15f, h * 0.1f, w * 0.85f, h * 0.9f};
        std::memcpy(in.host_rect, debug_rect, sizeof in.host_rect);
        in.host_mod = (const uint8_t*)debug_now.data(), in.nhost_mod = (uint32_t)debug_now.size();
        in.host_surface = 2;
    } else if (asked_host) {
        std::memcpy(in.host_rect, host_ask.rect, sizeof in.host_rect);
        std::memcpy(in.bar_rect, host_ask.bar, sizeof in.bar_rect);
        in.host_mod = (const uint8_t*)host_ask.mod.data(), in.nhost_mod = (uint32_t)host_ask.mod.size();
        in.host_surface = host_ask.surface;
        menu_unit_now(th, &in.menu_unit, &in.menu_safe, &in.menu_share);   // (the game side draws the menu's frame at the menu's unit)
    }
    if (!menu_open) host_ask = HostAsk{};   // (asked again at the menu's next open: menu_host_ask, then its draws)
    if (dev.offscreen) {
        // (headless: no window, no input; the UI laid out at the shots' size, drawn into each by menu_record_image)
        if (menu_open) in.flags = MKW_UI_IN_MENU_OPEN | (hosting ? MKW_UI_IN_HOSTED : 0u);
        if (hosting) in.nav = host_nav.exchange(0);   // (the menu's script's)
        if (hosting && host->take_key_press) take_keys(in, keys, hosting);   // (and the control bridge's menu_key presses)
        else if (const uint32_t lost = host_nav.exchange(0))
            logf("vk: UI: the menu script's keys 0x%x not handed over: no hosted page (asked %d)", lost, asked_host ? 1 : 0);
    } else if (menu_open && !hosting) {   // (the menu has every input: the UI hears that alone, and gives up its field's keyboard)
        in.flags = MKW_UI_IN_MENU_OPEN;
        compact_key = {};
        if (text_on && host->take_text) {
            uint32_t drop[64];
            host->take_text(HOS_TEXT_OFF, drop, 64), text_on = false;
        }
        held_buttons = 0;
    } else {
        // the mouse, read once a present (its read clears its presses)
        MkwVkPointer ptr{};
        if (host->pointer && host->pointer(&ptr)) {
            int mx = 0, my = 0;
            // (the menu's page is laid out in the menu's column and drawn moved over with it, draw_menu: the cursor goes
            // back by the same offset, or a click on a window wider than 16:9 lands right of the cursor; the rest of UI is
            // drawn where it is laid out)
            if (hosting && menu_open)
                menu_hit::to_column(ptr.x, ptr.y, ptr.width, ptr.height, (int)dev.swap_extent.width, (int)dev.swap_extent.height, &mx, &my);
            else
                menu_hit::to_image(ptr.x, ptr.y, ptr.width, ptr.height, (int)dev.swap_extent.width, (int)dev.swap_extent.height, &mx, &my);
            in.flags |= MKW_UI_IN_POINTER_IN;
            in.pointer[0] = (float)mx, in.pointer[1] = (float)my;
            in.buttons = ptr.held & 7u;   // (HOS_MOUSE_* are MKW_UI_BUTTON_*)
            in.pressed = ptr.pressed & 7u;
            in.wheel[1] = (float)ptr.wheel;
            if (in.pressed || ptr.wheel) pad_last = false;
        }
        in.released = held_buttons & ~in.buttons;
        held_buttons = in.buttons;
        if (hosting) in.flags |= MKW_UI_IN_MENU_OPEN | MKW_UI_IN_HOSTED;
        // (the keyboard's state as the system has it, only while a window of the game's is in front)
        HWND fg = GetForegroundWindow();
        DWORD fg_pid = 0;
        if (fg) GetWindowThreadProcessId(fg, &fg_pid);
        const bool front = fg && fg_pid == GetCurrentProcessId();
        if (front && (GetAsyncKeyState(VK_SHIFT) & 0x8000)) in.flags |= MKW_UI_IN_SHIFT;
        if (front && (GetAsyncKeyState(VK_CONTROL) & 0x8000)) in.flags |= MKW_UI_IN_CTRL;
        const bool ours = hosting || (last & MKW_UI_OUT_FOCUS);
        const bool pass = ours && (last & MKW_UI_OUT_PASS_INPUT) && !(last & MKW_UI_OUT_TEXT);
        const uint32_t raw = host->pad_raw ? host->pad_raw() : 0, press = raw & ~pad_held;
        pad_held = raw;
        if (ours && !pass) {
            // the controller: its D-pad (held: repeated as the menu's), the buttons A and B are bound to, the shoulders
            int confirm = menu_keys::kSouth, back = menu_keys::kEast;
            if (host->binding) menu_keys::confirm_back(host->binding(HOS_BIND_PAD, HOS_SW_A, 0), host->binding(HOS_BIND_PAD, HOS_SW_B, 0), &confirm, &back);
            const int pads[4] = {HOS_PAD_UP, HOS_PAD_DOWN, HOS_PAD_LEFT, HOS_PAD_RIGHT};
            const uint32_t dirs[4] = {MKW_UI_NAV_UP, MKW_UI_NAV_DOWN, MKW_UI_NAV_LEFT, MKW_UI_NAV_RIGHT};
            for (int i = 0; i < 4; i++) {
                if (press >> pads[i] & 1) in.nav |= dirs[i];
                if (!(raw >> pads[i] & 1)) { rep_since[i] = 0; continue; }
                if (!rep_since[i]) { rep_since[i] = now, rep_next[i] = now + 350000000LL; continue; }
                if (now >= rep_next[i]) in.nav |= dirs[i], rep_next[i] = now + 83000000LL;
            }
            if (press >> confirm & 1) in.nav |= MKW_UI_NAV_CONFIRM;
            if (press >> back & 1) in.nav |= MKW_UI_NAV_BACK;
            if (press >> HOS_PAD_LSHOULDER & 1) in.nav |= MKW_UI_NAV_TAB_PREV;
            if (press >> HOS_PAD_RSHOULDER & 1) in.nav |= MKW_UI_NAV_TAB_NEXT;
            if (hosting && menu_open) {   // (the button its Y is printed on)
                const bool console = host->prompt_face && host->prompt_face() == HOS_PROMPT_SWITCH;
                if (press >> menu_keys::compact(console, confirm, back) & 1) in.nav |= MKW_UI_NAV_COMPACT;
            }
            if (press) pad_last = true;
            if (last & MKW_UI_OUT_TEXT) {
                // a field is typed into: its characters and editing keys from the window's text input (Ctrl+V pastes)
                uint32_t got_text[64];
                const int n = host->take_text ? host->take_text(HOS_TEXT_ON, got_text, 64) : 0;
                text_on = true;
                for (int i = 0; i < n; i++) {
                    const uint32_t c = got_text[i];
                    if (c & HOS_TEXT_KEY) keys.push_back((uint16_t)(c & 0xFFFF));
                    else if (c >= 0x20 && c != 0x7F && !(c >= 0x80 && c < 0xA0) && c <= 0x10FFFF && !(c >= 0xD800 && c < 0xE000))
                        utf8_put(typed, c);
                }
                if (n) pad_last = false;
                // (the input method's composition, drawn in the field; its caret)
                if (ime_usable()) ncompose = host->text_compose(compose, (int)sizeof compose, &compose_caret);
            } else if (host->take_key_press) {
                // the keys: taken from the window's queue, so neither the menu nor the game sees them (but F1 and Insert,
                // the menu's own, and the modifiers, read above)
                take_keys(in, keys, hosting);
            }
        }
        // (the Insert menu's compact key, the Compact menu key row's (any key a keybind takes; 0 none), when it is let go
        //  and nothing else was pressed meanwhile; UI leaves it alone while a text field is typed into or a Keybind
        //  listens: Core::toggle_compact. A key the menu already uses keeps its job there and makes nothing compact
        //  (menu_keys::menu_uses). A key that is no modifier comes through take_keys: taken out of the keys here, so the
        //  page never hears it and it is not another key pressed with itself; not while a field or a Keybind takes keys)
        const int bound = settings_now().compact_menu_key;
        const int compact_vk = bound > 0 && bound < 0xFF && !menu_keys::menu_uses(bound) ? bound : 0;
        const auto down = [&](int vk) { return front && (GetAsyncKeyState(vk) & 0x8000) != 0; };
        if (compact_vk && !(last & (MKW_UI_OUT_TEXT | MKW_UI_OUT_LISTENS)))
            keys.erase(std::remove(keys.begin(), keys.end(), (uint16_t)compact_vk), keys.end());
        bool other = !keys.empty() || !typed.empty();
        for (const int vk : {VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU})
            other |= !menu_keys::same_key(vk, compact_vk) && down(vk);
        const bool can = compact_vk && front && hosting && menu_open && !(last & MKW_UI_OUT_TEXT) &&
                         (host->version < 81 || !host->keyboard_counts || host->keyboard_counts(compact_vk));
        if (compact_key.tick(compact_vk && down(compact_vk), can, other)) in.nav |= MKW_UI_NAV_COMPACT;
        if (text_on && !(ours && (last & MKW_UI_OUT_TEXT)) && host->take_text) {   // (the field ended: no input method open)
            uint32_t drop[64];
            host->take_text(HOS_TEXT_OFF, drop, 64), text_on = false;
        }
        if (hosting) in.nav |= host_nav.exchange(0);
        // (two opposite moves in one present, such as E and Q from the control bridge's one request: they cancel, as
        // pressed one after the other they would; the nav bits keep no order, and one alone would win)
        for (const uint32_t pair : {MKW_UI_NAV_TAB_PREV | MKW_UI_NAV_TAB_NEXT, MKW_UI_NAV_UP | MKW_UI_NAV_DOWN,
                                    MKW_UI_NAV_LEFT | MKW_UI_NAV_RIGHT})
            if ((in.nav & pair) == pair) in.nav &= ~pair;
        if (pad_last) in.flags |= MKW_UI_IN_PAD;
    }
    in.glyphs = glyphs();
    in.keys = keys.data(), in.nkeys = (uint32_t)keys.size();
    in.text = (const uint8_t*)typed.data(), in.ntext = (uint32_t)typed.size();
    in.compose = ncompose > 0 ? (const uint8_t*)compose : nullptr, in.ncompose = (uint32_t)std::max(ncompose, 0);
    in.compose_caret = ncompose > 0 ? compose_caret : -1;
    MkwUiOutput out{};
    // (the host hands a frame's texture changes over until told they were taken: a present with no draw loses none)
    if (took_any) in.flags |= MKW_UI_IN_TAKEN, in.taken = serial_taken;
    frame = host->ui_present(&in, tw, th, &out);
    if (ime_usable()) {
        // (the input method's windows by the field's caret, when it moved; the selection copied, on the clipboard)
        if ((out.flags & MKW_UI_OUT_TEXT) && memcmp(out.ime_rect, ime_told, sizeof ime_told) != 0) {
            memcpy(ime_told, out.ime_rect, sizeof ime_told);
            host->text_area(out.ime_rect, tw, th);
        }
        if ((out.flags & MKW_UI_OUT_COPY) && out.copy && out.ncopy) host->clipboard_put((const char*)out.copy, out.ncopy);
    }
    // (the cursor's shape for what is under the pointer (version 88), when it changed: the window's thread sets it)
    if (out.cursor != cursor_told && host->version >= 88 && host->cursor) host->cursor(cursor_told = out.cursor);
    if (frame && frame->version != MKW_UI_VERSION) {
        if (!told_version) told_version = true, logf("vk: UI: the game side's frames are version %u, this renderer's %u: not drawn", frame->version, MKW_UI_VERSION);
        frame = nullptr;
    }
    asked.store(out.flags, std::memory_order_relaxed);
    if ((out.flags & (MKW_UI_OUT_BACK | MKW_UI_OUT_CLOSE)) && !debug_now.empty()) {
        std::lock_guard lk(debug_mu);   // (the debug page in play: Back, or its "@close", closes it)
        if (debug_mod == debug_now) debug_mod.clear();
    } else if (out.flags & (MKW_UI_OUT_BACK | MKW_UI_OUT_CLOSE)) {
        host_asks.fetch_or(out.flags & (MKW_UI_OUT_BACK | MKW_UI_OUT_CLOSE));
    }
    // (the focused control's name and help, for the menu's help box: copied, the texts live until the next present)
    help_label.assign(out.label ? (const char*)out.label : "", out.label ? out.nlabel : 0);
    help_text.assign(out.help ? (const char*)out.help : "", out.help ? out.nhelp : 0);
    {   // (what is up now, for the control bridge's status: the hosted page's mod, the focused control, a window's focus)
        const bool shown = asked_host && ui_hosted();
        std::lock_guard lk(state_mu);
        state_hosted = !shown ? std::string() : !debug_now.empty() ? debug_now : host_ask.mod;
        state_focus.assign(out.focus ? (const char*)out.focus : "", out.focus ? out.nfocus : 0);
        state_window = (out.flags & MKW_UI_OUT_FOCUS) != 0;
    }
}

void ui_control_state(std::string* hosted, std::string* focus, bool* window) {
    std::lock_guard lk(state_mu);
    *hosted = state_hosted, *focus = state_focus, *window = state_window;
}

bool ui_shown() {
    const MkwUiFrame* f = usable() ? frame : nullptr;
    return f && (f->nbatches > 0 || f->ndropped_pages > 0 || f->ndropped_images > 0 || !f->same);
}

// doc: docs/dev/reference/ui-draw-list.md#a-renderers-checklist (only what changed is uploaded; the lists again when same)
void ui_shot_size(uint32_t w, uint32_t h) {
    if (w && h) shot_size[0] = w, shot_size[1] = h;
}

namespace {

/// Batches first to first + count drawn into dl
void draw_batches(paint::List* dl, const MkwUiFrame* f, uint32_t first, uint32_t count) {
    for (uint32_t i = first; i < first + count && i < f->nbatches; i++) {
        const MkwUiBatch& b = f->batches[i];
        if (b.kind == MKW_UI_BATCH_MESH) {
            push_clip(dl, *f, b.clip);
            draw_mesh(dl, *f, b);
            dl->PopClipRect();
            continue;
        }
        paint::Texture* tex = texture_of(b.texture);
        uint32_t clip = UINT32_MAX;
        for (uint32_t k = 0; k < b.count && b.first + k < f->nquads; k++) {
            const MkwUiQuad& q = f->quads[b.first + k];
            if (q.clip != clip) {
                if (clip != UINT32_MAX) dl->PopClipRect();
                clip = q.clip;
                push_clip(dl, *f, clip);
            }
            draw_quad(dl, *f, q, tex);
        }
        if (clip != UINT32_MAX) dl->PopClipRect();
    }
}

/// What dl got from vertex v0 and command c0 on moved: each point p to to + (p - from) * k, and its alpha times a
void transform_since(paint::List* dl, int v0, int c0, Vec2 from, Vec2 to, float k, float a) {
    const auto at = [&](float x, float y) { return Vec2(to.x + (x - from.x) * k, to.y + (y - from.y) * k); };
    if (k != 1.0f || from.x != to.x || from.y != to.y) {
        for (int v = v0; v < dl->VtxBuffer.Size; v++) dl->VtxBuffer[v].pos = at(dl->VtxBuffer[v].pos.x, dl->VtxBuffer[v].pos.y);
        for (int i = c0; i < dl->CmdBuffer.Size; i++) {   // (its own clips: what it drew stays inside them)
            Vec4& r = dl->CmdBuffer[i].ClipRect;
            const Vec2 p0 = at(r.x, r.y), p1 = at(r.z, r.w);
            r = Vec4(p0.x, p0.y, p1.x, p1.y);
        }
    }
    if (a < 0.999f)
        for (int v = v0; v < dl->VtxBuffer.Size; v++) {
            Col& col = dl->VtxBuffer[v].col;
            const Col al = (Col)((float)((col >> paint::kAlphaShift) & 0xff) * a + 0.5f);
            col = (col & ~paint::kAlphaMask) | (al << paint::kAlphaShift);
        }
}

/// The game's picture in the window (pixels), as the present places it (letterboxed to its aspect): a World root's
/// point is a fraction of it
void picture_rect(float w, float h, float aspect, float out[4]) {
    if (!(aspect > 0) || !(aspect < 1e3f)) aspect = 16.0f / 9.0f;
    out[0] = 0, out[1] = 0, out[2] = w, out[3] = h;
    if (!(w > 0) || !(h > 0)) return;
    if (w / h > aspect) {
        const float pw = std::floor(h * aspect + 0.5f);
        out[0] = std::floor((w - pw) * 0.5f), out[2] = pw;
        return;
    }
    const float ph = std::floor(w / aspect + 0.5f);
    out[1] = std::floor((h - ph) * 0.5f), out[3] = ph;
}

// ---- World roots behind the scene (vk_world_depth.h), and drawn in it (occlude "depth": the world layer's atlas, a cell
// each, vk_world_layer.h): published each present there are such roots ----

struct Occlusion {
    float share = 1.0f, factor = 0.0f;   // (its point's taps the scene does not hide; its alpha's factor, eased)
    bool known = false;
    uint64_t since = 0, seen = 0;
};
std::unordered_map<uint64_t, Occlusion> occlusion;   // (a root group's key)
uint64_t presents = 0;
constexpr uint64_t kOcclusionUnknown = 12;   // (presents with no copy read before a root is drawn as shown)
int64_t world_last = 0;

struct SceneLabel {
    world_layer::Atlas::Cell cell;
    uint64_t seen = 0;
};
world_layer::Atlas scene_atlas;
std::unordered_map<uint64_t, SceneLabel> scene_labels;
std::vector<world_layer::Label> scene_out;
paint::List* scene_list = nullptr;
uint64_t scene_gen = 0, scene_gen_drawn = 0, scene_gen_queued = 0, scene_last = 0;
constexpr uint64_t kSceneKeep = 600;
bool scene_published = false;

/// A World group of occlude "depth" drawn into its cell of the labels' atlas and listed where it stands. False: no cell
/// (the atlas full): drawn over the picture instead, tested at its point as "hide"
bool scene_label(const MkwUiFrame* f, const MkwUiRoot& g, const float pic[4], const WorldLabelAtlas& atlas) {
    namespace wl = world_layer;
    const float tw = g.rect[2] - g.rect[0], th = g.rect[3] - g.rect[1];
    if (!(tw >= 1) || !(th >= 1)) return true;
    SceneLabel& L = scene_labels[g.key];
    if (!wl::Atlas::keeps(L.cell, (int)std::ceil(tw), (int)std::ceil(th))) {
        scene_atlas.give(L.cell, presents);
        L.cell = scene_atlas.take((int)std::ceil(tw), (int)std::ceil(th), presents);
    }
    if (!L.cell.ok()) {
        scene_labels.erase(g.key);
        static bool told = false;
        if (!told) told = true, logf("vk: UI: a World root drawn in the scene found no room in the labels' atlas: drawn over the picture");
        return false;
    }
    L.seen = presents;
    const float cx = (float)(L.cell.x + wl::Atlas::kPad), cy = (float)(L.cell.y + wl::Atlas::kPad);
    const int v0 = scene_list->VtxBuffer.Size, c0 = scene_list->CmdBuffer.Size;
    draw_batches(scene_list, f, g.first, g.count);
    transform_since(scene_list, v0, c0, Vec2(g.rect[0], g.rect[1]), Vec2(cx, cy), 1.0f, 1.0f);
    wl::Label l{};
    std::memcpy(l.point, g.point, sizeof l.point);
    l.in_metres = g.metres > 0;
    l.height = l.in_metres ? g.metres : wl::label_px_1080(th, 1.0f, pic[3]);
    l.aspect = tw / th;
    l.uv[0] = cx / (float)atlas.w, l.uv[1] = cy / (float)atlas.h, l.uv[2] = (cx + tw) / (float)atlas.w, l.uv[3] = (cy + th) / (float)atlas.h;
    l.alpha = std::clamp(g.alpha, 0.0f, 1.0f), l.depth = g.depth;
    scene_out.push_back(l);
    return true;
}

/// The frame's World groups: those tested at their point handed to the recording, the newest copy read into their shares
void occlusion_tick(const MkwUiFrame* f, bool scene_ok) {
    static std::vector<WorldAnchor> anchors;
    anchors.clear();
    for (uint32_t i = 0; i < f->nroots && f->roots; i++) {
        const MkwUiRoot& g = f->roots[i];
        if (g.kind != MKW_UI_ROOT_WORLD || g.occlude == MKW_UI_OCCLUDE_NONE) continue;
        if (g.occlude == MKW_UI_OCCLUDE_DEPTH && scene_ok) continue;   // (each pixel tested in the scene)
        const auto mode = g.occlude == MKW_UI_OCCLUDE_FADE ? world_depth::kFade : world_depth::kHide;
        anchors.push_back(WorldAnchor{g.key, g.frac[0], g.frac[1], g.depth, (uint8_t)mode});
        Occlusion& o = occlusion[g.key];
        if (!o.seen) o.since = presents;
        o.seen = presents;
    }
    if (!anchors.empty() || !occlusion.empty()) world_depth_publish(anchors);
    static std::vector<std::pair<uint64_t, float>> got;
    if (!occlusion.empty() && world_depth_collect(got))
        for (const auto& [k, share] : got)
            if (const auto it = occlusion.find(k); it != occlusion.end()) it->second.share = share, it->second.known = true;
    for (auto it = occlusion.begin(); it != occlusion.end();)
        if (it->second.seen != presents) it = occlusion.erase(it);
        else ++it;
}

/// The World group g drawn over the picture: at its point on the window's picture, scaled about it, faded
void draw_world(paint::List* dl, const MkwUiFrame* f, const MkwUiRoot& g, const float pic[4], float dt) {
    float k = 1.0f;
    if (g.occlude != MKW_UI_OCCLUDE_NONE)
        if (const auto it = occlusion.find(g.key); it != occlusion.end()) {
            Occlusion& o = it->second;
            const float share = o.known ? o.share : presents - o.since > kOcclusionUnknown ? 1.0f : 0.0f;
            const auto mode = g.occlude == MKW_UI_OCCLUDE_FADE ? world_depth::kFade : world_depth::kHide;
            o.factor = world_depth::ease(o.factor, world_depth::target(mode, share), dt);
            k = o.factor;
        }
    const float a = std::clamp(g.alpha, 0.0f, 1.0f) * k;
    if (a < 0.004f || !(g.scale > 0)) return;
    const int v0 = dl->VtxBuffer.Size, c0 = dl->CmdBuffer.Size;
    draw_batches(dl, f, g.first, g.count);
    const Vec2 to(pic[0] + g.frac[0] * pic[2], pic[1] + g.frac[1] * pic[3]);
    transform_since(dl, v0, c0, Vec2(g.anchor[0], g.anchor[1]), to, g.scale, a);
}

}  // namespace

void ui_draw(paint::List* dl) {
    if (!usable() || !dl) return;
    const MkwUiFrame* f = frame;
    if (!f) return;
    if (!f->same || f->serial != serial_taken) take_textures(*f);   // (a `same` frame says nothing new of them)
    serial_taken = f->serial, took_any = true;
    presents++;
    const int64_t now = prof_now();
    const float dt = world_last ? (float)std::min((now - world_last) / 1e9, 0.25) : 0.0f;
    world_last = now;
    bool world = false, depth = false;
    for (uint32_t i = 0; i < f->nroots && f->roots; i++)
        if (f->roots[i].kind == MKW_UI_ROOT_WORLD) world = true, depth |= f->roots[i].occlude == MKW_UI_OCCLUDE_DEPTH;
    // (the labels drawn in the scene: the world layer's atlas, a cell each)
    WorldLabelAtlas atlas{};
    bool scene = false;
    if (depth) {
        if (scene_gen_queued && ui::offscreen_drawn()) scene_gen_drawn = scene_gen_queued;
        scene_gen_queued = 0;
        scene = world_labels_atlas(ui::overlay_format(), &atlas);
        if (scene) {
            if (atlas.generation != scene_gen) scene_labels.clear(), scene_atlas.clear(), scene_gen = atlas.generation;
            if (!scene_list) scene_list = new paint::List;
            scene_list->reset((float)atlas.w, (float)atlas.h);
            scene_out.clear();
            scene_last = presents;
        }
    }
    if (world || !occlusion.empty()) occlusion_tick(f, scene);
    float pic[4];
    picture_rect((float)f->width, (float)f->height, host->aspect_ratio ? host->aspect_ratio() : 0.0f, pic);
    // (nothing of its own: the frame's lists alone, so the menu paints nothing outside its cards and banner, whatever
    //  the bars round a picture not of the window's shape)
    // (a hosted root, or one the host draws over it, with the menu closed: drawn only for the debug page in play; the
    //  menu's page, its tabs and its prompts never, so a frame of the menu's left from before its close (a frame the
    //  UI made from an older input) cannot leave the page drawn over the game. Dropped for more than two presents in a
    //  row: said once, with what names its path)
    const bool closed = !menu_is_open(), debug = debug_hosted.load(std::memory_order_relaxed);
    bool stray = false;
    for (uint32_t i = 0; closed && !debug && f->roots && i < f->nroots; i++)
        stray |= f->roots[i].kind == MKW_UI_ROOT_HOSTED || f->roots[i].kind == MKW_UI_ROOT_OVER_HOSTED;
    stray_hosted = stray ? stray_hosted + 1 : 0;
    if (stray_hosted > 2 && !stray_logged) {
        stray_logged = true;
        uint64_t key = 0;
        for (uint32_t i = 0; f->roots && i < f->nroots; i++)
            if (f->roots[i].kind == MKW_UI_ROOT_HOSTED) key = f->roots[i].key;
        logf("vk: UI: a hosted root (mod serial %u, node %u) in %u frames in a row with the menu closed, not drawn: frame "
             "%llu (same %d, taken %llu), ask '%s' surface %u, debug page %d, menu open %d",
             (unsigned)(key >> 32), (unsigned)key, stray_hosted, (unsigned long long)f->serial, f->same ? 1 : 0,
             (unsigned long long)serial_taken, host_ask.mod.c_str(), host_ask.surface, debug ? 1 : 0, closed ? 0 : 1);
    }
    if (!f->nroots || !f->roots) {
        draw_batches(dl, f, 0, f->nbatches);
    } else {
        for (uint32_t i = 0; i < f->nroots; i++) {
            const MkwUiRoot& g = f->roots[i];
            // (the host draws them, ui_draw_hosted; but the debug page in play, the menu closed, is drawn here)
            if (g.kind == MKW_UI_ROOT_HOSTED_BAR
                || ((g.kind == MKW_UI_ROOT_HOSTED || g.kind == MKW_UI_ROOT_OVER_HOSTED) && (!closed || !debug)))
                continue;
            if (g.kind != MKW_UI_ROOT_WORLD) {
                draw_batches(dl, f, g.first, g.count);
                continue;
            }
            if (scene && g.occlude == MKW_UI_OCCLUDE_DEPTH && scene_label(f, g, pic, atlas)) continue;
            draw_world(dl, f, g, pic, dt);
        }
    }
    if (scene) {
        for (auto it = scene_labels.begin(); it != scene_labels.end();)
            if (it->second.seen != presents) scene_atlas.give(it->second.cell, presents), it = scene_labels.erase(it);
            else ++it;
        const bool fresh = scene_gen_drawn != atlas.generation;
        if (!scene_out.empty()) ui::offscreen(scene_list, atlas.image, atlas.view, atlas.w, atlas.h, fresh), scene_gen_queued = atlas.generation;
        world_labels_publish(scene_out.data(), fresh ? 0 : scene_out.size(), atlas.generation);
        scene_published = true;
    } else if (scene_published) {
        world_labels_publish(nullptr, 0, 0), scene_published = false;
        if (scene_last && presents - scene_last >= kSceneKeep) {
            world_labels_release();
            scene_labels.clear(), scene_atlas.clear();
            scene_gen = scene_gen_drawn = scene_gen_queued = scene_last = 0;
        }
    }
}

void ui_host(const float rect[4], const float bar[4], const char* mod, uint32_t surface) {
    if (!rect || !mod) return;
    std::memcpy(host_ask.rect, rect, sizeof host_ask.rect);
    if (bar) std::memcpy(host_ask.bar, bar, sizeof host_ask.bar);
    else std::memset(host_ask.bar, 0, sizeof host_ask.bar);
    host_ask.mod = mod, host_ask.surface = surface;
}

uint32_t ui_take_host_asks() { return host_asks.exchange(0); }

void ui_host_nav(uint32_t nav) { host_nav.fetch_or(nav); }

const std::string& ui_help_label() { return help_label; }
const std::string& ui_help_text() { return help_text; }

bool ui_hosted() {
    const MkwUiFrame* f = usable() ? frame : nullptr;
    for (uint32_t i = 0; f && f->roots && i < f->nroots; i++)
        if (f->roots[i].kind == MKW_UI_ROOT_HOSTED) return true;
    return false;
}

void ui_draw_hosted(paint::List* dl) {
    const MkwUiFrame* f = usable() && dl ? frame : nullptr;
    for (uint32_t i = 0; f && f->roots && i < f->nroots; i++)
        if (f->roots[i].kind == MKW_UI_ROOT_HOSTED) draw_batches(dl, f, f->roots[i].first, f->roots[i].count);
}

void ui_draw_over_hosted(paint::List* dl) {
    const MkwUiFrame* f = usable() && dl ? frame : nullptr;
    for (uint32_t i = 0; f && f->roots && i < f->nroots; i++)
        if (f->roots[i].kind == MKW_UI_ROOT_OVER_HOSTED) draw_batches(dl, f, f->roots[i].first, f->roots[i].count);
}

std::atomic<bool> ui_debug_vk[256];

void ui_debug_toggle(const char* mod) {
    if (!mod) return;
    std::lock_guard lk(debug_mu);
    debug_mod = debug_mod == mod ? std::string() : std::string(mod);
}

void ui_debug_open(const char* mod) {
    if (!mod) return;
    std::lock_guard lk(debug_mu);
    debug_mod = mod;
}

bool ui_draw_hosted_bar(paint::List* dl) {
    const MkwUiFrame* f = usable() && dl ? frame : nullptr;
    bool drawn = false;
    for (uint32_t i = 0; f && f->roots && i < f->nroots; i++)
        if (f->roots[i].kind == MKW_UI_ROOT_HOSTED_BAR) draw_batches(dl, f, f->roots[i].first, f->roots[i].count), drawn = true;
    return drawn;
}

}  // namespace mkwvk
