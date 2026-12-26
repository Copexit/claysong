"""RX_VK_FRAME_LOG=1's frames.bin (gpu/vk/vk_replay.cpp frame_bin): its Breakdown fields are measured with that switch alone.

1. gpu/vk/vk_fps.cpp compiled as it is (fps_stats.h, vk_fps.h; the renderer's few counters stubbed): with only
   RX_VK_FRAME_LOG=1 set, the frames fps_presented measures carry the game, renderer, pacing and GPU-wait parts, and the
   renderer's time on the game's other threads (fps_render_other_ns) counts the main thread's and not the presenting
   thread's or the render thread's, its waits taken out. Wave 172-175 had these parts 0 in every frame: the APK's
   vk_fps.o predated the frame log, so the Breakdown was off.
2. The record: kFields names Rec's members in order and adds up to its 128 bytes, and each field is defined in the
   writer's comment.
3. HOS_FPS_MAX (the frame rate cap) is not in the shader cache key (cache_key_canon.h, translator_stamp), and host/nn_vi.c
   says the cap it starts with ("vi: frame rate cap N (HOS_FPS_MAX ...").

python -I -B tests/test_frame_bin_fields.py [--cxx g++]
"""
import argparse
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"

STUB_INTERNAL = r'''
#pragma once
#include <chrono>
#include "vk_api.h"
namespace mkwvk {
extern const MkwVkHost* host;
inline int64_t prof_now() {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}
}
'''
STUB_DRAW = r'''
#pragma once
#include <cstdint>
namespace mkwvk {
inline void draw_stats(int64_t* a, int64_t* b, int64_t* c, int64_t* d) { *a = *b = *c = *d = 0; }
inline void draw_stats3(int64_t* a, int64_t* b, double* c) { *a = *b = 0, *c = 0; }
}
'''
FIXTURE = r'''
#include <cstdio>
#include <cstdlib>
#include <thread>
#include "vk_fps.h"
#include "vk_internal.h"
namespace mkwvk {
bool frame_bin_on() { const char* e = getenv("RX_VK_FRAME_LOG"); return e && e[0] == '1' && !e[1]; }   // (vk_replay.cpp's rule)
std::atomic<bool> perf_measure{false};
bool perf_report_init() { return false; }
void perf_frame(const fps_stats::Frame&, double, int64_t) {}
int64_t gpu_time_ns() { return 0; }
int64_t slot_wait_ns() { return 0; }
static int timing = -1;
static void fps_timing(int on) { timing = on; }
static void slept(int64_t out[2]) { out[0] = 0, out[1] = 0; }
static MkwVkHost h = [] { MkwVkHost x{}; x.fps_timing = fps_timing, x.slept_ns = slept; return x; }();
const MkwVkHost* host = &h;
}
using namespace mkwvk;
namespace fs = fps_stats;
static void spin(int us) {
    const int64_t until = fps_clock() + us * 1000ll;
    while (fps_clock() < until) {}
}
#define CHECK(what, c) do { if (!(c)) { std::fprintf(stderr, "FAIL: %s\n", what); return 1; } } while (0)
int main() {
    CHECK("RX_VK_FRAME_LOG=1 alone turns the Breakdown on", fps_breakdown_on());
    fps_presented();   // (the presenting thread: this one)
    { FpsRender r; spin(2000); }   // (the renderer on the presenting thread: render_ns, not render_other)
    fps_wait(fs::kPace, 3000000);   // (a vsync / frame cap wait)
    fps_wait(fs::kGpuWait, 1000000);   // (a fence)
    const int64_t other0 = fps_render_other_ns();
    std::thread([] {   // (the game's main thread: its submit, with a fence wait inside, from the main thread's side)
        FpsRender r;
        spin(1500);
        FpsWait w(fs::kWaitGpu);
        spin(4000);
    }).join();
    std::thread([] { fps_render_thread(); FpsRender r; spin(1000); }).join();   // (the render thread: its rt_work, not this)
    const int64_t other = fps_render_other_ns() - other0;
    spin(8000);
    fps_presented();
    const fs::Frame f = fps_last_frame();
    std::printf("frame %.2f ms: game %.2f render %.2f pace %.2f gpu_wait %.2f+%.2f, render_other %.2f ms\n", f.ms,
                f.part[fs::kGame], f.part[fs::kRender], f.part[fs::kPace], f.part[fs::kGpuWait], f.part[fs::kWaitGpu], other / 1e6);
    CHECK("the host is told to time its sleeps", timing == 1);
    CHECK("game_ns measured", f.part[fs::kGame] > 1.0f);
    CHECK("render_ns measured (the presenting thread's)", f.part[fs::kRender] >= 1.9f);
    CHECK("pace_ns measured", f.part[fs::kPace] > 2.9f && f.part[fs::kPace] < 3.1f);
    CHECK("gpu_wait_ns measured", f.part[fs::kGpuWait] > 0.9f && f.part[fs::kWaitGpu] > 3.9f);
    CHECK("render_other: the main thread's renderer time, its wait and the other threads' out",
          other >= 1500000 && other < 3500000);
    return 0;
}
'''


