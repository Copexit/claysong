/* The Insert menu's scaling rows (vk_menu.cpp), as plain functions: what the Render resolution row steps through for each
   Upscaler, and the names it shows for DLSS's (and FSR 3.1's, FSR 4's and XeSS's) modes. No Vulkan, no menu: tests/test_upscaler_rows.cpp checks them. */
#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>

namespace mkwvk::upscaler_rows {

/// The Upscaler row (opts.dlss, RX_VK_DLSS): the game's own network, NVIDIA DLSS, NVIDIA DLAA, AMD FSR 3.1 (built from AMD's
/// shader sources: gpu/vk/vk_fsr3.cpp), AMD FSR 4 and its native anti-aliasing (AMD's library, a build with FSR 4:
/// gpu/vk/vk_fsr4.cpp), and Off: no upscaler at all, the game's network left out too and its input stretched to the output
/// with a plain linear filter (vk_temporal.cpp temporal_off: the fastest, and the roughest picture), then Intel XeSS Super
/// Resolution and its Native AA (Intel's libxess.dll beside the game, Windows only: gpu/vk/vk_xess.cpp). The saved values keep
/// their meaning: each came after the ones before, so a saved 1 or 2 is still DLSS or DLAA, a saved 3 FSR 3.1 and a saved 6 Off
enum { GAME = 0, DLSS = 1, DLAA = 2, FSR3 = 3, FSR4 = 4, FSR4_AA = 5, OFF = 6, XESS = 7, XESS_AA = 8, SGSR2 = 9, kUpscalers = 10 };
/// One bit per upscaler that can run here (1 << GAME and 1 << OFF always: the menu's upscalers_available()): what the row
/// steps through
inline unsigned bit(int upscaler) { return 1u << upscaler; }
/// The DLSS and DLAA bits, for a caller that knows only whether DLSS runs
inline unsigned dlss_bits(bool dlss_ok) { return dlss_ok ? bit(DLSS) | bit(DLAA) : 0u; }
/// FSR 4's two, the same way (fsr4_ok: fsr4_why() == FSR_OK)
inline unsigned fsr4_bits(bool fsr4_ok) { return fsr4_ok ? bit(FSR4) | bit(FSR4_AA) : 0u; }
/// Intel XeSS's two, the same way (xess_ok: xess_why() == XESS_OK)
inline unsigned xess_bits(bool xess_ok) { return xess_ok ? bit(XESS) | bit(XESS_AA) : 0u; }
inline bool is_dlss(int upscaler) { return upscaler == DLSS || upscaler == DLAA; }
// NR's inputs are validated for DLSS/DLAA and the shared FSR paths. XeSS is excluded until validated.
inline bool supports_nr(int upscaler) { return is_dlss(upscaler) || upscaler == FSR3 || upscaler == FSR4 || upscaler == FSR4_AA; }
inline bool is_fsr4(int upscaler) { return upscaler == FSR4 || upscaler == FSR4_AA; }
inline bool is_xess(int upscaler) { return upscaler == XESS || upscaler == XESS_AA; }
/// The engines that take the RGBA16F scene (vk_temporal.cpp temporal_scene_format):
/// those the frame chain gives linear light in HDR: DLSS / DLAA, FSR 4 / its native AA, XeSS / its Native AA and FSR 3.1 on the
/// shared chain. FSR 3.1's legacy own-input route is not a chain mode; the game's network and Off are separate paths.
inline bool takes_rgba16f_scene(int upscaler) { return is_dlss(upscaler) || is_fsr4(upscaler) || is_xess(upscaler) || upscaler == FSR3; }
/// The 3D drawn at full size, the upscaler anti-aliasing alone (DLAA, FSR 4's native AA, XeSS's Native AA): the Render
/// resolution row does not apply
inline bool full_scale(int upscaler) { return upscaler == DLAA || upscaler == FSR4_AA || upscaler == XESS_AA; }
/// FSR 3.1 and FSR 4 scale from a smaller 3D at the shares DLSS's modes use: Quality 1.5x (67%), Balanced 1.7x (58%),
/// Performance 2x (50%) and Ultra Performance 3x (33%) per axis, AMD's own ratios too. Intel XeSS takes the same stops: each
/// runs under the XeSS preset whose range holds it (xess_rules.h preset_for: its presets take any size from their ratio, 1.3x
/// to 3x, up to the output)
inline bool scales_by_mode(int upscaler) { return upscaler == DLSS || upscaler == FSR3 || upscaler == FSR4 || upscaler == XESS; }

/// opts.resolution: 0 Auto (the game's dynamic resolution), else a share of the output in percent. 1 to 4 are the values from
/// before (100, 75, 67, 50: saved options keep their meaning); 5 and 6 came with DLSS's Balanced and Ultra Performance. Each
/// is a twelfth of the output (vk_menu.cpp twelfths): 8/12, 7/12, 6/12 and 4/12 are DLSS's own ratios. 7 to 9
/// came with the render-resolution slider (kSlider): 5/12, 10/12 and 11/12
constexpr int kPercent[] = {0, 100, 75, 67, 50, 58, 33, 42, 83, 92};
constexpr int kValues = sizeof kPercent / sizeof kPercent[0];
inline int percent(int v) { return v > 0 && v < kValues ? kPercent[v] : 0; }

/// The steps the Render resolution row takes, best first after Auto. DLSS: its Quality, Balanced, Performance and Ultra
/// Performance; Auto too, since DLSS follows the game's dynamic size (vk_dlss.cpp makes its feature again when the size
/// leaves the mode's range; FSR 4's context takes any size up to the output). DLAA, FSR 4's native AA: none (the 3D is drawn at
/// full size)
/// Off: the game's and 33% (no network to have one for each share: any size is stretched the same way), Auto too (the game's
/// dynamic size, stretched as it comes)
/// FSR 3.1 (no Native of its own, so not on the slider): Auto, 100 % (FSR 3.1's native AA: it takes any size up to the
/// output), then the slider's stops, 92 % down to 33 % (players asked for sharper than Quality without going to full size)
constexpr int kGameSteps[] = {0, 1, 2, 3, 4};
constexpr int kDlssSteps[] = {0, 3, 5, 4, 6};
constexpr int kFsr3Steps[] = {0, 1, 9, 8, 2, 3, 5, 4, 6};
constexpr int kOffSteps[] = {0, 1, 2, 3, 4, 6};
inline const int* steps(int upscaler, int& n) {
    if (upscaler == FSR3) return n = sizeof kFsr3Steps / sizeof kFsr3Steps[0], kFsr3Steps;
    if (scales_by_mode(upscaler)) return n = sizeof kDlssSteps / sizeof kDlssSteps[0], kDlssSteps;
    if (upscaler == OFF) return n = sizeof kOffSteps / sizeof kOffSteps[0], kOffSteps;
    return n = sizeof kGameSteps / sizeof kGameSteps[0], kGameSteps;
}

/// DLSS's name for a Render resolution value: nullptr for Auto, or a share that is not one of its modes
inline const char* dlss_mode_name(int v) {
    switch (percent(v)) {
    case 67: return "Quality";
    case 58: return "Balanced";
    case 50: return "Performance";
    case 33: return "Ultra Performance";
    default: return nullptr;
    }
}

/// Intel XeSS's mode for a Render resolution value: the preset whose range of render sizes holds it (gpu/vk/xess_rules.h
/// preset_for, which tests/test_xess_rules.py checks this against: since XeSS 1.3 each preset takes any size from its own
/// ratio up to the output, so 92% and 83% run under Ultra Quality Plus (1.3x), 75% and 67% Ultra Quality (1.5x), 58% and 50%
/// Balanced (2x: 7/12 is past Quality's 1.7x), 33% Ultra Performance (3x)). nullptr for Auto, or a share no stop has
inline const char* xess_mode_name(int v) {
    switch (percent(v)) {
    case 92: case 83: return "Ultra Quality Plus";
    case 75: case 67: return "Ultra Quality";
    case 58: case 50: return "Balanced";
    case 42: case 33: return "Ultra Performance";
    default: return nullptr;
    }
}

/// The Render resolution row's next value from v (dir +1 Right, -1 Left), wrapping. A value that is not one of the upscaler's
/// steps (one saved with another upscaler) moves to its neighbour by size. DLAA, FSR 4's native AA: v, unchanged
inline int step(int upscaler, int v, int dir) {
    if (full_scale(upscaler)) return v;
    int n = 0;
    const int* s = steps(upscaler, n);
    for (int i = 0; i < n; i++)
        if (s[i] == v) return s[(i + (dir > 0 ? 1 : n - 1)) % n];
    // (not a step: where it would sit, Auto first and then larger shares first)
    const int p = percent(v);
    int pos = 1;
    while (pos < n && percent(s[pos]) > p) pos++;
    return dir > 0 ? s[pos % n] : s[pos - 1];
}

/// v as one of the upscaler's steps: itself when it is one, else the step nearest in size (the larger on a tie). Auto stays
/// Auto. DLAA, FSR 4's native AA: v, unchanged (its row does not apply; v comes back with the next upscaler)
inline int snap(int upscaler, int v) {
    if (full_scale(upscaler) || percent(v) == 0) return percent(v) == 0 ? 0 : v;
    int n = 0;
    const int* s = steps(upscaler, n);
    int best = v, best_d = 1000;
    for (int i = 0; i < n; i++) {
        if (s[i] == v) return v;
        if (!percent(s[i])) continue;
        const int d = percent(s[i]) > percent(v) ? percent(s[i]) - percent(v) : percent(v) - percent(s[i]);
        if (d < best_d || (d == best_d && percent(s[i]) > percent(best))) best = s[i], best_d = d;
    }
    return best;
}

// ---- Native under its engine. The menu's Upscaler row chooses the engine (the game's own, NVIDIA DLSS,
// AMD FSR 3.1, AMD FSR 4, or Off: none); DLAA is DLSS's Native and FSR 4's native AA FSR 4's, the Render resolution row's first step after
// Auto where the engine has one: Auto, Native, then the engine's modes. The saved values keep their meaning (opts.dlss 2 is
// still DLAA, 5 FSR 4's native AA); Native leaves opts.resolution as it was, for when a mode comes back.
/// The engine of an Upscaler value: DLAA is DLSS's, FSR 4's native AA FSR 4's, XeSS's Native AA XeSS's
inline int engine(int upscaler) {
    return upscaler == DLAA ? DLSS : upscaler == FSR4_AA ? FSR4 : upscaler == XESS_AA ? XESS : upscaler;
}
/// The vendor's upscaler an Upscaler value runs, for what names it (the About page's trademark line: LsRendererStatus.upscaler,
/// vk_api.h's HOS_UPSCALER_*, the same numbers): NVIDIA DLSS (DLAA too), AMD FSR (3.1 and 4), Intel XeSS,
/// or none (the game's own network, Off, a value out of range)
enum { FAMILY_NONE = 0, FAMILY_DLSS = 1, FAMILY_FSR = 2, FAMILY_XESS = 3 };
inline int family(int upscaler) {
    switch (engine(upscaler)) {
    case DLSS: return FAMILY_DLSS;
    case FSR3:
    case FSR4: return FAMILY_FSR;
    case XESS: return FAMILY_XESS;
    default: return FAMILY_NONE;
    }
}
/// An engine's Native (its anti-aliasing at full size), or -1 where it has none (the game's own, FSR 3.1)
inline int native_of(int engine) { return engine == DLSS ? DLAA : engine == FSR4 ? FSR4_AA : engine == XESS ? XESS_AA : -1; }

/// The render-resolution slider of the engines with a Native (DLSS, FSR 4, XeSS), as a PC game's render
/// scale: the twelfths from 11/12 down to 4/12 that DLSS takes, after Auto and Native. DLSS's modes fall on it (Quality 8/12,
/// Balanced 7/12, Performance 6/12, Ultra Performance 4/12); 11/12 to 9/12 are scales between Native and Quality, which DLSS
/// takes in its Quality mode (vk_dlss.cpp prepare: that mode's range is 50-100 %). Not 5/12 (42 %): no DLSS mode takes it
/// (Ultra Performance's range is 33 % alone; in game 2026-11-10, "no DLSS mode takes the render size 2134x900 for 5120x2160")
constexpr int kSlider[] = {9, 8, 2, 3, 5, 4, 6};   // (92, 83, 75, 67, 58, 50, 33 %)
constexpr int kSliderN = sizeof kSlider / sizeof kSlider[0];
/// v as one of the slider's stops: itself, or the nearest by size (100 % is the nearest stop below Native, 92 %). Auto stays
inline int slider_snap(int v) {
    if (!percent(v)) return 0;
    int best = kSlider[0], best_d = 1000;
    for (int s : kSlider) {
        const int d = percent(s) > percent(v) ? percent(s) - percent(v) : percent(v) - percent(s);
        if (d < best_d) best = s, best_d = d;
    }
    return best;
}
/// The active Render resolution (also used when choosing a quality preset): the nearest supported step. Changing engines
/// must not save this over the player's choice, so a scale missing on another engine comes back on return.
inline int snap_render(int upscaler, int v) { return native_of(engine(upscaler)) >= 0 ? slider_snap(v) : snap(upscaler, v); }

/// The Render resolution row has nothing to choose only for a full-size upscaler whose engine has no Native step (none now:
/// DLAA and FSR 4's native AA are their engines' Native)
inline bool render_fixed(int upscaler) { return full_scale(upscaler) && native_of(engine(upscaler)) < 0; }

/// The twelfth of the output a share is given to the game as (every twelfth asked came out exact at the three outputs:
/// 2048x1152 at 0.58 drew 1195x672, so 0.67 draws 8/12, 2560x1440 at 3840x2160), 1 to 12
inline int twelfths(float scale) { return std::min(std::max((int)(scale * 12.0f + 0.5f), 1), 12); }
/// The size the game draws the 3D at for a share of an output of ow x oh: its twelfth, the width rounded up
inline void share_size(uint32_t ow, uint32_t oh, float scale, uint32_t& w, uint32_t& h) {
    const uint32_t k = (uint32_t)twelfths(scale);
    w = (ow * k + 11) / 12, h = oh * k / 12;
}
/// The size the 3D is drawn at for Render resolution value v under upscaler, at an output of ow x oh: the value snapped to
/// the upscaler's steps (snap_render), the full size under a full-scale one (DLAA, FSR 4's and XeSS's native AA). False and
/// 0x0 at Auto, whose size the game's dynamic resolution picks as it runs
inline bool render_size(int upscaler, int v, uint32_t ow, uint32_t oh, uint32_t& w, uint32_t& h) {
    const int p = full_scale(upscaler) ? 100 : percent(snap_render(upscaler, v));
    if (!p) return w = h = 0, false;
    share_size(ow, oh, (float)p / 100.0f, w, h);
    return true;
}

/// The texture LOD bias the upscalers add to the game's world materials (the samplers it biases below 0: -0.5 everywhere, for
/// its network's 3/4 share, about log2(0.75)). share: the Render resolution's in 1/10000 of the output, 0 at Auto (the
/// game's dynamic size, 3/4 of the output in play). offset: the extra step below (-1 by default, RX_VK_DLSS_LOD_OFFSET).
///  - DLSS, DLAA, FSR 3.1, FSR 4 and FSR 4's native AA: NVIDIA's guide (DLSS Programming Guide 3.5) and AMD's FSR 3.1 / FSR 4
///    specification both ask for the game's bias at native size + log2(render / output) - 1.0, so the temporal upscaler gets
///    the texture detail of the output's size and a little more, which it resolves over its frames. The game's materials are
///    tuned to -0.5 at 3/4, about 0 at native size, so on top of its -0.5 that is log2(share / 0.75) + offset, offset -1 by
///    default (RX_VK_DLSS_LOD_OFFSET): Quality (67 %) -1.17, Performance -1.58, Native AA / 100 % -0.58, Auto -1. Without the
///    -1 the upscaler was given the render size's own texture detail (Quality -0.17, Native AA and Auto nothing)
///  - XeSS: log2(share / 0.75) below 75 % (the mips the output's size wants), 0 at Auto and above. XeSS's guide asks for
///    log2(render / output) on top of the game's bias at native size, the same here: the game's -0.5 at 3/4
///  - the game's own, Off and XeSS's native AA: 0
inline float upscale_lod_bias_for(int upscaler, int share, float offset) {
    if (is_dlss(upscaler) || is_fsr4(upscaler) || upscaler == FSR3 || upscaler == SGSR2) {
        const float r = full_scale(upscaler) ? 1.0f : share > 0 ? (float)share / 10000.0f : 0.75f;
        return std::min(0.0f, std::log2(r / 0.75f) + offset);
    }
    if (!scales_by_mode(upscaler) || share <= 0) return 0.0f;
    return std::min(0.0f, std::log2((float)share / 7500.0f));
}

/// The FSR 4 model row (opts.fsr4_model, saved as fsr4_model): 0 Auto (AMD's own pick for this GPU), 1 Lite (the faster
/// INT8 network, ffxProvider_FSR4Lite_Int8); it has nothing to choose while the Upscaler is not FSR 4
enum { FSR4_MODEL_AUTO = 0, FSR4_MODEL_LITE = 1, kFsr4Models = 2 };
inline bool fsr4_model_fixed(int upscaler) { return !is_fsr4(upscaler); }

/// The DLSS model row (opts.dlss_model, saved as dlss_model): which of NVIDIA's networks DLSS and DLAA draw with, by its
/// preset (NVSDK_NGX_DLSS_Hint_Render_Preset_*). 0 the transformer, preset K (the default here, the one tested), or on a
/// card with less than 7 GB of video memory the CNN, preset E (cnn_for_vram); 1 the second generation transformer, preset M
/// (NVIDIA's own pick for Performance); 2 the same generation as tuned for Ultra Performance, preset L; 3 NVIDIA's default,
/// preset 0 (the runtime picks per mode, and a runtime update can change it)
enum { MODEL_K = 0, MODEL_M = 1, MODEL_L = 2, MODEL_DEFAULT = 3, MODEL_E = 4, MODEL_F = 5, kModels = 6 };
/// Preset E, NVIDIA's last CNN model (vk_dlss.cpp checks the number against the SDK's)
constexpr unsigned kPresetE = 5;
/// The K row draws with preset E on a card with less than 7 GB of video memory (vram: device_vram_bytes(), 0 when not known:
/// K), the same rule for DLSS (vk_dlss.cpp wanted_preset) and the row's text: less video memory and GPU time than K (an RTX
/// 3050 6 GB at Performance, 1080p: 1.55 ms less GPU time and 27 MB less of NGX's memory, the same picture)
inline bool cnn_for_vram(int model, uint64_t vram) { return model == MODEL_K && vram && vram < (7ull << 30); }
inline unsigned model_preset(int model, uint64_t vram = 0) {
    if (cnn_for_vram(model, vram)) return kPresetE;
    switch (model) {
    case MODEL_M: return 13;
    case MODEL_L: return 12;
    case MODEL_DEFAULT: return 0;
    case MODEL_E: return 5;
    case MODEL_F: return 6;
    default: return 11;   // (K, also for a value past the row)
    }
}
/// The preset DLSS is asked for: RX_VK_DLSS_PRESET over the row (env: its value, or nullptr), a letter (A = 1 ... Z = 26,
/// either case) or 0 for NVIDIA's default; anything else leaves the row's (vram: as model_preset's)
inline bool preset_env(const char* env) {
    return env && ((*env >= 'A' && *env <= 'Z') || (*env >= 'a' && *env <= 'z') || (env[0] == '0' && !env[1]));
}
inline unsigned dlss_preset(int model, const char* env, uint64_t vram = 0) {
    if (!preset_env(env)) return model_preset(model, vram);
    if (*env == '0') return 0;
    return (unsigned)(*env >= 'a' ? *env - 'a' + 1 : *env - 'A' + 1);
}
/// A preset's letter for the log ('A' + preset - 1), or '0' for NVIDIA's default
inline char preset_letter(unsigned preset) { return preset ? (char)('A' + preset - 1) : '0'; }

/// Rows with nothing else to choose here (their value locked): the Upscaler where only the game's own runs (available:
/// one bit per upscaler that runs, the menu's upscalers_available(); the mask always has Off too, so it is never fixed
/// there), the DLSS model while DLSS and DLAA are not drawing
inline bool upscaler_fixed(unsigned available) { return (available & ~bit(GAME)) == 0; }
/// The DLSS model row: nothing to choose while DLSS and DLAA are not drawing (env_set: RX_VK_DLSS_PRESET names a preset, which wins over the row for this run)
inline bool model_fixed(int upscaler, bool env_set) { return !is_dlss(upscaler) || env_set; }
/// (claysong) The DLAA before the bloom row (opts.dlss_pre_bloom): changeable with DLAA alone: in DLSS's other modes the scene, the bloom and the tone map are drawn smaller than
/// the output DLSS draws, so its picture cannot go back into the scene (vk_temporal.cpp temporal_pre_bloom)
inline bool pre_bloom_fixed(int upscaler) { return upscaler != DLAA; }
/// The Window scaling filter does something only when the window's size is not the game's picture's (the Output resolution);
/// a size not known yet (0) counts as different
inline bool filter_needed(unsigned picture_w, unsigned picture_h, unsigned window_w, unsigned window_h) {
    return !picture_w || !window_w || picture_w != window_w || picture_h != window_h;
}

} // namespace mkwvk::upscaler_rows
