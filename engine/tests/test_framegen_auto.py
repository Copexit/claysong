"""Frame generation's Auto: a frame for each of the display's refreshes (or Visual FPS target), with overload guard
and single-frame hitch suppression.

The real auto_cap, multiplier and auto_slots of gpu/vk/vk_framegen.cpp, plus gpu/vk/framegen_auto.h (Visual FPS
target clamping, AutoGuard overload step-down / hysteresis step-up / hitch suppression, and clamp_auto_made), with
the display's refresh set by the fixture:
- 45 fps on 60 Hz gives one refresh to two game frames in three and two to the third (60 shown a second, three of
  four made, at 3/4, 1/2 and 1/4), 60 fps on 60 Hz one refresh a frame at the game's own frame, also with present
  jitter, faster than the display some game frames none, 45 fps on 120 Hz 120 a second; the most a game frame may be
  given is the refresh over 30 fps (2 to 4), a timeline outside the interval starts again at the game's frame, and
  display_refresh_mhz is declared outside the unnamed namespace where vk_main.cpp defines it.
- Visual FPS target (Display Hz, 60, 72, 90, 120) clamps the effective Auto period and cap on 60/120/180/240 Hz
  displays without ever exceeding the display's own refresh.
- AutoGuard (RX_VK_FG_AUTO_GUARD=1) breaks the high-refresh iGPU overload feedback loop by stepping max made frames
  down (3 -> 2 -> 1), keeps clean 2x active under a steady 30 FPS cap (~27 ms GPU < 33.3 ms) and ~30-33 FPS iGPU
  play, only steps 1 -> 0 under sustained severe saturation (< 22 FPS native), steps back up conservatively with
  cooldown and backoff (no seesaw), suppresses multi-frame smear on a single-frame hitch (> 2x smoothed and > 50 ms),
  and bypasses cleanly when RX_VK_FG_AUTO_GUARD=0.

python -I -B tests/test_framegen_auto.py [--cxx g++]
"""
import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def block(text, marker):
    start = text.index(marker)
    end = text.index("{", start) + 1
    depth = 1
    while depth:
        depth += (text[end] == "{") - (text[end] == "}")
        end += 1
    return text[start:end]


PREFIX = r'''#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)
constexpr int kMaxMult = 8;
struct { int framegen = 1; } opts;
int framegen_now() { return opts.framegen; }   // (vk_framegen.cpp: the row's, as no DLSS FG top caps it here)
static int refresh_mhz = 60000;
int display_refresh_mhz() { return refresh_mhz; }
'''

BASELINE_MAIN = r'''
/* a second of game frames at fps on a display at hz: the refreshes given, and the made ones' places */
struct Run { int shown = 0, made = 0, most = 0, none = 0; float min_t = 1, max_t = 0; };
static Run second(double fps, int hz, int64_t jitter = 0) {
    refresh_mhz = hz * 1000;
    const int64_t period = (int64_t)(1e12 / refresh_mhz), frame = (int64_t)(1e9 / fps);
    int64_t next = 0, last = 1000000000, steady = last;
    uint32_t seed = 12345;
    Run r;
    for (int i = 0; i < (int)fps; i++) {
        steady += frame;
        seed = seed * 1664525u + 1013904223u;
        const int64_t now = steady + (jitter ? (int64_t)(seed >> 8) % (2 * jitter + 1) - jitter : 0);
        float t[kMaxMult];
        int64_t at[kMaxMult];
        const int n = auto_slots(last, now, period, next, t, at, auto_cap());
        for (int k = 0; k < n; k++) {
            CHECK(t[k] > 0 && t[k] <= 1.0001f);
            CHECK(at[k] > last && at[k] <= now);
            if (k && t[k] <= 0.999f) CHECK(at[k] - at[k - 1] > period * 3 / 4 && at[k] - at[k - 1] < period * 5 / 4);
            if (t[k] <= 0.999f) r.made++, r.min_t = std::min(r.min_t, t[k]), r.max_t = std::max(r.max_t, t[k]);
        }
        r.shown += n, r.most = std::max(r.most, n), r.none += n == 0;
        last = now;
    }
    return r;
}

static void check_baseline_slots() {
    refresh_mhz = 60000;
    CHECK(auto_cap() == 2 && multiplier() == 2);
    Run r = second(45, 60);
    CHECK(r.shown >= 59 && r.shown <= 61);                   /* the display's 60, not 2x's 90 */
    CHECK(r.most == 2 && r.none == 0);
    CHECK(r.made >= 43 && r.made <= 46);                     /* three of four made */
    CHECK(r.min_t > 0.2f && r.max_t < 0.8f);                 /* at 1/4, 1/2, 3/4 */
    r = second(60, 60);
    CHECK(r.shown >= 59 && r.shown <= 61 && r.most == 1);    /* none made, or one a frame at most */
    for (int64_t j : {200000, 1000000, 2000000}) {           /* present jitter */
        r = second(60, 60, j);
        CHECK(r.made == 0 && r.none == 0 && r.most == 1);    /* each game frame shown once, as itself */
        r = second(45, 60, j);
        CHECK(r.shown >= 58 && r.shown <= 62 && r.none == 0);
    }
    r = second(75, 60);
    CHECK(r.shown >= 59 && r.shown <= 61 && r.none > 0);     /* faster than the display: some frames given none */
    refresh_mhz = 120000;
    CHECK(auto_cap() == 4);
    r = second(45, 120);
    CHECK(r.shown >= 117 && r.shown <= 121 && r.most == 3);  /* (the first frame starts the timeline: one) */
    refresh_mhz = 240000;
    CHECK(auto_cap() == 4);                                  /* the most is 4, whatever the refresh */
    r = second(30, 240);
    CHECK(r.shown >= 117 && r.shown <= 121 && r.most == 4);  /* capped: 4 of the 8 refreshes a frame */
    refresh_mhz = 0;
    CHECK(auto_cap() == 2);                                  /* unknown: as 60 Hz */

    int64_t next = 5;                                        /* a timeline behind the interval (a hitch) */
    float t[kMaxMult];
    int64_t at[kMaxMult];
    CHECK(auto_slots(1000, 2000, 300, next, t, at, 4) == 1 && at[0] == 2000 && t[0] == 1.0f && next == 2300);
    CHECK(auto_slots(2000, 2000, 300, next, t, at, 4) == 0); /* no interval */

    opts.framegen = 3;
    CHECK(multiplier() == 3);                                /* a fixed setting is not Auto's */
    opts.framegen = 0;
    CHECK(multiplier() == 1);
    opts.framegen = 1;
}
'''

