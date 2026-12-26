// (claysong) Auto frame generation's Visual FPS target clamping, overload guard, and single-frame hitch suppression
// (vk_framegen.cpp, menu/framegen.cpp). Pure C++ with no Vulkan headers so tests/test_framegen_auto.py compiles it directly.
#pragma once

#include <algorithm>
#include <cstdint>

namespace mkwvk::framegen_auto {

// Visual FPS target stops for the Insert menu's "Visual FPS target" row (the settings' frame_generation_target, menu_framegen_target):
// 0 = Display Hz (monitor refresh), 1 = 60, 2 = 72, 3 = 90, 4 = 120.
inline constexpr int kTargetStops[] = {0, 60, 72, 90, 120};
inline constexpr int kTargetCount = (int)(sizeof kTargetStops / sizeof kTargetStops[0]);

inline int target_fps_of(int choice) {
    return kTargetStops[std::clamp(choice, 0, kTargetCount - 1)];
}

/// Effective Auto slot period (ns): the display's refresh period clamped up to 1 / target_fps when a Visual FPS target
/// is selected (never faster than the display's own refresh). Unknown display refresh counts as 60 Hz.
inline int64_t target_period_ns(int display_refresh_mhz, int target_choice) {
    const int mhz = display_refresh_mhz > 0 ? display_refresh_mhz : 60000;
    const int64_t disp_period = (int64_t)(1000000000000.0 / mhz);
    const int fps = target_fps_of(target_choice);
    if (fps <= 0) return disp_period;
    const int64_t want = 1000000000LL / fps;
    return std::max(disp_period, want);
}

/// Effective maximum total frames per game frame (2 to 4) for Auto under the display's refresh and Visual FPS target.
inline int target_cap(int display_refresh_mhz, int target_choice) {
    const int disp_hz = display_refresh_mhz > 0 ? (display_refresh_mhz + 500) / 1000 : 60;
    const int disp_cap = std::clamp((disp_hz + 29) / 30, 2, 4);
    const int fps = target_fps_of(target_choice);
    if (fps <= 0) return disp_cap;
    const int eff_hz = std::min(disp_hz, fps);
    return std::clamp((eff_hz + 29) / 30, 2, disp_cap);
}

struct AutoInput {
    int64_t span_ns = 0;         // time since previous game frame (now - before)
    int64_t gpu_ns = 0;          // GPU timestamp time retired since previous present
    bool have_gpu_time = false;  // true once GPU timestamps are active
    bool pace_bad = false;       // display thread observed bunched (<2 ms) or severely late Auto presents
    int cap_made = 1;            // upper bound on made frames per game frame (target_cap - 1, 0..3)
    int64_t base_period_ns = 16666667LL;
    bool enabled = true;         // false when RX_VK_FG_AUTO_GUARD=0
    int target_choice = 0;       // Visual FPS target menu choice (0..4); resets state when changed even if cap_made is unchanged
    bool heavy_maker = true;     // true for heavy multi-pass makers (FSR 3.1 FI); false for lightweight Built-in FG
};

struct AutoDecision {
    int max_made = 1;            // allowed made frames for this game frame (0..cap_made)
    int64_t period_ns = 16666667LL;
    bool hitch = false;          // true when this single frame was suppressed due to a spike
};

/// Adaptive overload guard + single-frame hitch suppression for Auto frame generation.
/// Breaks the high-refresh iGPU negative feedback loop (where 2-3 FSR 3.1 FI passes saturate the GPU and drag native
/// FPS down) by stepping max_made down smoothly (3 -> 2 -> 1), keeping clean 2x active under a 30 FPS cap or ~30 FPS
/// play, only dropping 1 -> 0 under sustained severe saturation (< 22 FPS native), and stepping back up conservatively
/// with cooldown and exponential backoff so it never seesaws.
struct AutoGuard {
    static constexpr int64_t kHitchMinNs = 50000000LL;         // 50 ms minimum spike for single-frame hitch suppression
    static constexpr int64_t kGpuHeavyNs = 24000000LL;         // 24 ms GPU time threshold for heavy-maker (FSR 3.1 FI) overload
    static constexpr int64_t kLightGpuHeavyNs = 28000000LL;    // 28 ms GPU time threshold for lightweight Built-in FG overload
    static constexpr int kHeavyOverPct = 72;                   // >= 72% GPU busy for heavy-maker overload
    static constexpr int kLightOverPct = 84;                   // >= 84% GPU busy for lightweight Built-in FG overload
    static constexpr int64_t kGpuHeadroomNs = 18000000LL;      // 18 ms fast-frame ceiling to step up past 1 made frame
    static constexpr int64_t kHeavyStepUpSpareNs = 11000000LL; // >= 11 ms spare budget to step up heavy FSR 3.1 FI under capped play
    static constexpr int64_t kLightStepUpSpareNs = 5000000LL;  // >= 5 ms spare budget to step up lightweight Built-in FG
    static constexpr int kHeavyFastStepUpPct = 55;             // <= 55% GPU busy for fast-frame heavy-maker step-up
    static constexpr int kHeavySpareStepUpPct = 65;            // <= 65% GPU busy with >= 11 ms spare for capped heavy-maker step-up
    static constexpr int kLightFastStepUpPct = 70;             // <= 70% GPU busy for fast-frame Built-in FG step-up
    static constexpr int kLightSpareStepUpPct = 76;            // <= 76% GPU busy with >= 5 ms spare for Built-in FG step-up
    static constexpr int64_t kLowFpsMultiNs = 36000000LL;      // < 27.8 FPS native while making 2+ frames
    static constexpr int64_t kSevereFpsNs = 45454545LL;        // < 22.0 FPS native at 1 made frame
    static constexpr int64_t kRecoverZeroNs = 37000000LL;      // >= 27.0 FPS native to recover 0 -> 1
    static constexpr int kStepDownThreshold = 16;              // ~8 consecutive overloaded frames
    static constexpr int kSevereThreshold = 48;                // ~24 consecutive severely saturated frames
    static constexpr int kSettleFrames = 10;                   // pipeline-lag settle window after stepping down
    static constexpr int kBaseCooldownFrames = 120;            // minimum wait before stepping back up
    static constexpr int kStepUpFrames = 90;                   // consecutive clear headroom frames required to step up
    static constexpr int kQuickDropFrames = 120;               // overload within this many frames after step-up doubles backoff
    static constexpr int kStableResetFrames = 240;             // sustained stability resets backoff to 1
    static constexpr int kMaxConsecutiveHitches = 2;           // 3+ slow frames in a row is a regime change, not a hitch

