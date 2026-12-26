// (claysong) Which gamepad buttons confirm and go back in the Insert menu: the ones the Switch's A and B are bound to (the
// Controls page, the Layout preset), so the menu answers to A and B as the game does. With the Console layout, the default,
// A is the right face button and B the bottom one, as on a Switch; with Xbox / PC, A is the bottom one. A binding the menu
// cannot use (none, or not a face button: the menu keeps the D-pad, Home and the shoulders) falls back to the bottom button
// confirming and the right one going back. Plain arithmetic: tests/test_menu_keys.py checks it with the real menu_tick's use.
#pragma once

#include <cstdint>

namespace mkwvk::menu_keys {

// (the gamepad's face buttons by position, as vk_api.h's HOS_PAD_SOUTH ... HOS_PAD_NORTH)
enum { kSouth = 0, kEast = 1, kWest = 2, kNorth = 3 };

/// a and b: the pad positions the Switch's A and B are bound to (-1 none); *confirm, *back: the menu's
inline void confirm_back(int a, int b, int* confirm, int* back) {
    const bool face_a = a >= kSouth && a <= kNorth, face_b = b >= kSouth && b <= kNorth;
    *confirm = face_a ? a : kSouth;
    *back = face_b && b != *confirm ? b : *confirm == kEast ? kSouth : kEast;
}

/// The button prompts' dot for a position (vk_ui_theme.h glyph: 0 the top, 1 the right, 2 the left, 3 the bottom)
inline int dot(int position) {
    switch (position) {
    case kNorth: return 0;
    case kEast: return 1;
    case kWest: return 2;
    default: return 3;
    }
}

/// (claysong) The button that pastes into a text field of the menu while it has the keyboard: the top face button, else the
/// first of the left, the right and the bottom that neither confirms nor goes back
inline int paste(int confirm, int back) {
    const int order[4] = {kNorth, kWest, kEast, kSouth};
    for (int i = 0; i < 4; i++)
        if (order[i] != confirm && order[i] != back) return order[i];
    return kNorth;
}

/// The button that makes the menu compact and full again: the one Y is printed on (a Console pad's left one, any other's
/// top one, a PlayStation's triangle), or a spare one where it confirms or goes back
inline int compact(bool console, int confirm, int back) {
    const int y = console ? kWest : kNorth;
    return y != confirm && y != back ? y : paste(confirm, back);
}

/// Whether the menu has a job of its own for the Windows virtual key `vk` (a click, Backspace, Tab, Enter, Esc, Space, Page
/// Up and Down, End, Home, the arrows, Insert, Delete, Q, E, W, A, S, D, F1): the Compact menu key bound to one keeps that
/// job and makes nothing compact, so the menu is never left without a way to move, choose or close.
inline bool menu_uses(int vk) {
    switch (vk) {
    case 0x01: case 0x08: case 0x09: case 0x0D: case 0x1B: case 0x20: case 0x21: case 0x22: case 0x23: case 0x24:
    case 0x25: case 0x26: case 0x27: case 0x28: case 0x2D: case 0x2E: case 'Q': case 'E': case 'W': case 'A': case 'S':
    case 'D': case 0x70:
        return true;
    default:
        return false;
    }
}

/// Whether `vk` is the compact key `key` or one of its sides (Shift bound: either Shift; Right Shift bound: it alone), so
/// holding it is not another key pressed with it
inline bool same_key(int vk, int key) {
    if (vk == key) return true;
    switch (key) {
    case 0x10: return vk == 0xA0 || vk == 0xA1;
    case 0x11: return vk == 0xA2 || vk == 0xA3;
    case 0x12: return vk == 0xA4 || vk == 0xA5;
    default: return false;
    }
}

/// The compact menu's key: it acts when let go, and only if it went down with the menu's page shown (`can`, all the while)
/// and no other key was pressed while it was held (Right Shift+Tab is Shift+Tab)
struct HeldAlone {
    bool held = false, alone = false;
    bool tick(bool down, bool can, bool other) {
        if (down && !held) alone = true;
        if (!can || other) alone = false;
        const bool acts = held && !down && alone;
        held = down;
        return acts;
    }
};

/// The menu opened for a mod's permission prompt (game.h game_mod_prompt: the Mods tab draws it, the menu mod shows that
/// tab while one waits): once for each prompt, when its serial comes, never again while it waits, so the player's close
/// stands (the prompt waits in the Mods tab). It opened the menu itself and the prompt is answered with the menu still
/// open: the menu closes again. Before, the menu was opened at every present while a prompt waited, and a prompt not
/// drawn on the page shown left a menu no key could close
struct PromptOpens {
    uint32_t seen = 0;          // (the serial last opened for: 0 none)
    bool opened = false;        // (this prompt opened the menu, which is still open)
    /// One present: `serial` the prompt waiting (0 none), `open` whether the menu is open. +1 open it, -1 close it, 0 none
    int tick(uint32_t serial, bool open) {
        if (!open) opened = false;   // (closed by the player: no longer the prompt's to close)
        if (serial && serial != seen) {
            seen = serial;
            if (open) return 0;
            opened = true;
            return 1;
        }
        if (!serial && seen) {
            seen = 0;
            const bool close = opened && open;
            opened = false;
            return close ? -1 : 0;
        }
        return 0;
    }
};

} // namespace mkwvk::menu_keys
