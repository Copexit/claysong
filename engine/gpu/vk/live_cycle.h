// (claysong perf I1) RX_VK_CYCLE=<spec>: the engine itself flips the live flags (vk_live_flags.h)
// between configs in windows of a fixed number of frames and logs one record per window, so an off-device script
// can pair windows. The pure parts here (spec, order, median); the hook is
// live_cycle_tick in vk_replay.cpp. Port of Upstream's live cycler (upstream-h2 vk_replay.cpp live_cfgs). No GPU here.
#pragma once

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <cstdlib>
#include <string>
#include <utility>
#include <vector>

namespace live_cycle {

struct Cfg {
    std::string name;
    std::vector<std::pair<int, int>> set;   // (flag index, value); the flags left out keep their startup value
};

/// The live flag a spec word names: the registry's name ("RX_VK_W168_PIPE_ZONE_EVICT") or the same without RX_VK_ in
/// any case ("w168_pipe_zone_evict"). -1: not a live flag.
inline int flag_index(const std::string& word, const char* const* names, int n) {
    std::string up;
    for (char ch : word) up += (char)std::toupper((unsigned char)ch);
    if (up.rfind("RX_VK_", 0) != 0) up = "RX_VK_" + up;
    for (int i = 0; i < n; i++)
        if (up == names[i]) return i;
    return -1;
}

inline std::string trim(const std::string& s) {
    const size_t a = s.find_first_not_of(" \t\r\n"), b = s.find_last_not_of(" \t\r\n");
    return a == std::string::npos ? std::string() : s.substr(a, b - a + 1);
}

/// "base:;base2:;w168:w168_pipe_zone_evict=1,part_max=64": configs split by ';', each "name:" and its assignments split by
/// ',' or spaces ("base:" = the startup values, as Upstream's configs file). Any word that is not a live flag refuses the
/// whole spec (empty result, err says why): an arm that silently equals base would read as a null result.
inline std::vector<Cfg> parse(const std::string& spec, const char* const* names, int n, std::string& err) {
    std::vector<Cfg> v;
    size_t i = 0;
    while (i <= spec.size()) {
        size_t j = spec.find(';', i);
        if (j == std::string::npos) j = spec.size();
        const std::string c = trim(spec.substr(i, j - i));
        i = j + 1;
        if (c.empty()) continue;
        const size_t colon = c.find(':');
        Cfg cfg{colon == std::string::npos ? std::string() : trim(c.substr(0, colon)), {}};
        if (cfg.name.empty() || cfg.name.find_first_of(" ,=") != std::string::npos) {
            err = "config without a plain name: '" + c + "'";
            return {};
        }
        for (const Cfg& o : v)
            if (o.name == cfg.name) {
                err = "config name used twice: " + cfg.name;
                return {};
            }
        std::string rest = c.substr(colon + 1);
        std::replace(rest.begin(), rest.end(), ',', ' ');
        size_t k = 0;
        while ((k = rest.find_first_not_of(" \t", k)) != std::string::npos) {
            const size_t e = std::min(rest.find_first_of(" \t", k), rest.size());
            const std::string tok = rest.substr(k, e - k);
            k = e;
            const size_t eq = tok.find('=');
            const int idx = eq == std::string::npos ? -1 : flag_index(tok.substr(0, eq), names, n);
            char* end = nullptr;
            const long val = eq == std::string::npos ? 0 : std::strtol(tok.c_str() + eq + 1, &end, 10);
            if (idx < 0 || eq + 1 == tok.size() || *end) {
                err = cfg.name + ": '" + tok + "' is not <live flag>=<integer> (only vk_live_flags.h flags can flip live)";
                return {};
            }
            cfg.set.emplace_back(idx, (int)val);
        }
        v.push_back(std::move(cfg));
    }
    if (v.size() < 2) {
        err = "needs at least two configs (e.g. 'base:;base2:')";
        return {};
    }
    return v;
}

/// Window w's config: each round runs the n configs forward then backward (c0 c1 .. cn-1 cn-1 .. c0), so every config and
/// c0 (the base) form an A B B A quad inside the round, symmetric about its middle: linear drift cancels.
inline int config_of(int64_t w, int n) {
    const int p = (int)(w % (2 * n));
    return p < n ? p : 2 * n - 1 - p;
}
inline int64_t round_of(int64_t w, int n) { return w / (2 * n); }

inline double median(std::vector<int64_t> v) {
    if (v.empty()) return 0;
    const size_t h = v.size() / 2;
    std::nth_element(v.begin(), v.begin() + h, v.end());
    if (v.size() % 2) return (double)v[h];
    return ((double)v[h] + (double)*std::max_element(v.begin(), v.begin() + h)) / 2;
}

}   // namespace live_cycle
