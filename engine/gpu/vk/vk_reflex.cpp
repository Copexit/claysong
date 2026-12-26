// (claysong) NVIDIA Reflex through VK_NV_low_latency2, without NVIDIA's Streamline (vk_reflex.h).
//
// While the Insert menu's NVIDIA Reflex row (Off / On / On + Boost; RX_VK_REFLEX=0 / 1 / 2 over it) is on, the swapchain is
// made with latency mode on (VkSwapchainLatencyCreateInfoNV) and its sleep mode set from the row; turning the row on or off
// makes the swapchain again (reflex_swapchain_stale, at the next present). Off is the game as without Reflex: no latency
// mode, no markers, no sleep, no present ids, nothing logged. The device's extensions are enabled whenever it has them, so
// the row needs no restart: enabled alone they do nothing, nothing of them is used until the row is on. Each frame the driver gets markers with the
// present's id: the game's simulation start (and input) once the sleep returns, its end and the rendering's submission start
// at the game's present (do_present), the submission's end before the present's submit, and the present's start and end
// around vkQueuePresentKHR. vkLatencySleepNV after the present waits until the driver wants the next frame to start: with
// sleep mode off it returns at once.
//
// What the markers stand for is approximate: the game simulates on its main thread and renders on its presentation thread, and the
// replay records the GPU work as the game submits it; the sleep holds the presentation thread, which the main thread waits for.
// With frame generation on, the game's frames are marked and paced the same way (the sleep and the simulation and submission
// markers belong to the game's frame, at do_present), and its display thread shows each set later, made frames first: a set
// keeps the game frame it was made at (reflex_frame), and its game frame alone is presented with that present id and the
// present markers (reflex_present_frame); made frames get neither. Present ids only go up: one that would not is left off.
// Without Reflex under frame generation its held-back frame adds its whole delay (+12 to +18 ms from input to the screen at
// 4x against frame generation off with Reflex on).
//
// Each queue submit carries the game frame its GPU work belongs to (VkLatencySubmissionPresentIdNV, reflex_submit_id): the
// game's rendering the frame being made, a batch the frame of its first command buffer, a present's copy the frame it shows,
// frame generation's made frames none. Without it the driver guesses the frame of each submit; with frame generation the
// display thread's copies and DLSS-G's work sit between the game's frames, and its "GPU end" of a frame reads hundreds of ms
// against ~21 ms from simulation start to present end. A batch (batch_submits,
// vk_replay.cpp) is tagged with the frame of its first command buffer, read when the batch starts: one that spans two game
// frames counts as the first's, and one begun before the frame's sleep returned goes untagged. An approximation that only
// batching makes, and batching is on by default only with RADV, which has no Reflex.
// With NVIDIA DLSS Frame Generation (vk_dlssg.cpp) NVIDIA Streamline's own Reflex runs instead: the hooks below hand it the
// frame's markers and its sleep.
//
// RX_VK_REFLEX_LOG=1: every 300 frames with Reflex on, the driver's own timings (vkGetLatencyTimingsNV) averaged in the log:
// simulation start to present end, and to the GPU's end of rendering.
#include "vk_reflex.h"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <mutex>

#include "claysong_env.h"
#include "vk_dlssg.h"   // (Streamline's Reflex while DLSS Frame Generation runs)
#include "vk_menu.h"
#include "vk_framegen.h"   // (framegen_on: the cap under FIFO, fifo_min_interval_us)
#include "vk_work.h"   // (last: RX_VK_RECORDER=defer drains before the latency-sleep wait; =thread does not need to, the driver signals it)

