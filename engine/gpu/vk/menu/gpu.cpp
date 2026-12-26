// The Insert menu's GPU and memory section (#1633): the Graphics tab's last, the rows to change when something is wrong
// or on a card short of memory. GPU device, the graphics card the game runs on: vk_main.cpp pick_device counts the cards
// (gpu_device_names) and vk_menu.cpp menu_set_gpu_count sets the row's top to them and finds the card the options file saved
// (gpu_device_id=, gpu_choice.h). The card names ask the renderer. On the Debug tab's Developer section, ASTC as RGBA8
// (an AMD texture workaround that takes far more video memory).
#include "menu_module.h"

#include "menu/settings_apply.h"   // (#2434: MENU_SETTINGS)
#include "vk_internal.h"   // (gpu_device_names: vk_main.cpp pick_device)

#include <cstdio>
#include <string>

namespace mkwvk {

// (#2434: the GPU device as the run started, a restart's: menu_set_gpu_count finds the card it names. Robust buffers and
// ASTC as RGBA8 are read from the start's snapshot where they are used)
MENU_SETTINGS(gpu_rows, "gpu_device") {
    take_setting(opts.gpu_device, at_start.gpu_device);
}

} // namespace mkwvk
