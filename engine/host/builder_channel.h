/* (claysong) The game's channel to the builder that started it (docs/dev/reference/build.md, "The game's channel to its
   builder"; builder/crates/build-core/src/channel.rs gives the ends, build-driver/src/channel.rs serves them): the ends
   claimed at the start and handed to their one owner, the game side's client (game/crates/longshot-game/src/
   builder_connection.rs), which speaks the channel's frames and JSON messages for the whole run.

   One connection, whose game end the builder passes to this process alone: Linux, one AF_UNIX SOCK_SEQPACKET socket of a pair,
   CLAYSONG_BUILDER_CHANNEL "<fd>"; Windows, two anonymous pipes, one each way, "<read>,<write>" (the handle values of the
   builder's replies and of this process's requests).
   bc_claim, at the game's start (hos_main.c, right after the hand-over has read the variable), makes the ends
   close-on-exec (non-inheritable on Windows) and takes the variable out of the environment, so nothing this process
   starts has them; bc_take later hands them to the client. The pure parts below are plain C: tests/test_builder_channel.py
   builds them with builder_channel.c on Linux. */
#pragma once

#define CLAYSONG_BUILDER_CHANNEL "CLAYSONG_BUILDER_CHANNEL"
/* How many numbers CLAYSONG_BUILDER_CHANNEL holds: Linux, the socket; Windows, the two pipes' ends */
#ifdef _WIN32
#define BC_ENDS 2
#else
#define BC_ENDS 1
#endif

/* "<a>" or "<a>,<b>": how many numbers (1, *rd and *wr both a; 2, a and b), 0 when it is not that */
static inline int bc_parse_env(const char *value, long long *rd, long long *wr) {
    long long v[2] = {0, 0};
    int part = 0, digits = 0;
    if (!value) return 0;
    for (const char *p = value;; p++) {
        if (*p >= '0' && *p <= '9') {
            if (v[part] > (1LL << 60)) return 0;
            v[part] = v[part] * 10 + (*p - '0');
            digits++;
        } else if (*p == ',' && part == 0 && digits) {
            part = 1;
            digits = 0;
        } else if (*p == '\0' && digits) {
            break;
        } else {
            return 0;
        }
    }
    *rd = v[0];
    *wr = part ? v[1] : v[0];
    return part + 1;
}

/* The ends from CLAYSONG_BUILDER_CHANNEL made non-inheritable and kept for bc_take, the variable taken out of the
   environment: 1 claimed, 0 none, -1 not usable ends (Linux: not one SOCK_SEQPACKET socket; Windows: not two handles;
   the variable taken out all the same). With the variable gone, what the last call claimed and bc_take has not yet
   taken. */
int bc_claim(void);
/* The claimed ends handed over to their one owner (the game side's client, game/crates/longshot-game/src/builder_connection.rs,
   which says hello and holds the channel for the run): 1 with *rd and *wr set (Linux: the same socket in both, one
   descriptor to close; SIGPIPE ignored when nothing handles it, so a builder that ended is a write error and not the
   game's end), 0 when the game has none (or they were taken), -1 when the variable named no usable ends. */
int bc_take(long long *rd, long long *wr);
