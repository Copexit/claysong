// live_cycle (gpu/vk/live_cycle.h, RX_VK_CYCLE): the spec read against the live flag registry, a word that is not a live
// flag refusing the whole spec, the A B B A window order and the median. No game, no GPU.
//   c++ -std=c++20 -I gpu/vk/compat tests/live_cycle_test.cpp -o /tmp/lc && /tmp/lc
#include "../gpu/vk/live_cycle.h"
#include "../gpu/vk/vk_live_flags.h"

#include <cstdio>

namespace {
int failures = 0;
void expect(bool ok, const char* what) {
    if (!ok) std::printf("FAIL: %s\n", what), failures++;
}
std::vector<live_cycle::Cfg> parse(const char* spec, std::string* err_out = nullptr) {
    std::string err;
    auto v = live_cycle::parse(spec, mkwvk::live_flag_names, mkwvk::LF_COUNT, err);
    if (err_out) *err_out = err;
    return v;
}
}   // namespace

int main() {
    auto v = parse(" base: ; base2:;w168:w168_pipe_zone_evict=1, RX_VK_PART_MAX=64 ;");
    expect(v.size() == 3 && v[0].name == "base" && v[0].set.empty() && v[1].name == "base2" && v[1].set.empty(),
           "base and base2: names, no assignments");
    expect(v.size() == 3 && v[2].set.size() == 2 && v[2].set[0] == std::make_pair((int)mkwvk::LF_W168_PIPE_ZONE_EVICT, 1) &&
               v[2].set[1] == std::make_pair((int)mkwvk::LF_PART_MAX, 64),
           "short lower-case and full names, ',' and ' ' between them");
    expect(parse("base:;neg:tex_lod_bias_centi=-50").at(1).set.at(0).second == -50, "a negative value");
    std::string err;
    expect(parse("base:;x:RX_VK_ASYNC=1", &err).empty() && !err.empty(), "a switch that is not live refuses the spec");
    expect(parse("base:;x:w168_pipe_zone_evict", &err).empty(), "a flag without a value refuses");
    expect(parse("base:;x:w168_pipe_zone_evict=1x", &err).empty(), "a value that is not an integer refuses");
    expect(parse("base:;base:", &err).empty(), "a name used twice refuses");
    expect(parse("base:", &err).empty(), "one config alone refuses");
    expect(parse("base:;w168_pipe_zone_evict=1", &err).empty(), "a config without a name refuses");
    expect(parse("", &err).empty(), "nothing refuses");

    // (3 configs: 0 1 2 2 1 0 | 0 1 2 2 1 0: each config with the base in an A B B A quad per round)
    const int want[12] = {0, 1, 2, 2, 1, 0, 0, 1, 2, 2, 1, 0};
    bool order = true;
    for (int w = 0; w < 12; w++) order &= live_cycle::config_of(w, 3) == want[w] && live_cycle::round_of(w, 3) == w / 6;
    expect(order, "rounds forward then backward");
    expect(live_cycle::config_of(0, 2) == 0 && live_cycle::config_of(1, 2) == 1 && live_cycle::config_of(2, 2) == 1 &&
               live_cycle::config_of(3, 2) == 0,
           "two configs: A B B A");

    expect(live_cycle::median({5, 1, 3}) == 3 && live_cycle::median({4, 1, 3, 2}) == 2.5 && live_cycle::median({}) == 0,
           "median of odd, even and no samples");
    if (!failures) std::printf("live_cycle: all passed\n");
    return failures != 0;
}
