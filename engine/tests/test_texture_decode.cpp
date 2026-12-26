// mkwvk_texture_decode (gpu/vk/texture_decode.cpp): the renderer's CPU decoder for the game side's upscale recipes. Blocks built
// by hand, laid out as the game stores them (texdecode's swizzle, the Switch 2's block-linear layout), decoded and compared
// with values worked out from the D3D block compression rules. tests/test_texture_decode.py builds and runs it.
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <vector>

#include "texdecode/texdecode.h"
#include "astc_hand_blocks.h"

extern "C" int mkwvk_texture_decode(uint32_t format, uint32_t width, uint32_t height, uint32_t block_height_log2,
                                    const void* data, uint64_t size, uint8_t* rgba);

static int failures = 0;
#define CHECK(c, ...) do { if (!(c)) { if (failures++ < 40) { std::printf("FAIL %s:%d: ", __FILE__, __LINE__); std::printf(__VA_ARGS__); std::printf("\n"); } } } while (0)

using Bytes = std::vector<uint8_t>;

// nn::gfx's formats: channels << 8 | type (1 unorm, 6 sRGB)
enum : uint32_t {
    R8 = 0x0201, RG8 = 0x0901, RGBA8 = 0x0B01, BGRA8 = 0x0C01, RGBA8_SRGB = 0x0B06, BC1 = 0x1A01, BC2 = 0x1B01, BC3 = 0x1C01,
    BC4 = 0x1D01, BC5 = 0x1E01, BC7 = 0x2001, BC7_SRGB = 0x2006, ASTC4x4 = 0x2D01, ASTC8x8 = 0x3401,
    RGBA16F = 0x0F05, BC4_SNORM = 0x1D02
};

/// Blocks (cols x rows of bpb bytes, row-major) as the game stores them: block-linear, 2^th GOBs a block
static Bytes stored(const Bytes& blocks, uint32_t bpb, uint32_t cols, uint32_t rows, uint32_t th) {
    Bytes out(mkwvk::texdecode::block_linear_size(bpb, cols, rows, 1, th, 0), 0);
    CHECK(mkwvk::texdecode::swizzle(out, blocks, bpb, cols, rows, 1, th, 0), "swizzle refused");
    return out;
}
static Bytes decode(uint32_t format, uint32_t w, uint32_t h, uint32_t th, const Bytes& data, int want = 1) {
    Bytes rgba((size_t)w * h * 4, 0xEE);
    const int r = mkwvk_texture_decode(format, w, h, th, data.data(), data.size(), rgba.data());
    CHECK(r == want, "format %#x %ux%u: answer %d, want %d", format, w, h, r, want);
    return rgba;
}
static bool texel(const Bytes& rgba, uint32_t w, uint32_t x, uint32_t y, int r, int g, int b, int a) {
    const uint8_t* p = &rgba[((size_t)y * w + x) * 4];
    if (p[0] == r && p[1] == g && p[2] == b && p[3] == a) return true;
    std::printf("  texel (%u,%u) is %u %u %u %u, want %d %d %d %d\n", x, y, p[0], p[1], p[2], p[3], r, g, b, a);
    return false;
}

/// A 128-bit block written from its lowest bit up, as BC7 reads it
struct Writer {
    uint8_t b[16]{};
    uint32_t at = 0;
    Writer& put(uint32_t v, uint32_t n) {
        for (uint32_t i = 0; i < n; i++, at++)
            if (v >> i & 1) b[at >> 3] |= (uint8_t)(1u << (at & 7));
        return *this;
    }
};
static Bytes one_block(const uint8_t* b, size_t n) { return Bytes(b, b + n); }

