// (claysong) Continuous framegen-aware host Dynamic Resolution Scaling (DRS) for Render resolution = Auto
// (opts.resolution == 0; RX_VK_DRS=0 turns it off and restores the game's own dynamic resolution).
// Pure deterministic controller: no Vulkan, no menu, no file writes. Checked by tests/test_drs.py.
//
// Unlike auto_settings::tune() (one-shot hardware profiler for Auto (this PC)), DRS runs continuously whenever
// Render resolution is Auto (including with Frame Generation and Custom presets) without ever mutating the saved
// opts.resolution == 0 in longshot_options.ini. It measures native game FPS (never FG-multiplied display FPS) and
// total GPU time (including upscaler + FG) against the native target budget:
// - Fast step-down: 3 consecutive ~1 s play windows of GPU overload (>92% budget and native FPS <90% target).
// - CPU-bound guard: never steps down when GPU time is <75% of budget, even if native FPS is below target.
// - Slow conservative step-up (zero seesaw): only after post-step-down cooldown elapses AND 10 consecutive ~1 s
//   play windows of clear GPU headroom (<68% budget and projected next-stop GPU time <85% budget). Not gated on
//   native FPS so CPU-bound runs that stepped down earlier recover resolution cleanly when the GPU has ample headroom.
//   Step-down right after a recent step-up doubles the cooldown (up to kMaxCooldownWindows) to prevent oscillation.
#pragma once

#include <algorithm>
#include <cmath>
#include "upscaler_rows.h"

namespace mkwvk::drs {

constexpr float kMinDraws = 150.0f;
constexpr float kCpuBoundGpuShare = 0.75f;
constexpr float kStepDownGpuShare = 0.92f;
constexpr float kStepDownFpsShare = 0.90f;
constexpr float kStepUpGpuShare = 0.68f;
constexpr float kProjectedStepUpCap = 0.85f;
constexpr int kStepDownWindows = 3;
constexpr int kStepUpWindows = 10;
constexpr int kStepDownCooldownWindows = 10;
constexpr int kMaxCooldownWindows = 40;
constexpr int kMinPercent = 50;
constexpr int kMaxPercent = 100;
constexpr int kMaxStops = upscaler_rows::kValues;

/// Map the `drs_min_scale` option (0 = 33%, 1 = 42%, 2 = 50% default) to a floor percentage.
inline int min_percent_for_option(int option) {
    switch (option) {
    case 0: return 33;
    case 1: return 42;
    case 2: return 50;
    default: return kMinPercent;
    }
}

enum class Action : int { Inactive = 0, Hold = 1, StepDown = 2, StepUp = 3 };

struct Sample {
    float gpu_ms = 0.0f;
    float draws = 0.0f;
    float native_fps = 0.0f;
    int cap_fps = 60;
    int display_hz = 60;
    bool framegen_active = false;
    bool fifo_vsync = false;
    int fg_fixed_mult = 0;      // 0 for Off/Auto; >=2 for fixed FG multiplier (e.g. 2x..8x)
    int upscaler = upscaler_rows::GAME;
    int saved_resolution = 0;   // opts.resolution (DRS runs ONLY when == 0)
    int min_percent = kMinPercent;   // floor percentage from opts.drs_min_scale (50, 42, or 33)
    bool integrated_gpu = false;
    bool enabled = true;        // RX_VK_DRS != 0
};

struct Result {
    Action action = Action::Inactive;
    int old_id = 0;
    int new_id = 0;
    int old_percent = 0;
    int new_percent = 0;
    float budget_ms = 0.0f;
};

struct State {
    int resolution_id = 0;       // runtime DRS stop id (0 = inactive/uninitialized)
    int upscaler = -1;           // upscaler this state is synced to
    int over_windows = 0;        // consecutive GPU-overloaded play windows
    int under_windows = 0;       // consecutive clear-headroom play windows
    int cooldown_windows = 0;    // remaining play windows after step-down before step-up may accumulate
    int last_step_up_age = -1;   // play windows since last step-up (-1 = none)
    int bounce_level = 0;        // doubles cooldown if a step-up quickly bounces back down

