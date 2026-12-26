/* (local) The pages the GPU can read, a bit each, for the lifted code's page marks (gen/rt/a64_config.h
   A64_MARK_BITMAP; the bitmap itself, a64_gpu_pages, is the game module's, defined in builder/rt/a64_rt.c beside the
   lifted stores that read it, and set here): a store marks its pages only if its first byte is on one (the page before each mapping counts as one). The renderer reads the marks of GPU pages
   only, and the game's GPU pools lie in the heap among its CPU data; a no-marks timing build ran the game's threads 2.2-2.7 ms a
   frame faster when moving (the chain run: that time is on the frame's critical path). A page's bit is set when a GPU mapping
   covering it is made (nvdrv.c map_add), before the mapping counts, and is never cleared: a page once GPU memory is marked
   for good, the same as without the bitmap. Writes made before the mapping need no mark: the renderer imports a new pool's
   memory as it is.
   16 MB of zeroed static data for the 512 GB window, only the heap's part ever touched (~210 KB). HOS_MARK_BITMAP_ALL=1 sets
   every bit at the start (host/game_module.c, when the module's table is taken): every store marks, as without the
   bitmap, plus the test's cost (the control of an A/B). */
#include "hos.h"
#ifndef CLAYSONG_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/claysong_env.h"
#endif
#include <stdlib.h>
#include <string.h>


void hos_gpu_pages_set(uint64_t guest, uint64_t size) {
    if (!size) return;
    /* (and the page before: the lifted code tests a store's first byte only, and a store from there may cross into this one) */
    uint64_t p = guest >> 12 ? (guest >> 12) - 1 : 0;
    const uint64_t end = (guest + size + 0xFFF) >> 12;
    for (; p < end; p++) {
        const uint64_t i = p & (A64_DIRTY_PAGES - 1);
#if A64_MARK_BYTEMAP
        __atomic_store_n(&A64_GPU_PAGES[i], 1, __ATOMIC_RELEASE);
#else
        __atomic_fetch_or(&A64_GPU_PAGES[i >> 3], (uint8_t)(1u << (i & 7)), __ATOMIC_RELEASE);
#endif
    }
}
