"""ASTC upload chunk flushes submit asynchronously via per-slot upload_pool command buffers without stalling
Presentation_Thread on vkWaitForFences mid-frame.

python -I -B tests/test_async_astc_upload_chunks.py [--cxx <compiler>] [--source <repo>]

Cuts replay_flush_upload() out of gpu/vk/vk_replay.cpp into a Vulkan spy harness and verifies:
  1. 14 consecutive chunk flushes (e.g., 1365x1365x90 ASTC array) perform 14 separate submits with VK_NULL_HANDLE
     fence, 0 vkWaitForFences calls, 0 mid-frame vkResetCommandPool calls, and advance both r->upload and cur.
  2. Resetting the slot (upload_idx = 0) reuses the cached upload_bufs with 0 new vkAllocateCommandBuffers calls.
  3. Reaching kMaxAsyncUploadChunks (64) falls back cleanly to the bounded-sync fence-wait + pool-reset path.
  4. Non-DEVICE_LOST vkBeginCommandBuffer and vkResetCommandPool errors abort via replay_fatal on both async and
     pool-reset paths, while VK_ERROR_DEVICE_LOST invokes device_lost().
  5. gpu/vk/vk_texture.cpp updates up_cmd = cmd right after replay_flush_upload(cmd).
"""
from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compiler_command import parse_compiler  # noqa: E402
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]

