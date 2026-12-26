/* (claysong) Mods' network engine and the game's connection to it: what host/net_engine.h promises, docs/dev/reference/net-engine.md explains.

   One engine serves one channel: the game's connection. It reads the game's messages (host/net_frame.h) on one thread,
   keeps each mod's grant, and runs every connection on a thread of its own, which does the connection's I/O with the
   system's TLS (libcurl on Linux, loaded at run time; WinHTTP on Windows) and sends its events back. The rules (origins,
   addresses, redirects, limits) are checked here, on the engine's side, whatever the game asked.

   Nothing here waits on the caller's thread for the engine's own: closing a connection only tells the engine, whose threads
   finish and free what they hold by themselves (bnet_shutdown, at the process's exit, is the one call that waits, and only
   for a bounded time). */
#if !defined(_WIN32) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE
#endif
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <winhttp.h>
#else
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#endif

#include "net_engine.h"
#include "net_frame.h"
#include "ipc_endpoint.h"
#include "../game/game.h"   /* (game_system_ipc: the build's system mods' endpoints, the only ones the engine opens) */

#include <ctype.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define RX 0   /* rate directions: what the engine receives for a mod, what it sends for it */
#define TX 1
#define OUT_QUEUE_MAX (4u * BNET_MESSAGE_MAX)   /* a WebSocket's messages waiting to go out */
#define TO_GAME_MAX ((size_t)64 << 20)          /* (in-process) bytes of frames waiting for the game before the engine waits */
#define GAME_OUT_MAX ((size_t)16 << 20)         /* (the game's end of a builder's channel) bytes of frames waiting for the builder
                                                   to read them: past it the connection ends */
#define ENGINE_SEND_WAIT_MS 10000               /* (the builder's end) how long a frame waits for a game that does not read */
#define CLOSE_WAIT_MS 2000u     /* how long a close we started waits for the server's */
#define WS_BUF (64u << 10)
#define SHUTDOWN_WAIT_MS 2000u

static const char UNREADABLE[] = "the network engine sent a message the game could not read";

/* ---- results ---- */

const char *bnet_result_name(int result) {
    static const char *const names[BNET_E_RESULT_COUNT] = {"ok", "refused", "address", "redirect", "failed", "timeout",
                                                            "limit", "unavailable"};
    return result >= 0 && result < BNET_E_RESULT_COUNT ? names[result] : "failed";
}

/* ---- the rules ---- */

static int lower_ascii(int c) { return c >= 'A' && c <= 'Z' ? c - 'A' + 'a' : c; }
static int token_char(int c) { return c > 0 && c < 0x80 && (isalnum(c) || strchr("!#$%&'*+-.^_`|~", c)); }

int bnet_origin_of(const char *url, char *origin, size_t cap, const char **rest) {
    if (!url) return 0;
    const size_t len = strlen(url);
    if (!len || len > BNET_URL_MAX) return 0;
    for (size_t i = 0; i < len; i++) {
        const unsigned char c = (unsigned char)url[i];
        if (c <= 0x20 || c >= 0x7f || c == '\\') return 0;   /* (an IDN host is written in punycode) */
    }
    char low[9];
    size_t k = 0;
    for (; k < 8 && url[k]; k++) low[k] = (char)lower_ascii((unsigned char)url[k]);
    low[k] = 0;
    const char *p, *scheme;
    if (!strncmp(low, "wss://", 6)) p = url + 6, scheme = "wss://";
    else if (!strncmp(low, "https://", 8)) p = url + 8, scheme = "https://";
    else return 0;
    const char *end = p + strcspn(p, "/?#");
    char host[260];
    size_t hn = 0;
    const char *q = p;
    if (memchr(p, '@', (size_t)(end - p))) return 0;   /* (no userinfo) */
    if (*q == '[') {   /* an IPv6 literal */
        const char *close = memchr(q, ']', (size_t)(end - q));
        if (!close || close - q < 3 || close - q > 46) return 0;
        for (const char *c = q + 1; c < close; c++)
            if (!isxdigit((unsigned char)*c) && *c != ':' && *c != '.') return 0;
        for (const char *c = q; c <= close; c++) host[hn++] = (char)lower_ascii((unsigned char)*c);
        q = close + 1;
    } else {
        while (q < end && *q != ':') {
            const int c = lower_ascii((unsigned char)*q);
            if (!((c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '-' || c == '.')) return 0;
            if (hn >= 253) return 0;
            host[hn++] = (char)c;
            q++;
        }
        if (!hn || host[0] == '.' || host[0] == '-' || host[hn - 1] == '.' || host[hn - 1] == '-') return 0;
        for (size_t i = 0; i + 1 < hn; i++)
            if (host[i] == '.' && host[i + 1] == '.') return 0;
    }
    host[hn] = 0;
    unsigned long port = 443;
    if (q < end) {
        if (*q != ':' || q + 1 == end) return 0;
        port = 0;
        for (q++; q < end; q++) {
            if (*q < '0' || *q > '9' || port > 65535) return 0;
            port = port * 10 + (unsigned long)(*q - '0');
        }
        if (!port || port > 65535) return 0;
    }
    int n = port == 443 ? snprintf(origin, cap, "%s%s", scheme, host) : snprintf(origin, cap, "%s%s:%lu", scheme, host, port);
    if (n < 0 || (size_t)n >= cap) return 0;
    if (rest) *rest = end;
    return 1;
}

int bnet_origin_granted(const char *url, int any, const char *const *origins, int n) {
    char want[300], have[300];
    const char *rest;
    if (!bnet_origin_of(url, want, sizeof want, &rest)) return 0;
    if (any) return 1;
    for (int i = 0; i < n; i++) {
        const char *r2;
        if (origins && origins[i] && bnet_origin_of(origins[i], have, sizeof have, &r2) && !*r2 && !strcmp(want, have)) return 1;
    }
    return 0;
}

static int v4_local(const uint8_t *a) {
    if (a[0] == 0 || a[0] == 10 || a[0] == 127) return 1;                 /* this network, private, loopback */
    if (a[0] == 100 && (a[1] & 0xC0) == 64) return 1;                      /* 100.64/10, shared address space */
    if (a[0] == 169 && a[1] == 254) return 1;                              /* local-scope */
    if (a[0] == 172 && (a[1] & 0xF0) == 16) return 1;                      /* 172.16/12 */
    if (a[0] == 192 && a[1] == 168) return 1;                              /* 192.168/16 */
    if (a[0] == 192 && a[1] == 0 && a[2] == 0) return 1;                   /* 192.0.0/24, protocol assignments */
    if (a[0] == 192 && a[1] == 88 && a[2] == 99) return 1;                 /* 192.88.99/24, the old 6to4 relays */
    if (a[0] == 198 && (a[1] & 0xFE) == 18) return 1;                      /* 198.18/15, benchmarking (and some LANs) */
    if (a[0] >= 224) return 1;                                             /* multicast, reserved, broadcast */
    return 0;
}

int bnet_address_local(int family, const uint8_t *a) {
    if (family == 4) return v4_local(a);
    if (family != 6) return 1;
    static const uint8_t zero[16];
    if (!memcmp(a, zero, 15) && (a[15] == 0 || a[15] == 1)) return 1;     /* :: and ::1 */
    if ((a[0] & 0xFE) == 0xFC) return 1;                                   /* fc00::/7, unique local */
    if (a[0] == 0xFE && (a[1] & 0xC0) == 0x80) return 1;                   /* fe80::/10, local-scope */
    if (a[0] == 0xFE && (a[1] & 0xC0) == 0xC0) return 1;                   /* fec0::/10, the old site-local */
    if (a[0] == 0xFF) return 1;                                            /* multicast */
    if (a[0] == 0x20 && a[1] == 0x02) return v4_local(a + 2);              /* 2002::/16, 6to4: its embedded IPv4 */
    static const uint8_t nat64_local[6] = {0, 0x64, 0xFF, 0x9B, 0, 1};
    if (!memcmp(a, nat64_local, 6)) return 1;                              /* 64:ff9b:1::/48, a network's own NAT64 */
    static const uint8_t mapped[12] = {0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF};
    static const uint8_t translated[12] = {0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0, 0};
    static const uint8_t nat64[12] = {0, 0x64, 0xFF, 0x9B, 0, 0, 0, 0, 0, 0, 0, 0};
    if (!memcmp(a, mapped, 12) || !memcmp(a, translated, 12) || !memcmp(a, nat64, 12) || !memcmp(a, zero, 12))
        return v4_local(a + 12);   /* (::ffff:a.b.c.d, ::ffff:0:a.b.c.d, 64:ff9b::a.b.c.d, ::a.b.c.d) */
    return 0;
}

int bnet_peer_refused(const char *text, int lan) {
    char a[64];
    size_t n = text ? strlen(text) : 0;
    if (n && text[0] == '[') text++, n--;
    if (!n || n >= sizeof a) return 1;
    memcpy(a, text, n);
    a[n] = 0;
    a[strcspn(a, "]%")] = 0;
    uint8_t b[16];
    int fam = 0;
    if (inet_pton(AF_INET, a, b) == 1) fam = 4;
    else if (inet_pton(AF_INET6, a, b) == 1) fam = 6;
    if (!fam) return 1;
    return bnet_address_local(fam, b) && !lan;
}

int bnet_url_join(const char *base, const char *loc, char *out, size_t cap) {
    const char *p = loc;
    while (isalpha((unsigned char)*p) || *p == '+' || *p == '-' || *p == '.') p++;
    if (p > loc && *p == ':') return snprintf(out, cap, "%s", loc) < (int)cap;
    if (loc[0] == '/' && loc[1] == '/') {
        const char *colon = strchr(base, ':');
        if (!colon) return 0;
        return snprintf(out, cap, "%.*s:%s", (int)(colon - base), base, loc) < (int)cap;
    }
    const char *auth = strstr(base, "://");
    if (!auth) return 0;
    auth += 3;
    const char *path = auth + strcspn(auth, "/?#");
    if (loc[0] == '/') return snprintf(out, cap, "%.*s%s", (int)(path - base), base, loc) < (int)cap;
    const char *pend = path + strcspn(path, "?#");
    if (loc[0] == '?' || loc[0] == '#' || !loc[0])
        return snprintf(out, cap, "%.*s%s", (int)((loc[0] == '#' ? pend + strcspn(pend, "#") : pend) - base), base, loc) < (int)cap;
    const char *slash = pend;
    while (slash > path && slash[-1] != '/') slash--;
    if (slash == path) return snprintf(out, cap, "%.*s/%s", (int)(path - base), base, loc) < (int)cap;
    return snprintf(out, cap, "%.*s%s", (int)(slash - base), base, loc) < (int)cap;
}

int bnet_redirect_step(const char *url, int status, const char *location, int hop, int any, const char *const *origins,
                       int n, char *method, size_t method_cap, int *keep_body, char *next, size_t cap) {
    if (!(status == 301 || status == 302 || status == 303 || status == 307 || status == 308) || !location || !*location)
        return -1;
    if (hop + 1 > BNET_REDIRECTS) return BNET_E_REDIRECT;
    if (!bnet_url_join(url, location, next, cap)) return BNET_E_REDIRECT;
    char origin[300];
    const char *rest;
    if (!bnet_origin_of(next, origin, sizeof origin, &rest) || strncmp(origin, "https://", 8) ||
        !bnet_origin_granted(next, any, origins, n))
        return BNET_E_REDIRECT;
    const int head = !strcmp(method, "HEAD");
    if ((status == 303 && !head) || ((status == 301 || status == 302) && !head && strcmp(method, "GET"))) {
        snprintf(method, method_cap, "GET");
        *keep_body = 0;
    } else if (status == 303 || status == 301 || status == 302) {
        *keep_body = 0;   /* (a GET or HEAD has none anyway) */
    }
    return BNET_OK;
}

int bnet_headers_ok(const char *h, char *why, size_t cap) {
    static const char *const refused[] = {"host", "content-length", "transfer-encoding", "connection", "upgrade", "te",
                                          "trailer", "expect", "keep-alive", "proxy-authorization", "proxy-connection"};
    if (!h) return 1;
    if (strlen(h) > BNET_HEADERS_MAX) return snprintf(why, cap, "the headers are longer than %u bytes", BNET_HEADERS_MAX), 0;
    for (const char *line = h; *line;) {
        const char *nl = strchr(line, '\n');
        const size_t n = nl ? (size_t)(nl - line) : strlen(line);
        if (n) {
            const char *colon = memchr(line, ':', n);
            if (!colon || colon == line) return snprintf(why, cap, "a header line is not \"name: value\""), 0;
            char name[64];
            const size_t k = (size_t)(colon - line);
            if (k >= sizeof name) return snprintf(why, cap, "a header's name is too long"), 0;
            for (size_t i = 0; i < k; i++) {
                const unsigned char c = (unsigned char)line[i];
                if (!token_char(c)) return snprintf(why, cap, "a header's name is not a token"), 0;
                name[i] = (char)lower_ascii(c);
            }
            name[k] = 0;
            for (size_t i = k + 1; i < n; i++) {
                const unsigned char c = (unsigned char)line[i];
                if ((c < 0x20 && c != '\t') || c == 0x7f) return snprintf(why, cap, "the header %s has a control character", name), 0;
            }
            for (size_t i = 0; i < sizeof refused / sizeof refused[0]; i++)
                if (!strcmp(name, refused[i])) return snprintf(why, cap, "the header %s is the network's own", name), 0;
            if (!strncmp(name, "sec-websocket-", 14) || !strncmp(name, "proxy-", 6))
                return snprintf(why, cap, "the header %s is the network's own", name), 0;
        }
        line += n + (nl ? 1 : 0);
    }
    return 1;
}

int bnet_method_ok(const char *method, size_t n, int has_body) {
    static const char *const methods[] = {"GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"};
    if (!n) return !has_body;
    for (int i = 0; i < 6; i++)
        if (strlen(methods[i]) == n && !memcmp(method, methods[i], n)) return !(has_body && i < 2);
    return 0;
}

size_t bnet_clean(char *dst, size_t cap, const char *src, size_t n, int keep_newlines) {
    if (!cap) return 0;
    size_t k = n < cap - 1 ? n : cap - 1;
    if (k < n)
        while (k && ((unsigned char)src[k] & 0xC0) == 0x80) k--;   /* (cut at a character's start) */
    for (size_t i = 0; i < k; i++) {
        const unsigned char c = (unsigned char)src[i];
        dst[i] = (c < 0x20 && !(keep_newlines && c == '\n')) || c == 0x7f ? ' ' : (char)c;
    }
    dst[k] = 0;
    return k;
}

int bnet_header_keep(const char *line, size_t n, char *out, size_t cap) {
    while (n && (line[n - 1] == '\r' || line[n - 1] == '\n')) n--;
    const char *colon = memchr(line, ':', n);
    if (!colon || colon == line) return 0;
    const size_t k = (size_t)(colon - line);
    if (k > 127) return 0;
    for (size_t i = 0; i < k; i++)
        if (!token_char((unsigned char)line[i])) return 0;
    const char *v = colon + 1;
    size_t vn = n - k - 1;
    while (vn && (*v == ' ' || *v == '\t')) v++, vn--;
    while (vn && (v[vn - 1] == ' ' || v[vn - 1] == '\t')) vn--;
    if (k + 2 + vn + 2 > cap) return 0;
    size_t o = 0;
    for (size_t i = 0; i < k; i++) out[o++] = (char)lower_ascii((unsigned char)line[i]);
    out[o++] = ':', out[o++] = ' ';
    o += bnet_clean(out + o, cap - o - 1, v, vn, 0);
    out[o++] = '\n';
    out[o] = 0;
    return (int)o;
}

int bnet_resolve_entry(const char *host, int port, const char *addr, char *out, size_t cap) {
    unsigned char probe[16];
    if (!host || !*host || !addr || !*addr || inet_pton(AF_INET, host, probe) == 1 || inet_pton(AF_INET6, host, probe) == 1)
        return 0;   /* (an address already: nothing to pin) */
    const int n = snprintf(out, cap, strchr(addr, ':') ? "%s:%d:[%s]" : "%s:%d:%s", host, port, addr);
    return n > 0 && (size_t)n < cap;
}

void bnet_rate_roll(uint64_t *window, uint64_t used[2], uint64_t now) {
    if (now - *window >= 1000) *window = now, used[RX] = used[TX] = 0;
}

int bnet_send_allowed(uint64_t used, size_t n) { return used + n <= (uint64_t)BNET_RATE * BNET_SEND_SLACK; }

/* ---- claysong/ipc: local endpoints (host/ipc_endpoint.h) ---- */

#ifdef _WIN32
#define IPC_PATH_MAX 300u
#else
#define IPC_PATH_MAX sizeof(((struct sockaddr_un *)0)->sun_path)
#endif

int bnet_ipc_resolve(const char *e, char *path, size_t cap, char *why, size_t wcap) {
    if (cap) path[0] = 0;
    if (!ipc_endpoint_ok(e)) return snprintf(why, wcap, "not a local endpoint"), BNET_E_FAILED;
    if (!strncmp(e, "unix:", 5)) {
#ifdef _WIN32
        (void)cap;
        return snprintf(why, wcap, "%s: a unix: endpoint is not reached on Windows (its programs answer on pipe:)", e),
               BNET_E_UNAVAILABLE;
#else
        const char *rest = e + 5;
        size_t vn = 0;
        if (*rest == '/') {
            if (strlen(rest) >= cap || strlen(rest) >= IPC_PATH_MAX) return snprintf(why, wcap, "%s: the path is too long", e), BNET_E_FAILED;
            snprintf(path, cap, "%s", rest);
            return BNET_OK;
        }
        if (!ipc_var_at(rest, &vn)) return snprintf(why, wcap, "not a local endpoint"), BNET_E_FAILED;
        char name[32];
        snprintf(name, sizeof name, "%.*s", (int)vn - 1, rest + 1);
        const char *v = getenv(name);
        if (!v || v[0] != '/') return snprintf(why, wcap, "$%s is not set (or not an absolute path) here", name), BNET_E_UNAVAILABLE;
        size_t k = strlen(v);
        while (k > 1 && v[k - 1] == '/') k--;   /* ("/run/user/1000/" + "/x": one slash) */
        const int n = snprintf(path, cap, "%.*s%s", (int)k, v, rest + vn);
        if (n < 0 || (size_t)n >= cap || (size_t)n >= IPC_PATH_MAX) {
            if (cap) path[0] = 0;
            return snprintf(why, wcap, "%s: the path is too long for a socket", e), BNET_E_FAILED;
        }
        return BNET_OK;
#endif
    }
#ifdef _WIN32
    const int n = snprintf(path, cap, "\\\\.\\pipe\\%s", e + 5);
    if (n < 0 || (size_t)n >= cap) return snprintf(why, wcap, "%s: too long", e), BNET_E_FAILED;
    return BNET_OK;
#else
    return snprintf(why, wcap, "%s: a pipe: endpoint is a Windows named pipe", e), BNET_E_UNAVAILABLE;
#endif
}

#ifdef BNET_IPC_TEST
static char *test_allowed[8];
void bnet_ipc_allow_test(const char *pattern) {
    for (int i = 0; i < 8; i++)
        if (!test_allowed[i]) {
            if ((test_allowed[i] = (char *)malloc(strlen(pattern) + 1))) strcpy(test_allowed[i], pattern);
            return;
        }
}
#endif

int bnet_ipc_allowed(const char *e) {
    const char *p = NULL;
    for (int i = 0; game_system_ipc(i, &p); i++)
        if (p && ipc_endpoint_matches(p, e)) return 1;
#ifdef BNET_IPC_TEST
    for (int i = 0; i < 8; i++)
        if (test_allowed[i] && ipc_endpoint_matches(test_allowed[i], e)) return 1;
#endif
    return 0;
}

static int sockets_ready(void) {
#ifdef _WIN32
    static SRWLOCK once = SRWLOCK_INIT;
    static int done, ok;
    AcquireSRWLockExclusive(&once);
    if (!done) {
        WSADATA wsa;
        done = 1, ok = WSAStartup(MAKEWORD(2, 2), &wsa) == 0;
    }
    ReleaseSRWLockExclusive(&once);
    return ok;
#else
    return 1;
#endif
}

int bnet_hop_check(const char *url, int kind, int any, int lan, const char *const *origins, int n, char *host, size_t hcap,
                   int *port, char *addr, size_t acap, char *why, size_t wcap) {
    char origin[300];
    const char *rest;
    if (acap) addr[0] = 0;
    if (hcap) host[0] = 0;
    if (!bnet_origin_of(url, origin, sizeof origin, &rest)) return snprintf(why, wcap, "not a wss: or https: URL"), BNET_E_REFUSED;
    const char *want = kind == BNET_WEBSOCKET ? "wss://" : "https://";
    if (strncmp(origin, want, strlen(want)))
        return snprintf(why, wcap, "a %s goes to a %s URL", kind == BNET_WEBSOCKET ? "WebSocket" : "fetch", want), BNET_E_REFUSED;
    if (!bnet_origin_granted(url, any, origins, n))
        return snprintf(why, wcap, "%s is not an origin the mod was granted", origin), BNET_E_REFUSED;
    const char *h = origin + strlen(want);
    const char *colon = h[0] == '[' ? strchr(h, ']') : h;
    colon = colon ? strchr(colon, ':') : NULL;
    *port = colon ? atoi(colon + 1) : 443;
    size_t hn = colon ? (size_t)(colon - h) : strlen(h);
    if (h[0] == '[') h++, hn -= 2;
    if (hn >= hcap) return snprintf(why, wcap, "the host is too long"), BNET_E_REFUSED;
    memcpy(host, h, hn);
    host[hn] = 0;
    if (!sockets_ready()) return snprintf(why, wcap, "the system's sockets could not start"), BNET_E_FAILED;
    char ports[8];
    snprintf(ports, sizeof ports, "%d", *port);
    struct addrinfo hints, *res = NULL;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = SOCK_STREAM;
    if (getaddrinfo(host, ports, &hints, &res) || !res) return snprintf(why, wcap, "%s could not be resolved", host), BNET_E_FAILED;
    int local = 0, first = 1;
    for (struct addrinfo *a = res; a; a = a->ai_next) {
        uint8_t b[16];
        int fam = 0;
        if (a->ai_family == AF_INET) fam = 4, memcpy(b, &((struct sockaddr_in *)a->ai_addr)->sin_addr, 4);
        else if (a->ai_family == AF_INET6) fam = 6, memcpy(b, &((struct sockaddr_in6 *)a->ai_addr)->sin6_addr, 16);
        else continue;
        if (bnet_address_local(fam, b)) local = 1;   /* (any of them: the connection may use any) */
        if (first) {
            first = 0;
            inet_ntop(fam == 4 ? AF_INET : AF_INET6, b, addr, (socklen_t)acap);
        }
    }
    freeaddrinfo(res);
    if (!addr[0]) return snprintf(why, wcap, "%s has no address", host), BNET_E_FAILED;
    if (local && !lan)
        return snprintf(why, wcap, "%s is on this PC or your own network (the mod would need net.lan)", host), BNET_E_ADDRESS;
    return BNET_OK;
}

/* ---- threads, locks, time ---- */

#ifdef _WIN32
typedef SRWLOCK Lock;
typedef CONDITION_VARIABLE Cond;
#define LOCK_STATIC SRWLOCK_INIT
static void lock_init(Lock *l) { InitializeSRWLock(l); }
static void lock_free(Lock *l) { (void)l; }
static void lock(Lock *l) { AcquireSRWLockExclusive(l); }
static void unlock(Lock *l) { ReleaseSRWLockExclusive(l); }
static void cond_init(Cond *c) { InitializeConditionVariable(c); }
static void cond_free(Cond *c) { (void)c; }
static void cond_wait(Cond *c, Lock *l, unsigned ms) { SleepConditionVariableSRW(c, l, ms, 0); }
static void cond_wake(Cond *c) { WakeAllConditionVariable(c); }
static uint64_t now_ms(void) { return GetTickCount64(); }
static void sleep_ms(unsigned ms) { Sleep(ms); }
typedef struct { void (*fn)(void *); void *arg; } Tramp;
static DWORD WINAPI tramp(LPVOID p) {
    Tramp t = *(Tramp *)p;
    free(p);
    t.fn(t.arg);
    return 0;
}
static int thread_spawn(void (*fn)(void *), void *arg) {
    Tramp *t = (Tramp *)malloc(sizeof *t);
    if (!t) return 0;
    t->fn = fn, t->arg = arg;
    HANDLE h = CreateThread(NULL, 512u << 10, tramp, t, 0, NULL);
    if (!h) {
        free(t);
        return 0;
    }
    CloseHandle(h);
    return 1;
}
#else
typedef pthread_mutex_t Lock;
typedef pthread_cond_t Cond;
#define LOCK_STATIC PTHREAD_MUTEX_INITIALIZER
static void lock_init(Lock *l) { pthread_mutex_init(l, NULL); }
static void lock_free(Lock *l) { pthread_mutex_destroy(l); }
static void lock(Lock *l) { pthread_mutex_lock(l); }
static void unlock(Lock *l) { pthread_mutex_unlock(l); }
static void cond_init(Cond *c) { pthread_cond_init(c, NULL); }
static void cond_free(Cond *c) { pthread_cond_destroy(c); }
static void cond_wait(Cond *c, Lock *l, unsigned ms) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    t.tv_sec += ms / 1000, t.tv_nsec += (long)(ms % 1000) * 1000000L;
    if (t.tv_nsec >= 1000000000L) t.tv_sec++, t.tv_nsec -= 1000000000L;
    pthread_cond_timedwait(c, l, &t);
}
static void cond_wake(Cond *c) { pthread_cond_broadcast(c); }
static uint64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000u + (uint64_t)t.tv_nsec / 1000000u;
}
static void sleep_ms(unsigned ms) {
    struct timespec t = {(time_t)(ms / 1000), (long)(ms % 1000) * 1000000L};
    while (nanosleep(&t, &t) && errno == EINTR) {}
}
typedef struct { void (*fn)(void *); void *arg; } Tramp;
static void *tramp(void *p) {
    Tramp t = *(Tramp *)p;
    free(p);
    t.fn(t.arg);
    return NULL;
}
static int thread_spawn(void (*fn)(void *), void *arg) {
    Tramp *t = (Tramp *)malloc(sizeof *t);
    if (!t) return 0;
    t->fn = fn, t->arg = arg;
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    pthread_attr_setstacksize(&a, 512u << 10);
    pthread_t th;
    const int r = pthread_create(&th, &a, tramp, t);
    pthread_attr_destroy(&a);
    if (r) {
        free(t);
        return 0;
    }
    return 1;
}
#endif

