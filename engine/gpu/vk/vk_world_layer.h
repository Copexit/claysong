// (claysong) The mods' world layer in the renderer (claysong/gfx's gfx.world; the Modding API spec's 10.1): the shapes the host
// lists each frame (host/modapi/gfx_world.c, gpu/vk/mod_world.h; MkwVkHost version 45's world_take) drawn inside the scene on the
// gameplay upscale's picture, before the screen effects after it and the game's HUD, each fragment tested against the
// scene's own depth. The math is world_layer.h (tests/world_layer_test.cpp); the rules are
// docs/dev/reference/architecture.md#the-world-layer, the guide for authors docs/modding/world.md.
#pragma once

#include <cstdint>
#include <vector>

#include "mod_world.h"
#include "vk_internal.h"
#include "world_layer.h"   // (world_layer::Label, Atlas)

namespace mkwvk {

struct Texture;

/// Once a present (vk_replay.cpp do_present, beside fx_poll), on the thread that presents: the host's newest list taken when
/// there is one (the one held before given back). With no mod that ever drew in the world: one call of the host's world_take,
/// which is one relaxed load there
void world_layer_poll();
/// Whether the list held, or the labels published, have anything to draw (one relaxed load): the dispatch path and the
/// temporal chain ask only this
bool world_layer_any();
/// The gameplay upscale's picture written (vk_draw.cpp upscale_written, level 0, outside a pass): the list held drawn into it
/// with the scene the temporal chain took this frame (vk_temporal.h temporal_world_scene). True: it recorded commands
/// (pipelines, descriptors and the viewport bound are not the caller's any more)
bool world_layer_run(VkCommandBuffer cmd, Texture* picture);

// ---- World roots drawn in the scene (a <World occlude="depth">, vk_ui.cpp): docs/dev/reference/architecture.md, the world
// layer, rule 7. The thread that presents draws their labels into one atlas (world_layer::Atlas's cells) on the present's command
// buffer (vk_paint.h offscreen), and publishes them; the world layer draws each as a quad of the scene from then on, until the
// next publish. Nothing of it is made before the first such root: world_layer_any() stays one relaxed load ----

/// The labels' atlas, as the thread that presents draws into it
struct WorldLabelAtlas {
    VkImage image = VK_NULL_HANDLE;
    VkImageView view = VK_NULL_HANDLE;   // (the image's format: a colour attachment, and sampled)
    uint32_t w = 0, h = 0;
    uint64_t generation = 0;             // (one more each time it is made: a new one starts UNDEFINED)
    bool srgb = false;                   // (its format is sRGB: sampled as linear colour)
};
/// The thread that presents, inside a frame of the overlays (vk_ui.cpp ui_draw): the atlas, made at the first call
/// (world_layer::Atlas::kW x kH of format: the overlays', vk_paint.h overlay_format) and made again for another format, the
/// one before let go once nothing can use it. False when the world layer cannot draw labels here (the root is then drawn over
/// the picture, tested at its point as "hide"): RX_VK_WORLD=0, no push descriptors, a format it does not take (an HDR window's,
/// a 10-bit one with 2 bits of alpha), or the image could not be made (said once)
bool world_labels_atlas(VkFormat format, WorldLabelAtlas* out);
/// The thread that presents: the labels its present draws into the atlas (their cells and where they stand), for the world
/// layer's draws from now until the next call; none (n 0) draws none. The atlas's generation they were drawn into: labels of
/// another (an atlas let go) are not drawn. Copied: no pointer kept
void world_labels_publish(const world_layer::Label* labels, size_t n, uint64_t generation);
/// The thread that presents: no World root in the scene for a while; the labels and the atlas let go (once the GPU and the
/// presents in flight are done with it), nothing drawn from now on
void world_labels_release();

} // namespace mkwvk
