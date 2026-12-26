// (claysong) Fast O(1) page-word bitset hash + 1024-bit Bloom filter for cpu_words and write-back helpers
// (gpu/vk/vk_memory.cpp, RX_VK_WB_CPU_WORDS_FAST).
#pragma once

#include <algorithm>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <vector>

#ifndef CLAYSONG_ENV_H
#include "compat/claysong_env.h"
#endif

namespace mkwvk::wb_cpu_words_fast {

enum Mode { kOff = 0, kOn = 1, kCheck = 2 };

// Parse RX_VK_WB_CPU_WORDS_FAST: nullptr/empty -> kOn (1); "2" or "check" (trimmed, any case) -> kCheck (2);
// env_value_off ("0", "false", "off", "no", trimmed, any case) -> kOff (0); any other value -> kOn (1).
inline int parse_mode_value(const char* e) {
    if (!e || !*e) return kOn;
    const char* a = e;
    while (*a == ' ' || *a == '\t') a++;
    const char* b = a;
    while (*b) b++;
    while (b > a && (b[-1] == ' ' || b[-1] == '\t' || b[-1] == '\r' || b[-1] == '\n')) b--;
    if (a == b) return kOn;
    if ((size_t)(b - a) == 1 && a[0] == '2') return kCheck;
    if ((size_t)(b - a) == 5) {
        static constexpr char kCheckWord[] = "check";
        bool is_check = true;
        for (size_t i = 0; i < 5; i++) {
            if ((unsigned char)(a[i] | 0x20) != (unsigned char)kCheckWord[i]) {
                is_check = false;
                break;
            }
        }
        if (is_check) return kCheck;
    }
    return env_value_off(e) ? kOff : kOn;
}

struct Stats {
    std::atomic<uint64_t> checks{0};
    std::atomic<uint64_t> fast_rejects{0};
    std::atomic<uint64_t> cuts{0};
    std::atomic<uint64_t> sparse_skips{0};
    std::atomic<uint64_t> addr_hits{0};
    std::atomic<uint64_t> mismatches{0};
};

// 2-level page-word bitset hash table + 1024-bit page Bloom filter.
// Keys are 4 KB page numbers (addr >> 12); each slot holds 512 8-byte word bits (8 x uint64_t).
struct CpuWordsPageSet {
    static constexpr size_t kInitCap = 1024;
    static constexpr size_t kMaxWords = 65536;
    static constexpr uint64_t kEmptyPage = UINT64_MAX;

    struct Slot {
        uint64_t page = kEmptyPage;
        uint64_t bits[8]{};
    };

    std::vector<Slot> slots;
    std::vector<uint32_t> active_slots;
    uint64_t bloom[16]{};
    uint64_t min_page = UINT64_MAX;
    uint64_t max_page = 0;
    size_t used = 0;
    size_t total_words = 0;

    static uint64_t hash_page(uint64_t pg) noexcept {
        uint64_t h = pg * 0x9e3779b97f4a7c15ull;
        h ^= h >> 30;
        h *= 0xbf58476d1ce4e5b9ull;
        h ^= h >> 27;
        return h;
    }

    static uint32_t bloom_bit1(uint64_t pg) noexcept {
        return (uint32_t)((pg ^ (pg >> 10)) & 1023u);
    }

    static uint32_t bloom_bit2(uint64_t pg) noexcept {
        return (uint32_t)((hash_page(pg) >> 10) & 1023u);
    }

    void bloom_add(uint64_t pg) noexcept {
        const uint32_t b1 = bloom_bit1(pg);
        const uint32_t b2 = bloom_bit2(pg);
        bloom[b1 >> 6] |= 1ull << (b1 & 63u);
        bloom[b2 >> 6] |= 1ull << (b2 & 63u);
    }

    bool bloom_has(uint64_t pg) const noexcept {
        const uint32_t b1 = bloom_bit1(pg);
        const uint32_t b2 = bloom_bit2(pg);
        return ((bloom[b1 >> 6] >> (b1 & 63u)) & 1ull) &&
               ((bloom[b2 >> 6] >> (b2 & 63u)) & 1ull);
    }

    void clear() {
        if (used) {
            if (active_slots.size() * 8u < slots.size()) {
                for (uint32_t idx : active_slots) slots[idx].page = kEmptyPage;
            } else {
                for (Slot& s : slots) s.page = kEmptyPage;
            }
        }
        active_slots.clear();
        std::memset(bloom, 0, sizeof(bloom));
        min_page = UINT64_MAX;
        max_page = 0;
        used = 0;
        total_words = 0;
    }

