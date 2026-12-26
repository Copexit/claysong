// (claysong) The mods' screen effects taken from the game side's post-process passes (game/game.h game_post_passes): each
// GAME_PASS_SHADER pass, in the list's order, as the renderer's MkwVkEffect (mod_gfx.h) with its SPIR-V, and each output
// effect (GAME_PASS_OUTPUT_FX: its passes listed together under its id, one entry each) with its passes' SPIR-V, images and
// inputs (the CRT filter's and colour vision's are output effects of their system mods'). A screen effect that samples the
// scene's depth (gfx.effect's inputs: ["depth"]) is read by fx_depth.h. A pass of a kind it does not know is no effect. No Vulkan:
// gpu/vk/vk_effects.cpp takes the list once a present when its generation moved, and tests/test_gfx_effects.py runs it.
#pragma once

#include <cstddef>
#include <cstdint>
#include <algorithm>
#include <cstring>
#include <vector>

#include "../../game/game.h"
#include "fx_depth.h"
#include "mod_gfx.h"

namespace fx_list {

/// The effects' point of a pass's (GamePassPoint), or -1 for one the effects do not know
inline int point_of(uint32_t game_point) {
    switch (game_point) {
    case GAME_PASS_BEFORE_UPSCALE: return MKWVK_FX_BEFORE_UPSCALE;
    case GAME_PASS_AFTER_UPSCALE: return MKWVK_FX_AFTER_UPSCALE;
    case GAME_PASS_OUTPUT: return MKWVK_FX_BEFORE_HUD;
    case GAME_PASS_AFTER_DRAW: return MKWVK_FX_AFTER_DRAW;
    default: return -1;
    }
}

/// One pass of an output effect: its images and inputs, its params block and its SPIR-V (copied)
struct TakenStep {
    GameOutStep out{};
    uint32_t push_bytes = 0;
    uint8_t params[MKWVK_FX_PARAM_BYTES]{};
    std::vector<uint32_t> words;
};

/// One effect of the list: its copy, its SPIR-V (copied: the game side's list goes two generations later), and why it
/// cannot be one (empty: it can; the renderer reports it stopped with that reason). An output effect's (point
/// MKWVK_FX_OUTPUT) passes are its steps, and words is empty
struct Taken {
    MkwVkEffect e{};
    std::vector<uint32_t> words;
    const char* why = nullptr;
    std::vector<TakenStep> steps;
    int hdr = 0;
    int when = GAME_OUT_ALWAYS;   // (an output effect drawn every frame, or by the frame's world)
    float split = -1.0f;          // (its before/after line, 0 to 1 of the width; below 0 none)
    fx_depth::Ask depth;          // (a screen effect at beforeUpscale that samples the scene's depth: fx_depth.h)
};

/// Why pass k of an output effect cannot be drawn (null: it can)
inline const char* step_why(const GamePass& q, uint32_t k, size_t words_cap) {
    const GameOutStep* o = q.out;
    if (!o) return "a pass has no images";
    if (!q.spirv || !q.spirv_words) return "a pass has no SPIR-V";
    if (q.spirv_words > words_cap) return "a pass's SPIR-V is larger than a shader may be";
    if (q.block_len > MKWVK_FX_PARAM_BYTES || (q.block_len && !q.block)) return "a pass's params block is larger than 128 bytes";
    if (o->size > GAME_OUT_SIZE_LINES || o->format > GAME_OUT_RGBA32F) return "a pass asks for an image the renderer does not know";
    if (o->size == GAME_OUT_SIZE_SCALE && !(o->scale > 0.0f && o->scale <= 4.0f)) return "a pass's image is out of scale";
    if (o->size == GAME_OUT_SIZE_LINES && (!o->lines || o->lines > 4320 || !(o->max_scale >= 0.0f && o->max_scale <= 1.0f)))
        return "a pass's image has lines out of range";
    if (!o->ninputs || o->ninputs > GAME_OUT_INPUTS || o->nfills > GAME_OUT_FILLS) return "a pass has too many inputs or fills";
    for (uint32_t i = 0; i < o->ninputs; i++) {
        const GameOutInput& in = o->inputs[i];
        if (in.from > GAME_OUT_FROM_STEP || (in.from == GAME_OUT_FROM_STEP && in.step >= k)) return "a pass samples a pass not before it";
    }
    for (uint32_t i = 0; i < o->nfills; i++) {
        const GameOutFill& f = o->fills[i];
        const uint32_t n = f.what <= GAME_FILL_FINAL_VIEWPORT_SIZE ? 16u : 4u;
        if (!f.what || f.what > GAME_FILL_WORLD_DRAWN || f.offset > q.block_len || q.block_len - f.offset < n)
            return "a pass's renderer params are outside its block";
    }
    return nullptr;
}

/// The shader passes of `l` (null: none), at most MKWVK_FX_MAX, in its order. `words_cap`: the most words a shader may
/// have (fx_spirv.h FX_SPIRV_MAX_WORDS); one past it keeps no words and says why
inline std::vector<Taken> take(const GamePassList* l, size_t words_cap) {
    std::vector<Taken> out;
    for (uint32_t i = 0; l && l->passes && i < l->count && out.size() < MKWVK_FX_MAX; i++) {
        const GamePass& p = l->passes[i];
        if (p.kind == GAME_PASS_OUTPUT_FX && p.id && p.step == 0) {   // (its other passes are taken with its first)
            Taken t;
            t.e.id = p.id;
            t.e.revision = p.revision;
            t.e.point = MKWVK_FX_OUTPUT;
            t.e.on = p.enabled != 0;
            t.hdr = (int)std::min(p.hdr, 2u);   // (1 nits in half floats, 2 in full floats)
            t.when = p.when <= GAME_OUT_NO_WORLD ? (int)p.when : GAME_OUT_ALWAYS;
            t.split = p.split >= 0.0f && p.split <= 1.0f ? p.split : -1.0f;
            if (p.owner) {
                std::strncpy(t.e.mod, p.owner, MKWVK_FX_MOD - 1);
                t.e.mod[MKWVK_FX_MOD - 1] = 0;
            }
            const uint32_t n = p.steps;
            if (p.point != GAME_PASS_PRESENT) t.why = "it asks for a point the renderer does not know";
            else if (!n || n > MKWVK_FX_STEPS) t.why = "it has no passes, or more than 8";
            for (uint32_t k = 0; !t.why && k < n; k++) {
                if (i + k >= l->count) { t.why = "its passes are not all listed"; break; }
                const GamePass& q = l->passes[i + k];
                if (q.id != p.id || q.kind != GAME_PASS_OUTPUT_FX || q.step != k || q.steps != n) {
                    t.why = "its passes are not listed together";
                    break;
                }
                t.why = step_why(q, k, words_cap);
                if (t.why) break;
                TakenStep st;
                st.out = *q.out;
                st.push_bytes = q.block_len;
                if (q.block_len) std::memcpy(st.params, q.block, q.block_len);
                st.words.assign(q.spirv, q.spirv + q.spirv_words);
                t.steps.push_back(std::move(st));
            }
            if (t.why) t.steps.clear();
            out.push_back(std::move(t));
            continue;
        }
        if (p.kind != GAME_PASS_SHADER || !p.id) continue;
        Taken t;
        t.e.id = p.id;
        t.e.revision = p.revision;
        const int point = point_of(p.point);
        t.e.point = point < 0 ? MKWVK_FX_AFTER_UPSCALE : point;
        t.e.on = p.enabled != 0;
        if (p.owner) {
            std::strncpy(t.e.mod, p.owner, MKWVK_FX_MOD - 1);
            t.e.mod[MKWVK_FX_MOD - 1] = 0;
        }
        if (point == MKWVK_FX_AFTER_DRAW) t.e.program = p.program;
        if (point < 0) t.why = "it asks for a point the renderer does not know";
        else if (point == MKWVK_FX_AFTER_DRAW && !p.program) t.why = "it runs after a program's draws and names no program";
        else if (!p.spirv || !p.spirv_words) t.why = "it has no SPIR-V";
        else if (p.spirv_words > words_cap) t.why = "its SPIR-V is larger than a shader may be";
        else if (p.block_len > MKWVK_FX_PARAM_BYTES || (p.block_len && !p.block)) t.why = "its params block is larger than 128 bytes";
        else t.why = fx_depth::ask_of(p, t.depth);
        if (!t.why) {
            t.words.assign(p.spirv, p.spirv + p.spirv_words);
            t.e.push_bytes = p.block_len;
            if (p.block_len) std::memcpy(t.e.params, p.block, p.block_len);
        }
        out.push_back(std::move(t));
    }
    return out;
}

/// Whether the list holds any shader pass or output effect (the effects' work is only for a list that does: the CRT
/// filter's alone is not)
inline bool any_shader(const GamePassList* l) {
    for (uint32_t i = 0; l && l->passes && i < l->count; i++)
        if (l->passes[i].kind == GAME_PASS_SHADER || l->passes[i].kind == GAME_PASS_OUTPUT_FX) return true;
    return false;
}

/// The size of an output effect pass's image for an output of dw x dh (GameOutStep's size, mod_gfx's rules: a share of
/// the output, rounded, at least 1; lines capped at a share of its height (rounded down, at least 1), as wide as its aspect
/// makes them, rounded to the nearest pixel)
struct StepSize { uint32_t w, h; };
inline StepSize step_size(const GameOutStep& o, bool last, uint32_t dw, uint32_t dh) {
    if (last || o.size == GAME_OUT_SIZE_OUTPUT || !dw || !dh) return {dw, dh};
    if (o.size == GAME_OUT_SIZE_SCALE) {
        const auto side = [&](uint32_t n) { return std::max(1u, (uint32_t)((double)n * o.scale + 0.5)); };
        return {side(dw), side(dh)};
    }
    uint32_t h = o.lines;
    if (o.max_scale > 0.0f) h = std::min(h, std::max(1u, (uint32_t)((float)dh * o.max_scale)));
    const uint32_t w = std::max(1u, (uint32_t)(((uint64_t)dw * h + dh / 2) / dh));
    return {w, h};
}

} // namespace fx_list
