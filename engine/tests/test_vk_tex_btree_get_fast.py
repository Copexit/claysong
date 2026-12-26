"""Wave 16A (RX_VK_TEX_BTREE_GET_FAST): 20,000-op fuzzing for GpuWriteHistoryBTree and GpuOwnedBTree,
TexGetMemo 64x2 / LRU / destroy_gen / raw-key tests, and 12 MUST_FAIL broken variants.

python -I tests/test_vk_tex_btree_get_fast.py [--cc clang] [--cxx clang++]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))  # (python -I leaves tests/ off sys.path)
from compiler_command import compiler_command, parse_compiler  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]

FIXTURE = r"""
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <random>
#include <utility>
#include <vector>

#include "gpu_write_history.h"
#include "tex_btree_get_fast.h"

namespace mkwvk {
struct Texture {
    uint32_t id = 0;
};
}  // namespace mkwvk

using namespace mkwvk;

#define CHECK(cond)                                                                        \
    do {                                                                                   \
        if (!(cond)) {                                                                     \
            std::fprintf(stderr, "FAIL:%d: %s\n", __LINE__, #cond);                        \
            std::exit(1);                                                                  \
        }                                                                                  \
    } while (0)

static uint64_t ref_gpu_owned_since(const std::map<uint64_t, std::pair<uint64_t, uint64_t>>& m,
                                    uint64_t gpu, uint64_t n) {
    uint64_t covered = 0, reach = gpu;
    uint64_t since = UINT64_MAX;
    auto it = m.upper_bound(gpu);
    if (it != m.begin()) --it;
    for (; it != m.end() && it->first < gpu + n; ++it) {
        const uint64_t a = std::max(it->first, gpu), b = std::min(it->second.first, gpu + n);
        if (b <= a) continue;
        since = std::min<uint64_t>(since, it->second.second);
        if (b > std::max(a, reach)) covered += b - std::max(a, reach), reach = b;
    }
    return covered >= n && since != UINT64_MAX ? std::max<uint64_t>(since, 1) : 0;
}

static void ref_gpu_owned_insert(std::map<uint64_t, std::pair<uint64_t, uint64_t>>& m,
                                 uint64_t lo, uint64_t hi, uint64_t gen) {
    if (lo >= hi) return;
    for (auto it = m.lower_bound(lo); it != m.end() && it->first < hi;)
        it = it->second.first <= hi ? m.erase(it) : std::next(it);
    m[lo] = {hi, gen};
    if (m.size() > 65536) m.erase(m.begin());
}

static void ref_gpu_owned_erase_contained(std::map<uint64_t, std::pair<uint64_t, uint64_t>>& m,
                                          uint64_t lo, uint64_t hi) {
    for (auto it = m.lower_bound(lo); it != m.end() && it->first < hi;)
        it = it->second.first <= hi ? m.erase(it) : std::next(it);
}

static void test_write_history_fuzz() {
    GpuWriteHistory ref;
    GpuWriteHistoryBTree bt;
    std::mt19937_64 rng(0x16A001ULL);

    struct Img {
        uint32_t id;
        uint64_t lo;
        uint64_t hi;
    };
    std::vector<Img> imgs;
    uint32_t next_id = 1;
    uint64_t cur_val = 1;
    uint64_t completed = 0;

    // Seed enough spans to ensure multi-leaf splits (> 300 spans) early on.
    for (int i = 0; i < 420; ++i) {
        const uint64_t lo = static_cast<uint64_t>(i) * 0x2000ULL;
        const uint64_t hi = lo + 0x1000ULL;
        const uint64_t v = (i % 5) + 1;
        ref.record(lo, hi, v);
        bt.record(lo, hi, v);
    }
    completed = 5;
    ref.complete(completed);
    bt.complete(completed);
    CHECK(bt.leaf_count() >= 4);

    for (int op = 0; op < 20000; ++op) {
        const uint64_t kind = rng() % 100;
        if (kind < 40) {
            // record (sometimes multi-leaf wide overwrite, sometimes small)
            const bool wide = (rng() % 20) == 0;
            const uint64_t lo = (rng() % 500) * 0x1000ULL;
            const uint64_t len = wide ? ((rng() % 220 + 20) * 0x1000ULL) : ((rng() % 8 + 1) * 0x1000ULL);
            const uint64_t hi = lo + len;
            const uint64_t val = cur_val + (rng() % 4);
            const uint64_t seg = rng() % 2;
            ref.record(lo, hi, val, seg);
            bt.record(lo, hi, val, seg);
        } else if (kind < 50) {
            // complete
            cur_val += (rng() % 3) + 1;
            completed += (rng() % 3) + 1;
            ref.complete(completed);
            bt.complete(completed);
        } else if (kind < 62) {
            // watch image across all 4 size classes
            const uint32_t id = next_id++;
            const uint64_t lo = (rng() % 500) * 0x1000ULL;
            static const uint64_t sizes[4] = {0x4000ULL, 0x100000ULL, 0x1000000ULL, 0x20000000ULL};
            const uint64_t hi = lo + sizes[rng() % 4];
            ref.watch(id, lo, hi);
            bt.watch(id, lo, hi);
            imgs.push_back({id, lo, hi});
        } else if (kind < 70 && !imgs.empty()) {
            // drew
            const auto& im = imgs[rng() % imgs.size()];
            const uint64_t val = cur_val + (rng() % 3);
            ref.drew(im.id, im.lo, im.hi, val);
            bt.drew(im.id, im.lo, im.hi, val);
        } else if (kind < 76 && !imgs.empty()) {
            // forget
            const size_t idx = rng() % imgs.size();
            const auto im = imgs[idx];
            ref.forget(im.id, im.lo, im.hi);
            bt.forget(im.id, im.lo, im.hi);
            imgs[idx] = imgs.back();
            imgs.pop_back();
        } else if (kind < 96) {
            // newest query (range or drawn image)
            if (!imgs.empty() && (rng() % 3) == 0) {
                const auto& im = imgs[rng() % imgs.size()];
                CHECK(bt.newest(im.lo, im.hi, im.id) == ref.newest(im.lo, im.hi, im.id));
            } else {
                const uint64_t lo = (rng() % 550) * 0x1000ULL;
                const uint64_t hi = lo + (rng() % 40 + 1) * 0x1000ULL;
                CHECK(bt.newest(lo, hi) == ref.newest(lo, hi));
            }
        } else {
            // round-trip sync_from / sync_to
            GpuWriteHistory tmp_ref;
            bt.sync_to(tmp_ref);
            GpuWriteHistoryBTree tmp_bt;
            tmp_bt.sync_from(ref);
            for (int q = 0; q < 20; ++q) {
                const uint64_t lo = (rng() % 550) * 0x1000ULL;
                const uint64_t hi = lo + (rng() % 30 + 1) * 0x1000ULL;
                CHECK(tmp_ref.newest(lo, hi) == ref.newest(lo, hi));
                CHECK(tmp_bt.newest(lo, hi) == ref.newest(lo, hi));
            }
            if ((rng() % 2) == 0) {
                bt.sync_from(ref);
            } else {
                bt.sync_to(ref);
            }
        }
    }
    // Wait: fix the segment arg in kind < 40 above: both must receive the same segment.
    // Test same-value split & coalescing & multi-leaf erase explicitly.
    {
        GpuWriteHistory r2;
        GpuWriteHistoryBTree b2;
        for (int i = 0; i < 500; ++i) {
            const uint64_t lo = static_cast<uint64_t>(i) * 0x1000ULL;
            r2.record(lo, lo + 0x800ULL, (i % 3) + 1);
            b2.record(lo, lo + 0x800ULL, (i % 3) + 1);
        }
        r2.complete(10);
        b2.complete(10);
        // Single-span split (prev.end > hi, different value)
        r2.record(0x100ULL, 0x400ULL, 11);
        b2.record(0x100ULL, 0x400ULL, 11);
        // Same-value inside single span
        r2.record(0x1100ULL, 0x1400ULL, 2);
        b2.record(0x1100ULL, 0x1400ULL, 2);
        // Multi-leaf erase & coalesce across 4+ leaf boundaries
        r2.record(0x40000ULL, 0x160000ULL, 12);
        b2.record(0x40000ULL, 0x160000ULL, 12);
        r2.complete(20);
        b2.complete(20);
        CHECK(b2.finished_size() == 215);
        for (uint64_t a = 0; a < 500 * 0x1000ULL; a += 0x400ULL) {
            CHECK(b2.newest(a, a + 0x400ULL) == r2.newest(a, a + 0x400ULL));
        }
    }
}

static void test_write_history_eviction_and_overflow() {
    GpuWriteHistory ref;
    GpuWriteHistoryBTree bt;

    // 1. max_ranges (65536) finished eviction across leaf boundaries
    const std::size_t N = GpuWriteHistoryBTree::max_ranges + 300;
    for (std::size_t i = 0; i < N; ++i) {
        const uint64_t lo = static_cast<uint64_t>(i) * 0x2000ULL;
        const uint64_t v = (i < 200) ? 100ULL : (i < 350 ? 200ULL : 50ULL);
        ref.record(lo, lo + 0x1000ULL, v);
        bt.record(lo, lo + 0x1000ULL, v);
        if ((i % 4096) == 4095) {
            ref.complete(300);
            bt.complete(300);
        }
    }
    ref.complete(300);
    bt.complete(300);
    CHECK(bt.finished_size() == GpuWriteHistoryBTree::max_ranges);
    // Check floor bumped to 200 (since 300 items were evicted: first 200 had v=100, next 100 had v=200)
    CHECK(bt.newest(0x100000000ULL, 0x100001000ULL) == ref.newest(0x100000000ULL, 0x100001000ULL));
    CHECK(bt.newest(0x100000000ULL, 0x100001000ULL) == 200ULL);
    // Check sync_from / sync_to preserves finished_floor
    GpuWriteHistory ref_copy;
    bt.sync_to(ref_copy);
    CHECK(ref_copy.newest(0x100000000ULL, 0x100001000ULL) == 200ULL);
    GpuWriteHistoryBTree bt_copy;
    bt_copy.sync_from(ref_copy);
    CHECK(bt_copy.newest(0x100000000ULL, 0x100001000ULL) == 200ULL);

    // 2. pending_ranges == max_ranges overflow tracking
    GpuWriteHistory oref;
    GpuWriteHistoryBTree obt;
    for (std::size_t i = 0; i < GpuWriteHistoryBTree::max_ranges + 50; ++i) {
        const uint64_t lo = static_cast<uint64_t>(i) * 0x2000ULL;
        const uint64_t val = (i < GpuWriteHistoryBTree::max_ranges) ? 10ULL : (15ULL + (i - GpuWriteHistoryBTree::max_ranges));
        oref.record(lo, lo + 0x1000ULL, val);
        obt.record(lo, lo + 0x1000ULL, val);
    }
    oref.complete(25);
    obt.complete(25);
    CHECK(obt.newest(0xFFFFFFFF0000ULL, 0xFFFFFFFF1000ULL) == oref.newest(0xFFFFFFFF0000ULL, 0xFFFFFFFF1000ULL));
    CHECK(obt.newest(0xFFFFFFFF0000ULL, 0xFFFFFFFF1000ULL) == 25ULL);
    oref.complete(100);
    obt.complete(100);
    CHECK(obt.newest(0xFFFFFFFF0000ULL, 0xFFFFFFFF1000ULL) == oref.newest(0xFFFFFFFF0000ULL, 0xFFFFFFFF1000ULL));
}

static void test_gpu_owned_fuzz() {
    std::map<uint64_t, std::pair<uint64_t, uint64_t>> ref;
    GpuOwnedBTree bt;
    std::mt19937_64 rng(0x16A002ULL);

    // Seed > 350 entries to force multi-leaf splits
    for (int i = 0; i < 360; ++i) {
        const uint64_t lo = static_cast<uint64_t>(i) * 0x2000ULL;
        const uint64_t hi = lo + 0x1000ULL;
        ref_gpu_owned_insert(ref, lo, hi, 1);
        bt.insert(lo, hi, 1);
    }
    CHECK(bt.leaf_count() >= 3);

    uint64_t gen = 2;
    for (int op = 0; op < 20000; ++op) {
        const uint64_t kind = rng() % 100;
        if (kind < 40) {
            // Insert (including repeated MRU updates, same-lo overwrites, wide multi-leaf erases)
            const bool repeat = (rng() % 3) == 0;
            const uint64_t lo = repeat ? ((rng() % 20) * 0x2000ULL) : ((rng() % 400) * 0x1000ULL);
            const uint64_t hi = repeat ? (lo + 0x1000ULL) : (lo + ((rng() % 64) + 1) * 0x1000ULL);
            ++gen;
            ref_gpu_owned_insert(ref, lo, hi, gen);
            bt.insert(lo, hi, gen);
            CHECK(bt.size() == ref.size());
        } else if (kind < 50) {
            // erase_contained
            const uint64_t lo = (rng() % 400) * 0x1000ULL;
            const uint64_t hi = lo + ((rng() % 80) + 1) * 0x1000ULL;
            ref_gpu_owned_erase_contained(ref, lo, hi);
            bt.erase_contained(lo, hi);
            CHECK(bt.size() == ref.size());
        } else if (kind < 65) {
            // has_exact
            const uint64_t lo = (rng() % 400) * 0x1000ULL;
            const uint64_t hi = lo + ((rng() % 4) + 1) * 0x1000ULL;
            auto it = ref.find(lo);
            const bool expected = (it != ref.end() && it->second.first == hi);
            CHECK(bt.has_exact(lo, hi) == expected);
        } else if (kind < 95) {
            // owned_since
            const uint64_t gpu = (rng() % 420) * 0x1000ULL;
            const uint64_t n = (rng() % 12 + 1) * 0x1000ULL;
            CHECK(bt.owned_since(gpu, n) == ref_gpu_owned_since(ref, gpu, n));
        } else {
            // round-trip sync_from / sync_to
            std::map<uint64_t, std::pair<uint64_t, uint64_t>> tmp_ref;
            bt.sync_to(tmp_ref);
            CHECK(tmp_ref == ref);
            GpuOwnedBTree tmp_bt;
            tmp_bt.sync_from(ref);
            CHECK(tmp_bt.size() == ref.size());
            if ((rng() % 2) == 0) bt.sync_from(ref);
            else bt.sync_to(ref);
        }
    }

    // Test max_entries (65536) front eviction + MRU coherence after eviction
    std::map<uint64_t, std::pair<uint64_t, uint64_t>> eref;
    GpuOwnedBTree ebt;
    for (std::size_t i = 0; i < GpuOwnedBTree::max_entries + 200; ++i) {
        const uint64_t lo = static_cast<uint64_t>(i) * 0x2000ULL;
        const uint64_t hi = lo + 0x1000ULL;
        ref_gpu_owned_insert(eref, lo, hi, i + 1);
        ebt.insert(lo, hi, i + 1);
    }
    CHECK(ebt.size() == GpuOwnedBTree::max_entries);
    std::map<uint64_t, std::pair<uint64_t, uint64_t>> synced;
    ebt.sync_to(synced);
    CHECK(synced == eref);
    // Oldest 200 must be evicted, newest kept
    CHECK(!ebt.has_exact(0, 0x1000ULL));
    CHECK(ebt.has_exact(200ULL * 0x2000ULL, 200ULL * 0x2000ULL + 0x1000ULL));
}

template <class M>
static void test_tex_get_memo() {
    M memo{};
    Texture t1{1}, t2{2}, t3{3};

    TexGetKey k1{0x100000ULL, 256, 256, 1, 1, 0, 0x25, 1, 1, 4, 0, 0};
    uint64_t dgen = 1;

    // Miss on empty
    CHECK(memo.lookup(k1, dgen) == nullptr);
    memo.store(k1, &t1, dgen);
    CHECK(memo.lookup(k1, dgen) == &t1);

    // destroy_gen invalidation
    ++dgen;
    CHECK(memo.lookup(k1, dgen) == nullptr);
    memo.store(k1, &t2, dgen);
    CHECK(memo.lookup(k1, dgen) == &t2);

    // Raw-key disambiguation across EVERY field
    for (int f = 0; f < 12; ++f) {
        TexGetKey other = k1;
        switch (f) {
        case 0: other.gpu += 0x1000; break;
        case 1: other.width += 1; break;
        case 2: other.height += 1; break;
        case 3: other.depth += 1; break;
        case 4: other.levels += 1; break;
        case 5: other.stride += 64; break;
        case 6: other.format += 1; break;
        case 7: other.target += 1; break;
        case 8: other.samples += 1; break;
        case 9: other.tile_h += 1; break;
        case 10: other.tile_d += 1; break;
        case 11: other.is_linear = 1; break;
        }
        CHECK(memo.lookup(other, dgen) == nullptr);
    }
    // Linear align distinction (0x10 -> is_linear=1 vs 0x40 -> is_linear=2)
    TexGetKey kl1{0x200000ULL, 128, 128, 1, 1, 0, 0x25, 1, 1, 0, 0, 1};
    TexGetKey kl2 = kl1;
    kl2.is_linear = 2;
    memo.store(kl1, &t1, dgen);
    CHECK(memo.lookup(kl1, dgen) == &t1);
    CHECK(memo.lookup(kl2, dgen) == nullptr);

    // 2-way LRU eviction within the same set:
    // Find 3 distinct keys that map to the same set as k1.
    const std::size_t target_set = M::set_of(k1);
    std::vector<TexGetKey> same_set;
    for (uint64_t g = 0x300000ULL; same_set.size() < 3; g += 0x1000ULL) {
        TexGetKey cand = k1;
        cand.gpu = g;
        if (M::set_of(cand) == target_set) same_set.push_back(cand);
    }
    memo = M{};
    memo.store(same_set[0], &t1, dgen);
    memo.store(same_set[1], &t2, dgen);
    // Touch same_set[0] so it becomes MRU and same_set[1] becomes LRU
    CHECK(memo.lookup(same_set[0], dgen) == &t1);
    // Storing same_set[2] MUST evict same_set[1] (LRU) and keep same_set[0] (MRU)!
    memo.store(same_set[2], &t3, dgen);
    CHECK(memo.lookup(same_set[0], dgen) == &t1);
    CHECK(memo.lookup(same_set[2], dgen) == &t3);
    CHECK(memo.lookup(same_set[1], dgen) == nullptr);
    memo.invalidate_ptr(&t1);
    CHECK(memo.lookup(same_set[0], dgen) == nullptr);
    CHECK(memo.lookup(same_set[2], dgen) == &t3);
}

int main() {
    test_write_history_fuzz();
    test_write_history_eviction_and_overflow();
    test_gpu_owned_fuzz();
    test_tex_get_memo<TexGetMemo>();
    test_tex_get_memo<TexGetMemoWide>();
    std::printf("PASS: GpuWriteHistoryBTree (20k fuzz + eviction + overflow), GpuOwnedBTree (20k fuzz + MRU + eviction), TexGetMemo (64x2) and TexGetMemoWide (512x2): LRU + destroy_gen + raw keys + invalidate_ptr\n");
    return 0;
}
"""

MUST_FAIL_VARIANTS = [
    ("MUST_FAIL_NO_SPLIT_MIN_LO",
     "std::memcpy(right.items, lf.items + kLeafHalf, kLeafHalf * sizeof(FinishedSpan));\n            right.min_lo = right.items[0].lo;",
     "std::memcpy(right.items, lf.items + kLeafHalf, kLeafHalf * sizeof(FinishedSpan));\n            right.min_lo = 0;"),
    ("MUST_FAIL_NO_PREV_SPLIT",
     "if (p.end > hi) {\n                if (p.value == value) return;",
     "if (false && p.end > hi) {\n                if (p.value == value) return;"),
    ("MUST_FAIL_BAD_CLIP_RIGHT",
     "lf.items[j].lo = hi;",
     "lf.items[j].lo = lo;"),
    ("MUST_FAIL_WRONG_TRIM_FLOOR",
     "            if (excess >= front.count) {\n"
     "                for (uint16_t i = 0; i < front.count; ++i)\n"
     "                    finished_floor = std::max(finished_floor, front.items[i].value);\n"
     "                total_finished -= front.count;\n"
     "                leaves.erase(leaves.begin());\n"
     "            } else {\n"
     "                const uint16_t drop = static_cast<uint16_t>(excess);\n"
     "                for (uint16_t i = 0; i < drop; ++i)\n"
     "                    finished_floor = std::max(finished_floor, front.items[i].value);",
     "            if (excess >= front.count) {\n"
     "                total_finished -= front.count;\n"
     "                leaves.erase(leaves.begin());\n"
     "            } else {\n"
     "                const uint16_t drop = static_cast<uint16_t>(excess);"),
    ("MUST_FAIL_MULTI_LEAF_ERASE_SKIP",
     "while (end_li < leaves.size() && leaves[end_li].items[leaves[end_li].count - 1].end <= hi) {",
     "while (false && end_li < leaves.size() && leaves[end_li].items[leaves[end_li].count - 1].end <= hi) {"),
    ("MUST_FAIL_OWNED_MRU_STALE",
     "if (m.struct_gen == struct_gen && m.lo == lo && m.hi == hi) {\n                leaves[m.leaf_idx].items[m.item_idx].gen = gen;",
     "if (m.lo == lo && m.hi == hi) {\n                leaves[m.leaf_idx].items[m.item_idx].gen = gen;"),
    ("MUST_FAIL_OWNED_ERASE_NO_HI_CHECK",
     "if (lf.items[j].hi > hi) lf.items[write_j++] = lf.items[j];",
     "/* keep omitted */"),
    ("MUST_FAIL_OWNED_EVICT_SKIP",
     "while (total_entries > max_entries) {",
     "while (false && total_entries > max_entries) {"),
    ("MUST_FAIL_MEMO_IGNORE_DESTROY_GEN",
     "if (slot.tex && slot.destroy_gen == cur_destroy_gen && slot.key == k)",
     "if (slot.tex && slot.key == k)"),
    ("MUST_FAIL_MEMO_NO_LINEAR_ALIGN_KEY",
     "a.tile_d == b.tile_d && a.is_linear == b.is_linear;",
     "a.tile_d == b.tile_d;"),
    ("MUST_FAIL_MEMO_LRU_WRONG_VICTIM",
     "std::size_t victim = ((mru_bits >> s) & 1ull) ? 0 : 1;",
     "std::size_t victim = 0;"),
    ("MUST_FAIL_BRIDGE_NO_FLOOR",
     "dst.finished_floor = src.*FinishedFloorPtr;",
     "dst.finished_floor = 0;"),
]


def check_wiring():
    tex = (ROOT / "gpu/vk/vk_texture.cpp").read_text(encoding="utf-8")
    main_cpp = (ROOT / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8")
    for token in (
        "RX_VK_TEX_BTREE_GET_FAST",
        "GpuWriteHistoryBTree",
        "GpuOwnedBTree",
        "TexGetMemo",
        "texture_touch_quick_inline",
        "DeadSpan",
        "gone_vec",
        "texture_btree_fast_close",
    ):
        assert token in tex, f"Missing {token} in vk_texture.cpp"
    assert "texture_btree_fast_close();" in main_cpp, "Missing texture_btree_fast_close() in vk_main.cpp"


def _has_executable(tok):
    return bool(tok) and (os.path.isfile(tok) or shutil.which(tok) is not None)


def _map_cc_to_cxx(cc_tok):
    p = Path(cc_tok)
    stem = p.stem.lower()
    mapped = {"clang": "clang++", "gcc": "g++", "cc": "c++"}.get(stem)
    if not mapped:
        if stem.endswith("-clang") or stem.endswith("clang"):
            mapped = p.stem + "++"
        elif stem.endswith("-gcc"):
            mapped = p.stem[:-3] + "g++"
        else:
            return cc_tok
    if p.parent != Path("."):
        cand = str(p.with_name(mapped + p.suffix))
        if _has_executable(cand):
            return cand
    return mapped


def resolve_cxx(cc_arg, cxx_arg):
    if cxx_arg:
        cmd = parse_compiler(cxx_arg)
        if not cmd or not _has_executable(cmd[0]):
            raise SystemExit(f"FAIL: C++ compiler not found: {cxx_arg}")
        return cmd
    if cc_arg:
        cmd = parse_compiler(cc_arg)
        if not cmd:
            raise SystemExit(f"FAIL: C compiler not found: {cc_arg}")
        cmd[0] = _map_cc_to_cxx(cmd[0])
        if not _has_executable(cmd[0]):
            raise SystemExit(f"FAIL: C++ compiler not found for --cc {cc_arg}: {cmd[0]}")
        return cmd
    cmd = compiler_command("CXX", "c++", "g++", "clang++")
    if not cmd or not cmd[0] or not _has_executable(cmd[0]):
        configured = os.environ.get("CXX", "").strip()
        if configured:
            raise SystemExit(f"FAIL: CXX compiler not found: {configured}")
        raise SystemExit("FAIL: no C++ compiler found")
    return cmd


def _run_env(cxx_cmd):
    env = os.environ.copy()
    extra_paths = []
    for tok in cxx_cmd:
        if tok and not tok.startswith("-"):
            resolved = shutil.which(tok) or tok
            if os.path.exists(resolved):
                extra_paths.append(str(Path(resolved).resolve().parent))
    if extra_paths:
        env["PATH"] = os.pathsep.join(extra_paths) + os.pathsep + env.get("PATH", "")
    return env


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--cc", default="")
    p.add_argument("--cxx", default="")
    args = p.parse_args()
    check_wiring()
    cxx_cmd = resolve_cxx(args.cc, args.cxx)
    run_env = _run_env(cxx_cmd)

    header_src = (ROOT / "gpu/vk/tex_btree_get_fast.h").read_text(encoding="utf-8")
    gwh_src = (ROOT / "gpu/vk/gpu_write_history.h").read_text(encoding="utf-8")

    with tempfile.TemporaryDirectory(prefix="tex-btree-fast-") as tmp_dir:
        tmp = Path(tmp_dir)
        (tmp / "gpu_write_history.h").write_text(gwh_src, encoding="utf-8")
        (tmp / "tex_btree_get_fast.h").write_text(header_src, encoding="utf-8")
        (tmp / "fixture.cpp").write_text(FIXTURE, encoding="utf-8")

        exe = tmp / ("fixture.exe" if os.name == "nt" else "fixture")
        r = subprocess.run([*cxx_cmd, "-std=c++20", "-O2", "-Wall", "-Wextra", "-Werror",
                            "-I", str(tmp), str(tmp / "fixture.cpp"), "-o", str(exe)],
                           capture_output=True, text=True)
        if r.returncode:
            raise SystemExit(f"FAIL: fixture compile failed:\n{r.stdout}{r.stderr}")
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=120, env=run_env)
        print(r.stdout.strip())
        if r.returncode:
            raise SystemExit(f"FAIL: fixture run failed:\n{r.stdout}{r.stderr}")

        for i, (name, old, new) in enumerate(MUST_FAIL_VARIANTS):
            if header_src.count(old) != 1:
                raise SystemExit(f"FAIL: {name} target not unique in tex_btree_get_fast.h: {old!r}")
            vdir = tmp / f"v{i}"
            vdir.mkdir()
            (vdir / "gpu_write_history.h").write_text(gwh_src, encoding="utf-8")
            (vdir / "tex_btree_get_fast.h").write_text(header_src.replace(old, new), encoding="utf-8")
            (vdir / "fixture.cpp").write_text(FIXTURE, encoding="utf-8")
            vexe = vdir / ("fixture.exe" if os.name == "nt" else "fixture")
            cr = subprocess.run([*cxx_cmd, "-std=c++20", "-O2", "-Wall", "-Wextra", "-Wno-unused-variable",
                                 "-Wno-unused-but-set-variable", "-I", str(vdir),
                                 str(vdir / "fixture.cpp"), "-o", str(vexe)],
                                capture_output=True, text=True)
            if cr.returncode != 0:
                raise SystemExit(f"FAIL: {name} failed to compile:\n{cr.stdout}{cr.stderr}")
            rr = subprocess.run([str(vexe)], capture_output=True, text=True, timeout=120, env=run_env)
            if rr.returncode == 0:
                raise SystemExit(f"FAIL: {name} unexpectedly passed!")
            print(f"{name}: caught ({rr.stderr.strip().splitlines()[0]})")


if __name__ == "__main__":
    main()