HARNESS = r"""
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <vector>

#include "part_adaptive_fast.h"

using VkResult = int;
using VkCommandBuffer = void*;
using VkCommandPool = void*;
using VkFence = void*;
using VkDevice = void*;
using VkQueue = void*;
using VkBool32 = uint32_t;
#define VK_NULL_HANDLE nullptr
#define VK_SUCCESS 0
#define VK_ERROR_DEVICE_LOST (-4)
#define VK_TRUE 1
#define VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO 40
#define VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO 42
#define VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO 1000314006
#define VK_STRUCTURE_TYPE_SUBMIT_INFO_2 1000314004
#define VK_COMMAND_BUFFER_LEVEL_PRIMARY 0
#define VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT 1

struct VkCommandBufferAllocateInfo { int sType; const void* pNext; VkCommandPool commandPool; int level; uint32_t commandBufferCount; };
struct VkCommandBufferBeginInfo { int sType; const void* pNext; uint32_t flags; const void* pInheritanceInfo; };
struct VkCommandBufferSubmitInfo { int sType; const void* pNext; VkCommandBuffer commandBuffer; uint32_t deviceMask; };
struct VkSemaphoreSubmitInfo { int sType; };
struct VkSubmitInfo2 {
    int sType; const void* pNext; uint32_t flags;
    uint32_t waitSemaphoreInfoCount; const VkSemaphoreSubmitInfo* pWaitSemaphoreInfos;
    uint32_t commandBufferInfoCount; const VkCommandBufferSubmitInfo* pCommandBufferInfos;
    uint32_t signalSemaphoreInfoCount; const VkSemaphoreSubmitInfo* pSignalSemaphoreInfos;
};

namespace fps_stats { enum { kRtGpu = 1 }; }
struct FpsRtWait { explicit FpsRtWait(int) {} };
#define PROF(x) ((void)0)

namespace mkwvk {
struct {
    VkDevice device = reinterpret_cast<VkDevice>(0x1);
    VkQueue queue = reinterpret_cast<VkQueue>(0x2);
    std::mutex present_mu;
} dev;

struct Recording {
    int slot = 0;
    VkCommandPool upload_pool = reinterpret_cast<VkCommandPool>(0x10);
    VkCommandBuffer upload = VK_NULL_HANDLE;
    std::vector<VkCommandBuffer> upload_bufs;
    size_t upload_idx = 0;
    VkFence fence = reinterpret_cast<VkFence>(0x20);
    bool submitted = false;
    part_adaptive_fast::UploadSlotState upload_state{true, true};   // (begun: texels were recorded into it before it is flushed)
};

Recording recordings[1];
Recording* rec_cur = &recordings[0];

void ensure_upload_begun(Recording&);
static void texture_upload_chunk_ending() {}   // (the texel route's BC3 group: none here)
static int g_submits = 0;
static int g_async_submits = 0;
static int g_fence_submits = 0;
static int g_waits = 0;
static int g_queue_idles = 0;
static int g_resets = 0;
static int g_allocs = 0;
static int g_begins = 0;
static int g_event_seq = 0;
static int g_last_queue_idle_seq = 0;
static int g_last_reset_seq = 0;
static int g_gprof_rebinds = 0;
static VkCommandBuffer g_gprof_upload_cb = VK_NULL_HANDLE;
static VkResult g_next_end_res = VK_SUCCESS;
static VkResult g_next_submit_res = VK_SUCCESS;
static VkResult g_next_begin_res = VK_SUCCESS;
static VkResult g_next_reset_res = VK_SUCCESS;
static int g_device_lost_calls = 0;
static int g_replay_fatal_calls = 0;
static uintptr_t g_cb_seq = 0x1000;

struct DeviceLostTrap {};
struct ReplayFatalTrap { const char* why; };

void gprof_rebind_upload(int, VkCommandBuffer upload) {
    g_gprof_rebinds++;
    g_gprof_upload_cb = upload;
}
void full_barrier(VkCommandBuffer, const char* = nullptr) {}
void queue_flush_locked() {}
void* reflex_submit_id(void*) { return nullptr; }
bool memory_sparse_wait(VkSemaphoreSubmitInfo*) { return false; }
[[noreturn]] void device_lost() { g_device_lost_calls++; throw DeviceLostTrap{}; }
[[noreturn]] void replay_fatal(const char* why) { g_replay_fatal_calls++; throw ReplayFatalTrap{why}; }
template <typename... Args> void logf(const char*, Args...) {}

VkResult vkEndCommandBuffer(VkCommandBuffer) {
    VkResult r = g_next_end_res;
    g_next_end_res = VK_SUCCESS;
    return r;
}
VkResult vkBeginCommandBuffer(VkCommandBuffer, const VkCommandBufferBeginInfo*) {
    g_begins++;
    VkResult r = g_next_begin_res;
    g_next_begin_res = VK_SUCCESS;
    return r;
}
VkResult vkAllocateCommandBuffers(VkDevice, const VkCommandBufferAllocateInfo*, VkCommandBuffer* out) {
    g_allocs++;
    *out = reinterpret_cast<VkCommandBuffer>(g_cb_seq += 0x10);
    return VK_SUCCESS;
}
VkResult submit_or_retry(const VkSubmitInfo2&, VkFence fence) {
    g_submits++;
    if (fence == VK_NULL_HANDLE) g_async_submits++;
    else g_fence_submits++;
    VkResult r = g_next_submit_res;
    g_next_submit_res = VK_SUCCESS;
    return r;
}
VkResult vkWaitForFences(VkDevice, uint32_t, const VkFence*, VkBool32, uint64_t) { g_waits++; return VK_SUCCESS; }
VkResult vkResetFences(VkDevice, uint32_t, const VkFence*) { return VK_SUCCESS; }
VkResult vkResetCommandPool(VkDevice, VkCommandPool, uint32_t) {
    g_resets++;
    g_last_reset_seq = ++g_event_seq;
    VkResult r = g_next_reset_res;
    g_next_reset_res = VK_SUCCESS;
    return r;
}
VkResult vkQueueWaitIdle(VkQueue) {
    g_queue_idles++;
    g_last_queue_idle_seq = ++g_event_seq;
    return VK_SUCCESS;
}

@FLUSH_FN@
} // namespace mkwvk

#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)

int main() {
    using namespace mkwvk;
    Recording& r = recordings[0];
    r.upload = reinterpret_cast<VkCommandBuffer>(0x1000);
    r.upload_bufs = {r.upload};
    r.upload_idx = 0;

    // 1. 14 chunk flushes (1365x1365x90 ASTC array): all async, 0 fence waits, 0 pool resets.
    VkCommandBuffer cmd = r.upload;
    for (int i = 0; i < 14; i++) {
        VkCommandBuffer prev = cmd;
        CHECK(replay_flush_upload(cmd));
        CHECK(cmd != prev);
        CHECK(cmd == r.upload);
        CHECK(g_gprof_upload_cb == cmd);
    }
    CHECK(g_gprof_rebinds == 14);
    CHECK(g_submits == 14);
    CHECK(g_async_submits == 14);
    CHECK(g_fence_submits == 0);
    CHECK(g_waits == 0);
    CHECK(g_resets == 0);
    CHECK(g_allocs == 14);
    CHECK(g_begins == 14);
    CHECK(r.upload_bufs.size() == 15);

    // 2. Slot reuse: reset index to 0 and flush 14 chunks again -> 0 new allocations, 0 waits.
    r.upload_idx = 0;
    r.upload = r.upload_bufs[0];
    cmd = r.upload;
    for (int i = 0; i < 14; i++) CHECK(replay_flush_upload(cmd));
    CHECK(g_allocs == 14);
    CHECK(g_waits == 0);
    CHECK(g_resets == 0);

    // 3. Exceeding kMaxAsyncUploadChunks (64) triggers bounded-sync fallback cleanly.
    r.upload_idx = 0;
    r.upload = r.upload_bufs[0];
    cmd = r.upload;
    for (int i = 0; i < 64; i++) CHECK(replay_flush_upload(cmd));
    CHECK(g_waits == 1);
    CHECK(g_resets == 1);
    CHECK(g_fence_submits == 1);
    CHECK(r.upload_idx == 0);
    CHECK(r.upload == r.upload_bufs[0]);
    CHECK(cmd == r.upload_bufs[0]);
    CHECK(g_gprof_upload_cb == r.upload_bufs[0]);

    // 4. Non-DEVICE_LOST submit error after prior async chunks (upload_idx > 0) must vkQueueWaitIdle BEFORE pool reset.
    CHECK(replay_flush_upload(cmd));
    CHECK(replay_flush_upload(cmd));
    CHECK(r.upload_idx == 2);
    int prev_idles = g_queue_idles;
    int prev_resets = g_resets;
    g_next_submit_res = -1; // VK_ERROR_OUT_OF_HOST_MEMORY
    CHECK(replay_flush_upload(cmd));
    CHECK(g_queue_idles == prev_idles + 1);
    CHECK(g_resets == prev_resets + 1);
    CHECK(g_last_queue_idle_seq < g_last_reset_seq);
    CHECK(r.upload_idx == 0);

    // 5. Non-DEVICE_LOST vkEndCommandBuffer error after prior async chunks must also vkQueueWaitIdle BEFORE pool reset.
    CHECK(replay_flush_upload(cmd));
    CHECK(r.upload_idx == 1);
    prev_idles = g_queue_idles;
    prev_resets = g_resets;
    g_next_end_res = -1; // VK_ERROR_OUT_OF_HOST_MEMORY
    CHECK(replay_flush_upload(cmd));
    CHECK(g_queue_idles == prev_idles + 1);
    CHECK(g_resets == prev_resets + 1);
    CHECK(g_last_queue_idle_seq < g_last_reset_seq);
    CHECK(r.upload_idx == 0);

    // 6. Async next CB path: non-DEVICE_LOST vkBeginCommandBuffer failure must abort via replay_fatal (never return true).
    {
        bool caught_fatal = false;
        const char* fatal_why = nullptr;
        int prev_lost = g_device_lost_calls;
        int prev_fatal = g_replay_fatal_calls;
        g_next_begin_res = -1; // VK_ERROR_OUT_OF_HOST_MEMORY
        try {
            (void)replay_flush_upload(cmd);
            CHECK(false);
        } catch (const ReplayFatalTrap& t) {
            caught_fatal = true;
            fatal_why = t.why;
        }
        CHECK(caught_fatal && fatal_why && std::strstr(fatal_why, "vkBeginCommandBuffer") != nullptr);
        CHECK(g_replay_fatal_calls == prev_fatal + 1);
        CHECK(g_device_lost_calls == prev_lost);
    }

    // 7. Async next CB path: VK_ERROR_DEVICE_LOST on vkBeginCommandBuffer must invoke device_lost().
    {
        bool caught_lost = false;
        int prev_lost = g_device_lost_calls;
        int prev_fatal = g_replay_fatal_calls;
        g_next_begin_res = VK_ERROR_DEVICE_LOST;
        try {
            (void)replay_flush_upload(cmd);
            CHECK(false);
        } catch (const DeviceLostTrap&) {
            caught_lost = true;
        }
        CHECK(caught_lost);
        CHECK(g_device_lost_calls == prev_lost + 1);
        CHECK(g_replay_fatal_calls == prev_fatal);
    }

    // 8. Pool-reset fallback path: non-DEVICE_LOST vkBeginCommandBuffer failure must abort via replay_fatal.
    {
        bool caught_fatal = false;
        const char* fatal_why = nullptr;
        int prev_lost = g_device_lost_calls;
        int prev_fatal = g_replay_fatal_calls;
        g_next_submit_res = -1; // force pool-reset fallback path
        g_next_begin_res = -1;  // VK_ERROR_OUT_OF_HOST_MEMORY on fallback vkBeginCommandBuffer
        try {
            (void)replay_flush_upload(cmd);
            CHECK(false);
        } catch (const ReplayFatalTrap& t) {
            caught_fatal = true;
            fatal_why = t.why;
        }
        CHECK(caught_fatal && fatal_why && std::strstr(fatal_why, "vkBeginCommandBuffer") != nullptr);
        CHECK(g_replay_fatal_calls == prev_fatal + 1);
        CHECK(g_device_lost_calls == prev_lost);
    }

    // 9. Pool-reset fallback path: VK_ERROR_DEVICE_LOST on vkBeginCommandBuffer must invoke device_lost().
    {
        bool caught_lost = false;
        int prev_lost = g_device_lost_calls;
        int prev_fatal = g_replay_fatal_calls;
        g_next_submit_res = -1; // force pool-reset fallback path
        g_next_begin_res = VK_ERROR_DEVICE_LOST;
        try {
            (void)replay_flush_upload(cmd);
            CHECK(false);
        } catch (const DeviceLostTrap&) {
            caught_lost = true;
        }
        CHECK(caught_lost);
        CHECK(g_device_lost_calls == prev_lost + 1);
        CHECK(g_replay_fatal_calls == prev_fatal);
    }

    // 10. Pool-reset fallback path: non-DEVICE_LOST vkResetCommandPool failure must abort via replay_fatal.
    {
        bool caught_fatal = false;
        const char* fatal_why = nullptr;
        int prev_lost = g_device_lost_calls;
        int prev_fatal = g_replay_fatal_calls;
        g_next_submit_res = -1; // force pool-reset fallback path
        g_next_reset_res = -1;  // VK_ERROR_OUT_OF_HOST_MEMORY on vkResetCommandPool
        try {
            (void)replay_flush_upload(cmd);
            CHECK(false);
        } catch (const ReplayFatalTrap& t) {
            caught_fatal = true;
            fatal_why = t.why;
        }
        CHECK(caught_fatal && fatal_why && std::strstr(fatal_why, "vkResetCommandPool") != nullptr);
        CHECK(g_replay_fatal_calls == prev_fatal + 1);
        CHECK(g_device_lost_calls == prev_lost);
    }

    // 11. Pool-reset fallback path: VK_ERROR_DEVICE_LOST on vkResetCommandPool must invoke device_lost().
    {
        bool caught_lost = false;
        int prev_lost = g_device_lost_calls;
        int prev_fatal = g_replay_fatal_calls;
        g_next_submit_res = -1; // force pool-reset fallback path
        g_next_reset_res = VK_ERROR_DEVICE_LOST;
        try {
            (void)replay_flush_upload(cmd);
            CHECK(false);
        } catch (const DeviceLostTrap&) {
            caught_lost = true;
        }
        CHECK(caught_lost);
        CHECK(g_device_lost_calls == prev_lost + 1);
        CHECK(g_replay_fatal_calls == prev_fatal);
    }

    std::puts("PASS: replay_flush_upload submits ASTC chunks asynchronously without mid-frame vkWaitForFences");
}
"""


