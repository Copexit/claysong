"""RX_VK_UBO_SSBO_FAST (gpu/vk/ubo_ssbo_fast.h): inline active-UB envelope and O(1) 64x2-way ReadSpanTable.

Compiles gpu/vk/ubo_ssbo_fast.h verbatim against stub Vulkan/BufferRef types, checks ReadSpanTable
O(1) bucket indexing, 2-way MRU promotion/eviction, cross-1MB-boundary spans, stamp invalidation,
overflow-safe bounds, production maybe_populate_read_span sparse/sync/virtual-address guards,
ReadSpanTable heat accounting (hit/miss/cap/check-mode), UbActiveEnvelope push/prune/overflow/2000-op
oracle, HOS_AB mode 0/1/2 parity, source wiring across vk_memory.cpp / vk_replay.cpp / vk_draw.cpp /
switches.def / test_hos_ab.py (including verifying draw_indexed/ib is untouched), and 11 MUST_FAIL variants.

python -X utf8 -I tests/test_vk_ubo_ssbo_fast.py [--cxx clang++] [--headers <Vulkan headers>]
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

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]

# (the game's settings as the run started: mirror_heat_cap_kb at its default)
SETTINGS_STUB = """#pragma once
namespace mkwvk {
struct LsSettings { int mirror_heat_cap_kb = 0; };
inline const LsSettings& settings_start() { static const LsSettings s; return s; }
}
"""

MUST_FAIL = (
    "ignore_stamp",
    "ignore_virtual_addr",
    "overflow_bound",
    "ignore_sparse_guard",
    "ignore_sync_guard",
    "skip_heat_on_span_hit",
    "use_lo_instead_of_pool_base",
    "no_mru_swap_way1",
    "insert_by_span_lo",
    "ub_active_bad_hi",
    "ub_active_ignore_overflow",
)

VK_INTERNAL_STUB = r"""#pragma once
#include <cstdint>
using VkBuffer = uint64_t;
using VkDeviceAddress = uint64_t;
constexpr uint64_t VK_NULL_HANDLE = 0;
struct BufferRef {
    VkBuffer buffer = VK_NULL_HANDLE;
    uint64_t offset = 0, size = 0;
    VkDeviceAddress address = 0;
    explicit operator bool() const { return buffer != VK_NULL_HANDLE; }
};
"""

HARNESS = r"""
#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <random>
#include <vector>

#include "vk_internal.h"
#include "ubo_ssbo_fast.h"

namespace mkwvk {

static int g_fail = 0;
#define CHECK(cond) do { if (!(cond)) { std::printf("FAIL(%d): %s\n", __LINE__, #cond); g_fail++; } } while (0)

struct FakePool {
    uint64_t lo = 0, hi = 0;
    VkBuffer buffer = VK_NULL_HANDLE;
    VkBuffer mirror = VK_NULL_HANDLE;
    ReadSpanMirrorState mstate = ReadSpanMirrorState::None;
    uint64_t synced_epoch = 0;
    bool sparse = false;
    uint64_t sparse_block = 0x100000ull;
    std::vector<uint8_t> has{};
    std::vector<uint64_t> last_bound{};
    uint64_t heat = 0;

