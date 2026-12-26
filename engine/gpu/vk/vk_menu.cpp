// The Insert menu's frame and its settings. Drawn on the renderer's painter over the window's image at the last step of a
// present (menu_record; vk_paint.h), so it costs nothing while closed and it never touches the game's picture, nor what
// frame interpolation sees. F1 always opens and closes it, Insert too by default; the game gets no keyboard or gamepad
// input while it is open.
// (claysong) Its body is the menu system mod's settings page (game/mods/menu, TypeScript, the Mods tab system mod's in its
// Mods slot), drawn with the mods' UI: this file draws no row. It keeps the frame (the dimmed game, the banner, the help
// box, the prompts) and gives the hosted tree its keys, the gamepad's (vk_menu_keys.h: the buttons the Switch's A and B are
// bound to confirm and go back) and the mouse's (UI's: vk_ui.cpp ui_tick; the window lets the mouse go while it is open: WM_APP + 8,
// host/display.c and host/posix/display_sdl.c). When the menu mod does not run, the engine's fallback page is hosted
// (longshot-game menu_fallback.rs).
// The settings are the game's (game/mods/*/mod.toml, its settings service and options file): the renderer reads
// them from the game's snapshot where it uses them (settings_now, settings_start: menu/settings_apply.h), a module's
// applier running what follows when one moves (gpu/vk/menu/*.cpp: MENU_SETTINGS),
// says what this PC has (menu_capabilities) and what it does now (menu_renderer_status), and acts on the game's typed
// actions (menu_renderer_action: MENU_PRESS). It writes no setting back: what follows from its facts (this PC's
// hardware for Auto (this PC), what it measured in play) is the game's rules' (longshot-game engine_rules).
#include "menu/caps_name.h"   // (a name cut on a UTF-8 character's boundary)
#include <atomic>
#include <chrono>
#include <cmath>
#include <cerrno>
#include <utility>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <deque>
#include <array>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <system_error>
#include <vector>

#include "vk_paths.h"
#include "vk_menu.h"
#include "menu/settings_apply.h"   // (#2434: the modules' appliers, run by menu_settings_apply)
#include "../../host/hos_atomic_file.h"
#include "vk_menu_hit.h"
#include "vk_fps.h"    // (the FPS counter's levels and numbers)
#include "vk_draw.h"   // (pipeline_cache_save: Restart now keeps what was built)
#include "vk_texture.h"   // (the FPS counter's Dev level: texture_count, texture_bytes, texture_stats)
#include "../../game/game.h"   // (the game's: the Debug tab's inventory items, GAME_CHEAT_ITEMS)
#include "vk_progress.h"   // (StartupView, version_text: the start-up screen)
#include "vk_paint.h"   // (the renderer's side of the overlay: begin, fonts, record)
#include "vk_jobs.h"
#include "ui_draw.h"   // ((claysong) MKW_UI_OUT_*: what the hosted page asks
#include "vk_ui.h"     // ((claysong) UI, the mods' UI in Rust: under the menu)
#include "vk_effects.h"   // (the mods' screen effects: a mod's page lists them, each with the player's switch)
#include "vk_ui_theme.h"
#include "vk_menu_keys.h"   // (which gamepad buttons confirm and go back: those A and B are bound to)
#include "vk_dlss.h"
#include "vk_framegen.h"   // (Frame generation by: who makes the frames now, framegen_maker)
#include "vk_bug_report.h"   // (the Gameplay tab's Bug report: what it writes, and how)
#include "../../host/hos_wide_size.h"   // (the widescreen picture's size, as host/hos_main.c works it out)
#include "../../host/fullscreen_style.h"   // (the Fullscreen row: how the framed fullscreen window is told from a window)
#include "../../host/audio_output_devices.h"
#include "monitor_choice.h"
#include "menu/controller.h"   // (the host's report of what plays the controller, which Test vibration shows: #1633)
#include "vk_fsr3.h"      // (the Upscaler row: whether AMD FSR 3.1 runs on this GPU)
#include "vk_fsr3fi.h"    // (the Frame generation row: whether FSR 3.1 makes the frame)
#include "vk_fsr4.h"
#include "vk_xess.h"
#include "vk_headset.h"
#include "vk_temporal.h"
#include "upscale_route.h"   // (the FPS counter footer's record of the gameplay upscale as drawn)
#include "vk_reflex.h"
#include "vk_antilag.h"
#include "upscaler_rows.h"
#include "menu_module.h"   // (#1633: the model, the rows modules describe and the order of every row)
#include "menu/audio.h"   // (the Audio module's, still used here: the options file's lines, set_row, the test's meter)
#include "menu/display.h"   // (the display module's, still used here: the options file's lines, the screen followed)
#include "menu/preset.h"   // (the Quality preset module's, still used here: Auto at the start, its tuning, set_row)
#include "menu/output.h"   // (the output module's, still used here: the options file, the bug report, the pipeline share)
#include "menu/upscaler.h"   // (the upscaler module's, still used here: the pipeline share's line, the bug report)
#include "menu/bindings.h"   // (the Controls page's module, still used here: the grid, the options file, menu_tick)
#include "menu/sprint.h"   // (the Sprint module's, still used here: the Controls page's Reset lays Sprint out again)
#include "menu/sim_turf.h"
#include "menu/pipeline_list.h"   // (Save my pipeline list's, still used here: its worker finished, its line measured)
#include "menu/dlss5.h"   // (the DLSS 5 module's: the renderer told what its rows hold, at the start)
#include "menu/nfc.h"   // (the NFC module's, still used here: its tags listed when the menu opens, a scan followed)
#include "menu/framegen.h"   // (the frame generation module's, still used here: the pipeline share's line, set_row, row_fixed)
#include "menu/reshade.h"
#include "reshade/fx_runtime.h"   // (reshade::set_split: HOS_OPT_RESHADE_SPLIT)
#include "auto_settings.h"
#include "drs.h"
#include "threaded_rendering.h"   // (the Threaded rendering row's rule, and the one gate over its Auto)
#include "vk_menu_i18n.h"
#include "display_modes.h"   // (the Aspect ratio and Output resolution rows: the screen's sizes and their shapes)
#ifndef CLAYSONG_ENV_H   // (env_on: the switches' one rule)
#include "claysong_env.h"
#endif
#include "pipeline_share.h"   // (Save my pipeline list: the zip for issue 14)
#ifndef _WIN32   // (Save my pipeline list: the desktop's programs. On Windows, shell32 and ole32 are loaded when it is used)
#include <fcntl.h>
#include <spawn.h>
#include <csignal>
#include <cerrno>
#include <pthread.h>
#include <sys/stat.h>   // (save: the options file's mode)
#include <sys/utsname.h>
#include <sys/wait.h>
#include <unistd.h>
extern char** environ;
#endif
#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)
const char* mkwvk_version();   // (vk_version.cpp: the one renderer file builder/crates/build-compile gives the version to)
#ifndef CLAYSONG_VERSION   // (a test or a screenshot fixture that compiles this file may give its own)
#define CLAYSONG_VERSION mkwvk_version()
#endif