static int flag_get(const int *f) { return __atomic_load_n(f, __ATOMIC_ACQUIRE); }
static void flag_set(int *f, int v) { __atomic_store_n(f, v, __ATOMIC_RELEASE); }

/* Every thread the engines run, counted, so bnet_shutdown can wait for them (they are detached) */
static int live_threads;
static void thread_done(void) { __atomic_sub_fetch(&live_threads, 1, __ATOMIC_ACQ_REL); }
static int thread_start(void (*fn)(void *), void *arg) {
    __atomic_add_fetch(&live_threads, 1, __ATOMIC_ACQ_REL);
    if (thread_spawn(fn, arg)) return 1;
    thread_done();
    return 0;
}

static char *dupn(const void *s, size_t n) {
    char *d = (char *)malloc(n + 1);
    if (d) {
        if (n) memcpy(d, s, n);
        d[n] = 0;
    }
    return d;
}

/* ---- the channel: a pair of in-process queues, or a SOCK_SEQPACKET fd ---- */

typedef struct QFrame {
    struct QFrame *next;
    size_t n;
    uint8_t b[];
} QFrame;
typedef struct {
    QFrame *head, *tail;
    size_t bytes;
} Queue;

typedef struct {
    Lock lk;
    Cond cv;
    int fd;          /* -1: in-process */
    int nonblock;    /* (over fd) the game's end: a frame the socket cannot take now waits in q[0], and the game never
                        blocks on the builder (docs/dev/reference/net-engine.md#what-runs-where) */
#ifdef _WIN32
    HANDLE h;        /* (Windows) a message-mode pipe the builder made (build_core::sandbox_windows), NULL: in-process */
#endif
    int gone;        /* (atomic) the connection is done: either side closed it or broke the rules */
    int refs;        /* the connection and the engine each hold one; the last to let go frees it */
    Queue q[2];      /* (in-process) [0] to the engine, [1] to the game; (over fd, the game's end) [0] what waits to be sent */
} Pipe;

static Pipe *pipe_new(int fd, int refs) {
    Pipe *p = (Pipe *)calloc(1, sizeof *p);
    if (!p) return NULL;
    lock_init(&p->lk);
    cond_init(&p->cv);
    p->fd = fd, p->refs = refs;
    return p;
}

static void pipe_free(Pipe *p) {
    for (int i = 0; i < 2; i++)
        for (QFrame *f = p->q[i].head; f;) {
            QFrame *next = f->next;
            free(f);
            f = next;
        }
#ifndef _WIN32
    if (p->fd >= 0) close(p->fd);
#else
    if (p->h) CloseHandle(p->h);
#endif
    cond_free(&p->cv);
    lock_free(&p->lk);
    free(p);
}

static void pipe_unref(Pipe *p) {
    if (!p) return;
    lock(&p->lk);
    const int last = --p->refs == 0;
    unlock(&p->lk);
    if (last) pipe_free(p);
}

static void pipe_close(Pipe *p) {
#ifdef _WIN32
    /* (a write to a peer that stopped reading waits in WriteFile holding the lock, which has no time limit: it is ended
       until the lock is had, so a close is never held behind it) */
    flag_set(&p->gone, 1);
    if (p->h)
        while (!TryAcquireSRWLockExclusive(&p->lk)) CancelIoEx(p->h, NULL), Sleep(1);
    else
        lock(&p->lk);
#else
    lock(&p->lk);
#endif
    flag_set(&p->gone, 1);
    cond_wake(&p->cv);
    unlock(&p->lk);
#ifndef _WIN32
    if (p->fd >= 0) shutdown(p->fd, SHUT_RDWR);
#else
    if (p->h) CancelIoEx(p->h, NULL);   /* (a write that waits on a peer which stopped reading: ended; the handle goes at the last unref) */
#endif
}

#ifndef _WIN32
/* (over fd, under the pipe's lock) the connection ends: a frame lost would leave the two sides out of step */
static void fd_fail_locked(Pipe *p) {
    flag_set(&p->gone, 1);
    cond_wake(&p->cv);
    shutdown(p->fd, SHUT_RDWR);
}
/* (over fd, the game's end, under the lock) one datagram without waiting: 1 sent, 0 the socket is full, -1 the connection is gone */
static int fd_try(Pipe *p, const uint8_t *frame, size_t n) {
    for (;;) {
        const ssize_t w = send(p->fd, frame, n, MSG_NOSIGNAL | MSG_DONTWAIT);
        if (w == (ssize_t)n) return 1;
        if (w < 0 && errno == EINTR) continue;
        return w < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) ? 0 : -1;
    }
}
/* (over fd, the game's end, under the lock) what waits sent, as far as the socket takes it: 0 when the connection is gone */
static int fd_flush_locked(Pipe *p) {
    Queue *q = &p->q[0];
    while (q->head) {
        QFrame *f = q->head;
        const int r = fd_try(p, f->b, f->n);
        if (r < 0) return 0;
        if (!r) return 1;
        q->head = f->next;
        if (!q->head) q->tail = NULL;
        q->bytes -= f->n;
        free(f);
    }
    return 1;
}
/* (over fd) one frame: the builder's end waits for the socket (at most ENGINE_SEND_WAIT_MS, SO_SNDTIMEO), the game's end
   never does: it keeps what the socket cannot take now, in order, up to GAME_OUT_MAX */
static int fd_put(Pipe *p, const uint8_t *frame, size_t n) {
    if (flag_get(&p->gone)) return 0;
    lock(&p->lk);
    int ok;
    if (!p->nonblock) {
        ssize_t w;
        do w = send(p->fd, frame, n, MSG_NOSIGNAL);
        while (w < 0 && errno == EINTR);
        ok = w == (ssize_t)n;
    } else if (!fd_flush_locked(p)) {
        ok = 0;
    } else {
        const int r = p->q[0].head ? 0 : fd_try(p, frame, n);
        ok = r > 0;
        if (!r && p->q[0].bytes + n <= GAME_OUT_MAX) {
            QFrame *f = (QFrame *)malloc(sizeof *f + n);
            if (f) {
                f->next = NULL, f->n = n;
                memcpy(f->b, frame, n);
                if (p->q[0].tail) p->q[0].tail->next = f;
                else p->q[0].head = f;
                p->q[0].tail = f;
                p->q[0].bytes += n;
                ok = 1;
            }
        }
    }
    if (!ok) fd_fail_locked(p);
    unlock(&p->lk);
    return ok;
}
#endif

/* One frame toward the engine (to_engine) or the game: 1 sent (or, at the game's end of a builder's channel, kept to send) */
static int pipe_put(Pipe *p, int to_engine, const uint8_t *frame, size_t n) {
#ifndef _WIN32
    if (p->fd >= 0) return fd_put(p, frame, n);
#else
    if (p->h) {   /* (one frame, one message: the pipe keeps the framing, as SOCK_SEQPACKET does) */
        if (flag_get(&p->gone)) return 0;
        lock(&p->lk);
        DWORD w = 0;
        const BOOL ok = !flag_get(&p->gone) && WriteFile(p->h, frame, (DWORD)n, &w, NULL);   /* (pipe_close ends a wait) */
        unlock(&p->lk);
        return ok && w == n;
    }
#endif
    QFrame *f = (QFrame *)malloc(sizeof *f + n);
    if (!f) return 0;
    f->next = NULL, f->n = n;
    memcpy(f->b, frame, n);
    Queue *q = &p->q[to_engine ? 0 : 1];
    lock(&p->lk);
    while (!to_engine && !p->gone && q->bytes > TO_GAME_MAX) cond_wait(&p->cv, &p->lk, 100);   /* (the game is behind) */
    if (p->gone) {
        unlock(&p->lk);
        free(f);
        return 0;
    }
    if (q->tail) q->tail->next = f;
    else q->head = f;
    q->tail = f;
    q->bytes += n;
    cond_wake(&p->cv);
    unlock(&p->lk);
    return 1;
}

