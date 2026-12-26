/* (claysong, play memory) A name for an anonymous mapping in /proc/<pid>/smaps and maps: "[anon:claysong:<what>]" in place of a
   bare "[anon]" (prctl PR_SET_VMA_ANON_NAME, Linux 5.17+ with CONFIG_ANON_VMA_NAME, Android 12+). Only the whole pages inside
   [p, p + n) are named (a malloc'd block's edges are someone else's). An older kernel answers EINVAL, a file mapping EBADF, a gap
   ENOMEM after naming the rest: all ignored, the name is a label and changes nothing else. No-op off Linux. The name keeps to
   printable characters without [ ] \ $ ` and is at most 79 of them. The app's smaps breakdown tool groups by it */
#pragma once
#include <stddef.h>
#include <stdint.h>
#if defined(__linux__) && !defined(__EMSCRIPTEN__)
#include <sys/prctl.h>
#include <unistd.h>
#endif

static inline void hos_vma_name(const void *p, size_t n, const char *name) {
#if defined(__linux__) && !defined(__EMSCRIPTEN__)
    static long page;
    if (!page) page = sysconf(_SC_PAGESIZE);
    const uintptr_t lo = ((uintptr_t)p + (uintptr_t)page - 1) & ~((uintptr_t)page - 1);
    const uintptr_t hi = ((uintptr_t)p + n) & ~((uintptr_t)page - 1);
    if (p && hi > lo)
        prctl(0x53564d41 /* PR_SET_VMA */, 0 /* PR_SET_VMA_ANON_NAME */, (unsigned long)lo, (unsigned long)(hi - lo),
              (unsigned long)(uintptr_t)name);
#else
    (void)p, (void)n, (void)name;
#endif
}
