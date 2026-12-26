// The Insert menu's Audio tab (#1633), after the game volume rows (system/audio's, the host's): where the game plays
// sound (the host's playback devices, host/audio_output_devices.h), the speakers it mixes for (host/nn_audio.c
// au_menu_output), and the microphone the clayflute hears (host/nn_audio_in.c), its gain and a live test of it. The device lists and the choices are this
// module's; vk_menu.cpp keeps their lines in the options file and draws the test's meter (menu/audio.h).
#include "menu/caps_name.h"   // (a name cut on a UTF-8 character's boundary)
#include "menu_module.h"

#include "menu/audio.h"

#include "../../../host/audio_output_devices.h"
#include "vk_internal.h"    // (host: the host's devices and microphones)
#include "menu/settings_apply.h"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace mkwvk {

int output_pick = 0;   // (the Output device row: 0 Default, then output_devices from 1; past them, the saved one unplugged)
constexpr int kMaxMics = 64;   // (the Microphone row: Off, Default, then at most this many of the host's)

// The playback row stores an endpoint ID, never its position or possibly duplicated display name.
// Menu state uses menu_mu, shared by menu_tick and the control bridge (vk_menu.cpp); the host mailbox has its own lock.
struct OutputChoice { std::string id, name; };
std::vector<OutputChoice> output_devices;
std::string output_want, output_saved_name;
bool output_missing = false;
bool can_outputs() {
    return host && host->audio_output_count && host->audio_output_info && host->audio_output_select && host->audio_output_state;
}
bool output_forced() { const char* e = getenv("HOS_AUDIO_DEVICE"); return e && *e; }
std::string output_id_key(const char* text) {
    std::string s(text ? text : "");
    while (!s.empty() && (s.back() == '\r' || s.back() == '\n')) s.pop_back();
    char valid[HOS_OUTPUT_ID_CAP];
    return audio_output_copy_id(valid, sizeof valid, s.c_str()) ? s : std::string();
}
std::string output_name_key(const char* text) {
    std::string s(text ? text : "");
    while (!s.empty() && (s.back() == '\r' || s.back() == '\n')) s.pop_back();
    for (char& c : s) if ((unsigned char)c < 0x20 || c == 0x7f) c = ' ';
    return s;
}

// (claysong) the Microphone row: Off, the system's default, or one of the host's microphones (host/nn_audio_in.c: the
// clayflute's input streams), told to the host by its name (host->mic_select) whenever it changes. The chosen one is kept by
// its name, mic_want, also while it is unplugged: the row then has one more entry for it, "<name> (not connected)", the
// host lets the default stand in and opens it again once it is back, and the name stays in the ini. In the ini the name is
// cut to kMicNameKept bytes (at a character's start), so the line fits the 80-byte readers of the file (host/nn_hid.c,
// nn_applet.c, hos_main.c), and a name is matched by that much of it (the row lists kMaxMics, above, at most)
constexpr size_t kMicNameKept = 60;
std::string mic_want;      // (the chosen microphone's name, cut to kMicNameKept; empty: Off or the default chosen)
bool mic_missing = false;  // (mic_want is not plugged in: the row's last entry, 2 + mic_listed, stands for it)
int mic_listed = 0;        // (the microphones as the host last listed them)
bool can_mic() { return host && host->mic_count && host->mic_name && host->mic_select; }
size_t text_char_start(const std::string& text, size_t at) {
    while (at > 0 && at < text.size() && ((unsigned char)text[at] & 0xc0) == 0x80) at--;
    return at;
}
std::string mic_key(const char* name) {
    std::string k(name ? name : "");
    for (char& c : k)   // (a device's name goes into longshot_options.ini: a line break in it would add lines there)
        if ((unsigned char)c < 0x20 || c == 0x7f) c = ' ';
    if (k.size() > kMicNameKept) k = k.substr(0, text_char_start(k, kMicNameKept));
    // (and no spaces at the end: a saved line's end, made one above, and those an older build saved with the name)
    while (!k.empty() && k.back() == ' ') k.pop_back();
    return k;
}
// Audio output: layout read at startup (host/nn_audio.c au_menu_output); Mono averages stereo live.
void refresh_outputs() {
    output_devices.clear();
    if (can_outputs()) {
        const int count = std::max(0, host->audio_output_count());
        for (int i = 0; i < count && i < 0x7ffffffd; i++) {
            char id[HOS_OUTPUT_ID_CAP], name[HOS_OUTPUT_NAME_CAP];
            if (host->audio_output_info(i, id, sizeof id, name, sizeof name)) output_devices.push_back({id, name});
        }
    }
    output_pick = 0;
    for (size_t i = 0; i < output_devices.size(); i++)
        if (output_devices[i].id == output_want) output_pick = (int)i + 1, output_saved_name = output_devices[i].name;
    output_missing = !output_want.empty() && !output_pick;
    if (output_missing) output_pick = (int)output_devices.size() + 1;
}
// (claysong) the row's choice to the host: off, the default, or a microphone by its name (and its place in the host's list,
// -1 while it is unplugged: of two with one name, the one chosen). Unplugged, the name is the kept one, cut: the host takes
// a name that starts with it
void mic_tell_host() {
    if (!can_mic()) return;
    if (opts.mic <= 1) host->mic_select(opts.mic <= 0 ? 0 : 1, "", -1);
    else if (mic_missing && opts.mic == 2 + mic_listed) host->mic_select(2, mic_want.c_str(), -1);   // (the kept name, cut)
    else host->mic_select(2, host->mic_name(opts.mic - 2), opts.mic - 2);   // (its whole name: the ini's cut is only the ini's)
}
void mic_row_ends() {
}
// (claysong) the microphones listed again (one plugged in since shows up), the row on mic_want's: the one at the row's place
// when it still has that name (two microphones of one name: the second stays chosen), else the first of that name, else
// its "(not connected)" entry while it is unplugged
void refresh_mics() {
    if (!can_mic()) {
        if (opts.mic >= 2) opts.mic = 1;
        return;
    }
    mic_listed = std::min(host->mic_count(), kMaxMics);
    int at = -1;
    if (!mic_want.empty()) {
        if (opts.mic >= 2 && opts.mic - 2 < mic_listed && mic_key(host->mic_name(opts.mic - 2)) == mic_want) at = opts.mic - 2;
        for (int i = 0; i < mic_listed && at < 0; i++)
            if (mic_key(host->mic_name(i)) == mic_want) at = i;
        opts.mic = at >= 0 ? at + 2 : 2 + mic_listed;
    } else if (opts.mic >= 2) {
        opts.mic = 1;
    }
    mic_missing = !mic_want.empty() && at < 0;
    mic_row_ends();
    mic_tell_host();
}
// (the row changed by the player: the choice is now this one, by its name; the "(not connected)" entry is kept only while
// it is the one chosen)
bool mic_testing = false; // session only, never saved or restored
int mic_levels[2] = {}, mic_test_state = 0;

