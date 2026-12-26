/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once
#include <stddef.h>
#include <stdint.h>

/* The crash record is the builder's (builder/crates/crash/src/record.rs, docs/dev/reference/crash-window.md). At its start
   the builder hands the game a small shared block (CLAYSONG_CRASH_BLOCK: Linux a memory file's descriptor; Windows a
   mapping and two events, build_core::crash_block); a crashing thread writes numbers into it and nothing else (no file,
   no formatting, no allocation), then waits for the builder to read it:
   - Linux: it stops the whole process (raise(SIGSTOP)). The builder's wait sees the stop, reads /proc/<pid>/maps and the
     stacks with process_vm_readv from outside, and lets the game go on (SIGCONT) to its CRASH lines and its end. Where Yama
     refuses that read (ptrace_scope 3), the record uses the bounded copy of the thread's stacks the handler wrote into
     the block (a write() from the stack into the block's file: a bad address is an error, never a second fault).
   - Windows: it sets the block's request event and waits for the builder's done (at most 10 s). The builder reads the
     copied context, walks the stack and lists the modules through the process handle it holds, and writes the minidump
     when HOS_CRASH_MINIDUMP asks.
   A clean end and a quit asked are two words in the block, so the builder tells a crash, a kill and a normal end apart.
   With no block (the builder gave none: a --prepare-shaders run) nothing is recorded. */

enum {
    HOS_CRASH_BLOCK_SIZE = 28672,
    HOS_CRASH_STACK_AT = 4096, HOS_CRASH_STACK_CAP = 16384,   /* the host stack's copy, from sp up */
    HOS_CRASH_GUEST_AT = 20480, HOS_CRASH_GUEST_CAP = 8192,    /* the guest stack's copy, from x31 up */
};
/* The block's layout, the same on both systems (x86-64, little-endian; the offsets are held by the static asserts in
   hos_crash_record.c and read at the same numbers by build_core::crash_block) */
typedef struct HosCrashBlock {
    char magic[8];                 /*    0: "LSCRASH1" once the game has mapped it */
    uint32_t ended;                /*    8: 1 at a clean end (hos_crash_clean_end) */
    uint32_t quit;                 /*   12: 1 once the player asked to quit (hos_crash_quit_asked) */
    uint32_t claimed;              /*   16: 1 while a crash is written, 2 when its numbers are whole */
    uint32_t seen;                 /*   20: 1 once the builder has read it */
    uint32_t reason;               /*   24: HOS_CRASH_REASON_* */
    uint32_t code;                 /*   28: the exception code */
    int32_t signal_number;         /*   32 */
    int32_t signal_code;           /*   36 */
    uint32_t tid;                  /*   40: the crashing thread (Linux gettid, Windows GetCurrentThreadId) */
    uint32_t flags;                /*   44: HOS_CRASH_F_* */
    uint64_t pc, sp, fp;           /*   48, 56, 64 */
    uint64_t fault_address;        /*   72 */
    uint64_t guest_base;           /*   80 */
    uint64_t guest_size;           /*   88 */
    uint64_t guest[32];            /*   96: x0..x31 (x31 the guest's sp) */
    char run_id[40];               /*  352: the log's run_id line, written at the start */
    char version[128];             /*  392: CLAYSONG_VERSION, written at the start */
    char thread[48];               /*  520: the thread's name */
    uint32_t stack_bytes;          /*  568: how much of the host stack is copied at HOS_CRASH_STACK_AT */
    uint32_t guest_stack_bytes;    /*  572: and of the guest stack at HOS_CRASH_GUEST_AT */
    uint8_t spare[448];            /*  576 */
    uint8_t exception_record[256]; /* 1024: Windows: the EXCEPTION_RECORD (152 bytes) */
    uint8_t context[1280];         /* 1280: Windows: the CONTEXT (1232 bytes, 16-aligned) */
} HosCrashBlock;
enum {
    HOS_CRASH_REASON_UNKNOWN = 0, HOS_CRASH_REASON_EXCEPTION = 1, HOS_CRASH_REASON_SIGNAL = 2, HOS_CRASH_REASON_FATAL = 3,
    HOS_CRASH_REASON_DEVICE_LOST = 4, HOS_CRASH_REASON_VULKAN = 5,
};
enum {
    HOS_CRASH_F_GUEST = 1,      /* guest[] holds the thread's guest registers */
    HOS_CRASH_F_CONTEXT = 2,    /* Windows: exception_record and context hold the exception */
    HOS_CRASH_F_FILTER = 4,     /* the unhandled-exception filter's (only it asks for the minidump) */
};

typedef struct HosCrashContext {
    int reason;                       /* HOS_CRASH_REASON_* */
    const char *thread;
    uint32_t code;
    int signal_number, signal_code;
    uintptr_t pc, sp, fp, fault_address;
    uintptr_t guest_base;
    uint64_t guest_size;
    const uint64_t *guest_registers;  /* x0..x31; copied without dereferencing a bad pointer */
    const void *native_exception;     /* Windows EXCEPTION_RECORD when available */
    const void *native_context;       /* Windows CONTEXT when available */
    int exception_filter;             /* only this path asks for the minidump */
} HosCrashContext;

/* Normal startup, before installing handlers: the builder's block mapped (none: nothing is recorded), the version and the
   run id written into it */
void hos_crash_record_start(const char *version);
/* Explicit process-exit sites (ExitProcess/_exit do not run atexit): a clean end in the block */
void hos_crash_clean_end(void);
/* The player asked to quit (host/rx_backend.c rx_close_asked): a quit in the block, so an end while closing is no crash */
void hos_crash_quit_asked(void);
/* Failing-thread path: plain stores into the block, then the wait for the builder (Linux SIGSTOP, Windows the events). The
   first caller wins and gets 1; a competing fault waits for the builder's read and never overwrites it */
int hos_crash_record_write(const HosCrashContext *context);
/* mkw_glue.c: adapt a normal fatal call, including hos_fatal and renderer FATAL */
void hos_crash_record_fatal(const uint64_t *guest_registers, int reason);
