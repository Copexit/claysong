/* HOS_COPY_RELEASE_KNOWN (nvn_native.c copy_done): may release_copies answer with the highest replay count seen (known)
   instead of asking the renderer? first: the oldest dead copy's count (UINT64_MAX: none). Yes when nothing is dead, when the
   oldest is already known retired, and otherwise on all but one in `every` of the calls counted in *calls.
   Check: tests/copy_known_test.c */
#pragma once
#include <stdint.h>
static inline int copy_known_skip(uint64_t first, uint64_t known, unsigned *calls, unsigned every) {
    return first == UINT64_MAX || first <= known || __atomic_add_fetch(calls, 1, __ATOMIC_RELAXED) % every != 0;
}
