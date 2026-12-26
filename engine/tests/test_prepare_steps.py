"""The whole preparation's steps (gpu/vk/prepare_steps.h, vk_draw.cpp prepare_step_begin): each real step has a stable id and
its place out of a fixed total of six (1 seed, the app's; 2 translate; 3 variants; 4 libraries; 5 pipelines; 6 finish), the
counter never goes back, and a step with nothing to do is begun and ended on the way to the next. Builds and runs the rule
(prepare_steps::advance) on the sequences a prepare can take, and checks from the source that each step is begun where its
work is and that prepare_status.json says its id. No game or GPU is needed.

python -I -B tests/test_prepare_steps.py [--cxx g++]
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]

TEST = r'''
#include "prepare_steps.h"
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>
using namespace prepare_steps;
static std::string run(const std::vector<int>& begins) {
    int at = 0;
    std::string out;
    for (int to : begins) {
        const bool moved = advance(at, to, [&](int s) { out += "+" + std::string(id(s)) + std::to_string(s) + " "; },
                                   [&](int s) { out += "-" + std::string(id(s)) + std::to_string(s) + " "; });
        if (moved) at = to;
    }
    return out;
}
static int failed = 0;
static void expect(const std::vector<int>& begins, const char* want) {
    const std::string got = run(begins);
    if (got != want) { std::printf("FAIL: got  '%s'\n      want '%s'\n", got.c_str(), want); failed++; }
}
int main() {
    if (kTotal != 6 || std::strcmp(id(kSeed), "seed") || std::strcmp(id(kTranslate), "translate") || std::strcmp(id(kVariants), "variants") ||
        std::strcmp(id(kLibraries), "libraries") || std::strcmp(id(kPipelines), "pipelines") || std::strcmp(id(kFinish), "finish") ||
        *id(0) || *id(7)) {
        std::printf("FAIL: the ids\n");
        return 1;
    }
    // (a first prepare: every step in order, translate begun twice, scanning then its programs)
    expect({kTranslate, kTranslate, kVariants, kLibraries, kPipelines, kFinish},
           "+translate2 +translate2 -translate2 +variants3 -variants3 +libraries4 -libraries4 +pipelines5 -pipelines5 +finish6 ");
    // (prepared already, nothing to warm: variants, libraries skipped on the way to the pipelines)
    expect({kTranslate, kPipelines, kFinish},
           "+translate2 -translate2 +variants3 -variants3 +libraries4 -libraries4 +pipelines5 -pipelines5 +finish6 ");
    // (a step before the one under way is ignored: the counter never goes back; the seed is never the engine's)
    expect({kTranslate, kLibraries, kVariants, kSeed, kFinish},
           "+translate2 -translate2 +variants3 -variants3 +libraries4 -libraries4 +pipelines5 -pipelines5 +finish6 ");
    // (predicted, then precompiled: one step, begun again)
    expect({kTranslate, kVariants, kPipelines, kPipelines, kFinish},
           "+translate2 -translate2 +variants3 -variants3 +libraries4 -libraries4 +pipelines5 +pipelines5 -pipelines5 +finish6 ");
    return failed ? 1 : 0;
}
'''


def check_source():
    vk = ROOT / "gpu/vk"
    draw = (vk / "vk_draw.cpp").read_text(encoding="utf-8")
    main = (vk / "vk_main.cpp").read_text(encoding="utf-8")

    def body(src, head):
        start = src.index(head)
        return src[start:src.index("\n}\n", start)]

    if '"  \\"step_id\\": \\"%s\\",\\n"' not in draw or "prepare_steps::id(prepare_status_step_idx_cur)" not in draw or \
            '"  \\"phase\\": \\"%s\\",\\n"' not in draw:
        raise SystemExit("prepare_status.json no longer says the step's id (and the old phase beside it)")
    for head, step in (("bool state_list_prepare(", "kVariants"), ("bool warm_libraries(", "kLibraries"),
                       ("size_t warm_computes_apart(", "kLibraries")):
        if "prepare_step_begin(prepare_steps::" + step not in body(draw, head):
            raise SystemExit(head + " no longer begins its step " + step)
    run = body(draw, "bool prepare_run(")
    if "prepare_step_begin(prepare_steps::kTranslate" not in run or "prepare_step_begin(\"" in run:
        raise SystemExit("prepare_run's translation is not step 2, or it still begins a step by its phase name")
    prep = main[main.index("if (prepare_only()) {"):]
    prep = prep[:prep.index("prepare_status_set_phase(\"done\"")]
    order = [prep.index("prepare_step_begin(prepare_steps::kTranslate"), prep.index("prepare_run(progress"),
             prep.index("prepare_step_begin(prepare_steps::kPipelines, \"predicting\""),
             prep.index("prepare_step_begin(prepare_steps::kPipelines, \"precompiling\""), prep.index("precompile_run(progress)"),
             prep.index("prepare_step_begin(prepare_steps::kFinish"), prep.index("program_cache_prune_stale()")]
    if order != sorted(order):
        raise SystemExit("the prepare run's steps are not begun in their order")
    if "prepare_progress_bar(done, total);" not in prep or "step_total" in prep:
        raise SystemExit("the start-up bar's progress overrides a step's own count, or the run still has its own step total")
    warm = body(draw, "void precompile_warm(")
    if "std::min(threads, 1u)" in warm or "warm_bounded::run_pooled(done == total && !prepare_stopped() ? computes.size() : 0, compute_pool," not in warm \
            or 'prepare_pool(compute_threads, "compute pipelines")' not in warm or "compute_pool.finish();" not in warm:
        raise SystemExit("precompile_warm's compute pipelines are not on the adaptive pool")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    check_source()
    with tempfile.TemporaryDirectory(prefix="prepare-steps-") as tmp:
        src, exe = Path(tmp) / "t.cpp", Path(tmp) / "t"
        src.write_text(TEST, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-I", str(ROOT / "gpu/vk"), str(src), "-o", str(exe)],
                       check=True)
        subprocess.run([str(exe)], check=True, timeout=60)
    print("prepare steps: ok")


if __name__ == "__main__":
    main()
