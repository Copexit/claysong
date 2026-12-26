// (claysong) A texture of the game's BNTX files, level 0, made RGBA8 on the CPU: the input picture of an upscale recipe's job
// (the game side's textures, game/crates/longshot-game textures.rs, through host/rx_backend.c's hos_texture_decode;
// docs/modding/textures.md#upscale-recipes). Looked up by name (mkwvk_texture_decode, gpu/vk/vk_api.h): it needs no
// Vulkan and no mkwvk_init, and runs on the caller's thread.
//
// The Switch 2's block-linear layout and ASTC are texdecode's (gpu/vk/texdecode: the renderer's own CPU paths). BC1 to BC5
// and BC7 are decoded here, by the D3D block compression rules (S3TC's BC1 to BC3, RGTC's BC4 and BC5, BPTC's BC7 with its
// eight modes; the BC7 partition and anchor tables are the BPTC specification's, as ARB_texture_compression_bptc has them).
// The values are as stored: no colour space conversion, so an sRGB texture's picture holds its bytes, as a pack's image for
// it would. tests/test_texture_decode.py checks them.
#include <algorithm>
#include <cstdint>
#include <cstring>
#include <span>
#include <vector>

#include "vk_api.h"
#include "texdecode/texdecode.h"

namespace {

enum Kind { NONE, PLAIN, BC1, BC2, BC3, BC4, BC5, BC7, ASTC };
struct Form {
    Kind kind = NONE;
    uint32_t bw = 1, bh = 1, bpb = 0;   // (a block's pixels across and down, its bytes)
    bool bgra = false;                  // (PLAIN: B8G8R8A8)
};

// nn::gfx's image formats as the BRTI has them: channels << 8 | type (1 unorm, 6 unorm sRGB; signed, integer and float types
// are not taken: a pack's image cannot stand for them either, docs/modding/textures.md)
Form form_of(uint32_t format) {
    const uint32_t channels = format >> 8, type = format & 0xFF;
    if (type != 1 && type != 6) return {};
    switch (channels) {
    case 0x02: return {PLAIN, 1, 1, 1};          // R8
    case 0x09: return {PLAIN, 1, 1, 2};          // R8G8
    case 0x0B: return {PLAIN, 1, 1, 4};          // R8G8B8A8
    case 0x0C: return {PLAIN, 1, 1, 4, true};    // B8G8R8A8
    case 0x1A: return {BC1, 4, 4, 8};
    case 0x1B: return {BC2, 4, 4, 16};
    case 0x1C: return {BC3, 4, 4, 16};
    case 0x1D: return {BC4, 4, 4, 8};
    case 0x1E: return {BC5, 4, 4, 16};
    case 0x20: return {BC7, 4, 4, 16};
    default: break;
    }
    if (channels >= 0x2D && channels <= 0x3A) {   // ASTC 4x4 to 12x12, in nn::gfx's order
        static const uint8_t sizes[14][2] = {{4, 4}, {5, 4}, {5, 5}, {6, 5}, {6, 6}, {8, 5}, {8, 6},
                                             {8, 8}, {10, 5}, {10, 6}, {10, 8}, {10, 10}, {12, 10}, {12, 12}};
        const uint8_t* s = sizes[channels - 0x2D];
        return {ASTC, s[0], s[1], 16};
    }
    return {};
}

uint16_t le16(const uint8_t* p) { return (uint16_t)(p[0] | p[1] << 8); }
uint32_t le32(const uint8_t* p) { return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24; }
uint64_t le64(const uint8_t* p) { return (uint64_t)le32(p) | (uint64_t)le32(p + 4) << 32; }

// ---- BC1 to BC5: 4 x 4 texels out, RGBA rows of 16 bytes ----

/// A BC1 colour block (8 bytes) into out's R, G, B and A. opaque: BC2's and BC3's, always the four-colour mode
void bc1_colour(const uint8_t* b, uint8_t out[64], bool opaque) {
    const uint16_t c0 = le16(b), c1 = le16(b + 2);
    uint8_t pal[4][4];
    const auto expand = [](uint16_t c, uint8_t p[4]) {
        const uint32_t r = c >> 11 & 31, g = c >> 5 & 63, bl = c & 31;
        p[0] = (uint8_t)(r << 3 | r >> 2), p[1] = (uint8_t)(g << 2 | g >> 4), p[2] = (uint8_t)(bl << 3 | bl >> 2), p[3] = 255;
    };
    expand(c0, pal[0]);
    expand(c1, pal[1]);
    for (int k = 0; k < 3; k++) {
        if (opaque || c0 > c1) {
            pal[2][k] = (uint8_t)((2 * pal[0][k] + pal[1][k] + 1) / 3);
            pal[3][k] = (uint8_t)((pal[0][k] + 2 * pal[1][k] + 1) / 3);
        } else {
            pal[2][k] = (uint8_t)((pal[0][k] + pal[1][k] + 1) / 2);
            pal[3][k] = 0;
        }
    }
    pal[2][3] = 255;
    pal[3][3] = opaque || c0 > c1 ? 255 : 0;   // (the three-colour mode's fourth: transparent black)
    const uint32_t idx = le32(b + 4);
    for (int i = 0; i < 16; i++) std::memcpy(out + i * 4, pal[idx >> (2 * i) & 3], 4);
}

/// A BC4 block (8 bytes): 16 values into out[i * stride]
void bc4_values(const uint8_t* b, uint8_t* out, int stride) {
    const uint32_t a0 = b[0], a1 = b[1];
    uint8_t pal[8];
    pal[0] = (uint8_t)a0, pal[1] = (uint8_t)a1;
    if (a0 > a1) {
        for (uint32_t i = 1; i < 7; i++) pal[i + 1] = (uint8_t)((a0 * (7 - i) + a1 * i + 3) / 7);
    } else {
        for (uint32_t i = 1; i < 5; i++) pal[i + 1] = (uint8_t)((a0 * (5 - i) + a1 * i + 2) / 5);
        pal[6] = 0, pal[7] = 255;
    }
    const uint64_t idx = le64(b) >> 16;
    for (int i = 0; i < 16; i++) out[i * stride] = pal[idx >> (3 * i) & 7];
}

// ---- BC7 (BPTC) ----

// Which subset each texel is in: 2 subsets one bit a texel, 3 subsets two bits a texel, texel 0 in the low bits
constexpr uint16_t kPart2[64] = {
    0xcccc, 0x8888, 0xeeee, 0xecc8, 0xc880, 0xfeec, 0xfec8, 0xec80,
    0xc800, 0xffec, 0xfe80, 0xe800, 0xffe8, 0xff00, 0xfff0, 0xf000,
    0xf710, 0x008e, 0x7100, 0x08ce, 0x008c, 0x7310, 0x3100, 0x8cce,
    0x088c, 0x3110, 0x6666, 0x366c, 0x17e8, 0x0ff0, 0x718e, 0x399c,
    0xaaaa, 0xf0f0, 0x5a5a, 0x33cc, 0x3c3c, 0x55aa, 0x9696, 0xa55a,
    0x73ce, 0x13c8, 0x324c, 0x3bdc, 0x6996, 0xc33c, 0x9966, 0x0660,
    0x0272, 0x04e4, 0x4e40, 0x2720, 0xc936, 0x936c, 0x39c6, 0x639c,
    0x9336, 0x9cc6, 0x817e, 0xe718, 0xccf0, 0x0fcc, 0x7744, 0xee22,
};
constexpr uint32_t kPart3[64] = {
    0xaa685050, 0x6a5a5040, 0x5a5a4200, 0x5450a0a8, 0xa5a50000, 0xa0a05050, 0x5555a0a0, 0x5a5a5050,
    0xaa550000, 0xaa555500, 0xaaaa5500, 0x90909090, 0x94949494, 0xa4a4a4a4, 0xa9a59450, 0x2a0a4250,
    0xa5945040, 0x0a425054, 0xa5a5a500, 0x55a0a0a0, 0xa8a85454, 0x6a6a4040, 0xa4a45000, 0x1a1a0500,
    0x0050a4a4, 0xaaa59090, 0x14696914, 0x69691400, 0xa08585a0, 0xaa821414, 0x50a4a450, 0x6a5a0200,
    0xa9a58000, 0x5090a0a8, 0xa8a09050, 0x24242424, 0x00aa5500, 0x24924924, 0x24499224, 0x50a50a50,
    0x500aa550, 0xaaaa4444, 0x66660000, 0xa5a0a5a0, 0x50a050a0, 0x69286928, 0x44aaaa44, 0x66666600,
    0xaa444444, 0x54a854a8, 0x95809580, 0x96969600, 0xa85454a8, 0x80959580, 0xaa141414, 0x96960000,
    0xaaaa1414, 0xa05050a0, 0xa0a5a5a0, 0x96000000, 0x40804080, 0xa9a8a9a8, 0xaaaaaa44, 0x2a4a5254,
};
// The anchor texel of subset 1 (2 subsets), and of subsets 1 and 2 (3 subsets): its index has one bit less (subset 0's is
// always texel 0)
constexpr uint8_t kAnchor2[64] = {
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15,
    15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2,
    15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6,
    6, 2, 6, 8, 15, 15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15,
};
constexpr uint8_t kAnchor3a[64] = {
    3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3,
    3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6, 8, 5, 15, 15,
    8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5, 15, 15, 15, 15,
    3, 15, 5, 5, 5, 8, 5, 10, 5, 10, 8, 13, 15, 12, 3, 3,
};
constexpr uint8_t kAnchor3b[64] = {
    15, 8, 8, 3, 15, 15, 3, 8, 15, 15, 15, 15, 15, 15, 15, 8,
    15, 8, 15, 3, 15, 8, 15, 8, 3, 15, 6, 10, 15, 15, 10, 8,
    15, 3, 15, 10, 10, 8, 9, 10, 6, 15, 8, 15, 3, 6, 6, 8,
    15, 3, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 3, 15, 15, 8,
};
constexpr uint8_t kWeight2[4] = {0, 21, 43, 64};
constexpr uint8_t kWeight3[8] = {0, 9, 18, 27, 37, 46, 55, 64};
constexpr uint8_t kWeight4[16] = {0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64};

struct Bc7Mode {
    uint8_t subsets, partition_bits, rotation_bits, selection_bit, colour_bits, alpha_bits, endpoint_pbits, shared_pbits,
        index_bits, index2_bits;
};
constexpr Bc7Mode kBc7Modes[8] = {
    {3, 4, 0, 0, 4, 0, 1, 0, 3, 0}, {2, 6, 0, 0, 6, 0, 0, 1, 3, 0}, {3, 6, 0, 0, 5, 0, 0, 0, 2, 0},
    {2, 6, 0, 0, 7, 0, 1, 0, 2, 0}, {1, 0, 2, 1, 5, 6, 0, 0, 2, 3}, {1, 0, 2, 0, 7, 8, 0, 0, 2, 2},
    {1, 0, 0, 0, 7, 7, 1, 0, 4, 0}, {2, 6, 0, 0, 5, 5, 1, 0, 2, 0},
};

struct Bits {
    uint64_t lo, hi;
    uint32_t at = 0;
    uint32_t take(uint32_t n) {   // (the next n bits, the lowest first)
        uint32_t v = 0;
        for (uint32_t i = 0; i < n; i++, at++) v |= (uint32_t)((at < 64 ? lo >> at : hi >> (at - 64)) & 1) << i;
        return v;
    }
};

/// A value of n bits (n 4 to 8) widened to 8 by repeating its high bits
uint8_t widen(uint32_t v, uint32_t n) { return (uint8_t)(v << (8 - n) | v >> (2 * n - 8)); }
uint8_t interp(uint8_t e0, uint8_t e1, uint32_t w) { return (uint8_t)(((64 - w) * e0 + w * e1 + 32) >> 6); }
const uint8_t* weights(uint32_t bits) { return bits == 2 ? kWeight2 : bits == 3 ? kWeight3 : kWeight4; }

/// A BC7 block (16 bytes) into out's 16 RGBA texels. A block of no mode (its first byte 0) is transparent black, as D3D has it
void bc7_block(const uint8_t* b, uint8_t out[64]) {
    Bits s{le64(b), le64(b + 8)};
    uint32_t mode = 0;
    while (mode < 8 && !s.take(1)) mode++;
    if (mode == 8) {
        std::memset(out, 0, 64);
        return;
    }
    const Bc7Mode& m = kBc7Modes[mode];
    const uint32_t partition = s.take(m.partition_bits), rotation = s.take(m.rotation_bits), selection = s.take(m.selection_bit);
    const uint32_t ends = m.subsets * 2u;
    uint32_t e[6][4] = {};   // (endpoint, then R, G, B, A, as stored)
    for (uint32_t c = 0; c < 3; c++)
        for (uint32_t i = 0; i < ends; i++) e[i][c] = s.take(m.colour_bits);
    for (uint32_t i = 0; i < ends; i++) e[i][3] = m.alpha_bits ? s.take(m.alpha_bits) : 255;
    uint32_t cbits = m.colour_bits, abits = m.alpha_bits;
    if (m.endpoint_pbits || m.shared_pbits) {   // (a p-bit is each component's lowest bit: one per endpoint, or per subset)
        uint32_t p[6];
        if (m.endpoint_pbits)
            for (uint32_t i = 0; i < ends; i++) p[i] = s.take(1);
        else
            for (uint32_t i = 0; i < ends; i += 2) p[i] = p[i + 1] = s.take(1);
        for (uint32_t i = 0; i < ends; i++)
            for (uint32_t c = 0; c < 4; c++)
                if (c < 3 || abits) e[i][c] = e[i][c] << 1 | p[i];
        cbits++;
        if (abits) abits++;
    }
    uint8_t ep[6][4];
    for (uint32_t i = 0; i < ends; i++) {
        for (uint32_t c = 0; c < 3; c++) ep[i][c] = widen(e[i][c], cbits);
        ep[i][3] = abits ? widen(e[i][3], abits) : 255;
    }
    uint32_t subset[16], anchor[3] = {0, 0, 0};
    for (uint32_t i = 0; i < 16; i++)
        subset[i] = m.subsets == 2 ? (uint32_t)(kPart2[partition] >> i & 1) : m.subsets == 3 ? (uint32_t)(kPart3[partition] >> (2 * i) & 3) : 0;
    if (m.subsets == 2) anchor[1] = kAnchor2[partition];
    if (m.subsets == 3) anchor[1] = kAnchor3a[partition], anchor[2] = kAnchor3b[partition];
    const auto is_anchor = [&](uint32_t i) { return i == 0 || (m.subsets > 1 && i == anchor[1]) || (m.subsets > 2 && i == anchor[2]); };
    uint32_t idx[16], idx2[16] = {};
    for (uint32_t i = 0; i < 16; i++) idx[i] = s.take(m.index_bits - (is_anchor(i) ? 1 : 0));
    if (m.index2_bits)   // (modes 4 and 5: a second set of indices, its one anchor texel 0)
        for (uint32_t i = 0; i < 16; i++) idx2[i] = s.take(m.index2_bits - (i == 0 ? 1 : 0));
    for (uint32_t i = 0; i < 16; i++) {
        const uint8_t* e0 = ep[subset[i] * 2];
        const uint8_t* e1 = ep[subset[i] * 2 + 1];
        uint8_t* t = out + i * 4;
        if (!m.index2_bits) {
            const uint8_t* w = weights(m.index_bits);
            for (int c = 0; c < 4; c++) t[c] = interp(e0[c], e1[c], w[idx[i]]);
        } else {   // (mode 4 with its selection bit: the 3-bit indices are the colour's, the 2-bit ones the alpha's)
            const uint32_t ci = selection ? idx2[i] : idx[i], ai = selection ? idx[i] : idx2[i];
            const uint8_t* cw = weights(selection ? m.index2_bits : m.index_bits);
            const uint8_t* aw = weights(selection ? m.index_bits : m.index2_bits);
            for (int c = 0; c < 3; c++) t[c] = interp(e0[c], e1[c], cw[ci]);
            t[3] = interp(e0[3], e1[3], aw[ai]);
        }
        if (rotation) std::swap(t[3], t[rotation - 1]);   // (1: alpha and red swapped, 2: and green, 3: and blue)
    }
}

}  // namespace

