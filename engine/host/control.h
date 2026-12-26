/* (claysong) The control bridge (host/control.c, docs/dev/reference/control-bridge.md): HOS_CONTROL=<socket path> lets a tool on the same PC
   drive the running game over a local socket, one JSON request a line. Off unless that is set. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* hos_main.c, at the start: serves the clients the builder hands over when HOS_CONTROL is set (version: the build's, for status) */
void hos_control_start(const char *version);
/* nn_hid.c, each read of the controller: the bridge's presses added to buttons and stick. 1 while one of them asked for
   the player's own devices to be left out (exclusive) */
int hos_control_input(uint64_t *buttons, int32_t stick[4]);
/* hos_thread.c, each log line: for the clients that subscribed to log lines */
void hos_control_log(const char *line);
extern volatile int hos_control_on;

/* The source of the last native game present submitted to the renderer. */
/* (claysong, issue 1113) an input recording now (host/input_movie.c): the status reply's "recorder" */
typedef struct HosControlRecorder {
    int mode;   /* 0 nothing, 1 recording, 2 playing */
    int started, held, diverged;
    uint32_t frame, end, hero_apart, hero_checked, syncs, anchors, anchors_wanted;
    float largest;   /* metres: Hero's largest correction */
    char path[512];  /* the file recorded or played; with nothing, the last recording made */
} HosControlRecorder;
typedef struct HosControlPicture {
    unsigned texture_width, texture_height;
    unsigned width, height;   /* crop size, or the texture size when there is no crop */
} HosControlPicture;

/* One of the game's settings, as the bridge lists it (game.h's game_setting_*) */
typedef struct HosControlSetting {
    char key[32], name[48], text[64], tab[16];
    int value, lo, hi, step;
    int restart, fixed;   /* applies at the next start; nothing to choose on this PC */
} HosControlSetting;

/* The game samples are bounded JSON objects, made on Hero's update, never from guest memory on the socket thread.
   Watches have separate bounded pending changes; the table baselines are shared. The slot is a connection slot. */
#define HOS_CONTROL_GAME_JSON 32768
#define HOS_CONTROL_GAME_CLIENTS 8
#define HOS_CONTROL_GAME_FLAGS 64
typedef struct HosControlGameWatch {
    int64_t every;
    int nflags, changes;
    char flags[HOS_CONTROL_GAME_FLAGS][48];
} HosControlGameWatch;
struct MkwVkTurfStats;

