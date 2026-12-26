#pragma once

#include "vk_internal.h"

#include <atomic>
#include <string>
#include <vector>

namespace mkwvk {

struct Texture;

namespace reshade {

// Tested only at the gameplay scene boundary. No state is allocated with Off.
extern std::atomic<bool> enabled;
extern std::atomic<bool> needs_tick;
extern std::atomic<bool> depth_requested;

void select(int preset);
void preview_bypass(bool bypass);
// A before/after line, 0 to 1 of the width (below 0: none): left of it the picture as it came, right of it the preset's,
// as an output effect's split (vk_effects.cpp). No pass more: the last copy back skips the left part.
void set_split(float split);
void preview_select(int preset, std::string user_file);
void preview_end(int saved_preset);
void select_user(std::string name);
std::vector<std::string> user_presets();
std::string user_selection();
std::string status();
void tick();
bool record(VkCommandBuffer cmd, Texture* picture, uint32_t level, bool native_hdr);

}  // namespace reshade
}  // namespace mkwvk
