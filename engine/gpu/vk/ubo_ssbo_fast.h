#pragma once
// Fast-path helpers shared by vk_memory.cpp, vk_replay.cpp, and vk_draw.cpp (kept out of vk_internal.h
// so shader-translation TUs never rebuild).
//  - UbActiveEnvelope (g_ub_active): conservative [lo, hi) envelope of pending ub_updates so
//    uniform_range() can skip stream_reserve + cross-TU ub_overlay when [addr, addr + size) is disjoint.
//    Thread-safety: all ub_updates mutations (push/prune/bench_frame) and all uniform_range() calls run
//    on the single replay thread holding replay_mu; background worker threads call ub_thread_off() which
//    sets ub_limit = 0 so ub_overlay is always a no-op there. Atomics with release/acquire on count
//    still document and enforce happens-before publication cleanly.
//  - ReadSpanTable: per-thread O(1) 64 x 2-way direct-mapped L1-resident cache of pool/sparse-block read
//    spans indexed by (addr >> 20) & 63 with MRU swap-to-way-0, keyed by g_bind_stamp_fast, plus
//    gpu_buffer_bind_with_span() for populating a span on miss.

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <type_traits>

#include "menu/settings_apply.h"   // (settings_start: mirror_heat_cap_kb)
#include "vk_internal.h"

namespace mkwvk {

inline uint64_t read_span_heat_cap() noexcept {
    static const uint64_t cap =
        settings_start().mirror_heat_cap_kb > 0 ? (uint64_t)settings_start().mirror_heat_cap_kb << 10 : 1ull << 20;
    return cap;
}

[[gnu::always_inline]] inline uint64_t read_span_heat_of(uint64_t size) noexcept {
    return std::min(size, read_span_heat_cap());
}

enum class ReadSpanMirrorState : uint8_t {
    None = 0,
    Wanted = 1,
    On = 2,
    Refused = 3,
};

struct ReadSpan {
    uint64_t lo;
    uint64_t hi;
    uint64_t pool_base;
    VkBuffer buf;
    uint64_t stamp;
    uint64_t* heat_ptr;
};

struct ReadSpanPoolView {
    uint64_t lo;
    uint64_t hi;
    uint64_t* heat_ptr;
    VkBuffer mirror;
    uint64_t synced_epoch;
    ReadSpanMirrorState mstate;
    bool sparse;
    uint64_t sparse_block;
    const uint8_t* sparse_has_data;
    size_t sparse_has_count;
    size_t sparse_last_bound_count;
};

// Trivial POD (no ctor/dtor) so a namespace-scope thread_local in vk_draw.cpp needs no TLS init guard.
struct alignas(64) ReadSpanTable {
    static constexpr size_t kBuckets = 64;
    static constexpr size_t kBucketMask = kBuckets - 1;

    struct Bucket {
        ReadSpan ways[2];
    };
    Bucket buckets[kBuckets];

    [[gnu::always_inline]] inline static bool span_matches(const ReadSpan& s, uint64_t addr, uint64_t size,
                                                             uint64_t stamp) noexcept {
        return s.stamp == stamp && addr >= s.lo && addr <= s.hi && size <= s.hi - addr &&
               s.buf != VK_NULL_HANDLE;
    }

    [[gnu::always_inline]] inline bool lookup(uint64_t addr, uint64_t size, uint64_t stamp,
                                              BufferRef& out, bool count_heat = true) noexcept {
        if (!size || addr >= (1ull << 40)) return false;
        Bucket& b = buckets[(addr >> 20) & kBucketMask];
        const ReadSpan& s0 = b.ways[0];
        if (span_matches(s0, addr, size, stamp)) {
            if (count_heat && s0.heat_ptr) {
                __atomic_fetch_add(s0.heat_ptr, read_span_heat_of(size), __ATOMIC_RELAXED);
            }
            out = {s0.buf, addr - s0.pool_base, size, 0};
            return true;
        }
        const ReadSpan& s1 = b.ways[1];
        if (span_matches(s1, addr, size, stamp)) {
            const ReadSpan hit = s1;
            b.ways[1] = b.ways[0];
            b.ways[0] = hit;
            if (count_heat && hit.heat_ptr) {
                std::atomic_ref<uint64_t>(*hit.heat_ptr).fetch_add(read_span_heat_of(size), std::memory_order_relaxed);
            }
            out = {hit.buf, addr - hit.pool_base, size, 0};
            return true;
        }
        return false;
    }

