"""DLSS Frame Generation (NGX) at the exit (vk_dlss.cpp dlss_fg_close, called by vk_main.cpp mkwvk_close_asked): its feature is
let go before the process exits, and only once the GPU is done with every frame that used it, the ones recorded but not
submitted when the close came too. The close freed the feature once the device was idle; a frame recorded before that and
submitted after it ran on a feature already freed: the device lost (VK_ERROR_DEVICE_LOST) a moment after the player quit.

Also: not made or run again after the close; let go from a frame with no frame generation (Off, a menu); a close where it was
never made waits for nothing and says nothing; its parameters alone are freed without a wait; a renderer that stopped
presenting is left 0.5 s after its last frame, a GPU not done with it after 2 s, and a lock held by a stalled recording
thread is never waited for.

The real Fg, fg_release, dlss_fg_frames' start, dlss_fg_idle, dlss_fg_let_go and dlss_fg_close (vk_dlss.cpp), and later,
free_dead and temporal_idle's start (vk_temporal.cpp), compiled with a fake renderer: frames recorded, submitted, done on the
GPU two submissions later. No SDK, GPU or game.

    python -I tests/test_dlss_fg_exit.py --cxx clang++
"""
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

    # (the structs, down to the one that holds them; the build without NGX has none)
    fg = block(dlss, "struct FgImage {") + ";\n" + block(dlss, "struct FgHint {") + ";\n"
    fg += "[[maybe_unused]] constexpr int kFgUirChangesOff = 6;\n" + block(dlss, "struct Fg {") + ";\n"
    fg += block(dlss, "Fg& fgs() {") + "\n"
    release = block(dlss, "void fg_release(Fg& g) {") + "\n"
    frames = between(dlss, "int dlss_fg_frames(VkCommandBuffer cmd", "    if (++g.presents % 600 == 0) {")
    # (past its checks: the feature made once, and recorded into the command buffer, as NGX_VK_EVALUATE_DLSSG would. The lock
    # goes as it returns; the command buffer is submitted later, by the caller)
    frames += r"""    if (!g.feature) { fg_make(g); ++made; }
    cmd->uses.push_back(g.feature);
    if (closing_started) ++evaluated_after_close;
    return 1;
}
"""
    idle = block(dlss, "void dlss_fg_idle() {", unique=False)   # (the real one; the build without NGX has an empty one later)
    if "\nvoid dlss_fg_let_go() {\n" in dlss:
        let_go = block(dlss, "void dlss_fg_let_go() {", unique=False) + "\n"
    else:   # (main before the fix: the recording thread lets nothing go at the exit)
        let_go = "void dlss_fg_let_go() {}\n"
    close = block(dlss, "void dlss_fg_close() {", unique=False)
    close = close.replace("std::chrono::steady_clock::now()", "fake_now()")
    close = re.sub(r"std::this_thread::sleep_for\(std::chrono::milliseconds\((\d+)\)\)", r"fake_sleep(\1)", close)

    later = block(temporal, "void later(std::function<void()> f) {")
    free_dead = block(temporal, "void free_dead(bool all) {")
    tidle = between(temporal, "void temporal_idle() {", "    if (!s.holding.load(std::memory_order_relaxed)) return;") + "}\n"

    # (DLSS 5's close marks the exit, which temporal_idle's closing branch reads: it comes first; both before Streamline's
    # shutdown, which returns early)
    closer = block((ROOT / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8"), "void mkwvk_close_asked(void) {")
    nr = re.search(r"^\s*dlss_nr_close\(\);", closer, re.M)   # (a call of its own line, not a comment's)
    fgc = re.search(r"^\s*dlss_fg_close\(\);", closer, re.M)
    called = nr and fgc and nr.start() < fgc.start() < closer.find("if (dlssg_shutdown()) return;")

    fixture = r"""
#include <atomic>
#include <chrono>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

struct NVSDK_NGX_Handle { bool released = false; };
struct NVSDK_NGX_Parameter { int x = 0; };
// ---- the fake renderer: recordings submitted in order, done on the GPU two submissions later ----
struct Recording { std::vector<NVSDK_NGX_Handle*> uses; uint64_t signal = 0; };
using VkCommandBuffer = Recording*;
std::deque<Recording> sent;         // (submitted, not done yet)
Recording cur;                      // (frame generation's own recording, not submitted yet)
bool cur_open = false, gpu_stuck = false;
uint64_t frame_no = 0, signaled = 0, completed = 0;
int ran_on_released = 0;
void gpu_run(size_t behind) {
    while (!gpu_stuck && sent.size() > behind) {
        for (NVSDK_NGX_Handle* f : sent.front().uses) ran_on_released += f->released;
        if (sent.front().signal) completed = sent.front().signal;
        sent.pop_front();
    }
}
void submit(Recording r) { sent.push_back(std::move(r)); gpu_run(2); }
uint64_t texture_frame_no() { return frame_no; }
uint64_t vk_retirement_value() { return signaled + 1; }   // (as vk_replay.cpp: a signal after every recording so far)
uint64_t vk_timeline_completed() { return completed; }

bool nr_closing = false;
std::atomic<uint64_t> nr_close_presents{0};
bool dlss_nr_pending() { return false; }
bool dlss_nr_closing() { return nr_closing; }
void dlss_nr_idle() { if (nr_closing) ++nr_close_presents; }   // (DLSS 5's own is test_dlss_nr_exit.py's)
void dlss_fg_let_go();

namespace tp {   // (vk_temporal.cpp's chain state: its lock, its frees in waiting)
struct Dead { uint64_t frame, value; std::function<void()> fn; void free() { fn(); } };
struct State { std::mutex mu; std::atomic<bool> holding{false}; std::vector<Dead> dead; };
State& st() { static State s; return s; }
""" + later + free_dead + tidle + r"""
}  // namespace tp
void temporal_later(std::function<void()> f) { tp::later(std::move(f)); }

// ---- vk_dlss.cpp's ----
using VkImage = int;
using VkImageView = int;
using VkBuffer = int;
using VmaAllocation = int*;
enum VkFormat { VK_FORMAT_UNDEFINED };
constexpr int VK_NULL_HANDLE = 0;
struct DlssFgHud;
enum { FG_SKIP_OFF };
int skip(int) { return 0; }
bool possible = true, asked = true, closing_started = false;
bool fg_possible() { return possible; }
bool fg_asked() { return asked; }
struct { std::mutex present_mu, present_queue_mu, presenter_queue_mu; } dev;
using QueueMutex = std::mutex;
namespace mkwvk { namespace rec { enum { B_QUEUE_LOCK }; bool settle_parts(int, uint64_t) { return true; } } }
void device_wait_idle_locked() { gpu_run(0); }   // (what was submitted, done: not what is recorded alone)
int made = 0, released = 0, params_freed = 0, evaluated_after_close = 0, sleeps = 0, freed_in_use = 0;
std::string last_log;
void logf(const char* fmt, ...) { char b[512]; va_list a; va_start(a, fmt); vsnprintf(b, sizeof b, fmt, a); va_end(a); last_log = b; }
void NVSDK_NGX_VULKAN_ReleaseFeature(NVSDK_NGX_Handle* f) {
    ++released;
    f->released = true;
    const auto in_use = [f](const Recording& r) { for (auto* u : r.uses) if (u == f) return true; return false; };
    bool used = cur_open && in_use(cur);
    for (const Recording& r : sent) used |= in_use(r);
    freed_in_use += used;
}
void NVSDK_NGX_VULKAN_DestroyParameters(NVSDK_NGX_Parameter* p) { ++params_freed; delete p; }
""" + fg + r"""
void fg_make(Fg& g) {
    g.feature = new NVSDK_NGX_Handle;   // (kept to the end of the test, so a late use is seen, not a crash)
    g.held = true;
    if (!g.params) g.params = new NVSDK_NGX_Parameter;
}
""" + release + frames + idle + let_go + r"""
// (time for the close's wait: each sleep, the renderer submits what it recorded and draws a frame, when it is drawing)
std::chrono::steady_clock::time_point clock_now{std::chrono::seconds(100)};
std::chrono::steady_clock::time_point fake_now() { return clock_now; }
bool rendering = true, fixed = true;
std::function<void()> on_recorded, on_sleep;
void submit_cur() {
    if (!cur_open) return;
    cur_open = false;
    submit(std::move(cur));   // (vk_replay.cpp do_present: submit_recording(g, false), no signal of its own)
    cur = {};
}
void frame() {   // (vk_replay.cpp do_present)
    if (!rendering) return;
    submit_cur();
    ++frame_no;
    tp::temporal_idle();
    Recording game;
    game.signal = ++signaled;
    submit(std::move(game));
    if (fixed) {
        cur_open = true;
        dlss_fg_frames(&cur, 0, 0, VK_FORMAT_UNDEFINED, 3440, 1440, 1, nullptr, nullptr, true, frame_no, nullptr);
        if (on_recorded) { auto f = std::move(on_recorded); on_recorded = nullptr; f(); }   // (the lock let go, not submitted yet)
        submit_cur();
    } else {
        dlss_fg_idle();
    }
}
void fake_sleep(int ms) {
    if (on_sleep) { auto f = std::move(on_sleep); on_sleep = nullptr; f(); }
    ++sleeps; clock_now += std::chrono::milliseconds(ms);
    if (rendering) submit_cur();
    frame();
    if (sleeps > 5000) { std::printf("FAIL: the close still waits after 10 s (no stop)\n"); std::exit(1); }   // (not a hang)
}
""" + close + r"""
void close_asked() { closing_started = true; nr_closing = true; dlss_fg_close(); }   // (mkwvk_close_asked: dlss_nr_close first)

int failures = 0;
#define CHECK(c, what) do { if (!(c)) { std::printf("FAIL:%d %s\n", __LINE__, what); std::fflush(stdout); ++failures; } } while (0)
void fresh(int frames_first) {
    sent.clear(); cur = {}; cur_open = false; gpu_stuck = false;
    frame_no = signaled = completed = 0;
    ran_on_released = freed_in_use = 0;
    nr_closing = false; nr_close_presents = 0;
    tp::st().dead.clear(); tp::st().holding = false;
    Fg& g = fgs();
    g.~Fg();
    new (&g) Fg;
    possible = asked = rendering = fixed = true; closing_started = false;
    made = released = params_freed = evaluated_after_close = sleeps = 0;
    on_recorded = on_sleep = nullptr;
    last_log.clear();
    for (int i = 0; i < frames_first; ++i) frame();
}
void gone(const char* what) {   // (let go, safely)
    for (int i = 0; i < 30; ++i) frame();
    gpu_run(0);
    CHECK(ran_on_released == 0, what);
    CHECK(freed_in_use == 0, "freed only once the GPU is done with every frame that used it");
    CHECK(released == 1 && params_freed == 1 && !fgs().feature && !fgs().params, "its feature and parameters let go, once");
    CHECK(made == 1 && evaluated_after_close == 0, "not made or run again after the close");
    CHECK(last_log.find("let go for the exit") != std::string::npos, "the exit's release said in the log");
}
int main() {
    // The bug: the close comes with a frame recorded (DLSS FG's lock let go) and not submitted yet
    fresh(60);
    CHECK(made == 1, "DLSS FG's feature made in play");
    on_recorded = close_asked;
    frame();
    gone("a frame recorded before the close ran on a feature already freed");

    // The close between two frames
    fresh(60);
    close_asked();
    CHECK(released == 1, "let go before the close returns");
    gone("a frame ran on a feature already freed");

    // Frame generation set to Off or Auto in the moment of the close (dlss_fg_idle): the parameters go with the presents
    fresh(60);
    on_sleep = [] { fixed = false; };
    close_asked();
    gone("let go at the exit with frame generation turned off then");

    // Off before the exit: its feature went then; only its parameters are left, freed with no wait
    fresh(60);
    fixed = false;
    for (int i = 0; i < 10; ++i) frame();
    CHECK(released == 1, "Off lets the feature go in play, as before");
    close_asked();
    CHECK(sleeps == 0 && params_freed == 1 && released == 1, "its parameters alone freed, with no wait");

    // DLSS FG not chosen (the Frame generation by row) with its feature still there: let go by the frames
    fresh(60);
    asked = false;
    close_asked();
    gone("let go at the exit with DLSS FG not chosen");

    // Never made this run, and turned off for it: no wait, no line
    for (const bool may : {true, false}) {
        fresh(0);
        fixed = false, possible = may;
        for (int i = 0; i < 60; ++i) frame();
        close_asked();
        CHECK(sleeps == 0 && released == 0 && params_freed == 0 && last_log.empty(), "never made: no wait and no line");
    }

    // Asked to close twice (Quit, then the window's close): once is enough
    fresh(60);
    close_asked();
    const int once = sleeps;
    close_asked();
    CHECK(sleeps == once && released == 1, "a second close waits for nothing");

    // A renderer that stopped presenting (hung, or Windows ending the session): left 0.5 s after its last frame
    fresh(60);
    rendering = false;
    auto started = clock_now;
    close_asked();
    CHECK(clock_now - started >= std::chrono::milliseconds(500) && clock_now - started < std::chrono::milliseconds(520),
          "the wait ends 0.5 s after the last frame presented");
    CHECK(released == 0 && last_log.find("no frame presented for 0.5 s") != std::string::npos, "left to the process's end, and said so");
    const int stalled = sleeps;
    close_asked();
    CHECK(sleeps == stalled, "a second close after one that gave up waits for nothing");

    // Frames still presented, the GPU never done with them: left after 2 s at most, nothing freed under it
    fresh(60);
    gpu_stuck = true;
    started = clock_now;
    close_asked();
    CHECK(clock_now - started >= std::chrono::seconds(2) && clock_now - started < std::chrono::milliseconds(2020),
          "the wait ends after 2 s when the GPU is not done");
    CHECK(released == 0 && last_log.find("not done on the GPU within 2 s") != std::string::npos, "left to the process's end, and said so");

    // The recording thread stalled inside NVIDIA's code with DLSS FG's lock held: the close still ends, and never waits for it
    fresh(60);
    rendering = false;
    std::atomic<bool> held{false}, let_lock_go{false}, close_returned{false};
    std::thread recorder([&] {
        std::lock_guard lk(fgs().mu);
        held = true;
        while (!let_lock_go) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    });
    while (!held) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    std::thread([&] {   // (a close that waits for the lock never returns: fail rather than hang)
        for (int i = 0; i < 5000 && !close_returned; ++i) std::this_thread::sleep_for(std::chrono::milliseconds(1));
        if (!close_returned) { std::printf("FAIL: the close waits for DLSS FG's lock, held by a stalled recording thread\n"); std::fflush(stdout); std::_Exit(1); }
    }).detach();
    started = clock_now;
    close_asked();
    close_returned = true;
    CHECK(clock_now - started >= std::chrono::milliseconds(500) && clock_now - started < std::chrono::milliseconds(520),
          "with the lock held, the wait still ends 0.5 s after the last frame presented");
    let_lock_go = true;
    recorder.join();
    rendering = true;
    for (int i = 0; i < 30; ++i) frame();
    CHECK(made == 1 && evaluated_after_close == 0 && freed_in_use == 0, "not run again after a close that found the lock held");

    // Never made, the lock only busy at the close's first look (the menu asking NGX): no line
    fresh(0);
    fixed = false;
    for (int i = 0; i < 60; ++i) frame();
    held = false; let_lock_go = false;
    std::thread probe([&] {
        std::lock_guard lk(fgs().mu);
        held = true;
        while (!let_lock_go) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    });
    while (!held) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    on_sleep = [&] { let_lock_go = true; probe.join(); };
    close_asked();
    CHECK(released == 0 && last_log.empty(), "nothing said when DLSS FG was never made and its lock was only busy");

    if (failures) { std::printf("%d checks failed\n", failures); return 1; }
    std::puts("DLSS Frame Generation (NGX) let go at the exit once its frames are done on the GPU, and not made again: PASS");
    return 0;
}
"""
    with tempfile.TemporaryDirectory(prefix="fg-exit-") as tmp:
        src = Path(tmp) / "exit.cpp"
        exe = Path(tmp) / "exit.exe"
        src.write_text(fixture, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-Wno-unused-parameter",
                        "-Wno-unused-function", str(src), "-o", str(exe)], check=True)
        code = subprocess.run([str(exe)]).returncode
    if not called:
        print("FAIL: mkwvk_close_asked does not mark the exit (dlss_nr_close), then let DLSS FG go (dlss_fg_close), before "
              "Streamline's shutdown returns")
    sys.exit(code or (0 if called else 1))


if __name__ == "__main__":
    main()
