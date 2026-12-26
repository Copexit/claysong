/* (claysong) Mods' network (Modding API spec 9.4, 12.7): WebSockets and HTTPS made for script mods by the network builder,
   and the connection the game talks to it over. host/net_engine.c is the engine (TLS through the system's own library: libcurl,
   loaded at run time, on Linux; WinHTTP on Windows) and its messages; game/crates/api's services::net is the game's side (claysong/net:
   the mods' grants, limits and promises), over host/net_connection.c. docs/dev/reference/net-engine.md describes the messages and the rules for contributors;
   docs/modding/net.md is the authors' guide.

   The engine holds each mod's granted origins and enforces them itself: the game's side only names a mod by its number
   and a URL, and the engine refuses an origin the mod was not granted, an address on the player's own network without
   net.lan, a redirect to an origin not granted, and anything past the limits. What it checks it checks again, whoever
   asks: a game whose script runtime was taken over can ask, and is refused the same way.

   Where the engine runs:
     - in the builder whenever a builder serves the game (the Rust port, builder/crates/net-broker, build_driver::net): the
       game asks for a channel of its own (the builder's `net_channel`, game/game.h game_builder_net_channel) and the
       builder serves these messages on it, each grant held to what the mod's own manifest declares, which the builder
       reads itself: a grant wider than that, or for an id no manifest has, grants nothing;
     - otherwise (HOS_SANDBOX=0: a game the builder did not confine), on a thread of the game process (bnet_connection_open's
       in-process engine), over the same messages.
   docs/dev/reference/net-engine.md#what-runs-where.

   Plain C; every function is safe to call from the game's main thread at any time and never blocks on the network. */
#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ---- limits (spec 9.4), per mod ---- */
#define BNET_CONNECTIONS 8                  /* open sockets and requests in flight, together */
#define BNET_MESSAGE_MAX (1u << 20)         /* bytes of one WebSocket message, a request's body or a response's body */
#define BNET_RATE (1u << 20)                /* bytes a second, each way */
#define BNET_REDIRECTS 5                    /* a fetch follows at most this many, each checked against the grant again */
#define BNET_URL_MAX 2048u
#define BNET_HEADERS_MAX (16u << 10)        /* a request's or a response's headers, as "name: value\n" lines */
#define BNET_ORIGINS_MAX 64                 /* origins one mod may be granted */
#define BNET_TIMEOUT_MAX_MS 120000u
#define BNET_SEND_SLACK 2u                  /* the engine closes a WebSocket past BNET_RATE * this in its own second (the game
                                               refuses past BNET_RATE first; the two seconds are not aligned) */

/* ---- claysong/ipc's limits (docs/modding/ipc.md), per mod: a local endpoint (host/ipc_endpoint.h) ---- */
#define BNET_IPC_CONNECTIONS 4              /* local connections open at once (beside the network's) */
/* the whole engine's, whatever mod numbers the game sends: its grants kept, and its connections (each a thread) open */
#define BNET_GRANTS_MAX 256
#define BNET_ENGINE_CONNECTIONS 64
#define BNET_IPC_MESSAGE_MAX 65536u         /* bytes of one send, and of one DATA the engine reads */
#define BNET_IPC_RATE 262144u               /* bytes a second, each way */
#define BNET_IPC_CONNECTS 40                /* connect attempts ... */
#define BNET_IPC_CONNECTS_WINDOW_MS 10000u  /* ... in this many ms */
#define BNET_IPC_PATTERNS_MAX 32            /* patterns one mod may be granted (its manifest's "ipc") */
#define BNET_IPC_TIMEOUT_MS 2000u           /* a connect waits this long when the open gives no timeout */

/* BNET_IPC: a local endpoint (claysong/ipc): its url is the endpoint ("unix:$XDG_RUNTIME_DIR/app-ipc-0", "pipe:x"),
   its bytes move both ways as DATA (always binary) and SEND, and CLOSED ends it. It needs no TLS library */
enum { BNET_FETCH = 0, BNET_WEBSOCKET = 1, BNET_IPC = 2 };

