"""Framegen-aware host Dynamic Resolution Scaling (gpu/vk/drs.h) and FSR 3.1 FI render-size decoupling
(gpu/vk/vk_fsr3fi.cpp), without a GPU or game.

Checks two halves:
1. Host DRS controller (gpu/vk/drs.h) and its menu/replay/switch wiring:
   - sustained GPU overload fast step-down (2-3 consecutive windows, transient spike immunity);
   - slow conservative step-up hysteresis + post-step-down cooldown (zero seesaw across 150+ windows,
     including both fine FSR 3.1 stops and coarse Game's own stops, plus bounce cooldown backoff);
   - CPU-bound guard (never steps down when gpu_ms < 75% of native budget);
   - menu/loading/low-draw pause (draws < 150 neither steps nor consumes cooldown);
   - framegen-active native-FPS budget across 30/40/60/120/uncapped caps and 48/60/120 Hz displays;
   - 50%..100% bounds across Game's own, FSR 3.1, Off, DLSS, FSR 4, XeSS and Native AA (inactive),
     plus top-stop start on both integrated and discrete GPUs (reducing only after sustained overload) and upscaler-change reset;
   - RX_VK_DRS=0 bypass and preservation of saved opts.resolution == 0 (never mutated or saved).
2. FSR 3.1 FI render-size decoupling (cut directly from gpu/vk/vk_fsr3fi.cpp):
   - changing render_width/render_height with unchanged display size and format reallocates ONLY the
     9 render-sized scratch images, keeps all display-sized optical-flow / pyramid / previous-source /
     made images allocated (avoiding ~25+ image teardowns while vk_fsr3_inputs.cpp still signals a
     1-frame reset on render-size change), avoids prepare() resetting g.first_frame/g.in_general/
     g.parity/g.of_frame_index, and transitions/clears only the 9 newly allocated render images;
   - simultaneous render-resize + made_frames growth transitions & clears 9 + new made images;
   - partial make_render_set() allocation failure cleans up all images and marks g.failed cleanly;
   - changing display size or present format rebuilds everything and resets history as before.

    python -I -B tests/test_drs.py --cxx <compiler> --headers <Vulkan-Headers/include>
"""
RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]

