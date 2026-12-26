"""Wave 6C (RX_VK_RECORDER_FAST): compact POD packet encoding, exact-size ring reservation/wrapping,
mixed fast+legacy packets (HOS_AB flip), batched R advancement, 12,000+ randomized commands parity,
inline g_call_count_on, source wiring checks, and broken variants (MUST_FAIL).

python -I -B tests/test_vk_recorder_fast.py --headers <Vulkan-Headers/include> [--cxx clang++]
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_recorder_sync as recsync  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = recsync.ROOT
VK = recsync.VK

CPP_SRC = r"""
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <thread>
#include <type_traits>
#include <vector>

#include "vk_work.h"

namespace mkwvk {
thread_local uint64_t work_epoch = 0;
thread_local bool other_work_since_barrier = true;
bool gprof_glue_on() { return false; }
GprofGlue::GprofGlue(VkCommandBuffer c, const char* l) : cmd(c), label(l) {}
GprofGlue::~GprofGlue() {}
const char* const call_kind_names[kCallKinds] = {};
std::atomic<uint64_t> call_counts[kCallKinds];
bool call_count_on() { return false; }
void logf(const char* fmt, ...) {
    char b[1024];
    va_list a;
    va_start(a, fmt);
    std::vsnprintf(b, sizeof b, fmt, a);
    va_end(a);
    std::printf("LOG: %s\n", b);
}
} // namespace mkwvk
namespace rec = mkwvk::rec;

struct Call {
    std::string op, bytes;
    bool operator==(const Call& o) const { return op == o.op && bytes == o.bytes; }
};
static std::vector<Call> g_log;
static std::mutex g_log_mu;
static void begin(const char* op) { g_log.push_back({op, {}}); }
template <class T> static void put(const T& v) {
    static_assert(std::is_arithmetic_v<T> || std::is_enum_v<T>);
    g_log.back().bytes.append(reinterpret_cast<const char*>(&v), sizeof v);
}
template <class T> static void handle(T h) { put((uint64_t)(uintptr_t)h); }
static void raw(const void* p, size_t n) { if (n) g_log.back().bytes.append(static_cast<const char*>(p), n); }
template <class T, class F> static void each(const T* p, uint32_t n, F f) {
    put(n);
    if (!n) return;
    put((uint8_t)(p != nullptr));
    if (p) for (uint32_t i = 0; i < n; i++) f(p[i]);
}
static void L(const VkViewport& v) { put(v.x), put(v.y), put(v.width), put(v.height), put(v.minDepth), put(v.maxDepth); }
static void L(const VkRect2D& r) { put(r.offset.x), put(r.offset.y), put(r.extent.width), put(r.extent.height); }

template <class F> struct Stub;
template <class R, class... A> struct Stub<R(VKAPI_PTR*)(A...)> {
    static R VKAPI_CALL call(A...) { if constexpr (!std::is_void_v<R>) return R{}; }
};
#define F(name, params, ...) static void VKAPI_CALL fake_##name params { std::lock_guard lk(g_log_mu); begin(#name); __VA_ARGS__ }
F(vkCmdBindPipeline, (VkCommandBuffer cb, VkPipelineBindPoint bp, VkPipeline p), handle(cb), put(bp), handle(p);)
F(vkCmdDraw, (VkCommandBuffer cb, uint32_t a, uint32_t b, uint32_t c, uint32_t d), handle(cb), put(a), put(b), put(c), put(d);)
F(vkCmdDrawIndexed, (VkCommandBuffer cb, uint32_t a, uint32_t b, uint32_t c, int32_t d, uint32_t e), handle(cb), put(a), put(b), put(c), put(d), put(e);)
F(vkCmdDrawMeshTasksEXT, (VkCommandBuffer cb, uint32_t x, uint32_t y, uint32_t z), handle(cb), put(x), put(y), put(z);)
F(vkCmdBindIndexBuffer, (VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, VkIndexType t), handle(cb), handle(b), put(o), put(t);)
F(vkCmdSetDepthTestEnable, (VkCommandBuffer cb, VkBool32 v), handle(cb), put(v);)
F(vkCmdSetDepthWriteEnable, (VkCommandBuffer cb, VkBool32 v), handle(cb), put(v);)
F(vkCmdSetCullMode, (VkCommandBuffer cb, VkCullModeFlags v), handle(cb), put(v);)
F(vkCmdSetFrontFace, (VkCommandBuffer cb, VkFrontFace v), handle(cb), put(v);)
F(vkCmdSetPrimitiveTopology, (VkCommandBuffer cb, VkPrimitiveTopology v), handle(cb), put(v);)
F(vkCmdSetPrimitiveRestartEnable, (VkCommandBuffer cb, VkBool32 v), handle(cb), put(v);)
F(vkCmdSetStencilTestEnable, (VkCommandBuffer cb, VkBool32 v), handle(cb), put(v);)
F(vkCmdSetBlendConstants, (VkCommandBuffer cb, const float b[4]), handle(cb); each(b, 4, [](float v) { put(v); });)
F(vkCmdSetStencilReference, (VkCommandBuffer cb, VkStencilFaceFlags f, uint32_t v), handle(cb), put(f), put(v);)
F(vkCmdSetDepthBias, (VkCommandBuffer cb, float a, float b, float c), handle(cb), put(a), put(b), put(c);)
F(vkCmdSetDepthBiasEnable, (VkCommandBuffer cb, VkBool32 v), handle(cb), put(v);)
F(vkCmdSetDepthBoundsTestEnable, (VkCommandBuffer cb, VkBool32 v), handle(cb), put(v);)
F(vkCmdSetRasterizerDiscardEnable, (VkCommandBuffer cb, VkBool32 v), handle(cb), put(v);)
F(vkCmdPushConstants, (VkCommandBuffer cb, VkPipelineLayout l, VkShaderStageFlags f, uint32_t o, uint32_t s, const void* v),
  handle(cb), handle(l), put(f), put(o), put(s); if (v && s) raw(v, s);)