    void rehash(size_t new_cap) {
        std::vector<Slot> next(new_cap);
        active_slots.clear();
        const size_t mask = new_cap - 1;
        for (const Slot& old : slots) {
            if (old.page == kEmptyPage) continue;
            size_t idx = (size_t)hash_page(old.page) & mask;
            while (next[idx].page != kEmptyPage) idx = (idx + 1) & mask;
            next[idx] = old;
            active_slots.push_back((uint32_t)idx);
        }
        slots.swap(next);
    }

    const Slot* find_slot(uint64_t pg) const noexcept {
        if (slots.empty()) return nullptr;
        const size_t mask = slots.size() - 1;
        size_t idx = (size_t)hash_page(pg) & mask;
        for (;;) {
            const Slot& s = slots[idx];
            if (s.page == pg) return &s;
            if (s.page == kEmptyPage) return nullptr;
            idx = (idx + 1) & mask;
        }
    }

    Slot* get_or_insert_slot(uint64_t pg) {
        if (slots.empty()) rehash(kInitCap);
        else if ((used + 1) * 10 >= slots.size() * 7) rehash(slots.size() * 2);
        const size_t mask = slots.size() - 1;
        size_t idx = (size_t)hash_page(pg) & mask;
        for (;;) {
            Slot& s = slots[idx];
            if (s.page == pg) return &s;
            if (s.page == kEmptyPage) {
                s.page = pg;
                std::memset(s.bits, 0, sizeof(s.bits));
                used++;
                active_slots.push_back((uint32_t)idx);
                bloom_add(pg);
                if (pg < min_page) min_page = pg;
                if (pg > max_page) max_page = pg;
                return &s;
            }
            idx = (idx + 1) & mask;
        }
    }

    void insert_range_raw(uint64_t guest, uint64_t size) {
        const uint64_t first = guest & ~7ull;
        const uint64_t end = guest + size;
        if (first >= end) return;
        const uint64_t last_word = (end - 1ull) & ~7ull;
        if (first == last_word) {
            const uint64_t pg = first >> 12;
            if (pg == kEmptyPage) return;
            const uint32_t w = (uint32_t)((first >> 3) & 511u);
            Slot* s = get_or_insert_slot(pg);
            const uint64_t bit = 1ull << (w & 63u);
            uint64_t& qw = s->bits[w >> 6];
            if (!(qw & bit)) {
                qw |= bit;
                total_words++;
            }
            return;
        }
        const uint64_t first_pg = first >> 12;
        const uint64_t last_pg = last_word >> 12;
        for (uint64_t pg = first_pg; ; pg++) {
            if (pg != kEmptyPage) {
                Slot* s = get_or_insert_slot(pg);
                const uint32_t w_lo = (pg == first_pg) ? (uint32_t)((first >> 3) & 511u) : 0u;
                const uint32_t w_hi = (pg == last_pg) ? (uint32_t)((last_word >> 3) & 511u) : 511u;
                const uint32_t q_lo = w_lo >> 6;
                const uint32_t q_hi = w_hi >> 6;
                for (uint32_t q = q_lo; q <= q_hi; q++) {
                    const uint32_t b_lo = (q == q_lo) ? (w_lo & 63u) : 0u;
                    const uint32_t b_hi = (q == q_hi) ? (w_hi & 63u) : 63u;
                    const uint64_t hi_mask = (b_hi == 63u) ? ~0ull : ((1ull << (b_hi + 1u)) - 1ull);
                    const uint64_t lo_mask = ~0ull << b_lo;
                    const uint64_t mask = hi_mask & lo_mask;
                    const uint64_t added = mask & ~s->bits[q];
                    if (added) {
                        s->bits[q] |= mask;
                        total_words += (size_t)__builtin_popcountll(added);
                    }
                }
            }
            if (pg == last_pg) break;
        }
    }

    void insert_range(uint64_t guest, uint64_t size) {
        if (total_words > kMaxWords) clear();
        insert_range_raw(guest, size);
    }

