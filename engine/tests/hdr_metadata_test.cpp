// gpu/vk/hdr_metadata.h: the HDR10 metadata from the HDR rows, and the PQ (ST 2084) encode. No GPU.
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include "../gpu/vk/hdr_metadata.h"
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x); std::exit(1); } } while (0)
static bool near(float a, float b, float eps) { return std::fabs(a - b) <= eps; }
int main() {
    // PQ: ST 2084's reference points (BT.2100 table: 100 nits 0.5081, 203 nits 0.5807, 1000 nits 0.7518, 10000 nits 1)
    CHECK(hdr_meta::pq_encode(0.0f) < 1e-6f);
    CHECK(near(hdr_meta::pq_encode(100.0f), 0.5081f, 0.0005f));
    CHECK(near(hdr_meta::pq_encode(203.0f), 0.5807f, 0.0005f));
    CHECK(near(hdr_meta::pq_encode(1000.0f), 0.7518f, 0.0005f));
    CHECK(near(hdr_meta::pq_encode(10000.0f), 1.0f, 1e-5f));
    CHECK(near(hdr_meta::pq_encode(20000.0f), 1.0f, 1e-5f));   // (clamped)
    for (float n = 1; n < 10000; n *= 1.5f) CHECK(hdr_meta::pq_encode(n * 1.5f) > hdr_meta::pq_encode(n));
    // The test phone's default: peak 1000, paper white 200
    hdr_meta::Meta m = hdr_meta::make(1000, 200);
    CHECK(m.red[0] == 0.708f && m.red[1] == 0.292f && m.green[0] == 0.170f && m.green[1] == 0.797f);
    CHECK(m.blue[0] == 0.131f && m.blue[1] == 0.046f && m.white[0] == 0.3127f && m.white[1] == 0.3290f);
    CHECK(m.max_luminance == 1000 && m.max_cll == 1000 && m.max_fall == 200 && m.min_luminance == 0);
    // Clamped as nn_vi.c tells the game: peak 400..4000, paper white 80..400; MaxFALL never over MaxCLL
    m = hdr_meta::make(100, 20);
    CHECK(m.max_luminance == 400 && m.max_cll == 400 && m.max_fall == 80);
    m = hdr_meta::make(9000, 900);
    CHECK(m.max_luminance == 4000 && m.max_fall == 400);
    m = hdr_meta::make(400, 400);
    CHECK(m.max_fall <= m.max_cll);
    std::puts("PASS: hdr_metadata");
    return 0;
}
