// (claysong) The game's picture between the thread that presents it and the headset's (vk_headset_picture.cpp), and what the two
// share: vk_headset.cpp records command buffers of its own, outside vk_work.h's recorder.
#pragma once

#include <cstdint>
#include <mutex>

#include "vk_internal.h"

namespace mkwvk::headset {

/// The copies' format, and the most pixels one has: before on()
void picture_setup(VkFormat format, uint32_t max_w, uint32_t max_h);
/// The session runs, or not: pictures are copied only while it does
void picture_wanted(bool yes);

struct Picture {
    VkImage image = VK_NULL_HANDLE;   // (in TRANSFER_SRC_OPTIMAL)
    uint32_t w = 0, h = 0;            // (square pixels)
    uint64_t value = 0;               // (the replay's timeline when it was done: one more for each picture)
};
/// The newest picture the GPU has done, when it is newer than after: not written again until picture_give()
bool picture_take(uint64_t after, Picture& out);
void picture_give();

/// The replay's queue held: for a submit of the headset's, and for each of the runtime's calls that may use the queue
std::unique_lock<QueueMutex> queue_hold();

inline VkImageMemoryBarrier2 layout_change(VkImage image, VkImageLayout from, VkImageLayout to) {
    VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
    b.srcStageMask = b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    b.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT;
    b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    b.oldLayout = from, b.newLayout = to;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = image;
    b.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, VK_REMAINING_ARRAY_LAYERS};
    return b;
}

}  // namespace mkwvk::headset
