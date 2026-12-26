/* (claysong) The button prompts' resource size tables (host/prompts.c own_sizes and sizes): a mod's table with ours merged in,
   and the entry the prompts' font needs in the game's. tests/test_mods_size_table.py compiles this file. */
#include "prompts_parts.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define FONT_ROMFS "Font2/Scalable/External.Nin_Ounce_NVN2.bfotf.zs"

/* the resource size table, decompressed (builder/crates/build-assets/src/prompts size_table): "RESTBL", u32 version, u32 name
   field's size, u32 hashed entries, u32 named entries; each hashed one u32 CRC-32 of a file's path and u32 size, by CRC; each
   named one (a path whose CRC-32 another path has too) the path in the name field and u32 size, by name. 1 when t (n bytes)
   is one */
static int restbl_head(const uint8_t *t, size_t n, uint32_t *name, uint32_t *hashed, uint32_t *named) {
    if (n < 22 || memcmp(t, "RESTBL", 6)) return 0;
    *name = rd32le(t + 10), *hashed = rd32le(t + 14), *named = rd32le(t + 18);
    return *name && *name <= 1024 && 22 + 8 * (uint64_t)*hashed + (*name + 4ull) * *named == n;
}

static int restbl_cmp(const uint8_t *x, const uint8_t *y, size_t key) {   /* (a hashed entry's CRC, a named entry's path) */
    if (key == 4) return (rd32le(x) > rd32le(y)) - (rd32le(x) < rd32le(y));
    return strncmp((const char *)x, (const char *)y, key);
}

/* the entries of a part of two tables (a: na of them, b: nb; each a key of key bytes and its u32 size) into out, in order: a's,
   with b's size where it is larger, and b's that a lacks; how many, -1 when a part is out of order. *raised: b's that went in */
static long restbl_part(const uint8_t *a, uint32_t na, const uint8_t *b, uint32_t nb, size_t key, uint8_t *out, int *raised) {
    const size_t es = key + 4;
    long n = 0;
    for (uint32_t i = 0, j = 0; i < na || j < nb; n++) {
        const uint8_t *x = i < na ? a + es * i : NULL, *y = j < nb ? b + es * j : NULL;
        if ((x && i && restbl_cmp(x - es, x, key) >= 0) || (y && j && restbl_cmp(y - es, y, key) >= 0)) return -1;
        const int c = !x ? 1 : !y ? -1 : restbl_cmp(x, y, key);
        memcpy(out + es * n, c <= 0 ? x : y, es);
        if (c > 0 || (c == 0 && rd32le(y + key) > rd32le(x + key))) {
            wr32le(out + es * n + key, rd32le(y + key));
            (*raised)++;
        }
        i += c <= 0, j += c >= 0;
    }
    return n;
}

/* a mod's size table (a, an bytes) with ours (b) merged in: each file the larger of the two entries, sorted as the game's
   (restbl_head). The bytes (malloc, *n), *raised how many of ours went in; NULL when either is no table, their name fields
   differ or one's entries are out of order */
uint8_t *hos_prompts_merge_restbl(const uint8_t *a, size_t an, const uint8_t *b, size_t bn, size_t *n, int *raised) {
    uint32_t name, hashed, named, bname, bhashed, bnamed;
    if (!restbl_head(a, an, &name, &hashed, &named) || !restbl_head(b, bn, &bname, &bhashed, &bnamed) || name != bname) return NULL;
    uint8_t *t = (uint8_t *)malloc(22 + 8 * ((size_t)hashed + bhashed) + (name + (size_t)4) * ((size_t)named + bnamed));
    *raised = 0;
    const long h = t ? restbl_part(a + 22, hashed, b + 22, bhashed, 4, t + 22, raised) : -1;
    const long m = h < 0 ? -1 : restbl_part(a + 22 + 8 * (size_t)hashed, named, b + 22 + 8 * (size_t)bhashed, bnamed, name,
                                            t + 22 + 8 * (size_t)h, raised);
    if (m < 0) {
        free(t);
        return NULL;
    }
    memcpy(t, a, 14);   /* (the mod's version and name field) */
    wr32le(t + 14, (uint32_t)h), wr32le(t + 18, (uint32_t)m);
    *n = 22 + 8 * (size_t)h + (name + (size_t)4) * (size_t)m;
    return t;
}

/* the entry the prompts' font (dir's prompts/External.bfotf, every face's) needs in a size table whose entry for the game's
   font is `entry`: its size with the allowance the game's entry gives the RomFS's font (decompressed) over its size
   (builder/crates/build-assets/src/prompts's font is the game's own redrawn, so it is read as the game reads its own). `entry`
   when that fits; 0 when there is no prompts' font or the RomFS no font of its own (then no font is served) */
uint32_t hos_prompts_font_need(const char *dir, uint32_t entry) {
    char path[4096];
    snprintf(path, sizeof path, "%sprompts/External.bfotf", dir);
    FILE *f = fopen(path, "rb");
    long ours = -1;
    if (f) {
        if (!fseek(f, 0, SEEK_END)) ours = ftell(f);
        fclose(f);
    }
    const uint64_t game = hos_zs_romfs_content_size(FONT_ROMFS);
    if (ours < 16 || !game) return 0;
    const uint64_t need = (uint64_t)ours + entry > game ? (uint64_t)ours + entry - game : 0;
    return need > entry ? (need > 0xFFFFFFF0u ? 0 : (uint32_t)need) : entry;
}
