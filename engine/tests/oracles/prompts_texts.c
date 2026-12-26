/* (test oracle) host/prompts.c's texts and font cmap code as it was in C, before it moved to the game side's Rust
   (game/crates/game-core/src/prompts.rs, #2434). Frozen: game/crates/game-core/src/prompts/tests.rs builds it and checks the Rust gives
   the same codes, the same rewritten texts and the same bound fonts. The functions are copied as they were; what they read
   of the host (hos_binding, key_slot's font, the slots) is the driver's below.

     prompts_texts codes <face> <keyboard_built> <36 binds> <nslots> <slot button key>...   each code U+E000..U+FFFF: "c shown"
     prompts_texts text <face> <keyboard_built> <36 binds> <in> <out>                       a text rewritten: "changed"
     prompts_texts bind <face> <36 binds> <in> <out>                                         a decrypted font bound: "bound"
     prompts_texts point <code> <to> <in> <out>                                              font_point: "done" */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
enum { HOS_SW_A, HOS_SW_B, HOS_SW_X, HOS_SW_Y, HOS_SW_LS, HOS_SW_RS, HOS_SW_L, HOS_SW_R, HOS_SW_ZL, HOS_SW_ZR,
       HOS_SW_PLUS, HOS_SW_MINUS, HOS_SW_LEFT, HOS_SW_UP, HOS_SW_RIGHT, HOS_SW_DOWN, HOS_SW_N };
enum { HOS_PAD_SOUTH, HOS_PAD_EAST, HOS_PAD_WEST, HOS_PAD_NORTH, HOS_PAD_BACK, HOS_PAD_GUIDE, HOS_PAD_START,
       HOS_PAD_LSTICK, HOS_PAD_RSTICK, HOS_PAD_LSHOULDER, HOS_PAD_RSHOULDER, HOS_PAD_UP, HOS_PAD_DOWN, HOS_PAD_LEFT,
       HOS_PAD_RIGHT, HOS_PAD_LTRIGGER, HOS_PAD_RTRIGGER };
enum { HOS_PAD_ART_N = HOS_PAD_RTRIGGER + 1 };
enum { HOS_BIND_PAD, HOS_BIND_KEY };
enum { HOS_PROMPT_SWITCH, HOS_PROMPT_XBOX, HOS_PROMPT_PS4, HOS_PROMPT_PS5, HOS_PROMPT_STEAMDECK, HOS_PROMPT_KEYBOARD, HOS_PROMPT_N };
enum { HOS_KEY_MOVE_UP = HOS_SW_N };
#define PAD_BASE 0xF700
#define FACE_CODES 32   /* (each face's code points: its pad icons, then at STATIC_AT its d-pad icons; builder/crates/build-assets/src/prompts) */
#define STATIC_AT 24
#define KEY_BASE (PAD_BASE + FACE_CODES * HOS_PROMPT_N)
#define SLOT_BASE 0xEEC0
#define SLOTS 320
#define STICK_KEYS 0xF8C0
#define STICK_GAME 0xF8D0
#define BUTTON_BINDS (2 * HOS_SW_N)
#define BINDS (BUTTON_BINDS + 4)
static const uint16_t switch_code[HOS_SW_N] = {0xE040, 0xE041, 0xE042, 0xE043, 0xE056, 0xE057, 0xE044, 0xE045,
                                               0xE046, 0xE047, 0xE04B, 0xE04C, 0xE062, 0xE060, 0xE063, 0xE061};
/* the pad input whose icon an unbound Switch button shows (builder/crates/build-assets/src/prompts DEFAULT: host/nn_hid.c's default controls) */
static const unsigned char switch_pad[HOS_SW_N] = {
    HOS_PAD_EAST, HOS_PAD_SOUTH, HOS_PAD_NORTH, HOS_PAD_WEST, HOS_PAD_LSTICK, HOS_PAD_RSTICK, HOS_PAD_LSHOULDER,
    HOS_PAD_RSHOULDER, HOS_PAD_LTRIGGER, HOS_PAD_RTRIGGER, HOS_PAD_START, HOS_PAD_BACK, HOS_PAD_LEFT, HOS_PAD_UP,
    HOS_PAD_RIGHT, HOS_PAD_DOWN};
