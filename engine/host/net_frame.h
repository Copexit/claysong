/* (claysong) The messages of mods' network between the game and its engine (host/net_engine.h, host/net_engine.c,
   docs/dev/reference/net-engine.md), as plain C: their frames, the reassembly of a message from its frames, and each message's fields.
   builder/crates/net-broker's tests (its wire.rs, a port of this header) test the same framing with malformed, oversized and
   out-of-order frames.

   The net channel is a channel of its own (in the builder, after the join, a socket pair of its own; in the game, a pair
   of queues), so its types are numbered in a space of their own and either side may send at any time.

   A frame is framed as the builder's (builder_connection's slots.rs): an 8-byte header
     u16 type   (one of BNET_M_*: 1 to 5 from the game, 17 to 20 from the engine)
     u16 flags  (0: anything else is refused)
     u32 length (the payload's, exactly what follows, at most BNET_PAYLOAD_MAX)
   little-endian, then the payload, which starts with
     u32 conn   (the connection the message is about; 0 for HELLO, HELLO_R and GRANT, never 0 for the others)
     u8  chunk  (BNET_CHUNK_FIRST on a message's first frame, BNET_CHUNK_LAST on its last: both on a message of one frame)
   and then the next piece of the message. A message is its frames' pieces joined, in order; one connection has one
   message in progress at a time, and a frame of another type, or a FIRST, while one is in progress ends the connection, as do
   a piece past the type's size and anything else that breaks these rules. A message's fields are read by
   bnet_msg_parse, which refuses a field past its limit, a value out of its range and bytes left over. */
#pragma once
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "net_engine.h"

#define BNET_VERSION 3u   /* (2: GRANT carries the local endpoints, OPEN the kind BNET_IPC; 3: GRANT the mod's id) */
#define BNET_HEADER 8u
#define BNET_PAYLOAD_MAX (16u << 10)
#define BNET_CHUNK_HEAD 5u                                  /* u32 conn, u8 chunk */
#define BNET_CHUNK_MAX (BNET_PAYLOAD_MAX - BNET_CHUNK_HEAD)  /* bytes of a message one frame carries */
#define BNET_FRAME_MAX (BNET_HEADER + BNET_PAYLOAD_MAX)
#define BNET_ORIGIN_MAX 300u      /* one granted origin's bytes, and one local endpoint pattern's */
#define BNET_ID_MAX 256u          /* a mod's id (GRANT), "owner/name" */
#define BNET_METHOD_MAX 16u
#define BNET_PROTOCOLS_MAX 1024u  /* a WebSocket's protocols, "a, b" */
#define BNET_CLOSE_REASON_MAX 123u   /* a WebSocket close frame's reason (125 bytes less the code) */
#define BNET_REASON_MAX 1024u     /* CLOSED's reason: the close reason, or what failed */

enum { BNET_CHUNK_FIRST = 1, BNET_CHUNK_LAST = 2 };

enum {
    /* from the game */
    BNET_M_HELLO = 1,     /* u32 version */
    BNET_M_GRANT = 2,     /* u32 mod, u8 any, u8 lan, u16 n, n x str origin, u16 nipc, nipc x str pattern, str id */
    BNET_M_OPEN = 3,      /* u32 mod, u8 kind, u32 timeout_ms, str url, str method, str protocols, str headers, str body
                             (BNET_IPC: url the endpoint, the rest empty) */
    BNET_M_SEND = 4,      /* u8 binary, str data */
    BNET_M_CLOSE = 5,     /* u16 code, str reason */
    /* from the engine */
    BNET_M_HELLO_R = 17,  /* u32 version, u8 available */
    BNET_M_OPENED = 18,   /* i32 result, u16 status, str url, str protocol, str headers */
    BNET_M_DATA = 19,     /* u8 binary, str data */
    BNET_M_CLOSED = 20,   /* i32 result, u16 code, str reason */
};
/* (str: a u32 length, then that many bytes) */

enum {   /* what bnet_frame_parse and bnet_asm_feed say */
    BNET_PARSE_OK = 0,
    BNET_PARSE_SHORT = -1,      /* less than a header, or a payload shorter than its conn and chunk */
    BNET_PARSE_OVERSIZE = -2,   /* a length over BNET_PAYLOAD_MAX, or a message past its type's size */
    BNET_PARSE_LENGTH = -3,     /* the length is not what came */
    BNET_PARSE_FLAGS = -4,      /* header flags not 0, or chunk bits other than FIRST and LAST */
    BNET_PARSE_TYPE = -5,       /* a type this side does not take */
    BNET_PARSE_CONN = -6,       /* conn 0 for a connection's message, or not 0 for the connection's */
    BNET_PARSE_ORDER = -7,      /* a piece with no FIRST before it, a FIRST in the middle, or another type mid-message */
    BNET_PARSE_NOMEM = -8,
};