extern "C"
#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
int mkwvk_texture_decode(uint32_t format, uint32_t width, uint32_t height, uint32_t block_height_log2, const void* data,
                         uint64_t size, uint8_t* rgba) {
    const Form f = form_of(format);
    if (f.kind == NONE) return 0;
    if (!data || !rgba || !width || !height || width > 16384 || height > 16384 || block_height_log2 > 5) return -1;
    // (the level as blocks in the block-linear layout: texdecode reads the GOBs the texels are in, and refuses data that
    // ends before the last of them)
    const uint32_t cols = (width + f.bw - 1) / f.bw, rows = (height + f.bh - 1) / f.bh;
    std::vector<uint8_t> linear;
    try {
        linear.resize((size_t)cols * rows * f.bpb);
    } catch (...) {
        return -1;
    }
    if (!mkwvk::texdecode::deswizzle(linear, std::span<const uint8_t>((const uint8_t*)data, (size_t)size), f.bpb, cols, rows, 1,
                                     block_height_log2, 0))
        return -1;
    const size_t out_bytes = (size_t)width * height * 4;
    if (f.kind == ASTC)   // (an error block decodes magenta, as astcenc's: still a picture)
        return mkwvk::texdecode::astc_decode(linear, width, height, 1, f.bw, f.bh, false, std::span<uint8_t>(rgba, out_bytes)) < 0
                   ? -1 : 1;
    if (f.kind == PLAIN) {
        for (uint64_t i = 0, n = (uint64_t)width * height; i < n; i++) {
            const uint8_t* s = &linear[i * f.bpb];
            uint8_t* d = rgba + i * 4;
            if (f.bpb == 1) d[0] = d[1] = d[2] = s[0], d[3] = 255;
            else if (f.bpb == 2) d[0] = s[0], d[1] = s[1], d[2] = 0, d[3] = 255;
            else if (f.bgra) d[0] = s[2], d[1] = s[1], d[2] = s[0], d[3] = s[3];
            else std::memcpy(d, s, 4);
        }
        return 1;
    }
    // (BC: each 4x4 block decoded, then what of it lies inside the texture copied)
    uint8_t px[4 * 4 * 4];
    for (uint32_t by = 0; by < rows; by++)
        for (uint32_t bx = 0; bx < cols; bx++) {
            const uint8_t* b = &linear[((size_t)by * cols + bx) * f.bpb];
            switch (f.kind) {
            case BC1: bc1_colour(b, px, false); break;
            case BC2:   // (explicit 4-bit alpha, then a BC1 colour block in its four-colour mode)
                bc1_colour(b + 8, px, true);
                for (int i = 0; i < 16; i++) px[i * 4 + 3] = (uint8_t)((b[i / 2] >> (4 * (i & 1)) & 15) * 17);
                break;
            case BC3:   // (a BC4 block for alpha, then the colour)
                bc1_colour(b + 8, px, true);
                bc4_values(b, px + 3, 4);
                break;
            case BC4:   // (one channel: grey, opaque)
                bc4_values(b, px, 4);
                for (int i = 0; i < 16; i++) px[i * 4 + 1] = px[i * 4 + 2] = px[i * 4], px[i * 4 + 3] = 255;
                break;
            case BC5:   // (two: red and green, blue 0, opaque)
                bc4_values(b, px, 4);
                bc4_values(b + 8, px + 1, 4);
                for (int i = 0; i < 16; i++) px[i * 4 + 2] = 0, px[i * 4 + 3] = 255;
                break;
            case BC7: bc7_block(b, px); break;
            default: return 0;
            }
            for (uint32_t y = 0; y < 4 && by * 4 + y < height; y++) {
                const uint32_t x0 = bx * 4, n = std::min(width - x0, 4u);
                std::memcpy(rgba + (((size_t)by * 4 + y) * width + x0) * 4, px + y * 16, (size_t)n * 4);
            }
        }
    return 1;
}