    void reset() {
        resolution_id = 0;
        upscaler = -1;
        over_windows = 0;
        under_windows = 0;
        cooldown_windows = 0;
        last_step_up_age = -1;
        bounce_level = 0;
    }
};

/// Ordered ascending render-resolution stop IDs for `upscaler` clamped to [`min_percent`, 100%].
/// Returns 0 for full-scale Native AA modes (DLAA, FSR 4 Native AA, XeSS Native AA) where DRS does not apply.
/// Includes the 42% (5/12, stop ID 7) intermediate stop when `min_percent <= 42` for upscalers that accept arbitrary
/// render scales (FSR 3.1, FSR 4, XeSS, Off); NVIDIA DLSS skips 42% (no NGX mode accepts 5/12) and Game's own stops
/// remain 50%..100%.
inline int stops_for(int upscaler, int out[kMaxStops], int min_percent = kMinPercent) {
    namespace ur = upscaler_rows;
    if (ur::full_scale(upscaler)) return 0;
    const int floor_pct = std::clamp(min_percent, 33, kMaxPercent);
    const int* raw = nullptr;
    int raw_n = 0;
    if (ur::native_of(ur::engine(upscaler)) >= 0) {
        raw = ur::kSlider;
        raw_n = ur::kSliderN;
    } else {
        raw = ur::steps(upscaler, raw_n);
    }
    int n = 0;
    const auto push_stop = [&](int id) {
        if (n >= kMaxStops) return;
        const int pct = ur::percent(id);
        if (pct < floor_pct || pct > kMaxPercent) return;
        for (int j = 0; j < n; j++)
            if (out[j] == id) return;
        out[n++] = id;
    };
    for (int i = 0; i < raw_n; i++) push_stop(raw[i]);
    if (floor_pct <= 42 &&
        (upscaler == ur::GAME || upscaler == ur::SGSR2 ||
         upscaler == ur::FSR3 || upscaler == ur::FSR4 || upscaler == ur::XESS || upscaler == ur::OFF)) {
        push_stop(7);   // 42% (5/12)
    }
    // Sort ascending by percent (lowest scale at index 0, highest at index n - 1).
    for (int i = 1; i < n; i++) {
        const int cur = out[i];
        int j = i;
        while (j > 0 && ur::percent(out[j - 1]) > ur::percent(cur)) {
            out[j] = out[j - 1];
            j--;
        }
        out[j] = cur;
    }
    return n;
}

/// Starting DRS stop for `upscaler`: highest applicable stop on all GPUs (100% for Game's own / FSR 3.1 / Off,
/// 92% for DLSS / FSR 4 / XeSS; 0 for Native AA). Reduced only after sustained measured GPU overload.
inline int initial_stop(int upscaler, bool = false) {
    int stops[kMaxStops];
    const int n = stops_for(upscaler, stops);
#ifdef __ANDROID__
    for (int i = 0; i < n; i++) {
        if (upscaler_rows::percent(stops[i]) == 50) return stops[i];
    }
#endif
    return n > 0 ? stops[n - 1] : 0;
}

/// Native target frame rate (never FG-multiplied): honors positive caps (including > 60 such as 90, 120, 144);
/// when uncapped (0), targets 60 native FPS. Under FIFO V-Sync (`fifo_vsync == true`), clamps to `display_hz`
/// (or `display_hz / fg_fixed_mult` with a fixed frame-generation multiplier, e.g. 30 FPS on 60 Hz @ 2x)
/// so the native budget follows the physical FIFO ceiling without clamping V-Sync-off / Mailbox runs.
inline float target_fps(int cap_fps, int display_hz, bool framegen_active,
                        bool fifo_vsync = false, int fg_fixed_mult = 0) {
    float t = cap_fps > 0 ? (float)cap_fps : 60.0f;
    if (fifo_vsync && display_hz > 0) {
        float hz_cap = (float)display_hz;
        if (framegen_active && fg_fixed_mult >= 2)
            hz_cap = std::max(15.0f, hz_cap / (float)fg_fixed_mult);
        if (hz_cap < t) t = hz_cap;
    }
    return t;
}

inline float target_budget_ms(int cap_fps, int display_hz, bool framegen_active,
                              bool fifo_vsync = false, int fg_fixed_mult = 0) {
    return 1000.0f / target_fps(cap_fps, display_hz, framegen_active, fifo_vsync, fg_fixed_mult);
}

/// Resolve the runtime render-resolution ID without mutating `saved_resolution`.
/// Resets `st` cleanly whenever DRS is disabled, `saved_resolution != 0`, or the upscaler is full-scale Native AA.
inline int effective_resolution(State& st, int saved_resolution, int upscaler, bool integrated_gpu, bool enabled) {
    if (!enabled || saved_resolution != 0 || upscaler_rows::full_scale(upscaler)) {
        st.reset();
        return saved_resolution;
    }
    if (st.upscaler != upscaler || st.resolution_id == 0) {
        st.reset();
        st.upscaler = upscaler;
        st.resolution_id = initial_stop(upscaler, integrated_gpu);
    }
    return st.resolution_id;
}

/// Feed one ~1 s native-present measurement window and return whether DRS held, stepped down, or stepped up.
inline Result update(State& st, const Sample& s) {
    namespace ur = upscaler_rows;
    if (!s.enabled || s.saved_resolution != 0 || ur::full_scale(s.upscaler)) {
        st.reset();
        return {Action::Inactive, s.saved_resolution, s.saved_resolution,
                ur::percent(s.saved_resolution), ur::percent(s.saved_resolution), 0.0f};
    }

    int stops[kMaxStops];
    const int count = stops_for(s.upscaler, stops, s.min_percent);
    if (count <= 0) {
        st.reset();
        return {Action::Inactive, 0, 0, 0, 0, 0.0f};
    }

    if (st.upscaler != s.upscaler || st.resolution_id == 0) {
        st.reset();
        st.upscaler = s.upscaler;
        st.resolution_id = initial_stop(s.upscaler, s.integrated_gpu);
    }

    int idx = -1;
    for (int i = 0; i < count; i++)
        if (stops[i] == st.resolution_id) idx = i;
    if (idx < 0) {
        const int cur_p = ur::percent(st.resolution_id);
        int best = 0, best_d = 1000;
        for (int i = 0; i < count; i++) {
            const int p = ur::percent(stops[i]);
            const int d = p > cur_p ? p - cur_p : cur_p - p;
            if (d < best_d) best = i, best_d = d;
        }
        idx = best;
        st.resolution_id = stops[idx];
    }

    const float target = target_fps(s.cap_fps, s.display_hz, s.framegen_active, s.fifo_vsync, s.fg_fixed_mult);
    const float budget = 1000.0f / target;
    const int cur_id = stops[idx];
    const int cur_pct = ur::percent(cur_id);

    // Pause during menus, loading screens, or invalid timing windows (never consume cooldown or step).
    if (s.draws < kMinDraws || !(s.gpu_ms > 0.0f) || !(s.native_fps > 0.0f) || !std::isfinite(s.gpu_ms) ||
        !std::isfinite(s.native_fps)) {
        st.over_windows = 0;
        st.under_windows = 0;
        return {Action::Hold, cur_id, cur_id, cur_pct, cur_pct, budget};
    }

    if (st.last_step_up_age >= 0 && ++st.last_step_up_age > kStepUpWindows + kStepDownWindows + 2) {
        st.bounce_level = 0;
        st.last_step_up_age = -1;
    }
    const bool cooling = st.cooldown_windows > 0;
    if (cooling) st.cooldown_windows--;

    // CPU-bound guard: if GPU time is below 75% of native budget, never lower resolution even if FPS is below target.
    const bool gpu_low = s.gpu_ms < kCpuBoundGpuShare * budget;
    const bool overloaded = !gpu_low && s.gpu_ms > kStepDownGpuShare * budget && s.native_fps < kStepDownFpsShare * target;

    if (overloaded) {
        st.under_windows = 0;
        if (idx > 0) {
            if (++st.over_windows >= kStepDownWindows) {
                const int next_id = stops[idx - 1];
                const int next_pct = ur::percent(next_id);
                if (st.last_step_up_age >= 0 && st.last_step_up_age <= kStepUpWindows + kStepDownWindows + 2)
                    st.bounce_level = std::min(st.bounce_level + 1, 2);
                st.resolution_id = next_id;
                st.over_windows = 0;
                st.under_windows = 0;
                st.cooldown_windows = std::min(kMaxCooldownWindows, kStepDownCooldownWindows << st.bounce_level);
                st.last_step_up_age = -1;
                return {Action::StepDown, cur_id, next_id, cur_pct, next_pct, budget};
            }
        } else {
            st.over_windows = 0;
        }
        return {Action::Hold, cur_id, cur_id, cur_pct, cur_pct, budget};
    }

    st.over_windows = 0;

    // Conservative step-up: only after cooldown has elapsed, with clear GPU headroom and projected next-stop GPU time
    // safely inside budget (preventing seesaw on coarse steps like 75% -> 100%). Not gated on native FPS so CPU-bound
    // runs that stepped down earlier recover resolution cleanly when GPU headroom permits.
    if (idx + 1 < count && !cooling) {
        const int next_id = stops[idx + 1];
        const int next_pct = ur::percent(next_id);
        const float scale = (float)next_pct / (float)cur_pct;
        const float projected_gpu = s.gpu_ms * (0.35f + 0.65f * scale * scale);
        const bool clear_headroom = s.gpu_ms < kStepUpGpuShare * budget &&
                                    projected_gpu < kProjectedStepUpCap * budget;
        if (clear_headroom) {
            if (++st.under_windows >= kStepUpWindows) {
                st.resolution_id = next_id;
                st.under_windows = 0;
                st.over_windows = 0;
                st.last_step_up_age = 0;
                return {Action::StepUp, cur_id, next_id, cur_pct, next_pct, budget};
            }
            return {Action::Hold, cur_id, cur_id, cur_pct, cur_pct, budget};
        }
        st.under_windows = 0;
    } else {
        st.under_windows = 0;
    }

    return {Action::Hold, cur_id, cur_id, cur_pct, cur_pct, budget};
}

} // namespace mkwvk::drs