/* the d-pad icons that follow the face, not the controls (builder/crates/build-assets/src/prompts STATIC) */
static const uint16_t static_code[3] = {0xE049, 0xE064, 0xE065};
/* the sticks' icons the keyboard face shows as keys (builder/crates/build-assets/src/prompts/keys.rs STICKS): L down, up, left-right, right, left, up-down,
   any way; R the same; R's four ways */
static const uint16_t stick_code[15] = {0xE050, 0xE052, 0xE054, 0xE058, 0xE05A, 0xE05C, 0xE05E, 0xE051, 0xE053, 0xE055,
                                        0xE059, 0xE05B, 0xE05D, 0xE05F, 0xE068};
/* the ways each of L's icons means (a bit each, in HOS_KEY_MOVE_*'s order: up, down, left, right), and the keys the build drew
   on the icons of more than one way (builder/crates/build-assets/src/prompts/keys.rs MOVE: host/nn_hid.c's default movement keys) */
static const unsigned char stick_ways[7] = {2, 1, 12, 8, 4, 3, 15};
static const unsigned char move_default[4] = {0x57, 0x53, 0x41, 0x44};

/* the driver's host: the controls (hos_binding's, as current_binds lays them out) and the keyboard face built */
static int keyboard_built, the_bind[BINDS];
static int first_key(int b) { return b < HOS_SW_N ? the_bind[HOS_SW_N + b] : the_bind[BUTTON_BINDS + b - HOS_KEY_MOVE_UP]; }
static int hos_binding(int set, int b, int slot) { (void)slot; return set == HOS_BIND_PAD ? the_bind[b] : first_key(b); }
static unsigned stick_shows(int i, const int *move) {
    if (i >= 7) return STICK_KEYS + (unsigned)i;
    const unsigned ways = stick_ways[i];
    for (int m = 0; m < 4; m++)
        if ((ways >> m & 1) && move[m] != move_default[m])
            return ways == 1u << m && move[m] ? KEY_BASE + (unsigned)move[m] : STICK_GAME + (unsigned)i;
    return STICK_KEYS + (unsigned)i;
}

static unsigned rd16(const uint8_t *p) { return p[0] << 8 | p[1]; }
static uint32_t rd32(const uint8_t *p) { return (uint32_t)p[0] << 24 | p[1] << 16 | p[2] << 8 | p[3]; }
static void wr16(uint8_t *p, unsigned v) { p[0] = (uint8_t)(v >> 8), p[1] = (uint8_t)v; }

static unsigned cmap4_glyph(const uint8_t *st, size_t n, unsigned code) {
    const unsigned segs = rd16(st + 6) / 2;
    if (14 + 8 * (size_t)segs + 2 > n) return 0;
    const uint8_t *ends = st + 14, *starts = ends + 2 * segs + 2, *deltas = starts + 2 * segs, *ranges = deltas + 2 * segs;
    for (unsigned i = 0; i < segs; i++) {
        if (rd16(ends + 2 * i) < code) continue;
        if (rd16(starts + 2 * i) > code) return 0;
        const unsigned ro = rd16(ranges + 2 * i);
        if (!ro) return (code + rd16(deltas + 2 * i)) & 0xFFFF;
        const uint8_t *g = ranges + 2 * i + ro + 2 * (code - rd16(starts + 2 * i));
        if (g + 2 > st + n) return 0;
        const unsigned gid = rd16(g);
        return gid ? (gid + rd16(deltas + 2 * i)) & 0xFFFF : 0;
    }
    return 0;
}

static int cmap4_point(uint8_t *st, unsigned segs, unsigned code, unsigned gid) {
    uint8_t *ends = st + 14, *starts = ends + 2 * segs + 2, *deltas = starts + 2 * segs, *ranges = deltas + 2 * segs;
    for (unsigned i = 0; i < segs; i++)
        if (rd16(starts + 2 * i) == code && rd16(ends + 2 * i) == code && !rd16(ranges + 2 * i)) {
            wr16(deltas + 2 * i, (gid - code) & 0xFFFF);
            return 1;
        }
    return 0;
}

