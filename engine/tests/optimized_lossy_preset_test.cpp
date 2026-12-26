// RX_VK_PRESET=optimized-lossy (gpu/vk/vk_live_flags.h kNonExactPresetEntries): the preset turns on exactly its six renderer
// switches at their tested values (the seventh, HOS_P2_SHADOW_CASCADES=1, is the game library's), every other live flag keeps
// the default it has with no preset, unset means all six off, the old name is an alias, and a switch's own env var wins.
// No game, no GPU.
//   c++ -std=c++20 -I gpu/vk/compat tests/optimized_lossy_preset_test.cpp -o /tmp/olp && /tmp/olp
#include "../gpu/vk/vk_live_flags.h"

#include <cstdio>
#include <cstdlib>
#include <map>
#include <vector>

namespace {
int failures = 0;
void expect(bool ok, const char* what) {
    if (!ok) std::printf("FAIL: %s\n", what), failures++;
}
using namespace mkwvk;
// (every flag's start value as live_flags_init computes it, the preset flag first; call_once is skipped so each env is fresh)
std::vector<int> defaults() {
    live_flag_vals[LF_PRESET_NON_EXACT].store(live_flag_default_env(LF_PRESET_NON_EXACT));
    std::vector<int> v(LF_COUNT);
    for (int i = 0; i < LF_COUNT; i++) v[i] = live_flag_default_env(i);
    return v;
}
const std::map<int, int> kWant = {
    {LF_PHONE_MESH_SHADOW_SKIP, 1}, {LF_P2_CUBE_DIRTY, 1}, {LF_P2_OCC_SKIP, 8},
    {LF_P2_OCC_GROUP, 8},           {LF_P2_OCC_MIN, 16},   {LF_P2_GAME_AA, 1},
};
}   // namespace

int main() {
    unsetenv("RX_VK_PRESET");
    unsetenv("RX_VK_PRESET_NON_EXACT");
    for (int i = 0; i < LF_COUNT; i++) unsetenv(live_flag_names[i]);
    const std::vector<int> off = defaults();
    expect(off[LF_PRESET_NON_EXACT] == 0, "unset: the preset is off");
    for (auto [f, v] : kWant) expect(off[f] == 0, "unset: each of the six lossy switches is 0 (the base's default)");

    int n = 0;
    for (const auto& e : kNonExactPresetEntries) {
        if (e.flag == LF_COUNT) break;
        n++;
        expect(kWant.count(e.flag) && kWant.at(e.flag) == e.non_exact_val && e.exact_val == 0,
               "table entry: one of the six, at its tested value, 0 off");
    }
    expect(n == (int)kWant.size(), "table: exactly six entries");

    for (const char* name : {"optimized-lossy", "OPTIMIZED-LOSSY", "phone-optimized-non-exact"}) {
        setenv("RX_VK_PRESET", name, 1);
        const std::vector<int> on = defaults();
        expect(on[LF_PRESET_NON_EXACT] == 1, "preset name (or its alias) turns the preset on");
        for (int i = 0; i < LF_COUNT; i++) {
            if (i == LF_PRESET_NON_EXACT) continue;
            if (kWant.count(i)) expect(on[i] == kWant.at(i), "on: a lossy switch at its tested value");
            else if (on[i] != off[i]) std::printf("FAIL: on: %s changed (%d -> %d)\n", live_flag_names[i], off[i], on[i]), failures++;
        }
    }
    setenv("RX_VK_PRESET", "optimized-lossy", 1);
    setenv("RX_VK_P2_OCC_SKIP", "0", 1);
    setenv("RX_VK_P2_GAME_AA", "0", 1);
    std::vector<int> tweak = defaults();
    expect(tweak[LF_P2_OCC_SKIP] == 0 && tweak[LF_P2_GAME_AA] == 0 && tweak[LF_P2_OCC_GROUP] == 8,
           "a switch's own env var wins over the preset, the others keep the preset's");
    unsetenv("RX_VK_P2_OCC_SKIP");
    unsetenv("RX_VK_P2_GAME_AA");
    setenv("RX_VK_PRESET", "optimized", 1);
    expect(defaults()[LF_PRESET_NON_EXACT] == 0, "another preset name leaves it off");

    if (failures) return 1;
    std::printf("optimized_lossy_preset_test: ok\n");
    return 0;
}
