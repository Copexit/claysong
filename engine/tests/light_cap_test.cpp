// gpu/vk/light_cap.h: the cap word lowered only when it is a count above the cap, and the cluster lists histogrammed the
// way the PBR programs walk them (count at the cluster's word, its first light's place after it). tests/test_light_cap.py
// builds and runs it.
#include "../gpu/vk/light_cap.h"

#include <cstdio>
#include <vector>

static int failed = 0;
static void check(bool ok, const char* what) {
    if (!ok) failed++, printf("FAIL: %s\n", what);
}

int main() {
    std::vector<uint8_t> c6(2048, 0);
    const auto word = [&](uint32_t v) { std::memcpy(c6.data() + light_cap::kCapByte, &v, 4); };
    const auto get = [&] { uint32_t v; std::memcpy(&v, c6.data() + light_cap::kCapByte, 4); return v; };
    uint32_t was = 0;
    word(32);
    check(light_cap::patch(c6.data(), c6.size(), 4, &was) && get() == 4 && was == 32, "a cap of 32 lowered to 4");
    word(3);
    check(!light_cap::patch(c6.data(), c6.size(), 4) && get() == 3, "a cap under 4 left as it is");
    word(0x3f800000);
    check(!light_cap::patch(c6.data(), c6.size(), 4) && get() == 0x3f800000, "a float's bits left as they are");
    word(32);
    check(!light_cap::patch(c6.data(), c6.size(), 0) && get() == 32, "cap 0: off");
    check(!light_cap::patch(c6.data(), light_cap::kCapByte, 4), "a copy too short for word 452 left as it is");

    // grid 2x1x2 (c3 592..598: y, slice, offset, stride, list base, x, z), header stride 2 at word 1, lists after
    const uint32_t gw[light_cap::kGridWords] = {1, 2, 1, 2, 9, 2, 2};
    const light_cap::Grid g = light_cap::grid_of(gw);
    check(g.x == 2 && g.y == 1 && g.z == 2 && g.slice == 2 && g.stride == 2 && g.offset == 1 && g.list_base == 9, "grid");
    std::vector<uint32_t> w(64, 0);
    const uint32_t counts[4] = {0, 3, 20, 1};   // (z0: x0 x1, z1: x0 x1)
    uint32_t at = 0;
    for (int c = 0; c < 4; c++) {
        w[1 + 2 * c] = counts[c], w[2 + 2 * c] = at;
        for (uint32_t j = 0; j < counts[c] && 9 + at + j < w.size(); j++) w[9 + at + j] = c == 1 ? 5 - j : 10 + j;
        at += counts[c];
    }
    light_cap::Hist h;
    check(light_cap::add(w.data(), w.size(), g, 8, h), "the lists read");
    check(h.clusters == 4 && h.cluster[0] == 1 && h.cluster[1] == 1 && h.cluster[3] == 1 && h.cluster[16] == 1, "cluster bins");
    check(h.tiles == 2 && h.tile[16] == 1 && h.tile[3] == 1, "tile bins: the largest over z");
    check(h.max == 20 && h.sum == 24 && h.over_cap == 1, "max, sum, over the cap");
    check(h.lists == 2 && h.ascending == 1, "list order: the descending one is not counted ascending");
    check(!light_cap::add(w.data(), 4, g, 8, h), "a buffer shorter than the headers is not read");
    char line[640];
    check(light_cap::format(h, 8, line, sizeof line) > 0 && std::strstr(line, " 16+:") != nullptr, "format");
    printf("%s\n", line);
    printf(failed ? "light_cap_test: %d failed\n" : "light_cap_test: ok\n", failed);
    return failed != 0;
}
