// The little of <windows.h> the menu modules' headers reach on Linux (gpu/vk/vk_loader.h includes it; vk_internal.h's
// prof_now reads the performance counter), for tests/test_menu_hooks.py. On Windows the compiler's own is used.
#pragma once
#if defined(_WIN32)
#include_next <windows.h>
#else
#include <stdint.h>
#include <time.h>

typedef int BOOL;
typedef union {
    struct {
        uint32_t LowPart;
        int32_t HighPart;
    } u;
    int64_t QuadPart;
} LARGE_INTEGER;

static inline BOOL QueryPerformanceFrequency(LARGE_INTEGER* f) {
    f->QuadPart = 1000000000LL;
    return 1;
}
static inline BOOL QueryPerformanceCounter(LARGE_INTEGER* c) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    c->QuadPart = (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
    return 1;
}
#endif
