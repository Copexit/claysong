// gpu/vk/world_depth.h: the mods' World roots' depth test without a GPU. tests/test_world_depth.py builds and runs it.
// The depth's model against a projection of the game's kind (fsr3_math.h's d = a + b / v, reversed or not, and an infinite
// far plane), the formats' decoding, a point in front of the scene and behind it (and the bias at the scene's own depth),
// the taps around a point clamped to the image and none off it, the share shown and each mode's target, the easing, and the
// copies' ring: a slot taken per frame, none while every one is in flight (no wait), the newest done read and the older
// done ones it supersedes freed, none read before the GPU has done it, no value no copy.
#include "../gpu/vk/world_depth.h"

#include <cmath>
#include <cstdio>
#include <cstring>
#include <initializer_list>

namespace wd = world_depth;

static int failed = 0;
static void check(bool ok, const char* what) {
    if (!ok) {
        failed++;
        printf("FAIL: %s\n", what);
    }
}
static bool near(double a, double b, double eps) { return std::fabs(a - b) <= eps; }

/// A perspective projection as the game fills its views' uniform buffers: row major, NVN's clip depth -1 to 1, w row 0 0 -1 0.
/// reversed: near 1, far 0 (the flip fsr3_math.h reads as b < 0); far 0: an infinite far plane
static void projection(float n, float f, bool reversed, float p[16]) {
    std::memset(p, 0, 16 * sizeof(float));
    p[0] = 1.0f, p[5] = 1.5f;
    if (f > 0) p[10] = -(f + n) / (f - n), p[11] = -2 * f * n / (f - n);
    else p[10] = -1.0f, p[11] = -2 * n;
    if (reversed) p[10] = -p[10], p[11] = -p[11];
    p[14] = -1.0f;
}
static void put_f32(uint8_t* b, float x) { std::memcpy(b, &x, 4); }
static void put_u32(uint8_t* b, uint32_t x) { std::memcpy(b, &x, 4); }