F(vkCmdBindVertexBuffers2, (VkCommandBuffer cb, uint32_t first, uint32_t n, const VkBuffer* b, const VkDeviceSize* o, const VkDeviceSize* s, const VkDeviceSize* st),
  handle(cb), put(first), put(n);
  each(b, n, [](VkBuffer v) { handle(v); });
  each(o, n, [](VkDeviceSize v) { put(v); });
  each(s, n, [](VkDeviceSize v) { put(v); });
  each(st, n, [](VkDeviceSize v) { put(v); });)
F(vkCmdSetViewportWithCount, (VkCommandBuffer cb, uint32_t n, const VkViewport* v), handle(cb); each(v, n, [](const VkViewport& x) { L(x); });)
F(vkCmdSetScissorWithCount, (VkCommandBuffer cb, uint32_t n, const VkRect2D* r), handle(cb); each(r, n, [](const VkRect2D& x) { L(x); });)
F(vkCmdSetColorBlendEnableEXT, (VkCommandBuffer cb, uint32_t first, uint32_t n, const VkBool32* v), handle(cb), put(first); each(v, n, [](VkBool32 x) { put(x); });)
F(vkCmdSetColorWriteMaskEXT, (VkCommandBuffer cb, uint32_t first, uint32_t n, const VkColorComponentFlags* v), handle(cb), put(first); each(v, n, [](VkColorComponentFlags x) { put(x); });)
F(vkCmdSetLineWidth, (VkCommandBuffer cb, float w), handle(cb), put(w);)
F(vkCmdFillBuffer, (VkCommandBuffer cb, VkBuffer b, VkDeviceSize o, VkDeviceSize s, uint32_t d), handle(cb), handle(b), put(o), put(s), put(d);)
F(vkCmdSetViewport, (VkCommandBuffer cb, uint32_t first, uint32_t n, const VkViewport* v), handle(cb), put(first); each(v, n, [](const VkViewport& x) { L(x); });)

namespace vkx {
#define RX_FAKE(fn) PFN_##fn fn = Stub<PFN_##fn>::call;
RX_REC_CALLS(RX_FAKE, RX_FAKE)
RX_FAKE(vkBeginCommandBuffer) RX_FAKE(vkEndCommandBuffer) RX_FAKE(vkResetCommandPool) RX_FAKE(vkQueueSubmit2) RX_FAKE(vkWaitForFences)
RX_FAKE(vkGetQueryPoolResults) RX_FAKE(vkDestroyBuffer) RX_FAKE(vkDestroyDevice) RX_FAKE(vkGetSemaphoreCounterValue)
RX_FAKE(vkWaitSemaphores) RX_FAKE(vkGetQueueCheckpointDataNV) RX_FAKE(vkGetDeviceFaultInfoEXT) RX_FAKE(vkResetDescriptorPool)
RX_FAKE(vkDestroyDescriptorPool) RX_FAKE(vkResetFences)
#undef RX_FAKE
} // namespace vkx

static void install_fakes() {
#define SET_F(fn) vkx::fn = fake_##fn;
    SET_F(vkCmdBindPipeline) SET_F(vkCmdDraw) SET_F(vkCmdDrawIndexed) SET_F(vkCmdDrawMeshTasksEXT) SET_F(vkCmdBindIndexBuffer)
    SET_F(vkCmdSetDepthTestEnable) SET_F(vkCmdSetDepthWriteEnable) SET_F(vkCmdSetCullMode) SET_F(vkCmdSetFrontFace)
    SET_F(vkCmdSetPrimitiveTopology) SET_F(vkCmdSetPrimitiveRestartEnable) SET_F(vkCmdSetStencilTestEnable) SET_F(vkCmdSetBlendConstants)
    SET_F(vkCmdSetStencilReference) SET_F(vkCmdSetDepthBias) SET_F(vkCmdSetDepthBiasEnable) SET_F(vkCmdSetDepthBoundsTestEnable)
    SET_F(vkCmdSetRasterizerDiscardEnable) SET_F(vkCmdPushConstants) SET_F(vkCmdBindVertexBuffers2) SET_F(vkCmdSetViewportWithCount)
    SET_F(vkCmdSetScissorWithCount) SET_F(vkCmdSetColorBlendEnableEXT) SET_F(vkCmdSetColorWriteMaskEXT)
    SET_F(vkCmdSetLineWidth) SET_F(vkCmdFillBuffer) SET_F(vkCmdSetViewport)
#undef SET_F
}