/* The game as the bridge sees it: control.c's own for the game, a fake one in tests/control_test.c */
typedef struct HosControlGame {
    int64_t (*frame)(void);   /* the game's presents so far */
    /* the presents replayed, the draws recorded so far, the swapchain size: 0 when there is no such renderer */
    int (*frame_info)(int64_t *replayed, int64_t *draws, int *width, int *height);
    /* a PNG of the first present after `after`; done(ctx, present, ok) from any thread. 0: not taken */
    int (*shot)(const char *path, int64_t after, void (*done)(void *ctx, int64_t present, int ok), void *ctx);
    /* the game's settings (every mod's, as its settings service lists them: game.h's game_setting_*): the index-th one with a value (a toggle, a slider, a choice), 0 past the last; and one set by key
       as the player sets it (made at the game's next frame: out holds the value asked for, cut to its range), 1 set, 0 no
       such setting. NULL: none */
    int (*game_setting)(int index, HosControlSetting *out);
    int (*game_setting_set)(const char *key, int value, HosControlSetting *out);
    /* guest memory, when a level is on (host/control.c reads HOS_CONTROL_MEM). region: 0 when [addr, addr + size) is not
       wholly in mapped guest memory (hos_mem_region's class otherwise). read/write copy between guest memory and a host
       buffer; write also marks the pages so the GPU mirror picks them up. Both are called on the game thread, at a
       controller read */
    int (*mem_region)(uint64_t addr, uint64_t size);
    void (*mem_read)(uint64_t addr, void *dst, uint64_t size);
    void (*mem_write)(uint64_t addr, const void *src, uint64_t size);
    /* Begin a save listing; on success save_end releases its read guard, if supplied. */
    int (*save_root)(char *out, size_t cap);
    void (*save_end)(void);
    void (*log)(const char *line);
    void (*quit)(void);   /* does not return */
    const char *(*renderer)(void);   /* the renderer's description, or NULL */
    const char *version;
    /* (the folder a staged shot goes to: the user folder's temp/, which a confined game writes; NULL: the socket's) */
    const char *(*stage_dir)(void);
    /* (the game) the map the game is in, the last one known (Sequence_CurrentBanc): 0 before any */
    int (*map)(char *out, size_t cap);
    /* (the game) the debug teleport's destinations: the index-th's maps for the child and the adult (either NULL when it has
       none), 0 past the last */
    int (*destination)(int index, const char **child, const char **adult);
    /* (the game) a teleport there asked for, taken at the player's next update (in play): a ticket (> 0), 0 no such
       destination. A later ask replaces one not taken yet. teleport_result: 1 sent (map: the map it goes to; accepted: the
       game's event manager took the request), -1 refused (why: the game's reason), 2 (the age switch) Hero was that age
       already and nothing was done, 0 not taken yet, -2 replaced or cancelled. teleport_cancel: not to be taken any more */
    int (*teleport)(int index);
    int (*teleport_result)(int ticket, char *why, size_t why_cap, char *map, size_t map_cap, int *accepted);
    void (*teleport_cancel)(int ticket);
    /* (the game) the Debug tab's Switch age to the adult (1) or the child (0) asked for: taken at the player's next update as a
       teleport is, and done as the menu does it (Hero's age flipped, the map reloaded in the other age through the
       teleport) unless Hero is that age when it is taken (teleport_result 2, nothing done). A ticket in the teleport's
       numbering (> 0), read with teleport_result (map: the map it reloads) and dropped with teleport_cancel; a later
       teleport or age ask replaces one not taken yet. 0: not asked */
    int (*age)(int adult);
    /* (the game) with the map: an event playing (a cutscene, a map change's), a map loading, Hero the child. 0 before any */
    int (*game_state)(int *event, int *loading, int *child);
    /* (the game) coalesced request for the next safe Hero-update snapshot; cancel drops an unanswered request. */
    uint64_t (*game_sample_ask)(void);
    void (*game_sample_cancel)(uint64_t ticket);
    /* Copy a snapshot that satisfies ticket, or 0 while pending. Ticket 0 reads the last retained snapshot.
       No guest reads here; frame/t still date retained samples. status falls back to game_state for null
       event/loading/age, so those fields keep their protocol-1 types inside a non-null game. */
    int (*game_sample)(uint64_t ticket, char *out, size_t cap);
    /* Replace a connection's watch (NULL cancels and forgets pending changes); no guest reads here. */
    void (*game_watch)(int slot, const HosControlGameWatch *watch);
    /* Consume the latest pending sample for that connection, 0 when none. No guest reads or socket I/O. */
    int (*game_poll)(int slot, char *out, size_t cap);
    /* asks the builder that started the game to start it again (host/hos_close.c hos_restart_now): 1 it took it, 0 not
       (the game goes on). Asked before relaunch, so the reply says the outcome */
    int (*restart_ask)(void);
    /* the game closed as the Insert menu's Restart now closes it, once restart_ask said 1 (host/hos_close.c: this process
       exits; the builder starts it again and serves the bridge's endpoint for it); does not return. NULL (or no
       restart_ask): no restart here */
    void (*relaunch)(void);
    /* Copies the last observed source dimensions. 0 before a native game present. */
    int (*picture)(HosControlPicture *out);
    /* (claysong) what is up in the renderer: a JSON object into out (cap bytes), its length, 0 none (status's "overlays";
       gpu/vk/vk_api.h MkwVkRenderer.control_state). NULL: no renderer here */
    int (*overlays)(char *out, size_t cap);
    /* (claysong, issue 1113) input recordings (host/input_movie.c). record_start: a recording from Hero's next update to path
       (NULL: the player's recordings folder; route: no guest words, for assets/routes/), 0 when something is recorded or
       played already; play_start: path (NULL: the last recording made) from Hero's next update, put back at every sync-th
       update (0 never) while within sync_max metres; 1 started, 0 busy, -1 no such recording, -2 it starts on another map.
       recorder: what is recorded or played now. NULL: no recordings here */
    int (*record_start)(const char *path, int route);
    void (*record_stop)(void);
    int (*play_start)(const char *path, int sync, float sync_max);
    void (*play_stop)(void);
    void (*recorder)(HosControlRecorder *out);
    /* the mods' commands (game.h's game_control_mods: mods, mod_logs, mod_reload, mod_restart, mod_test, mod_eval, mod_job,
       mod_drop): the request's line in, one JSON object out (freed with mods_free), NULL for a command it does not know.
       Called on the bridge's thread. NULL: no mod commands here */
    char *(*mods)(const char *request_json);
    void (*mods_free)(void *answer);
    /* (claysong, tests) a key pressed and let go in the game's window as the keyboard's own, by SDL's scancode (USB HID
       usage): on the window's event queue, so it goes where a real key goes (host/posix/display_sdl.c
       hos_display_push_key). 0 with no window (headless). NULL: none here (Windows) */
    int (*key)(int scancode);
    /* (claysong, tests) the free mouse from the bridge, as the window's own (host/posix/display_sdl.c hos_display_pointer):
       action 0 move to x, y (the window's pixels), 1 press button there (1 left, 2 right, 4 middle), 2 let it go, 3 the
       real mouse's again. 0 with no window (headless). NULL: none here (Windows) */
    int (*pointer)(int action, int x, int y, uint32_t button);
    /* (claysong, tests) a press of the Insert menu's key vk (a Windows virtual key: control_menu_key.h) as the bridge's,
       straight to the renderer's key presses (host/rx_backend.c hos_vk_note_bridge_key_press): no window needed, so a
       headless run's menu is driven as RX_VK_MENU_SCRIPT drives it, but now. NULL: none here */
    void (*menu_key)(unsigned vk);
    int (*turf_stats)(struct MkwVkTurfStats *out);
    /* A development build's function-hit trace and write-watch (`trace`, `watch`: host/guest_profile.c's
       hos_re_trace, host/re_watch.c's hos_re_watch; docs/dev/reference/reverse-engineering.md): stop_path NULL starts
       a window (watch: of [addr, addr + size)), else ends it, its file written at stop_path. 1 done, the reply's
       fields in out ("\"k\":v,..."); 0 not, why in out. NULL: none here */
    int (*trace)(const char *stop_path, char *out, size_t cap);
    int (*watch)(uint64_t addr, uint64_t size, const char *stop_path, char *out, size_t cap);
} HosControlGame;

/* Serves the clients handed over (hos_control_adopt) on a thread of its own; path is where the builder listens (its
   folder the run folder: relative shot paths and shots/). 0 when it could not (logged) */
int hos_control_serve(const char *path, const HosControlGame *game);
/* A client of the bridge's endpoint the builder listens on (build_core::control), handed to
   the game over its channel (game/crates/longshot-game builder_connection.rs): Linux its socket's fd, Windows its pipe
   instance's handle, the bridge's from now on (closed by it). 1 taken, 0 not (no bridge, or too many waiting: the caller
   closes it). Any thread */
int hos_control_adopt(intptr_t h);

#ifdef __cplusplus
}
#endif