static inline uint32_t bnet_le32(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }
static inline uint16_t bnet_le16(const uint8_t *p) { return (uint16_t)(p[0] | p[1] << 8); }
static inline void bnet_put32(uint8_t *p, uint32_t v) { p[0] = (uint8_t)v, p[1] = (uint8_t)(v >> 8), p[2] = (uint8_t)(v >> 16), p[3] = (uint8_t)(v >> 24); }
static inline void bnet_put16(uint8_t *p, uint16_t v) { p[0] = (uint8_t)v, p[1] = (uint8_t)(v >> 8); }

/* Whether a type comes from the game (1) or from the engine (0); -1 for no type */
static inline int bnet_type_side(unsigned t) {
    if (t >= BNET_M_HELLO && t <= BNET_M_CLOSE) return 1;
    if (t >= BNET_M_HELLO_R && t <= BNET_M_CLOSED) return 0;
    return -1;
}
/* The connection's own messages have conn 0 */
static inline int bnet_type_of_connection(unsigned t) { return t == BNET_M_HELLO || t == BNET_M_GRANT || t == BNET_M_HELLO_R; }

/* The most bytes a whole message of the type may have (0: no such type) */
static inline size_t bnet_message_max(unsigned t) {
    switch (t) {
    case BNET_M_HELLO: return 4;
    case BNET_M_GRANT: return 4 + 1 + 1 + 2 + (size_t)BNET_ORIGINS_MAX * (4 + BNET_ORIGIN_MAX) + 2 +
                              (size_t)BNET_IPC_PATTERNS_MAX * (4 + BNET_ORIGIN_MAX) + 4 + BNET_ID_MAX;
    case BNET_M_OPEN: return 4 + 1 + 4 + (4 + BNET_URL_MAX) + (4 + BNET_METHOD_MAX) + (4 + BNET_PROTOCOLS_MAX) +
                             (4 + BNET_HEADERS_MAX) + (4 + (size_t)BNET_MESSAGE_MAX);
    case BNET_M_SEND: return 1 + 4 + (size_t)BNET_MESSAGE_MAX;
    case BNET_M_CLOSE: return 2 + 4 + BNET_CLOSE_REASON_MAX;
    case BNET_M_HELLO_R: return 5;
    case BNET_M_OPENED: return 4 + 2 + (4 + BNET_URL_MAX) + (4 + BNET_PROTOCOLS_MAX) + (4 + BNET_HEADERS_MAX);
    case BNET_M_DATA: return 1 + 4 + (size_t)BNET_MESSAGE_MAX;
    case BNET_M_CLOSED: return 4 + 2 + 4 + BNET_REASON_MAX;
    }
    return 0;
}

typedef struct {
    uint16_t type;
    uint32_t conn;
    uint8_t chunk;
    const uint8_t *data;   /* the message's piece */
    size_t n;
} BNetFrame;

/* A frame of n bytes; from_engine: whether this side takes the engine's types (the game) or the game's (the engine) */
static inline int bnet_frame_parse(const uint8_t *buf, size_t n, int from_engine, BNetFrame *f) {
    memset(f, 0, sizeof *f);
    if (n < BNET_HEADER) return BNET_PARSE_SHORT;
    const uint32_t length = bnet_le32(buf + 4);
    if (length > BNET_PAYLOAD_MAX || n > BNET_FRAME_MAX) return BNET_PARSE_OVERSIZE;
    if (n - BNET_HEADER != length) return BNET_PARSE_LENGTH;
    if (bnet_le16(buf + 2)) return BNET_PARSE_FLAGS;
    const unsigned type = bnet_le16(buf);
    if (bnet_type_side(type) != (from_engine ? 0 : 1)) return BNET_PARSE_TYPE;
    if (length < BNET_CHUNK_HEAD) return BNET_PARSE_SHORT;
    const uint8_t *p = buf + BNET_HEADER;
    f->type = (uint16_t)type;
    f->conn = bnet_le32(p);
    f->chunk = p[4];
    if (f->chunk & ~(BNET_CHUNK_FIRST | BNET_CHUNK_LAST)) return BNET_PARSE_FLAGS;
    if (bnet_type_of_connection(type) ? f->conn != 0 : f->conn == 0) return BNET_PARSE_CONN;
    f->data = p + BNET_CHUNK_HEAD;
    f->n = length - BNET_CHUNK_HEAD;
    return BNET_PARSE_OK;
}

