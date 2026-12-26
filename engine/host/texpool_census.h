/* (claysong) HOS_TEXPOOL_CENSUS's count, apart from the OS calls so that tests/texpool_census_test.c checks it: of a
   texture pool's pages, which the process holds (in RAM or swapped, the Samsung kill metric's anon pages) and which of
   those lie under no live texture's storage. Those are the ceiling of an exact free-page release of the pool (the
   game's TextureDataMgr allocator, its own free list unread). Plain C, no host dependency. */
#ifndef HOS_TEXPOOL_CENSUS_H
#define HOS_TEXPOOL_CENSUS_H
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct { uint64_t lo, hi; } tp_range;   /* [lo, hi): a live texture's storage (guest addresses) */
typedef struct {
    uint64_t covered;       /* pages a live texture's storage touches (a partial page counts as covered) */
    uint64_t touched;       /* pages held: in RAM or swapped (pagemap bits 63, 62) */
    uint64_t swapped;
    uint64_t out;           /* held pages under no live texture */
    uint64_t out_swapped;
    uint64_t out_stable;    /* ... also held and under none at the last census (prev) */
} tp_count;

static int tp_range_cmp(const void *a, const void *b) {
    const uint64_t x = ((const tp_range *)a)->lo, y = ((const tp_range *)b)->lo;
    return x < y ? -1 : x > y;
}

/* Sorts and merges r in place (overlaps and touching ranges joined); returns the new count. */
static inline size_t tp_merge(tp_range *r, size_t n) {
    if (!n) return 0;
    qsort(r, n, sizeof *r, tp_range_cmp);
    size_t m = 0;
    for (size_t i = 1; i < n; i++) {
        if (r[i].lo <= r[m].hi) {
            if (r[i].hi > r[m].hi) r[m].hi = r[i].hi;
        } else r[++m] = r[i];
    }
    return m + 1;
}

/* The pool's pages [base, base + 4096 * pages): pm[i] the pagemap entry of page i; r merged (tp_merge). now: a bitmap
   of pages bits, set for held pages under no texture; prev: the last census's (NULL: none). */
static inline tp_count tp_census(uint64_t base, uint64_t pages, const tp_range *r, size_t nr, const uint64_t *pm,
                                 const uint8_t *prev, uint8_t *now) {
    tp_count c = {0, 0, 0, 0, 0, 0};
    size_t j = 0;
    for (uint64_t i = 0; i < pages; i++) {
        const uint64_t a = base + (i << 12), b = a + 4096;
        while (j < nr && r[j].hi <= a) j++;
        const int cov = j < nr && r[j].lo < b;
        const int held = (int)(pm[i] >> 63 & 1) | (int)(pm[i] >> 62 & 1);
        const int sw = (int)(pm[i] >> 62 & 1);
        c.covered += (uint64_t)cov;
        c.touched += (uint64_t)held;
        c.swapped += (uint64_t)sw;
        const uint8_t bit = (uint8_t)(1u << (i & 7));
        if (held && !cov) {
            c.out++;
            c.out_swapped += (uint64_t)sw;
            if (prev && (prev[i >> 3] & bit)) c.out_stable++;
            now[i >> 3] |= bit;
        } else now[i >> 3] &= (uint8_t)~bit;
    }
    return c;
}
#endif
