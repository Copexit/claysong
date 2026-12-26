/* nn::vi for MKW (TOTKPort's nn_vi.c is bound to its renderer and TOTK's frame pacing): the default display, one
   layer, and the display's vsync event, signaled at 60 Hz by a host thread. HDR and VRR are reported unsupported,
   so the game takes its SDR path. Frames are paced at the native NVN layer's window acquire (the end of this file). */
#include "hos.h"
#include "../game/game.h"   /* (the game's hooks: GAME_PHASE_ACQUIRE at the window acquire, hos_vi_native_acquire) */
#include "../gpu/vk/vk_api.h"
#include "background_pause.h"   /* (Pause in background: the game held at its frame's acquire) */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef CLAYSONG_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/claysong_env.h"
#endif
#include "game_settings.h"   /* the game's settings snapshot */

void hos_system_event_init(uint64_t key, int autoclear);   /* nn_os_sync.c */
void hos_system_event_signal(uint64_t key);

static uint64_t display, layer;
static uint64_t vsync_events[8];
static volatile LONG nvsync;
static HANDLE vsync_thread;

static int fps_max(void);   /* (below: HOS_FPS_MAX) */
/* (claysong) The ticker's wait. hos_sleep_ns under a millisecond yields in a loop until the time (hos_thread.c), so an
   uncapped ticker (1 ms period) spun a core. This waits on a thread-local high-resolution waitable timer instead, as
   sleep_ns does for the game's own sleeps; the timer cannot be made: hos_sleep_ns. HOS_VSYNC_YIELD=1: hos_sleep_ns
   always, as before */
