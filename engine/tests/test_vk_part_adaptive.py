"""RX_VK_PART_ADAPTIVE (gpu/vk/part_adaptive_fast.h): adaptive exponential part ramp + lazy upload CB; no GPU or game.

Compiles gpu/vk/part_adaptive_fast.h verbatim in C++20 and tests:
- parse_part_adaptive_mode across unset/empty/off/false/no/0/check/2/on/whitespace/mixed-case inputs;
- part_threshold across rec_parts = 0..10 for legacy and adaptive modes, custom kPartFirst/kPartMin/kPartMax, and overflow safety;
- lazy upload state machine (lazy_upload_allowed, plan_begin_recording, ensure_upload_begun, take_upload_end, mark_upload_begun)
  across multi-slot ring reuse, dirty pool reset vs clean skip, late mid-recording upload, empty upload skip, chunk flush/reset,
  and eager fallback under gprof / frame-overlap / RX_VK_RECORDER=thread|defer + HOS_AB flips;
- verify_part_thresholds and verify_upload_submit invariants;
- source wiring checks across switches.def, vk_internal.h, vk_main.cpp, vk_replay.cpp, vk_texture.cpp, vk_memory.cpp, test_hos_ab.py;
- 12 MUST_FAIL broken variants of gpu/vk/part_adaptive_fast.h.

    python -I -B tests/test_vk_part_adaptive.py [--cxx clang++]
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compiler_command import compiler_command  # noqa: E402
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]

MUST_FAIL = (
    "ignore_off_switch",
    "ignore_check_switch",
    "no_trim_whitespace",
    "wrong_first_part",
    "no_ramp_part2",
    "no_cap_part2",
    "no_max_part3",
    "legacy_uses_ramp",
    "skip_dirty_pool_reset",
    "lazy_ignores_ensure",
    "end_skips_begun",
    "allow_lazy_in_thread",
)

HARNESS = r"""#include <cassert>
#include <cstdint>
#include <cstdio>
#include <limits>
#include "part_adaptive_fast.h"

using namespace mkwvk::part_adaptive_fast;