def body(text, start, end):
    i = text.index(start)
    return text[i:text.index(end, i)]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--cxx", default=os.environ.get("CXX", "g++"))
    args = ap.parse_args()

    # 1. vk_fps.cpp as it is, against stubs of the renderer's counters
    with tempfile.TemporaryDirectory(prefix="frame-bin-") as tmp:
        tmp = Path(tmp)
        for name in ("vk_fps.cpp", "vk_fps.h", "fps_stats.h"):
            shutil.copy(VK / name, tmp / name)
        (tmp / "vk_internal.h").write_text(STUB_INTERNAL)
        (tmp / "vk_draw.h").write_text(STUB_DRAW)
        (tmp / "main.cpp").write_text(FIXTURE)
        exe = tmp / "t.exe"
        subprocess.run([args.cxx, "-std=c++20", "-O1", "-pthread", "-I", str(tmp), "-I", str(VK), str(tmp / "vk_fps.cpp"),
                        str(tmp / "main.cpp"), "-o", str(exe)], check=True)
        env = {k: v for k, v in os.environ.items() if not k.startswith("RX_VK_")}
        env["RX_VK_FRAME_LOG"] = "1"
        subprocess.run([str(exe)], check=True, env=env)

    # 2. the record and its definitions
    rp = (VK / "vk_replay.cpp").read_text(encoding="utf-8")
    rec = body(rp, "struct Rec {", "};")
    members = re.findall(r"\b(\w+)(?=\s*[,;])", re.sub(r"//[^\n]*", "", rec.split("{", 1)[1]))
    fields = re.search(r'kFields =\s*((?:"[^"]*"\s*)+);', rp).group(1)
    fields = "".join(re.findall(r'"([^"]*)"', fields)).split(";")
    names = [f.split(":")[0] for f in fields]
    assert names == members, (names, members)
    size = sum(8 if f.split(":")[1] == "i64" else 4 for f in fields)
    assert size == 200 and "static_assert(sizeof(Rec) == 200)" in rp, size   # (128 before the replay parts, 2026-12-12)
    doc = body(rp, "// frames.bin's fields", "bool frame_bin_on()")
    for n in names:
        assert re.search(r"\b%s\b" % n, doc), "a field not defined in the writer's comment: " + n
    assert "frame_bin_on()" in body((VK / "vk_fps.cpp").read_text(), "const bool fps_traced", ";")

    # 3. the frame rate cap: not in the cache key; its start line
    stamp = body((VK / "vk_shader.cpp").read_text(encoding="utf-8"), "uint64_t translator_stamp() {", "\n}\n")
    for text, where in ((stamp, "translator_stamp"), ((VK / "cache_key_canon.h").read_text(), "cache_key_canon.h")):
        assert "HOS_FPS" not in text and "frame_rate_cap" not in text, "the frame rate cap is in the cache key: " + where
    vi = (ROOT / "host" / "nn_vi.c").read_text(encoding="utf-8")
    assert 'hos_log("vi: frame rate cap %d (HOS_FPS_MAX ' in vi and "under 15 means 60; uncapped is 1000" in vi
    print("PASS: frames.bin's Breakdown fields measured with RX_VK_FRAME_LOG=1 alone, the record defined, the frame rate cap "
          "logged at start and not in the cache key")


if __name__ == "__main__":
    main()
