/* (claysong) Range math for guest pages backed by a file instead of anonymous memory (play-memory-kill.md section 9):
   host/nn_fs.c read_stats (HOS_FILE_BACKED_READS) and tests/file_backed_test.cpp. C and C++. */
#ifndef HOS_FILE_BACKED_H
#define HOS_FILE_BACKED_H
#include <stdint.h>

/* the bytes of [buf, buf + n) in whole pages of pg bytes (a power of two) */
static inline uint64_t fb_whole_pages(uint64_t buf, uint64_t n, uint64_t pg) {
    const uint64_t lo = (buf + pg - 1) & ~(pg - 1), hi = (buf + n) & ~(pg - 1);
    return hi > lo ? hi - lo : 0;
}

/* a read from file offset off into guest address buf can map its whole pages from the file: both at the same place in a page */
static inline int fb_congruent(uint64_t buf, uint64_t off, uint64_t pg) { return ((off - buf) & (pg - 1)) == 0; }
#endif
