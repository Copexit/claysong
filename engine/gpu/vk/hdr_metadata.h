// (claysong) HDR10 metadata for the swapchain (VK_EXT_hdr_metadata): the mastering display the picture is graded for, from the
// HDR rows the game is told (host/nn_vi.c QueryDisplayHdrStatus / QueryDisplayHdrPaperWhite): Rec. 2020 primaries, D65 white,
// the peak brightness as the mastering peak and MaxCLL, the paper white as MaxFALL. Android's compositor reads them as the
// buffers' SMPTE 2086 and CTA 861.3 data. Pure, no Vulkan calls: tests/hdr_metadata_test.cpp checks it.
#pragma once
#include <algorithm>
#include <cmath>

namespace hdr_meta {

struct Meta {
    float red[2], green[2], blue[2], white[2];   // (CIE 1931 xy)
    float max_luminance, min_luminance;          // (nits)
    float max_cll, max_fall;                     // (nits)
};

// The peak and paper white clamped as nn_vi.c clamps what the game is told, so the metadata says what the game grades for.
inline int peak_nits(int setting) { return std::clamp(setting, 400, 4000); }
inline int paper_white_nits(int setting) { return std::clamp(setting, 80, 400); }

inline Meta make(int peak_setting, int paper_white_setting) {
    const float peak = (float)peak_nits(peak_setting), white = (float)paper_white_nits(paper_white_setting);
    Meta m{{0.708f, 0.292f}, {0.170f, 0.797f}, {0.131f, 0.046f}, {0.3127f, 0.3290f}, peak, 0.0f, peak, std::min(white, peak)};
    return m;
}

// SMPTE ST 2084 (PQ): nits (0..10000) to the 0..1 code. For the log line: the game's paper white as the code it writes.
inline float pq_encode(float nits) {
    const float m1 = 2610.0f / 16384.0f, m2 = 2523.0f / 4096.0f * 128.0f, c1 = 3424.0f / 4096.0f,
                c2 = 2413.0f / 4096.0f * 32.0f, c3 = 2392.0f / 4096.0f * 32.0f;
    const float y = std::pow(std::clamp(nits / 10000.0f, 0.0f, 1.0f), m1);
    return std::pow((c1 + c2 * y) / (1.0f + c3 * y), m2);
}

}  // namespace hdr_meta