int main() {
    // ---- the depth's model: device depth and view distance both ways, as the projection stores them ----
    float p[16];
    for (int rev = 0; rev < 2; rev++) {
        projection(0.1f, 1000.0f, rev != 0, p);
        const wd::Model m = wd::model_of(p);
        check(m.ok, "a perspective projection is a model");
        // (the stored depth (ndc z + 1) / 2 of a point at v, straight from the matrix: z_clip = p10 (-v) + p11, w = v)
        for (double v : {0.5, 3.0, 40.0, 900.0}) {
            const double ndc = (p[10] * -v + p[11]) / v;
            const double d = (ndc + 1) * 0.5;
            check(near(wd::device_depth(m, v), d, 1e-6), "device_depth is the matrix's own stored depth");
            check(near(wd::view_distance(m, d), v, v * 1e-4), "view_distance gives the distance back");
        }
        check(rev ? wd::device_depth(m, 1) > wd::device_depth(m, 10) : wd::device_depth(m, 1) < wd::device_depth(m, 10),
              "nearer is smaller depth, or larger when reversed");
    }
    projection(0.1f, 0, false, p);   // (an infinite far plane: the far end is +inf, never a negative distance)
    const wd::Model inf = wd::model_of(p);
    check(inf.ok && std::isinf(wd::view_distance(inf, 1.0)), "an infinite projection's far end is no distance");
    check(near(wd::view_distance(inf, wd::device_depth(inf, 25.0)), 25.0, 1e-3), "an infinite projection's depths still map");
    float ortho[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, -0.01f, 0, 0, 0, 0, 1};
    check(!wd::model_of(ortho).ok, "an orthographic projection is no model: the frame goes untested");

    // ---- the formats as the copy writes a depth aspect ----
    uint8_t b[4];
    put_f32(b, 0.625f);
    check(near(wd::decode(wd::kD32F, b), 0.625, 1e-7), "D32F is the float");
    put_u32(b, 0xAB000000u | 8388608u);   // (D24's top byte is undefined: left out)
    check(near(wd::decode(wd::kD24, b), 8388608.0 / 16777215.0, 1e-9), "D24 is the low 24 bits");
    put_u32(b, 0xFFFF8000u);   // (D16: 2 bytes; the next 2 are the slot's padding)
    check(near(wd::decode(wd::kD16, b), 32768.0 / 65535.0, 1e-9), "D16 is the low 16 bits");
    check(std::isnan(wd::decode(wd::kUnknown, b)), "an unknown format is no depth");

    // ---- in front, behind: a wall at 10 m before a point at 20 m hides it; a point on the wall's surface does not ----
    projection(0.1f, 1000.0f, false, p);
    const wd::Model m = wd::model_of(p);
    check(wd::tap_occluded(10.0, 20.0), "the scene 10 m away hides a point at 20 m");
    check(!wd::tap_occluded(30.0, 20.0), "the scene past the point does not hide it");
    check(!wd::tap_occluded(19.9, 20.0), "the scene within the bias does not hide it (the point on its own surface)");
    check(wd::bias(100.0) > wd::bias(1.0), "the bias grows with distance (coarser depth far away)");
    uint8_t taps[wd::kTaps * wd::kBytes];
    for (int i = 0; i < wd::kTaps; i++) put_f32(taps + i * wd::kBytes, (float)wd::device_depth(m, 10.0));
    check(wd::visible_share(m, wd::kD32F, taps, 20.0) == 0.0f, "a wall over every tap: nothing shown");
    check(wd::visible_share(m, wd::kD32F, taps, 5.0) == 1.0f, "the point before the wall: all shown");
    put_f32(taps + 1 * wd::kBytes, 1.0f), put_f32(taps + 2 * wd::kBytes, 1.0f);   // (two taps on the sky: the far plane)
    check(near(wd::visible_share(m, wd::kD32F, taps, 20.0), 0.4, 1e-6), "the edge of a pillar: two taps of five shown");
    check(wd::occluded(0.4f) && !wd::occluded(0.6f), "occluded while under half its taps show");

    // ---- the taps: the point and four around it, clamped to the image; none off the picture ----
    uint32_t at[wd::kTaps][2];
    check(wd::taps(0.5f, 0.5f, 1920, 1080, at) && at[0][0] == 960 && at[0][1] == 540, "the point's own texel first");
    check(at[1][0] == 956 && at[2][0] == 964 && at[3][1] == 536 && at[4][1] == 544, "four at 4 texels at 1080 lines");
    check(wd::taps(0.0f, 1.0f, 1280, 720, at) && at[0][0] == 0 && at[0][1] == 719 && at[1][0] == 0 && at[4][1] == 719,
          "a point on the corner: its taps clamped inside the image");
    check(wd::taps(0.5f, 0.5f, 640, 360, at) && at[2][0] - at[0][0] == 2, "at least 2 texels apart at low resolutions");
    check(!wd::taps(-0.05f, 0.5f, 1920, 1080, at) && !wd::taps(0.5f, 1.1f, 1920, 1080, at), "off the picture: not tested");
    check(!wd::taps(0.5f, 0.5f, 0, 0, at), "no image: not tested");

    // ---- each mode's target, and the easing ----
    check(wd::target(wd::kHide, 0) == 0 && wd::target(wd::kHide, 1) == 1, "hide: gone behind, whole in front");
    check(near(wd::target(wd::kFade, 0), wd::kFadeFloor, 1e-6) && wd::target(wd::kFade, 1) == 1, "fade: dimmed, never gone");
    check(wd::target(wd::kNone, 0) == 1, "none: never changed");
    float f = 1.0f;
    for (int i = 0; i < 12; i++) f = wd::ease(f, 0.0f, 1.0f / 60);   // (0.2 s at 60 fps)
    check(f < 0.1f, "eased to hidden within about 0.2 s");
    check(wd::ease(0.3f, 1.0f, 10.0f) == 1.0f && wd::ease(0.3f, 1.0f, -1.0f) == 0.3f, "a long step lands; none goes back");

    // ---- the ring: a slot a frame, none while all are in flight, the newest done read, none before it is done ----
    wd::Ring r;
    check(r.record(0) == -1 && r.in_flight() == 0, "no timeline value: nothing copied");
    const int s1 = r.record(10), s2 = r.record(11), s3 = r.record(12), s4 = r.record(13);
    check(s1 >= 0 && s2 >= 0 && s3 >= 0 && s4 >= 0 && s1 != s2 && s3 != s4 && r.in_flight() == wd::kSlots,
          "a slot for each frame in flight");
    check(r.record(14) == -1 && r.skipped == 1, "every slot in flight: the frame goes untested (never a wait)");
    check(r.ready(9) == -1 && r.in_flight() == wd::kSlots, "nothing read before the GPU has done it");
    check(r.ready(10) == s1 && r.in_flight() == 3, "the first copy read once the timeline passes it");
    check(r.ready(10) == -1, "read once");
    check(r.ready(12) == s3 && r.in_flight() == 1, "two done: the newer read, the older freed unread (superseded)");
    const int s5 = r.record(20);
    check(s5 >= 0 && r.in_flight() == 2, "a freed slot is taken again");
    check(r.ready(100) == s5 && r.in_flight() == 0, "the newest by when it was recorded, not by its slot");
    r.record(30), r.clear();
    check(r.in_flight() == 0 && r.ready(1000) == -1, "cleared: nothing in flight is read");

    if (failed) return 1;
    printf("PASS: the World roots' depth test: the model, the formats, occlusion and its bias, the taps, the modes, the easing, "
           "the copies' ring\n");
    return 0;
}
