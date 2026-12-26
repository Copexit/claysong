"""RX_VK_WB_CPU_WORDS_FAST (gpu/vk/wb_cpu_words_fast.h): O(1) page-word bitset hash + Bloom filter; no GPU or game data.

Compiles gpu/vk/wb_cpu_words_fast.h and gpu/vk/sparse_mirror.h verbatim against a reference model matching
vk_memory.cpp's baseline cpu_words + cut_cpu_words + sparse_mirror::clip, tests single-word, unaligned-start runs,
multi-page spans, >65536 reset parity, min/max/Bloom fast rejects, rehash across >1024 pages, 0 <-> 1 <-> 2 mode
transitions, sparse_all_present, source wiring, and 10 MUST_FAIL broken variants.

    python -I -B tests/test_vk_wb_cpu_words_fast.py [--cxx clang++]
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

MUST_FAIL = (
    "skip_unaligned_first",
    "wrong_reset_threshold",
    "skip_clear_slots",
    "wrong_min_page_bound",
    "wrong_max_page_bound",
    "wrong_bloom_bit",
    "wrong_qword_offset",
    "wrong_hi_mask",
    "skip_run_tail",
    "sparse_off_by_one",
    "ignore_numeric_check_mode",
)

HARNESS = r"""
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

#include "wb_cpu_words_fast.h"
#include "sparse_mirror.h"

namespace {

struct Copy {
    uint64_t srcOffset, dstOffset, size;
    bool operator==(const Copy& o) const {
        return srcOffset == o.srcOffset && dstOffset == o.dstOffset && size == o.size;
    }
};

struct BaselineModel {
    std::vector<uint64_t> cpu_words, cpu_words_recent, cpu_words_new;

    static void sorted_merge(std::vector<uint64_t>& into, const uint64_t* b, const uint64_t* e) {
        const size_t mid = into.size();
        into.insert(into.end(), b, e);
        std::inplace_merge(into.begin(), into.begin() + (ptrdiff_t)mid, into.end());
    }

    void merge() {
        if (cpu_words_new.empty()) return;
        std::sort(cpu_words_new.begin(), cpu_words_new.end());
        cpu_words_new.erase(std::unique(cpu_words_new.begin(), cpu_words_new.end()), cpu_words_new.end());
        size_t fresh = 0;
        for (const uint64_t w : cpu_words_new)
            if (!std::binary_search(cpu_words.begin(), cpu_words.end(), w) &&
                !std::binary_search(cpu_words_recent.begin(), cpu_words_recent.end(), w))
                cpu_words_new[fresh++] = w;
        if (fresh) sorted_merge(cpu_words_recent, cpu_words_new.data(), cpu_words_new.data() + fresh);
        if (cpu_words_recent.size() > std::max<size_t>(4096, cpu_words.size() / 8)) {
            sorted_merge(cpu_words, cpu_words_recent.data(), cpu_words_recent.data() + cpu_words_recent.size());
            cpu_words_recent.clear();
        }
        cpu_words_new.clear();
    }

    void insert_range(uint64_t guest, uint64_t size) {
        if (cpu_words.size() + cpu_words_recent.size() + cpu_words_new.size() > 65536) {
            merge();
            if (cpu_words.size() + cpu_words_recent.size() > 65536) cpu_words.clear(), cpu_words_recent.clear();
        }
        for (uint64_t a = guest & ~7ull; a < guest + size; a += 8) cpu_words_new.push_back(a);
    }

