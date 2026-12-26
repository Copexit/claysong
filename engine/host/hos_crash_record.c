/* SPDX-License-Identifier: GPL-3.0-or-later
   The game's half of the crash record (hos_crash_record.h): the builder's block mapped at the start, and on a crash its
   numbers written and the builder waited for. The record itself, its stacks and modules, its file and the crash window
   are the builder's (builder/crates/crash/src/record.rs). Nothing here opens a file, formats text or allocates on the
   failing thread. */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "hos_crash_record.h"
#include "hos_report_run.h"
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <signal.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
#endif

_Static_assert(sizeof(HosCrashBlock) == 2560, "the block's head");
_Static_assert(offsetof(HosCrashBlock, ended) == 8 && offsetof(HosCrashBlock, claimed) == 16 &&
               offsetof(HosCrashBlock, seen) == 20 && offsetof(HosCrashBlock, tid) == 40 &&
               offsetof(HosCrashBlock, pc) == 48 && offsetof(HosCrashBlock, guest) == 96 &&
               offsetof(HosCrashBlock, run_id) == 352 && offsetof(HosCrashBlock, version) == 392 &&
               offsetof(HosCrashBlock, thread) == 520 && offsetof(HosCrashBlock, stack_bytes) == 568 &&
               offsetof(HosCrashBlock, exception_record) == 1024 && offsetof(HosCrashBlock, context) == 1280,
               "build_core::crash_block reads the block at these offsets");
_Static_assert(HOS_CRASH_GUEST_AT + HOS_CRASH_GUEST_CAP <= HOS_CRASH_BLOCK_SIZE, "the copies fit");

static HosCrashBlock *block;
#ifdef _WIN32
static HANDLE block_go, block_done;
_Static_assert(sizeof(EXCEPTION_RECORD) <= 256 && sizeof(CONTEXT) <= 1280, "Windows' records fit");
#else
static int block_fd = -1;
#endif

static void copy_text(char *out, size_t cap, const char *s) {
    size_t n = 0;
    if (s) while (n + 1 < cap && s[n]) { out[n] = s[n]; ++n; }
    out[n] = 0;
}

void hos_crash_record_start(const char *version) {
    if (block) return;
    const char *v = getenv("CLAYSONG_CRASH_BLOCK");
    if (!v || !*v) return;
    char *end = NULL;
#ifdef _WIN32
    /* (CLAYSONG_CRASH_BLOCK=<mapping>,<request>,<done>: three handles the builder passed) */
    const unsigned long long map = strtoull(v, &end, 16);
    const unsigned long long go = end && *end == ',' ? strtoull(end + 1, &end, 16) : 0;
    const unsigned long long done = end && *end == ',' ? strtoull(end + 1, &end, 16) : 0;
    if (!map || !go || !done || !end || *end) return;
    void *view = MapViewOfFile((HANDLE)(uintptr_t)map, FILE_MAP_WRITE, 0, 0, HOS_CRASH_BLOCK_SIZE);
    if (!view) return;
    block_go = (HANDLE)(uintptr_t)go, block_done = (HANDLE)(uintptr_t)done;
#else
    /* (CLAYSONG_CRASH_BLOCK=<fd>: the builder's memory file, HOS_CRASH_BLOCK_SIZE bytes) */
    const long fd = strtol(v, &end, 10);
    if (fd < 0 || fd > 1 << 20 || !end || *end) return;
    void *view = mmap(NULL, HOS_CRASH_BLOCK_SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, (int)fd, 0);
    if (view == MAP_FAILED) return;
    block_fd = (int)fd;
#endif
    HosCrashBlock *b = (HosCrashBlock *)view;
    copy_text(b->version, sizeof b->version, version);
    copy_text(b->run_id, sizeof b->run_id, hos_report_run_id());
    memcpy(b->magic, "LSCRASH1", 8);
    __atomic_store_n(&block, b, __ATOMIC_RELEASE);
    atexit(hos_crash_clean_end);   /* (a return from main and exit(); ExitProcess and _exit sites call it themselves) */
}

void hos_crash_clean_end(void) {
    HosCrashBlock *b = __atomic_load_n(&block, __ATOMIC_ACQUIRE);
    if (b) __atomic_store_n(&b->ended, 1, __ATOMIC_RELEASE);
}