static int cmap4_bind(uint8_t *st, size_t n, int face) {
    const unsigned segs = rd16(st + 6) / 2;
    if (14 + 8 * (size_t)segs + 2 > n) return 0;   /* (as cmap4_glyph: the ranges' last entry too) */
    const unsigned base = PAD_BASE + FACE_CODES * (unsigned)face;
    const int keys = face == HOS_PROMPT_KEYBOARD;
    int done = 0;
    for (int b = 0; b < HOS_SW_N; b++) {
        const int k = keys ? first_key(b) : 0;
        const unsigned kid = k ? cmap4_glyph(st, n, KEY_BASE + (unsigned)k) : 0;
        if (kid && cmap4_point(st, segs, switch_code[b], kid)) {
            done++;
            continue;
        }
        const int pad = hos_binding(HOS_BIND_PAD, b, 0), bound = pad >= 0 && pad < HOS_PAD_ART_N;   /* (a paddle: the default's icon) */
        const unsigned gid = cmap4_glyph(st, n, base + (unsigned)(bound ? pad : switch_pad[b]));
        if (gid && cmap4_point(st, segs, switch_code[b], gid)) done += bound && !keys;
    }
    for (int k = 0; k < 3; k++) {
        const unsigned gid = cmap4_glyph(st, n, base + STATIC_AT + (unsigned)k);
        if (gid) cmap4_point(st, segs, static_code[k], gid);
    }
    int move[4];
    for (int m = 0; m < 4; m++) move[m] = keys ? first_key(HOS_KEY_MOVE_UP + m) : 0;
    for (int i = 0; i < 15; i++) {   /* (a font built without the keyboard face has none of these: nothing changes) */
        unsigned gid = keys ? cmap4_glyph(st, n, stick_shows(i, move)) : 0;
        if (!gid) gid = cmap4_glyph(st, n, STICK_GAME + (unsigned)i);
        if (gid) cmap4_point(st, segs, stick_code[i], gid);
    }
    return done;
}

static int bind_font(uint8_t *otf, size_t n, int face) {
    if (n < 12) return 0;
    const unsigned tables = rd16(otf + 4);
    for (unsigned t = 0; t < tables && 12 + 16 * (size_t)(t + 1) <= n; t++) {
        const uint8_t *rec = otf + 12 + 16 * t;
        if (memcmp(rec, "cmap", 4)) continue;
        const uint32_t off = rd32(rec + 8), len = rd32(rec + 12);
        if (off > n || len > n - off || len < 4) return 0;
        uint8_t *cmap = otf + off;
        const unsigned subs = rd16(cmap + 2);
        uint32_t seen[8];
        int nseen = 0, done = 0;
        for (unsigned s = 0; s < subs && 4 + 8 * (size_t)(s + 1) <= len; s++) {
            const uint32_t so = rd32(cmap + 4 + 8 * s + 4);
            if (so > len || len - so < 14 || rd16(cmap + so) != 4) continue;   /* (so + 14 wrapped past 4 GB) */
            int dup = 0;   /* (platforms 0 and 3 share one subtable) */
            for (int k = 0; k < nseen; k++) dup |= seen[k] == so;
            if (dup) continue;
            if (nseen < 8) seen[nseen++] = so;
            const unsigned sl = rd16(cmap + so + 2);
            done = cmap4_bind(cmap + so, sl <= len - so ? sl : len - so, face);
        }
        return done;
    }
    return 0;
}

