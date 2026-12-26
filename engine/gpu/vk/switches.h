// (claysong) The switches, in one table (switches.def): every RX_, HOS_ and CLAYSONG_ name the renderer or the host reads from
// the environment, what kind of switch it is, what it does unset and what setting it does. The reads stay where they are used;
// tests/test_switch_table.py fails on a name read in the source that the table does not have, on a row nothing reads, and on a
// removed name that is still read. At the start the renderer says which switches the run has set (switches::report): a log
// then shows how far a run is from the defaults. A name that is no switch (a typo, or one from another build) and a removed
// one are said by the builder, which gives the game its environment (build_core::game_env's strangers).
//
// The kinds:
//   diag    logging, statistics, dumps, self-checks, fault injection: nothing for a run that does not set it
//   tune    a number with one built-in default for every PC
//   kill    turns off, or back to an older way, something that is on for every PC
//   attempt turns on something that is off for every PC: an experiment nobody ships
//   hw      unset, it follows the PC: the GPU's vendor or driver, its VRAM, the CPU count, the OS
//   player  a setting the player has (the Insert menu, longshot_options.ini), or one the launcher or the Builder sets
//
// A choice (tune, hw, player) is no switch read where it is used: it is a system mod's hidden setting, and its old name a
// SETTING(name, "mod:key") row, which sets the setting for the run when the environment has it (run_set.rs switches).
//
// A new switch needs a row here. A switch that is done with goes: its reads are deleted and its row becomes GONE(name, since,
// what became of it), so a run that still sets it is told. Plain code with no Vulkan calls: the test compiles it alone.
#pragma once

#include <cstddef>
#include <cstring>
#include <string>

namespace mkwvk::switches {

enum class Kind { diag, tune, kill, attempt, hw, player };
inline const char* kind_name(Kind k) {
    static const char* const names[] = {"diag", "tune", "kill", "attempt", "hw", "player"};
    return names[(int)k];
}

struct Row {
    const char* name;
    Kind kind;
    const char* type;      // (bool, int, float, string or enum)
    const char* unset;     // (what the renderer does with it unset; for hw, the rule)
    const char* summary;   // (what setting it does)
};
struct Setting {
    const char* name;
    const char* setting;   // (the system mod's id and the setting's key, "system/renderer-settings:mirrors")
};
struct Gone {
    const char* name;
    const char* since;     // (the day its reads were deleted, YYYY-MM-DD)
    const char* became;    // (what a run that set it gets now)
};

// (sorted by name: find() is a binary search, and the test checks the order)
inline constexpr Row rows[] = {
#define SW(name, kind, type, unset, summary) {#name, Kind::kind, #type, unset, summary},
#define GONE(name, since, became)
#define SETTING(name, setting)
#include "switches.def"
#undef SW
#undef GONE
#undef SETTING
};
inline constexpr Gone gone[] = {
#define SW(name, kind, type, unset, summary)
#define GONE(name, since, became) {#name, since, became},
#define SETTING(name, setting)
#include "switches.def"
#undef SW
#undef GONE
#undef SETTING
    {nullptr, nullptr, nullptr},   // (the end; so the array is never empty)
};
inline constexpr Setting settings[] = {
#define SW(name, kind, type, unset, summary)
#define GONE(name, since, became)
#define SETTING(name, setting) {#name, setting},
#include "switches.def"
#undef SW
#undef GONE
#undef SETTING
    {nullptr, nullptr},   // (the end)
};
inline constexpr size_t row_count = sizeof rows / sizeof rows[0];

/// The switch's row; nullptr when the table has none of that name
inline const Row* find(const char* name) {
    size_t lo = 0, hi = row_count;
    while (lo < hi) {
        const size_t mid = lo + (hi - lo) / 2;
        const int c = std::strcmp(rows[mid].name, name);
        if (!c) return &rows[mid];
        if (c < 0) lo = mid + 1;
        else hi = mid;
    }
    return nullptr;
}
/// A switch that sets a setting; nullptr when the name is none
inline const Setting* find_setting(const char* name) {
    for (const Setting* s = settings; s->name; s++)
        if (!std::strcmp(s->name, name)) return s;
    return nullptr;
}
/// A removed switch's entry; nullptr when the name is none
inline const Gone* find_gone(const char* name) {
    for (const Gone* g = gone; g->name; g++)
        if (!std::strcmp(g->name, name)) return g;
    return nullptr;
}
/// Whether an environment name is the game's to answer for when it is no switch: RX_ or HOS_ and what follows. A CLAYSONG_
/// name is said when it is a switch and passed over when it is none: the launcher and the Builder have their own
inline bool ours(const char* name, size_t len) {
    return (len > 3 && !std::strncmp(name, "RX_", 3)) || (len > 4 && !std::strncmp(name, "HOS_", 4));
}
/// Whether a name could be a row at all: one of the three families
inline bool listed_family(const char* name, size_t len) { return ours(name, len) || (len > 9 && !std::strncmp(name, "CLAYSONG_", 9)); }

/// What the run has set, said through log(const char* line): one line naming every switch set with its value and kind
/// ("vk: switches set (2): RX_VK_ASYNC=0 (hw), RX_VK_DRAW_STATS=1 (diag)", or "vk: switches set: none"). A name that is no
/// switch is the builder's to say (build_core::game_env). env: the environment's entries, "NAME=value", ended by a nullptr
/// (environ). A value that names a file or folder is said as "<a path>", and another is cut at 48 characters. Returns how
/// many switches were set.
template <class Log> int report(const char* const* env, Log log) {
    std::string set;
    int n_set = 0;
    for (const char* const* e = env; e && *e; e++) {
        const char* eq = std::strchr(*e, '=');
        if (!eq || !listed_family(*e, (size_t)(eq - *e))) continue;
        const std::string name(*e, (size_t)(eq - *e));
        const Row* r = find(name.c_str());
        const Setting* st = r ? nullptr : find_setting(name.c_str());
        if (r || st) {
            std::string value(eq + 1);
            if (value.find_first_of("/\\") != std::string::npos) value = "<a path>";   // (a log is shared: no folder names)
            else if (value.size() > 48) value = value.substr(0, 45) + "...";
            set += (n_set++ ? ", " : "") + name + "=" + value + " (" + (r ? kind_name(r->kind) : std::string("sets ") + st->setting) + ")";
        }
    }
    if (n_set) log(("vk: switches set (" + std::to_string(n_set) + "): " + set).c_str());
    else log("vk: switches set: none");
    return n_set;
}

} // namespace mkwvk::switches