DRS_HARNESS = r'''
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <vector>
#include "gpu/vk/drs.h"

namespace ur = mkwvk::upscaler_rows;
namespace drs = mkwvk::drs;

static int checks = 0, failures = 0;
#define CHECK(cond) do { \
    checks++; \
    if (!(cond)) { \
        failures++; \
        std::fprintf(stderr, "FAIL drs line %d: %s\n", __LINE__, #cond); \
    } \
} while (0)

static bool approx(float a, float b, float eps = 0.05f) { return std::fabs(a - b) <= eps; }

static drs::Sample make_sample(float gpu_ms, float draws, float native_fps, int upscaler = ur::FSR3,
                               int cap_fps = 60, int display_hz = 120, bool fg = false,
                               bool integrated = true, int saved_res = 0, bool enabled = true,
                               int min_percent = drs::kMinPercent) {
    drs::Sample s{};
    s.gpu_ms = gpu_ms;
    s.draws = draws;
    s.native_fps = native_fps;
    s.cap_fps = cap_fps;
    s.display_hz = display_hz;
    s.framegen_active = fg;
    s.upscaler = upscaler;
    s.saved_resolution = saved_res;
    s.min_percent = min_percent;
    s.integrated_gpu = integrated;
    s.enabled = enabled;
    return s;
}

static void test_stop_tables_and_bounds() {
    int stops[drs::kMaxStops];

    // Game's own: 50%, 67%, 75%, 100% (4 stops, ascending, floor 50%, ceiling 100%)
    const int gn = drs::stops_for(ur::GAME, stops);
    CHECK(gn == 4);
    CHECK(ur::percent(stops[0]) == 50 && ur::percent(stops[1]) == 67 &&
          ur::percent(stops[2]) == 75 && ur::percent(stops[3]) == 100);

    // FSR 3.1: 50%, 58%, 67%, 75%, 83%, 92%, 100% (7 stops; never 33%)
    const int fn = drs::stops_for(ur::FSR3, stops);
    CHECK(fn == 7);
    const int expect_fsr3[] = {50, 58, 67, 75, 83, 92, 100};
    for (int i = 0; i < 7; i++) CHECK(ur::percent(stops[i]) == expect_fsr3[i]);

    // Off: 50%, 67%, 75%, 100% (4 stops; never 33%)
    const int on = drs::stops_for(ur::OFF, stops);
    CHECK(on == 4);
    CHECK(ur::percent(stops[0]) == 50 && ur::percent(stops[3]) == 100);

    // DLSS / FSR 4 / XeSS: 50%..92% (6 stops; 100% is separate Native AA mode; never 33%)
    for (int u : {(int)ur::DLSS, (int)ur::FSR4, (int)ur::XESS}) {
        const int n = drs::stops_for(u, stops);
        CHECK(n == 6);
        CHECK(ur::percent(stops[0]) == 50 && ur::percent(stops[n - 1]) == 92);
    }

    // Native AA modes: 0 stops (DRS inactive)
    for (int u : {(int)ur::DLAA, (int)ur::FSR4_AA, (int)ur::XESS_AA}) {
        CHECK(drs::stops_for(u, stops) == 0);
        CHECK(drs::initial_stop(u, true) == 0);
        CHECK(drs::initial_stop(u, false) == 0);
    }

    // Initial stop: highest applicable stop on both integrated and discrete GPUs
    CHECK(ur::percent(drs::initial_stop(ur::FSR3, true)) == 100);
    CHECK(ur::percent(drs::initial_stop(ur::FSR3, false)) == 100);
    CHECK(ur::percent(drs::initial_stop(ur::GAME, true)) == 100);
    CHECK(ur::percent(drs::initial_stop(ur::GAME, false)) == 100);
    CHECK(ur::percent(drs::initial_stop(ur::DLSS, true)) == 92);
    CHECK(ur::percent(drs::initial_stop(ur::DLSS, false)) == 92);
    CHECK(ur::percent(drs::initial_stop(ur::FSR4, true)) == 92);
    CHECK(ur::percent(drs::initial_stop(ur::XESS, true)) == 92);
}

static void test_target_budgets_and_framegen() {
    CHECK(approx(drs::target_fps(30, 120, false), 30.0f));
    CHECK(approx(drs::target_budget_ms(30, 120, false), 33.333f));
    CHECK(approx(drs::target_fps(30, 120, true), 30.0f));
    CHECK(approx(drs::target_fps(40, 120, false), 40.0f));
    CHECK(approx(drs::target_budget_ms(40, 120, false), 25.0f));
    CHECK(approx(drs::target_fps(60, 120, false), 60.0f));
    CHECK(approx(drs::target_budget_ms(60, 120, false), 16.667f));
    CHECK(approx(drs::target_fps(60, 120, true), 60.0f));
    // Uncapped (0) defaults to 60 native FPS; positive caps > 60 (90, 120, 144) are honored directly
    CHECK(approx(drs::target_fps(0, 120, false), 60.0f));
    CHECK(approx(drs::target_fps(0, 120, true), 60.0f));
    CHECK(approx(drs::target_fps(90, 120, false), 90.0f));
    CHECK(approx(drs::target_fps(120, 120, false), 120.0f));
    CHECK(approx(drs::target_budget_ms(120, 120, false), 1000.0f / 120.0f));
    CHECK(approx(drs::target_fps(144, 144, true), 144.0f));
    CHECK(approx(drs::target_fps(60, 0, true), 60.0f));
    // V-Sync off / Mailbox (fifo_vsync == false) must NOT clamp target to display_hz
    CHECK(approx(drs::target_fps(0, 48, true, false), 60.0f));
    CHECK(approx(drs::target_fps(90, 60, false, false), 90.0f));
    CHECK(approx(drs::target_fps(120, 60, true, false, 2), 120.0f));
    CHECK(approx(drs::target_fps(60, 60, true, false, 2), 60.0f));
    // FIFO V-Sync (fifo_vsync == true) clamps normal and fixed-FG targets to display_hz / fg_fixed_mult
    CHECK(approx(drs::target_fps(0, 48, true, true), 48.0f));
    CHECK(approx(drs::target_budget_ms(0, 48, true, true), 1000.0f / 48.0f));
    CHECK(approx(drs::target_fps(90, 60, false, true), 60.0f));
    CHECK(approx(drs::target_fps(120, 60, false, true), 60.0f));
    CHECK(approx(drs::target_fps(60, 60, true, true, 2), 30.0f));
    CHECK(approx(drs::target_budget_ms(60, 60, true, true, 2), 33.333f));
    CHECK(approx(drs::target_fps(120, 120, true, true, 2), 60.0f));
    CHECK(approx(drs::target_fps(60, 120, true, true, 2), 60.0f));
    CHECK(approx(drs::target_fps(60, 60, true, true, 0), 60.0f));

    // Active while Frame Generation is enabled (native FPS fed, not multiplied display FPS)
    drs::State st{};
    drs::Result r{};
    // 30 FPS cap + FG active on 120 Hz: budget = 33.33 ms, gpu = 32.0 ms (>92%), native = 25 fps (<90% of 30)
    for (int i = 0; i < drs::kStepDownWindows - 1; i++) {
        r = drs::update(st, make_sample(32.0f, 900.0f, 25.0f, ur::FSR3, 30, 120, true, true));
        CHECK(r.action == drs::Action::Hold);
    }
    r = drs::update(st, make_sample(32.0f, 900.0f, 25.0f, ur::FSR3, 30, 120, true, true));
    CHECK(r.action == drs::Action::StepDown && r.old_percent == 100 && r.new_percent == 92);
    CHECK(approx(r.budget_ms, 33.333f));

    // 120 FPS cap (8.333 ms native budget): discrete GPU steps down at 8.0 ms / 95 fps and recovers at 5.0 ms
    drs::State hi{};
    for (int i = 0; i < drs::kStepDownWindows - 1; i++) {
        r = drs::update(hi, make_sample(8.0f, 1000.0f, 95.0f, ur::FSR3, 120, 120, false, false));
        CHECK(r.action == drs::Action::Hold);
    }
    r = drs::update(hi, make_sample(8.0f, 1000.0f, 95.0f, ur::FSR3, 120, 120, false, false));
    CHECK(r.action == drs::Action::StepDown && r.old_percent == 100 && r.new_percent == 92);
    CHECK(approx(r.budget_ms, 1000.0f / 120.0f));
    bool hi_recovered = false;
    for (int i = 0; i < drs::kStepDownCooldownWindows + drs::kStepUpWindows + 2; i++) {
        r = drs::update(hi, make_sample(5.0f, 1000.0f, 120.0f, ur::FSR3, 120, 120, false, false));
        if (r.action == drs::Action::StepUp && r.new_percent == 100) hi_recovered = true;
    }
    CHECK(hi_recovered && ur::percent(hi.resolution_id) == 100);
}

static void test_overload_stepdown_and_floor() {
    drs::State st{};
    // Discrete GPU starts at 100% on FSR 3.1
    CHECK(ur::percent(drs::effective_resolution(st, 0, ur::FSR3, false, true)) == 100);
    // Transient 2-window spike followed by normal frame must NOT step down
    CHECK(drs::update(st, make_sample(16.0f, 1200.0f, 48.0f, ur::FSR3, 60, 120, false, false)).action == drs::Action::Hold);
    CHECK(drs::update(st, make_sample(16.0f, 1200.0f, 48.0f, ur::FSR3, 60, 120, false, false)).action == drs::Action::Hold);
    CHECK(drs::update(st, make_sample(13.0f, 1200.0f, 60.0f, ur::FSR3, 60, 120, false, false)).action == drs::Action::Hold);
    CHECK(ur::percent(st.resolution_id) == 100);

    // Sustained overload walks all the way down 100 -> 92 -> 83 -> 75 -> 67 -> 58 -> 50 and stops at 50%
    const int expected[] = {92, 83, 75, 67, 58, 50};
    for (int want : expected) {
        drs::Result r{};
        for (int w = 0; w < drs::kStepDownWindows; w++)
            r = drs::update(st, make_sample(16.2f, 1200.0f, 45.0f, ur::FSR3, 60, 120, false, false));
        CHECK(r.action == drs::Action::StepDown && r.new_percent == want);
    }
    // Further overload at 50% floor must hold at 50% (never 33%)
    for (int w = 0; w < 20; w++) {
        const auto r = drs::update(st, make_sample(22.0f, 1200.0f, 35.0f, ur::FSR3, 60, 120, false, false));
        CHECK(r.action == drs::Action::Hold && ur::percent(st.resolution_id) == 50);
    }
}

static void test_cpu_bound_guard() {
    drs::State st{};
    // Native FPS is low (38 < 54), but GPU time is low (10.5 ms = 63% < 75% of 16.67 ms): CPU-bound -> stay sharp!
    for (int w = 0; w < 30; w++) {
        const auto r = drs::update(st, make_sample(10.5f, 1400.0f, 38.0f, ur::FSR3, 60, 120, false, false));
        CHECK(r.action == drs::Action::Hold && ur::percent(st.resolution_id) == 100);
    }
    // iGPU starting at 100% with GPU at 12.0 ms (72% of budget: below 75% CPU-bound guard) holds 100%
    drs::State st2{};
    for (int w = 0; w < 30; w++) {
        const auto r = drs::update(st2, make_sample(12.0f, 1400.0f, 40.0f, ur::FSR3, 60, 120, false, true));
        CHECK(r.action == drs::Action::Hold && ur::percent(st2.resolution_id) == 100);
    }
}

static void test_cpu_bound_recovery() {
    // 1. iGPU in a light scene holds the top stop (100%); after sustained overload drops it to 67%,
    //    CPU-limited 40 FPS play with GPU scaling mildly from 7.5 ms at 67% climbs cleanly to 92% without seesawing.
    {
        drs::State st{};
        for (int w = 0; w < 10; w++) {
            const auto r = drs::update(st, make_sample(7.5f, 1400.0f, 40.0f, ur::FSR3, 60, 120, false, true));
            CHECK(r.action == drs::Action::Hold && ur::percent(st.resolution_id) == 100);
        }
        // Step down 100 -> 92 -> 83 -> 75 -> 67 under sustained GPU overload
        for (int s = 0; s < 4 * drs::kStepDownWindows; s++)
            drs::update(st, make_sample(16.5f, 1400.0f, 45.0f, ur::FSR3, 60, 120, false, true));
        CHECK(ur::percent(st.resolution_id) == 67);
        int downs = 0, ups = 0;
        for (int w = 0; w < 150; w++) {
            const int pct = ur::percent(drs::effective_resolution(st, 0, ur::FSR3, true, true));
            const float scale = (float)pct / 67.0f;
            const float gpu = 3.0f + 4.5f * scale * scale;   // 67% -> 7.5 ms, 75% -> 8.6 ms, 83% -> 9.9 ms, 92% -> 11.5 ms
            const auto r = drs::update(st, make_sample(gpu, 1400.0f, 40.0f, ur::FSR3, 60, 120, false, true));
            if (r.action == drs::Action::StepDown) downs++;
            if (r.action == drs::Action::StepUp) ups++;
        }
        CHECK(downs == 0);
        CHECK(ups == 3);
        CHECK(ur::percent(st.resolution_id) == 92);
    }

    // 2. iGPU dropped to 67% then CPU-limited at 40 FPS with very low GPU time (6.5 ms) recovers all the way to 100%
    {
        drs::State st{};
        for (int s = 0; s < 4 * drs::kStepDownWindows; s++)
            drs::update(st, make_sample(16.5f, 1400.0f, 45.0f, ur::FSR3, 60, 120, false, true));
        CHECK(ur::percent(st.resolution_id) == 67);
        int downs = 0, ups = 0;
        for (int w = 0; w < 80; w++) {
            const auto r = drs::update(st, make_sample(6.5f, 1400.0f, 40.0f, ur::FSR3, 60, 120, false, true));
            if (r.action == drs::Action::StepDown) downs++;
            if (r.action == drs::Action::StepUp) ups++;
        }
        CHECK(downs == 0);
        CHECK(ups == 4);   // 67 -> 75 -> 83 -> 92 -> 100
        CHECK(ur::percent(st.resolution_id) == 100);
    }
}

static void test_low_draw_menu_pause() {
    drs::State st{};
    // Build 2 overloaded play windows, then enter menu (draws < 150) for 10 windows -> no step-down and streak resets
    for (int w = 0; w < drs::kStepDownWindows - 1; w++)
        CHECK(drs::update(st, make_sample(16.5f, 1200.0f, 45.0f, ur::FSR3, 60, 120, false, true)).action == drs::Action::Hold);
    for (int w = 0; w < 10; w++) {
        const auto r = drs::update(st, make_sample(20.0f, 40.0f, 20.0f, ur::FSR3, 60, 120, false, true));
        CHECK(r.action == drs::Action::Hold && ur::percent(st.resolution_id) == 100);
    }
    // Single overloaded window after returning from menu must not immediately step down (streak was reset)
    CHECK(drs::update(st, make_sample(16.5f, 1200.0f, 45.0f, ur::FSR3, 60, 120, false, true)).action == drs::Action::Hold);

    // Low draws with low GPU time must never step up either
    for (int w = 0; w < 30; w++) {
        const auto r = drs::update(st, make_sample(4.0f, 80.0f, 60.0f, ur::FSR3, 60, 120, false, true));
        CHECK(r.action == drs::Action::Hold && ur::percent(st.resolution_id) == 100);
    }
}

static void test_stepup_hysteresis_and_zero_seesaw() {
    // 1. After step-down, must wait full cooldown + kStepUpWindows of clear headroom before stepping up
    drs::State st{};
    for (int w = 0; w < drs::kStepDownWindows; w++)
        drs::update(st, make_sample(16.2f, 1000.0f, 46.0f, ur::FSR3, 60, 120, false, true));
    CHECK(ur::percent(st.resolution_id) == 92);

    // Menu pause during cooldown must NOT consume cooldown
    for (int w = 0; w < 20; w++)
        drs::update(st, make_sample(6.0f, 50.0f, 60.0f, ur::FSR3, 60, 120, false, true));
    CHECK(st.cooldown_windows == drs::kStepDownCooldownWindows);

    // Cooldown windows + (kStepUpWindows - 1) clear headroom windows must all HOLD
    const int wait_total = drs::kStepDownCooldownWindows + drs::kStepUpWindows - 1;
    for (int w = 0; w < wait_total; w++) {
        const auto r = drs::update(st, make_sample(8.5f, 1000.0f, 60.0f, ur::FSR3, 60, 120, false, true));
        CHECK(r.action == drs::Action::Hold && ur::percent(st.resolution_id) == 92);
    }
    // Next window completes step-up back to 100%
    const auto up = drs::update(st, make_sample(8.5f, 1000.0f, 60.0f, ur::FSR3, 60, 120, false, true));
    CHECK(up.action == drs::Action::StepUp && up.old_percent == 92 && up.new_percent == 100);

    // 2. Zero-seesaw closed-loop simulation across 150 windows on FSR 3.1 (GPU load proportional to pixels)
    // Scene costs 16.0 ms at 100% (overloaded, 50 fps), ~14.2 ms at 92% (comfortable, 60 fps)
    {
        drs::State sim{};
        int changes = 0;
        for (int w = 0; w < 150; w++) {
            const int pct = ur::percent(drs::effective_resolution(sim, 0, ur::FSR3, true, true));
            const float scale = (float)pct / 100.0f;
            const float gpu = 4.0f + 12.0f * scale * scale;   // 100% -> 16.0 ms, 92% -> 14.2 ms
            const float fps = gpu > 16.67f ? 1000.0f / gpu : (gpu > 15.5f ? 51.0f : 60.0f);
            const auto r = drs::update(sim, make_sample(gpu, 1200.0f, fps, ur::FSR3, 60, 120, true, true));
            if (r.action == drs::Action::StepDown || r.action == drs::Action::StepUp) changes++;
        }
        CHECK(changes == 1 && ur::percent(sim.resolution_id) == 92);
    }

    // 3. Zero-seesaw closed-loop simulation across 150 windows on coarse Game's own stops (100% <-> 75%)
    // 100% costs 17.5 ms (overloaded, 49 fps); 75% drops to 11.0 ms (66% < 68%!), yet projected 100% is 16.6 ms -> NO SEESAW!
    {
        drs::State sim{};
        int changes = 0;
        for (int w = 0; w < 150; w++) {
            const int pct = ur::percent(drs::effective_resolution(sim, 0, ur::GAME, false, true));
            const float gpu = pct == 100 ? 17.5f : 11.0f;
            const float fps = pct == 100 ? 49.0f : 60.0f;
            const auto r = drs::update(sim, make_sample(gpu, 1200.0f, fps, ur::GAME, 60, 120, false, false));
            if (r.action == drs::Action::StepDown || r.action == drs::Action::StepUp) changes++;
        }
        CHECK(changes == 1 && ur::percent(sim.resolution_id) == 75);
    }

    // 4. Light zone recovery on Game's own: 75% at 8.5 ms (projected 100% = 12.8 ms < 85%) DOES climb back to 100%!
    {
        drs::State sim{};
        for (int w = 0; w < drs::kStepDownWindows; w++)
            drs::update(sim, make_sample(17.5f, 1200.0f, 49.0f, ur::GAME, 60, 120, false, false));
        CHECK(ur::percent(sim.resolution_id) == 75);
        bool climbed = false;
        for (int w = 0; w < drs::kStepDownCooldownWindows + drs::kStepUpWindows + 2; w++) {
            const auto r = drs::update(sim, make_sample(8.5f, 1200.0f, 60.0f, ur::GAME, 60, 120, false, false));
            if (r.action == drs::Action::StepUp && r.new_percent == 100) climbed = true;
        }
        CHECK(climbed && ur::percent(sim.resolution_id) == 100);
    }

    // 5. Bounce cooldown escalation AND decay at the top stop (100%): bounce_level must decay back to 0 and
    //    last_step_up_age must reset to -1 instead of incrementing forever at idx + 1 == count.
    {
        drs::State sim{};
        // Drop 100% -> 75%
        for (int w = 0; w < drs::kStepDownWindows; w++)
            drs::update(sim, make_sample(17.5f, 1200.0f, 48.0f, ur::GAME, 60, 120, false, false));
        CHECK(ur::percent(sim.resolution_id) == 75 && sim.bounce_level == 0);
        // Climb back 75% -> 100%
        for (int w = 0; w < drs::kStepDownCooldownWindows + drs::kStepUpWindows; w++)
            drs::update(sim, make_sample(8.0f, 1200.0f, 60.0f, ur::GAME, 60, 120, false, false));
        CHECK(ur::percent(sim.resolution_id) == 100 && sim.last_step_up_age == 0);
        // Immediate bounce back down to 75% escalates bounce_level -> 1 (cooldown 20)
        for (int w = 0; w < drs::kStepDownWindows; w++)
            drs::update(sim, make_sample(17.5f, 1200.0f, 48.0f, ur::GAME, 60, 120, false, false));
        CHECK(ur::percent(sim.resolution_id) == 75 && sim.bounce_level == 1 &&
              sim.cooldown_windows == drs::kStepDownCooldownWindows * 2);
        // Climb back to top stop (100%) after doubled cooldown + step-up windows
        for (int w = 0; w < drs::kStepDownCooldownWindows * 2 + drs::kStepUpWindows; w++)
            drs::update(sim, make_sample(8.0f, 1200.0f, 60.0f, ur::GAME, 60, 120, false, false));
        CHECK(ur::percent(sim.resolution_id) == 100 && sim.bounce_level == 1 && sim.last_step_up_age == 0);
        // Holding steady at the top stop must decay bounce_level -> 0 and reset last_step_up_age -> -1
        for (int w = 0; w < drs::kStepUpWindows + drs::kStepDownWindows + 3; w++)
            drs::update(sim, make_sample(11.0f, 1200.0f, 60.0f, ur::GAME, 60, 120, false, false));
        CHECK(sim.bounce_level == 0 && sim.last_step_up_age == -1);
        // Additional steady windows keep last_step_up_age bounded at -1
        for (int w = 0; w < 20; w++)
            drs::update(sim, make_sample(11.0f, 1200.0f, 60.0f, ur::GAME, 60, 120, false, false));
        CHECK(sim.bounce_level == 0 && sim.last_step_up_age == -1);
    }
}

static void test_switch_bypass_and_saved_resolution() {
    drs::State st{};
    int saved_resolution = 0;   // Auto

    // RX_VK_DRS=0: completely inactive, effective_resolution == 0 (saved)
    CHECK(drs::effective_resolution(st, saved_resolution, ur::FSR3, true, false) == 0);
    const auto off = drs::update(st, make_sample(20.0f, 1200.0f, 35.0f, ur::FSR3, 60, 120, false, true, saved_resolution, false));
    CHECK(off.action == drs::Action::Inactive && st.resolution_id == 0 && saved_resolution == 0);

    // Active DRS steps runtime state only; saved_resolution remains 0
    for (int w = 0; w < drs::kStepDownWindows; w++)
        drs::update(st, make_sample(18.0f, 1200.0f, 40.0f, ur::FSR3, 60, 120, true, true, saved_resolution, true));
    CHECK(saved_resolution == 0 && ur::percent(st.resolution_id) == 92);
    CHECK(ur::percent(drs::effective_resolution(st, saved_resolution, ur::FSR3, true, true)) == 92);

    // Switching upscaler mid-play resets runtime state cleanly to the new upscaler's stops
    CHECK(ur::percent(drs::effective_resolution(st, saved_resolution, ur::GAME, false, true)) == 100);
    CHECK(st.upscaler == ur::GAME && ur::percent(st.resolution_id) == 100);

    // Switching to fixed resolution (e.g. 75% = id 2) resets DRS state cleanly and returns saved_resolution
    CHECK(drs::effective_resolution(st, 2, ur::GAME, false, true) == 2);
    CHECK(st.resolution_id == 0);
    const auto fixed = drs::update(st, make_sample(20.0f, 1200.0f, 35.0f, ur::GAME, 60, 120, false, false, 2, true));
    CHECK(fixed.action == drs::Action::Inactive && st.resolution_id == 0);

    // Read-only publish must NOT mutate a fresh State, and integrated GPUs start at the top stop (100% on FSR 3.1)
    // and hold it in a light scene until sustained overload occurs.
    drs::State fresh{};
    drs::State tmp0 = fresh;
    CHECK(ur::percent(drs::effective_resolution(tmp0, 0, ur::FSR3, false, true)) == 100);
    CHECK(fresh.resolution_id == 0 && fresh.upscaler == -1);
    drs::State tmp1 = fresh;
    CHECK(ur::percent(drs::effective_resolution(tmp1, 0, ur::FSR3, true, true)) == 100);
    const auto first_igpu = drs::update(fresh, make_sample(14.0f, 1200.0f, 60.0f, ur::FSR3, 60, 120, false, true, 0, true));
    CHECK(first_igpu.action == drs::Action::Hold && ur::percent(fresh.resolution_id) == 100);
}

static void test_drs_min_scale_floors() {
    // Option mapping: 0 -> 33%, 1 -> 42%, 2 -> 50% (default), out-of-range -> 50%
    CHECK(drs::min_percent_for_option(0) == 33);
    CHECK(drs::min_percent_for_option(1) == 42);
    CHECK(drs::min_percent_for_option(2) == 50);
    CHECK(drs::min_percent_for_option(-1) == 50);
    CHECK(drs::min_percent_for_option(99) == 50);

    int stops[drs::kMaxStops];

    // Default 50% floor matches legacy stops_for(u, stops) across every upscaler
    for (int u : {(int)ur::GAME, (int)ur::FSR3, (int)ur::OFF, (int)ur::DLSS, (int)ur::FSR4, (int)ur::XESS}) {
        int a[drs::kMaxStops], b[drs::kMaxStops];
        const int na = drs::stops_for(u, a);
        const int nb = drs::stops_for(u, b, 50);
        CHECK(na == nb);
        for (int i = 0; i < na; i++) CHECK(a[i] == b[i]);
    }

    // 42% floor unlocks 42% on FSR 3.1, FSR 4, XeSS and Off; DLSS skips 42% (no NGX mode) and Game stays 50%..100%
    {
        const int n = drs::stops_for(ur::FSR3, stops, 42);
        CHECK(n == 8 && ur::percent(stops[0]) == 42 && ur::percent(stops[1]) == 50 && ur::percent(stops[n - 1]) == 100);
    }
    for (int u : {(int)ur::FSR4, (int)ur::XESS}) {
        const int n = drs::stops_for(u, stops, 42);
        CHECK(n == 7 && ur::percent(stops[0]) == 42 && ur::percent(stops[1]) == 50 && ur::percent(stops[n - 1]) == 92);
    }
    {
        const int n = drs::stops_for(ur::OFF, stops, 42);
        CHECK(n == 5 && ur::percent(stops[0]) == 42 && ur::percent(stops[1]) == 50 && ur::percent(stops[n - 1]) == 100);
    }
    {
        const int n = drs::stops_for(ur::DLSS, stops, 42);
        CHECK(n == 6 && ur::percent(stops[0]) == 50 && ur::percent(stops[n - 1]) == 92);
    }
    {
        const int n = drs::stops_for(ur::GAME, stops, 42);
        CHECK(n == 4 && ur::percent(stops[0]) == 50 && ur::percent(stops[n - 1]) == 100);
    }

    // 33% floor unlocks 33% (and 42% where supported); DLSS unlocks 33% without 42%; Game stays 50%..100%
    {
        const int n = drs::stops_for(ur::FSR3, stops, 33);
        CHECK(n == 9 && ur::percent(stops[0]) == 33 && ur::percent(stops[1]) == 42 && ur::percent(stops[2]) == 50 &&
              ur::percent(stops[n - 1]) == 100);
    }
    for (int u : {(int)ur::FSR4, (int)ur::XESS}) {
        const int n = drs::stops_for(u, stops, 33);
        CHECK(n == 8 && ur::percent(stops[0]) == 33 && ur::percent(stops[1]) == 42 && ur::percent(stops[n - 1]) == 92);
    }
    {
        const int n = drs::stops_for(ur::DLSS, stops, 33);
        CHECK(n == 7 && ur::percent(stops[0]) == 33 && ur::percent(stops[1]) == 50 && ur::percent(stops[n - 1]) == 92);
    }
    {
        const int n = drs::stops_for(ur::OFF, stops, 33);
        CHECK(n == 6 && ur::percent(stops[0]) == 33 && ur::percent(stops[1]) == 42 && ur::percent(stops[n - 1]) == 100);
    }
    {
        const int n = drs::stops_for(ur::GAME, stops, 33);
        CHECK(n == 4 && ur::percent(stops[0]) == 50 && ur::percent(stops[n - 1]) == 100);
    }

    // Sustained overload on FSR 3.1 with 42% floor steps down to 42% and holds there (never 33%)
    {
        drs::State st{};
        const int expected[] = {92, 83, 75, 67, 58, 50, 42};
        for (int want : expected) {
            drs::Result r{};
            for (int w = 0; w < drs::kStepDownWindows; w++)
                r = drs::update(st, make_sample(18.0f, 1200.0f, 40.0f, ur::FSR3, 60, 120, false, true, 0, true, 42));
            CHECK(r.action == drs::Action::StepDown && r.new_percent == want);
        }
        for (int w = 0; w < 10; w++) {
            const auto r = drs::update(st, make_sample(22.0f, 1200.0f, 30.0f, ur::FSR3, 60, 120, false, true, 0, true, 42));
            CHECK(r.action == drs::Action::Hold && ur::percent(st.resolution_id) == 42);
        }
    }

    // Sustained overload on FSR 3.1 with 33% floor walks through 42% down to 33%, holds there, and clamps up to 50% if floor is raised
    {
        drs::State st{};
        const int expected[] = {92, 83, 75, 67, 58, 50, 42, 33};
        for (int want : expected) {
            drs::Result r{};
            for (int w = 0; w < drs::kStepDownWindows; w++)
                r = drs::update(st, make_sample(18.0f, 1200.0f, 40.0f, ur::FSR3, 60, 120, false, true, 0, true, 33));
            CHECK(r.action == drs::Action::StepDown && r.new_percent == want);
        }
        for (int w = 0; w < 10; w++) {
            const auto r = drs::update(st, make_sample(24.0f, 1200.0f, 28.0f, ur::FSR3, 60, 120, false, true, 0, true, 33));
            CHECK(r.action == drs::Action::Hold && ur::percent(st.resolution_id) == 33);
        }
        // Raising floor back to 50% clamps immediately to 50% on next update
        const auto clamped = drs::update(st, make_sample(14.0f, 1200.0f, 60.0f, ur::FSR3, 60, 120, false, true, 0, true, 50));
        CHECK(clamped.action == drs::Action::Hold && ur::percent(st.resolution_id) == 50);
    }

    // Snapshot active-bit semantics (kDrsSnapActive in vk_menu.cpp effective_resolution_scale()):
    // active DRS stop 7 preserves 42% (5/12 -> 4167), while fixed/inactive stop 7 snaps via ur::snap_render to 50% (5000).
    auto snap_scale = [](int u, int res, bool drs_active) {
        const int pct = drs_active ? ur::percent(res) : ur::percent(ur::snap_render(u, res));
        const float s = pct / 100.0f;
        return s > 0.0f ? (int)(std::clamp((int)std::lround(s * 12.0f), 1, 12) * 10000.0f / 12.0f + 0.5f) : 0;
    };
    for (int u : {(int)ur::FSR3, (int)ur::FSR4, (int)ur::XESS, (int)ur::OFF}) {
        CHECK(snap_scale(u, 7, true) == 4167);
        CHECK(snap_scale(u, 7, false) == 5000);
    }
    CHECK(snap_scale(ur::DLSS, 7, false) == 5000);
    CHECK(snap_scale(ur::GAME, 7, false) == 5000);
}

int main() {
    test_stop_tables_and_bounds();
    test_target_budgets_and_framegen();
    test_overload_stepdown_and_floor();
    test_drs_min_scale_floors();
    test_cpu_bound_guard();
    test_cpu_bound_recovery();
    test_low_draw_menu_pause();
    test_stepup_hysteresis_and_zero_seesaw();
    test_switch_bypass_and_saved_resolution();
    std::printf("drs controller: %d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
'''