    ReadSpanPoolView view() {
        return {lo, hi, &heat, mirror, synced_epoch, mstate, sparse, sparse_block, has.data(), has.size(), last_bound.size()};
    }
};

static FakePool make_pool(uint64_t lo, uint64_t hi, VkBuffer buf, VkBuffer mirror, ReadSpanMirrorState mstate,
                          uint64_t synced_epoch, bool sparse, uint8_t default_has = 1) {
    FakePool p;
    p.lo = lo;
    p.hi = hi;
    p.buffer = buf;
    p.mirror = mirror;
    p.mstate = mstate;
    p.synced_epoch = synced_epoch;
    p.sparse = sparse;
    if (sparse) {
        size_t n = (size_t)((hi - lo + p.sparse_block - 1) / p.sparse_block);
        p.has.assign(n, default_has);
        p.last_bound.assign(n, 0);
    }
    return p;
}

static bool g_mirror_on = true;
static bool g_mirror_upload = true;
static uint64_t g_mirror_epoch = 1;
static uint64_t g_pools_gen = 1;
static std::vector<FakePool> g_pools;

static uint64_t fake_stamp() {
    return g_pools_gen ^ (g_mirror_epoch * 0x9E3779B97F4A7C15ull) ^
           (g_mirror_upload ? 0xD6E8FEB86659FD93ull : 0ull);
}

static void sync_stamp() {
    g_bind_stamp_fast.store(fake_stamp(), std::memory_order_relaxed);
}

static FakePool* find_pool(uint64_t gpu, uint64_t size) {
    uint64_t guest = gpu >= (1ull << 40) ? (gpu & ((1ull << 40) - 1)) : gpu;
    for (auto& p : g_pools) {
        if (guest >= p.lo && guest <= p.hi && size <= p.hi - guest) return &p;
    }
    return nullptr;
}

static bool pool_sparse_has(const FakePool& p, uint64_t off, uint64_t size) {
    if (!p.sparse) return true;
    const size_t n = p.has.size();
    const size_t a = (size_t)std::min<uint64_t>(off / p.sparse_block, n);
    const size_t e = size ? (size_t)std::min<uint64_t>((off + size - 1) / p.sparse_block + 1, n) : a;
    if (a >= e || e > n) return false;
    for (size_t i = a; i < e; i++) {
        if (!p.has[i]) return false;
    }
    return true;
}

static void select_bind_buf(const FakePool& p, uint64_t off, uint64_t size, VkBuffer& out_buf, bool& out_sparse_res) {
    if (!g_mirror_on || !g_mirror_upload || p.mstate == ReadSpanMirrorState::Refused ||
        p.mstate == ReadSpanMirrorState::Wanted || p.mstate == ReadSpanMirrorState::None) {
        out_buf = p.buffer;
        out_sparse_res = false;
        return;
    }
    if (p.mstate == ReadSpanMirrorState::On && (!p.sparse || pool_sparse_has(p, off, size))) {
        out_buf = p.mirror;
        out_sparse_res = p.sparse;
        return;
    }
    out_buf = p.buffer;
    out_sparse_res = false;
}

BufferRef gpu_buffer_bind(uint64_t gpu, uint64_t size, bool) {
    FakePool* p = find_pool(gpu, size);
    if (!p) return {};
    uint64_t guest = gpu >= (1ull << 40) ? (gpu & ((1ull << 40) - 1)) : gpu;
    uint64_t off = guest - p->lo;
    std::atomic_ref<uint64_t>(p->heat).fetch_add(read_span_heat_of(size), std::memory_order_relaxed);
    VkBuffer buf = VK_NULL_HANDLE;
    bool sparse_res = false;
    select_bind_buf(*p, off, size, buf, sparse_res);
    return {buf, off, size, 0};
}

BufferRef gpu_buffer_bind_with_span(uint64_t gpu, uint64_t size, ReadSpan* span_out) {
    if (span_out) *span_out = {};
    FakePool* p = find_pool(gpu, size);
    if (!p) return {};
    uint64_t guest = gpu >= (1ull << 40) ? (gpu & ((1ull << 40) - 1)) : gpu;
    uint64_t off = guest - p->lo;
    std::atomic_ref<uint64_t>(p->heat).fetch_add(read_span_heat_of(size), std::memory_order_relaxed);
    VkBuffer buf = VK_NULL_HANDLE;
    bool sparse_res = false;
    select_bind_buf(*p, off, size, buf, sparse_res);
    maybe_populate_read_span(span_out, p->view(), gpu, off, size, buf, sparse_res, fake_stamp(), g_mirror_on,
                             g_mirror_upload, g_mirror_epoch);
    return {buf, off, size, 0};
}

static void test_read_span_table() {
    static_assert(alignof(ReadSpanTable) == 64);
    static_assert(ReadSpanTable::kBuckets == 64);
    ReadSpanTable table{};
    sync_stamp();
    const uint64_t st1 = g_bind_stamp_fast.load(std::memory_order_relaxed);
    BufferRef out{};

    // Miss on empty table
    CHECK(!table.lookup(0x100000, 64, st1, out));

    // Insert dense pool [0x100000, 0x200000) in bucket 1
    table.insert(0x100000, {0x100000, 0x200000, 0x100000, (VkBuffer)0xAAA1, st1, nullptr});

    // Hit at various offsets and sizes in the same bucket
    CHECK(table.lookup(0x100000, 256, st1, out));
    CHECK(out.buffer == (VkBuffer)0xAAA1 && out.offset == 0 && out.size == 256);
    CHECK(table.lookup(0x123400, 128, st1, out));
    CHECK(out.buffer == (VkBuffer)0xAAA1 && out.offset == 0x23400 && out.size == 128);
    CHECK(table.lookup(0x1FFF00, 0x100, st1, out));
    CHECK(out.buffer == (VkBuffer)0xAAA1 && out.offset == 0xFFF00 && out.size == 0x100);

    // Sparse block with pool_base != lo must return offset = addr - pool_base
    table.insert(0x5301000, {0x5300000, 0x5400000, 0x5000000, (VkBuffer)0xAAA2, st1, nullptr});
    CHECK(table.lookup(0x5301200, 64, st1, out));
    CHECK(out.buffer == (VkBuffer)0xAAA2 && out.offset == 0x301200 && out.size == 64);

    // Cross-1MB-boundary span [0x0100000, 0x0500000) (4 MB across buckets 1..4)
    ReadSpan wide{0x0100000, 0x0500000, 0x0100000, (VkBuffer)0xAAA3, st1, nullptr};
    // Access starting near end of bucket 1 and crossing 0x200000
    table.insert(0x01FF800, wide);
    CHECK(table.lookup(0x01FF800, 0x1000, st1, out));
    CHECK(out.buffer == (VkBuffer)0xAAA3 && out.offset == 0xFF800 && out.size == 0x1000);
    // Access starting in bucket 2 (different bucket from span.lo's bucket 1!)
    CHECK(!table.lookup(0x0280000, 0x100, st1, out));
    table.insert(0x0280000, wide);
    CHECK(table.lookup(0x0280400, 0x200, st1, out));
    CHECK(out.buffer == (VkBuffer)0xAAA3 && out.offset == 0x180400 && out.size == 0x200);
    CHECK(table.lookup(0x02FFF00, 0x400, st1, out));
    CHECK(out.buffer == (VkBuffer)0xAAA3 && out.offset == 0x1FFF00 && out.size == 0x400);

    // Out-of-bounds / edge / overflow / stamp / virtual checks
    CHECK(!table.lookup(0x0FFFF0, 32, st1, out));
    CHECK(!table.lookup(0x0500000, 16, st1, out));
    CHECK(!table.lookup(0x02FFF00, UINT64_MAX - 0x0200000, st1, out));
    CHECK(!table.lookup(0x0100000, 0, st1, out));
    CHECK(!table.lookup(0x0280000, 64, st1 + 1, out));
    table.insert((1ull << 40), {(1ull << 40), (1ull << 40) + 0x10000, (1ull << 40), (VkBuffer)0xBAD1, st1, nullptr});
    CHECK(!table.lookup((1ull << 40) + 0x100, 64, st1, out));

    // 2-way bucket aliasing & MRU swap-to-way-0 test:
    // Addresses 0x00100000, 0x04100000, 0x08100000 all map to bucket 1 ((addr >> 20) & 63 == 1).
    std::memset(&table, 0, sizeof table);
    const uint64_t a0 = 0x00100000ull, a1 = 0x04100000ull, a2 = 0x08100000ull;
    table.insert(a0, {a0, a0 + 0x100000, a0, (VkBuffer)0xB000, st1, nullptr});
    table.insert(a1, {a1, a1 + 0x100000, a1, (VkBuffer)0xB001, st1, nullptr});
    // Now bucket 1 has ways[0]=a1, ways[1]=a0.
    // Hit a0 (way 1) -> must swap a0 to way 0 and demote a1 to way 1!
    CHECK(table.lookup(a0 + 0x40, 64, st1, out));
    CHECK(out.buffer == (VkBuffer)0xB000 && out.offset == 0x40);
    // Insert a2 -> must evict way 1 (a1), keeping a0!
    table.insert(a2, {a2, a2 + 0x100000, a2, (VkBuffer)0xB002, st1, nullptr});
    CHECK(table.lookup(a0 + 0x80, 64, st1, out));
    CHECK(out.buffer == (VkBuffer)0xB000 && out.offset == 0x80);
    CHECK(!table.lookup(a1 + 0x40, 64, st1, out));
    CHECK(table.lookup(a2 + 0x40, 64, st1, out));
    CHECK(out.buffer == (VkBuffer)0xB002 && out.offset == 0x40);

    // Stamp invalidation & stale way 0 replacement without losing valid way 1
    g_mirror_upload = false;
    sync_stamp();
    const uint64_t st2 = g_bind_stamp_fast.load(std::memory_order_relaxed);
    CHECK(st2 != st1);
    CHECK(!table.lookup(a0 + 0x40, 64, st2, out));
    table.insert(a0, {a0, a0 + 0x100000, a0, (VkBuffer)0xC000, st2, nullptr});
    CHECK(table.lookup(a0 + 0x40, 64, st2, out));
    CHECK(out.buffer == (VkBuffer)0xC000);
}

static void test_span_population_rules() {
    g_pools.clear();
    g_mirror_on = true;
    g_mirror_upload = true;
    g_mirror_epoch = 5;
    g_pools_gen = 3;
    sync_stamp();

    g_pools.push_back(make_pool(0x1000000, 0x2000000, (VkBuffer)0xA1, (VkBuffer)0xB1, ReadSpanMirrorState::On, 5, false));
    g_pools.push_back(make_pool(0x2000000, 0x3000000, (VkBuffer)0xA2, (VkBuffer)0xB2, ReadSpanMirrorState::On, 5, true, 1));
    g_pools.push_back(make_pool(0x3000000, 0x4000000, (VkBuffer)0xA3, VK_NULL_HANDLE, ReadSpanMirrorState::Wanted, 0, false));
    g_pools.push_back(make_pool(0x4000000, 0x5000000, (VkBuffer)0xA4, VK_NULL_HANDLE, ReadSpanMirrorState::Refused, 0, false));
    g_pools.push_back(make_pool(0x5000000, 0x6000000, (VkBuffer)0xA5, (VkBuffer)0xB5, ReadSpanMirrorState::On, 4, false));

    ReadSpan span{};
    BufferRef r = gpu_buffer_bind_with_span(0x1000400, 256, &span);
    CHECK(r.buffer == (VkBuffer)0xB1 && r.offset == 0x400);
    CHECK(span.buf == (VkBuffer)0xB1 && span.lo == 0x1000000 && span.hi == 0x2000000 && span.pool_base == 0x1000000);
    CHECK(span.heat_ptr == &g_pools[0].heat);

    // Sparse pool with resident block 3
    span = {};
    r = gpu_buffer_bind_with_span(0x2300400, 256, &span);
    CHECK(r.buffer == (VkBuffer)0xB2 && r.offset == 0x300400);
    CHECK(span.buf == (VkBuffer)0xB2 && span.lo == 0x2300000 && span.hi == 0x2400000 && span.pool_base == 0x2000000);
    CHECK(span.heat_ptr == &g_pools[1].heat);

    // Sparse pool with non-resident block 3: both via bind and direct production call with sparse_resident=true
    g_pools[1].has[3] = 0;
    span = {};
    r = gpu_buffer_bind_with_span(0x2300400, 256, &span);
    CHECK(r.buffer == (VkBuffer)0xA2);
    CHECK(span.buf == VK_NULL_HANDLE);
    span = {};
    maybe_populate_read_span(&span, g_pools[1].view(), 0x2300400, 0x300400, 256, (VkBuffer)0xB2, true, fake_stamp(),
                             g_mirror_on, g_mirror_upload, g_mirror_epoch);
    CHECK(span.buf == VK_NULL_HANDLE);
    // Multi-block span crossing resident block 2 into non-resident block 3 must also be rejected
    span = {};
    maybe_populate_read_span(&span, g_pools[1].view(), 0x22FFF00, 0x2FFF00, 0x400, (VkBuffer)0xB2, true, fake_stamp(),
                             g_mirror_on, g_mirror_upload, g_mirror_epoch);
    CHECK(span.buf == VK_NULL_HANDLE);
    g_pools[1].has[3] = 1;

    // Sparse pool with mismatched buffer or short last_bound vector must be rejected
    span = {};
    maybe_populate_read_span(&span, g_pools[1].view(), 0x2300400, 0x300400, 256, (VkBuffer)0xA2, true, fake_stamp(),
                             g_mirror_on, g_mirror_upload, g_mirror_epoch);
    CHECK(span.buf == VK_NULL_HANDLE);
    g_pools[1].last_bound.resize(2);
    span = {};
    maybe_populate_read_span(&span, g_pools[1].view(), 0x2300400, 0x300400, 256, (VkBuffer)0xB2, true, fake_stamp(),
                             g_mirror_on, g_mirror_upload, g_mirror_epoch);
    CHECK(span.buf == VK_NULL_HANDLE);
    g_pools[1].last_bound.assign(g_pools[1].has.size(), 0);

    // MIRROR_WANTED must not populate a span while uploads are active
    span = {};
    r = gpu_buffer_bind_with_span(0x3000400, 256, &span);
    CHECK(r.buffer == (VkBuffer)0xA3);
    CHECK(span.buf == VK_NULL_HANDLE);

    // MIRROR_REFUSED populates guest buffer span
    span = {};
    r = gpu_buffer_bind_with_span(0x4000400, 256, &span);
    CHECK(r.buffer == (VkBuffer)0xA4);
    CHECK(span.buf == (VkBuffer)0xA4 && span.lo == 0x4000000 && span.hi == 0x5000000 && span.pool_base == 0x4000000);

    // Unsynced mirror (synced_epoch != g_mirror_epoch) must NOT populate a span (dense or sparse)
    span = {};
    r = gpu_buffer_bind_with_span(0x5000400, 256, &span);
    CHECK(span.buf == VK_NULL_HANDLE);
    span = {};
    maybe_populate_read_span(&span, g_pools[4].view(), 0x5000400, 0x400, 256, (VkBuffer)0xB5, false, fake_stamp(),
                             g_mirror_on, g_mirror_upload, g_mirror_epoch);
    CHECK(span.buf == VK_NULL_HANDLE);
    g_pools[1].synced_epoch = 4;
    span = {};
    maybe_populate_read_span(&span, g_pools[1].view(), 0x2300400, 0x300400, 256, (VkBuffer)0xB2, true, fake_stamp(),
                             g_mirror_on, g_mirror_upload, g_mirror_epoch);
    CHECK(span.buf == VK_NULL_HANDLE);
    g_pools[1].synced_epoch = 5;

    // Virtual address >= 1 TB must NOT populate a span
    span = {};
    r = gpu_buffer_bind_with_span((1ull << 40) + 0x1000400, 256, &span);
    CHECK(r.buffer == (VkBuffer)0xB1);
    CHECK(span.buf == VK_NULL_HANDLE);

    // Stale stamp must NOT populate a span
    span = {};
    maybe_populate_read_span(&span, g_pools[0].view(), 0x1000400, 0x400, 256, (VkBuffer)0xB1, false, fake_stamp() + 1,
                             g_mirror_on, g_mirror_upload, g_mirror_epoch);
    CHECK(span.buf == VK_NULL_HANDLE);
}

static void test_read_span_heat_accounting() {
    g_pools.clear();
    g_mirror_on = true;
    g_mirror_upload = true;
    g_mirror_epoch = 7;
    g_pools_gen = 4;
    sync_stamp();

    // Two pools aliasing to bucket 1 (0x00100000 and 0x04100000) plus a shadow pool for exact parity
    g_pools.push_back(make_pool(0x00100000ull, 0x02100000ull, (VkBuffer)0xA10, (VkBuffer)0xB10, ReadSpanMirrorState::On, 7, false));
    g_pools.push_back(make_pool(0x04100000ull, 0x06100000ull, (VkBuffer)0xA20, (VkBuffer)0xB20, ReadSpanMirrorState::On, 7, true, 1));
    FakePool shadow0 = make_pool(0x00100000ull, 0x02100000ull, (VkBuffer)0xA10, (VkBuffer)0xB10, ReadSpanMirrorState::On, 7, false);
    FakePool shadow1 = make_pool(0x04100000ull, 0x06100000ull, (VkBuffer)0xA20, (VkBuffer)0xB20, ReadSpanMirrorState::On, 7, true, 1);

    ReadSpanTable table{};
    const uint64_t stamp = g_bind_stamp_fast.load(std::memory_order_relaxed);
    auto run_fast = [&](uint64_t addr, uint64_t sz, bool count_heat) {
        BufferRef out{};
        if (table.lookup(addr, sz, stamp, out, count_heat)) return out;
        ReadSpan span{};
        out = gpu_buffer_bind_with_span(addr, sz, &span);
        if (span.buf != VK_NULL_HANDLE) table.insert(addr, span);
        return out;
    };

    const std::pair<uint64_t, uint64_t> seq[] = {
        {0x00100000ull, 256},             // miss pool 0
        {0x00104000ull, 512},             // way 0 hit pool 0
        {0x00108000ull, 2ull << 20},      // way 0 hit pool 0, capped at 1 MB
        {0x04100000ull, 1024},            // miss pool 1 (demotes pool 0 to way 1)
        {0x0010C000ull, 4096},            // way 1 hit pool 0 (MRU swap + heat!)
        {0x04120000ull, 8192},            // way 1 hit pool 1 (MRU swap + heat!)
    };
    for (const auto& [addr, sz] : seq) {
        run_fast(addr, sz, true);
        FakePool& sh = (addr < 0x04100000ull) ? shadow0 : shadow1;
        sh.heat += read_span_heat_of(sz);
    }
    CHECK(g_pools[0].heat == shadow0.heat);
    CHECK(g_pools[1].heat == shadow1.heat);
    CHECK(g_pools[0].heat == 256 + 512 + read_span_heat_cap() + 4096);
    CHECK(g_pools[1].heat == 1024 + 8192);

    // Check mode (count_heat = false) must NOT add heat on span hit
    const uint64_t before = g_pools[0].heat;
    BufferRef chk{};
    CHECK(table.lookup(0x0010D000ull, 64, stamp, chk, false));
    CHECK(g_pools[0].heat == before);
}

static void test_ub_active_envelope() {
    g_ub_active.set(0, UINT64_MAX, 0);
    CHECK(!ub_active_may_overlap(0x1000, 256));
    CHECK(!ub_active_may_overlap(0, 64));

    g_ub_active.push(0x1000, 0x100);
    CHECK(!ub_active_may_overlap(0x0F00, 0x100));
    CHECK(!ub_active_may_overlap(0x1100, 0x100));
    CHECK(ub_active_may_overlap(0x0FF0, 0x20));
    CHECK(ub_active_may_overlap(0x10FF, 0x20));
    CHECK(ub_active_may_overlap(0x1020, 0x40));
    CHECK(ub_active_may_overlap(UINT64_MAX - 8, 16));
    CHECK(ub_active_may_overlap(0x0800, 0));

    g_ub_active.push(0x5000, 0x200);
    CHECK(!ub_active_may_overlap(0x0800, 0x800));
    CHECK(!ub_active_may_overlap(0x5200, 0x100));
    CHECK(ub_active_may_overlap(0x2000, 0x100));
    CHECK(ub_active_may_overlap(0x5100, 0x100));

    g_ub_active.set(1, 0x5000, 0x5200);
    CHECK(!ub_active_may_overlap(0x1000, 0x100));
    CHECK(ub_active_may_overlap(0x5000, 0x10));

    g_ub_active.set(0, UINT64_MAX, 0);
    CHECK(!ub_active_may_overlap(0x5000, 0x100));

    // 2000-step randomized oracle check including cur_only subsetting and pruning
    struct Upd { uint64_t lo, hi; };
    std::vector<Upd> list;
    std::mt19937_64 rng(0x8A008A00ull);
    for (int step = 0; step < 2000; step++) {
        uint32_t act = (uint32_t)(rng() % 10);
        if (act < 3) {
            uint64_t lo = (rng() % 200) * 0x100ull + 0x10000ull;
            uint64_t sz = (rng() % 8 + 1) * 0x40ull;
            list.push_back({lo, lo + sz});
            g_ub_active.push(lo, sz);
        } else if (act == 3 && !list.empty()) {
            size_t drop = (size_t)(rng() % list.size()) + 1;
            list.erase(list.begin(), list.begin() + (ptrdiff_t)drop);
            if (list.empty()) {
                g_ub_active.set(0, UINT64_MAX, 0);
            } else {
                uint64_t lo = UINT64_MAX, hi = 0;
                for (const auto& u : list) lo = std::min(lo, u.lo), hi = std::max(hi, u.hi);
                g_ub_active.set((uint32_t)list.size(), lo, hi);
            }
        }
        uint64_t qlo = (rng() % 240) * 0x100ull + 0x08000ull;
        uint64_t qsz = (rng() % 16 + 1) * 0x20ull;
        bool overlap_all = false;
        for (const auto& u : list) {
            if (u.lo < qlo + qsz && qlo < u.hi) overlap_all = true;
        }
        size_t first = list.size() > 2 ? list.size() / 2 : 0;
        bool overlap_cur = false;
        for (size_t i = first; i < list.size(); i++) {
            if (list[i].lo < qlo + qsz && qlo < list[i].hi) overlap_cur = true;
        }
        if (!ub_active_may_overlap(qlo, qsz)) {
            CHECK(!overlap_all);
            CHECK(!overlap_cur);
        }
    }
    g_ub_active.set(0, UINT64_MAX, 0);
}

static void test_ab_flip_and_check_parity() {
    g_pools.clear();
    g_mirror_on = true;
    g_mirror_upload = true;
    g_mirror_epoch = 10;
    g_pools_gen = 2;
    sync_stamp();
    g_pools.push_back(make_pool(0x10000000ull, 0x12000000ull, (VkBuffer)0xAAA, (VkBuffer)0xBBB, ReadSpanMirrorState::On, 10, false));
    g_pools.push_back(make_pool(0x20000000ull, 0x21000000ull, (VkBuffer)0xCCC, VK_NULL_HANDLE, ReadSpanMirrorState::Refused, 0, false));
    g_pools.push_back(make_pool(0x24000000ull, 0x25000000ull, (VkBuffer)0xDDD, (VkBuffer)0xEEE, ReadSpanMirrorState::On, 10, true, 1));

    ReadSpanTable table{};
    std::mt19937_64 rng(0xAB8A1234ull);
    for (int rec = 0; rec < 15; rec++) {
        int mode = rec % 3;
        g_mirror_upload = false;
        sync_stamp();
        g_mirror_epoch++;
        g_mirror_upload = true;
        sync_stamp();
        for (int q = 0; q < 40; q++) {
            int pick = q % 3;
            uint64_t base = pick == 0 ? 0x10000000ull : (pick == 1 ? 0x20000000ull : 0x24000000ull);
            uint64_t addr = base + (rng() % 2048) * 256ull;
            uint64_t sz = 64 + (rng() % 8) * 16ull;
            BufferRef expected = gpu_buffer_bind(addr, sz, false);
            if (mode == 0) {
                CHECK(expected.buffer != VK_NULL_HANDLE);
            } else {
                uint64_t stamp = g_bind_stamp_fast.load(std::memory_order_relaxed);
                BufferRef got{};
                bool hit = table.lookup(addr, sz, stamp, got, mode == 1);
                if (hit) {
                    CHECK(got.buffer == expected.buffer && got.offset == expected.offset && got.size == expected.size);
                } else {
                    ReadSpan span{};
                    got = gpu_buffer_bind_with_span(addr, sz, &span);
                    CHECK(got.buffer == expected.buffer && got.offset == expected.offset);
                    if (span.buf != VK_NULL_HANDLE) table.insert(addr, span);
                }
            }
        }
    }
}

} // namespace mkwvk

