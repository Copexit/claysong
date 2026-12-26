"""The headset's thread at the game's close (gpu/vk/vk_headset.cpp): whether it starts, what it destroys, and when.

start and close, cut from the source, run against a stand-in thread: the game's close may come while the start makes the
session (the window closed early), before it, after it, or twice at once. Once close is asked no thread is started, and
the session made meanwhile is let go:
- closed while the session is made: no thread, the session let go once;
- closed before the start: no thread;
- started, then closed: one thread, ended and joined;
- two closes at once: one thread, ended, no fault;
- an exit that skips the close (an end of the process the game's close never saw), the thread still running: the
  process ends with its code, never in std::terminate (Windows runs the renderer's static destructors when it unloads it).
start and close are run with the file's own lock, flag and thread, cut from the source too.

Its last copy into the
screen's swapchain may still be on the GPU when the close ends its fence wait (submit_and_wait gives up at the close);
the session, which owns that swapchain, and the copy's command pool are then left for the process's exit, never
destroyed under the GPU. let_go, submit_and_wait and run are cut from the source and run against stand-ins for Vulkan,
OpenXR and the rest of the thread, which record each destroy made while the GPU still has the copy:
- closed during the copy, the GPU still at it when the thread ends: nothing of the session or the copy is destroyed;
- closed during the copy, the GPU done with it by the thread's end: the session is let go as at any close;
- a close between frames: the session, the fence and the pool are destroyed, once each.
No game, GPU, headset or OpenXR runtime required.

    python -I -B tests/test_headset_lifetime.py [--cxx g++]
"""
import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import between, block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "gpu" / "vk" / "vk_headset.cpp"

CLOSE_GPU = r'''#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <future>
#include <thread>
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL %s, line %d: %s\n", scenario, __LINE__, #x); std::exit(1); } } while (0)
const char* scenario = "";

// (Vulkan and OpenXR as the cut code uses them)
using VkResult = int;
constexpr VkResult VK_SUCCESS = 0, VK_TIMEOUT = 2;
constexpr unsigned VK_TRUE = 1;
enum VkStructureType { VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO = 1, VK_STRUCTURE_TYPE_SUBMIT_INFO_2 = 2 };
using VkDevice = int*;
using VkQueue = int*;
using VkCommandPool = int*;
using VkCommandBuffer = int*;
using VkFence = int*;
#define VK_NULL_HANDLE nullptr
struct VkCommandBufferSubmitInfo { VkStructureType sType; const void* pNext; VkCommandBuffer commandBuffer; };
struct VkSubmitInfo2 { VkStructureType sType; const void* pNext; unsigned commandBufferInfoCount; const VkCommandBufferSubmitInfo* pCommandBufferInfos; };
using XrInstance = int*;
using XrSession = int*;
#define XR_NULL_HANDLE nullptr
struct { VkDevice device; VkQueue queue; } dev;
int objects[8];

struct State {
    XrInstance instance = XR_NULL_HANDLE;
    XrSession session = XR_NULL_HANDLE;
    std::promise<void> ended;
    std::atomic<bool> closing{false};
    bool running = false, over = false, in_flight = false;
    VkCommandPool pool = VK_NULL_HANDLE;
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    VkFence fence = VK_NULL_HANDLE;
};
State* now;
State& st() { return *now; }
std::atomic<bool> on_flag{false}, wanted{false};

// (the GPU: busy from a submit until done() says it finished; each destroy while it is busy is counted)
bool gpu_busy = false, close_in_wait = false, done_after_wait = false;
int frames_left = 0, destroyed_busy = 0, sessions = 0, instances = 0, pools = 0, fences = 0;
void destroyed(int& n) { ++n; if (gpu_busy) ++destroyed_busy; }
VkResult vkResetFences(VkDevice, unsigned, const VkFence*) { return VK_SUCCESS; }
VkResult vkQueueSubmit2(VkQueue, unsigned, const VkSubmitInfo2*, VkFence) { gpu_busy = true; return VK_SUCCESS; }
VkResult vkWaitForFences(VkDevice, unsigned, const VkFence*, unsigned, unsigned long long timeout) {
    if (!timeout) return gpu_busy ? VK_TIMEOUT : VK_SUCCESS;   // (asked, not waited for)
    if (!close_in_wait) return gpu_busy = false, VK_SUCCESS;
    st().closing = true;   // (the game closes while the GPU makes the copy)
    if (done_after_wait) gpu_busy = false;
    return VK_TIMEOUT;
}
void vkDestroyFence(VkDevice, VkFence, const void*) { destroyed(fences); }
void vkDestroyCommandPool(VkDevice, VkCommandPool, const void*) { destroyed(pools); }
int xrDestroySession(XrSession) { destroyed(sessions); return 0; }
int xrDestroyInstance(XrInstance) { destroyed(instances); return 0; }
struct Hold { ~Hold() {} };   // (a lock, as queue_hold's)
Hold queue_hold() { return {}; }
template <class F, class... A> auto held(F call, A... args) { const Hold h = queue_hold(); (void)h; return call(args...); }
bool ok(VkResult r, const char*) { return r == VK_SUCCESS || (st().over = true, false); }
void picture_wanted(bool) {}

// (the rest of the thread: a session that runs, frames each of which makes a copy, and a close the thread sees between frames)
bool make_commands() { State& s = st(); s.pool = &objects[0], s.cmd = &objects[1], s.fence = &objects[2]; return true; }
void events() { State& s = st(); s.running = true; if (!frames_left) s.closing = true; }
bool close_wait_over() { return true; }
bool submit_and_wait();
bool frame() { --frames_left; return submit_and_wait(); }

// CUT

void one(const char* name, bool in_wait, bool done_after, int frames) {
    scenario = name;
    now = new State;   // (each its own: the cut run() sets the promise once)
    State& s = st();
    s.instance = &objects[3], s.session = &objects[4];
    on_flag = wanted = true;
    gpu_busy = false, close_in_wait = in_wait, done_after_wait = done_after, frames_left = frames;
    destroyed_busy = sessions = instances = pools = fences = 0;
    run();
    CHECK(s.ended.get_future().wait_for(std::chrono::seconds(0)) == std::future_status::ready);
    CHECK(!on_flag);
    CHECK(destroyed_busy == 0);   // (nothing the copy may still use is destroyed under the GPU)
}

int main() {
    one("closed during the copy, the GPU still at it", true, false, 3);
    one("closed during the copy, the GPU done by the end", true, true, 3);
    CHECK(sessions == 1 && instances == 1);
    one("a close between frames", false, false, 3);
    CHECK(sessions == 1 && instances == 1 && pools == 1 && fences == 1);
    std::printf("the headset's close: 3 cases, nothing destroyed under the GPU\n");
    return 0;
}
'''


