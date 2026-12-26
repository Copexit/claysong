#pragma once

#include <cstddef>
#include <cstdint>
#include <cstring>

#include "vk_internal.h"

namespace mkwvk {

struct Texture;

// 128-bit non-cryptographic hash with two independent 64-bit SplitMix/FNV lanes and cross-lane mixing.
// Used for 100% bit-exact pass and compute-dispatch memoization (RX_VK_W79_EXACT_MEMO).
struct W79MemoHash128 {
    uint64_t h0 = 0x243F6A8885A308D3ull;
    uint64_t h1 = 0x13198A2E03707344ull;

    static inline uint64_t rotl64(uint64_t x, int k) { return (x << k) | (x >> (64 - k)); }

    inline void mix_u64(uint64_t v) {
        uint64_t x = v + 0x9E3779B97F4A7C15ull;
        x = (x ^ (x >> 30)) * 0xBF58476D1CE4E5B9ull;
        x = (x ^ (x >> 27)) * 0x94D049BB133111EBull;
        x ^= (x >> 31);
        h0 ^= x;
        h0 = rotl64(h0, 27) * 0x9E3779B185EBCA87ull + h1;
        h1 ^= v * 0xC2B2AE3D27D4EB4Full;
        h1 = rotl64(h1, 31) * 0x165667B19E3779F9ull + h0;
    }

    inline void mix_u32(uint32_t v) { mix_u64((uint64_t)v); }

    inline void mix_bytes(const void* data, size_t n) {
        mix_u64((uint64_t)n);
        const uint8_t* p = static_cast<const uint8_t*>(data);
        while (n >= 8) {
            uint64_t w = 0;
            std::memcpy(&w, p, 8);
            mix_u64(w);
            p += 8;
            n -= 8;
        }
        if (n > 0) {
            uint64_t tail = 0;
            std::memcpy(&tail, p, n);
            mix_u64(tail ^ ((uint64_t)n << 56));
        }
    }

    template <typename T>
    inline void mix_pod(const T& v) {
        mix_bytes(&v, sizeof(T));
    }
};

struct W79MemoTarget {
    Texture* tex = nullptr;
    uint32_t level = 0;
    uint32_t layer = 0;
    VkFormat format = VK_FORMAT_UNDEFINED;
    bool is_depth = false;
    bool transient_scratch = false;
};

struct W79PassMemoState {
    bool active = false;
    bool w101_cm_fast = false;
    bool w101_pc_belongs = false;
    bool g2_shadow = false;
    bool g2_from_deferred_depth = false;
    uint32_t g2_width = 0;
    VkImageView g2_depth_view = VK_NULL_HANDLE;
    const uint8_t* end_p = nullptr;
    uint64_t h0 = 0;
    uint64_t h1 = 0;
    uint32_t draws = 0;
    int64_t skips_before = 0;
    int n_targets = 0;
    W79MemoTarget targets[2]{};
    uint8_t color_types[8]{};
};

} // namespace mkwvk