    template <class CopyT>
    void cut_runs(uint64_t pool_lo, uint64_t pool_hi, std::vector<CopyT>& runs, std::vector<CopyT>& scratch) const {
        if (total_words == 0 || runs.empty() || pool_hi <= pool_lo) return;
        if (((pool_hi - 1ull) >> 12) < min_page || (pool_lo >> 12) > max_page) return;
        bool modified = false;
        for (size_t ri = 0; ri < runs.size(); ri++) {
            const CopyT& r = runs[ri];
            uint64_t at = r.srcOffset;
            const uint64_t end = r.srcOffset + r.size;
            if (r.size == 0) continue;
            const uint64_t first = (pool_lo + at) & ~7ull;
            const uint64_t last = pool_lo + end;
            const uint64_t last_word = (last - 1ull) & ~7ull;
            const uint64_t first_pg = first >> 12;
            const uint64_t last_pg = last_word >> 12;
            const uint64_t pg_lo = std::max(first_pg, min_page);
            const uint64_t pg_hi = std::min(last_pg, max_page);
            if (pg_lo <= pg_hi) {
                for (uint64_t pg = pg_lo; ; pg++) {
                    if (bloom_has(pg)) {
                        const Slot* s = find_slot(pg);
                        if (s) {
                            const uint32_t w_lo = (pg == first_pg) ? (uint32_t)((first >> 3) & 511u) : 0u;
                            const uint32_t w_hi = (pg == last_pg) ? (uint32_t)((last_word >> 3) & 511u) : 511u;
                            const uint32_t q_lo = w_lo >> 6;
                            const uint32_t q_hi = w_hi >> 6;
                            for (uint32_t q = q_lo; q <= q_hi; q++) {
                                const uint32_t b_lo = (q == q_lo) ? (w_lo & 63u) : 0u;
                                const uint32_t b_hi = (q == q_hi) ? (w_hi & 63u) : 63u;
                                const uint64_t hi_mask = (b_hi == 63u) ? ~0ull : ((1ull << (b_hi + 1u)) - 1ull);
                                const uint64_t lo_mask = ~0ull << b_lo;
                                uint64_t mask = s->bits[q] & hi_mask & lo_mask;
                                if (!mask) continue;
                                if (!modified) {
                                    modified = true;
                                    scratch.clear();
                                    scratch.insert(scratch.end(), runs.begin(), runs.begin() + (ptrdiff_t)ri);
                                }
                                do {
                                    const uint32_t b = (uint32_t)__builtin_ctzll(mask);
                                    mask &= mask - 1ull;
                                    const uint64_t w_guest = (pg << 12) + ((uint64_t)(q * 64u + b) * 8ull);
                                    if (w_guest > pool_lo + at) {
                                        const uint64_t w_off = w_guest - pool_lo;
                                        scratch.push_back(CopyT{at, at, w_off - at});
                                        at = w_off + 8ull;
                                    } else {
                                        const uint64_t next_guest = w_guest + 8ull;
                                        if (next_guest > pool_lo + at) at = next_guest - pool_lo;
                                    }
                                } while (mask);
                            }
                        }
                    }
                    if (pg == pg_hi) break;
                }
            }
            if (modified && end > at) scratch.push_back(CopyT{at, at, end - at});
        }
        if (modified) runs.swap(scratch);
    }

    template <class Func>
    void for_each_word(Func&& fn) const {
        for (uint32_t idx : active_slots) {
            const Slot& s = slots[idx];
            if (s.page == kEmptyPage) continue;
            const uint64_t base = s.page << 12;
            for (uint32_t q = 0; q < 8; q++) {
                uint64_t m = s.bits[q];
                while (m) {
                    const uint32_t b = (uint32_t)__builtin_ctzll(m);
                    m &= m - 1ull;
                    fn(base + ((uint64_t)(q * 64u + b) * 8ull));
                }
            }
        }
    }
};

template <class CopyT, class HasFn>
bool sparse_all_present(const std::vector<CopyT>& runs, uint64_t block_size, HasFn&& has) {
    if (!block_size) return false;
    for (const CopyT& r : runs) {
        if (r.size == 0) continue;
        const uint64_t b_lo = r.srcOffset / block_size;
        const uint64_t b_hi = (r.srcOffset + r.size - 1ull) / block_size;
        for (uint64_t b = b_lo; b <= b_hi; b++) {
            if (!has(b * block_size)) return false;
        }
    }
    return true;
}

} // namespace mkwvk::wb_cpu_words_fast
