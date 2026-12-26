// (claysong) STWeaver-inspired (EuroSys 2025/2026) size-class VRAM pool segregation for sampled textures.
// Pure logic, no Vulkan, tested by tests/test_sieve_and_size_class.cpp.
//
// Mixing 16-256 KB UI/material textures and 4-16 MB terrain ASTC arrays inside one 128 MB VMA block pool causes Swiss-cheese
// fragmentation where tiny long-lived textures pin 128 MB blocks after large neighbors are evicted. Segregating small/medium
// textures (<= 512 KB) into a dedicated 32 MB-block pool keeps large 128 MB blocks clean and reclaimable without compaction stalls.
#pragma once

#include <cstdint>

namespace vram_size_class {

/// Upper bound (bytes) for the small/medium sampled texture pool.
inline constexpr uint64_t kSmallMaxBytes = 512ull << 10;   // 512 KB

/// VMA block size for the small/medium texture pool (32 MB desktop, 8 MB compact pools vs 128 MB for large textures).
inline constexpr uint64_t kSmallBlockBytes = 32ull << 20;   // 32 MB
inline constexpr uint64_t kSmallBlockCompactBytes = 8ull << 20;   // 8 MB

/// Whether an image of `estimated_bytes` belongs to the small/medium texture pool.
inline bool is_small(uint64_t estimated_bytes) {
    return estimated_bytes > 0 && estimated_bytes <= kSmallMaxBytes;
}

/// Conservative byte estimate from image dimensions (used before vkGetImageMemoryRequirements when picking a VMA pool).
inline uint64_t estimate_bytes(uint32_t w, uint32_t h, uint32_t d, uint32_t layers, uint32_t levels, uint32_t bytes_per_pixel) {
    uint64_t base = (uint64_t)w * (uint64_t)h * (uint64_t)(d ? d : 1) * (uint64_t)(layers ? layers : 1) * (uint64_t)(bytes_per_pixel ? bytes_per_pixel : 4);
    if (levels > 1) base += base / 3;   // geometric mip chain (~1.33x)
    return base;
}

}  // namespace vram_size_class
