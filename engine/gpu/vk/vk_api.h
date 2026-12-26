/* The Vulkan back end (longshot_vk.dll, longshot_vk.so on Linux) and the game executable: what each gives the other.

   The executable records the game's NVN command buffers (host/nvn_native.c) and calls a renderer through the rx_*
   functions (gpu/render/rx_nvn.h). host/rx_backend.c loads it, the only renderer, hands it the host functions below
   and routes the rx_* calls to the table it returns (without it they go to stand-ins that draw nothing). The DLL
   carries Eden's shader recompiler (gpu/vk/eden, SPIR-V back end) and sirit. */
#pragma once

#include <stdint.h>

#include "../render/rx_nvn.h"   /* (the NVN objects and command records: C) */

#ifdef __cplusplus
extern "C" {
#endif

/* (claysong) what MkwVkHost.take_key_press gives: a press of the window's own keyboard, or one the control bridge sent
   (host/control.c's key command). A bridge press is the game's whatever has the desktop's focus: a windowed test run
   is seldom focused; a real press counts only while the game's window has the focus. */
enum { MKW_VK_KEY_PRESS_OWN = 1, MKW_VK_KEY_PRESS_BRIDGE = 2 };
static inline int mkw_vk_key_press_counts(int taken, int focused) {
    return taken == MKW_VK_KEY_PRESS_BRIDGE || (taken != 0 && focused);
}

#ifdef __cplusplus
#endif

#define MKWVK_API_VERSION 91   /* (91, host_symbol on MkwVkHost: the host's functions by name, no dlsym across libraries) (90, nvn_pool_destroyed on MkwVkRenderer: unback placed DMA-BUFs when NVN pool is finalized) (89, game_settings and game_settings_at_start last on MkwVkHost: the settings before mkwvk_init reads any) (88, cursor last on MkwVkHost: UI's cursor shapes, the system cursor over what is under the pointer) (87, frame_samples last on MkwVkRenderer: claysong/stats history's raw frames, on the host's clock) (86, shot_full last on MkwVkRenderer: a mod's gfx.screenshot at the picture's own size) (85, builder_bug_report last on MkwVkHost: the Bug report is the builder's) (84, #2434: main_thread_times' [3], the acquire phase's CPU time) (83, #2434 area 2: no game_options_load, _key, _value or _has: the renderer reads the settings from the snapshots settings_apply hands it, valid for the run, and writes none back; game_language last on MkwVkHost: the language the game plays in, as the host chose it) (82: the old menu's members gone from MkwVkHost: tex_layout, guest_alloc, gyro_status, nfc_dir, reset_binding, rebind_control, binding_is_default, game_settings_generation, game_setting_text, game_setting_hint) (81, #2434: main's keyboard_counts (#152) and turf_actor_position (#2772) last on MkwVkHost, turf_stats last on MkwVkRenderer) (80, #2434: builder_perf_send, builder_save_download, builder_open, once broker_*: the names alone) (79, #2434: frame_stats, last: the FPS counter is the system mod fps-counter, on claysong/stats) (78, #2434: startup_view: the game side draws the start-up screen) (77, #2434: no setting, setting_set or renderer_setting_*: the game's settings own every row) (45: Windows Vulkan loader resolver; 46: romfs_read; 47: no romfs_dir; 48: game_menu_rows; 49: the game side's
                                  settings, options lines, Debug actions and post-process passes in its place; 50: the Mods
                                  tab's snapshot; 51: the sandbox broker's members; 52: the mods' UI, ui_snapshot and ui_post,
                                  after the mods_* and cheat_* members; 53: GameSettingRow's default_value; 54: texture packs,
                                  the game side's game_texture_replacement*; 55: the mods' screen effects' reports and the
                                  world layer, game_post_report and game_world_draws; 56: the world layer's models,
                                  game_world_models; 57: the Insert menu's settings as declarations, MkwVkRenderer's
                                  renderer_setting_*; 58: output effects,
                                  GamePass's step/steps/hdr/out and GAME_PASS_OUTPUT_FX at GAME_PASS_PRESENT; 59: the world
                                  drawn for them, GamePass.when and GAME_FILL_WORLD_DRAWN; 60: no CRT or colour-vision
                                  pass kinds (output effects of their mods'), GamePass without params; 61: an output
                                  effect's before/after line, GamePass.split; 62: GAME_OUT_RGBA32F and GamePass.hdr 2,
                                  nits in full floats; 63: the Insert menu's own drawing gone: mod_keys and mods_state
                                  in the Mods tab's seven members' place, no game_cheat_action; 64: the UI's draw list, ui_present,
                                  ui_theme and ui_font; 65: engine_text; 66: UI's input method and clipboard,
                                  text_compose, text_area and clipboard_put; 67: renderer_setting_states, a page's
                                  rows in one call, last; 68: the old mods' UI gone, no ui_snapshot or ui_post; 69: control_state, what
                                  is up for the control bridge's status, last; 70: the settings declarations' texts as
                                  keys and values, MKWVK_TEXT_SEP; 71: the game's settings as a typed snapshot,
                                  settings_apply, and what the renderer alone knows, capabilities and renderer_status,
                                  last: game/settings_abi.h, game/settings_caps.h; 72: the mods' program hooks,
                                  game_program_hooks and game_programs_seen, last, GamePass.program and
                                  GAME_PASS_AFTER_DRAW: game/game.h; 73: scene_rgba16f, last, the scene buffer as
                                  the host picks it, the program hooks' CURVE in FRAGMENT's place, GAME_HOOK_HISTORY
                                  with GameProgramHook's history_* fields after the CONSTANT ones, and wide_sides in
                                  wide_menus' place, the menu sides and worldDrawn told by the game side; 74: the game's
                                  actions typed, renderer_action, and a mod's screen effects listed, renderer_effects, last:
                                  game/settings_caps.h's LsRendererAction and LsEffectStatus; 75: no option: the host
                                  reads its settings from the game's snapshot and the renderer's state from its status; 76: output_preview,
                                  last, the Output resolution's preview driven by the game, and the menu's close held
                                  for the game's question: LS_ACTION_HOLD_CLOSE, LS_ACTION_CLOSE, close_asked) */

enum { OUTPUT_TRIAL_EXPIRED, OUTPUT_TRIAL_PREPARING, OUTPUT_TRIAL_READY, OUTPUT_TRIAL_ACTIVE, OUTPUT_TRIAL_SHOWN };
enum { HOS_MONITOR_CURRENT = 1, HOS_MONITOR_PRIMARY = 2 };
/* (version 73) ultrawide's menu sides at a present (MkwVkHost.wide_sides; game/game.h's GameWideSides) */
typedef struct MkwVkWideSides {
    float x0;        /* the middle 16:9's left edge, a share of the width; 0 with no sides */
    int32_t side;    /* 0 no sides, 1 out of focus, 2 black */
    int32_t possible;/* 1 when the sides may show: the scale pass kept ready */
    int32_t world;   /* 1 when the frame drew the game's world (the output effects' worldDrawn and when) */
} MkwVkWideSides;
/* (version 42) what an input recording does now (MkwVkHost.input_status; host/input_movie.h's HosInputMovieStatus) */
typedef struct MkwVkInputStatus {
    int mode;   /* 0 nothing, 1 recording, 2 playing */
    int started, held, diverged;
    uint32_t frame, end, hero_apart, syncs;
    float largest;   /* metres: Hero's largest correction */
    char path[512];  /* the file recorded or played; with nothing, the last recording made ("" none) */
    char why[128];   /* why the last playback was given up before its start ("" none) */
} MkwVkInputStatus;
typedef struct MkwVkMonitor {
    char id[512];             /* opaque persistent preference; never a runtime handle or list index */
    char name[256];           /* UTF-8 label, may collide: the UI also shows dimensions */
    int width, height;        /* desktop pixels, not DPI-scaled window coordinates */
    int flags;                /* HOS_MONITOR_* */
} MkwVkMonitor;
#include "../../game/game.h"   /* (GameSettingRow, GamePassList, LsSettings: the game's side of the line) */
/* (claysong) NVIDIA DLSS's camera jitter (host/rx_backend.c, gpu/vk/vk_dlss.cpp): the scene's width and height while DLSS
   draws, 0 when there is to be no jitter, and the jitter sequence's length (vk_replay.cpp jitter_option) */
enum { HOS_OPT_DLSS_JITTER_W = 24, HOS_OPT_DLSS_JITTER_H, HOS_OPT_DLSS_JITTER_PHASES };
/* (claysong) the host's notices to the renderer, rx_option_set(id, value) (MkwVkRenderer.option_set; no setting is
   answered or set by number, the game owns them): HOS_OPT_BACKGROUND_PAUSED, the game held by Pause in background goes
   on, so the present after it ends no frame (host/background_pause.c, gpu/vk/vk_fps.cpp); HOS_OPT_VIBRATION_STATUS,
   what plays the controller used last, written back each poll (host/pad_sdl.c): its kind times 16 plus what it says
   (host/vibration.h's VIB_PAD_*, VIB_SAY_*), which Test vibration's cell and help read; HOS_OPT_RESHADE_SPLIT, the ReShade preset's before/after line, the value
   ten-thousandths of the width from the left (0 to 10000; -1 none), for claysong/gfx's gfx.setReShadeSplit
   (reshade::set_split) */
enum { HOS_OPT_BACKGROUND_PAUSED = 171, HOS_OPT_VIBRATION_STATUS = 64,
       HOS_OPT_RESHADE_SPLIT = 3996 };
/* (claysong) LsRendererStatus.render_state, the renderer's state now, for claysong/gfx's gfx.renderer(): an HDR10
   swapchain (the Insert menu's HDR presenting), the game's own HDR10 picture presented (Native HDR: present_native_pq),
   the Insert menu open */
enum { HOS_RENDER_HDR = 1, HOS_RENDER_NATIVE_HDR = 2, HOS_RENDER_MENU_OPEN = 4 };
/* (claysong) LsRendererStatus.upscaler, the vendor's upscaler that runs now (DLAA is DLSS's, FSR 3.1 and FSR 4 are FSR;
   the game's own network and Off are NONE), for claysong/settings-host's state().upscaler: the About page's trademark line */
enum { HOS_UPSCALER_NONE = 0, HOS_UPSCALER_DLSS = 1, HOS_UPSCALER_FSR = 2, HOS_UPSCALER_XESS = 3 };

/* (claysong) the controls' names (host/nn_hid.c, host/pad_sdl.c, the pad_ and key_ lines of longshot_options.ini):
   the Switch's buttons in nn::hid's bit order, and a gamepad's inputs by position (the bottom face button first:
   A on an Xbox pad, cross on a DualSense). Keep the saved position values when adding inputs. */
enum { HOS_SW_A, HOS_SW_B, HOS_SW_X, HOS_SW_Y, HOS_SW_LS, HOS_SW_RS, HOS_SW_L, HOS_SW_R, HOS_SW_ZL, HOS_SW_ZR,
       HOS_SW_PLUS, HOS_SW_MINUS, HOS_SW_LEFT, HOS_SW_UP, HOS_SW_RIGHT, HOS_SW_DOWN, HOS_SW_N };
enum { HOS_PAD_SOUTH, HOS_PAD_EAST, HOS_PAD_WEST, HOS_PAD_NORTH, HOS_PAD_BACK, HOS_PAD_GUIDE, HOS_PAD_START,
       HOS_PAD_LSTICK, HOS_PAD_RSTICK, HOS_PAD_LSHOULDER, HOS_PAD_RSHOULDER, HOS_PAD_UP, HOS_PAD_DOWN, HOS_PAD_LEFT,
       HOS_PAD_RIGHT, HOS_PAD_LTRIGGER, HOS_PAD_RTRIGGER, HOS_PAD_RPADDLE1, HOS_PAD_LPADDLE1,
       HOS_PAD_RPADDLE2, HOS_PAD_LPADDLE2, HOS_PAD_N };
/* (claysong) the inputs that have prompt artwork (host/prompts.c, builder/crates/build-assets/src/prompts's PADS): the prompt font's code
   points go by this count, so the paddles past it show their Switch button's default icon */
enum { HOS_PAD_ART_N = HOS_PAD_RTRIGGER + 1 };
/* (claysong) a DualShock 4's or DualSense's touchpad click, which opens the Insert menu as F1 does (host/pad_sdl.c,
   gpu/vk/vk_menu.cpp): its own bit past HOS_PAD_N, so it is not one of the inputs the Controls page binds */
enum { HOS_PAD_TOUCHPAD = 31 };
/* HOS_BIND_SPRINT_AUTO gets/sets the packed provenance of Sprint's automatic bindings (button and slot unused).
   HOS_BIND_SPRINT_BEGIN starts a layout update, finished by HOS_BIND_SPRINT_ON setting Sprint to 1 or 0.
   HOS_BIND_SPRINT_TOGGLE publishes the Controls page's toggle mode. Input reads these values and bindings together
   (button and slot unused). */
enum { HOS_BIND_PAD, HOS_BIND_KEY, HOS_BIND_SPRINT_AUTO, HOS_BIND_SPRINT_ON, HOS_BIND_SPRINT_BEGIN, HOS_BIND_SPRINT_TOGGLE };
enum { HOS_SPRINT_AUTO_KEY = 1, HOS_SPRINT_AUTO_B = 2, HOS_SPRINT_AUTO_PAD = 4, HOS_SPRINT_AUTO_LS_SHIFT = 3 };
/* host/nn_hid.c hos_rebind_control's approved flags (the controls' rebinds, game/crates/host-sys bindings.rs), above
   every row's bit: a rebind applies only if the conflicting rows match approved; on a conflict it returns 0 and reports a
   bit per affected HOS_KEY_* or HOS_SW_* row. HOS_REBIND_PROBE: only report the conflicts (1 none, 0 some), change
   nothing. HOS_REBIND_SWAP: each conflicting row gets the slot's old input where it had the new one (cleared when the
   slot had none). HOS_REBIND_ONE_KEY: a key binds that slot alone, else slot 0 with the second key cleared, as the
   Controls grid's one key cell */
#define HOS_REBIND_ONE_KEY (UINT64_C(1) << 61)
#define HOS_REBIND_PROBE (UINT64_C(1) << 62)
#define HOS_REBIND_SWAP (UINT64_C(1) << 63)
/* (claysong) the controller faces of the button prompts (host/prompts.c): the Switch, then builder/crates/build-assets/src/prompts/faces.rs FACES' order,
   then the keyboard's (builder/crates/build-assets/src/prompts/keys.rs: the keys bound, not the pad inputs); the Button prompts row's value is one more (0
   Auto) */
enum { HOS_PROMPT_SWITCH, HOS_PROMPT_XBOX, HOS_PROMPT_PS4, HOS_PROMPT_PS5, HOS_PROMPT_STEAMDECK, HOS_PROMPT_KEYBOARD, HOS_PROMPT_N };
/* (claysong) what of the button prompts follows a new face or new controls at once (MkwVkHost.prompts_live, a bit each):
   the textures (the clayflute's notes, the Talk ring's letters, the System page's controller), the layouts (the Talk ring's
   places, the clayflute hint's spacing), the icons in texts; the rest at the next start */
enum { HOS_PROMPTS_LIVE_TEXTURES = 1, HOS_PROMPTS_LIVE_LAYOUTS = 2, HOS_PROMPTS_LIVE_TEXTS = 4, HOS_PROMPTS_LIVE_ALL = 7 };
/* after the Switch's buttons: the left stick's and the camera's directions, keys only (HOS_BIND_KEY), and Walk (while its
   key is held, the movement keys tilt the left stick less: host/nn_hid.c walk_held). The clayflute's five note controls
   take a gamepad input too, and share it: a note's key can be some other control's key at once, host/nn_hid.c has_pad.
   The HUD shortcut (keys and gamepad inputs, its own: host/nn_hid.c hud_pad_mask). Then Sprint, keys and gamepad inputs,
   which sets the game's dash input in Hero's flags (game/mods/sprint-walk: the game's run after a roll) */
enum { HOS_KEY_MOVE_UP = HOS_SW_N, HOS_KEY_MOVE_DOWN, HOS_KEY_MOVE_LEFT, HOS_KEY_MOVE_RIGHT, HOS_KEY_CAM_UP,
       HOS_KEY_CAM_DOWN, HOS_KEY_CAM_LEFT, HOS_KEY_CAM_RIGHT, HOS_KEY_OC_NOTE_L, HOS_KEY_OC_NOTE_R,
       HOS_KEY_OC_NOTE_A, HOS_KEY_OC_NOTE_Y, HOS_KEY_OC_NOTE_X, HOS_KEY_WALK, HOS_KEY_TOGGLE_HUD, HOS_KEY_SPRINT, HOS_KEY_N };

/* (claysong) the mouse over the window while it is free (not captured): the Insert menu's (host/display.c,
   host/posix/display_sdl.c). x and y: the cursor in the window's pixels, of a window width x height pixels (the
   swapchain's, as a rule); held: the buttons down now, pressed: those pressed since the last read (1 left, 2 right,
   4 middle); wheel: the wheel's notches since then, away from the player positive */
enum { HOS_MOUSE_LEFT = 1, HOS_MOUSE_RIGHT = 2, HOS_MOUSE_MIDDLE = 4 };
typedef struct MkwVkPointer {
    int32_t x, y, width, height;
    uint32_t held, pressed;
    int32_t wheel;
} MkwVkPointer;


/* (claysong, version 22) typed text for the Insert menu's text fields (MkwVkHost.take_text, host/rx_backend.c): a character
   comes as its Unicode code point, an editing key as HOS_TEXT_KEY | its Windows key code (VK_LEFT, VK_RIGHT, VK_HOME, VK_END,
   VK_BACK, VK_DELETE, VK_RETURN, VK_ESCAPE). The focus take_text is given: none, a field has the keyboard, or that and a paste
   asked (the clipboard's first line comes as typed) */
enum { HOS_TEXT_KEY = 0x40000000 };
enum { HOS_TEXT_OFF, HOS_TEXT_ON, HOS_TEXT_PASTE };

/* what the executable gives the back end */
typedef struct MkwVkHost {
    uint32_t version;   /* MKWVK_API_VERSION */
    void (*log)(const char *line);
    /* guest memory: the window, and GPU addresses (pools, below 1 TB the guest address itself) */
    uint8_t *(*guest_base)(void);
    uint64_t (*guest_size)(void);
    uint8_t *(*gpu_ptr)(uint64_t gpu, uint64_t *avail);
    uint64_t (*gpu_guest)(uint64_t gpu);
    int (*gpu_read)(uint64_t gpu, void *dst, uint64_t n);
    int (*gpu_write)(uint64_t gpu, const void *src, uint64_t n);
    /* guest pages written since the last call (the soft write watch): count, page numbers in *pages (freed with
       free_pages) */
    int64_t (*collect_written)(uint32_t **pages);
    void (*free_pages)(uint32_t *pages);
    void (*mark_written)(const void *p, uint64_t n);
    /* clocks: the guest tick (31.25 MHz from the start), host ns */
    uint64_t (*ticks)(void);
    int64_t (*now_ns)(void);
    /* NVN texture layouts (nvn_tex.c) */
    uint64_t (*tex_level_offset)(const nvn_texdesc *d, unsigned level);
    int (*fmt_bpb)(int format, int *bw, int *bh);
    void (*tex_level_tiles)(const nvn_texdesc *d, unsigned level, unsigned *tile_h, unsigned *tile_d);
    uint32_t (*tex_linear_stride)(const nvn_texdesc *d);
    int (*depth_minus_w)(void);
    /* the memory pools ({guest start, size} each; returns the count, at most max) and a number that changes with
       them (host/nvdrv.c) */
    int (*gpu_pools)(uint64_t (*out)[2], int max);
    uint32_t (*maps_generation)(void);
    /* a number that changes with every mapping of NVN's virtual pools' pages (MapVirtual: sparse textures) */
    uint32_t (*vmap_generation)(void);
    /* the logical processors kept from the game's threads, for the replay thread (0: none) */
    uint64_t (*reserved_cpus)(void);
    /// The soft write watch's marks within [ranges[i][0], ranges[i][1]) only, read and cleared (free with free_pages)
    int64_t (*collect_written_in)(const uint64_t (*ranges)[2], int n, uint32_t **pages);
    /// (debugging) CPU writes to [guest, guest + size) logged with the writer's guest call stack (a page watch)
    void (*watch_guest_writes)(uint64_t guest, uint64_t size);
    /* (claysong) the gamepads' inputs held now (1 << HOS_PAD_*), whatever they are bound to: the Insert menu's
       (host/nn_hid.c) */
    uint32_t (*pad_raw)(void);
    /* (claysong) the controls, for the Insert menu's Controls page. button: the Switch's, HOS_SW_*; set HOS_BIND_PAD:
       the gamepad inputs that press it (HOS_PAD_* positions, -1 none; slots 0 and 1); set HOS_BIND_KEY: the keys that
       do (Windows key codes, 0 none; slots 0 and 1; a mouse button's too, and HOS_KEY_* past the Switch's buttons).
       bind with button -1: all back to their defaults.
       (version 19: HOS_BIND_PAD takes the clayflute's note rows too, HOS_KEY_OC_NOTE_*, which start unset;
       version 37: and Sprint, HOS_KEY_SPRINT, a key and a gamepad input of its own) */
    int (*binding)(int set, int button, int slot);
    void (*bind)(int set, int button, int slot, int code);
    /// Display aspect of the presented picture, after crop: the camera aspect applied at startup.
    /// Zero means no override; the renderer then fits the cropped texture's pixel aspect.
    float (*aspect_ratio)(void);
    /* One press of `key` (a Windows virtual key) taken from the window's queue: 0 none, MKW_VK_KEY_PRESS_OWN a press in
       the window, MKW_VK_KEY_PRESS_BRIDGE one the control bridge's key command sent (a test's keyboard). */
    int (*take_key_press)(int key);
    /* (claysong) the free mouse (MkwVkPointer), read and its presses and wheel cleared: 1 when the cursor is over the
       window and the window has the focus. The Insert menu releases the mouse while it is open: WM_APP + 8 to the
       window, wParam 1 open, 0 closed (the capture it had then comes back) */
    int (*pointer)(MkwVkPointer *out);
    /* (claysong) the microphones for the game's input streams (host/nn_audio_in.c), for the Insert menu's Microphone row:
       how many there are (listing them again), one's name, and the row's choice: mode 0 off, 1 the system's default, 2 the
       microphone of that name (index: its place in the list, -1 while it is not plugged in) */
    int (*mic_count)(void);
    const char *(*mic_name)(int index);
    void (*mic_select)(int mode, const char *name, int index);
    /* (claysong) the log lines queued so far written out now (host/hos_thread.c log_queue): before the back end ends
       the process itself (replay_fatal), so a device lost's report is not lost with it */
    void (*log_flush)(void);
    /* (claysong) the controller face of the button prompts the game was given at its start (host/prompts.c): HOS_PROMPT_*;
       -1 none (the game's own icons), or not chosen yet */
    int (*prompt_face)(void);
    /* (version 73, claysong) each present: the sides of the middle 16:9 to show out of focus or black, and whether the
       frame drew the game's world, as the game side's widescreen system mod decides them (MkwVkWideSides) */
    void (*wide_sides)(MkwVkWideSides *out);
    /* (version 15, claysong) the FPS counter's Breakdown (gpu/vk/vk_fps.cpp): time asleep so far, in ns (host/hos_thread.c):
       [0] the game's present poll, waiting for its frame's GPU work; [1] the window's acquire pacing the frames (both whichever
       thread they are on), and the calling thread's other guest sleeps. Asked by the thread that presents, at its present */
    void (*slept_ns)(int64_t out[2]);
    /* (version 15, claysong) whether the host times those sleeps: 1 while the Breakdown shows, 0 (the default) costs nothing */
    void (*fps_timing)(int on);
    /* (version 17, claysong) what of the button prompts a change of face or controls reaches at once (host/prompts.c):
       HOS_PROMPTS_LIVE_* bits; 0 none (a mod's files, built without the prompts, or not loaded yet) */
    int (*prompts_live)(void);
    /* (version 20, claysong) the main screen's size in pixels, as host/hos_main.c takes its shape at the start (Windows: the
       primary's; Linux: SDL's primary desktop), for the Insert menu's Aspect ratio and Output resolution rows: 0 when not known */
    int (*screen_size)(int *width, int *height);
    /* (version 22, claysong) the Insert menu's text fields (21 added the renderer's nvn_program_created).
       focus HOS_TEXT_OFF while none has the keyboard (the window takes no text then: no input method opens over the game,
       and what was queued is dropped), HOS_TEXT_ON while one has it,
       HOS_TEXT_PASTE to paste the clipboard's first line into it; then what was typed since the last call into out, at most
       max, in order (characters and HOS_TEXT_KEY editing keys, repeats included; Ctrl+V and Shift+Insert paste): the count.
       host/display.c (WM_CHAR, WM_KEYDOWN) and host/posix/display_sdl.c (SDL's text input and key events) put them in */
    int (*take_text)(int focus, uint32_t *out, int max);
    /* (version 23, claysong) the player's settings file, longshot_options.ini in the user folder (host/options_path.c): the
       Insert menu's (gpu/vk/vk_menu.cpp ini_path) and the switches its rows read before it loads. "" when none could be chosen:
       every row at its default, and nothing saved */
    const char *(*options_path)(void);
    /* Version 24: playback metadata and requests, appended after version 23's settings path.
       Only the audio thread changes playback handles.
       info copies an opaque ID and UTF-8 name. State: 1 default fallback, 2 environment override, 4 no output. */
    int (*audio_output_count)(void);
    int (*audio_output_info)(int index, char *id, int id_capacity, char *name, int name_capacity);
    void (*audio_output_select)(const char *id);
    int (*audio_output_state)(void);
    /* Version 25: explicit microphone test; gain 0..400 percent, levels[2] pre/post gain peak permille.
       Call every menu tick (enabled=0 releases only the test reference). Does not play or save capture.
       Result: 1 testing, 2 capture open, 4 default fallback, 8 fresh samples, 16 clipping, 32 mic Off. */
    int (*mic_test)(int enabled, int gain, int *levels);
    /* (version 26, claysong) the performance summary (gpu/vk/perf_report.cpp), asked about once a second while the launcher's
       Send performance statistics is ticked: the map Linking is in and his age ("Forest Village (child)", as the log's map: line;
       "" before a save is loaded) into map, and the movies' totals so far (host/nn_video.c): [0] pictures shown, [1] skipped to
       keep up with the sound, [2] shown late (over 50 ms after the one before), [3] decoding time in ns, [4] decoders that did
       not start (another one took over). Returns the build's version (CLAYSONG_VERSION).
       Version 30: and Linking's pose, for the one-second samples: pose = {x, y, z} his world position (game units), then the
       gameplay camera's {yaw, pitch} (radians: yaw 0 toward +z and pi/2 toward +x, in [-pi, pi]; pitch above 0 looking up, in
       [-pi/2, pi/2]), exact (perf_report.h sends them as cells and bins). *has_pose is 1 only when they are current: 0 unless
       perf_tracking(1) was called, 0 while Hero isn't updating (the title, the file select, a load: nothing set in the last
       second), while no map is set (map is empty), while an event plays (a cutscene) and from a change of the map until his
       next update, or when camera zero isn't the gameplay view */
    const char *(*perf_info)(char *map, int cap, int64_t movie[5], float pose[5], int *has_pose);
    /* Version 27 (claysong): the frame trace's main-thread columns (RX_VK_FRAME_TRACE, gpu/vk/vk_replay.cpp): the game's main
       thread's (sead::MainThread) time so far, in ns: [0] waiting for a virtual core, [1] blocked in a wait or sleep, both
       counted while fps_timing is on, [2] its CPU time. 0 before the game names that thread.
       Version 83: [3] its CPU time in the frame's acquire phase (game_phase_run, the game side's frame of the mods: host/nn_vi.c),
       counted while fps_timing is on */
    int (*main_thread_times)(int64_t out[4]);
    /* Version 28 (claysong): a C++ allocation of the renderer's refused for 5 s (its new_handler, gpu/vk/vk_main.cpp
       new_refused, tried again meanwhile): the host's out-of-memory line and notice, waited for, then the game stops, as for the
       host's own allocations (host/mkw_glue.c hos_alloc_gave_up). what names it in the log. Does not return */
    void (*out_of_memory)(const char *what);
    /* Version 29: named fullscreen output selection. Snapshot metadata is copied; empty ID means the
       current window's screen. select queues work to the window thread, never moves it here.
       The saved preference may be unavailable; flags describe the actual current/primary screen. */
    int (*monitor_count)(void);
    int (*monitor_info)(int index, struct MkwVkMonitor *out);
    void (*monitor_select)(const char *id);
    /* Version 30: the opt-in performance sample is being collected (1, at the first frame with the tick on) or not (0: the
       tick undone, the exit); the host reads Linking's pose only while enabled, and forgets it at 0. */
    void (*perf_tracking)(int enabled);
    /* (version 32, claysong) a short rumble on the controllers at the Rumble strength as it is now: the Insert menu's row plays it when
       it is changed (host/pad_sdl.c) */
    void (*rumble_test)(void);
    /* (version 33, claysong) the NFC tags of the player's folder (host/nn_nfp.c), for the Insert menu's NFC tab: how many there
       are (listing them again), one's name (its file's, without the ending), one held to the reader (index; -1: taken away;
       returns 0 when its file is not an NFC tag's), and what the reader is doing (bits: 1 the game uses NFC tags, 2 it waits for
       one now, 4 one is held to it, 8 the game has read it), and the folder */
    int (*nfc_count)(void);
    const char *(*nfc_name)(int index);
    int (*nfc_tap)(int index);
    int (*nfc_state)(void);
    /* (version 33) a tag on the Switch 2 Pro Controller's reader copied into that folder (host/nn_nfp.c, build_core::switch2):
       start 1 begins a scan; returns 0 none, 1 looking for a tag, 2 saved (nfc_scan_name: its file's name), 3 no tag in ten
       seconds, 4 the tag is not a figure's, 5 no such controller over USB, 6 it could not be read or written,
       7 unavailable: the builder serves no pads, and the controller is the builder's */
    int (*nfc_scan)(int start);
    const char *(*nfc_scan_name)(void);
    /* (version 34, claysong): the A/B within one run (host/hos_ab.c, HOS_AB), for the frame trace's ab_side column: the side
       of the frame from from_ns to to_ns (the host's clock, now_ns; from_ns 0 when not known): -1 outside the A/B (none set,
       its warm-up), 0 the switch's normal value, 1 the A/B's, 2 or 3 those sides in a transition (a flip inside the frame,
       or less than 0.3 s before its end), which scripts/perf.py ab leaves out */
    int (*ab_frame)(int64_t from_ns, int64_t to_ns);
    /* (version 63, claysong) the mods in play, the Mods tab being the mods-tab system mod's (game/game.h): mod_keys, the keys
       each mod with a page binds, a line a mod: its UI id, its debug page's key ("" none), then its keybind settings' keys,
       tab-separated, into out (cap bytes, NUL-ended), returning the bytes the whole text needs; mods_state, the serial of the
       permission prompt waiting for an answer (0 none: the menu opens for the hosted tree to show it) and a number for the
       mods' order and switches (0 while they are the start's: the restart question names them). Any thread */
    size_t (*mod_keys)(char *out, size_t cap);
    void (*mods_state)(uint32_t *prompt, uint64_t *changed);
    /* (version 36, claysong) a renderer switch's value under that A/B (host/hos_ab.c hos_ab_value): normal outside the A/B, on
       side 0 and for any other name; the A/B's value on side 1 when name is its switch. name is a string literal (the host
       keeps the names it has seen by their address). gpu/vk/vk_draw.cpp asks for RX_VK_MESH_CONV at each recording's start,
       so HOS_AB=RX_VK_MESH_CONV=<v> measures the indirect mesh draws' conversion one way against the other */
    int (*ab_value)(const char *name, int normal);
    /* Version 41: request a live output preview. */
    int (*output_preview_request)(uint32_t width, uint32_t height);
    /* (version 42, claysong) input recordings (host/input_movie.c), for the Insert menu's Debug tab (gpu/vk/menu/
       input_recording.cpp). input_record: start 1 a recording to the player's recordings folder from Hero's next update, 0 its
       stop; 1 done, 0 something is recorded or played already. input_play: start 1 the recording at path (NULL: the last
       made, or the folder's newest), put back at every sync-th update (HOS_INPUT_SYNC's; 0 never), 0 its stop; 1 started,
       0 busy, -1 none, -2 it starts on a map no teleport goes to. input_status: what is recorded or played now.
       input_recording: the i-th newest of the recordings folder (its path), 0 past the last */
    int (*input_record)(int start);
    int (*input_play)(int start, int sync, const char *path);
    void (*input_status)(MkwVkInputStatus *out);
    int (*input_recording)(int i, char *out, size_t cap);
    /* (version 45) Resolve vkGetInstanceProcAddr through the executable on Windows. */
    uintptr_t (*vulkan_loader_proc)(void);
    /* (version 46, claysong) a whole file of the game's RomFS (host/romfs.h: the .nup's index, or a romfs folder), by its
       path there: malloc'd, *n its size; NULL when there is none or it is larger than limit. Freed with romfs_free. The
       renderer's only way to the game's files (the overlays' menu font: gpu/vk/vk_paint.cpp) */
    uint8_t *(*romfs_read)(const char *rel, size_t *n, size_t limit);
    void (*romfs_free)(void *p);
    /* (version 49, claysong) the game side (game/game.h, the game's Rust in the executable), which the renderer's module
       reaches only through this table. The game's settings, every system mod's (GameSettingRow), which the renderer reads by
       key (gpu/vk/vk_menu.cpp menu_game_setting, menu_game_set): their rows (each valid until the rows have changed twice), a value
       by key as an int, a set as the player's (version 83: no options-file lines: the settings come as
       MkwVkRenderer.settings_apply's snapshots, and nothing is written back). (Version 63: no Debug tab action:
       those are the cheats mod's rows.) The post-process passes to draw this frame (the mods' screen and output effects:
       game_post_passes).
       Any thread. Version 48's game_menu_rows (game/menu/rows.c) is gone: those rows are system mods' settings */
    int (*game_setting_count)(void);
    const struct GameSettingRow *(*game_setting_row)(int i);
    int (*game_setting_get)(const char *key);
    void (*game_setting_set)(const char *key, int value);
    const GamePassList *(*game_post_passes)(void);
    /* (version 51, claysong; named builder_* since 80) what the renderer asks the builder for, every run being confined: the builder's ops
       over the game's channel (builder_perf_send, builder_open: build_driver::game_ops) (game/game.h game_builder_*;
       docs/dev/reference/sandbox.md#what-the-builder-does-for-the-game), each -1 when none serves the game (the renderer then
       does it itself, as before). builder_perf_send: a performance
       summary's file (path, UTF-8) posted to claysong_version.txt's perf_reports= address: the HTTP status, 0 no answer.
       builder_save_download: size bytes at data saved as name (claysong-<...>.zip) in the player's Downloads folder, else the
       home folder (*where 1), the folder opened when show: 1 saved, the folder in dir (cap bytes), 0 refused or failed.
       builder_open: a https linking under Claysong's pages opened in the browser: 1 opened, 0 not. Any thread but a frame's: each
       waits for the answer (a summary's send up to 45 s) */
    int (*builder_perf_send)(const char *path);
    int (*builder_save_download)(const char *name, const void *data, size_t size, int show, char *dir, size_t cap, int *where);
    int (*builder_open)(const char *what);
    /* (version 54, claysong) texture packs (game/game.h's game_texture_replacement*; gpu/vk/texture_pack.h has the renderer's
       rules, docs/dev/reference/architecture.md#texture-packs-replace-at-upload the why): replacement i of the packs that are
       on, 1 with it in *out, 0 past the last (0 for i = 0: no pack, and the renderer adds nothing for them). The pack's
       image of replacement i decoded to RGBA8, *w x *h, no side over max_side (NULL when it cannot be read, and the game
       side's log says why), given back with game_texture_replacement_free. Any thread */
    int (*game_texture_replacement)(int i, struct GameTextureReplacement *out);
    void *(*game_texture_replacement_image)(int i, uint32_t max_side, uint32_t *w, uint32_t *h);
    void (*game_texture_replacement_free)(void *pixels);
    /* (version 55, claysong) the mods' screen effects and world layer (game/game.h; gpu/vk/vk_effects.cpp and
       vk_world_layer.cpp draw them, docs/dev/reference/architecture.md#screen-effects and #the-world-layer). A mod's effect
       is a GAME_PASS_SHADER pass of game_post_passes: game_post_report says what the renderer made of it (GAME_PASS_RUNNING
       ..., its GPU time last frame in us, why it stopped), from the thread that presents, when that changes. The world
       layer's shapes to draw (game_world_draws: valid until its generation has changed twice; the renderer copies what it
       draws at once). Any thread */
    void (*game_post_report)(uint64_t id, int state, uint32_t gpu_us, const char *why);
    const GameWorldList *(*game_world_draws)(void);
    /* (version 56, claysong) the world layer's models (game/game.h's GameWorldModelList: each a mod's glTF mesh at a
       transform; gpu/vk/world_models.h copies each mesh once by its id, vk_world_layer.cpp draws them in the scene before
       the shapes). Published with the shapes, the same generation, valid until it has changed twice. Any thread */
    const GameWorldModelList *(*game_world_models)(void);
    /* (version 64, claysong) UI, the mods' UI in Rust (game/game.h's game_ui_*, the frame's and
       the input's layout gpu/vk/ui_draw.h, the contract docs/dev/reference/ui-draw-list.md): ui_present hands this
       present's input to the game side's UI thread and gives the newest frame it finished, the renderer's until the next call
       (NULL: nothing to draw), its asks in *out; called by one present at a time, from whichever thread makes it
       (gpu/vk/vk_ui.cpp). ui_theme: the
       Menu theme its tokens resolve against; ui_font: a font's bytes (copied) for its fallbacks. Any thread */
    const struct MkwUiFrame *(*ui_present)(const struct MkwUiInput *in, uint32_t width, uint32_t height,
                                             struct MkwUiOutput *out);
    void (*ui_theme)(int theme);
    void (*ui_font)(const unsigned char *data, size_t len);
    /* (version 65, claysong) the engine's own texts in a language (game/strings/<lang>.json, longshot-game engine_text.rs):
       english in lang (a menu language code, "fr", "pt-BR"), down its first part, else english itself; the string stays
       valid for the run. What the renderer draws itself: the start-up screen, the FPS counter, the menu frame's prompts.
       Any thread */
    const char *(*engine_text)(const char *lang, const char *english);
    /* (version 66, claysong) UI's text fields (gpu/vk/vk_ui.cpp), while take_text is given HOS_TEXT_ON: text_compose, the
       input method's composition being typed (UTF-8 into out, at most max bytes, cut at a character; its caret in bytes into
       *caret, -1 its end): its length, 0 none. text_area: where the field's caret is (left, top, right, bottom in pixels of
       a target width x height), for the input method's windows. clipboard_put: len bytes of UTF-8 (copied) on the system's
       clipboard (a field's selection copied or cut). Each on the thread that presents; the window's thread does the rest */
    int (*text_compose)(char *out, int max, int *caret);
    void (*text_area)(const float rect[4], uint32_t width, uint32_t height);
    void (*clipboard_put)(const char *utf8, size_t len);
    /* (version 72, claysong) the mods' program hooks (game/game.h's GameProgramHookList: gfx.programs; gpu/vk/program_hooks.h
       takes them, docs/dev/reference/architecture.md#program-hooks): the list, valid until its generation has changed
       twice (any thread), and once a present the watched programs' presents since each was drawn (the thread that
       presents) */
    const GameProgramHookList *(*game_program_hooks)(void);
    void (*game_programs_seen)(const uint64_t *programs, const int64_t *ago, uint32_t n);
    /* (version 73, claysong) whether the scene buffer is RGBA16F now, not the game's R11G11B10F (host/nn_vi.c
       hos_scene_rgba16f, the hook site render.sceneFormat): a mod asks for it, and the host takes it with Native HDR
       alone (HDR on Native). The upscalers take that scene then. Any thread */
    int (*scene_rgba16f)(void);
    /* (version 77, #2434) the game's settings not at their defaults, a line each, into out (cap bytes, NUL-ended): the bug
       report's "Changes from the defaults" (game/game.h game_settings_changed) */
    void (*game_settings_changed)(char *out, size_t cap);
    /* (version 81, claysong) shared keyboard acceptance policy; mouse buttons stay independent. nn_hid.c's
       keyboard_counts(): 1 On (a keyboard beside a controller), 0 Auto (only while no controller is connected), 2 Off -
       gameplay's key() and the Insert menu's own key intake answer by the same rule (issue #1563) */
    int (*keyboard_counts)(int key);
    /* (version 81) Hero's current world position, in game units (game/game.h game_turf_actor_position). Returns zero before
       play and when the actor has not been updated recently. Independent of the active camera (#2772) */
    int (*turf_actor_position)(float position[3]);
    /* (version 83, #2434) the language the game plays in, as the host chose it at the start (host/nn_applet.c
       hos_game_language: HOS_LANGUAGE, the settings' Game language, a mod's game language's base, language.txt, else
       "en-US"), once the game chose it, NULL before: the renderer reads no settings line for it. Any thread */
    const char *(*game_language)(void);
    /* (version 85, claysong) the builder's bug_report (game/game.h game_builder_bug_report): the Insert menu's Bug report
       written and its folder opened by the builder from version, gpu, the options changed and the picture (size bytes of a
       PNG, 0 none): 1 written, the folder in dir (cap bytes); 0 not, why in dir; -1 no builder. Any thread but a frame's */
    int (*builder_bug_report)(const char *version, const char *gpu, const char *options, const void *picture, size_t size,
                              char *dir, size_t cap);
    /* (version 88, claysong) the cursor's shape UI asks for over what is under the pointer (gpu/vk/ui_draw.h's MKW_UI_CURSOR_*:
       0 the arrow, 1 a hand over what a click works, 2 an I-beam over a text field...): the window's thread sets it while the
       cursor shows over the window, the arrow otherwise. The thread that presents, only when it changed */
    void (*cursor)(uint32_t shape);
    /* (version 89, #2434) the game's settings as they are and as the run started (game/game.h game_settings,
       game_settings_at_start): asked by mkwvk_init before anything there reads one (Streamline's start, the device). NULL
       before the game has them. Any thread */
    const LsSettings *(*game_settings)(void);
    const LsSettings *(*game_settings_at_start)(void);
    /* (version 91, 2026-12-11) a host function by name (hos_posix_guest_memfd, hos_posix_guest_spilled, ...), NULL when the
       host has none: dlsym(RTLD_DEFAULT) finds nothing on Android, where both libraries are dlopen'd RTLD_LOCAL. Any thread */
    void *(*host_symbol)(const char *name);
} MkwVkHost;

/* One completed temporal-upscale sample; all zero while inactive. */
typedef struct MkwVkJitter {
    uint32_t width, height, phases;
} MkwVkJitter;

/* what the back end gives the executable: the rx_* functions (gpu/render/rx_nvn.h, rx_core) */
typedef struct MkwVkTurfStats {
    uint32_t blades, blade_budget;
    uint32_t compute_groups, compute_limit;
    uint32_t mesh_groups, mesh_limit;   /* busiest pool and hardware limit, native mesh or compute fallback */
    uint32_t blade_demand, mesh_submitted, fade_power;
    uint32_t mesh_trigger_groups;   /* workgroups that first activated automatic fade for these settings */
} MkwVkTurfStats;

typedef struct MkwVkRenderer {
    uint32_t version;
    int (*start)(void *hwnd);
    void (*resize)(int width, int height);
    const char *(*describe)(void);
    void (*stats)(int64_t *draws, int64_t *skipped, int64_t *pipelines);
    void (*nvn_submit)(const uint64_t *handles, int n);
    uint64_t (*nvn_fence)(void);
    uint64_t (*nvn_pushed)(void);
    uint64_t (*nvn_replayed)(void);
    int (*nvn_wait)(uint64_t fence, uint64_t timeout_ns);
    void (*wait_writebacks_reading)(const void *p, uint64_t n);
    void (*nvn_finish)(void);
    void (*nvn_present)(const nvn_tex *t, const int crop[4]);
    void (*nvn_register_texture)(int id, const nvn_tex *t, const nvn_view *v);
    void (*nvn_register_sampler)(int id, const nvn_samp_par *p);
    void (*nvn_set_texture_pool_size)(int n);
    void (*nvn_texture_released)(const nvn_tex *t);
    void (*nvn_program_released)(const nvn_prog *p);
    void (*nvn_read_texels)(const nvn_tex *t, unsigned level, unsigned layer0, const NVNcopyRegion *r, uint8_t *dst,
                            uint64_t row_pitch, uint64_t image_pitch);
    void (*nvn_write_texels)(const nvn_tex *t, unsigned level, unsigned layer0, const NVNcopyRegion *r,
                             const uint8_t *src, uint64_t row_pitch, uint64_t image_pitch);
    void (*nvn_invalidate)(uint64_t gpu, uint64_t size);
    void (*nvn_pool_created)(uint64_t gpu, uint64_t size);   /* a memory pool made (non-virtual): imported early */
    /* whether the GPU may use guest memory in [lo, hi) through an import (the host keeps such pages committed) */
    int (*guest_imported)(uint64_t lo, uint64_t hi);
    /* virtual pages [gpu, gpu + size) mapped now are about to be unmapped or remapped (the old mapping still in place):
       what the GPU wrote into textures there goes into their memory first */
    void (*nvn_vmap_changing)(uint64_t gpu, uint64_t size);
    /* a texture initialized (its storage: whether the CPU's reads of a range may need a texture's texels) */
    void (*nvn_texture_created)(const nvn_tex *t);
    /* the CPU set an event's value: in order with the submits (the GPU's waits on it) */
    void (*nvn_event_signal)(uint64_t gpu, uint32_t value);
    /* a submit with its queue */
    void (*nvn_submit_q)(const uint64_t *handles, int n, uint64_t queue);
    /* (claysong) a fence of one queue: the value its own last submission signals (nvnQueueFenceSync) */
    uint64_t (*nvn_fence_q)(uint64_t queue);
    /* (claysong) the host's notices (HOS_OPT_BACKGROUND_PAUSED, _VIBRATION_STATUS, _OPTIONS_SAVE, _RESHADE_SPLIT) */
    void (*option_set)(int id, int value);
    /* (version 14) one coherent camera-jitter sample, without per-axis queries */
    void (*jitter_sample)(MkwVkJitter *out);
    /* (version 16, claysong) the control bridge (host/control.c, docs/dev/reference/control-bridge.md) */
    /* the presents replayed so far, the draws recorded since the start, and the picture's size (the window's swapchain, or
       the offscreen image's) */
    void (*frame_info)(int64_t *presents, int64_t *draws, int *width, int *height);
    /* a PNG of the first present replayed after present `after` (-1: the next one), RX_VK_SHOTS' size, written to
       path on a thread of its own, which then calls done(ctx, the present, 1 when the file was written). 0: not taken
       (too many waiting) */
    int (*shot)(const char *path, int64_t after, void (*done)(void *ctx, int64_t present, int ok), void *ctx);
    /* (version 21, claysong: 20 is the host's screen_size, which main added while this was 20 on its branch) the game gave a program its shaders (nvnProgramSetShaders, nvnProgramInitializeFromBuilder), on the
       game's thread, before any draw uses it: what the back end kept ready for it can be loaded now (gpu/vk/vk_programs.cpp).
       Its stages' code and control sections are in the game's memory at this call */
    void (*nvn_program_created)(const nvn_prog *p);
    /* (version 31, claysong) nvn_invalidate when nothing in [gpu, gpu + size) can make it wait: 1, done (the host keeps the
       game thread's virtual core for it); 0, call nvn_invalidate (with the core given up, as before). Never waits: no lock
       but a short one of its own (RX_VK_WB_MAX_KB's table), any thread */
    int (*nvn_invalidate_quick)(uint64_t gpu, uint64_t size);
    /* Version 41: live output preview. */
    int (*output_preview_stage)(const nvn_tex *targets);
    int (*output_preview_retired)(uint64_t last_serial);
    int (*output_trial_phase)(uint64_t serial, int cancel);
    int (*output_trial_publish)(uint64_t serial, void (*apply)(void *state, uint64_t generation), void *state);
    void (*nvn_present_trial)(const nvn_tex *t, const int crop[4], uint64_t generation);
    /* (version 69) what is up, for the control bridge's status (host/control.c, docs/dev/reference/control-bridge.md): a
       JSON object into out (cap bytes; "{}" when it does not fit), its length: menu_open, hosted (the mod whose page UI
       hosts and shows: system/menu's in the Insert menu, a debug page's mod in play; null none), focus (the focused
       control's label; null none) and ui_focus (a UI window or the hosted page has the focus). Any thread */
    int (*control_state)(char *out, size_t cap);
    /* (version 71) the game's settings, which it owns (#2434): `now` the values as the game holds them, `at_start` as they
       were when this run started (a setting that applies at the next start is read from it, never from `now`). Each a
       snapshot of game/settings_abi.h's layout (a size or layout of another is refused: 0); valid for the run (the game
       keeps every snapshot it hands out: the renderer reads its fields per use, settings_now). 1 taken. Any thread: the
       renderer runs the effects of what changed, and writes nothing back (the game saves) */
    int (*settings_apply)(const LsSettings *now, const LsSettings *at_start);
    /* (version 71) what this PC can run, for the declarations' "needs" and lists (game/settings_caps.h): 1 filled, 0 not
       yet known (the card not chosen). Any thread */
    int (*capabilities)(LsCapabilities *out);
    /* (version 71) what the renderer does now: 1 filled. Any thread */
    int (*renderer_status)(LsRendererStatus *out);
    /* (version 74) what the game asks the renderer to do (game/settings_caps.h LsRendererAction, #2434): a button pressed,
       the menu's question answered, a mod's screen effect's player switch, a mod's debug page opened. 1 done, 0 no such
       button, mod or question, -2 refused (a value out of its range, an action of another layout). Any thread */
    int (*renderer_action)(const LsRendererAction *action);
    /* (version 74) a mod's screen effects as the renderer runs them, in the order they run: the count (out filled up to cap
       of them; NULL with cap 0 asks the count alone). The menu's thread or any: the effects' lock */
    int (*renderer_effects)(const char *mod_id, LsEffectStatus *out, int cap);
    /* (version 76) the Output resolution's live preview, which the game drives (LS_PREVIEW_*, game/settings_caps.h):
       asked for, its seconds left, kept or put back. Any thread: the menu's lock, then the trial's */
    int (*output_preview)(int op, uint32_t width, uint32_t height);
    /* (version 78) the start-up screen as it is now (game/settings_caps.h LsStartupView), which the game side draws on UI
       (longshot-game screens/startup.rs): 1 filled. Any thread: the start-up screen's lock */
    int (*startup_view)(LsStartupView *out);
    /* (version 79) the frame statistics a mod reads (game/settings_caps.h LsFrameStats, claysong/stats): detail (LS_STATS_*)
       is what the reader needs, measured from now while one asks within a second; 1 filled. Any thread: the stats' lock */
    int (*frame_stats)(LsFrameStats *out, int detail);
    /* (version 81) the simulated turf around Hero's statistics (#2772, MkwVkTurfStats): 1 filled. The control bridge's
       turf_stats. Any thread */
    int (*turf_stats)(MkwVkTurfStats *out);
    /* (version 86) a PNG of the next present at the picture's own size (the game's output after the output effects,
       without Claysong's overlays), written to path on a thread of its own, which then calls done(ctx, the present, 1
       when the file was written): a mod's gfx.screenshot. 0: not taken (too many waiting). Any thread */
    int (*shot_full)(const char *path, void (*done)(void *ctx, int64_t present, int ok), void *ctx);
    /* (version 87) the frames presented after since_ns (the host's clock, hos_now_ns), oldest first, the last 4 s at most,
       each an LsStatsColumn (game/settings_caps.h) on the host's clock: their count, out filled up to cap (the newest).
       Measured while frame_stats is asked for a graph or more. Any thread: the ring's lock */
    int (*frame_samples)(LsStatsColumn *out, int cap, int64_t since_ns);
    /* (version 90) an NVN memory pool finalized (nvnMemoryPoolFinalize): lets the renderer unback/retire any placed DMA-BUF
       region cleanly before the host frees the virtual pool */
    void (*nvn_pool_destroyed)(uint64_t gpu, uint64_t size, uint32_t flags);
} MkwVkRenderer;

/* the DLL's one export: null when Vulkan is not usable (the executable then draws nothing) */
typedef const MkwVkRenderer *(*mkwvk_init_fn)(const MkwVkHost *host);

/* (claysong) mkwvk_texture_decode, looked up by name as mkwvk_close_asked is (gpu/vk/texture_decode.cpp): level 0 of a texture
   of the game's BNTX files, as stored there, made RGBA8 on the CPU for an upscale recipe's job (the game side's
   game/crates/longshot-game textures.rs, through host/rx_backend.c's hos_texture_decode; docs/modding/textures.md#upscale-recipes).
   format: the BRTI's (nn::gfx's, channels << 8 | type); width x height pixels; the Switch 2's block-linear layout with
   2^block_height_log2 GOBs a block; size bytes at data. rgba: width * height * 4 bytes, the values as stored (no colour space
   conversion: an sRGB texture's bytes), one channel as grey with alpha 255, two as red and green. 1 done, 0 a format it does
   not take (float, signed, 16-bit), -1 data shorter than the level or a size past 16384. Any thread; no Vulkan and no
   mkwvk_init needed */
typedef int (*mkwvk_texture_decode_fn)(uint32_t format, uint32_t width, uint32_t height, uint32_t block_height_log2,
                                       const void *data, uint64_t size, uint8_t *rgba);
#ifdef MKWVK_BUILDING
#ifdef _WIN32
__declspec(dllexport) const MkwVkRenderer *mkwvk_init(const MkwVkHost *host);
#else
__attribute__((visibility("default"))) const MkwVkRenderer *mkwvk_init(const MkwVkHost *host);
#endif
#endif

#ifndef _WIN32
/* (linux) what start() is given in place of a window handle (host/posix/display_sdl.c): the window makes the
   surface (SDL_Vulkan_CreateSurface: X11 or Wayland) and says its size in pixels */
#define MKWVK_WINDOW_VERSION 3
typedef struct MkwVkWindow {
    uint32_t version;   /* MKWVK_WINDOW_VERSION */
    int (*create_surface)(void *window, void *instance, void *surface_out);   /* (VkInstance, VkSurfaceKHR *): 1 if made */
    void (*drawable_size)(void *window, int *width, int *height);
    void *window;
    /* (version 2) the refresh rate of the display the window is on, in mHz; 0 when not known (frame generation's Auto) */
    int (*refresh_mhz)(void *window);
    /* (version 3) the desktop's size in pixels, 0 x 0 when not known (the Quality preset Auto (this PC)) */
    void (*desktop_size)(void *window, int *width, int *height);
} MkwVkWindow;
#endif

#ifdef __cplusplus
}
#endif
