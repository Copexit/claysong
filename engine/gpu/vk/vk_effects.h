// (claysong) Script mods' screen effects in the renderer (claysong/gfx's gfx.effect; the Modding API spec's 10.3): each
// effect a mod made is its own GLSL fragment shader, compiled by its author with the pinned glslang
// (docs/modding/gfx.md), checked against the template by the game side and again here (fx_spirv.h), and drawn as a full-screen pass over
// the picture at its point of the gameplay upscale. The game side lists them as GAME_PASS_SHADER passes of game_post_passes
// (game/game.h, MkwVkHost version 55; fx_list.h takes them) and hears back what became of each (game_post_report). The rules
// are docs/dev/reference/architecture.md#screen-effects, the template for authors docs/modding/gfx.md.
#pragma once

#include <cstdint>
#include <string>
#include <vector>

#include "mod_gfx.h"
#include "vk_internal.h"

namespace mkwvk {

struct Texture;

/// Once a present (vk_replay.cpp, beside temporal_idle): the game side's list taken again when it changed (its new shaders
/// checked and their pipelines made), the effects' GPU times read back and judged against the budget, and what became of
/// each told to the game side. With no mod's effect ever listed: one call of game_post_passes, and its generation compared
void fx_poll();
/// Whether any effect is on (a relaxed load): the dispatch path asks only this before anything else of the effects
bool fx_any();
/// Whether an effect that samples the scene's depth is on (a relaxed load; gfx.effect's inputs: ["depth"], fx_depth.h):
/// the scene's camera and depth are kept for it (vk_temporal.cpp temporal_note_scene_draw) as for the upscalers
bool fx_depth_wanted();
/// The effects of `point` (MKWVK_FX_BEFORE_UPSCALE: on the gameplay upscale's input, its square-root encoded scene;
/// MKWVK_FX_AFTER_UPSCALE: on its output, the picture, then those of MKWVK_FX_BEFORE_HUD) recorded over `target` (level 0,
/// one layer, B10G11R11 or RGBA16F, sampled and stored into), outside a pass. view_format: the format the upscale reads the
/// target in (an input kept as RGB9E5 bits is not written back: unsupported there). True: it recorded commands (pipelines,
/// descriptors and viewport bound are not the caller's any more)
bool fx_run(VkCommandBuffer cmd, int point, Texture* target, VkFormat view_format);
/// Whether an effect runs after program key's draws (MKWVK_FX_AFTER_DRAW, gfx.programs.afterDraw): relaxed loads, false at
/// once with none
bool fx_after_any(uint64_t key);
/// The effects after program key's draws recorded over `target`, its first colour target (as fx_run's, after the draw: the
/// pass is ended). True: it recorded commands
bool fx_run_after(VkCommandBuffer cmd, uint64_t key, Texture* target);

/// Whether any output effect is on (a relaxed load): present takes the window's scaling pass's path for them
bool fx_output_on();
/// Whether an output effect of the mod of that id was drawn in the last 3 frames (the Insert menu's palette follows the
/// Colour vision mod's while its effect corrects the picture)
bool fx_output_ran_of(const char* mod);
/// What an output effect's pass is told of the frame at present: its stage (MKWVK_FX_STAGE_SDR, the SDR picture as the
/// display takes it, sRGB-encoded; MKWVK_FX_STAGE_NITS, linear light in nits, Rec. 2020), how the game presents
/// (MKWVK_FX_PRESENT_*), and the Insert menu's HDR paper white and peak (nits)
/// and whether the frame drew the game's 3D world (in the last 3 presents: a pause, the map, a loading screen or a movie
/// draws none)
struct FxOutputFrame {
    int stage = MKWVK_FX_STAGE_SDR;
    int present = MKWVK_FX_PRESENT_SDR;
    float paper_white = 80.0f, peak = 80.0f;
    bool world = true;
};
/// The image the output effects made (the stage's own, in GENERAL; valid until the next fx_output_run of that stage)
struct FxOutputImage {
    VkImage image = VK_NULL_HANDLE;
    VkImageView view = VK_NULL_HANDLE;
};
/// The format of the nits the HDR pass hands the output effects while the game presents so (vk_framegen.cpp framegen_hdr):
/// RGBA32F while a running effect of the nits stage asks for full floats (nitsFormat) on a GPU that is not small, else
/// RGBA16F
VkFormat fx_output_nits_format(int present);
/// Whether any output effect runs at that stage while the game presents so (a relaxed load first: false at once with none).
/// Asked for the SDR picture while the game presents Native HDR, it marks the effects without `hdr` bypassed, saying why
bool fx_output_any(int stage, int present);
/// The output effects of f.stage recorded over `src` (sw x sh, sampled in GENERAL: the finished picture, or the nits the
/// HDR pass made of it) at dw x dh, outside a pass, in their order: true with their last image in `out`, else nothing
/// recorded worth taking (the caller keeps its own picture). The present's threads, one at a time (present_image_mu)
bool fx_output_run(VkCommandBuffer cmd, const FxOutputFrame& f, VkImageView src, uint32_t sw, uint32_t sh, uint32_t dw,
                   uint32_t dh, FxOutputImage* out);

/// One of a mod's effects, for its page in the Mods tab (vk_menu.cpp)
struct FxSummary {
    uint64_t id = 0;
    int point = 0;              // (MKWVK_FX_*)
    bool on = false;            // (the mod's switch: Effect.setEnabled)
    bool player_on = true;      // (the player's switch, fx_player_set)
    int state = MKWVK_FX_WAITING;
    double gpu_ms = 0;          // (its GPU time a frame, averaged; 0 not measured)
    std::string why;            // (why it is stopped or not drawn, "" none)
};
/// The effects the mod of that id has now, in the order they run (the menu's thread)
std::vector<FxSummary> fx_effects_of(const char* mod);
/// The player's switch of effect `id` (the Mods tab, a mod's page): off, it is not drawn, and the mod's Effect.info() says
/// it is not running. For the session: an effect made again is on
void fx_player_set(uint64_t id, bool on);

} // namespace mkwvk