namespace mkwvk {
namespace i18n {
const char* engine(const char* english) {
    if (!english || !host || !host->engine_text) return english;
    const char* t = host->engine_text(lang_code(), english);
    return t ? t : english;
}
}  // namespace i18n
int64_t slot_wait_ns();   // (vk_replay.cpp: the replay's waits for a recording slot so far, the FPS counter's Dev line)
int display_refresh_mhz();   // (vk_main.cpp: the window's display, asked once a second at most: the FPS counter's V-Sync target)
HWND app_window();
extern std::atomic<bool> present_native_pq;   // (vk_replay.cpp: the presented picture is Native HDR, bypassing the SDR CRT filters)

Options opts;

namespace {
// (the game's picture and the window it is shown in, as the last present had them: menu_note_present_sizes)
std::atomic<uint64_t> present_sizes{0};
bool filter_needed() {
    const uint64_t v = present_sizes.load(std::memory_order_relaxed);
    return upscaler_rows::filter_needed((unsigned)(v >> 48), (unsigned)(v >> 32) & 0xffff, (unsigned)(v >> 16) & 0xffff,
                                        (unsigned)v & 0xffff);
}
// The Upscaler (opts.dlss): what scales the 3D up to the output. DLSS and DLAA only where dlss_why() lets them run, FSR 3.1
// only where vk_fsr3.cpp says it does, FSR 4 and its native AA only where fsr4_why() does, Intel XeSS and its Native AA only
// where xess_why() does, Off (no upscaler: vk_temporal.cpp temporal_off) everywhere; the menu shows (and steps from) what runs,
// and keeps the saved choice for a PC where it can
namespace ur = upscaler_rows;
} // namespace   // (#1633: asked by the modules too, menu_module.h's "what modules ask the renderer")
/// One bit per upscaler that runs here (upscaler_rows.h bit). Each backend caches its own answer, so this costs nothing
unsigned upscalers_available() {
#ifdef __ANDROID__
    return ur::bit(ur::GAME) | ur::bit(ur::SGSR2) | ur::bit(ur::OFF);
#else
    return ur::bit(ur::GAME) | ur::bit(ur::OFF) | ur::dlss_bits(dlss_why() == DLSS_OK) |
           (fsr3::supported() ? ur::bit(ur::FSR3) : 0u) | ur::fsr4_bits(fsr4_why() == FSR_OK) |
           ur::xess_bits(xess_why() == XESS_OK);
#endif
}
/// (FSR 3.1 has inputs of its own; DLSS, FSR 4 and XeSS run on the frame chain they share, temporal_mode; Off is neither)
int upscaler() { return fsr3_wanted() ? (int)ur::FSR3 : temporal_off() ? (int)ur::OFF : temporal_mode(); }
/// (claysong) Under NVIDIA Streamline a change of the Upscaler to another than DLSS or DLAA waits for the restart (vk_temporal.h
/// temporal_row): the row says After restart, and shows and steps from the value chosen, while what runs (upscaler) and the
/// rows that follow it stay as they are until then
bool upscaler_waits() { return temporal_row() != opts.dlss; }
int upscaler_row() { return upscaler_waits() ? opts.dlss : upscaler(); }
bool dlss5_offered() { return dlss_nr_offered(); }   // (vk_dlss.cpp: its DLL looked for once a run)
bool dlss5_model_offered() { return dlss_nr_model_offered(); }   // (vk_dlss.cpp: an RTX 50 with both of DLSS 5's files)
namespace {   // (#1633: the anonymous namespace again, after what the modules ask)
/// Why DLSS and DLAA do not run here (vk_dlss.h DlssWhy), for the Upscaler row and Frame generation by; nullptr for DLSS_OK
const char* dlss_why_text(int why) {
    static const char* const t[DLSS_WHY_COUNT] = {
        nullptr,
        "DLSS and DLAA: not in this build (built without NVIDIA's DLSS SDK, see the readme).",
        "DLSS and DLAA: off for this run (RX_VK_DLSS=0).",
        "DLSS and DLAA: need an NVIDIA RTX GPU.",
        "DLSS and DLAA: need a newer NVIDIA driver.",
        "DLSS and DLAA: DLSS's runtime was not found (the game folder's ngx folder, see the readme).",
        "DLSS and DLAA: NVIDIA's NGX on Linux loads DLSS's runtime only from a folder named in ASCII (see the readme).",
        "DLSS and DLAA: NVIDIA's NGX could not start DLSS (the log says why).",
    };
    return why > 0 && why < DLSS_WHY_COUNT ? t[why] : nullptr;
}
namespace dm = display_modes;
/// The Output resolution's live preview under way: the game asked the renderer for it (MkwVkRenderer.
/// output_preview) and has not answered or seen it end. The rows that change the output's shape or the preview's path
/// wait for it (row_fixed)
bool preview_busy() { return output_preview_seconds() != 0; }
/// A value the renderer holds now apart from any row's lock: the output's shape and the preview's path while a
/// preview is under way, the window filter where nothing is scaled, Frame generation by with nothing to choose. The
/// appliers ask it (menu_value_held), each with its module's own lock besides (take_setting)
bool held_now(const int* value) {
    if (preview_busy() && (value == &opts.output_res || value == &opts.ultrawide || value == &opts.preset || value == &opts.vsync || value == &opts.framegen || value == &opts.hdr ||
                           value == &opts.reflex || value == &opts.dlss)) return true;
    return (value == &opts.upscale && !filter_needed()) ||
           (value == &opts.framegen_by && framegen_by_fixed());   // (its line says why)
}
// (claysong) Walk mode: how the Walk key (the Controls page) makes Hero walk with the movement keys (host/nn_hid.c walk_held)
// (claysong) Menu size: how large the overlays are drawn (vk_ui_theme.h unit), Medium unless the player chooses Small or Large. It
// was Auto by default, Large in fullscreen at 1080 lines and up while a controller opened the menu: the menu changed size with
// the input that opened it, and the version in its banner no longer fitted. An options file's menu_size=0 (that Auto): Medium
bool pad_last = false;   // (a controller was the menu's last input: its buttons in the prompts)
int pad_confirm = 0, pad_back = 1;   // (the face buttons that confirm and go back, HOS_PAD_*: menu_keys::confirm_back, each tick)
int pad_paste = 3;   // (claysong: the one that pastes into a text field while it has the keyboard: menu_keys::paste)
std::string gpu_saved_card;           // (the GPU device row's card as the options file saved it, gpu_device_id=: gpu_choice.h)
/// (claysong) Who made the made frames lately (vk_framegen.cpp framegen_maker), with Frame generation on; nullptr: none made.
/// One name each for the FPS counter, "<engine> FG", as on the Frame generation by row; "DLSS FG paused" where DLSS FG
/// showed the game's frames alone (the game's own menus: vk_dlss.cpp dlss_fg_holds). DLSS FG under NVIDIA Streamline too,
/// where the row reads DLSS FG (Streamline): the counter is drawn under the banner while the menu is open, and at Large in
/// a 16:9 window a longer name covers the help box's title; the row's choice and line say Streamline (framegen_dlss_name)
const char* framegen_maker_name() {
    if (framegen_running() < 1) return nullptr;
    switch (framegen_maker()) {
    case FgMaker::Dlss: return "DLSS FG";
    case FgMaker::Fsr3: return "FSR 3.1 FG";
    case FgMaker::BuiltIn: return "Built-in FG";
    case FgMaker::DlssPaused: return "DLSS FG paused";
    default: return nullptr;
    }
}

std::atomic<bool> drs_probe_dirty{false};
int ultrawide_read = 1;   // (ultrawide= as the run started: the Aspect ratio the Output resolution read with)
/// (claysong) The Aspect ratio and Output resolution rows' ends from the screen's sizes and the player's own (known once the
/// options are read), and the Aspect ratio of the size chosen: a size of a shape of its own is that shape,
/// a 16:9 one is the monitor's shape or 16:9, as the start's ultrawide says (menu_init, before restart_init: what the run
/// starts with). opts.ultrawide is the renderer's from here on: a place in output_shapes
void outputs_sync() {
    const std::vector<dm::Shape> shapes = output_shapes();
    ultrawide_read = std::clamp(settings_start().ultrawide, 0, 1);
    opts.ultrawide = aspect_started = aspect_of_choice(opts.output_res, ultrawide_read);
    std::string list;
    for (const dm::Shape& s : shapes) list += (list.empty() ? "" : ", ") + s.name;
    logf("vk: the Output resolution's sizes: %d (%s, with the common sizes of their shapes, and the game's own)%s; shapes %s",
         custom_index(), getenv("HOS_DISPLAY_MODES") ? "HOS_DISPLAY_MODES" : "the screen's modes",
         custom_output.w ? ", and one of the player's own" : "", list.c_str());
}


std::atomic<bool> open_now{false};
bool menu_refresh = false;
// (a value too long for its row, a GPU's name: the selected row's slides through it, a character a step, resting at
// each end; the other rows end it with "...". The drawing (fit) says how far it can slide, menu_tick moves it)
bool mouse_read = false;   // (the menu has read the mouse since it opened)
std::atomic<bool> menu_inited{false};   // (menu_init ran: a snapshot is applied to the options from then on)
/// A row's line in longshot_options.ini (and its key over the control bridge, option_get and option_set). (claysong, #1633)
bool toggle_on(int button);   // (the Controls page's Toggle column: below, with the page)
// ---- (claysong) Save my pipeline list (the Debug tab, under Developer): longshot_pipeline_states.bin and the "Submit your pipelines" issue's
// template, filled in from this run, zipped into the Downloads folder (pipeline_share.h; the builders do the same with
// longshot-builder share). Then the report on the clipboard, the folder shown and the issue opened in the browser, where the platform
// has them; never with HOS_HEADLESS (no screen to show them on). Nothing is uploaded: the player attaches the zip ----
} // namespace   // (#1633: asked by the modules too, menu_module.h's "what modules ask the renderer")
// (claysong) the rows' values and the options file, kept apart between menu_tick (the present's thread), menu_option_set
// (the game's) and the control bridge's menu_setting and menu_setting_set (its own thread). Recursive: a setter reached from
// inside menu_tick's frame on the same thread does not lock itself out
std::recursive_mutex menu_mu;
void drs_reset();
namespace {   // (#1633: the anonymous namespace again, after what the modules ask)



// ---- (claysong) the Controls page: what presses each of the Switch's buttons, a gamepad input and up to two keys ----
// (the stick's and camera's directions and Walk: keys only; the clayflute's note rows and Sprint take a gamepad input too,
// host/nn_hid.c)
// (the controls with a Toggle column: the Switch's buttons but Plus and Minus (opts.hold_toggle, a bit each), and Sprint
// (opts.sprint_toggle keeps Sprint out of the Switch-button mask and avoids its sign bit))
bool toggle_on(int button) { return button == HOS_KEY_SPRINT ? opts.sprint_toggle != 0 : ((opts.hold_toggle >> button) & 1) != 0; }
// (a control's Toggle as Reset puts it: on for Sprint, off for the buttons)
bool toggle_default(int button) { return button == HOS_KEY_SPRINT; }
void toggle_set(int button, bool on) {
    if (button == HOS_KEY_SPRINT) {
        opts.sprint_toggle = on;
        if (host && host->bind) host->bind(HOS_BIND_SPRINT_TOGGLE, 0, 0, on);
    }
    else opts.hold_toggle = on ? opts.hold_toggle | (1 << button) : opts.hold_toggle & ~(1 << button);
}
// a pad input's name on the controller of the button prompts (the Button prompts row's choice; Auto: the face in use),
// else by its place
int page = 0;          // 0 the options, 1 the controls, 3 the teleport list, 4 the inventory, 6 the



// ---- what is drawn: the painter's lists over the window's image (vk_paint.h) in the game's own style (vk_ui_theme.h). Built anew at each
// present while something shows, from the menu's state (menu_tick and menu_record run on the presenting thread, one at a time:
// present_image's lock); nothing at all while nothing shows ----
std::mutex startup_mu;   // (the start-up screen's view, set from its own thread)
StartupView startup;
std::atomic<bool> startup_on{false};
std::atomic<float> startup_fade{0};   // (the start-up screen's fade to black at its end, 0 to 1: startup_fade_to)
std::atomic<int64_t> game_frames{0}, shown_frames{0};
// The FPS counter is the system mod fps-counter's (game/mods/fps-counter), drawn on the mods' UI from claysong/stats:
// menu_tick writes what a mod asked for into stats_now (stats_fill), menu_frame_stats hands a copy to the game's thread
std::mutex stats_mu;
LsFrameStats stats_now{};
std::atomic<int> stats_asked{0};   // (the most detail asked since the last second began: LS_STATS_*, LS_STATS_RENDER's bit)
/// The FPS counter's target frame time, ms: the Game frame rate cap row's (HOS_FPS_MAX over it, as host/nn_vi.c, which follows
/// the row in play), or the display's refresh with V-Sync On and no frame generation when that is slower; 0 for none (Uncapped
/// without V-Sync)
/// The frame rate cap in effect: HOS_FPS_MAX's over the Game frame rate cap row's
int fps_cap_now() {
    static const int env_max = getenv("HOS_FPS_MAX") ? std::max(1, atoi(getenv("HOS_FPS_MAX"))) : 0;
    return fps_stats::cap_rate(settings_now().frame_rate_cap, env_max, settings_now().frame_rate_cap_custom);
}
double fps_target_ms() {
    const int cap = fps_cap_now();
    const bool fifo = menu_vsync() == 1 && framegen_running() == 0;
    return fps_stats::target_ms_for(cap, fifo, fifo ? (display_refresh_mhz() + 500) / 1000 : 0);
}
menu_hit::Map hits;      // (the menu's controls as last drawn: the mouse's, menu_tick)

ui::Ctx ui_ctx(uint32_t w, uint32_t h) {
    ui::Ctx c{ui::frame_list(), ui::fonts(), 1, (float)w, (float)h, 0, pad_last};
    c.confirm_dot = menu_keys::dot(pad_confirm), c.back_dot = menu_keys::dot(pad_back);
    c.paste_dot = menu_keys::dot(pad_paste);   // (claysong: a text field's Paste)
    c.s = ui::unit((float)h, settings_now().menu_size, &c.safe);
    ui::set_theme(settings_now().menu_theme);   // (the Menu theme's palette, before anything is drawn)
    return c;
}
// A report cannot format Options{} as a live list index, or format a hypothetical
/// (the report's picture: the control bridge's kind of shot, of the next present, vk_replay.cpp shot_ask_next: an image and a
/// buffer of its own, 1280x720, copied from the game's frame, which the menu is never drawn into, read back once the GPU is past it)
bool bug_report_picture(const char* path, uint64_t ticket) {
    return shot_ask_next(path, [](void* asked, int64_t, int ok) { bug_report::picture_written((uint64_t)(uintptr_t)asked, ok != 0); },
                         (void*)(uintptr_t)ticket) != 0;
}
} // namespace   // (#1633: asked by the modules too, menu_module.h's "what modules ask the renderer")
/// A or Enter on the Bug report: the game's part gathered here (the version, the device, the settings changed) and sent with the
/// picture to the builder, which writes the report and opens its folder (vk_bug_report.h), on a thread of its own
void bug_report_save() {
    if (bug_report::state() == bug_report::kSaving) return;
    if (host && host->log_flush) host->log_flush();   // (the log's queued lines into the file first: the builder copies it)
    bug_report::Inputs in;
    in.version = CLAYSONG_VERSION;
    in.gpu = device_report_text();
    if (host && host->game_settings_changed) {   // (#2434: the game's settings, every mod's: the game says which changed)
        static char changed[16384];
        host->game_settings_changed(changed, sizeof changed);
        in.options = changed;
    }
    in.log = [](const char* line) { logf("%s", line); };
    in.ask_picture = bug_report_picture;
    if (host) in.send = host->builder_bug_report;
    logf("menu: bug report asked for");
    bug_report::start(std::move(in));
}
namespace {   // (#1633: the anonymous namespace again, after what the modules ask)



// ---- (claysong) the mods in play: what the menu keeps of them now that the Mods tab is the mods-tab system mod's
// (game/mods/mods-tab): each mod's keys (game.h game_mod_keys: a debug page's key opens it, a mod's keys close its focused
// window) and the permission prompt, which opens the menu for the hosted tree to show (game_mod_prompt) ----
/// The page the menu system mod shows, as the game told it (LS_ACTION_PAGE: the page of the rows it read last; it reads a
/// page's rows as it shows it, and only then): menu_on_tab's. (It was the rows' reads themselves, timed, until MKWVK 77
/// took the rows off the API: never told since, so the microphone test stopped at once)
std::mutex page_read_mu;
std::string page_read;
/// The mods' keys as the game side lists them (game_mod_keys): a line a mod with a page, its UI id, its debug page's key's
/// virtual-key code ("" none: the game names keys, key_names, and sends the renderer codes), then its keybind settings'
/// keys' codes, tab-separated
std::vector<std::vector<std::string>> mod_key_lines() {
    std::vector<std::vector<std::string>> out;
    if (!host || !host->mod_keys) return out;
    std::string text(4096, '\0');
    size_t n = host->mod_keys(text.data(), text.size());
    if (n > text.size()) text.assign(n, '\0'), n = host->mod_keys(text.data(), text.size());
    text.resize(strnlen(text.c_str(), text.size()));
    size_t at = 0;
    while (at < text.size()) {
        const size_t end = std::min(text.find('\n', at), text.size());
        std::vector<std::string>& line = out.emplace_back();
        for (size_t f = at; f <= end;) {
            const size_t tab = std::min(text.find('\t', f), end);
            line.push_back(text.substr(f, tab - f));
            f = tab + 1;
        }
        at = end + 1;
    }
    return out;
}
/// (claysong) Each mod's debug page by its key (its Open debug page row), the menu closed: the key opens the page, and
/// closes it again. The keys are read again when the mods with a page change and each time the menu closes (where the
/// player sets one), never a frame: with no key set, a frame costs a string compare
void mods_debug_keys() {
    static bool was_open = false;
    static std::vector<std::pair<std::string, int>> keys;   // (a mod's UI id and its key's virtual-key code)
    const bool open = open_now.load(std::memory_order_relaxed);
    static bool first = true;
    if ((was_open && !open) || first) {
        // (every mod's key set: UI hosts that mod's debug page, if it mounted one)
        keys.clear(), first = false;
        for (std::atomic<bool>& b : ui_debug_vk) b.store(false, std::memory_order_relaxed);
        for (const std::vector<std::string>& l : mod_key_lines())
            if (l.size() >= 2)
                if (const int vk = atoi(l[1].c_str())) {
                    keys.push_back({l[0], vk});
                    if (vk > 0 && vk < 256) ui_debug_vk[vk].store(true, std::memory_order_relaxed);
                }
    }
    was_open = open;
    if (open || keys.empty() || !host->take_key_press || ui_owns_text()) return;
    for (const auto& k : keys)
        if (host->take_key_press(k.second)) ui_debug_toggle(k.first.c_str());
}
/// (claysong) The Mods tab's Open debug page line (mods-tab's edit "debug": renderer_action LS_ACTION_DEBUG):
/// the menu closes, and UI hosts that mod's debug page in play
std::atomic<bool> close_for_debug{false};
/// The game holds the menu's close for its question (the restart's): a close the player makes sets close_asked
/// and leaves the menu open; the game's LS_ACTION_CLOSE then closes it (close_wanted, menu_tick)
std::atomic<bool> close_held{false}, close_asked{false}, close_wanted{false};

// ---- (claysong) the Insert menu's body drawn by the mods' UI: the menu system mod's tree (game/mods/menu, TypeScript: its tabs
// and rows from the game's settings, claysong/settings-host) and, in its Mods tab's slot, the Mods tab system mod's
// (game/mods/mods-tab, claysong/mods-host). When a menu system mod does not run (its script did
// not start), UI hosts the engine's fallback page in system/menu's place (engine:menu-fallback,
// game/crates/longshot-game/src/menu_fallback.rs, no mod; game_ui::core::Host's fallback). The menu keeps its frame: the
// banner, opening and closing, the help box, the prompts; the keys go to the page (vk_ui.cpp ui_tick): Back to its "@no"
// or "@back" control (else the menu closes), Enter on its "@close" control closes the menu.
// docs/dev/reference/settings-declarations.md ----
constexpr const char* kHostedMod = "system/menu";
/// The hosted page's rects are the game side's (game/crates/ui menu_layout.rs: the card it is in and the banner its tabs
/// are in, from the window, the menu's unit and margin, and whether the menu is compact)
constexpr float kNoRect[4] = {0, 0, 0, 0};
/// (claysong) system/menu's page asked of UI while the menu is open and its draw has not asked yet
/// (vk_ui.cpp ui_tick): laid out from the menu's first tick, not after its first draw. Headless the menu is drawn only
/// into a shot (RX_VK_SHOT_MENU), and asked for by the draw alone its first shots said "The menu is starting."
} // namespace   // (vk_ui.cpp asks for it)
void menu_host_ask() {
    ui_host(kNoRect, kNoRect, kHostedMod, 1);
}
/// (claysong) What is up, for the control bridge's status (MkwVkRenderer.control_state, version 69): a JSON object into out
/// (cap bytes, cut short: "{}"), its length. Any thread: the menu's open flag and UI's snapshot of its last tick
int menu_control_state(char* out, size_t cap) {
    if (!out || !cap) return 0;
    std::string hosted, focus;
    bool window = false;
    ui_control_state(&hosted, &focus, &window);
    const auto str = [](std::string& j, const std::string& t) {
        if (t.empty()) { j += "null"; return; }
        j += '"';
        for (const unsigned char ch : t) {
            if (ch == '"' || ch == '\\') j += '\\', j += (char)ch;
            else if (ch < 0x20) { char e[8]; snprintf(e, sizeof e, "\\u%04x", ch); j += e; }
            else j += (char)ch;
        }
        j += '"';
    };
    std::string j = "{\"menu_open\":";
    j += open_now.load(std::memory_order_relaxed) ? "true" : "false";
    j += ",\"hosted\":", str(j, hosted);
    j += ",\"focus\":", str(j, focus);
    j += ",\"ui_focus\":";
    j += window ? "true" : "false";
    j += '}';
    if (j.size() >= cap) j = cap > 2 ? "{}" : "";
    memcpy(out, j.c_str(), j.size() + 1);
    return (int)j.size();
}
namespace {   // (the anonymous namespace again)
/// The menu's page: the hosted tree (system/menu's, or the engine's fallback page) in the menu's column and its top Tabs'
/// titles in the banner. Its frame (the game dimmed, the column, the banner, the help box, the prompts) is the game
/// side's, drawn on UI under it (longshot-game screens/menu_frame.rs)
void draw_options(ui::Ctx& c) {
    ui_host(kNoRect, kNoRect, kHostedMod, 1);   // ((claysong) UI's page asked for)
    if (!ui_hosted()) return;
    ui_draw_hosted(c.d);
    ui_draw_over_hosted(c.d);   // (the prompts, over the page that scrolls under them)
    ui_draw_hosted_bar(c.d);
}

void draw_menu(ui::Ctx& c);
float menu_ox = 0;   // (the menu's column's left edge in the window: more than 0 only on a window wider than 16:9)
/// The menu: the game dimmed across the whole window, the pages in a column as wide as a 16:9 screen of this height, in the
/// middle (a window of 16:9 or narrower: the whole of it). The pages draw from 0 as on 16:9; their vertices and clip
/// rectangles are moved over after, and menu_tick moves the mouse back by menu_ox before it tests the hits
void draw_menu(ui::Ctx& c) {
    if (reshade_menu::comparing()) {
        menu_ox = 0;
        reshade_menu::draw_comparison(c, hits);
        return;
    }
    ui::Ctx k = c;   // (the game behind dimmed: the menu's frame, the game side's)
    const menu_hit::Column col = menu_hit::column_of(c.w, c.h);   // (the mouse's too: menu_tick's and ui_tick's to_column)
    k.w = col.w, menu_ox = col.ox;
    const int vtx0 = c.d->VtxBuffer.Size, cmd0 = c.d->CmdBuffer.Size;
    hits.clear(0, 0, k.w, k.h);
    draw_options(k);   // (the restart question too: the hosted tree draws it, "@ask")
    if (menu_ox <= 0) return;
    for (int i = vtx0; i < c.d->VtxBuffer.Size; i++) c.d->VtxBuffer[i].pos.x += menu_ox;
    // (a clip rectangle of the column's: moved with it; the whole window's (the dim's, and the draw list's own) stays, as it
    // holds the column wherever it is)
    for (int i = std::max(0, cmd0 - 1); i < c.d->CmdBuffer.Size; i++) {
        paint::Vec4& r = c.d->CmdBuffer[i].ClipRect;
        if (r.x <= 0 && r.z >= c.w) continue;
        r.x += menu_ox, r.z += menu_ox;
    }
    // (the draw list's current header, for whatever is drawn next: the window's again after the pages' pops)
}


/// The processor's name without its marks, clock and core count: "Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz" is "Intel Core
/// i7-8700K", "AMD Ryzen 5 5600X 6-Core Processor" is "AMD Ryzen 5 5600X"
static std::string hardware_cpu_name(std::string t) {
    for (const char* mark : {"(R)", "(TM)", "(tm)"})
        for (size_t at; (at = t.find(mark)) != std::string::npos;) t.erase(at, strlen(mark));
    if (const size_t at = t.find(" @ "); at != std::string::npos) t.erase(at);
    while (!t.empty() && t.back() == ' ') t.pop_back();
    const auto drop_end = [&](const char* w) {
        const size_t n = strlen(w);
        if (t.size() > n && t.compare(t.size() - n, n, w) == 0) t.erase(t.size() - n);
    };
    drop_end(" Processor");
    drop_end(" CPU");
    if (const size_t sp = t.rfind(' '); sp != std::string::npos && t.size() > 5 && t.compare(t.size() - 5, 5, "-Core") == 0) t.erase(sp);
    std::string out;
    for (char ch : t)
        if (ch != ' ' || (!out.empty() && out.back() != ' ')) out += ch;
    while (!out.empty() && out.back() == ' ') out.pop_back();
    return out;
}

/// The GPU's name without its marks and the driver's note in brackets at its end, which the driver line says:
/// "AMD Radeon RX 6750 XT (RADV NAVI22)" is "AMD Radeon RX 6750 XT", "Intel(R) Arc(tm) A770 Graphics (DG2)" "Intel Arc A770 Graphics"
static std::string hardware_gpu_name(std::string t) {
    for (const char* mark : {"(R)", "(TM)", "(tm)"})
        for (size_t at; (at = t.find(mark)) != std::string::npos;) t.erase(at, strlen(mark));
    while (!t.empty() && t.back() == ' ') t.pop_back();
    if (const size_t open = t.rfind(" ("); open != std::string::npos && open > 0 && !t.empty() && t.back() == ')') t.erase(open);
    return t;
}

/// The FPS counter's footer lines under the driver: the gameplay upscale as it was last drawn (upscale_route.h, published by
/// whichever path drew it, within the last half second), with the Upscaler and Render resolution rows for what was asked for
static void fps_render_lines(std::string out[2]) {
    upscale_route::Sample r;
    const bool drawn = upscale_route::latest(&r, fps_stats::kSecond / 2);
    upscale_route::footer_lines(drawn ? &r : nullptr, std::clamp(upscaler(), 0, ur::kUpscalers - 1), opts.resolution, out);
}

/// A start-up screen's text in the menu's language (i18n::engine): its key's translation, filled with its values once
/// (vk_progress.h ProgressText: "%s / %s pipelines" with its counts, "about %d s left" with its seconds)
std::string startup_text(const ProgressText& t) {
    if (t.empty()) return "";
    return fill_format(i18n::engine(t.key.c_str()), t.vars);
}

} // namespace

// (#1633) What modules ask the renderer (menu_module.h): the HDR row's hint, why HDR on stays SDR, which the device
// knows; the Motion controls row's text, which asks the host about the controller; the display rows' (menu/display.cpp)
// V-Sync switch for the run, whether the window needs scaling and a filter's name; whether the game presents Native HDR
// (menu/crt.cpp); Test vibration's press, the host's rumble_test (as a strength change gives)
const char* menu_dlss_why_text(int why) { return dlss_why_text(why); }
void menu_redraw() { menu_refresh = true; }
const char* menu_version() { return CLAYSONG_VERSION; }
/// (as the restart question's Restart now: the window closes, then the builder starts the game again, host/hos_close.c)
void menu_restart_game() {
    logf("menu: restart");
    open_now = false;
    PostMessageA(app_window(), WM_APP + 9, 0, 0);   // (no window, HOS_HEADLESS: the main thread's wait takes it, host/posix/display_sdl.c)
}
void menu_quit_game() {
    if (const HWND window = app_window()) PostMessageA(window, WM_CLOSE, 0, 0);
}
bool menu_on_tab(const char* tab) {
    // (the menu system mod's page on screen, as the game told it: LS_ACTION_PAGE)
    if (!open_now.load() || page != 0) return false;
    std::lock_guard lk(page_read_mu);
    return page_read == tab;
}
void menu_rumble_test() {
    if (host && host->rumble_test) host->rumble_test();
}
// (claysong, issue 1113) the input recordings' rows (menu/input_recording.cpp): the host's input_record, input_play and
// input_status (host/input_movie.c)
static const char* input_refused;
static bool input_status_stale = true;   // (a start or a stop: asked again at once)
MenuInputStatus menu_input_status() {
    // (asked by many rows' cells and shown hooks each frame: the host's answer kept for 50 ms, its lock taken once)
    static MenuInputStatus kept;
    static std::chrono::steady_clock::time_point at;
    const auto now = std::chrono::steady_clock::now();
    if (!input_status_stale && now - at < std::chrono::milliseconds(50)) return kept;
    input_status_stale = false, at = now;
    MenuInputStatus s;
    static char why[128];
    if (host && host->input_status) {
        MkwVkInputStatus h{};
        host->input_status(&h);
        s.mode = h.mode, s.started = h.started, s.held = h.held, s.diverged = h.diverged;
        s.frame = h.frame, s.end = h.end, s.syncs = h.syncs, s.largest = h.largest;
        snprintf(s.path, sizeof s.path, "%s", h.path);
        snprintf(why, sizeof why, "%s", h.why);
    }
    s.refused = input_refused ? input_refused : why[0] ? why : nullptr;   // (or why the host gave the last one up)
    kept = s;
    return s;
}
void menu_input_record(int start) {
    if (!host || !host->input_record) return;
    input_refused = nullptr, input_status_stale = true;
    if (!host->input_record(start) && start) input_refused = "A recording or a playback is running: stop it first.";
}
/// The recordings folder's files, newest first, asked of the host at most once a second (the page draws every frame)
const char* menu_input_recording(int index) {
    static std::vector<std::string> files;
    static std::chrono::steady_clock::time_point at;
    static bool have;
    const auto now = std::chrono::steady_clock::now();
    if (!have || now - at > std::chrono::seconds(1)) {
        files.clear();
        char path[1024];
        for (int i = 0; i < 32 && host && host->input_recording && host->input_recording(i, path, sizeof path); i++)
            files.emplace_back(path);
        have = true, at = now;
    }
    return index >= 0 && index < (int)files.size() ? files[index].c_str() : nullptr;
}
static void input_play(int start, int index) {
    if (!host || !host->input_play) return;
    static const int syncs[] = {0, 1, 60, 300};   // (Drift correction: Off, every update, every second, every 5 s)
    const char* path = index >= 0 ? menu_input_recording(index) : nullptr;
    if (start && index >= 0 && !path) return;
    const int r = host->input_play(start, syncs[std::clamp(settings_now().drift_correction, 0, 3)], path);
    input_status_stale = true;
    if (start && r == 1 && open_now.load()) {   // (the game in view while it plays: the menu closes)
        open_now = false;
        menu_refresh = true;
    }
    input_refused = !start || r == 1 ? nullptr
                    : r == -1      ? "That recording could not be played (made from the game's start, or not a recording)."
                    : r == -2      ? "That recording starts on a map no teleport goes to: go there first."
                                   : "A recording or a playback is running: stop it first.";
}
void menu_input_play(int start) { input_play(start, -1); }
void menu_input_play_file(int index) { input_play(1, index); }

void startup_fade_to(float f) { startup_fade.store(f, std::memory_order_relaxed); }

// (claysong) The Upscaler row's one-time questions: NVIDIA's NGX started (dlss_probe), AMD's FSR 4 loaded
// (fsr4_probe), Intel's XeSS context made once (xess_probe), FSR 3.1's GPU check. Asked at the menu's first open, on the
// frame's thread, NGX's start alone holds that frame about 3 s: the game stands still and its sound runs on, out of
// step with a cutscene. So they are asked once on a thread of their own while the start-up screen shows, where nobody waits on
// them; each is locked and asked once (ngx_init, fsr4's load, fsr3::supported's static), so the menu's own calls at its
// open return at once, or wait for the rest of the one under way.
static void probe_upscalers_soon() {
    static std::once_flag once;
    std::call_once(once, [] {
        if (!dev.device) return;
        std::thread([] {
            const auto t0 = std::chrono::steady_clock::now();
            dlss_probe();
            dlss_fg_probe();   // (after DLSS's own answer: whether the Frame generation by row offers DLSS FG)
            fsr4_probe();
            xess_probe();
            (void)fsr3::supported();
            drs_probe_dirty.store(true, std::memory_order_release);
            logf("menu: the upscalers asked in the background while the start-up screen shows (%.0f ms)",
                 std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count());
        }).detach();
    });
}

void upscalers_probe_start() { probe_upscalers_soon(); }

/// (version 78) The start-up screen as it is now, for the game side, which draws it on UI (longshot-game
/// screens/startup.rs): its texts in the menu's language, its serial moved on whenever they or the bar or the fade change
void menu_unit_now(uint32_t h, float* unit, float* safe, float* share) {
    float m = 0, medium_margin = 0;
    *unit = ui::unit((float)h, settings_now().menu_size, &m);
    *safe = m;
    // (the Menu size's share of Medium at this height: the game side draws the hosted page's rows at it)
    const float medium = ui::unit((float)h, 2, &medium_margin);
    *share = medium > 0 ? *unit / medium : 1.0f;
}
int menu_startup_view(LsStartupView* out) {
    if (!out) return 0;
    *out = LsStartupView{};
    out->size = sizeof(LsStartupView);
    out->layout = LS_CAPS_LAYOUT;
    static const std::string run_name = getenv("CLAYSONG_BUILD_NAME") ? getenv("CLAYSONG_BUILD_NAME") : "";
    static const std::string version = version_text(CLAYSONG_VERSION);
    const auto put = [](char* to, size_t cap, const std::string& t) {
        // (cut at a character, never inside one: UTF-8)
        size_t n = std::min(t.size(), cap - 1);
        while (n > 0 && n < t.size() && ((unsigned char)t[n] & 0xc0) == 0x80) n--;
        memcpy(to, t.data(), n), to[n] = 0;
    };
    // (the build's name and a run's, always: the menu's banner shows them too)
    put(out->version, sizeof out->version, version);
    put(out->run_name, sizeof out->run_name, run_name);
    put(out->menu_lang, sizeof out->menu_lang, i18n::lang_code());
    if (!startup_on.load(std::memory_order_acquire)) return 1;
    StartupView v;
    {
        std::lock_guard lk(startup_mu);
        v = startup;
    }
    out->on = 1;
    out->fraction = v.fraction >= 0 ? (float)std::min(v.fraction, 1.0) : -1.0f;
    out->fade = std::clamp(startup_fade.load(std::memory_order_relaxed), 0.0f, 1.0f);
    if (!v.version.empty()) put(out->version, sizeof out->version, v.version);
    if (!v.step.empty()) {   // ("STEP 2 OF 2" as "Step 2 of 2", in the menu's language)
        std::string step = v.step;
        for (size_t i = 1; i < step.size(); i++) step[i] = (char)tolower((unsigned char)step[i]);
        put(out->step, sizeof out->step, i18n::engine(step.c_str()));
    }
    put(out->title, sizeof out->title, startup_text(v.title));
    put(out->pct, sizeof out->pct, v.pct);
    put(out->left, sizeof out->left, startup_text(v.left));
    put(out->right, sizeof out->right, startup_text(v.right));
    put(out->hint, sizeof out->hint, startup_text(v.hint));
    // (the serial: a hash of what is shown, so the game side builds again only on a change)
    uint32_t h = 2166136261u;
    for (const unsigned char ch : std::string_view((const char*)out + 24, sizeof *out - 24)) h = (h ^ ch) * 16777619u;
    for (const float f : {out->fraction, out->fade}) {
        uint32_t bits;
        memcpy(&bits, &f, 4);
        h = (h ^ bits) * 16777619u;
    }
    out->serial = h | 1u;
    return 1;
}

void startup_screen(const StartupView* view) {
    if (!view) {
        startup_on.store(false, std::memory_order_release);
        startup_fade.store(0, std::memory_order_relaxed);
        return;
    }
    StartupView v = *view;
    if (v.version.empty()) v.version = version_text(CLAYSONG_VERSION);   // ("v2.0.5"; "v2.0.5 dev" between releases)
    {
        std::lock_guard lk(startup_mu);
        startup = v;
    }
    startup_on.store(true, std::memory_order_release);
    probe_upscalers_soon();
}

static bool start_pass = false;   // (menu::starting: apply_first_snapshot's pass over the appliers)
/// The start pass (menu_init's): the snapshot the host handed over before the start (settings_now, settings_start; the
/// environment's values the game holds for this run are in it: LONGSHOT_SET, the game's --set) over the modules'
/// appliers, which take their held values and run no effect; menu_init's own steps follow. None when no snapshot came
/// (a renderer with no game: a test)
static void apply_first_snapshot() {
    const LsSettings &now = settings_now(), &at_start = settings_start();
    if (!now.size) return;
    start_pass = true;
    for (const menu::SettingsApplier& a : menu::settings_appliers()) a.apply(now, at_start);
    start_pass = false;
}
void menu_init() {
    static bool done;
    if (done) return;
    done = true;
    // (the devices by their ids, as the game keeps them: the rows' places follow them (refresh_outputs, refresh_mics,
    // refresh_monitors), the GPU device's card the start's (menu_set_gpu_count))
    {
        const LsSettings& now = settings_now();
        mic_want = mic_key(now.microphone_id);
        output_want = output_id_key(now.output_device_id);
        monitor_want = monitor_choice::id_key(now.fullscreen_monitor_id);
        const char* card = settings_start().gpu_device_id;
        gpu_saved_card.assign(card, strcspn(card, " \t\r\n"));
        refresh_outputs();
        if (can_outputs()) host->audio_output_select(output_want.c_str());
        refresh_monitors();
        if (can_monitors()) host->monitor_select(monitor_want.c_str());
        if (!mic_want.empty()) refresh_mics();
        else {
            if (opts.mic >= 2) opts.mic = 1;
            mic_tell_host();
        }
    }
    // (#2434: the game's settings, its snapshot's, every option's value: the start pass over the appliers. The first
    // start's defaults below go on them)
    apply_first_snapshot();
    sim_turf_init_options();   // (#2772: the turf around Hero's renderer and values, menu/sim_turf.cpp)
    toggle_set(HOS_KEY_SPRINT, opts.sprint_toggle != 0);   // (the host's as the snapshot has it)
    fsr4_set_model(opts.fsr4_model ? FSR4_MODEL_LITE : FSR4_MODEL_AUTO);
    outputs_sync();   // (the Aspect ratio follows the size read)
    drs_publish_snapshot();
    menu_inited.store(true, std::memory_order_release);
}

/// (claysong) The Quality preset "Auto (this PC)", once the card is chosen (vk_main.cpp pick_device): the profile
/// auto_settings.h picks from the hardware, and the hardware's fingerprint, both facts of the capabilities
/// (menu_capabilities). What follows is the game's (longshot-game engine_rules auto_chooses): a first start (no settings
/// file) starts on it, and with Auto on it is set again when the hardware it was chosen for changes (another card, its
/// memory, the screen's size, a build with or without DLSS or FSR 4). The VRAM budgets are no preset's: one rule by the
/// card (texture_budget.h, mirror_budget.h).
/// RX_VK_AUTO_PRESET=0: a first start keeps the defaults (the capabilities' auto_preset_off).
/// RX_VK_AUTO_PRESET_VRAM_MB=<n>: the card's memory taken as n MB, to try the choice for a smaller or larger card
static std::atomic<bool> auto_hw_handheld{false};

void menu_auto_for_gpu(const VkPhysicalDeviceProperties& props, ::auto_settings::Hardware hw) {
    auto_hw_handheld.store(hw.handheld, std::memory_order_relaxed);
    if (const char* e = getenv("RX_VK_AUTO_PRESET_VRAM_MB")) hw.vram_mb = (uint32_t)atoll(e);
    auto_choice = ::auto_settings::choose(hw);
    auto_fp = ::auto_settings::fingerprint(hw, props.vendorID, props.deviceID);
    logf("vk: Auto (this PC) for this PC: %s (%s, %u MB of video memory, %s, screen %dx%d at %d Hz, %u MB of RAM, %d threads)",
         auto_choice.why, props.deviceName, (unsigned)hw.vram_mb, hw.integrated ? "integrated" : "dedicated", hw.screen_w,
         hw.screen_h, hw.refresh_hz, (unsigned)hw.ram_mb, hw.threads);   // (for a bug report: what Auto chooses here)
}

int menu_vsync() { return !opts.vsync && headset::on() ? 2 : opts.vsync; }
/// (claysong) The Threaded rendering row, resolved once for the run (threaded_rendering.h): the setting as the run started
/// (settings_start: a reader can come before the device is picked, after the game's first snapshot), the physical cores among the
/// logical processors the process may run on (usable_cores: its affinity mask, a core's SMT siblings counted once; the
/// logical count where the cores cannot be read) and, for Auto, whether the mode is safe on this run. Known at the start and
/// read here: the capture off (RX_VK_CAPTURE=0: a replay behind the game is right only from the capture),
/// RX_VK_LOW_SPEC, a frame dump (RX_VK_DUMP), a benchmark replay (RX_VK_BENCH), and buffer pools with no mirrors at all
/// (pools_mirrored: an integrated GPU where !f.discrete(), or RX_VK_MIRROR=0), asked last and only when Auto would otherwise
/// pick the threads, since it reads the device. When only mirrors are absent, without_mirrors(c, cores) keeps the recorder
/// thread alone at kAutoRecorderOnlyCores (6) or more physical cores while leaving the render thread off, and turns both off
/// below that threshold. Not known at the start, so not here: one pool refused its mirror or over the
/// mirrors' budget while the game runs (that needs the run-time fallback, which is not written). On is the player's word:
/// nothing is checked for it. Each reader takes its half: menu_render_thread, menu_recorder_thread
static const threaded::Choice& threaded_choice() {
    static const threaded::Choice choice = [] {
        const unsigned cpus = usable_cpus(), cores = usable_cores();
        const char* capture = getenv("RX_VK_CAPTURE");
        // (vk_memory.cpp capture_on's reading: 0 none, anything else the capture)
        const char* unsafe = capture && atoi(capture) == 0 ? "RX_VK_CAPTURE" :
                             env_on("RX_VK_LOW_SPEC") ? "RX_VK_LOW_SPEC" : getenv("RX_VK_DUMP") ? "RX_VK_DUMP" :
                             getenv("RX_VK_BENCH") ? "RX_VK_BENCH" : nullptr;
        threaded::Choice c = threaded::choose(settings_start().threaded_rendering, cores, unsafe != nullptr);
        if (threaded::auto_picked(c) && !pools_mirrored()) {
            c = threaded::without_mirrors(c, cores);
            unsafe = "the buffer pools have no mirrors";
        }
        char line[256];
        threaded::describe(line, sizeof line, c, cores, cpus, unsafe);
        logf("vk: Threaded rendering: %s", line);
        return c;
    }();
    return choice;
}
bool menu_render_thread() { return threaded_choice().render_thread; }
bool menu_recorder_thread() { return threaded_choice().recorder_thread; }
int resolution_scale() {
    const float s = upscaler_rows::percent(ur::snap_render(upscaler(), opts.resolution)) / 100.0f;
    return s > 0 ? (int)(twelfths(s) * 10000.0f / 12.0f + 0.5f) : 0;   // (the twelfth game_size labels)
}
namespace {
bool drs_enabled() {
    static const bool on = [] {
        if (!env_on_or("RX_VK_DRS", 1)) return false;
        const char* s = getenv("HOS_RES_SCALE");
        return !(s && *s);
    }();
    return on;
}
bool drs_integrated_gpu() { return dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; }
drs::State drs_state;
// Packed atomic snapshot of (upscaler, effective_resolution_id) + valid/active bits for lock-free cross-thread reads:
// bit 31 = valid, bit 30 = host DRS active (res is a validated drs::stops_for stop ID, e.g. 42%),
// bits 8..15 = upscaler, bits 0..7 = effective resolution ID (0 = Auto, else stop ID).
constexpr uint32_t kDrsSnapValid = 1u << 31;
constexpr uint32_t kDrsSnapActive = 1u << 30;
std::atomic<uint32_t> drs_snapshot{0};
uint32_t drs_pack_snapshot(int u, int res, bool drs_active) {
    return kDrsSnapValid | (drs_active ? kDrsSnapActive : 0u) | (((uint32_t)u & 0xffu) << 8) | ((uint32_t)res & 0xffu);
}
uint32_t drs_load_snapshot() {
    const uint32_t snap = drs_snapshot.load(std::memory_order_acquire);
    if (snap & kDrsSnapValid) return snap;
    drs_publish_snapshot();
    return drs_snapshot.load(std::memory_order_acquire);
}
}   // namespace
void drs_publish_snapshot() {
    std::lock_guard lk(menu_mu);
    drs_probe_dirty.exchange(false, std::memory_order_acq_rel);
    const int u = upscaler();
    // Publish stays read-only on drs_state so menu_init() (before pick_device() fills dev.props) cannot latch
    // a discrete-GPU initial stop onto an iGPU before menu_auto_for_gpu() / menu_drs_tick() observe real props.
    drs::State tmp = drs_state;
    const int res = drs::effective_resolution(tmp, opts.resolution, u, drs_integrated_gpu(), drs_enabled());
    const bool drs_active = drs_enabled() && opts.resolution == 0 && !ur::full_scale(u) && res != 0;
    drs_snapshot.store(drs_pack_snapshot(u, res, drs_active), std::memory_order_release);
}
void drs_reset() {
    std::lock_guard lk(menu_mu);
    drs_state.reset();
    drs_publish_snapshot();
}
bool menu_drs_enabled() { return drs_enabled(); }
bool effective_resolution_auto() { return (int)(drs_load_snapshot() & 0xffu) == 0; }
int effective_resolution_scale() {
    const uint32_t snap = drs_load_snapshot();
    const int u = (int)((snap >> 8) & 0xffu);
    const int res = (int)(snap & 0xffu);
    const int pct = (snap & kDrsSnapActive) ? upscaler_rows::percent(res) : upscaler_rows::percent(ur::snap_render(u, res));
    const float s = pct / 100.0f;
    return s > 0 ? (int)(twelfths(s) * 10000.0f / 12.0f + 0.5f) : 0;
}

/// The usable GPUs counted (vk_main.cpp pick_device, gpu_device_cards filled): the row offers them, and a card the options file
/// saved (gpu_device_id=) is found where it is in this run's list, whatever its place was (gpu_choice.h). One not here (taken
/// out, an eGPU unplugged) is Auto for the run, and stays saved (save) until the row is changed. A file from before the card
/// was saved keeps its place (gpu_device=), and saves the card at its next save
void menu_set_gpu_count(int count) {
    if (!gpu_saved_card.empty()) {
        const int at = gpu_choice::menu_of_card(gpu_device_cards, gpu_saved_card);
        if (at > 0 && at != opts.gpu_device)
            logf("vk: GPU device: the saved card (%s) is %d: %s now, not %d", gpu_saved_card.c_str(), at - 1,
                 gpu_device_names[at - 1].c_str(), opts.gpu_device - 1);
        else if (!at) logf("vk: GPU device: the saved card (%s) is not here: Auto for this run, kept for when it is back", gpu_saved_card.c_str());
        opts.gpu_device = at;
    }
    if (opts.gpu_device > count) opts.gpu_device = 0;
}


bool menu_is_open() { return open_now.load(std::memory_order_relaxed); }
double menu_target_ms() { return fps_target_ms(); }   // (the performance summary's: perf_report.cpp)
int menu_fps_cap() { return fps_cap_now(); }          // (likewise: its fps_cap label; the game's snapshot, any thread)
bool scene_rgba16f() { return host && host->scene_rgba16f && host->scene_rgba16f() != 0; }
int menu_memory_tier() {
    const LsSettings& s = settings_now();
    if (s.memory_budget > 0) return s.memory_budget;
    if (s.quality_preset > 0 && s.quality_preset < kAutoPreset) return s.quality_preset;   // (a preset and memory_budget=0)
    return auto_choice.tier;
}
int menu_upscaler_family() {
    static_assert(ur::FAMILY_NONE == HOS_UPSCALER_NONE && ur::FAMILY_DLSS == HOS_UPSCALER_DLSS &&
                  ur::FAMILY_FSR == HOS_UPSCALER_FSR && ur::FAMILY_XESS == HOS_UPSCALER_XESS, "upscaler_rows.h family: vk_api.h's numbers");
    return ur::family(upscaler());
}
// (claysong) what plays the controller used last, as the host wrote it back (menu_option_set)
int menu_vibration_status_option() { return vibration_status_cache.load(std::memory_order_relaxed); }

void menu_note_present_sizes(uint32_t picture_w, uint32_t picture_h, uint32_t window_w, uint32_t window_h) {
    const auto c = [](uint32_t v) { return (uint64_t)std::min(v, 0xffffu); };
    present_sizes.store(c(picture_w) << 48 | c(picture_h) << 32 | c(window_w) << 16 | c(window_h), std::memory_order_relaxed);
}
void menu_note_frame(bool game_frame, int shown) {
    if (shown) shown_frames.fetch_add(shown, std::memory_order_relaxed);
    if (game_frame) game_frames.fetch_add(1, std::memory_order_relaxed);
}

// The Fullscreen row and F11 are one setting: the row asks the window's thread (host/display.c), F11 shows in the row
void fullscreen_tick() {
    static int applied = 0, settle = 0;
    const HWND main_window = app_window();
    if (!main_window) return;
    if (opts.fullscreen != applied) {
        applied = opts.fullscreen;
        settle = 60;
        PostMessageA(main_window, WM_APP + 7, (WPARAM)applied, 0);
        return;
    }
    if (settle > 0) { settle--; return; }
    // (HOS_FULLSCREEN_FRAMED's fullscreen window keeps its caption's style: the host marks it, host/fullscreen_style.h)
#ifdef _WIN32
    const bool framed = GetPropA(main_window, HOS_FS_FRAMED_PROP) != nullptr;
#else
    const bool framed = false;   // (the switch is Windows' window code's: host/display.c)
#endif
    const int now = hos_fullscreen_shown(GetWindowLongA(main_window, GWL_STYLE), WS_CAPTION, framed);
    if (now != applied) {
        opts.fullscreen = applied = now;
        menu_refresh = true;
        menu_game_set("fullscreen", now);   // (the window's own change, Alt+Enter: the player's, as the row's would be)
    }
}

/// A text into a fixed field of LsFrameStats, cut at a whole UTF-8 character
static void stats_put(char* out, size_t n, const std::string& t) {
    size_t k = std::min(t.size(), n - 1);
    while (k > 0 && k < t.size() && ((unsigned char)t[k] & 0xC0) == 0x80) k--;
    std::memcpy(out, t.data(), k);
    out[k] = 0;
}

/// The numbers claysong/stats hands a mod (LsFrameStats), four times a second at the detail asked (fps_stats.h Level): the
/// game's frame time over the last half second and the 1% low over 10 s; the Breakdown's parts and the GPU's time over the
/// half second, the shaders built and the draws left out over the graph's 4 s; at Dev the renderer's counters every half
/// second, by the frames presented in that time
static void fps_texts(int64_t now, int level, LsFrameStats& out) {
    namespace fs = fps_stats;
    out.target_ms = fps_target_ms();
    if (level < fs::kFrameTime) return;
    const fs::Summary half = fps_summary(now, fs::kSecond / 2, fs::kLowWindow);
    out.frames = (uint32_t)half.frames;
    out.frame_ms = half.frames ? half.avg_ms : 0;
    out.low_fps = half.low_fps;
    if (level < fs::kBreakdown) return;
    static_assert(LS_STATS_PARTS == fs::kParts && LS_STATS_RT_PARTS == fs::kRtParts && LS_STATS_DEV_LINES == fs::kDevLines);
    for (int p = 0; p < fs::kParts; p++) out.part[p] = half.part[p];
    out.gpu_ms = half.gpu_ms;
    for (int k = 0; k < fs::kRtParts; k++) out.rt[k] = half.rt[k];
    out.render_thread = half.rt[fs::kRtWork] + half.rt[fs::kRtGpu] + half.rt[fs::kRtIdle] > 0;
    const fs::Summary graph = fps_summary(now, fs::kGraphWindow, 0);
    out.shaders_built = graph.pipelines;
    out.draws_left_out = graph.left_out;
    if (level < fs::kDev) {
        out.nr[0][0] = out.nr[1][0] = 0;   // (DLSS 5's lines are the Dev level's)
        return;
    }
    // (Dev: the renderer's counters since the last time, every half second, by the frames presented in that time)
    static int64_t at = 0, last[8] = {};
    if (at && now - at < fs::kSecond / 2 && now >= at) return;
    int64_t draws = 0, skipped = 0, dispatches = 0, pipelines = 0, passes = 0, mesh = 0, uploads = 0, astc = 0, bytes = 0;
    double pipeline_ms = 0;
    draw_stats(&draws, &skipped, &dispatches, &pipelines);
    draw_stats2(&passes, &mesh, &pipeline_ms);
    texture_stats(&uploads, &astc, &bytes);
    int64_t mirrors = 0, sync_b = 0, sync_c = 0, wb_b = 0;
    uint64_t mirror_mb = 0;
    memory_stats(&mirrors, &mirror_mb, &sync_b, &sync_c, &wb_b);
    const int64_t counts[8] = {draws, dispatches, passes, skipped, bytes, slot_wait_ns(), prof_ns[PROF_QSUBMIT], wb_b};
    const bool first = !at || now < at || now - at > 2 * fs::kSecond;   // (Dev just chosen again: no stretch from before)
    const double seconds = first ? 0 : (double)(now - at) / fs::kSecond;
    const int frames = first ? 0 : fps_summary(now, now - at, 0).frames;
    uint64_t used = 0, allowed = 0;
    const bool known = vram_usage(&used, &allowed) && dev.memory_budget;   // (the status line asks the driver anew: vram_usage_now)
    out.vram_over = known && allowed && used > allowed;
    char (*t)[32] = out.dev;
    fs::vram_line(t[fs::kVram], sizeof t[0], used, allowed, known);
    fs::textures_line(t[fs::kTextures], sizeof t[0], texture_count(), texture_bytes());
    fs::per_frame_line(t[fs::kDraws], sizeof t[0], counts[0] - last[0], frames);
    fs::per_frame_line(t[fs::kDispatches], sizeof t[0], counts[1] - last[1], frames);
    fs::per_frame_line(t[fs::kPasses], sizeof t[0], counts[2] - last[2], frames);
    fs::per_frame_line(t[fs::kSkipped], sizeof t[0], counts[3] - last[3], frames);
    fs::rate_line(t[fs::kUploads], sizeof t[0], counts[4] - last[4], seconds);
    snprintf(t[fs::kPipelines], sizeof t[0], "%lld", (long long)pipelines);
    const auto per_frame = [&](int line, int64_t d, double unit, const char* fmt) {   // (ms or MB a frame; "-" with no frames yet)
        if (frames > 0) snprintf(t[line], sizeof t[0], fmt, d / unit / frames);
        else snprintf(t[line], sizeof t[0], "-");
    };
    per_frame(fs::kSlotWait, counts[5] - last[5], 1e6, "%.2f ms");
    per_frame(fs::kQueueSubmit, counts[6] - last[6], 1e6, "%.2f ms");
    per_frame(fs::kWriteBack, counts[7] - last[7], 1048576.0, "%.1f MB");
    // (DLSS 5 evaluating: its GPU time a frame over the stretch, "-" before one was measured all through it, and the
    // memory it holds; "" while it does not run, and the fps-counter mod shows no line)
    static uint64_t nr_ns = 0, nr_samples = 0;
    static bool nr_was_active = false;
    const dlss_nr::MetricsView nr = dlss_nr_metrics();
    if (nr.active) {
        const bool measured = nr.timing_valid && nr_was_active && !first && nr.samples > nr_samples && nr.gpu_ns >= nr_ns;
        if (measured) fs::frame_time_text(out.nr[0], sizeof out.nr[0], double(nr.gpu_ns - nr_ns) / double(nr.samples - nr_samples) / 1e6);
        else snprintf(out.nr[0], sizeof out.nr[0], "-");
        snprintf(out.nr[1], sizeof out.nr[1], "%.2f GB", fs::dev_gb(nr.owned_bytes));
    } else {
        out.nr[0][0] = out.nr[1][0] = 0;
    }
    if (nr.timing_valid) nr_ns = nr.gpu_ns, nr_samples = nr.samples;
    nr_was_active = nr.active;
    at = now;
    std::memcpy(last, counts, sizeof last);
}

/// The footer's lines (LsFrameStats version, cpu, gpu, driver, render): the version and the hardware once, the render lines
/// (the render size, the upscaler and its anti-aliasing as the last frame drew them) while asked
static void stats_footer(bool render, LsFrameStats& out) {
    if (!out.version[0]) {
        stats_put(out.version, sizeof out.version, std::string("Claysong ") + version_text(CLAYSONG_VERSION));
        stats_put(out.cpu, sizeof out.cpu, hardware_cpu_name(bug_report::cpu_name()));
        stats_put(out.gpu, sizeof out.gpu, hardware_gpu_name(device_name_text()));
        stats_put(out.driver, sizeof out.driver, driver_text());
    }
    if (!render) {
        out.render[0][0] = out.render[1][0] = 0;
        return;
    }
    std::string now[2];
    fps_render_lines(now);
    for (int i = 0; i < 2; i++) stats_put(out.render[i], sizeof out.render[i], now[i]);
}

int menu_frame_samples(LsStatsColumn* out, int cap, int64_t since_ns) {
    namespace fs = fps_stats;
    if (!out || cap <= 0 || !host || !host->now_ns) return 0;
    if (startup_on.load(std::memory_order_acquire)) return 0;
    // (the ring's clock is fps_clock's: one offset to the host's, read together)
    const int64_t now = fps_clock(), off = host->now_ns() - now;
    static thread_local std::vector<fs::Frame> got;
    got.resize((size_t)std::min(cap, LS_STATS_SAMPLES));
    const int n = fps_samples(since_ns - off, now, (int)got.size(), got.data());
    for (int i = 0; i < n; i++) {
        const fs::Frame& f = got[(size_t)i];
        LsStatsColumn& c = out[i];
        c.at_ns = f.at_ns + off, c.ms = f.ms, c.marked = f.pipelines || f.left_out;
        for (int p = 0; p < fs::kParts; p++) c.part[p] = f.part[p];
        for (int k = 0; k < fs::kRtParts; k++) c.rt[k] = f.rt[k];
    }
    return n;
}

int menu_frame_stats(LsFrameStats* out, int detail) {
    if (!out) return 0;
    if (detail > 0) {   // (the most detail any reader asked this second, and the render lines if one did)
        int was = stats_asked.load(std::memory_order_relaxed), want;
        do want = std::max(was & 15, detail & 15) | ((was | detail) & LS_STATS_RENDER);
        while (want != was && !stats_asked.compare_exchange_weak(was, want, std::memory_order_relaxed));
        if (detail & LS_STATS_RENDER) upscale_route::want();   // (the drawing paths publish what they drew while it is read)
    }
    if (startup_on.load(std::memory_order_acquire)) return 0;   // (no game frames yet: not "0 FPS" over the start-up screen)
    {
        std::lock_guard<std::mutex> lk(stats_mu);
        *out = stats_now;
    }
    out->size = sizeof *out;
    out->layout = LS_CAPS_LAYOUT;
    return 1;
}

/// (menu_tick, the present's thread) The statistics a mod reads, measured at the most detail asked within the last second
/// (vk_fps.cpp measures nothing while none asks): the rates every half second, the lines four times a second, the graph's
/// columns sixty times
bool fps_take(int64_t now, int64_t shown, int64_t game, int64_t* next, int64_t* last_shown, int64_t* last_game,
              double* shown_rate, double* game_rate);
static void stats_tick() {
    namespace fs = fps_stats;
    static int64_t window_at = 0;
    static int held = 0;   // (what the last second asked)
    const int64_t clock = fps_clock();
    if (clock - window_at >= fs::kSecond || clock < window_at) window_at = clock, held = stats_asked.exchange(0, std::memory_order_relaxed);
    const int asked = stats_asked.load(std::memory_order_relaxed);
    const int want = std::max(held & 15, asked & 15) | ((held | asked) & LS_STATS_RENDER);
    const int level = fs::level_of(want & 15);
    fps_level_now.store(level, std::memory_order_relaxed);   // (what vk_fps.cpp measures)
    static LsFrameStats work{};
    static int64_t next = 0, last_game = 0, last_shown = 0, texts_next = 0, graph_at = 0;
    if (!level) {
        if (work.detail) {
            work = LsFrameStats{}, next = texts_next = graph_at = 0;
            std::lock_guard<std::mutex> lk(stats_mu);
            stats_now = work;
        }
        return;
    }
    bool changed = (int)work.detail != (level | (want & LS_STATS_RENDER));
    work.detail = level | (want & LS_STATS_RENDER);
    const int64_t now = prof_now();
    double shown = 0, game = 0;
    if (fps_take(now, shown_frames.load(), game_frames.load(), &next, &last_shown, &last_game, &shown, &game)) {
        work.fps = shown;
        work.framegen = framegen_running() >= 1;   // (as it runs: a change that waits for a restart, not yet)
        work.game_fps = work.framegen ? game : shown;   // (the game's own against its cap, with frame generation too)
        const char* who = work.framegen ? framegen_maker_name() : nullptr;   // (DLSS FG, FSR 3.1 FG or Built-in FG, or DLSS FG paused)
        stats_put(work.framegen_by, sizeof work.framegen_by, who ? who : "");
        changed = true;
    }
    if (now >= texts_next) {   // (the lines past the number: four times a second, each over the last half second)
        texts_next = now + fs::kSecond / 4;
        fps_texts(clock, level, work);
        stats_footer((want & LS_STATS_RENDER) != 0, work);
        changed = true;
    }
    // (the columns from the ring at most 60 times a second: at the cap Uncapped's 1000 fps, 4 s of frames each present cost
    // more than the reading; a 4 s graph moves a column every 62.5 ms)
    if (level >= fs::kGraph && (clock - graph_at >= fs::kSecond / 60 || clock < graph_at)) {
        graph_at = clock;
        static fs::Frame col[LS_STATS_COLUMNS];
        static bool mark[LS_STATS_COLUMNS];
        (void)fps_graph(clock, LS_STATS_COLUMNS, col, mark, &work.scroll);   // (fixed slots, scrolled by how far into the newest one now is)
        // (the newest slot's start on the host's clock, hos_now_ns: claysong/time's now() and the UI's presents', so a mod
        // slides its graph by it; stamped by the
        // slot, so it is the same to the ns at every reading: the renderer's slot start moved by one offset between the
        // clocks, taken again only when they part by a millisecond (a mod finds a column read twice by its stamp, and
        // a graph stamped by it slides without a jerk)
        const int64_t host_now = host && host->now_ns ? host->now_ns() : 0;
        static int64_t clock_offset = 0;
        const int64_t span = fs::kGraphWindow / LS_STATS_COLUMNS, offset = host_now - clock;
        if (!clock_offset || offset - clock_offset > 1000000 || clock_offset - offset > 1000000) clock_offset = offset;
        work.slot_ns = host_now ? clock / span * span + clock_offset : 0;
        for (int i = 0; i < LS_STATS_COLUMNS; i++) {
            LsStatsColumn& c = work.columns[i];
            c.at_ns = col[i].ms > 0 ? col[i].at_ns : 0, c.ms = col[i].ms, c.marked = mark[i];
            for (int p = 0; p < fs::kParts; p++) c.part[p] = col[i].part[p];
            for (int k = 0; k < fs::kRtParts; k++) c.rt[k] = col[i].rt[k];
        }
        changed = true;
    }
    if (changed) {
        std::lock_guard<std::mutex> lk(stats_mu);
        stats_now = work;
    }
}

/// A rate over the half-second that just ended. The first call only starts that interval: the frames since launch,
/// divided by one second, were shown as the rate the moment the counter was turned on.
bool fps_take(int64_t now, int64_t shown, int64_t game, int64_t* next, int64_t* last_shown, int64_t* last_game,
              double* shown_rate, double* game_rate) {
    if (now < *next) return false;
    const bool have = *next != 0;
    if (have) {
        const double secs = (now - *next + 500000000) / 1e9;
        *shown_rate = (shown - *last_shown) / secs;
        *game_rate = (game - *last_game) / secs;
    }
    *last_shown = shown;
    *last_game = game;
    *next = now + 500000000;
    return have;
}

// The native window was rebuilt after Yes. The next valid stock frame supplies the running size.
static void menu_output_rebuilt(uint32_t width, uint32_t height) {
    const Out saved_custom = custom_output;
    if (output_choice_of(width, height) == custom_index() && (saved_custom.w != width || saved_custom.h != height)) {
        output_extras.push_back({width, height});
        custom_output = saved_custom;
    }
    menu_refresh = true;
}

void menu_option_set(int id, int value) {
    if (id == HOS_OPT_VIBRATION_STATUS) {   // (claysong: what plays the controller used last, host/pad_sdl.c)
        vibration_status_cache.store(value, std::memory_order_relaxed);
        return;
    }
    if (id == HOS_OPT_RESHADE_SPLIT) {   // (a mod's before/after line over the ReShade preset: gfx.setReShadeSplit)
        reshade::set_split(value < 0 || value > 10000 ? -1.0f : float(value) / 10000.0f);
        return;
    }
    if (id == HOS_OPT_BACKGROUND_PAUSED) {   // (claysong: the game held by Pause in background goes on, host/background_pause.c)
        fps_hold_gap();
        return;
    }
    // (the mouse's sensitivity is the game's setting, mouse_sensitivity, which the host reads from its snapshot: nothing here)
}

/// (the upscalers' answers asked for first: the capabilities say what runs)
static void probe_upscalers_first() { (void)upscalers_available(), (void)dlss_why(); }
/// (claysong) The Quality preset Auto (this PC) measured in play (auto_settings.h measure): each of the replay's 120-present
/// windows (vk_replay.cpp) of play gathered, and every 8 of them what they say (frames missed with the GPU the cause, the
/// CPU holding the frame rate, room to spare, or held) reported in the status (auto_load, auto_load_serial). The game
/// decides what follows (longshot-game engine_rules auto_tune: a step lighter or heavier, at most two, no seesaw, kept in
/// its auto_steps and auto_tuned settings). Only under Auto, not with Frame generation on (the frames shown are not the
/// game's). RX_VK_AUTO_TUNE=0: nothing measured
static std::atomic<uint8_t> auto_load{0};
static std::atomic<uint32_t> auto_load_serial{0};
static std::atomic<uint8_t> binds_serial{0};   // (LsRendererStatus.binds_serial: binds_moved)
void binds_moved() { binds_serial.fetch_add(1, std::memory_order_release); }
void menu_auto_tune(double gpu_ms, double draws, double fps) {
    static const bool on = env_int("RX_VK_AUTO_TUNE", 1) != 0;
    static int at_resolution = -1, at_upscaler = -1;
    std::lock_guard lk(menu_mu);
    const LsSettings& s = settings_now();
    if (!on || s.quality_preset != kAutoPreset || framegen_running()) return;
    // (the windows gathered at another Render resolution or upscaler measure another picture: gathered again)
    if (s.resolution != at_resolution || upscaler() != at_upscaler) auto_tuning = {}, at_resolution = s.resolution, at_upscaler = upscaler();
    // (the frame time the game runs to: the cap it started with, HOS_FPS_MAX over it, or the display's refresh with V-Sync On;
    // as the FPS counter's line. Uncapped without V-Sync: the display's refresh, else 60)
    const double target = fps_target_ms();
    const int refresh = (display_refresh_mhz() + 500) / 1000;
    const float cap = target > 0 ? (float)(1000.0 / target) : refresh > 0 ? (float)refresh : 60.0f;
    const ::auto_settings::Load load = ::auto_settings::measure(auto_tuning, (float)gpu_ms, (float)draws, (float)fps, cap);
    if (load == ::auto_settings::LOAD_NONE) return;
    // (a fact for the game's tuning, engine_rules auto_tune: it steps the Render resolution, or keeps it)
    auto_load.store((uint8_t)load, std::memory_order_relaxed);
    auto_load_serial.fetch_add(1, std::memory_order_release);
    static const char* const said[] = {"", "frames missed, the GPU the cause", "the CPU holds the frame rate", "room to spare",
                                       "held"};
    static int last_said = -1;   // (said once each time it changes: the measuring goes on for the run)
    if (last_said != (int)load) last_said = (int)load, logf("vk: Auto (this PC), measured in play: %.0f fps of %.0f, the GPU at %.1f ms a frame of %.1f: %s", auto_tuning.fps_mid,
         cap, auto_tuning.gpu_mid, 1000.0 / cap, said[load]);
}

/// (claysong) Continuous framegen-aware host DRS (drs.h) for Render resolution = Auto (opts.resolution == 0).
/// Fed ~1 s native-present windows from vk_replay.cpp: never mutates saved opts.resolution or writes the options file.
void menu_drs_tick(double gpu_ms, double draws, double native_fps) {
    if (!drs_enabled()) return;
    std::lock_guard lk(menu_mu);
    const int u = upscaler();
    drs::Sample s{};
    s.gpu_ms = (float)gpu_ms;
    s.draws = (float)draws;
    s.native_fps = (float)native_fps;
    s.cap_fps = fps_cap_now();
    s.display_hz = (display_refresh_mhz() + 500) / 1000;
    s.framegen_active = framegen_on();
    s.fifo_vsync = (dev.swapchain && (dev.swap_mode == VK_PRESENT_MODE_FIFO_KHR ||
                                      dev.swap_mode == VK_PRESENT_MODE_FIFO_RELAXED_KHR)) ||
                   (!dev.swapchain && menu_vsync() == 1);
    const int fg_m = framegen_now();
    s.fg_fixed_mult = fg_m >= 2 ? fg_m : 0;
    s.upscaler = u;
    s.saved_resolution = opts.resolution;
    s.min_percent = drs::min_percent_for_option(opts.drs_min_scale);
    s.integrated_gpu = drs_integrated_gpu();
    s.enabled = true;
    const drs::Result r = drs::update(drs_state, s);
    drs_publish_snapshot();
    if (r.action == drs::Action::StepDown || r.action == drs::Action::StepUp) {
        samplers_changed();   // (keep upscaler texture LOD bias matched to the active DRS stop)
        logf("vk: drs: %d%% -> %d%% (gpu %.1f ms / budget %.1f ms, native %.1f fps)",
             r.old_percent, r.new_percent, gpu_ms, r.budget_ms, native_fps);
    }
}

namespace {
/// Reset to defaults (the grid's last row, answered yes)
void bindings_reset_all() {
    host->bind(HOS_BIND_PAD, -1, 0, 0);
    opts.pad_layout = 0;
    opts.hold_toggle = 0;
    toggle_set(HOS_KEY_SPRINT, toggle_default(HOS_KEY_SPRINT));
    // (#2434: the Toggle column is the game's binding settings: each back to its default, Sprint's on, the buttons' off)
    for (const char* k : {"bind_a", "bind_b", "bind_x", "bind_y", "bind_l", "bind_r", "bind_zl", "bind_zr", "bind_ls", "bind_rs",
                          "bind_up", "bind_down", "bind_left", "bind_right"})
        menu_game_set(k, 0);
    menu_game_set("bind_sprint", toggle_default(HOS_KEY_SPRINT) ? 1 : 0);
    if (int sprint = 0; menu_game_setting("sprint", &sprint) && sprint) apply_sprint_layout(true);
    binds_moved();   // (a fact: the game reads the bindings' lines back)
}
/// The buttons the game pressed, by key (LS_ACTION_PRESS), pressed at the next menu_tick on the present's
/// thread, as the menu's own presses were
std::vector<std::string> presses_asked;
void presses_tick() {
    std::vector<std::string> asked;
    asked.swap(presses_asked);
    for (const std::string& k : asked)
        if (const menu::Press* p = menu::find_press(k.c_str())) {
            logf("menu: the button %s pressed", k.c_str());   // (a press is rare: a test's proof that this key's acted)
            p->press();
        }
}
} // namespace

/// (version 74, #2434) The game's actions, typed: a button by its key, the menu's question answered, a mod's effect's
/// player switch, a mod's debug page opened in play
int menu_renderer_action(const LsRendererAction* a) {
    if (!a || a->size != sizeof(LsRendererAction) || a->layout != LS_CAPS_LAYOUT) return -2;
    const char* key = a->key ? a->key : "";
    switch (a->kind) {
    case LS_ACTION_PRESS: {
        if (!*key || !menu::find_press(key)) return 0;
        std::lock_guard lk(menu_mu);
        presses_asked.emplace_back(key);
        return 1;
    }
    case LS_ACTION_ANSWER: return 0;   // (#2434: the menu's questions are the game's: none waits here)
    case LS_ACTION_EFFECT: {
        if (!*key) return 0;
        const std::vector<FxSummary> all = fx_effects_of(key);
        if (a->value < 0 || a->value >= (int)all.size()) return -2;
        fx_player_set(all[(size_t)a->value].id, a->on != 0);
        return 1;
    }
    case LS_ACTION_DEBUG:
        if (!*key) return 0;
        ui_debug_open(key);
        close_for_debug = true;
        return 1;
    case LS_ACTION_HOLD_CLOSE:
        close_held.store(a->value != 0, std::memory_order_release);
        if (!a->value) close_asked.store(false, std::memory_order_release);
        return 1;
    case LS_ACTION_SAVE_CACHE:
        pipeline_cache_save(true);
        return 1;
    case LS_ACTION_PAGE: {
        std::lock_guard lk(page_read_mu);
        page_read = key;
        return 1;
    }
    case LS_ACTION_CLOSE:
        close_asked.store(false, std::memory_order_release);
        close_wanted.store(true, std::memory_order_release);
        return 1;
    default: return -2;
    }
}
/// (version 74) A mod's screen effects, as the renderer runs them
int menu_renderer_effects(const char* mod_id, LsEffectStatus* out, int cap) {
    if (!mod_id || !*mod_id) return 0;
    const std::vector<FxSummary> all = fx_effects_of(mod_id);
    for (int i = 0; out && i < cap && i < (int)all.size(); i++) {
        const FxSummary& f = all[(size_t)i];
        LsEffectStatus& e = out[i];
        e = LsEffectStatus{};
        e.point = (uint8_t)std::clamp(f.point, 0, 255);
        e.on = f.on ? 1 : 0;
        e.player_on = f.player_on ? 1 : 0;
        e.state = (uint8_t)std::clamp(f.state, 0, 255);
        e.gpu_us = (uint32_t)std::clamp<long long>(std::llround(f.gpu_ms * 1000.0), 0, UINT32_MAX);
        size_t n = std::min(f.why.size(), sizeof e.why - 1);   // (cut at a character's end)
        while (n > 0 && (static_cast<unsigned char>(f.why[n]) & 0xC0) == 0x80) n--;
        memcpy(e.why, f.why.data(), n);
    }
    return (int)all.size();
}



/// (claysong) The screen the window is on, followed while the game runs (every 30 presents): moved to another monitor, or its
/// desktop size changed, the sizes it has that are not offered yet (its modes, its own size, the common sizes of their shapes)
/// join the Output resolution's choices after the player's own, so the numbers chosen keep their sizes; the Aspect ratio row
/// keeps the shape it is at (the list can gain one), and so do the run's start and the restart question's. HOS_DISPLAY_MODES:
/// the list as given
void outputs_follow_screen() {
    static int every = 0;
    static std::string followed_monitor;
    if (++every % 30) return;
    const std::string previous_monitor = followed_monitor;
    const int previous_pick = monitor_pick;
    refresh_monitors();
    const std::string current_monitor = monitor_choice::current_id(fullscreen_monitors);
    if (previous_pick != monitor_pick || previous_monitor != current_monitor) menu_refresh = true;
    if (getenv("HOS_DISPLAY_MODES")) return;
    uint32_t sw = 0, sh = 0;
    if (!screen_size(&sw, &sh) || (sw == outputs_screen.w && sh == outputs_screen.h && previous_monitor == current_monitor)) return;
    outputs_screen = {sw, sh};
    followed_monitor = current_monitor;
    // (the shapes the row's values name now: the same shapes after the list grows)
    const bool at_monitor = opts.ultrawide == aspect_monitor_value();
    const std::string now = aspect_shape(opts.ultrawide), started = aspect_shape(aspect_started);
    std::vector<dm::Size> modes = screen_modes();
    add_screen_size(modes, sw, sh);
    int added = 0;
    for (dm::Size s : dm::with_common(dm::offered(modes))) {
        const int before = last_choice();
        if (s.w == kGameOutput.w && s.h == kGameOutput.h) continue;
        const Out kept = custom_output;
        const int at = output_choice_of(s.w, s.h);
        custom_output = kept;   // (output_choice_of takes a size it does not have as the player's own: not this one)
        if (at == custom_index() && !(kept.w == s.w && kept.h == s.h)) output_extras.push_back({s.w, s.h}), added++;
        (void)before;
    }
    if (added) {
        opts.ultrawide = at_monitor && !monitor_shape().empty() ? aspect_index(monitor_shape()) : aspect_index(now);
        aspect_started = aspect_index(started);
        menu_refresh = true;
    }
    logf("vk: the window's screen is %ux%u (%s): %d sizes added to the Output resolution's", sw, sh,
         dm::ratio_name({sw, sh}).c_str(), added);
}

void menu_tick() {
    ui_tick();   // ((claysong) the mods' UI first: its input handed over, its newest frame taken; nothing with a host that has no UI)
    std::lock_guard lk(menu_mu);   // (the game's presses, presses_asked)
    presses_tick();
    if (drs_probe_dirty.exchange(false, std::memory_order_acq_rel)) drs_publish_snapshot();
    share_finish();   // (Save my pipeline list's worker, done)
    fullscreen_tick();
    outputs_follow_screen();
    if (const uint64_t size = output_preview_take_rebuilt_size())
        menu_output_rebuilt((uint32_t)(size >> 32), (uint32_t)size);
    enum { K_N = 18 };
    static bool held[K_N];
    static bool held_ok[K_N];   // (its press was accepted: repeats follow an accepted hold, never a policy flip)
    static const int keys[K_N] = {VK_INSERT, VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_ESCAPE, VK_F1,   // (F1: for keyboards without Insert)
                                  VK_RETURN, VK_DELETE, VK_BACK,
                                  'Q', 'E', VK_TAB,   // (the tabs: Q and E, Tab and Shift+Tab)
                                  VK_PRIOR, VK_NEXT, VK_HOME, VK_END, VK_F10};   // (the long lists: a page, the ends)
    HWND fg = GetForegroundWindow();
    DWORD pid = 0;
    if (fg) GetWindowThreadProcessId(fg, &pid);
    const bool mine = pid == GetCurrentProcessId();
    // (the microphone test stops without the focus; RX_VK_MENU_SCRIPT's runs never have it (headless, or an unfocused
    // window), so there it counts as focused: its scripted Enter on Test microphone starts the test as a player's does)
    static const bool menu_scripted = getenv("RX_VK_MENU_SCRIPT") != nullptr;
    struct MicTick { bool focused; ~MicTick() { mic_test_tick(focused); } } mic_tick{mine || menu_scripted};
    bool press[K_N] = {};
    bool keyboard_enabled[K_N] = {};
    for (int i = 0; i < K_N; i++) {
        const bool down = mine && (GetAsyncKeyState(keys[i]) & 0x8000) != 0;
        const int queued = host && host->take_key_press ? host->take_key_press(keys[i]) : 0;
        // Read both keys even if one is disabled, so old presses cannot toggle the menu after a change.
        // (F1 always opens the menu; Menu shortcut's F1 only leaves Insert to an overlay)
        // Drain queued events and track key edges even when the keyboard policy suppresses them (issue #1563):
        // the same Auto/On/Off rule as gameplay's key(); F1 and the enabled Insert shortcut stay exempt.
        const bool emergency = keys[i] == VK_INSERT || keys[i] == VK_F1;
        const bool enabled = (keys[i] != VK_INSERT || settings_now().menu_shortcut != 1) &&
                             (emergency || !host || host->version < 81 || !host->keyboard_counts || host->keyboard_counts(keys[i]));
        keyboard_enabled[i] = enabled;
        // A queued press carries the verdict of the moment the window made it: the window's thread records a press
        // only when the row allowed it then (host/display.c WM_KEYDOWN), so the drain does not ask the row again: a
        // pad hot-plugged between the press and this frame would otherwise swallow a press the player was allowed.
        // The menu's own Insert-shortcut row still decides an Insert here. The polled path has no queue, so the check
        // above is its event and enabled governs it.
        // (a queued press counts while the window has the focus; the control bridge's always: a test's windowed run)
        press[i] = host && host->take_key_press
                       ? mkw_vk_key_press_counts(queued, mine) != 0 && (keys[i] != VK_INSERT || settings_now().menu_shortcut != 1)
                       : keyboard_enabled[i] && down && !held[i];
        // (issue #1563) whether this hold was accepted when it went down: a press refused then must not start repeating
        // because a controller disconnected while the key stayed down (Auto's policy flipped under the hold)
        // The polled down state can precede the window's queued press by a frame on Windows.
        if (down && (!held[i] || press[i])) held_ok[i] = press[i];
        held[i] = down;
        if (press[i]) pad_last = false;   // (the keys: their names in the prompts)
    }
    // (claysong) the gamepads, by position: Home, or Select and Start together, as Insert; the D-pad as the arrows; the
    // buttons the Switch's A and B are bound to as Enter and Esc, as in the game (vk_menu_keys.h; with the Console layout A
    // is the right face button), not while a binding waits for its button
    static uint32_t pad_held = 0;
    const uint32_t raw = mine && host && host->pad_raw ? host->pad_raw() : 0, pad_press = raw & ~pad_held;
    const uint32_t chord = 1u << HOS_PAD_BACK | 1u << HOS_PAD_START;
    const bool chord_now = (raw & chord) == chord && (pad_held & chord) != chord;
    pad_held = raw;
    if (pad_press) pad_last = true;   // (a controller: its buttons in the prompts)
    {   // (RX_VK_UI_PROMPTS=pad or keys: the prompts for screenshots of test runs, which have no controller and no focus)
        static const char* force = getenv("RX_VK_UI_PROMPTS");
        if (force) pad_last = !strcmp(force, "pad");
    }
    auto pad = [&](int p) { return (pad_press >> p & 1) != 0; };
    // (claysong) a DualShock 4's or DualSense's touchpad click is F1: it opens and closes the menu as the key does
    if (pad(HOS_PAD_TOUCHPAD)) press[6] = true;
    if (host && host->binding)   // (A and B as bound now: the Controls page or the Layout preset can change them)
        menu_keys::confirm_back(host->binding(HOS_BIND_PAD, HOS_SW_A, 0), host->binding(HOS_BIND_PAD, HOS_SW_B, 0), &pad_confirm,
                                &pad_back);
    pad_paste = menu_keys::paste(pad_confirm, pad_back);   // (claysong: a text field's paste, on a button neither is on)
    {   // (the controller's own button for the menu: the Controller menu button row)
        const int pad_menu = settings_now().controller_menu_button;
        const int menu_pad = pad_menu == 1 ? (int)HOS_PAD_GUIDE : pad_menu == 2 ? (int)HOS_PAD_LPADDLE1
                           : pad_menu == 3 ? (int)HOS_PAD_RPADDLE1 : -1;
        if ((menu_pad >= 0 && pad(menu_pad)) || chord_now) press[0] = true;
    }
    bool repeated[5] = {};   // (claysong: the presses this tick that are a held key's repeats: not the permission prompt's)
    {   // holding an arrow or the D-pad repeats it: after 0.35 s, 12 a second, then 30 a second after 1.5 s held
        static int64_t held_since[5], next_repeat[5];
        const int pads[5] = {0, HOS_PAD_UP, HOS_PAD_DOWN, HOS_PAD_LEFT, HOS_PAD_RIGHT};
        const int64_t t = prof_now();
        for (int i = 1; i <= 4; i++) {
            const bool down = (keyboard_enabled[i] && held[i] && held_ok[i]) || (open_now.load() && (raw >> pads[i] & 1));
            if (!down) { held_since[i] = 0; continue; }
            if (!held_since[i]) { held_since[i] = t, next_repeat[i] = t + 350000000LL; continue; }
            if (t >= next_repeat[i] && open_now.load()) {
                if (!press[i]) repeated[i] = true;
                press[i] = true;
                next_repeat[i] = t + (t - held_since[i] > 1500000000LL ? 33000000LL : 83000000LL);
            }
        }
    }
    if (open_now.load()) {
        press[1] |= pad(HOS_PAD_UP), press[2] |= pad(HOS_PAD_DOWN), press[3] |= pad(HOS_PAD_LEFT);
        press[4] |= pad(HOS_PAD_RIGHT), press[5] |= pad(pad_back), press[7] |= pad(pad_confirm);
    }
    bool unscripted[K_N];   // (claysong: the presses before RX_VK_MENU_SCRIPT's: the permission prompt takes only these)
    for (int i = 0; i < K_N; i++) unscripted[i] = press[i];
    {   // RX_VK_MENU_SCRIPT (test runs, which never have the focus): timed menu keys, "<seconds>:<INS|UP|DOWN|LEFT|RIGHT|ESC|ENTER|TABL|TABR>,...";
        // and the gamepad's face buttons by position, PADS PADE PADW PADN (bottom, right, left, top), as a controller's press.
        // (claysong) TYPE:<text> types the text up to the next comma, as the keyboard would; while a text field has the
        // keyboard ENTER, ESC, LEFT, RIGHT, HOME, END, BACK (Backspace) and DEL are its keys, and the pad's confirm and back too
        static const char* next = getenv("RX_VK_MENU_SCRIPT");
        static const bool at_confirmation = next && !strncmp(next, "confirm:", 8);
        static int64_t start = at_confirmation ? 0 : prof_now();
        if (at_confirmation && !start && output_preview_seconds() > 0) {
            next += 8;
            start = prof_now();
        }
        double at;
        char key[8];
        int n = 0;
        if (next && start && sscanf(next, "%lf:%7[A-Z]%n", &at, key, &n) == 2 && (prof_now() - start) / 1e9 >= at) {
            static const char* names[] = {"INS", "UP", "DOWN", "LEFT", "RIGHT", "ESC", "", "ENTER", "", "", "TABL", "TABR"};
            for (int i = 0; i < 12; i++) press[i] |= *names[i] && !strcmp(key, names[i]);
            // (each scripted key in the log, and where it went: a test's walk read back against its shots)
            logf("vk: menu script: %s at %.1f s (%s)", key, (prof_now() - start) / 1e9,
                 ui_hosted() ? "to the hosted page" : open_now.load() ? "the menu open, no hosted page yet" : "the menu closed");
            if (ui_hosted()) {   // ((claysong) UI's hosted page takes its input itself: the script's keys handed to it)
                static const struct { const char* name; uint32_t nav; } navs[] = {
                    {"UP", MKW_UI_NAV_UP}, {"DOWN", MKW_UI_NAV_DOWN}, {"LEFT", MKW_UI_NAV_LEFT}, {"RIGHT", MKW_UI_NAV_RIGHT},
                    {"ENTER", MKW_UI_NAV_CONFIRM}, {"ESC", MKW_UI_NAV_BACK}, {"TABL", MKW_UI_NAV_TAB_PREV},
                    {"TABR", MKW_UI_NAV_TAB_NEXT}, {"PADS", MKW_UI_NAV_CONFIRM}, {"PADE", MKW_UI_NAV_BACK},
                    {"COMPACT", MKW_UI_NAV_COMPACT}};
                for (const auto& k : navs)
                    if (!strcmp(key, k.name)) ui_host_nav(k.nav);
            }
            static const char* pads[] = {"PADS", "PADE", "PADW", "PADN"};
            for (int p = 0; p < 4; p++)
                if (!strcmp(key, pads[p]) && open_now.load()) {
                    press[5] |= p == pad_back, press[7] |= p == pad_confirm;
                    pad_last = true;
                }
            next = next[n] == ',' ? next + n + 1 : nullptr;
        }
    }
    // (the window takes text only for a mod window's field: none of the menu's own)
    if (host && host->take_text && !ui_owns_text()) {
        uint32_t typed[64];
        host->take_text(HOS_TEXT_OFF, typed, 64);
    }
    bool tab_left = press[10] || pad(HOS_PAD_LSHOULDER) || pad(HOS_PAD_LTRIGGER);
    bool tab_right = press[11] || press[12] || pad(HOS_PAD_RSHOULDER) || pad(HOS_PAD_RTRIGGER);
    if (press[12] && (GetAsyncKeyState(VK_SHIFT) & 0x8000)) tab_left = true, tab_right = false;
    bool changed = menu_refresh;
    menu_refresh = false;
    // (claysong) the mouse, while the menu is open: the cursor in the window image's pixels (mx, my), tested against the
    // controls as last drawn (hits, vk_menu_hit.h), whether it moved since the last frame, and its clicks and wheel since then
    MkwVkPointer ptr{};
    int mx = -1, my = -1;
    bool mouse = false, moved = false;
    if (open_now.load() && host && host->pointer) {
        mouse = host->pointer(&ptr) != 0;
        int ix = 0, iy = 0;
        menu_hit::to_image(ptr.x, ptr.y, ptr.width, ptr.height, (int)dev.swap_extent.width, (int)dev.swap_extent.height,
                           &ix, &iy);
        if (mouse) mx = ix - (int)menu_ox, my = iy;   // (the menu's column's pixels as last drawn: draw_menu's column_of)
        static int last_x = -1, last_y = -1;
        moved = mouse && mouse_read && (mx != last_x || my != last_y);   // (not the first read: a cursor resting over the
        last_x = mx, last_y = my, mouse_read = true;                     // menu as it opens leaves the selection alone)
        if (moved) pad_last = false;
        if (!mouse) ptr.pressed = 0, ptr.wheel = 0;
    }
    mods_debug_keys();   // (claysong: a mod's debug page by its key, the Open debug page row's)
    {   // (claysong) the permission prompt (game.h game_mod_prompt): a mod asks, and the menu opens once for it, on the Mods
        // tab (the menu mod shows it while a prompt waits, settingsHost status().prompt; the Mods tab system mod draws the
        // prompt over its pages); closed again when it opened for it and the prompt is answered. A close the player makes
        // while it waits stands (menu_keys::PromptOpens): the prompt waits in the Mods tab
        static menu_keys::PromptOpens prompt_opens;
        uint32_t serial = 0;
        if (host && host->mods_state) host->mods_state(&serial, nullptr);
        const bool was_open = open_now.load();
        static uint32_t told = 0;
        switch (prompt_opens.tick(serial, was_open)) {
        case 1:
            open_now = true, page = 0, changed = true;
            logf("menu: opened for a mod's permission prompt (serial %u), on the Mods tab", serial);
            break;
        case -1: open_now = false, page = 0, changed = true; break;
        default:
            // (said once a prompt: a menu that opened for one and was closed over it, which before opened again at once)
            if (serial && !was_open && told != serial) {
                told = serial;
                logf("menu: closed with a mod's permission prompt waiting (serial %u): it stays closed, the prompt waits "
                     "in the Mods tab",
                     serial);
            }
            break;
        }
    }
    // (Menu shortcut "Insert, F1 or Esc", the default: Esc on a closed menu opens it, the keyboard's and RX_VK_MENU_SCRIPT's
    // ESC alone (the gamepad's back is Esc only while it is open, above). The press that opened it does not go back a page
    // below. No control can be bound to Esc, so nothing in play changes; the window gives the captured mouse back on the close)
    // (#2434: the game's question answered: the menu closes as the player closed it)
    if (close_wanted.exchange(false, std::memory_order_acq_rel) && open_now.load()) open_now = false, page = 0, changed = true;
    const bool esc_opens = settings_now().menu_shortcut == 2 && press[5] && !open_now.load();
    if (esc_opens) press[5] = false;
    const bool comparing = open_now.load() && reshade_menu::comparing();
    if (comparing && (press[0] || press[6] || press[17])) {
        press[5] = true;
        press[0] = press[6] = press[17] = false;
    }
    // (#2434: closing while the game holds the close (its restart question): the game asks it, the menu stays open)
    if ((press[0] || press[6]) && open_now.load() && close_held.load(std::memory_order_acquire)) {
        close_asked.store(true, std::memory_order_release);
        changed = true;
    } else if (press[0] || press[6] || esc_opens) {
        open_now = !open_now.load(), changed = true;
        page = 0;
        // (the layout row shows the controls as they are: host/nn_hid.c keeps them, the ini's pad_ lines, and a saved
        // layout is not applied over them at start)
        if (open_now.load()) opts.pad_layout = detect_pad_layout();
        // (whether the Upscaler row can offer DLSS, FSR and XeSS here, and Frame generation by DLSS FG: asked once)
        if (open_now.load()) dlss_probe(), dlss_fg_probe(), fsr4_probe(), xess_probe();
        if (open_now.load()) refresh_mics();   // (the microphones as they are now)
        if (open_now.load()) refresh_outputs();
        if (open_now.load()) refresh_monitors();
        if (open_now.load()) refresh_nfc();    // (and the NFC tags of the player's folder)
    }
    if (comparing) {
        const auto click = mouse && (ptr.pressed & HOS_MOUSE_LEFT) ? hits.at((float)mx, (float)my) : menu_hit::Hit{};
        const int horizontal = int(press[4]) - int(press[3]);
        const int vertical = int(press[2] || tab_right) - int(press[1] || tab_left);
        const bool cancel = press[5] || (mouse && (ptr.pressed & HOS_MOUSE_RIGHT));
        changed |= reshade_menu::update_comparison(horizontal, vertical, press[7], cancel, click);
    } else if (open_now.load()) {
        // (the body drawn by the mods' UI: its keys are the page's; the restart question is its "@ask", whose
        // answer is the game's, #2434)
        if (ui_hosted()) {
            // ((claysong) UI's page has the input (vk_ui.cpp took it): Back is the menu's only when the page did not
            // take it, or a "@close" control closes the menu)
            const uint32_t asks = ui_take_host_asks();
            for (int k : {1, 2, 3, 4, 5, 7, 8, 9, 10, 11, 12}) press[k] = false;   // (not 6, F1: the menu's own)
            press[5] = (asks & (MKW_UI_OUT_BACK | MKW_UI_OUT_CLOSE)) != 0;
            if (close_for_debug.exchange(false)) open_now = false, page = 0;   // (the Mods tab's Open debug page)
            changed = true;
        } else {
            // (no page yet: the menu's keys do nothing but Back)
            for (int k : {1, 2, 3, 4, 7}) press[k] = false;
            if (ptr.pressed & HOS_MOUSE_RIGHT) press[5] = true;   // (as Esc, when the tree did not take it)
        }
        if (press[5] && close_held.load(std::memory_order_acquire)) {
            close_asked.store(true, std::memory_order_release);   // (the game's restart question first)
            changed = true;
        } else if (press[5]) {
            open_now = false;
        }
    }
    {   // (claysong) the window lets the mouse go while the menu is open, or a mod's window has the focus (vk_ui.cpp), and
        // takes it back after (host/display.c): told from here alone for both, so the two never tell the window apart
        static bool told = false;
        const bool now_open = open_now.load();
        const bool free_mouse = now_open || ui_window_focused();   // (not let go and taken back as the menu closes over one)
        if (!now_open) {
            mouse_read = false;
        }
        if (free_mouse != told && app_window()) {
            told = free_mouse;
            PostMessageA(app_window(), WM_APP + 8, (WPARAM)free_mouse, (LPARAM)(now_open && esc_opens));
        }
    }
    stats_tick();   // (#2434: the frame statistics a mod reads, claysong/stats; the FPS counter is the fps-counter mod's)
}

/// (claysong) Once a present: the Vibration strength row changed with the menu open, and the new strength is felt at once,
/// a short buzz, which also shows that the controller vibrates. Whatever changed it: the keys, the mouse
void menu_rumble_tick() {
    static int was = -1;
    const int strength = settings_now().rumble_strength;
    if (was >= 0 && strength != was && menu_is_open() && host && host->rumble_test) host->rumble_test();
    was = strength;
}
/// The app's Perf HUD (the live flag RX_VK_PERF_HUD: the start's env, then the app's cycle button): 0 off, 1 the frame
/// rate and timings (its Compact), 2 those and the clocks, temperatures, memory, jobs and resolution (its Full). Unset: 2
int perf_hud_level() { return live_flag(LF_PERF_HUD); }
/// (claysong) The painter's overlays of one frame, the window's (menu_record) and a headless shot's (menu_record_image)
/// alike: the mods' UI (its HUDs, windows and world labels; the start-up screen and the FPS counter are its screens and
/// a system mod's) over the game, then the Insert menu, its body the mods' UI's hosted page (draw_menu)
void draw_overlays(ui::Ctx& c, bool ui, bool open) {
    if (ui) ui_draw(c.d);   // ((claysong) UI: over the game and the start-up screen, under the menu)
#ifdef __ANDROID__
    const int hud = perf_hud_level();
    if (hud) {
        LsFrameStats st{};
        menu_frame_stats(&st, 4 | LS_STATS_RENDER);
        struct SysSample {
            int64_t at_ms = 0;
            int gpu_mhz = 0, gpu_busy = 0;
            double cpu0_ghz = 0, cpu4_ghz = 0, cpu7_ghz = 0;
            double temp_soc_c = 0, temp_bat_c = 0;
            double mem_avail_gb = 0, mem_total_gb = 0, swap_free_gb = 0;
        };
        static SysSample sys{};
        const auto now_ms = std::chrono::duration_cast<std::chrono::milliseconds>(
                                std::chrono::steady_clock::now().time_since_epoch())
                                .count();
        if (hud >= 2 && (now_ms - sys.at_ms >= 500 || sys.at_ms == 0)) {   // (level 1 shows none of it)
            sys.at_ms = now_ms;
            auto read_ll = [](const char* path, long long& out) -> bool {
                if (FILE* f = fopen(path, "r")) {
                    const bool ok = fscanf(f, "%lld", &out) == 1;
                    fclose(f);
                    return ok;
                }
                return false;
            };
            long long v = 0;
            if (read_ll("/sys/class/kgsl/kgsl-3d0/devfreq/cur_freq", v)) sys.gpu_mhz = (int)(v / 1000000LL);
            if (read_ll("/sys/class/kgsl/kgsl-3d0/gpu_busy_percentage", v)) sys.gpu_busy = (int)v;
            if (read_ll("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq", v)) sys.cpu0_ghz = v / 1e6;
            if (read_ll("/sys/devices/system/cpu/cpu4/cpufreq/scaling_cur_freq", v)) sys.cpu4_ghz = v / 1e6;
            if (read_ll("/sys/devices/system/cpu/cpu7/cpufreq/scaling_cur_freq", v)) sys.cpu7_ghz = v / 1e6;
            // Discover thermal zones once
            static int tz_soc = -2, tz_bat = -2;
            if (tz_soc == -2) {
                tz_soc = 0;
                tz_bat = -1;
                for (int z = 0; z < 64; z++) {
                    char tp[96], name[64] = "";
                    snprintf(tp, sizeof tp, "/sys/class/thermal/thermal_zone%d/type", z);
                    if (FILE* f = fopen(tp, "r")) {
                        if (fgets(name, sizeof name, f)) {
                            if (strstr(name, "gpuss") || strstr(name, "gpu")) tz_soc = z;
                            if (strstr(name, "battery") || strstr(name, "batt")) tz_bat = z;
                        }
                        fclose(f);
                    }
                }
            }
            char tp[96];
            if (tz_soc >= 0) {
                snprintf(tp, sizeof tp, "/sys/class/thermal/thermal_zone%d/temp", tz_soc);
                if (read_ll(tp, v)) sys.temp_soc_c = v > 1000 ? v / 1000.0 : (v > 150 ? v / 10.0 : (double)v);
            }
            if (tz_bat >= 0) {
                snprintf(tp, sizeof tp, "/sys/class/thermal/thermal_zone%d/temp", tz_bat);
                if (read_ll(tp, v)) sys.temp_bat_c = v > 1000 ? v / 1000.0 : (v > 150 ? v / 10.0 : (double)v);
            }
            if (FILE* f = fopen("/proc/meminfo", "r")) {
                char line[128];
                while (fgets(line, sizeof line, f)) {
                    long long kb = 0;
                    if (sscanf(line, "MemTotal: %lld kB", &kb) == 1) sys.mem_total_gb = kb / 1048576.0;
                    else if (sscanf(line, "MemAvailable: %lld kB", &kb) == 1) sys.mem_avail_gb = kb / 1048576.0;
                    else if (sscanf(line, "SwapFree: %lld kB", &kb) == 1) sys.swap_free_gb = kb / 1048576.0;
                }
                fclose(f);
            }
        }
        const double fps = st.fps;
        const double fms = st.frame_ms > 0 ? st.frame_ms : (fps > 0.01 ? 1000.0 / fps : 0.0);
        const double gpu_ms = st.gpu_ms;
        const double cpu_ms = st.part[fps_stats::kGame] + st.part[fps_stats::kRender];
        const double cyc_m = (gpu_ms * (double)sys.gpu_mhz) / 1000.0;
        const int jobs = jobs_pending();
        char l1[160], l2[160], l3[160], l4[200];
        snprintf(l1, sizeof l1, "FPS %.1f (%.1fms) | 1%% %.1f | GPU %.1fms (%.1fM cyc) | CPU %.1fms",
                 fps, fms, st.low_fps, gpu_ms, cyc_m, cpu_ms);
        if (sys.temp_bat_c > 1.0)
            snprintf(l2, sizeof l2, "GPU %dMHz %d%% | CPU %.1f/%.1f/%.1fGHz | SoC %.1fC Bat %.1fC",
                     sys.gpu_mhz, sys.gpu_busy, sys.cpu0_ghz, sys.cpu4_ghz, sys.cpu7_ghz, sys.temp_soc_c, sys.temp_bat_c);
        else
            snprintf(l2, sizeof l2, "GPU %dMHz %d%% | CPU %.1f/%.1f/%.1fGHz | Temp %.1fC",
                     sys.gpu_mhz, sys.gpu_busy, sys.cpu0_ghz, sys.cpu4_ghz, sys.cpu7_ghz, sys.temp_soc_c);
        snprintf(l3, sizeof l3, "RAM %.2f/%.1fGB free | Swap %.2fGB | Jobs %d | LeftOut %d",
                 sys.mem_avail_gb, sys.mem_total_gb, sys.swap_free_gb, jobs, st.draws_left_out);
        const int sgsr_mode = temporal_sgsr_mode();
        const char* sgsr_tag = sgsr_mode == 2 ? " [SGSR2]" : sgsr_mode == 1 ? " [SGSR1]" : " [Bilinear]";
        const char* sgsr_bar = sgsr_mode == 2 ? " | SGSR2" : sgsr_mode == 1 ? " | SGSR1" : " | Bilinear";
        if (st.render[0][0])
            snprintf(l4, sizeof l4, "%s -> %ux%u%s%s%s", st.render[0], dev.swap_extent.width, dev.swap_extent.height,
                     sgsr_tag, st.render[1][0] ? " | " : "", st.render[1]);
        else
            snprintf(l4, sizeof l4, "Screen %ux%u%s | AnkaTurnip", dev.swap_extent.width, dev.swap_extent.height,
                     sgsr_bar);

        paint::Font* fn = ui::fonts().body;
        if (fn && fn->ok()) {
            const float px = std::clamp(c.h * 0.0175f, 14.0f, 22.0f);
            const float lh = px * 1.28f;
            const float pad = 8.0f;
            const char* lines[4] = {l1, l2, l3, l4};
            const int shown = hud >= 2 ? 4 : 1;
            float max_w = 0.0f;
            for (int i = 0; i < shown; i++) {
                const paint::Vec2 sz = fn->CalcTextSizeA(px, 1e6f, 0.0f, lines[i]);
                if (sz.x > max_w) max_w = sz.x;
            }
            const float x0 = 14.0f;
            const float y0 = 54.0f;
            const float x1 = x0 + max_w + pad * 2.0f;
            const float y1 = y0 + lh * (float)shown + pad * 2.0f;
            c.d->AddRectFilled({x0, y0}, {x1, y1}, paint::rgba(10, 14, 20, 195), 6.0f);
            c.d->AddRect({x0, y0}, {x1, y1}, paint::rgba(255, 255, 255, 65), 6.0f, 1.0f);
            const paint::Col fps_col = fps >= 19.5 ? paint::rgba(90, 240, 130, 255)
                                     : fps >= 10.0 ? paint::rgba(255, 220, 90, 255)
                                                   : paint::rgba(255, 140, 80, 255);
            const paint::Col cols[4] = {fps_col, paint::rgba(210, 230, 255, 255),
                                        paint::rgba(185, 225, 205, 255), paint::rgba(220, 220, 220, 240)};
            for (int i = 0; i < shown; i++)
                c.d->AddText(fn, px, {x0 + pad, y0 + pad + lh * (float)i}, cols[i], lines[i]);
        }
    }
#endif
    if (open) draw_menu(c);
}
void menu_record(VkCommandBuffer cmd, uint32_t index, uint32_t w, uint32_t h, int colour_vision, VkImageLayout img_layout) {
    const bool start = startup_on.load(std::memory_order_acquire);
    const bool open = open_now.load(std::memory_order_relaxed);
    const bool ui = ui_shown();      // ((claysong) UI's frame: something to draw, or textures to take)
#ifdef __ANDROID__
    if (!start && !open && !ui && !perf_hud_level()) {
#else
    if (!start && !open && !ui) {   // (nothing shows: no painter's frame, no render pass)
#endif
        ui::idle();
        return;
    }
    if (!ui::begin(w, h)) return;
    ui::Ctx c = ui_ctx(w, h);
    draw_overlays(c, ui, open);
    ::mkwvk::rec::boundary(::mkwvk::rec::B_DIRECT);   // (the painter records into cmd directly: what this thread recorded through vk_work.h reaches cmd first)
    ui::record(cmd, index, w, h, colour_vision, img_layout);
}

void menu_record_image(VkCommandBuffer cmd, VkImage image, VkImageView view, uint32_t w, uint32_t h, int colour_vision) {
    const bool open = open_now.load(std::memory_order_relaxed);
    ui_shot_size(w, h);
    const bool ui = ui_shown();   // ((claysong) UI's frame, laid out at this size)
    if (!open && !ui) return;
    if (!ui::begin(w, h)) return;
    ui::Ctx c = ui_ctx(w, h);
    draw_overlays(c, ui, open);   // (the window's overlays, in its order: menu_record's)
    ::mkwvk::rec::boundary(::mkwvk::rec::B_DIRECT);   // (the painter records into cmd directly: what this thread recorded through vk_work.h reaches cmd first)
    ui::record_to(cmd, image, view, w, h, colour_vision);
}


bool intel_compiler_row();
int menu_pipeline_list_state();
void menu_caps_reshade(LsCapabilities* out);    // (menu/reshade.cpp, menu/audio.cpp, menu/upscaler.cpp: #2434)
void menu_caps_audio(LsCapabilities* out);
void menu_caps_output(LsCapabilities* out);   // (menu/output.cpp: the Aspect ratio's values)
void menu_caps_nfc(LsCapabilities* out);      // (menu/nfc.cpp: the NFC folder's tags)
void menu_caps_upscaler(LsCapabilities* out);   // (menu/upscaler.cpp: why DLSS, FSR and XeSS are not offered)
// ---- (claysong, #2434) the game's settings as a typed snapshot, and what the renderer alone knows ----
// (vk_api.h version 71: settings_apply, capabilities, renderer_status; game/settings_abi.h, game/settings_caps.h). The game
// owns every setting: the renderer reads the snapshot where it uses a value, and a module's applier (MENU_SETTINGS) runs
// its effect or takes a value it holds: nothing saved (the game writes the file), no Quality preset made Custom (the
// game's preset set its rows already), no restart question (the game's own).
namespace menu {
namespace {
std::vector<SettingsApplier>& appliers() {
    static std::vector<SettingsApplier> all;
    return all;
}
} // namespace
int add_settings_applier(const char* name, std::initializer_list<const char*> keys, SettingsApply apply) {
    appliers().push_back({name, std::vector<const char*>(keys), apply});
    return static_cast<int>(appliers().size());
}
const std::vector<SettingsApplier>& settings_appliers() { return appliers(); }
bool starting() { return start_pass; }
namespace {
std::vector<Press>& presses() {
    static std::vector<Press> all;
    return all;
}
} // namespace
int add_press(const char* key, void (*press)(), bool confirm) {
    presses().push_back({key, press, confirm});
    return static_cast<int>(presses().size());
}
std::vector<Lock>& lock_list() {
    static std::vector<Lock> all;
    return all;
}
int add_lock(const char* key, const char* (*why)()) {
    lock_list().push_back({key, why});
    return static_cast<int>(lock_list().size());
}
const std::vector<Lock>& locks() { return lock_list(); }
const Press* find_press(const char* key) {
    for (const Press& p : presses())
        if (key && !strcmp(p.key, key)) return &p;
    return nullptr;
}
} // namespace menu
bool menu_value_held(const int* value) { return held_now(value); }
// The core's settings whose effects are its own: HDR held through an Output resolution preview, the samplers made again
// for the filtering and the preset, the Button prompts' restart value when the
// host takes them live (a restart row: the start's). The HDR values it presents with are read from the snapshot
// (#2434: the controls' Toggle column from the game's binding settings, each its toggle_<name> line)
MENU_SETTINGS(toggles, "bind_a", "bind_b", "bind_x", "bind_y", "bind_l", "bind_r", "bind_zl", "bind_zr", "bind_ls", "bind_rs",
              "bind_up", "bind_down", "bind_left", "bind_right", "bind_sprint") {
    const std::pair<int, int> on[] = {
        {HOS_SW_A, now.bind_a},       {HOS_SW_B, now.bind_b},         {HOS_SW_X, now.bind_x},       {HOS_SW_Y, now.bind_y},
        {HOS_SW_L, now.bind_l},       {HOS_SW_R, now.bind_r},         {HOS_SW_ZL, now.bind_zl},     {HOS_SW_ZR, now.bind_zr},
        {HOS_SW_LS, now.bind_ls},     {HOS_SW_RS, now.bind_rs},       {HOS_SW_UP, now.bind_up},     {HOS_SW_DOWN, now.bind_down},
        {HOS_SW_LEFT, now.bind_left}, {HOS_SW_RIGHT, now.bind_right}, {HOS_KEY_SPRINT, now.bind_sprint}};
    for (const auto& [button, v] : on) {
        if (toggle_on(button) == (v != 0)) continue;
        // (the start pass: the values alone; menu_init tells the host Sprint's after it)
        if (menu::starting() && button == HOS_KEY_SPRINT) opts.sprint_toggle = v != 0;
        else toggle_set(button, v != 0);
    }
}
// (#2434: the Output resolution the run started with: a size of the start's snapshot, as the host took it at boot. In
// play it changes through the game's preview, LS_PREVIEW_*. Taken once: in menu_init's start pass, or at the first snapshot
// when the game's came after menu_init, which has no start pass; else a size of the player's own (custom_output) is never
// listed and the game reads the size running as the game's own)
MENU_SETTINGS(output_size, "output_res") {
    static bool taken = false;
    if ((taken && !menu::starting()) || at_start.output_res_w <= 0 || at_start.output_res_h <= 0) return;
    taken = true;
    char size[32];
    snprintf(size, sizeof size, "%dx%d", at_start.output_res_w, at_start.output_res_h);
    opts.output_res = parse_output(size);
    if (!menu::starting()) outputs_sync();   // (after menu_init: the size the run started with and its shape, as menu_init's)
}
MENU_SETTINGS(core, "hdr", "anisotropic_filtering",
              "quality_preset", "button_prompts") {
    take_setting(opts.hdr, now.hdr);   // (held while an Output resolution preview is under way: held_now)
    const bool aniso = take_setting(opts.anisotropy, now.anisotropic_filtering);
    const bool preset = take_setting(opts.preset, now.quality_preset);
    // (its rows, its mip trimming (memory_budget) and Auto (this PC)'s own state are the game's, engine_rules preset_lines)
    if (preset) drs_reset();
    if (aniso || preset) samplers_changed();
    // (Button prompts take a restart, unless the host has every part of the prompts live: host/prompts.c)
    const bool prompts_live = host && host->prompts_live && (host->prompts_live() & HOS_PROMPTS_LIVE_ALL) == HOS_PROMPTS_LIVE_ALL;
    take_setting(opts.prompts, prompts_live ? now.button_prompts : at_start.button_prompts);
}
namespace {
/// A snapshot of this layout: the one game/settings_abi.h was made with
bool snapshot_ok(const LsSettings* s) {
    return s && s->size == sizeof(LsSettings) && s->layout == LS_SETTINGS_LAYOUT;
}
/// A name copied into a fixed field, NUL-ended, cut at a character's end (caps_name)
void put_name(char* out, size_t cap, const std::string& name) { caps_name(out, cap, name.c_str()); }
} // namespace

namespace {
// (the game's latest snapshot and the start's: each one it hands over stays for the run, vk_api.h settings_apply)
const LsSettings no_settings{};
std::atomic<const LsSettings*> settings_now_at{nullptr}, settings_start_at{nullptr};
} // namespace
const LsSettings& settings_now() {
    const LsSettings* s = settings_now_at.load(std::memory_order_acquire);
    return s ? *s : no_settings;
}
const LsSettings& settings_start() {
    const LsSettings* s = settings_start_at.load(std::memory_order_acquire);
    return s ? *s : no_settings;
}

int menu_settings_apply(const LsSettings* now, const LsSettings* at_start) {
    if (!snapshot_ok(now) || !snapshot_ok(at_start)) return 0;
    settings_start_at.store(at_start, std::memory_order_release);
    settings_now_at.store(now, std::memory_order_release);
    // (one before menu_init: kept for its start pass, which reads the same pointers)
    if (!menu_inited.load(std::memory_order_acquire)) return 1;
    probe_upscalers_first();
    std::lock_guard lk(menu_mu);
    // (#2434: the modules' own appliers, which read their fields from the snapshot and run their effects themselves)
    const int prev_dlss = opts.dlss, prev_res = opts.resolution, prev_preset = opts.preset;
    for (const menu::SettingsApplier& a : menu::settings_appliers()) a.apply(*now, *at_start);
    if (opts.dlss != prev_dlss || opts.resolution != prev_res || opts.preset != prev_preset) {
        drs_reset();
        samplers_changed();
    }
    menu_refresh = true;
    // (nothing goes back: the game keeps the settings and writes the file; the host's bindings a Layout preset moved it
    // reads back itself, settings_now.rs controls_changed)
    return 1;
}

int menu_capabilities(LsCapabilities* out) {
    if (!out) return 0;
    *out = LsCapabilities{};
    out->size = sizeof(LsCapabilities);
    out->layout = LS_CAPS_LAYOUT;
    if (!dev.props.vendorID) return 0;   // (the card not chosen yet)
    probe_upscalers_first();
    const unsigned up = upscalers_available();
    const auto has = [&](int upscaler, uint32_t bit) { return (up & ur::bit(upscaler)) ? bit : 0u; };
    uint32_t bits = has(ur::DLSS, LS_CAP_DLSS) | has(ur::DLAA, LS_CAP_DLAA) | has(ur::FSR3, LS_CAP_FSR3) |
                    has(ur::FSR4, LS_CAP_FSR4) | has(ur::FSR4_AA, LS_CAP_FSR4_AA) | has(ur::XESS, LS_CAP_XESS) |
                    has(ur::XESS_AA, LS_CAP_XESS_AA);
    if (framegen_by_dlss_offered()) bits |= LS_CAP_DLSS_FG;
    bits |= LS_CAP_BUILTIN_FG | LS_CAP_FSR3_FG | LS_CAP_FRAMEGEN | LS_CAP_PRESENT_QUEUE | LS_CAP_MICROPHONE;
    if (dev.hdr || (dev.hdr_sdr_why != hdr_sdr_no_extension && dev.hdr_sdr_why != hdr_sdr_driver)) bits |= LS_CAP_HDR;
    if (reflex_available()) bits |= LS_CAP_REFLEX;
    if (antilag_available()) bits |= LS_CAP_ANTI_LAG;
    if (intel_compiler_row()) bits |= LS_CAP_INTEL;
    if (dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU) bits |= LS_CAP_LAPTOP;   // (Set up for a weak laptop: menu/laptop.cpp laptop_row)
    if (fsr4_why() == FSR_OK && fsr4_lite_available()) bits |= LS_CAP_FSR4_LITE;   // (the FSR 4 model: ur::fsr4_model_shown)
    if (dlss5_offered()) bits |= LS_CAP_DLSS5;   // (DLSS 5 and its rows: menu/dlss5.cpp)
    if (dlss5_offered() && dlss5_model_offered()) bits |= LS_CAP_DLSS5_MODEL;   // (the DLSS 5 model's choice)
    if (sim_turf_pools_available()) bits |= LS_CAP_SIM_TURF;   // (#2772: the simulated turf around Hero, menu/sim_turf.cpp)
    out->has = bits;
    out->vendor = dev.props.vendorID;
    out->refresh_mhz = (uint32_t)std::max(0, display_refresh_mhz());
    out->framegen_most = 8;   // (Frame generation's 8x: DLSS FG's own most is the row's line, framegen_capped)
    out->auto_tier = (uint8_t)std::clamp(auto_choice.tier, 0, 5);
    out->auto_upscaler = (uint8_t)std::clamp(auto_choice.upscaler, 0, (int)ur::kUpscalers - 1);   // (the game's Auto, #2434)
    out->auto_resolution = (uint8_t)std::clamp(auto_choice.resolution, 0, ur::kValues - 1);
    std::lock_guard lk(menu_mu);
    const std::vector<Out>& sizes = outputs();
    for (size_t i = 1; i < sizes.size() && out->n_sizes < LS_CAPS_SIZES; i++) {   // (after the game's own, outputs()[0])
        LsSize& z = out->sizes[out->n_sizes++];
        z.w = (uint16_t)std::min<uint32_t>(sizes[i].w, UINT16_MAX);
        z.h = (uint16_t)std::min<uint32_t>(sizes[i].h, UINT16_MAX);
        // (as its row's text was made, tx_output_res: the picture it makes, "(native)" the screen's own size)
        bool native = false;
        const Out picture = picture_for((int)i, &native);
        z.picture_w = (uint16_t)std::min<uint32_t>(picture.w, UINT16_MAX);
        z.picture_h = (uint16_t)std::min<uint32_t>(picture.h, UINT16_MAX);
        z.native = native ? 1 : 0;
        z.reduced = 0;   // (the game's own reduced size is outputs()[0], the setting's own choice, not listed here)
    }
    // (the player's own size, Custom output size's, after them when it is not one of them)
    if (custom_output.w && out->n_sizes < LS_CAPS_SIZES &&
        std::none_of(sizes.begin(), sizes.end(), [](const Out& o) { return o.w == custom_output.w && o.h == custom_output.h; })) {
        LsSize& z = out->sizes[out->n_sizes++];
        z.w = z.picture_w = (uint16_t)std::min<uint32_t>(custom_output.w, UINT16_MAX);
        z.h = z.picture_h = (uint16_t)std::min<uint32_t>(custom_output.h, UINT16_MAX);
        z.custom = 1;
    }
    // (each list's ids beside its names: the game keeps the chosen device's id, and its name for while it is unplugged)
    // (an id too long for its field is not listed, never cut into another id the host could not find again)
    for (size_t i = 0; i < fullscreen_monitors.size() && out->n_monitors < LS_CAPS_NAMES; i++) {
        if (fullscreen_monitors[i].id.size() >= LS_CAPS_ID_BYTES) continue;
        put_name(out->monitor_ids[out->n_monitors], LS_CAPS_ID_BYTES, fullscreen_monitors[i].id);
        put_name(out->monitors[out->n_monitors++], LS_CAPS_NAME_BYTES, fullscreen_monitors[i].name);
    }
    for (size_t i = 0; i < gpu_device_names.size() && out->n_gpus < LS_CAPS_NAMES; i++) {
        put_name(out->gpu_ids[out->n_gpus], LS_CAPS_ID_BYTES, gpu_choice::card_id(gpu_device_cards, (int)i));
        put_name(out->gpus[out->n_gpus++], LS_CAPS_NAME_BYTES, gpu_device_names[i]);
    }
    // (the facts the game's rules go by: Auto (this PC)'s hardware, the switches that keep a first start off it, and a new
    // install's Output resolution, the size the host took at boot: the game's 2560x1440, or the main screen's where it has
    // fewer pixels (a Steam Deck's 1280x800), hos_output_default)
    out->auto_fingerprint = auto_fp;
    out->low_spec = env_on("RX_VK_LOW_SPEC") ? 1 : 0;
    out->auto_preset_off = env_int("RX_VK_AUTO_PRESET", 1) ? 0 : 1;
    {
        uint32_t sw = 0, sh = 0;
        host_screen_size(&sw, &sh);   // (not known: 0 x 0, the game's 2560x1440)
        hos_output_default(sw, sh, &out->boot_output_w, &out->boot_output_h);
    }
    // (#2434: what the rows knew alone: the lists, the reasons, Frame generation's ends)
    out->dlss_fg_most = (uint8_t)std::clamp(dlss_fg_most(), 0, 255);
    out->framegen_by_fixed = framegen_by_fixed() ? 1 : 0;
    menu_caps_reshade(out);
    menu_caps_audio(out);
    menu_caps_output(out), menu_caps_nfc(out);
    out->n_menu_langs = 0, out->n_game_langs = 0;   // (the languages by their own names: the Menu language's after Auto)
    for (int i = 0; i < i18n::lang_count() && out->n_menu_langs < LS_CAPS_LANGS; i++)
        caps_name(out->menu_langs[out->n_menu_langs++], LS_CAPS_NAME_BYTES, i18n::lang_name(i));
    for (int i = 0; i < i18n::game_lang_count() && out->n_game_langs < LS_CAPS_LANGS; i++)
        caps_name(out->game_langs[out->n_game_langs++], LS_CAPS_NAME_BYTES, i18n::game_lang_name(i));
    menu_caps_upscaler(out);
    // (the settings locked now and why: the modules' lock functions, MENU_LOCK, apart from the rows)
    for (const menu::Lock& lock : menu::locks()) {
        const char* why = lock.why();
        if (!why || out->n_locked >= LS_CAPS_LOCKS) continue;
        LsLocked& l = out->locked[out->n_locked++];
        snprintf(l.key, sizeof l.key, "%s", lock.key);
        snprintf(l.why, sizeof l.why, "%s", why);
    }
    // (moves on when a list or a lock does: the game reads them again)
    uint64_t lists = 1469598103934665603ull;
    const auto mix = [&](const void* p, size_t n) {
        for (size_t i = 0; i < n; i++) lists = (lists ^ ((const unsigned char*)p)[i]) * 1099511628211ull;
    };
    mix(out->reshade_files, sizeof out->reshade_files), mix(out->outputs, sizeof out->outputs), mix(out->mics, sizeof out->mics);
    mix(out->upscaler_why, sizeof out->upscaler_why), mix(out->locked, sizeof out->locked);
    mix(out->aspects, sizeof out->aspects), mix(&out->aspect_monitors, sizeof out->aspect_monitors);
    mix(out->nfc_tags, sizeof out->nfc_tags), mix(&out->n_menu_langs, sizeof out->n_menu_langs);
    mix(&out->refresh_mhz, sizeof out->refresh_mhz);
    out->generation = ((uint64_t)out->n_sizes << 32 ^ (uint64_t)out->n_monitors << 16 ^ out->n_gpus ^ (uint64_t)bits << 40) ^ lists;

    return 1;
}

int menu_renderer_status(LsRendererStatus* out) {
    if (!out) return 0;
    *out = LsRendererStatus{};
    out->size = sizeof(LsRendererStatus);
    out->layout = LS_CAPS_LAYOUT;
    const int family = menu_upscaler_family();
    out->upscaler = family == HOS_UPSCALER_DLSS ? LS_RUNNING_DLSS
                    : family == HOS_UPSCALER_FSR ? LS_RUNNING_FSR
                    : family == HOS_UPSCALER_XESS ? LS_RUNNING_XESS : LS_RUNNING_NONE;
    out->memory_tier = (uint8_t)std::clamp(menu_memory_tier(), 0, 5);
    out->render_thread = (uint8_t)((menu_render_thread() ? 1 : 0) | (menu_recorder_thread() ? 2 : 0));
    // (hdr_native, the rest: vk_replay.cpp renderer_status)
    out->vibration = (uint8_t)std::clamp(menu_vibration_status_option(), 0, 255);
    out->menu_open = menu_is_open() ? 1 : 0;
    // (the menu mod's questions: the renderer still waits on them, the menu mod asks them in its words, #2434)
    // (preview_seconds and question: the game's now, settings-host's status, #2434)
    out->mic_state = mic_test_state;
    out->mic_levels[0] = std::clamp(mic_levels[0], 0, 1000);
    out->mic_levels[1] = std::clamp(mic_levels[1], 0, 1000);
    snprintf(out->menu_lang, sizeof out->menu_lang, "%s", i18n::lang_code());
    out->close_asked = close_asked.load(std::memory_order_acquire) ? 1 : 0;
    out->pipeline_list = (uint8_t)menu_pipeline_list_state();
    {   // (the rows' lines the game words: Frame generation's and its maker's, HDR's, the NFC scan's, the weak laptop's)
        unsigned most = 0;
        out->fg_maker = (uint8_t)framegen_maker();
        out->fg_unavailable = (uint8_t)((dlss_fg_unavailable() & 0x7f) | (dlss_fg_forced() ? 0x80 : 0));
        out->fg_skip = (uint8_t)std::clamp(dlss_fg_skip(&most), 0, 255);
        out->fg_most = (uint8_t)std::min(most, 255u);
        out->dlss_why = (uint8_t)dlss_why();
        out->hdr_sdr_why = (uint8_t)dev.hdr_sdr_why;
        out->nfc_scan = (uint8_t)std::clamp(host && host->nfc_scan ? host->nfc_scan(0) : 0, 0, 255);
        caps_name(out->nfc_scan_name, sizeof out->nfc_scan_name,
                  out->nfc_scan == 2 && host && host->nfc_scan_name ? host->nfc_scan_name() : "");
        out->row_bits = (output_missing ? LS_ROW_OUTPUT_MISSING : 0u) | (monitor_missing ? LS_ROW_MONITOR_MISSING : 0u) |
                        (mic_missing ? LS_ROW_MIC_MISSING : 0u) | (output_forced() ? LS_ROW_OUTPUT_FORCED : 0u) |
                        (filter_needed() ? 0u : LS_ROW_FILTER_UNNEEDED) |
                        (ur::cnn_for_vram(ur::MODEL_K, device_vram_bytes()) ? LS_ROW_DLSS_SMALL_VRAM : 0u) |
                        (auto_hw_handheld.load(std::memory_order_relaxed) ? LS_ROW_HANDHELD : 0u);
        if (const char* e = dlss_preset_env())
            out->dlss_env_preset = (uint8_t)ur::preset_letter(ur::dlss_preset(opts.dlss_model, e));
        // (NVIDIA Streamline and the Frame generation rows' restarts: menu/framegen.cpp framegen_status_bits)
        out->fg_bits = (uint8_t)framegen_status_bits();
        out->fg_running = (uint8_t)std::clamp(framegen_running(), 0, 8);
        out->fg_through = (uint8_t)framegen_through_row();   // (the DLSS FG through row's state: menu/framegen.cpp)
    }
    // (what Auto (this PC) measured in play, for the game's tuning: menu_auto_tune)
    out->auto_load = auto_load.load(std::memory_order_relaxed);
    out->auto_load_serial = auto_load_serial.load(std::memory_order_acquire);
    out->binds_serial = binds_serial.load(std::memory_order_acquire);
    static_assert(LS_RES_VALUES == upscaler_rows::kValues, "LsRendererStatus.render_size: one per Render resolution value");
    for (int v = 0; v < LS_RES_VALUES; v++) {   // (the Render resolution row's sizes, as the renderer draws them)
        uint32_t w = 0, h = 0;
        render_size_of(v, w, h);
        out->render_size[v][0] = (uint16_t)std::min(w, 65535u), out->render_size[v][1] = (uint16_t)std::min(h, 65535u);
    }
    return 1;
}

// (the Window scaling filter while the window is the Output resolution's size: nothing to scale, its choice kept)
static const char* lock_upscaling() {
    return filter_needed() ? nullptr
                           : "The window is the Output resolution's size: nothing to scale. The choice is kept for another size.";
}
MENU_LOCK(lock_upscaling, "upscaling")

// (#2434: the Controls page's Reset to defaults, by its key apart from the rows)
MENU_PRESS(bindings_reset, "bindings_reset", false) { bindings_reset_all(); }

// ---- (claysong) the game side, through MkwVkHost (vk_api.h, version 49): its settings by key, the colour vision mode the
// menu's palette follows (vk_menu.h's "the game side") ----
namespace {
/// The game side's table, or nullptr while there is none
const MkwVkHost* game_side() { return host && host->game_setting_count && host->game_setting_row ? host : nullptr; }
/// The game's setting of this key now, nullptr for none
const GameSettingRow* game_row_now(const char* key) {
    const MkwVkHost* g = game_side();
    if (!g || !key) return nullptr;
    const int n = g->game_setting_count();
    for (int i = 0; i < n; i++)
        if (const GameSettingRow* r = g->game_setting_row(i); r && r->key && !strcmp(r->key, key)) return r;
    return nullptr;
}
} // namespace
bool menu_game_setting(const char* key, int* out) {
    const MkwVkHost* g = game_side();
    if (!g || !game_row_now(key)) return false;
    *out = g->game_setting_get(key);
    return true;
}
void menu_game_set(const char* key, int value) {
    if (const MkwVkHost* g = game_side(); g && g->game_setting_set) g->game_setting_set(key, value);
}
int menu_colour_vision_mode() {
    // (the Colour vision mod's setting: its output effect corrects the picture, and the Insert menu, drawn after every
    // output effect, corrects its own palette by the same mode. No setting: the mod is off)
    int mode = 0;
    return menu_game_setting("colour_vision", &mode) && mode >= 1 && mode <= 3 ? mode : 0;
}

} // namespace mkwvk
