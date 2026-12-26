// (claysong) The headset's copies of the game's picture (vk_headset_picture.h). The thread that presents records one copy a frame
// into the frame's own recording, through vk_work.h as the rest of it; the headset's thread shows the newest one the GPU has done.
// Neither waits for the other: with no copy free that frame's picture is left out.
#include "vk_headset_picture.h"

#include <algorithm>
#include <atomic>

#include "headset_rules.h"
#include "vk_effects.h"
#include "vk_headset.h"
#include "vk_present_rect.h"

#include "vk_work.h"   // (after the others: the copy goes through the recorder with the frame's other commands)

namespace mkwvk::headset {
namespace {

// (one being read, the newest done, three the GPU has yet to do, and the one being written; made as they are needed)
constexpr int kSlots = 6;

struct Slot {
    VkImage image = VK_NULL_HANDLE;
    VmaAllocation memory = nullptr;
    uint32_t w = 0, h = 0, layers = 0;
};

struct State {
    VkFormat format = VK_FORMAT_UNDEFINED;
    uint32_t max_w = 0, max_h = 0;
    Slot slots[kSlots];          // (the presenting thread's; the headset's reads the one in reading)
    std::atomic<bool> wanted{false}, any{false};
    std::mutex mu;               // (a leaf: values and reading)
    uint64_t values[kSlots]{};
    int reading = -1;
};
State& st() {
    static State& s = *new State;   // (never destroyed: the headset's thread may still ask at exit)
    return s;
}

void barrier(VkCommandBuffer cmd, VkImage image, VkImageLayout from, VkImageLayout to) {
    const VkImageMemoryBarrier2 b = layout_change(image, from, to);
    VkDependencyInfo d{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    d.imageMemoryBarrierCount = 1, d.pImageMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &d);
}

/// A slot's image at this size (the slot is free: nothing recorded or submitted uses the one it has)
bool fit(Slot& sl, VkFormat format, uint32_t w, uint32_t h, uint32_t layers) {
    if (sl.image && sl.w == w && sl.h == h && sl.layers == layers) return true;
    if (sl.image) destroy_image(sl.image, sl.memory);
    sl = {};
    VkImageCreateInfo ci{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ci.imageType = VK_IMAGE_TYPE_2D;
    ci.format = format;
    ci.extent = {w, h, 1};
    ci.mipLevels = 1, ci.arrayLayers = layers;
    ci.samples = VK_SAMPLE_COUNT_1_BIT;
    ci.usage = VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    if (!create_image(ci, sl.image, sl.memory)) return sl = {}, false;
    sl.w = w, sl.h = h, sl.layers = layers;
    return true;
}

}  // namespace

void picture_setup(VkFormat format, uint32_t max_w, uint32_t max_h) {
    State& s = st();
    s.format = format, s.max_w = max_w, s.max_h = max_h;
}
void picture_wanted(bool yes) { st().wanted.store(yes, std::memory_order_release); }

// doc: docs/dev/reference/headset.md#the-picture
void present(VkCommandBuffer cmd, const Source& src, uint64_t value) {
    State& s = st();
    if (!s.wanted.load(std::memory_order_acquire)) return;   // (and picture_setup's are there)
    const PresentSourceRect from = present_source_rect(src.w, src.h, src.crop);
    if (!from.w || !from.h) return;
    const PresentAspect aspect{host && host->aspect_ratio ? host->aspect_ratio() : 0.0f};
    const PresentRect size = present_rect(src.w, src.h, src.crop, std::min(from.w, s.max_w), std::min(from.h, s.max_h), aspect);
    const uint64_t done = vk_timeline_completed();
    int k;
    {
        std::lock_guard lk(s.mu);
        k = headset_rules::free_slot(s.values, kSlots, done, s.reading);
        if (k < 0) return;
        s.values[k] = 0;
    }
    Slot& sl = s.slots[k];
    const bool same = sl.w == size.w && sl.h == size.h;
    if (!fit(sl, s.format, size.w, size.h, src.layers)) {
        static bool told;
        if (!told) told = true, logf_at(log_warn, "vk: headset: no memory for the game's picture (%ux%u)", size.w, size.h);
        return;
    }
    if (!same && k == 0) logf("vk: headset: the game's picture %ux%u shown at %ux%u", from.w, from.h, size.w, size.h);
    barrier(cmd, sl.image, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
    VkImageBlit b{};
    b.srcSubresource = b.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, src.layers};
    b.srcOffsets[0] = {(int)from.x, (int)from.y, 0};
    b.srcOffsets[1] = {(int)(from.x + from.w), (int)(from.y + from.h), 1};
    b.dstOffsets[1] = {(int)sl.w, (int)sl.h, 1};
    vkCmdBlitImage(cmd, src.image, VK_IMAGE_LAYOUT_GENERAL, sl.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &b, VK_FILTER_LINEAR);
    // (the mods' output effects, Colour vision's and the CRT filter's, run in the window's scaling pass at the window's size:
    // not in this picture, docs/dev/reference/headset.md#the-picture)
    static bool told;
    if (!told && fx_output_on())
        told = true, logf_at(log_warn, "vk: headset: the mods' output effects (Colour vision, the CRT filter) are not in its picture");
    barrier(cmd, sl.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL);
    {
        std::lock_guard lk(s.mu);
        s.values[k] = value;
    }
    s.any.store(true, std::memory_order_release);
}

bool picture_take(uint64_t after, Picture& out) {
    State& s = st();
    if (!s.any.load(std::memory_order_acquire)) return false;   // (and the replay's timeline is made by now)
    const uint64_t done = vk_timeline_completed();
    std::lock_guard lk(s.mu);
    const int k = headset_rules::newest_slot(s.values, kSlots, done);
    if (k < 0 || s.values[k] <= after) return false;
    s.reading = k;
    const Slot& sl = s.slots[k];
    out = {sl.image, sl.w, sl.h, s.values[k]};
    return true;
}
void picture_give() {
    State& s = st();
    std::lock_guard lk(s.mu);
    s.reading = -1;
}

std::unique_lock<QueueMutex> queue_hold() {
    // (RX_VK_RECORDER_PARTS: a picture shown is done on the GPU, so nothing the headset submits needs a part still in the ring)
    const rec::Settled settled;
    return std::unique_lock(dev.present_mu);
}

}  // namespace mkwvk::headset