/* The next frame for the engine (for_engine) or the game into buf (cap > BNET_FRAME_MAX), waiting up to wait_ms: its size,
   0 none, -1 the connection is gone */
static int pipe_take(Pipe *p, int for_engine, uint8_t *buf, size_t cap, unsigned wait_ms) {
#ifndef _WIN32
    if (p->fd >= 0) {
        if (flag_get(&p->gone)) return -1;
        if (p->nonblock) {   /* (what waited for the builder to read: sent first, at every look) */
            lock(&p->lk);
            const int ok = fd_flush_locked(p);
            if (!ok) fd_fail_locked(p);
            unlock(&p->lk);
            if (!ok) return -1;
        }
        struct pollfd pf = {p->fd, POLLIN, 0};
        const int r = poll(&pf, 1, (int)wait_ms);
        if (r <= 0) return r < 0 && errno != EINTR ? -1 : 0;
        const ssize_t n = recv(p->fd, buf, cap, MSG_DONTWAIT);
        if (n < 0) return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR ? 0 : -1;
        if (n == 0) return -1;
        return (int)n;
    }
#else
    if (p->h) {   /* (looked at until wait_ms: one reader a side, so a message seen is the one read) */
        const uint64_t until = now_ms() + wait_ms;
        for (;;) {
            if (flag_get(&p->gone)) return -1;
            DWORD avail = 0, left = 0;
            if (!PeekNamedPipe(p->h, NULL, 0, NULL, &avail, &left)) return -1;
            if (avail || left) break;
            if (now_ms() >= until) return 0;
            sleep_ms(4);
        }
        DWORD got = 0;
        if (!ReadFile(p->h, buf, (DWORD)cap, &got, NULL)) return -1;   /* (ERROR_MORE_DATA: past the frame's size, the connection ends) */
        return got ? (int)got : -1;
    }
#endif
    Queue *q = &p->q[for_engine ? 0 : 1];
    lock(&p->lk);
    if (!q->head && !p->gone && wait_ms) cond_wait(&p->cv, &p->lk, wait_ms);
    QFrame *f = p->gone ? NULL : q->head;   /* (gone: what is left is for no one) */
    if (!f) {
        const int gone = p->gone;
        unlock(&p->lk);
        return gone ? -1 : 0;
    }
    q->head = f->next;
    if (!q->head) q->tail = NULL;
    q->bytes -= f->n;
    cond_wake(&p->cv);
    unlock(&p->lk);
    int n = -1;
    if (f->n <= cap) {
        memcpy(buf, f->b, f->n);
        n = (int)f->n;
    }
    free(f);
    return n;
}

typedef struct { Pipe *p; int to_engine; } PutCtx;
static int put_frame(void *ctx, const uint8_t *frame, size_t size) {
    PutCtx *c = (PutCtx *)ctx;
    return pipe_put(c->p, c->to_engine, frame, size);
}
static int send_message(Pipe *p, int to_engine, uint16_t type, uint32_t conn, BNetWriter *w) {
    if (w->bad) {
        free(w->p);
        w->p = NULL;
        return 0;
    }
    PutCtx ctx = {p, to_engine};
    const int ok = bnet_message_frames(type, conn, w->p, w->n, put_frame, &ctx);
    free(w->p);
    w->p = NULL;
    return ok;
}

/* The assemblers of one side, one per connection with a message in progress: at most ASMS_MAX of them and ASMS_BYTES_MAX
   bytes in all, so a peer that starts messages it never ends (the game's side is not trusted) cannot grow the builder
   without end; past either the connection ends. A sender finishes one message's frames before the next's, so a side has a few
   in progress at most */
#define ASMS_MAX 64
#define ASMS_BYTES_MAX (16u << 20)
typedef struct {
    BNetAsm *a;
    int n, cap;
    size_t bytes;   /* (the messages in progress, together) */
} Asms;
static BNetAsm *asm_of(Asms *s, uint32_t conn) {
    for (int i = 0; i < s->n; i++)
        if (s->a[i].conn == conn) return &s->a[i];
    if (s->n >= ASMS_MAX) return NULL;
    if (s->n == s->cap) {
        const int cap = s->cap ? s->cap * 2 : 16;
        BNetAsm *g = (BNetAsm *)realloc(s->a, sizeof *g * (size_t)cap);
        if (!g) return NULL;
        s->a = g, s->cap = cap;
    }
    BNetAsm *a = &s->a[s->n++];
    memset(a, 0, sizeof *a);
    a->conn = conn;
    return a;
}
static void asm_drop(Asms *s, BNetAsm *a) {
    s->bytes -= a->len <= s->bytes ? a->len : s->bytes;
    bnet_asm_free(a);
    *a = s->a[--s->n];
}
static void asms_free(Asms *s) {
    for (int i = 0; i < s->n; i++) bnet_asm_free(&s->a[i]);
    free(s->a);
    memset(s, 0, sizeof *s);
}

/* A whole message read from the pipe: 1 (*type, *conn, the bytes in *msg: free them), 0 none now, -1 the connection is done
   (gone, or a frame that broke the framing's rules) */
static int read_message(Pipe *p, Asms *s, uint8_t *buf, int from_engine, unsigned wait_ms, uint16_t *type, uint32_t *conn,
                        uint8_t **msg, size_t *len) {
    for (;;) {
        const int n = pipe_take(p, !from_engine, buf, BNET_FRAME_MAX + 1, wait_ms);
        if (n <= 0) return n;
        BNetFrame f;
        if (bnet_frame_parse(buf, (size_t)n, from_engine, &f) != BNET_PARSE_OK) return -1;
        BNetAsm *a = asm_of(s, f.conn);
        if (!a || f.n > ASMS_BYTES_MAX - s->bytes) return -1;
        const size_t had = a->len;
        const int r = bnet_asm_feed(a, &f);
        if (r < 0) return -1;
        s->bytes += a->len - had;
        if (!r) {
            wait_ms = 0;
            continue;
        }
        *type = f.type, *conn = f.conn;
        s->bytes -= a->len <= s->bytes ? a->len : s->bytes;
        *msg = bnet_asm_take(a, len);
        asm_drop(s, a);
        return 1;
    }
}

/* ---- the engine ---- */

typedef struct Grant {
    struct Grant *next;
    uint32_t mod;
    int any, lan, n;
    char **origins;
    uint64_t window;        /* the rate's second, its start */
    uint64_t used[2];       /* bytes in it, RX and TX */
    char **ipc;             /* (claysong/ipc) its local endpoints' patterns (host/ipc_endpoint.h) */
    int nipc;
    uint64_t ipc_window, ipc_used[2];            /* the local connections' own rate (BNET_IPC_RATE) */
    uint64_t attempts[BNET_IPC_CONNECTS];        /* the times of its last connect attempts, a ring */
    int attempt_at;
    char refused[240];      /* why its grant was refused (it holds nothing then); "" it was not */
} Grant;

typedef struct OutMsg {
    struct OutMsg *next;
    int binary;
    size_t n;
    uint8_t d[];
} OutMsg;

typedef struct Engine Engine;
typedef struct Conn {
    struct Conn *next;
    Engine *e;
    uint32_t id, mod;
    int kind;
    char *url, *method, *protocols, *headers;
    uint8_t *body;
    size_t body_len;
    uint32_t timeout_ms;
    int closing;            /* (atomic) the game closed it, the mod lost its grant, or the engine stops */
    int close_code;         /* (written under the engine's lock before closing is set) */
    int close_result;       /* why it is closing when not the game's close: BNET_E_* (0: the game's) */
    char close_reason[BNET_CLOSE_REASON_MAX + 1];
    int sock;               /* (libcurl's, under the engine's lock) its socket while it connects, -1 none: a stop shuts it
                               down, as libcurl calls no progress callback while a TLS handshake waits */
    OutMsg *out, *out_tail;
    size_t out_bytes;
} Conn;

struct Engine {
    Engine *next_live;      /* (the list bnet_shutdown walks) */
    Pipe *pipe;
    Lock lk;
    Cond cv;
    Grant *grants;
    Conn *conns;
    int threads;            /* connection threads running */
    Asms asms;
};

static Lock live_lock = LOCK_STATIC;
static Engine *live_engines;

static Grant *grant_of(Engine *e, uint32_t mod) {
    for (Grant *g = e->grants; g; g = g->next)
        if (g->mod == mod) return g;
    return NULL;
}
static void grant_free(Grant *g) {
    for (int i = 0; i < g->n; i++) free(g->origins[i]);
    free(g->origins);
    for (int i = 0; i < g->nipc; i++) free(g->ipc[i]);
    free(g->ipc);
    free(g);
}

/* (claysong/ipc) the rate of a mod's local connections: how long before it may receive more (0 now), and bytes counted */
static unsigned ipc_rate_wait(Engine *e, uint32_t mod, int dir);
static void ipc_rate_add(Engine *e, uint32_t mod, int dir, size_t n);

/* How long to wait before a mod may receive more: 0 now */
static unsigned rate_wait(Engine *e, uint32_t mod, int dir) {
    unsigned wait = 0;
    const uint64_t now = now_ms();
    lock(&e->lk);
    Grant *g = grant_of(e, mod);
    if (g) {
        bnet_rate_roll(&g->window, g->used, now);
        if (g->used[dir] >= BNET_RATE) wait = (unsigned)(1000 - (now - g->window)) + 1;
    }
    unlock(&e->lk);
    return wait;
}
static void rate_add(Engine *e, uint32_t mod, int dir, size_t n) {
    const uint64_t now = now_ms();
    lock(&e->lk);
    Grant *g = grant_of(e, mod);
    if (g) {
        bnet_rate_roll(&g->window, g->used, now);
        g->used[dir] += n;
    }
    unlock(&e->lk);
}

static int conn_closing(Conn *c) { return flag_get(&c->closing); }

static unsigned ipc_rate_wait(Engine *e, uint32_t mod, int dir) {
    unsigned wait = 0;
    const uint64_t now = now_ms();
    lock(&e->lk);
    Grant *g = grant_of(e, mod);
    if (g) {
        bnet_rate_roll(&g->ipc_window, g->ipc_used, now);
        if (g->ipc_used[dir] >= BNET_IPC_RATE) wait = (unsigned)(1000 - (now - g->ipc_window)) + 1;
    }
    unlock(&e->lk);
    return wait;
}
static void ipc_rate_add(Engine *e, uint32_t mod, int dir, size_t n) {
    const uint64_t now = now_ms();
    lock(&e->lk);
    Grant *g = grant_of(e, mod);
    if (g) {
        bnet_rate_roll(&g->ipc_window, g->ipc_used, now);
        g->ipc_used[dir] += n;
    }
    unlock(&e->lk);
}

/* Closes a connection for the engine's own reason (the connection ends, the grant went, a limit). code 0: the result's own.
   _locked: the engine's lock is held */
static void conn_stop_locked(Conn *c, int result, int code, const char *why) {
    if (conn_closing(c)) return;
    c->close_result = result;
    c->close_code = code ? code : result == BNET_E_LIMIT ? 1009 : 1001;
    snprintf(c->close_reason, sizeof c->close_reason, "%s", why ? why : "");
    flag_set(&c->closing, 1);
#ifndef _WIN32
    if (c->sock >= 0) shutdown(c->sock, SHUT_RDWR);   /* (a connect or handshake that waits on the server ends now) */
#endif
    cond_wake(&c->e->cv);
}
static void conn_stop(Conn *c, int result, int code, const char *why) {
    lock(&c->e->lk);
    conn_stop_locked(c, result, code, why);
    unlock(&c->e->lk);
}

/* What the engine sends is what the game's side reads: text fields cleaned of what its parser refuses */
static void send_opened(Engine *e, uint32_t conn, int result, int status, const char *url, const char *protocol,
                        const char *headers) {
    char *u = (char *)malloc(BNET_URL_MAX + 1), *p = (char *)malloc(BNET_PROTOCOLS_MAX + 1),
         *h = (char *)malloc(BNET_HEADERS_MAX + 1);
    if (!u || !p || !h) {
        free(u), free(p), free(h);
        return;
    }
    const size_t un = url && strlen(url) <= BNET_URL_MAX ? bnet_clean(u, BNET_URL_MAX + 1, url, strlen(url), 0) : 0;
    const size_t pn = protocol ? bnet_clean(p, BNET_PROTOCOLS_MAX + 1, protocol, strlen(protocol), 0) : 0;
    const size_t hn = headers ? bnet_clean(h, BNET_HEADERS_MAX + 1, headers, strlen(headers), 1) : 0;
    BNetWriter w = {0};
    bnet_wr32(&w, (uint32_t)result);
    bnet_wr16(&w, (uint16_t)status);
    bnet_wrstr(&w, u, un);
    bnet_wrstr(&w, p, pn);
    bnet_wrstr(&w, h, hn);
    free(u), free(p), free(h);
    send_message(e->pipe, 0, BNET_M_OPENED, conn, &w);
}
static void send_data(Engine *e, uint32_t conn, int binary, const uint8_t *d, size_t n) {
    BNetWriter w = {0};
    bnet_wr8(&w, (uint8_t)!!binary);
    bnet_wrstr(&w, d, n);
    send_message(e->pipe, 0, BNET_M_DATA, conn, &w);
}
static void send_closed(Engine *e, uint32_t conn, int result, int code, const char *reason) {
    char r[BNET_REASON_MAX + 1];
    const size_t k = bnet_clean(r, sizeof r, reason ? reason : "", reason ? strlen(reason) : 0, 0);
    BNetWriter w = {0};
    bnet_wr32(&w, (uint32_t)result);
    bnet_wr16(&w, (uint16_t)code);
    bnet_wrstr(&w, r, k);
    send_message(e->pipe, 0, BNET_M_CLOSED, conn, &w);
}

static void conn_free(Conn *c) {
    for (OutMsg *m = c->out; m;) {
        OutMsg *next = m->next;
        free(m);
        m = next;
    }
    free(c->url), free(c->method), free(c->protocols), free(c->headers), free(c->body);
    free(c);
}

/* The connection's end: CLOSED sent, the connection out of the list, its thread counted out */
static void conn_finish(Conn *c, int result, int code, const char *reason) {
    Engine *e = c->e;
    send_closed(e, c->id, result, code, reason);
    lock(&e->lk);
    for (Conn **pp = &e->conns; *pp; pp = &(*pp)->next)
        if (*pp == c) {
            *pp = c->next;
            break;
        }
    e->threads--;
    cond_wake(&e->cv);
    unlock(&e->lk);
    conn_free(c);
    thread_done();
}

/* The next message the game queued for a WebSocket (NULL none) */
static OutMsg *conn_pop(Conn *c) {
    lock(&c->e->lk);
    OutMsg *m = c->out;
    if (m) {
        c->out = m->next;
        if (!c->out) c->out_tail = NULL;
        c->out_bytes -= m->n;
    }
    unlock(&c->e->lk);
    return m;
}

/* A hop's URL checked against the mod's grant as it is now and the address rule (bnet_hop_check): every hop of a fetch,
   and a WebSocket's one, goes through here. *lan: the mod holds net.lan */
static int check_url(Conn *c, const char *url, char *host, size_t hcap, int *port, char *addr, size_t acap, int *lan,
                     char *why, size_t wcap) {
    Engine *e = c->e;
    int granted = 0;
    *lan = 0;
    lock(&e->lk);
    Grant *g = grant_of(e, c->mod);
    if (g) granted = bnet_origin_granted(url, g->any, (const char *const *)g->origins, g->n), *lan = g->lan;
    unlock(&e->lk);
    /* (the grant is read under the lock, the lookup made without it: any = granted stands for the grant) */
    return bnet_hop_check(url, c->kind, granted, *lan, NULL, 0, host, hcap, port, addr, acap, why, wcap);
}

