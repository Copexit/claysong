// (claysong, RX_VK_ZONE_WARM) The zone warm-up's learned zones (vk_draw.cpp zone_warm): each zone's signature (the pipelines a
// visit's first world frames used) and every pipeline its visits used, by key; a visit is the zone whose signature is the nearest
// at Jaccard >= kSame. The file, claysong_zone_warm.bin beside the notes: "CSZWARM1", u32 zones, then each: u32 signature keys,
// u32 keys, the signature's u64s, the keys' u64s (little-endian). No game, no GPU: tests/zone_warm_test.cpp
#pragma once

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <iterator>
#include <string>
#include <vector>

namespace zone_warm {
constexpr size_t kMaxZones = 64, kMaxKeys = 8192;
constexpr double kSame = 0.5;
struct Zone {
    std::vector<uint64_t> sign, keys;   // (sorted, unique)
};
inline void sort_unique(std::vector<uint64_t>& v) {
    std::sort(v.begin(), v.end());
    v.erase(std::unique(v.begin(), v.end()), v.end());
}
/// |a and b| / |a or b| of two sorted, unique sets (0 for two empty ones)
inline double jaccard(const std::vector<uint64_t>& a, const std::vector<uint64_t>& b) {
    size_t both = 0;
    for (size_t i = 0, j = 0; i < a.size() && j < b.size();)
        if (a[i] < b[j]) i++;
        else if (b[j] < a[i]) j++;
        else both++, i++, j++;
    const size_t any = a.size() + b.size() - both;
    return any ? (double)both / (double)any : 0.0;
}
/// The zone nearest sign (sorted, unique) at kSame or more (-1: none), and how near the nearest was
inline int match(const std::vector<Zone>& zones, const std::vector<uint64_t>& sign, double* best) {
    int at = -1;
    *best = 0;
    for (size_t i = 0; i < zones.size(); i++)
        if (const double j = jaccard(sign, zones[i].sign); j > *best) *best = j, at = (int)i;
    return *best >= kSame ? at : -1;
}
/// A visit's pipelines into the zone its signature matches (its signature kept), else a zone of its own; that zone goes last
/// (the least recently learned go first past kMaxZones). A zone at kMaxKeys keeps what it had. Returns the zone matched (-1: new)
inline int learn(std::vector<Zone>& zones, std::vector<uint64_t> sign, std::vector<uint64_t> keys, double* best) {
    sort_unique(sign), sort_unique(keys);
    const int at = match(zones, sign, best);
    Zone z;
    if (at >= 0) z = std::move(zones[at]), zones.erase(zones.begin() + at);
    else z.sign = std::move(sign);
    std::vector<uint64_t> all;
    std::set_union(z.keys.begin(), z.keys.end(), keys.begin(), keys.end(), std::back_inserter(all));
    if (all.size() <= kMaxKeys) z.keys.swap(all);
    if (zones.size() >= kMaxZones) zones.erase(zones.begin());
    zones.push_back(std::move(z));
    return at;
}
/// The file's zones (none: no file, or not one of these; a torn or oversized zone ends the read, those before it kept)
inline std::vector<Zone> read(const std::string& path) {
    std::vector<Zone> zones;
    FILE* f = fopen(path.c_str(), "rb");
    if (!f) return zones;
    char magic[8];
    uint32_t n = 0;
    if (fread(magic, 1, 8, f) == 8 && !memcmp(magic, "CSZWARM1", 8) && fread(&n, 4, 1, f) == 1)
        for (uint32_t i = 0; i < n && zones.size() < kMaxZones; i++) {
            uint32_t ns = 0, nk = 0;
            if (fread(&ns, 4, 1, f) != 1 || fread(&nk, 4, 1, f) != 1 || ns > kMaxKeys || nk > kMaxKeys) break;
            Zone z;
            z.sign.resize(ns), z.keys.resize(nk);
            if (fread(z.sign.data(), 8, ns, f) != ns || fread(z.keys.data(), 8, nk, f) != nk) break;
            sort_unique(z.sign), sort_unique(z.keys);
            zones.push_back(std::move(z));
        }
    fclose(f);
    return zones;
}
/// Written beside, then renamed over the file: a run killed mid-write leaves the old one. False: not written
inline bool write(const std::string& path, const std::vector<Zone>& zones) {
    const std::string tmp = path + ".tmp";
    FILE* f = fopen(tmp.c_str(), "wb");
    if (!f) return false;
    const uint32_t n = (uint32_t)zones.size();
    bool ok = fwrite("CSZWARM1", 1, 8, f) == 8 && fwrite(&n, 4, 1, f) == 1;
    for (const Zone& z : zones) {
        const uint32_t ns = (uint32_t)z.sign.size(), nk = (uint32_t)z.keys.size();
        ok = ok && fwrite(&ns, 4, 1, f) == 1 && fwrite(&nk, 4, 1, f) == 1 && fwrite(z.sign.data(), 8, ns, f) == ns &&
             fwrite(z.keys.data(), 8, nk, f) == nk;
    }
    ok = fclose(f) == 0 && ok;
    if (!ok || rename(tmp.c_str(), path.c_str())) return remove(tmp.c_str()), false;
    return true;
}
}   // namespace zone_warm
