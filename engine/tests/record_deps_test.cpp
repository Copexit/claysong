// (RX_VK_RECORD_OVERLAP) The per-part dependency counter's rules: gpu/vk/record_deps.h. g++ -std=c++17 -I gpu/vk, run: exit 0
#include "record_deps.h"
#include <cassert>
#include <cstdio>
using namespace mkwvk::record_deps;
int main() {
    Ranges r;
    r.add(0x3000, 0x4000), r.add(0x1000, 0x2000), r.add(0x2000, 0x2800), r.add(0x8000, 0x9000);
    r.finish();
    assert(r.v.size() == 3 && r.v[0].first == 0x1000 && r.v[0].second == 0x2800);   // (adjacent merged)
    assert(r.overlaps(0x27ff, 0x2900) && !r.overlaps(0x2800, 0x3000) && r.overlaps(0, 0x1001) && !r.overlaps(0x9000, 0xa000));
    assert(r.overlaps(0x500, 0x10000) && r.bytes() == 0x1800 + 0x1000 + 0x1000);

    WriteLog w;
    w.add(10, 0x1000, 0x2000), w.add(10, 0x2000, 0x3000), w.add(20, 0x5000, 0x6000), w.add(30, 0x7000, 0x8000);
    assert(w.w.size() == 3);   // (a collection's next page joined)
    Ranges win = w.between(15, 25);
    assert(win.v.size() == 1 && win.overlaps(0x5000, 0x5001) && !win.overlaps(0x1000, 0x3000));
    w.prune(WriteLog::kKeepNs + 15);
    assert(w.w.size() == 2);

    assert(makespan({4, 4, 4, 4}, 1) == 16 && makespan({4, 4, 4, 4}, 2) == 8 && makespan({10, 1, 1, 1}, 2) == 10);
    assert(makespan({}, 3) == 0 && makespan({5}, 0) == 5);

    Signal s;
    s.part(0, 1'000'000), s.part(kPool | kBind, 2'000'000), s.part(kCpu, 3'000'000), s.part(kBind, 4'000'000);
    Counters c;
    c.add(s, 8192);
    assert(c.signals == 1 && c.parts == 4 && c.window_bytes == 8192);
    assert(c.dirty_tx == 2 && c.dirty_cpu_tex == 1 && c.dirty[0] == 1 && c.dirty[2] == 1 && c.dirty[3] == 2);
    assert(c.first_sum == 1 && c.last_sum == 2 && c.first_min == 1 && c.last_max == 2 && c.signals_dirty == 1);
    assert(c.ns_all == 10'000'000 && c.ns_clean_tx == 5'000'000 && c.ns_clean_cpu_tex == 7'000'000 && c.ns_clean_cpu == 7'000'000);
    assert(c.ns_max_part == 4'000'000 && c.ns_span[0] == makespan(s.ns, 2));

    // (the live hooks: counted only while open and on the replay's thread)
    g_window = r, g_part = 0;
    read(kCpu, 0x1000, 0x1001);
    assert(g_part == 0);   // (closed)
    g_thread = std::this_thread::get_id(), g_open = true;
    read(kCpu, 0x4000, 0x8000), read(kTex, 0x8800, 0x8900);
    assert(g_part == kTex);
    std::thread([] { read(kCpu, 0x1000, 0x2000); }).join();
    assert(g_part == kTex);   // (another thread's read not counted)
    std::puts("record_deps_test: OK");
    return 0;
}