/* Called at tick exit (vk_menu.cpp menu_tick), after every navigation/close path. Only an explicit button enables capture:
   the test stops off the Audio tab (menu_on_tab: the menu closed, another tab or a page), without the focus or with the
   Microphone Off. */
void mic_test_tick(bool focused) {
    if (!focused || !menu_on_tab("audio") || opts.mic == 0) mic_testing = false;
    mic_levels[0] = mic_levels[1] = 0;
    mic_test_state = host && host->mic_test ? host->mic_test(mic_testing, settings_now().microphone_gain, mic_levels) : 0;
    if (!(mic_test_state & 1)) mic_testing = false;
}


namespace {
/// (a press starts or stops the test; with the Microphone Off, or no test on this host, nothing)
void mic_test_press() {
    if (opts.mic != 0 && host && host->mic_test) mic_testing = !mic_testing;
}
} // namespace


// (#2434: the devices from the game's snapshot by their ids, as menu_init chose them from the lines, the rows' places
// following them (refresh_outputs, refresh_mics). The Speaker layout and the Microphone gain are read from the snapshot
// where they are used, the host's and mic_test_tick)
MENU_SETTINGS(audio, "output_device", "microphone") {
    if (menu::starting()) return;   // (the start pass: the devices are menu_init's, from the same lines)
    {
        const std::string id = output_id_key(now.output_device_id);
        if (id != output_want && can_outputs() && !output_forced()) {
            output_want = id;
            if (id.empty()) output_saved_name.clear();
            host->audio_output_select(output_want.c_str());
            refresh_outputs();
        }
    }
    const std::string id = mic_key(now.microphone_id);
    if (id != mic_want || (id.empty() && opts.mic != now.microphone)) {
        mic_want = id;
        opts.mic = now.microphone;
        if (!mic_want.empty()) refresh_mics();
        else {
            if (opts.mic >= 2) opts.mic = 1;
            mic_tell_host();
        }
    }
}

// (#2434: its buttons by their keys, apart from the rows: the game's typed press)
MENU_PRESS(test_microphone, "test_microphone", false) { mic_test_press(); }

/// The output devices' and the microphones' names, in their rows' orders, for the capabilities
void menu_caps_audio(LsCapabilities* out) {
    out->n_outputs = 0;
    for (const OutputChoice& o : output_devices) {
        if (out->n_outputs >= LS_CAPS_NAMES) break;
        if (o.id.size() >= LS_CAPS_ID_BYTES) continue;   // (not listed: its id would be cut into another the host cannot find)
        caps_name(out->output_ids[out->n_outputs], LS_CAPS_ID_BYTES, o.id.c_str());   // (the game keeps the chosen one's id)
        caps_name(out->outputs[out->n_outputs++], LS_CAPS_NAME_BYTES, o.name.c_str());
    }
    out->n_mics = 0;
    for (int i = 0; can_mic() && i < mic_listed && out->n_mics < LS_CAPS_NAMES; i++)
        caps_name(out->mics[out->n_mics++], LS_CAPS_NAME_BYTES, host->mic_name(i));
}

} // namespace mkwvk
