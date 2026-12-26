// RX_VK_OCC_GPU_COND (live, default 0): a render condition whose samples-passed count the CPU does not know yet, decided by the
// GPU (VK_EXT_conditional_rendering) instead of drawing. NVN's condition compares the two 64-bit words at addr and addr + 16:
// mode 0 renders when they are equal, any other mode when they differ (vk_replay.cpp NOP_RENDER_COND). A report reads
// kOccVisible ("visible") from its replay until occ_collect writes its count; a draw read in between was drawn.
// What the GPU can say: one word != 0 (VK_EXT_conditional_rendering reads a 32-bit value). So the GPU takes a condition only
// when one word is a count not known yet whose one query's result has been copied before the pass (a predicate) and the
// other word is known on the CPU and 0: "count != 0" (mode differ) is the predicate as is.
// "count == 0" (mode equal) would be the predicate inverted, but the CPU's answer while the count is unknown is "off" there
// (4096 == 0 is false), and the batching and lookahead paths would have to see such a draw as on: left on the CPU (kInverted).
// Every other shape (a known nonzero word against an unknown count, two unknown counts) stays on the CPU too.
// Pure decision only, checked on the laptop: c++ -std=c++20 -DOCC_GPU_COND_SELFTEST -x c++ occ_gpu_cond.h && ./a.out
#pragma once
#include <cstdint>

namespace occ_gpu_cond {
enum Kind : uint8_t {
    kCpu,        // (both words known on the CPU, or snapped: today's decision is exact)
    kGpu,        // (the draws predicated on the unknown word's copy, not inverted)
    kNoCopy,     // (a word not known yet without a predicate ready: today's path)
    kForm,       // (not "one count != 0": a known nonzero word, or both unknown: today's path)
    kInverted,   // ("count == 0": today's path, see above)
    kKinds
};
/// x, y: the words as the CPU reads them now; xp, yp: a predicate is ready for that word's latest report; visible: what a
/// report reads while its count is unknown
inline Kind decide(int mode, bool snapped, uint64_t x, uint64_t y, bool xp, bool yp, uint64_t visible) {
    if (snapped) return kCpu;
    const bool xu = x == visible, yu = y == visible;
    if (!xu && !yu) return kCpu;
    if ((xu && !xp) || (yu && !yp)) return kNoCopy;
    if (xu && yu) return kForm;
    if ((xu ? y : x) != 0) return kForm;
    return mode == 0 ? kInverted : kGpu;
}
/// the predicate copied as copy number `serial` still holds that copy when `last` is the latest copy's number: the ring of
/// `slots` words has not come round to it (with half the ring to spare)
inline bool slot_live(uint64_t serial, uint64_t last, uint64_t slots) { return serial && last >= serial && last - serial < slots / 2; }
}   // namespace occ_gpu_cond

#ifdef OCC_GPU_COND_SELFTEST
#include <cassert>
#include <initializer_list>
#include <cstdio>
int main() {
    using namespace occ_gpu_cond;
    const uint64_t V = 4096;
    // known words: the CPU decides, whatever the predicates say
    assert(decide(1, false, 5, 0, true, true, V) == kCpu);
    assert(decide(0, false, 0, 0, false, false, V) == kCpu);
    assert(decide(1, true, V, 0, true, false, V) == kCpu);   // (snapped: the values are the op's own)
    // an unknown count against a known 0
    assert(decide(1, false, V, 0, true, false, V) == kGpu);
    assert(decide(2, false, V, 0, true, false, V) == kGpu);   // (any nonzero mode: differ)
    assert(decide(1, false, 0, V, false, true, V) == kGpu);   // (the other word unknown)
    assert(decide(0, false, V, 0, true, false, V) == kInverted);
    assert(decide(0, false, 0, V, false, true, V) == kInverted);
    // no predicate for the unknown word
    assert(decide(1, false, V, 0, false, false, V) == kNoCopy);
    assert(decide(1, false, V, V, true, false, V) == kNoCopy);
    // shapes the GPU cannot say
    assert(decide(1, false, V, 7, true, false, V) == kForm);
    assert(decide(1, false, 7, V, false, true, V) == kForm);
    assert(decide(1, false, V, V, true, true, V) == kForm);
    // exactness against a fully synchronized CPU: for every count c and mode, the GPU path draws exactly when the CPU would with
    // c known (the predicate is c; kGpu only for "differ from 0")
    for (int mode = 0; mode < 3; mode++)
        for (uint64_t c : {0ull, 1ull, 63ull, 4096ull, 1ull << 31})
            for (int side = 0; side < 2; side++) {
                const uint64_t x = side ? 0 : V, y = side ? V : 0;
                const Kind k = decide(mode, false, x, y, !side, side, V);
                const bool cpu_sync = mode == 0 ? c == 0 : c != 0;
                if (k == kGpu) assert((c != 0) == cpu_sync);
                else assert(k == kInverted && mode == 0);
            }
    // the ring
    assert(slot_live(10, 10, 16) && slot_live(10, 17, 16) && !slot_live(10, 18, 16) && !slot_live(10, 9, 16) && !slot_live(0, 0, 16));
    puts("occ_gpu_cond selftest ok");
    return 0;
}
#endif