template <class T> static T H(uint64_t v) { return (T)(uintptr_t)v; }
template <class T> static void poison(T* p, size_t n = 1) { std::memset((void*)p, 0xCD, sizeof(T) * n); }

static rec::DrainingMutex g_replay_mu;

static void watchdog_start(const char* name) {
    std::thread([name] {
        std::this_thread::sleep_for(std::chrono::seconds(4));
        std::fprintf(stderr, "FAIL: watchdog timeout in %s\n", name);
        std::fflush(stderr);
        std::_Exit(1);
    }).detach();
}

static void emit_all_fast_ops(uint32_t seed, bool do_poison) {
    const VkCommandBuffer cb = H<VkCommandBuffer>(0x100 + (seed & 3));
    const VkPipelineLayout lay = H<VkPipelineLayout>(0x300);
    vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, H<VkPipeline>(0x800 + seed));
    vkCmdDraw(cb, 3 + seed, 1, 0, seed);
    vkCmdDrawIndexed(cb, 36 + seed, 2, 1, -(int32_t)(seed & 15), 4);
    vkCmdDrawMeshTasksEXT(cb, 4, 2, 1);
    vkCmdBindIndexBuffer(cb, H<VkBuffer>(0xB100 + seed), 128 + seed * 4, VK_INDEX_TYPE_UINT32);
    vkCmdSetDepthTestEnable(cb, seed & 1);
    vkCmdSetDepthWriteEnable(cb, (seed >> 1) & 1);
    vkCmdSetCullMode(cb, VK_CULL_MODE_BACK_BIT);
    vkCmdSetFrontFace(cb, VK_FRONT_FACE_CLOCKWISE);
    vkCmdSetPrimitiveTopology(cb, VK_PRIMITIVE_TOPOLOGY_TRIANGLE_STRIP);
    vkCmdSetPrimitiveRestartEnable(cb, (seed >> 2) & 1);
    vkCmdSetStencilTestEnable(cb, (seed >> 3) & 1);
    float blend[4] = {0.1f + seed, 0.2f, 0.3f, 0.4f};
    vkCmdSetBlendConstants(cb, blend);
    if (do_poison) poison(blend, 4);
    vkCmdSetStencilReference(cb, VK_STENCIL_FACE_FRONT_AND_BACK, 7 + seed);
    vkCmdSetDepthBias(cb, 1.25f, 0.0f, -0.5f);
    vkCmdSetDepthBiasEnable(cb, VK_TRUE);
    vkCmdSetDepthBoundsTestEnable(cb, VK_FALSE);
    vkCmdSetRasterizerDiscardEnable(cb, VK_FALSE);

    // Bounded small-array commands (including 0, small, and max inline caps)
    uint8_t pc[256];
    for (int i = 0; i < 256; i++) pc[i] = (uint8_t)(i + seed);
    vkCmdPushConstants(cb, lay, VK_SHADER_STAGE_ALL_GRAPHICS, 0, 0, pc);
    vkCmdPushConstants(cb, lay, VK_SHADER_STAGE_ALL_GRAPHICS, 16, 64, pc);
    vkCmdPushConstants(cb, lay, VK_SHADER_STAGE_ALL_GRAPHICS, 0, 256, pc);
    if (do_poison) poison(pc, 256);

    VkBuffer vbs[16];
    VkDeviceSize offs[16], szs[16], strs[16];
    for (int i = 0; i < 16; i++) {
        vbs[i] = H<VkBuffer>(0x9000 + i + seed);
        offs[i] = 64ull * i;
        szs[i] = 1024 + i;
        strs[i] = 16 + i;
    }
    vkCmdBindVertexBuffers2(cb, 0, 16, vbs, offs, szs, strs);
    vkCmdBindVertexBuffers2(cb, 2, 3, vbs, offs, nullptr, nullptr);
    vkCmdBindVertexBuffers2(cb, 0, 0, nullptr, nullptr, nullptr, nullptr);
    if (do_poison) poison(vbs, 16), poison(offs, 16), poison(szs, 16), poison(strs, 16);

    VkViewport vps[16];
    VkRect2D scs[16];
    for (int i = 0; i < 16; i++) {
        vps[i] = {(float)i, (float)seed, 1280.0f, 720.0f, 0.0f, 1.0f};
        scs[i] = {{i, (int32_t)seed}, {640u, 360u}};
    }
    vkCmdSetViewportWithCount(cb, 1, vps);
    vkCmdSetViewportWithCount(cb, 16, vps);
    vkCmdSetScissorWithCount(cb, 1, scs);
    vkCmdSetScissorWithCount(cb, 16, scs);
    if (do_poison) poison(vps, 16), poison(scs, 16);

    VkBool32 en[8];
    VkColorComponentFlags wm[8];
    for (int i = 0; i < 8; i++) en[i] = (i + seed) & 1, wm[i] = 0xF >> (i & 3);
    vkCmdSetColorBlendEnableEXT(cb, 0, 8, en);
    vkCmdSetColorWriteMaskEXT(cb, 0, 8, wm);
    if (do_poison) poison(en, 8), poison(wm, 8);
}