/* Results (a BNetEvent's result; NetError's reason in the script) */
enum {
    BNET_OK = 0,
    BNET_E_REFUSED = 1,      /* the origin is not one the mod was granted (or not wss:/https:) */
    BNET_E_ADDRESS = 2,      /* the host resolves to a loopback, private or local-scope address, and the mod has no net.lan */
    BNET_E_REDIRECT = 3,     /* a redirect to an origin not granted, or too many */
    BNET_E_FAILED = 4,       /* tried, and it failed: DNS, TCP, TLS, the handshake, the server closed */
    BNET_E_TIMEOUT = 5,
    BNET_E_LIMIT = 6,        /* a limit: too many connections, a message or body too big */
    BNET_E_UNAVAILABLE = 7,  /* no engine: no libcurl with WebSocket support on this system, or no builder */
    BNET_E_RESULT_COUNT
};
/* "refused", "address", ... (NetError's reason), "ok" for BNET_OK */
const char *bnet_result_name(int result);

/* ---- the game's connection to the engine ---- */

typedef struct BNetConnection BNetConnection;

/* Whether an engine can be had here: libcurl and its functions found (Linux), WinHTTP's WebSocket functions found
   (Windows 8 and later). It only loads and looks: nothing of libcurl (and no TLS library) is initialised. Cheap after the
   first call */
int bnet_available(void);
/* Whether claysong/ipc's local connections can be had here: in a run the sandbox set out to confine, a builder serves it
   (as bnet_available); else always, the in-process engine needing no libcurl for them (bnet_connection_open) */
int bnet_ipc_available(void);

/* The connection: the builder's net channel in a run the sandbox set out to confine (bnet_use_builder), else the in-process engine
   on a thread of its own (started here, with no TLS library too: claysong/ipc's local connections need none, and a fetch
   or a WebSocket is then refused "unavailable" at its open). NULL when neither can be had.
   A connection may be opened again after one was closed or died */
BNetConnection *bnet_connection_open(void);
/* Lets the connection go, at once: it never waits for the engine or its connections. The engine sees the connection closed at its
   next look, closes every connection, and its threads end and free what they hold by themselves. l is freed */
void bnet_connection_close(BNetConnection *l);
/* At the process's exit, after the last bnet_connection_close: every engine still running told to stop, and its threads waited
   for, at most 2 s. 1 when none is left running (libcurl is never cleaned up: a thread may still hold it) */
int bnet_shutdown(void);

/* What one mod may reach: its granted origins ("wss://host[:port]", "https://host[:port]", lower case, as the manifest
   writes them), whether it holds net:* (any origin) and net.lan. n == 0 with any == 0: the mod has none (its connections
   are closed), and its local endpoints (claysong/ipc: the patterns of its manifest's "ipc", host/ipc_endpoint.h; nipc 0:
   none). Replaces what the mod had. id: the mod's id ("owner/name", "system/<name>"), at most BNET_ID_MAX bytes: the
   builder's engine reads that id's mod.toml itself and refuses a grant wider than it declares (the mod then holds nothing,
   its connections are closed, and its opens are refused saying why); the in-process engine takes the grant as it is. 1 sent */
int bnet_grant(BNetConnection *l, uint32_t mod, const char *id, int any, int lan, const char *const *origins, int n,
               const char *const *ipc, int nipc);

/* A connection for a mod: conn is the game's number for it (unique while it lives, never 0). kind BNET_FETCH: method
   ("GET"...), headers ("name: value\n" lines, may be NULL), body (may be NULL), timeout_ms (whole request). BNET_WEBSOCKET:
   protocols ("a, b", may be NULL), timeout_ms (the handshake). 1 sent; the answer is a BNET_EV_OPENED event */
int bnet_open(BNetConnection *l, uint32_t mod, uint32_t conn, int kind, const char *url, const char *method, const char *headers,
              const char *protocols, const uint8_t *body, size_t body_len, uint32_t timeout_ms);
/* A WebSocket message (binary or text: text is UTF-8 the game checked), or a local connection's bytes (binary): 1 sent
   (queued by the engine, in order; a local connection's before it is connected too) */
int bnet_send(BNetConnection *l, uint32_t conn, int binary, const uint8_t *data, size_t n);
/* Closes a connection (a WebSocket with code and reason; a fetch is abandoned). A BNET_EV_CLOSED follows */
int bnet_close(BNetConnection *l, uint32_t conn, int code, const char *reason);

