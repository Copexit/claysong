// (claysong) The headset (docs/dev/reference/headset.md): OpenXR on the renderer's own device and queue. Everything the rest of the
// renderer calls is here. Off unless the Headset row was on at the start: then each call returns at one test, no OpenXR library is
// opened, no thread is started and the instance and the device are made as without it.
#pragma once

#include <atomic>
#include <cstdint>
#include <vector>

#include "vk_loader.h"

namespace mkwvk::headset {

/// The headset's session is there: from start() until it is closed or lost. All the rest of the renderer asks
extern std::atomic<bool> on_flag;
inline bool on() { return __builtin_expect(on_flag.load(std::memory_order_relaxed), 0); }

/// Before vkCreateInstance and before vkCreateDevice: what the runtime asks for, added to want (have: what the PC's Vulkan offers)
void instance_extensions(std::vector<const char*>& want, const std::vector<VkExtensionProperties>& have);
void device_extensions(std::vector<const char*>& want, const std::vector<VkExtensionProperties>& have);
/// The renderer starts (the device's own start-up submits, which take no lock, are done): the session and its thread
void start();
/// The game closes: the session ended, its thread joined
void close();

/// The picture the game presents (in GENERAL); layers: 1, an eye each where it has more
struct Source {
    VkImage image;
    uint32_t w, h, layers;
    const int* crop;
};
/// Copied for the headset, recorded into the frame's own recording, which signals the replay's timeline at value
void present(VkCommandBuffer cmd, const Source& src, uint64_t value);

}  // namespace mkwvk::headset