static int failures = 0;
#define CHECK(cond, msg)                                                           \
    do {                                                                           \
        if (!(cond)) {                                                             \
            std::fprintf(stderr, "FAIL:%d: %s (%s)\n", __LINE__, msg, #cond);     \
            ++failures;                                                            \
        }                                                                          \
    } while (0)

static void test_parser() {
    CHECK(parse_part_adaptive_mode(nullptr) == 1, "nullptr -> 1");
    CHECK(parse_part_adaptive_mode("") == 1, "empty -> 1");
    CHECK(parse_part_adaptive_mode("   \t\r\n ") == 1, "whitespace -> 1");
    CHECK(parse_part_adaptive_mode("1") == 1, "1 -> 1");
    CHECK(parse_part_adaptive_mode("on") == 1, "on -> 1");
    CHECK(parse_part_adaptive_mode("TRUE") == 1, "TRUE -> 1");
    CHECK(parse_part_adaptive_mode("other") == 1, "other -> 1");

    const char* offs[] = {"0", "off", "OFF", "Off", "false", "FALSE", "no", "NO", "  0\t", "\n off ", "  False  "};
    for (const char* v : offs) {
        CHECK(parse_part_adaptive_mode(v) == 0, "off value -> 0");
    }

    const char* checks[] = {"2", "check", "CHECK", "Check", "  2  ", "\tcheck\n"};
    for (const char* v : checks) {
        CHECK(parse_part_adaptive_mode(v) == 2, "check value -> 2");
    }
}

static void test_thresholds() {
    // Legacy mode (!enabled): kPartFirst on part 0 (when non-zero), then kPartMin for all parts >= 1
    for (int p = 0; p <= 10; ++p) {
        const int64_t expected = (p == 0) ? 32 : 120;
        CHECK(part_threshold(p, 32, 120, 512, false) == expected, "legacy default threshold");
        CHECK(part_threshold(p, 0, 120, 512, false) == 120, "legacy kPartFirst=0 threshold");
    }

    // Adaptive mode (enabled): 32 -> 120 -> 240 -> 512 -> 512 ...
    const int64_t expected_default[] = {32, 120, 240, 512, 512, 512, 512, 512, 512, 512, 512};
    for (int p = 0; p <= 10; ++p) {
        CHECK(part_threshold(p, 32, 120, 512, true) == expected_default[p], "adaptive default ramp");
        CHECK(verify_part_thresholds(p, 32, 120, 512), "verify default thresholds");
    }

    // Adaptive with kPartFirst == 0: 120 -> 120 -> 240 -> 512
    const int64_t expected_no_first[] = {120, 120, 240, 512, 512, 512};
    for (int p = 0; p <= 5; ++p) {
        CHECK(part_threshold(p, 0, 120, 512, true) == expected_no_first[p], "adaptive kPartFirst=0 ramp");
        CHECK(verify_part_thresholds(p, 0, 120, 512), "verify kPartFirst=0 thresholds");
    }

    // Custom kPartMin / kPartMax clamping
    CHECK(part_threshold(0, 16, 300, 512, true) == 16, "custom part 0");
    CHECK(part_threshold(1, 16, 300, 512, true) == 300, "custom part 1");
    CHECK(part_threshold(2, 16, 300, 512, true) == 512, "custom part 2 clamped to kPartMax");
    CHECK(part_threshold(3, 16, 300, 512, true) == 512, "custom part 3 at kPartMax");
    CHECK(verify_part_thresholds(0, 16, 300, 512), "verify custom 300/512 p0");
    CHECK(verify_part_thresholds(1, 16, 300, 512), "verify custom 300/512 p1");
    CHECK(verify_part_thresholds(2, 16, 300, 512), "verify custom 300/512 p2");

    // Equal min and max
    CHECK(part_threshold(0, 32, 64, 64, true) == 32, "equal min/max p0");
    CHECK(part_threshold(1, 32, 64, 64, true) == 64, "equal min/max p1");
    CHECK(part_threshold(2, 32, 64, 64, true) == 64, "equal min/max p2");
    CHECK(part_threshold(3, 32, 64, 64, true) == 64, "equal min/max p3");

    // Overflow-safe doubling when kPartMin is near INT64_MAX
    const int64_t big = std::numeric_limits<int64_t>::max() - 10;
    CHECK(part_threshold(2, 32, big, std::numeric_limits<int64_t>::max(), true) == std::numeric_limits<int64_t>::max(),
          "overflow-safe part 2 doubling");
}

static void test_lazy_upload_state_machine() {
    // lazy_upload_allowed gating
    CHECK(!lazy_upload_allowed(0, false, false, false), "mode 0 disables lazy upload");
    CHECK(lazy_upload_allowed(1, false, false, false), "mode 1 enables lazy upload when serial/direct");
    CHECK(lazy_upload_allowed(2, false, false, false), "mode 2 enables lazy upload when serial/direct");
    CHECK(!lazy_upload_allowed(1, true, false, false), "gprof forces eager");
    CHECK(!lazy_upload_allowed(1, false, true, false), "fo_tracking forces eager");
    CHECK(!lazy_upload_allowed(1, false, false, true), "recorder thread/defer forces eager");

    // Multi-slot ring reuse simulation (48 slots, 200 parts with mixed empty, late upload, chunked upload, A/B flips)
    constexpr int kSlots = 48;
    UploadSlotState slots[kSlots]{};
    bool expected_dirty[kSlots]{};
    int pool_resets = 0;
    int cb_begins = 0;
    int cb_ends = 0;
    int lazy_skips = 0;

    for (int step = 0; step < 300; ++step) {
        const int idx = step % kSlots;
        UploadSlotState& st = slots[idx];
        const int mode = (step < 150) ? 1 : (step < 220 ? 0 : 2);
        const bool thread_mode = (step % 17 == 0);
        const bool gprof = (step % 29 == 0);
        const bool lazy = lazy_upload_allowed(mode, gprof, false, thread_mode);

        const BeginUploadPlan plan = plan_begin_recording(st, lazy);
        if (plan.reset_pool) ++pool_resets;
        if (plan.begin_cb) ++cb_begins;

        if (!lazy) {
            CHECK(plan.reset_pool && plan.begin_cb, "eager mode always resets and begins");
            CHECK(st.begun && st.pool_dirty, "eager mode marks begun and dirty");
            expected_dirty[idx] = true;
        } else {
            CHECK(plan.reset_pool == expected_dirty[idx], "lazy mode resets pool iff dirty from prior use");
            CHECK(!plan.begin_cb && !st.begun && !st.pool_dirty, "lazy mode defers begin and clears dirty");
            expected_dirty[idx] = false;
        }

        // Some parts record late uploads, some stay empty, some flush multiple chunks
        const bool has_upload = (step % 3 == 0);
        size_t upload_idx = 0;
        if (has_upload) {
            if (ensure_upload_begun(st)) ++cb_begins;
            CHECK(st.begun && st.pool_dirty, "ensure_upload_begun marks begun and dirty");
            expected_dirty[idx] = true;
            // Second ensure_upload_begun in same part is a no-op
            CHECK(!ensure_upload_begun(st), "second ensure_upload_begun is idempotent");

            if (step % 9 == 0) {
                // Simulate replay_flush_upload advancing chunk
                ++upload_idx;
                mark_upload_begun(st);
                CHECK(st.begun && st.pool_dirty, "mark_upload_begun keeps state active");
            }
        }

        const bool was_begun = take_upload_end(st);
        CHECK(!st.begun, "take_upload_end clears begun");
        if (was_begun) ++cb_ends;
        else ++lazy_skips;

        CHECK(verify_upload_submit(was_begun, has_upload, upload_idx), "verify_upload_submit passes");
        if (lazy) {
            CHECK(was_begun == has_upload, "lazy mode begins/ends iff upload commands were recorded");
            CHECK(st.pool_dirty == has_upload, "pool_dirty matches whether CB was ever begun");
        }
    }

    CHECK(cb_begins == cb_ends, "every begun upload CB is ended exactly once");
    CHECK(lazy_skips > 0, "empty lazy parts skipped begin/end");
    CHECK(pool_resets < 300, "clean lazy slots skipped redundant pool resets");

    // Verify invariants detect broken states
    CHECK(!verify_upload_submit(false, true, 0), "uploads without begun CB fails invariant");
    CHECK(!verify_upload_submit(false, false, 1), "chunk index > 0 without begun CB fails invariant");
    CHECK(verify_upload_submit(false, false, 0), "empty skipped upload passes invariant");
    CHECK(verify_upload_submit(true, false, 0), "eager empty upload passes invariant");
}

int main() {
    test_parser();
    test_thresholds();
    test_lazy_upload_state_machine();
    if (failures) return 1;
    std::printf("PASS: part_adaptive_fast unit + state-machine tests\n");
    return 0;
}
"""


def fail(msg):
    raise SystemExit("FAIL: " + msg)


def source_checks(src):
    sw = (src / "gpu/vk/switches.def").read_text(encoding="utf-8")
    if "SW(RX_VK_PART_ADAPTIVE, kill, enum," not in sw:
        fail("gpu/vk/switches.def is missing SW(RX_VK_PART_ADAPTIVE, kill, enum, ...)")

    internal = (src / "gpu/vk/vk_internal.h").read_text(encoding="utf-8")
    for decl in ("void replay_upload_begin();", "int part_adaptive_mode();", "void part_adaptive_close();"):
        if decl not in internal:
            fail("gpu/vk/vk_internal.h is missing " + decl)

    main_cpp = (src / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8")
    if '#include "part_adaptive_fast.h"' not in main_cpp:
        fail('gpu/vk/vk_main.cpp does not #include "part_adaptive_fast.h"')
    if 'host->ab_value("RX_VK_PART_ADAPTIVE"' not in main_cpp:
        fail('gpu/vk/vk_main.cpp does not wire host->ab_value("RX_VK_PART_ADAPTIVE", ...)')
    if "part_adaptive_close();" not in block(main_cpp, "void mkwvk_close_asked(void) {"):
        fail("mkwvk_close_asked does not call part_adaptive_close()")

    replay = (src / "gpu/vk/vk_replay.cpp").read_text(encoding="utf-8")
    if '#include "part_adaptive_fast.h"' not in replay:
        fail('gpu/vk/vk_replay.cpp does not #include "part_adaptive_fast.h"')
    ms = block(replay, "void maybe_split(VkCommandBuffer& cmd) {")
    if "part_adaptive_fast::part_threshold(" not in ms or "part_adaptive_fast::verify_part_thresholds(" not in ms:
        fail("maybe_split does not call part_threshold and verify_part_thresholds")
    br = block(replay, "Recording& begin_recording(uint64_t value) {")
    if "part_adaptive_fast::lazy_upload_allowed(" not in br or "part_adaptive_fast::plan_begin_recording(" not in br:
        fail("begin_recording does not use lazy_upload_allowed and plan_begin_recording")
    sr = block(replay, "void submit_recording(Recording& r, bool signal_value = true, uint64_t signal_at = 0) {")
    if ("part_adaptive_fast::take_upload_end(" not in sr or
            "part_adaptive_fast::verify_upload_submit(" not in sr or
            "vk: rx_vk_part_adaptive check: parts=%llu lazy_skips=%llu mismatches=%llu" not in sr):
        fail("submit_recording does not track take_upload_end / verify_upload_submit / periodic check log")
    if "vk: rx_vk_part_adaptive check: parts=%llu lazy_skips=%llu mismatches=%llu" not in block(replay, "void part_adaptive_close() {"):
        fail("part_adaptive_close does not log summary line")

    tex = (src / "gpu/vk/vk_texture.cpp").read_text(encoding="utf-8")
    if "replay_upload_begin();" not in block(tex, "VkCommandBuffer upload_cmd() {"):
        fail("vk_texture.cpp upload_cmd() does not call replay_upload_begin()")

    mem = (src / "gpu/vk/vk_memory.cpp").read_text(encoding="utf-8")
    if "up = upload_command_buffer();" not in block(mem, "bool memory_rb_refresh(VkCommandBuffer up) {"):
        fail("vk_memory.cpp memory_rb_refresh() does not call upload_command_buffer() before recording barriers/copies")

    ab_test = (src / "tests/test_hos_ab.py").read_text(encoding="utf-8")
    if '"RX_VK_PART_ADAPTIVE": "gpu/vk/vk_main.cpp"' not in ab_test:
        fail('tests/test_hos_ab.py WIRED does not list "RX_VK_PART_ADAPTIVE"')


def mutate_header(text, variant):
    if variant is None:
        return text
    mutations = {
        "ignore_off_switch": (
            '    if (ascii_eq_icase(p, n, "0") || ascii_eq_icase(p, n, "off") ||\n'
            '        ascii_eq_icase(p, n, "false") || ascii_eq_icase(p, n, "no"))\n'
            '        return 0;',
            '    if (false) return 0;',
        ),
        "ignore_check_switch": (
            '    if (ascii_eq_icase(p, n, "2") || ascii_eq_icase(p, n, "check"))\n'
            '        return 2;',
            '    if (false) return 2;',
        ),
        "no_trim_whitespace": (
            '    while (lo < len && is_ascii_space(s[lo])) ++lo;\n'
            '    while (len > lo && is_ascii_space(s[len - 1])) --len;',
            '    (void)lo;',
        ),
        "wrong_first_part": (
            '    if (rec_parts <= 0) return kPartFirst ? kPartFirst : kPartMin;',
            '    if (rec_parts <= 0) return kPartMin;',
        ),
        "no_ramp_part2": (
            '    if (rec_parts == 2) {\n'
            '        const int64_t doubled = (kPartMin > kPartMax / 2) ? kPartMax : (kPartMin * 2);\n'
            '        return std::min<int64_t>(kPartMax, doubled);\n'
            '    }',
            '    if (rec_parts == 2) return std::min<int64_t>(kPartMax, kPartMin);',
        ),
        "no_cap_part2": (
            '    if (rec_parts == 2) {\n'
            '        const int64_t doubled = (kPartMin > kPartMax / 2) ? kPartMax : (kPartMin * 2);\n'
            '        return std::min<int64_t>(kPartMax, doubled);\n'
            '    }',
            '    if (rec_parts == 2) return kPartMin * 2;',
        ),
        "no_max_part3": (
            '    return kPartMax;',
            '    return std::min<int64_t>(kPartMax, kPartMin * 2);',
        ),
        "legacy_uses_ramp": (
            '    if (!enabled) return (rec_parts <= 0 && kPartFirst) ? kPartFirst : kPartMin;',
            '    (void)enabled;',
        ),
        "skip_dirty_pool_reset": (
            '    const bool need_reset = st.pool_dirty;',
            '    const bool need_reset = false;',
        ),
        "lazy_ignores_ensure": (
            'inline bool ensure_upload_begun(UploadSlotState& st) noexcept {\n'
            '    if (st.begun) return false;',
            'inline bool ensure_upload_begun(UploadSlotState& st) noexcept {\n'
            '    (void)st; return false;',
        ),
        "end_skips_begun": (
            'inline bool take_upload_end(UploadSlotState& st) noexcept {\n'
            '    const bool was_begun = st.begun;',
            'inline bool take_upload_end(UploadSlotState& st) noexcept {\n'
            '    const bool was_begun = false;',
        ),
        "allow_lazy_in_thread": (
            '    return mode != 0 && !gprof_active && !fo_active && !recorder_thread_or_defer;',
            '    (void)recorder_thread_or_defer; return mode != 0 && !gprof_active && !fo_active;',
        ),
    }
    old, new = mutations[variant]
    if text.count(old) != 1:
        fail("mutation anchor not unique for %s" % variant)
    return text.replace(old, new, 1)


def build_and_run(cxx_cmd, src, tmp, variant=None):
    vdir = tmp / (variant or "good")
    vdir.mkdir(parents=True, exist_ok=True)
    header_text = (src / "gpu/vk/part_adaptive_fast.h").read_text(encoding="utf-8")
    (vdir / "part_adaptive_fast.h").write_text(mutate_header(header_text, variant), encoding="utf-8")
    cpp = vdir / "test.cpp"
    cpp.write_text(HARNESS, encoding="utf-8")
    exe = vdir / ("part_adaptive_test.exe" if os.name == "nt" else "part_adaptive_test")
    extra_warn = ["-Wno-unused-but-set-variable"] if variant else []
    cmd = cxx_cmd + ["-std=c++20", "-O2", "-Wall", "-Wextra", "-Werror"] + extra_warn + [
        "-I" + str(vdir), str(cpp), "-o", str(exe)]
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=120, creationflags=flags)
    if r.returncode:
        print(r.stdout + r.stderr)
        fail("compile failed for " + (variant or "good"))
    r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60, creationflags=flags)
    return r.returncode, (r.stdout + r.stderr).strip()


def resolve_cxx(cxx_arg, cc_arg):
    if cxx_arg:
        cmd = compiler_command("__UNUSED__", cxx_arg)
        if not cmd or not cmd[0]:
            # Allow explicit path or command with flags via parse_compiler
            from compiler_command import parse_compiler
            cmd = parse_compiler(cxx_arg)
        if not cmd or not cmd[0]:
            fail("C++ compiler not found: " + cxx_arg)
        return cmd
    if cc_arg:
        from compiler_command import parse_compiler
        cmd = parse_compiler(cc_arg)
        if not cmd or not cmd[0]:
            fail("C++ compiler not found: " + cc_arg)
        return cmd
    cmd = compiler_command("CXX", "g++", "clang++")
    if not cmd or not cmd[0]:
        fail("no C++ compiler found (CXX / g++ / clang++)")
    return cmd


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=None)
    parser.add_argument("--cc", default=None)
    parser.add_argument("--source", type=Path, default=ROOT)
    args = parser.parse_args()
    cxx_cmd = resolve_cxx(args.cxx, args.cc)

    source_checks(args.source)
    print("PASS: source wiring checks")

    with tempfile.TemporaryDirectory(prefix="part-adaptive-") as td:
        tmp = Path(td)
        rc, out = build_and_run(cxx_cmd, args.source, tmp, None)
        if rc != 0 or "PASS:" not in out:
            fail("good build failed:\n" + out)
        print(out)
        for v in MUST_FAIL:
            rc, out = build_and_run(cxx_cmd, args.source, tmp, v)
            if rc == 0:
                fail("MUST_FAIL variant %s unexpectedly passed" % v)
            print("PASS MUST_FAIL caught: %s" % v)

    print("PASS: all %d MUST_FAIL variants caught" % len(MUST_FAIL))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