FSR3FI_PREFIX = r'''
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan.h>

using VmaAllocation = void*;
constexpr uint32_t kFsr3fiMaxMade = 7;
constexpr uint32_t kMaxMade = kFsr3fiMaxMade;
constexpr uint32_t kOfLevels = 7;
constexpr uint32_t kOfBlockSize = 8;
constexpr uint32_t kPyramidMips = 13;
constexpr uint32_t kScdHistogramWidth = 256 * (3 * 3);
constexpr uint32_t kCountersBytes = 16;
constexpr VkImageSubresourceRange ALL_LEVELS{VK_IMAGE_ASPECT_COLOR_BIT, 0, VK_REMAINING_MIP_LEVELS, 0, 1};

enum PassId { P_COUNT = 1 };
static int PASSES[P_COUNT] = {};
struct Pipeline { VkPipeline pipeline = VK_NULL_HANDLE; };
struct { VkPhysicalDevice physical = (VkPhysicalDevice)(uintptr_t)1; } dev;

static int checks = 0, failures = 0;
#define CHECK(cond) do { \
    checks++; \
    if (!(cond)) { \
        failures++; \
        std::fprintf(stderr, "FAIL fsr3fi line %d: %s\n", __LINE__, #cond); \
    } \
} while (0)

static void logf(const char*, ...) {}
static bool capable() { return true; }
static void make_uniform_layout() {}
static bool make_sampler() { return true; }
static bool create_buffer(VkDeviceSize, VkBufferUsageFlags, bool, VkBuffer& b, VmaAllocation&, void*) {
    b = (VkBuffer)(uintptr_t)0x5000;
    return true;
}
static bool make_pipeline(Pipeline& p, int) { p.pipeline = (VkPipeline)(uintptr_t)0x6000; return true; }
static void vkGetPhysicalDeviceFormatProperties(VkPhysicalDevice, VkFormat, VkFormatProperties* p) {
    p->optimalTilingFeatures = VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT | VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT;
}
'''

