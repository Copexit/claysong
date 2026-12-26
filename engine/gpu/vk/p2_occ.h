// RX_VK_P2_OCC_SKIP / RX_VK_P2_OCC_BOX (phase 2). Game-free:
// vk_replay.cpp hands it the occlusion runs, tests/p2_occ_test.cpp runs it.
//
// The game culls with samples-passed queries: a run of draws between a counter reset and its report, one GPU query
// (RX_VK_OCC_COALESCE). On Adreno, Turnip ends each query inside a render pass with a wait for idle (tu_query_pool.cc
// emit_end_occlusion_query -> emit_counter_barrier) in the pass's draw stream, run once per tile, and a begin or end
// dirties the LRZ and FS-disable state of the next draw. The prepass program ffb53ed1 costs 5.15 us a draw in the main
// pass (483 draws, 2.49 ms, Wave_309 PT=2) and ~0.6 us a draw in the shadow cascades, where it has no queries.
//
// A run whose last count was not 0 goes without its query until n presents after its last test; its report reads that
// last count (not 0: "visible", as the 4096 the replay writes for every report before its count is known), so a report
// the game reads as an amount does not jump between 4096 and the count from test to test. Drawn as visible, an object that has meanwhile become hidden is still hidden by its own depth test:
// the scene's picture is the same; only its culling waits for the next test (at most n presents). The exception is a
// report the game reads as an amount (the sun's visibility reads the count): such a run is no prepass, so the depth
// writing kind (SKIP) leaves it alone; BOX (query-only runs) may meet it.
//
// A run is known by its first draw's geometry, the depth target, its kind and the how-many-th run with that geometry
// in this frame. A key that names another object next frame (the game's list changed) only makes that one drawn as
// visible: never left out. Each key is tested again n presents after its last test, so the tests spread over the
// presents (no frame is all tests).
//
// RX_VK_P2_OCC_GROUP=<n> (wave 3): a depth-writing run whose last count was 0 (known hidden) shares one GPU query with the
// hidden runs right before it, up to n runs: one query end (one wait for idle a bin) for the lot. A sum of 0 is each
// run's 0 (exact); a sum not 0 is written to every run of the group, so a hidden one is drawn as visible for a frame
// (its own prepass depth still hides it: the picture is the same) and learns "not 0", so it is tested alone next frame.
#pragma once

#include <cstdint>
#include <cstdio>
#include <mutex>
#include <unordered_map>

namespace p2_occ {

inline uint64_t mix(uint64_t h, uint64_t v) {
    h ^= v + 0x9E3779B97F4A7C15ull + (h << 6) + (h >> 2);
    return h * 0xff51afd7ed558ccdull;
}

enum Kind { kDepth = 0, kBox = 1 };   // (the run's first draw writes depth / writes nothing: query only)

struct Stats {
    uint64_t runs[2]{}, skipped[2]{}, tested[2]{};
    uint64_t visible = 0, zero = 0;   // (counts learnt: not 0 / 0)
    uint64_t hidden = 0, joined = 0;  // (RX_VK_P2_OCC_GROUP: runs known hidden at their start, and those that joined a group)
    uint64_t frames = 0;
};

class Table {
public:
    static constexpr size_t kMax = 1 << 15;   // (keys held)

