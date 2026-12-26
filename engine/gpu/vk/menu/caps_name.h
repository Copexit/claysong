// A name copied into a fixed field of the capabilities (game/settings_caps.h: LS_CAPS_NAME_BYTES), cut on a
// character's boundary: a device's or a tag's name is UTF-8, and snprintf's cut could end mid-character, which the game
// then refuses or shows as a broken character.
#pragma once

#include <cstddef>
#include <cstring>

namespace mkwvk {
/// `name` (NUL-ended UTF-8, nullptr none) into `out` (`cap` bytes), NUL-ended, at most cap - 1 bytes of it, cut at
/// the start of a character
inline void caps_name(char* out, size_t cap, const char* name) {
    if (!cap) return;
    const char* s = name ? name : "";
    size_t n = std::strlen(s);
    if (n > cap - 1) {
        n = cap - 1;
        while (n > 0 && (static_cast<unsigned char>(s[n]) & 0xC0) == 0x80) n--;
    }
    std::memcpy(out, s, n);
    out[n] = 0;
}
} // namespace mkwvk