FSR3FI_SPIES = r'''
static State g;
static uint64_t next_img_id = 0x1000;
struct AllocEvent { Image* slot; uint32_t w, h, levels; VkFormat fmt; };
static std::vector<AllocEvent> allocs;
static std::vector<Image*> drops;
static std::vector<VkImage> barrier_images;
static std::vector<VkImage> cleared_images;
static int counter_fills = 0;

static int fail_alloc_at = -1;
static int alloc_counter = 0;

static void reset_spies() {
    allocs.clear();
    drops.clear();
    barrier_images.clear();
    cleared_images.clear();
    counter_fills = 0;
    fail_alloc_at = -1;
    alloc_counter = 0;
}

static void drop_image(Image& t) {
    if (t.image) drops.push_back(&t);
    t = {};
}

static bool make_image(Image& t, VkFormat fmt, uint32_t w, uint32_t h, uint32_t levels = 1) {
    drop_image(t);
    if (fail_alloc_at >= 0 && alloc_counter++ == fail_alloc_at) return false;
    t.image = (VkImage)(uintptr_t)(next_img_id += 0x10);
    t.view = (VkImageView)(uintptr_t)(next_img_id + 1);
    t.width = w, t.height = h, t.level_count = levels, t.format = fmt;
    allocs.push_back({&t, w, h, levels, fmt});
    return true;
}

static void vkCmdPipelineBarrier2(VkCommandBuffer, const VkDependencyInfo* di) {
    for (uint32_t i = 0; i < di->imageMemoryBarrierCount; i++)
        barrier_images.push_back(di->pImageMemoryBarriers[i].image);
}
static void vkCmdClearColorImage(VkCommandBuffer, VkImage img, VkImageLayout, const VkClearColorValue*, uint32_t,
                                 const VkImageSubresourceRange*) {
    cleared_images.push_back(img);
}
static void vkCmdFillBuffer(VkCommandBuffer, VkBuffer, VkDeviceSize, VkDeviceSize, uint32_t) { counter_fills++; }
static void memory_barrier(VkCommandBuffer, VkPipelineStageFlags2, VkAccessFlags2, VkPipelineStageFlags2, VkAccessFlags2) {}
'''

