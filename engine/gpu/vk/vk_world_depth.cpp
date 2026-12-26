// (claysong) Script mods' World roots tested against the game's scene depth: what it does is vk_world_depth.h; the math and the
// copies' state machine world_depth.h. The rules it keeps: docs/dev/reference/architecture.md, Mod UI in the renderer, rule 5
// (no wait on the GPU: a copy is read only once the timeline has passed it; nothing at all with no World root that asks), and
// Rules for resources and presentation (a CPU read of what the GPU wrote: the copy, a host-read barrier, the timeline, then
// invalidate_mapped).
#include "vk_world_depth.h"

#include <algorithm>
#include <atomic>
#include <cstring>
#include <mutex>

#include "vk_internal.h"
#include "vk_texture.h"   // (full_barrier)
#include "world_depth.h"
#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)

namespace mkwvk {
namespace {
namespace wd = world_depth;

constexpr uint64_t kSlotBytes = (uint64_t)wd::kMaxAnchors * wd::kTaps * wd::kBytes;

struct Slot {   // (what a copy in flight was made for: read with its bytes once the GPU has done it)
    int n = 0;
    uint64_t keys[wd::kMaxAnchors]{};
    float depth[wd::kMaxAnchors]{};
    bool tested[wd::kMaxAnchors]{};   // (off the picture: no taps, shown)
    wd::Model model;
    wd::Format format = wd::kUnknown;
};

struct State {
    std::mutex mu;   // (the anchors, the ring and the slots: the presenting thread and the recording, each a moment)
    std::vector<WorldAnchor> anchors;
    wd::Ring ring;
    Slot slots[wd::kSlots];
    VkBuffer buf = VK_NULL_HANDLE;   // (kSlots x kSlotBytes, mapped; made at the first copy and kept: 10 KB)
    VmaAllocation alloc = nullptr;
    uint8_t* map = nullptr;
    bool failed = false;             // (the buffer could not be made: said once, nothing copied)
    const char* told = nullptr;      // (the last reason a frame went untested, said when it changes)
    std::vector<VkBufferImageCopy> regions;   // (a copy's, kept: kMaxAnchors x kTaps at most)
};
State& st() {
    static State s;
    return s;
}
std::atomic<bool> wanted{false};

wd::Format format_of(VkFormat f) {
    switch (f) {
    case VK_FORMAT_D32_SFLOAT:
    case VK_FORMAT_D32_SFLOAT_S8_UINT: return wd::kD32F;
    case VK_FORMAT_D24_UNORM_S8_UINT:
    case VK_FORMAT_X8_D24_UNORM_PACK32: return wd::kD24;
    case VK_FORMAT_D16_UNORM:
    case VK_FORMAT_D16_UNORM_S8_UINT: return wd::kD16;
    default: return wd::kUnknown;
    }
}

void untested(State& s, const char* why) {   // (s.mu held)
    if (why == s.told) return;
    s.told = why;
    logf("vk: mods' World roots: not tested against the scene's depth this frame (%s); said again when the reason changes", why);
}

// (as vk_replay.cpp capture_host_read_barrier: the copy's writes made visible to the host's reads)
void host_read_barrier(VkCommandBuffer cmd, VkBuffer buffer, VkDeviceSize offset, VkDeviceSize bytes) {
    VkBufferMemoryBarrier2 b{VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER_2};
    b.srcStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
    b.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
    b.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT;
    b.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.buffer = buffer;
    b.offset = offset;
    b.size = bytes;
    VkDependencyInfo d{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    d.bufferMemoryBarrierCount = 1;
    d.pBufferMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &d);
}
}  // namespace

bool world_depth_wanted() { return wanted.load(std::memory_order_relaxed); }

void world_depth_publish(const std::vector<WorldAnchor>& anchors) {
    State& s = st();
    if (anchors.empty() && !wanted.load(std::memory_order_relaxed)) return;   // (none, as before: not even the lock)
    std::lock_guard lk(s.mu);
    s.anchors = anchors;
    if ((int)s.anchors.size() > wd::kMaxAnchors) {   // (the nearest kept: a far label behind a wall matters least)
        std::partial_sort(s.anchors.begin(), s.anchors.begin() + wd::kMaxAnchors, s.anchors.end(),
                          [](const WorldAnchor& a, const WorldAnchor& b) { return a.depth < b.depth; });
        s.anchors.resize(wd::kMaxAnchors);
    }
    wanted.store(!s.anchors.empty(), std::memory_order_relaxed);
    if (s.anchors.empty()) s.ring.clear(), s.told = nullptr;   // (copies in flight are not read: their roots are gone)
}

void world_depth_record(VkCommandBuffer cmd, VkImage image, VkFormat format, VkImageAspectFlags aspect, VkSampleCountFlagBits samples,
                        uint32_t img_w, uint32_t img_h, uint32_t scene_w, uint32_t scene_h, const float projection[16]) {
    if (!wanted.load(std::memory_order_relaxed)) return;
    State& s = st();
    std::lock_guard lk(s.mu);
    if (s.anchors.empty() || s.failed) return;
    const wd::Format f = format_of(format);
    const wd::Model model = wd::model_of(projection);
    if (!image || f == wd::kUnknown || !(aspect & VK_IMAGE_ASPECT_DEPTH_BIT) || samples != VK_SAMPLE_COUNT_1_BIT)
        return untested(s, "the scene's depth is not an image the copy can read");
    if (!model.ok) return untested(s, "the scene's projection is not a perspective one");
    if (!s.buf) {
        void* p = nullptr;
        if (!create_buffer_cached(kSlotBytes * wd::kSlots, VK_BUFFER_USAGE_TRANSFER_DST_BIT, s.buf, s.alloc, &p) || !p) {
            s.failed = true, s.buf = VK_NULL_HANDLE;
            logf("vk: mods' World roots: the depth test's readback buffer could not be made: labels show through walls");
            return;
        }
        s.map = (uint8_t*)p;
    }
    const int slot = s.ring.record(vk_retirement_value());
    if (slot < 0) return untested(s, s.ring.in_flight() ? "every copy is still in flight: the GPU is behind" : "no timeline");
    s.told = nullptr;
    Slot& k = s.slots[slot];
    k.model = model, k.format = f, k.n = (int)s.anchors.size();
    const uint32_t w = std::min(scene_w ? scene_w : img_w, img_w), h = std::min(scene_h ? scene_h : img_h, img_h);
    std::vector<VkBufferImageCopy>& regions = s.regions;
    regions.resize((size_t)k.n * wd::kTaps);
    uint32_t nr = 0;
    for (int i = 0; i < k.n; i++) {
        const WorldAnchor& a = s.anchors[(size_t)i];
        uint32_t at[wd::kTaps][2];
        k.keys[i] = a.key, k.depth[i] = a.depth;
        k.tested[i] = wd::taps(a.fx, a.fy, w, h, at);
        if (!k.tested[i]) continue;
        for (int t = 0; t < wd::kTaps; t++) {
            VkBufferImageCopy& r = regions[nr++];
            r = VkBufferImageCopy{};
            r.bufferOffset = (VkDeviceSize)slot * kSlotBytes + ((VkDeviceSize)i * wd::kTaps + t) * wd::kBytes;
            r.imageSubresource = {VK_IMAGE_ASPECT_DEPTH_BIT, 0, 0, 1};
            r.imageOffset = {(int32_t)at[t][0], (int32_t)at[t][1], 0};
            r.imageExtent = {1, 1, 1};
        }
    }
    if (!nr) return;   // (every root off the picture: the slot is read with nothing tested, all shown)
    full_barrier(cmd, "mods' World roots: the scene's depth, written before");
    vkCmdCopyImageToBuffer(cmd, image, VK_IMAGE_LAYOUT_GENERAL, s.buf, nr, regions.data());
    host_read_barrier(cmd, s.buf, (VkDeviceSize)slot * kSlotBytes, kSlotBytes);
}

bool world_depth_collect(std::vector<std::pair<uint64_t, float>>& out) {
    out.clear();
    if (!wanted.load(std::memory_order_relaxed)) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    const int slot = s.ring.ready(vk_timeline_completed());
    if (slot < 0 || !s.map) return false;
    invalidate_mapped(s.alloc, kSlotBytes * wd::kSlots);
    const Slot& k = s.slots[slot];
    const uint8_t* base = s.map + (size_t)slot * kSlotBytes;
    for (int i = 0; i < k.n; i++)
        out.emplace_back(k.keys[i], k.tested[i] ? wd::visible_share(k.model, k.format, base + (size_t)i * wd::kTaps * wd::kBytes,
                                                                    k.depth[i])
                                                : 1.0f);
    return true;
}

}  // namespace mkwvk