void hos_crash_quit_asked(void) {
    HosCrashBlock *b = __atomic_load_n(&block, __ATOMIC_ACQUIRE);
    if (b) __atomic_store_n(&b->quit, 1, __ATOMIC_RELEASE);
}

/* size bytes at from into the block at offset at: the bytes that could be read (0 for none). A bad address is the
   system's error here, never a fault in the handler. Linux: a pwrite from the memory into the block's own file, no system
   call the seccomp filter refuses; Windows: ReadProcessMemory of this process */
static uint32_t copy_in(size_t at, uintptr_t from, size_t size) {
    if (!from || from > UINTPTR_MAX - size) return 0;
#ifdef _WIN32
    SIZE_T n = 0;
    if (!ReadProcessMemory(GetCurrentProcess(), (const void *)from, (char *)block + at, size, &n)) {
        /* (a copy that runs past what is mapped fails whole: a page at a time then, up to the first that fails) */
        n = 0;
        while (n < size) {
            SIZE_T page = 4096 - ((from + n) & 4095), got = 0;
            if (page > size - n) page = size - n;
            if (!ReadProcessMemory(GetCurrentProcess(), (const void *)(from + n), (char *)block + at + n, page, &got) ||
                got != page)
                break;
            n += page;
        }
    }
    return (uint32_t)n;
#else
    const ssize_t n = pwrite(block_fd, (const void *)from, size, (off_t)at);
    return n > 0 ? (uint32_t)n : 0;
#endif
}

/* Until the builder has read the block, at most 10 s */
static void wait_builder(HosCrashBlock *b) {
#ifdef _WIN32
    (void)b;
    WaitForSingleObject(block_done, 10000);
#else
    for (int i = 0; i < 1000 && !__atomic_load_n(&b->seen, __ATOMIC_ACQUIRE); ++i) {
        struct timespec t = {0, 10 * 1000 * 1000};
        nanosleep(&t, NULL);
    }
#endif
}

int hos_crash_record_write(const HosCrashContext *c) {
    HosCrashBlock *b = __atomic_load_n(&block, __ATOMIC_ACQUIRE);
    uint32_t expected = 0;
    if (!b || !c) return 0;
    if (!__atomic_compare_exchange_n(&b->claimed, &expected, 1, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE)) {
        wait_builder(b);   /* (another thread's crash is being read: this one's is not written over it) */
        return 0;
    }
    b->reason = (uint32_t)c->reason;
    b->code = c->code;
    b->signal_number = c->signal_number, b->signal_code = c->signal_code;
    b->pc = c->pc, b->sp = c->sp, b->fp = c->fp, b->fault_address = c->fault_address;
    b->guest_base = c->guest_base, b->guest_size = c->guest_size;
    uint32_t flags = c->exception_filter ? HOS_CRASH_F_FILTER : 0;
    if (copy_in(offsetof(HosCrashBlock, guest), (uintptr_t)c->guest_registers, sizeof b->guest) == sizeof b->guest)
        flags |= HOS_CRASH_F_GUEST;
    copy_in(offsetof(HosCrashBlock, thread), (uintptr_t)c->thread, sizeof b->thread - 1);
    b->thread[sizeof b->thread - 1] = 0;
#ifdef _WIN32
    b->tid = GetCurrentThreadId();
    if (c->native_exception && c->native_context) {
        memcpy(b->exception_record, c->native_exception, sizeof(EXCEPTION_RECORD));
        memcpy(b->context, c->native_context, sizeof(CONTEXT));
        flags |= HOS_CRASH_F_CONTEXT;
    }
#else
    b->tid = (uint32_t)syscall(SYS_gettid);
    /* (the copies the record falls back on where the builder may not read this process: bounded, from each stack up) */
    b->stack_bytes = copy_in(HOS_CRASH_STACK_AT, c->sp, HOS_CRASH_STACK_CAP);
    if ((flags & HOS_CRASH_F_GUEST) && b->guest[31] < c->guest_size)
        b->guest_stack_bytes = copy_in(HOS_CRASH_GUEST_AT, c->guest_base + (uintptr_t)b->guest[31], HOS_CRASH_GUEST_CAP);
#endif
    b->flags = flags;
    __atomic_store_n(&b->claimed, 2, __ATOMIC_RELEASE);
#ifdef _WIN32
    SetEvent(block_go);
    wait_builder(b);
#else
    raise(SIGSTOP);   /* (the builder reads it, then SIGCONT: the CRASH lines and the end, as before) */
#endif
    return 1;
}
