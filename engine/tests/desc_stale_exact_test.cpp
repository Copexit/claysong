// (gpu/vk/desc_stale.h: RX_VK_DESC_STALE_EXACT's decision over a gone log with texture_still_resolved's own rules
// (vk_texture.cpp): a memo entry stands across destroy generations only while none of its textures went and no kGoneAll.
// Run: g++ -std=c++20 tests/desc_stale_exact_test.cpp -o /tmp/dset && /tmp/dset
#include "../gpu/vk/desc_stale.h"

#include <cstdio>
#include <vector>

#define CHECK(name, condition) do { if (!(condition)) { std::fprintf(stderr, "FAIL %s at line %d\n", name, __LINE__); failed = 1; } } while (0)

namespace {
int failed = 0;
constexpr uint32_t kGoneLog = 16384, kGoneAll = 0xFFFFFFFFu;
uint32_t gone_log[kGoneLog];
uint64_t destroy_gen = 1;
void gone_note(uint32_t id) { gone_log[(destroy_gen + 1) & (kGoneLog - 1)] = id, destroy_gen++; }
bool texture_still_resolved(uint32_t id, uint64_t since, uint64_t now) {   // (verbatim rules of vk_texture.cpp's)
    if (!id || now - since >= kGoneLog / 2) return false;
    for (uint64_t g = since + 1; g <= now; g++) {
        const uint32_t went = gone_log[g & (kGoneLog - 1)];
        if (went == id || went == kGoneAll) return false;
    }
    return true;
}
bool stands(const std::vector<uint32_t>& ids, uint64_t since) {
    return mkwvk::desc_entry_still_resolved(ids.data(), ids.size(), since, destroy_gen, texture_still_resolved);
}
}  // namespace

int main() {
    const std::vector<uint32_t> e{7, 9, 12}, none{};
    const uint64_t g0 = destroy_gen;
    CHECK("same generation", stands(e, g0) && stands(none, g0));
    gone_note(8), gone_note(100);
    CHECK("others went", stands(e, g0) && stands(none, g0));
    gone_note(9);
    CHECK("one of its own went", !stands(e, g0));
    CHECK("built after it went", stands(e, destroy_gen));
    const uint64_t g1 = destroy_gen;
    gone_note(kGoneAll);
    CHECK("kGoneAll: textured", !stands(e, g1));
    CHECK("kGoneAll: no texture", !stands(none, g1));
    const uint64_t g2 = destroy_gen;
    for (uint32_t i = 0; i < kGoneLog / 2; i++) gone_note(1000 + i);
    CHECK("past the log", !stands(e, g2) && !stands(none, g2));
    CHECK("id 0 never stands", !stands({0}, destroy_gen - 1));
    if (!failed) std::printf("desc_stale_exact_test: all passed\n");
    return failed;
}
