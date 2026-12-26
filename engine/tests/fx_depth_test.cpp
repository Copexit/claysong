// gpu/vk/fx_depth.h and fx_list.h: the scene's depth for a mod's screen effect at beforeUpscale (gfx.effect's inputs:
// ["depth"]), without a GPU. tests/test_fx_depth.py builds and runs it.
// Binding 1 is the depth only for an effect that asked (the shader's samplers against the pass's ask), a depth pass is
// taken only at beforeUpscale with the picture and the depth as its inputs and its depthModel inside its block, an output
// effect's pass can ask for neither; and the params the renderer fills: depthModel's a and b against projections of the
// game's kind (reversed or not, a far plane or none), the template's linearDepth giving back the distance, the far plane
// and the sky as far, and the share of the depth image the scene fills.
#include "../gpu/vk/fx_list.h"

#include <cmath>
#include <cstdio>
#include <cstring>
#include <initializer_list>
#include <vector>

static int failed = 0;
static void check(bool ok, const char* what) {
    if (!ok) {
        failed++;
        std::printf("FAIL: %s\n", what);
    }
}
static bool near(double a, double b, double eps) { return std::fabs(a - b) <= eps; }

/// A perspective projection as world_depth_test.cpp makes it: row major, NVN's clip depth -1 to 1, w row 0 0 -1 0
static void projection(float n, float f, bool reversed, float p[16]) {
    std::memset(p, 0, 16 * sizeof(float));
    p[0] = 1.0f, p[5] = 1.5f;
    if (f > 0) p[10] = -(f + n) / (f - n), p[11] = -2 * f * n / (f - n);
    else p[10] = -1.0f, p[11] = -2 * n;
    if (reversed) p[10] = -p[10], p[11] = -p[11];
    p[14] = -1.0f;
}

/// The device depth the projection stores for a distance v along the view: (ndc z + 1) / 2
static float stored(const float p[16], float v) {
    const float z = -v, clip_z = p[10] * z + p[11], clip_w = p[14] * z;
    return (clip_z / clip_w + 1.0f) * 0.5f;
}

static const uint32_t kWords[5] = {0x07230203u, 0x00010000u, 0, 8, 0};

static GamePass shader_pass(uint32_t point, const GameOutStep* out, uint32_t block_len) {
    GamePass p{};
    p.id = 7, p.kind = GAME_PASS_SHADER, p.point = point, p.enabled = 1, p.owner = "local/fog";
    p.spirv = kWords, p.spirv_words = 5;
    static uint8_t block[MKWVK_FX_PARAM_BYTES]{};
    p.block = block_len ? block : nullptr, p.block_len = block_len;
    p.out = out;
    return p;
}

static GameOutStep depth_step(uint32_t fill_offset, bool with_fill) {
    GameOutStep o{};
    o.ninputs = 2;
    o.inputs[0].from = GAME_OUT_FROM_PICTURE;
    o.inputs[1].from = GAME_OUT_FROM_DEPTH, o.inputs[1].nearest = 1;
    if (with_fill) o.nfills = 1, o.fills[0].what = GAME_FILL_DEPTH_MODEL, o.fills[0].offset = fill_offset;
    return o;
}

static std::vector<fx_list::Taken> take_one(const GamePass& p) {
    GamePassList l{1, 1, &p};
    return fx_list::take(&l, 1u << 20);
}

