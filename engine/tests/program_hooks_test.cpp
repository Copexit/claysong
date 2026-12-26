// The mods' program hooks as the renderer takes and matches them (gpu/vk/program_hooks.h): game-free, no Vulkan.
// tests/test_program_hooks.py builds and runs it.
#include "../gpu/vk/program_hooks.h"

#include <cassert>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <vector>

using program_hooks::Bias;
using program_hooks::Targets;

namespace {

GameTargetShape any_shape() { return {GAME_HOOK_ANY, GAME_HOOK_ANY, GAME_HOOK_ANY, 0, 0}; }

GameProgramHook hook(uint32_t kind, uint64_t program) {
    GameProgramHook h{};
    h.id = program ^ kind;
    h.kind = kind;
    h.program = program;
    h.shape = any_shape();
    h.factor = 1.0f;
    h.power = 1;
    return h;
}

// (a curve that writes the scene times the exposure: 5 the exposure's copy, 6 to 8 the colour)
const uint32_t kIdentity[4][4] = {{GAME_CURVE_ADD, 3, 3, 0}, {GAME_CURVE_MUL, 0, 3, 0}, {GAME_CURVE_MUL, 1, 3, 0},
                                  {GAME_CURVE_MUL, 2, 3, 0}};

GameProgramHook curve(const float* find, uint32_t finds, const uint32_t* ops, uint32_t n) {
    GameProgramHook h = hook(GAME_HOOK_CURVE, 0);
    h.id = 77;
    h.curve_find = find, h.curve_find_count = finds;
    h.curve_weights[0] = 0.3f, h.curve_weights[1] = 0.6f, h.curve_weights[2] = 0.1f;
    h.curve_ops = ops, h.curve_op_count = n;
    return h;
}

GameProgramHook constant(uint64_t program, uint32_t buffer, uint32_t word, float factor, int32_t power) {
    GameProgramHook h = hook(GAME_HOOK_CONSTANT, program);
    h.buffer = buffer, h.word = word, h.factor = factor, h.power = power;
    return h;
}

GameProgramHook history(uint64_t program, float weight, uint32_t radius, uint32_t channels) {
    GameProgramHook h = hook(GAME_HOOK_HISTORY, program);
    h.history_weight = weight, h.history_radius = radius, h.history_channels = channels;
    return h;
}

std::shared_ptr<const program_hooks::Table> table(const std::vector<GameProgramHook>& hooks, uint64_t gen = 1) {
    const GameProgramHookList l{gen, (uint32_t)hooks.size(), hooks.data()};
    return program_hooks::take(&l);
}

void no_list_is_an_empty_table() {
    assert(program_hooks::take(nullptr)->empty());
    assert(table({})->empty());
}

void a_constant_word_is_scaled_where_it_is_positive() {
    constexpr uint64_t radius = 0x1111, fade = 0x2222, other = 0x3333;
    const auto t = table({constant(radius, 3, 75, 4.0f, 1), constant(fade, 3, 46, 4.0f, -1), constant(fade, 3, 47, 4.0f, -1)});
    assert(t->has_constants(radius) && t->has_constants(fade) && !t->has_constants(other));
    for (uint64_t key : {radius, fade, other}) {
        float data[100];
        for (float& v : data) v = 12.0f;
        int told = 0;
        const int n = t->patch(key, 3, data, sizeof data, [&](uint32_t, float, float) { told++; });
        for (unsigned i = 0; i < 100; i++) {
            const float want = key == radius && i == 75 ? 48.0f : key == fade && (i == 46 || i == 47) ? 3.0f : 12.0f;
            assert(data[i] == want);
        }
        assert(n == told && n == (key == radius ? 1 : key == fade ? 2 : 0));
    }
    // (another buffer, a word past the upload, a value not positive or not finite: left as they are)
    float data[100] = {};
    data[46] = -4.0f, data[47] = 8.0f, data[75] = 8.0f;
    auto never = [](uint32_t, float, float) { assert(false); };
    assert(t->patch(radius, 4, data, sizeof data, never) == 0);
    assert(t->patch(fade, 3, data, 47 * sizeof(float), never) == 0);
    assert(data[46] == -4.0f && data[47] == 8.0f && data[75] == 8.0f);
    data[75] = INFINITY;
    assert(t->patch(radius, 3, data, sizeof data, never) == 0);
}

void two_hooks_on_a_word_both_apply_in_order() {
    const auto t = table({constant(7, 5, 2, 2.0f, 1), constant(7, 5, 2, 3.0f, 1)});
    float data[4] = {1, 1, 1, 1};
    assert(t->patch(7, 5, data, sizeof data, [](uint32_t, float, float) {}) == 2);
    assert(data[2] == 6.0f);
}

void bad_hooks_are_refused_with_a_reason() {
    GameProgramHook nan_bias = hook(GAME_HOOK_PIPELINE, 9);
    nan_bias.bias_constant = NAN;
    const float find[2] = {2.5f, 0.5f};
    // (curves: a value used before it is made, a bool where a float goes, an operation not known, a bool colour)
    const uint32_t early[3][4] = {{GAME_CURVE_ADD, 0, 6, 0}, {GAME_CURVE_IMM, 0, 0, 0}, {GAME_CURVE_IMM, 0, 0, 0}};
    const uint32_t typed[3][4] = {{GAME_CURVE_GT, 0, 1, 0}, {GAME_CURVE_ADD, 5, 0, 0}, {GAME_CURVE_IMM, 0, 0, 0}};
    const uint32_t unknown[3][4] = {{99, 0, 0, 0}, {GAME_CURVE_IMM, 0, 0, 0}, {GAME_CURVE_IMM, 0, 0, 0}};
    const uint32_t bool_out[3][4] = {{GAME_CURVE_IMM, 0, 0, 0}, {GAME_CURVE_IMM, 0, 0, 0}, {GAME_CURVE_LT, 0, 1, 0}};
    const auto bad_curve = [&](const uint32_t (*ops)[4], uint32_t n, uint32_t finds = 2, float w1 = 0.6f) {
        GameProgramHook h = curve(&find[0], finds, &ops[0][0], n);
        h.curve_weights[1] = w1;
        return h;
    };
    const std::vector<GameProgramHook> bad = {
        hook(GAME_HOOK_WATCH, 0),             // no program
        constant(9, 2, 0, 2.0f, 1),           // a driver bank, not a uniform buffer
        constant(9, 19, 0, 2.0f, 1),          // past the 16 uniform buffers
        constant(9, 3, 16384, 2.0f, 1),       // past 64 KiB
        constant(9, 3, 0, 0.0f, 1),           // factor 0
        constant(9, 3, 0, 1e9f, 1),           // factor out of range
        constant(9, 3, 0, 2.0f, 2),           // power neither 1 nor -1
        nan_bias,
        bad_curve(early, 3), bad_curve(typed, 3), bad_curve(unknown, 3), bad_curve(bool_out, 3),
        bad_curve(early, 2),                  // fewer than three operations
        bad_curve(kIdentity, 4, 1),           // one constant to find
        bad_curve(kIdentity, 4, 2, 0.3f),     // two channels' weights the same
        hook(99, 9),                          // unknown kind
        history(0, 0.5f, 0, 0xF),             // no program
        history(9, 0.0f, 0, 0xF),             // weight 0
        history(9, 0.96f, 0, 0xF),            // weight past 0.95
        history(9, NAN, 0, 0xF),              // weight not a number
        history(9, 0.5f, 5, 0xF),             // radius past 4
        history(9, 0.5f, 0, 0),               // no channel
        history(9, 0.5f, 0, 0x10),            // a channel past A
    };
    for (const GameProgramHook& h : bad) assert(program_hooks::refuse(h) != nullptr);
    const auto t = table(bad);
    assert(t->empty());
    assert(t->refused.size() == bad.size());
}

void watched_programs_are_sorted_once() {
    const auto t = table({hook(GAME_HOOK_WATCH, 30), hook(GAME_HOOK_WATCH, 10), hook(GAME_HOOK_WATCH, 30)});
    assert((t->watched == std::vector<uint64_t>{10, 30}));
    assert(t->is_watched(10) && t->is_watched(30) && !t->is_watched(20));
}

void depth_bias_by_program_and_by_shape() {
    GameProgramHook by_prog = hook(GAME_HOOK_PIPELINE, 0xabc);
    by_prog.bias_constant = 3, by_prog.bias_slope = 4;
    GameProgramHook square_small = hook(GAME_HOOK_PIPELINE, 0);   // (the characters' maps: square, depth only, up to 768)
    square_small.by_shape = 1;
    square_small.shape = {0, 1, 1, 0, 768};
    square_small.bias_constant = 250000;
    GameProgramHook replace = hook(GAME_HOOK_PIPELINE, 0xdef);
    replace.bias_replace = 1;   // (no bias at all for it)
    const auto t = table({by_prog, square_small, replace});
    const Targets map512{0, true, 512, 512}, map2048{0, true, 2048, 2048}, scene{1, true, 1920, 1080};
    Bias b{1, 0, 1, true};
    assert(t->bias(0xabc, scene, b));
    assert(b.constant == 4 && b.slope == 5 && b.on);
    b = {};
    assert(t->bias(0x123, map512, b));
    assert(b.constant == 250000 && b.slope == 0 && b.on);
    b = {};
    assert(!t->bias(0x123, map2048, b) && !b.on);
    b = {};
    assert(t->bias(0xabc, map512, b));   // (both: the program's, then the shape's)
    assert(b.constant == 250003 && b.slope == 4);
    b = {5, 1, 5, true};
    assert(t->bias(0xdef, scene, b));
    assert(!b.on && b.constant == 0 && b.slope == 0 && b.clamp == 0);
}

void shape_bias_hooks_leave_programs_to_the_packed_state() {
    GameProgramHook shape = hook(GAME_HOOK_PIPELINE, 0);
    shape.by_shape = 1, shape.shape = {0, 1, 1, 769, 0}, shape.bias_constant = 3;
    assert(!table({shape})->pipelines_by_program);   // (vk_draw.cpp's fast path holds: the shape is in its packed state)
    assert(table({shape, hook(GAME_HOOK_PIPELINE, 0xabc)})->pipelines_by_program);
    // (the Shadows mod's two shapes, the characters' and the sun's past 4096: no map in both)
    GameProgramHook chars = shape, sun = shape;
    chars.shape = {0, 1, 1, 0, 768}, chars.bias_constant = 250000;
    sun.shape = {0, 1, 1, 4097, 0}, sun.bias_constant = 3, sun.bias_slope = 4;
    const auto t = table({chars, sun});
    for (uint32_t side : {256u, 512u, 768u, 769u, 2048u, 4096u, 4097u, 5120u}) {
        Bias b{};
        const bool hit = t->bias(1, {0, true, side, side}, b);
        assert(hit == (side <= 768 || side > 4096));
        if (side <= 768) assert(b.constant == 250000 && b.slope == 0);
        if (side > 4096) assert(b.constant == 3 && b.slope == 4);   // (once: never the characters' too)
    }
    Bias b{};
    assert(!t->bias(1, {1, true, 512, 512}, b));   // (a colour target: no shadow map)
    assert(!t->bias(1, {0, true, 512, 256}, b));   // (not square)
}

void one_history_a_program_with_its_options() {
    const auto t = table({history(0x77, 0.85f, 0, 0x6), history(0x77, 0.5f, 2, 0xF), history(0x88, 0.95f, 4, 0x1)});
    assert(t->histories.size() == 2 && t->refused.size() == 1);
    assert(!t->empty());
    const program_hooks::History* h = t->history(0x77);
    assert(h && h->weight == 0.85f && h->radius == 0 && h->channels == 0x6);   // (the first in the list's order)
    h = t->history(0x88);
    assert(h && h->weight == 0.95f && h->radius == 4 && h->channels == 0x1);
    assert(!t->history(0x99));
}

void shapes_match_field_by_field() {
    GameTargetShape s = any_shape();
    assert(program_hooks::shape_matches(s, {3, false, 10, 20}));
    s.colors = 0;
    assert(!program_hooks::shape_matches(s, {1, true, 10, 10}));
    s = any_shape(), s.depth = 0;
    assert(!program_hooks::shape_matches(s, {0, true, 10, 10}) && program_hooks::shape_matches(s, {0, false, 10, 10}));
    s = any_shape(), s.square = 0;
    assert(!program_hooks::shape_matches(s, {0, true, 10, 10}) && program_hooks::shape_matches(s, {0, true, 10, 11}));
    s = any_shape(), s.min_side = 769;
    assert(!program_hooks::shape_matches(s, {0, true, 768, 768}) && program_hooks::shape_matches(s, {0, true, 769, 769}));
}

void a_curve_takes_the_programs_that_hold_its_constants() {
    const float find[3] = {2.5f, 0.5f, 7.25f};
    const auto t = table({curve(find, 3, &kIdentity[0][0], 4)});
    assert(t->curves.size() == 1 && t->refused.empty() && t->curves_hash != 0);
    const auto& c = *t->curves[0];
    assert(c.find.size() == 3 && c.ops.size() == 16 && c.id == 77 && c.weights[1] == 0.6f);
    // (the code's words at any byte: a program that holds all three, one that lacks one)
    std::vector<uint8_t> code(64, 0);
    std::memcpy(&code[3], &find[0], 4), std::memcpy(&code[21], &find[1], 4), std::memcpy(&code[40], &find[2], 4);
    assert(t->curve_for(program_hooks::Words::of(code.data(), code.size())) == t->curves[0]);
    std::memset(&code[40], 0, 4);
    assert(!t->curve_for(program_hooks::Words::of(code.data(), code.size())));
    assert(!t->curve_for(program_hooks::Words{}));
    // (a copy: the game side's list may go)
    std::vector<uint32_t> ops(&kIdentity[0][0], &kIdentity[0][0] + 16);
    const auto u = table({curve(find, 3, ops.data(), 4)});
    ops[1] = 2;
    assert(u->curves[0]->ops[1] == 3);
    // (the hash: the same curve the same in another list, another curve another; no curve none)
    assert(u->curves[0]->hash == c.hash && u->curves_hash == t->curves_hash);
    const uint32_t other[4][4] = {{GAME_CURVE_ADD, 3, 3, 0}, {GAME_CURVE_MUL, 0, 3, 0}, {GAME_CURVE_MUL, 1, 3, 0},
                                  {GAME_CURVE_MUL, 2, 4, 0}};
    const auto v = table({curve(find, 3, &other[0][0], 4)});
    assert(v->curves[0]->hash != c.hash && v->curves_hash != t->curves_hash);
    assert(table({})->curves_hash == 0);
}

void seen_counts_presents_and_carries_over() {
    program_hooks::Seen s({10, 20});
    int64_t ago[2];
    s.ago(5, ago);
    assert(ago[0] == -1 && ago[1] == -1);
    s.mark(10, 3);
    s.mark(15, 3);   // (not watched: nothing)
    s.ago(5, ago);
    assert(ago[0] == 2 && ago[1] == -1);
    s.mark(20, 5);
    s.ago(5, ago);
    assert(ago[1] == 0);
    program_hooks::Seen next({20, 30});
    next.carry(s);
    next.ago(6, ago);
    assert(ago[0] == 1 && ago[1] == -1);
}

} // namespace

int main() {
    no_list_is_an_empty_table();
    a_constant_word_is_scaled_where_it_is_positive();
    two_hooks_on_a_word_both_apply_in_order();
    bad_hooks_are_refused_with_a_reason();
    watched_programs_are_sorted_once();
    depth_bias_by_program_and_by_shape();
    shapes_match_field_by_field();
    shape_bias_hooks_leave_programs_to_the_packed_state();
    one_history_a_program_with_its_options();
    a_curve_takes_the_programs_that_hold_its_constants();
    seen_counts_presents_and_carries_over();
    return 0;
}