    // Keyed on the lookup start address `addr` rather than `span.lo` so spans crossing a 1 MB boundary
    // populate the exact bucket that subsequent lookups starting in that 1 MB window probe.
    [[gnu::noinline]] inline void insert(uint64_t addr, const ReadSpan& span) noexcept {
        if (addr >= (1ull << 40) || span.buf == VK_NULL_HANDLE || span.lo >= span.hi ||
            span.pool_base > span.lo || addr < span.lo || addr >= span.hi) {
            return;
        }
        Bucket& b = buckets[(addr >> 20) & kBucketMask];
        auto same_span = [&](const ReadSpan& e) noexcept {
            return e.lo == span.lo && e.hi == span.hi && e.pool_base == span.pool_base && e.buf == span.buf &&
                   e.heat_ptr == span.heat_ptr;
        };
        if (same_span(b.ways[0])) {
            b.ways[0] = span;
            return;
        }
        if (same_span(b.ways[1])) {
            b.ways[1] = b.ways[0];
            b.ways[0] = span;
            return;
        }
        if (b.ways[0].buf == VK_NULL_HANDLE || b.ways[0].stamp != span.stamp) {
            b.ways[0] = span;
            return;
        }
        b.ways[1] = b.ways[0];
        b.ways[0] = span;
    }
};

static_assert(std::is_trivially_constructible_v<ReadSpanTable> && std::is_trivially_destructible_v<ReadSpanTable>);

// Matches gpu_bind_stamp() in vk_memory.cpp (pools_gen ^ mirror_epoch ^ mirror_upload).
inline std::atomic<uint64_t> g_bind_stamp_fast{1};

// Populates *span_out with the widest contiguous read-only span [lo, hi) sharing the same pool_base
// and VkBuffer under the current bind stamp, respecting sparse residency and mirror sync state.
inline void maybe_populate_read_span(ReadSpan* span_out, const ReadSpanPoolView& p, uint64_t gpu, uint64_t off,
                                     uint64_t size, VkBuffer buf, bool sparse_resident, uint64_t stamp,
                                     bool is_mirror_on, bool is_mirror_upload, uint64_t cur_mirror_epoch) noexcept {
    if (!span_out || !size || gpu >= (1ull << 40) || buf == VK_NULL_HANDLE) return;
    if (p.lo >= p.hi || off > p.hi - p.lo || size > p.hi - p.lo - off) return;
    if (stamp != g_bind_stamp_fast.load(std::memory_order_relaxed)) return;
    if (!p.sparse) {
        if (!is_mirror_on || !is_mirror_upload || p.mstate == ReadSpanMirrorState::Refused ||
            (p.mstate == ReadSpanMirrorState::On && p.synced_epoch == cur_mirror_epoch)) {
            *span_out = {p.lo, p.hi, p.lo, buf, stamp, p.heat_ptr};
        }
        return;
    }
    if (sparse_resident && buf == p.mirror && p.mstate == ReadSpanMirrorState::On &&
        p.synced_epoch == cur_mirror_epoch && p.sparse_block != 0 && p.sparse_has_data != nullptr) {
        const size_t n = p.sparse_has_count;
        const size_t a = (size_t)std::min<uint64_t>(off / p.sparse_block, n);
        const size_t e = (size_t)std::min<uint64_t>((off + size - 1) / p.sparse_block + 1, n);
        if (a < e && e <= n && e <= p.sparse_last_bound_count) {
            for (size_t i = a; i < e; i++) {
                if (std::atomic_ref<uint8_t>(const_cast<uint8_t&>(p.sparse_has_data[i])).load(std::memory_order_acquire) == 0) {
                    return;
                }
            }
            const uint64_t span_lo = p.lo + (uint64_t)a * p.sparse_block;
            const uint64_t span_hi = std::min(p.hi, p.lo + (uint64_t)e * p.sparse_block);
            *span_out = {span_lo, span_hi, p.lo, buf, stamp, p.heat_ptr};
        }
    }
}

BufferRef gpu_buffer_bind_with_span(uint64_t gpu, uint64_t size, ReadSpan* span_out);

// Conservative [lo, hi) envelope over all entries currently in ub_updates (vk_replay.cpp).
struct UbActiveEnvelope {
    std::atomic<uint32_t> count{0};
    std::atomic<uint64_t> lo{UINT64_MAX};
    std::atomic<uint64_t> hi{0};

    inline void push(uint64_t dst, uint64_t size) noexcept {
        if (!size) return;
        const uint64_t end = (size > UINT64_MAX - dst) ? UINT64_MAX : (dst + size);
        const uint32_t c = count.load(std::memory_order_relaxed);
        if (c == 0) {
            lo.store(dst, std::memory_order_relaxed);
            hi.store(end, std::memory_order_relaxed);
        } else {
            const uint64_t cur_lo = lo.load(std::memory_order_relaxed);
            const uint64_t cur_hi = hi.load(std::memory_order_relaxed);
            if (dst < cur_lo) lo.store(dst, std::memory_order_relaxed);
            if (end > cur_hi) hi.store(end, std::memory_order_relaxed);
        }
        count.store(c == UINT32_MAX ? UINT32_MAX : (c + 1), std::memory_order_release);
    }

    inline void set(uint32_t new_count, uint64_t new_lo, uint64_t new_hi) noexcept {
        if (new_count == 0) {
            count.store(0, std::memory_order_release);
            lo.store(UINT64_MAX, std::memory_order_relaxed);
            hi.store(0, std::memory_order_relaxed);
            return;
        }
        lo.store(new_lo, std::memory_order_relaxed);
        hi.store(new_hi, std::memory_order_relaxed);
        count.store(new_count, std::memory_order_release);
    }

    [[gnu::always_inline]] inline bool may_overlap(uint64_t addr, uint64_t size) const noexcept {
        if (count.load(std::memory_order_acquire) == 0) return false;
        if (!size || size > UINT64_MAX - addr) return true;
        const uint64_t end = addr + size;
        const uint64_t cur_lo = lo.load(std::memory_order_relaxed);
        const uint64_t cur_hi = hi.load(std::memory_order_relaxed);
        return end > cur_lo && addr < cur_hi;
    }
};

inline UbActiveEnvelope g_ub_active{};

[[gnu::always_inline]] inline bool ub_active_may_overlap(uint64_t addr, uint64_t size) noexcept {
    return g_ub_active.may_overlap(addr, size);
}

} // namespace mkwvk
