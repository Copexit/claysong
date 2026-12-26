// gpu/vk/world_list.h: the game side's world list (game/game.h game_world_draws) made the renderer's primitives, without a
// GPU. tests/test_gfx_world.py builds and runs it. GameWorldDraw as the game side's Rust lays it out (its own test holds the
// same numbers); a line one primitive with its width, colour and distances; a box its 12 edges, each along one axis; a
// circle its 48 segments around its centre on the ground; a billboard's text its bytes (cut at a character past 128) and
// its background, an empty text nothing; a billboard's image named once by the list, copied once and kept by its id
// while lists name it, its id the renderer's own; a square of its colour with no image; maxDistance 0 no limit and a fade
// left out a fifth of it; colours as 0xRRGGBBAA, clamped; bad numbers and unknown shapes left out and counted; the caps
// (65,536 primitives, 64 images a list); and an empty list or none, nothing.
#include "../gpu/vk/world_list.h"
#include "../gpu/vk/world_layer.h"

#include <cmath>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

#if UINTPTR_MAX == 0xFFFFFFFFFFFFFFFFu
static_assert(sizeof(GameWorldDraw) == 128 && offsetof(GameWorldDraw, a) == 16 && offsetof(GameWorldDraw, color) == 60 &&
                  offsetof(GameWorldDraw, pixels) == 92 && offsetof(GameWorldDraw, text) == 96 &&
                  offsetof(GameWorldDraw, image_id) == 120 && sizeof(GameWorldList) == 24,
              "GameWorldDraw as game/crates/longshot-game/src/world.rs lays it out");
#endif

static int failed = 0;
static void check(bool ok, const char* what) {
    if (!ok) {
        failed++;
        std::printf("FAIL: %s\n", what);
    }
}
static bool near(double a, double b, double eps = 1e-4) { return std::fabs(a - b) <= eps; }

static GameWorldDraw draw(uint32_t shape) {
    GameWorldDraw d{};
    d.id = 1, d.shape = shape;
    d.color[0] = 1, d.color[1] = 0.5f, d.color[2] = 0, d.color[3] = 1;
    d.width = 3, d.size = 0.5f, d.max_distance = 60, d.fade = 12;
    return d;
}
static GameWorldList list_of(const std::vector<GameWorldDraw>& v, uint64_t gen = 1) {
    return GameWorldList{gen, (uint32_t)v.size(), v.data()};
}

