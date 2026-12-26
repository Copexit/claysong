"""RX_VK_RENDER_PIN (gpu/vk/vk_replay.cpp render_pin_tick) on real threads of this process: a flip puts the calling thread on the
mask and every other thread still on the whole process mask off it, leaves a thread pinned elsewhere alone, and the flip back
to 0 puts all of them back on the process mask. RX_VK_RENDER_PIN_OTHERS=0 pins the calling thread only, and its flips
while pinned move the others back and off again. Linux only (sched_*affinity on thread ids, /proc/self/task).

python -I -B tests/test_render_pin.py [--cxx c++]
"""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import between  # noqa: E402

RUN_ALL_ARGS = {"linux": ["--cxx", "{cxx}"]}

ROOT = Path(__file__).resolve().parents[1]

FIXTURE = r'''
#include <dirent.h>
#include <sched.h>
#include <unistd.h>
#include <atomic>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <mutex>
#include <thread>
#include <vector>
#define CHECK(ok) do { if (!(ok)) { std::fprintf(stderr, "failed line %d: %s\n", __LINE__, #ok); std::exit(1); } } while (0)
typedef uint64_t DWORD_PTR;
enum { LF_RENDER_PIN, LF_RENDER_PIN_OTHERS };
static std::atomic<int> flag{0}, others{1};
static int live_flag(int i) { return i == LF_RENDER_PIN_OTHERS ? others.load() : flag.load(); }
static void* GetCurrentProcess() { return nullptr; }
static uint64_t proc_mask;
static int GetProcessAffinityMask(void*, DWORD_PTR* p, DWORD_PTR* s) { *p = proc_mask, *s = proc_mask; return 1; }
static void logf(const char* f, ...) { va_list a; va_start(a, f); std::vfprintf(stdout, f, a); va_end(a); std::puts(""); }
CUT
int main() {
    proc_mask = cpu_mask_of(0);
    CHECK(__builtin_popcountll(proc_mask) >= 3);
    const uint64_t lo = proc_mask & -proc_mask, mid = (proc_mask & ~lo) & -(proc_mask & ~lo);
    std::atomic<int> free_tid{0}, pinned_tid{0};
    std::atomic<bool> stop{false};
    std::thread a([&] { free_tid = gettid(); while (!stop) usleep(1000); });
    std::thread b([&] { cpu_mask_set(0, mid); pinned_tid = gettid(); while (!stop) usleep(1000); });
    while (!free_tid || !pinned_tid) usleep(1000);
    render_pin_tick();   // (0: nothing touched)
    CHECK(cpu_mask_of(0) == proc_mask && cpu_mask_of(free_tid) == proc_mask);
    flag = (int)lo;
    render_pin_tick();
    CHECK(cpu_mask_of(0) == lo);
    CHECK(cpu_mask_of(free_tid) == (proc_mask & ~lo));
    CHECK(cpu_mask_of(pinned_tid) == mid);
    flag = 0;
    render_pin_tick();
    CHECK(cpu_mask_of(0) == proc_mask && cpu_mask_of(free_tid) == proc_mask && cpu_mask_of(pinned_tid) == mid);
    others = 0;   // (OTHERS 0: only the calling thread is pinned)
    render_pin_tick();   // (no mask: nothing touched)
    CHECK(cpu_mask_of(0) == proc_mask && cpu_mask_of(free_tid) == proc_mask);
    flag = (int)lo;
    render_pin_tick();
    CHECK(cpu_mask_of(0) == lo && cpu_mask_of(free_tid) == proc_mask && cpu_mask_of(pinned_tid) == mid);
    others = 1;   // (OTHERS 0 -> 1 while pinned: moved off now)
    render_pin_tick();
    CHECK(cpu_mask_of(0) == lo && cpu_mask_of(free_tid) == (proc_mask & ~lo) && cpu_mask_of(pinned_tid) == mid);
    others = 0;   // (1 -> 0 while pinned: put back)
    render_pin_tick();
    CHECK(cpu_mask_of(0) == lo && cpu_mask_of(free_tid) == proc_mask && cpu_mask_of(pinned_tid) == mid);
    flag = 0;
    render_pin_tick();
    CHECK(cpu_mask_of(0) == proc_mask && cpu_mask_of(free_tid) == proc_mask && cpu_mask_of(pinned_tid) == mid);
    stop = true;
    a.join(), b.join();
    std::puts("render pin ok");
}
'''


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cxx", default="c++")
    args = ap.parse_args()
    src = (ROOT / "gpu/vk/vk_replay.cpp").read_text()
    cut = between(src, "static uint64_t cpu_mask_of(int tid) {", "void present_tagged(")
    cut = cut[: cut.rindex("#endif")]
    with tempfile.TemporaryDirectory() as d:
        c, exe = Path(d) / "t.cpp", Path(d) / "t"
        c.write_text(FIXTURE.replace("CUT", cut))
        subprocess.run([args.cxx, "-std=c++20", "-D_GNU_SOURCE", "-O1", "-pthread", str(c), "-o", str(exe)], check=True)
        r = subprocess.run([str(exe)], capture_output=True, text=True)
        sys.stdout.write(r.stdout + r.stderr)
        if r.returncode:
            sys.exit("test_render_pin: FAILED")


if __name__ == "__main__":
    main()