namespace mkwvk {

int display_refresh_mhz();   // (vk_main.cpp: the window's display, mHz; 0 when not known)

namespace {

struct Reflex {
    bool have_ext = false, ready = false;
    bool latency_next = false;           // (the swapchain being made has latency mode on: reflex_swapchain_info)
    bool latency = false;                // (the current one has)
    VkPhysicalDevicePresentIdFeaturesKHR present_id{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PRESENT_ID_FEATURES_KHR};
    VkSwapchainLatencyCreateInfoNV latency_info{VK_STRUCTURE_TYPE_SWAPCHAIN_LATENCY_CREATE_INFO_NV};
    PFN_vkSetLatencySleepModeNV set_mode = nullptr;
    PFN_vkLatencySleepNV sleep = nullptr;
    PFN_vkSetLatencyMarkerNV marker = nullptr;
    PFN_vkGetLatencyTimingsNV timings = nullptr;
    VkSwapchainKHR swapchain = VK_NULL_HANDLE;
    uint64_t swapchain_generation = 0;   // (a sleep may finish after this chain was replaced)
    VkSemaphore wake = VK_NULL_HANDLE;   // (timeline: the sleep's end)
    uint64_t wake_value = 0;
    uint64_t id = 1;                     // (the frame's present id)
    int mode = -1;                       // (as set on the swapchain)
    uint32_t interval_us = 0;            // (the minimum frame interval set with it: fifo_min_interval_us)
    bool frame_marked = false;           // (this frame's start markers given: its other markers count)
    VkPresentIdKHR pid{VK_STRUCTURE_TYPE_PRESENT_ID_KHR};
    uint64_t pid_value = 0;              // (the present id the present carries: the frame it shows)
    uint64_t presenting = 0;             // (the frame of the present in progress: its end marker)
    uint64_t last_present_id = 0;        // (present ids only go up)
    std::mutex mu;
};
Reflex& rx() {
    static Reflex r;
    return r;
}

int wanted_mode() {
    static const char* e = getenv("RX_VK_REFLEX");
    return std::clamp(e && *e ? atoi(e) : opts.reflex, 0, 2);
}

/// With r.mu held: the row on, the extension and its feature, and a swapchain made with latency mode. With frame generation
/// too: its presents are told apart by reflex_present_frame. Off while NVIDIA Streamline runs DLSS Frame Generation
/// (vk_dlssg.cpp: its Reflex is Streamline's)
bool on() {
    Reflex& r = rx();
    return r.ready && r.swapchain && r.latency && wanted_mode() > 0 && !dlssg_active();
}

/// A marker for a frame: the one being made (id 0), or the one a present shows
void mark(VkLatencyMarkerNV m, uint64_t id = 0) {
    Reflex& r = rx();
    VkSetLatencyMarkerInfoNV i{VK_STRUCTURE_TYPE_SET_LATENCY_MARKER_INFO_NV};
    i.presentID = id ? id : r.id, i.marker = m;
    r.marker(dev.device, r.swapchain, &i);
}

// doc: docs/dev/reference/architecture.md#frame-generations-presents (rule 6: under FIFO the made frames do not queue)
/// (claysong) Under FIFO (V-Sync On; Auto with DLSS Frame Gen) with a fixed frame generation multiplier, the game's frames
/// no faster than the multiplier's share of refresh - refresh^2/3600: 157 a second at 165 Hz, the rate NVIDIA's own Reflex
/// keeps a G-SYNC display under with V-Sync, RX_VK_FG_FIFO_CAP=1. At the refresh or past it FIFO shows one frame a refresh
/// and the sets queue
/// behind it: at 165 Hz the game frame shows 40-80 ms after its hand-over at 3x, against 15-22 ms at 2x, under the refresh
/// (RX_VK_FG_LATENCY_LOG).
/// 0: no minimum (not FIFO, no fixed multiplier, no frames made lately (DLSS-G paused in the game's menus and movies, which
/// then keep the game's own rate), or the refresh not known). On the game's thread before Reflex's lock: once a second
/// display_refresh_mhz asks Windows
uint32_t fifo_min_interval_us() {
    // (opt-in: on a display of a fixed refresh, frames a little under it leave a refresh without a new frame several
    // times a second (at 165 Hz, 7), and the game cannot tell a G-SYNC or FreeSync display from one. Off: display_main's
    // catch-up alone, vk_framegen.cpp fifo_catch_up)
    static const char* cap_env = getenv("RX_VK_FG_FIFO_CAP");
    if (!cap_env || !*cap_env || env_value_off(cap_env)) return 0;
    const int framegen = framegen_now();   // (the multiplier as it runs: DLSS FG's runtime caps a saved 8x at 6x)
    if (dev.swap_mode != VK_PRESENT_MODE_FIFO_KHR || framegen < 2 || !framegen_on()) return 0;
    const FgMaker made_by = framegen_maker();
    if (made_by == FgMaker::None || made_by == FgMaker::DlssPaused) return 0;
    const int mhz = display_refresh_mhz();
    if (mhz <= 0) return 0;
    const double hz = mhz / 1000.0, most = hz - hz * hz / 3600.0;
    return (uint32_t)std::ceil(1e6 * framegen / most);
}

/// With r.mu held: the sleep mode the menu's row asks for, with that minimum (fifo_min_interval_us, from before the lock)
void apply_mode(uint32_t minimum) {
    Reflex& r = rx();
    const int want = wanted_mode();
    const uint32_t interval = want > 0 ? minimum : 0;
    if (want == r.mode && interval == r.interval_us) return;
    VkLatencySleepModeInfoNV m{VK_STRUCTURE_TYPE_LATENCY_SLEEP_MODE_INFO_NV};
    m.lowLatencyMode = want >= 1, m.lowLatencyBoost = want == 2, m.minimumIntervalUs = interval;
    const VkResult res = r.set_mode(dev.device, r.swapchain, &m);
    if (want != r.mode)
        logf("vk: NVIDIA Reflex: %s%s", want == 0 ? "off" : want == 1 ? "on" : "on + boost",
             res == VK_SUCCESS ? "" : " (the driver refused the sleep mode)");
    if (interval && interval != r.interval_us)
        logf("vk: NVIDIA Reflex: under V-Sync with frame generation, the game's frames at most %.1f a second (%u us apart), so "
             "the made frames stay under the display's refresh", 1e6 / interval, interval);
    else if (!interval && r.interval_us)
        logf("vk: NVIDIA Reflex: no minimum between the game's frames");
    r.mode = want, r.interval_us = interval;
}

void log_timings() {
    static const bool wanted = getenv("RX_VK_REFLEX_LOG") && atoi(getenv("RX_VK_REFLEX_LOG")) > 0;
    Reflex& r = rx();
    if (!wanted || !r.timings || r.id % 300) return;
    VkGetLatencyMarkerInfoNV g{VK_STRUCTURE_TYPE_GET_LATENCY_MARKER_INFO_NV};
    r.timings(dev.device, r.swapchain, &g);
    if (!g.timingCount) return;
    std::vector<VkLatencyTimingsFrameReportNV> t(g.timingCount, {VK_STRUCTURE_TYPE_LATENCY_TIMINGS_FRAME_REPORT_NV});
    g.pTimings = t.data();
    r.timings(dev.device, r.swapchain, &g);
    double sim_present = 0, gpu_end = 0, sim = 0;
    int n = 0;
    for (uint32_t i = 0; i < g.timingCount; i++) {
        const auto& f = t[i];
        if (!f.simStartTimeUs || !f.presentEndTimeUs || f.presentEndTimeUs < f.simStartTimeUs) continue;
        sim_present += (double)(f.presentEndTimeUs - f.simStartTimeUs);
        sim += f.simEndTimeUs > f.simStartTimeUs ? (double)(f.simEndTimeUs - f.simStartTimeUs) : 0.0;
        gpu_end += f.gpuRenderEndTimeUs > f.simStartTimeUs ? (double)(f.gpuRenderEndTimeUs - f.simStartTimeUs) : 0.0;
        n++;
    }
    if (n)
        logf("vk: NVIDIA Reflex (%s): over %d frames, simulation start to present end %.1f ms, to the GPU's end %.1f ms, "
             "simulation %.1f ms", r.mode == 0 ? "off" : r.mode == 1 ? "on" : "on + boost", n, sim_present / n / 1000.0,
             gpu_end / n / 1000.0, sim / n / 1000.0);
}

}  // namespace

void reflex_device_extensions(std::vector<const char*>& want, const std::vector<VkExtensionProperties>& all) {
    static const char* e = getenv("RX_VK_REFLEX");
    if (e && !strcmp(e, "-")) return;   // (RX_VK_REFLEX=-: the extensions not even enabled)
    bool ll = false, pid = false;
    for (const auto& x : all) {
        ll |= !strcmp(x.extensionName, VK_NV_LOW_LATENCY_2_EXTENSION_NAME);
        pid |= !strcmp(x.extensionName, VK_KHR_PRESENT_ID_EXTENSION_NAME);
    }
    if (!ll || !pid) return;
    for (const char* n : {VK_NV_LOW_LATENCY_2_EXTENSION_NAME, VK_KHR_PRESENT_ID_EXTENSION_NAME}) {
        bool listed = false;
        for (const char* w : want) listed |= !strcmp(w, n);
        if (!listed) want.push_back(n);
    }
    rx().have_ext = true;
}

void reflex_device_features(void**& tail) {
    Reflex& r = rx();
    if (!r.have_ext) return;
    *tail = &r.present_id, tail = &r.present_id.pNext;
}

void reflex_device_created() {
    Reflex& r = rx();
    if (!r.have_ext) return;
    if (!r.present_id.presentId) {
        logf("vk: NVIDIA Reflex: the device has no present ids: off");
        return;
    }
    r.set_mode = (PFN_vkSetLatencySleepModeNV)vkGetDeviceProcAddr(dev.device, "vkSetLatencySleepModeNV");
    r.sleep = (PFN_vkLatencySleepNV)vkGetDeviceProcAddr(dev.device, "vkLatencySleepNV");
    r.marker = (PFN_vkSetLatencyMarkerNV)vkGetDeviceProcAddr(dev.device, "vkSetLatencyMarkerNV");
    r.timings = (PFN_vkGetLatencyTimingsNV)vkGetDeviceProcAddr(dev.device, "vkGetLatencyTimingsNV");
    VkSemaphoreTypeCreateInfo tc{VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO};
    tc.semaphoreType = VK_SEMAPHORE_TYPE_TIMELINE;
    VkSemaphoreCreateInfo sc{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    sc.pNext = &tc;
    r.ready = r.set_mode && r.sleep && r.marker && vkCreateSemaphore(dev.device, &sc, nullptr, &r.wake) == VK_SUCCESS;
    logf("vk: NVIDIA Reflex: %s", r.ready ? "available (VK_NV_low_latency2)" : "its functions are missing: off");
}

bool reflex_available() { return rx().ready; }

void reflex_swapchain_info(VkSwapchainCreateInfoKHR& ci) {
    Reflex& r = rx();
    r.latency_next = r.ready && wanted_mode() > 0;
    if (!r.latency_next) return;   // (Off: the swapchain as without Reflex)
    r.latency_info.pNext = ci.pNext;
    r.latency_info.latencyModeEnable = VK_TRUE;
    ci.pNext = &r.latency_info;
}

bool reflex_swapchain_stale() {
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    return r.ready && r.swapchain && r.latency != (wanted_mode() > 0);
}

void reflex_swapchain_created(VkSwapchainKHR swapchain) {
    Reflex& r = rx();
    if (!r.ready) return;
    std::lock_guard lk(r.mu);
    const bool was = r.latency;
    ++r.swapchain_generation;
    r.swapchain = swapchain, r.mode = -1, r.frame_marked = false, r.latency = r.latency_next;
    r.last_present_id = r.presenting = 0;   // (a new swapchain's present ids start again)
    if (r.latency) apply_mode(r.interval_us);   // (the next frame's sleep sets the minimum for this chain)
    else if (was) logf("vk: NVIDIA Reflex: off");
}

void reflex_swapchain_destroyed() {
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    ++r.swapchain_generation;
    r.swapchain = VK_NULL_HANDLE;
    r.latency = false;
    r.frame_marked = false;
    r.mode = -1;
}

// While NVIDIA Streamline runs DLSS Frame Generation (vk_dlssg.cpp) its Reflex takes the frame's markers and its sleep: DLSS
// Frame Generation works only with Streamline's own Reflex, and this file's is off then (on())
void reflex_present_begins() {
    if (dlssg_active()) return dlssg_marker(DLSSG_SIM_END), dlssg_marker(DLSSG_SUBMIT_START);
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    if (!on() || !r.frame_marked) return;
    mark(VK_LATENCY_MARKER_SIMULATION_END_NV);
    mark(VK_LATENCY_MARKER_RENDERSUBMIT_START_NV);
}

thread_local uint64_t reflex_present_frame = kReflexThisFrame;

void reflex_submit_ends() {
    if (dlssg_active()) return dlssg_marker(DLSSG_SUBMIT_END);
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    if (!on() || reflex_present_frame != kReflexThisFrame) return;   // (frame generation's copies: not the game's rendering)
    if (r.frame_marked) mark(VK_LATENCY_MARKER_RENDERSUBMIT_END_NV);
}

uint64_t reflex_frame() {
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    return on() && r.frame_marked ? r.id : 0;
}

void reflex_game_submitted() {
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    if (!on()) return;
    if (r.frame_marked) mark(VK_LATENCY_MARKER_RENDERSUBMIT_END_NV);
}

const void* reflex_submit_id(const void* next, uint64_t frame) {
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    if (!on()) return next;
    uint64_t id = frame;
    if (id == kReflexThisFrame) {   // (the frame being made: its sleep returned and its markers were given)
        if (!r.frame_marked) return next;
        id = r.id;
    }
    if (!id || id <= r.last_present_id) return next;   // (none, or a frame shown already: the driver is told of no new work for it)
    thread_local VkLatencySubmissionPresentIdNV s{VK_STRUCTURE_TYPE_LATENCY_SUBMISSION_PRESENT_ID_NV};
    s.pNext = next, s.presentID = id;
    return &s;
}

const VkPhysicalDevicePresentIdFeaturesKHR* reflex_present_id_features() {
    return rx().have_ext ? &rx().present_id : nullptr;
}
const void* reflex_present_id(const void* next) {
    if (dlssg_active()) return dlssg_marker(DLSSG_PRESENT_START), next;
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    r.presenting = 0;
    if (!on()) return next;
    uint64_t id = reflex_present_frame;
    if (id == kReflexThisFrame) {   // (the frame being made, presented as it is: no frame generation)
        if (!r.frame_marked) return next;
        id = r.id;
    }
    if (!id || id <= r.last_present_id) return next;   // (a made frame; or an id that would not go up: frame generation turned on or off)
    mark(VK_LATENCY_MARKER_PRESENT_START_NV, id);
    r.presenting = r.last_present_id = r.pid_value = id;
    r.pid.pNext = next, r.pid.swapchainCount = 1, r.pid.pPresentIds = &r.pid_value;
    return &r.pid;
}

void reflex_presented() {
    if (dlssg_active()) return dlssg_marker(DLSSG_PRESENT_END);
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    if (!on()) return;
    if (r.presenting) mark(VK_LATENCY_MARKER_PRESENT_END_NV, r.presenting);
    r.presenting = 0;
}

void reflex_present_handed_off() {
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    r.presenting = 0;   // (its end is the presenter thread's: reflex_present_end)
}

void reflex_present_end(uint64_t id) {
    Reflex& r = rx();
    std::lock_guard lk(r.mu);
    if (!on() || !id) return;
    mark(VK_LATENCY_MARKER_PRESENT_END_NV, id);
}

void reflex_sleep() {
    if (dlssg_active()) return dlssg_sleep();
    Reflex& r = rx();
    uint64_t generation, value;
    const uint32_t minimum = fifo_min_interval_us();   // (before the lock: it may ask Windows)
    {
        std::lock_guard lk(r.mu);
        if (!on()) return;
        generation = r.swapchain_generation;
        apply_mode(minimum);   // (the menu's row, or the minimum, may have changed)
        if (r.frame_marked) log_timings(), r.id++;
        VkLatencySleepInfoNV s{VK_STRUCTURE_TYPE_LATENCY_SLEEP_INFO_NV};
        s.signalSemaphore = r.wake, s.value = ++r.wake_value;
        value = s.value;
        if (r.sleep(dev.device, r.swapchain, &s) != VK_SUCCESS) return;
    }
    VkSemaphoreWaitInfo w{VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO};
    w.semaphoreCount = 1, w.pSemaphores = &r.wake, w.pValues = &value;
    {
        const gpu_wait_stats::Exclude pacing;   // (the driver schedules simulation; not completion of GPU resource work)
        const rec::Settled settled;   // (RX_VK_RECORDER_PARTS: the driver signals it, no part of the replay's)
        vkWaitSemaphores(dev.device, &w, 100000000ull);   // (100 ms at most: a driver that never wakes it does not stop the game)
    }
    std::lock_guard lk(r.mu);
    if (!on() || generation != r.swapchain_generation || value != r.wake_value) return;
    mark(VK_LATENCY_MARKER_SIMULATION_START_NV);
    mark(VK_LATENCY_MARKER_INPUT_SAMPLE_NV);
    r.frame_marked = true;
}

} // namespace mkwvk