FSR3FI_MAIN = r'''
static bool is_render_slot(const Image* p) {
    return p == &g.fi_dilated_depth || p == &g.fi_dilated_motion_vectors ||
           p == &g.fi_reconstructed_depth_previous || p == &g.fi_reconstructed_depth_interpolated ||
           p == &g.fi_game_mv_x || p == &g.fi_game_mv_y || p == &g.fi_of_mv_x || p == &g.fi_of_mv_y ||
           p == &g.fi_disocclusion_mask;
}

int main() {
    const VkCommandBuffer cmd = (VkCommandBuffer)(uintptr_t)1;

    // Initial prepare at 1920x1080 display, 1280x720 (67%) render, 1 made frame
    CHECK(prepare(1920, 1080, 1280, 720, VK_FORMAT_R8G8B8A8_UNORM, 1));
    run_layout_transitions(cmd);
    CHECK(g.in_general && g.general == 1 && counter_fills == 1);

    // Simulate active state from steady play (vk_fsr3_inputs.cpp still signals a 1-frame reset on render-size
    // change; prepare() itself must keep display/OF/made[] allocated and not force g.first_frame/g.in_general resets)
    g.first_frame = false;
    g.parity = 1;
    g.of_frame_index = 42;
    const VkImage keep_luma0 = g.of_luma[0].image;
    const VkImage keep_luma1 = g.of_luma[1].image;
    const VkImage keep_prev = g.fi_previous_source.image;
    const VkImage keep_pyr = g.fi_inpainting_pyramid.image;
    const VkImage keep_made0 = g.made[0].image;

    // DRS steps render resolution 67% (1280x720) -> 58% (1114x626) with identical display size & format
    reset_spies();
    CHECK(prepare(1920, 1080, 1114, 626, VK_FORMAT_R8G8B8A8_UNORM, 1));

    int display_allocs = 0, render_allocs = 0, display_drops = 0, render_drops = 0;
    for (const auto& a : allocs) (is_render_slot(a.slot) ? render_allocs : display_allocs)++;
    for (const Image* d : drops) (is_render_slot(d) ? render_drops : display_drops)++;

    CHECK(display_allocs == 0);
    CHECK(display_drops == 0);
    CHECK(render_allocs == 9);
    CHECK(render_drops == 9);
    CHECK(g.of_luma[0].image == keep_luma0 && g.of_luma[1].image == keep_luma1);
    CHECK(g.fi_previous_source.image == keep_prev && g.fi_inpainting_pyramid.image == keep_pyr);
    CHECK(g.made[0].image == keep_made0);
    CHECK(!g.first_frame);
    CHECK(g.in_general);
    CHECK(g.parity == 1 && g.of_frame_index == 42);
    CHECK(g.render_width == 1114 && g.render_height == 626);

    // Layout transitions after render-only resize must transition & clear ONLY the 9 new render images
    run_layout_transitions(cmd);
    CHECK(barrier_images.size() == 9);
    CHECK(cleared_images.size() == 9);
    CHECK(counter_fills == 0);

    // Simultaneous render-resize + made_frames growth (1 -> 3): transitions & clears 9 render + 2 new made = 11
    reset_spies();
    CHECK(prepare(1920, 1080, 960, 540, VK_FORMAT_R8G8B8A8_UNORM, 3));
    CHECK(g.ready == 3 && g.general == 1 && g.made[0].image == keep_made0);
    run_layout_transitions(cmd);
    CHECK(barrier_images.size() == 11);
    CHECK(cleared_images.size() == 11);
    CHECK(counter_fills == 0 && g.general == 3);

    // Display size change MUST still rebuild display + render + made images and reset temporal history
    reset_spies();
    CHECK(prepare(2560, 1440, 1715, 965, VK_FORMAT_R8G8B8A8_UNORM, 1));
    CHECK(g.of_luma[0].image != keep_luma0 && g.fi_previous_source.image != keep_prev);
    CHECK(g.made[0].image != keep_made0);
    CHECK(g.first_frame && !g.in_general && g.parity == 0 && g.of_frame_index == 0);
    run_layout_transitions(cmd);
    CHECK(counter_fills == 1);

    // Partial make_render_set() OOM on render-only resize must drop EVERY image and mark g.failed cleanly
    reset_spies();
    fail_alloc_at = 4;
    CHECK(!prepare(2560, 1440, 1280, 720, VK_FORMAT_R8G8B8A8_UNORM, 1));
    CHECK(g.failed && !g.sized && g.ready == 0 && g.general == 0 && !g.in_general);
    CHECK(g.width == 0 && g.height == 0 && g.render_width == 0 && g.render_height == 0);
    for (const Image* t : all_images()) CHECK(t->image == VK_NULL_HANDLE);
    for (const Image& m : g.made) CHECK(m.image == VK_NULL_HANDLE);

    std::printf("fsr3fi render-size decoupling: %d checks, %d failures\n", checks, failures);
    return failures ? 1 : 0;
}
'''