int main() {
    world_list::Store store;
    world_list::List out;

    // ---- colours ----
    const float c1[4] = {1, 0.5f, 0, 1}, c2[4] = {2, -1, NAN, 0.2f};
    check(world_list::rgba8(c1) == 0xFF8000FFu, "rgba8: 0xRRGGBBAA, rounded");
    check(world_list::rgba8(c2) == 0xFF000033u, "rgba8: past 0..1 clamped, NaN 0");

    // ---- nothing ----
    world_list::make(nullptr, 1, store, out);
    check(out.l.nitems == 0 && out.l.version == MKWVK_WORLD_VERSION && out.l.serial == 1, "no list: nothing, a version");

    // ---- a line, a box, a circle ----
    std::vector<GameWorldDraw> v;
    GameWorldDraw line = draw(GAME_WORLD_LINE);
    line.a[0] = 1, line.b[0] = 2, line.b[1] = 3;
    line.width = 100;   // (past 16 px: 16)
    v.push_back(line);
    GameWorldDraw box = draw(GAME_WORLD_BOX);
    box.b[0] = box.b[1] = box.b[2] = 1;
    box.max_distance = 0, box.fade = -1;   // (no limit; a fifth of it)
    v.push_back(box);
    GameWorldDraw circle = draw(GAME_WORLD_CIRCLE);
    circle.a[0] = 10, circle.a[1] = 5, circle.a[2] = -3, circle.radius = 2, circle.occlude = 9;   // (an unknown occlude: hide)
    v.push_back(circle);
    GameWorldList gl = list_of(v);
    world_list::make(&gl, 2, store, out);
    check(out.l.nitems == 1 + 12 + MKWVK_WORLD_CIRCLE_SEGMENTS && out.dropped == 0 && out.shapes == 3, "1 + 12 + 48 primitives");
    const MkwVkWorldItem& l0 = out.l.items[0];
    check(l0.kind == MKWVK_WORLD_LINE && l0.size == (float)MKWVK_WORLD_WIDTH_MAX && l0.color == 0xFF8000FFu &&
              l0.a[0] == 1 && l0.b[1] == 3 && l0.far_m == 60 && l0.fade_m == 12 && l0.occlude == MKWVK_WORLD_OCCLUDE_HIDE,
          "a line: its points, width capped, colour, distances");
    int axis_edges = 0;
    for (int i = 1; i <= 12; i++) {
        const MkwVkWorldItem& e = out.l.items[i];
        int moved = 0;
        for (int k = 0; k < 3; k++) moved += e.a[k] != e.b[k];
        axis_edges += moved == 1 && e.kind == MKWVK_WORLD_LINE;
    }
    check(axis_edges == 12, "a box: 12 edges, each along one axis");
    check(out.l.items[1].far_m > 100000.0f && near(out.l.items[1].fade_m, out.l.items[1].far_m * 0.2f, 1.0),
          "maxDistance 0: no limit; a fade left out: a fifth of it");
    bool round = true;
    for (int i = 13; i < 13 + MKWVK_WORLD_CIRCLE_SEGMENTS; i++) {
        const MkwVkWorldItem& e = out.l.items[i];
        round &= near(std::hypot(e.a[0] - 10, e.a[2] + 3), 2) && e.a[1] == 5 && e.b[1] == 5;
        round &= e.occlude == MKWVK_WORLD_OCCLUDE_HIDE;
    }
    const MkwVkWorldItem& first = out.l.items[13];
    const MkwVkWorldItem& last = out.l.items[12 + MKWVK_WORLD_CIRCLE_SEGMENTS];
    check(round && near(last.b[0], first.a[0]) && near(last.b[2], first.a[2]), "a circle: 48 segments on the ground, closed");

    // ---- billboards: a text, a square, an image ----
    v.clear();
    GameWorldDraw text = draw(GAME_WORLD_BILLBOARD);
    std::string long_text(126, 'a');
    long_text += "\xc3\xa9\xc3\xa9";   // (130 bytes: cut before the second e-acute's start, at 128)
    text.text = long_text.c_str();
    text.background[3] = 0.5f, text.pixels = 1, text.size = 24;
    v.push_back(text);
    GameWorldDraw empty = draw(GAME_WORLD_BILLBOARD);
    empty.text = "";
    v.push_back(empty);
    GameWorldDraw square = draw(GAME_WORLD_BILLBOARD);
    v.push_back(square);
    std::vector<uint8_t> px(2 * 3 * 4, 0x7F);
    GameWorldDraw image = draw(GAME_WORLD_BILLBOARD);
    image.image = px.data(), image.image_w = 2, image.image_h = 3, image.image_id = 77;
    v.push_back(image);
    v.push_back(image);   // (the same image twice: named once)
    gl = list_of(v, 2);
    world_list::make(&gl, 3, store, out);
    check(out.l.nitems == 4 && out.l.nimages == 1, "four billboards drawn, the empty text left out, one image named");
    const MkwVkWorldItem& t = out.l.items[0];
    check(t.kind == MKWVK_WORLD_TEXT_ITEM && t.text_len == 128 && out.l.ntext == 128 && t.pixels == 1 &&
              t.background == 0x00000080u && std::memcmp(out.l.text + t.text, long_text.data(), 128) == 0,
          "a text: its bytes cut at a character's start, its background, sized in pixels");
    check(out.l.items[1].kind == MKWVK_WORLD_QUAD && out.l.items[1].image == 0, "a billboard with neither: a square");
    check(out.l.items[2].image == 1 && out.l.items[3].image == 1, "an image: index + 1, the same for both");
    const MkwVkUiImage& im = out.l.images[0];
    check(im.state == MKWVK_UI_IMAGE_READY && im.w == 2 && im.h == 3 && im.rgba && im.rgba != px.data() &&
              std::memcmp(im.rgba, px.data(), px.size()) == 0 && im.id == 1,
          "the image copied, with an id of the renderer's");
    const uint8_t* held = im.rgba;
    px.assign(px.size(), 0);   // (the game side's list is gone: the copy is the renderer's)
    world_list::make(&gl, 4, store, out);
    check(out.l.images[0].rgba == held && out.l.images[0].rgba[0] == 0x7F && out.l.images[0].id == 1,
          "an image a list names again: not copied again, its id the same");
    world_list::make(nullptr, 5, store, out);
    check(store.images.empty(), "an image no list names: let go");
    image.image_id = 78;
    v.assign(1, image);
    gl = list_of(v, 3);
    world_list::make(&gl, 6, store, out);
    check(out.l.images[0].id == 2, "another image: another id, never one used before");

    // ---- the world layer builds quads of it ----
    std::vector<world_layer::Quad> quads;
    std::vector<world_layer::Group> groups;
    world_layer::build(out.l, nullptr, 0, 0, 48, 0, quads, groups);
    check(quads.size() == 1 && groups.size() == 1 && groups[0].texture == 2, "world_layer::build takes the list: the image's group");

    // ---- left out ----
    v.clear();
    GameWorldDraw bad = draw(GAME_WORLD_LINE);
    bad.a[0] = NAN;
    v.push_back(bad);
    v.push_back(draw(99));
    GameWorldDraw r = draw(GAME_WORLD_CIRCLE);
    r.radius = -1;
    v.push_back(r);
    gl = list_of(v, 4);
    world_list::make(&gl, 7, store, out);
    check(out.l.nitems == 0 && out.dropped == 3 && out.shapes == 3, "a NaN point, an unknown shape, a negative radius: left out");

    // ---- the caps ----
    v.assign(MKWVK_WORLD_ITEMS / 12 + 2, box);
    gl = list_of(v, 5);
    world_list::make(&gl, 8, store, out);
    check(out.l.nitems <= (uint32_t)MKWVK_WORLD_ITEMS && out.dropped > 0, "65,536 primitives at most, the rest left out");
    v.clear();
    std::vector<std::vector<uint8_t>> pixels(MKWVK_WORLD_IMAGES + 1, std::vector<uint8_t>(4, 0xFF));
    for (int i = 0; i <= MKWVK_WORLD_IMAGES; i++) {
        GameWorldDraw b = draw(GAME_WORLD_BILLBOARD);
        b.image = pixels[(size_t)i].data(), b.image_w = b.image_h = 1, b.image_id = 1000 + (uint64_t)i;
        v.push_back(b);
    }
    gl = list_of(v, 6);
    world_list::make(&gl, 9, store, out);
    check(out.l.nimages == (uint32_t)MKWVK_WORLD_IMAGES && out.l.nitems == (uint32_t)MKWVK_WORLD_IMAGES && out.dropped == 1,
          "64 images a list, the 65th's billboard left out");

    if (failed) return 1;
    std::printf("PASS: world_list.h: the game side's shapes as the renderer's primitives, images copied once by id, the caps\n");
    return 0;
}