/* Response headers kept as "name: value\n" lines (bnet_header_keep), names in lower case, at most BNET_HEADERS_MAX */
typedef struct {
    char buf[BNET_HEADERS_MAX + 1];
    size_t n;
    char location[BNET_URL_MAX + 1];
    char protocol[BNET_PROTOCOLS_MAX + 1];
    char one[BNET_HEADERS_MAX + 4];
} Heads;
static void heads_reset(Heads *h) { h->n = 0, h->buf[0] = 0, h->location[0] = 0, h->protocol[0] = 0; }
static void heads_line(Heads *h, const char *line, size_t n) {
    const int k = bnet_header_keep(line, n, h->one, sizeof h->one);
    if (k <= 0) return;
    const char *v = strchr(h->one, ':') + 2;
    const size_t vn = (size_t)k - (size_t)(v - h->one) - 1;
    if (!strncmp(h->one, "location: ", 10) && vn <= BNET_URL_MAX) memcpy(h->location, v, vn), h->location[vn] = 0;
    if (!strncmp(h->one, "sec-websocket-protocol: ", 24) && vn <= BNET_PROTOCOLS_MAX) memcpy(h->protocol, v, vn), h->protocol[vn] = 0;
    if (h->n + (size_t)k > BNET_HEADERS_MAX) return;   /* (past the limit: left out) */
    memcpy(h->buf + h->n, h->one, (size_t)k + 1);
    h->n += (size_t)k;
}

typedef struct {
    uint8_t *p;
    size_t n, cap;
    int over;
} Body;
static int body_add(Body *b, const void *d, size_t n) {
    if (n > BNET_MESSAGE_MAX - b->n) return b->over = 1, 0;
    if (b->n + n > b->cap) {
        size_t cap = b->cap ? b->cap : 4096;
        while (cap < b->n + n) cap *= 2;
        if (cap > BNET_MESSAGE_MAX) cap = BNET_MESSAGE_MAX;
        uint8_t *g = (uint8_t *)realloc(b->p, cap);
        if (!g) return 0;
        b->p = g, b->cap = cap;
    }
    memcpy(b->p + b->n, d, n);
    b->n += n;
    return 1;
}

/* Waits while the mod's receive budget for this second is spent: 0 when the connection is closing meanwhile */
static int pace_rx(Conn *c) {
    for (unsigned w; (w = rate_wait(c->e, c->mod, RX));) {
        if (conn_closing(c)) return 0;
        sleep_ms(w > 50 ? 50 : w);
    }
    return !conn_closing(c);
}

/* The next hop of a fetch, from the response it got (bnet_redirect_step, against the grant as it is now): -1 none (this
   is the answer), BNET_OK (url, method and send_body changed), or BNET_E_REDIRECT with why. The next hop's lookup and
   address rule are check_url's, at the top of the hop */
static int next_hop(Conn *c, int hop, int status, const char *location, char *url, char *method, size_t method_cap,
                    int *send_body, char *why, size_t wcap) {
    Engine *e = c->e;
    char next[BNET_URL_MAX + 1];
    lock(&e->lk);
    Grant *g = grant_of(e, c->mod);
    const int r = bnet_redirect_step(url, status, location, hop, g ? g->any : 0, g ? (const char *const *)g->origins : NULL,
                                     g ? g->n : 0, method, method_cap, send_body, next, sizeof next);
    unlock(&e->lk);
    if (r == BNET_OK) snprintf(url, BNET_URL_MAX + 1, "%s", next);
    else if (r == BNET_E_REDIRECT) snprintf(why, wcap, "a redirect the mod may not follow (more than %d, to an origin it was "
                                            "not granted, or not https)", BNET_REDIRECTS);
    return r;
}

/* ---- Linux: libcurl, loaded at run time ---- */

#ifndef _WIN32
typedef void CURL;
typedef int CURLcode;
typedef long long curl_off_t;
struct curl_slist {
    char *data;
    struct curl_slist *next;
};
struct curl_ws_frame {
    int age;
    int flags;
    curl_off_t offset;
    curl_off_t bytesleft;
    size_t len;
};
typedef struct {   /* (curl_version_info_data's first fields, which every age has) */
    int age;
    const char *version;
    unsigned int version_num;
    const char *host;
    int features;
    const char *ssl_version;
    long ssl_version_num;
    const char *libz_version;
    const char *const *protocols;
} CurlVersion;

/* (the numbers of /usr/include/curl/curl.h: option = its type's base + its number) */
enum {
    O_WRITEDATA = 10001, O_URL = 10002, O_PROXY = 10004, O_ERRORBUFFER = 10010, O_WRITEFUNCTION = 20011,
    O_HTTPHEADER = 10023, O_HEADERDATA = 10029, O_CUSTOMREQUEST = 10036, O_NOPROGRESS = 43, O_NOBODY = 44,
    O_FOLLOWLOCATION = 52, O_XFERINFODATA = 10057, O_HEADERFUNCTION = 20079, O_HTTPGET = 80, O_NOSIGNAL = 99,
    O_POSTFIELDSIZE_LARGE = 30120, O_CONNECT_ONLY = 141, O_TIMEOUT_MS = 155, O_CONNECTTIMEOUT_MS = 156,
    O_COPYPOSTFIELDS = 10165, O_RESOLVE = 10203, O_XFERINFOFUNCTION = 20219, O_PROTOCOLS_STR = 10318,
    O_REDIR_PROTOCOLS_STR = 10319, O_OPENSOCKETFUNCTION = 20163, O_OPENSOCKETDATA = 10164, O_CLOSESOCKETFUNCTION = 20208,
    O_CLOSESOCKETDATA = 10209,
};
typedef struct {   /* (struct curl_sockaddr) */
    int family, socktype, protocol;
    unsigned int addrlen;
    struct sockaddr addr;
} CurlSockaddr;
enum { I_RESPONSE_CODE = 0x200002, I_ACTIVESOCKET = 0x500000 + 44 };
enum { E_OK = 0, E_TIMEDOUT = 28, E_AGAIN = 81 };
enum { WS_TEXT = 1, WS_BINARY = 2, WS_CONT = 4, WS_CLOSE = 8 };
#define CURL_GLOBAL_ALL 3L

static struct {
    CURLcode (*global_init)(long);
    CURL *(*easy_init)(void);
    CURLcode (*easy_setopt)(CURL *, int, ...);
    CURLcode (*easy_perform)(CURL *);
    CURLcode (*easy_getinfo)(CURL *, int, ...);
    void (*easy_cleanup)(CURL *);
    const char *(*easy_strerror)(CURLcode);
    struct curl_slist *(*slist_append)(struct curl_slist *, const char *);
    void (*slist_free_all)(struct curl_slist *);
    CurlVersion *(*version_info)(int);
    CURLcode (*ws_recv)(CURL *, void *, size_t, size_t *, const struct curl_ws_frame **);
    CURLcode (*ws_send)(CURL *, const void *, size_t, size_t *, curl_off_t, unsigned int);
} C;

static pthread_mutex_t curl_once = PTHREAD_MUTEX_INITIALIZER;

/* libcurl loaded and its functions found: nothing of it called (no TLS library initialised by us) */
static int engine_probe(void) {
    static int done, ok;
    pthread_mutex_lock(&curl_once);
    if (!done) {
        done = 1;
        void *lib = dlopen("libcurl.so.4", RTLD_NOW | RTLD_LOCAL);
        if (!lib) lib = dlopen("libcurl-gnutls.so.4", RTLD_NOW | RTLD_LOCAL);
#define SYM(field, name) (*(void **)&C.field = dlsym(lib, name)) != NULL
        ok = lib && SYM(global_init, "curl_global_init") && SYM(easy_init, "curl_easy_init") &&
             SYM(easy_setopt, "curl_easy_setopt") && SYM(easy_perform, "curl_easy_perform") &&
             SYM(easy_getinfo, "curl_easy_getinfo") && SYM(easy_cleanup, "curl_easy_cleanup") &&
             SYM(easy_strerror, "curl_easy_strerror") && SYM(slist_append, "curl_slist_append") &&
             SYM(slist_free_all, "curl_slist_free_all") && SYM(version_info, "curl_version_info") &&
             SYM(ws_recv, "curl_ws_recv") && SYM(ws_send, "curl_ws_send");
#undef SYM
    }
    pthread_mutex_unlock(&curl_once);
    return ok;
}

/* libcurl there and speaking https and wss: what the connection's hello says. Nothing initialised: a game whose mods only use
   claysong/ipc (a system mod's local socket, in every game) never starts the TLS library, and so never races the
   process's exit with OpenSSL's start on this thread */
static int engine_usable(void) {
    static int done, ok;
    if (!engine_probe()) return 0;
    pthread_mutex_lock(&curl_once);
    if (!done) {
        done = 1;
        const CurlVersion *v = C.version_info(0);
        int wss = 0, https = 0;
        for (const char *const *p = v ? v->protocols : NULL; p && *p; p++) wss |= !strcmp(*p, "wss"), https |= !strcmp(*p, "https");
        ok = wss && https;
    }
    pthread_mutex_unlock(&curl_once);
    return ok;
}

/* libcurl ready for connections: usable, and initialised (once, at the first connection to a server: an ipc one needs
   none of it) */
static int engine_ready(void) {
    static int done, ok;
    if (!engine_usable()) return 0;
    pthread_mutex_lock(&curl_once);
    if (!done) done = 1, ok = C.global_init(CURL_GLOBAL_ALL) == E_OK;
    pthread_mutex_unlock(&curl_once);
    return ok;
}

/* The options every connection has: no proxy (it would resolve the host itself, past the address rule), the address
   pinned (bnet_resolve_entry: the address bnet_hop_check checked), no signals, the one protocol */
/* The connection's socket, opened for libcurl and kept (Conn.sock) while it connects; none once the connection is closing */
static int on_open_socket(void *ud, int purpose, CurlSockaddr *a) {
    (void)purpose;
    Conn *c = (Conn *)ud;
    lock(&c->e->lk);
    int s = -1;   /* (CURL_SOCKET_BAD: libcurl's connect fails) */
    if (!conn_closing(c)) {
        s = socket(a->family, a->socktype | SOCK_CLOEXEC, a->protocol);
        if (s >= 0) c->sock = s;
    }
    unlock(&c->e->lk);
    return s;
}
static int on_close_socket(void *ud, int s) {
    Conn *c = (Conn *)ud;
    lock(&c->e->lk);
    if (c->sock == s) c->sock = -1;   /* (before the close: its number may be another's after) */
    unlock(&c->e->lk);
    return close(s);
}
static void conn_connected(Conn *c) {   /* (a WebSocket's handshake done: from now on a stop is its close frame's) */
    lock(&c->e->lk);
    c->sock = -1;
    unlock(&c->e->lk);
}

/* 1, or 0 when the address could not be pinned (out of memory) or libcurl cannot be held to the protocol: the connection is
   then not made, never left to libcurl's own lookup, which the address rule did not check. A host that is an address is
   connected to as it is */
static int curl_common(CURL *h, Conn *c, const char *url, const char *host, int port, const char *addr,
                       struct curl_slist **resolve, const char *protocol, char *err) {
    C.easy_setopt(h, O_URL, url);
    C.easy_setopt(h, O_OPENSOCKETFUNCTION, on_open_socket);
    C.easy_setopt(h, O_OPENSOCKETDATA, c);
    C.easy_setopt(h, O_CLOSESOCKETFUNCTION, on_close_socket);
    C.easy_setopt(h, O_CLOSESOCKETDATA, c);
    C.easy_setopt(h, O_PROXY, "");
    C.easy_setopt(h, O_NOSIGNAL, 1L);
    C.easy_setopt(h, O_FOLLOWLOCATION, 0L);
    /* (https only: a libcurl that cannot take the list, older than 7.85, is not used) */
    if (C.easy_setopt(h, O_PROTOCOLS_STR, protocol) != E_OK || C.easy_setopt(h, O_REDIR_PROTOCOLS_STR, protocol) != E_OK) return 0;
    C.easy_setopt(h, O_ERRORBUFFER, err);
    unsigned char probe[16];
    if (host && (inet_pton(AF_INET, host, probe) == 1 || inet_pton(AF_INET6, host, probe) == 1))
        return 1;   /* (an address already, the one the address rule checked: nothing to pin) */
    char entry[400];
    if (!bnet_resolve_entry(host, port, addr, entry, sizeof entry) || !(*resolve = C.slist_append(NULL, entry))) return 0;
    return C.easy_setopt(h, O_RESOLVE, *resolve) == E_OK;
}

typedef struct {
    Conn *c;
    Heads h;
    Body b;
} Xfer;

static size_t on_header(char *buf, size_t size, size_t n, void *ud) {
    Xfer *x = (Xfer *)ud;
    const size_t len = size * n;
    if (len >= 5 && !memcmp(buf, "HTTP/", 5)) heads_reset(&x->h);   /* (each response's own: 100 Continue, then the answer) */
    else heads_line(&x->h, buf, len);
    return len;
}
static size_t on_body(char *buf, size_t size, size_t n, void *ud) {
    Xfer *x = (Xfer *)ud;
    const size_t len = size * n;
    if (!pace_rx(x->c)) return 0;
    rate_add(x->c->e, x->c->mod, RX, len);
    return body_add(&x->b, buf, len) ? len : 0;
}
static int on_progress(void *ud, curl_off_t a, curl_off_t b, curl_off_t c2, curl_off_t d) {
    (void)a, (void)b, (void)c2, (void)d;
    return conn_closing((Conn *)ud);
}

static void fetch_main(void *arg) {
    Conn *c = (Conn *)arg;
    Engine *e = c->e;
    char url[BNET_URL_MAX + 1], why[300] = "", err[256] = "", host[260], addr[64];
    snprintf(url, sizeof url, "%s", c->url);
    char method[BNET_METHOD_MAX + 1];
    snprintf(method, sizeof method, "%s", c->method && *c->method ? c->method : "GET");
    int send_body = c->body_len > 0, result = BNET_OK, status = 0, port = 443, lan = 0;
    const uint64_t deadline = now_ms() + (c->timeout_ms ? c->timeout_ms : 30000);
    Xfer *x = (Xfer *)calloc(1, sizeof *x);
    if (!x) {
        send_opened(e, c->id, BNET_E_FAILED, 0, url, NULL, NULL);
        conn_finish(c, BNET_E_FAILED, 0, "out of memory");
        return;
    }
    x->c = c;
    struct curl_slist *headers = NULL;
    for (const char *line = c->headers ? c->headers : ""; *line;) {
        const size_t n = strcspn(line, "\n");
        if (n) {
            char *one = dupn(line, n);
            if (one) headers = C.slist_append(headers, one);
            free(one);
        }
        line += n + (line[n] == '\n');
    }
    for (int hop = 0;; hop++) {
        /* (every hop: the grant as it is now, the lookup, the address rule) */
        result = check_url(c, url, host, sizeof host, &port, addr, sizeof addr, &lan, why, sizeof why);
        if (result != BNET_OK) {
            if (hop && result == BNET_E_REFUSED) result = BNET_E_REDIRECT;
            break;
        }
        const uint64_t now = now_ms();
        if (now >= deadline) {
            result = BNET_E_TIMEOUT, snprintf(why, sizeof why, "it took longer than its timeout");
            break;
        }
        CURL *h = C.easy_init();
        if (!h) {
            result = BNET_E_FAILED, snprintf(why, sizeof why, "out of memory, or a libcurl older than 7.85");
            break;
        }
        struct curl_slist *resolve = NULL;
        err[0] = 0;
        heads_reset(&x->h);
        x->b.n = 0, x->b.over = 0;
        if (!curl_common(h, c, url, host, port, addr, &resolve, "https", err)) {
            C.easy_cleanup(h);
            C.slist_free_all(resolve);
            result = BNET_E_FAILED, snprintf(why, sizeof why, "out of memory");
            break;
        }
        C.easy_setopt(h, O_TIMEOUT_MS, (long)(deadline - now));
        C.easy_setopt(h, O_HEADERFUNCTION, on_header);
        C.easy_setopt(h, O_HEADERDATA, x);
        C.easy_setopt(h, O_WRITEFUNCTION, on_body);
        C.easy_setopt(h, O_WRITEDATA, x);
        C.easy_setopt(h, O_NOPROGRESS, 0L);
        C.easy_setopt(h, O_XFERINFOFUNCTION, on_progress);
        C.easy_setopt(h, O_XFERINFODATA, c);
        if (headers) C.easy_setopt(h, O_HTTPHEADER, headers);
        if (!strcmp(method, "HEAD")) C.easy_setopt(h, O_NOBODY, 1L);
        else if (!strcmp(method, "GET")) C.easy_setopt(h, O_HTTPGET, 1L);
        else C.easy_setopt(h, O_CUSTOMREQUEST, method);
        if (send_body) {
            C.easy_setopt(h, O_POSTFIELDSIZE_LARGE, (curl_off_t)c->body_len);
            C.easy_setopt(h, O_COPYPOSTFIELDS, (const char *)c->body);
        }
        const CURLcode rc = C.easy_perform(h);
        long code = 0;
        C.easy_getinfo(h, I_RESPONSE_CODE, &code);
        status = (int)code;
        C.easy_cleanup(h);
        C.slist_free_all(resolve);
        if (rc != E_OK) {
            if (conn_closing(c)) {
                lock(&e->lk);
                result = c->close_result ? c->close_result : BNET_E_FAILED;
                snprintf(why, sizeof why, "%s", c->close_result ? c->close_reason : "closed");
                unlock(&e->lk);
            } else if (x->b.over) result = BNET_E_LIMIT, snprintf(why, sizeof why, "the body is larger than %u bytes", BNET_MESSAGE_MAX);
            else if (rc == E_TIMEDOUT) result = BNET_E_TIMEOUT, snprintf(why, sizeof why, "it took longer than its timeout");
            else result = BNET_E_FAILED, snprintf(why, sizeof why, "%s", err[0] ? err : C.easy_strerror(rc));
            break;
        }
        const int r = next_hop(c, hop, status, x->h.location, url, method, sizeof method, &send_body, why, sizeof why);
        if (r < 0) break;
        if (r != BNET_OK) {
            result = r;
            break;
        }
    }
    C.slist_free_all(headers);
    send_opened(e, c->id, result, result == BNET_OK ? status : 0, url, NULL, result == BNET_OK ? x->h.buf : NULL);
    if (result == BNET_OK) send_data(e, c->id, 1, x->b.p, x->b.n);
    free(x->b.p);
    free(x);
    conn_finish(c, result, 0, why);
}

