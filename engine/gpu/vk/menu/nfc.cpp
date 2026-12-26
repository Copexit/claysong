// The Insert menu's NFC tab (#1633): the NFC tags in the player's folder (host/nn_nfp.c: the Claysong Launcher's NFC page puts
// them there), one chosen and held to the game's reader or taken away, and a tag scanned with a Switch 2 Pro Controller's
// reader into the folder. The list is the host's, asked again each time the menu opens (refresh_nfc, by vk_menu.cpp:
// menu/nfc.h); the choice is kept in the options file as any row's, by its place in the list, which refresh_nfc keeps
// within the list.
#include "menu/caps_name.h"   // (a name cut on a UTF-8 character's boundary)
#include "menu_module.h"

#include "menu/nfc.h"

#include "vk_internal.h"   // (host: the tags, the reader, the scan)
#include "menu/settings_apply.h"

#include <algorithm>
#include <cstdio>
#include <string>

namespace mkwvk {

int nfc_choice = 0;   // (the NFC tag row: the chosen tag's place in the host's list)

// (claysong) the NFC tab: the NFC tags in the player's folder (host/nn_nfp.c: the Claysong Launcher's NFC page puts them there),
// one chosen and held to the game's reader. The list is the host's, asked again each time the menu opens (refresh_nfc)
constexpr int kMaxNfc = 256;
int nfc_listed = 0;
std::string nfc_said;   // (what the last tap did, under the row's help)
bool can_nfc() { return host && host->nfc_count && host->nfc_name && host->nfc_tap && host->nfc_state; }
/* The Scan row: what the scan is doing, or did (variant 0: the longest; 1: the one now, when the scan has said something; no
   more: the menu asks for the next line until nullptr, measure_help) */
/// The NFC tags listed again (the menu opened): the row's range is theirs, the choice kept by its name
void refresh_nfc() {
    if (!can_nfc()) return;
    const std::string was = nfc_listed ? host->nfc_name(std::clamp(nfc_choice, 0, nfc_listed - 1)) : "";
    nfc_listed = std::min(host->nfc_count(), kMaxNfc);
    nfc_choice = 0;
    for (int i = 0; i < nfc_listed && !was.empty(); i++)
        if (was == host->nfc_name(i)) nfc_choice = i;
    nfc_said.clear();
}
void nfc_press(bool tap) {
    if (!can_nfc()) return;
    if (!tap) {
        host->nfc_tap(-1);
        nfc_said = "The NFC tag is off the reader.";
    } else if (!nfc_listed) {
        nfc_said = "There is no tag to tap: add one on the Claysong Launcher's NFC page.";
    } else if (!host->nfc_tap(nfc_choice)) {
        nfc_said = fmt_text("\"%s\" is not an NFC tag's dump.", host->nfc_name(nfc_choice));
    } else {
        nfc_said = fmt_text((host->nfc_state() & 2) || (host->nfc_state() & 8)
                                   ? "\"%s\" is at the reader: close the menu and the game reads it."
                                   : "\"%s\" is at the reader. The game is not asking for one yet: it reads it when it does.",
                               host->nfc_name(nfc_choice));
    }
}
/// (the scan's state since the last ask: changed, the tab drawn again; ended with a tag saved, the list asked again)
bool nfc_scan_moved() {
    static int scan_was = 0;
    const int scan = host && host->nfc_scan ? host->nfc_scan(0) : 0;
    if (scan == scan_was) return false;
    if (scan == 2) refresh_nfc();
    scan_was = scan;
    return true;
}

namespace {
void nfc_scan_start() {
    if (host && host->nfc_scan) host->nfc_scan(1);
}
} // namespace


// (#2434: the NFC tag from the game's snapshot, held to the tags listed now: its place in the host's list)
MENU_SETTINGS(nfc, "nfc_tag") { take_setting(nfc_choice, std::clamp(now.nfc_tag, 0, std::max(0, nfc_listed - 1))); }

// (#2434: its buttons by their keys, apart from the rows: the game's typed press)
MENU_PRESS(tap_tag, "tap_tag", false) { nfc_press(true); }
MENU_PRESS(remove_tag, "remove_tag", false) { nfc_press(false); }
MENU_PRESS(scan_tag, "scan_tag", false) { nfc_scan_start(); }

/// The NFC folder's tags for the capabilities, in the NFC tag's order
void menu_caps_nfc(LsCapabilities* out) {
    out->n_nfc_tags = 0;
    for (int i = 0; can_nfc() && i < nfc_listed && out->n_nfc_tags < LS_CAPS_LIST; i++)
        caps_name(out->nfc_tags[out->n_nfc_tags++], LS_CAPS_NAME_BYTES, host->nfc_name(i));
}

} // namespace mkwvk