enum {
    BNET_EV_OPENED = 1,   /* result; a fetch: status, url (after redirects), headers; a WebSocket: protocol, url */
    BNET_EV_DATA = 2,     /* a WebSocket message (binary or not), or a fetch's whole body (once, before CLOSED) */
    BNET_EV_CLOSED = 3,   /* the end: result (BNET_OK for a clean end), code and reason (a WebSocket's close) */
};
typedef struct {
    int type;              /* BNET_EV_* */
    uint32_t conn;
    int result;            /* BNET_OK or BNET_E_* */
    int status;            /* (OPENED, fetch) the HTTP status */
    int code;              /* (CLOSED, WebSocket) the close code; 1006 when it was not closed cleanly */
    int binary;            /* (DATA) a binary message */
    char *url;             /* (OPENED) malloc'd, or NULL */
    char *headers;         /* (OPENED, fetch) "name: value\n" lines, names in lower case; malloc'd, or NULL */
    char *protocol;        /* (OPENED, WebSocket) the protocol the server chose; malloc'd, or NULL */
    char *reason;          /* (CLOSED) the close reason, or what failed, for the log and NetError's message; malloc'd, or NULL */
    uint8_t *data;         /* (DATA) malloc'd */
    size_t len;
} BNetEvent;
/* The next event from the engine, without waiting: 1 (free it with bnet_event_free), 0 none now, -1 the connection is dead (the
   engine has gone, or a frame broke the framing): every later call says -1; close it and open another. A message of one
   connection the game cannot read fails only that connection: a CLOSED with BNET_E_FAILED for it, and nothing more of it
   (the engine is told to close it). Every connection's events end with exactly one CLOSED */
int bnet_poll(BNetConnection *l, BNetEvent *ev);
void bnet_event_free(BNetEvent *ev);

/* ---- the rules, plain functions (the engine's and the tests') ---- */

/* An origin of a URL: "wss://host[:port]" or "https://host[:port]" (the scheme and host lower-cased, the default port
   dropped), the rest of the URL after it in *rest. 1, or 0 when the URL is not wss:/https: or not well formed (no
   userinfo, no spaces or control characters, a host of letters, digits, '-' and '.', or a bracketed IPv6 literal) */
int bnet_origin_of(const char *url, char *origin, size_t cap, const char **rest);
/* Whether a URL's origin is one of origins (or any): 1, 0 */
int bnet_origin_granted(const char *url, int any, const char *const *origins, int n);
/* Whether an address (AF_INET's 4 bytes or AF_INET6's 16) is one only net.lan reaches: loopback, private (10/8,
   172.16/12, 192.168/16, 100.64/10, 198.18/15, fc00::/7, fec0::/10, 64:ff9b:1::/48), local-scope (169.254/16, fe80::/10),
   unspecified, multicast, broadcast and reserved, and IPv4 inside IPv6 (::ffff:a.b.c.d, ::ffff:0:a.b.c.d, 64:ff9b::/96,
   ::a.b.c.d) by the IPv4 rule. 1 such an address. (A home network on global IPv6 addresses is not one it can know) */
int bnet_address_local(int family, const uint8_t *addr);
/* An address as text ("1.2.3.4", "::1", "[::1]", "fe80::1%3"): 1 when a connection to it is refused (only net.lan reaches
   it and lan is 0, or it is not an address). Windows checks the address WinHTTP connected to with it */
int bnet_peer_refused(const char *text, int lan);
/* The CURLOPT_RESOLVE entry that pins host:port to the address checked ("host:port:addr", an IPv6 address in brackets): 1,
   or 0 when the host is an address itself (nothing to pin) or it does not fit */
int bnet_resolve_entry(const char *host, int port, const char *addr, char *out, size_t cap);
/* One hop's checks, every hop of a fetch and a WebSocket's one: the URL's scheme for kind, the origin granted (any, or one
   of origins), the host looked up, and every address it has checked against the address rule (lan: the mod holds
   net.lan). BNET_OK with host, *port and addr (the first address, the one pinned), else a BNET_E_* with why */
int bnet_hop_check(const char *url, int kind, int any, int lan, const char *const *origins, int n, char *host, size_t hcap,
                   int *port, char *addr, size_t acap, char *why, size_t wcap);