/* A whole WebSocket frame sent: 1; 0 nothing of it went out (abandoned before its first byte: the stream is still between
   frames); -1 part of it went out and the rest could not (the stream is mid-frame: no other frame, not even a close, may
   follow). On CURLE_AGAIN the same arguments are given again, as libcurl asks. abandon: the connection whose closing
   abandons a frame not started yet (NULL: send it whatever) */
static int ws_send_all(CURL *h, int sock, const uint8_t *d, size_t n, unsigned flags, Conn *abandon) {
    size_t at = 0;
    const uint64_t give_up = now_ms() + 30000;
    do {
        size_t sent = 0;
        const CURLcode rc = C.ws_send(h, d + at, n - at, &sent, 0, flags);
        if (rc == E_AGAIN) {
            if (!at && abandon && conn_closing(abandon)) return 0;
            if (now_ms() > give_up) return at ? -1 : 0;
            struct pollfd pf = {sock, POLLOUT, 0};
            poll(&pf, 1, 50);
            continue;
        }
        if (rc != E_OK) return at || sent ? -1 : 0;
        at += sent;
    } while (at < n);
    return 1;
}

static void ws_main(void *arg) {
    Conn *c = (Conn *)arg;
    Engine *e = c->e;
    char why[300] = "", err[256] = "", host[260], addr[64];
    int port = 443, result, code = 0, lan = 0, sock = -1, msg_binary = 0, in_msg = 0, close_sent = 0;
    uint8_t close_payload[125];
    size_t close_len = 0;
    uint64_t close_by = 0;
    Body msg = {0};
    struct curl_slist *resolve = NULL, *headers = NULL;
    Xfer *x = NULL;
    uint8_t *buf = NULL;
    CURL *h = NULL;
    result = check_url(c, c->url, host, sizeof host, &port, addr, sizeof addr, &lan, why, sizeof why);
    if (result != BNET_OK) {
        send_opened(e, c->id, result, 0, c->url, NULL, NULL);
        goto done;
    }
    h = C.easy_init();
    x = (Xfer *)calloc(1, sizeof *x);
    buf = (uint8_t *)malloc(WS_BUF);
    if (!h || !x || !buf) {
        result = BNET_E_FAILED, snprintf(why, sizeof why, "out of memory, or a libcurl older than 7.85");
        send_opened(e, c->id, result, 0, c->url, NULL, NULL);
        goto done;
    }
    x->c = c;
    if (!curl_common(h, c, c->url, host, port, addr, &resolve, "wss", err)) {
        result = BNET_E_FAILED, snprintf(why, sizeof why, "out of memory");
        send_opened(e, c->id, result, 0, c->url, NULL, NULL);
        goto done;
    }
    const long timeout = (long)(c->timeout_ms ? c->timeout_ms : 30000);
    C.easy_setopt(h, O_CONNECT_ONLY, 2L);
    C.easy_setopt(h, O_CONNECTTIMEOUT_MS, timeout);
    C.easy_setopt(h, O_TIMEOUT_MS, timeout);   /* (the handshake: CONNECT_ONLY's transfer ends with it) */
    C.easy_setopt(h, O_HEADERFUNCTION, on_header);
    C.easy_setopt(h, O_HEADERDATA, x);
    if (c->protocols && *c->protocols) {
        char line[BNET_PROTOCOLS_MAX + 40];
        snprintf(line, sizeof line, "Sec-WebSocket-Protocol: %s", c->protocols);
        headers = C.slist_append(NULL, line);
        C.easy_setopt(h, O_HTTPHEADER, headers);
    }
    const CURLcode rc = C.easy_perform(h);
    long status = 0;
    C.easy_getinfo(h, I_RESPONSE_CODE, &status);
    if (rc != E_OK) {
        if (conn_closing(c)) {   /* (stopped while it connected: the stop's reason, as a fetch's) */
            lock(&e->lk);
            result = c->close_result ? c->close_result : BNET_E_FAILED;
            snprintf(why, sizeof why, "%s", c->close_reason);
            unlock(&e->lk);
        } else {
            result = rc == E_TIMEDOUT ? BNET_E_TIMEOUT : BNET_E_FAILED;
            snprintf(why, sizeof why, "%s", err[0] ? err : C.easy_strerror(rc));
        }
        send_opened(e, c->id, result, 0, c->url, NULL, NULL);
        goto done;
    }
    conn_connected(c);
    C.easy_getinfo(h, I_ACTIVESOCKET, &sock);   /* (a curl_socket_t: an int here) */
    send_opened(e, c->id, BNET_OK, (int)status, c->url, x->h.protocol, NULL);
    result = BNET_E_FAILED, code = 1006, snprintf(why, sizeof why, "the connection was lost");
    for (;;) {
        if (conn_closing(c) && !close_sent) {   /* (between frames: sends are whole frames, on this thread) */
            uint8_t p[2 + BNET_CLOSE_REASON_MAX];
            lock(&e->lk);
            const int cc = c->close_code;
            const size_t rn = strlen(c->close_reason);
            memcpy(p + 2, c->close_reason, rn);
            unlock(&e->lk);
            p[0] = (uint8_t)(cc >> 8), p[1] = (uint8_t)cc;
            if (ws_send_all(h, sock, p, 2 + rn, WS_CLOSE, NULL) < 0) goto lost;
            close_sent = 1, close_by = now_ms() + CLOSE_WAIT_MS;
        }
        if (close_sent && now_ms() > close_by) {   /* (no answer to our close in time: it is closed anyway) */
            lock(&e->lk);
            result = c->close_result ? c->close_result : BNET_OK, code = c->close_code;
            snprintf(why, sizeof why, "%s", c->close_result ? c->close_reason : "");
            unlock(&e->lk);
            break;
        }
        for (OutMsg *m; !close_sent && (m = conn_pop(c));) {
            const int r = ws_send_all(h, sock, m->d, m->n, m->binary ? WS_BINARY : WS_TEXT, c);
            free(m);
            if (r < 0) {
                snprintf(why, sizeof why, "a message could not be sent whole");
                goto lost;
            }
            if (!r && !conn_closing(c)) conn_stop(c, BNET_E_FAILED, 0, "a message could not be sent");
        }
        const unsigned w = rate_wait(e, c->mod, RX);
        if (w && !close_sent) {
            sleep_ms(w > 20 ? 20 : w);
            continue;
        }
        struct pollfd pf = {sock, POLLIN, 0};
        poll(&pf, 1, 20);
        for (;;) {
            size_t got = 0;
            const struct curl_ws_frame *meta = NULL;
            const CURLcode r = C.ws_recv(h, buf, WS_BUF, &got, &meta);
            if (r == E_AGAIN) break;
            if (r != E_OK || !meta) goto lost;
            if (meta->flags & WS_CLOSE) {
                if (close_len + got <= sizeof close_payload) memcpy(close_payload + close_len, buf, got), close_len += got;
                if (meta->bytesleft) continue;
                code = close_len >= 2 ? close_payload[0] << 8 | close_payload[1] : 1005;
                snprintf(why, sizeof why, "%.*s", close_len > 2 ? (int)(close_len - 2) : 0, (const char *)close_payload + 2);
                if (!close_sent) ws_send_all(h, sock, close_payload, close_len >= 2 ? 2 : 0, WS_CLOSE, NULL);
                result = BNET_OK;
                lock(&e->lk);
                if (close_sent && c->close_result) result = c->close_result, snprintf(why, sizeof why, "%s", c->close_reason);
                unlock(&e->lk);
                goto done;
            }
            if (!(meta->flags & (WS_TEXT | WS_BINARY | WS_CONT))) continue;   /* (a ping or a pong: libcurl answers pings) */
            if (!in_msg) in_msg = 1, msg_binary = (meta->flags & WS_BINARY) != 0, msg.n = 0, msg.over = 0;
            rate_add(e, c->mod, RX, got);
            if (!body_add(&msg, buf, got)) {
                conn_stop(c, BNET_E_LIMIT, 1009, msg.over ? "a message larger than the limit" : "out of memory");
                break;
            }
            if (meta->bytesleft || (meta->flags & WS_CONT)) continue;
            in_msg = 0;
            if (!msg_binary && !bnet_utf8_ok(msg.p, msg.n)) {
                conn_stop(c, BNET_E_FAILED, 1007, "a text message that is not UTF-8");
                break;
            }
            send_data(e, c->id, msg_binary, msg.p, msg.n);
            if (rate_wait(e, c->mod, RX)) break;
        }
    }
    goto done;
lost:
    lock(&e->lk);
    result = conn_closing(c) && c->close_result ? c->close_result : BNET_E_FAILED, code = 1006;
    unlock(&e->lk);
done:
    free(msg.p);
    if (headers) C.slist_free_all(headers);
    if (resolve) C.slist_free_all(resolve);
    if (h) C.easy_cleanup(h);
    free(buf), free(x);
    conn_finish(c, result, code, why);
}
#endif   /* !_WIN32 */

/* ---- Windows: WinHTTP ---- */

#ifdef _WIN32
#ifndef WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET
#define WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET 114
#endif
enum { WSB_BINARY_MESSAGE = 0, WSB_BINARY_FRAGMENT = 1, WSB_UTF8_MESSAGE = 2, WSB_UTF8_FRAGMENT = 3, WSB_CLOSE = 4 };

/* (looked up, not linked: the game still starts where WinHTTP has no WebSockets) */
static struct {
    HINTERNET (WINAPI *complete_upgrade)(HINTERNET, DWORD_PTR);
    DWORD (WINAPI *send)(HINTERNET, int, PVOID, DWORD);
    DWORD (WINAPI *receive)(HINTERNET, PVOID, DWORD, DWORD *, int *);
    DWORD (WINAPI *shutdown)(HINTERNET, USHORT, PVOID, DWORD);
    DWORD (WINAPI *query_close)(HINTERNET, USHORT *, PVOID, DWORD, DWORD *);
} W;

static int engine_probe(void) {
    static SRWLOCK once = SRWLOCK_INIT;
    static int done, ok;
    AcquireSRWLockExclusive(&once);
    if (!done) {
        done = 1;
        HMODULE m = GetModuleHandleW(L"winhttp.dll");
        if (!m) m = LoadLibraryExW(L"winhttp.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
#define SYM(field, name) (*(FARPROC *)&W.field = GetProcAddress(m, name)) != NULL
        ok = m && SYM(complete_upgrade, "WinHttpWebSocketCompleteUpgrade") && SYM(send, "WinHttpWebSocketSend") &&
             SYM(receive, "WinHttpWebSocketReceive") && SYM(shutdown, "WinHttpWebSocketShutdown") &&
             SYM(query_close, "WinHttpWebSocketQueryCloseStatus");
#undef SYM
    }
    ReleaseSRWLockExclusive(&once);
    return ok;
}
static int engine_ready(void) { return engine_probe() && sockets_ready(); }
static int engine_usable(void) { return engine_ready(); }   /* (WinHTTP's start is cheap and races nothing at the exit) */

static wchar_t *wide(const char *s, size_t n) {
    const int k = n ? MultiByteToWideChar(CP_UTF8, 0, s, (int)n, NULL, 0) : 0;
    wchar_t *w = (wchar_t *)malloc(sizeof *w * (size_t)(k + 1));
    if (!w) return NULL;
    if (k) MultiByteToWideChar(CP_UTF8, 0, s, (int)n, w, k);
    w[k] = 0;
    return w;
}
static char *narrow(const wchar_t *w) {
    const int k = WideCharToMultiByte(CP_UTF8, 0, w, -1, NULL, 0, NULL, NULL);
    char *s = k > 0 ? (char *)malloc((size_t)k) : NULL;
    if (s) WideCharToMultiByte(CP_UTF8, 0, w, -1, s, k, NULL, NULL);
    return s;
}

/* The request's path and query of a URL (no fragment), "/" when it has none */
static wchar_t *path_of(const char *url) {
    const char *rest = "";
    char origin[300];
    if (!bnet_origin_of(url, origin, sizeof origin, &rest)) return NULL;
    const size_t n = strcspn(rest, "#");
    if (!n || rest[0] != '/') {
        char *p = (char *)malloc(n + 2);
        if (!p) return NULL;
        p[0] = '/';
        memcpy(p + 1, rest, n);
        p[n + 1] = 0;
        wchar_t *w = wide(p, n + 1);
        free(p);
        return w;
    }
    return wide(rest, n);
}

/* The headers of the response, as Heads keeps them */
static void win_heads(HINTERNET req, Heads *h) {
    heads_reset(h);
    DWORD size = 0;
    WinHttpQueryHeaders(req, WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_HEADER_NAME_BY_INDEX, NULL, &size, WINHTTP_NO_HEADER_INDEX);
    if (!size || size > 256u << 10) return;
    wchar_t *w = (wchar_t *)malloc(size + sizeof(wchar_t));
    if (!w) return;
    if (WinHttpQueryHeaders(req, WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_HEADER_NAME_BY_INDEX, w, &size, WINHTTP_NO_HEADER_INDEX)) {
        w[size / sizeof(wchar_t)] = 0;
        char *s = narrow(w);
        int first = 1;
        for (char *line = s; line && *line;) {
            const size_t n = strcspn(line, "\n");
            if (!first) heads_line(h, line, n);
            first = 0;
            line += n + (line[n] == '\n');
        }
        free(s);
    }
    free(w);
}

/* The address WinHTTP connected to, checked before anything is sent on it: WinHTTP resolves the host itself, so the
   connection's own address is what the rule is kept against (a refused one closes the request in the callback, before
   the TLS handshake and the request) */
typedef struct {
    int lan;
    int refused;   /* the address was one only net.lan reaches, or not one at all */
} WinPeer;
static void CALLBACK win_status(HINTERNET h, DWORD_PTR ctx, DWORD status, LPVOID info, DWORD len) {
    (void)len;
    WinPeer *p = (WinPeer *)ctx;
    if (!p || status != WINHTTP_CALLBACK_STATUS_CONNECTED_TO_SERVER) return;
    char *a = info ? narrow((const wchar_t *)info) : NULL;
    if (bnet_peer_refused(a, p->lan)) {
        p->refused = 1;
        WinHttpCloseHandle(h);   /* (cancels the request: WinHttpSendRequest fails) */
    }
    free(a);
}

/* A request made and its response's head read: the request handle (status in *status), or NULL with result and why */
static HINTERNET win_request(HINTERNET session, const char *url, const char *host, int port, int lan, const char *method,
                             const char *headers, const uint8_t *body, size_t body_len, int websocket, int *status,
                             HINTERNET *connect_out, int *result, char *why, size_t wcap) {
    *connect_out = NULL;
    wchar_t *whost = wide(host, strlen(host)), *wpath = path_of(url), *wmethod = wide(method, strlen(method));
    wchar_t *wheaders = NULL;
    if (headers && *headers) {   /* ("\n" lines to "\r\n") */
        size_t n = strlen(headers), k = 0;
        char *crlf = (char *)malloc(2 * n + 1);
        if (crlf) {
            for (size_t i = 0; i < n; i++) {
                if (headers[i] == '\n') crlf[k++] = '\r';
                crlf[k++] = headers[i];
            }
            wheaders = wide(crlf, k);
            free(crlf);
        }
    }
    WinPeer *peer = (WinPeer *)calloc(1, sizeof *peer);
    if (peer) peer->lan = lan;
    HINTERNET conn = whost && peer ? WinHttpConnect(session, whost, (INTERNET_PORT)port, 0) : NULL;
    HINTERNET req = conn && wpath && wmethod ? WinHttpOpenRequest(conn, wmethod, wpath, NULL, WINHTTP_NO_REFERER,
                                                                  WINHTTP_DEFAULT_ACCEPT_TYPES, WINHTTP_FLAG_SECURE) : NULL;
    int ok = req != NULL;
    if (ok) {
        DWORD off = WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES;
        WinHttpSetOption(req, WINHTTP_OPTION_DISABLE_FEATURE, &off, sizeof off);
        DWORD_PTR ctx = (DWORD_PTR)peer;
        ok = WinHttpSetOption(req, WINHTTP_OPTION_CONTEXT_VALUE, &ctx, sizeof ctx) &&
             WinHttpSetStatusCallback(req, win_status, WINHTTP_CALLBACK_FLAG_CONNECT_TO_SERVER, 0) !=
                 WINHTTP_INVALID_STATUS_CALLBACK;
        if (ok && websocket) ok = WinHttpSetOption(req, WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET, NULL, 0);
    }
    ok = ok && WinHttpSendRequest(req, wheaders ? wheaders : WINHTTP_NO_ADDITIONAL_HEADERS, wheaders ? (DWORD)-1L : 0,
                                  (LPVOID)body, (DWORD)body_len, (DWORD)body_len, (DWORD_PTR)peer) &&
         WinHttpReceiveResponse(req, NULL);
    if (ok && peer->refused) ok = 0;
    if (ok) {
        DWORD st = 0, sz = sizeof st;
        WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_HEADER_NAME_BY_INDEX, &st,
                            &sz, WINHTTP_NO_HEADER_INDEX);
        *status = (int)st;
        WinHttpSetStatusCallback(req, NULL, 0, 0);
    } else {
        const DWORD err = GetLastError();
        if (peer && peer->refused) {
            *result = BNET_E_ADDRESS;
            snprintf(why, wcap, "%s connected to an address on this PC or your own network (the mod would need net.lan)", host);
            req = NULL;   /* (closed in the callback) */
        } else {
            *result = err == ERROR_WINHTTP_TIMEOUT ? BNET_E_TIMEOUT : BNET_E_FAILED;
            snprintf(why, wcap, "WinHTTP error %lu", (unsigned long)err);
            if (req) WinHttpCloseHandle(req);
            req = NULL;
        }
    }
    free(whost), free(wpath), free(wmethod), free(wheaders);
    if (!req && conn) WinHttpCloseHandle(conn), conn = NULL;
    free(peer);   /* (no callback is left on a request: removed above, or the request closed) */
    *connect_out = conn;
    return req;
}

