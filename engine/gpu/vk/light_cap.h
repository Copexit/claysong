// RX_VK_LIGHT_CAP / RX_VK_LIGHT_COUNT_STATS. Game-free: vk_draw.cpp's uniform_range
// hands it the copies, tests/light_cap_test.cpp runs it.
// The PBR material programs loop once per light of the pixel's cluster:
//   cluster   = (z * c3[593] + y * c3[597] + x) * c3[595] + c3[594]   (a word of ssbo0, the list buffer at c0+0x510;
//               grid x c3[597], y c3[592], z c3[598])
//   count     = ssbo0[cluster], start = ssbo0[cluster + 1]
//   light j   = ssbo0[start + c3[596] + j], j < min(count, c6[452]): a 96-byte record of ssbo1 (c0+0x520)
// plus one pass before the first (the loop's i = 0, no list load). c6[452] is the game's own cap: lowering it in the copy
// of c6 the draw reads caps the loop at the first n lights of each list, with no change to any program (no cache impact).
#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>

namespace light_cap {

constexpr uint32_t kCapByte = 452 * 4;   // (c6 word 452)
constexpr uint32_t kGridByte = 592 * 4;  // (c3 words 592..598)
constexpr uint32_t kGridWords = 7;
constexpr uint64_t kListAddrByte = 0x510;  // (c0: the list buffer's address and size, ssbo0)

/// Whether w is a count (the cap word holds an integer; a float's bits are far above this)
inline bool is_count(uint32_t w) { return w >= 1 && w <= 1024; }

/// Lowers the cap word in a copy of c6 (n bytes at c6) to cap. True when it changed; *was the word before
inline bool patch(uint8_t* c6, size_t n, uint32_t cap, uint32_t* was = nullptr) {
    if (!cap || n < kCapByte + 4) return false;
    uint32_t w;
    std::memcpy(&w, c6 + kCapByte, 4);
    if (was) *was = w;
    if (!is_count(w) || w <= cap) return false;
    std::memcpy(c6 + kCapByte, &cap, 4);
    return true;
}

struct Grid {
    uint32_t x = 0, y = 0, z = 0, slice = 0, stride = 0, offset = 0, list_base = 0;
};
/// The grid from c3 words 592..598
inline Grid grid_of(const uint32_t w[kGridWords]) { return {w[5], w[0], w[6], w[1], w[3], w[2], w[4]}; }
inline bool grid_sane(const Grid& g) {
    return g.x && g.y && g.z && g.stride && g.x <= 4096 && g.y <= 4096 && g.z <= 4096 &&
           (uint64_t)g.x * g.y * g.z <= (1u << 20);
}
/// Words of the list buffer the headers need (from its base)
inline uint64_t header_words(const Grid& g) {
    const uint64_t last = ((uint64_t)(g.z - 1) * g.slice + (uint64_t)(g.y - 1) * g.x + (g.x - 1)) * g.stride + g.offset;
    return last + 2;
}

struct Hist {
    static constexpr int kBins = 17;   // (0..15, then 16+)
    uint64_t cluster[kBins]{}, tile[kBins]{};   // (each cluster; each x,y tile's largest over z: a pixel's most)
    uint64_t clusters = 0, tiles = 0, sum = 0, over_cap = 0, lists = 0, ascending = 0;
    uint32_t max = 0;
};
inline int bin(uint32_t c) { return c < 16 ? (int)c : 16; }

/// Adds the lists of nwords words w (the list buffer from its base) under grid g and the game's cap. False: g does not fit
inline bool add(const uint32_t* w, size_t nwords, const Grid& g, uint32_t cap, Hist& h) {
    if (!grid_sane(g) || header_words(g) > nwords) return false;
    for (uint32_t y = 0; y < g.y; y++)
        for (uint32_t x = 0; x < g.x; x++) {
            uint32_t most = 0;
            for (uint32_t z = 0; z < g.z; z++) {
                const uint64_t c = ((uint64_t)z * g.slice + (uint64_t)y * g.x + x) * g.stride + g.offset;
                const uint32_t n = w[c];
                h.cluster[bin(n)]++, h.clusters++, h.sum += n;
                h.max = std::max(h.max, n), most = std::max(most, n);
                if (cap && n > cap) h.over_cap++;
                const uint64_t first = (uint64_t)w[c + 1] + g.list_base;
                if (n >= 2 && first + n <= nwords) {   // (the list's order: the light array's, ascending, or not)
                    h.lists++;
                    bool up = true;
                    for (uint32_t j = 1; j < n && up; j++) up = w[first + j] > w[first + j - 1];
                    h.ascending += up;
                }
            }
            h.tile[bin(most)]++, h.tiles++;
        }
    return true;
}

/// One log line's body: per-cent of clusters and of tiles in each bin, the mean, the largest, over the cap, sorted lists
inline int format(const Hist& h, uint32_t cap, char* out, size_t size) {
    int n = std::snprintf(out, size, "clusters %llu mean %.2f max %u over-cap(%u) %.2f%% ascending %.0f%% | cluster%%",
                          (unsigned long long)h.clusters, h.clusters ? (double)h.sum / h.clusters : 0.0, h.max, cap,
                          h.clusters ? 100.0 * h.over_cap / h.clusters : 0.0, h.lists ? 100.0 * h.ascending / h.lists : 0.0);
    const auto row = [&](const uint64_t* b, uint64_t total) {
        for (int i = 0; i < Hist::kBins && n > 0 && (size_t)n < size; i++)
            n += std::snprintf(out + n, size - n, " %d%s:%.1f", i, i == Hist::kBins - 1 ? "+" : "",
                               total ? 100.0 * b[i] / total : 0.0);
    };
    row(h.cluster, h.clusters);
    if (n > 0 && (size_t)n < size) n += std::snprintf(out + n, size - n, " | tile-max%%");
    row(h.tile, h.tiles);
    return n;
}

}  // namespace light_cap
