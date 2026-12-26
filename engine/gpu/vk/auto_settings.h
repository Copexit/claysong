// The Quality preset "Auto (this PC)": the settings a PC starts with, from what it reports about itself (vk_menu.cpp,
// menu_auto_for_gpu). tests/test_auto_settings.py
//
// One rule table, no list of GPU models: the facts a card reports reliably (its video memory, integrated or not, mesh shaders,
// NVIDIA RTX or AMD RDNA 4 for the upscalers) and the screen's size. How fast the card is, which a model list would only guess,
// is left to the measured tuning in play. Each choice says why, for the log line a bug report carries.
#pragma once
#include <cstdint>
#include <cstdio>
#include <cstring>

namespace auto_settings {

enum Vendor : int { OTHER = 0, NVIDIA = 1, AMD = 2, INTEL = 3 };

struct Hardware {
    int vendor = OTHER;
    bool integrated = false;
    bool handheld = false;      // (a Steam Deck or another handheld PC: its own small screen and a shared memory budget)
    bool mesh_native = true;    // (the card has mesh shaders, by its feature query; false: the fallback, the mesh programs as compute)
    bool mesh_as_compute = false;   // (this run runs them as compute all the same: RX_VK_MESH_SHADERS=compute, or Linux AMD's
                                    // Automatic. The card's tier is its own: not for the choice nor the fingerprint)
    bool rtx = false;           // (an NVIDIA RTX card: DLSS's tensor cores)
    bool rdna4 = false;         // (an AMD RDNA 4 card, an RX 9000 or Radeon AI PRO: FSR 4)
    bool dlss_built = false;    // (the game was built with NVIDIA's DLSS SDK)
    bool fsr4_built = false;    // (with AMD's FSR 4 runtime)
    bool xess_ready = false;    // (Intel's libxess.dll found and loaded: Intel XeSS on the Upscaler row. Only said in the
                                // choice's why, never chosen, and not part of the fingerprint)
    uint32_t vram_mb = 0;
    uint32_t ram_mb = 0;        // (0: not known)
    int threads = 0;            // (0: not known)
    int screen_w = 0, screen_h = 0;   // (the desktop's size in pixels; 0: not known)
    int refresh_hz = 0;
};

// What the profile sets. Indices are the menu's own: the Upscaler (upscaler_rows.h, ur::GAME...) and the Render resolution
// (ur::kPercent's index). Not the Output resolution: it stays a new install's (hos_output_default) or the player's own. host/hos_main.c reads it
// at boot, before the card is known, so a size chosen here only applied at the next start, and a new install's first close of
// the menu asked to restart for it
struct Choice {
    int tier = 0;               // (the preset whose scaling holds: 1 Minimum ... 5 Ultra; VRAM budgets: texture_budget.h)
    int upscaler = 0;
    int resolution = 0;         // (0: the tier's own, as the preset sets it)
    char why[480] = {};
};

// (upscaler_rows.h's, kept here so the rules compile on their own; the test checks they agree)
enum { GAME = 0, DLSS = 1, FSR4 = 4 };
enum { RES_QUALITY = 3, RES_PERFORMANCE = 4, RES_BALANCED = 5, RES_ULTRA_PERFORMANCE = 6 };

// The Render resolution each preset sets (longshot-game engine_rules PRESETS; tests/test_auto_settings.py checks they agree):
// the tier's own, with the game's own upscaler
constexpr int kTierResolution[] = {0, 4, 2, 1, 1, 1};

// The memory tier: the presets' own steps (Minimum 4 GB, Low 6, Balanced 8, High 12, Ultra 16+). High from 11.5 GB: chosen when
// High's 7.5 GB of textures and 2 GB of mirrors left a 10 or 11 GB card (RTX 3080, RX 6700, RTX 2080 Ti) too little for its
// targets and the upscaler, and 12 GB cards report 12,000-12,288 MB. An integrated GPU, a handheld or a card without mesh shaders starts at
// Minimum whatever its memory says: the memory it reports is shared with the system, or the fallback costs the frame more than
// the memory saves. The tier sets the scaling rows only: the VRAM budgets are the card's own (texture_budget.h, mirror_budget.h),
// the sizes these presets gave the cards they were for
inline int tier_of(const Hardware& h) {
    if (h.integrated || h.handheld || !h.mesh_native) return 1;
    const uint32_t mb = h.vram_mb;
    int t = mb <= 4608 ? 1 : mb <= 6656 ? 2 : mb <= 11776 ? 3 : mb <= 13312 ? 4 : 5;
    // (under 12 GB of RAM the game's memory and the copies the driver keeps of its textures leave little: a lower tier's
    // lighter rows, and texture_budget.h's smaller texture budget for such a PC)
    if (h.ram_mb && h.ram_mb < 12288 && t > 2) t = 2;
    return t;
}

inline void add(Choice& c, const char* text) {
    const size_t n = std::strlen(c.why);
    std::snprintf(c.why + n, sizeof c.why - n, "%s%s", n ? "; " : "", text);
}

inline Choice choose(const Hardware& h) {
    Choice c;
    c.tier = tier_of(h);
    char b[160];
    if (h.integrated) add(c, "integrated GPU: Minimum");
    else if (h.handheld) add(c, "handheld: Minimum");
    else if (!h.mesh_native) add(c, "no mesh shaders (the compute fallback): Minimum");
    else {
        std::snprintf(b, sizeof b, "%u MB of video memory: tier %d", (unsigned)h.vram_mb, c.tier);
        add(c, b);
        if (h.ram_mb && h.ram_mb < 12288 && c.tier == 2 && h.vram_mb > 6656) add(c, "under 12 GB of RAM: held at Low");
        if (h.mesh_as_compute) add(c, "mesh shaders run as compute this run (the card has them: its tier all the same)");
    }
    // The upscaler: the one the card has hardware for, else the game's own (on every card, and what the presets were tuned
    // on). At Minimum the game's own at its lowest share is the lightest
    if (c.tier >= 2 && h.rtx && h.dlss_built) {
        c.upscaler = DLSS;
        c.resolution = c.tier == 2 ? RES_PERFORMANCE : c.tier == 3 ? RES_BALANCED : RES_QUALITY;
        add(c, c.tier == 2 ? "NVIDIA RTX: DLSS Performance" : c.tier == 3 ? "NVIDIA RTX: DLSS Balanced" : "NVIDIA RTX: DLSS Quality");
    } else if (c.tier >= 2 && h.rdna4 && h.fsr4_built) {
        c.upscaler = FSR4;
        c.resolution = c.tier == 2 ? RES_PERFORMANCE : c.tier == 3 ? RES_BALANCED : RES_QUALITY;
        add(c, c.tier == 2 ? "AMD RDNA 4: FSR 4 Performance" : c.tier == 3 ? "AMD RDNA 4: FSR 4 Balanced" : "AMD RDNA 4: FSR 4 Quality");
    } else {
        // (Intel XeSS is never chosen here: it runs only with Intel's own DLL beside the game, whose version the player picked,
        // it has not been measured against the game's own network on Intel's GPUs, and the network was what the presets were
        // tuned on. A PC that has it is told it is there)
        add(c, h.rtx && !h.dlss_built ? "the game's own upscaler (this build has no DLSS)"
               : h.rdna4 && !h.fsr4_built ? "the game's own upscaler (this build has no FSR 4)"
               : h.vendor == INTEL && h.xess_ready ? "the game's own upscaler (Intel XeSS is there: choose it in the Upscaler row)"
                                                   : "the game's own upscaler");
    }
    // (an integrated GPU beside 4 threads or fewer: Minimum's 50% was 60-220 ms of GPU time a frame in Forest Village on an
    // i3-1115G4's UHD Graphics (2 cores, 4 threads, 16 GB), 3-5 fps. A third of each side is a ninth of the pixels)
    if (h.integrated && h.threads > 0 && h.threads <= 4) {
        c.resolution = RES_ULTRA_PERFORMANCE;
        add(c, "4 threads or fewer: the game's own at 33%");
    }
    return c;
}

// The hardware's fingerprint (LsCapabilities.auto_fingerprint): the game chooses again when its auto_for setting is another
inline uint64_t fingerprint(const Hardware& h, uint32_t vendor_id, uint32_t device_id) {
    uint64_t f = 1469598103934665603ull;
    const uint64_t parts[] = {vendor_id, device_id, h.vram_mb >> 8, (uint64_t)h.screen_w, (uint64_t)h.screen_h,
                              (uint64_t)h.dlss_built, (uint64_t)h.fsr4_built, (uint64_t)h.mesh_native};
    for (uint64_t p : parts) f = (f ^ p) * 1099511628211ull;
    return f;
}

// Measured in play, for the game's tuning (longshot-game engine_rules auto_tune, which steps the Render resolution): each
// window is the replay's 120 presents (vk_replay.cpp): the GPU's time a frame, the draws a frame and the frame rate. Only
// windows of play count (150 draws a frame or more, as the control bridge's "play"; menus and loading screens draw fewer).
// After kWindows of them, their middle values say (LsRendererStatus.auto_load, game/settings_caps.h LS_LOAD_*):
// - frames missed (under 95% of the cap) and the GPU over 90% of the cap's frame time: OVER, a smaller picture would help
// - frames missed with the GPU under 90% of the cap's frame time and idle for a quarter of the frame shown or more: CPU, the
//   game's threads or the replay hold it, and a smaller picture would not help
// - the cap held and the GPU under 50% of its frame time: ROOM
// - else: HELD
constexpr int kWindows = 8;
enum Load : int { LOAD_NONE = 0, LOAD_OVER = 1, LOAD_CPU = 2, LOAD_ROOM = 3, LOAD_HELD = 4 };
struct Tuning {
    float gpu_ms[kWindows] = {}, fps[kWindows] = {};
    int n = 0;          // (play windows gathered since the last verdict, or since the picture changed)
    float gpu_mid = 0, fps_mid = 0;   // (the middle values the last verdict was made on: for the log)
};
inline float middle(float* v, int n) {   // (the median; sorts v)
    for (int i = 1; i < n; i++)
        for (int j = i; j > 0 && v[j] < v[j - 1]; j--) { const float t = v[j]; v[j] = v[j - 1]; v[j - 1] = t; }
    return n % 2 ? v[n / 2] : (v[n / 2 - 1] + v[n / 2]) / 2;
}
// One window: LOAD_NONE while gathering, else what the windows say. cap_fps: the cap the game runs to (the display's refresh
// when uncapped)
inline Load measure(Tuning& t, float gpu_ms, float draws, float fps, float cap_fps) {
    if (draws < 150 || !(gpu_ms > 0) || !(fps > 0) || !(cap_fps > 0)) return LOAD_NONE;
    t.gpu_ms[t.n] = gpu_ms, t.fps[t.n] = fps;
    if (++t.n < kWindows) return LOAD_NONE;
    const float g = middle(t.gpu_ms, t.n), f = middle(t.fps, t.n), budget = 1000.0f / cap_fps;
    t.n = 0, t.gpu_mid = g, t.fps_mid = f;
    const bool missed = f < cap_fps * 0.95f;
    if (missed && g > 0.9f * budget) return LOAD_OVER;
    if (missed && g < 0.9f * budget && g < 0.75f * (1000.0f / f)) return LOAD_CPU;
    if (!missed && g < 0.5f * budget) return LOAD_ROOM;
    return LOAD_HELD;
}

} // namespace auto_settings
