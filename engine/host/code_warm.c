/* (claysong) The game's code kept in memory under memory pressure (Linux, HOS_CODE_WARM): a host thread of the lowest
   priority, holding no virtual core, looks every 2 s at which pages of the game's executable mappings the page cache holds
   (mincore) and reads a byte of each, so the kernel sees them
   in use and reclaims other memory first. Pages the cache has let go are left to the game's own faults.

   Why: the executable's text is 735 MB. On a 16 GB PC (the RX 580 lab: the game's guest memory 5-7 GB, the renderer's GTT
   ~3 GB, the game on a hard drive) the game's own loads, 10-12 GB read from the .nup in a quarter of an hour, pushed its
   code out of the page cache, and each fault on it read it back from the disk while the faulting guest thread held its
   virtual core: the main thread and the workers behind it stopped for 100-500 ms, and 39 of a run's 40 frames over 100 ms
   had a burst of major faults around them. A wait for a page from a hard drive or an SD card cannot give its core up (it
   is in the middle of guest code), so the fix is that the code stays.

   The cost (that run): a pass 4 ms every 2 s at nice 19, 0.2 % of one core, keeping ~450 MB of the 840 MB mapped; the
   pages kept are code the game ran, which it would fault in again. A page let go between the look and the read is read
   back by this thread, the only disk read it makes. On a PC with memory to spare nothing changes: those pages stay
   cached either way. HOS_CODE_WARM=0: no thread, as before. */
#if defined(__linux__)
#define _GNU_SOURCE
#include "code_warm.h"
#include "../gpu/vk/compat/claysong_env.h"
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

void hos_log(const char *fmt, ...);   /* (hos_thread.c) */

enum { kMaxRanges = 64 };
static const uint64_t kMaxBytes = 2048ull << 20;   /* (the mappings looked at, in all: far over the game's 735 MB of text) */

typedef struct { uint64_t lo, hi; } Range;

static int read_ranges(Range *r, int cap) {
    struct stat exe;
    if (stat("/proc/self/exe", &exe)) return 0;
    FILE *f = fopen("/proc/self/maps", "re");
    if (!f) return 0;
    char line[4096];
    /* (the executable's device as maps shows it, found by its path: on a btrfs subvolume stat's is another, and nothing
       matched it. stat's where the path is not found) */
    unsigned int dev_major = major(exe.st_dev), dev_minor = minor(exe.st_dev);
    char path[4096];
    const ssize_t len = readlink("/proc/self/exe", path, sizeof path - 1);
    if (len > 0) {
        path[len] = 0;
        while (fgets(line, sizeof line, f))
            if (hos_maps_exe_device(line, path, (uint64_t)exe.st_ino, &dev_major, &dev_minor)) break;
        rewind(f);
    }
    int n = 0;
    uint64_t bytes = 0;
    while (n < cap && fgets(line, sizeof line, f)) {
        uint64_t lo, hi;
        if (!hos_maps_exec_line(line, dev_major, dev_minor, (uint64_t)exe.st_ino, &lo, &hi) ||
            hi - lo > kMaxBytes - bytes) continue;
        r[n].lo = lo, r[n].hi = hi, bytes += hi - lo, n++;
    }
    fclose(f);
    return n;
}

/* Copy through the kernel: an unmap between mincore and the read must not fault the process. Batch resident pages;
   a partial copy stops at the first inaccessible page, which is skipped before trying the rest. */
static uint64_t warm_range(uint64_t lo, uint64_t hi, long page, unsigned char *vec, int memfd) {
    enum { kChunk = 2 << 20, kBatch = 256 };
    struct iovec remote[kBatch], local[kBatch];
    unsigned char bytes[kBatch];
    uint64_t kept = 0;
    for (uint64_t at = lo; at < hi; at += kChunk) {
        const uint64_t len = hi - at < kChunk ? hi - at : kChunk;
        if (mincore((void *)(uintptr_t)at, len, vec)) continue;
        const uint64_t pages = (len + (uint64_t)page - 1) / (uint64_t)page;
        for (uint64_t first = 0; first < pages;) {
            int n = 0;
            while (first < pages && n < kBatch) {
                uint64_t k = first++;
                if (!(vec[k] & 1)) continue;
                remote[n].iov_base = (void *)(uintptr_t)(at + k * (uint64_t)page);
                remote[n].iov_len = 1;
                local[n].iov_base = &bytes[n];
                local[n].iov_len = 1;
                n++;
            }
            for (int done = 0; done < n;) {
                ssize_t count = process_vm_readv(getpid(), local + done, n - done, remote + done, n - done, 0);
                if (count < 0 && (errno == ENOSYS || errno == EPERM) && memfd >= 0) {
                    for (; done < n; done++)
                        if (pread(memfd, &bytes[done], 1, (off_t)(uintptr_t)remote[done].iov_base) == 1) kept++;
                    break;
                }
                if (count <= 0) done++;
                else kept += (uint64_t)count, done += (int)count;
            }
        }
    }
    return kept;
}

static int64_t now_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

static void *warm_thread(void *arg) {
    (void)arg;
    setpriority(PRIO_PROCESS, (id_t)syscall(SYS_gettid), 19);
    pthread_setname_np(pthread_self(), "code warm");
    const long page = sysconf(_SC_PAGESIZE);
    /* (mincore a chunk of the mapping at a time, just before its pages are read: a page the kernel lets go between the two
       is faulted back from the disk by the read, the only disk read this thread makes. With a chunk of 64 MB, 23 such
       faults (40 MB read) in a 16-minute run on a 16 GB PC; the smaller the chunk, the shorter that window) */
    enum { kChunk = 2 << 20 };
    if (page <= 0) return NULL;
    unsigned char *vec = (unsigned char *)malloc((kChunk + (size_t)page - 1) / (size_t)page);
    if (!vec) return NULL;
    int memfd = open("/proc/self/mem", O_RDONLY | O_CLOEXEC);
    Range r[kMaxRanges];
    int n = 0;
    int64_t ranges_at = 0, said_at = 0, pass_ns = 0, passes = 0;
    for (;;) {
        const int64_t t0 = now_ns();
        if (!n || t0 - ranges_at > 30000000000LL) n = read_ranges(r, kMaxRanges), ranges_at = t0;
        uint64_t kept = 0, mapped = 0;
        for (int i = 0; i < n; i++) {
            mapped += r[i].hi - r[i].lo;
            kept += warm_range(r[i].lo, r[i].hi, page, vec, memfd);
        }
        pass_ns += now_ns() - t0, passes++;
        if (t0 - said_at > 60000000000LL) {
            said_at = t0;
            hos_log("code: %llu MB of the game's code kept in memory, of %llu MB in %d mappings; a pass %.1f ms "
                    "every 2 s (HOS_CODE_WARM=0: none)", (unsigned long long)(kept * (uint64_t)page >> 20),
                    (unsigned long long)(mapped >> 20), n, passes ? pass_ns / 1e6 / (double)passes : 0.0);
            pass_ns = passes = 0;
        }
        struct timespec ts = {2, 0};
        nanosleep(&ts, NULL);
    }
    return NULL;
}

void hos_code_warm_start(void) {
    if (!env_on_or("HOS_CODE_WARM", 1)) {
        hos_log("code: the game's code is left to the page cache (HOS_CODE_WARM=0)");
        return;
    }
    pthread_t t;
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setstacksize(&a, 256 << 10);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    if (pthread_create(&t, &a, warm_thread, NULL)) hos_log("code: no thread to keep the game's code in memory");
    pthread_attr_destroy(&a);
}
#else
void hos_code_warm_start(void) {}
#endif