/* One frame into out (at least BNET_HEADER + BNET_CHUNK_HEAD + n bytes): its size, 0 when n is over BNET_CHUNK_MAX */
static inline size_t bnet_frame_put(uint8_t *out, size_t cap, uint16_t type, uint32_t conn, uint8_t chunk, const void *data,
                                    size_t n) {
    if (n > BNET_CHUNK_MAX || cap < BNET_HEADER + BNET_CHUNK_HEAD + n) return 0;
    bnet_put16(out, type);
    bnet_put16(out + 2, 0);
    bnet_put32(out + 4, (uint32_t)(BNET_CHUNK_HEAD + n));
    bnet_put32(out + 8, conn);
    out[12] = chunk;
    if (n) memcpy(out + BNET_HEADER + BNET_CHUNK_HEAD, data, n);
    return BNET_HEADER + BNET_CHUNK_HEAD + n;
}

/* A message cut into frames, each handed to put (ctx, the frame, its size; 0 from put stops: returns 0). 1 all sent */
static inline int bnet_message_frames(uint16_t type, uint32_t conn, const uint8_t *msg, size_t n,
                                      int (*put)(void *ctx, const uint8_t *frame, size_t size), void *ctx) {
    uint8_t frame[BNET_FRAME_MAX];
    size_t at = 0;
    do {
        const size_t k = n - at > BNET_CHUNK_MAX ? BNET_CHUNK_MAX : n - at;
        const uint8_t chunk = (uint8_t)((at == 0 ? BNET_CHUNK_FIRST : 0) | (at + k == n ? BNET_CHUNK_LAST : 0));
        const size_t size = bnet_frame_put(frame, sizeof frame, type, conn, chunk, msg + at, k);
        if (!size || !put(ctx, frame, size)) return 0;
        at += k;
    } while (at < n);
    return 1;
}

/* ---- reassembly: one message in progress per connection ---- */

typedef struct {
    int active;
    uint16_t type;
    uint32_t conn;
    uint8_t *buf;   /* malloc'd; the whole message once bnet_asm_feed says 1 */
    size_t len, cap;
} BNetAsm;

/* A frame's piece added: 1 the message is whole (a->buf, a->len; take it with bnet_asm_take), 0 more to come, a
   BNET_PARSE_* (below 0) when the frame breaks the rules (the connection ends) */
static inline int bnet_asm_feed(BNetAsm *a, const BNetFrame *f) {
    const int first = (f->chunk & BNET_CHUNK_FIRST) != 0;
    if (a->active ? first || f->type != a->type : !first) return BNET_PARSE_ORDER;
    if (first) a->active = 1, a->type = f->type, a->conn = f->conn, a->len = 0;
    const size_t max = bnet_message_max(f->type);
    if (f->n > max - a->len) return BNET_PARSE_OVERSIZE;
    if (a->len + f->n > a->cap || !a->buf) {
        size_t cap = a->cap ? a->cap : 256;
        while (cap < a->len + f->n) cap *= 2;
        if (cap > max) cap = max;
        if (cap < 16) cap = 16;
        uint8_t *grown = (uint8_t *)realloc(a->buf, cap);
        if (!grown) return BNET_PARSE_NOMEM;
        a->buf = grown, a->cap = cap;
    }
    if (f->n) memcpy(a->buf + a->len, f->data, f->n);
    a->len += f->n;
    if (f->chunk & BNET_CHUNK_LAST) {
        a->active = 0;
        return 1;
    }
    return 0;
}
/* The whole message's bytes, given to the caller (free them); the assembler is ready for the next */
static inline uint8_t *bnet_asm_take(BNetAsm *a, size_t *len) {
    uint8_t *b = a->buf;
    *len = a->len;
    a->buf = NULL, a->len = a->cap = 0, a->active = 0;
    return b;
}
static inline void bnet_asm_free(BNetAsm *a) {
    free(a->buf);
    memset(a, 0, sizeof *a);
}

/* ---- a message's fields ---- */

typedef struct { const uint8_t *p; size_t n; } BNetStr;