static void emit_over_cap_and_cold(uint32_t seed, bool do_poison) {
    const VkCommandBuffer cb = H<VkCommandBuffer>(0x100);
    const VkPipelineLayout lay = H<VkPipelineLayout>(0x300);
    uint8_t pc[320];
    for (size_t i = 0; i < sizeof pc; i++) pc[i] = (uint8_t)(i * 3 + seed);
    vkCmdPushConstants(cb, lay, VK_SHADER_STAGE_ALL_GRAPHICS, 0, sizeof pc, pc);   // (> 256 -> legacy)
    if (do_poison) poison(pc, sizeof pc);

    VkBuffer vbs[17];
    VkDeviceSize offs[17], szs[17], strs[17];
    for (int i = 0; i < 17; i++) vbs[i] = H<VkBuffer>(0x9500 + i), offs[i] = i * 8ull, szs[i] = 512, strs[i] = 32;
    vkCmdBindVertexBuffers2(cb, 0, 17, vbs, offs, szs, strs);   // (> 16 -> legacy)
    if (do_poison) poison(vbs, 17), poison(offs, 17), poison(szs, 17), poison(strs, 17);

    VkViewport vps[17]{};
    VkRect2D scs[17]{};
    for (int i = 0; i < 17; i++) vps[i] = {(float)i, 0, 100, 100, 0, 1}, scs[i] = {{i, 0}, {100, 100}};
    vkCmdSetViewportWithCount(cb, 17, vps);   // (> 16 -> legacy)
    vkCmdSetScissorWithCount(cb, 17, scs);    // (> 16 -> legacy)
    if (do_poison) poison(vps, 17), poison(scs, 17);

    VkBool32 en[9]{};
    VkColorComponentFlags wm[9]{};
    for (int i = 0; i < 9; i++) en[i] = i & 1, wm[i] = 0xF;
    vkCmdSetColorBlendEnableEXT(cb, 0, 9, en);   // (> 8 -> legacy)
    vkCmdSetColorWriteMaskEXT(cb, 0, 9, wm);     // (> 8 -> legacy)
    if (do_poison) poison(en, 9), poison(wm, 9);

    vkCmdSetLineWidth(cb, 2.5f);
    vkCmdFillBuffer(cb, H<VkBuffer>(0xE001), 0, 64, 0x12345678u);
    VkViewport vp{0, 0, 800, 600, 0, 1};
    vkCmdSetViewport(cb, 0, 1, &vp);
    if (do_poison) poison(&vp);
}

static void check_same(const char* what, const std::vector<Call>& a, const std::vector<Call>& b) {
    if (a.size() != b.size()) {
        std::fprintf(stderr, "FAIL %s: count mismatch %zu vs %zu\n", what, a.size(), b.size());
        std::_Exit(1);
    }
    for (size_t i = 0; i < a.size(); i++) {
        if (!(a[i] == b[i])) {
            std::fprintf(stderr, "FAIL %s: call %zu differs (%s vs %s)\n", what, i, a[i].op.c_str(), b[i].op.c_str());
            std::_Exit(1);
        }
    }
}

