// (claysong) How many workers the shader preparation's first part runs on (vk_draw.cpp prepare_run: every program translated,
// and the driver's compile of each compute program's variants, for its cache).
//
// Half the CPUs (half_cpus), as before, unless the process heap is the segment heap (builder/crates/build-compile/src/generated/res.rs's heapType). The
// driver's compiler allocates and frees from every worker at once, through the process heap: on the NT heap the workers queue
// on its one lock (sampled on AMD's Windows driver 26.10.1: amdvlk64.dll -> RtlAllocateHeap / RtlFreeHeap ->
// RtlEnterCriticalSection, 76% of the workers' samples waiting), so 12 workers on a 6-core, 12-thread Ryzen 5 5600 kept 3.75
// CPUs busy and were slower than 6. On the segment heap 12 workers kept 11 busy, and the part took 904 s against 1,466 s
// with 6 on the NT heap (RX 6700 XT, a cold prepare). So with the segment heap every usable CPU gets a worker, as far as
// the free memory allows: each worker more held 0.4-0.5 GB more at the peak (6 more: 8.9 -> 11.3 GB private on one build,
// 9.0 -> 12.1 GB on another), and a worker is added only for each kPerWorkerMB free past kReserveMB. Without it (Linux, a
// Windows before 10 2004 that ignores the manifest, a build without it) the count is half_cpus, as before.
#pragma once

#include <algorithm>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <mutex>
#include <thread>