    /// A run's first draw: kind, geometry geo (0: not known, never skipped), period n (0: off). Returns the key to
    /// learn its count under (0: none); skip true when its query is left out, then last = its last count (not 0).
    /// hidden (RX_VK_P2_OCC_GROUP; given: the key is kept even with n off): set when its last count learnt was 0
    uint64_t run(Kind kind, uint64_t geo, int n, bool& skip, uint64_t* last = nullptr, bool* hidden = nullptr) {
        skip = false;
        if (hidden) *hidden = false;
        if (!geo || (n < 2 && !hidden)) return 0;
        std::lock_guard lk(mu_);
        stats_.runs[kind]++;
        const uint64_t g = mix(geo, (uint64_t)kind + 1);
        const uint64_t key = mix(g, ++ord_[g]) | 1;
        // ponytail: the whole table goes at the cap (every run tested again once); per-key ageing if it ever fills
        if (map_.size() >= kMax && !map_.count(key)) map_.clear();
        Entry& e = map_[key];
        if (n >= 2 && e.count && frame_ - e.tested < (uint64_t)n) {
            stats_.skipped[kind]++;
            skip = true;
            if (last) *last = e.count;
            return 0;
        }
        e.tested = frame_;
        stats_.tested[kind]++;
        if (hidden && e.known && !e.count) *hidden = true, stats_.hidden++;
        return key;
    }
    /// The count of a tested run, once the GPU has it
    void learn(uint64_t key, uint64_t count) {
        if (!key) return;
        std::lock_guard lk(mu_);
        auto it = map_.find(key);
        if (it == map_.end()) return;
        it->second.count = count, it->second.known = true;
        (count ? stats_.visible : stats_.zero)++;
    }
    /// A frame ends (a present, or a replay of one): the run numbering starts again
    void frame_end() {
        std::lock_guard lk(mu_);
        ord_.clear();
        frame_++;
        stats_.frames++;
    }
    void joined() {
        std::lock_guard lk(mu_);
        stats_.joined++;
    }
    Stats take() {
        std::lock_guard lk(mu_);
        Stats s = stats_;
        stats_ = Stats{};
        return s;
    }

private:
    struct Entry {
        uint64_t tested = 0;   // (the frame of its last test)
        uint64_t count = 0;    // (its last count learnt; 0: hidden or not known)
        bool known = false;    // (a count was learnt)
    };
    std::mutex mu_;
    std::unordered_map<uint64_t, Entry> map_;
    std::unordered_map<uint64_t, uint32_t> ord_;   // (this frame's runs by geometry and kind)
    uint64_t frame_ = 1;
    Stats stats_;
};

/// (occ_collect) a waiting report's queries [f, f + n) continue the batch [batch_first, end): they start at its end, or
/// (RX_VK_P2_OCC_GROUP) they are the batch's last query, which the runs of a group share
inline bool batch_next(uint64_t batch_first, uint64_t end, uint64_t f, uint64_t n) {
    return f == end || (n && f >= batch_first && f + n == end);
}

// RX_VK_P2_OCC_PRE_MDI=1 (wave 6): the depth-writing (prepass) runs counted by the occlusion MDI batch, with no GPU query.
// Its fragment shader (vk_shader.cpp build_occ_mdi_fs_spirv) has early fragment tests and adds one per fragment that passes
// the depth (and stencil) test: a samples-passed count at 1 sample, made per bin with no wait for idle. The draws keep their
// depth writes (dynamic state), in the same order at the same place in the pass, so each sees the depth the query saw.
// Two rules keep every run counted whole in one place, so a count is never short (never a false 0):
//  - pre_offer: a run's first draw is offered only when none of its run is on a GPU query yet;
//  - pre_cut: the batch ends at its last report; a run the batch's end would cut goes to the query path whole.
enum PreOffer { kPreOk = 0, kPreQueryOpen = 1, kPrePassClosed = 2 };
/// run_draws / run_queries: the open run's draws and queries on the GPU query path so far; group_held: a held
/// RX_VK_P2_OCC_GROUP query; pass_open / pass_reopens: the draw finds its pass open as is (else the draw path's pass scan,
/// which the batch skips, would run first)
inline PreOffer pre_offer(uint64_t run_draws, uint64_t run_queries, bool group_held, bool pass_open, bool pass_reopens) {
    if (run_draws || run_queries || group_held) return kPreQueryOpen;
    if (!pass_open || pass_reopens) return kPrePassClosed;
    return kPreOk;
}
struct PreScan {   // (what the batch scan took: draw items, consumed ops, reports)
    uint32_t items = 0, ops = 0, reports = 0;
};
/// took: the scan's end; at_report: the same right after its last report. false: no whole run, no batch
inline bool pre_cut(PreScan& took, const PreScan& at_report) {
    if (!at_report.reports || !at_report.items) return false;
    took = at_report;
    return true;
}

// The occlusion MDI batch's counts (occ_mdi_collect): a batch's slots hold its count once its pass-end copy has landed (its
// availability word) or its submission is done. In bench_replay (RX_VK_REPLAY_AB) the recordings carry a value already reached,
// so "its submission is done" says nothing: a count read then is the slots' zeroes from occ_mdi_alloc_slots (the pass is
// often still open), a false 0 that the frame's next render condition reads, and the object's main draws are left out.
/// batch_avail: the batch's availability word; values_reached: inside bench_replay; value, done: its submission, the GPU's
inline bool mdi_count_ready(bool batch_avail, bool values_reached, uint64_t value, uint64_t done) {
    return batch_avail || (!values_reached && value && done >= value);
}
/// ... and its slots freed (live: its submission done, as before; bench_replay: its copy landed)
inline bool mdi_slots_free(bool batch_avail, bool values_reached, uint64_t value, uint64_t done) {
    return values_reached ? batch_avail : done >= value;
}

/// One summary line (buf: at least 400 bytes)
inline int format(char* buf, size_t n, const Stats& s, int skip_n, int box_n, int group_n = 0) {
    const double f = s.frames ? (double)s.frames : 1.0;
    return snprintf(buf, n,
                    "vk: RX_VK_P2_OCC_SKIP=%d RX_VK_P2_OCC_BOX=%d RX_VK_P2_OCC_GROUP=%d, %llu frames, a frame: depth-writing runs %.1f "
                    "(query left out %.1f, tested %.1f, known hidden %.1f, joined a group %.1f), query-only runs %.1f (left out %.1f, "
                    "tested %.1f); counts learnt %.1f not 0, %.1f 0",
                    skip_n, box_n, group_n, (unsigned long long)s.frames, s.runs[kDepth] / f, s.skipped[kDepth] / f,
                    s.tested[kDepth] / f, s.hidden / f, s.joined / f, s.runs[kBox] / f, s.skipped[kBox] / f, s.tested[kBox] / f,
                    s.visible / f, s.zero / f);
}

}  // namespace p2_occ
