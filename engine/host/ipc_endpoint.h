/* (claysong) Local endpoints of claysong/ipc (docs/modding/ipc.md): the grammar of the patterns a manifest's "ipc" declares
   and of the endpoints a mod connects to, and whether one matches the other. Plain C, header only, no I/O: the engine
   (host/net_engine.c, which checks again whoever asks) uses these; the game side's manifest reader and net service have
   the same rules in Rust (game/crates/api/src/manifest/permission.rs ipc_pattern_check, ipc_endpoint_matches), which must
   agree with them. builder/crates/net-broker's policy tests hold the vectors.

   A pattern is "unix:" and a path, or "pipe:" and a Windows named pipe's name, at most IPC_ENDPOINT_MAX bytes:
     - a path is absolute ("/tmp/x") or starts with one of the variables $XDG_RUNTIME_DIR, $TMPDIR and $HOME, then "/"
       and more (the engine puts in the variable's value from its own environment); its parts, between "/", are each one
       or more of letters, digits, '.', '_' and '-', and none is "." or "..";
     - a pipe's name is one or more of the same letters, digits, '.', '_' and '-';
     - either may hold ranges "{a-b}" (whole numbers 0 to 65535 written without a leading 0, a <= b, at most
       IPC_RANGES_MAX a pattern), each a number in place: "unix:$XDG_RUNTIME_DIR/app-ipc-{0-9}".
   An endpoint is written the same way with no range (the variables left as they are): "unix:$XDG_RUNTIME_DIR/app-ipc-3".
   It matches a pattern when the two are the same text but each range, where the endpoint has a number in it (written
   without a leading 0). */
#pragma once
#include <stddef.h>
#include <stdio.h>
#include <string.h>

#define IPC_ENDPOINT_MAX 200u   /* bytes of a pattern or an endpoint */
#define IPC_RANGES_MAX 4        /* ranges in one pattern */

/* the variables a unix: path may start with: 1 and its length in *n when p starts with one (then "/" must follow) */
static inline int ipc_var_at(const char *p, size_t *n) {
    static const char *const vars[] = {"$XDG_RUNTIME_DIR", "$TMPDIR", "$HOME"};
    for (size_t i = 0; i < sizeof vars / sizeof *vars; i++) {
        const size_t k = strlen(vars[i]);
        if (!strncmp(p, vars[i], k)) return *n = k, 1;
    }
    return 0;
}

static inline int ipc_name_char(char c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '-';
}

/* a whole number at p written without a leading 0, at most 65535: its value and *len, or -1 */
static inline long ipc_number_at(const char *p, size_t *len) {
    size_t k = 0;
    long v = 0;
    while (p[k] >= '0' && p[k] <= '9' && k < 6) v = v * 10 + (p[k] - '0'), k++;
    if (!k || k > 5 || (k > 1 && p[0] == '0') || v > 65535) return -1;
    *len = k;
    return v;
}

/* a range "{a-b}" at p: its bounds and *len, or 0 */
static inline int ipc_range_at(const char *p, long *a, long *b, size_t *len) {
    size_t k1, k2;
    if (p[0] != '{') return 0;
    if ((*a = ipc_number_at(p + 1, &k1)) < 0 || p[1 + k1] != '-') return 0;
    if ((*b = ipc_number_at(p + 2 + k1, &k2)) < 0 || p[2 + k1 + k2] != '}' || *a > *b) return 0;
    *len = 3 + k1 + k2;
    return 1;
}

#define IPC_WHY(...) (why && cap ? (void)snprintf(why, cap, __VA_ARGS__) : (void)0, 0)

