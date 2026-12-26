/* (claysong) The write-watch of a development build (docs/dev/reference/reverse-engineering.md). A lift with
   CLAYSONG_WATCH_STORES=1 (builder/crates/llvm `Options::watch_stores`) gives each unit a watched range, `[first byte,
   end)`, registered here from the unit's constructor (hos_watch_register), and tests every guest store it lifts (not
   one through SP) against it: one that overlaps calls hos_watch_hit with its function's entry, its guest block's
   address, its place among that block's stores, its address, size and value. The control bridge's `watch` command
   sets the range (start) and writes what hit it (stop). Without the lift's option no unit registers, nothing calls
   here and `watch` answers that this build has no write-watch. Only the lifted code's stores are seen: the host's own
   writes into guest memory (an HLE's copy, a file read, the bridge's mem_write) and the GPU's are not. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern volatile int64_t hos_present_count;   /* (the frame a hit is dated by) */

#define RW_UNITS 4096
#define RW_HITS 65536

typedef struct RwHit {
    uint64_t fn, block, addr, value;
    int64_t frame;
    uint32_t nth, bytes;
    int done;
} RwHit;

static uint64_t *rw_units[RW_UNITS];
static int rw_count;
static uint64_t rw_lo, rw_hi;
static RwHit *rw_hits;
static uint64_t rw_n;
static uint32_t rw_gen;   /* (a window's number: a hit that began in another is dropped) */
static int rw_on;

static int rw_units_now(void) {
    const int n = __atomic_load_n(&rw_count, __ATOMIC_ACQUIRE);
    return n < RW_UNITS ? n : RW_UNITS;
}

/* (each watched unit's constructor, before main) */
void hos_watch_register(uint64_t *range) {
    const int i = __atomic_fetch_add(&rw_count, 1, __ATOMIC_ACQ_REL);
    if (i >= RW_UNITS) return;
    __atomic_store_n(&range[0], rw_lo, __ATOMIC_RELAXED);
    __atomic_store_n(&range[1], rw_hi, __ATOMIC_RELAXED);
    rw_units[i] = range;
}

/* (a watched store that overlaps the range: any guest thread) */
void hos_watch_hit(uint64_t fn, uint64_t block, uint32_t nth, uint64_t addr, uint32_t bytes, uint64_t value) {
    const uint32_t gen = __atomic_load_n(&rw_gen, __ATOMIC_ACQUIRE);
    const uint64_t i = __atomic_fetch_add(&rw_n, 1, __ATOMIC_RELAXED);
    if (__atomic_load_n(&rw_gen, __ATOMIC_ACQUIRE) != gen) return;
    RwHit *hits = __atomic_load_n(&rw_hits, __ATOMIC_ACQUIRE);
    if (!hits || i >= RW_HITS) return;   /* (the hits past the first RW_HITS are counted, not kept) */
    RwHit *h = &hits[i];
    h->fn = fn, h->block = block, h->nth = nth, h->addr = addr, h->bytes = bytes, h->value = value;
    h->frame = hos_present_count;
    __atomic_store_n(&h->done, 1, __ATOMIC_RELEASE);
}

static void rw_set(uint64_t lo, uint64_t hi) {
    rw_lo = lo, rw_hi = hi;
    for (int i = 0; i < rw_units_now(); i++) {
        uint64_t *r = rw_units[i];
        if (!r) continue;
        /* (emptied first: a store between the two writes never sees a range wider than either) */
        __atomic_store_n(&r[1], 0, __ATOMIC_RELAXED);
        __atomic_store_n(&r[0], lo, __ATOMIC_RELAXED);
        __atomic_store_n(&r[1], hi, __ATOMIC_RELAXED);
    }
}

/* The bridge's `watch` (host/control.c): stop_path NULL starts a watch of [addr, addr + size), dropping the hits kept
   so far; else the watch stops and its hits are written to stop_path, a line each:
   "<frame> <fn> <block> <nth> <addr> <bytes> <value>" (the frame decimal, the rest hex) after a
   "claysong-watch 1 <addr> <size> <hits> <kept>" line. 1: done, the reply's fields in out; 0: not, why in out. */
int hos_re_watch(uint64_t addr, uint64_t size, const char *stop_path, char *out, size_t cap) {
    if (!rw_units_now()) {
        snprintf(out, cap, "this build has no write-watch: build it with CLAYSONG_WATCH_STORES=1");
        return 0;
    }
    if (!stop_path) {
        if (!size || size > (1u << 20) || addr + size < addr) {
            snprintf(out, cap, "watch: size from 1 to 1048576 bytes");
            return 0;
        }
        rw_set(0, 0);
        __atomic_add_fetch(&rw_gen, 1, __ATOMIC_ACQ_REL);
        if (!rw_hits) {
            RwHit *h = (RwHit *)calloc(RW_HITS, sizeof *h);
            if (!h) {
                snprintf(out, cap, "watch: out of memory");
                return 0;
            }
            __atomic_store_n(&rw_hits, h, __ATOMIC_RELEASE);
        } else {
            memset(rw_hits, 0, RW_HITS * sizeof *rw_hits);
        }
        __atomic_store_n(&rw_n, 0, __ATOMIC_RELAXED);
        rw_on = 1;
        rw_set(addr, addr + size);
        snprintf(out, cap, "\"addr\":%llu,\"size\":%llu,\"units\":%d", (unsigned long long)addr,
                 (unsigned long long)size, rw_units_now());
        return 1;
    }
    if (!rw_on) {
        snprintf(out, cap, "watch: no watch is running (start one first)");
        return 0;
    }
    rw_on = 0;
    const uint64_t lo = rw_lo, hi = rw_hi;
    rw_set(0, 0);
    __atomic_add_fetch(&rw_gen, 1, __ATOMIC_ACQ_REL);
    const uint64_t n = __atomic_load_n(&rw_n, __ATOMIC_RELAXED);
    const uint64_t kept = n < RW_HITS ? n : RW_HITS;
    FILE *f = fopen(stop_path, "wb");
    if (!f) {
        snprintf(out, cap, "watch: %s cannot be written", stop_path);
        return 0;
    }
    fprintf(f, "claysong-watch 1 %llx %llx %llu %llu\n", (unsigned long long)lo, (unsigned long long)(hi - lo),
            (unsigned long long)n, (unsigned long long)kept);
    uint64_t written = 0;
    for (uint64_t i = 0; rw_hits && i < kept; i++) {
        const RwHit *h = &rw_hits[i];
        if (!__atomic_load_n(&h->done, __ATOMIC_ACQUIRE)) continue;   /* (one still being written as the watch ended) */
        fprintf(f, "%lld %llx %llx %u %llx %u %llx\n", (long long)h->frame, (unsigned long long)h->fn,
                (unsigned long long)h->block, h->nth, (unsigned long long)h->addr, h->bytes,
                (unsigned long long)h->value);
        written++;
    }
    const int bad = fclose(f) != 0;
    if (bad) {
        snprintf(out, cap, "watch: %s cannot be written", stop_path);
        return 0;
    }
    snprintf(out, cap, "\"hits\":%llu,\"kept\":%llu", (unsigned long long)n, (unsigned long long)written);
    return 1;
}