GUARD_MAIN = r'''
static Run second_with_target(double fps, int hz, int target_choice) {
    namespace fa = mkwvk::framegen_auto;
    refresh_mhz = hz * 1000;
    const int64_t period = fa::target_period_ns(refresh_mhz, target_choice);
    const int cap = std::min(auto_cap(), fa::target_cap(refresh_mhz, target_choice));
    const int64_t frame = (int64_t)(1e9 / fps);
    int64_t next = 0, last = 1000000000;
    Run r;
    for (int i = 0; i < (int)fps; i++) {
        const int64_t now = last + frame;
        float t[kMaxMult];
        int64_t at[kMaxMult];
        // Unstepped Auto (or RX_VK_FG_AUTO_GUARD=0) calls auto_slots directly without clamp_auto_made
        const int n = auto_slots(last, now, period, next, t, at, cap);
        for (int k = 0; k < n; k++) {
            CHECK(t[k] > 0 && t[k] <= 1.0001f);
            CHECK(at[k] > last && at[k] <= now);
            if (t[k] <= 0.999f) r.made++, r.min_t = std::min(r.min_t, t[k]), r.max_t = std::max(r.max_t, t[k]);
        }
        r.shown += n, r.most = std::max(r.most, n), r.none += n == 0;
        last = now;
    }
    return r;
}

static void check_visual_fps_target() {
    namespace fa = mkwvk::framegen_auto;
    // Stops: 0 = Display Hz, 1 = 60, 2 = 72, 3 = 90, 4 = 120
    CHECK(fa::target_fps_of(0) == 0);
    CHECK(fa::target_fps_of(1) == 60);
    CHECK(fa::target_fps_of(2) == 72);
    CHECK(fa::target_fps_of(3) == 90);
    CHECK(fa::target_fps_of(4) == 120);
    CHECK(fa::target_fps_of(-5) == 0);
    CHECK(fa::target_fps_of(99) == 120);

    // 120 Hz display: period and cap clamp to target
    CHECK(std::llabs(fa::target_period_ns(120000, 0) - 8333333LL) <= 2);
    CHECK(fa::target_cap(120000, 0) == 4);
    CHECK(std::llabs(fa::target_period_ns(120000, 1) - 16666666LL) <= 2);   // 60 FPS
    CHECK(fa::target_cap(120000, 1) == 2);
    CHECK(std::llabs(fa::target_period_ns(120000, 2) - 13888888LL) <= 2);   // 72 FPS
    CHECK(fa::target_cap(120000, 2) == 3);
    CHECK(std::llabs(fa::target_period_ns(120000, 3) - 11111111LL) <= 2);   // 90 FPS
    CHECK(fa::target_cap(120000, 3) == 3);
    CHECK(std::llabs(fa::target_period_ns(120000, 4) - 8333333LL) <= 2);    // 120 FPS
    CHECK(fa::target_cap(120000, 4) == 4);

    // 180 Hz display (#2226): target=60 clamps to 16.67 ms and cap 2 instead of chasing 180 Hz (cap 4)
    CHECK(std::llabs(fa::target_period_ns(180000, 0) - 5555555LL) <= 2);
    CHECK(fa::target_cap(180000, 0) == 4);
    CHECK(std::llabs(fa::target_period_ns(180000, 1) - 16666666LL) <= 2);
    CHECK(fa::target_cap(180000, 1) == 2);
    CHECK(std::llabs(fa::target_period_ns(180000, 3) - 11111111LL) <= 2);
    CHECK(fa::target_cap(180000, 3) == 3);
    CHECK(std::llabs(fa::target_period_ns(180000, 4) - 8333333LL) <= 2);
    CHECK(fa::target_cap(180000, 4) == 4);

    // 60 Hz display: target=120 never exceeds display refresh
    CHECK(std::llabs(fa::target_period_ns(60000, 4) - 16666666LL) <= 2);
    CHECK(fa::target_cap(60000, 4) == 2);

    // 30 FPS cap on 120 Hz & 180 Hz with Visual FPS target=60 produces smooth 60 Hz (1 made frame/game frame)
    for (int hz : {120, 180}) {
        Run r = second_with_target(30, hz, 1);
        CHECK(r.shown >= 58 && r.shown <= 61);
        CHECK(r.most == 2);
        CHECK(r.made >= 28 && r.made <= 31);
    }
    // 60 FPS on 120 Hz with Visual FPS target=60 makes 0 interpolated frames
    {
        Run r = second_with_target(60, 120, 1);
        CHECK(r.shown >= 59 && r.shown <= 61);
        CHECK(r.made == 0);
    }
    // 34-38 FPS on 60 Hz & 120 Hz Target=60 must hold smooth 59-61 frames/s (no clamp_auto_made cadence drop)
    for (double fps : {34.0, 38.0}) {
        Run r60 = second_with_target(fps, 60, 0);
        CHECK(r60.shown >= 59 && r60.shown <= 61);
        Run r120 = second_with_target(fps, 120, 1);
        CHECK(r120.shown >= 59 && r120.shown <= 61);
    }
    // 45 FPS on 180 Hz with Visual FPS target=90 produces ~90 Hz
    {
        Run r = second_with_target(45, 180, 3);
        CHECK(r.shown >= 88 && r.shown <= 91);
    }
}

template <class Input = mkwvk::framegen_auto::AutoInput>
static mkwvk::framegen_auto::AutoDecision step_auto(
    mkwvk::framegen_auto::AutoGuard& g, int64_t span_ns, int64_t gpu_ns, bool have_gpu, bool pace_bad,
    int cap_made, int64_t base_period, bool enabled, int target_choice = 0, bool heavy_maker = true) {
    Input in{span_ns, gpu_ns, have_gpu, pace_bad, cap_made, base_period, enabled};
    if constexpr (requires(Input& x) { x.target_choice = target_choice; }) {
        in.target_choice = target_choice;
    } else {
        (void)target_choice;
    }
    if constexpr (requires(Input& x) { x.heavy_maker = heavy_maker; }) {
        in.heavy_maker = heavy_maker;
    } else {
        (void)heavy_maker;
    }
    return g.step(in);
}

static void check_overload_guard() {
    namespace fa = mkwvk::framegen_auto;
    const int64_t p120 = fa::target_period_ns(120000, 0);

    // 1. Overload step-down: Radeon 860M 120 Hz feedback loop (3 -> 2 -> 1 made frames)
    {
        fa::AutoGuard g;
        bool saw_two = false;
        fa::AutoDecision d{};
        for (int i = 0; i < 60; i++) {
            const int64_t span = g.max_made >= 2 ? 39000000LL : 31000000LL;
            const int64_t gpu = g.max_made >= 2 ? 33000000LL : 27000000LL;
            const bool bad = g.max_made >= 2;
            d = g.step({span, gpu, true, bad, 3, p120, true});
            if (d.max_made == 2) saw_two = true;
        }
        CHECK(saw_two);                 // stepped smoothly through 2 before landing on 1
        CHECK(d.max_made == 1);         // settled at clean 2x (1 made frame)
        CHECK(d.period_ns >= 15000000LL && d.period_ns <= 17000000LL);  // evenly paced ~2x period, not 8.33 ms bunching
        CHECK(g.step_downs == 2);
    }

    // 2. Overload step-down also works without GPU timestamps (pacing/FPS signal alone)
    {
        fa::AutoGuard g;
        fa::AutoDecision d{};
        for (int i = 0; i < 60; i++) {
            const int64_t span = g.max_made >= 2 ? 40000000LL : 32000000LL;
            d = g.step({span, 0, false, g.max_made >= 2, 3, p120, true});
        }
        CHECK(d.max_made == 1);
    }

    // 3. Steady 30 FPS cap (#2226: 33.3 ms game, 27.2 ms GPU) & iGPU 2x steady state MUST keep 1 made frame (2x -> 60 Hz)
    {
        fa::AutoGuard g;
        // First step down to 1 under 3x/4x overload, then hold steady 30 FPS cap at 2x for 400 frames
        for (int i = 0; i < 50; i++) {
            const int64_t span = g.max_made >= 2 ? 41700000LL : 33333333LL;
            const int64_t gpu = g.max_made >= 2 ? 32500000LL : 27200000LL;
            g.step({span, gpu, true, g.max_made >= 2, 3, p120, true});
        }
        CHECK(g.max_made == 1);
        const uint32_t downs_before = g.step_downs, ups_before = g.step_ups;
        for (int i = 0; i < 400; i++) {
            auto d = g.step({33333333LL, 27200000LL, true, false, 3, p120, true});
            CHECK(d.max_made == 1);     // never drops to 0 and never seesaws up to 2!
            CHECK(d.period_ns >= 16000000LL && d.period_ns <= 17000000LL);
        }
        CHECK(g.step_downs == downs_before && g.step_ups == ups_before);
    }

    // 4. Severe saturation (< 22 FPS native, overloaded GPU) steps 1 -> 0 temporarily, then recovers 0 -> 1 with headroom
    {
        fa::AutoGuard g;
        g.reset(1);
        for (int i = 0; i < 60; i++) {
            g.step({50000000LL, 44000000LL, true, false, 1, fa::target_period_ns(120000, 1), true});
        }
        CHECK(g.max_made == 0);
        // Immediate headroom during cooldown must NOT step up yet
        for (int i = 0; i < 60; i++) {
            auto d = g.step({32000000LL, 18000000LL, true, false, 1, fa::target_period_ns(120000, 1), true});
            CHECK(d.max_made == 0);
        }
        // Sustained clear headroom past cooldown recovers 0 -> 1
        for (int i = 0; i < 250; i++) {
            g.step({32000000LL, 18000000LL, true, false, 1, fa::target_period_ns(120000, 1), true});
        }
        CHECK(g.max_made == 1);
    }

    // 5. Conservative hysteresis step-up (no seesaw) + backoff on repeated quick drop
    {
        fa::AutoGuard g;
        // Force step-down 3 -> 2 -> 1
        for (int i = 0; i < 50; i++) {
            const int64_t span = g.max_made >= 2 ? 39000000LL : 30000000LL;
            const int64_t gpu = g.max_made >= 2 ? 33000000LL : 26000000LL;
            g.step({span, gpu, true, g.max_made >= 2, 3, p120, true});
        }
        CHECK(g.max_made == 1);
        // Brief clear headroom (40 frames) must NOT step up
        for (int i = 0; i < 40; i++) {
            auto d = g.step({16666667LL, 6000000LL, true, false, 3, p120, true});
            CHECK(d.max_made == 1);
        }
        // Sustained clear headroom after cooldown steps 1 -> 2, and eventually 2 -> 3
        int frames_to_two = 0;
        for (int i = 0; i < 300; i++) {
            g.step({16666667LL, 6000000LL, true, false, 3, p120, true});
            frames_to_two++;
            if (g.max_made == 2) break;
        }
        CHECK(g.max_made == 2);
        // Immediately overload again -> drops 2 -> 1 and increases cooldown backoff
        for (int i = 0; i < 30; i++) {
            g.step({39000000LL, 34000000LL, true, true, 3, p120, true});
            if (g.max_made == 1) break;
        }
        CHECK(g.max_made == 1);
        CHECK(g.backoff >= 2);
        // Next step-up takes longer due to backoff (no seesaw!)
        int frames_second = 0;
        for (int i = 0; i < 450; i++) {
            g.step({16666667LL, 6000000LL, true, false, 3, p120, true});
            frames_second++;
            if (g.max_made == 2) break;
        }
        CHECK(g.max_made == 2 && frames_second > frames_to_two);
    }

    // 6. Fast GPU (e.g. discrete card at 30 FPS cap, 5 ms GPU, 120 Hz) keeps full 3 made frames (120 Hz)
    {
        fa::AutoGuard g;
        for (int i = 0; i < 120; i++) {
            auto d = g.step({33333333LL, 5000000LL, true, false, 3, p120, true});
            CHECK(d.max_made == 3);
            CHECK(d.period_ns == p120);
        }
        CHECK(g.step_downs == 0);
    }

    // 7. Single-frame hitch suppression (> 2x smoothed and > 50 ms) caps ONLY the hitch frame to 0 made frames
    {
        fa::AutoGuard g;
        for (int i = 0; i < 20; i++) {
            auto d = g.step({22000000LL, 10000000LL, true, false, 3, p120, true});
            CHECK(d.max_made == 3 && !d.hitch);
        }
        const int64_t smooth_before = g.smooth_game_ns;
        auto dh = g.step({75000000LL, 10000000LL, true, false, 3, p120, true});
        CHECK(dh.hitch && dh.max_made == 0);
        CHECK(g.hitches_capped == 1);
        CHECK(g.smooth_game_ns == smooth_before);   // spike did not poison EMA
        // clamp_auto_made emits only the game frame on a hitch
        float t[kMaxMult];
        int64_t at[kMaxMult];
        int64_t next = 0;
        const int n = fa::clamp_auto_made(0, dh.max_made, 2000000000LL, dh.period_ns, next, t, at);
        CHECK(n == 1 && t[0] == 1.0f && at[0] == 2000000000LL);
        // Next normal frame immediately resumes full cap without stepping down
        auto dn = g.step({22000000LL, 10000000LL, true, false, 3, p120, true});
        CHECK(!dn.hitch && dn.max_made == 3 && g.step_downs == 0);
    }

    // 8. RX_VK_FG_AUTO_GUARD=0 bypasses overload step-down and hitch suppression identically to main
    {
        fa::AutoGuard g;
        for (int i = 0; i < 60; i++) {
            auto d = g.step({42000000LL, 36000000LL, true, true, 3, p120, false});
            CHECK(d.max_made == 3 && d.period_ns == p120 && !d.hitch);
        }
        auto dh = g.step({80000000LL, 36000000LL, true, true, 3, p120, false});
        CHECK(dh.max_made == 3 && !dh.hitch);
        CHECK(g.step_downs == 0 && g.hitches_capped == 0);
    }

    // 9. clamp_auto_made caps un-snapped extra made frames cleanly when span slightly exceeds smoothed frame time
    {
        float t[kMaxMult];
        int64_t at[kMaxMult];
        int64_t next = 15000000LL;
        int n = auto_slots(0, 35000000LL, 15000000LL, next, t, at, 2);
        n = fa::clamp_auto_made(n, 1, 35000000LL, 15000000LL, next, t, at);
        int made = 0;
        for (int k = 0; k < n; k++)
            if (t[k] <= 0.999f) made++;
        CHECK(n == 2 && made == 1 && t[1] == 1.0f && at[1] == 35000000LL);
    }

    // 10. Regime change (60 FPS title -> sustained 75 ms slow scene) caps at most 2 hitch frames then adapts EMA
    {
        fa::AutoGuard g;
        for (int i = 0; i < 20; i++) g.step({16666667LL, 5000000LL, true, false, 3, p120, true});
        int hitches = 0;
        for (int i = 0; i < 15; i++) {
            auto d = g.step({75000000LL, 65000000LL, true, false, 3, p120, true});
            if (d.hitch) hitches++;
        }
        CHECK(hitches == 2);                 // only first 2 frames suppressed as hitches; EMA adapts on frame 3+
        CHECK(g.smooth_game_ns > 50000000LL);
    }

    // 11. Uncapped GPU-bound recovery 0 -> 1 (30 FPS native at 88% GPU busy) must NOT permanently latch at 0
    {
        fa::AutoGuard g;
        g.reset(3);
        for (int i = 0; i < 120; i++) g.step({52000000LL, 46000000LL, true, false, 3, p120, true});
        CHECK(g.max_made == 0);
        // Uncapped native recovers to ~30 FPS (33 ms frame, 29 ms GPU = 88% busy)
        for (int i = 0; i < 260; i++) g.step({33000000LL, 29000000LL, true, false, 3, p120, true});
        CHECK(g.max_made == 1);
    }

    // 12. High-end discrete GPUs at high GPU utilization (>= 88% busy) with fast frames (< 24 ms GPU) NEVER throttle
    {
        // Uncapped dGPU: 80 FPS (12.5 ms frame, 11.5 ms GPU = 92% busy) on 240 Hz
        fa::AutoGuard g1;
        const int64_t p240 = fa::target_period_ns(240000, 0);
        for (int i = 0; i < 120; i++) {
            auto d = g1.step({12500000LL, 11500000LL, true, false, 3, p240, true});
            CHECK(d.max_made == 3 && d.period_ns == p240);
        }
        CHECK(g1.step_downs == 0);

        // Capped 60 FPS dGPU: 16.67 ms frame, 15.0 ms GPU = 90% busy on 180 Hz
        fa::AutoGuard g2;
        const int64_t p180 = fa::target_period_ns(180000, 0);
        for (int i = 0; i < 120; i++) {
            auto d = g2.step({16666667LL, 15000000LL, true, false, 3, p180, true});
            CHECK(d.max_made == 3 && d.period_ns == p180);
        }
        CHECK(g2.step_downs == 0);
    }

    // 13. Sustained CPU-limited low native FPS (25 FPS / 40 ms game, 5 ms GPU on 120 Hz) does NOT throttle
    {
        fa::AutoGuard g;
        for (int i = 0; i < 200; i++) {
            auto d = g.step({40000000LL, 5000000LL, true, false, 3, p120, true});
            CHECK(d.max_made == 3 && d.period_ns == p120);
        }
        CHECK(g.step_downs == 0);
    }

    // 14. After GPU overload drops max_made to 1 and 0, CPU-limited 40 ms / 5 ms GPU recovers cleanly 0 -> 1 -> 2 -> 3
    {
        fa::AutoGuard g;
        // First drop 3 -> 2 -> 1 -> 0 via sustained GPU overload
        for (int i = 0; i < 120; i++) {
            g.step({52000000LL, 46000000LL, true, false, 3, p120, true});
            if (g.max_made == 0) break;
        }
        CHECK(g.max_made == 0);
        const uint32_t downs_at_zero = g.step_downs;
        bool saw_one = false, saw_two = false;
        for (int i = 0; i < 600; i++) {
            auto d = g.step({40000000LL, 5000000LL, true, false, 3, p120, true});
            if (d.max_made == 1) saw_one = true;
            if (d.max_made == 2) saw_two = true;
        }
        CHECK(saw_one && saw_two);
        CHECK(g.max_made == 3);
        CHECK(g.step_downs == downs_at_zero);   // zero seesawing during recovery
        // Holding CPU-limited low FPS at max_made == 3 stays stable
        for (int i = 0; i < 200; i++) {
            auto d = g.step({40000000LL, 5000000LL, true, false, 3, p120, true});
            CHECK(d.max_made == 3 && d.period_ns == p120);
        }
        CHECK(g.step_downs == downs_at_zero);
    }

    // 15. Capped 30 FPS recovery (33.3 ms span, 19.5-20.0 ms GPU, >13 ms spare): recovers 3 -> 1 -> >=2 (step_ups >= 1)
    for (bool heavy : {false, true}) {
        fa::AutoGuard g;
        const int64_t p100 = fa::target_period_ns(100000, 4);
        // Force step-down 3 -> 2 -> 1 under temporary heavy load
        for (int i = 0; i < 60; i++) {
            const int64_t span = g.max_made >= 2 ? 41700000LL : 33333333LL;
            const int64_t gpu = g.max_made >= 2 ? 35000000LL : 19500000LL;
            step_auto(g, span, gpu, true, g.max_made >= 2, 3, p100, true, 4, heavy);
        }
        CHECK(g.max_made == 1);
        const uint32_t downs_before = g.step_downs;
        // Steady capped 30 FPS with 19.5 ms GPU (>13.8 ms spare budget) must recover past 1 made frame
        for (int i = 0; i < 360; i++) {
            step_auto(g, 33333333LL, 19500000LL, true, false, 3, p100, true, 4, heavy);
        }
        CHECK(g.step_ups >= 1);
        CHECK(g.max_made >= 2);
        CHECK(g.step_downs == downs_before);
        if (!heavy) CHECK(g.max_made == 3);   // Built-in FG recovers all the way to full cap
    }

    // 16. Maker asymmetry: Built-in FG (heavy_maker=false) at 22 ms on 33.3 ms holds & recovers cleanly vs
    // FSR 3.1 FI (heavy_maker=true) under real saturation (29-33 ms) still steps down without seesawing
    {
        // Built-in FG holds full cap at 22 ms / 33.3 ms (66% busy, 11.3 ms spare) with zero step-downs
        fa::AutoGuard g_hold;
        for (int i = 0; i < 120; i++) {
            auto d = step_auto(g_hold, 33333333LL, 22000000LL, true, false, 3, p120, true, 0, false);
            CHECK(d.max_made == 3 && d.period_ns == p120);
        }
        CHECK(g_hold.step_downs == 0);

        // Built-in FG stepped down to 1 recovers cleanly 1 -> 2 -> 3 at 22 ms / 33.3 ms
        fa::AutoGuard g_rec;
        for (int i = 0; i < 60; i++) {
            const int64_t span = g_rec.max_made >= 2 ? 40000000LL : 33333333LL;
            const int64_t gpu = g_rec.max_made >= 2 ? 35000000LL : 22000000LL;
            step_auto(g_rec, span, gpu, true, g_rec.max_made >= 2, 3, p120, true, 0, false);
        }
        CHECK(g_rec.max_made == 1);
        const uint32_t downs_rec = g_rec.step_downs;
        for (int i = 0; i < 400; i++) {
            step_auto(g_rec, 33333333LL, 22000000LL, true, false, 3, p120, true, 0, false);
        }
        CHECK(g_rec.max_made == 3 && g_rec.step_ups >= 2 && g_rec.step_downs == downs_rec);

        // Built-in FG under real saturation (33 ms on 38 ms) still steps down cleanly
        fa::AutoGuard g_light_sat;
        for (int i = 0; i < 60; i++) {
            const int64_t span = g_light_sat.max_made >= 2 ? 38000000LL : 33333333LL;
            const int64_t gpu = g_light_sat.max_made >= 2 ? 33000000LL : 25000000LL;
            step_auto(g_light_sat, span, gpu, true, false, 3, p120, true, 0, false);
        }
        CHECK(g_light_sat.max_made == 1);

        // FSR 3.1 FI under real saturation (29-33 ms on 33.3 ms) steps down 3 -> 2 -> 1 and never seesaws at 25 ms
        fa::AutoGuard g_fsr;
        for (int i = 0; i < 60; i++) {
            const int64_t gpu = g_fsr.max_made == 3 ? 33000000LL : g_fsr.max_made == 2 ? 29000000LL : 25000000LL;
            step_auto(g_fsr, 33333333LL, gpu, true, false, 3, p120, true, 0, true);
        }
        CHECK(g_fsr.max_made == 1 && g_fsr.step_downs == 2);
        const uint32_t fsr_downs = g_fsr.step_downs, fsr_ups = g_fsr.step_ups;
        for (int i = 0; i < 400; i++) {
            auto d = step_auto(g_fsr, 33333333LL, 25000000LL, true, false, 3, p120, true, 0, true);
            CHECK(d.max_made == 1);   // borderline 25 ms (8.3 ms spare) must NOT seesaw up to 2 on heavy FSR 3.1 FI
        }
        CHECK(g_fsr.step_downs == fsr_downs && g_fsr.step_ups == fsr_ups);
    }

    // 17. Reset on target_choice change OR heavy_maker change even when cap == last_cap, plus RX_VK_FG_AUTO_GUARD=0/1
    {
        // On 100 Hz, Display Hz (choice 0) and 120 FPS (choice 4) both produce cap 4 (cap_made = 3)
        CHECK(fa::target_cap(100000, 0) == 4 && fa::target_cap(100000, 4) == 4);
        const int64_t p100 = fa::target_period_ns(100000, 0);

        fa::AutoGuard g;
        // Step down under Display Hz (target_choice=0, cap_made=3, heavy_maker=true)
        for (int i = 0; i < 60; i++) {
            const int64_t span = g.max_made >= 2 ? 39000000LL : 33333333LL;
            const int64_t gpu = g.max_made >= 2 ? 33000000LL : 26000000LL;
            step_auto(g, span, gpu, true, g.max_made >= 2, 3, p100, true, 0, true);
        }
        CHECK(g.max_made == 1 && g.cooldown > 0);
        // Simulate elevated backoff before switching Visual FPS target
        g.backoff = 4;

        // Switching Visual FPS target 0 (Display Hz) -> 4 (120 FPS) with unchanged cap_made=3 must reset immediately
        auto d_target = step_auto(g, 33333333LL, 20000000LL, true, false, 3, p100, true, 4, true);
        CHECK(d_target.max_made == 3 && g.max_made == 3 && g.backoff == 1 && g.cooldown == 0);

        // Step down again under target_choice=4, heavy_maker=true (stale GPU time ~32 ms)
        for (int i = 0; i < 60; i++) {
            const int64_t span = g.max_made >= 2 ? 39000000LL : 33333333LL;
            const int64_t gpu = g.max_made >= 2 ? 33000000LL : 26000000LL;
            step_auto(g, span, gpu, true, g.max_made >= 2, 3, p100, true, 4, true);
        }
        CHECK(g.max_made == 1 && g.cooldown > 0);
        g.backoff = 4;

        // Switching heavy_maker true (FSR 3.1 FI) -> false (Built-in FG) with unchanged cap_made=3 & target_choice=4
        // must reset immediately and hold 3 across draining pre-switch frames (settle window) + steady Built-in FG load
        auto d_maker = step_auto(g, 33333333LL, 36000000LL, true, false, 3, p100, true, 4, false);
        CHECK(d_maker.max_made == 3 && g.max_made == 3 && g.backoff == 1 && g.cooldown == 0);
        const uint32_t downs_after_switch = g.step_downs;
        // 8 stale draining pre-switch frames inside settle window must not trip a false drop
        for (int i = 0; i < 8; i++) {
            auto d = step_auto(g, 33333333LL, 36000000LL, true, false, 3, p100, true, 4, false);
            CHECK(d.max_made == 3);
        }
        for (int i = 0; i < 40; i++) {
            auto d = step_auto(g, 33333333LL, 22000000LL, true, false, 3, p100, true, 4, false);
            CHECK(d.max_made == 3);
        }
        CHECK(g.step_downs == downs_after_switch);

        // Missing first GPU delta after Fixed -> Auto switch (have_gpu_time=false, gpu_ns=0) must not seed EMA with 0
        {
            fa::AutoGuard g_sw;
            step_auto(g_sw, 33333333LL, 0, false, false, 3, p100, true, 0, true);
            CHECK(g_sw.gpu_samples == 0 && g_sw.smooth_gpu_ns == 0);
            for (int i = 0; i < 4; i++) step_auto(g_sw, 33333333LL, 33000000LL, true, false, 3, p100, true, 0, true);
            CHECK(g_sw.gpu_samples == 4 && g_sw.smooth_gpu_ns == 33000000LL);
        }

        // RX_VK_FG_AUTO_GUARD=0 (enabled=false) vs =1 (enabled=true) both-way verification with new inputs
        fa::AutoGuard g_off;
        for (int i = 0; i < 60; i++) {
            auto d = step_auto(g_off, 41700000LL, 35000000LL, true, true, 3, p100, false, 4, true);
            CHECK(d.max_made == 3 && d.period_ns == p100 && !d.hitch);
        }
        CHECK(g_off.step_downs == 0 && g_off.step_ups == 0);
    }
}

int main() {
    check_baseline_slots();
    check_visual_fps_target();
    check_overload_guard();
    std::printf("PASS: Auto slots, Visual FPS target clamping, overload guard, hysteresis, hitch suppression, and bypass\n");
}
'''

