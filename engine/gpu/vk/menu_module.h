// What a module of gpu/vk/menu/ includes (#1633, #2434): the options it acts on (vk_menu.h's Options, opts) and what it
// asks the renderer. A module is one feature's part of the renderer: its applier (MENU_SETTINGS, menu/settings_apply.h:
// an effect run when the game's snapshot moves a value, or a value the renderer holds), its buttons (MENU_PRESS), its
// locks (MENU_LOCK) and the capabilities it reports. It reads the game's settings where it uses them (settings_now).
// The settings themselves are the game's (game/mods/*/mod.toml), drawn by the menu system mod.
#pragma once

#include "vk_menu.h"

#include <algorithm>   // (what a module's texts and hints commonly use)
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <string>

#include "menu/fmt_text.h"   // (a text from a format: fmt_text)


namespace mkwvk {

/// (an input recording now, the host's input_status: menu/input_recording.cpp's presses; refused: why the last start was not)
struct MenuInputStatus {
    int mode = 0, started = 0, held = 0, diverged = 0;   // (mode 0 nothing, 1 recording, 2 playing)
    unsigned frame = 0, end = 0, syncs = 0;
    float largest = 0;
    char path[512] = {};
    const char* refused = nullptr;
};
// ---- what modules ask the renderer: vk_menu.cpp defines these; tests/menu_model_fixture.py stands in for them ----
const char* menu_dlss_why_text(int why);   // (why NVIDIA DLSS does not run here, for DLSS's DlssWhy: the Upscaler's and DLSS FG's lines)
int upscaler();   // (the upscaler that runs now, upscaler_rows.h's: what the Upscaler row shows)
bool upscaler_waits();   // (the Upscaler row's value waits for the restart: vk_temporal.h temporal_row runs another)
int upscaler_row();   // (what the Upscaler row shows and steps from: upscaler(), or the value that waits for the restart)
unsigned upscalers_available();   // (one bit per upscaler that runs here: upscaler_rows.h bit)
bool dlss5_offered();   // (DLSS 5 can run here: NVIDIA's nvngx_dlssnr.dll found, an NVIDIA GPU, a build with DLSS)
bool dlss5_model_offered();   // (the DLSS 5 model row shows: an RTX 50 with both files, NVIDIA's and the FP16 one)
void binds_moved();   // (the renderer moved the host's bindings: the game reads their lines back, LsRendererStatus.binds_serial)
void bug_report_save();   // (the Bug report: gathered from the whole menu, written on a thread: vk_bug_report.h)
void menu_restart_game();   // (the game started again: its window closes, and the builder starts it, host/hos_close.c; the menu saved first)
void menu_quit_game();      // (the game's window closed, as the player would; the menu saved first)
const char* menu_version();   // (this build's version: builder/crates/build-compile gives it to gpu/vk/vk_version.cpp alone)
void menu_redraw();   // (the menu drawn again at its next frame: a list it shows changed)
bool menu_on_tab(const char* tab);   // (the menu is open on this tab (its id), not on a page of it)
void menu_rumble_test();   // (Test vibration: a short buzz on the controller used last, the host's rumble_test)
MenuInputStatus menu_input_status();
void menu_input_record(int start);   // (Record input: start 1, stop 0; the host's input_record)
void menu_input_play(int start);   // (the last recording played with Drift correction's choice, start 0 stops: input_play)
void menu_input_play_file(int index);   // (the folder's index-th newest recording played, likewise)
const char* menu_input_recording(int index);   // (the folder's index-th newest recording's path, nullptr past the last)
namespace i18n {   // (vk_menu_i18n.h: the languages the language rows choose between)
int lang_count();
const char* lang_name(int index);
int game_lang_count();
const char* game_lang_name(int index);
} // namespace i18n
// ---- end of what modules ask the renderer ----

} // namespace mkwvk
