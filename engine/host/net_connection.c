/* The game side's one connection to the mods' network engine (host/net_engine.c): game_host.h's hos_net_* (game/DESIGN.md "Still
   to port", 2). game/crates/api's services::net calls these at the acquire phase, one call at a time, through
   game/crates/host-sys's net module; none waits on the network.

   The connection is opened at the first grant or open, never before: the builder's net channel in a game the sandbox confines
   (bnet_use_builder, set by host/sandbox_linux.c), else the engine in a thread of this process. When the engine goes (a poll
   says -1), the connection is let go, every connection with it, and no new one is opened for 10 s: a grant or an open answers 0
   (no engine) until then. hos_close_finish lets the connection go and waits for the engine's threads (hos_net_finish). */
#include "game_host.h"
#include "net_engine.h"

#include <stdlib.h>
#include <string.h>

/* (how long no new connection is asked for after the engine went) */
#define NET_GONE_NS (10LL * 1000000000LL)

static SRWLOCK lock = SRWLOCK_INIT;   /* (the game side's calls are one at a time; hos_net_finish may come from any thread) */
static BNetConnection *connection_;
static int64_t gone_until;            /* hos_now_ns's clock: no connection before it */
static int finished;                  /* hos_net_finish ran: no connection again */

/* The connection, opened now if it is not: NULL when there is no engine (yet). Under the lock */
static BNetConnection *connection_get(void) {
    if (connection_ || finished) return connection_;
    if (gone_until && hos_now_ns() < gone_until) return NULL;
    gone_until = 0;
    connection_ = bnet_connection_open();
    if (connection_) hos_log("net: the mods' network engine linked (%s)", bnet_available() ? "the network and IPC" : "IPC only");
    return connection_;
}

int hos_net_available(int kind) {
    switch (kind) {
    case HOS_NET_FETCH:
    case HOS_NET_WEBSOCKET:
        return bnet_available() ? 1 : 0;
    case HOS_NET_IPC:
        return bnet_ipc_available() ? 1 : 0;
    default:
        return 0;
    }
}

int hos_net_grant(uint32_t mod, const char *id, int any, int lan, const char *const *origins, int norigins,
                  const char *const *ipc, int nipc) {
    AcquireSRWLockExclusive(&lock);
    /* (withdrawing a grant needs no connection: with none, the engine holds nothing of the mod's) */
    BNetConnection *l = (norigins == 0 && !any && nipc == 0) ? connection_ : connection_get();
    const int r = l ? bnet_grant(l, mod, id ? id : "", any, lan, origins, norigins, ipc, nipc) : 0;
    ReleaseSRWLockExclusive(&lock);
    return r ? 1 : 0;
}

int hos_net_open(uint32_t mod, uint32_t conn, int kind, const char *url, const char *method, const char *headers,
                 const char *protocols, const uint8_t *body, size_t body_len, uint32_t timeout_ms) {
    AcquireSRWLockExclusive(&lock);
    BNetConnection *l = connection_get();
    const int r = l ? bnet_open(l, mod, conn, kind, url, method, headers, protocols, body, body_len, timeout_ms) : 0;
    ReleaseSRWLockExclusive(&lock);
    return r ? 1 : 0;
}

int hos_net_send(uint32_t conn, int binary, const uint8_t *data, size_t n) {
    AcquireSRWLockExclusive(&lock);
    const int r = connection_ ? bnet_send(connection_, conn, binary, data, n) : 0;
    ReleaseSRWLockExclusive(&lock);
    return r ? 1 : 0;
}

int hos_net_close(uint32_t conn, int code, const char *reason) {
    AcquireSRWLockExclusive(&lock);
    const int r = connection_ ? bnet_close(connection_, conn, code, reason ? reason : "") : 0;
    ReleaseSRWLockExclusive(&lock);
    return r ? 1 : 0;
}

int hos_net_poll(HosNetEvent *ev) {
    memset(ev, 0, sizeof *ev);
    AcquireSRWLockExclusive(&lock);
    int r = 0;
    if (connection_) {
        BNetEvent e;
        memset(&e, 0, sizeof e);
        r = bnet_poll(connection_, &e);
        if (r > 0) {
            /* (the same fields, the host's allocations handed over: hos_net_event_free frees them) */
            ev->type = e.type, ev->conn = e.conn, ev->result = e.result, ev->status = e.status, ev->code = e.code;
            ev->binary = e.binary, ev->url = e.url, ev->headers = e.headers, ev->protocol = e.protocol;
            ev->reason = e.reason, ev->data = e.data, ev->len = e.len;
            r = 1;
        } else if (r < 0) {
            /* (the engine went: every connection with it; said once, and no new connection for 10 s) */
            bnet_connection_close(connection_);
            connection_ = NULL;
            gone_until = hos_now_ns() + NET_GONE_NS;
            hos_log("net: the mods' network engine went: every connection closed, no new connection for 10 s");
            r = -1;
        }
    }
    ReleaseSRWLockExclusive(&lock);
    return r;
}

void hos_net_event_free(HosNetEvent *ev) {
    if (!ev) return;
    BNetEvent e;
    memset(&e, 0, sizeof e);
    e.url = ev->url, e.headers = ev->headers, e.protocol = ev->protocol, e.reason = ev->reason, e.data = ev->data;
    bnet_event_free(&e);
    ev->url = ev->headers = ev->protocol = ev->reason = NULL;
    ev->data = NULL;
    ev->len = 0;
}

/* (host/hos_close.c hos_close_finish) The connection let go and the engine's threads waited for, at most 2 s. Nothing when
   no mod used the network */
void hos_net_finish(void) {
    AcquireSRWLockExclusive(&lock);
    const int had = connection_ != NULL;
    if (connection_) bnet_connection_close(connection_);
    connection_ = NULL;
    finished = 1;
    ReleaseSRWLockExclusive(&lock);
    if (had && !bnet_shutdown()) hos_log("net: the mods' network engine did not end within 2 s");
}
