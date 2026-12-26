// RX_VK_MESHCONV_MERGE (mesh_conv::group_copies): a batch's copies as one call per source buffer write exactly the bytes the
// runs did (every destination byte gets the same source byte), keep the runs when off or when two destinations overlap.
// Build: g++ -std=c++20 -O1 -I gpu/vk tests/mesh_conv_merge_test.cpp -o /tmp/mcm && /tmp/mcm
#include "mesh_conv.h"
#include <cassert>
#include <cstdio>
#include <map>
#include <random>
struct R {
    uint64_t srcOffset, dstOffset, size;
};
using Calls = std::vector<mesh_conv::CopyCall<int>>;
// dst byte -> (buffer, src byte), applying the calls in order (a later write wins: compared only where no byte has two writers)
static std::map<uint64_t, std::pair<int, uint64_t>> apply_calls(const Calls& calls, const std::vector<R>& rs) {
    std::map<uint64_t, std::pair<int, uint64_t>> m;
    for (const auto& c : calls)
        for (size_t k = 0; k < c.count; k++)
            for (uint64_t b = 0; b < rs[c.first + k].size; b++) m[rs[c.first + k].dstOffset + b] = {c.src, rs[c.first + k].srcOffset + b};
    return m;
}
int main() {
    std::mt19937 rng(7);
    for (int t = 0; t < 2000; t++) {
        const int n = 1 + rng() % 30, nbuf = 1 + rng() % 4;
        std::vector<int> src;
        std::vector<std::pair<size_t, size_t>> spans;
        std::vector<R> regions;
        uint64_t ring = 0;
        const bool clash = t % 10 == 9;   // (a ring that came round inside the batch: two copies on the same bytes)
        for (int i = 0; i < n; i++) {
            src.push_back((int)(rng() % nbuf));
            const size_t k = 1 + rng() % 3;
            spans.push_back({regions.size(), k});
            for (size_t j = 0; j < k; j++) regions.push_back({rng() % 4096 * 4, (clash && i == n - 1 ? 0 : ring) + j * 12, 4});
            ring += 48;
        }
        Calls runs, merged;
        std::vector<R> rr, mr;
        mesh_conv::group_copies(src, spans, regions, false, runs, rr);
        mesh_conv::group_copies(src, spans, regions, true, merged, mr);
        size_t expect_runs = 1;   // (as always: a call per run of one buffer)
        for (int i = 1; i < n; i++) expect_runs += src[i] != src[i - 1];
        assert(runs.size() == expect_runs && rr.size() == regions.size() && mr.size() == regions.size());
        for (size_t i = 0; i < rr.size(); i++)
            assert(rr[i].srcOffset == regions[i].srcOffset && rr[i].dstOffset == regions[i].dstOffset);   // (off: identical)
        if (clash && n > 1) {
            assert(merged.size() == runs.size());   // (overlap: the runs kept)
            continue;
        }
        std::map<int, int> distinct;
        for (int s : src) distinct[s]++;
        assert(merged.size() == distinct.size());   // (on: one call per buffer)
        assert(apply_calls(merged, mr) == apply_calls(runs, rr));   // (same bytes from the same sources)
        for (size_t c = 1; c < merged.size(); c++) assert(merged[c].src != merged[c - 1].src);
    }
    // buffers alternating draw by draw, one 4-byte region each (the u_trace runs of 4-byte copies, if that is their cause): 23 calls -> 2
    std::vector<int> src;
    std::vector<std::pair<size_t, size_t>> spans;
    std::vector<R> regions;
    for (int i = 0; i < 23; i++) src.push_back(i & 1), spans.push_back({(size_t)i, 1}), regions.push_back({(uint64_t)i * 16, (uint64_t)i * 48, 4});
    Calls a, b;
    std::vector<R> ar, br;
    mesh_conv::group_copies(src, spans, regions, false, a, ar);
    mesh_conv::group_copies(src, spans, regions, true, b, br);
    assert(a.size() == 23 && b.size() == 2 && b[0].count == 12 && b[1].count == 11);
    std::puts("mesh_conv_merge_test: ok");
}
