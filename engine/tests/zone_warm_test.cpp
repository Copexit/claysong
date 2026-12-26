// zone_warm (gpu/vk/zone_warm.h, RX_VK_ZONE_WARM): the Jaccard match, learning a visit into its zone or a new one, the zone cap,
// the file round trip and a torn file; then the cost of a match and a learn at the caps (the worker's, not the replay's).
// No game, no GPU.   c++ -std=c++20 -O2 tests/zone_warm_test.cpp -o /tmp/zw && /tmp/zw
#include "../gpu/vk/zone_warm.h"

#include <chrono>
#include <cstdio>
#include <filesystem>

namespace {
int failures = 0;
void expect(bool ok, const char* what) {
    if (!ok) std::printf("FAIL: %s\n", what), failures++;
}
std::vector<uint64_t> range(uint64_t a, uint64_t b) {
    std::vector<uint64_t> v;
    for (uint64_t k = a; k < b; k++) v.push_back(k * 0x9E3779B97F4A7C15ull);
    return v;
}
}   // namespace

int main() {
    using namespace zone_warm;
    std::vector<uint64_t> a = range(0, 100), b = range(50, 150);
    sort_unique(a), sort_unique(b);
    expect(jaccard(a, b) > 0.33 && jaccard(a, b) < 0.34, "jaccard 50 of 150");
    expect(jaccard(a, a) == 1.0 && jaccard({}, {}) == 0.0, "jaccard same / empty");

    std::vector<Zone> zones;
    double best = 0;
    expect(learn(zones, range(0, 100), range(0, 300), &best) == -1 && zones.size() == 1, "first visit: a new zone");
    expect(learn(zones, range(1000, 1100), range(1000, 1200), &best) == -1 && zones.size() == 2, "another zone: a new one");
    // (the first zone again, its signature 80% the same: merged, and moved last)
    expect(learn(zones, range(10, 110), range(250, 400), &best) == 0 && zones.size() == 2, "revisit: merged");
    expect(zones.back().keys.size() == 400 && zones.back().sign.size() == 100, "merged: keys united, signature kept");
    expect(match(zones, [] { auto s = range(1000, 1100); sort_unique(s); return s; }(), &best) == 0 && best == 1.0,
           "match finds the other zone");
    expect(match(zones, [] { auto s = range(5000, 5100); sort_unique(s); return s; }(), &best) == -1, "no match under kSame");
    // (keys duplicated in a visit count once)
    auto dup = range(1000, 1010);
    dup.insert(dup.end(), dup.begin(), dup.end());
    learn(zones, range(1000, 1100), dup, &best);
    expect(zones.back().keys.size() == 200, "duplicates once");

    const std::string path = (std::filesystem::temp_directory_path() / "zone_warm_test.bin").string();
    expect(write(path, zones), "written");
    const std::vector<Zone> back = read(path);
    expect(back.size() == 2 && back[0].keys == zones[0].keys && back[1].sign == zones[1].sign, "read back as written");
    std::filesystem::resize_file(path, std::filesystem::file_size(path) - 5);   // (torn in the last zone)
    expect(read(path).size() == 1, "a torn zone ends the read, those before it kept");
    std::filesystem::remove(path);
    expect(read(path).empty(), "no file: no zones");

    // (the caps: kMaxZones zones, the least recently learned dropped; a zone at kMaxKeys keeps what it had)
    zones.clear();
    for (uint64_t z = 0; z < kMaxZones + 3; z++) learn(zones, range(z * 100000, z * 100000 + 2048), range(z * 100000, z * 100000 + 8000), &best);
    expect(zones.size() == kMaxZones, "zone cap");
    expect(match(zones, [] { auto s = range(0, 2048); sort_unique(s); return s; }(), &best) == -1, "the oldest zone dropped");
    learn(zones, range(300000, 302048), range(400000000, 400000500), &best);
    expect(zones.back().keys.size() == 8000, "a zone past kMaxKeys keeps what it had");

    // (the cost at the caps: 64 zones of 2048-key signatures, 8000 keys each)
    auto sign = range(6400000, 6402048);
    sort_unique(sign);
    const auto t0 = std::chrono::steady_clock::now();
    int m = 0;
    for (int i = 0; i < 100; i++) m += match(zones, sign, &best);
    const double match_us = std::chrono::duration<double, std::micro>(std::chrono::steady_clock::now() - t0).count() / 100;
    const auto t1 = std::chrono::steady_clock::now();
    for (int i = 0; i < 20; i++) learn(zones, range(6400000, 6402048), range(6400000, 6408000), &best);
    const double learn_us = std::chrono::duration<double, std::micro>(std::chrono::steady_clock::now() - t1).count() / 20;
    std::printf("cost at the caps (64 zones, 2048-key signatures, 8000 keys): match %.0f us, learn %.0f us (worker thread)\n",
                match_us, learn_us);
    expect(m >= 0 && best == 1.0, "the zone of that signature matched");
    if (failures) return std::printf("%d FAILED\n", failures), 1;
    std::printf("PASS: zone_warm\n");
}