#define BIND_BASE 0xF000
static int font_point(uint8_t *otf, size_t n, unsigned code, unsigned to) {
    if (n < 12) return 0;
    const unsigned tables = rd16(otf + 4);
    int done = 0;
    for (unsigned t = 0; t < tables && 12 + 16 * (size_t)(t + 1) <= n; t++) {
        const uint8_t *rec = otf + 12 + 16 * t;
        if (memcmp(rec, "cmap", 4)) continue;
        const uint32_t off = rd32(rec + 8), len = rd32(rec + 12);
        if (off > n || len > n - off || len < 4) return 0;
        uint8_t *cmap = otf + off;
        for (unsigned s = 0; s < rd16(cmap + 2) && 4 + 8 * (size_t)(s + 1) <= len; s++) {
            const uint32_t so = rd32(cmap + 4 + 8 * s + 4);
            if (so > len || len - so < 14 || rd16(cmap + so) != 4) continue;
            const unsigned sl = rd16(cmap + so + 2), sn = sl <= len - so ? sl : len - so, segs = rd16(cmap + so + 6) / 2;
            const unsigned gid = 14 + 8 * (size_t)segs + 2 <= sn ? cmap4_glyph(cmap + so, sn, to) : 0;
            if (gid) done |= cmap4_point(cmap + so, segs, code, gid);   /* (platforms 0 and 3 share one: the same written twice) */
        }
        return done;
    }
    return 0;
}

/* the driver's slots: given, and given out as key_slot gives them (a stand-in: a key below 0x30 has no icon) */
static uint8_t slot_button[SLOTS], slot_key[SLOTS];
static int nslots;
static int key_slot(int b, int k) {
    int s = 0;
    while (s < nslots && !(slot_button[s] == b && slot_key[s] == k)) s++;
    if (s == nslots) {
        if (s == SLOTS || k < 0x30) return -1;
        slot_button[s] = (uint8_t)b, slot_key[s] = (uint8_t)k;
        nslots = s + 1;
    }
    return SLOT_BASE + s;
}

static int text_code(unsigned c, int face, const int *bind) {   /* the code that shows c's button now, else -1 */
    int b = -1, k = -1, stick = -1;
    for (int i = 0; i < 15 && keyboard_built && stick < 0; i++)
        if (c == stick_code[i] || c == STICK_KEYS + (unsigned)i || c == STICK_GAME + (unsigned)i) stick = i;
    for (int i = 0; i < HOS_SW_N && b < 0; i++)
        if (c == switch_code[i]) b = i;
    if (c >= SLOT_BASE && c < SLOT_BASE + SLOTS && (int)(c - SLOT_BASE) < nslots) b = slot_button[c - SLOT_BASE];
    if (b >= HOS_SW_N) stick = b - HOS_SW_N;
    if (stick >= 0) {   /* (a stick's: the keyboard's keys as they are bound now, or the game's own icon) */
        const unsigned shows = face == HOS_PROMPT_KEYBOARD ? stick_shows(stick, bind + BUTTON_BINDS) : STICK_GAME + (unsigned)stick;
        if (shows < KEY_BASE || shows >= KEY_BASE + 256) return (int)shows;
        /* (a key's icon: the code the game drew for this stick before may show another key, so one of its own) */
        const int s = key_slot(HOS_SW_N + stick, (int)(shows - KEY_BASE));
        return s >= 0 ? s : STICK_GAME + stick;
    }
    for (int i = 0; i < 3 && k < 0; i++)
        if (c == static_code[i]) k = i;
    if (c >= BIND_BASE && c < BIND_BASE + HOS_PROMPT_N * HOS_SW_N * HOS_PAD_ART_N) b = (int)((c - BIND_BASE) / HOS_PAD_ART_N % HOS_SW_N);
    if (c >= PAD_BASE + STATIC_AT && c < PAD_BASE + FACE_CODES * HOS_PROMPT_N && (c - PAD_BASE) % FACE_CODES >= STATIC_AT &&
        (c - PAD_BASE) % FACE_CODES < STATIC_AT + 3)
        k = (int)((c - PAD_BASE) % FACE_CODES - STATIC_AT);
    if (k >= 0) return PAD_BASE + FACE_CODES * face + STATIC_AT + k;
    if (b < 0) return -1;
    if (face == HOS_PROMPT_KEYBOARD && bind[HOS_SW_N + b]) {   /* (its key's code; none: the Switch's icon, as unbound) */
        const int s = key_slot(b, bind[HOS_SW_N + b]);
        if (s >= 0) return s;
    }
    const int pad = bind[b] >= 0 && bind[b] < HOS_PAD_ART_N ? bind[b] : switch_pad[b];   /* (a paddle: the default's icon) */
    return BIND_BASE + (face * HOS_SW_N + b) * HOS_PAD_ART_N + pad;
}

