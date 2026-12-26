/* (claysong, Windows) The process sandbox on Windows (docs/dev/reference/sandbox.md#windows, spec 12.2). The builder is the
   game's only start and its sandboxer (build_core::sandbox_windows); there is no other process. Every run (HOS_SANDBOX
   unset, 1 or strict confine; 0 is off: the game never starts unconfined but by HOS_SANDBOX=0), the builder

   1. works out the plan itself (build_core::sandbox_windows::plan, from the game's command, environment and file of
      switches: the files the game writes at the top of folders made first, the player's folders it serves, the ACLs
      that stay); no run of this program comes before the game's own;
   2. opens the plan's roots (the player's folders) itself, grants the ACLs the plan keeps (bin\, the shader store, the
      drivers' caches, DLSS's, the env and controller files), records them and takes back an older start's that it serves
      now, makes the "Claysong.Game" AppContainer profile (no capability: no network, spec 12.5), opens the .nup, and
      starts the game in it: STARTUPINFOEX with the container's SID and a handle list of exactly the pipes it needs, in the
      builder's job, its standard handles the builder's own pipes. It serves the game's files (game_builder_file,
      build_core::files_windows) and controllers (game_builder_pad*, build_core::pads: SDL3 in the builder) on two of them;
   3. takes the record's grants back at `longshot-builder sandbox-revoke`.

   Inside the container (the token says TokenIsAppContainer), hos_sandbox_start only connects to the builder's pipes (the
   ends CLAYSONG_BUILDER_PIPES names), tells mods' network to use the builder's, checks it can read what it needs and logs
   what the builder said (both in its channel's hello: game_builder_said's "needs" and "note"). A process already in an AppContainer
   that is not ours (the Test Farm's) is confined and has no builder's pipes. Outside one, unless HOS_SANDBOX=0 or
   --prepare-shaders, the start ends: the builder did not confine it.

   Untried (docs/dev/reference/sandbox.md#windows has the list the Test Farm's sandbox check settles): Vulkan on each vendor's
   driver and D3D's, WASAPI output and capture, XInput and HID pads through the builder's SDL, the Steam overlay and other
   injected overlays, the drivers' shader caches' place inside a container. */
#ifdef _WIN32
#include "sandbox.h"
#include "hos_paths.h"   /* (first: windows.h; hos_game_path_w) */
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../game/game.h"   /* (game_builder_started, game_builder_said, game_builder_net_*: the builder's pipes and channel) */
/* (mods' network: the engine's files come with it, game/DESIGN.md "The together step's network and IPC") */
#if defined(__has_include)
#if __has_include("net_engine.h")
#include "net_engine.h"
#define HOS_HAS_NET_ENGINE 1
#endif
#endif
#ifndef HOS_HAS_NET_ENGINE
#define HOS_HAS_NET_ENGINE 0
#endif
#include "sandbox_win_plan.h"
#include "hos_file_windows.h"      /* (inside: the game's file layer, which asks the builder) */


static int confined, network_closed;
static char said[SBXW_NOTE_MAX + 1024];
static size_t said_n;

int hos_sandbox_confined(void) { return confined; }
int hos_sandbox_lets_scripts(void) { return confined && network_closed; }   /* (a container reaches no other process's service) */
const char *hos_sandbox_held_why(void) {
    return confined && network_closed ? ""
                                      : "a player's script mod is held (the game plays without it): it runs only in the "
                                        "AppContainer, which this run is not in (the log's sandbox lines say why)";
}
/* (the Mods tab's first line: hos_sandbox_note) */
static char note_text[640];
const char *hos_sandbox_note(void) { return note_text; }

static void say(const char *fmt, ...) {
    if (said_n + 2 >= sizeof said) return;
    va_list ap;
    va_start(ap, fmt);
    const int n = vsnprintf(said + said_n, sizeof said - said_n - 1, fmt, ap);
    va_end(ap);
    if (n <= 0) return;
    said_n += (size_t)n < sizeof said - said_n - 1 ? (size_t)n : sizeof said - said_n - 2;
    said[said_n++] = '\n';
    said[said_n] = 0;
}
void hos_sandbox_log(void) {
    void hos_log(const char *fmt, ...);
    for (char *line = said; *line;) {
        char *end = strchr(line, '\n');
        if (end) *end = 0;
        if (*line) hos_log("%s", line);
        if (!end) break;
        *end = '\n';
        line = end + 1;
    }
}

