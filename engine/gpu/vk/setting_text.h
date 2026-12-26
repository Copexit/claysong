// A hidden setting's value as the text its old switch had, for a rule that still takes that text (a parse the checks
// drive with strings: mesh_mode.h choose, fallback_lanes.h parse_lanes, target_pool's idle_presents and reuse_level, ...).
// nullptr is the switch unset: the setting's 0, Auto.
#pragma once

#include <cstdint>
#include <cstdio>
#include <initializer_list>

namespace mkwvk {

struct SettingText {
    char buf[16] = {};
    bool set = false;
    const char* c_str() const { return set ? buf : nullptr; }
};

/// A slider whose 0 is Auto: v - add as the switch's whole number (add 1: the setting's 1 is the old 0)
inline SettingText setting_number(int32_t v, int32_t add = 0) {
    SettingText t;
    if (v > 0) t.set = true, std::snprintf(t.buf, sizeof t.buf, "%d", (int)(v - add));
    return t;
}
/// A choice of Auto, Off, On: Off "0", On "1"
inline SettingText setting_choice(int32_t v) {
    SettingText t;
    if (v == 1 || v == 2) t.set = true, t.buf[0] = v == 2 ? '1' : '0';
    return t;
}
/// Any other choice: option v's switch text (words[0] is Auto's, nullptr)
inline const char* setting_word(int32_t v, std::initializer_list<const char*> words) {
    return v > 0 && (size_t)v < words.size() ? words.begin()[v] : nullptr;
}

} // namespace mkwvk