static int rewrite(uint8_t *s, uint32_t len, int face, const int *bind) {   /* (text_rewrite's loop) */
    int changed = 0;
    for (uint32_t i = 0; i + 2 < len; i++) {   /* (UTF-8: the codes here are 3 bytes, 1110xxxx 10xxxxxx 10xxxxxx) */
        if ((s[i] != 0xEE && s[i] != 0xEF) || (s[i + 1] & 0xC0) != 0x80 || (s[i + 2] & 0xC0) != 0x80) continue;
        const unsigned code = (unsigned)(s[i] & 0x0F) << 12 | (unsigned)(s[i + 1] & 0x3F) << 6 | (s[i + 2] & 0x3F);
        const int c = text_code(code, face, bind);
        if (c >= 0 && (unsigned)c != code) {
            s[i] = (uint8_t)(0xE0 | c >> 12), s[i + 1] = (uint8_t)(0x80 | (c >> 6 & 0x3F)), s[i + 2] = (uint8_t)(0x80 | (c & 0x3F));
            changed = 1;
        }
        i += 2;
    }
    return changed;
}

static uint8_t *read_file(const char *p, size_t *n) {
    FILE *f = fopen(p, "rb");
    if (!f) exit(3);
    fseek(f, 0, SEEK_END);
    *n = (size_t)ftell(f);
    fseek(f, 0, SEEK_SET);
    uint8_t *b = (uint8_t *)malloc(*n ? *n : 1);
    if (fread(b, 1, *n, f) != *n) exit(3);
    fclose(f);
    return b;
}
static void write_file(const char *p, const uint8_t *b, size_t n) {
    FILE *f = fopen(p, "wb");
    if (!f || fwrite(b, 1, n, f) != n) exit(3);
    fclose(f);
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int a = 2;
    if (!strcmp(argv[1], "point")) {
        if (argc != 6) return 2;
        size_t n;
        uint8_t *b = read_file(argv[4], &n);
        printf("%d\n", font_point(b, n, (unsigned)strtoul(argv[2], NULL, 0), (unsigned)strtoul(argv[3], NULL, 0)));
        write_file(argv[5], b, n);
        return 0;
    }
    const int face = atoi(argv[a++]);
    if (strcmp(argv[1], "bind")) keyboard_built = atoi(argv[a++]);
    if (argc < a + BINDS) return 2;
    for (int i = 0; i < BINDS; i++) the_bind[i] = atoi(argv[a++]);
    if (!strcmp(argv[1], "bind")) {
        if (argc != a + 2) return 2;
        size_t n;
        uint8_t *b = read_file(argv[a], &n);
        printf("%d\n", bind_font(b, n, face));
        write_file(argv[a + 1], b, n);
        return 0;
    }
    if (!strcmp(argv[1], "text")) {
        if (argc != a + 2) return 2;
        size_t n;
        uint8_t *b = read_file(argv[a], &n);
        printf("%d\n", rewrite(b, (uint32_t)n, face, the_bind));
        write_file(argv[a + 1], b, n);
        return 0;
    }
    if (strcmp(argv[1], "codes") || argc < a + 1) return 2;
    nslots = atoi(argv[a++]);
    for (int s = 0; s < nslots; s++) slot_button[s] = (uint8_t)atoi(argv[a++]), slot_key[s] = (uint8_t)atoi(argv[a++]);
    for (unsigned c = 0xE000; c <= 0xFFFF; c++) printf("%u %d\n", c, text_code(c, face, the_bind));
    return 0;
}
