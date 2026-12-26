// RX_VK_P2_ZPRE_TRIM / RX_VK_P2_CENSUS (phase 2). Game-free: vk_draw.cpp and
// vk_replay.cpp hand it the draws, tests/p2_trim_test.cpp runs it.
//
// The game draws its opaque scene twice: a depth-only prepass, then the material pass testing EQUAL against it. A small
// prepass draw costs the GPU's per-draw floor for a few pixels. The trim leaves such a draw out and draws its material
// with LEQUAL (GEQUAL for a GREATER prepass) and depth write on instead, so the material writes the depth the prepass
// would have. The picture of the scene's colour pass is the same: what passes EQUAL against the prepass's own depth
// passes LEQUAL against the depth behind it, and a material drawn later in front writes over it. Passes between the
// prepass and the materials that read depth (SSAO, the shadow mask) do not see the left-out objects: that is the
// picture risk, to be judged by its picture.
//
// A draw is known by its geometry: the depth target, the index buffer address (its first index included), the count,
// base vertex, base instance and instances. A key is learnt when a frame has both its prepass draw (depth write on,
// no colour written, outside occlusion queries) and an EQUAL draw without depth write that can be converted (no discard,
// no blending, stencil ops that give the same result twice). From then on (the frame after) both the skip and the
// conversion read the same table, so the draws of one frame agree whatever thread records them first. A key whose EQUAL
// draw cannot be converted is never used again (poisoned). Keys leave the table only after kKeep frames unseen, so a
// key in use is never dropped between its prepass and its material. Two objects with one key both skip and both convert:
// a conversion without a skip is harmless (the prepass depth is passed by LEQUAL as by EQUAL).
#pragma once

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <mutex>
#include <unordered_map>

namespace p2_trim {

// NVN depth functions (draw_key.h compare_op: NEVER = 1 .. ALWAYS = 8)
constexpr uint32_t kLess = 2, kEqual = 3, kLequal = 4, kGreater = 5, kGequal = 7;

/// The material pass's function for a prepass drawn with df: LEQUAL after LESS/LEQUAL, GEQUAL after GREATER/GEQUAL, 0 none
inline uint32_t material_func(uint32_t df) {
    return (df == kLess || df == kLequal) ? kLequal : (df == kGreater || df == kGequal) ? kGequal : 0;
}

struct Key {
    uint64_t depth = 0, ibuf = 0;
    int32_t count = 0, base_vertex = 0, base_instance = 0, instances = 0;
    bool operator==(const Key& o) const {
        return depth == o.depth && ibuf == o.ibuf && count == o.count && base_vertex == o.base_vertex &&
               base_instance == o.base_instance && instances == o.instances;
    }
};
struct KeyHash {
    size_t operator()(const Key& k) const {
        uint64_t h = k.depth * 0x9E3779B97F4A7C15ull ^ k.ibuf;
        h = (h ^ (uint64_t)(uint32_t)k.count << 32 ^ (uint32_t)k.base_vertex) * 0xff51afd7ed558ccdull;
        h ^= (uint64_t)(uint32_t)k.base_instance << 32 ^ (uint32_t)k.instances;
        return (size_t)(h ^ h >> 29);
    }
};

/// Index-count buckets for the census: <= 64, 256, 1024, 4096, more
inline int bucket(int32_t count) { return count <= 64 ? 0 : count <= 256 ? 1 : count <= 1024 ? 2 : count <= 4096 ? 3 : 4; }
constexpr int kBuckets = 5;

struct Census {
    uint64_t zpre[kBuckets][2]{};   // (main-view prepass draws, indexed: by size, [1] inside an occlusion query)
    uint64_t zpre_other = 0;        // (prepass-class draws not indexed: mesh, indirect, arrays)
    uint64_t matched[kBuckets]{};   // (prepass draws whose key is learnt: the trim's reach at any threshold)
    uint64_t eq = 0, eq_conv = 0;   // (EQUAL draws without depth write; of them convertible)
    uint64_t trimmed = 0, converted = 0;
    uint64_t sq_small = 0, sq_big = 0;   // (square depth-only draws: <= 768 (characters' shadows), larger (the sun's))
    uint32_t sq_small_targets = 0;       // (distinct square <= 768 depth targets drawn, summed over frames)
    uint64_t frames = 0;
};

class Table {
public:
    static constexpr size_t kMax = 16384;   // (keys held; past it new keys are not learnt)
    static constexpr uint64_t kKeep = 8;    // (frames a key stays unseen before it goes)