typedef struct {
    uint16_t type;
    uint32_t version;
    int available;
    uint32_t mod;
    int any, lan;
    int norigins;
    BNetStr origins[BNET_ORIGINS_MAX];
    int nipc;
    BNetStr ipc[BNET_IPC_PATTERNS_MAX];             /* (GRANT) the local endpoints' patterns */
    BNetStr id;                                      /* (GRANT) the mod's id, whose mod.toml the builder bounds it by */
    int kind;
    uint32_t timeout_ms;
    BNetStr url, method, protocols, headers, body;   /* (OPEN) */
    int binary;
    BNetStr data;                                    /* (SEND, DATA) */
    int code;
    BNetStr reason;                                  /* (CLOSE, CLOSED) */
    int result, status;
    BNetStr protocol;                                /* (OPENED; its url and headers are url and headers) */
} BNetMsg;

typedef struct { const uint8_t *p; size_t n, at; int bad; } BNetReader;

static inline uint32_t bnet_rd32(BNetReader *r) {
    if (r->bad || r->n - r->at < 4) return r->bad = 1, 0;
    const uint32_t v = bnet_le32(r->p + r->at);
    r->at += 4;
    return v;
}
static inline uint16_t bnet_rd16(BNetReader *r) {
    if (r->bad || r->n - r->at < 2) return r->bad = 1, 0;
    const uint16_t v = bnet_le16(r->p + r->at);
    r->at += 2;
    return v;
}
static inline uint8_t bnet_rd8(BNetReader *r) {
    if (r->bad || r->n - r->at < 1) return r->bad = 1, 0;
    return r->p[r->at++];
}
/* A str of at most max bytes; text: no NUL byte and no control character but tab, CR and LF (where allowed) */
static inline BNetStr bnet_rdstr(BNetReader *r, size_t max, int text) {
    BNetStr s = {NULL, 0};
    const uint32_t n = bnet_rd32(r);
    if (r->bad || n > max || r->n - r->at < n) return r->bad = 1, s;
    s.p = r->p + r->at, s.n = n;
    r->at += n;
    if (text)
        for (size_t i = 0; i < n; i++) {
            const uint8_t c = s.p[i];
            if (c == 0 || c == 0x7f || (c < 0x20 && !(text == 2 && (c == '\n' || c == '\t')))) return r->bad = 1, s;
        }
    return s;
}

/* Well-formed UTF-8 (no surrogates, no overlong forms): a WebSocket's text, checked on both sides */
static inline int bnet_utf8_ok(const uint8_t *s, size_t n) {
    for (size_t i = 0; i < n;) {
        const uint8_t c = s[i];
        if (c < 0x80) { i++; continue; }
        size_t k;
        uint32_t v;
        if (c >= 0xC2 && c <= 0xDF) k = 1, v = c & 0x1F;
        else if (c >= 0xE0 && c <= 0xEF) k = 2, v = c & 0x0F;
        else if (c >= 0xF0 && c <= 0xF4) k = 3, v = c & 0x07;
        else return 0;
        if (n - i <= k) return 0;
        for (size_t j = 1; j <= k; j++) {
            if ((s[i + j] & 0xC0) != 0x80) return 0;
            v = v << 6 | (s[i + j] & 0x3F);
        }
        if ((k == 2 && (v < 0x800 || (v >= 0xD800 && v <= 0xDFFF))) || (k == 3 && (v < 0x10000 || v > 0x10FFFF))) return 0;
        i += k + 1;
    }
    return 1;
}

