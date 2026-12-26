#include <cassert>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <utility>

#include "../gpu/vk/vk_live_flags.h"

struct MockStageState {
    uint64_t tex[8][128]{};
    uint64_t samp[8][128]{};
    uint64_t img[8][32]{};
    uint64_t tex_gen[8]{};
};

static std::pair<uint64_t, uint64_t> compute_sig(const MockStageState& s, int ns) {
    uint64_t h1 = 0x9E3779B97F4A7C15ull ^ (uint64_t)ns;
    uint64_t h2 = 0xBF58476D1CE4E5B9ull ^ ((uint64_t)ns << 32);
    const uint64_t* t = s.tex[ns];
    const uint64_t* sp = s.samp[ns];
    for (int i = 0; i < 128; i += 2) {
        h1 = (h1 ^ t[i]) * 0xBF58476D1CE4E5B9ull;
        h2 = (h2 ^ t[i + 1]) * 0x94D049BB133111EBull;
        h1 = (h1 ^ sp[i]) * 0x94D049BB133111EBull;
        h2 = (h2 ^ sp[i + 1]) * 0xBF58476D1CE4E5B9ull;
    }
    const uint64_t* im = s.img[ns];
    for (int i = 0; i < 32; i += 2) {
        h1 = (h1 ^ im[i]) * 0xBF58476D1CE4E5B9ull;
        h2 = (h2 ^ im[i + 1]) * 0x94D049BB133111EBull;
    }
    h1 ^= h1 >> 31;
    h2 ^= h2 >> 31;
    return {h1, h2};
}

int main() {
    using namespace mkwvk;

    // 1. Live flags defaults, names, clamping, and live flips
    assert(live_flag(LF_G2_FAST_SCAN) == 0);
    assert(live_flag(LF_G2_DESC_DELTA) == 0);
    assert(std::strcmp(live_flag_names[LF_G2_FAST_SCAN], "RX_VK_G2_FAST_SCAN") == 0);
    assert(std::strcmp(live_flag_names[LF_G2_DESC_DELTA], "RX_VK_G2_DESC_DELTA") == 0);
    assert(live_flag_clamp(LF_G2_FAST_SCAN, -1) == 0 && live_flag_clamp(LF_G2_FAST_SCAN, 5) == 1);
    assert(live_flag_clamp(LF_G2_DESC_DELTA, -1) == 0 && live_flag_clamp(LF_G2_DESC_DELTA, 5) == 1);

    live_flag_vals[LF_G2_FAST_SCAN].store(1, std::memory_order_relaxed);
    live_flag_vals[LF_G2_DESC_DELTA].store(1, std::memory_order_relaxed);
    assert(live_flag(LF_G2_FAST_SCAN) == 1 && live_flag(LF_G2_DESC_DELTA) == 1);
    live_flag_vals[LF_G2_FAST_SCAN].store(0, std::memory_order_relaxed);
    live_flag_vals[LF_G2_DESC_DELTA].store(0, std::memory_order_relaxed);
    assert(live_flag(LF_G2_FAST_SCAN) == 0 && live_flag(LF_G2_DESC_DELTA) == 0);

    // 2. 128-bit stage signature detects single-bit changes in tex, samp, and img,
    //    and matches identically when handles return to a previous material state.
    MockStageState s{};
    auto base = compute_sig(s, 1);
    s.tex[1][0] = 0x1001;
    auto matA = compute_sig(s, 1);
    assert(matA != base);
    s.tex[1][127] = 0x2002;
    auto matB = compute_sig(s, 1);
    assert(matB != matA);
    s.tex[1][127] = 0;
    assert(compute_sig(s, 1) == matA);

    s.samp[1][63] = 0x33;
    assert(compute_sig(s, 1) != matA);
    s.samp[1][63] = 0;
    assert(compute_sig(s, 1) == matA);

    s.img[1][31] = 0x99;
    assert(compute_sig(s, 1) != matA);
    s.img[1][31] = 0;
    assert(compute_sig(s, 1) == matA);

    std::puts("PASS: g2_cpu_vk_test (LF_G2_FAST_SCAN, LF_G2_DESC_DELTA, 128-bit stage sig)");
    return 0;
}