namespace prepare_workers {

constexpr uint64_t kReserveMB = 4096;    // (physical memory left to the rest of the PC)
constexpr uint64_t kPerWorkerMB = 768;   // (a worker past half the CPUs, each: measured 400-520 MB at the peak, with room)
constexpr unsigned kMaxWorkers = 32;

/// half: half_cpus(); usable: usable_cpus(); avail_mb: physical memory free now (MB); segment: the process heap is the segment
/// heap. At least 1, at most kMaxWorkers
inline unsigned count(unsigned half, unsigned usable, uint64_t avail_mb, bool segment) {
    const unsigned base = std::clamp(half, 1u, kMaxWorkers);
    if (!segment || usable <= base) return base;
    const uint64_t room = avail_mb > kReserveMB ? (avail_mb - kReserveMB) / kPerWorkerMB : 0;
    const uint64_t extra = std::min<uint64_t>(room, (uint64_t)(usable - base));
    return (unsigned)std::min<uint64_t>(base + extra, kMaxWorkers);
}

/// The process heap's header (GetProcessHeap()): the segment heap's has 0xDDEEDDEE at byte 16, the NT heap's 0xFFEEFFEE (Windows'
/// own layouts, not a documented interface: checked on Windows 11 26200 with and without the manifest's heapType; anything
/// else reads as not the segment heap, which is the old worker count)
inline bool segment_heap_signature(const void* heap) {
    if (!heap) return false;
    uint32_t sig = 0;
    const unsigned char* h = static_cast<const unsigned char*>(heap);
    for (int i = 0; i < 4; i++) sig |= (uint32_t)h[16 + i] << (8 * i);
    return sig == 0xDDEEDDEEu;
}

// (claysong) The adaptive pool every parallel preparation step shares (vk_draw.cpp prepare_pool: the programs' translation, the
// state list's two parts, warm_computes_apart, warm_libraries, precompile_warm's noted pipelines). A step spawns threads()
// threads, and a thread takes an item only inside a Turn: at most active() at once, the rest parked on a condition variable.
// Every tick_ms the pool samples MemAvailable, its own RSS and the thermal status: one worker more while the memory and the heat
// allow it (decide), one fewer under pressure. A worker parks only between items (it finishes the one in hand), and which items
// are done is the step's own shared counter's, so only the scheduling changes. Off: threads() is the step's own count and a
// Turn costs nothing, the old behaviour. RX_VK_PREPARE_ADAPTIVE: 1 on Android, 0 elsewhere
constexpr uint64_t kUnknownMB = UINT64_MAX;
constexpr int kThermalUnknown = -1, kThermalModerate = 2, kThermalSevere = 3;   // (PowerManager.THERMAL_STATUS_*: 0 none .. 6)

struct Reading {
    uint64_t avail_mb = kUnknownMB;   // (MemAvailable, the cgroup's if less)
    uint64_t rss_mb = 0;              // (the process's resident set)
    uint64_t anon_mb = 0;             // (RssAnon + VmSwap of /proc/self/status: what Samsung's Heimdall counts, 6 GiB kills)
    int thermal = kThermalUnknown;    // (THERMAL_STATUS_*; unknown reads as cool)
};
struct Limits {
    unsigned max = 1;           // (RX_VK_PREPARE_WORKERS_MAX: usable CPUs - 1)
    uint64_t floor_mb = 600;    // (RX_VK_PREPARE_FLOOR_MB)
    uint64_t grow_mb = 1500;    // (RX_VK_PREPARE_GROW_MB: no worker added at or under it)
    uint64_t margin_mb = 300;   // (RX_VK_PREPARE_MARGIN_MB: kept over the floor)
    uint64_t anon_cap_mb = 0;   // (RX_VK_PREPARE_ANON_CAP_MB: 5120 on Android, 0 = off)
};

/// The controller's one decision: +1 a worker more, -1 one parked, 0 as it is. rss0_mb: the RSS when the step began, so
/// (rss - rss0) / active is what a worker has cost so far, and one more must still leave floor + margin. Under floor + margin,
/// or severe heat, or the process's anon + swap over anon_cap_mb: one fewer, never under one (a worker parks after its item,
/// none is killed). Growth again only while one more worker's cost stays under the cap. Unknown memory: no growth
inline int decide(unsigned active, uint64_t rss0_mb, const Reading& r, const Limits& l) {
    const bool known = r.avail_mb != kUnknownMB;
    const bool over_cap = l.anon_cap_mb && r.anon_mb > l.anon_cap_mb;
    if (r.thermal >= kThermalSevere || over_cap || (known && r.avail_mb < l.floor_mb + l.margin_mb)) return active > 1 ? -1 : 0;
    if (!known || active >= l.max || r.avail_mb <= l.grow_mb || r.thermal >= kThermalModerate) return 0;
    const uint64_t per_worker = r.rss_mb > rss0_mb ? (r.rss_mb - rss0_mb) / std::max(active, 1u) : 0;
    if (l.anon_cap_mb && r.anon_mb + per_worker > l.anon_cap_mb) return 0;
    return r.avail_mb > l.floor_mb + l.margin_mb + per_worker ? 1 : 0;
}

/// A thermal zone's temperature (degrees C) as a THERMAL_STATUS_*, by the skin's limits or the CPU's.
/// ponytail: fixed thresholds; the app's own status (RX_VK_PREPARE_THERMAL_FILE) is preferred where it writes one
inline int thermal_of_temp(int c, bool skin) {
    static constexpr int kSkin[4] = {40, 43, 46, 49}, kCpu[4] = {75, 85, 95, 105};   // (light, moderate, severe, critical)
    const int* t = skin ? kSkin : kCpu;
    int s = 0;
    while (s < 4 && c >= t[s]) s++;
    return s;
}

class Pool {
public:
    struct Config {
        bool adaptive = false;
        unsigned fixed = 1;   // (off: the step's own count)
        unsigned start = 1;   // (on: active at first)
        Limits limits;
        std::function<Reading()> sample;                                        // (null: no ticker, tick() by hand)
        std::function<void(unsigned from, unsigned to, const Reading&)> log;   // (at most one a log_ms)
        unsigned tick_ms = 500, log_ms = 2000;
    };
    explicit Pool(Config c) : c_(std::move(c)) {
        if (!c_.adaptive) return;
        c_.limits.max = std::max(1u, c_.limits.max);
        cap_ = logged_ = std::clamp(c_.start, 1u, c_.limits.max);
        if (!c_.sample) return;
        rss0_ = c_.sample().rss_mb;
        ticker_ = std::thread([this] {
            std::unique_lock lk(tick_mu_);
            while (!tick_cv_.wait_for(lk, std::chrono::milliseconds(c_.tick_ms), [this] { return quit_; })) {
                lk.unlock();
                tick(c_.sample());
                lk.lock();
            }
        });
    }
    ~Pool() { finish(); }
    /// The ticker stopped (the step's threads joined: nothing more to decide)
    void finish() {
        if (!ticker_.joinable()) return;
        {
            std::lock_guard lk(tick_mu_);
            quit_ = true;
        }
        tick_cv_.notify_all();
        ticker_.join();
    }
    Pool(const Pool&) = delete;
    Pool& operator=(const Pool&) = delete;
    unsigned threads() const { return c_.adaptive ? c_.limits.max : std::max(1u, c_.fixed); }
    unsigned active() const {
        std::lock_guard lk(mu_);
        return c_.adaptive ? cap_ : threads();
    }
    void enter() {
        if (!c_.adaptive) return;
        std::unique_lock lk(mu_);
        cv_.wait(lk, [this] { return running_ < cap_; });
        running_++;
    }
    void leave() {
        if (!c_.adaptive) return;
        {
            std::lock_guard lk(mu_);
            running_--;
        }
        cv_.notify_one();   // (a parked worker, or the next one in line once a step's queue is empty)
    }
    /// One controller step on a reading (the ticker's; public for tests/prepare_adaptive_test.cpp)
    void tick(const Reading& r) {
        unsigned from = 0, to = 0;
        {
            std::lock_guard lk(mu_);
            cap_ += decide(cap_, rss0_, r, c_.limits);
            const auto now = std::chrono::steady_clock::now();
            if (cap_ != logged_ && now - logged_at_ >= std::chrono::milliseconds(c_.log_ms))
                from = logged_, to = logged_ = cap_, logged_at_ = now;
        }
        cv_.notify_all();
        if (from != to && c_.log) c_.log(from, to, r);
    }

private:
    Config c_;
    mutable std::mutex mu_;
    std::condition_variable cv_;
    unsigned cap_ = 1, running_ = 0, logged_ = 1;
    uint64_t rss0_ = 0;
    std::chrono::steady_clock::time_point logged_at_{};
    std::mutex tick_mu_;
    std::condition_variable tick_cv_;
    bool quit_ = false;
    std::thread ticker_;
};

/// A worker's hold on one item: taken before it picks the item, let go after it (parked here while the pool has fewer active)
struct Turn {
    Pool& p;
    explicit Turn(Pool& pool) : p(pool) { p.enter(); }
    ~Turn() { p.leave(); }
    Turn(const Turn&) = delete;
    Turn& operator=(const Turn&) = delete;
};

}  // namespace prepare_workers