/* A pattern (ranges 1) or an endpoint (ranges 0): 1 when it is one, else 0 with why (may be NULL) */
static inline int ipc_pattern_check(const char *p, int ranges, char *why, size_t cap) {
    if (!p) return IPC_WHY("no endpoint");
    const size_t total = strlen(p);
    if (!total || total > IPC_ENDPOINT_MAX) return IPC_WHY("an endpoint is 1 to %u bytes", IPC_ENDPOINT_MAX);
    int unix_ = 0, nranges = 0;
    const char *s;
    if (!strncmp(p, "unix:", 5)) unix_ = 1, s = p + 5;
    else if (!strncmp(p, "pipe:", 5)) s = p + 5;
    else return IPC_WHY("\"%.40s\" is neither unix:<path> nor pipe:<name>", p);
    if (unix_) {
        size_t vn = 0;
        if (*s == '/') s++;
        else if (ipc_var_at(s, &vn) && s[vn] == '/') s += vn + 1;
        else return IPC_WHY("a unix: path is absolute, or starts with $XDG_RUNTIME_DIR/, $TMPDIR/ or $HOME/");
    }
    /* parts (a pipe's name is one part, with no "/") */
    for (;;) {
        const char *part = s;
        int dots = 0, others = 0;
        while (*s && *s != '/') {
            long a, b;
            size_t n;
            if (*s == '{') {
                if (!ranges) return IPC_WHY("an endpoint has a number where its pattern has a range: no \"{\"");
                if (!ipc_range_at(s, &a, &b, &n))
                    return IPC_WHY("a range is {a-b}: whole numbers 0 to 65535 with no leading 0, a no more than b");
                if (++nranges > IPC_RANGES_MAX) return IPC_WHY("at most %d ranges a pattern", IPC_RANGES_MAX);
                s += n, others = 1;
                continue;
            }
            if (!ipc_name_char(*s)) return IPC_WHY("'%c' is not a letter, a digit, '.', '_' or '-'", *s);
            if (*s == '.') dots++;
            else others = 1;
            s++;
        }
        const size_t n = (size_t)(s - part);
        if (!n) return IPC_WHY(unix_ ? "a path has no empty part (no \"//\", nothing after a last \"/\")" : "a pipe has a name");
        if (!others && dots <= 2 && n == (size_t)dots) return IPC_WHY("a path has no \".\" or \"..\" part");
        if (!*s) break;
        if (!unix_) return IPC_WHY("a pipe's name has no \"/\"");
        s++;   /* ("/") */
    }
    return 1;
}
#undef IPC_WHY

static inline int ipc_pattern_ok(const char *p, char *why, size_t cap) { return ipc_pattern_check(p, 1, why, cap); }
static inline int ipc_endpoint_ok(const char *e) { return ipc_pattern_check(e, 0, NULL, 0); }

/* (the match: pattern text p against endpoint text e, a range trying each number at e) */
static inline int ipc_match_at(const char *p, const char *e) {
    for (;;) {
        long a, b;
        size_t rn;
        if (*p == '{' && ipc_range_at(p, &a, &b, &rn)) {
            long v = 0;
            for (size_t k = 1; k <= 5 && e[k - 1] >= '0' && e[k - 1] <= '9'; k++) {
                v = v * 10 + (e[k - 1] - '0');
                if (k > 1 && e[0] == '0') break;   /* (no leading 0) */
                if (v >= a && v <= b && ipc_match_at(p + rn, e + k)) return 1;
                if (v > b) break;
            }
            return 0;
        }
        if (*p != *e) return 0;
        if (!*p) return 1;
        p++, e++;
    }
}

/* Whether endpoint e (checked: ipc_endpoint_ok) is one of pattern p's (checked: ipc_pattern_ok): 1 or 0 */
static inline int ipc_endpoint_matches(const char *p, const char *e) {
    if (!ipc_pattern_ok(p, NULL, 0) || !ipc_endpoint_ok(e)) return 0;
    return ipc_match_at(p, e);
}

/* Whether e matches any of n patterns: 1 or 0 */
static inline int ipc_endpoint_in(const char *const *patterns, int n, const char *e) {
    for (int i = 0; patterns && i < n; i++)
        if (patterns[i] && ipc_endpoint_matches(patterns[i], e)) return 1;
    return 0;
}
