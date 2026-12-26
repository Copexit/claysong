"""DLSS 5 at the exit (vk_dlss.cpp dlss_nr_close, called by vk_main.cpp mkwvk_close_asked): what it made is let go before
the process exits, and only once the GPU is done with every frame that used it; it is not made again after; a close where
it was never made waits for nothing; a renderer that stopped presenting is left as before, 0.5 s after its last
frame, and a GPU not done with them after 2 s. Left made, the process ended with frames that used it still on the GPU
while its library let its memory go: the driver's MMU fault and a GPU reset at about one exit in ten with DLSS 5 On.

The real dlss_nr_close, dlss_nr_idle, dlss_nr_chain's start and drop_nr's DLSS 5 part (vk_dlss.cpp), and later, free_dead
and temporal_idle's start (vk_temporal.cpp), compiled with a fake renderer: frames recorded, submitted, done on the GPU
two submissions later, each presented (temporal_idle); no SDK, GPU or game."""
import argparse
import re
from pathlib import Path
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))
from srccut import block, between

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    dlss = (ROOT / "gpu/vk/vk_dlss.cpp").read_text(encoding="utf-8")
    temporal = (ROOT / "gpu/vk/vk_temporal.cpp").read_text(encoding="utf-8")

    drop = between(dlss, "void drop_nr() {", "    drop_image(s.nr_hdr_proxy);") + "}\n"
    idle = block(dlss, "void dlss_nr_idle() {", unique=False)   # (the real one; the build without NGX has an empty one later)
    chain = between(dlss, "bool dlss_nr_chain(VkCommandBuffer cmd", "    { std::lock_guard controls(nr_controls_mutex)")
    # (past the lock: the model made once and run, as neural_render would; Off keeps it for its grace, as the chain does)
    chain += r"""    if (!nr_metrics.requested.load()) return false;
    if (!s.nr_feature) { s.nr_feature = new NVSDK_NGX_Handle{}; s.nr_params = new NVSDK_NGX_Parameter{}; ++made; }
    nr_resources.store(true);
    s.nr_last_eval = texture_frame_no();
    if (closing_started) ++evaluated_after_close;
    return true;
}
"""
    if "\nvoid dlss_nr_close() {\n" in dlss:
        close = block(dlss, "void dlss_nr_close() {", unique=False)
        close = close.replace("std::chrono::steady_clock::now()", "fake_now()")
        close = close.replace("std::this_thread::sleep_for(std::chrono::milliseconds(2))", "fake_sleep(2)")
        closing = "bool dlss_nr_closing() { return nr_closing.load(std::memory_order_acquire); }\n"
    else:   # (main before the fix: nothing is done for DLSS 5 at the exit)
        close = "void dlss_nr_close() {}\n"
        closing = "bool dlss_nr_closing() { return false; }\n"

    # (the window's close, the Insert menu's Quit and Restart now, the control bridge's quit and Windows' stop requests all
    # come through mkwvk_close_asked: DLSS 5 let go there, before Streamline's shutdown, which returns early)
    closer = block((ROOT / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8"), "void mkwvk_close_asked(void) {")
    call = re.search(r"^\s*dlss_nr_close\(\);", closer, re.M)   # (a call of its own line, not a comment's)
    streamline = closer.find("if (dlssg_shutdown()) return;")
    called = call is not None and 0 <= call.start() < streamline

    later = block(temporal, "void later(std::function<void()> f) {")
    free_dead = block(temporal, "void free_dead(bool all) {")
    tidle = between(temporal, "void temporal_idle() {", "    if (!s.holding.load(std::memory_order_relaxed)) return;") + "}\n"

    fixture = r"""
#include <atomic>
#include <chrono>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <memory>
#include <thread>
#include <mutex>
#include <string>
#include <vector>

// ---- the fake renderer: frames recorded, submitted (the timeline's signal), done on the GPU two submissions later ----
uint64_t frame_no = 0, signaled = 0, completed = 0;
uint64_t texture_frame_no() { return frame_no; }
uint64_t vk_retirement_value() { return signaled + 1; }   // (as vk_replay.cpp: a signal after every recording so far)
uint64_t vk_timeline_completed() { return completed; }
bool dlss_nr_pending();
void dlss_nr_idle();
bool dlss_nr_closing();
void dlss_fg_let_go() {}   // (DLSS FG's, test_dlss_fg_exit.py's)

namespace tp {   // (vk_temporal.cpp's chain state: its lock, its frees in waiting)
struct Dead { uint64_t frame, value; std::function<void()> fn; void free() { fn(); } };
struct State { std::mutex mu; std::atomic<bool> holding{false}; std::vector<Dead> dead; };
State& st() { static State s; return s; }
""" + later + free_dead + tidle + r"""
}  // namespace tp

// ---- vk_dlss.cpp's ----
struct NVSDK_NGX_Handle { int x = 0; };
struct NVSDK_NGX_Parameter { int x = 0; };
using VkCommandBuffer = int;
struct TemporalFrame {};
struct TemporalImage {};
struct State {
    std::mutex mu;
    NVSDK_NGX_Handle* nr_feature = nullptr;
    NVSDK_NGX_Parameter* nr_params = nullptr;
    std::shared_ptr<std::atomic<bool>> nr_retiring;
    bool nr_replacing = false, nr_restore = false;
    uint64_t nr_last_eval = 0;
};
State& st() { static State s; return s; }
std::atomic<bool> nr_refresh{false}, nr_resources{false}, nr_closing{false};
std::atomic<uint64_t> nr_close_presents{0};
struct { std::atomic<bool> requested{true}; } nr_metrics;
int made = 0, released = 0, evaluated_after_close = 0, sleeps = 0;
bool closing_started = false;
uint64_t last_use = 0, completed_at_release = 0;
std::string last_log;
void logf(const char* fmt, ...) { char b[512]; va_list a; va_start(a, fmt); vsnprintf(b, sizeof b, fmt, a); va_end(a); last_log = b; }
bool nr_preflight() { return true; }
bool temporal_wanted() { return true; }
void temporal_later(std::function<void()> f) { tp::later(std::move(f)); }
void nr_release_feature(NVSDK_NGX_Handle* f) { ++released; completed_at_release = completed; delete f; }
void NVSDK_NGX_VULKAN_DestroyParameters(NVSDK_NGX_Parameter* p) { delete p; }
bool dlss_nr_pending() { return nr_refresh.load(std::memory_order_relaxed); }
""" + drop + idle + chain + closing + r"""
// (time for the close's wait: each 2 ms it sleeps, the renderer draws a frame, when it is drawing)
std::chrono::steady_clock::time_point clock_now{std::chrono::seconds(100)};
std::chrono::steady_clock::time_point fake_now() { return clock_now; }
bool rendering = true, upscaling = true, gpu_stuck = false;
void frame() {
    if (!rendering) return;
    ++frame_no;
    if (upscaling) {   // (the chain's lock held, as temporal_upscale holds it)
        std::lock_guard lk(tp::st().mu);
        TemporalFrame f; TemporalImage out;
        if (dlss_nr_chain(0, f, false, out)) last_use = signaled + 1;   // (recorded into the next submission)
        tp::free_dead(false);   // (as temporal_upscale frees what is done, each upscaled frame)
    }
    ++signaled;                                   // (submitted)
    if (!gpu_stuck) completed = signaled >= 2 ? signaled - 2 : 0; // (the GPU two submissions behind)
    tp::temporal_idle();                          // (presented)
}
std::function<void()> on_sleep;
void fake_sleep(int ms) {
    if (on_sleep) { on_sleep(); on_sleep = nullptr; }
    ++sleeps; clock_now += std::chrono::milliseconds(ms); frame();
    if (sleeps > 5000) { std::printf("FAIL: the close still waits after 10 s (no stop)\n"); std::exit(1); }   // (not a hang)
}
""" + close + r"""
int failures = 0;
#define CHECK(c, what) do { if (!(c)) { std::printf("FAIL:%d %s\n", __LINE__, what); ++failures; } } while (0)
void fresh() {
    frame_no = signaled = completed = 0;
    tp::st().dead.clear(); tp::st().holding = false;
    st().nr_feature = nullptr; st().nr_params = nullptr; st().nr_retiring.reset(); st().nr_last_eval = 0;
    nr_resources = false; nr_closing = false; nr_close_presents = 0; nr_metrics.requested = true;
    made = released = evaluated_after_close = sleeps = 0; closing_started = false;
    last_use = completed_at_release = 0; last_log.clear();
    rendering = upscaling = true; gpu_stuck = false;
}
int main() {
    // In play: let go before the exit, after the GPU is done with its last frame, and not made again
    fresh();
    for (int i = 0; i < 60; ++i) frame();
    CHECK(made == 1 && st().nr_feature, "DLSS 5 made in play");
    closing_started = true;
    dlss_nr_close();
    CHECK(released == 1, "DLSS 5's feature let go before the process exits");
    CHECK(released == 0 || completed_at_release >= last_use, "let go only once the GPU is done with every frame that used it");
    CHECK(!st().nr_feature && !st().nr_params && !nr_resources, "nothing of DLSS 5's left made");
    CHECK(last_log.find("let go for the exit") != std::string::npos, "the exit's release said in the log");
    for (int i = 0; i < 30; ++i) frame();
    CHECK(made == 1 && evaluated_after_close == 0, "not made or run again after the close");

    // A menu or the title (no upscale): let go by the presents alone
    fresh();
    for (int i = 0; i < 60; ++i) frame();
    upscaling = false;
    for (int i = 0; i < 10; ++i) frame();
    dlss_nr_close();
    CHECK(released == 1 && completed_at_release >= last_use, "let go at the exit from a frame with no upscale");

    // DLSS 5 Off, its model kept for its grace: still let go
    fresh();
    for (int i = 0; i < 60; ++i) frame();
    nr_metrics.requested = false;
    for (int i = 0; i < 10; ++i) frame();
    dlss_nr_close();
    CHECK(released == 1 && completed_at_release >= last_use, "let go at the exit while Off within its grace");

    // Never made this run: the close waits for nothing and says nothing
    fresh();
    nr_metrics.requested = false;
    for (int i = 0; i < 60; ++i) frame();
    dlss_nr_close();
    CHECK(sleeps == 0 && released == 0 && last_log.empty(), "no wait and no line when DLSS 5 was never made");

    // A renderer that stopped presenting (hung, or Windows ending the session): left to the process's end after
    // 0.5 s with no frame, as before
    fresh();
    for (int i = 0; i < 60; ++i) frame();
    rendering = false;
    auto started = clock_now;
    dlss_nr_close();
    CHECK(clock_now - started >= std::chrono::milliseconds(500) && clock_now - started < std::chrono::milliseconds(520),
          "the wait ends 0.5 s after the last frame presented");
    CHECK(released == 0 && last_log.find("no frame presented for 0.5 s") != std::string::npos, "left as before, and said so");

    // Frames still presented, the GPU never done with them: left after 2 s at most
    fresh();
    for (int i = 0; i < 60; ++i) frame();
    gpu_stuck = true;
    started = clock_now;
    dlss_nr_close();
    CHECK(clock_now - started >= std::chrono::seconds(2) && clock_now - started < std::chrono::milliseconds(2020),
          "the wait ends after 2 s when the GPU is not done");
    CHECK(released == 0 && last_log.find("not done on the GPU within 2 s") != std::string::npos, "left, and said so");

    // The recording thread stalled inside NVIDIA's code with DLSS 5's lock held (a driver that hangs in the model's
    // making or its run): the close still ends 0.5 s after the last frame presented, without waiting for the lock
    fresh();
    for (int i = 0; i < 60; ++i) frame();
    rendering = false;
    std::atomic<bool> held{false}, let_go{false}, close_returned{false};
    std::thread recorder([&] {
        std::lock_guard lk(st().mu);
        held = true;
        while (!let_go) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    });
    while (!held) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    std::thread([&] {   // (a close that waits for the lock never returns: fail rather than hang)
        for (int i = 0; i < 5000 && !close_returned; ++i) std::this_thread::sleep_for(std::chrono::milliseconds(1));
        if (!close_returned) { std::printf("FAIL: the close waits for DLSS 5's lock, held by a stalled recording thread\n"); std::fflush(stdout); std::_Exit(1); }
    }).detach();
    started = clock_now;
    dlss_nr_close();
    close_returned = true;
    CHECK(clock_now - started >= std::chrono::milliseconds(500) && clock_now - started < std::chrono::milliseconds(520),
          "with the lock held, the wait still ends 0.5 s after the last frame presented");
    CHECK(released == 0 && last_log.find("no frame presented for 0.5 s") != std::string::npos, "left as before, and said so");
    let_go = true;
    recorder.join();

    // Never made, the lock only busy at the close's first look (DLSS's upscale takes it each frame): no line
    fresh();
    nr_metrics.requested = false;
    for (int i = 0; i < 60; ++i) frame();
    held = false; let_go = false;
    std::thread upscale([&] {
        std::lock_guard lk(st().mu);
        held = true;
        while (!let_go) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    });
    while (!held) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    on_sleep = [&] { let_go = true; upscale.join(); };
    dlss_nr_close();
    CHECK(released == 0 && last_log.empty(), "nothing said when DLSS 5 was never made and its lock was only busy");

    if (failures) { std::printf("%d checks failed\n", failures); return 1; }
    std::puts("DLSS 5 let go at the exit once its frames are done on the GPU, and not made again: PASS");
    return 0;
}
"""
    with tempfile.TemporaryDirectory(prefix="nr-exit-") as tmp:
        src = Path(tmp) / "exit.cpp"
        exe = Path(tmp) / "exit.exe"
        src.write_text(fixture, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-Wno-unused-parameter",
                        "-Wno-unused-function", str(src), "-o", str(exe)], check=True)
        code = subprocess.run([str(exe)]).returncode
    if not called:
        print("FAIL: mkwvk_close_asked does not let DLSS 5 go (dlss_nr_close) before Streamline's shutdown returns")
    sys.exit(code or (0 if called else 1))


if __name__ == "__main__":
    main()
