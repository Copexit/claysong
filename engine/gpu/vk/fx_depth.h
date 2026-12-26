// (claysong) The scene's depth for a mod's screen effect at beforeUpscale (gfx.effect's inputs: ["depth"],
// docs/modding/gfx.md "The scene's depth"): the pieces with no Vulkan in them, so tests/fx_depth_test.cpp runs them.
// vk_effects.cpp binds the depth and fills the params.
//
// An effect that asked is listed by the game side as a GAME_PASS_SHADER pass at GAME_PASS_BEFORE_UPSCALE whose `out` names
// two inputs (the picture at binding 0, GAME_OUT_FROM_DEPTH at binding 1) and at most one fill, GAME_FILL_DEPTH_MODEL. Every
// other screen effect's `out` is null, and its shader may sample binding 0 alone (fx_spirv.h lets a shader declare bindings
// 0 to 3; which it may use is the pass's to say). The depth is the frame's scene depth as the upscalers take it
// (vk_temporal.cpp's camera: the same image World roots are tested against, world_depth.h), at the render size, jittered as
// the picture is; its params are world_depth.h's model of the projection (d = a + b / v) and the share of the depth image
// the scene fills.
//
// Standard library only (and game.h's constants).
#pragma once

#include <cmath>
#include <cstdint>

#include "../../game/game.h"
#include "world_depth.h"

namespace fx_depth {

/// What a screen effect's pass asks of the depth: whether it samples it, and the byte offset of its depthModel (-1 none)
struct Ask {
    bool depth = false;
    int32_t fill = -1;
};

/// A screen effect's pass (GAME_PASS_SHADER) read for the depth into `a`: null when it can be drawn, else why not. A pass
/// with no `out` asks nothing
inline const char* ask_of(const GamePass& p, Ask& a) {
    a = Ask{};
    const GameOutStep* o = p.out;
    if (!o) return nullptr;
    if (p.point != GAME_PASS_BEFORE_UPSCALE) return "it asks for the scene's depth at a point that has none (beforeUpscale only)";
    if (o->ninputs != 2 || o->inputs[0].from != GAME_OUT_FROM_PICTURE || o->inputs[1].from != GAME_OUT_FROM_DEPTH)
        return "its inputs are not the picture and the scene's depth";
    if (o->nfills > 1) return "it asks for params the renderer does not fill for it";
    if (o->nfills == 1) {
        const GameOutFill& f = o->fills[0];
        if (f.what != GAME_FILL_DEPTH_MODEL || f.offset > p.block_len || p.block_len - f.offset < 16 || (f.offset & 3))
            return "its depthModel param is outside its block";
        a.fill = (int32_t)f.offset;
    }
    a.depth = true;
    return nullptr;
}

/// Whether a screen effect's shader samples only what it may: the picture (bit 0), and the depth (bit 1) when it asked
inline bool inputs_ok(uint32_t inputs, bool depth) { return (inputs & ~(depth ? 3u : 1u)) == 0; }

/// depthModel's four floats for the scene's projection (row major, its w row 0 0 -1 0: world_depth::model_of), the scene
/// drawn in scene_w x scene_h at the top left of an img_w x img_h depth image: a and b of d = a + b / v, and the share of
/// the image the scene fills across and down. False (out left alone) for a projection that is not a plain perspective one,
/// or sizes that make no sense
inline bool model(const float projection[16], uint32_t scene_w, uint32_t scene_h, uint32_t img_w, uint32_t img_h, float out[4]) {
    if (!scene_w || !scene_h || scene_w > img_w || scene_h > img_h) return false;
    const world_depth::Model m = world_depth::model_of(projection);
    if (!m.ok) return false;
    out[0] = (float)m.a, out[1] = (float)m.b;
    out[2] = (float)scene_w / (float)img_w, out[3] = (float)scene_h / (float)img_h;
    return std::isfinite(out[0]) && std::isfinite(out[1]);
}

/// The template's linearDepth for one device depth (docs/modding/gfx.md), as the GLSL computes it in floats: the distance
/// along the view, in the game's units (metres); kFar for the far plane, past it, or behind the camera
constexpr float kFar = 1e30f;
inline float linear(const float m[4], float d) {
    const float den = d - m[0];
    const float v = m[1] / den;
    return (std::fabs(den) < 1e-7f || !(v > 0.0f)) ? kFar : v;
}

} // namespace fx_depth
