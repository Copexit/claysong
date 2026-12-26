// The preparation's adaptive pool (gpu/vk/prepare_workers.h decide / Pool, used by vk_draw.cpp prepare_pool): grow and park
// decisions from synthetic MemAvailable / RSS / thermal readings, parked workers on the condition variable, and every item
// done exactly once whatever the scheduling. No game, no GPU. tests/test_prepare_adaptive.py builds and runs it.
#include "../gpu/vk/prepare_workers.h"
#include "../gpu/vk/warm_bounded.h"

#include <atomic>
#include <cstdio>
#include <vector>

using namespace prepare_workers;

namespace {
int failures = 0;
void expect(bool ok, const char* what) {
    if (!ok) std::printf("FAIL: %s\n", what), failures++;
}
Reading at(uint64_t avail, uint64_t rss = 1000, int thermal = 0) {
    Reading r;
    r.avail_mb = avail, r.rss_mb = rss, r.thermal = thermal;
    return r;
}
Limits phone() {
    Limits l;
    l.max = 7, l.floor_mb = 600, l.grow_mb = 1500, l.margin_mb = 300;
    return l;
}

void decisions() {
    const Limits l = phone();
    expect(decide(2, 1000, at(3000), l) == 1, "plenty of memory, cool: one more");
    expect(decide(7, 1000, at(3000), l) == 0, "at the max: no more");
    expect(decide(2, 1000, at(1500), l) == 0, "at the grow watermark: held");
    expect(decide(2, 1000, at(1200), l) == 0, "between floor + margin and the watermark: held");
    expect(decide(2, 1000, at(899), l) == -1, "under floor + margin: one parked");
    expect(decide(1, 1000, at(100), l) == 0, "never under one worker");
    expect(decide(3, 1000, at(3000, 1000, kThermalModerate), l) == 0, "moderate heat: held");
    expect(decide(3, 1000, at(3000, 1000, kThermalSevere), l) == -1, "severe heat: one parked");
    expect(decide(3, 1000, at(3000, 1000, 5), l) == -1, "emergency heat: one parked");
    expect(decide(3, 1000, at(3000, 1000, kThermalUnknown), l) == 1, "unknown heat reads as cool");
    expect(decide(3, 1000, at(kUnknownMB), l) == 0, "unknown memory: no growth");
    expect(decide(3, 1000, at(kUnknownMB, 1000, kThermalSevere), l) == -1, "unknown memory, severe heat: parked");
    // (per-worker cost: 2 workers grew the RSS by 1400 MB, 700 each; 1600 available - 700 leaves 900 = floor + margin: no)
    expect(decide(2, 1000, at(1600, 2400), l) == 0, "a worker's measured cost would reach floor + margin: held");
    expect(decide(2, 1000, at(1700, 2400), l) == 1, "a worker's measured cost fits: one more");
    expect(decide(2, 3000, at(1700, 2400), l) == 1, "RSS under its start: no cost counted");
    // (Heimdall: anon + swap over the cap parks one whatever MemAvailable says; growth only while one more worker fits under it)
    Limits capped = l;
    capped.anon_cap_mb = 5120;
    Reading big = at(4000, 2400);
    big.anon_mb = 5200;
    expect(decide(4, 1000, big, capped) == -1, "anon + swap over the cap: one parked");
    expect(decide(1, 1000, big, capped) == 0, "over the cap: never under one worker");
    big.anon_mb = 4900;   // (per worker (2400 - 1000) / 2 = 700: 4900 + 700 passes the cap)
    expect(decide(2, 1000, big, capped) == 0, "under the cap but one more worker would pass it: held");
    big.anon_mb = 4000;
    expect(decide(2, 1000, big, capped) == 1, "one more worker fits under the cap: grows again");
    big.anon_mb = 9000;
    expect(decide(2, 1000, big, l) == 1, "cap 0: off, as before");
    expect(thermal_of_temp(30, true) == 0 && thermal_of_temp(44, true) == 2 && thermal_of_temp(50, true) == 4,
           "skin temperatures");
    expect(thermal_of_temp(70, false) == 0 && thermal_of_temp(96, false) == 3, "CPU temperatures");
}

void ticks() {
    std::vector<std::pair<unsigned, unsigned>> lines;
    Pool::Config c;
    c.adaptive = true, c.fixed = 2, c.start = 2, c.limits = phone(), c.log_ms = 0;
    c.log = [&](unsigned from, unsigned to, const Reading&) { lines.push_back({from, to}); };
    Pool p(c);
    expect(p.threads() == 7 && p.active() == 2, "starts at 2 of 7");
    for (int i = 0; i < 10; i++) p.tick(at(4000));
    expect(p.active() == 7, "grows one a tick up to the max");
    p.tick(at(800));
    p.tick(at(800));
    expect(p.active() == 5, "parks one a tick under pressure");
    for (int i = 0; i < 10; i++) p.tick(at(500));
    expect(p.active() == 1, "parks down to one");
    expect(lines.size() == 11 && lines.front() == std::make_pair(2u, 3u) && lines.back() == std::make_pair(2u, 1u),
           "each change logged (log_ms 0)");

    Pool::Config q = c;
    q.log_ms = 60000, lines.clear();
    Pool r(q);
    for (int i = 0; i < 5; i++) r.tick(at(4000));
    expect(lines.size() == 1 && lines[0] == std::make_pair(2u, 3u), "rate-limited: the first change, then quiet");

    Pool::Config f;
    f.fixed = 4;
    Pool fixed(f);
    fixed.tick(at(100));
    expect(fixed.threads() == 4 && fixed.active() == 4, "off: the step's own count, never changed");
}

// N items on the pool's threads while another thread moves the cap: each item once, its output as a serial run's, and never
// more in flight than the cap allowed at the item's start
void scheduling() {
    Pool::Config c;
    c.adaptive = true, c.fixed = 2, c.start = 2, c.limits = phone(), c.log_ms = 0;
    Pool p(c);
    p.tick(at(500));   // (one worker: the other six park)
    constexpr size_t n = 4000;
    std::vector<uint64_t> out(n, 0);
    std::vector<std::atomic<int>> times(n);
    std::atomic<size_t> next{0};
    std::atomic<int> in_flight{0}, over{0}, most{0};
    std::atomic<bool> grown{false};
    const auto worker = [&] {
        for (;;) {
            const Turn turn(p);
            const int now = ++in_flight;
            if (!grown.load() && now > 1) over++;
            int seen = most.load();
            while (now > seen && !most.compare_exchange_weak(seen, now)) {}
            const size_t i = next++;
            if (i >= n) {
                --in_flight;
                return;
            }
            out[i] = i * 2654435761u ^ (i >> 3);
            times[i]++;
            std::this_thread::sleep_for(std::chrono::microseconds(50));
            --in_flight;
        }
    };
    std::vector<std::thread> threads;
    for (unsigned i = 0; i < p.threads(); i++) threads.emplace_back(worker);
    while (next.load() < n / 4) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    grown = true;
    for (int i = 0; i < 6; i++) p.tick(at(4000));
    while (next.load() < n / 2) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    for (int i = 0; i < 6; i++) p.tick(at(500));   // (parked again, each between items)
    for (std::thread& t : threads) t.join();
    expect(over.load() == 0, "with one active, never two items in flight");
    expect(most.load() > 1, "grown, more than one item in flight");
    bool once = true, same = true;
    for (size_t i = 0; i < n; i++) once &= times[i] == 1, same &= out[i] == (i * 2654435761u ^ (i >> 3));
    expect(once, "each item done exactly once");
    expect(same, "the outputs are a serial run's");

    // (warm_bounded with the pool: the same items, and a stop honoured by the parked ones too)
    Pool w(c);
    std::vector<std::atomic<int>> warm(1000);
    const size_t done = warm_bounded::run_pooled(warm.size(), w, [&](size_t i) { warm[i]++; }, [] { return false; }, [&](size_t) {
        w.tick(at(4000));
    });
    bool all = done == warm.size();
    for (auto& t : warm) all &= t == 1;
    expect(all, "warm_bounded::run_pooled: every item once");
}

// The ticker thread on a synthetic sampler: grows, then parks when the memory drops, and stops with the pool
void ticker() {
    std::atomic<uint64_t> avail{4000};
    Pool::Config c;
    c.adaptive = true, c.start = 2, c.fixed = 2, c.limits = phone(), c.tick_ms = 2, c.log_ms = 0;
    c.sample = [&] { return at(avail.load()); };
    Pool p(c);
    for (int i = 0; i < 2000 && p.active() < 7; i++) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    expect(p.active() == 7, "the ticker grows to the max");
    avail = 700;
    for (int i = 0; i < 2000 && p.active() > 1; i++) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    expect(p.active() == 1, "the ticker parks down to one");
}
}  // namespace

int main() {
    decisions();
    ticks();
    scheduling();
    ticker();
    if (failures) return 1;
    std::printf("PASS: prepare adaptive workers\n");
    return 0;
}
