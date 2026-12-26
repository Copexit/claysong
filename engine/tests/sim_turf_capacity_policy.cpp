// SPDX-License-Identifier: GPL-3.0-or-later
// Check allocation commit, failure, and stock-compatible mirroring for simulated turf.
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#include "sim_turf_capacity.h"

using mkwvk::sim_turf_capacity::Policy;
using mkwvk::sim_turf_capacity::mirror_span;

#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)

int main() {
    // The stock-compatible copy keeps forward lists at their start and reverse lists aligned at their occupied end.
    CHECK((mirror_span(200, 100, 8, false) == mkwvk::sim_turf_capacity::MirrorSpan{0, 0, 800}));
    CHECK((mirror_span(200, 100, 8, true) == mkwvk::sim_turf_capacity::MirrorSpan{800, 0, 800}));
    CHECK((mirror_span(50, 100, 8, true) == mkwvk::sim_turf_capacity::MirrorSpan{0, 400, 400}));
    CHECK((mirror_span(0, 100, 8, true) == mkwvk::sim_turf_capacity::MirrorSpan{}));

    Policy blades{143360, 1048576};
    Policy pool{138240, 786432};

    CHECK(blades.capacity() == 143360 && blades.target() == 143360);
    CHECK(pool.capacity() == 138240 && pool.target() == 138240);
    blades.reserve(90000);
    CHECK(blades.target() == blades.capacity());

    blades.reserve(196608);
    CHECK(blades.target() == 196608 && blades.capacity() == 143360);
    CHECK(pool.target() == 138240);
    blades.install_failed();
    CHECK(blades.target() == 143360 && blades.capacity() == 143360);

    blades.reserve(196608);
    blades.installed();
    CHECK(blades.capacity() == 196608);
    blades.reserve(0);
    CHECK(blades.target() == 196608);

    pool.reserve(UINT32_MAX);
    CHECK(pool.target() == 786432 && pool.capacity() == 138240);
    pool.installed();
    CHECK(pool.capacity() == 786432);

    std::puts("PASS: adaptive simulated-turf capacity policy");
}