int main() {
    // ---- binding 1: the depth for an effect that asked, never for another ----
    check(fx_depth::inputs_ok(1u, false) && fx_depth::inputs_ok(1u, true), "the picture alone is fine either way");
    check(!fx_depth::inputs_ok(3u, false), "binding 1 sampled by an effect that did not ask is refused");
    check(fx_depth::inputs_ok(3u, true) && fx_depth::inputs_ok(2u, true), "binding 1 sampled by one that asked is its depth");
    check(!fx_depth::inputs_ok(5u, true) && !fx_depth::inputs_ok(9u, true), "bindings 2 and 3 never (an output effect's pass only)");

    // ---- a pass's ask, as fx_list takes it ----
    {
        const GamePass plain = shader_pass(GAME_PASS_AFTER_UPSCALE, nullptr, 16);
        const auto t = take_one(plain);
        check(t.size() == 1 && !t[0].why && !t[0].depth.depth && t[0].depth.fill == -1, "a screen effect without out asks nothing");
    }
    {
        const GameOutStep o = depth_step(16, true);
        const auto t = take_one(shader_pass(GAME_PASS_BEFORE_UPSCALE, &o, 32));
        check(t.size() == 1 && !t[0].why && t[0].depth.depth && t[0].depth.fill == 16,
              "a beforeUpscale effect with the depth is taken, its depthModel at its offset");
    }
    {
        const GameOutStep o = depth_step(0, false);
        const auto t = take_one(shader_pass(GAME_PASS_BEFORE_UPSCALE, &o, 0));
        check(t.size() == 1 && !t[0].why && t[0].depth.depth && t[0].depth.fill == -1, "the depth without depthModel is fine");
    }
    for (uint32_t point : {(uint32_t)GAME_PASS_AFTER_UPSCALE, (uint32_t)GAME_PASS_OUTPUT}) {
        const GameOutStep o = depth_step(16, true);
        const auto t = take_one(shader_pass(point, &o, 32));
        check(t.size() == 1 && t[0].why && !t[0].depth.depth, "the depth after the upscale is refused (beforeUpscale only)");
    }
    {
        GameOutStep o = depth_step(16, true);
        o.inputs[1].from = GAME_OUT_FROM_PICTURE;
        check(take_one(shader_pass(GAME_PASS_BEFORE_UPSCALE, &o, 32))[0].why, "binding 1 not the depth is refused");
        o = depth_step(16, true), o.ninputs = 3;
        check(take_one(shader_pass(GAME_PASS_BEFORE_UPSCALE, &o, 32))[0].why, "a third input is refused");
        o = depth_step(20, true);
        check(take_one(shader_pass(GAME_PASS_BEFORE_UPSCALE, &o, 32))[0].why, "a depthModel past the block's end is refused");
        o = depth_step(18, true);
        check(take_one(shader_pass(GAME_PASS_BEFORE_UPSCALE, &o, 48))[0].why, "a depthModel off a float's place is refused");
        o = depth_step(16, true), o.fills[0].what = GAME_FILL_OUTPUT_SIZE;
        check(take_one(shader_pass(GAME_PASS_BEFORE_UPSCALE, &o, 32))[0].why, "another fill is refused");
    }
    {   // (an output effect's pass asks for neither the depth nor depthModel)
        GameOutStep o{};
        o.ninputs = 2, o.inputs[0].from = GAME_OUT_FROM_PREVIOUS, o.inputs[1].from = GAME_OUT_FROM_DEPTH;
        GamePass p{};
        p.id = 9, p.kind = GAME_PASS_OUTPUT_FX, p.point = GAME_PASS_PRESENT, p.steps = 1, p.spirv = kWords, p.spirv_words = 5;
        p.out = &o;
        check(fx_list::step_why(p, 0, 1u << 20) != nullptr, "an output effect's pass sampling the depth is refused");
        o.ninputs = 1, o.nfills = 1, o.fills[0].what = GAME_FILL_DEPTH_MODEL, o.fills[0].offset = 0;
        static uint8_t block[16]{};
        p.block = block, p.block_len = 16;
        check(fx_list::step_why(p, 0, 1u << 20) != nullptr, "an output effect's pass filling depthModel is refused");
    }

    // ---- depthModel and linearDepth ----
    float p[16], m[4];
    for (bool reversed : {false, true})
        for (float f : {1000.0f, 0.0f}) {
            projection(0.1f, f, reversed, p);
            check(fx_depth::model(p, 1280, 720, 1280, 720, m), "a plain perspective projection has a model");
            for (float v : {0.5f, 3.0f, 40.0f, 300.0f}) {
                const float back = fx_depth::linear(m, stored(p, v));
                if (!near(back, v, v * 2e-3)) {
                    std::printf("  reversed %d far %g: %g came back as %g\n", (int)reversed, f, v, back);
                    check(false, "linearDepth gives back the distance a depth was stored at");
                }
            }
            if (f > 0) check(near(fx_depth::linear(m, stored(p, f)), f, f * 0.05) || fx_depth::linear(m, stored(p, f)) >= f * 0.95f,
                             "the far plane reads at the far distance");
            else check(fx_depth::linear(m, reversed ? 0.0f : 1.0f) == fx_depth::kFar, "an infinite far plane's sky reads as far");
        }
    projection(0.1f, 1000.0f, false, p);
    check(fx_depth::model(p, 960, 540, 1920, 1080, m) && m[2] == 0.5f && m[3] == 0.5f,
          "the share of the depth image the scene fills, across and down");
    check(!fx_depth::model(p, 1920, 1080, 960, 540, m), "a scene larger than its depth image is no model");
    check(!fx_depth::model(p, 0, 540, 960, 540, m), "a scene of no size is no model");
    float ortho[16]{};
    ortho[0] = ortho[5] = 1.0f, ortho[10] = -0.01f, ortho[15] = 1.0f;
    check(!fx_depth::model(ortho, 960, 540, 960, 540, m), "an orthographic projection is no model");
    const float bad[4] = {0.5f, 0.0f, 1.0f, 1.0f};
    check(fx_depth::linear(bad, 0.5f) == fx_depth::kFar, "a depth at the model's pole is far, not a division by zero");

    if (failed) return std::printf("%d failed\n", failed), 1;
    std::printf("PASS: fx_depth.h\n");
    return 0;
}
