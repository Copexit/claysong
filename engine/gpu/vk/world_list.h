// (claysong) The mods' world layer's shapes as the game side lists them (game/game.h game_world_draws: lines, boxes, circles
// and billboards, each with its kind) made the renderer's primitives (mod_world.h's MkwVkWorldList: a box as its 12 edges, a
// circle as its MKWVK_WORLD_CIRCLE_SEGMENTS segments, a billboard as a quad or a text), which world_layer.h builds quads of.
// Everything is copied: the game side's list is valid only until its generation has changed twice, and the renderer draws
// what it took a frame or more later. A billboard's image is copied once, by its id, and kept in the Store while a list
// names it. No Vulkan: gpu/vk/vk_world_layer.cpp makes a list once a present when the generation moved, and
// tests/world_list_test.cpp (tests/test_gfx_world.py) runs it.
#pragma once

#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <iterator>
#include <string>
#include <unordered_map>
#include <vector>

#include "../../game/game.h"
#include "mod_world.h"

namespace world_list {

/// A colour of the game side's (RGBA, 0 to 1, sRGB) as the primitives' 0xRRGGBBAA; a channel past 0..1 clamped, NaN 0
inline uint32_t rgba8(const float c[4]) {
    uint32_t out = 0;
    for (int k = 0; k < 4; k++) {
        const float v = c[k] >= 0.0f ? (c[k] <= 1.0f ? c[k] : 1.0f) : 0.0f;   // (NaN fails both: 0)
        out = out << 8 | (uint32_t)std::lround(v * 255.0f);
    }
    return out;
}

/// A billboard's image as the renderer keeps it: its pixels copied, and an id of the renderer's (MkwVkUiImage.id)
struct Image {
    uint32_t id = 0;
    uint32_t w = 0, h = 0;
    std::vector<uint8_t> rgba;
    bool named = false;   // (by the list being made)
};
/// The images the lists name, by the game side's id, kept from one list to the next (its pixels copied once)
struct Store {
    std::unordered_map<uint64_t, Image> images;
    uint32_t next_id = 1;
};

/// One list the renderer holds: its primitives, texts and images, and the MkwVkWorldList over them (its pointers into these
/// vectors and the Store's images: valid until the next make with the same Store)
struct List {
    std::vector<MkwVkWorldItem> items;
    std::string text;
    std::vector<MkwVkUiImage> images;
    MkwVkWorldList l{};
    uint32_t shapes = 0, dropped = 0;   // (the shapes listed; those left out: bad numbers, past the caps)
};

namespace detail {
inline bool finite3(const float v[3]) { return std::isfinite(v[0]) && std::isfinite(v[1]) && std::isfinite(v[2]); }
inline void base(const GameWorldDraw& d, MkwVkWorldItem& it) {
    it.occlude = d.occlude <= MKWVK_WORLD_OCCLUDE_NONE ? (uint8_t)d.occlude : (uint8_t)MKWVK_WORLD_OCCLUDE_HIDE;
    it.color = rgba8(d.color);
    // (0: no limit, as far as a point may be from the origin and back; the fade a fifth of it when not given)
    it.far_m = d.max_distance > 0.0f && std::isfinite(d.max_distance) ? d.max_distance : (float)(4.0 * MKWVK_WORLD_FAR_ORIGIN);
    it.fade_m = d.fade >= 0.0f && std::isfinite(d.fade) ? std::fmin(d.fade, it.far_m) : it.far_m * 0.2f;
}
/// The UTF-8 text cut to at most cap bytes, at a character's start
inline size_t utf8_cut(const char* s, size_t cap) {
    size_t n = std::strlen(s);
    if (n <= cap) return n;
    n = cap;
    while (n > 0 && ((unsigned char)s[n] & 0xC0) == 0x80) n--;
    return n;
}
}  // namespace detail

/// The game side's list `g` (null: none) as the renderer's, serial `serial` (never 0), into `out`; the images it names
/// taken into `store` (copied the first time), those it no longer names let go
inline void make(const GameWorldList* g, uint64_t serial, Store& store, List& out) {
    out.items.clear(), out.text.clear(), out.images.clear();
    out.shapes = 0, out.dropped = 0;
    for (auto& [id, im] : store.images) im.named = false;
    std::vector<uint64_t> named;   // (the images in the list's order: index + 1 is a quad's image)
    const auto room = [&](size_t n) { return out.items.size() + n <= (size_t)MKWVK_WORLD_ITEMS; };
    const auto line = [&](const GameWorldDraw& d, const float a[3], const float b[3]) {
        MkwVkWorldItem it{};
        it.kind = MKWVK_WORLD_LINE;
        detail::base(d, it);
        it.size = std::isfinite(d.width) ? std::fmin(std::fmax(d.width, (float)MKWVK_WORLD_WIDTH_MIN), (float)MKWVK_WORLD_WIDTH_MAX)
                                         : 2.0f;
        std::memcpy(it.a, a, sizeof it.a), std::memcpy(it.b, b, sizeof it.b);
        out.items.push_back(it);
    };
    for (uint32_t i = 0; g && g->draws && i < g->count; i++) {
        const GameWorldDraw& d = g->draws[i];
        out.shapes++;
        if (!detail::finite3(d.a) || ((d.shape == GAME_WORLD_LINE || d.shape == GAME_WORLD_BOX) && !detail::finite3(d.b))) {
            out.dropped++;
            continue;
        }
        switch (d.shape) {
        case GAME_WORLD_LINE:
            if (!room(1)) break;
            line(d, d.a, d.b);
            continue;
        case GAME_WORLD_BOX: {
            if (!room(12)) break;
            float c[8][3];
            for (int k = 0; k < 8; k++)
                c[k][0] = (k & 1 ? d.b : d.a)[0], c[k][1] = (k & 2 ? d.b : d.a)[1], c[k][2] = (k & 4 ? d.b : d.a)[2];
            for (int k = 0; k < 8; k++)   // (the 12 edges: each corner to the one past it along each axis)
                for (int bit = 1; bit < 8; bit <<= 1)
                    if (!(k & bit)) line(d, c[k], c[k | bit]);
            continue;
        }
        case GAME_WORLD_CIRCLE: {
            if (!room(MKWVK_WORLD_CIRCLE_SEGMENTS) || !std::isfinite(d.radius) || d.radius < 0.0f) break;
            const int n = MKWVK_WORLD_CIRCLE_SEGMENTS;
            const double pi = 3.14159265358979323846;
            for (int k = 0; k < n; k++) {   // (on the ground: around y, the game's up)
                const double t0 = 2.0 * pi * k / n, t1 = 2.0 * pi * (k + 1) / n;
                const float p[3] = {(float)(d.a[0] + d.radius * std::cos(t0)), d.a[1], (float)(d.a[2] + d.radius * std::sin(t0))};
                const float q[3] = {(float)(d.a[0] + d.radius * std::cos(t1)), d.a[1], (float)(d.a[2] + d.radius * std::sin(t1))};
                line(d, p, q);
            }
            continue;
        }
        case GAME_WORLD_BILLBOARD: {
            if (!room(1) || !std::isfinite(d.size) || d.size <= 0.0f) break;
            MkwVkWorldItem it{};
            detail::base(d, it);
            it.pixels = d.pixels ? 1 : 0;
            it.background = rgba8(d.background);
            it.size = d.size;
            std::memcpy(it.a, d.a, sizeof it.a);
            if (d.text) {
                const size_t n = detail::utf8_cut(d.text, MKWVK_WORLD_TEXT);
                if (!n) continue;   // (an empty text: nothing to draw)
                it.kind = MKWVK_WORLD_TEXT_ITEM;
                it.text = (uint32_t)out.text.size(), it.text_len = (uint32_t)n;
                out.text.append(d.text, n);
            } else {
                it.kind = MKWVK_WORLD_QUAD;
                const uint64_t px = (uint64_t)d.image_w * d.image_h;
                if (d.image && d.image_id && d.image_w && d.image_h && px <= (16ull << 20) / 4) {
                    size_t k = 0;
                    while (k < named.size() && named[k] != d.image_id) k++;
                    if (k == named.size()) {
                        if (k >= (size_t)MKWVK_WORLD_IMAGES) break;   // (past 64 images in one list: not drawn)
                        Image& im = store.images[d.image_id];
                        if (!im.id) {   // (new: its pixels copied once, an id of the renderer's)
                            im.id = store.next_id++;
                            im.w = d.image_w, im.h = d.image_h;
                            im.rgba.assign(d.image, d.image + px * 4);
                        }
                        im.named = true;
                        named.push_back(d.image_id);
                    }
                    it.image = (uint32_t)k + 1;
                }
            }
            out.items.push_back(it);
            continue;
        }
        default: break;
        }
        out.dropped++;   // (an unknown shape, a bad number, or past the caps)
    }
    for (auto it = store.images.begin(); it != store.images.end();)   // (those no list names any more: let go)
        it = it->second.named ? std::next(it) : store.images.erase(it);
    for (const uint64_t id : named) {
        const Image& im = store.images[id];
        MkwVkUiImage v{};
        v.id = im.id, v.state = MKWVK_UI_IMAGE_READY, v.w = im.w, v.h = im.h, v.rgba = im.rgba.data();
        out.images.push_back(v);
    }
    out.l = MkwVkWorldList{};
    out.l.version = MKWVK_WORLD_VERSION;
    out.l.nitems = (uint32_t)out.items.size(), out.l.ntext = (uint32_t)out.text.size(), out.l.nimages = (uint32_t)out.images.size();
    out.l.serial = serial;
    out.l.items = out.items.data(), out.l.text = out.text.data(), out.l.images = out.images.data();
}

}  // namespace world_list