int main() {
    mkwvk::test_read_span_table();
    mkwvk::test_span_population_rules();
    mkwvk::test_read_span_heat_accounting();
    mkwvk::test_ub_active_envelope();
    mkwvk::test_ab_flip_and_check_parity();
    if (mkwvk::g_fail) return 1;
    std::printf("PASS: ReadSpanTable, production span guards, heat accounting, UbActiveEnvelope, and HOS_AB parity\n");
    return 0;
}
"""


def check_source_wiring():
    draw = (ROOT / "gpu" / "vk" / "vk_draw.cpp").read_text(encoding="utf-8")
    mem = (ROOT / "gpu" / "vk" / "vk_memory.cpp").read_text(encoding="utf-8")
    replay = (ROOT / "gpu" / "vk" / "vk_replay.cpp").read_text(encoding="utf-8")
    switches = (ROOT / "gpu" / "vk" / "switches.def").read_text(encoding="utf-8")
    hos_ab = (ROOT / "tests" / "test_hos_ab.py").read_text(encoding="utf-8")

    # Zero-shader-reprep rule: ubo_ssbo_fast.h must NOT be in shader/state/internal headers.
    for untouched in ("vk_internal.h", "vk_shader.h", "vk_state.h", "vk_shader.cpp"):
        txt = (ROOT / "gpu" / "vk" / untouched).read_text(encoding="utf-8")
        if "ubo_ssbo_fast" in txt or "RX_VK_UBO_SSBO_FAST" in txt:
            raise SystemExit(f"FAIL: {untouched} must not reference ubo_ssbo_fast or RX_VK_UBO_SSBO_FAST")

    for name, src in (("vk_draw.cpp", draw), ("vk_memory.cpp", mem), ("vk_replay.cpp", replay)):
        if '#include "ubo_ssbo_fast.h"' not in src:
            raise SystemExit(f"FAIL: {name} does not include ubo_ssbo_fast.h")

    # Switch & HOS_AB registration
    if "SW(RX_VK_UBO_SSBO_FAST," not in switches:
        raise SystemExit("FAIL: RX_VK_UBO_SSBO_FAST missing from gpu/vk/switches.def")
    if '"RX_VK_UBO_SSBO_FAST": "gpu/vk/vk_draw.cpp"' not in hos_ab:
        raise SystemExit("FAIL: RX_VK_UBO_SSBO_FAST missing from tests/test_hos_ab.py")

    # vk_memory.cpp wiring: stamp sync at every pools_gen / mirror_epoch / mirror_upload mutation
    if "BufferRef gpu_buffer_bind_with_span(" not in mem or "maybe_populate_read_span(" not in mem:
        raise SystemExit("FAIL: vk_memory.cpp missing gpu_buffer_bind_with_span or maybe_populate_read_span")
    heat_fn = block(mem, "static uint64_t heat_of(uint64_t size) {")
    if "read_span_heat_of(" not in heat_fn:
        raise SystemExit("FAIL: vk_memory.cpp Pool::heat_of does not share read_span_heat_of()")
    pop_fn = block(mem, "inline void maybe_populate_read_span(Pool& p, uint64_t gpu, uint64_t off, uint64_t size, VkBuffer buf,")
    if "mkwvk::maybe_populate_read_span(" not in pop_fn or "&p.heat" not in pop_fn or "p.has.data()" not in pop_fn:
        raise SystemExit("FAIL: vk_memory.cpp maybe_populate_read_span does not delegate to mkwvk::maybe_populate_read_span with &p.heat and p.has.data()")
    if "calc_bind_stamp()" not in block(mem, "uint64_t gpu_bind_stamp() {"):
        raise SystemExit("FAIL: vk_memory.cpp gpu_bind_stamp() does not share calc_bind_stamp()")
    for fn_sig in (
        "void retire_pool(std::map<uint64_t, Pool>::iterator it) {",
        "void retired_imports_give_back() {",
        "void mirror_free(Pool& p) {",
        "void imports_give_back() {",
        "void memory_begin_submission() {",
        "bool mirror_make(Pool& pool) {",
        "void sparse_grow_all(const std::vector<Pool*>& pools) {",
        "void sparse_release() {",
        "void memory_end_submission(VkCommandBuffer cmd, uint64_t part) {",
    ):
        if "update_bind_stamp_fast();" not in block(mem, fn_sig):
            raise SystemExit(f"FAIL: {fn_sig} missing update_bind_stamp_fast()")

    # vk_replay.cpp wiring: g_ub_active updated on push, prune, and bench_frame
    if "g_ub_active.push(" not in replay:
        raise SystemExit("FAIL: vk_replay.cpp missing g_ub_active.push")
    if "ub_active_recompute();" not in block(replay, "void ub_prune(uint64_t done) {"):
        raise SystemExit("FAIL: vk_replay.cpp ub_prune missing ub_active_recompute()")
    if "ub_active_recompute();" not in block(replay, "void bench_frame(int64_t presents) {"):
        raise SystemExit("FAIL: vk_replay.cpp bench_frame missing ub_active_recompute()")

    # vk_draw.cpp wiring: draw_begin_recording, fast_read_bind check-mode heat guard, uniform_range, storage loop, and NO ib/draw_indexed changes
    fast_fn = block(draw, "[[gnu::always_inline]] inline BufferRef fast_read_bind(uint64_t addr, uint64_t size) {")
    if "tl_read_span_table.lookup(addr, size, stamp, cached, false)" not in fast_fn:
        raise SystemExit("FAIL: fast_read_bind check mode must pass count_heat=false to avoid double-counting heat")
    begin_fn = block(draw, "void draw_begin_recording(int slot, VkCommandBuffer cmd, uint64_t value) {")
    if "ubo_ssbo_fast_begin_recording();" not in begin_fn:
        raise SystemExit("FAIL: draw_begin_recording missing ubo_ssbo_fast_begin_recording()")
    ur_fn = block(draw, "VkDescriptorBufferInfo uniform_range(const NvnState& s, const Stage& st, uint32_t index) {")
    # (the mods' constant hooks, Grass distance's among them, are looked at only where a mod holds one: program_hooks_now)
    if "ub_prog_key ? program_hooks_now() : nullptr" not in ur_fn or "grass" in ur_fn.replace("the grass system mod's Grass distance: game/mods/grass", ""):
        raise SystemExit("FAIL: uniform_range does not take Grass distance from the mods' constant hooks alone")
    if ur_fn.index("ub_active_may_overlap(") > ur_fn.rindex("ub_overlay("):
        raise SystemExit("FAIL: uniform_range calls main ub_overlay before ub_active_may_overlap")
    if "fast_read_bind(u.addr, n)" not in ur_fn:
        raise SystemExit("FAIL: uniform_range does not use fast_read_bind")
    bd_fn = block(draw, "void build_descriptors(const NvnState& s, const Program& p) {")
    if "reuse_cached_ssbo" not in bd_fn or "fast_read_bind(base, n)" not in bd_fn:
        raise SystemExit("FAIL: build_descriptors storage loop missing reuse_cached_ssbo or fast_read_bind")
    dr_fn = block(draw, "void draw(VkCommandBuffer cmd, NvnState& s, const DrawArgs& d) {")
    if "fast_read_bind(" in dr_fn:
        raise SystemExit("FAIL: draw() (ib / FT_VERTEX) must NOT use fast_read_bind")


def mutate_header(header, variant):
    flags = []
    if variant == "ignore_stamp":
        old = "s.stamp == stamp && addr >= s.lo"
        assert header.count(old) == 1
        header = header.replace(old, "addr >= s.lo")
    elif variant == "ignore_virtual_addr":
        old = "addr >= (1ull << 40)"
        assert header.count(old) == 2
        header = header.replace(old, "false")
    elif variant == "overflow_bound":
        old = "addr <= s.hi && size <= s.hi - addr"
        assert header.count(old) == 1
        header = header.replace(old, "addr + size <= s.hi")
    elif variant == "ignore_sparse_guard":
        old = "std::atomic_ref<uint8_t>(const_cast<uint8_t&>(p.sparse_has_data[i])).load(std::memory_order_acquire) == 0"
        assert header.count(old) == 1
        header = header.replace(old, "false")
    elif variant == "ignore_sync_guard":
        old = "p.synced_epoch == cur_mirror_epoch"
        assert header.count(old) == 2
        header = header.replace(old, "true")
    elif variant == "skip_heat_on_span_hit":
        old = "count_heat &&"
        assert header.count(old) == 2
        header = header.replace(old, "false &&")
    elif variant == "use_lo_instead_of_pool_base":
        old = "addr - s0.pool_base"
        assert header.count(old) == 1
        header = header.replace(old, "addr - s0.lo")
    elif variant == "no_mru_swap_way1":
        old = "b.ways[1] = b.ways[0];\n            b.ways[0] = hit;"
        assert header.count(old) == 1
        header = header.replace(old, "(void)hit;")
    elif variant == "insert_by_span_lo":
        old = "Bucket& b = buckets[(addr >> 20) & kBucketMask];"
        assert header.count(old) == 2
        # Replace only the second occurrence (in insert)
        idx = header.rfind(old)
        header = header[:idx] + "Bucket& b = buckets[(span.lo >> 20) & kBucketMask];" + header[idx + len(old):]
    elif variant == "ub_active_bad_hi":
        old = "if (end > cur_hi) hi.store(end, std::memory_order_relaxed);"
        assert header.count(old) == 1
        header = header.replace(old, "(void)cur_hi;")
    elif variant == "ub_active_ignore_overflow":
        old = "if (!size || size > UINT64_MAX - addr) return true;"
        assert header.count(old) == 1
        header = header.replace(old, "if (!size) return true;")
    else:
        raise ValueError(variant)
    return header, flags


def find_cxx(requested):
    if requested:
        found = shutil.which(requested)
        if found:
            return found
        if Path(requested).is_file():
            return str(Path(requested).resolve())
        raise SystemExit(f"FAIL: requested C++ compiler not found: {requested}")
    env_cxx = os.environ.get("CXX", "")
    for cand in (env_cxx, "clang++", "g++", "c++"):
        if not cand:
            continue
        found = shutil.which(cand)
        if found:
            return found
        if Path(cand).is_file():
            return str(Path(cand).resolve())
    if sys.platform == "win32":
        mingw = os.environ.get("CLAYSONG_MINGW", "")
        if mingw:
            for name in ("clang++.exe", "g++.exe"):
                p = Path(mingw) / "bin" / name
                if p.is_file():
                    return str(p)
    raise SystemExit("FAIL: no C++ compiler found (tried --cxx, $CXX, clang++, g++, c++)")


def compile_and_run(cxx, header_text, tmp_dir, name, extra_flags=()):
    d = tmp_dir / name
    d.mkdir(parents=True, exist_ok=True)
    (d / "vk_internal.h").write_text(VK_INTERNAL_STUB, encoding="utf-8")
    (d / "ubo_ssbo_fast.h").write_text(header_text, encoding="utf-8")
    (d / "menu").mkdir(exist_ok=True)
    (d / "menu" / "settings_apply.h").write_text(SETTINGS_STUB, encoding="utf-8")
    cpp = d / "test.cpp"
    exe = d / ("test.exe" if sys.platform == "win32" else "test")
    cpp.write_text(HARNESS, encoding="utf-8")
    cmd = [cxx, "-std=c++20", "-O2", "-Wall", "-Wextra", "-Werror", *extra_flags, "-I", str(d), str(cpp), "-o", str(exe)]
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode:
        raise RuntimeError(f"compile failed ({name}):\n{r.stdout}{r.stderr}")
    run_env = os.environ.copy()
    if sys.platform == "win32":
        cxx_dir = str(Path(cxx).resolve().parent)
        run_env["PATH"] = cxx_dir + os.pathsep + run_env.get("PATH", "")
    r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60, env=run_env)
    return r.returncode, r.stdout + r.stderr


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--cxx", default=None)
    p.add_argument("--headers", default=None, help="Optional Vulkan headers directory (unused by stubbed build)")
    a = p.parse_args()
    cxx = find_cxx(a.cxx)

    check_source_wiring()
    real_header = (ROOT / "gpu" / "vk" / "ubo_ssbo_fast.h").read_text(encoding="utf-8")

    with tempfile.TemporaryDirectory(prefix="vk-ubo-ssbo-fast-") as td:
        tmp = Path(td)
        rc, out = compile_and_run(cxx, real_header, tmp, "pass")
        if rc != 0:
            raise SystemExit(f"FAIL: unit test failed:\n{out}")
        print(out.strip())

        for variant in MUST_FAIL:
            mutated, flags = mutate_header(real_header, variant)
            rc, out = compile_and_run(cxx, mutated, tmp, f"bad_{variant}", ["-Wno-unused-parameter", *flags])
            if rc == 0:
                raise SystemExit(f"FAIL: broken variant '{variant}' unexpectedly passed!")
            print(f"MUST_FAIL {variant}: caught ({out.strip().splitlines()[0]})")

    print(f"PASS: source wiring, ReadSpanTable, production span guards, heat accounting, UbActiveEnvelope, HOS_AB parity, and all {len(MUST_FAIL)} MUST_FAIL controls")


if __name__ == "__main__":
    main()