def check_fsr3fi(cxx, headers):
    fi = (ROOT / "gpu/vk/vk_fsr3fi.cpp").read_text(encoding="utf-8")
    parts = [
        block(fi, "struct Image {") + ";",
        block(fi, "struct State {") + ";",
        FSR3FI_SPIES,
    ]
    for marker in ("std::vector<Image*> display_images()", "std::vector<Image*> render_images()",
                   "std::vector<Image*> all_images()", "bool ensure_made(", "bool prepare("):
        if marker in fi:
            parts.append(block(fi, marker))
    gen = block(fi, "uint32_t generate(")
    trans_block = block(gen, "if (!g.in_general")
    parts.append("static void run_layout_transitions(VkCommandBuffer cmd) {\n" + trans_block + "\n}\n")
    code = FSR3FI_PREFIX + "\n".join(parts) + FSR3FI_MAIN
    with tempfile.TemporaryDirectory(prefix="fsr3fi-drs-") as tmp:
        cpp = Path(tmp) / "fsr3fi_drs.cpp"
        exe = Path(tmp) / ("fsr3fi_drs.exe" if os.name == "nt" else "fsr3fi_drs")
        cpp.write_text(code, encoding="utf-8")
        subprocess.run([cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror",
                        "-Wno-missing-field-initializers", "-Wno-unused-function",
                        "-I" + headers, str(cpp), "-o", str(exe)], check=True)
        r = subprocess.run([str(exe)], capture_output=True, text=True)
        sys.stdout.write(r.stdout)
        sys.stderr.write(r.stderr)
        return r.returncode == 0