    void cut_runs(uint64_t pool_lo, uint64_t /*pool_hi*/, std::vector<Copy>& runs) {
        merge();
        if (cpu_words.empty() && cpu_words_recent.empty()) return;
        std::vector<Copy> out;
        for (const Copy& r : runs) {
            uint64_t at = r.srcOffset;
            const uint64_t end = r.srcOffset + r.size;
            const uint64_t first = (pool_lo + at) & ~7ull, last = pool_lo + end;
            auto a = std::lower_bound(cpu_words.begin(), cpu_words.end(), first);
            auto b = std::lower_bound(cpu_words_recent.begin(), cpu_words_recent.end(), first);
            for (;;) {
                const bool in_a = a != cpu_words.end() && *a < last, in_b = b != cpu_words_recent.end() && *b < last;
                if (!in_a && !in_b) break;
                const uint64_t w = (in_a && (!in_b || *a < *b) ? *a++ : *b++) - pool_lo;
                if (w > at) out.push_back({at, at, w - at});
                at = std::max(at, w + 8);
            }
            if (end > at) out.push_back({at, at, end - at});
        }
        runs.swap(out);
    }
};

static int g_fail = 0;
#define CHECK(cond) do { if (!(cond)) { std::printf("FAIL(%d): %s\n", __LINE__, #cond); g_fail++; } } while (0)

static void verify_cut(BaselineModel& base, mkwvk::wb_cpu_words_fast::CpuWordsPageSet& fast,
                       uint64_t pool_lo, uint64_t pool_hi, const std::vector<Copy>& input) {
    std::vector<Copy> b_runs = input, f_runs = input, scratch;
    base.cut_runs(pool_lo, pool_hi, b_runs);
    fast.cut_runs(pool_lo, pool_hi, f_runs, scratch);
    CHECK(b_runs == f_runs);
}

static uint64_t xorshift64(uint64_t& s) {
    s ^= s << 13;
    s ^= s >> 7;
    s ^= s << 17;
    return s;
}

} // namespace

