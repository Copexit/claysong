"""RX_VK_DESC_SPAN_FAST: 8-entry MRU pool-span cache, non-wiping tex_desc_memo, empty ub_overlay exit, and UBO skip.

Cuts real production code from gpu/vk/vk_memory.cpp, gpu/vk/tex_desc_memo.h, gpu/vk/vk_replay.cpp, and
gpu/vk/vk_draw.cpp, compiles against minimal stubs, and verifies parity, boundaries, overflow/MRU eviction,
heat batching, Pool lifetime safety, non-wiping tex_desc_memo across reg_gen++ (unchanged & mutated slots),
empty ub_overlay early exit, and update_ubo_descriptors skip parity.

python -X utf8 -I tests/test_vk_desc_span_fast.py [--cxx clang++]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from srccut import block  # noqa: E402
from area_settings import SETTINGS_CXX  # noqa: E402

ENV_ON_H = str(Path(__file__).resolve().parents[1] / "gpu" / "vk" / "compat" / "claysong_env.h")
RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]


def fail(msg):
    print("FAIL: " + msg)
    raise SystemExit(1)


def source_checks():
    sw = (ROOT / "gpu/vk/switches.def").read_text(encoding="utf-8")
    if "SW(RX_VK_DESC_SPAN_FAST," not in sw:
        fail("gpu/vk/switches.def is missing SW(RX_VK_DESC_SPAN_FAST, ...)")
    internal = (ROOT / "gpu/vk/vk_internal.h").read_text(encoding="utf-8")
    if "bool desc_span_fast_on();" not in internal:
        fail("gpu/vk/vk_internal.h does not declare desc_span_fast_on()")
    draw = (ROOT / "gpu/vk/vk_draw.cpp").read_text(encoding="utf-8")
    if "desc_span_fast_begin_recording();" not in block(draw, "void draw_begin_recording("):
        fail("draw_begin_recording does not call desc_span_fast_begin_recording()")
    if 'host->ab_value("RX_VK_DESC_SPAN_FAST", env)' not in block(draw, "void desc_span_fast_begin_recording("):
        fail("desc_span_fast_begin_recording does not read RX_VK_DESC_SPAN_FAST via host->ab_value")
    if "bool desc_span_fast_on() {" not in draw and "bool desc_span_fast_on() { return" not in draw:
        fail("gpu/vk/vk_draw.cpp does not define desc_span_fast_on()")
    ab = (ROOT / "tests/test_hos_ab.py").read_text(encoding="utf-8")
    if '"RX_VK_DESC_SPAN_FAST": "gpu/vk/vk_draw.cpp"' not in ab:
        fail('tests/test_hos_ab.py WIRED does not list "RX_VK_DESC_SPAN_FAST"')
    replay = (ROOT / "gpu/vk/vk_replay.cpp").read_text(encoding="utf-8")
    over = block(replay, "uint64_t ub_overlay(")
    if over.index("if (first == lim) return UINT64_MAX;") > over.index("ub_gap_holds("):
        fail("ub_overlay does not exit early on first == lim before ub_gap_holds")
    mem = (ROOT / "gpu/vk/vk_memory.cpp").read_text(encoding="utf-8")
    bind = block(mem, "BufferRef gpu_buffer_bind(")
    if "span_memo_hit(" not in bind or bind.index("bind_memo_hit(") > bind.index("span_memo_hit("):
        fail("gpu_buffer_bind does not check O(1) bind_memo_hit before span_memo_hit")
    lock_pos = bind.index("std::lock_guard lk(pools_mu);")
    if "span_memo_store(p, gpu_bind_stamp(), true)" not in bind[lock_pos:]:
        fail("gpu_buffer_bind locked path must call span_memo_store(..., true) to avoid re-locking pools_mu")
    begin_sub = block(mem, "void memory_begin_submission(")
    if "span_memo_flush(true);" not in begin_sub:
        fail("memory_begin_submission does not flush span_memo pending heat")
    if begin_sub.index("span_memo_flush(true);") > begin_sub.index("mirror_epoch++;"):
        fail("memory_begin_submission must flush span_memo pending heat before mirror_epoch++ / decay / mirrors_by_heat")
    if "mirrors_by_heat();" not in begin_sub or begin_sub.index("span_memo_flush(true);") > begin_sub.index("mirrors_by_heat();"):
        fail("memory_begin_submission must flush span_memo pending heat before mirrors_by_heat()")
    end_sub = block(mem, "void memory_end_submission(")
    if "span_memo_flush(true);" not in end_sub:
        fail("memory_end_submission does not flush span_memo pending heat")


VK_STATE_STUB = r"""#pragma once
#include <cstdint>
namespace mkwvk {
constexpr int kNvnStages = 8;
struct nvn_p_bind_buf { uint64_t addr = 0; uint64_t size = 0; };
struct NvnState {
    nvn_p_bind_buf ubo[kNvnStages][16]{};
    nvn_p_bind_buf ssbo[kNvnStages][16]{};
    uint64_t tex[kNvnStages][128]{};
    uint64_t samp[kNvnStages][128]{};
    uint64_t img[kNvnStages][32]{};
};
}
"""

VK_INTERNAL_STUB = r"""#pragma once
#include <cstdint>
using VkSampler = uint64_t;
using VkImageView = uint64_t;
using VkBuffer = uint64_t;
using VkBufferView = uint64_t;
using VkDeviceAddress = uint64_t;
using VmaAllocation = void*;
using VkDeviceMemory = uint64_t;
constexpr uint64_t VK_NULL_HANDLE = 0;
constexpr uint64_t VK_WHOLE_SIZE = ~0ull;
struct BufferRef {
    VkBuffer buffer = VK_NULL_HANDLE;
    uint64_t offset = 0, size = 0;
    VkDeviceAddress address = 0;
    explicit operator bool() const { return buffer != VK_NULL_HANDLE; }
};
struct VkDescriptorBufferInfo {
    VkBuffer buffer = VK_NULL_HANDLE;
    uint64_t offset = 0;
    uint64_t range = 0;
};
struct VkWriteDescriptorSet {
    uint32_t dstBinding = 0;
    uint32_t descriptorCount = 0;
    VkDescriptorBufferInfo* pBufferInfo = nullptr;
};
enum VkImageViewType {
    VK_IMAGE_VIEW_TYPE_1D = 0,
    VK_IMAGE_VIEW_TYPE_2D = 1,
    VK_IMAGE_VIEW_TYPE_3D = 2,
    VK_IMAGE_VIEW_TYPE_CUBE = 3,
    VK_IMAGE_VIEW_TYPE_1D_ARRAY = 4,
    VK_IMAGE_VIEW_TYPE_2D_ARRAY = 5,
    VK_IMAGE_VIEW_TYPE_CUBE_ARRAY = 6,
};
enum VkImageLayout {
    VK_IMAGE_LAYOUT_GENERAL = 1,
    VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL = 4,
};
struct VkDescriptorImageInfo {
    VkSampler sampler;
    VkImageView imageView;
    VkImageLayout imageLayout;
};
"""

VK_SHADER_STUB = r"""#pragma once
#include <cstdint>
#include "vk_state.h"
namespace Shader {
struct TextureDescriptor {
    uint32_t handle_program = ~0U;
    uint32_t cbuf_index = 2;
    uint32_t cbuf_offset = 0;
    uint32_t size_shift = 2;
    bool has_secondary = false;
    uint32_t secondary_cbuf_index = 2;
    uint32_t secondary_cbuf_offset = 0;
    uint32_t shift_left = 0;
    uint32_t secondary_shift_left = 0;
    bool is_depth = false;
    uint32_t count = 1;
    bool shift_single_word = false;
};
}
namespace mkwvk {
struct Stage { int nvn_stage = 0; };
struct Program { std::vector<Stage> stages; uint64_t key = 0; };
}
"""

VK_TEXTURE_STUB = r"""#pragma once
#include <cstdint>
namespace mkwvk {
struct Texture {
    uint32_t id = 0;
    bool gpu_written = false;
    bool depth = false;
    uint32_t levels = 1;
    uint32_t touched_epoch = 0;
};
}
"""

FIXTURE = r"""
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <map>
#include <memory>
#include <mutex>
#include <unordered_map>
#include <utility>
#include <vector>