    /// A prepass draw outside occlusion queries, drawn with depth function df: true when it is left out (its key learnt and
    /// count <= trim; trim 0: never)
    bool prepass(const Key& k, uint32_t df, int32_t trim) {
        std::lock_guard lk(mu_);
        auto it = map_.find(k);
        if (it == map_.end()) {
            if (map_.size() >= kMax) return false;
            it = map_.emplace(k, Entry{}).first;
        }
        Entry& e = it->second;
        e.pre = epoch_, e.df = df;
        const bool on = e.eligible && !e.poisoned;
        census_.matched[bucket(k.count)] += on;
        const bool skip = on && trim > 0 && k.count <= trim;
        census_.trimmed += skip;
        return skip;
    }
    /// An EQUAL draw without depth write: the depth function to draw it with instead (0: as it is). convertible: no discard,
    /// no blending, idempotent stencil. trim: the trim's threshold (0 off: only learnt); a key above it is not converted,
    /// as its prepass is not left out
    uint32_t material(const Key& k, bool convertible, int32_t trim) {
        std::lock_guard lk(mu_);
        census_.eq++, census_.eq_conv += convertible;
        auto it = map_.find(k);
        if (it == map_.end()) return 0;
        Entry& e = it->second;
        e.mat = epoch_;
        if (!convertible) {
            e.poisoned = true;
            return 0;
        }
        const uint32_t f = trim > 0 && k.count <= trim && e.eligible && !e.poisoned ? material_func(e.df) : 0;
        census_.converted += f != 0;
        return f;
    }
    /// Whether an EQUAL draw with this key would be converted (a batch of them stops before it, so draw() converts it)
    bool eligible(const Key& k) {
        std::lock_guard lk(mu_);
        auto it = map_.find(k);
        return it != map_.end() && it->second.eligible && !it->second.poisoned;
    }
    void note_square(uint64_t depth, uint32_t side) {
        std::lock_guard lk(mu_);
        if (side > 768) {
            census_.sq_big++;
            return;
        }
        census_.sq_small++;
        if (std::find(sq_seen_, sq_seen_ + sq_n_, depth) == sq_seen_ + sq_n_ && sq_n_ < kSq) sq_seen_[sq_n_++] = depth;
    }
    void note_zpre(int32_t count, bool indexed, bool in_occ) {
        std::lock_guard lk(mu_);
        if (indexed) census_.zpre[bucket(count)][in_occ ? 1 : 0]++;
        else census_.zpre_other++;
    }
    /// The frame's end: keys whose prepass and material both came this frame are learnt; keys unseen kKeep frames go
    void frame_end() {
        std::lock_guard lk(mu_);
        for (auto it = map_.begin(); it != map_.end();) {
            Entry& e = it->second;
            if (e.pre == epoch_ && e.mat == epoch_ && material_func(e.df)) e.eligible = true;
            const uint64_t seen = std::max(e.pre, e.mat);
            if (epoch_ - seen > kKeep) it = map_.erase(it);
            else ++it;
        }
        census_.sq_small_targets += sq_n_;
        sq_n_ = 0;
        census_.frames++;
        epoch_++;
    }
    /// The census since the last take (cleared), and the keys held and learnt now
    Census take(size_t* keys, size_t* learnt, size_t* poisoned) {
        std::lock_guard lk(mu_);
        Census c = census_;
        census_ = Census{};
        size_t l = 0, p = 0;
        for (const auto& kv : map_) l += kv.second.eligible && !kv.second.poisoned, p += kv.second.poisoned;
        if (keys) *keys = map_.size();
        if (learnt) *learnt = l;
        if (poisoned) *poisoned = p;
        return c;
    }

private:
    struct Entry {
        uint64_t pre = 0, mat = 0;   // (the epochs last seen; 0 never)
        uint32_t df = 0;
        bool eligible = false, poisoned = false;
    };
    static constexpr int kSq = 64;
    std::mutex mu_;
    std::unordered_map<Key, Entry, KeyHash> map_;
    uint64_t epoch_ = 1;
    Census census_;
    uint64_t sq_seen_[kSq]{};
    int sq_n_ = 0;
};

/// One summary line of a census over `presents` presents (buf: at least 512 bytes)
inline int format(char* buf, size_t n, const Census& c, size_t keys, size_t learnt, size_t poisoned, int32_t trim) {
    const double f = c.frames ? (double)c.frames : 1.0;
    uint64_t tot = 0, occ = 0;
    for (int b = 0; b < kBuckets; b++) tot += c.zpre[b][0] + c.zpre[b][1], occ += c.zpre[b][1];
    return snprintf(buf, n,
                    "vk: RX_VK_P2_CENSUS %llu frames, a frame: prepass %.1f (in occlusion queries %.1f, %.0f%%; not indexed %.1f); "
                    "by indices <=64/256/1024/4096/more, outside queries %.1f/%.1f/%.1f/%.1f/%.1f, inside %.1f/%.1f/%.1f/%.1f/%.1f, "
                    "learnt %.1f/%.1f/%.1f/%.1f/%.1f; EQUAL draws %.1f (convertible %.1f); keys %zu learnt %zu poisoned %zu; "
                    "trim %d: left out %.1f, converted %.1f; square depth draws <=768 %.1f on %.1f targets, larger %.1f",
                    (unsigned long long)c.frames, tot / f, occ / f, tot ? 100.0 * occ / tot : 0.0, c.zpre_other / f,
                    c.zpre[0][0] / f, c.zpre[1][0] / f, c.zpre[2][0] / f, c.zpre[3][0] / f, c.zpre[4][0] / f,
                    c.zpre[0][1] / f, c.zpre[1][1] / f, c.zpre[2][1] / f, c.zpre[3][1] / f, c.zpre[4][1] / f,
                    c.matched[0] / f, c.matched[1] / f, c.matched[2] / f, c.matched[3] / f, c.matched[4] / f, c.eq / f,
                    c.eq_conv / f, keys, learnt, poisoned, trim, c.trimmed / f, c.converted / f, c.sq_small / f,
                    c.sq_small_targets / f, c.sq_big / f);
}

}  // namespace p2_trim
