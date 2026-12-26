/* (claysong) The game's channel to its builder: builder_channel.h. The ends the builder passed, claimed and handed over. */
#include "builder_channel.h"

#include <stdint.h>
#include <stdlib.h>

#ifdef _WIN32
#include <windows.h>
#else
#include <fcntl.h>
#include <signal.h>
#include <sys/socket.h>
#endif

/* The end made non-inheritable: 1, 0 when it is no open descriptor or handle (Linux: no SOCK_SEQPACKET socket) */
static int bc_private(long long fd) {
#ifdef _WIN32
    return SetHandleInformation((HANDLE)(intptr_t)fd, HANDLE_FLAG_INHERIT, 0) != 0;
#else
    int flags = fcntl((int)fd, F_GETFD), type = 0;
    socklen_t tn = sizeof type;
    if (flags < 0 || getsockopt((int)fd, SOL_SOCKET, SO_TYPE, &type, &tn) != 0 || type != SOCK_SEQPACKET) return 0;
    return fcntl((int)fd, F_SETFD, flags | FD_CLOEXEC) == 0;
#endif
}

/* What bc_claim found and bc_take has not taken yet: 0 none, 1 the ends below (private), -1 a variable that named no
   usable ends */
static int bc_claimed;
static long long bc_claimed_rd = -1, bc_claimed_wr = -1;

int bc_claim(void) {
    const char *value = getenv(CLAYSONG_BUILDER_CHANNEL);
    long long rd, wr;
    if (!value || !value[0]) return bc_claimed;
    bc_claimed = bc_parse_env(value, &rd, &wr) == BC_ENDS && bc_private(rd) && (rd == wr || bc_private(wr)) ? 1 : -1;
    if (bc_claimed == 1) bc_claimed_rd = rd, bc_claimed_wr = wr;
#ifdef _WIN32
    _putenv_s(CLAYSONG_BUILDER_CHANNEL, "");
#else
    unsetenv(CLAYSONG_BUILDER_CHANNEL);
#endif
    return bc_claimed;
}

int bc_take(long long *rd, long long *wr) {
    const int claimed = bc_claim();
    bc_claimed = 0;   /* (taken: a later bc_take with no new variable has no channel) */
    if (claimed != 1) return claimed;
    *rd = bc_claimed_rd;
    *wr = bc_claimed_wr;
    bc_claimed_rd = bc_claimed_wr = -1;
#ifndef _WIN32
    struct sigaction old;
    if (sigaction(SIGPIPE, NULL, &old) == 0 && old.sa_handler == SIG_DFL) signal(SIGPIPE, SIG_IGN);
#endif
    return 1;
}