static HINTERNET win_session(uint32_t timeout_ms) {
    HINTERNET s = WinHttpOpen(L"Claysong", WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
    if (s) {
        const int t = (int)(timeout_ms ? timeout_ms : 30000);
        WinHttpSetTimeouts(s, t, t, t, t);
    }
    return s;
}

static void fetch_main(void *arg) {
    Conn *c = (Conn *)arg;
    Engine *e = c->e;
    char url[BNET_URL_MAX + 1], why[300] = "", host[260], addr[64];
    snprintf(url, sizeof url, "%s", c->url);
    char method[BNET_METHOD_MAX + 1];
    snprintf(method, sizeof method, "%s", c->method && *c->method ? c->method : "GET");
    int send_body = c->body_len > 0, result = BNET_OK, status = 0, port = 443, lan = 0;
    Heads *h = (Heads *)calloc(1, sizeof *h);
    Body b = {0};
    HINTERNET session = h ? win_session(c->timeout_ms) : NULL;
    if (!session) {
        free(h);
        send_opened(e, c->id, BNET_E_FAILED, 0, url, NULL, NULL);
        conn_finish(c, BNET_E_FAILED, 0, "WinHTTP could not start");
        return;
    }
    const uint64_t deadline = now_ms() + (c->timeout_ms ? c->timeout_ms : 30000);
    for (int hop = 0;; hop++) {
        result = check_url(c, url, host, sizeof host, &port, addr, sizeof addr, &lan, why, sizeof why);
        if (result != BNET_OK) {
            if (hop && result == BNET_E_REFUSED) result = BNET_E_REDIRECT;
            break;
        }
        HINTERNET conn = NULL;
        HINTERNET req = win_request(session, url, host, port, lan, method, c->headers, send_body ? c->body : NULL,
                                    send_body ? c->body_len : 0, 0, &status, &conn, &result, why, sizeof why);
        if (!req) break;
        win_heads(req, h);
        const int r = next_hop(c, hop, status, h->location, url, method, sizeof method, &send_body, why, sizeof why);
        if (r >= 0) {
            WinHttpCloseHandle(req), WinHttpCloseHandle(conn);
            if (r != BNET_OK) {
                result = r;
                break;
            }
            continue;
        }
        uint8_t chunk[16384];
        for (;;) {
            if (conn_closing(c)) {
                lock(&e->lk);
                result = c->close_result ? c->close_result : BNET_E_FAILED;
                snprintf(why, sizeof why, "%s", c->close_result ? c->close_reason : "closed");
                unlock(&e->lk);
                break;
            }
            if (now_ms() > deadline) {
                result = BNET_E_TIMEOUT, snprintf(why, sizeof why, "it took longer than its timeout");
                break;
            }
            if (!pace_rx(c)) continue;
            DWORD got = 0;
            if (!WinHttpReadData(req, chunk, sizeof chunk, &got)) {
                result = GetLastError() == ERROR_WINHTTP_TIMEOUT ? BNET_E_TIMEOUT : BNET_E_FAILED;
                snprintf(why, sizeof why, "the body could not be read");
                break;
            }
            if (!got) break;
            rate_add(e, c->mod, RX, got);
            if (!body_add(&b, chunk, got)) {
                result = BNET_E_LIMIT, snprintf(why, sizeof why, "the body is larger than %u bytes", BNET_MESSAGE_MAX);
                break;
            }
        }
        WinHttpCloseHandle(req), WinHttpCloseHandle(conn);
        break;
    }
    WinHttpCloseHandle(session);
    send_opened(e, c->id, result, result == BNET_OK ? status : 0, url, NULL, result == BNET_OK ? h->buf : NULL);
    if (result == BNET_OK) send_data(e, c->id, 1, b.p, b.n);
    free(b.p), free(h);
    conn_finish(c, result, 0, why);
}

/* The receiving half of a WebSocket, on a thread of its own (WinHTTP's receive waits) */
typedef struct {
    Conn *c;
    HINTERNET ws;
    int done;          /* the thread has finished (under the engine's lock) */
    int result, code;
    char why[BNET_REASON_MAX + 1];
} WsRx;

static void ws_rx_main(void *arg) {
    WsRx *x = (WsRx *)arg;
    Conn *c = x->c;
    Engine *e = c->e;
    uint8_t *buf = (uint8_t *)malloc(WS_BUF);
    Body msg = {0};
    x->result = BNET_E_FAILED, x->code = 1006, snprintf(x->why, sizeof x->why, "the connection was lost");
    while (buf) {
        if (!pace_rx(c) && !conn_closing(c)) continue;
        DWORD got = 0;
        int type = 0;
        const DWORD r = W.receive(x->ws, buf, WS_BUF, &got, &type);
        if (r != NO_ERROR) break;
        if (type == WSB_CLOSE) {
            USHORT code = 1005;
            char reason[BNET_CLOSE_REASON_MAX + 1] = "";
            DWORD rn = 0;
            W.query_close(x->ws, &code, reason, BNET_CLOSE_REASON_MAX, &rn);
            reason[rn < BNET_CLOSE_REASON_MAX ? rn : BNET_CLOSE_REASON_MAX] = 0;
            x->result = BNET_OK, x->code = code;
            snprintf(x->why, sizeof x->why, "%s", reason);
            break;
        }
        rate_add(e, c->mod, RX, got);
        if (!body_add(&msg, buf, got)) {
            conn_stop(c, BNET_E_LIMIT, 1009, "a message larger than the limit");
            break;
        }
        if (type == WSB_BINARY_FRAGMENT || type == WSB_UTF8_FRAGMENT) continue;
        const int binary = type == WSB_BINARY_MESSAGE;
        if (!binary && !bnet_utf8_ok(msg.p, msg.n)) {
            conn_stop(c, BNET_E_FAILED, 1007, "a text message that is not UTF-8");
            break;
        }
        send_data(e, c->id, binary, msg.p, msg.n);
        msg.n = 0;
    }
    free(msg.p), free(buf);
    lock(&e->lk);
    x->done = 1;
    cond_wake(&e->cv);
    unlock(&e->lk);
    thread_done();
}

static void ws_main(void *arg) {
    Conn *c = (Conn *)arg;
    Engine *e = c->e;
    char why[300] = "", host[260], addr[64];
    int port = 443, status = 0, result, lan = 0;
    result = check_url(c, c->url, host, sizeof host, &port, addr, sizeof addr, &lan, why, sizeof why);
    HINTERNET session = result == BNET_OK ? win_session(c->timeout_ms) : NULL, conn = NULL, req = NULL, ws = NULL;
    if (result == BNET_OK && !session) result = BNET_E_FAILED, snprintf(why, sizeof why, "WinHTTP could not start");
    char *headers = NULL;
    if (result == BNET_OK && c->protocols && *c->protocols) {
        headers = (char *)malloc(strlen(c->protocols) + 40);
        if (headers) sprintf(headers, "Sec-WebSocket-Protocol: %s\n", c->protocols);
    }
    Heads *h = (Heads *)calloc(1, sizeof *h);
    if (result == BNET_OK && h) {
        req = win_request(session, c->url, host, port, lan, "GET", headers, NULL, 0, 1, &status, &conn, &result, why,
                          sizeof why);
        if (req && status != 101) result = BNET_E_FAILED, snprintf(why, sizeof why, "the server answered %d, not 101", status);
        if (req && result == BNET_OK) {
            win_heads(req, h);
            /* (an idle WebSocket is not a timeout: its receive waits for as long as it is open, and WinHTTP's keepalive
               pings keep it alive) */
            DWORD forever = 0;
            WinHttpSetOption(req, WINHTTP_OPTION_RECEIVE_TIMEOUT, &forever, sizeof forever);
            ws = W.complete_upgrade(req, 0);
            if (!ws) result = BNET_E_FAILED, snprintf(why, sizeof why, "the WebSocket upgrade failed");
            else WinHttpSetOption(ws, WINHTTP_OPTION_RECEIVE_TIMEOUT, &forever, sizeof forever);
        }
        if (req) WinHttpCloseHandle(req);
    }
    free(headers);
    if (result != BNET_OK || !h) {
        send_opened(e, c->id, h ? result : BNET_E_FAILED, 0, c->url, NULL, NULL);
        if (conn) WinHttpCloseHandle(conn);
        if (session) WinHttpCloseHandle(session);
        free(h);
        conn_finish(c, h ? result : BNET_E_FAILED, 0, h ? why : "out of memory");
        return;
    }
    send_opened(e, c->id, BNET_OK, status, c->url, h->protocol, NULL);
    free(h);
    WsRx *x = (WsRx *)calloc(1, sizeof *x);
    if (x) x->c = c, x->ws = ws;
    if (!x || !thread_start(ws_rx_main, x)) {
        free(x);
        WinHttpCloseHandle(ws), WinHttpCloseHandle(conn), WinHttpCloseHandle(session);
        conn_finish(c, BNET_E_FAILED, 1006, "out of threads");
        return;
    }
    int close_sent = 0, code = 1006;
    uint64_t close_by = 0;
    result = BNET_E_FAILED;
    snprintf(why, sizeof why, "the connection was lost");
    for (;;) {
        lock(&e->lk);
        const int rx_done = x->done;
        if (!rx_done && !c->out && !(conn_closing(c) && !close_sent)) cond_wait(&e->cv, &e->lk, 50);
        unlock(&e->lk);
        if (rx_done) {
            result = x->result, code = x->code;
            snprintf(why, sizeof why, "%s", x->why);
            lock(&e->lk);
            if (close_sent && c->close_result) result = c->close_result, snprintf(why, sizeof why, "%s", c->close_reason);
            unlock(&e->lk);
            break;
        }
        if (conn_closing(c) && !close_sent) {   /* (between messages: WinHTTP sends each whole, on this thread) */
            lock(&e->lk);
            const USHORT cc = (USHORT)c->close_code;
            char reason[BNET_CLOSE_REASON_MAX + 1];
            snprintf(reason, sizeof reason, "%s", c->close_reason);
            unlock(&e->lk);
            W.shutdown(ws, cc, reason, (DWORD)strlen(reason));
            close_sent = 1, close_by = now_ms() + CLOSE_WAIT_MS;
        }
        if (close_sent && now_ms() > close_by) {
            lock(&e->lk);
            result = c->close_result ? c->close_result : BNET_OK, code = c->close_code;
            snprintf(why, sizeof why, "%s", c->close_result ? c->close_reason : "");
            unlock(&e->lk);
            break;
        }
        for (OutMsg *m; !close_sent && (m = conn_pop(c));) {
            const DWORD r = W.send(ws, m->binary ? WSB_BINARY_MESSAGE : WSB_UTF8_MESSAGE, m->d, (DWORD)m->n);
            free(m);
            if (r != NO_ERROR) conn_stop(c, BNET_E_FAILED, 0, "a message could not be sent");
        }
    }
    WinHttpCloseHandle(ws);   /* (ends a receive still waiting) */
    lock(&e->lk);
    while (!x->done) cond_wait(&e->cv, &e->lk, 50);
    unlock(&e->lk);
    free(x);
    WinHttpCloseHandle(conn), WinHttpCloseHandle(session);
    conn_finish(c, result, code, why);
}
#endif   /* _WIN32 */

/* ---- claysong/ipc: a local connection's thread (BNET_IPC) ----
   One thread a connection: it resolves the endpoint (bnet_ipc_resolve), connects within the open's timeout, then moves
   bytes both ways until either end closes: what the game queued (SEND, in order) is written, what comes is sent back as
   DATA of at most BNET_IPC_MESSAGE_MAX, within the mod's BNET_IPC_RATE. CLOSED: BNET_OK when the other end ended it or
   the game closed it, BNET_E_FAILED when it broke or nothing listens there, the stop's own result otherwise. */

/* the result and reason of a connection that is closing (the game's close: BNET_OK) */
static int ipc_stop_result(Conn *c, char *why, size_t cap) {
    lock(&c->e->lk);
    const int r = c->close_result;
    snprintf(why, cap, "%s", r ? c->close_reason : "closed");
    unlock(&c->e->lk);
    return r;
}

#ifndef _WIN32
#include <fcntl.h>

/* every byte of d written, waiting while the socket is full (0: it broke, or the connection is closing) */
static int ipc_write_all(Conn *c, int fd, const uint8_t *d, size_t n) {
    while (n) {
        const ssize_t w = send(fd, d, n, MSG_NOSIGNAL);
        if (w > 0) {
            d += w, n -= (size_t)w;
            continue;
        }
        if (w < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) {
            if (conn_closing(c)) return 0;
            struct pollfd pf = {fd, POLLOUT, 0};
            poll(&pf, 1, 100);
            continue;
        }
        return 0;
    }
    return 1;
}

static void ipc_main(void *arg) {
    Conn *c = (Conn *)arg;
    Engine *e = c->e;
    char path[IPC_PATH_MAX + 1], why[300] = "";
    int result = bnet_ipc_resolve(c->url, path, sizeof path, why, sizeof why), fd = -1;
    uint8_t *buf = NULL;
    if (result != BNET_OK) goto refused;
    struct sockaddr_un a;
    memset(&a, 0, sizeof a);
    a.sun_family = AF_UNIX;
    memcpy(a.sun_path, path, strlen(path));
    fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    buf = (uint8_t *)malloc(BNET_IPC_MESSAGE_MAX);
    if (fd < 0 || !buf) {
        result = BNET_E_FAILED, snprintf(why, sizeof why, "no socket (out of descriptors or memory)");
        goto refused;
    }
    lock(&e->lk);
    c->sock = fd;   /* (a stop shuts it down: a connect that waits ends now) */
    unlock(&e->lk);
    if (connect(fd, (struct sockaddr *)&a, sizeof a)) {
        if (errno != EINPROGRESS && errno != EAGAIN) {
            result = BNET_E_FAILED;
            snprintf(why, sizeof why, "%s: %s", c->url, errno == ENOENT || errno == ECONNREFUSED ? "nothing listens there"
                                                                                          : strerror(errno));
            goto refused;
        }
        /* (a listener whose queue is full answers EAGAIN, and a Unix socket's connect is never left in progress: tried
           again every 50 ms, within the timeout) */
        const uint64_t until = now_ms() + (c->timeout_ms ? c->timeout_ms : BNET_IPC_TIMEOUT_MS);
        int err = errno;
        while (err == EAGAIN || err == EINPROGRESS) {
            if (conn_closing(c) || now_ms() >= until) break;
            sleep_ms(50);
            err = connect(fd, (struct sockaddr *)&a, sizeof a) ? errno : 0;
            if (err == EISCONN) err = 0;
        }
        if (conn_closing(c)) {
            result = ipc_stop_result(c, why, sizeof why);
            if (!result) result = BNET_E_FAILED;
            goto refused;
        }
        if (err) {
            result = err == EAGAIN || err == EINPROGRESS ? BNET_E_TIMEOUT : BNET_E_FAILED;
            snprintf(why, sizeof why, "%s: %s", c->url, result == BNET_E_TIMEOUT ? "no answer in time" : strerror(err));
            goto refused;
        }
    }
    send_opened(e, c->id, BNET_OK, 0, c->url, NULL, NULL);
    result = BNET_E_FAILED, snprintf(why, sizeof why, "the connection was lost");
    for (;;) {
        if (conn_closing(c)) {
            result = ipc_stop_result(c, why, sizeof why);
            break;
        }
        int broke = 0;
        for (OutMsg *m; !broke && (m = conn_pop(c));) {
            if (!ipc_write_all(c, fd, m->d, m->n) && !conn_closing(c)) broke = 1;
            free(m);
        }
        if (broke) {
            snprintf(why, sizeof why, "%s: what the mod sent could not be written (the other end has gone)", c->url);
            break;
        }
        const unsigned w = ipc_rate_wait(e, c->mod, RX);
        if (w) {
            sleep_ms(w > 50 ? 50 : w);
            continue;
        }
        struct pollfd pf = {fd, POLLIN, 0};
        if (poll(&pf, 1, 100) <= 0) continue;
        const ssize_t got = recv(fd, buf, BNET_IPC_MESSAGE_MAX, 0);
        if (got > 0) {
            ipc_rate_add(e, c->mod, RX, (size_t)got);
            send_data(e, c->id, 1, buf, (size_t)got);
            continue;
        }
        if (got < 0 && (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR)) continue;
        if (conn_closing(c)) {
            result = ipc_stop_result(c, why, sizeof why);
            break;
        }
        if (!got) result = BNET_OK, snprintf(why, sizeof why, "closed by the other end");
        else snprintf(why, sizeof why, "%s: %s", c->url, strerror(errno));
        break;
    }
    goto done;
refused:
    send_opened(e, c->id, result, 0, c->url, NULL, NULL);
done:
    lock(&e->lk);
    c->sock = -1;
    unlock(&e->lk);
    if (fd >= 0) close(fd);
    free(buf);
    conn_finish(c, result, result == BNET_OK ? 1000 : 1006, why);
}
#else
static void ipc_main(void *arg) {
    Conn *c = (Conn *)arg;
    Engine *e = c->e;
    char path[IPC_PATH_MAX + 1], why[300] = "";
    int result = bnet_ipc_resolve(c->url, path, sizeof path, why, sizeof why);
    HANDLE p = INVALID_HANDLE_VALUE;
    uint8_t *buf = NULL;
    wchar_t *name = NULL;
    if (result != BNET_OK) goto refused;
    name = wide(path, strlen(path));
    buf = (uint8_t *)malloc(BNET_IPC_MESSAGE_MAX);
    if (!name || !buf) {
        result = BNET_E_FAILED, snprintf(why, sizeof why, "out of memory");
        goto refused;
    }
    const uint64_t until = now_ms() + (c->timeout_ms ? c->timeout_ms : BNET_IPC_TIMEOUT_MS);
    for (;;) {
        /* (identification only: a program that made a pipe of this name cannot act as this process) */
        p = CreateFileW(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING,
                        SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, NULL);
        if (p != INVALID_HANDLE_VALUE) break;
        const DWORD err = GetLastError();
        const uint64_t now = now_ms();
        if (err == ERROR_PIPE_BUSY && now < until && !conn_closing(c)) {
            WaitNamedPipeW(name, (DWORD)(until - now > 200 ? 200 : until - now));
            continue;
        }
        result = err == ERROR_PIPE_BUSY ? BNET_E_TIMEOUT : BNET_E_FAILED;
        snprintf(why, sizeof why, "%s: %s", c->url, err == ERROR_FILE_NOT_FOUND ? "nothing listens there"
                                                    : err == ERROR_PIPE_BUSY ? "no answer in time" : "it could not be opened");
        goto refused;
    }
    send_opened(e, c->id, BNET_OK, 0, c->url, NULL, NULL);
    result = BNET_E_FAILED, snprintf(why, sizeof why, "the connection was lost");
    for (;;) {
        if (conn_closing(c)) {
            result = ipc_stop_result(c, why, sizeof why);
            break;
        }
        int broke = 0;
        for (OutMsg *m; !broke && (m = conn_pop(c));) {
            DWORD done = 0;
            if (!WriteFile(p, m->d, (DWORD)m->n, &done, NULL) || done != m->n) broke = 1;
            free(m);
        }
        if (broke) {
            snprintf(why, sizeof why, "%s: what the mod sent could not be written (the other end has gone)", c->url);
            break;
        }
        const unsigned w = ipc_rate_wait(e, c->mod, RX);
        if (w) {
            sleep_ms(w > 50 ? 50 : w);
            continue;
        }
        DWORD avail = 0;
        if (!PeekNamedPipe(p, NULL, 0, NULL, &avail, NULL)) {
            const DWORD err = GetLastError();
            if (err == ERROR_BROKEN_PIPE || err == ERROR_PIPE_NOT_CONNECTED) result = BNET_OK, snprintf(why, sizeof why, "closed by the other end");
            else snprintf(why, sizeof why, "%s: the pipe broke", c->url);
            break;
        }
        if (!avail) {   /* (nothing to read: wait for a send, a close, or 50 ms) */
            lock(&e->lk);
            if (!c->out && !conn_closing(c)) cond_wait(&e->cv, &e->lk, 50);
            unlock(&e->lk);
            continue;
        }
        DWORD got = 0;
        if (!ReadFile(p, buf, avail < BNET_IPC_MESSAGE_MAX ? avail : BNET_IPC_MESSAGE_MAX, &got, NULL)) {
            snprintf(why, sizeof why, "%s: the pipe broke", c->url);
            break;
        }
        if (got) {
            ipc_rate_add(e, c->mod, RX, got);
            send_data(e, c->id, 1, buf, got);
        }
    }
    goto done;
refused:
    send_opened(e, c->id, result, 0, c->url, NULL, NULL);
done:
    if (p != INVALID_HANDLE_VALUE) CloseHandle(p);
    free(name);
    free(buf);
    conn_finish(c, result, result == BNET_OK ? 1000 : 1006, why);
}
#endif

/* (host/sandbox_linux.c, a run the sandbox set out to confine) links come from the builder's net channel only */
static int (*builder_running)(void), (*builder_channel)(void);
void bnet_use_builder(int (*running)(void), int (*channel)(void)) {
    builder_running = running;
    __atomic_store_n(&builder_channel, channel, __ATOMIC_RELEASE);
}
static int routed(void) { return __atomic_load_n(&builder_channel, __ATOMIC_ACQUIRE) != NULL; }

int bnet_available(void) {
    if (routed()) return builder_running && builder_running();   /* (the builder's libcurl: its HELLO_R says, an open is refused) */
    return engine_probe();
}

int bnet_ipc_available(void) { return routed() ? builder_running && builder_running() : 1; }

/* ---- the engine's messages ---- */

static void refuse_open(Engine *e, uint32_t conn, const char *url, int result, const char *why) {
    send_opened(e, conn, result, 0, url, NULL, NULL);
    send_closed(e, conn, result, 0, why);
}

static Conn *conn_of(Engine *e, uint32_t id) {
    Conn *c = e->conns;
    while (c && c->id != id) c = c->next;
    return c;
}

/* A connection's message the engine could not read: that connection fails (one not open yet is refused), the connection goes on */
static void bad_message(Engine *e, uint16_t type, uint32_t conn) {
    lock(&e->lk);
    Conn *c = conn_of(e, conn);
    if (c) conn_stop_locked(c, BNET_E_FAILED, 1002, "the game sent a message the engine could not read");
    unlock(&e->lk);
    if (!c && type == BNET_M_OPEN) refuse_open(e, conn, NULL, BNET_E_FAILED, "an open the engine could not read");
}

/* One whole message from the game: 0 when it breaks the connection's rules (the connection ends) */
static int handle(Engine *e, uint32_t conn, const BNetMsg *m) {
    switch (m->type) {
    case BNET_M_HELLO: {
        BNetWriter w = {0};
        bnet_wr32(&w, BNET_VERSION);
        bnet_wr8(&w, (uint8_t)engine_usable());   /* (said, not started: engine_ready at a server's first connection) */
        send_message(e->pipe, 0, BNET_M_HELLO_R, 0, &w);
        return 1;
    }
    case BNET_M_GRANT: {
        Grant *g = (Grant *)calloc(1, sizeof *g);
        if (!g || !(g->origins = (char **)calloc((size_t)m->norigins + 1, sizeof *g->origins))) {
            free(g);
            return 0;
        }
        g->mod = m->mod, g->any = m->any, g->lan = m->lan;
        for (int i = 0; i < m->norigins; i++) {   /* (an origin that is not one is left out: it grants nothing) */
            char *o = dupn(m->origins[i].p, m->origins[i].n);
            const char *rest;
            char norm[300];
            if (o && bnet_origin_of(o, norm, sizeof norm, &rest) && !*rest) g->origins[g->n++] = o;
            else free(o);
        }
        if (m->nipc && !(g->ipc = (char **)calloc((size_t)m->nipc, sizeof *g->ipc))) {
            grant_free(g);
            return 0;
        }
        for (int i = 0; i < m->nipc; i++) {   /* (likewise a pattern that is not one: host/ipc_endpoint.h) */
            char *o = dupn(m->ipc[i].p, m->ipc[i].n);
            if (o && ipc_pattern_ok(o, NULL, 0)) g->ipc[g->nipc++] = o;
            else free(o);
        }
        int keep = g->any || g->n || g->nipc || g->refused[0];
        lock(&e->lk);
        int grants = 0, replaces = 0;
        for (Grant *q = e->grants; q; q = q->next) grants++, replaces |= q->mod == m->mod;
        if (keep && !replaces && grants >= BNET_GRANTS_MAX) {   /* (a new mod number past the cap: it grants nothing) */
            fprintf(stderr, "net: refused mod %u's network grant: more than %d mods' grants\n", m->mod, BNET_GRANTS_MAX);
            keep = 0;
        }
        for (Grant **pp = &e->grants; *pp; pp = &(*pp)->next)
            if ((*pp)->mod == m->mod) {
                Grant *old = *pp;
                *pp = old->next;
                g->window = old->window, g->used[RX] = old->used[RX], g->used[TX] = old->used[TX];
                g->ipc_window = old->ipc_window, g->ipc_used[RX] = old->ipc_used[RX], g->ipc_used[TX] = old->ipc_used[TX];
                memcpy(g->attempts, old->attempts, sizeof g->attempts), g->attempt_at = old->attempt_at;
                grant_free(old);
                break;
            }
        if (keep) g->next = e->grants, e->grants = g;
        for (Conn *c = e->conns; c; c = c->next)   /* (what the new grant does not cover is closed: every grant change) */
            if (c->mod == m->mod &&
                !(c->kind == BNET_IPC ? ipc_endpoint_in((const char *const *)g->ipc, g->nipc, c->url)
                                      : bnet_origin_granted(c->url, g->any, (const char *const *)g->origins, g->n)))
                conn_stop_locked(c, BNET_E_REFUSED, 1008, "the mod's grant was taken back");
        unlock(&e->lk);
        if (!keep) grant_free(g);
        return 1;
    }
    case BNET_M_OPEN: {
        char why[256] = "";
        char *url = dupn(m->url.p, m->url.n);
        if (!url) return 0;
        const int ipc = m->kind == BNET_IPC;
        lock(&e->lk);
        int count = 0, attempts = 0, all = 0;
        const int exists = conn_of(e, conn) != NULL;
        for (Conn *c = e->conns; c; c = c->next) count += c->mod == m->mod && (c->kind == BNET_IPC) == ipc, all++;
        Grant *gr = grant_of(e, m->mod);
        char refused[sizeof gr->refused] = "";
        if (gr) memcpy(refused, gr->refused, sizeof refused);
        int granted = gr != NULL && !refused[0];
        if (ipc && granted) {   /* (the endpoint one of its patterns; every attempt counted, refused or not) */
            granted = ipc_endpoint_ok(url) && ipc_endpoint_in((const char *const *)gr->ipc, gr->nipc, url);
            const uint64_t now = now_ms();
            for (int i = 0; i < BNET_IPC_CONNECTS; i++)
                attempts += gr->attempts[i] && now - gr->attempts[i] < BNET_IPC_CONNECTS_WINDOW_MS;
            if (attempts < BNET_IPC_CONNECTS) gr->attempts[gr->attempt_at] = now ? now : 1,
                                              gr->attempt_at = (gr->attempt_at + 1) % BNET_IPC_CONNECTS;
        }
        unlock(&e->lk);
        if (exists) {   /* (a number still in use: that connection fails, and no second one is made) */
            free(url);
            bad_message(e, BNET_M_SEND, conn);
            return 1;
        }
        int result = BNET_OK;
        char *headers = dupn(m->headers.p, m->headers.n);
        if (ipc) {   /* (a local endpoint: no TLS library needed; the build's own list holds whatever was granted) */
            if (!headers) result = BNET_E_FAILED, snprintf(why, sizeof why, "out of memory");
            else if (!ipc_endpoint_ok(url)) result = BNET_E_REFUSED, snprintf(why, sizeof why, "not a local endpoint");
            else if (refused[0]) result = BNET_E_REFUSED, snprintf(why, sizeof why, "the builder refused the mod's grant: %.200s", refused);
            else if (!granted) result = BNET_E_REFUSED, snprintf(why, sizeof why, "%.200s is not an endpoint the mod declares", url);
            else if (!bnet_ipc_allowed(url))
                result = BNET_E_REFUSED, snprintf(why, sizeof why, "%.200s is not an endpoint this build's mods declare", url);
            else if (count >= BNET_IPC_CONNECTIONS)
                result = BNET_E_LIMIT, snprintf(why, sizeof why, "a mod has at most %d local connections", BNET_IPC_CONNECTIONS);
            else if (attempts >= BNET_IPC_CONNECTS)
                result = BNET_E_LIMIT, snprintf(why, sizeof why, "more than %d connect attempts in %u s", BNET_IPC_CONNECTS,
                                                BNET_IPC_CONNECTS_WINDOW_MS / 1000);
        } else if (!engine_ready()) result = BNET_E_UNAVAILABLE, snprintf(why, sizeof why, "no network engine on this system");
        else if (refused[0]) result = BNET_E_REFUSED, snprintf(why, sizeof why, "the builder refused the mod's grant: %.200s", refused);
        else if (!granted) result = BNET_E_REFUSED, snprintf(why, sizeof why, "the mod holds no network permission");
        else if (count >= BNET_CONNECTIONS) result = BNET_E_LIMIT, snprintf(why, sizeof why, "a mod has at most %d connections", BNET_CONNECTIONS);
        else if (!headers || !bnet_headers_ok(headers, why, sizeof why)) result = BNET_E_REFUSED;
        else if (m->kind == BNET_FETCH && !bnet_method_ok((const char *)m->method.p, m->method.n, m->body.n > 0))
            result = BNET_E_REFUSED, snprintf(why, sizeof why, "the method is not GET, HEAD, POST, PUT, PATCH or DELETE, "
                                              "or a GET or HEAD has a body");
        if (result == BNET_OK && all >= BNET_ENGINE_CONNECTIONS)
            result = BNET_E_LIMIT, snprintf(why, sizeof why, "the mods have at most %d connections together", BNET_ENGINE_CONNECTIONS);
        if (result != BNET_OK) {
            refuse_open(e, conn, url, result, why);
            free(url), free(headers);
            return 1;
        }
        Conn *c = (Conn *)calloc(1, sizeof *c);
        if (!c) {
            refuse_open(e, conn, url, BNET_E_FAILED, "out of memory");
            free(url), free(headers);
            return 1;
        }
        c->sock = -1;
        c->e = e, c->id = conn, c->mod = m->mod, c->kind = m->kind, c->url = url, c->headers = headers;
        c->method = dupn(m->method.p, m->method.n);
        c->protocols = dupn(m->protocols.p, m->protocols.n);
        c->body = m->body.n ? (uint8_t *)dupn(m->body.p, m->body.n) : NULL;
        c->body_len = c->body ? m->body.n : 0;
        c->timeout_ms = m->timeout_ms;
        lock(&e->lk);
        c->next = e->conns, e->conns = c;
        e->threads++;
        unlock(&e->lk);
        if (!thread_start(c->kind == BNET_IPC ? ipc_main : c->kind == BNET_WEBSOCKET ? ws_main : fetch_main, c)) {
            send_opened(e, conn, BNET_E_FAILED, 0, url, NULL, NULL);
            __atomic_add_fetch(&live_threads, 1, __ATOMIC_ACQ_REL);   /* (conn_finish counts one out) */
            conn_finish(c, BNET_E_FAILED, 0, "out of threads");
        }
        return 1;
    }
    case BNET_M_SEND: {
        OutMsg *o = (OutMsg *)malloc(sizeof *o + m->data.n);
        if (!o) return 0;
        o->next = NULL, o->binary = m->binary, o->n = m->data.n;
        if (m->data.n) memcpy(o->d, m->data.p, m->data.n);
        lock(&e->lk);
        Conn *c = conn_of(e, conn);
        int queued = 0;
        if (c && (c->kind == BNET_WEBSOCKET || c->kind == BNET_IPC) && !conn_closing(c)) {
            Grant *g = grant_of(e, c->mod);
            int allowed = 1;
            if (g && c->kind == BNET_IPC) {   /* (a local connection's own limits: one send, and its bytes a second) */
                bnet_rate_roll(&g->ipc_window, g->ipc_used, now_ms());
                allowed = o->n <= BNET_IPC_MESSAGE_MAX && g->ipc_used[TX] + o->n <= (uint64_t)BNET_IPC_RATE * BNET_SEND_SLACK;
                g->ipc_used[TX] += o->n;
            } else if (g) {
                bnet_rate_roll(&g->window, g->used, now_ms());
                allowed = bnet_send_allowed(g->used[TX], o->n);
                g->used[TX] += o->n;
            }
            if (!allowed) conn_stop_locked(c, BNET_E_LIMIT, 0, "it sent more than the mod's bytes a second");
            else if (c->out_bytes + o->n > OUT_QUEUE_MAX) conn_stop_locked(c, BNET_E_LIMIT, 0, "too many messages waiting to be sent");
            else {
                if (c->out_tail) c->out_tail->next = o;
                else c->out = o;
                c->out_tail = o, c->out_bytes += o->n, queued = 1;
            }
            cond_wake(&e->cv);
        }
        unlock(&e->lk);
        if (!queued) free(o);   /* (a connection that has just ended: the game hears CLOSED) */
        return 1;
    }
    case BNET_M_CLOSE: {
        lock(&e->lk);
        Conn *c = conn_of(e, conn);
        if (c && !conn_closing(c)) {
            c->close_result = 0;
            c->close_code = m->code == 1000 || (m->code >= 3000 && m->code <= 4999) ? m->code : 1000;
            snprintf(c->close_reason, sizeof c->close_reason, "%.*s", (int)m->reason.n, (const char *)m->reason.p);
            flag_set(&c->closing, 1);
        }
        cond_wake(&e->cv);
        unlock(&e->lk);
        return 1;
    }
    }
    return 0;
}

static void engine_stop_all(Engine *e, const char *why) {
    lock(&e->lk);
    for (Conn *c = e->conns; c; c = c->next) conn_stop_locked(c, BNET_E_FAILED, 0, why);
    cond_wake(&e->cv);
    unlock(&e->lk);
}

/* The engine's loop on one channel, until it ends; then every connection is told to close and waited for, on this (the
   engine's) thread */
static void engine_serve(Engine *e) {
    uint8_t *buf = (uint8_t *)malloc(BNET_FRAME_MAX + 1);
    while (buf) {
        uint16_t type;
        uint32_t conn;
        uint8_t *msg = NULL;
        size_t len = 0;
        const int r = read_message(e->pipe, &e->asms, buf, 0, 200, &type, &conn, &msg, &len);
        if (r < 0) break;
        if (!r) continue;
        BNetMsg *m = (BNetMsg *)malloc(sizeof *m);
        int ok = m != NULL;
        if (ok && bnet_msg_parse(type, msg, len, m)) ok = handle(e, conn, m);
        else if (ok && conn) bad_message(e, type, conn);   /* (one connection's: it fails, the connection goes on) */
        else ok = 0;                                        /* (the connection's own: the connection ends) */
        free(m);
        free(msg);
        if (!ok) break;
    }
    free(buf);
    pipe_close(e->pipe);
    engine_stop_all(e, "the connection to the game ended");
    lock(&e->lk);
    while (e->threads) cond_wait(&e->cv, &e->lk, 100);
    unlock(&e->lk);
    for (Grant *g = e->grants; g;) {
        Grant *next = g->next;
        grant_free(g);
        g = next;
    }
    e->grants = NULL;
    asms_free(&e->asms);
}

static Engine *engine_new(Pipe *p) {
    Engine *e = (Engine *)calloc(1, sizeof *e);
    if (!e) return NULL;
    e->pipe = p;
    lock_init(&e->lk);
    cond_init(&e->cv);
    lock(&live_lock);
    e->next_live = live_engines, live_engines = e;
    unlock(&live_lock);
    return e;
}
static void engine_free(Engine *e) {
    lock(&live_lock);
    for (Engine **pp = &live_engines; *pp; pp = &(*pp)->next_live)
        if (*pp == e) {
            *pp = e->next_live;
            break;
        }
    unlock(&live_lock);
    cond_free(&e->cv);
    lock_free(&e->lk);
    free(e);
}

/* (in-process) the engine's thread: it serves, waits for its connections, and frees itself and its share of the pipe */
static void engine_thread(void *arg) {
    Engine *e = (Engine *)arg;
    engine_serve(e);
    Pipe *p = e->pipe;
    engine_free(e);
    pipe_unref(p);
    thread_done();
}

int bnet_shutdown(void) {
    lock(&live_lock);
    for (Engine *e = live_engines; e; e = e->next_live) {
        pipe_close(e->pipe);
        engine_stop_all(e, "the game is closing");
    }
    unlock(&live_lock);
    const uint64_t until = now_ms() + SHUTDOWN_WAIT_MS;
    while (__atomic_load_n(&live_threads, __ATOMIC_ACQUIRE) > 0 && now_ms() < until) sleep_ms(10);
    return __atomic_load_n(&live_threads, __ATOMIC_ACQUIRE) == 0;
}

/* ---- the game's side ---- */

struct BNetConnection {
    Pipe *pipe;
    Asms asms;
    uint8_t *buf;
    int dead;
    uint32_t *swallow;   /* connections failed here for a message the game could not read: their later events are dropped
                            until the engine's own CLOSED */
    int nswallow, capswallow;
};

static BNetConnection *connection_new(Pipe *p) {
    BNetConnection *l = (BNetConnection *)calloc(1, sizeof *l);
    if (!l || !(l->buf = (uint8_t *)malloc(BNET_FRAME_MAX + 1))) {
        free(l);
        return NULL;
    }
    l->pipe = p;
    BNetWriter w = {0};
    bnet_wr32(&w, BNET_VERSION);
    send_message(p, 1, BNET_M_HELLO, 0, &w);
    return l;
}

// doc: docs/dev/reference/net-engine.md#what-runs-where
#ifdef _WIN32
BNetConnection *bnet_connection_from_handle(void *h) {
    Pipe *p = pipe_new(-1, 1);
    if (!p) return CloseHandle((HANDLE)h), (BNetConnection *)NULL;
    p->h = (HANDLE)h;
    BNetConnection *l = connection_new(p);
    if (!l) pipe_free(p);
    return l;
}
#endif

BNetConnection *bnet_connection_open(void) {
    /* (a run the sandbox set out to confine: the builder's net channel, or none; never the in-process engine, which a
       confined game could not connect anyway, and which would be the game's own network. Linux: a socket's fd; Windows, in
       the AppContainer (host/sandbox_windows.c): a message-mode pipe's handle) */
    if (routed()) {
        const int ch = builder_running && builder_running() ? builder_channel() : -1;
#ifdef __linux__
        return ch >= 0 ? bnet_connection_from_fd(ch) : NULL;
#elif defined(_WIN32)
        return ch > 0 ? bnet_connection_from_handle((void *)(intptr_t)ch) : NULL;
#else
        (void)ch;
        return NULL;
#endif
    }
    /* (no TLS library: the engine still starts, for claysong/ipc's local connections; a fetch or a WebSocket is then
       refused "unavailable" at its open) */
    Pipe *p = pipe_new(-1, 2);
    Engine *e = p ? engine_new(p) : NULL;
    BNetConnection *l = e ? connection_new(p) : NULL;
    if (!l || !thread_start(engine_thread, e)) {
        if (l) free(l->buf), free(l);
        if (e) engine_free(e);
        if (p) pipe_free(p);
        return NULL;
    }
    return l;
}

#ifdef __linux__
BNetConnection *bnet_connection_from_fd(int fd) {
    Pipe *p = pipe_new(fd, 1);
    if (p) p->nonblock = 1;   /* (the game's end: it never waits for the builder) */
    BNetConnection *l = p ? connection_new(p) : NULL;
    if (!l && p) pipe_free(p);
    return l;
}
#endif

void bnet_connection_close(BNetConnection *l) {
    if (!l) return;
    pipe_close(l->pipe);   /* (the engine sees it at its next look, closes every connection and frees itself) */
    pipe_unref(l->pipe);
    asms_free(&l->asms);
    free(l->swallow);
    free(l->buf);
    free(l);
}

int bnet_grant(BNetConnection *l, uint32_t mod, const char *id, int any, int lan, const char *const *origins, int n,
               const char *const *ipc, int nipc) {
    if (!l || l->dead || n < 0 || n > BNET_ORIGINS_MAX || nipc < 0 || nipc > BNET_IPC_PATTERNS_MAX ||
        (id && strlen(id) > BNET_ID_MAX))
        return 0;
    BNetWriter w = {0};
    bnet_wr32(&w, mod);
    bnet_wr8(&w, (uint8_t)!!any);
    bnet_wr8(&w, (uint8_t)!!lan);
    bnet_wr16(&w, (uint16_t)n);
    for (int i = 0; i < n; i++) {
        if (!origins[i] || strlen(origins[i]) > BNET_ORIGIN_MAX) {
            free(w.p);
            return 0;
        }
        char o[BNET_ORIGIN_MAX + 1];
        const size_t k = bnet_clean(o, sizeof o, origins[i], strlen(origins[i]), 0);
        bnet_wrstr(&w, o, k);
    }
    bnet_wr16(&w, (uint16_t)nipc);
    for (int i = 0; i < nipc; i++) {
        if (!ipc[i] || strlen(ipc[i]) > BNET_ORIGIN_MAX) {
            free(w.p);
            return 0;
        }
        char o[BNET_ORIGIN_MAX + 1];
        const size_t k = bnet_clean(o, sizeof o, ipc[i], strlen(ipc[i]), 0);
        bnet_wrstr(&w, o, k);
    }
    bnet_wrstr(&w, id ? id : "", id ? strlen(id) : 0);
    return send_message(l->pipe, 1, BNET_M_GRANT, 0, &w);
}

static int has_control(const char *s, int headers) {
    for (; s && *s; s++)
        if (((unsigned char)*s < 0x20 && !(headers && (*s == '\n' || *s == '\t'))) || *s == 0x7f) return 1;
    return 0;
}

int bnet_open(BNetConnection *l, uint32_t mod, uint32_t conn, int kind, const char *url, const char *method, const char *headers,
              const char *protocols, const uint8_t *body, size_t body_len, uint32_t timeout_ms) {
    if (!l || l->dead || !conn || !url || strlen(url) > BNET_URL_MAX || (method && strlen(method) > BNET_METHOD_MAX) ||
        (headers && strlen(headers) > BNET_HEADERS_MAX) || (protocols && strlen(protocols) > BNET_PROTOCOLS_MAX) ||
        body_len > BNET_MESSAGE_MAX || timeout_ms > BNET_TIMEOUT_MAX_MS ||
        (kind != BNET_FETCH && kind != BNET_WEBSOCKET && kind != BNET_IPC))
        return 0;
    if (kind == BNET_IPC) method = headers = protocols = NULL, body = NULL;   /* (an endpoint alone) */
    /* (what the engine's reader would refuse is not sent: a control character in the URL, the method or the protocols,
       or in the headers but their newlines and tabs) */
    if (has_control(url, 0) || has_control(method, 0) || has_control(protocols, 0) || has_control(headers, 1)) return 0;
    BNetWriter w = {0};
    bnet_wr32(&w, mod);
    bnet_wr8(&w, (uint8_t)kind);
    bnet_wr32(&w, timeout_ms);
    bnet_wrcstr(&w, url);
    bnet_wrcstr(&w, kind == BNET_FETCH ? method : NULL);
    bnet_wrcstr(&w, protocols);
    bnet_wrcstr(&w, headers);
    bnet_wrstr(&w, body, kind == BNET_FETCH && body ? body_len : 0);
    return send_message(l->pipe, 1, BNET_M_OPEN, conn, &w);
}

int bnet_send(BNetConnection *l, uint32_t conn, int binary, const uint8_t *data, size_t n) {
    if (!l || l->dead || !conn || n > BNET_MESSAGE_MAX || (!binary && !bnet_utf8_ok(data, n))) return 0;
    BNetWriter w = {0};
    bnet_wr8(&w, (uint8_t)!!binary);
    bnet_wrstr(&w, data, n);
    return send_message(l->pipe, 1, BNET_M_SEND, conn, &w);
}

int bnet_close(BNetConnection *l, uint32_t conn, int code, const char *reason) {
    if (!l || l->dead || !conn) return 0;
    char r[BNET_CLOSE_REASON_MAX + 1];
    const size_t k = bnet_clean(r, sizeof r, reason ? reason : "", reason ? strlen(reason) : 0, 0);
    BNetWriter w = {0};
    bnet_wr16(&w, (uint16_t)code);
    bnet_wrstr(&w, r, k);
    return send_message(l->pipe, 1, BNET_M_CLOSE, conn, &w);
}

static char *str_of(BNetStr s) { return s.n ? dupn(s.p, s.n) : NULL; }

static int swallowed(BNetConnection *l, uint32_t conn, int drop) {
    for (int i = 0; i < l->nswallow; i++)
        if (l->swallow[i] == conn) {
            if (drop) l->swallow[i] = l->swallow[--l->nswallow];
            return 1;
        }
    return 0;
}

int bnet_poll(BNetConnection *l, BNetEvent *ev) {
    memset(ev, 0, sizeof *ev);
    if (!l || l->dead) return -1;
    for (;;) {
        uint16_t type;
        uint32_t conn;
        uint8_t *msg = NULL;
        size_t len = 0;
        const int r = read_message(l->pipe, &l->asms, l->buf, 1, 0, &type, &conn, &msg, &len);
        if (!r) return 0;
        if (r < 0) {
            l->dead = 1;
            return -1;
        }
        BNetMsg *m = (BNetMsg *)malloc(sizeof *m);
        if (!m) {   /* (out of memory: the message is lost, and with it the connection's account of the connection) */
            free(msg);
            l->dead = 1;
            return -1;
        }
        const int parsed = bnet_msg_parse(type, msg, len, m);
        if (!conn) {   /* (the connection's own: HELLO_R, whose version must be this game's) */
            const int same = parsed && type == BNET_M_HELLO_R && m->version == BNET_VERSION;
            free(m), free(msg);
            if (!same) {
                l->dead = 1;
                return -1;
            }
            continue;
        }
        if (swallowed(l, conn, parsed && type == BNET_M_CLOSED)) {   /* (already failed here: what follows is dropped) */
            free(m), free(msg);
            continue;
        }
        ev->conn = conn;
        int ok = parsed;
        if (ok) switch (type) {
            case BNET_M_OPENED:
                ev->type = BNET_EV_OPENED, ev->result = m->result, ev->status = m->status;
                ev->url = str_of(m->url), ev->protocol = str_of(m->protocol), ev->headers = str_of(m->headers);
                break;
            case BNET_M_DATA:
                ev->type = BNET_EV_DATA, ev->binary = m->binary, ev->len = m->data.n;
                ev->data = (uint8_t *)malloc(m->data.n ? m->data.n : 1);
                ok = ev->data != NULL;
                if (ok && m->data.n) memcpy(ev->data, m->data.p, m->data.n);
                break;
            case BNET_M_CLOSED:
                ev->type = BNET_EV_CLOSED, ev->result = m->result, ev->code = m->code, ev->reason = str_of(m->reason);
                break;
            default: ok = 0;
            }
        free(m), free(msg);
        if (ok) return 1;
        /* (a message of one connection the game could not read: that connection ends here with a CLOSED of its own, the
           engine is told to close it, and the connection goes on) */
        bnet_event_free(ev);
        if (l->nswallow == l->capswallow) {
            const int cap = l->capswallow ? l->capswallow * 2 : 8;
            uint32_t *g = (uint32_t *)realloc(l->swallow, sizeof *g * (size_t)cap);
            if (g) l->swallow = g, l->capswallow = cap;
        }
        if (l->nswallow < l->capswallow) l->swallow[l->nswallow++] = conn;
        bnet_close(l, conn, 1000, "");
        ev->type = BNET_EV_CLOSED, ev->conn = conn, ev->result = BNET_E_FAILED, ev->code = 1006;
        ev->reason = dupn(UNREADABLE, strlen(UNREADABLE));
        return 1;
    }
}

void bnet_event_free(BNetEvent *ev) {
    if (!ev) return;
    free(ev->url), free(ev->headers), free(ev->protocol), free(ev->reason), free(ev->data);
    memset(ev, 0, sizeof *ev);
}
