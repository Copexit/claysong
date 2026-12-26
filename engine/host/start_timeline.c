/* (claysong) The start-up timeline: host/start_timeline.h. The process's start is the system's (Linux: /proc/self/stat's
   start time against CLOCK_BOOTTIME; Windows: GetProcessTimes' creation time), so the time the loader took to map the
   executable and its libraries is in the first stage. */
#include "start_timeline.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#else
#include <time.h>
#include <unistd.h>
#endif

void hos_log(const char *fmt, ...);

enum { MARKS = 48 };
static struct {
    const char *key;
    int64_t ms;
} marks[MARKS];
static volatile long count, logged;
static int64_t base_ns;   /* (the clock at the constructor) */
static int64_t before_ms; /* (the process's age then) */

#ifdef _WIN32
static int64_t mono_ns(void) {
    LARGE_INTEGER f, c;
    QueryPerformanceFrequency(&f);
    QueryPerformanceCounter(&c);
    return (int64_t)((double)c.QuadPart * 1e9 / (double)f.QuadPart);
}
static int64_t age_ms(void) {
    FILETIME created, exited, kernel, user, now;
    if (!GetProcessTimes(GetCurrentProcess(), &created, &exited, &kernel, &user)) return 0;
    GetSystemTimePreciseAsFileTime(&now);
    const uint64_t c = (uint64_t)created.dwHighDateTime << 32 | created.dwLowDateTime;
    const uint64_t n = (uint64_t)now.dwHighDateTime << 32 | now.dwLowDateTime;
    return n > c ? (int64_t)((n - c) / 10000) : 0;
}
#else
static int64_t mono_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
static int64_t age_ms(void) {
    /* (field 22 of /proc/self/stat, after the command's closing parenthesis: clock ticks since the boot) */
    FILE *f = fopen("/proc/self/stat", "r");
    if (!f) return 0;
    char buf[1024];
    const size_t n = fread(buf, 1, sizeof buf - 1, f);
    fclose(f);
    buf[n] = 0;
    const char *p = strrchr(buf, ')');
    if (!p) return 0;
    unsigned long long start = 0;
    int field = 2;
    for (p++; *p && field < 22; p++)
        if (*p == ' ') field++;
    if (field != 22 || sscanf(p, "%llu", &start) != 1) return 0;
    struct timespec t;
    clock_gettime(CLOCK_BOOTTIME, &t);
    const long hz = sysconf(_SC_CLK_TCK);
    const int64_t now_ms = (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
    const int64_t start_ms = hz > 0 ? (int64_t)(start * 1000ULL / (unsigned long long)hz) : now_ms;
    return now_ms > start_ms ? now_ms - start_ms : 0;
}
#endif

#if defined(__GNUC__) || defined(__clang__)
__attribute__((constructor)) static void timeline_start(void) {
    base_ns = mono_ns();
    before_ms = age_ms();
}
#endif

void hos_start_mark(const char *key) {
    if (!base_ns) base_ns = mono_ns();
    const int64_t ms = before_ms + (mono_ns() - base_ns) / 1000000;
    const long n = __atomic_load_n(&count, __ATOMIC_ACQUIRE);
    for (long i = 0; i < n && i < MARKS; i++)
        if (marks[i].key && !strcmp(marks[i].key, key)) return;
    const long k = __atomic_fetch_add(&count, 1, __ATOMIC_ACQ_REL);
    if (k >= MARKS) return;
    marks[k].ms = ms;
    __atomic_store_n(&marks[k].key, key, __ATOMIC_RELEASE);
    if (!strcmp(key, "play")) hos_start_timeline_log();
}

void hos_start_timeline_log(void) {
    if (__atomic_exchange_n(&logged, 1, __ATOMIC_ACQ_REL)) return;
    char line[1600];
    size_t at = (size_t)snprintf(line, sizeof line, "start: timeline ms:");
    const long n = __atomic_load_n(&count, __ATOMIC_ACQUIRE);
    for (long i = 0; i < n && i < MARKS && at < sizeof line; i++) {
        const char *key = __atomic_load_n(&marks[i].key, __ATOMIC_ACQUIRE);
        if (key) at += (size_t)snprintf(line + at, sizeof line - at, " %s=%lld", key, (long long)marks[i].ms);
    }
#ifdef __linux__
    {   /* (the memory then: resident in all, and of it the shared memory: the guest window's memfd pages) */
        FILE *f = fopen("/proc/self/status", "r");
        long long rss = -1, shmem = -1;
        char l[256];
        while (f && fgets(l, sizeof l, f)) {
            if (!strncmp(l, "VmRSS:", 6)) rss = atoll(l + 6);
            else if (!strncmp(l, "RssShmem:", 9)) shmem = atoll(l + 9);
        }
        if (f) fclose(f);
        if (rss >= 0 && at < sizeof line)
            at += (size_t)snprintf(line + at, sizeof line - at, " rss_mb=%lld shmem_mb=%lld", rss >> 10, shmem >> 10);
    }
#endif
    hos_log("%s", line);
}