    bool initialized = false;
    int last_cap = -1;
    int last_target = -1;
    bool last_heavy = true;
    int max_made = 1;
    int64_t smooth_game_ns = 0;
    int64_t smooth_gpu_ns = 0;
    int gpu_samples = 0;
    int overload_score = 0;
    int severe_score = 0;
    int good_streak = 0;
    int settle = 0;
    int cooldown = 0;
    int backoff = 1;
    int frames_since_step_up = 0;
    int consecutive_hitches = 0;
    uint32_t step_downs = 0;
    uint32_t step_ups = 0;
    uint32_t hitches_capped = 0;

    void reset(int cap_made, int target_choice = 0, bool heavy_maker = true) {
        const int cap = std::clamp(cap_made, 0, 3);
        initialized = true;
        last_cap = cap;
        last_target = target_choice;
        last_heavy = heavy_maker;
        max_made = cap;
        smooth_game_ns = 0;
        smooth_gpu_ns = 0;
        gpu_samples = 0;
        overload_score = 0;
        severe_score = 0;
        good_streak = 0;
        settle = 0;
        cooldown = 0;
        backoff = 1;
        frames_since_step_up = 0;
        consecutive_hitches = 0;
    }

    AutoDecision step(const AutoInput& in) {
        const int cap = std::clamp(in.cap_made, 0, 3);
        if (!in.enabled) return {cap, in.base_period_ns, false};

        if (!initialized || cap != last_cap || in.target_choice != last_target || in.heavy_maker != last_heavy) {
            const bool maker_changed = initialized && in.heavy_maker != last_heavy;
            initialized = true;
            max_made = cap;
            overload_score = 0;
            severe_score = 0;
            good_streak = 0;
            settle = 0;
            cooldown = 0;
            backoff = 1;
            frames_since_step_up = 0;
            consecutive_hitches = 0;
            if (maker_changed) {
                smooth_gpu_ns = 0;
                gpu_samples = 0;
                settle = kSettleFrames;
            }
            last_cap = cap;
            last_target = in.target_choice;
            last_heavy = in.heavy_maker;
        }
        max_made = std::clamp(max_made, 0, cap);

        // Single-frame hitch suppression: avoid multi-frame warping across an isolated > 2x spike (> 50 ms) without
        // polluting the smoothed frame time or triggering a false overload step-down. Cap at most 2 consecutive frames
        // so a real regime change (e.g. 60 FPS title screen -> heavy gameplay) adapts smooth_game_ns without locking up.
        const bool spike = smooth_game_ns > 0 && in.span_ns > kHitchMinNs && in.span_ns > smooth_game_ns * 2;
        if (spike) {
            if (consecutive_hitches < kMaxConsecutiveHitches) {
                consecutive_hitches++;
                hitches_capped++;
                good_streak = 0;
                return {0, in.base_period_ns, true};
            }
        } else {
            consecutive_hitches = 0;
        }

        if (in.span_ns > 0) {
            const int64_t span = std::clamp<int64_t>(in.span_ns, 1000000LL, 200000000LL);
            smooth_game_ns = smooth_game_ns ? (smooth_game_ns * 7 + span) / 8 : span;
        }
        if (in.have_gpu_time) {
            const int64_t gpu = std::clamp<int64_t>(in.gpu_ns, 0LL, 200000000LL);
            smooth_gpu_ns = gpu_samples ? (smooth_gpu_ns * 7 + gpu) / 8 : gpu;
            if (gpu_samples < 4) gpu_samples++;
        }
        const bool gpu_ready = in.have_gpu_time && gpu_samples >= 4;

        if (cooldown > 0) cooldown--;
        if (settle > 0) {
            settle--;
            good_streak = 0;
        } else if (smooth_game_ns > 0) {
            bool stepped_down = false;
            if (max_made >= 2) {
                const int64_t heavy_ns = in.heavy_maker ? kGpuHeavyNs : kLightGpuHeavyNs;
                const int over_pct = in.heavy_maker ? kHeavyOverPct : kLightOverPct;
                const bool gpu_over =
                    gpu_ready && smooth_gpu_ns >= heavy_ns && smooth_gpu_ns * 100 >= smooth_game_ns * over_pct;
                const bool fps_over =
                    smooth_game_ns > kLowFpsMultiNs && (!gpu_ready || smooth_gpu_ns * 100 >= smooth_game_ns * over_pct);
                const bool overloaded = in.pace_bad || gpu_over || fps_over;
                if (overloaded) {
                    overload_score += 2;
                    good_streak = 0;
                } else if (overload_score > 0) {
                    overload_score--;
                }
                if (overload_score >= kStepDownThreshold) {
                    max_made--;
                    step_downs++;
                    stepped_down = true;
                }
            } else if (max_made == 1) {
                const bool severe =
                    smooth_game_ns > kSevereFpsNs &&
                    (!gpu_ready || smooth_gpu_ns * 100 >= smooth_game_ns * 80 || in.pace_bad);
                if (severe) {
                    severe_score += 2;
                    good_streak = 0;
                } else if (severe_score > 0) {
                    severe_score--;
                }
                if (severe_score >= kSevereThreshold) {
                    max_made = 0;
                    step_downs++;
                    stepped_down = true;
                }
            }

            if (stepped_down) {
                overload_score = 0;
                severe_score = 0;
                good_streak = 0;
                settle = kSettleFrames;
                if (frames_since_step_up > 0 && frames_since_step_up < kQuickDropFrames)
                    backoff = std::min(backoff * 2, 4);
                cooldown = kBaseCooldownFrames * backoff;
                frames_since_step_up = 0;
            } else if (max_made < cap && cooldown == 0) {
                bool headroom = false;
                if (max_made == 0) {
                    // Recovering from 0 -> 1 allows either recovered native FPS (on uncapped GPU-bound play, GPU busy
                    // ratio stays ~85-95% even at 0 made frames, so gating 0 -> 1 on GPU ratio alone would latch at 0)
                    // or ample GPU headroom under sustained CPU-limited low FPS.
                    headroom = !in.pace_bad &&
                               (smooth_game_ns <= kRecoverZeroNs ||
                                (gpu_ready && smooth_gpu_ns <= kGpuHeadroomNs &&
                                 smooth_gpu_ns * 100 <= smooth_game_ns * 55));
                } else if (gpu_ready) {
                    const int64_t spare_ns = smooth_game_ns - smooth_gpu_ns;
                    const bool fast_ok =
                        smooth_gpu_ns <= kGpuHeadroomNs &&
                        smooth_gpu_ns * 100 <=
                            smooth_game_ns * (in.heavy_maker ? kHeavyFastStepUpPct : kLightFastStepUpPct);
                    const bool spare_ok =
                        spare_ns >= (in.heavy_maker ? kHeavyStepUpSpareNs : kLightStepUpSpareNs) &&
                        smooth_gpu_ns * 100 <=
                            smooth_game_ns * (in.heavy_maker ? kHeavySpareStepUpPct : kLightSpareStepUpPct);
                    headroom = !in.pace_bad && (fast_ok || spare_ok);
                } else {
                    headroom = !in.pace_bad && smooth_game_ns <= 22000000LL;
                }
                if (headroom) {
                    good_streak++;
                    if (good_streak >= kStepUpFrames) {
                        max_made++;
                        step_ups++;
                        good_streak = 0;
                        overload_score = 0;
                        severe_score = 0;
                        frames_since_step_up = 1;
                    }
                } else {
                    good_streak = 0;
                }
            } else {
                good_streak = 0;
            }

            if (frames_since_step_up > 0) {
                frames_since_step_up++;
                if (frames_since_step_up >= kStableResetFrames) {
                    backoff = 1;
                    frames_since_step_up = 0;
                }
            }
        }

        int64_t period_ns = in.base_period_ns;
        if (max_made > 0 && max_made < cap && smooth_game_ns > 0) {
            const int64_t even_period = (smooth_game_ns + max_made) / (max_made + 1);
            period_ns = std::max(period_ns, even_period);
        }
        return {max_made, period_ns, false};
    }
};

/// Enforce at most `max_made` interpolated frames (t <= 0.999f) in the slots returned by auto_slots().
/// When max_made == 0 (severe overload or single-frame hitch), emits the game frame alone.
/// Otherwise, if auto_slots() produced more than max_made interpolated frames without snapping the last slot to the
/// game frame, converts the last kept slot into the game frame (t = 1.0f, at = now).
inline int clamp_auto_made(int n, int max_made, int64_t now, int64_t period, int64_t& slot_next, float* t, int64_t* at) {
    if (max_made <= 0) {
        t[0] = 1.0f;
        at[0] = now;
        slot_next = now + period;
        return 1;
    }
    int made = 0;
    for (int k = 0; k < n; k++)
        if (t[k] <= 0.999f) made++;
    if (made > max_made && n > 0) {
        const int keep = std::min(n, max_made + 1);
        t[keep - 1] = 1.0f;
        at[keep - 1] = now;
        slot_next = now + period;
        return keep;
    }
    return n;
}

} // namespace mkwvk::framegen_auto