int main() {
    using namespace mkwvk::wb_cpu_words_fast;

    // 1. Single-word, unaligned-start runs inside owned words, multi-qword & multi-page spans
    {
        BaselineModel base;
        CpuWordsPageSet fast;
        const uint64_t pool_lo = 0x10000000ull;
        const uint64_t pool_hi = 0x10020000ull;

        base.insert_range(pool_lo + 0x00, 8);
        fast.insert_range(pool_lo + 0x00, 8);

        // Run starts mid-word inside owned [0x00, 0x08) and extends past it
        verify_cut(base, fast, pool_lo, pool_hi, {{0x04, 0x04, 0x20}});
        // Run completely inside owned word
        verify_cut(base, fast, pool_lo, pool_hi, {{0x02, 0x02, 4}});

        // Word at bit 63 (offset 63*8 = 0x1f8), bit 64 (0x200), bit 511 (0xff8) and crossing page boundary
        base.insert_range(pool_lo + 0x1f8, 16);
        fast.insert_range(pool_lo + 0x1f8, 16);
        base.insert_range(pool_lo + 0xff0, 32);
        fast.insert_range(pool_lo + 0xff0, 32);
        verify_cut(base, fast, pool_lo, pool_hi, {{0x00, 0x00, 0x2000}, {0x3000, 0x3000, 0x1000}});

        // Exact min_page and max_page boundary hits (must NOT be rejected)
        verify_cut(base, fast, pool_lo, pool_lo + 0x1000, {{0x00, 0x00, 0x1000}});
        verify_cut(base, fast, pool_lo + 0x1000, pool_hi, {{0x00, 0x00, 0x1000}});

        // Completely outside min_page / max_page and Bloom misses
        verify_cut(base, fast, 0x08000000ull, 0x08010000ull, {{0x00, 0x00, 0x4000}});
        verify_cut(base, fast, 0x20000000ull, 0x20010000ull, {{0x00, 0x00, 0x4000}});
        verify_cut(base, fast, pool_lo + 0x5000, pool_lo + 0x9000, {{0x00, 0x00, 0x4000}});
    }

    // 2. > 65536 reset boundary parity + rehash over > 1024 distinct pages
    {
        BaselineModel base;
        CpuWordsPageSet fast;
        // Insert 65536 unique words across 2048 distinct pages (32 words per page -> forces rehash 1024 -> 2048 -> 4096)
        for (uint64_t pg = 0; pg < 2048; pg++) {
            const uint64_t g = 0x40000000ull + (pg << 12);
            for (uint64_t w = 0; w < 32; w++) {
                base.insert_range(g + w * 8, 8);
                fast.insert_range(g + w * 8, 8);
            }
        }
        CHECK(fast.total_words == 65536);
        CHECK(fast.slots.size() >= 2048);

        // Duplicate inserts must NOT trigger clear!
        for (int i = 0; i < 200; i++) {
            base.insert_range(0x40000000ull, 8);
            fast.insert_range(0x40000000ull, 8);
        }
        CHECK(fast.total_words == 65536);
        verify_cut(base, fast, 0x40000000ull, 0x40800000ull, {{0, 0, 0x10000}});

        // 65537th unique word: both still hold 65537 until the NEXT insert_range!
        base.insert_range(0x50000000ull, 8);
        fast.insert_range(0x50000000ull, 8);
        CHECK(fast.total_words == 65537);
        verify_cut(base, fast, 0x40000000ull, 0x40800000ull, {{0, 0, 0x200}});
        verify_cut(base, fast, 0x50000000ull, 0x50001000ull, {{0, 0, 0x100}});

        // Next insert_range clears >65536 and inserts only the new range!
        base.insert_range(0x60000000ull, 8);
        fast.insert_range(0x60000000ull, 8);
        CHECK(fast.total_words == 1);
        verify_cut(base, fast, 0x40000000ull, 0x40800000ull, {{0, 0, 0x200}});
        verify_cut(base, fast, 0x60000000ull, 0x60001000ull, {{0, 0, 0x100}});
    }

    // 3. Mode 0 <-> 1 transitions + 4,000-op randomized fuzzing against BaselineModel
    {
        BaselineModel base;
        CpuWordsPageSet fast;
        int sim_mode = 1; // 0 = baseline only, 1 = fast only, 2 = check (both)
        uint64_t rng = 0x123456789abcdef0ull;

        auto sync_to = [&](int next_mode) {
            if (sim_mode == next_mode) return;
            if (sim_mode == 0) {
                base.merge();
                fast.clear();
                for (uint64_t w : base.cpu_words) fast.insert_range_raw(w, 8);
                for (uint64_t w : base.cpu_words_recent) fast.insert_range_raw(w, 8);
                if (next_mode == 1) base.cpu_words.clear(), base.cpu_words_recent.clear(), base.cpu_words_new.clear();
            } else if (sim_mode == 1) {
                base.cpu_words.clear(), base.cpu_words_recent.clear(), base.cpu_words_new.clear();
                fast.for_each_word([&](uint64_t w) { base.cpu_words.push_back(w); });
                std::sort(base.cpu_words.begin(), base.cpu_words.end());
                if (next_mode == 0) fast.clear();
            } else {
                if (next_mode == 0) fast.clear();
                else base.cpu_words.clear(), base.cpu_words_recent.clear(), base.cpu_words_new.clear();
            }
            sim_mode = next_mode;
        };

        // Keep an independent shadow oracle for all steps regardless of sim_mode
        BaselineModel oracle;
        for (int step = 0; step < 4000; step++) {
            if (step % 137 == 0) sync_to((sim_mode + 1) % 3);
            const uint64_t r = xorshift64(rng);
            if ((r % 3) != 0) {
                const uint64_t pg = 0x80000ull + (xorshift64(rng) % 600ull);
                const uint64_t off = (xorshift64(rng) % 4096ull);
                const uint64_t sz = 1ull + (xorshift64(rng) % 96ull);
                const uint64_t guest = (pg << 12) + off;
                oracle.insert_range(guest, sz);
                if (sim_mode != 1) base.insert_range(guest, sz);
                if (sim_mode != 0) fast.insert_range(guest, sz);
            } else {
                const uint64_t p_pg = 0x80000ull + (xorshift64(rng) % 620ull);
                const uint64_t pool_lo = p_pg << 12;
                const uint64_t pool_hi = pool_lo + ((1ull + (xorshift64(rng) % 16ull)) << 12);
                const uint64_t pool_sz = pool_hi - pool_lo;
                std::vector<Copy> runs;
                uint64_t cur = xorshift64(rng) % 64ull;
                for (int k = 0; k < 5 && cur < pool_sz; k++) {
                    const uint64_t len = std::min<uint64_t>(pool_sz - cur, 1ull + (xorshift64(rng) % 512ull));
                    runs.push_back({cur, cur, len});
                    cur += len + 1ull + (xorshift64(rng) % 256ull);
                }
                std::vector<Copy> o_runs = runs, test_runs = runs, scratch;
                oracle.cut_runs(pool_lo, pool_hi, o_runs);
                if (sim_mode == 0) {
                    base.cut_runs(pool_lo, pool_hi, test_runs);
                } else if (sim_mode == 1) {
                    fast.cut_runs(pool_lo, pool_hi, test_runs, scratch);
                } else {
                    std::vector<Copy> b_runs = runs;
                    base.cut_runs(pool_lo, pool_hi, b_runs);
                    fast.cut_runs(pool_lo, pool_hi, test_runs, scratch);
                    CHECK(b_runs == test_runs);
                }
                CHECK(o_runs == test_runs);
            }
        }
    }

    // 4. sparse_all_present equivalence against sparse_mirror::clip
    {
        uint64_t rng = 0x9e3779b97f4a7c15ull;
        for (int round = 0; round < 500; round++) {
            const uint64_t block_sz = 65536ull << (round % 3);
            const size_t nblocks = 16;
            std::vector<uint8_t> has_vec(nblocks, 1);
            if (round % 4 != 0) {
                for (size_t i = 0; i < nblocks; i++) has_vec[i] = (xorshift64(rng) % 5 != 0) ? 1 : 0;
            }
            auto has = [&](uint64_t o) {
                return o / block_sz < has_vec.size() && has_vec[(size_t)(o / block_sz)] != 0;
            };
            std::vector<Copy> runs;
            std::vector<sparse_mirror::Copy> in;
            uint64_t cur = 0;
            const uint64_t limit = nblocks * block_sz;
            for (int k = 0; k < 4 && cur < limit; k++) {
                const uint64_t gap = xorshift64(rng) % (block_sz / 2);
                cur = std::min(limit, cur + gap);
                if (cur >= limit) break;
                const uint64_t sz = std::min<uint64_t>(limit - cur, 1ull + (xorshift64(rng) % (block_sz * 3)));
                runs.push_back({cur, cur, sz});
                in.push_back({cur, cur, sz});
                cur += sz;
            }
            const bool fast_all = sparse_all_present(runs, block_sz, has);
            const auto out = sparse_mirror::clip(in, block_sz, has, has);
            uint64_t before = 0, after = 0;
            for (const auto& c : in) before += c.size;
            for (const auto& c : out) after += c.size;
            CHECK(fast_all == (after == before));
        }
        // Zero-size run handling
        std::vector<Copy> zero_runs = {{0, 0, 0}, {65536, 65536, 1024}};
        CHECK(sparse_all_present(zero_runs, 65536, [](uint64_t o) { return o >= 65536; }));
    }

    // 5. RX_VK_WB_CPU_WORDS_FAST environment parser behavior
    {
        CHECK(parse_mode_value(nullptr) == kOn);
        CHECK(parse_mode_value("") == kOn);
        CHECK(parse_mode_value("   \t ") == kOn);
        CHECK(parse_mode_value("0") == kOff);
        CHECK(parse_mode_value("off") == kOff);
        CHECK(parse_mode_value("OFF") == kOff);
        CHECK(parse_mode_value("false") == kOff);
        CHECK(parse_mode_value("False") == kOff);
        CHECK(parse_mode_value("no") == kOff);
        CHECK(parse_mode_value(" NO \n") == kOff);
        CHECK(parse_mode_value("1") == kOn);
        CHECK(parse_mode_value("on") == kOn);
        CHECK(parse_mode_value("2") == kCheck);
        CHECK(parse_mode_value(" 2\t") == kCheck);
        CHECK(parse_mode_value("check") == kCheck);
        CHECK(parse_mode_value("CHECK") == kCheck);
        CHECK(parse_mode_value(" Check\n") == kCheck);
        CHECK(parse_mode_value("20") == kOn);
        CHECK(parse_mode_value("check2") == kOn);
    }

    if (g_fail) {
        std::printf("FAILED: %d checks\n", g_fail);
        return 1;
    }
    std::printf("OK: CpuWordsPageSet, 65536 reset parity, 4000-op mode transitions, and sparse_all_present matched baseline\n");
    return 0;
}
"""


def fail(msg):
    print("FAIL: " + msg)
    raise SystemExit(1)


def mutate_header(src_text, variant):
    if variant is None:
        return src_text
    mutations = {
        "skip_unaligned_first": (
            "const uint64_t first = (pool_lo + at) & ~7ull;",
            "const uint64_t first = (pool_lo + at + 7ull) & ~7ull;",
        ),
        "wrong_reset_threshold": (
            "if (total_words > kMaxWords) clear();",
            "if (total_words >= kMaxWords) clear();",
        ),
        "skip_clear_slots": (
            "for (uint32_t idx : active_slots) slots[idx].page = kEmptyPage;",
            "for (uint32_t idx : active_slots) (void)idx;",
        ),
        "wrong_min_page_bound": (
            "if (((pool_hi - 1ull) >> 12) < min_page || (pool_lo >> 12) > max_page) return;",
            "if (((pool_hi - 1ull) >> 12) <= min_page || (pool_lo >> 12) > max_page) return;",
        ),
        "wrong_max_page_bound": (
            "if (((pool_hi - 1ull) >> 12) < min_page || (pool_lo >> 12) > max_page) return;",
            "if (((pool_hi - 1ull) >> 12) < min_page || (pool_lo >> 12) >= max_page) return;",
        ),
        "wrong_bloom_bit": (
            "return ((bloom[b1 >> 6] >> (b1 & 63u)) & 1ull) &&\n"
            "               ((bloom[b2 >> 6] >> (b2 & 63u)) & 1ull);",
            "return ((bloom[b1 >> 6] >> ((b1 ^ 1u) & 63u)) & 1ull) &&\n"
            "               ((bloom[b2 >> 6] >> (b2 & 63u)) & 1ull);",
        ),
        "wrong_qword_offset": (
            "const uint64_t w_guest = (pg << 12) + ((uint64_t)(q * 64u + b) * 8ull);",
            "const uint64_t w_guest = (pg << 12) + ((uint64_t)(q * 32u + b) * 8ull);",
        ),
        "wrong_hi_mask": (
            "const uint64_t hi_mask = (b_hi == 63u) ? ~0ull : ((1ull << (b_hi + 1u)) - 1ull);",
            "const uint64_t hi_mask = (b_hi == 63u) ? ~0ull : ((1ull << b_hi) - 1ull);",
        ),
        "skip_run_tail": (
            "if (modified && end > at) scratch.push_back(CopyT{at, at, end - at});",
            "if (false && modified && end > at) scratch.push_back(CopyT{at, at, end - at});",
        ),
        "sparse_off_by_one": (
            "const uint64_t b_hi = (r.srcOffset + r.size - 1ull) / block_size;",
            "const uint64_t b_hi = r.srcOffset / block_size;",
        ),
        "ignore_numeric_check_mode": (
            "if ((size_t)(b - a) == 1 && a[0] == '2') return kCheck;",
            "if (false && (size_t)(b - a) == 1 && a[0] == '2') return kCheck;",
        ),
    }
    old, new = mutations[variant]
    count = src_text.count(old)
    if variant in ("wrong_hi_mask",):
        assert count == 2, f"expected 2 occurrences for {variant}, got {count}"
    else:
        assert count == 1, f"expected 1 occurrence for {variant}, got {count}"
    return src_text.replace(old, new)


def source_checks(src):
    sw = (src / "gpu/vk/switches.def").read_text(encoding="utf-8")
    if "SW(RX_VK_WB_CPU_WORDS_FAST," not in sw:
        fail("gpu/vk/switches.def is missing SW(RX_VK_WB_CPU_WORDS_FAST, ...)")
    main_cpp = (src / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8")
    if '#include "wb_cpu_words_fast.h"' not in main_cpp:
        fail('gpu/vk/vk_main.cpp does not #include "wb_cpu_words_fast.h"')
    parse_fn = block(main_cpp, "static int parse_wb_cpu_words_fast_env() {")
    if 'parse_mode_value(getenv("RX_VK_WB_CPU_WORDS_FAST"))' not in parse_fn:
        fail("parse_wb_cpu_words_fast_env() does not call parse_mode_value")
    fn = block(main_cpp, "int wb_cpu_words_fast_mode() {")
    if 'host->ab_value("RX_VK_WB_CPU_WORDS_FAST"' not in fn:
        fail("wb_cpu_words_fast_mode() does not query host->ab_value")
    hdr_txt = (src / "gpu/vk/wb_cpu_words_fast.h").read_text(encoding="utf-8")
    if '"check"' not in hdr_txt or "a[0] == '2'" not in hdr_txt:
        fail("wb_cpu_words_fast.h does not handle check / 2 mode for RX_VK_WB_CPU_WORDS_FAST")
    if "cpu_words_fast_close();" not in main_cpp:
        fail("vk_main.cpp does not call cpu_words_fast_close()")
    mem_cpp = (src / "gpu/vk/vk_memory.cpp").read_text(encoding="utf-8")
    if '#include "wb_cpu_words_fast.h"' not in mem_cpp:
        fail('gpu/vk/vk_memory.cpp does not #include "wb_cpu_words_fast.h"')
    for needle in (
        "cached_mirror_address",
        "cached_mirror_buf",
        "cw_sync_mode(",
        "late_pages_min_fix",
        "sparse_all_present(",
    ):
        if needle not in mem_cpp:
            fail("gpu/vk/vk_memory.cpp is missing " + needle)
    forget = block(mem_cpp, "void shadows_forget_written() {")
    if "p0" not in forget or "p1" not in forget:
        fail("shadows_forget_written() is missing 2-slot MRU cache")
    ab_test = (src / "tests/test_hos_ab.py").read_text(encoding="utf-8")
    if '"RX_VK_WB_CPU_WORDS_FAST": "gpu/vk/vk_main.cpp"' not in ab_test:
        fail('tests/test_hos_ab.py WIRED does not list "RX_VK_WB_CPU_WORDS_FAST"')


def build_and_run(cxx, src, tmp, variant=None):
    vdir = tmp / (variant or "good")
    vdir.mkdir(parents=True, exist_ok=True)
    hdr = (src / "gpu/vk/wb_cpu_words_fast.h").read_text(encoding="utf-8")
    (vdir / "wb_cpu_words_fast.h").write_text(mutate_header(hdr, variant), encoding="utf-8")
    (vdir / "sparse_mirror.h").write_text((src / "gpu/vk/sparse_mirror.h").read_text(encoding="utf-8"), encoding="utf-8")
    (vdir / "compat").mkdir(parents=True, exist_ok=True)
    (vdir / "compat" / "claysong_env.h").write_text((src / "gpu/vk/compat/claysong_env.h").read_text(encoding="utf-8"), encoding="utf-8")
    cpp = vdir / "test.cpp"
    cpp.write_text(HARNESS, encoding="utf-8")
    exe = vdir / ("wb_cpu_words_fast_test.exe" if os.name == "nt" else "wb_cpu_words_fast_test")
    cmd = [cxx, "-std=c++20", "-O2", "-Wall", "-Wextra", "-Werror", "-I" + str(vdir), str(cpp), "-o", str(exe)]
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=180, creationflags=flags)
    if r.returncode:
        print(r.stdout + r.stderr)
        fail("compile failed for " + (variant or "good"))
    env = None
    if os.name == "nt":
        cxx_dir = str(Path(cxx).resolve().parent)
        if Path(cxx_dir).is_dir():
            env = dict(os.environ)
            env["PATH"] = cxx_dir + os.pathsep + env.get("PATH", "")
    r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60, env=env, creationflags=flags)
    return r.returncode, (r.stdout + r.stderr).strip()


def resolve_cxx(requested):
    found = shutil.which(requested)
    if found and os.name == "nt" and requested == "clang++":
        # Prefer llvm-mingw clang++ over standalone LLVM clang++ if standalone lacks MinGW headers.
        llvm_mingw = Path(os.environ.get("LOCALAPPDATA", "")) / "claysong-dev/tools-store"
        if llvm_mingw.exists():
            for cand in llvm_mingw.glob("*/tools/llvm-mingw/bin/clang++.exe"):
                return str(cand)
    return found


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX") or shutil.which("clang++") or shutil.which("g++") or "g++")
    parser.add_argument("--source", type=Path, default=ROOT)
    args = parser.parse_args()
    cxx = resolve_cxx(args.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + args.cxx)
    src = args.source
    if not (src / "gpu/vk/wb_cpu_words_fast.h").exists():
        fail("gpu/vk/wb_cpu_words_fast.h is missing")
    source_checks(src)
    with tempfile.TemporaryDirectory(prefix="claysong-wb-cpu-words-fast-") as folder:
        tmp = Path(folder)
        rc, out = build_and_run(cxx, src, tmp, None)
        print(out)
        if rc != 0:
            fail("wb_cpu_words_fast verification failed")
        for v in MUST_FAIL:
            rc, out = build_and_run(cxx, src, tmp, v)
            if rc == 0:
                fail("broken variant %s was not caught" % v)
            print("caught broken variant %s: %s" % (v, out.splitlines()[0] if out else "nonzero exit"))


if __name__ == "__main__":
    main()
