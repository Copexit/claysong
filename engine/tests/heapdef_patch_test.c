/* host/heapdef_patch.h (HOS_TEX_HEAP_MB): a small BYML laid out as the game's HeapDef ("Heaps" -> TextureHeap {Parent,
   Size}, its parent {Size}, another heap), patched, and every other byte left as it was. With a path, the game's own
   (decoded) HeapDef is patched to 1600 MB too and the numbers printed.
       cc -std=c11 -Wall tests/heapdef_patch_test.c -o /tmp/t && /tmp/t [HeapDef.byml] */
#include "../host/heapdef_patch.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

static size_t put32(uint8_t *b, size_t at, uint32_t v) {
    b[at] = (uint8_t)v, b[at + 1] = (uint8_t)(v >> 8), b[at + 2] = (uint8_t)(v >> 16), b[at + 3] = (uint8_t)(v >> 24);
    return at + 4;
}
/* a string table of k strings at off; returns the end */
static size_t table(uint8_t *b, size_t off, const char *const *s, uint32_t k) {
    size_t at = put32(b, off, 0xC2 | k << 8), data = 4 + 4 * (k + 1);
    for (uint32_t i = 0; i <= k; i++) {
        at = put32(b, at, (uint32_t)data);
        if (i < k) data += strlen(s[i]) + 1;
    }
    for (uint32_t i = 0; i < k; i++) memcpy(b + at, s[i], strlen(s[i]) + 1), at += strlen(s[i]) + 1;
    return (at + 3) & ~(size_t)3;
}
static size_t dict(uint8_t *b, size_t at, uint32_t n, const uint32_t *k, const uint8_t *t, const uint32_t *v) {
    at = put32(b, at, 0xC1 | n << 8);
    for (uint32_t i = 0; i < n; i++) at = put32(b, at, k[i] | (uint32_t)t[i] << 24), at = put32(b, at, v[i]);
    return at;
}

int main(int argc, char **argv) {
    static uint8_t b[1024];
    /* keys (sorted, as BYML has them): 0 Gfx, 1 Heaps, 2 Other, 3 Parent, 4 Size, 5 TextureHeap; strings: 0 Gfx */
    const char *keys[] = {"Gfx", "Heaps", "Other", "Parent", "Size", "TextureHeap"}, *strs[] = {"Gfx"};
    size_t at = 16;
    const uint32_t ko = (uint32_t)at;
    at = table(b, at, keys, 6);
    const uint32_t so = (uint32_t)at;
    at = table(b, at, strs, 1);
    const uint32_t tex = (uint32_t)at;
    at = dict(b, at, 2, (uint32_t[]){3, 4}, (uint8_t[]){0xA0, 0xD1}, (uint32_t[]){0, 2457600});
    const uint32_t gfx = (uint32_t)at;
    at = dict(b, at, 1, (uint32_t[]){4}, (uint8_t[]){0xD1}, (uint32_t[]){3265536});
    const uint32_t other = (uint32_t)at;
    at = dict(b, at, 1, (uint32_t[]){4}, (uint8_t[]){0xD3}, (uint32_t[]){1000});
    const uint32_t heaps = (uint32_t)at;
    at = dict(b, at, 3, (uint32_t[]){0, 2, 5}, (uint8_t[]){0xC1, 0xC1, 0xC1}, (uint32_t[]){gfx, other, tex});
    const uint32_t root = (uint32_t)at;
    at = dict(b, at, 1, (uint32_t[]){1}, (uint8_t[]){0xC1}, (uint32_t[]){heaps});
    b[0] = 'Y', b[1] = 'B', b[2] = 7, b[3] = 0;
    put32(b, 4, ko), put32(b, 8, so), put32(b, 12, root);

    static uint8_t was[1024];
    memcpy(was, b, sizeof b);
    uint32_t old, pold;
    const char *parent;
    assert(heapdef_set_texture_heap(b, at, 2457600, &old, &pold, &parent) == -1);   /* (not smaller: refused) */
    assert(!memcmp(b, was, sizeof b));
    assert(heapdef_set_texture_heap(b, at, 1600 << 10, &old, &pold, &parent) == 0);
    assert(old == 2457600 && pold == 3265536 && !strcmp(parent, "Gfx"));
    assert(hd_u32(b + tex + 4 + 8 + 4) == 1600 << 10);                       /* TextureHeap's Size */
    assert(hd_u32(b + gfx + 4 + 4) == 3265536 - (2457600 - (1600 << 10)));   /* its parent's */
    size_t changed = 0;
    for (size_t i = 0; i < sizeof b; i++) changed += b[i] != was[i];
    assert(changed <= 8);   /* (two inline values, nothing else) */
    memcpy(b, was, sizeof b);
    b[0] = 'B';   /* (not BYML) */
    assert(heapdef_set_texture_heap(b, at, 1600 << 10, &old, &pold, &parent) == -1);
    assert(heapdef_set_texture_heap(was, 40, 1600 << 10, &old, &pold, &parent) == -1);   /* (cut short) */
    puts("heapdef_patch: synthetic ok");

    if (argc > 1) {
        FILE *f = fopen(argv[1], "rb");
        static uint8_t g[1 << 20];
        const size_t n = f ? fread(g, 1, sizeof g, f) : 0;
        if (f) fclose(f);
        const int r = heapdef_set_texture_heap(g, n, 1600 << 10, &old, &pold, &parent);
        printf("%s: %d, TextureHeap %u KB -> %u KB, parent \"%s\" %u KB -> %u KB\n", argv[1], r, old, 1600u << 10, parent, pold,
               pold ? pold - (old - (1600u << 10)) : 0);
        if (argc > 2 && !r) {
            FILE *o = fopen(argv[2], "wb");
            if (o) fwrite(g, 1, n, o), fclose(o);
        }
        return r ? 1 : 0;
    }
    return 0;
}
