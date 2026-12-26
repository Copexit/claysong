// CPU upload of Switch 2 block-linear 64-byte by 8-row GOBs (W83-UP-2 edge-safe NEON).
#pragma once
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <span>
#if defined(__aarch64__)
#include <arm_neon.h>
#endif

namespace mkwvk::texture_tiles {
inline bool unswizzle(std::span<uint8_t> dest, std::span<const uint8_t> src,
                      uint64_t pitch, uint32_t height, uint32_t tile_height,
                      bool edge_safe_neon = true) {
    if (!pitch || !height || tile_height > 5 || pitch > dest.size() / height)
        return false;
    if (!edge_safe_neon && (pitch % 64 || height % 8))
        return false;

    const std::size_t full_cols = std::size_t(pitch / 64);
    const std::size_t rem_bytes = std::size_t(pitch % 64);
    const std::size_t columns = full_cols + (rem_bytes ? 1 : 0);
    const std::size_t rows = (std::size_t(height) + 7) / 8;
    const std::size_t rows_per_block = std::size_t{1} << tile_height;
    const std::size_t padded_rows = (rows + rows_per_block - 1) / rows_per_block * rows_per_block;
    if (!columns || !padded_rows || columns > src.size() / padded_rows / 512) return false;

    // Finish up to eight destination rows before moving down. A taller strip repeatedly
    // evicts its own destination cache lines when the pitch is a power of two.
    for (std::size_t y = 0; y < rows; ++y) {
        const std::size_t top = y & ~(rows_per_block - 1);
        const std::size_t rem_lines = std::min<std::size_t>(8, std::size_t(height) - y * 8);
        const std::size_t y_in_blk = y - top;
        const std::size_t base_gob = top * columns + y_in_blk;
        uint8_t* const out_row_base = dest.data() + y * 8 * pitch;

        for (std::size_t x = 0; x < full_cols; ++x) {
            const uint8_t* const in = src.data() + (base_gob + x * rows_per_block) * 512;
            uint8_t* const out = out_row_base + x * 64;
#if defined(__aarch64__)
            if (edge_safe_neon) {
                if (x + 1 < columns) {
                    __builtin_prefetch(in + rows_per_block * 512, 0, 0);
                }
                for (std::size_t line = 0; line < rem_lines; ++line) {
                    const uint8_t* const row = in + (line & 3) * 16 + (line >> 2) * 128;
                    uint8_t* const d = out + line * pitch;
                    const uint8x16_t v0 = vld1q_u8(row);
                    const uint8x16_t v1 = vld1q_u8(row + 64);
                    const uint8x16_t v2 = vld1q_u8(row + 256);
                    const uint8x16_t v3 = vld1q_u8(row + 320);
                    vst1q_u8(d, v0);
                    vst1q_u8(d + 16, v1);
                    vst1q_u8(d + 32, v2);
                    vst1q_u8(d + 48, v3);
                }
                continue;
            }
#endif
            for (std::size_t line = 0; line < rem_lines; ++line) {
                const uint8_t* const row = in + (line & 3) * 16 + (line >> 2) * 128;
                uint8_t* const d = out + line * pitch;
                std::memcpy(d, row, 16);
                std::memcpy(d + 16, row + 64, 16);
                std::memcpy(d + 32, row + 256, 16);
                std::memcpy(d + 48, row + 320, 16);
            }
        }

        // Strict bounds-safe right-edge partial column: never writes past pitch on dest.
        if (rem_bytes) {
            const uint8_t* const in = src.data() + (base_gob + full_cols * rows_per_block) * 512;
            uint8_t* const out = out_row_base + full_cols * 64;
            for (std::size_t line = 0; line < rem_lines; ++line) {
                const uint8_t* const row = in + (line & 3) * 16 + (line >> 2) * 128;
                uint8_t* const d = out + line * pitch;
                const std::size_t n0 = std::min<std::size_t>(rem_bytes, 16);
                std::memcpy(d, row, n0);
                if (rem_bytes > 16) {
                    const std::size_t n1 = std::min<std::size_t>(rem_bytes - 16, 16);
                    std::memcpy(d + 16, row + 64, n1);
                }
                if (rem_bytes > 32) {
                    const std::size_t n2 = std::min<std::size_t>(rem_bytes - 32, 16);
                    std::memcpy(d + 32, row + 256, n2);
                }
                if (rem_bytes > 48) {
                    std::memcpy(d + 48, row + 320, rem_bytes - 48);
                }
            }
        }
    }
    return true;
}
} // namespace mkwvk::texture_tiles