static void vsync_wait_ns(int64_t ns) {
    static _Thread_local HANDLE timer;
    static _Thread_local int tried;
    if (!tried) {
        tried = 1;
        timer = CreateWaitableTimerExW(NULL, NULL, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
        if (!timer) hos_log("vi: the vsync ticker has no high-resolution timer: it waits by yielding");
    }
    if (timer) {
        LARGE_INTEGER due;
        due.QuadPart = -(ns / 100 > 0 ? ns / 100 : 1);   /* relative, 100 ns units */
        if (SetWaitableTimerEx(timer, &due, 0, NULL, NULL, NULL, 0)) {
            WaitForSingleObject(timer, INFINITE);
            return;
        }
    }
    hos_sleep_ns(ns);
}
static void vsync_sleep(int64_t ns) {
    static int yield = -1;   /* (read once: only the ticker calls this) */
    if (yield < 0) yield = env_on("HOS_VSYNC_YIELD");
    if (yield) hos_sleep_ns(ns);
    else vsync_wait_ns(ns);
}
static DWORD WINAPI vsync_main(void *p) {
    (void)p;
    int64_t next = hos_now_ns() + 1000000000LL / fps_max();
    for (;;) {
        const int64_t period = 1000000000LL / fps_max();   /* (each tick: the menu's cap changes in play) */
        const int64_t now = hos_now_ns();
        if (next > now) vsync_sleep(next - now);
        next += period;
        if (next < hos_now_ns()) next = hos_now_ns() + period;   /* (fell behind: no burst of vsyncs) */
        for (LONG i = 0; i < nvsync; i++) hos_system_event_signal(vsync_events[i]);
    }
    return 0;
}

/* nn::vi::Initialize() */
HLE(_ZN2nn2vi10InitializeEv) {}

/* nn::vi::OpenDefaultDisplay(nn::vi::Display**) -> Result */
HLE(_ZN2nn2vi18OpenDefaultDisplayEPPNS0_7DisplayE) {
    if (!display) display = hos_sys_alloc(0x100, 16);
    G64(ARG(0)) = display;
    RET(0);
}

/* nn::vi::CreateLayer(nn::vi::Layer**, nn::vi::Display*) -> Result */
HLE(_ZN2nn2vi11CreateLayerEPPNS0_5LayerEPNS0_7DisplayE) {
    if (!layer) layer = hos_sys_alloc(0x100, 16);
    G64(ARG(0)) = layer;
    RET(0);
}

/* nn::vi::GetDisplayVsyncEvent(nn::os::SystemEventType*, nn::vi::Display*) -> Result */
HLE(_ZN2nn2vi20GetDisplayVsyncEventEPNS_2os15SystemEventTypeEPNS0_7DisplayE) {
    hos_system_event_init(ARG(0), 1);
    {   /* (claysong) under a lock: two threads checked the count at once and wrote past the table */
        static SRWLOCK vsync_lock = SRWLOCK_INIT;
        AcquireSRWLockExclusive(&vsync_lock);
        if (nvsync < (LONG)(sizeof vsync_events / sizeof vsync_events[0])) {
            vsync_events[nvsync] = ARG(0);
            InterlockedIncrement(&nvsync);
        }
        ReleaseSRWLockExclusive(&vsync_lock);
    }
    if (!vsync_thread) vsync_thread = CreateThread(NULL, 0, vsync_main, NULL, 0, NULL);
    RET(0);
}

/* nn::vi::QueryDisplayHdrStatus(bool* on, HdrOutputFormat*, unsigned short* max nits, Display const*) -> Result */
/* (claysong) the Insert menu's HDR set to Native on an HDR10 swapchain: an HDR10 display (format 1, which makes the game present PQ
   codes in 10 bits) of the menu's peak; otherwise SDR, as a desktop window is */
HLE(_ZN2nn2vi21QueryDisplayHdrStatusEPbPNS0_15HdrOutputFormatEPtPKNS0_7DisplayE) {
    const LsRendererStatus *st = rx_status();   /* (#2434: the renderer's status; SDR with none) */
    const int native = st ? st->hdr_native : 0;
    *(uint8_t *)GP(ARG(0)) = (uint8_t)native;
    if (ARG(1)) G32(ARG(1)) = native ? 1 : 0;
    if (ARG(2)) *(uint16_t *)GP(ARG(2)) = native ? (uint16_t)hos_setting_clamp(HOS_SETTING(hdr_peak_brightness, 1000), 400, 4000) : 0;
    static int logged = -1;
    if (logged != native) logged = native, hos_log("vi: QueryDisplayHdrStatus -> %s", native ? "HDR10 (the game's native HDR)" : "SDR");
    RET(0);
}
/* nn::vi::QueryDisplayHdrPaperWhite(unsigned short*, Display const*) -> Result */
HLE(_ZN2nn2vi25QueryDisplayHdrPaperWhiteEPtPKNS0_7DisplayE) {
    const LsRendererStatus *st = rx_status();
    *(uint16_t *)GP(ARG(0)) = (st && st->hdr_native) ? (uint16_t)hos_setting_clamp(HOS_SETTING(hdr_paper_white, 203), 80, 400) : 203;
    RET(0);
}
/* nn::vi::QueryDisplayVrrSupported(bool*, Display const*) -> Result */
HLE(_ZN2nn2vi24QueryDisplayVrrSupportedEPbPKNS0_7DisplayE) {
    *(uint8_t *)GP(ARG(0)) = 0;
    RET(0);
}
HLE(_ZN2nn2vi23SetDisplayVrrCapabilityEPNS0_7DisplayEb) { RET(0); }
HLE(_ZN2nn2vi28SetLayerExtendedSwapIntervalEPNS0_5LayerEii) { RET(0); }
HLE(_ZN2nn2vi30ClearLayerExtendedSwapIntervalEPNS0_5LayerE) { RET(0); }

/* nn::vi::GetNativeWindow(void**, nn::vi::Layer*) -> Result: a window object (NVN builds its window on it; the
   native NVN layer only keeps the pointer) */
HLE(_ZN2nn2vi15GetNativeWindowEPPvPNS0_5LayerE) {
    static uint64_t window;
    if (!window) window = hos_sys_alloc(0x100, 16);
    G64(ARG(0)) = window;
    hos_log("vi: GetNativeWindow -> %#llx", (unsigned long long)window);
    RET(0);
}

/* ---- frame pacing for the native NVN layer's window (nvn_native.c) ----
   The game acquires a window texture before each frame and presents it after; on the console the acquire blocks
   while every texture waits for the display. Here the acquire waits for the frame's display time: the present
   interval's vsyncs (1: 60 fps, 2: 30) after the last present, so the game runs at the display's rate.
   HOS_NO_PACING=1: as fast as it can. */
static volatile int present_interval = 1;
/* (claysong) The frame rate cap past the console's 60, the Insert menu's Game frame rate cap (frame_rate_cap=): the display pacing's
   interval, the game's own limiter (+0xfc) and the vsync event go up to it, and the game's time step is the frames' own time
   (realtime_step), so the game is not sped up. Uncapped is a cap of 1000 (FPS_UNCAPPED), the pacing's 1 ms: the frames
   come as fast as the PC makes them (a display that waits for its refresh, V-Sync On, still holds them to its rate).
   The row applies in play: fps_refresh reads it (frame_rate_cap) at each present, and realtime_step gives the game back its
   own limiter and step when the cap returns to 60. HOS_FPS_MAX=30, 45 or <61-1000> goes over the row for a run.
   No row selection or override: 60, as on the console. */
enum { FPS_UNCAPPED = 1000, FPS_MOVIE = 240 };   /* (FPS_MOVIE: the pacing while a movie plays, issue #73, below) */
/* (claysong, issue #73: the wall time of the movie player's last update, ns, 0 before the first: the game side stamps it
   at each update of a movie player (the site movie.frameCount, f_83b7c710; game/game.h game_movie_seen_ns) and
   fps_refresh watches it at each present. Fresh means a movie is playing: the player takes at most one picture per update, and at the console's 60 the
   updates follow a 60 fps loop that lands short of the movie's 59.95 pictures a second, so pictures get skipped: on a
   Deck OLED 48.3 acquisitions/s at cap 60 skipped 1,055-1,156 of the intro's 5,947, and 54/s at cap 240 skips 526-585
   (later movies 4-86 of 1,800), game clock 0.998-1.005, picture and sound within 34 ms. A movie that stops updates for
   over MOVIE_STALE_NS is over: fps_refresh comes back to the game's cap, so play keeps the 60 the game asked for) */
static const int64_t MOVIE_STALE_NS = 250000000LL;   /* (a quarter second: three 60 fps frames of grace) */
static int fps_now;   /* (the cap this present runs at, 0 before the first: fps_refresh; atomic relaxed) */
/* (a cap under 10 is the console's 60; 10 to 14 run at their own frame time, game time keeping the clock: game-core
   video.rs slowest_rate) */
enum { FPS_LOWEST = 10 };
static int fps_of(int want) { return want < FPS_LOWEST ? 60 : want > FPS_UNCAPPED ? FPS_UNCAPPED : want; }
static void fps_refresh(void) {
    /* (stable frame_rate_cap= values, starting at -2 for 45 and -1 for 30, 7 Custom (frame_rate_cap_custom=30..240),
       8..14 display/FG divisor presets (40, 48, 50, 72, 80, 100, 180); unknown values use 60.
       The options file's until the renderer answers, HOS_FPS_MAX over both) */
    static const int caps[] = {45, 30, 60, 90, 120, 144, 165, 240, FPS_UNCAPPED, 0, 40, 48, 50, 72, 80, 100, 180};
    enum { FIRST_CAP = -2, LAST_CAP = FIRST_CAP + (int)(sizeof caps / sizeof caps[0]) - 1, CUSTOM_CAP = 7 };
    static int env, start, start_custom, movie_pace;
    static int env_set;   /* (HOS_FPS_MAX's number as set, for the start line below; env 0: unset) */
    static int read_state = 0;   /* (0: uninitialized, 1: initializing, 2: ready) */
    if (__atomic_load_n(&read_state, __ATOMIC_ACQUIRE) != 2) {
        int expected = 0;
        if (__atomic_compare_exchange_n(&read_state, &expected, 1, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
            const char *e = getenv("HOS_FPS_MAX");
            env_set = e ? atoi(e) : 0;
            env = e ? fps_of(env_set) : 0;
            start = HOS_SETTING_START(frame_rate_cap, 0);
            start_custom = HOS_SETTING_START(frame_rate_cap_custom, 45);
            movie_pace = env_on_or("HOS_MOVIE_PACE", 1);   /* (0: the movie pacing off) */
            /* (claysong, issue 1113: off for a run that records or plays an input recording from its start, whose frames are the
               game clock's at the 60 cap: a movie's wall-clock pacing would leave the Per frame step, and its frames with it) */
            const char *rec = getenv("HOS_INPUT_RECORD"), *play = getenv("HOS_INPUT_PLAY");
            if (movie_pace && ((rec && *rec) || (play && *play))) {
                movie_pace = 0;
                hos_log("vi: no movie pacing in a run that records or plays an input recording (HOS_INPUT_RECORD, HOS_INPUT_PLAY)");
            }
            __atomic_store_n(&read_state, 2, __ATOMIC_RELEASE);
        } else {
            while (__atomic_load_n(&read_state, __ATOMIC_ACQUIRE) != 2) {
#if defined(__x86_64__) || defined(__i386__)
                __builtin_ia32_pause();
#elif defined(__aarch64__)
                __asm__ __volatile__("yield");
#endif
            }
        }
    }
    const int i = env ? 0 : HOS_SETTING(frame_rate_cap, start);
    const int custom_raw = i == CUSTOM_CAP ? HOS_SETTING(frame_rate_cap_custom, start_custom) : 0;
    const int custom = custom_raw < 30 ? 30 : custom_raw > 240 ? 240 : custom_raw;
    const int row = env ? env : i == CUSTOM_CAP ? custom : i >= FIRST_CAP && i <= LAST_CAP ? caps[i - FIRST_CAP] : 60;
    int v = row;
    {   /* (once, at the first present: the cap in effect and where it came from. HOS_FPS_MAX under 10 (0 too) is a 60 cap, not
           uncapped: uncapped is HOS_FPS_MAX=1000. A cap of 60 logs nothing below, so a run reads its cap here) */
        static int told;
        if (!__atomic_exchange_n(&told, 1, __ATOMIC_RELAXED))
            hos_log("vi: frame rate cap %d (HOS_FPS_MAX %s%d%s)", row, env ? "=" : "unset: the menu's row, ", env ? env_set : row,
                    env && env_set < FPS_LOWEST ? ": under 10 means 60; uncapped is 1000" : "");
    }
    /* (issue #73: while a movie's player is updating, pace at FPS_MOVIE even at the console's cap: its pictures come one
       per update and the updates follow the frame loop, so a 60 fps loop undersupplies a 59.95-picture-second movie.
       Raised at each present and lowered a quarter second after the movie's last update: a game not playing a movie
       keeps exactly the cap it asked for, and one decision per present keeps the cap steady through the present (the
       limiter's raise and restore below read fps_max() more than once). A cap the row or HOS_FPS_MAX set above 60 is
       left alone - the player asked for its own pacing. Measured on a Deck OLED at cap 240: intro skips 1,055 -> 567
       of 5,947, the title's looped movies 4-86 of 1,800, game clock 0.998-1.005; middle caps measured worse than both
       ends (cap 73 skipped 1,216, later movies 465/275), so jump straight to 240 rather than nudge past 60) */
    if (movie_pace && row == 60) {
        const int64_t seen = game_movie_seen_ns();
        if (seen && hos_now_ns() - seen < MOVIE_STALE_NS) v = FPS_MOVIE;
    }
    const int was = __atomic_load_n(&fps_now, __ATOMIC_RELAXED);
    if (v == was) return;
    __atomic_store_n(&fps_now, v, __ATOMIC_RELAXED);
    if (v == FPS_MOVIE && row == 60) hos_log("vi: a movie is playing: the frame rate goes to %d for it (HOS_MOVIE_PACE=0 leaves it)", FPS_MOVIE);
    else if (was == FPS_MOVIE && row == 60) hos_log("vi: the movie is over: back to the game's frame rate cap 60");
    else if (v == FPS_UNCAPPED) hos_log("vi: frame rate uncapped: pacing, the game's limiter and its time step follow the frames");
    else if (v != 60) hos_log("vi: frame rate cap %d: pacing, the game's limiter and its time step follow it", v);
    else if (was) hos_log("vi: frame rate cap 60: the game's own limiter and step");
}
static int fps_max(void) {
    int v = __atomic_load_n(&fps_now, __ATOMIC_RELAXED);
    if (!v) {
        fps_refresh();
        v = __atomic_load_n(&fps_now, __ATOMIC_RELAXED);
    }
    return v;
}
static int64_t next_frame_at, window_start, frames_in_window;
static volatile LONG64 presents;
int hos_vi_native_interval(Ctx *c, int requested) {
    (void)c;
    /* (claysong) the game's frame-rate controller asks for 2, 3 or 4 vsyncs a frame whenever one runs long (480 changes a minute
       in ForestFolk): paced to them, frames snapped to 33, 50 and 67 ms, the stutter, and the frame rate sat far under what the
       PC managed. With game time following the clock (the Insert menu's Real time, realtime_step), a frame is shown as soon
       as it is ready, 60 at most; the game still reads back its own interval. HOS_GAME_INTERVAL=1, or Game speed Per frame:
       paced to the game's interval, as before */
    static int game_interval = -1;
    if (game_interval < 0) game_interval = env_on("HOS_GAME_INTERVAL");
    const int clamped = requested < 1 ? 1 : requested > 4 ? 4 : requested;
    /* (claysong) A cap below 60 has its own display period; applying the game's interval would divide that rate again.
       Lower caps keep real time even when the saved Game speed is Per frame. */
    fps_refresh();
    present_interval = fps_max() < 60 ? 1 : game_interval || !HOS_SETTING(game_speed, 1) ? clamped : 1;
    return requested;
}
/* (claysong) The window's textures as the console's display queue has them: each present is shown at its display
   time, the later of its present and one interval after the frame shown before it, and a texture is free again once
   the frame presented after it is shown. The acquire of a frame waits for its texture: with `active` textures, the
   texture of the frame `active` back, freed when the frame after that one is shown. With three (the game) a frame slower
   than the display waits for nothing and a fast one is held to the display's rate, two frames queued at most;
   the acquire waited for one interval after the last present before (two textures' behaviour), which held every
   frame over 16.7 ms to the next vsync step (gameplay at 27 ms frames, 5 ms of them in this sleep). HOS_VI_DOUBLE=1:
   that behaviour */
static int64_t shown_at[16];
static volatile LONG64 shown_count;
/* (claysong) The frame phase GAME_PHASE_ACQUIRE (game/phases.h) runs first, on the game's main thread, once a game frame
   in every state, with the frame's number (the acquisitions before it). Here because:
   - the main thread acquires a window texture once a frame in play, menus, pause, loading and movies alike, and
     this host code is the first the acquire runs;
   - it is outside the game's locks, as far as is known: the console blocks right here until a texture is free, which is
     why the pacing below sleeps here and not in the present (nvn_native.c's nvnWindowAcquireTexture: the game presents
     with locks held), and the pacing has slept here for up to a frame on every frame since. Not proven for every lock: a
     Tracy capture of play, pause, a load and a movie would show a worker waiting on the main thread across it;
   - before the HOS_NO_PACING and first-frame returns, so it runs paced or not, and before the sleep, whose end it does not
     move: the time callbacks take comes out of the frame's wait (`until` comes from next_frame_at and shown_at, which only
     hos_vi_native_presented writes, on this same thread, so a callback cannot move it; `now` is read after them);
   - nvnWindowAcquireTexture has given the thread's virtual core up around this function, so a callback leaves the core to
     the game's workers meanwhile; one that calls into the game goes through game_call, which takes a core back first.
   With nothing added it costs one relaxed load.
   (claysong) Pause in background holds the game here first, for the same reasons, before the frame's phase and its
   pacing (host/background_pause.c): the frame after a hold is paced from its end. */
volatile int64_t hos_acquire_cpu_ns;   /* (the frame trace's acquire_cpu_ms: host/rx_backend.c main_thread_times) */
void hos_vi_native_acquire(int active) {
    hos_background_pause_point();
    static uint64_t acquired;   /* (the main thread's alone) */
    /* (claysong) the phase's CPU time on this thread while the FPS counter's Breakdown or the frame trace times the
       frame: the game side's whole frame of the mods, what the mod runtime adds to the main thread */
    extern volatile int hos_fps_timing;
    int64_t hos_thread_cpu_ns(void);   /* (host/hos_thread.c) */
    const int timed = __atomic_load_n(&hos_fps_timing, __ATOMIC_RELAXED);
    const int64_t cpu0 = timed ? hos_thread_cpu_ns() : 0;
    game_phase_run(GAME_PHASE_ACQUIRE, acquired++);
    if (timed) InterlockedAdd64(&hos_acquire_cpu_ns, hos_thread_cpu_ns() - cpu0);
    static int no_pacing = -1, double_buffered = -1;
    if (no_pacing < 0) no_pacing = env_on("HOS_NO_PACING");
    if (double_buffered < 0) double_buffered = env_on("HOS_VI_DOUBLE");
    if (no_pacing || !next_frame_at) return;
    int64_t until = next_frame_at;
    if (!double_buffered && active >= 2) {
        const int64_t n = shown_count, frame = n - active + 1;   /* (the frame whose showing frees this texture) */
        until = frame >= 0 && frame < n ? shown_at[frame & 15] : 0;
    }
    const int64_t now = hos_now_ns();
    if (until > now) {
        extern volatile int64_t hos_acquire_slept_ns;   /* (host/hos_thread.c: the FPS counter's Breakdown, its pacing) */
        extern volatile int hos_fps_timing;
        hos_sleep_ns(until - now);
        if (hos_fps_timing) InterlockedAdd64(&hos_acquire_slept_ns, hos_now_ns() - now);
    }
}
/* (mkw-recomp) MKW's frame pacer (0x806bcbb0, x19 when it sets the interval: nvn_native.c): its measured frame time
   (+0x128, ticks), its running excess (+0x218) and interval (+0x214), logged with the frame rate */
volatile uint64_t hos_mkw_pacer;
/* HOS_SCAN_DT=<file prefix> (diagnostic): writes every float in guest memory between ~0.015 and ~0.04, with its
   address, four times 300 presents apart: the game's frame step is either one exact 1/60 or follows the frames */
static void scan_dt(long long presents) {
    static long long first; static const char *prefix; static int scans, read_env;
    if (!read_env) read_env = 1, prefix = getenv("HOS_SCAN_DT");
    if (!prefix) return;
    if (!first) {   /* (once <prefix>go exists) */
        if (presents % 60) return;
        char go[512];
        snprintf(go, sizeof go, "%sgo", prefix);
        FILE *g = fopen(go, "r");
        if (!g) return;
        fclose(g);
        first = presents;
    }
    if (presents < first + scans * 300 || scans >= 4) return;
    char name[512];
    snprintf(name, sizeof name, "%s%d.txt", prefix, scans++);
    FILE *f = fopen(name, "w");
    if (!f) return;
    size_t hits = 0;
    for (uint64_t a = 0x80000000ULL; a < 0x2000000000ULL && hits < 4000000;) {
        MEMORY_BASIC_INFORMATION m;
        if (!VirtualQuery(GP(a), &m, sizeof m)) break;
        const uint64_t size = m.RegionSize;
        if (m.State == MEM_COMMIT && (m.Protect & PAGE_READWRITE)) {
            const uint32_t *w = (const uint32_t *)m.BaseAddress;
            for (size_t i = 0; i < size / 4; i++)
                if (w[i] >= 0x3c800000 && w[i] <= 0x3d230000) {
                    fprintf(f, "%llx %08x\n", (unsigned long long)((uint8_t *)&w[i] - (uint8_t *)GP(0)), w[i]);
                    if (++hits >= 4000000) break;
                }
        }
        a = (uint64_t)((uint8_t *)m.BaseAddress - (uint8_t *)GP(0)) + size;
    }
    fclose(f);
    hos_log("vi: scan %s: %zu floats", name, hits);
}
/* (claysong) Game time follows the clock. The engine steps every frame by ratio = 60 / <the graphics module's nominal fps,
   an int at +0x2c8> (main+0x6e6cc4, f_83b6e300 makes seconds = ratio / 60 and the rest), so at 50 fps the game ran at 83%
   speed: walking the same 8 s at 52 and 33 fps went as far as those rates. Each present writes the rate of the last 5
   display intervals there, the rounding error carried to the next frame so that no time is lost; a step is at most
   1/15 s, as TotK Recomp's frame_rate.c (slower frames slow the game down, as on the console), at least 1/60 s (the game's
   own limit holds it at 60). The Game speed's Per frame: the shipping whole steps. The step is the game side's (game/game.h
   game_presented, game/crates/game-core's video), called from realtime_step below; the host keeps the pacing and the
   renderer's rows (the dynamic resolution, the scene format). */
volatile int hos_fixed_resolution = 0;   /* (the hook sites dynres.* and render.fixedScale* read these: game/crates/game-core's render) */
volatile uint32_t hos_fixed_scale_bits = 0x3f800000;   /* (HOS_RES_SCALE: the fixed path's scale) */
static volatile int hos_res_scale_live_override = 0;
static volatile int hos_res_scale_live_pct = 0;

static int hos_res_scale_boot_base_pct(void) {
    static int base = 0;
    if (!base) {
        const char *pct_e = getenv("HOS_SCREEN_SCALE_PCT");
        int b = (pct_e && *pct_e) ? atoi(pct_e) : 50;
        if (b < 20 || b > 100) b = 50;
        base = b;
    }
    return base;
}

static long hos_read_mem_avail_kb(void) {
#if defined(__linux__) || defined(__ANDROID__)
    FILE *f = fopen("/proc/meminfo", "r");
    if (!f) return -1;
    char line[128];
    long kb = -1;
    while (fgets(line, sizeof line, f)) {
        if (!strncmp(line, "MemAvailable:", 13)) {
            kb = strtol(line + 13, NULL, 10);
            break;
        }
    }
    fclose(f);
    return kb;
#else
    return -1;
#endif
}

int hos_res_scale_pct_get(void) {
    if (hos_res_scale_live_override && hos_res_scale_live_pct > 0)
        return hos_res_scale_live_pct;
    const int base = hos_res_scale_boot_base_pct();
    float s = 1.0f;
    const char *e = getenv("HOS_RES_SCALE");
    if (e && *e) {
        s = (float)atof(e);
    } else {
        uint32_t bits = hos_fixed_scale_bits;
        memcpy(&s, &bits, 4);
    }
    if (s <= 0.0f) s = 1.0f;
    int pct = (int)(s * (float)base + 0.5f);
    if (pct < 1) pct = 1;
    if (pct > 100) pct = 100;
    return pct;
}

int hos_res_scale_pct_set(int pct) {
    if (pct < 20) pct = 20;
    if (pct > 60) pct = 60;
    const int cur_pct = hos_res_scale_pct_get();
    if (pct > cur_pct) {
        const long avail_kb = hos_read_mem_avail_kb();
        if (avail_kb >= 0 && avail_kb < 921600L) {
            hos_log("vi: HOS_RES_SCALE_PCT=%d refused (MemAvailable=%ld KB < 921600 KB), keeping %d",
                    pct, avail_kb, cur_pct);
            return cur_pct;
        }
    }
    const int base = hos_res_scale_boot_base_pct();
    float scale = (float)pct / (float)base;
    if (scale > 1.0f) {
        scale = 1.0f;
        if (pct > base) pct = base;
    }
    uint32_t bits = 0x3f800000u;
    memcpy(&bits, &scale, 4);
    hos_fixed_scale_bits = bits;
    hos_res_scale_live_pct = pct;
    hos_res_scale_live_override = 1;
    hos_log("vi: live HOS_RES_SCALE_PCT=%d (base=%d%% -> scale=%.4f)", pct, base, scale);
    return pct;
}
volatile int hos_dynres_runs = 0;   /* (the dynamic path's frames: it fills fields the 3D reads, +8 +16 +168) */
volatile int hos_scene_rgba16f = 0;   /* (the scene buffer RGBA16F, not R11G11B10F, f_80672260: the hook site render.sceneFormat; a
                                         mod asked for it (hos_scene_rgba16f_wanted: the hdr system mod's tone mapper) and
                                         HDR is Native. The renderer asks for it, MkwVkHost.scene_rgba16f) */
volatile int hos_scene_rgba16f_wanted = 0;   /* (set by the game side: game/crates/game-core's render::want_scene_rgba16f) */
volatile uint64_t hos_step_probe = 0;   /* (f_80706be0's object, set by the lifted code when the frame-time hook is in this build; its
                                            +0xd58 is the game clock in 1/60 s: the site frame.stepProbe, game/sites/sites.toml) */
volatile uint32_t hos_frame_seconds_bits = 0;   /* (the frame's seconds as a float's bits for that hook, 0: the game's own step; the
                                                   value frame.seconds the frame.stepDivide and frame.globalStepDivide sites' inline rules read) */
volatile uint64_t hos_res_module = 0;   /* (f_831f3200's object, whose +0xe5c is the 3D's scale: the site render.fixedScaleFlags) */
static void realtime_step(int64_t now) {
    fps_refresh();   /* (the menu's Game frame rate cap, in play: this present and the pacing after it run at it) */
    /* (Resolution 100% from the start: the fixed path skipped the dynamic block from the first frame, its fields stayed
       unset and the 3D came out black. The dynamic path runs a few frames first, as when the menu turns it on in game) */
    const LsRendererStatus *st = rx_status();   /* (#2434: the renderer's status; with none, dynamic and SDR) */
    static int scene_1to1 = -1, native_hud = -1;
    if (scene_1to1 < 0) scene_1to1 = env_on("HOS_SCENE_1TO1");
    if (native_hud < 0) native_hud = env_on("HOS_NATIVE_HUD") || env_on("RX_VK_DIRECT_NATIVE_OUT");
    hos_fixed_resolution = (scene_1to1 || native_hud || hos_res_scale_live_override || !(st ? st->dynres : 1)) && hos_dynres_runs >= 30;
    hos_scene_rgba16f = hos_scene_rgba16f_wanted && st && st->hdr_native;
    if (!hos_res_scale_live_override) {   /* (the Insert menu's Resolution: the fixed path's scale in 1/10000, live; HOS_RES_SCALE
           below stays over it) */
        if ((scene_1to1 || native_hud) && !getenv("HOS_RES_SCALE")) {
            hos_fixed_scale_bits = 0x3f800000u;   /* 1.0f: matches output.sceneSize directly */
        } else {
            const int scale = st ? st->dynres_scale : 0;
            if (scale > 0 && !getenv("HOS_RES_SCALE")) {
                const float v = scale / 10000.0f;
                memcpy((void *)&hos_fixed_scale_bits, &v, 4);
            }
        }
    }
    {
        static int read_scale;
        if (!read_scale) {
            read_scale = 1;
            if (!hos_res_scale_live_override && getenv("HOS_RES_SCALE")) {
                float v = (float)atof(getenv("HOS_RES_SCALE"));
                memcpy((void *)&hos_fixed_scale_bits, &v, 4);
            }
        }
    }
    {   /* HOS_RES_LOG=1: the 3D's scale every 300 presents. +0xe20: flags (bit 3: 0.75, bit 4: 0.5 in place of the scale),
           +0xe2c bit 3: recompute asked, +0xe50/+0xe54/+0xe58: the sizes the scale is taken against, +0xe5c: the scale */
        static int on = -1;
        static long long n;
        if (on < 0) on = env_on("HOS_RES_LOG");
        const uint64_t m = hos_res_module;
        if (on && m && !(n++ % 300)) {
            float f[4], s;
            memcpy(f, GP(m + 0xe50), sizeof f);
            memcpy(&s, (const void *)&hos_fixed_scale_bits, 4);
            hos_log("vi: res: fixed %d (scale %.3f), +0xe20 %llx, +0xe2c %x, +0xe50 %.0f %.0f %.0f, 3D scale %.3f", hos_fixed_resolution, s,
                    (unsigned long long)*(uint64_t *)GP(m + 0xe20), *(uint32_t *)GP(m + 0xe2c), f[0], f[1], f[2], f[3]);
        }
    }
    /* (the game's part: the Camera and Game speed rows read, the engine's frame limiter, its nominal rate and the frame's
       seconds: game/game.h game_presented, at the cap this present runs at) */
    game_presented(now, (uint32_t)fps_max());
}
/* HOS_PRESENT_TRACE=<csv>: native game present-call returns, not GPU completion or display times.
   Uses the existing frame ID/clock; a forced stop can lose the last second of buffered present records. */
int hos_vi_present_trace_enabled(void) {
    static int enabled = -1;
    if (enabled < 0) {
        const char *path = getenv("HOS_PRESENT_TRACE");
        enabled = path && *path;
    }
    return enabled;
}
static void present_trace(int64_t frame, int64_t now, const int64_t phases[4]) {
    static FILE *file;
    static char buffer[64 * 1024];
    static int looked;
    static int64_t last, flushed;
    if (!looked) {
        const char *path = getenv("HOS_PRESENT_TRACE");
        looked = 1;
        if (path && *path) {
            file = fopen(path, "w");
            if (!file) hos_log("vi: could not open present trace %s", path);
        }
        if (file) {
            setvbuf(file, buffer, _IOFBF, sizeof buffer);
            fputs("frame,return_ns,interval_ns,present_begin_ns,renderer_begin_ns,renderer_end_ns,vcore_back_ns\n", file);
            flushed = now;
        }
    }
    if (!file) return;
    fprintf(file, "%lld,%lld,%lld,%lld,%lld,%lld,%lld\n", (long long)frame, (long long)now,
            (long long)(frame > 1 ? now - last : 0), (long long)phases[0], (long long)phases[1],
            (long long)phases[2], (long long)phases[3]);
    last = now;
    if (now - flushed >= 1000000000LL) {
        fflush(file);
        flushed = now;
    }
}
void hos_vi_native_presented(const int64_t phases[4]) {
    static long long scan_n;
    scan_dt(++scan_n);
    {   /* HOS_FRAME_SLEEP_MS (diagnostic): slower frames, for game speed against frame rate */
        static int ms = -1;
        if (ms < 0) ms = getenv("HOS_FRAME_SLEEP_MS") ? atoi(getenv("HOS_FRAME_SLEEP_MS")) : 0;
        if (ms) hos_sleep_ns(ms * 1000000LL);
    }
    const int64_t now = hos_now_ns();
    realtime_step(now);   /* (first: it reads the menu's cap, fps_refresh) */
    const int64_t period = 1000000000LL / fps_max() * present_interval;
    /* (behind by more than a frame: the next one is paced from now, with no burst to catch up) */
    next_frame_at = next_frame_at && now - next_frame_at < period ? next_frame_at + period : now + period;
    {   /* (the display queue: this frame is shown one interval after the last, or now when the display waits) */
        const int64_t n = shown_count, last = n ? shown_at[(n - 1) & 15] : 0;
        shown_at[n & 15] = last + period > now ? last + period : now;
        shown_count = n + 1;
    }
    const int64_t n = InterlockedIncrement64(&presents);
    present_trace(n, now, phases);
    {   /* HOS_MKW_INTERVAL=<0|1|2>: the interval MKW's pacer is held at, through its own override (+0x210, any
           non-zero value is used as the interval): 1 (the default): a steady 60 fps; 2: 30; 0: the game's choice,
           which with frames between 16.7 and 33 ms swings between the two (25-27 fps, stutters). Its timing counts
           vsyncs, so an interval the renderer cannot keep slows the game down rather than dropping frames */
        static int forced = -1;
        if (forced < 0) forced = getenv("HOS_MKW_INTERVAL") ? atoi(getenv("HOS_MKW_INTERVAL")) : 1;
        if (hos_mkw_pacer && forced >= 0 && forced <= 2) G32(hos_mkw_pacer + 0x210) = (uint32_t)forced;
    }
    if (!window_start) window_start = now;
    frames_in_window++;
    /* (present-to-present intervals of the window, in buckets: which frames miss their vsync) */
    static int64_t last_present;
    static int hist[6];
    if (last_present) {
        const int64_t d = now - last_present;
        hist[d < 15500000 ? 0 : d < 17800000 ? 1 : d < 22000000 ? 2 : d < 30000000 ? 3 : d < 40000000 ? 4 : 5]++;
    }
    last_present = now;
    if (now - window_start >= 5000000000LL) {
        hos_log("vi: %lld frames presented (%.1f fps over the last %.1f s, interval %d)", (long long)n,
                frames_in_window * 1e9 / (double)(now - window_start), (now - window_start) / 1e9, present_interval);
        hos_log("vi: present intervals: <15.5 ms %d, 15.5-17.8 %d, 17.8-22 %d, 22-30 %d, 30-40 %d, over 40 %d", hist[0],
                hist[1], hist[2], hist[3], hist[4], hist[5]);
        memset(hist, 0, sizeof hist);
        window_start = now, frames_in_window = 0;
        const uint64_t pacer = hos_mkw_pacer, freq = pacer ? G64(0x837de940) : 0;   /* (MKW only: nvn_native.c) */
        if (pacer && freq)
            hos_log("vi: the game's pacer: frame work %.1f ms, excess %.1f ms, interval %d",
                    (double)(int64_t)G64(pacer + 0x128) * 1e3 / (double)freq,
                    (double)(int64_t)G64(pacer + 0x218) * 1e3 / (double)freq, (int)G32(pacer + 0x214)),
            hos_log("vi: pacer raw: now %llx f0 %llx 128 %llx e8 %llx 50 %x 210 %x 22c %x freq %llu", (unsigned long long)hos_ticks(),
                    (unsigned long long)G64(pacer + 0xf0), (unsigned long long)G64(pacer + 0x128),
                    (unsigned long long)G64(pacer + 0xe8), G32(pacer + 0x50), G32(pacer + 0x210), *(const uint8_t *)GP(pacer + 0x22c),
                    (unsigned long long)freq);
    }
}
