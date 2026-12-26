// (claysong) Script mods' World roots tested against the game's scene depth (vk_world_depth.cpp; the math and the copies' state
// machine are world_depth.h, tests/world_depth_test.cpp). docs/dev/reference/architecture.md, Mod UI in the renderer, rule 5.
//
// The thread that presents publishes the World roots it will draw (vk_ui.cpp); the replay's recording, at the frame's gameplay
// upscale (vk_temporal.cpp temporal_world_depth, where the scene's depth is whole), copies a few depth texels around each
// root's point into a small mapped buffer; a later present reads the copy once the GPU's timeline has passed it, never waiting
// for it. With no World root that asks, world_depth_wanted() is false and nothing here runs: one relaxed load where the
// replay asks.
#pragma once

#include <cstdint>
#include <vector>

#include "vk_loader.h"

namespace mkwvk {

/// A World root to test this frame: its key (vk_ui.cpp's, one a root), its point on the
/// picture (fx, fy: 0 to 1) and its depth along the view (metres, the host's modrt_camera_project), its occlude mode
/// (world_depth::Mode)
struct WorldAnchor {
    uint64_t key;
    float fx, fy, depth;
    uint8_t mode;
};
/// The thread that presents, once a present: the World roots drawn that are tested (none: nothing is copied from then on)
void world_depth_publish(const std::vector<WorldAnchor>& anchors);
/// Any World root asks to be tested (any thread; a relaxed load)
bool world_depth_wanted();
/// The replay's recording, at the frame's gameplay upscale, outside a render pass: copies each published root's taps out of
/// the scene's depth image (GENERAL; img_w x img_h, the scene drawn in its scene_w x scene_h at the top left) with the scene's
/// projection (row major), to be read a frame or more later. Nothing when no root is published, no copy slot is free (the GPU
/// is behind: the frame goes untested), or the image is not one it can copy
void world_depth_record(VkCommandBuffer cmd, VkImage image, VkFormat format, VkImageAspectFlags aspect, VkSampleCountFlagBits samples,
                        uint32_t img_w, uint32_t img_h, uint32_t scene_w, uint32_t scene_h, const float projection[16]);
/// The thread that presents: the newest copy the GPU has done, as each root's share shown (0 to 1) by its key. False when none
/// came in since the last call (the roots keep what they had)
bool world_depth_collect(std::vector<std::pair<uint64_t, float>>& out);

}  // namespace mkwvk
