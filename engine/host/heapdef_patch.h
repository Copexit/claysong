/* (claysong) HOS_TEX_HEAP_MB: the game's heap budget file (System/HeapSize/<build>.HeapDef.byml.zs, a BYML dictionary
   "Heaps" -> name -> {Size in KB, Parent}) with its texture heap made smaller. TextureHeap is 2,457,600 KB (2400 MB);
   with TextureCompactionWorkHeap (32 MB) it is the 2432 MB NVN pool (0x98000000) that agl::TextureDataMgr fills to its
   5 % free line, all of it anonymous memory that counts against Samsung Heimdall's 6 GiB.
   The parent (TextureHeap's "Parent", "Game graphics") is made smaller by the same amount, so its other children keep
   the room they had. Only two inline integers change: the file keeps its length and layout. C and C++, no allocation.
   tests/heapdef_patch_test.c. */
#ifndef HOS_HEAPDEF_PATCH_H
#define HOS_HEAPDEF_PATCH_H
#include <stddef.h>
#include <stdint.h>
#include <string.h>

static inline uint32_t hd_u32(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }

/* string i of the BYML string table at off (its NUL-ended bytes in b), NULL when out of bounds */
static inline const char *hd_str(const uint8_t *b, size_t n, uint32_t off, uint32_t i) {
    if (!off || (uint64_t)off + 8 > n || b[off] != 0xC2) return NULL;
    const uint32_t count = hd_u32(b + off) >> 8;
    if (i >= count || (uint64_t)off + 4 + 4ull * (i + 1) + 4 > n) return NULL;
    const uint64_t at = (uint64_t)off + hd_u32(b + off + 4 + 4 * i);
    return at < n && memchr(b + at, 0, n - at) ? (const char *)b + at : NULL;
}

/* the entry (8 bytes: u24 key, u8 type, u32 value) of dictionary node d keyed name, NULL if none */
static inline uint8_t *hd_find(uint8_t *b, size_t n, uint32_t keys, uint32_t d, const char *name) {
    if ((uint64_t)d + 4 > n || b[d] != 0xC1) return NULL;
    const uint32_t count = hd_u32(b + d) >> 8;
    if ((uint64_t)d + 4 + 8ull * count > n) return NULL;
    for (uint32_t i = 0; i < count; i++) {
        uint8_t *e = b + d + 4 + 8 * i;
        const char *k = hd_str(b, n, keys, hd_u32(e) & 0xFFFFFF);
        if (k && !strcmp(k, name)) return e;
    }
    return NULL;
}

/* TextureHeap's Size set to kb, its parent's lowered by the same; 0 and *old_kb, *parent_kb, *parent (the parent's
   name, or "" when it has none or its Size could not be lowered: then only TextureHeap changes) set, or -1 when the file
   is not as described (nothing written) or kb is not below the old size */
static inline int heapdef_set_texture_heap(uint8_t *b, size_t n, uint32_t kb, uint32_t *old_kb, uint32_t *parent_kb,
                                           const char **parent) {
    if (n < 16 || b[0] != 'Y' || b[1] != 'B') return -1;
    const uint32_t keys = hd_u32(b + 4), strs = hd_u32(b + 8), root = hd_u32(b + 12);
    uint8_t *heaps = hd_find(b, n, keys, root, "Heaps");
    if (!heaps || heaps[3] != 0xC1) return -1;
    uint8_t *tex = hd_find(b, n, keys, hd_u32(heaps + 4), "TextureHeap");
    if (!tex || tex[3] != 0xC1) return -1;
    uint8_t *size = hd_find(b, n, keys, hd_u32(tex + 4), "Size");
    if (!size || (size[3] != 0xD1 && size[3] != 0xD3)) return -1;
    const uint32_t old = hd_u32(size + 4);
    if (old > 0x7FFFFFFF || kb >= old) return -1;
    *old_kb = old, *parent_kb = 0, *parent = "";
    const uint32_t delta = old - kb;
    memcpy(size + 4, &kb, 4);   /* (BYML is little-endian, as the hosts it runs on) */
    uint8_t *pe = hd_find(b, n, keys, hd_u32(tex + 4), "Parent");
    const char *pname = pe && pe[3] == 0xA0 ? hd_str(b, n, strs, hd_u32(pe + 4)) : NULL;
    uint8_t *par = pname ? hd_find(b, n, keys, hd_u32(heaps + 4), pname) : NULL;
    uint8_t *psize = par && par[3] == 0xC1 ? hd_find(b, n, keys, hd_u32(par + 4), "Size") : NULL;
    if (psize && (psize[3] == 0xD1 || psize[3] == 0xD3) && hd_u32(psize + 4) <= 0x7FFFFFFF && hd_u32(psize + 4) > delta) {
        *parent_kb = hd_u32(psize + 4);
        const uint32_t v = *parent_kb - delta;
        memcpy(psize + 4, &v, 4);
        *parent = pname;
    }
    return 0;
}
#endif