/* A fetch's response at hop (0 the first) with this status and Location: -1 it is the answer (no redirect); BNET_OK to
   follow, with next and method (a 303, and a 301 or 302 for anything but GET and HEAD, become a GET; *keep_body 0 then);
   BNET_E_REDIRECT when it may not be followed (more than BNET_REDIRECTS, a Location that does not join, not https:, or an
   origin not granted: any, origins) */
int bnet_redirect_step(const char *url, int status, const char *location, int hop, int any, const char *const *origins,
                       int n, char *method, size_t method_cap, int *keep_body, char *next, size_t cap);
/* Text the engine sends, made what the game's reader takes: each control character (but '\n' when keep_newlines) and DEL
   a space, cut at a character's start to cap - 1 bytes. Its length */
size_t bnet_clean(char *dst, size_t cap, const char *src, size_t n, int keep_newlines);
/* A response's header line kept as "name: value\n" (the name a token, in lower case; the value trimmed, its control
   characters and DEL spaces): its length, or 0 when it is dropped (no token name) or does not fit */
int bnet_header_keep(const char *line, size_t n, char *out, size_t cap);
/* A mod's rate second: started again (both directions at 0) once a second has passed since *window */
void bnet_rate_roll(uint64_t *window, uint64_t used[2], uint64_t now);
/* Whether the engine lets a WebSocket send n more bytes after used in its second (BNET_RATE * BNET_SEND_SLACK) */
int bnet_send_allowed(uint64_t used, size_t n);

/* (claysong/ipc) An endpoint as the engine reaches it (host/ipc_endpoint.h): "unix:" a path, its variable put in from the
   environment, into path; "pipe:" a name as \\.\pipe\<name> (Windows). BNET_OK, BNET_E_UNAVAILABLE (a variable unset,
   empty or not an absolute path; unix: on Windows, pipe: elsewhere) or BNET_E_FAILED (not an endpoint, or too long for a
   socket's path), with why */
int bnet_ipc_resolve(const char *endpoint, char *path, size_t cap, char *why, size_t wcap);
/* (claysong/ipc) Whether the engine opens this endpoint at all: one of the patterns this build's system mods declare
   (game/game.h's game_system_ipc, the system mods' mod.toml "ipc"), whatever a grant says */
int bnet_ipc_allowed(const char *endpoint);
#ifdef BNET_IPC_TEST
/* (a test's only) a pattern the engine opens beside the build's */
void bnet_ipc_allow_test(const char *pattern);
#endif

/* The URL a redirect's Location names (absolute, "//host/...", "/path", or relative to base): 1, or 0 when it does not fit */
int bnet_url_join(const char *base, const char *loc, char *out, size_t cap);
/* A request's headers ("name: value\n" lines) a mod may set: token names, values without control characters, and none of
   the network's own (host, content-length, transfer-encoding, connection, upgrade, te, trailer, expect, keep-alive,
   proxy-*, sec-websocket-*). 1, or 0 with why */
int bnet_headers_ok(const char *headers, char *why, size_t cap);
/* A fetch's method (GET, HEAD, POST, PUT, PATCH, DELETE; n == 0 is GET), and that GET and HEAD carry no body: 1 */
int bnet_method_ok(const char *method, size_t n, int has_body);

/* ---- the builder's engine ---- */

/* (the game, host/sandbox_linux.c's hos_builder_launch, and on Windows host/sandbox_windows.c in the AppContainer: a run the sandbox
   set out to confine) every connection from now on is the builder's: running says whether a builder serves this process, channel
   asks it for a net channel (Linux its fd, Windows its pipe handle's value; -1 none). bnet_connection_open
   then gives a connection over that channel or NULL, never the in-process engine; bnet_available is running's answer */
void bnet_use_builder(int (*running)(void), int (*channel)(void));
#ifdef __linux__
/* (the game) a connection over the builder's net channel fd (taken: closed with the connection). Its sends never wait: what the socket
   cannot take now is kept, in order, and sent at the next call (16 MiB at most; past it the connection is dead) */
BNetConnection *bnet_connection_from_fd(int fd);
#endif
#ifdef _WIN32
/* (Windows, the confined game: host/sandbox_windows.c) a connection over the builder's net channel (a message-mode pipe HANDLE, taken) */
BNetConnection *bnet_connection_from_handle(void *h);
#endif

#ifdef __cplusplus
}
#endif