#include "vk_state.h"
#include "vk_internal.h"
#include "vk_shader.h"
#include "vk_texture.h"
#include "tex_desc_memo.h"
#include "page_marks.h"
#include "sparse_mirror.h"

namespace mkwvk {

static int g_fail = 0;
#define CHECK(cond) do { if (!(cond)) { std::printf("FAIL(%d): %s\n", __LINE__, #cond); g_fail++; } } while (0)

static bool g_desc_span_fast = true;
bool desc_span_fast_on() { return g_desc_span_fast; }

// =========================================================================
// Part A: 8-entry MRU TLS Pool-Span Cache in gpu_buffer_bind
// =========================================================================
namespace mem_test {
@MEM_CONSTS@
using mkwvk::PageMarks;
@MEM_TYPES@
static std::atomic<uint64_t> pools_gen{1};
static uint64_t mirror_epoch = 1, mem_rec_value = 10;
static bool g_mirrors = true, mirror_upload = true;
static thread_local TlPool tl_pools[1024];
static Pool* last_pool = nullptr;
static std::mutex pools_mu;
static std::vector<Pool*> g_pools;
static std::vector<Pool*> mirror_wanted;
static std::vector<WriteBack> writebacks;
static std::unordered_map<uint64_t, std::pair<int64_t, int>> direct_by_pool;
static std::unordered_map<uint64_t, uint64_t> direct_bytes_by_pool;
[[maybe_unused]] static int64_t st_async_copies = 0;
static uint64_t g_pool_of_calls = 0;
static uint64_t g_note_in_place = 0;

static void texture_gpu_wrote(uint64_t, uint64_t) {}
static bool wb_leave_out(uint64_t, uint64_t, std::vector<std::pair<uint64_t, uint64_t>>&) { return false; }
static bool wb_skips_log() { return false; }
static void wb_skip_note(uint64_t, uint64_t) {}
static bool mirror_on() { return g_mirrors; }
static thread_local void* tl_span_out = nullptr;
static void maybe_populate_read_span(Pool&, uint64_t, uint64_t, uint64_t, VkBuffer, bool = false) {}
static void note_in_place_read(bool = false) { g_note_in_place++; }
static void early_in_place_write(uint64_t, uint64_t, uint64_t) {}
static Pool* pool_of(uint64_t guest, uint64_t size) {
    g_pool_of_calls++;
    if (!size || size > UINT64_MAX - guest) return nullptr;
    for (Pool* p : g_pools) {
        if (p && guest >= p->lo && guest + size <= p->hi) return p;
    }
    return nullptr;
}
static Pool* span_memo_live_pool(uint64_t lo, const Pool* p) {
    for (Pool* q : g_pools) {
        if (q && q == p && q->lo == lo) return q;
    }
    return nullptr;
}
static bool mirror_make(Pool&) { return false; }
static void mirror_sync(Pool& p) { p.synced_epoch = mirror_epoch; }
static void publish_cap_ranges() {}
static void logf(const char*, ...) {}
static bool import_in_background(uint64_t, uint64_t) { return false; }
static BufferRef stream_copy(const uint8_t*, uint64_t) { return {}; }
static bool g_vmap_ok = true;
static uint64_t g_vmap_guest = 0;
static const uint8_t* fake_gpu_ptr(uint64_t, uint64_t* avail) {
    *avail = g_vmap_ok ? 0x10000ull : 0;
    return g_vmap_ok ? reinterpret_cast<const uint8_t*>(&g_vmap_ok) : nullptr;
}
static uint64_t fake_gpu_guest(uint64_t gpu) {
    return g_vmap_guest ? g_vmap_guest : gpu;
}
struct Host {
    const uint8_t* (*gpu_ptr)(uint64_t, uint64_t*) = fake_gpu_ptr;
    uint64_t (*gpu_guest)(uint64_t) = fake_gpu_guest;
} g_host_inst;
static Host* host = &g_host_inst;

@MEM_ACTUAL@

static void reset_tls_caches() {
    for (auto& m : bind_memo) m = BindMemo{};
    span_memo_tbl = SpanMemoTable{};
    for (auto& t : tl_pools) t = TlPool{};
}

static void run_tests() {
    g_desc_span_fast = true;
    g_mirrors = true;
    mirror_upload = true;
    pools_gen.store(1);
    mirror_epoch = 5;
    mem_rec_value = 42;
    reset_tls_caches();

    // 1. Parity, boundaries, u64 wrap, size==0, sparse, write, non-MIRROR_ON
    std::vector<Pool> backing(12);
    g_pools.clear();
    for (size_t i = 0; i < 12; i++) {
        Pool& p = backing[i];
        p.lo = 0x10000000ull + i * 0x100000ull;
        p.hi = p.lo + 0x10000ull;
        p.buffer = 1000 + i;
        p.mirror = 2000 + i;
        p.mstate = Pool::MIRROR_ON;
        p.synced_epoch = mirror_epoch;
        p.sparse = false;
        g_pools.push_back(&p);
    }

    // Bind P0 first time -> populates span_memo; second time at different offset/size -> hits span_memo (no pool_of)
    const uint64_t c0 = g_pool_of_calls;
    BufferRef r0 = gpu_buffer_bind(backing[0].lo + 0x100, 0x200, false);
    CHECK(r0.buffer == backing[0].mirror && r0.offset == 0x100 && r0.size == 0x200);
    CHECK(g_pool_of_calls == c0 + 1);
    const uint64_t heat_after_first = backing[0].heat;
    CHECK(heat_after_first == Pool::heat_of(0x200));

    // Hit at boundaries: start, end, full span
    BufferRef r_start = gpu_buffer_bind(backing[0].lo, 64, false);
    CHECK(r_start.buffer == backing[0].mirror && r_start.offset == 0 && r_start.size == 64);
    BufferRef r_end = gpu_buffer_bind(backing[0].hi - 64, 64, false);
    CHECK(r_end.buffer == backing[0].mirror && r_end.offset == 0x10000ull - 64 && r_end.size == 64);
    BufferRef r_full = gpu_buffer_bind(backing[0].lo, 0x10000ull, false);
    CHECK(r_full.buffer == backing[0].mirror && r_full.offset == 0 && r_full.size == 0x10000ull);
    CHECK(g_pool_of_calls == c0 + 1);

    // Out-of-bounds & edge misses: lo-1, hi+1, size==0, u64 wrap (including via virtual address)
    CHECK(!gpu_buffer_bind(backing[0].lo - 1, 64, false));
    CHECK(!gpu_buffer_bind(backing[0].hi - 32, 64, false));
    BufferRef zero_out{};
    CHECK(!span_memo_hit(backing[0].lo + 16, 0, gpu_bind_stamp(), zero_out));
    for (auto& t : tl_pools) t = {};
    CHECK(!gpu_buffer_bind(backing[0].lo + 16, 0, false));
    g_vmap_ok = true;
    g_vmap_guest = UINT64_MAX - 8;
    CHECK(!gpu_buffer_bind((1ull << 40) + 0x100, 16, false));
    // Virtual address mapping into backing[0] MUST hit span_memo cleanly too
    g_vmap_guest = backing[0].lo + 0x400;
    CHECK(gpu_buffer_bind((1ull << 40) + 0x100, 64, false).offset == 0x400);
    g_vmap_guest = 0;

    // Written binding must NOT hit span_memo (must take writeback path!)
    const size_t wb_before = writebacks.size();
    BufferRef r_wr = gpu_buffer_bind(backing[0].lo + 0x200, 128, true);
    CHECK(r_wr.buffer == backing[0].mirror && r_wr.offset == 0x200 && r_wr.size == 128);
    CHECK(writebacks.size() == wb_before + 1);

    // Sparse pool must NOT be cached in span_memo
    backing[10].sparse = true;
    backing[10].has.assign(1, 1);
    backing[10].last_bound.assign(1, 0);
    backing[10].sparse_block_bytes = 0x10000ull;
    BufferRef r_sp = gpu_buffer_bind(backing[10].lo + 64, 64, false);
    CHECK(r_sp.buffer == backing[10].mirror);
    for (uint32_t i = 0; i < span_memo_tbl.count; i++) CHECK(span_memo_tbl.entries[i].p != &backing[10]);

    // Unsynced / MIRROR_WANTED pool must NOT be cached in span_memo
    backing[11].mstate = Pool::MIRROR_WANTED;
    const uint64_t ip_before = g_note_in_place;
    BufferRef r_mw = gpu_buffer_bind(backing[11].lo + 64, 64, false);
    CHECK(r_mw.buffer == backing[11].buffer);
    CHECK(g_note_in_place == ip_before + 1);
    for (uint32_t i = 0; i < span_memo_tbl.count; i++) CHECK(span_memo_tbl.entries[i].p != &backing[11]);

    // 2. Heat batching: 63 span_memo hits (distinct offsets/sizes so bind_memo misses) accumulate in pending_heat,
    // 64th hit flushes to p->heat
    reset_tls_caches();
    backing[0].heat = 0;
    CHECK(gpu_buffer_bind(backing[0].lo, 1024, false).buffer == backing[0].mirror); // miss + store (heat = 1024)
    CHECK(backing[0].heat == 1024);
    for (int i = 0; i < 63; i++) {
        CHECK(gpu_buffer_bind(backing[0].lo + (uint64_t)(i + 1) * 16, 1024, false).buffer == backing[0].mirror);
    }
    CHECK(backing[0].heat == 1024); // still batched!
    CHECK(span_memo_tbl.entries[0].pending_heat == 63u * 1024u);
    CHECK(gpu_buffer_bind(backing[0].lo + 0x800, 1024, false).buffer == backing[0].mirror); // 64th hit!
    CHECK(backing[0].heat == 65ull * 1024ull);
    CHECK(span_memo_tbl.entries[0].pending_heat == 0);
    // Exact repeat hits bind_memo in O(1) without adding extra span_memo heat or misses
    const uint64_t calls_before_exact = g_pool_of_calls;
    CHECK(gpu_buffer_bind(backing[0].lo + 0x800, 1024, false).buffer == backing[0].mirror);
    CHECK(g_pool_of_calls == calls_before_exact);
    CHECK(backing[0].heat == 65ull * 1024ull);

    // 3. 8-entry O(1) swap span cache eviction & pending_heat flush on same-stamp eviction
    reset_tls_caches();
    for (int i = 0; i < 8; i++) backing[i].heat = 0;
    for (int i = 0; i < 8; i++) {
        CHECK(gpu_buffer_bind(backing[i].lo, 512, false).buffer == backing[i].mirror);
    }
    // Accumulate pending_heat on slot 7 victim and ensure P0 stays at slot 0 (MRU) across eviction of slot 7.
    CHECK(gpu_buffer_bind(backing[0].lo + 16, 256, false).buffer == backing[0].mirror);
    const Pool* victim_p = span_memo_tbl.entries[7].p;
    const uint64_t victim_heat_before = victim_p->heat;
    CHECK(gpu_buffer_bind(victim_p->lo + 16, 768, false).buffer == victim_p->mirror);
    // Touch P0 at a new offset so P0 is guaranteed back in slot 0 and swap victim back to non-zero slot.
    CHECK(gpu_buffer_bind(backing[0].lo + 64, 128, false).buffer == backing[0].mirror);
    CHECK(span_memo_tbl.entries[0].p == &backing[0]);
    CHECK(gpu_buffer_bind(backing[8].lo, 512, false).buffer == backing[8].mirror);
    // Evicted pool's pending_heat must have been flushed cleanly to p->heat.
    for (int i = 0; i < 8; i++) {
        bool in_tbl = false;
        for (uint32_t s = 0; s < span_memo_tbl.count; s++) in_tbl |= (span_memo_tbl.entries[s].p == &backing[i]);
        if (!in_tbl && &backing[i] == victim_p) CHECK(victim_p->heat == victim_heat_before + 768);
    }
    (void)victim_heat_before;
    // P0 (if still in table) or newly swapped entries work with 0 pool_of when clearing bind_memo/tl_pools for backing[8]
    for (auto& m : bind_memo) m = {};
    for (auto& t : tl_pools) t = {};
    const uint64_t calls_before_p8 = g_pool_of_calls;
    CHECK(gpu_buffer_bind(backing[8].lo + 128, 128, false).buffer == backing[8].mirror);
    CHECK(g_pool_of_calls == calls_before_p8);

    // 4. Pool lifetime safety across stamp change: deleted Pool* with old stamp is never dereferenced,
    // while live pools in the same SpanMemoTable still have their pending_heat flushed!
    reset_tls_caches();
    backing[0].heat = 0;
    CHECK(gpu_buffer_bind(backing[0].lo, 256, false).buffer == backing[0].mirror);
    CHECK(gpu_buffer_bind(backing[0].lo + 64, 256, false).buffer == backing[0].mirror);
    CHECK(backing[0].heat == 256); // 2nd hit is still in pending_heat
    Pool* heap_pool = new Pool{};
    heap_pool->lo = 0x50000000ull;
    heap_pool->hi = 0x50010000ull;
    heap_pool->buffer = 9001;
    heap_pool->mirror = 9002;
    heap_pool->mstate = Pool::MIRROR_ON;
    heap_pool->synced_epoch = mirror_epoch;
    g_pools.push_back(heap_pool);
    CHECK(gpu_buffer_bind(heap_pool->lo, 256, false).buffer == 9002);
    // Accumulate pending_heat on heap_pool
    CHECK(gpu_buffer_bind(heap_pool->lo + 64, 256, false).buffer == 9002);
    // Simulate eviction + free across stamp bump (remove from g_pools, bump pools_gen & mirror_epoch, delete)
    g_pools.pop_back();
    pools_gen.fetch_add(1);
    mirror_epoch++;
    for (size_t i = 0; i < 10; i++) backing[i].synced_epoch = mirror_epoch;
    delete heap_pool;
    // Accessing old address must miss; inserting new pools overwrites stale slot without touching deleted Pool*,
    // and live backing[0] pending_heat must have been flushed cleanly on the stamp change.
    CHECK(!gpu_buffer_bind(0x50000000ull, 256, false));
    CHECK(backing[0].heat == 512);
    for (int i = 0; i < 8; i++) {
        CHECK(gpu_buffer_bind(backing[i].lo, 64, false).buffer == backing[i].mirror);
    }

    // 5. Parity toggle: fast on vs fast off returns identical BufferRefs across mixed ops
    for (int mode = 0; mode < 2; mode++) {
        reset_tls_caches();
        g_desc_span_fast = (mode == 1);
        mirror_epoch = 20;
        for (size_t i = 0; i < 10; i++) backing[i].synced_epoch = mirror_epoch;
        uint32_t rng = 0x12345678u;
        static std::vector<BufferRef> results[2];
        results[mode].clear();
        for (int step = 0; step < 200; step++) {
            rng ^= rng << 13; rng ^= rng >> 17; rng ^= rng << 5;
            if (step % 40 == 0) {
                mirror_epoch++;
                for (size_t i = 0; i < 10; i++) backing[i].synced_epoch = mirror_epoch;
            }
            const size_t pi = rng % 10;
            const uint64_t off = (rng >> 8) & 0xFF00u;
            const uint64_t sz = 16 + ((rng >> 16) & 0x3F0u);
            const bool wr = (rng % 7 == 0);
            results[mode].push_back(gpu_buffer_bind(backing[pi].lo + off, sz, wr));
        }
        if (mode == 1) {
            for (size_t i = 0; i < results[0].size(); i++) {
                CHECK(results[0][i].buffer == results[1][i].buffer &&
                      results[0][i].offset == results[1][i].offset &&
                      results[0][i].size == results[1][i].size);
            }
        }
    }

    // 6. Repeated short submissions (< 64 hits each) preserve pending_heat across stamp changes & mirror selection
    // 6a. Stamp mismatch in span_memo_hit across 64 short submissions (10 distinct hits/submission < 64)
    reset_tls_caches();
    g_desc_span_fast = true;
    backing[0].heat = 0;
    mirror_epoch = 100;
    for (int sub = 0; sub < 64; sub++) {
        mirror_epoch++;
        backing[0].synced_epoch = mirror_epoch;
        for (int h = 0; h < 10; h++) {
            CHECK(gpu_buffer_bind(backing[0].lo + (uint64_t)h * 64, 512, false).buffer == backing[0].mirror);
        }
    }
    mirror_epoch++;
    backing[0].synced_epoch = mirror_epoch;
    // Next bind sees stamp mismatch in span_memo_hit and flushes the final submission's pending_heat
    CHECK(gpu_buffer_bind(backing[1].lo, 256, false).buffer == backing[1].mirror);
    CHECK(backing[0].heat == 64ull * 10ull * 512ull);

    // 6b. Stamp mismatch inside span_memo_store (including mu_held == true locked path)
    reset_tls_caches();
    backing[1].heat = 0;
    mirror_epoch = 200;
    backing[1].synced_epoch = mirror_epoch;
    backing[2].synced_epoch = mirror_epoch;
    for (int h = 0; h < 5; h++) {
        CHECK(gpu_buffer_bind(backing[1].lo + (uint64_t)h * 64, 512, false).buffer == backing[1].mirror);
    }
    CHECK(backing[1].heat == 512ull); // 4 hits batched in pending_heat
    mirror_epoch++;
    backing[2].synced_epoch = mirror_epoch;
    {
        std::lock_guard lk(pools_mu);
        span_memo_store(&backing[2], gpu_bind_stamp(), true);
    }
    CHECK(backing[1].heat == 5ull * 512ull);

    // 6c. Mirror freed (pools_gen++ while Pool stays alive) across stamp change preserves pending_heat
    reset_tls_caches();
    backing[3].heat = 0;
    mirror_epoch = 300;
    backing[3].synced_epoch = mirror_epoch;
    for (int h = 0; h < 6; h++) {
        CHECK(gpu_buffer_bind(backing[3].lo + (uint64_t)h * 64, 256, false).buffer == backing[3].mirror);
    }
    CHECK(backing[3].heat == 256ull);
    backing[3].mstate = Pool::MIRROR_NONE;
    pools_gen.fetch_add(1);
    mirror_epoch++;
    backing[4].synced_epoch = mirror_epoch;
    CHECK(gpu_buffer_bind(backing[4].lo, 256, false).buffer == backing[4].mirror);
    CHECK(backing[3].heat == 6ull * 256ull);
    backing[3].mstate = Pool::MIRROR_ON;

    // 6d. Submission-boundary span_memo_flush(true) before heat decay (epoch % 16) and mirrors_by_heat (epoch % 64)
    reset_tls_caches();
    backing[4].heat = 0;
    backing[5].mstate = Pool::MIRROR_WANTED;
    backing[5].heat = 100ull * 1024ull; // wanted pool heat; mirrors_by_heat only evicts if cold_heat < wh / 2 (50 KB)
    mirror_epoch = 0;
    uint64_t expected_decayed_heat = 0;
    for (int sub = 1; sub <= 64; sub++) {
        // Simulate memory_begin_submission(): flush any prior pending heat before mirror_epoch++ / decay / mirrors_by_heat
        {
            std::lock_guard lk(pools_mu);
            span_memo_flush(true);
        }
        mirror_epoch++;
        if (mirror_epoch % 16 == 0) {
            backing[4].heat = backing[4].heat / 4 * 3;
            expected_decayed_heat = expected_decayed_heat / 4 * 3;
        }
        if (mirror_epoch % 64 == 0) {
            // At submission 64's mirrors_by_heat decision, backing[4] has ALL submissions 1..63 accounted for!
            CHECK(backing[4].heat == expected_decayed_heat);
            CHECK(backing[4].heat >= backing[5].heat / 2);
        }
        backing[4].synced_epoch = mirror_epoch;
        for (int h = 0; h < 20; h++) {
            CHECK(gpu_buffer_bind(backing[4].lo + (uint64_t)h * 64, 1024, false).buffer == backing[4].mirror);
        }
        expected_decayed_heat += 20ull * 1024ull;
    }
    {
        std::lock_guard lk(pools_mu);
        span_memo_flush(true);
    }
    CHECK(backing[4].heat == expected_decayed_heat);
}
} // namespace mem_test

// =========================================================================
// Part B: Non-wiping tex_desc_memo across reg_gen++
// =========================================================================
namespace tex_test {
static uint64_t g_reg_gen = 1, g_samp_gen = 1, g_destroy_gen = 1;
static uint32_t g_tex_epoch = 1;
static uint32_t g_slot_vers[64]{};
static uint64_t g_slot_ver_calls[64]{};
static Texture g_textures[64]{};
static int g_slot_tex_idx[64]{};

static uint32_t fake_slot_ver(int slot) {
    if (slot >= 0 && slot < 64) {
        g_slot_ver_calls[slot]++;
        return g_slot_vers[slot];
    }
    return 1;
}
static VkSampler fake_sampler(int id, bool is_depth, bool one_level) {
    return 0xA0000000ull + g_samp_gen * 10000ull + (uint64_t)id * 4ull + (is_depth ? 2ull : 0ull) +
           (one_level ? 1ull : 0ull);
}
static VkSampler zero_sampler_cb(bool is_depth) { return fake_sampler(0, is_depth, false); }
static bool still_resolved_cb(uint32_t, uint64_t, uint64_t) { return true; }
static void touch_cb(tex_desc_memo::State&, tex_desc_memo::Entry& e, uint32_t ep, bool) {
    e.tex->touched_epoch = ep;
    e.tex_epoch = ep;
}

static void run_tests() {
    auto memo = std::make_unique<tex_desc_memo::State>();
    for (int i = 0; i < 64; i++) {
        g_slot_vers[i] = 1;
        g_slot_ver_calls[i] = 0;
        g_textures[i].id = (uint32_t)i;
        g_textures[i].levels = 4;
        g_slot_tex_idx[i] = (i == 12) ? 0 : i; // slot 12 starts unregistered (dummy)
    }
    const VkImageView kDummy2D = 0xDEAD0001ull;
    auto make_view = [](int tex_idx, VkImageViewType vt) -> VkImageView {
        return tex_idx ? (0xB0000000ull + (uint64_t)tex_idx * 100ull + (uint64_t)vt) : VK_NULL_HANDLE;
    };

    tex_desc_memo::sync_generations(*memo, g_reg_gen, g_samp_gen, fake_slot_ver, true);
    const uint32_t tag0 = memo->gen_tag;
    CHECK(tag0 == 1);

    const uint32_t h10 = (1u << 20) | 10u;
    const uint32_t h11 = (1u << 20) | 11u;
    const uint32_t h12 = (2u << 20) | 12u; // non-zero dummy
    tex_desc_memo::store(*memo, h10, VK_IMAGE_VIEW_TYPE_2D, false, true, fake_sampler(1, false, false),
                         make_view(10, VK_IMAGE_VIEW_TYPE_2D), &g_textures[10], false, g_destroy_gen, g_slot_vers[10],
                         g_tex_epoch);
    tex_desc_memo::store(*memo, h11, VK_IMAGE_VIEW_TYPE_2D, false, true, fake_sampler(1, false, false),
                         make_view(11, VK_IMAGE_VIEW_TYPE_2D), &g_textures[11], false, g_destroy_gen, g_slot_vers[11],
                         g_tex_epoch);
    tex_desc_memo::store(*memo, h12, VK_IMAGE_VIEW_TYPE_2D, false, true, fake_sampler(2, false, false),
                         VK_NULL_HANDLE, nullptr, false, g_destroy_gen, g_slot_vers[12], g_tex_epoch);

    // Multi-slot texture array entries (slots 20..23)
    for (uint32_t k = 0; k < 4; k++) {
        const uint32_t hk = (1u << 20) | (20u + k);
        tex_desc_memo::store(*memo, hk, VK_IMAGE_VIEW_TYPE_2D, false, true, fake_sampler(1, false, false),
                             make_view(20 + (int)k, VK_IMAGE_VIEW_TYPE_2D), &g_textures[20 + k], false, g_destroy_gen,
                             g_slot_vers[20 + k], g_tex_epoch);
    }

    // Mutate slot 11 and slot 22, register slot 12 (dummy -> real), bump reg_gen++, leave slots 10, 20, 21, 23 unchanged!
    g_slot_vers[11]++;
    g_slot_tex_idx[11] = 30;
    g_slot_vers[12]++;
    g_slot_tex_idx[12] = 31;
    g_slot_vers[22]++;
    g_slot_tex_idx[22] = 32;
    g_slot_vers[0]++;
    g_reg_gen++;

    tex_desc_memo::sync_generations(*memo, g_reg_gen, g_samp_gen, fake_slot_ver, true);
    CHECK(memo->gen_tag == tag0); // MUST NOT wipe gen_tag!

    const uint64_t ver_calls_10 = g_slot_ver_calls[10];
    tex_desc_memo::HitResult hr{};
    // Unchanged slot 10 hits & checks slot_ver once to refresh reg_checked
    CHECK(tex_desc_memo::lookup(*memo, h10, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen, true,
                                kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb, fake_slot_ver));
    CHECK(hr.img.imageView == make_view(10, VK_IMAGE_VIEW_TYPE_2D));
    CHECK(g_slot_ver_calls[10] == ver_calls_10 + 1);
    // Second lookup in same reg_gen does NOT even re-call slot_ver_fn!
    CHECK(tex_desc_memo::lookup(*memo, h10, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen, true,
                                kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb, fake_slot_ver));
    CHECK(g_slot_ver_calls[10] == ver_calls_10 + 1);

    // Handle 0 sees updated slot0_ver
    CHECK(tex_desc_memo::lookup(*memo, 0, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen, true,
                                kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb, fake_slot_ver));
    CHECK(hr.fp_word == ((uint64_t)g_slot_vers[0] << 20));

    // Mutated slot 11 and newly-registered slot 12 MUST miss on both peek and lookup!
    CHECK(!tex_desc_memo::peek(*memo, h11, VK_IMAGE_VIEW_TYPE_2D, false, true, g_destroy_gen, true, kDummy2D,
                              still_resolved_cb, fake_slot_ver).hit);
    CHECK(!tex_desc_memo::lookup(*memo, h11, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen, true,
                                 kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb, fake_slot_ver));
    CHECK(!tex_desc_memo::lookup(*memo, h12, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen, true,
                                 kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb, fake_slot_ver));

    // Re-store mutated slot 11 & 12 and confirm new view hits
    tex_desc_memo::store(*memo, h11, VK_IMAGE_VIEW_TYPE_2D, false, true, fake_sampler(1, false, false),
                         make_view(30, VK_IMAGE_VIEW_TYPE_2D), &g_textures[30], false, g_destroy_gen, g_slot_vers[11],
                         g_tex_epoch);
    CHECK(tex_desc_memo::lookup(*memo, h11, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen, true,
                                kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb, fake_slot_ver));
    CHECK(hr.img.imageView == make_view(30, VK_IMAGE_VIEW_TYPE_2D));

    // Multi-slot array: k=0,1,3 stay cached, k=2 misses
    for (uint32_t k = 0; k < 4; k++) {
        const uint32_t hk = (1u << 20) | (20u + k);
        const bool ok = tex_desc_memo::lookup(*memo, hk, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen,
                                              true, kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb,
                                              fake_slot_ver);
        CHECK(ok == (k != 2));
    }

    // samp_gen++ MUST wipe gen_tag even with non_wiping == true
    g_samp_gen++;
    tex_desc_memo::sync_generations(*memo, g_reg_gen, g_samp_gen, fake_slot_ver, true);
    CHECK(memo->gen_tag == tag0 + 1);
    CHECK(!tex_desc_memo::lookup(*memo, h10, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen, true,
                                 kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb, fake_slot_ver));

    // non_wiping == false MUST wipe gen_tag on reg_gen++
    tex_desc_memo::store(*memo, h10, VK_IMAGE_VIEW_TYPE_2D, false, true, fake_sampler(1, false, false),
                         make_view(10, VK_IMAGE_VIEW_TYPE_2D), &g_textures[10], false, g_destroy_gen, g_slot_vers[10],
                         g_tex_epoch);
    const uint32_t tag_before_wipe = memo->gen_tag;
    g_reg_gen++;
    tex_desc_memo::sync_generations(*memo, g_reg_gen, g_samp_gen, fake_slot_ver, false);
    CHECK(memo->gen_tag == tag_before_wipe + 1);
    CHECK(!tex_desc_memo::lookup(*memo, h10, VK_IMAGE_VIEW_TYPE_2D, false, true, g_tex_epoch, g_destroy_gen, true,
                                 kDummy2D, hr, still_resolved_cb, zero_sampler_cb, touch_cb, fake_slot_ver));
}
} // namespace tex_test

// =========================================================================
// Part C: Empty ub_overlay() early exit
// =========================================================================
namespace ub_test {
static uint64_t g_cap_view_reads = 0;
static uint64_t g_epoch_reads = 0;
static uint64_t g_alloc_calls = 0;
static uint64_t g_cap_view = 1;
[[maybe_unused]] static int64_t st_ub_overlays = 0;

struct EpochCounter {
    std::atomic<uint64_t> v{1};
    uint64_t load(std::memory_order m) {
        g_epoch_reads++;
        return v.load(m);
    }
    uint64_t fetch_add(uint64_t x, std::memory_order m) { return v.fetch_add(x, m); }
};

@UB_UPDATE_STRUCT@
static std::deque<UbUpdate> ub_updates;
static EpochCounter ub_list_epoch;
static thread_local size_t ub_limit = SIZE_MAX;
static size_t ub_first_of_recording = 0;
static uint64_t rec_value_now = 1;
static uint64_t memory_capture_view() {
    g_cap_view_reads++;
    return g_cap_view;
}
static bool memory_read_as_submitted(uint64_t, void* dst, uint64_t n) {
    std::memset(dst, 0xAA, n);
    return true;
}
static uint64_t memory_page_stamp(uint64_t) { return 1; }
static bool stream_holds(const uint8_t*, uint64_t, uint64_t) { return true; }
static uint64_t test_alloc(uint64_t, uint64_t) {
    g_alloc_calls++;
    return 0;
}

@UB_GAP_FN@
@UB_CACHE_AND_OVERLAY@

static void run_tests() {
    uint8_t buf[256]{};
    // Case 1: empty ub_updates -> first == lim == 0 -> immediate UINT64_MAX without touching ub_list_epoch or cap_view
    ub_updates.clear();
    ub_first_of_recording = 0;
    g_epoch_reads = 0;
    g_cap_view_reads = 0;
    g_alloc_calls = 0;
    CHECK(ub_overlay(0x1000, 64, buf, test_alloc, 16) == UINT64_MAX);
    CHECK(g_epoch_reads == 0 && g_cap_view_reads == 0 && g_alloc_calls == 0);

    // Case 2: ub_limit == 0 (background thread) with non-empty ub_updates -> first == lim == 0 -> zero reads
    ub_updates.push_back({1, 0x2000, {1, 2, 3, 4}});
    ub_limit = 0;
    CHECK(ub_overlay(0x2000, 16, buf, test_alloc, 16) == UINT64_MAX);
    CHECK(g_epoch_reads == 0 && g_cap_view_reads == 0 && g_alloc_calls == 0);
    ub_limit = SIZE_MAX;

    // Case 3: non-empty [first, lim) matching update -> overlays bytes!
    CHECK(ub_overlay(0x2000, 16, buf, test_alloc, 16) == 0);
    CHECK(g_alloc_calls == 1);
    CHECK(buf[0] == 1 && buf[1] == 2 && buf[2] == 3 && buf[3] == 4 && buf[4] == 0xAA);
}
} // namespace ub_test

// =========================================================================
// Part D: DescWriter UBO skip parity in update_ubo_descriptors
// =========================================================================
namespace ubo_test {
static uint64_t g_ub_gen = 1;
static uint64_t g_bind_stamp = 1;
static uint64_t g_cap_view = 1;
static uint64_t g_uniform_range_calls = 0;
static bool slow_desc_timing() { return false; }
static void slow_descriptor(std::chrono::steady_clock::time_point, const char*, uint64_t, uint64_t) {}
static uint64_t ub_generation() { return g_ub_gen; }
static uint64_t gpu_bind_stamp() { return g_bind_stamp; }
static uint64_t memory_capture_view() { return g_cap_view; }
static bool ub_snapshot_wanted() { return false; }
static int ub_snap_dedup_mode() { return 1; }
static int ubo_ssbo_fast_mode = 1;

@DESC_WRITER_STRUCT@
static DescWriter g_dw;
static DescWriter& dw() { return g_dw; }

static VkDescriptorBufferInfo uniform_range(const NvnState& s, const Stage& st, uint32_t index) {
    g_uniform_range_calls++;
    const nvn_p_bind_buf& u = s.ubo[st.nvn_stage][index - 3];
    if (!u.addr) return {VK_NULL_HANDLE, 0, VK_WHOLE_SIZE};
    const uint64_t off = (u.addr & 0xFFFu) + (g_ub_gen & 7u) * 16ull;
    const VkBuffer buf = 0x70000000ull + (g_bind_stamp & 0xFFu) + ((g_cap_view & 0xFu) << 16) + (u.addr >> 20);
    return {buf, off, std::max<uint64_t>(u.size, 16)};
}

@UPDATE_UBO_DESCRIPTORS@

static void init_writer(DescWriter& w, const NvnState& s, const Program& p) {
    w.reset();
    w.prog = &p;
    w.build_id = 1;
    w.ubo_delta_safe = true;
    for (uint32_t k = 0; k < 4; k++) {
        const uint32_t slot = 3 + k;
        const VkDescriptorBufferInfo bi = uniform_range(s, p.stages[0], slot);
        w.bufs.push_back(bi);
        const nvn_p_bind_buf& u = s.ubo[0][k];
        w.ubo_entries.push_back({k, k, 0, (uint8_t)slot, 0, u.addr, u.size, g_ub_gen, g_bind_stamp, g_cap_view, bi});
    }
}

static void run_tests() {
    Program p;
    p.stages.push_back(Stage{0});
    NvnState s{};
    for (int k = 0; k < 4; k++) {
        s.ubo[0][k] = {0x10000000ull + (uint64_t)k * 0x100000ull + 0x40u, 256};
    }

    // 1. Targeted skip tests
    g_desc_span_fast = true;
    init_writer(g_dw, s, p);
    std::vector<uint32_t> dirty;
    g_uniform_range_calls = 0;
    update_ubo_descriptors(s, p, dirty);
    CHECK(g_uniform_range_calls == 0 && dirty.empty());

    // With live Grass distance, slot 3 must be resolved even when its binding is unchanged.
    ubo_ssbo_fast_mode = 0;
    update_ubo_descriptors(s, p, dirty);
    CHECK(g_uniform_range_calls == 1 && dirty.empty());
    ubo_ssbo_fast_mode = 1;
    g_uniform_range_calls = 0;

    // Change only slot 4 -> exactly 1 uniform_range call
    s.ubo[0][1].addr += 0x100;
    update_ubo_descriptors(s, p, dirty);
    CHECK(g_uniform_range_calls == 1 && dirty.size() == 1 && dirty[0] == 1);

    // Bump ub_gen -> all 4 recomputed
    dirty.clear();
    g_ub_gen++;
    update_ubo_descriptors(s, p, dirty);
    CHECK(g_uniform_range_calls == 5 && dirty.size() == 4);

    // Bump gpu_bind_stamp -> all 4 recomputed
    dirty.clear();
    g_bind_stamp++;
    update_ubo_descriptors(s, p, dirty);
    CHECK(g_uniform_range_calls == 9 && dirty.size() == 4);

    // Bump cap_view -> all 4 recomputed
    dirty.clear();
    g_cap_view++;
    update_ubo_descriptors(s, p, dirty);
    CHECK(g_uniform_range_calls == 13 && dirty.size() == 4);

    // DescWriter::reset clears ubo_entries cleanly
    g_dw.reset();
    CHECK(g_dw.ubo_entries.empty() && g_dw.prog == nullptr && g_dw.build_id == 0 && !g_dw.ubo_delta_safe);

    // 2. 500-step randomized parity trace: fast=true vs fast=false
    std::vector<std::vector<VkDescriptorBufferInfo>> ref_bufs(500);
    std::vector<std::vector<uint32_t>> ref_dirties(500);
    uint32_t rng = 0xCAFEBABEu;
    for (int mode = 0; mode < 2; mode++) {
        rng = 0xCAFEBABEu;
        g_ub_gen = 1;
        g_bind_stamp = 1;
        g_cap_view = 1;
        for (int k = 0; k < 4; k++) s.ubo[0][k] = {0x20000000ull + (uint64_t)k * 0x100000ull, 128};
        g_desc_span_fast = (mode == 1);
        init_writer(g_dw, s, p);
        for (int step = 0; step < 500; step++) {
            rng ^= rng << 13; rng ^= rng >> 17; rng ^= rng << 5;
            if (step % 13 == 0) s.ubo[0][rng & 3u].addr += 0x40;
            if (step % 17 == 0) s.ubo[0][(rng >> 2) & 3u].size = 64 + ((rng >> 4) & 0xFCu);
            if (step % 29 == 0) g_ub_gen++;
            if (step % 43 == 0) g_bind_stamp++;
            if (step % 61 == 0) g_cap_view++;
            std::vector<uint32_t> dirty_step;
            update_ubo_descriptors(s, p, dirty_step);
            if (mode == 1) {
                CHECK(ref_dirties[step] == dirty_step);
                CHECK(g_dw.bufs.size() == ref_bufs[step].size());
                for (size_t i = 0; i < g_dw.bufs.size(); i++) {
                    CHECK(g_dw.bufs[i].buffer == ref_bufs[step][i].buffer &&
                          g_dw.bufs[i].offset == ref_bufs[step][i].offset &&
                          g_dw.bufs[i].range == ref_bufs[step][i].range);
                }
            } else {
                ref_dirties[step] = dirty_step;
                ref_bufs[step] = g_dw.bufs;
            }
        }
    }
}
} // namespace ubo_test

} // namespace mkwvk