def detect_cxx() -> str:
    env_cxx = os.environ.get("CXX", "").strip()
    if env_cxx:
        return env_cxx
    if os.name == "nt":
        mingw = os.environ.get("CLAYSONG_MINGW", "").strip()
        if mingw:
            cand = Path(mingw) / "bin" / "clang++.exe"
            if cand.is_file():
                return str(cand)
    for name in ("clang++", "g++", "c++"):
        found = shutil.which(name)
        if found:
            return found
    return "clang++"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=None)
    parser.add_argument("--source", type=Path, default=ROOT)
    args = parser.parse_args()
    cxx = args.cxx or detect_cxx()
    cxx_cmd = parse_compiler(cxx) or [cxx]

    replay = (args.source / "gpu" / "vk" / "vk_replay.cpp").read_text(encoding="utf-8")
    tex = (args.source / "gpu" / "vk" / "vk_texture.cpp").read_text(encoding="utf-8")

    if "bool replay_flush_upload(VkCommandBuffer& cur)" not in replay:
        raise SystemExit("FAIL: replay_flush_upload does not take VkCommandBuffer& cur to advance handle")
    if "up_cmd = cmd;" not in block(tex, "bool upload_astc_gpu("):
        raise SystemExit("FAIL: upload_astc_gpu does not update up_cmd = cmd after replay_flush_upload")
    for fn_name in ("void submit_recording(", "void part_submit("):
        fn_src = block(replay, fn_name)
        if "r.upload_idx > 0" not in fn_src or "vkQueueWaitIdle(dev.queue)" not in fn_src:
            raise SystemExit(f"FAIL: {fn_name} missing vkQueueWaitIdle(dev.queue) guard when r.upload_idx > 0 on error")
    if "gprof_submitted(r.slot, uploads || r.upload_idx > 0)" not in block(replay, "void submit_recording("):
        raise SystemExit("FAIL: submit_recording does not pass uploads || r.upload_idx > 0 to gprof_submitted")

    flush_fn = block(replay, "void ensure_upload_begun(Recording& r) {") + "\n" + block(replay, "bool replay_flush_upload(")
    with tempfile.TemporaryDirectory(prefix="async-astc-chunks-") as folder:
        src = Path(folder) / "async_astc_chunks.cpp"
        src.write_text(HARNESS.replace("@FLUSH_FN@", flush_fn), encoding="utf-8")
        exe = Path(folder) / ("async_astc_chunks.exe" if os.name == "nt" else "async_astc_chunks")
        subprocess.run([*cxx_cmd, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-Wno-missing-field-initializers",
                        "-I", str(ROOT / "gpu" / "vk"), str(src), "-o", str(exe)], check=True)
        env = os.environ.copy()
        extra_paths = [str(Path(shutil.which(tok) or tok).resolve().parent) for tok in cxx_cmd if tok and not tok.startswith("-")]
        if extra_paths:
            env["PATH"] = os.pathsep.join(extra_paths) + os.pathsep + env.get("PATH", "")
        subprocess.run([str(exe)], check=True, env=env)


if __name__ == "__main__":
    main()