int main(int argc, char** argv) {
    const std::string mode_arg = argc > 1 ? argv[1] : "all";
    install_fakes();
    rec::g_stats_log = false;

    // 1. Default g_fast & env mode_init check
    if (mode_arg == "env_off") {
        const int m = rec::mode();
        if (m != rec::THREAD || rec::g_fast.load()) {
            std::fprintf(stderr, "FAIL env_off: mode=%d g_fast=%d\n", m, (int)rec::g_fast.load());
            return 1;
        }
        std::printf("PASS env_off\n");
        return 0;
    }

    watchdog_start(mode_arg.c_str());

    // 2. Inline g_call_count_on check
    {
        mkwvk::g_call_count_on = false;
        mkwvk::call_counts[mkwvk::CK_BindPipeline] = 0;
        rec::set_mode(rec::OFF);
        vkCmdBindPipeline(H<VkCommandBuffer>(0x100), VK_PIPELINE_BIND_POINT_GRAPHICS, H<VkPipeline>(0x800));
        if (mkwvk::call_counts[mkwvk::CK_BindPipeline].load() != 0) {
            std::fprintf(stderr, "FAIL: g_call_count_on=false incremented counter\n");
            return 1;
        }
        mkwvk::g_call_count_on = true;
        vkCmdBindPipeline(H<VkCommandBuffer>(0x100), VK_PIPELINE_BIND_POINT_GRAPHICS, H<VkPipeline>(0x800));
        if (mkwvk::call_counts[mkwvk::CK_BindPipeline].load() != 1) {
            std::fprintf(stderr, "FAIL: g_call_count_on=true did not increment counter\n");
            return 1;
        }
        mkwvk::g_call_count_on = false;
        g_log.clear();
    }

    // 3. Fast POD parity + over-cap fallback parity + poison
    {
        rec::g_poison = true;
        rec::set_mode(rec::OFF);
        g_log.clear();
        emit_all_fast_ops(1, false);
        emit_over_cap_and_cold(1, false);
        const std::vector<Call> ref = g_log;

        rec::g_fast = true;
        rec::set_mode(rec::THREAD);
        g_log.clear();
        {
            std::lock_guard lk(g_replay_mu);
            emit_all_fast_ops(1, true);
            emit_over_cap_and_cold(1, true);
        }
        check_same("fast_and_overcap", ref, g_log);
        rec::set_mode(rec::OFF);
        rec::g_poison = false;
        std::printf("PASS fast_and_overcap (%zu calls)\n", ref.size());
    }

    // 4. Exact-size ring reservation & wrap boundaries (tail >= room, sizeof(Packet) <= tail < room, tail == 16 < sizeof(Packet), exact fit)
    {
        rec::g_rec.stop();
        const size_t saved_bytes = rec::g_ring_bytes, saved_room = rec::g_ring_room;
        rec::g_ring_bytes = 4096, rec::g_ring_room = 1024;
        rec::g_fast = true;
        rec::set_mode(rec::THREAD);
        // Start recorder
        {
            std::lock_guard lk(g_replay_mu);
            vkCmdDraw(H<VkCommandBuffer>(0x100), 1, 1, 0, 0);
        }
        const uint64_t cap = rec::g_rec.cap;
        const size_t room = rec::g_rec.room;

        // Place w at cap - 128 (less than room=1024, >= sizeof(Packet)=32, >= need=64) -> MUST fit WITHOUT wrapping!
        auto set_pos = [&](uint64_t pos) {
            rec::g_rec.stop();
            rec::g_rec.W.store(pos), rec::g_rec.R.store(pos);
            std::lock_guard lk(g_replay_mu);
            // dummy start without moving pos? start() keeps at=W.load()!
            if (!rec::g_rec.start()) std::_Exit(2);
        };

        // 4a: tail = 128 < room (1024), need = 64 -> must NOT wrap; w advances by exactly 64!
        rec::set_mode(rec::OFF);
        g_log.clear();
        vkCmdDraw(H<VkCommandBuffer>(0x100), 10, 20, 30, 40);
        const std::vector<Call> ref1 = g_log;

        rec::set_mode(rec::THREAD);
        const uint64_t base_pos = (rec::g_rec.W.load() + cap - 1) & ~(cap - 1);
        set_pos(base_pos + cap - 128);
        g_log.clear();
        {
            std::lock_guard lk(g_replay_mu);
            const uint64_t w0 = rec::g_rec.w;
            vkCmdDraw(H<VkCommandBuffer>(0x100), 10, 20, 30, 40);
            const uint64_t used = rec::g_rec.w - w0;
            if (used != 64) {
                std::fprintf(stderr, "FAIL exact_size_no_wrap: w advanced by %llu (expected 64)\n", (unsigned long long)used);
                return 1;
            }
        }
        check_same("exact_size_no_wrap", ref1, g_log);

        // 4b: tail = 48 (>= sizeof(Packet)=32) and need = 64 -> must write wrap marker at cap-48 and place at 0!
        // Also test tail = 16 (< sizeof(Packet)=32) and need = 48 -> must skip 16 bytes without wrap marker and place at 0!
        // Also test exact fit tail = 48 and need = 48 (vkCmdSetDepthTestEnable) -> lands at cap!
        rec::set_mode(rec::OFF);
        g_log.clear();
        vkCmdSetDepthTestEnable(H<VkCommandBuffer>(0x100), VK_TRUE);
        vkCmdDraw(H<VkCommandBuffer>(0x100), 11, 22, 33, 44);
        vkCmdSetDepthTestEnable(H<VkCommandBuffer>(0x100), VK_FALSE);
        const std::vector<Call> ref_wrap = g_log;

        for (size_t tail_rem : {size_t(48), size_t(32), size_t(16)}) {
            rec::set_mode(rec::THREAD);
            const uint64_t p0 = ((rec::g_rec.W.load() + cap - 1) & ~(cap - 1)) + cap - tail_rem;
            set_pos(p0);
            g_log.clear();
            {
                std::lock_guard lk(g_replay_mu);
                // First call: vkCmdSetDepthTestEnable needs 48B. Fits when tail_rem==48 (exact!), wraps when tail_rem==32 or 16!
                vkCmdSetDepthTestEnable(H<VkCommandBuffer>(0x100), VK_TRUE);
                // Second call: vkCmdDraw needs 64B (wraps when tail_rem==48 since now at 0? Wait: after 48, at cap == 0 -> fits!)
                vkCmdDraw(H<VkCommandBuffer>(0x100), 11, 22, 33, 44);
                vkCmdSetDepthTestEnable(H<VkCommandBuffer>(0x100), VK_FALSE);
            }
            check_same("wrap_boundary", ref_wrap, g_log);
        }

        // 4c: need > room -> falls back to Enc -> direct++
        rec::set_mode(rec::THREAD);
        rec::g_rec.stop();
        rec::g_ring_bytes = 4096, rec::g_ring_room = 128;
        const uint64_t d0 = rec::g_rec.direct.load();
        {
            std::lock_guard lk(g_replay_mu);
            uint8_t pc[256]{};
            vkCmdPushConstants(H<VkCommandBuffer>(0x100), H<VkPipelineLayout>(0x300), VK_SHADER_STAGE_VERTEX_BIT, 0, 256, pc);
        }
        if (rec::g_rec.direct.load() - d0 != 1) {
            std::fprintf(stderr, "FAIL need_gt_room: direct=%llu (expected 1)\n", (unsigned long long)(rec::g_rec.direct.load() - d0));
            return 1;
        }
        (void)room;
        rec::g_rec.stop();
        rec::set_mode(rec::OFF);
        rec::g_ring_bytes = saved_bytes, rec::g_ring_room = saved_room;
        std::printf("PASS wrap_boundaries\n");
    }

    // 5. Batched R advancement (> 64 KB) + parts flush + HOS_AB mixed fast/legacy packets in-flight
    {
        rec::g_rec.stop();
        rec::g_ring_bytes = size_t(1) << 20;
        rec::g_ring_room = size_t(80) << 10;
        rec::g_parts = true;

        rec::set_mode(rec::OFF);
        g_log.clear();
        for (int b = 0; b < 8; b++) {
            for (int i = 0; i < 200; i++) {
                emit_all_fast_ops((uint32_t)(b * 200 + i), false);
            }
            emit_over_cap_and_cold((uint32_t)b, false);
        }
        const std::vector<Call> ref_mixed = g_log;

        rec::set_mode(rec::THREAD);
        g_log.clear();
        uint64_t last_ticket = 0;
        {
            std::lock_guard lk(g_replay_mu);
            for (int b = 0; b < 8; b++) {
                // Simulate HOS_AB flipping between fast and legacy at every recording boundary!
                rec::g_fast.store((b & 1) == 0, std::memory_order_relaxed);
                for (int i = 0; i < 200; i++) {
                    emit_all_fast_ops((uint32_t)(b * 200 + i), true);
                }
                emit_over_cap_and_cold((uint32_t)b, true);
                last_ticket = rec::post_part([b] { (void)b; });
                if (!last_ticket) {
                    std::fprintf(stderr, "FAIL: post_part returned 0\n");
                    return 1;
                }
            }
        }
        if (!rec::wait_part(last_ticket)) {
            std::fprintf(stderr, "FAIL: wait_part failed\n");
            return 1;
        }
        // After wait_part, R must be >= W for the part, and after wait_idle R == w.
        {
            std::lock_guard lk(g_replay_mu);
            rec::boundary(rec::B_vkDeviceWaitIdle);
            if (rec::g_rec.R.load(std::memory_order_acquire) != rec::g_rec.w) {
                std::fprintf(stderr, "FAIL: R != w after wait_idle (%llu vs %llu)\n",
                             (unsigned long long)rec::g_rec.R.load(), (unsigned long long)rec::g_rec.w);
                return 1;
            }
        }
        check_same("mixed_hos_ab_batched_r", ref_mixed, g_log);
        rec::g_rec.stop();
        rec::g_parts = false;
        rec::set_mode(rec::OFF);
        std::printf("PASS mixed_hos_ab_batched_r (%zu calls)\n", ref_mixed.size());
    }

    // 6. 12,000+ randomized commands through a tight 16 KB ring with mid-stream g_fast flips
    {
        rec::g_rec.stop();
        const size_t saved_bytes = rec::g_ring_bytes, saved_room = rec::g_ring_room;
        rec::g_ring_bytes = 16384, rec::g_ring_room = 4096;

        auto run_random = [&](bool threaded, bool do_poison) {
            uint64_t rng = 0x9E3779B97F4A7C15ull;
            auto next32 = [&]() -> uint32_t {
                rng ^= rng >> 12; rng ^= rng << 25; rng ^= rng >> 27;
                return (uint32_t)((rng * 0x2545F4914F6CDD1Dull) >> 32);
            };
            if (threaded) rec::set_mode(rec::THREAD);
            else rec::set_mode(rec::OFF);
            g_log.clear();
            std::unique_lock<rec::DrainingMutex> lk(g_replay_mu, std::defer_lock);
            if (threaded) lk.lock();
            for (int step = 0; step < 12500; step++) {
                const uint32_t flip_r = (step % 137) == 0 ? next32() : 0;
                if (threaded && (step % 137) == 0) rec::g_fast.store((flip_r & 1) != 0, std::memory_order_relaxed);
                const VkCommandBuffer cb = H<VkCommandBuffer>(0x100 + (next32() & 3));
                const uint32_t kind = next32() % 26;
                const uint32_t s = next32();
                switch (kind) {
                case 0: vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, H<VkPipeline>(0x800 + (s & 31))); break;
                case 1: vkCmdDraw(cb, s & 255, (s >> 8) & 7, s >> 16, s & 15); break;
                case 2: vkCmdDrawIndexed(cb, s & 1023, 1, s & 7, (int32_t)(s & 31) - 16, s & 3); break;
                case 3: vkCmdDrawMeshTasksEXT(cb, (s & 7) + 1, 1, 1); break;
                case 4: vkCmdBindIndexBuffer(cb, H<VkBuffer>(0xB000 + (s & 7)), (s & 63) * 4, (s & 1) ? VK_INDEX_TYPE_UINT16 : VK_INDEX_TYPE_UINT32); break;
                case 5: vkCmdSetDepthTestEnable(cb, s & 1); break;
                case 6: vkCmdSetDepthWriteEnable(cb, s & 1); break;
                case 7: vkCmdSetCullMode(cb, s & 3); break;
                case 8: vkCmdSetFrontFace(cb, (VkFrontFace)(s & 1)); break;
                case 9: vkCmdSetPrimitiveTopology(cb, (VkPrimitiveTopology)(s % 5)); break;
                case 10: vkCmdSetPrimitiveRestartEnable(cb, s & 1); break;
                case 11: vkCmdSetStencilTestEnable(cb, s & 1); break;
                case 12: {
                    float b[4] = {(float)(s & 7), 0.5f, 0.25f, 1.0f};
                    vkCmdSetBlendConstants(cb, b);
                    if (do_poison) poison(b, 4);
                    break;
                }
                case 13: vkCmdSetStencilReference(cb, VK_STENCIL_FACE_FRONT_BIT, s & 255); break;
                case 14: vkCmdSetDepthBias(cb, 1.0f, 0.0f, (float)(s & 15)); break;
                case 15: vkCmdSetDepthBiasEnable(cb, s & 1); break;
                case 16: vkCmdSetDepthBoundsTestEnable(cb, s & 1); break;
                case 17: vkCmdSetRasterizerDiscardEnable(cb, s & 1); break;
                case 18: {
                    uint8_t pc[300];
                    uint32_t sz = (s % 290);   // tests 0..256 (fast) AND 257..289 (fallback)
                    for (uint32_t i = 0; i < sz; i++) pc[i] = (uint8_t)(i ^ s);
                    vkCmdPushConstants(cb, H<VkPipelineLayout>(0x300), VK_SHADER_STAGE_ALL_GRAPHICS, 0, sz, pc);
                    if (do_poison) poison(pc, sizeof pc);
                    break;
                }
                case 19: {
                    uint32_t n = s % 18;   // tests 0..16 (fast) AND 17 (fallback)
                    VkBuffer b[18]; VkDeviceSize o[18], sz[18], st[18];
                    for (uint32_t i = 0; i < n; i++) b[i] = H<VkBuffer>(0x9000 + i), o[i] = i * 8ull, sz[i] = 1024, st[i] = 16;
                    vkCmdBindVertexBuffers2(cb, 0, n, b, o, (s & 32) ? sz : nullptr, (s & 64) ? st : nullptr);
                    if (do_poison) poison(b, 18), poison(o, 18), poison(sz, 18), poison(st, 18);
                    break;
                }
                case 20: {
                    uint32_t n = (s % 17) + 1;
                    VkViewport vp[17];
                    for (uint32_t i = 0; i < n; i++) vp[i] = {(float)i, 0, 1280, 720, 0, 1};
                    vkCmdSetViewportWithCount(cb, n, vp);
                    if (do_poison) poison(vp, 17);
                    break;
                }
                case 21: {
                    uint32_t n = (s % 17) + 1;
                    VkRect2D sc[17];
                    for (uint32_t i = 0; i < n; i++) sc[i] = {{(int32_t)i, 0}, {1280, 720}};
                    vkCmdSetScissorWithCount(cb, n, sc);
                    if (do_poison) poison(sc, 17);
                    break;
                }
                case 22: {
                    uint32_t n = (s % 9) + 1;
                    VkBool32 en[9];
                    for (uint32_t i = 0; i < n; i++) en[i] = (i + s) & 1;
                    vkCmdSetColorBlendEnableEXT(cb, 0, n, en);
                    if (do_poison) poison(en, 9);
                    break;
                }
                case 23: {
                    uint32_t n = (s % 9) + 1;
                    VkColorComponentFlags wm[9];
                    for (uint32_t i = 0; i < n; i++) wm[i] = 0xF;
                    vkCmdSetColorWriteMaskEXT(cb, 0, n, wm);
                    if (do_poison) poison(wm, 9);
                    break;
                }
                case 24: vkCmdSetLineWidth(cb, 1.0f + (float)(s & 3)); break;
                case 25: vkCmdFillBuffer(cb, H<VkBuffer>(0xE001), 0, 16, s); break;
                }
            }
            if (threaded) lk.unlock();
            rec::set_mode(rec::OFF);
        };

        run_random(false, false);
        const std::vector<Call> ref_rand = g_log;
        run_random(true, true);
        check_same("random_12500_tight_ring", ref_rand, g_log);
        rec::g_rec.stop();
        rec::g_ring_bytes = saved_bytes, rec::g_ring_room = saved_room;
        std::printf("PASS random_12500_tight_ring (%zu calls)\n", ref_rand.size());
    }

    std::printf("ALL FAST PASS\n");
    return 0;
}
"""


def check_sources():
    rec = (VK / "vk_recorder.h").read_text(encoding="utf-8")
    work = (VK / "vk_work.h").read_text(encoding="utf-8")
    replay = (VK / "vk_replay.cpp").read_text(encoding="utf-8")
    switches = (VK / "switches.def").read_text(encoding="utf-8")

    problems = []
    if "SW(RX_VK_RECORDER_FAST," not in switches:
        problems.append("gpu/vk/switches.def missing RX_VK_RECORDER_FAST")
    if "inline bool g_call_count_on = false;" not in work:
        problems.append("gpu/vk/vk_work.h missing inline bool g_call_count_on = false;")
    if "if (g_call_count_on) [[unlikely]]" not in work:
        problems.append("gpu/vk/vk_work.h call_count() does not use inline g_call_count_on")
    if 'ab_value("RX_VK_RECORDER_FAST"' not in replay:
        problems.append("gpu/vk/vk_replay.cpp does not read RX_VK_RECORDER_FAST via host->ab_value")
    if "g_call_count_on = v;" not in replay:
        problems.append("gpu/vk/vk_replay.cpp call_count_on() does not initialize g_call_count_on")
    if "if (mode() == OFF) [[likely]]" in rec:
        problems.append("gpu/vk/vk_recorder.h Route::call still marks OFF as [[likely]]")
    for sym in ("g_fast", "reserve_exact", "fast_pod_sentinel", "dispatch_fast"):
        if sym not in rec:
            problems.append("gpu/vk/vk_recorder.h missing " + sym)
    if problems:
        raise SystemExit("FAIL sources:\n  " + "\n  ".join(problems))
    print("PASS source wiring checks")


def build_exe(cxx, headers, out, rec_text, name):
    d = out / name
    d.mkdir()
    (d / "vk_loader.h").write_text(recsync.test_loader(), encoding="utf-8")
    (d / "vk_work.h").write_text((VK / "vk_work.h").read_text(encoding="utf-8"), encoding="utf-8")
    (d / "vk_recorder.h").write_text(rec_text, encoding="utf-8")
    for h in ("gpu_wait_stats.h", "vk_new.h"):
        shutil.copyfile(VK / h, d / h)
    src = d / "fast_test.cpp"
    src.write_text(CPP_SRC, encoding="utf-8")
    exe = d / ("fast_test.exe" if os.name == "nt" else "fast_test")
    cmd = [cxx, "-std=c++20", "-include", recsync.ENV_ON_H, "-O2", "-Wall", "-Wextra", "-Werror",
           "-Wno-unused-function", "-Wno-missing-field-initializers", "-DVK_NO_PROTOTYPES",
           "-D_CRT_SECURE_NO_WARNINGS", "-I" + str(d), "-I" + str(headers), str(src), "-o", str(exe)]
    if os.name != "nt":
        cmd.append("-pthread")
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        raise SystemExit("%s build failed:\n%s" % (name, r.stdout))
    return exe


def broken(text, old, new, what):
    if text.count(old) != 1:
        raise SystemExit("anchor %r (%s) must appear once in vk_recorder.h" % (what, old))
    return text.replace(old, new)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--cxx", default="clang++")
    p.add_argument("--headers", required=True)
    args = p.parse_args()

    check_sources()
    rec = (VK / "vk_recorder.h").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="vk-recorder-fast-") as tmp:
        out = Path(tmp)
        exe = build_exe(args.cxx, args.headers, out, rec, "real")

        env = dict(os.environ)
        for k in list(env):
            if k.startswith("RX_VK_RECORDER"):
                env.pop(k)
        r = subprocess.run([str(exe)], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env, timeout=120)
        print(r.stdout.rstrip())
        if r.returncode != 0 or "ALL FAST PASS" not in r.stdout:
            raise SystemExit("FAIL real fast test (code %s)" % r.returncode)

        env_off = dict(env, RX_VK_RECORDER="thread", RX_VK_RECORDER_FAST="0")
        r_off = subprocess.run([str(exe), "env_off"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env_off, timeout=30)
        print(r_off.stdout.rstrip())
        if r_off.returncode != 0 or "PASS env_off" not in r_off.stdout:
            raise SystemExit("FAIL RX_VK_RECORDER_FAST=0 check (code %s)" % r_off.returncode)

        variants = (
            ("wrap marker omitted in reserve_exact",
             broken(rec, "        if (tail < need) [[unlikely]] {\n            wait_room(tail + need);\n            if (tail >= sizeof(Packet)) {\n                Packet* mk = reinterpret_cast<Packet*>(base + off);\n                mk->run = nullptr, mk->next = nullptr, mk->op = 0, mk->size = 0;\n            }\n",
                    "        if (tail < need) [[unlikely]] {\n            wait_room(tail + need);\n            (void)off;\n", "wrap marker")),
            ("no R flush before idle",
             broken(rec, "        if (r == seen) {\n            if (r != r_pub) R.store(r, std::memory_order_release), r_pub = r;\n",
                    "        if (r == seen) {\n", "r flush")),
            ("wrong fast op dispatch (DrawIndexed args swapped)",
             broken(rec, "::vkx::vkCmdDrawIndexed(a->cb, a->a, a->b, a->c, a->d, a->e);",
                    "::vkx::vkCmdDrawIndexed(a->cb, a->a, a->b, a->c, (int32_t)a->e, (uint32_t)a->d);", "draw indexed")),
            ("stale array pointer instead of memcpy in try_fast_arr",
             broken(rec, "    if (bytes) std::memcpy(static_cast<void*>(h + 1), data, bytes);",
                    "    (void)data;", "try_fast_arr")),
        )
        for i, (what, bad_rec) in enumerate(variants):
            bexe = build_exe(args.cxx, args.headers, out, bad_rec, "broken%d" % i)
            br = subprocess.run([str(bexe)], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env, timeout=30)
            if br.returncode == 0:
                raise SystemExit("FAIL: broken variant %r passed" % what)
            print("PASS broken variant caught (%s): exit %s" % (what, br.returncode))

    print("PASS: test_vk_recorder_fast")


if __name__ == "__main__":
    main()