/* ---- UTF-8 paths ---- */
static wchar_t *wide_of(const char *s) {
    if (!s) return NULL;
    const int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, NULL, 0);
    wchar_t *w = n > 0 ? (wchar_t *)malloc((size_t)n * sizeof *w) : NULL;
    if (w && MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, w, n) != n) free(w), w = NULL;
    return w;
}
/* ---- the token ---- */
static int in_app_container(void) {
    HANDLE t = NULL;
    DWORD v = 0, len = 0;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &t)) return 0;
    const BOOL ok = GetTokenInformation(t, TokenIsAppContainer, &v, sizeof v, &len);
    CloseHandle(t);
    return ok && v;
}
int hos_sandbox_in_container(void) { return in_app_container(); }
/* how many capabilities the token holds: 0 is no network (internetClient and the private network's are capabilities); -1 not known */
static int token_capabilities(void) {
    HANDLE t = NULL;
    uint8_t buf[4096];
    DWORD len = 0;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &t)) return -1;
    const BOOL ok = GetTokenInformation(t, TokenCapabilities, buf, sizeof buf, &len);
    CloseHandle(t);
    return ok ? (int)((const TOKEN_GROUPS *)buf)->GroupCount : -1;
}
/* (inside the container) connected to the builder, mods' network told to use it, the builder's lines kept for the log */
static void inside(void) {
    static char note[SBXW_NOTE_MAX + 1];
    const int noted = game_builder_said("note", note, sizeof note);
    if (noted == -2) say("sandbox: the builder's lines did not fit here (over %u bytes): not logged", SBXW_NOTE_MAX);
    if (noted > 0)
        for (char *line = note; line && *line;) {
            char *end = strchr(line, '\n');
            const size_t len = end ? (size_t)(end - line) : strlen(line);
            if (sbxw_note_line_ok(line, len)) say("%.*s", (int)len, line);
            if (sbxw_note_line_ok(line, len) && len > 26 && !strncmp(line, "sandbox: WARNING: files on ", 27))
                snprintf(note_text, sizeof note_text, "Sandbox partial: files on %.*s", (int)(len - 27 < 500 ? len - 27 : 500), line + 27);
            line = end ? end + 1 : NULL;
        }
    confined = 1;
    const int caps = token_capabilities();
    network_closed = caps == 0;
    const int builder = game_builder_started();
    /* (the game's file layer: a file of the player's folders Windows refuses the container is asked of the builder. Before
       anything opens a file of the game's: the log is opened after this) */
    const int layer = builder && hos_file_hooks_install();
    /* (what it must read, through the layer: one it cannot ends it, and the start with it) */
    static char list[SBXW_NEEDS_MAX];
    const int ln = game_builder_said("needs", list, sizeof list);
    if (ln == -2) {   /* (the builder keeps it within SBXW_NEEDS_MAX: a longer list is not checked, and said) */
        fprintf(stderr, "sandbox: the builder's list of what the confined game must read is over %u bytes: not checked\n",
                SBXW_NEEDS_MAX);
        say("sandbox: the builder's list of what the game must read did not fit (over %u bytes): not checked", SBXW_NEEDS_MAX);
    }
    size_t at = 0;
    char need[SBXW_PATH_MAX];
    while (ln > 0 && sbxw_needs_next(list, &at, need, sizeof need)) {
        wchar_t *w = wide_of(need);
        HANDLE h = w ? CreateFileW(w, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL, OPEN_EXISTING,
                                   FILE_FLAG_BACKUP_SEMANTICS, NULL)
                     : INVALID_HANDLE_VALUE;
        const DWORD e = GetLastError();
        free(w);
        if (h != INVALID_HANDLE_VALUE) {
            CloseHandle(h);
            continue;
        }
        fprintf(stderr, "sandbox: the confined game cannot read %s (error %lu): it does not start\n", need, (unsigned long)e);
        fflush(stderr);
        TerminateProcess(GetCurrentProcess(), SBXW_NEED_EXIT);
    }

#if HOS_HAS_NET_ENGINE
    bnet_use_builder(game_builder_net_running, game_builder_net_channel);   /* (the builder's engine; no builder: no connection) */
#endif
    if (!builder && !getenv("CLAYSONG_BUILDER_PIPES"))
        say("sandbox: in an AppContainer that is not Claysong's (no builder's pipes): no links or mods' network and local IPC");
    else if (!builder)
        say("sandbox: the builder could not be reached: no links or mods' network and local IPC");
    else
        say("sandbox: in the AppContainer, the builder reached (the player's files%s, links and folders, mods' network and local IPC)",
            layer ? "" : ": NOT reached, this Windows lacks a file function the layer replaces");
    if (caps != 0)   /* (host/hos_main.c game_set_confined: a container with no capability, or none of a player's scripts) */
        say("sandbox: the AppContainer holds %d capabilities (or they could not be read): the network may be open, and a "
            "player's script mod is held (the game plays without it)", caps);
}

// doc: docs/dev/reference/sandbox.md#windows
int hos_sandbox_start(int argc, char **argv) {
    const char *value = getenv("HOS_SANDBOX");
    const int mode = sbx_mode_of(value);
    int prepare = 0;
    prepare |= argc > 1 && !strcmp(argv[1], "--prepare-shaders");   /* (the first argument only, as the builder starts it) */
    switch (sbxw_decide(mode, in_app_container(), prepare)) {
    case SBXW_INSIDE: inside(); return 0;
    case SBXW_RUN:
        if (prepare) return 0;
        say("sandbox: off (HOS_SANDBOX=%s): the game runs with everything its user can do, and so do a player's script mods",
            value);
        snprintf(note_text, sizeof note_text, "Sandbox off (HOS_SANDBOX=%s): the game and a player's script mods run with "
                 "everything your account can do", value ? value : "");
        return 0;
    default: break;
    }
    /* (SBXW_REFUSE: to be confined, and not in the container: the builder starts the game in it, never the game itself) */
    fprintf(stderr, "sandbox: the game was not started in its AppContainer by the builder, and it never starts unconfined: "
                    "it does not start (start it with the builder; HOS_SANDBOX=0 runs it unconfined, for debugging)\n");
    return -1;
}
#else
typedef int sandbox_windows_unused;   /* (Linux: host/sandbox_linux.c) */
#endif