int main() {
    mkwvk::mem_test::run_tests();
    mkwvk::tex_test::run_tests();
    mkwvk::ub_test::run_tests();
    mkwvk::ubo_test::run_tests();
    if (mkwvk::g_fail) {
        std::printf("FAILED: %d checks\n", mkwvk::g_fail);
        return 1;
    }
    std::printf("PASS: span cache, non-wiping tex_desc_memo, empty ub_overlay, and UBO skip parity verified\n");
    return 0;
}
"""


def build_and_run(cxx, tmp):
    mem_src = (ROOT / "gpu/vk/vk_memory.cpp").read_text(encoding="utf-8")
    replay_src = (ROOT / "gpu/vk/vk_replay.cpp").read_text(encoding="utf-8")
    draw_src = (ROOT / "gpu/vk/vk_draw.cpp").read_text(encoding="utf-8")
    fast_src = (ROOT / "gpu/vk/ubo_ssbo_fast.h").read_text(encoding="utf-8")

    # Part A extractions
    import re
    decls = "\n".join(re.findall(r"^constexpr uint64_t [^;\n]+;", mem_src, re.M))
    dims = []
    for name in ("kPageShift", "kChunkPages", "kPages"):
        m = re.search(r"\b" + name + r"\s*=\s*([^,;]+)[,;]", decls)
        assert m, "Missing dimension: " + name
        dims.append(f"constexpr uint64_t {name} = {m[1]};")
    mem_consts = "\n".join(dims)
    mem_types = "\n".join([
        block(fast_src, "inline uint64_t read_span_heat_cap("),
        block(fast_src, "inline uint64_t read_span_heat_of("),
        block(mem_src, "struct Pool {") + ";",
        block(mem_src, "struct TlPool {") + ";",
        block(mem_src, "struct WriteBack {") + ";",
    ])
    pages = mem_src[mem_src.index("std::mutex wb_pages_mu;"):mem_src.index("void wb_pages_note(")]
    mem_actual = "\n\n".join([
        pages,
        block(mem_src, "void wb_pages_note("),
        block(mem_src, "inline uint64_t calc_bind_stamp("),
        block(mem_src, "uint64_t gpu_bind_stamp("),
        block(mem_src, "uint32_t bind_slot("),
        block(mem_src, "bool bind_memo_hit("),
        block(mem_src, "struct BindMemo {") + ";",
        "thread_local BindMemo bind_memo[256];",
        block(mem_src, "struct SpanMemo {") + ";",
        block(mem_src, "struct SpanMemoTable {") + ";",
        "thread_local SpanMemoTable span_memo_tbl;",
        block(mem_src, "void span_memo_flush("),
        block(mem_src, "bool span_memo_hit("),
        block(mem_src, "void span_memo_store("),
        block(mem_src, "void note_direct_write("),
        block(mem_src, "void shadow_forget(Pool& p, uint64_t at, uint64_t len) {"),
        block(mem_src, "uint64_t sparse_block("),
        block(mem_src, "bool block_has("),
        block(mem_src, "bool sparse_has("),
        "std::vector<Pool*> sparse_wanted;\nint64_t st_sparse_in_place = 0, st_sparse_mixed = 0, st_sparse_past = 0;",
        block(mem_src, "struct GuestPool {") + ";",
        "std::vector<GuestPool> guest_pools;",
        block(mem_src, "bool sparse_none("),
        block(mem_src, "bool sparse_gaps_outside_pools("),
        block(mem_src, "void sparse_touch("),
        block(mem_src, "void sparse_want("),
        block(mem_src, "BufferRef gpu_buffer_bind("),
    ])

    # Part C extractions (ub_overlay)
    ub_struct = block(replay_src, "struct UbUpdate {") + ";"
    ub_gap_fn = block(replay_src, "bool ub_gap(")
    ub_cache_start = replay_src.index("struct UbGapCache {")
    ub_cache_end = replay_src.index("bool ub_read(", ub_cache_start)
    ub_cache_and_overlay = replay_src[ub_cache_start:ub_cache_end]

    # Part D extractions (DescWriter + update_ubo_descriptors)
    desc_writer = block(draw_src, "struct DescWriter {") + ";"
    update_ubo = block(draw_src, "void update_ubo_descriptors(")

    (tmp / "vk_state.h").write_text(VK_STATE_STUB, encoding="utf-8")
    (tmp / "vk_internal.h").write_text(VK_INTERNAL_STUB, encoding="utf-8")
    (tmp / "vk_shader.h").write_text(VK_SHADER_STUB, encoding="utf-8")
    (tmp / "vk_texture.h").write_text(VK_TEXTURE_STUB, encoding="utf-8")
    shutil.copyfile(ROOT / "gpu/vk/tex_desc_memo.h", tmp / "tex_desc_memo.h")

    src = (
        FIXTURE
        .replace("@MEM_CONSTS@", mem_consts)
        .replace("@MEM_TYPES@", mem_types)
        .replace("@MEM_ACTUAL@", mem_actual)
        .replace("@UB_UPDATE_STRUCT@", ub_struct)
        .replace("@UB_GAP_FN@", ub_gap_fn)
        .replace("@UB_CACHE_AND_OVERLAY@", ub_cache_and_overlay)
        .replace("@DESC_WRITER_STRUCT@", desc_writer)
        .replace("@UPDATE_UBO_DESCRIPTORS@", update_ubo)
    )
    cpp = tmp / "test_desc_span_fast.cpp"
    exe = tmp / ("test_desc_span_fast.exe" if os.name == "nt" else "test_desc_span_fast")
    cpp.write_text(SETTINGS_CXX + src, encoding="utf-8")   # (settings_start(): the mirror heat cap's setting)
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    cmd = [
        cxx, "-std=c++20", "-include", ENV_ON_H, "-O2", "-Wall", "-Wextra", "-Werror",
        "-Wno-missing-field-initializers", "-Wno-unused-function",
        "-I" + str(tmp), "-I" + str((ROOT / "gpu/vk").as_posix()),
        str(cpp), "-o", str(exe),
    ]
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=180, creationflags=flags)
    if r.returncode:
        print(r.stdout + r.stderr)
        fail("compile failed")
    r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60, creationflags=flags)
    print((r.stdout + r.stderr).strip())
    if r.returncode:
        fail(f"test execution failed (rc={r.returncode})")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default=os.environ.get("CXX", "clang++"))
    args = p.parse_args()
    cxx = shutil.which(args.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + args.cxx)
    source_checks()
    with tempfile.TemporaryDirectory(prefix="desc-span-fast-") as folder:
        build_and_run(cxx, Path(folder))


if __name__ == "__main__":
    main()