int main() {
    // ---- the formats taken and refused, and bad data ----
    {
        const Bytes data(512, 0);
        Bytes px(16);
        CHECK(mkwvk_texture_decode(RGBA16F, 2, 2, 0, data.data(), data.size(), px.data()) == 0, "a float format is not taken");
        CHECK(mkwvk_texture_decode(BC4_SNORM, 2, 2, 0, data.data(), data.size(), px.data()) == 0, "a signed one is not");
        CHECK(mkwvk_texture_decode(RGBA8, 0, 2, 0, data.data(), data.size(), px.data()) == -1, "no width: bad");
        CHECK(mkwvk_texture_decode(RGBA8, 16385, 1, 0, data.data(), data.size(), px.data()) == -1, "past 16384: bad");
        CHECK(mkwvk_texture_decode(RGBA8, 2, 2, 6, data.data(), data.size(), px.data()) == -1, "a block of 64 GOBs: bad");
        Bytes big((size_t)64 * 64 * 4);
        CHECK(mkwvk_texture_decode(RGBA8, 64, 64, 0, data.data(), data.size(), big.data()) == -1, "data shorter than the level: bad");
    }
    // ---- plain formats, through the block-linear layout (3 x 9 texels: a row of GOBs and two rows of blocks) ----
    {
        const uint32_t w = 3, h = 9;
        Bytes lin(w * h * 4);
        for (size_t i = 0; i < lin.size(); i++) lin[i] = (uint8_t)(i * 7 + 1);
        for (uint32_t th : {0u, 1u, 4u}) {
            const Bytes out = decode(RGBA8, w, h, th, stored(lin, 4, w, h, th));
            CHECK(std::memcmp(out.data(), lin.data(), lin.size()) == 0, "RGBA8 with 2^%u GOBs a block: as stored", th);
        }
        const Bytes srgb = decode(RGBA8_SRGB, w, h, 0, stored(lin, 4, w, h, 0));
        CHECK(std::memcmp(srgb.data(), lin.data(), lin.size()) == 0, "RGBA8 sRGB: the bytes as stored, no conversion");
        const Bytes bgra = decode(BGRA8, w, h, 0, stored(lin, 4, w, h, 0));
        CHECK(texel(bgra, w, 1, 2, lin[(2 * w + 1) * 4 + 2], lin[(2 * w + 1) * 4 + 1], lin[(2 * w + 1) * 4], lin[(2 * w + 1) * 4 + 3]),
              "BGRA8: B and R swapped into RGBA");
        Bytes r8(w * h), rg8(w * h * 2);
        for (size_t i = 0; i < r8.size(); i++) r8[i] = (uint8_t)(i * 11);
        for (size_t i = 0; i < rg8.size(); i++) rg8[i] = (uint8_t)(i * 5 + 3);
        const Bytes grey = decode(R8, w, h, 0, stored(r8, 1, w, h, 0));
        CHECK(texel(grey, w, 2, 8, r8[8 * w + 2], r8[8 * w + 2], r8[8 * w + 2], 255), "R8: grey, opaque");
        const Bytes rg = decode(RG8, w, h, 0, stored(rg8, 2, w, h, 0));
        CHECK(texel(rg, w, 2, 8, rg8[(8 * w + 2) * 2], rg8[(8 * w + 2) * 2 + 1], 0, 255), "RG8: red and green, blue 0, opaque");
    }
    // ---- BC1: the four-colour mode and the three-colour one with transparent black ----
    {
        const uint8_t four[8] = {0x00, 0xF8, 0x1F, 0x00, 0xE4, 0xE4, 0xE4, 0xE4};   // (red > blue; indices 0 1 2 3 a row)
        const Bytes out = decode(BC1, 4, 4, 0, stored(one_block(four, 8), 8, 1, 1, 0));
        CHECK(texel(out, 4, 0, 0, 255, 0, 0, 255) && texel(out, 4, 1, 0, 0, 0, 255, 255) && texel(out, 4, 2, 0, 170, 0, 85, 255) &&
              texel(out, 4, 3, 3, 85, 0, 170, 255), "BC1, four colours: the endpoints, then 2/3 and 1/3 between them");
        const uint8_t three[8] = {0x1F, 0x00, 0x00, 0xF8, 0xE4, 0xE4, 0xE4, 0xE4};   // (blue < red)
        const Bytes t = decode(BC1, 4, 4, 0, stored(one_block(three, 8), 8, 1, 1, 0));
        CHECK(texel(t, 4, 2, 1, 128, 0, 128, 255) && texel(t, 4, 3, 1, 0, 0, 0, 0), "BC1, three colours: the half, then transparent black");
        // (a texture that is not a whole number of blocks: what lies outside it is not written)
        Bytes edge((size_t)6 * 5 * 4, 0xEE);
        const Bytes two = stored(Bytes{0x00, 0xF8, 0x1F, 0x00, 0, 0, 0, 0, 0x00, 0xF8, 0x1F, 0x00, 0x55, 0x55, 0x55, 0x55,
                                       0x00, 0xF8, 0x1F, 0x00, 0, 0, 0, 0, 0x00, 0xF8, 0x1F, 0x00, 0x55, 0x55, 0x55, 0x55},
                                 8, 2, 2, 0);
        CHECK(mkwvk_texture_decode(BC1, 6, 5, 0, two.data(), two.size(), edge.data()) == 1, "BC1 6 x 5");
        CHECK(texel(edge, 6, 0, 0, 255, 0, 0, 255) && texel(edge, 6, 5, 0, 0, 0, 255, 255) && texel(edge, 6, 5, 4, 0, 0, 255, 255),
              "BC1 6 x 5: each block's texels where they are, the edge ones clipped");
    }
    // ---- BC2 and BC3: the alpha, over a colour block always in its four-colour mode ----
    {
        uint8_t bc2[16] = {0x10, 0x32, 0x54, 0x76, 0x98, 0xBA, 0xDC, 0xFE,   // (alpha 0 1 2 ... 15)
                           0x1F, 0x00, 0x00, 0xF8, 0x00, 0x00, 0x00, 0x00};   // (blue < red, every index 0: blue)
        const Bytes out = decode(BC2, 4, 4, 0, stored(one_block(bc2, 16), 16, 1, 1, 0));
        CHECK(texel(out, 4, 0, 0, 0, 0, 255, 0) && texel(out, 4, 1, 0, 0, 0, 255, 17) && texel(out, 4, 3, 3, 0, 0, 255, 255),
              "BC2: 4-bit alpha times 17");
        bc2[12] = 0xFF;   // (texels 0 to 3: index 3, in the four-colour mode two thirds of the way from blue to red)
        const Bytes four = decode(BC2, 4, 4, 0, stored(one_block(bc2, 16), 16, 1, 1, 0));
        CHECK(texel(four, 4, 0, 0, 170, 0, 85, 0), "BC2's colour block: the four-colour mode, even with c0 <= c1");
        // (BC3: alpha 200 and 100, eight values; texel 0 index 1, texel 1 index 2)
        const uint8_t bc3[16] = {200, 100, 0x11, 0, 0, 0, 0, 0, 0x00, 0xF8, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00};
        const Bytes a = decode(BC3, 4, 4, 0, stored(one_block(bc3, 16), 16, 1, 1, 0));
        CHECK(texel(a, 4, 0, 0, 255, 0, 0, 100) && texel(a, 4, 1, 0, 255, 0, 0, 186) && texel(a, 4, 2, 0, 255, 0, 0, 200),
              "BC3: the alpha block's endpoints and a value 1/7 of the way");
    }
    // ---- BC4 and BC5: the six-value mode with 0 and 255, and two channels ----
    {
        // (100 < 200: six values; texel 0 index 6 (0), texel 1 index 7 (255), texel 2 index 2 (120))
        const uint8_t bc4[8] = {100, 200, 0xBE, 0x08, 0, 0, 0, 0};
        const Bytes g = decode(BC4, 4, 4, 0, stored(one_block(bc4, 8), 8, 1, 1, 0));
        CHECK(texel(g, 4, 0, 0, 0, 0, 0, 255) && texel(g, 4, 1, 0, 255, 255, 255, 255) && texel(g, 4, 2, 0, 120, 120, 120, 255) &&
              texel(g, 4, 3, 3, 100, 100, 100, 255), "BC4: grey, the six-value mode's 0 and 255");
        const uint8_t bc5[16] = {10, 20, 0, 0, 0, 0, 0, 0, 30, 40, 0x01, 0, 0, 0, 0, 0};
        const Bytes rg = decode(BC5, 4, 4, 0, stored(one_block(bc5, 16), 16, 1, 1, 0));
        CHECK(texel(rg, 4, 0, 0, 10, 40, 0, 255) && texel(rg, 4, 1, 0, 10, 30, 0, 255), "BC5: red and green, blue 0, opaque");
    }
    // ---- BC7 ----
    {
        // (mode 6: one subset, 7-bit RGBA and a p-bit an endpoint, 4-bit indices; endpoint 0 white (127, p 1), endpoint 1 black)
        Writer m6;
        m6.put(1u << 6, 7);
        for (int c = 0; c < 4; c++) m6.put(127, 7).put(0, 7);
        m6.put(1, 1).put(0, 1);
        m6.put(0, 3);   // (texel 0: the anchor, three bits)
        for (uint32_t i = 1; i < 16; i++) m6.put(i, 4);
        const Bytes out = decode(BC7, 4, 4, 0, stored(one_block(m6.b, 16), 16, 1, 1, 0));
        CHECK(m6.at == 128, "mode 6's block is 128 bits (%u)", m6.at);
        CHECK(texel(out, 4, 0, 0, 255, 255, 255, 255) && texel(out, 4, 3, 3, 0, 0, 0, 0) && texel(out, 4, 0, 2, 120, 120, 120, 120),
              "BC7 mode 6: the endpoints, and weight 34 of 64 between them");
        const Bytes srgb = decode(BC7_SRGB, 4, 4, 0, stored(one_block(m6.b, 16), 16, 1, 1, 0));
        CHECK(srgb == out, "BC7 sRGB: the same values");
        // (mode 5: rotation 1 swaps alpha and red; 7-bit colour, 8-bit alpha; colour red..red, alpha 0..0: red reads 0, alpha 255)
        Writer m5;
        m5.put(1u << 5, 6).put(1, 2);
        m5.put(127, 7).put(127, 7).put(0, 7).put(0, 7).put(0, 7).put(0, 7);
        m5.put(0, 8).put(0, 8);
        m5.put(0, 31).put(0, 31);
        const Bytes rot = decode(BC7, 4, 4, 0, stored(one_block(m5.b, 16), 16, 1, 1, 0));
        CHECK(m5.at == 128 && texel(rot, 4, 2, 2, 0, 0, 0, 255), "BC7 mode 5: rotation 1 swaps red and alpha");
        // (mode 1: two subsets, partition 0 (columns 2 and 3 are subset 1, its anchor texel 15), 6-bit colour, a shared p-bit
        //  a subset, here 1: a 0 is 2 once widened; subset 0 red, subset 1 green; alpha 255)
        Writer m1;
        m1.put(1u << 1, 2).put(0, 6);
        m1.put(63, 6).put(63, 6).put(0, 6).put(0, 6);   // (R: subset 0's two, subset 1's two)
        m1.put(0, 6).put(0, 6).put(63, 6).put(63, 6);   // (G)
        m1.put(0, 6).put(0, 6).put(0, 6).put(0, 6);     // (B)
        m1.put(1, 1).put(1, 1);
        for (uint32_t i = 0; i < 16; i++) m1.put(0, i == 0 || i == 15 ? 2 : 3);
        const Bytes two = decode(BC7, 4, 4, 0, stored(one_block(m1.b, 16), 16, 1, 1, 0));
        CHECK(m1.at == 128, "mode 1's block is 128 bits (%u)", m1.at);
        CHECK(texel(two, 4, 0, 0, 255, 2, 2, 255) && texel(two, 4, 1, 3, 255, 2, 2, 255) && texel(two, 4, 2, 0, 2, 255, 2, 255) &&
              texel(two, 4, 3, 3, 2, 255, 2, 255), "BC7 mode 1: partition 0's two subsets, each its own endpoints");
        // (mode 4 with its selection bit: the 3-bit indices are the colour's. Colour 0..31 (5 bits), alpha 63..0 (6 bits);
        //  2-bit indices 3 (alpha: the second endpoint, 0) but texel 0's 1 (weight 21: 171), 3-bit indices all 0 (colour: the
        //  first, 0))
        Writer m4;
        m4.put(1u << 4, 5).put(0, 2).put(1, 1);
        m4.put(0, 5).put(31, 5).put(0, 5).put(31, 5).put(0, 5).put(31, 5);
        m4.put(63, 6).put(0, 6);
        m4.put(1, 1);
        for (uint32_t i = 1; i < 16; i++) m4.put(3, 2);
        m4.put(0, 2);
        for (uint32_t i = 1; i < 16; i++) m4.put(0, 3);
        const Bytes sel = decode(BC7, 4, 4, 0, stored(one_block(m4.b, 16), 16, 1, 1, 0));
        CHECK(m4.at == 128, "mode 4's block is 128 bits (%u)", m4.at);
        CHECK(texel(sel, 4, 1, 0, 0, 0, 0, 0) && texel(sel, 4, 0, 0, 0, 0, 0, 171),
              "BC7 mode 4, selection bit set: the 3-bit indices for the colour, the 2-bit ones for the alpha");
        const uint8_t none[16] = {};
        const Bytes zero = decode(BC7, 4, 4, 0, stored(one_block(none, 16), 16, 1, 1, 0));
        CHECK(texel(zero, 4, 1, 1, 0, 0, 0, 0), "BC7 with no mode: transparent black");
    }
    // ---- ASTC: a void extent, through the block-linear layout (8 x 8 blocks of 4 x 4 and one of 8 x 8) ----
    {
        const hand::Block v = hand::make_void_extent(0, 0xFFFF, 0, 0xFFFF);   // (green: not the error colour, magenta)
        Bytes blocks;
        for (int i = 0; i < 4; i++) blocks.insert(blocks.end(), v.b, v.b + 16);
        const Bytes out = decode(ASTC4x4, 8, 7, 1, stored(blocks, 16, 2, 2, 1));
        CHECK(texel(out, 8, 0, 0, 0, 255, 0, 255) && texel(out, 8, 7, 6, 0, 255, 0, 255), "ASTC 4x4: a void extent's colour");
        const Bytes one = decode(ASTC8x8, 5, 5, 0, stored(Bytes(v.b, v.b + 16), 16, 1, 1, 0));
        CHECK(texel(one, 5, 4, 4, 0, 255, 0, 255), "ASTC 8x8: clipped to the texture");
    }
    if (failures) return 1;
    std::printf("texture_decode: ok\n");
    return 0;
}
