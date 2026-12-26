// (claysong) RX_VK_READBACK_LATE=<rule>[,<rule>...]: the CPU reads of GPU results that do not wait for their write-back
// (vk_replay.cpp invalidate). The CPU then reads what guest memory holds: the newest write-back already made, the frame
// before's. Unset: default_sizes(), the culling camera block's 0x3980 bytes on every PC, and on the Steam Deck and
// handhelds `newest` too (device_policy.h readback_late_newest: +20% on a Steam Deck OLED) (below: the game reads it right
// after submitting the work that fills it, so on the console it cannot count on that work being done either; the reads of it
// were 40 to 45% of the readback wait on a Steam Deck). Every other read waits: the exposure meter, whose late read is the
// white flashes, and Overworld Field's culling tables, not shown safe to read late. =0: no rule, every read waits. Two rules,
// either is enough:
//   newest       the range's writer is the newest submission handed out: the game reads it right after submitting the work
//                that fills it, so it cannot count on that work being done;
//   <hex size>   every range of exactly that many bytes, whoever wrote it.
// The game on a Steam Deck OLED: with no rule a readback that waits takes 2.4 ms on a heavy view and 4.5 to 4.9 in
// Overworld Field. Two 0x3980-byte ranges are 40 to 45% of that wait, six ranges of 0x8b040 and 0x9b040 bytes most of the rest.
// `newest` alone brings it to 0.01 ms (24 to 30 fps on the heavy view), `3980` alone to 1.6 ms (25 fps). RX_VK_LOG_READBACK_RANGES=1 logs the ranges, to
// find them on other hardware. Not a rule for every range: the exposure meter read late is the white flashes the wait is
// there for (invalidate's comment).
#pragma once
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace readback_late {

struct Rules {
    bool newest = false;
    std::vector<uint64_t> sizes;
    bool any() const { return newest || !sizes.empty(); }
};

/// The rule unset: the culling camera block's size
inline std::vector<uint64_t> default_sizes() { return {0x3980}; }

inline Rules parse(const char* text) {
    Rules r;
    for (const char* p = text; p && *p;) {
        if (!strncmp(p, "newest", 6)) r.newest = true;
        else if (const uint64_t n = strtoull(p, nullptr, 16)) r.sizes.push_back(n);
        p = strchr(p, ',');
        if (p) p++;
    }
    return r;
}

inline bool wanted(const Rules& r, uint64_t size, bool newest) {
    if (newest && r.newest) return true;
    for (const uint64_t s : r.sizes)
        if (s == size) return true;
    return false;
}

} // namespace readback_late
