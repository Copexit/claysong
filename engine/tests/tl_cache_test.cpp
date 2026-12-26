// RX_VK_TL_CACHE (TlCache): a timeline check answers from the highest value the driver returned only when that reaches the
// point, never says a point is done that the driver has not reported, and asks the driver every time when off.
// Build: g++ -std=c++20 -O1 -pthread -I gpu/vk tests/tl_cache_test.cpp -o /tmp/tlc && /tmp/tlc
#include "vk_tl_cache.h"
#include <cassert>
#include <cstdio>
#include <thread>
#include <vector>
using mkwvk::TlCache;
int main() {
    TlCache c;
    uint64_t gpu = 5;
    int asked = 0;
    auto q = [&] { asked++; c.note(gpu); return gpu; };
    assert(!c.at_least(6, true, q) && asked == 1);   // (nothing known: asks, 5 < 6)
    assert(c.at_least(5, true, q) && asked == 1);    // (5 known: no query)
    assert(c.at_least(3, true, q) && asked == 1);
    assert(c.at_least(5, false, q) && asked == 2);   // (off: always asks)
    gpu = 9;
    assert(c.at_least(9, true, q) && asked == 3);    // (above known: asks and learns 9)
    c.note(4);                                       // (an older value read late: never lowers it)
    assert(c.known.load() == 9);
    assert(c.queries.load() == 4 && c.hits.load() == 2);
    // fetch-max under threads: the result is the highest value noted
    TlCache m;
    std::vector<std::thread> ts;
    for (int t = 0; t < 8; t++)
        ts.emplace_back([&m, t] { for (uint64_t v = 0; v < 100000; v++) m.note(v * 8 + t); });
    for (auto& t : ts) t.join();
    assert(m.known.load() == 99999 * 8 + 7 && m.queries.load() == 800000);
    std::puts("tl_cache_test: ok");
}
