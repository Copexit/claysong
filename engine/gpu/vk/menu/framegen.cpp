// The Insert menu's frame generation and latency rows (#1633): the Graphics tab's section after Resolution and upscaling.
// Frame generation and who makes the frames (NVIDIA DLSS FG, the built-in one, AMD FSR 3.1: vk_framegen.h, vk_dlss.h), the
// game's frame rate cap, and NVIDIA Reflex and AMD Anti-Lag 2 where they run (vk_reflex.h, vk_antilag.h).
// On the Debug tab, for testing and not a player's choice: Frame pacing, when each made frame is shown (vk_framegen.cpp).
#include "menu_module.h"

#include "framegen_rows.h"

#include <atomic>
#include "menu/framegen.h"
#include "vk_antilag.h"
#include "vk_dlss.h"
#include "vk_dlssg.h"
#include "vk_framegen.h"
#include "vk_fsr3fi.h"
#include "vk_reflex.h"
#include "menu/settings_apply.h"

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <string>

namespace mkwvk {

namespace fgr = framegen_rows;

// (#2704: Anti-Lag 2's choice as the presentation threads read it, vk_antilag.cpp; set from the game's snapshot)
namespace {
std::atomic<int> live_antilag{0};
}

void menu_antilag_changed(int on) { live_antilag.store(on, std::memory_order_relaxed); }
int menu_antilag() { return live_antilag.load(std::memory_order_relaxed); }

/// (claysong) Whether the Frame generation by row offers DLSS FG: where DLSS-G can run in this process as far as is known
/// (vk_dlss.cpp dlss_fg_unavailable). Where it cannot, the row has FSR 3.1 FG (0, the default, and 2 the same) and Built-in
/// FG, and its line at FSR 3.1 FG says why not DLSS FG
bool framegen_by_dlss_offered() { return dlss_fg_unavailable() == FG_SKIP_NONE; }
/// Frame generation by with nothing to choose: RX_VK_DLSS_FG=1 chooses DLSS FG for the run (vk_dlss.cpp dlss_fg_forced)
bool framegen_by_fixed() { return dlss_fg_forced(); }

/// Why frame_generation_multiplier cannot change here now (a text key), nullptr when it can: its row's locked() and the capabilities'
static const char* lock_frame_generation_multiplier() { return fgr::fixed_top(dlss_fg_most()) <= 2 ? "DLSS Frame Generation runs at 2x on this GPU." : nullptr; }

// (the Visual FPS target as Auto frame generation reads it, vk_framegen.cpp: the game's, any thread)
int menu_framegen_target() { return std::clamp(settings_now().frame_generation_target, 0, 4); }
// (#2434: Frame generation from the game's snapshot: Off, Auto, or Fixed at its own multiplier's line, at most what DLSS FG
// makes on this GPU. The renderer holds it while an Output resolution preview is under way: held_now)
MENU_SETTINGS(framegen, "frame_generation", "frame_generation_multiplier") {
    const int v = now.frame_generation < 2 ? now.frame_generation
                                           : std::min(now.frame_generation_multiplier, fgr::fixed_top(dlss_fg_most()));
    take_setting(opts.framegen, v);
}

// (#2434: Frame generation by and NVIDIA Reflex, which the renderer holds (with nothing to choose, an Output resolution
// preview), and AMD Anti-Lag 2 handed to the presentation threads. The Visual FPS target, the frame rate cap and Frame
// pacing are read from the snapshot where they are used)
MENU_SETTINGS(framegen_rows, "frame_generation_by", "nvidia_reflex", "amd_anti-lag_2") {
    take_setting(opts.framegen_by, now.frame_generation_by);
    take_setting(opts.reflex, now.nvidia_reflex);
    menu_antilag_changed(now.amd_anti_lag_2);
}

namespace {
/// (Frame generation's value as a restart compares it at the start, once its row takes a restart: menu_row_takes_restart;
/// -1 it takes none, the default)
std::atomic<int> framegen_restart_start{-1};
} // namespace

bool menu_row_takes_restart(const int* value) {
    // (#2434: the rows are the system mods' and the settings host keeps their restarts: Frame generation's is said through
    // the renderer's status, LS_FG_WAITS_RESTART, while a change waits for it)
    if (value != &opts.framegen) return false;
    framegen_restart_start.store(framegen_restart_value(opts.framegen), std::memory_order_relaxed);
    return true;
}

unsigned framegen_status_bits() {
    // (Frame generation's restart pending: its row's restart_value in the game, framegen_restart_now (none of the queue's
    // while NVIDIA Streamline makes DLSS FG's frames: they follow the row at once), against the start's)
    const int start = framegen_restart_start.load(std::memory_order_relaxed);
    return (dlssg_active() ? LS_FG_STREAMLINE : 0u) | (dlssg_restart_needed() ? LS_FG_STREAMLINE_RESTART : 0u) |
           (dlssg_upscaler_keeps_out() ? LS_FG_UPSCALER_KEEPS_OUT : 0u) |
           (start >= 0 && framegen_restart_now(opts.framegen) != start ? LS_FG_WAITS_RESTART : 0u) |
           (dlssg_through_restart() ? LS_FG_THROUGH_RESTART : 0u) |
           // (Auto by DLSS FG at a fixed multiplier, or why it is the renderer's own: the rows' lines, game/mods/graphics/mod.toml.
           // With a Visual FPS target the target may be what its 2x does not fit, not the display: that line is not said)
           (framegen_running() == 1 && framegen_now() >= 2 ? LS_FG_AUTO_DLSS : 0u) |
           (framegen_auto_dlss_why() == 1 ? (menu_framegen_target() ? 0u : (unsigned)LS_FG_AUTO_NO_FIT)
            : framegen_auto_dlss_why() == 2 ? (unsigned)LS_FG_AUTO_SWITCH : 0u);
}

unsigned framegen_through_row() { return (unsigned)dlssg_through_row(); }

// (#2434: the locks above, by their keys, for the capabilities' locked list apart from the rows)
MENU_LOCK(lock_frame_generation_multiplier, "frame_generation_multiplier")

/// (Frame generation's value as a restart compares it, where the row takes one: 1 at a fixed multiplier, 2x and up, else 0.
/// The replay's queue's global priority follows it at the start with the Debug tab's Game queue priority row at Low and
/// NVIDIA's driver on Windows (device_policy.h replay_queue_priority; never with the row at Off, the default), and the
/// device keeps it: vk_main.cpp create_device makes the row take a restart there (menu_row_takes_restart; the settings host
/// says it from the renderer's status, LS_FG_WAITS_RESTART). Off and Auto run with the same priority, as do 2x to 8x.
/// Turned from one kind to the other, frame generation waits for the restart too (vk_framegen.cpp framegen_hold,
/// framegen_running); a change within a kind runs at once)
int framegen_restart_value(int v) { return v >= 2 ? 1 : 0; }

} // namespace mkwvk