def check_drs_controller(cxx):
    hdr = ROOT / "gpu/vk/drs.h"
    if not hdr.is_file():
        print("FAIL: gpu/vk/drs.h missing (no host framegen-aware DRS controller)", file=sys.stderr)
        return False
    with tempfile.TemporaryDirectory(prefix="drs-unit-") as tmp:
        cpp = Path(tmp) / "drs_test.cpp"
        exe = Path(tmp) / ("drs_test.exe" if os.name == "nt" else "drs_test")
        cpp.write_text(DRS_HARNESS, encoding="utf-8")
        subprocess.run([cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror",
                        "-I" + str(ROOT), str(cpp), "-o", str(exe)], check=True)
        r = subprocess.run([str(exe)], capture_output=True, text=True)
        sys.stdout.write(r.stdout)
        sys.stderr.write(r.stderr)
        return r.returncode == 0


def check_wiring():
    ok = True
    def need(where, text, needle):
        nonlocal ok
        if needle not in text:
            print(f"FAIL: {where} missing: {needle}", file=sys.stderr)
            ok = False

    switches = (ROOT / "gpu/vk/switches.def").read_text(encoding="utf-8")
    need("gpu/vk/switches.def", switches, "SW(RX_VK_DRS,")

    menu = (ROOT / "gpu/vk/vk_menu.cpp").read_text(encoding="utf-8")
    need("gpu/vk/vk_menu.cpp", menu, 'env_on_or("RX_VK_DRS", 1)')
    need("gpu/vk/vk_menu.cpp", menu, "std::atomic<uint32_t> drs_snapshot")
    need("gpu/vk/vk_menu.cpp", menu, "std::atomic<bool> drs_probe_dirty")
    need("gpu/vk/vk_menu.cpp", menu, "void drs_publish_snapshot()")
    if "static void probe_upscalers_soon(" in menu:
        probe = block(menu, "static void probe_upscalers_soon(")
        if "drs_publish_snapshot(" in probe:
            print("FAIL: detached probe_upscalers_soon must not call drs_publish_snapshot (locks menu_mu)", file=sys.stderr)
            ok = False
        need("vk_menu.cpp probe_upscalers_soon", probe, "drs_probe_dirty.store(true")
    need("gpu/vk/vk_menu.cpp", menu, "bool menu_drs_enabled()")
    need("gpu/vk/vk_menu.cpp", menu, "void menu_drs_tick(")
    need("gpu/vk/vk_menu.cpp", menu, "bool effective_resolution_auto()")
    need("gpu/vk/vk_menu.cpp", menu, "int effective_resolution_scale()")
    need("gpu/vk/vk_menu.cpp", menu, "vk: drs:")
    if "bool effective_resolution_auto()" in menu:
        era = block(menu, "bool effective_resolution_auto()")
        need("vk_menu.cpp effective_resolution_auto", era, "drs_load_snapshot()")
        if "opts.resolution" in era or "upscaler()" in era:
            print("FAIL: effective_resolution_auto must read only the atomic snapshot", file=sys.stderr)
            ok = False
    if "int effective_resolution_scale()" in menu:
        ers = block(menu, "int effective_resolution_scale()")
        need("vk_menu.cpp effective_resolution_scale", ers, "drs_load_snapshot()")
        need("vk_menu.cpp effective_resolution_scale", ers, "kDrsSnapActive")
        need("vk_menu.cpp effective_resolution_scale", ers, "upscaler_rows::percent(res)")
        need("vk_menu.cpp effective_resolution_scale", ers, "upscaler_rows::percent(ur::snap_render(u, res))")
        if "opts.resolution" in ers or "upscaler()" in ers:
            print("FAIL: effective_resolution_scale must read only the atomic snapshot", file=sys.stderr)
            ok = False
    if "void drs_publish_snapshot()" in menu:
        pub = block(menu, "void drs_publish_snapshot()")
        need("vk_menu.cpp drs_publish_snapshot", pub, "drs::State tmp = drs_state;")
        need("vk_menu.cpp drs_publish_snapshot", pub, "drs::effective_resolution(tmp,")
        need("vk_menu.cpp drs_publish_snapshot", pub, "const bool drs_active =")
    if "void set_row(" in menu:
        sr = block(menu, "void set_row(")
        need("vk_menu.cpp set_row", sr, "drs_reset();")
    if "void menu_drs_tick(" in menu:
        tick = block(menu, "void menu_drs_tick(")
        need("vk_menu.cpp menu_drs_tick", tick, "if (!drs_enabled()) return;")
        need("vk_menu.cpp menu_drs_tick", tick, "VK_PRESENT_MODE_FIFO_KHR")
        need("vk_menu.cpp menu_drs_tick", tick, "VK_PRESENT_MODE_FIFO_RELAXED_KHR")
        need("vk_menu.cpp menu_drs_tick", tick, "framegen_now()")
        need("vk_menu.cpp menu_drs_tick", tick, "drs::min_percent_for_option(opts.drs_min_scale)")
        need("vk_menu.cpp menu_drs_tick", tick, "drs_publish_snapshot();")
        if "if (!drs_enabled()) return;" in tick and "std::lock_guard" in tick:
            if tick.index("if (!drs_enabled()) return;") > tick.index("std::lock_guard"):
                print("FAIL: menu_drs_tick must short-circuit before locking menu_mu", file=sys.stderr)
                ok = False
        if "opts.resolution =" in tick or "save();" in tick:
            print("FAIL: menu_drs_tick must never mutate opts.resolution or call save()", file=sys.stderr)
            ok = False
    # (a Quality preset chosen: the game sets its rows, the renderer's core applier starts the controller again)
    need("gpu/vk/vk_menu.cpp core applier", block(menu, "MENU_SETTINGS(core,"), "if (preset) drs_reset();")

    upscaler = (ROOT / "gpu/vk/menu/upscaler.cpp").read_text(encoding="utf-8")
    need("gpu/vk/menu/upscaler.cpp", upscaler, "drs_reset();")
    need("gpu/vk/menu/upscaler.cpp upscaler_rows", block(upscaler, "MENU_SETTINGS(upscaler_rows,"), "take_setting(opts.drs_min_scale, now.drs_min_scale)")

    replay = (ROOT / "gpu/vk/vk_replay.cpp").read_text(encoding="utf-8")
    need("gpu/vk/vk_replay.cpp", replay, "if (menu_drs_enabled())")
    need("gpu/vk/vk_replay.cpp", replay, "menu_drs_tick(")
    need("gpu/vk/vk_replay.cpp", replay, "effective_resolution_auto()")
    need("gpu/vk/vk_replay.cpp", replay, "effective_resolution_scale()")

    draw = (ROOT / "gpu/vk/vk_draw.cpp").read_text(encoding="utf-8")
    need("gpu/vk/vk_draw.cpp", draw, "effective_resolution_scale()")

    fsr4 = (ROOT / "gpu/vk/vk_fsr4.cpp").read_text(encoding="utf-8")
    need("gpu/vk/vk_fsr4.cpp", fsr4, "effective_resolution_scale()")
    return ok


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--cxx", default="g++")
    parser.add_argument("--headers", required=True)
    args = parser.parse_args()

    ok_fi = check_fsr3fi(args.cxx, args.headers)
    ok_drs = check_drs_controller(args.cxx)
    ok_wire = check_wiring()
    if not (ok_fi and ok_drs and ok_wire):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
