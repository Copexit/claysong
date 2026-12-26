// (claysong) NVIDIA DLSS Frame Generation through NVIDIA Streamline (vk_dlssg.cpp): what is decided from the player's rows
// and the run's switches alone. Streamline's loader takes vulkan-1.dll's place before Vulkan is loaded, so whether it runs
// is settled at the start, from the rows as saved: a change of them that needs it, or no longer does, applies at the next
// start. Nothing of Vulkan or of Streamline here: tests/dlssg_rules_test.cpp checks it.
#pragma once

#include <string>

namespace mkwvk::dlssg_rules {

/// Where Streamline's own log and data go (Preferences::pathToLogsAndData): the game folder's logs\ (an organized folder's,
/// diagnostics\logs\), never the game folder itself, which the sandboxed game cannot write
inline std::wstring sl_logs_dir(const std::wstring& game_dir, bool organized) {
    return game_dir + (organized ? L"\\diagnostics\\logs" : L"\\logs");
}

/// Whether a layer manifest the renderer did not write (the builder's, where the confined game may not write) names the
/// renderer's own DLL as its library (dll_json: its path as JSON has it), so it may be given to the Vulkan loader
inline bool layer_manifest_names(const std::string& text, const std::string& dll_json) {
    const std::string key = "\"library_path\"";
    const size_t at = text.find(key);
    if (dll_json.empty() || at == std::string::npos || text.find(key, at + 1) != std::string::npos) return false;
    return text.find(key + ": \"" + dll_json + "\"") == at;
}

/// What decides it: the rows (as saved at the start, as they are later) and the run's switches
struct Start {
    bool built = false;            // a build with Streamline's SDK (CLAYSONG_SL: Windows)
    bool killed = false;           // RX_VK_DLSSG=0
    bool prepare_only = false;     // claysong --prepare-shaders (LONGSHOT_PREPARE_ONLY): no window, nothing to make frames for
    bool dlss_fg_off = false;      // RX_VK_DLSS=0 or RX_VK_DLSS_FG=0: no DLSS Frame Generation in this run
    bool framegen_off = false;     // RX_VK_FRAMEGEN=0: no frame generation in this run
    bool dlss_fg_forced = false;   // RX_VK_DLSS_FG=1: DLSS FG whatever the Frame generation by row says
    int upscaler_switch = -1;      // the Upscaler a switch chooses for the run over the row, -1 none (vk_temporal.cpp
                                   // temporal_mode's order: RX_VK_FSR=1, then RX_VK_DLSS, RX_VK_FSR4, RX_VK_XESS)
    int framegen = 0;              // the Frame generation row: 0 Off, 1 Auto, 2 to 8 a fixed multiplier
    int framegen_by = 0;           // the Frame generation by row: 0 DLSS FG, 1 Built-in FG, 2 FSR 3.1 FG
    int upscaler = 0;              // the Upscaler row (upscaler_rows.h): 0 the game's own, 6 Off, the others temporal
    int through = 0;               // the DLSS FG through row (dlss_fg_through, the graphics mod's): 0 NVIDIA Streamline, 1 NVIDIA's NGX (as
                                   // RX_VK_DLSSG=0 for the run, but the player's, and saved)
};

/// The DLSS FG through row's values
constexpr int kThroughStreamline = 0, kThroughNgx = 1;

/// Whether this run may make DLSS FG's frames through Streamline at all, whatever the rows say
inline bool possible(const Start& s) {
    return s.built && !s.killed && !s.prepare_only && !s.dlss_fg_off && !s.framegen_off;
}

/// The Upscaler of the run: a switch's, else the row's (upscaler_rows.h values)
inline int upscaler(const Start& s) { return s.upscaler_switch >= 0 ? s.upscaler_switch : s.upscaler; }

/// Whether the Upscaler names a temporal Upscaler: DLSS-G makes its frames from one's depth and motion, and without one the
/// renderer's own frame generation makes them, as without Streamline. The row alone, not whether its engine runs on this
/// GPU: that is not known before Vulkan
inline bool temporal(const Start& s) { return upscaler(s) != 0 && upscaler(s) != 6; }

/// The Upscalers Streamline is started with (upscaler_rows.h): NVIDIA DLSS (1) and DLAA (2). With another one the frames are
/// made as without Streamline: NGX's DLSS-G where that Upscaler's engine runs, else the renderer's own frame generation.
/// Started with FSR 4, which does not run on an NVIDIA GPU, Streamline gave up, and its DLSS-G plugin still presented every
/// frame through a swapchain of its own for the whole run
constexpr int kStreamlineUpscalers[] = {1, 2};
inline bool streamline_upscaler(const Start& s) {
    for (int u : kStreamlineUpscalers)
        if (u == upscaler(s)) return true;
    return false;
}

/// Whether the Upscaler row at row, the run's switches and other rows as at the start (s), waits for the restart while
/// Streamline's loader is the renderer's: an Upscaler it is not started with. Until then DLSS goes on (vk_dlssg.h
/// dlssg_upscaler); changed to FSR 4 at once, Streamline gave up and its DLSS-G plugin still presented every frame
inline bool upscaler_waits(const Start& s, int row) {
    Start now = s;
    now.upscaler = row;
    return !streamline_upscaler(now);
}

/// Whether the rows ask DLSS FG for frames: a fixed multiplier (Auto's frames are never DLSS FG's), made by DLSS FG
inline bool asked(const Start& s) { return s.framegen >= 2 && (s.dlss_fg_forced || s.framegen_by == 0) && temporal(s); }

/// Whether Streamline is started before Vulkan is loaded: not with the DLSS FG through row at NGX, where NGX's DLSS-G makes
/// the frames as in a build without Streamline (the row only decides the start: asked() still holds, so a change of it while
/// Streamline runs leaves Streamline making the frames until the restart)
inline bool starts(const Start& s) {
    return possible(s) && asked(s) && streamline_upscaler(s) && s.through == kThroughStreamline;
}

/// Whether the DLSS FG through row alone keeps Streamline out: at NGX, where Streamline would start with it at Streamline
/// (the log says so at the start, vk_dlssg.cpp dlssg_load)
inline bool through_keeps_out(const Start& s) {
    Start other = s;
    other.through = kThroughStreamline;
    return s.through != kThroughStreamline && starts(other);
}

/// The made frames a set under Streamline: the row's multiplier less the game's own frame, at most what DLSS FG makes on
/// this GPU (most: 1 on an RTX 40, more on an RTX 50); 0 when the rows do not ask DLSS FG
inline int frames(const Start& s, int most) {
    if (!asked(s) || most < 1) return 0;
    return s.framegen - 1 < most ? s.framegen - 1 : most;
}

/// How the start went
enum Run {
    NOT_STARTED,   // Streamline does not run: NGX's DLSS FG, or the renderer's own frame generation
    RUNNING,       // it makes DLSS FG's frames, and the renderer's own frame generation is off for the run
    GAVE_UP,       // it started and DLSS FG does not run through it on this GPU: the renderer as without it
};

/// Whether the rows as they are now (s) take a restart to run as they say (the Frame generation by row carries it for
/// the three, its restartWhen on LS_FG_STREAMLINE_RESTART, and the DLSS FG through row its own, through_restart, on
/// LS_FG_THROUGH_RESTART: game/mods/graphics/mod.toml; closing the menu asks). Running: when another is to make the frames, Auto's, a fixed multiplier's or NGX's;
/// Frame generation Off needs none, nothing being made either way. Not started: when Streamline would start, and could
/// (its files are there, and as far as is known DLSS FG runs on this GPU)
inline bool restart_needed(Run run, bool could, const Start& s) {
    if (run == RUNNING) return s.framegen >= 1 && !starts(s);
    if (run == NOT_STARTED) return could && starts(s);
    return false;
}

/// Whether the DLSS FG through row alone takes the restart the rows now (s) take (restart_needed): with that row as the
/// run started (start_through) they would take none. That row then carries the restart (After restart, named DLSS FG
/// through), and the Frame generation by row any other, so one row names it
inline bool through_restart(Run run, bool could, const Start& s, int start_through) {
    Start was = s;
    was.through = start_through;
    return restart_needed(run, could, s) && !restart_needed(run, could, was);
}

/// Whether the Upscaler row alone keeps Streamline out with the rows as they are now (s): not started, it could (as for
/// restart_needed), the rows ask DLSS FG for frames (so from a temporal Upscaler) through Streamline (the DLSS FG through
/// row), and the row's Upscaler is another than DLSS or DLAA (FSR 3.1, FSR 4, XeSS), so NGX's DLSS-G makes them without
/// Streamline's pacing (the Frame generation by row's line says so, and that DLSS or DLAA brings it in).
/// Never with a switch that chooses the run's Upscaler: the row would change nothing
inline bool upscaler_keeps_out(Run run, bool could, const Start& s) {
    return run == NOT_STARTED && could && possible(s) && asked(s) && s.upscaler_switch < 0 && !streamline_upscaler(s) &&
           s.through == kThroughStreamline;
}

/// The DLSS FG through row's value as the start reads it: NGX only with NGX's DLSS-G runtime (nvngx_dlssg.dll) in a
/// folder NGX looks in (ngx_runtime). Without it a saved NGX is Streamline: the options file is shared by the launcher's
/// builds, and NGX's frames are not to be lost for one built without that file
inline int through_saved(int row, bool ngx_runtime) { return row == kThroughNgx && ngx_runtime ? kThroughNgx : kThroughStreamline; }

/// Whether a run not started with Streamline could start it at the next start (the restarts' could). streamline_files:
/// its files beside claysong.exe pass dlssg_load's checks, on an NVIDIA GPU. fg_runs: DLSS FG runs here as far as NGX
/// knows (its DLSS-G not refused). dlss_runs: DLSS itself runs here (an RTX GPU). Where the run started at NGX
/// (start_through), NGX's no to its own DLSS-G says nothing of Streamline's, which has its own runtime: DLSS running is
/// enough, so the row can bring Streamline back
inline bool through_could(bool streamline_files, bool fg_runs, bool dlss_runs, int start_through) {
    return streamline_files && (fg_runs || (start_through == kThroughNgx && dlss_runs));
}

/// Whether the DLSS FG through row has two makers to offer: Streamline could start (through_could) and NGX could make the
/// frames (its runtime there, DLSS FG running as far as NGX knows); or the run started at NGX, where the row stays, so
/// that a player whose NGX does not make the frames can choose Streamline again
inline bool through_offered(bool streamline_files, bool fg_runs, bool dlss_runs, bool ngx_runtime, int start_through) {
    if (start_through == kThroughNgx) return through_could(streamline_files, fg_runs, dlss_runs, start_through);
    return streamline_files && fg_runs && ngx_runtime;
}

/// What the DLSS FG through row shows (LsRendererStatus.fg_through, read by its declaration in the graphics mod). offered: the run could make DLSS FG's frames both ways, as far
/// as is known: Streamline's files beside claysong.exe pass dlssg_load's checks on an NVIDIA GPU that runs DLSS FG, and
/// NGX's DLSS-G runtime (nvngx_dlssg.dll) is in a folder NGX looks in. s: the rows as they are now, the run's switches
enum ThroughRow {
    THROUGH_HIDDEN,     // nothing to choose: not offered, a switch with no DLSS FG or no frame generation for the run,
                        // Frame generation Off, Frame generation by not DLSS FG, or an Upscaler that is not temporal (the
                        // renderer's own frame generation makes the frames then)
    THROUGH_SWITCH,     // RX_VK_DLSSG=0: NGX for this run, whatever is saved
    THROUGH_AUTO,       // Frame generation Auto: Streamline makes a Fixed multiplier's frames only
    THROUGH_UPSCALER,   // a temporal Upscaler Streamline is not started with (FSR 3.1, FSR 4, XeSS): NGX makes them
    THROUGH_CHOICE,     // the player's choice: Streamline or NGX after the next start
};
inline ThroughRow through_row(bool offered, const Start& s) {
    Start any = s;
    any.killed = false;   // (RX_VK_DLSSG=0 is said on the row)
    if (!offered || !possible(any) || s.framegen == 0 || !(s.dlss_fg_forced || s.framegen_by == 0) || !temporal(s))
        return THROUGH_HIDDEN;
    if (s.killed) return THROUGH_SWITCH;
    if (s.framegen == 1) return THROUGH_AUTO;
    if (!streamline_upscaler(s)) return THROUGH_UPSCALER;
    return THROUGH_CHOICE;
}

} // namespace mkwvk::dlssg_rules