/* A whole message's fields (strings point into msg): 1, or 0 when a field breaks its rule (the connection ends) */
static inline int bnet_msg_parse(uint16_t type, const uint8_t *msg, size_t n, BNetMsg *m) {
    memset(m, 0, sizeof *m);
    m->type = type;
    BNetReader r = {msg, n, 0, 0};
    switch (type) {
    case BNET_M_HELLO: m->version = bnet_rd32(&r); break;
    case BNET_M_HELLO_R:
        m->version = bnet_rd32(&r);
        m->available = bnet_rd8(&r);
        if (m->available > 1) return 0;
        break;
    case BNET_M_GRANT: {
        m->mod = bnet_rd32(&r);
        m->any = bnet_rd8(&r);
        m->lan = bnet_rd8(&r);
        const unsigned k = bnet_rd16(&r);
        if (r.bad || m->any > 1 || m->lan > 1 || k > BNET_ORIGINS_MAX) return 0;
        for (unsigned i = 0; i < k; i++) m->origins[i] = bnet_rdstr(&r, BNET_ORIGIN_MAX, 1);
        m->norigins = (int)k;
        const unsigned ki = bnet_rd16(&r);
        if (r.bad || ki > BNET_IPC_PATTERNS_MAX) return 0;
        for (unsigned i = 0; i < ki; i++) m->ipc[i] = bnet_rdstr(&r, BNET_ORIGIN_MAX, 1);
        m->nipc = (int)ki;
        m->id = bnet_rdstr(&r, BNET_ID_MAX, 1);
        break;
    }
    case BNET_M_OPEN:
        m->mod = bnet_rd32(&r);
        m->kind = bnet_rd8(&r);
        m->timeout_ms = bnet_rd32(&r);
        m->url = bnet_rdstr(&r, BNET_URL_MAX, 1);
        m->method = bnet_rdstr(&r, BNET_METHOD_MAX, 1);
        m->protocols = bnet_rdstr(&r, BNET_PROTOCOLS_MAX, 1);
        m->headers = bnet_rdstr(&r, BNET_HEADERS_MAX, 2);
        m->body = bnet_rdstr(&r, BNET_MESSAGE_MAX, 0);
        if (r.bad || (m->kind != BNET_FETCH && m->kind != BNET_WEBSOCKET && m->kind != BNET_IPC) ||
            m->timeout_ms > BNET_TIMEOUT_MAX_MS) return 0;
        if (m->kind == BNET_WEBSOCKET && (m->body.n || m->method.n)) return 0;
        if (m->kind == BNET_IPC && (m->body.n || m->method.n || m->protocols.n || m->headers.n)) return 0;
        break;
    case BNET_M_SEND:
    case BNET_M_DATA:
        m->binary = bnet_rd8(&r);
        m->data = bnet_rdstr(&r, BNET_MESSAGE_MAX, 0);
        if (r.bad || m->binary > 1) return 0;
        if (type == BNET_M_SEND && !m->binary && !bnet_utf8_ok(m->data.p, m->data.n)) return 0;
        break;
    case BNET_M_CLOSE:
        m->code = bnet_rd16(&r);
        m->reason = bnet_rdstr(&r, BNET_CLOSE_REASON_MAX, 1);
        break;
    case BNET_M_OPENED:
        m->result = (int)bnet_rd32(&r);
        m->status = bnet_rd16(&r);
        m->url = bnet_rdstr(&r, BNET_URL_MAX, 1);
        m->protocol = bnet_rdstr(&r, BNET_PROTOCOLS_MAX, 1);
        m->headers = bnet_rdstr(&r, BNET_HEADERS_MAX, 2);
        if (m->result < 0 || m->result >= BNET_E_RESULT_COUNT) return 0;
        break;
    case BNET_M_CLOSED:
        m->result = (int)bnet_rd32(&r);
        m->code = bnet_rd16(&r);
        m->reason = bnet_rdstr(&r, BNET_REASON_MAX, 1);
        if (m->result < 0 || m->result >= BNET_E_RESULT_COUNT) return 0;
        break;
    default: return 0;
    }
    return !r.bad && r.at == n;
}

/* ---- writing a message ---- */

typedef struct { uint8_t *p; size_t n, cap; int bad; } BNetWriter;

static inline void bnet_wr(BNetWriter *w, const void *d, size_t n) {
    if (w->bad) return;
    if (w->n + n > w->cap) {
        size_t cap = w->cap ? w->cap : 64;
        while (cap < w->n + n) cap *= 2;
        uint8_t *grown = (uint8_t *)realloc(w->p, cap);
        if (!grown) { w->bad = 1; return; }
        w->p = grown, w->cap = cap;
    }
    if (n) memcpy(w->p + w->n, d, n);
    w->n += n;
}
static inline void bnet_wr32(BNetWriter *w, uint32_t v) { uint8_t b[4]; bnet_put32(b, v); bnet_wr(w, b, 4); }
static inline void bnet_wr16(BNetWriter *w, uint16_t v) { uint8_t b[2]; bnet_put16(b, v); bnet_wr(w, b, 2); }
static inline void bnet_wr8(BNetWriter *w, uint8_t v) { bnet_wr(w, &v, 1); }
static inline void bnet_wrstr(BNetWriter *w, const void *s, size_t n) { bnet_wr32(w, (uint32_t)n); bnet_wr(w, s, n); }
static inline void bnet_wrcstr(BNetWriter *w, const char *s) { bnet_wrstr(w, s ? s : "", s ? strlen(s) : 0); }
