// evict_retire (gpu/vk/evict_retire.h): what the eviction's later passes do with a GPU-drawn texture whose write-back's copies
// are on the GPU. tests/test_evict_retire.py
#include "../gpu/vk/evict_retire.h"

#include <cstdio>

static int failures = 0;
static void expect(bool ok, const char* what) {
    if (!ok) {
        std::printf("FAIL: %s\n", what);
        failures++;
    }
}

int main() {
    using namespace evict_retire;
    const Then then{3804, 3790, false};   // (chosen at present 3870: unused since 3804, drawn last at 3790)
    expect(step(120, 119, false, true, then, 3804, 3790, false, 0) == Step::Wait, "the GPU not past the copies: it waits, still found");
    expect(step(120, 120, false, true, then, 3804, 3790, false, 0) == Step::Write, "past them, as it was chosen: written back, then it goes");
    expect(step(120, 500, false, true, then, 3804, 3790, false, 0) == Step::Write, "well past them: written back");
    expect(step(120, 120, false, false, then, 3804, 3790, false, 0) == Step::Gone, "destroyed another way: nothing written");
    expect(step(120, 119, false, false, then, 3804, 3790, false, 0) == Step::Wait, "nor its staging freed before the copies' value");
    expect(step(120, 120, false, true, then, 3871, 3790, false, 0) == Step::Cancel, "sampled again while retiring: live, not written back");
    expect(step(120, 120, false, true, then, 3871, 3871, false, 0) == Step::Cancel, "drawn again while retiring: live, the copy is old");
    expect(step(120, 120, false, true, then, 3804, 3790, true, 0) == Step::Cancel, "finalized while retiring: chosen again by its rules");
    // (the game's HUD labels drawn into a 1920 x 1080 target's storage after its last drawing: evict_reason's write_back_stale)
    expect(step(120, 120, false, true, then, 3804, 3790, false, 3987) == Step::Stale, "another image drawn over its storage since: not written");
    expect(step(120, 120, false, true, then, 3804, 3790, false, 3790) == Step::Write, "drawn in the same frame: written back, as before");
    expect(step(120, 120, false, true, then, 3804, 3790, false, 1468) == Step::Write, "the other drawn before it: written back");

    // (vmap_changing between the recording and the copies' end: texture_flush_to_guest wrote the old mapping)
    expect(step(120, 119, true, true, then, 3804, 3790, false, 0) == Step::Wait, "remapped, copies on the GPU: its staging waits");
    expect(step(120, 120, true, true, then, 3804, 3790, false, 0) == Step::Remapped, "remapped since: not written into the new mapping");
    expect(step(120, 120, true, false, then, 3804, 3790, false, 0) == Step::Remapped, "remapped, then gone: only its staging freed");
    expect(step(120, 120, true, true, then, 3804, 3790, false, 3987) == Step::Remapped, "remapped and drawn over: still not written");

    expect(pending(0, 5000) == 0, "nothing retiring: nothing pending");
    expect(pending(300, 5000) == 300, "the retiring bytes count as going already");
    expect(pending(6000, 5000) == 5000, "never past what the textures hold (total_bytes drifts below their sum)");

    if (failures) return 1;
    std::printf("evict_retire: all checks passed\n");
    return 0;
}
