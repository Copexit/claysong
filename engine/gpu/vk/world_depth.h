// (claysong) Script mods' World roots tested against the game's own depth (docs/modding/ui.md "World"): the pieces with no
// Vulkan in them, so tests/world_depth_test.cpp runs them. vk_world_depth.cpp records the copies and reads them back.
//
// At the frame's gameplay upscale the scene's depth is whole (vk_temporal.cpp temporal_world_depth). For each World root the
// host placed on the picture (MkwVkUiSurface fx, fy, and depth: metres along the view, from host/modapi/camera.c
// modrt_camera_project), kTaps texels around its point are copied out of the depth image into a small mapped buffer, and the
// copy is read a frame or more later, once the GPU's timeline has passed it: never a wait. Each texel's device depth goes back
// to a view distance through the scene's own projection (the camera the chain took, fsr3_math.h's d = a + b / v), and a tap
// is occluded where the scene is nearer than the root's point by more than the bias. The share of taps not occluded says how
// much of the point shows; the root fades towards its mode's target (hide: that share; fade: dimmed, never gone) over a few
// frames, so a label does not blink at a pillar's edge.
//
// Standard library only.
#pragma once

#include <cmath>
#include <cstdint>
#include <cstring>

namespace world_depth {

constexpr int kTaps = 5;          // (the point, and four around it)
constexpr int kMaxAnchors = 128;  // (World roots tested in a frame: past them, the farthest are drawn untested)
constexpr int kSlots = 4;         // (copies in flight: a frame's, read a frame or more later)
constexpr int kBytes = 4;         // (each tap's room in the buffer: a depth copy's offsets are multiples of 4)

/// A World root's occlude prop (MKWVK_UI_OCCLUDE_*): hidden behind the scene, dimmed behind it, or never tested
enum Mode : uint8_t { kHide = 0, kFade = 1, kNone = 2 };
constexpr float kFadeFloor = 0.3f;   // (occlude="fade": what a root wholly behind the scene keeps of its alpha)

/// The depth image's format, as the copy lays out its depth aspect (Vulkan's buffer layout for depth/stencil copies)
enum Format : uint8_t { kUnknown = 0, kD32F, kD24, kD16 };

/// The scene's projection as its depth buffer holds it: device depth d = a + b / v for a view distance v (NVN's clip depth -1 to
/// 1, stored (ndc z + 1) / 2: fsr3_math.h camera_from_projection). p is row major with its w row 0 0 -1 0
struct Model {
    double a = 0, b = 0;
    bool ok = false;
};
inline Model model_of(const float p[16]) {
    Model m;
    if (p[12] != 0.0f || p[13] != 0.0f || p[14] != -1.0f || p[15] != 0.0f) return m;
    m.a = (1.0 - (double)p[10]) * 0.5, m.b = (double)p[11] * 0.5;
    m.ok = std::isfinite(m.a) && std::isfinite(m.b) && std::fabs(m.b) > 1e-12;
    return m;
}
/// The view distance a device depth is at (metres in the game's units, which the host's are); +inf for the far plane or past it
inline double view_distance(const Model& m, double d) {
    const double den = d - m.a;
    if (!m.ok || std::fabs(den) < 1e-12) return INFINITY;
    const double v = m.b / den;
    return v > 0 ? v : INFINITY;
}
/// The device depth of a view distance (the inverse, for the tests and for a point's own depth)
inline double device_depth(const Model& m, double v) { return m.a + m.b / v; }

/// A tap's 4 bytes as the copy wrote them, its device depth 0 to 1; NaN for a format it does not know
inline double decode(Format f, const uint8_t* b) {
    uint32_t w = 0;
    std::memcpy(&w, b, 4);
    switch (f) {
    case kD32F: {
        float x;
        std::memcpy(&x, b, 4);
        return x;
    }
    case kD24: return (double)(w & 0xffffffu) / 16777215.0;   // (the top byte is undefined: X8_D24, D24S8's depth aspect)
    case kD16: return (double)(w & 0xffffu) / 65535.0;
    default: return NAN;
    }
}

/// How much nearer than a point the scene must be to hide it: the host's view and the scene's camera are the same frame's but
/// read apart, and a 24-bit depth far away is coarse
inline double bias(double depth) { return 0.25 + 0.02 * depth; }
/// One tap: the scene there (its view distance) in front of the point (its depth along the view)
inline bool tap_occluded(double scene, double point) { return scene < point - bias(point); }

/// The texels a point at fx, fy (0 to 1 of the picture, the scene filling it: w x h, y down) is tested at: its own and four at
/// r texels left, right, above and below, clamped to the image. False for a point off the picture (it is not tested: shown)
inline bool taps(float fx, float fy, uint32_t w, uint32_t h, uint32_t out[kTaps][2]) {
    if (!(fx >= 0.0f && fx <= 1.0f && fy >= 0.0f && fy <= 1.0f) || !w || !h) return false;
    const int r = (int)std::fmax(2.0, std::round(h / 270.0));   // (4 at 1080 lines: a label's anchor, not a pixel)
    const int x = (int)std::fmin((double)w - 1, std::floor(fx * w)), y = (int)std::fmin((double)h - 1, std::floor(fy * h));
    const int at[kTaps][2] = {{x, y}, {x - r, y}, {x + r, y}, {x, y - r}, {x, y + r}};
    for (int i = 0; i < kTaps; i++) {
        out[i][0] = (uint32_t)std::fmax(0.0, std::fmin((double)w - 1, at[i][0]));
        out[i][1] = (uint32_t)std::fmax(0.0, std::fmin((double)h - 1, at[i][1]));
    }
    return true;
}

/// The share of a point's taps the scene does not hide (0 to 1), from the bytes the copy wrote for it (kTaps x kBytes)
inline float visible_share(const Model& m, Format f, const uint8_t* bytes, double point) {
    int seen = 0, n = 0;
    for (int i = 0; i < kTaps; i++) {
        const double d = decode(f, bytes + i * kBytes);
        if (!std::isfinite(d)) continue;
        n++;
        if (!tap_occluded(view_distance(m, d), point)) seen++;
    }
    return n ? (float)seen / (float)n : 1.0f;
}

/// What a root's alpha is scaled to for a share shown, by its mode
inline float target(Mode mode, float share) {
    if (mode == kNone) return 1.0f;
    if (mode == kFade) return kFadeFloor + (1.0f - kFadeFloor) * share;
    return share;
}
/// The root counts as occluded (the host's "mods: world:" line, the event MKWVK_UI_EVENT_OCCLUDED) while under half its taps show
inline bool occluded(float share) { return share < 0.5f; }
/// A step of the drawn factor towards its target over dt seconds: about 0.1 s from one end to the other
inline float ease(float now, float to, float dt) {
    const float k = std::fmin(1.0f, std::fmax(0.0f, dt) * 12.0f);
    return now + (to - now) * k;
}

/// The copies in flight, a frame's each, and which one to read: the state machine with no Vulkan. A slot is free, or recorded
/// with the timeline value its recording completes at (vk_replay.cpp vk_retirement_value). record() takes a free slot, or none
/// while every slot waits (the frame goes untested: nothing waits for the GPU); ready() hands the newest slot the GPU has done
/// (completed at or past its value), freeing it and every older done one, which it supersedes
struct Ring {
    uint64_t value[kSlots]{};   // (0: free)
    uint64_t order[kSlots]{};   // (when it was recorded: the newest done one is read)
    uint64_t count = 0;
    uint64_t skipped = 0;       // (frames with every slot still in flight)

    /// A free slot for a recording that completes at value, or -1 (none free, or no value to wait on)
    int record(uint64_t v) {
        if (!v) return -1;
        for (int i = 0; i < kSlots; i++)
            if (!value[i]) return value[i] = v, order[i] = ++count, i;
        skipped++;
        return -1;
    }
    /// The newest slot done by completed (-1 none), and every done one freed
    int ready(uint64_t completed) {
        int best = -1;
        for (int i = 0; i < kSlots; i++)
            if (value[i] && completed >= value[i]) {
                if (best < 0 || order[i] > order[best]) best = i;
                value[i] = 0;
            }
        return best;
    }
    /// Every slot let go (the buffer remade, the device's resources dropped)
    void clear() {
        for (int i = 0; i < kSlots; i++) value[i] = 0;
    }
    int in_flight() const {
        int n = 0;
        for (int i = 0; i < kSlots; i++) n += value[i] != 0;
        return n;
    }
};

}  // namespace world_depth
