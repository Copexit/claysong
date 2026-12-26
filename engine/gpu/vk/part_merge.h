// RX_VK_PART_MERGE (live, default 0): a submission's parts held under batch_submits' machinery (vk_replay.cpp pend /
// queue_flush_locked) while the GPU still has more than one batch to run, and sent n command buffers at a time in one
// vkQueueSubmit2; a submission's last part goes out at once with what is held (submit_recording's last_part, not whether it
// signals the timeline: that is false while an older submission is unfinished, and the part would wait for a later flush).
// Why: on Turnip/KGSL each vkQueueSubmit2 is one IOCTL_KGSL_GPU_COMMAND plus an emulated timeline point per signalled
// semaphore (a READTIMESTAMP poll and the timeline mutex each); the recorder thread spends ~30% of its busy time there
// (Overworld, ~32 parts a frame). The same command buffers in the same order, the same signals: the picture cannot change.
// Pure decisions only, so that they can be checked on the laptop: c++ -std=c++20 -DPART_MERGE_SELFTEST -x c++ part_merge.h
#pragma once
#include <cstddef>
#include <cstdint>
#include <algorithm>
#include <vector>

namespace part_merge {
/// whether the replay's submits are held at all: batch_submits' own policy, or the live flag at 2 or more
inline bool active(bool static_on, int merge) { return static_on || merge >= 2; }
/// the most command buffers held before they go out
inline size_t cap(int merge, size_t static_cap) { return merge >= 2 ? (size_t)merge : static_cap; }
/// a submission's last part sends what is held with it (merge mode only: batch_submits' own policy holds it on)
inline bool end_flush(int merge, bool last_part) { return merge >= 2 && last_part; }
/// what is held goes out because the GPU is about to run dry: batch_submits sends once the GPU has done every batch sent;
/// merge mode already once at most one batch is left to run, so that a held part never leaves the GPU idle while the
/// next one is recorded
inline bool gpu_short(uint64_t done, uint64_t flushed, int merge) { return merge >= 2 ? done + 1 >= flushed : done >= flushed; }
/// The batches whose submit the driver dropped (submit_or_retry gave up): batch_tl never reaches their value, so a slot that went
/// out in one is not waited for, as a dropped direct submit's slot is not (r.submitted false). Kept while a slot can still name
/// one: slots are reused in turn, each hold makes at most one batch, so a slot not yet waited for names one of the last `keep`
/// (the slot count) batches. Empty, as it stays unless a submit is dropped: no change
struct Dropped {
    std::vector<uint64_t> v;
    void note(uint64_t batch, uint64_t keep) {
        std::erase_if(v, [&](uint64_t b) { return b + keep < batch; });
        v.push_back(batch);
    }
    bool has(uint64_t batch) const { return std::find(v.begin(), v.end(), batch) != v.end(); }
};
}   // namespace part_merge

#ifdef PART_MERGE_SELFTEST
#include <cassert>
#include <cstdio>
#include <vector>
// A model of the hold: parts arrive in order, the GPU finishes one batch per `gpu_every` parts recorded. Checks that every part
// is sent by its submission's end, in order, never more than `merge` at a time, and that submits shrink when the GPU is busy.
static int run(int merge, int parts_per_sub, int subs, int gpu_every, bool static_on = false) {
    std::vector<int> held, sent;
    uint64_t flushed = 0, done = 0;
    int submits = 0, part = 0;
    auto flush = [&] {
        if (held.empty()) return;
        assert(held.size() <= part_merge::cap(merge, 32));
        for (int p : held) sent.push_back(p);
        held.clear();
        flushed++, submits++;
    };
    for (int s = 0; s < subs; s++)
        for (int i = 0; i < parts_per_sub; i++, part++) {
            if (gpu_every && part % gpu_every == 0 && done < flushed) done++;
            if (!part_merge::active(static_on, merge)) { sent.push_back(part), submits++; continue; }
            held.push_back(part);
            const bool last = i == parts_per_sub - 1;
            if (held.size() >= part_merge::cap(merge, 32)) flush();
            if (!held.empty() && part_merge::end_flush(merge, last)) flush();
            if (!held.empty() && part_merge::gpu_short(done, flushed, merge)) flush();
            if (merge >= 2 && last) assert(held.empty());   // (never held past the submission's end)
        }
    flush();
    for (int i = 0; i < (int)sent.size(); i++) assert(sent[i] == i);   // (in order, none lost)
    assert((int)sent.size() == part);
    return submits;
}
int main() {
    assert(run(0, 8, 10, 1) == 80);                      // (off: a submit a part)
    assert(run(1, 8, 10, 1) == 80);                      // (1 is off too)
    const int busy = run(2, 8, 10, 4);                   // (GPU busy: one batch done per 4 parts)
    assert(busy < 80 && busy >= 40);
    const int busy4 = run(4, 8, 10, 8);
    assert(busy4 < busy && busy4 >= 20);
    assert(run(4, 8, 10, 1) == 80);                      // (GPU keeps up: nothing held, every part at once)
    assert(run(3, 1, 10, 0) == 10);                      // (one-part submissions: the last part goes at once)
    assert(part_merge::gpu_short(5, 6, 0) == false && part_merge::gpu_short(6, 6, 0) == true);
    assert(part_merge::gpu_short(5, 6, 2) == true && part_merge::gpu_short(4, 6, 2) == false);
    {   // (dropped batches: found while a slot may name one, the list kept short)
        part_merge::Dropped d;
        assert(!d.has(1));
        d.note(3, 16);
        assert(d.has(3) && !d.has(2) && !d.has(4));
        d.note(18, 16);                                  // (3 + 16 >= 18: a slot may still name 3)
        assert(d.has(3) && d.has(18));
        d.note(20, 16);                                  // (3 + 16 < 20: every slot waited for since)
        assert(!d.has(3) && d.has(18) && d.has(20) && d.v.size() == 2);
    }
    std::printf("part_merge selftest ok: submits off 80, merge2 %d, merge4 %d\n", busy, busy4);
    return 0;
}
#endif
