// (claysong) The steps of the whole preparation, each with a stable id and its place out of a fixed total, so that the app can
// say "Step 3 of 6" and where the player is: before, the engine reported several steps under one phase name ("translating")
// with new totals, and the bar ran from 0 to 38K, then again from 0. Step 1 is the app's seed build (NativeBuilderBridge,
// "Reading your game files"); the engine's run starts at 2. A step never goes back, and a step with nothing to do still begins
// and ends, so the counter moves through every step. vk_draw.cpp prepare_step_begin (the @@STEP lines and prepare_status.json's
// step_id / step_idx / step_total); tests/test_prepare_steps.py
#pragma once

#include <algorithm>

namespace prepare_steps {

enum : int {
    kSeed = 1,        // (the app's seed build)
    kTranslate = 2,   // (prepare_run: the seed's programs translated)
    kVariants = 3,    // (state_list_prepare: every part of the state lists, the shipped one and the player's)
    kLibraries = 4,   // (warm_computes_apart, warm_libraries)
    kPipelines = 5,   // (predict_run, precompile_warm's noted pipelines and its compute pipelines)
    kFinish = 6,      // (the pipeline cache saved, the records, the cleanup)
};
constexpr int kTotal = 6;

inline const char* id(int step) {
    static constexpr const char* kIds[kTotal + 1] = {"", "seed", "translate", "variants", "libraries", "pipelines", "finish"};
    return step >= 1 && step <= kTotal ? kIds[step] : "";
}

/// From the step under way (`at`, 0 before the first) to `to`: ended(at), then every step skipped on the way begun and ended at
/// once, then begun(to). The same step again: begun(to) alone (a new part of it, its count from 0). A step before the one under
/// way, or no step: nothing, false. The engine's first step is kTranslate: the seed is the app's and is never begun here
template <class Begun, class Ended>
bool advance(int at, int to, Begun&& begun, Ended&& ended) {
    if (to < kTranslate || to > kTotal || to < at) return false;
    if (to != at) {
        if (at >= kTranslate) ended(at);
        for (int s = std::max(at + 1, (int)kTranslate); s < to; s++) begun(s), ended(s);
    }
    begun(to);
    return true;
}

}  // namespace prepare_steps
