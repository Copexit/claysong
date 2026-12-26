/* (claysong) What the game's side of the Windows process sandbox decides, as plain C with no system call (host/sandbox_windows.c
   applies it; docs/dev/reference/sandbox.md#windows says what it means for a player): whether this start runs here, is refused
   or is already confined, the path form the game's file layer asks the builder in (game/crates/longshot-game builder_connection files.rs), and what the
   builder hands the confined game (the .nup's handle, the needs list, the note). The plan itself (which folders and files
   the container is given, and how) and the record of its grants are the builder's: build_core::sandbox_windows::plan,
   ported one for one from what was here. tests/test_sandbox_windows.py builds this header alone on the host.

   Paths here are UTF-8, as the game's are, with '\' as the separator ('/' is taken for one and made '\'). A path taken
   is absolute: a drive's ("C:\..."). A UNC path (\\server\share) is refused: a capability-free AppContainer has no way to
   the network, and so none to a share. */
#pragma once

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "sandbox_plan.h"   /* (sbx_mode_of, sbx_should_confine: the same rule as Linux) */

/* ---- what this start is ----
   in_container: this process already runs in an AppContainer (the token says so: TokenIsAppContainer); prepare_only: the
   builder's --prepare-shaders, which runs no game. The builder starts the confined game in its container
   (build_core::sandbox_windows), never the game itself */
enum {
    SBXW_RUN = 0,        /* go on here, unconfined (HOS_SANDBOX=0, the builder's preparation) */
    SBXW_REFUSE = 1,     /* to be confined and not in the container: not started by the builder, so it does not start */
    SBXW_INSIDE = 2,     /* already confined: started by the builder, or the Test Farm's own container */
};
static inline int sbxw_decide(int mode, int in_container, int prepare_only) {
    if (in_container) return SBXW_INSIDE;   /* (whatever HOS_SANDBOX says: a container cannot be left from inside) */
    if (prepare_only) return SBXW_RUN;
    return sbx_should_confine(mode) ? SBXW_REFUSE : SBXW_RUN;
}

/* ---- paths ---- */
#define SBXW_PATH_MAX 1024
/* ---- the confined game's environment, set by the builder ---- */
#define SBXW_NUP_HANDLE_ENV "CLAYSONG_NUP_HANDLE"       /* (the .nup's handle the builder opened: sbxw_handle_parse) */

/* ---- what the confined side reads of the builder's note (its hello's "note": game_builder_said) ----
   Lines of the log, each "sandbox: ...", at most SBXW_NOTE_MAX bytes: only lines that start so are logged (the note is
   the builder's, but the log is the player's to read) */
#define SBXW_NOTE_MAX 6144u
static inline int sbxw_note_line_ok(const char *line, size_t n) {
    if (n < 10 || memcmp(line, "sandbox: ", 9)) return 0;
    for (size_t i = 0; i < n; i++)
        if ((unsigned char)line[i] < 0x20 || line[i] == 0x7f) return 0;
    return 1;
}


/* ---- the .nup's handle ----
   The builder opens the player's .nup read-only (as host/romfs_index.c romfs_os_open does: overlapped, sharing read
   and write) and the confined game inherits that handle (PROC_THREAD_ATTRIBUTE_HANDLE_LIST), its value in
   CLAYSONG_NUP_HANDLE as "0x" and hex digits. So the .nup is read whatever its ACL lets this user change: a .nup the player
   may read but not re-permission (error 5 at its grant) still plays confined. The index's own checks (the .nup's size and
   its TOC's SHA-256) still say whether it is the one the game was built from. A value that is not a handle's (0, a low bit
   set, more than 8 hex digits) is refused, and the game opens the .nup by its path as before */
static inline int sbxw_handle_parse(const char *s, uint64_t *h) {
    if (!s || s[0] != '0' || (s[1] != 'x' && s[1] != 'X') || !s[2]) return 0;
    uint64_t v = 0;
    int digits = 0;
    for (const char *p = s + 2; *p; p++, digits++) {
        const char c = *p;
        const int d = c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1;
        if (d < 0 || digits >= 8) return 0;
        v = v << 4 | (uint64_t)d;
    }
    if (!v || (v & 3)) return 0;
    *h = v;
    return 1;
}

/* ---- what the confined game must read, probed at its start ----
   The builder's hello's "needs" (game_builder_said): paths joined by '|' (a character no Windows name has), each a folder
   (listed) or a file (read).
   The confined game opens each before anything else; one it cannot ends it with SBXW_NEED_EXIT, the path on its stderr,
   and the builder says why it did not start (it never starts unconfined: HOS_SANDBOX=0 does that) */
#define SBXW_NEED_EXIT 72u
#define SBXW_NEEDS_MAX 8192u
/* the next path of list from *at into out: 1, 0 at the end (a path too long for out is skipped) */
static inline int sbxw_needs_next(const char *list, size_t *at, char *out, size_t cap) {
    while (list[*at]) {
        const char *p = list + *at;
        const size_t k = strcspn(p, "|");
        *at += k + (p[k] == '|');
        if (k && k < cap) {
            memcpy(out, p, k), out[k] = 0;
            return 1;
        }
    }
    return 0;
}