MAIN_MISSING_GUARD = r'''
int main() {
    check_baseline_slots();
    // Demonstrate the unguarded 120 Hz overload & hitch bug on main:
    // At 25 FPS (40 ms/frame) on 120 Hz, main's auto_slots demands 4 slots (3 made frames) on every game frame
    // and never steps down, and on a 75 ms hitch it still synthesizes 3 made frames across the spike.
    refresh_mhz = 120000;
    const int64_t period = (int64_t)(1e12 / refresh_mhz);
    int64_t next = 1000000000LL + period;
    float t[kMaxMult];
    int64_t at[kMaxMult];
    const int n_hitch = auto_slots(1000000000LL, 1075000000LL, period, next, t, at, auto_cap());
    std::fprintf(stderr, "FAIL: gpu/vk/framegen_auto.h missing: Auto at 120 Hz has no Visual FPS target clamping, "
                 "no overload step-down (auto_cap() stays %d), and synthesizes %d frames across a 75 ms hitch\n",
                 auto_cap(), n_hitch);
    return 1;
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    fg_cpp = ROOT / "gpu" / "vk" / "vk_framegen.cpp"
    source = fg_cpp.read_text(encoding="utf-8")
    decl = source.index("int display_refresh_mhz();")
    if source.find("namespace {") < decl:
        raise SystemExit("display_refresh_mhz is declared in the unnamed namespace: vk_main.cpp's is another function")

    auto_header = ROOT / "gpu" / "vk" / "framegen_auto.h"
    has_header = auto_header.exists()
    inc = f'#include "{auto_header.resolve().as_posix()}"\n' if has_header else ""
    body = GUARD_MAIN if has_header else MAIN_MISSING_GUARD
    fixture = PREFIX + inc + "\n".join(block(source, m) for m in ("int auto_cap()", "int multiplier()", "int auto_slots(")) + BASELINE_MAIN + body

    with tempfile.TemporaryDirectory(prefix="framegen-auto-") as tmp:
        cpp = Path(tmp) / "fixture.cpp"
        exe = Path(tmp) / "fixture"
        cpp.write_text(fixture, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", str(cpp), "-o", str(exe)], check=True)
        res = subprocess.run([str(exe)])
        if res.returncode != 0:
            sys.exit(res.returncode)

    # Wiring checks in vk_framegen.cpp, vk_menu.cpp, and menu/framegen.cpp
    for needle in ('"RX_VK_FG_AUTO_GUARD"', "menu_framegen_target()", "framegen_auto::target_period_ns",
                   "framegen_auto::target_cap", "auto_guard.step(", "framegen_auto::clamp_auto_made",
                   "if (guard_on && (dec.max_made <= 0 || dec.max_made < cap_made))",
                   "if (!on || opts.framegen != 1) fg_auto.was_auto = false;",
                   "fsr3fi::frames_wanted() != 0",
                   "const bool have_gpu_delta = !gap && fg_auto.last_gpu_ns > 0 && gpu_now >= fg_auto.last_gpu_ns;",
                   "have_gpu_delta, pace_bad"):
        if needle not in source:
            raise SystemExit(f"FAIL: vk_framegen.cpp missing {needle}")
    # (the target is the game's, read from its snapshot on any thread as Auto frame generation asks: settings_now)
    menu_fg = (ROOT / "gpu" / "vk" / "menu" / "framegen.cpp").read_text(encoding="utf-8")
    for needle in ("int menu_framegen_target() { return std::clamp(settings_now().frame_generation_target, 0, 4); }",):
        if needle not in menu_fg:
            raise SystemExit(f"FAIL: gpu/vk/menu/framegen.cpp missing {needle}")
    gfx_mod = (ROOT / "game" / "mods" / "graphics" / "mod.toml").read_text(encoding="utf-8")
    for needle in ('id = "frame_generation_target"', 'label = "Visual FPS target"'):
        if needle not in gfx_mod:
            raise SystemExit(f"FAIL: game/mods/graphics/mod.toml missing {needle}")


if __name__ == "__main__":
    main()
