// (RX_VK_RECORD_OVERLAP, live, default off) Per-part dependency counter of a CPU signal's replay, counters only.
//
// A queue stops at a wait for an event the CPU signals; at the signal its rest is replayed serially in ~32 parts. The
// transactional early replay (branch txreplay) aborted 600 of 600 on 'pages': the stopped work read pages the game wrote
// between the stop and the signal (the window). This asks the same per part: which parts read a window page, by what
//  - cpu:  a CPU read of guest memory by the replay (host->gpu_read, memory_read_as_submitted): its bytes shape the command
//          buffer (handles, descriptors, shader control), so the part must be recorded after the signal;
//  - tex:  a texture's memory looked at (the texture checks): its upload decision; an early part would need its upload again;
//  - pool: a pool bound or its mirror synced, the whole pool (the tx's set): the command buffer holds only the buffer and the
//          offset, the bytes go in through the mirror sync in the upload command buffer, which can be made again at the signal;
//  - bind: the bound range alone (a finer view of pool).
// The tx's page set is cpu | tex | pool. A part clean of cpu (and tex) could be recorded at the stop, with its mirror syncs
// (and uploads) made again at the signal. Reads are counted on the thread that runs the signal's replay only (the tx's own
// rule: its recordings were made on one thread). Writes are the CPU's pages as collected (collections, stamps, captures),
// time-stamped; the window is those collected between the queue's stop and its signal. Kept apart from the renderer so the
// rules are checked alone (tests/record_deps_test.cpp)
#pragma once

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <mutex>
#include <thread>
#include <utility>
#include <vector>