START_CLOSE = r'''#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <future>
#include <mutex>
#include <thread>
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL %s, line %d: %s\n", scenario, __LINE__, #x); std::exit(1); } } while (0)
const char* scenario = "";

struct State {
    std::thread thread;
    std::promise<void> ended;
    std::atomic<bool> closing{false};
};
State* now;
State& st() { return *now; }
std::atomic<bool> on_flag{false}, wanted{false};
inline bool on() { return on_flag.load(std::memory_order_relaxed); }
// LIFE
constexpr auto kCloseWait = std::chrono::seconds(2);
enum { log_warn = 1 };
void logf_at(int, const char*) {}

// (the stand-in thread: runs until the close asks it to end, 1 s at most, as the headset's)
std::atomic<int> runs{0}, ends{0}, let_gos{0}, sessions{0};
bool close_in_start = false;
void run() {
    ++runs;
    State& s = st();
    for (int i = 0; i < 200 && !s.closing.load(std::memory_order_acquire); i++) std::this_thread::sleep_for(std::chrono::milliseconds(5));
    on_flag.store(false, std::memory_order_relaxed);
    ++ends;
    s.ended.set_value();
}
void let_go() { ++let_gos; wanted = false; }
void close();
bool make_session() { ++sessions; if (close_in_start) close(); return true; }   // (the window closed while the session was made)

// CUT

void fresh(const char* name, bool in_start) {
    scenario = name;
    now = new State;
    on_flag = false, wanted = true, close_asked = false, close_in_start = in_start;
    runs = ends = let_gos = sessions = 0;
}
void settled() { std::this_thread::sleep_for(std::chrono::milliseconds(50)); }

int main(int argc, char** argv) {
    if (argc > 1) {   // (an exit that skips the close, the thread running: the process must end with its code)
        fresh("an exit that skips the close", false);
        start();
        CHECK(runs.load() <= 1);
        std::exit(7);
    }
    fresh("closed while the session is made", true);
    start();
    settled();
    CHECK(runs == 0);   // (no thread started after the close)
    CHECK(let_gos == 1 && !on());
    fresh("closed before the start", false);
    close();
    start();
    settled();
    CHECK(runs == 0 && sessions == 0);   // (no session made for a game already closing)
    fresh("started, then closed", false);
    start();
    close();
    CHECK(runs == 1 && ends == 1 && !on());   // (ended before close returned: joined)
    fresh("two closes at once", false);
    start();
    std::thread a([] { close(); }), b([] { close(); });
    a.join(), b.join();
    CHECK(runs == 1 && ends == 1 && !on());
    std::printf("the headset's start and close: 4 cases, no thread after a close\n");
    return 0;
}
'''


def program(text):
    cut = "\n\n".join(block(text, marker) for marker in ("void let_go() {", "bool submit_and_wait() {", "void run() {"))
    return CLOSE_GPU.replace("// CUT", cut)


def start_close(text):
    life = between(text, "std::mutex life;", "#define XR_CALLS")
    cut = "\n\n".join(block(text, marker) for marker in ("void start() {", "void close() {"))
    return START_CLOSE.replace("// LIFE", life).replace("// CUT", cut)


def build_and_run(cxx, source, tmp, name):
    src, exe = tmp / (name + ".cpp"), tmp / name
    src.write_text(source, encoding="utf-8")
    subprocess.run([cxx, "-std=c++20", "-pthread", "-Wall", "-Wextra", "-Wno-unused-parameter", "-Wno-missing-field-initializers", str(src), "-o", str(exe)],
                   check=True)
    return subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    text = SOURCE.read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="headset-lifetime-") as tmp:
        for name, source in (("close-gpu", program(text)), ("start-close", start_close(text))):
            out = build_and_run(args.cxx, source, Path(tmp), name)
            print(out.stdout + out.stderr, end="")
            if out.returncode:
                raise SystemExit(1)
        out = subprocess.run([str(Path(tmp) / "start-close"), "exit"], capture_output=True, text=True, timeout=60)
        if out.returncode != 7:
            raise SystemExit("FAIL an exit that skips the close: the process ended with %d, not its code 7 (%s)"
                             % (out.returncode, (out.stdout + out.stderr).strip() or "no line"))
        print("the headset's thread at an exit that skips the close: the process ends with its code")


if __name__ == "__main__":
    main()