namespace mkwvk::record_deps {

enum Kind : unsigned { kCpu = 1, kTex = 2, kPool = 4, kBind = 8 };
constexpr unsigned kTxSet = kCpu | kTex | kPool;

/// [lo, hi) ranges; finish() sorts and merges them, overlaps() needs it
struct Ranges {
    std::vector<std::pair<uint64_t, uint64_t>> v;
    void add(uint64_t lo, uint64_t hi) {
        if (lo < hi) v.push_back({lo, hi});
    }
    void finish() {
        std::sort(v.begin(), v.end());
        size_t o = 0;
        for (const auto& r : v)
            if (o && r.first <= v[o - 1].second) v[o - 1].second = std::max(v[o - 1].second, r.second);
            else v[o++] = r;
        v.resize(o);
    }
    bool overlaps(uint64_t lo, uint64_t hi) const {
        auto it = std::upper_bound(v.begin(), v.end(), std::pair<uint64_t, uint64_t>{lo, ~0ull});   // (first range starting past lo)
        if (it != v.begin() && std::prev(it)->second > lo) return true;
        return it != v.end() && it->first < hi;
    }
    uint64_t bytes() const {
        uint64_t b = 0;
        for (const auto& r : v) b += r.second - r.first;
        return b;
    }
};

/// The CPU's writes as collected, time-stamped (ns), the newest kKeepNs
struct WriteLog {
    static constexpr int64_t kKeepNs = 1'000'000'000;
    struct W {
        int64_t t;
        uint64_t lo, hi;
    };
    std::vector<W> w;
    void add(int64_t t, uint64_t lo, uint64_t hi) {
        if (!w.empty() && w.back().hi == lo && w.back().t == t) w.back().hi = hi;   // (a collection's next page)
        else w.push_back({t, lo, hi});
    }
    /// those collected in [t0, t1], merged
    Ranges between(int64_t t0, int64_t t1) const {
        Ranges r;
        for (const W& x : w)
            if (x.t >= t0 && x.t <= t1) r.add(x.lo, x.hi);
        r.finish();
        return r;
    }
    void prune(int64_t now) {
        w.erase(std::remove_if(w.begin(), w.end(), [&](const W& x) { return x.t < now - kKeepNs; }), w.end());
    }
};

/// One signal's parts as they end: what each read of the window and how long it took to record
struct Signal {
    std::vector<unsigned> kinds;   // (per part: Kind bits of the window pages it read)
    std::vector<int64_t> ns;       // (per part: from the part before's end, or the signal, to its own)
    void part(unsigned k, int64_t t) { kinds.push_back(k), ns.push_back(t); }
};

/// In-order list scheduling: each part, in order, goes to the worker free first; the time the last one ends. What N recording
/// threads would make of these parts with no serial work at all (a bound: the walk and the submits come on top)
inline int64_t makespan(const std::vector<int64_t>& ns, int workers) {
    if (workers < 1) workers = 1;
    std::vector<int64_t> free_at((size_t)workers, 0);
    int64_t end = 0;
    for (int64_t d : ns) {
        auto w = std::min_element(free_at.begin(), free_at.end());
        *w += d, end = std::max(end, *w);
    }
    return end;
}

/// Sums over the signals since the last line
struct Counters {
    static constexpr int kReportEvery = 600;
    int64_t signals = 0, parts = 0, window_bytes = 0;
    int64_t dirty[4] = {}, dirty_tx = 0, dirty_cpu_tex = 0;    // (parts reading window pages: by kind; by the tx's set; by cpu | tex)
    int64_t signals_dirty = 0, first_sum = 0, last_sum = 0;    // (signals with a tx-set part: the first's and the last's index)
    int64_t first_min = -1, last_max = -1;
    int64_t ns_all = 0, ns_clean_tx = 0, ns_clean_cpu_tex = 0, ns_clean_cpu = 0, ns_max_part = 0;
    int64_t ns_span[3] = {};   // (makespan on 2, 3, 4 workers)
    void add(const Signal& s, uint64_t window) {
        signals++, window_bytes += (int64_t)window;
        int first = -1, last = -1;
        for (size_t i = 0; i < s.kinds.size(); i++) {
            const unsigned k = s.kinds[i];
            const int64_t t = s.ns[i];
            parts++, ns_all += t, ns_max_part = std::max(ns_max_part, t);
            for (int b = 0; b < 4; b++) dirty[b] += (k >> b) & 1;
            if (k & kTxSet) {
                dirty_tx++;
                if (first < 0) first = (int)i;
                last = (int)i;
            } else ns_clean_tx += t;
            if (k & (kCpu | kTex)) dirty_cpu_tex++;
            else ns_clean_cpu_tex += t;
            if (!(k & kCpu)) ns_clean_cpu += t;
        }
        if (first >= 0) {
            signals_dirty++, first_sum += first, last_sum += last;
            first_min = first_min < 0 ? first : std::min<int64_t>(first_min, first);
            last_max = std::max<int64_t>(last_max, last);
        }
        for (int w = 0; w < 3; w++) ns_span[w] += makespan(s.ns, w + 2);
    }
};

// ---- the live state (vk_replay.cpp ro_*, the hooks in vk_memory.cpp and vk_texture.cpp)
inline std::atomic<bool> g_log{false};    // (the flag on: writes logged)
inline std::atomic<bool> g_open{false};   // (a signal's replay open: reads counted on g_thread)
inline std::atomic<std::thread::id> g_thread;   // (the signal's replay thread)
inline std::mutex g_mu;                   // (g_writes, g_window, g_part)
inline WriteLog g_writes;
inline Ranges g_window;
inline unsigned g_part = 0;               // (the Kind bits of the part being recorded)

inline int64_t now_ns() {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}
/// The CPU's pages as collected (a collection, a stamp, a capture's pages)
inline void write(uint64_t lo, uint64_t hi) {
    if (!g_log.load(std::memory_order_relaxed) || hi <= lo) return;
    const int64_t t = now_ns();
    std::lock_guard lk(g_mu);
    g_writes.add(t, lo, hi);
}
/// A read of guest memory [lo, hi) by the signal's replay
inline void read(unsigned kind, uint64_t lo, uint64_t hi) {
    if (!g_open.load(std::memory_order_relaxed) || hi <= lo || std::this_thread::get_id() != g_thread.load(std::memory_order_relaxed)) return;
    std::lock_guard lk(g_mu);
    if (!(g_part & kind) && g_window.overlaps(lo, hi)) g_part |= kind;
}

}   // namespace mkwvk::record_deps
