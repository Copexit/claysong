/* (linux) host/mkw_glue.c's profilers, with the same variables and the same lines in the log and files:
   HOS_PROFILE_EVERY=<seconds> (the busiest threads), HOS_THREAD_TIMES=<seconds> (threads over 5% of a core), HOS_SAMPLE=<thread
   name> + HOS_SAMPLE_FILE (one thread's stacks every millisecond), HOS_SAMPLE_ALL=<path> (every guest thread and the
   renderer's at once, every 2 ms, while <path>.go exists) and HOS_WATCH=<file> (data breakpoints on guest addresses).
   Windows reads other threads with SuspendThread + GetThreadContext + RtlVirtualUnwind and sets debug registers; here:
   - CPU time per thread from /proc/self/task/<tid>/schedstat (stat's utime + stime without schedstats);
   - a thread's stack from inside it: SAMPLE_SIG sent to it with tgkill, its handler takes the interrupted rip from the
     signal's context and unwinds from there with libgcc's unwinder (the .eh_frame clang writes; on aarch64 the frame
     records from x29 instead: fp_walk), the sampler waits;
   - breakpoints with perf_event_open (PERF_TYPE_BREAKPOINT, sigtrap=1: a SIGTRAP in the thread that touched the
     address, si_code TRAP_PERF), allowed on our own threads at the default perf_event_paranoid (2).
   Frames are written as <module>+<offset from its load base>: claysong and longshot_vk.so,
   offsets as in their linker maps (position-independent, based at 0). */
#include "../hos.h"
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <link.h>
#include <pthread.h>
#include <linux/hw_breakpoint.h>
#include <linux/perf_event.h>
#include <sched.h>
#include <setjmp.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/syscall.h>
#include <time.h>
#include <ucontext.h>
#include <unistd.h>
#include <unwind.h>
#include <windows.h>
#ifdef __aarch64__
#define UC_PC(u) ((uintptr_t)(u)->uc_mcontext.pc)
#else
#define UC_PC(u) ((uintptr_t)(u)->uc_mcontext.gregs[REG_RIP])
#endif
#ifndef TRAP_PERF   /* (the kernel's since 5.13; glibc names it from 2.36) */
#define TRAP_PERF 6
#endif

int hos_thread_handles(HANDLE *out, const char **names, int max);   /* hos_thread.c */
void hos_prof_start(void);

/* ---- the process's threads: id, CPU time, name (the guest thread's, else the thread's own: SetThreadDescription) ---- */
typedef struct { int tid; uint64_t cpu_ns; char name[64]; int guest; } Task;

static uint64_t task_cpu_ns(int tid) {
    char p[64];
    unsigned long long ns = 0, ut = 0, st = 0;
    snprintf(p, sizeof p, "/proc/self/task/%d/schedstat", tid);
    FILE *f = fopen(p, "r");
    if (f) {
        const int got = fscanf(f, "%llu", &ns);
        fclose(f);
        if (got == 1) return ns;
    }
    snprintf(p, sizeof p, "/proc/self/task/%d/stat", tid);
    f = fopen(p, "r");
    if (!f) return 0;
    char line[1024];
    const char *s = fgets(line, sizeof line, f) ? strrchr(line, ')') : NULL;
    fclose(f);
    /* (after "(comm)": state is field 3, utime 14, stime 15) */
    if (!s || sscanf(s + 1, " %*c %*d %*d %*d %*d %*d %*u %*u %*u %*u %*u %llu %llu", &ut, &st) != 2) return 0;
    return (ut + st) * (1000000000ull / (unsigned long long)sysconf(_SC_CLK_TCK));
}
static void task_comm(int tid, char *out, size_t cap) {
    char p[64];
    snprintf(p, sizeof p, "/proc/self/task/%d/comm", tid);
    out[0] = 0;
    FILE *f = fopen(p, "r");
    if (!f) return;
    if (fgets(out, (int)cap, f)) out[strcspn(out, "\n")] = 0;
    fclose(f);
}
static int tasks(Task *out, int max) {
    static HANDLE gh[1024];
    static const char *gn[1024];
    const int ng = hos_thread_handles(gh, gn, 1024);
    static int gtid[1024];
    for (int i = 0; i < ng; i++) gtid[i] = (int)GetThreadId(gh[i]);
    int n = 0;
    DIR *d = opendir("/proc/self/task");
    if (!d) return 0;
    for (struct dirent *e; (e = readdir(d)) && n < max;) {
        const int tid = atoi(e->d_name);
        if (tid <= 0) continue;
        Task *t = &out[n++];
        t->tid = tid;
        t->cpu_ns = task_cpu_ns(tid);
        t->guest = 0;
        t->name[0] = 0;
        for (int i = 0; i < ng; i++)
            if (gtid[i] == tid) { snprintf(t->name, sizeof t->name, "%s", gn[i]); t->guest = 1; break; }
        if (!t->name[0]) task_comm(tid, t->name, sizeof t->name);
        if (!t->name[0]) snprintf(t->name, sizeof t->name, "tid %d", tid);
    }
    closedir(d);
    return n;
}

/* HOS_PROFILE_EVERY=<seconds>: every interval, the busiest threads and their share of a core */
static DWORD WINAPI prof_thread(void *p) {
    const DWORD ms = (DWORD)(uintptr_t)p * 1000;
    enum { MAXT = 512 };
    static int ids[MAXT];
    static uint64_t was[MAXT];
    int nwas = 0;
    for (;;) {
        Sleep(ms);
        static Task cur[MAXT];
        static uint64_t delta[MAXT];
        const int n = tasks(cur, MAXT);
        for (int i = 0; i < n; i++) {
            delta[i] = cur[i].cpu_ns;
            for (int k = 0; k < nwas; k++)
                if (ids[k] == cur[i].tid) { delta[i] = cur[i].cpu_ns - was[k]; break; }
        }
        for (int i = 0; i < n; i++) ids[i] = cur[i].tid, was[i] = cur[i].cpu_ns;
        nwas = n;
        for (int i = 0; i < n; i++)   /* (busiest first) */
            for (int j = i + 1; j < n; j++)
                if (delta[j] > delta[i]) {
                    Task t = cur[i]; cur[i] = cur[j]; cur[j] = t;
                    const uint64_t d = delta[i]; delta[i] = delta[j]; delta[j] = d;
                }
        char line[1024];
        int len = snprintf(line, sizeof line, "prof: busiest threads (%% of a core):");
        uint64_t total = 0;
        for (int i = 0; i < n; i++) total += delta[i];
        for (int i = 0; i < n && i < 10 && len < (int)sizeof line - 80; i++)
            len += snprintf(line + len, sizeof line - len, " %s %.0f,", cur[i].name, delta[i] / (ms * 10000.0));
        snprintf(line + len, sizeof line - len, " all %.0f", total / (ms * 10000.0));
        hos_log("%s", line);
    }
    return 0;
}

/* HOS_THREAD_TIMES=<seconds>: every interval, the threads that used over 5% of a core */
static DWORD WINAPI thread_times_thread(void *p) {
    const DWORD ms = (DWORD)(uintptr_t)p * 1000;
    enum { MAXT = 512 };
    static struct { int tid; uint64_t cpu; } last[MAXT];
    int nlast = 0;
    for (;;) {
        Sleep(ms);
        static Task now[MAXT];
        const int n = tasks(now, MAXT);
        char line[4096];
        int len = snprintf(line, sizeof line, "threads in %u s:", (unsigned)(ms / 1000));
        for (int i = 0; i < n; i++) {
            uint64_t before = 0;
            int seen = 0;
            for (int k = 0; k < nlast; k++)
                if (last[k].tid == now[i].tid) before = last[k].cpu, seen = 1;
            const double pct = seen ? (double)(now[i].cpu_ns - before) / (ms * 1e6) * 100.0 : 0;
            if (pct >= 5.0 && len < (int)sizeof line - 96) len += snprintf(line + len, sizeof line - len, " %s %.0f%%;", now[i].name, pct);
        }
        for (int i = 0; i < n; i++) last[i].tid = now[i].tid, last[i].cpu = now[i].cpu_ns;
        nlast = n;
        hos_log("prof: %s", line);
    }
    return 0;
}

/* ---- one thread's stack, taken inside it ---- */
#define SAMPLE_SIG (SIGRTMIN + 3)
enum { DEPTH = 48 };
static volatile int sample_tid;
static volatile int sample_done;
static uintptr_t sample_pcs[DEPTH];
static int sample_n;

typedef struct { uintptr_t *pcs; int n, max; uintptr_t rip; int found; } Walk;
static _Unwind_Reason_Code walk_step(struct _Unwind_Context *uc, void *p) {
    Walk *w = (Walk *)p;
    int before = 0;
    const uintptr_t ip = (uintptr_t)_Unwind_GetIPInfo(uc, &before);
    if (!w->found) {   /* (the handler's frames and the signal's trampoline, up to the interrupted frame: frame 0) */
        if (ip == w->rip) w->found = 1;
        return _URC_NO_REASON;
    }
    if (w->n >= w->max || !ip) return _URC_END_OF_STACK;
    w->pcs[w->n++] = ip;   /* (return addresses, as the Windows sampler writes them) */
    return _URC_NO_REASON;
}
/* A walk from a signal starts at whatever instruction the thread was stopped on, and the unwinder trusts the unwind data
   it finds there: in code whose data does not hold at every instruction (a driver's, mesa's libvulkan_radeon among them,
   or a function's prologue) it can compute a frame from a bad register and read through it. On the lab's RX 580 that
   read 0xc in _Unwind_Backtrace on mkw_vk recorder, and 0 inside libgcc's unwinder on BaseProcExecutor5, and each took
   the game down mid-profile. So a fault in a walk jumps back to the handler that started it (walk_fault, first of the
   vectored handlers), and the sample keeps the frames found before it: the interrupted rip at least */
static __thread sigjmp_buf *walk_escape;   /* (set only while this thread's on_sample walks) */
static volatile int walk_faults;
static LONG walk_fault(EXCEPTION_POINTERS *ep) {
    sigjmp_buf *b = walk_escape;
    if (!b || ep->ExceptionRecord->ExceptionCode != EXCEPTION_ACCESS_VIOLATION) return EXCEPTION_CONTINUE_SEARCH;
    walk_escape = NULL;
    siglongjmp(*b, 1);   /* (the signal mask as on_sample had it: SAMPLE_SIG's own blocking ends as on_sample returns) */
}
#ifdef __aarch64__
/* (aarch64) a return address without its pointer-auth bits: xpaclri (hint #7, a nop on a core without PAuth). Never
   authenticated: on a core with FEAT_FPAC a failed check traps, and a thread stopped mid-prologue, mid-epilogue or in code
   without CFI hands the unwinder a modifier that does not match. That is what took the test phone down mid-profile: autia1716
   in libunwind's stepWithDwarf, from this handler, on ModuleSystemWorker5 */
static inline uintptr_t strip_pac(uintptr_t a) {
    uintptr_t r;
    __asm__("mov x30, %1\n\thint #7\n\tmov %0, x30" : "=r"(r) : "r"(a) : "x30");
    return r;
}
/* the frame-record chain from (pc, lr, fp, sp), leaf first, into pcs: no unwind tables, no locks, nothing but loads of
   16-byte records {next fp, return address}, each one inside [sp, sp + STACK_SPAN), 16-aligned and above the one before.
   A load that faults anyway (a wild fp in that span) is walk_fault's. lr is frame 1 when it is not the first record's
   return address and is not near pc: a leaf (no record of its own) or a prologue/epilogue (its record not made yet or
   taken down) still has its caller only in lr.
   ponytail: "near pc" is 4 KiB, a non-leaf function's own lr (left by its last call) taken as its caller when the
   function is larger, a leaf right next to its caller losing it; decode the bl at lr-4 if that matters */
enum { STACK_SPAN = 4 << 20 };
static int fp_walk(uintptr_t pc, uintptr_t lr, uintptr_t fp, uintptr_t sp, uintptr_t *pcs, int max) {
    int n = 0;
    pcs[n++] = strip_pac(pc);
    lr = strip_pac(lr);
    const uintptr_t hi = sp + STACK_SPAN;
    const uintptr_t *rec = fp >= sp && fp < hi - 16 && !(fp & 15) ? (const uintptr_t *)fp : NULL;
    const uintptr_t ra = rec ? strip_pac(rec[1]) : 0;
    if (lr && lr != ra && n < max && (lr > pcs[0] ? lr - pcs[0] : pcs[0] - lr) >= 4096) pcs[n++] = lr;
    while (rec && n < max) {
        const uintptr_t next = rec[0], r = strip_pac(rec[1]);
        if (!r) break;
        pcs[n++] = r;
        if (next <= (uintptr_t)rec || next >= hi - 16 || (next & 15)) break;
        rec = (const uintptr_t *)next;
    }
    return n;
}
#endif
/* the interrupted thread's frames, leaf first, into pcs (its pc, then the return addresses), from inside its handler */
static int walk_here(const ucontext_t *u, uintptr_t *pcs, int max) {
    const uintptr_t rip = UC_PC(u);
#ifdef __aarch64__
    /* (the frame records, never the DWARF unwinder in here: see strip_pac. A fault: the pc alone) */
    volatile int n = 1;
    pcs[0] = rip;
    sigjmp_buf escape;
    if (!sigsetjmp(escape, 1)) {
        walk_escape = &escape;
        n = fp_walk(rip, (uintptr_t)u->uc_mcontext.regs[30], (uintptr_t)u->uc_mcontext.regs[29], (uintptr_t)u->uc_mcontext.sp,
                    pcs, max);
    } else {
        __atomic_add_fetch(&walk_faults, 1, __ATOMIC_RELAXED);
    }
    walk_escape = NULL;
    return n;
#else
    volatile Walk w = {pcs + 1, 0, max - 1, rip, 0};   /* (volatile: read after a siglongjmp) */
    pcs[0] = rip;
    sigjmp_buf escape;
    if (!sigsetjmp(escape, 1)) {
        walk_escape = &escape;
        _Unwind_Backtrace(walk_step, (void *)&w);
    } else {
        __atomic_add_fetch(&walk_faults, 1, __ATOMIC_RELAXED);
    }
    walk_escape = NULL;
    return 1 + w.n;
#endif
}
/* (the all-thread samplers' slots: a thread each; the sampler asks all of them at once and each thread's handler fills its
   own. state: 0 nothing asked, 1 asked, 2 the handler walking, 3 done. Up to two samplers: HOS_SAMPLE_ALL's and the slow
   frames' ring) */
enum { SLOT_DEPTH = 16, MAX_SLOTS = 128 };
typedef struct { volatile int tid, state, n; uintptr_t pcs[SLOT_DEPTH]; } Slot;
static Slot *volatile slot_sets[2];
static volatile int slot_counts[2];
static void on_sample(int sig, siginfo_t *si, void *uctx) {
    (void)sig, (void)si;
    const int saved = errno;
    const int me = (int)syscall(SYS_gettid);
    if (me == sample_tid) {
        sample_n = walk_here((const ucontext_t *)uctx, sample_pcs, DEPTH);
        __atomic_store_n(&sample_done, 1, __ATOMIC_RELEASE);
    }
    for (int k = 0; k < 2; k++) {
        Slot *set = __atomic_load_n(&slot_sets[k], __ATOMIC_ACQUIRE);
        const int n = __atomic_load_n(&slot_counts[k], __ATOMIC_ACQUIRE);
        for (int i = 0; set && i < n; i++) {
            int asked = 1;
            if (set[i].tid != me || !__atomic_compare_exchange_n(&set[i].state, &asked, 2, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED))
                continue;
            set[i].n = walk_here((const ucontext_t *)uctx, set[i].pcs, SLOT_DEPTH);
            __atomic_store_n(&set[i].state, 3, __ATOMIC_RELEASE);
        }
    }
    errno = saved;
}
static void sampling_setup(void) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_sample;
    sa.sa_flags = SA_SIGINFO | SA_RESTART | SA_ONSTACK;
    sigemptyset(&sa.sa_mask);
    sigaction(SAMPLE_SIG, &sa, NULL);
    AddVectoredExceptionHandler(1, walk_fault);   /* (ahead of the game's: a walk's fault is never the guest's) */
    Walk w = {sample_pcs, 0, 1, 0, 1};
    _Unwind_Backtrace(walk_step, &w);   /* (the unwinder's first use loads and sets up: not in a handler) */
}
/* once, and every sampler waits for it: HOS_SAMPLE's and HOS_SAMPLE_ALL's threads can start together, and neither may
   sample before walk_fault is registered */
static void sampling_init(void) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, sampling_setup);
}
static void tell_faults(void) {
    static int told;
    const int faults = __atomic_load_n(&walk_faults, __ATOMIC_RELAXED);
    if (faults > told) {
        if (!told) hos_log("prof: a stack walk faulted (unwind data that does not hold there): its sample cut short, the run goes on");
        told = faults;
    }
}
/* the thread's frames, leaf first, into pcs; 0 when it did not answer within 50 ms or has ended */
static int sample_one(int tid, uintptr_t *pcs, int max) {
    __atomic_store_n(&sample_done, 0, __ATOMIC_RELAXED);
    __atomic_store_n(&sample_tid, tid, __ATOMIC_RELEASE);
    if (syscall(SYS_tgkill, getpid(), tid, SAMPLE_SIG)) { sample_tid = 0; return -1; }
    const int64_t until = hos_now_ns() + 50000000;
    while (!__atomic_load_n(&sample_done, __ATOMIC_ACQUIRE)) {
        if (hos_now_ns() > until) { __atomic_store_n(&sample_tid, 0, __ATOMIC_RELEASE); return 0; }
        sched_yield();
    }
    sample_tid = 0;
    tell_faults();
    const int n = sample_n < max ? sample_n : max;
    memcpy(pcs, sample_pcs, sizeof *pcs * (size_t)n);
    return n;
}

/* a code address as module + offset: the module's file name and load base (dladdr's dli_fbase: the start of its first
   PT_LOAD). From a table of the loaded objects' address ranges, taken with dl_iterate_phdr (again on a miss, at most once a
   second), not dladdr: dladdr also looks for the nearest symbol, a scan of the module's every symbol (bionic and glibc),
   and libclaysong.so's 307k dynsyms made that about 1 ms a frame: a 95-thread sweep of HOS_SAMPLE_ALL took ~200 ms */
typedef struct { uintptr_t base; char name[64]; } Module;
static Module mods[64];
static int nmods;
typedef struct { uintptr_t lo, hi; char name[64]; } Range;
enum { MAX_RANGES = 2048 };
static Range ranges[MAX_RANGES];
static int nranges;
static pthread_mutex_t mods_lock = PTHREAD_MUTEX_INITIALIZER;   /* (the samplers and HOS_WATCH's thread share mods) */
static int add_range(struct dl_phdr_info *info, size_t size, void *p) {
    (void)size, (void)p;
    uintptr_t lo = UINTPTR_MAX, hi = 0;
    for (int i = 0; i < info->dlpi_phnum; i++) {
        const ElfW(Phdr) *ph = &info->dlpi_phdr[i];
        if (ph->p_type != PT_LOAD) continue;
        if (ph->p_vaddr < lo) lo = ph->p_vaddr;
        if (ph->p_vaddr + ph->p_memsz > hi) hi = ph->p_vaddr + ph->p_memsz;
    }
    if (hi <= lo || nranges >= MAX_RANGES) return 0;
    Range *r = &ranges[nranges++];
    r->lo = info->dlpi_addr + (lo & ~(uintptr_t)4095);
    r->hi = info->dlpi_addr + hi;
    const char *n = info->dlpi_name;
    char exe[256];
    if (!n || !n[0]) {   /* (the main program: dladdr names it as argv[0]) */
        const ssize_t got = readlink("/proc/self/exe", exe, sizeof exe - 1);
        n = got > 0 ? (exe[got] = 0, exe) : "claysong";
    }
    const char *b = strrchr(n, '/');
    snprintf(r->name, sizeof r->name, "%s", b ? b + 1 : n);
    return 0;
}
static int range_cmp(const void *a, const void *b) {
    const uintptr_t x = ((const Range *)a)->lo, y = ((const Range *)b)->lo;
    return x < y ? -1 : x > y;
}
static const Range *range_of(uintptr_t pc) {
    int lo = 0, hi = nranges - 1;
    while (lo <= hi) {
        const int m = (lo + hi) / 2;
        if (pc < ranges[m].lo) hi = m - 1;
        else if (pc >= ranges[m].hi) lo = m + 1;
        else return &ranges[m];
    }
    return NULL;
}
static int module_of(uintptr_t pc, uintptr_t *base) {
    static int64_t listed_ns;
    pthread_mutex_lock(&mods_lock);
    const Range *r = range_of(pc);
    if (!r && (!listed_ns || hos_now_ns() - listed_ns > 1000000000LL)) {   /* (a module loaded since, or JIT code: once a second) */
        nranges = 0;
        dl_iterate_phdr(add_range, NULL);
        qsort(ranges, (size_t)nranges, sizeof *ranges, range_cmp);
        listed_ns = hos_now_ns();
        r = range_of(pc);
    }
    int mi = -1;
    *base = r ? r->lo : 0;
    for (int i = 0; r && i < nmods; i++)
        if (mods[i].base == r->lo) { mi = i; break; }
    if (r && mi < 0 && nmods < 64) {
        mods[nmods].base = r->lo;
        snprintf(mods[nmods].name, sizeof mods[nmods].name, "%s", r->name);
        mi = nmods++;
    }
    pthread_mutex_unlock(&mods_lock);
    return mi;
}
static uintptr_t exe_base(void) {
    uintptr_t base = 0;
    module_of((uintptr_t)&hos_prof_start, &base);
    return base;
}

/* HOS_SAMPLE=<thread name> (with HOS_PROFILE_EVERY=<seconds>): that thread sampled every millisecond; every interval its
   most frequent places, as module+offset of the leaf and of the first frame in the runtime under it. HOS_SAMPLE_FILE:
   every sample's whole stack too, a line of frames leaf first (scripts/perf.py stacks) */
static DWORD WINAPI sample_thread(void *p) {
    const char *want = (const char *)p;
    const DWORD ms = (DWORD)atoi(getenv("HOS_PROFILE_EVERY")) * 1000;
    sampling_init();
    int tid = 0;
    while (!tid) {   /* (the renderer's threads start late) */
        Sleep(1000);
        static Task all[512];
        const int n = tasks(all, 512);
        for (int i = 0; i < n && !tid; i++)
            if (strstr(all[i].name, want)) tid = all[i].tid;
    }
    hos_log("prof: sampling thread \"%s\"", want);
    const uintptr_t exe = exe_base();
    enum { SLOTS = 4096 };
    static struct { uint64_t key; uint32_t n; } leaf[SLOTS], ours[SLOTS];
    uint32_t total = 0;
    DWORD last = GetTickCount();
    FILE *stacks = getenv("HOS_SAMPLE_FILE") ? fopen(getenv("HOS_SAMPLE_FILE"), "w") : NULL;
    for (;;) {
        Sleep(1);
        uintptr_t pcs[DEPTH];
        const int n = sample_one(tid, pcs, DEPTH);
        if (n < 0) return 0;   /* (the thread ended) */
        uint64_t keys[2] = {0, 0};
        char stack_line[1024];
        int stack_len = 0;
        for (int depth = 0; depth < n; depth++) {
            uintptr_t base;
            const int mi = module_of(pcs[depth], &base);
            const uint64_t key = (uint64_t)(mi < 0 ? 63 : mi) << 56 | (pcs[depth] - base);
            if (stacks && stack_len < (int)sizeof stack_line - 96)
                stack_len += snprintf(stack_line + stack_len, sizeof stack_line - stack_len, "%s%s+%llx", depth ? ";" : "",
                                      mi < 0 ? "?" : mods[mi].name, (unsigned long long)(pcs[depth] - base));
            if (depth == 0) keys[0] = key;
            if (base == exe && !keys[1]) keys[1] = key;
            if (base == exe && !stacks) break;
        }
        if (stacks && stack_len) fprintf(stacks, "%s\n", stack_line);
        if (n > 0) {
            total++;
            for (int t = 0; t < 2; t++) {
                if (!keys[t]) continue;
                typeof(leaf[0]) *tab = t ? ours : leaf;
                for (uint32_t s = (uint32_t)(keys[t] * 0x9E3779B97F4A7C15ull >> 52), k = 0; k < SLOTS; k++, s = (s + 1) % SLOTS) {
                    if (tab[s].key == keys[t]) { tab[s].n++; break; }
                    if (!tab[s].key) { tab[s].key = keys[t], tab[s].n = 1; break; }
                }
            }
        }
        if (GetTickCount() - last >= ms) {
            last = GetTickCount();
            for (int t = 0; t < 2; t++) {
                typeof(leaf[0]) *tab = t ? ours : leaf;
                char line[2048];
                int len = snprintf(line, sizeof line, "prof-sample %s (%u samples):", t ? "ours" : "leaf", total);
                for (int r = 0; r < 30 && len < (int)sizeof line - 64; r++) {
                    int best = -1;
                    for (int s = 0; s < SLOTS; s++) if (tab[s].n && (best < 0 || tab[s].n > tab[best].n)) best = s;
                    if (best < 0) break;
                    const int mi = (int)(tab[best].key >> 56);
                    len += snprintf(line + len, sizeof line - len, " %s+%llx %u,", mi < nmods ? mods[mi].name : "?",
                                    (unsigned long long)(tab[best].key & ((1ull << 56) - 1)), tab[best].n);
                    tab[best].n = 0;
                }
                hos_log("%s", line);
                memset(tab, 0, sizeof leaf);
            }
            total = 0;
            if (stacks) fflush(stacks);
        }
    }
    return 0;
}

/* HOS_SAMPLE_ALL=<path> (on its own: not HOS_PROFILE_EVERY): while <path>.go exists, every 2 ms every guest thread and the renderer's
   threads (names starting "mkw_vk") sampled: a line per thread, "<ms> <name>|<frames>", 16 frames at most (scripts/perf.py
   threads, hotlist). All of a sweep's threads are asked at once (SAMPLE_SIG to each, each fills its own slot), so a sweep
   takes about one thread's time, not the sum of all of them: one after another, 90 threads on a phone took 0.5 s a sweep.
   A thread that used no CPU since its last sample (/proc/self/task/<tid>/schedstat's run time unchanged) is not woken:
   its last stack is written again, it is still there. The file is flushed every second (a run that is killed keeps its
   samples). HOS_PROFILE_SECS=<secs> or <from>:<secs> (not the ring): samples only from <from> s after the first present
   (0 without from) for <secs> s, then the file is closed and the sampler ends */
static int64_t cpu_of(int fd) {   /* (schedstat's first field, ns on a CPU; -1: unknown) */
    char buf[64];
    const ssize_t got = fd < 0 ? -1 : pread(fd, buf, sizeof buf - 1, 0);
    if (got <= 0) return -1;
    buf[got] = 0;
    return strtoll(buf, NULL, 10);
}
extern volatile LONG64 hos_present_count __attribute__((weak));   /* (display_sdl.c, display_android.c; a build without one: none) */
static DWORD WINAPI sample_all_thread(void *p) {
    const char *path = (const char *)p;
    char go[MAX_PATH];
    snprintf(go, sizeof go, "%s.go", path);
    sampling_init();
    FILE *out = NULL;
    static Slot slot_mem[2][MAX_SLOTS];
    static char last_mem[2][MAX_SLOTS][1024];   /* (each thread's last line's frames: "" none) */
    int set = -1;
    for (int k = 0; k < 2 && set < 0; k++) {
        Slot *none = NULL;
        if (__atomic_compare_exchange_n(&slot_sets[k], &none, slot_mem[k], 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) set = k;
    }
    if (set < 0) return 0;   /* (a third sampler: none is started) */
    Slot *const slot = slot_mem[set];
    char (*const last)[1024] = last_mem[set];
    static char tn_mem[2][MAX_SLOTS][64];
    char (*const tn)[64] = tn_mem[set];
    int fd[MAX_SLOTS];
    int64_t cpu_at[MAX_SLOTS];
    /* (a thread that did not answer twice in a row (its signal blocked, or no CPU for it) is left out for 1 s: one wait of
       TIMEOUT_NS a sweep at most, not one for every sweep) */
    enum { TIMEOUT_NS = 5000000 };
    int missed[MAX_SLOTS];
    int64_t skip_until[MAX_SLOTS];
    /* (every 5 s in the log: sweeps, their sampler time, threads asked / answered / timed out, the longest wait, the writing) */
    struct { int sweeps; int64_t work_ns, wait_max_ns, write_ns, since; long asked, answered, timed_out; } st = {0};
    int nt = 0, told_nt = -1;
    int64_t t0 = 0, flushed_at = 0;
    const int self = (int)syscall(SYS_gettid);
    /* (with HOS_CHAIN: "# at <ns>" before each sample, when it was taken, and scripts/perf.py chain lays the samples on its
       exact path) */
    const int at = getenv("HOS_CHAIN") != NULL;
    /* (claysong) HOS_SLOW_FRAMES (host/slow_frames.c): sampled the whole run into its ring, the thread list taken again every
       5 s (threads come and go), nothing written here */
    const int ring = path == hos_slow_frames_path();
    double win_from = 0, win_secs = 0;
    const char *ps = ring ? NULL : getenv("HOS_PROFILE_SECS");
    if (ps && sscanf(ps, "%lf:%lf", &win_from, &win_secs) != 2) win_from = 0, win_secs = atof(ps);
    int64_t first_present_ns = 0;
    int64_t listed_at = 0;
    /* (above the game's threads, so a sweep is not held up behind them: apps may go down to -20 under Android's RLIMIT_NICE;
       not for the ring, which runs the whole game) */
    if (!ring && setpriority(PRIO_PROCESS, (id_t)self, -10)) hos_log("prof: the sampler's nice -10 refused (%s): left as it is", strerror(errno));
    for (;;) {
        if (!ring && access(go, F_OK)) {
            if (out) { fclose(out); out = NULL; hos_log("prof: all-thread sampling stopped"); }
            Sleep(200);
            continue;
        }
        int opened = 0;
        if (!ring && !out) {
            out = fopen(path, "a");
            if (!out) { Sleep(1000); continue; }
            opened = 1;
        }
        /* (the thread list taken again every 5 s, in both modes: threads come and go, and the profiling mode (HOS_PROFILE=1)
           starts sampling at the boot, before the game's and the renderer's threads are made) */
        if (opened || !listed_at || hos_now_ns() - listed_at > 5000000000LL) {
            static Task all_mem[2][512];
            Task *all = all_mem[set];
            const int n = tasks(all, 512);
            __atomic_store_n(&slot_counts[set], 0, __ATOMIC_RELEASE);   /* (no handler looks at the slots while they change) */
            for (int i = 0; i < nt; i++) if (fd[i] >= 0) close(fd[i]);
            nt = 0;
            for (int i = 0; i < n && nt < MAX_SLOTS; i++) {
                if (all[i].tid == self || (!all[i].guest && strncmp(all[i].name, "mkw_vk", 6))) continue;
                char st[64];
                snprintf(st, sizeof st, "/proc/self/task/%d/schedstat", all[i].tid);
                fd[nt] = open(st, O_RDONLY | O_CLOEXEC);
                cpu_at[nt] = -1;
                missed[nt] = 0;
                skip_until[nt] = 0;
                last[nt][0] = 0;
                slot[nt].tid = all[i].tid;
                slot[nt].state = 0;
                snprintf(tn[nt], sizeof tn[nt], "%s", all[i].name);
                for (char *q = tn[nt]; *q; q++) if (*q == ' ' || *q == '|') *q = '_';
                nt++;
            }
            __atomic_store_n(&slot_counts[set], nt, __ATOMIC_RELEASE);
            if (ring) {
                if (!listed_at) hos_log("prof: slow frames: %d threads sampled every %d ms, written for a slow frame to %s-<n>.txt", nt,
                                        hos_slow_frames_every_ms(), path);
            } else {
                if (opened) {
                    t0 = hos_now_ns();
                    fprintf(out, "# t0_ns %lld\n", (long long)t0);   /* (the clock of HOS_CHAIN's records: scripts/perf.py chain) */
                }
                if (nt != told_nt) hos_log("prof: all-thread sampling of %d threads into %s", nt, path), told_nt = nt;
            }
            listed_at = hos_now_ns();
        }
        Sleep(ring ? hos_slow_frames_every_ms() : 2);
        const int64_t sweep_ns = hos_now_ns();   /* (the ring's: one time a sweep) */
        if (win_secs > 0) {   /* (HOS_PROFILE_SECS: its window, from the first present) */
            if (!first_present_ns && (!&hos_present_count || hos_present_count > 0)) first_present_ns = sweep_ns;
            if (!first_present_ns || sweep_ns < first_present_ns + (int64_t)(win_from * 1e9)) continue;
            if (sweep_ns > first_present_ns + (int64_t)((win_from + win_secs) * 1e9)) {
                fclose(out);
                hos_log("prof: all-thread sampling done: HOS_PROFILE_SECS=%s (%s)", ps, path);
                __atomic_store_n(&slot_counts[set], 0, __ATOMIC_RELEASE);
                return 0;
            }
        }
        const long ms = (long)((sweep_ns - t0) / 1000000);
        /* (ask every thread that ran since its last sample at once; the others keep their last stack.
           ponytail: schedstat's run time of a thread on a CPU right now is as of its last tick (up to 4 ms old), so one that
           has run all along may be taken as still once and get its last stack again; perf_event per-thread clocks if it matters) */
        int asked = 0;
        char same[MAX_SLOTS];
        for (int i = 0; i < nt; i++) {
            const int64_t c = cpu_of(fd[i]);
            same[i] = c >= 0 && c == cpu_at[i] && last[i][0];
            if (same[i] || sweep_ns < skip_until[i]) continue;
            __atomic_store_n(&slot[i].state, 1, __ATOMIC_RELEASE);
            if (syscall(SYS_tgkill, getpid(), slot[i].tid, SAMPLE_SIG)) slot[i].state = 0;   /* (it ended) */
            else asked++;
        }
        const int64_t asked_ns = hos_now_ns(), until = asked_ns + TIMEOUT_NS;
        for (int left = asked; left;) {
            left = 0;
            for (int i = 0; i < nt; i++) {
                const int st = __atomic_load_n(&slot[i].state, __ATOMIC_ACQUIRE);
                left += st == 1 || st == 2;
            }
            if (!left) break;
            if (hos_now_ns() > until) {   /* (not answered in time: taken back; one already walking is waited for) */
                for (int i = 0; i < nt; i++) {
                    int one = 1;
                    if (__atomic_compare_exchange_n(&slot[i].state, &one, 0, 0, __ATOMIC_ACQ_REL, __ATOMIC_RELAXED)) {
                        st.timed_out++;
                        if (++missed[i] >= 2) missed[i] = 0, skip_until[i] = sweep_ns + 1000000000LL;
                    }
                    while (__atomic_load_n(&slot[i].state, __ATOMIC_ACQUIRE) == 2) sched_yield();
                }
                break;
            }
            sched_yield();
        }
        const int64_t answered_ns = hos_now_ns();
        if (answered_ns - asked_ns > st.wait_max_ns) st.wait_max_ns = answered_ns - asked_ns;
        st.asked += asked;
        tell_faults();
        for (int i = 0; i < nt; i++) {
            if (slot[i].state == 3) {   /* (a new stack) */
                int len = 0;
                for (int depth = 0; depth < slot[i].n && len < (int)sizeof last[i] - 96; depth++) {
                    uintptr_t base;
                    const int mi = module_of(slot[i].pcs[depth], &base);
                    len += snprintf(last[i] + len, sizeof last[i] - len, "%s%s+%llx", depth ? ";" : "", mi < 0 ? "?" : mods[mi].name,
                                    (unsigned long long)(slot[i].pcs[depth] - base));
                }
                slot[i].state = 0;
                missed[i] = 0;
                st.answered++;
                cpu_at[i] = cpu_of(fd[i]);   /* (after the handler's own run, so its wake-up is not taken as the thread's work) */
            } else if (!same[i]) {
                continue;   /* (asked and not answered, or ended: no sample) */
            }
            if (at && !ring) fprintf(out, "# at %lld\n", (long long)hos_now_ns());
            char line[1152];
            snprintf(line, sizeof line, "%ld %s|%s", ms, tn[i], last[i]);
            if (ring) hos_slow_sample(sweep_ns, strchr(line, ' ') + 1);
            else hos_sample_write(out, line);   /* (packed with HOS_SAMPLE_PACKED: host/profiling.c) */
        }
        if (ring) hos_slow_sweep_done();
        else if (sweep_ns - flushed_at > 1000000000LL) fflush(out), flushed_at = sweep_ns;
        const int64_t done_ns = hos_now_ns();
        st.sweeps++;
        st.work_ns += done_ns - sweep_ns;
        st.write_ns += done_ns - answered_ns;
        if (!st.since) st.since = sweep_ns;
        if (!ring && done_ns - st.since >= 5000000000LL) {
            hos_log("prof: sweeps %d in %.1f s, mean %.2f ms (asked %ld, answered %ld, timed out %ld, max wait %.1f ms; write %.2f ms)",
                    st.sweeps, (done_ns - st.since) / 1e9, st.work_ns / 1e6 / st.sweeps, st.asked, st.answered, st.timed_out,
                    st.wait_max_ns / 1e6, st.write_ns / 1e6 / st.sweeps);
            memset(&st, 0, sizeof st);
        }
    }
    return 0;
}

/* HOS_WATCH=<file> (diagnostic): when <file> exists (up to 4 guest addresses in hex), data breakpoints on them on every
   guest thread: 4 s on reads and writes, then 4 s on writes; <file>.out gets, by address and the host place of the
   access, how many; then <file> is renamed <file>.done and the next one may come. */
static uint64_t watch_keys[8192];
static volatile LONG watch_counts[8192];
static volatile LONG watch_phase;
static struct sigaction watch_prev;
static void on_watch(int sig, siginfo_t *si, void *uctx) {
    if (si->si_code != TRAP_PERF) {   /* (a breakpoint of the game's or a debugger's: host/linux/win32.c's handlers) */
        if (watch_prev.sa_flags & SA_SIGINFO) watch_prev.sa_sigaction(sig, si, uctx);
        else if (watch_prev.sa_handler != SIG_DFL && watch_prev.sa_handler != SIG_IGN) watch_prev.sa_handler(sig);
        else { signal(sig, SIG_DFL); raise(sig); }
        return;
    }
    /* (si_perf_data, the event's sig_data: the watch's index. glibc's siginfo_t has no name for it: the kernel puts it
       after si_addr, at 24) */
    const unsigned long idx = *(const unsigned long *)((const char *)si + 24) & 3;
    const uint64_t rip = (uint64_t)UC_PC((const ucontext_t *)uctx);
    const uint64_t key = ((uint64_t)(watch_phase & 1) << 62) | ((uint64_t)idx << 58) | rip;
    for (uint32_t i = (uint32_t)((key >> 2) * 2654435761u) & 8191, n = 0; n < 8192; n++, i = (i + 1) & 8191) {
        uint64_t k = __atomic_load_n(&watch_keys[i], __ATOMIC_RELAXED);
        if (!k) {
            uint64_t expect = 0;
            if (__atomic_compare_exchange_n(&watch_keys[i], &expect, key, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) k = key;
            else k = expect;
        }
        if (k == key) { InterlockedIncrement(&watch_counts[i]); break; }
    }
}
enum { WATCH_FDS = 1024 * 4 };
static int watch_fd[WATCH_FDS];
static int nwatch_fd;
static void watch_arm(const uint64_t *addr, int n, int rw) {
    for (int i = 0; i < nwatch_fd; i++) close(watch_fd[i]);
    nwatch_fd = 0;
    if (!rw) return;
    static HANDLE gh[1024];
    static const char *gn[1024];
    const int ng = hos_thread_handles(gh, gn, 1024);
    int failed = 0, err = 0;
    for (int t = 0; t < ng; t++) {
        const int tid = (int)GetThreadId(gh[t]);
        if (!tid || tid == (int)GetCurrentThreadId()) continue;
        for (int k = 0; k < n && nwatch_fd < WATCH_FDS; k++) {
            struct perf_event_attr a;
            memset(&a, 0, sizeof a);
            a.type = PERF_TYPE_BREAKPOINT;
            a.size = sizeof a;
            a.bp_type = rw == 1 ? HW_BREAKPOINT_W : HW_BREAKPOINT_RW;
            a.bp_addr = (uint64_t)(uintptr_t)GP(addr[k]);
            a.bp_len = HW_BREAKPOINT_LEN_4;
            a.sample_period = 1;
            a.exclude_kernel = 1;
            a.exclude_hv = 1;
            a.sigtrap = 1;
            a.remove_on_exec = 1;
            a.sig_data = (uint64_t)k;
            const int fd = (int)syscall(SYS_perf_event_open, &a, tid, -1, -1, PERF_FLAG_FD_CLOEXEC);
            if (fd >= 0) watch_fd[nwatch_fd++] = fd;
            else failed++, err = errno;
        }
    }
    if (failed) hos_log("watch: %d breakpoints not set (perf_event_open: %s; /proc/sys/kernel/perf_event_paranoid)", failed, strerror(err));
}
static DWORD WINAPI watch_thread(void *p) {
    const char *path = (const char *)p;
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_watch;
    sa.sa_flags = SA_SIGINFO | SA_ONSTACK | SA_NODEFER;
    sigemptyset(&sa.sa_mask);
    for (;;) {
        Sleep(300);
        FILE *f = fopen(path, "r");
        if (!f) continue;
        uint64_t addr[4];
        int n = 0;
        unsigned long long v;
        while (n < 4 && fscanf(f, "%llx", &v) == 1) addr[n++] = v;
        fclose(f);
        struct sigaction cur;   /* (ours ahead of win32.c's, which it calls for every other SIGTRAP) */
        sigaction(SIGTRAP, NULL, &cur);
        if (cur.sa_sigaction != on_watch) sigaction(SIGTRAP, &sa, &watch_prev);
        memset(watch_keys, 0, sizeof watch_keys);
        memset((void *)watch_counts, 0, sizeof watch_counts);
        for (int k = 0; k < n; k++) hos_log("watch: %llx holds %08x", (unsigned long long)addr[k], *(uint32_t *)GP(addr[k]));
        for (int ph = 0; ph < 2; ph++) {
            watch_phase = ph;
            for (int t = 0; t < 4; t++) {   /* (threads that started since) */
                watch_arm(addr, n, ph ? 1 : 3);
                Sleep(1000);
            }
        }
        watch_arm(addr, 0, 0);
        char out[MAX_PATH], done[MAX_PATH];
        snprintf(out, sizeof out, "%s.out", path);
        snprintf(done, sizeof done, "%s.done", path);
        f = fopen(out, "a");
        if (f) {
            for (int i = 0; i < 8192; i++)
                if (watch_keys[i]) {
                    const uint64_t k = watch_keys[i], rip = k & ((1ULL << 58) - 1);
                    uintptr_t base;
                    const int mi = module_of((uintptr_t)rip, &base);
                    fprintf(f, "%llx %s %s+%llx %ld\n", (unsigned long long)addr[(k >> 58) & 3], k >> 62 & 1 ? "w" : "rw",
                            mi < 0 ? "?" : mods[mi].name, (unsigned long long)(rip - base), (long)watch_counts[i]);
                }
            fclose(f);
        }
        unlink(done);
        rename(path, done);
        hos_log("watch: done");
    }
    return 0;
}

void hos_prof_start(void) {
    const char *tt = getenv("HOS_THREAD_TIMES");
    if (tt && atoi(tt) > 0) CreateThread(NULL, 0, thread_times_thread, (void *)(uintptr_t)atoi(tt), 0, NULL);
    const char *e = getenv("HOS_PROFILE_EVERY");
    if (e && atoi(e) > 0) CreateThread(NULL, 0, prof_thread, (void *)(uintptr_t)atoi(e), 0, NULL);
    const char *s = getenv("HOS_SAMPLE");
    if (e && atoi(e) > 0 && s && *s) CreateThread(NULL, 0, sample_thread, (void *)s, 0, NULL);
    const char *all = getenv("HOS_SAMPLE_ALL");
    if (all && *all) CreateThread(NULL, 0, sample_all_thread, (void *)all, 0, NULL);
    const char *slow = hos_slow_frames_path();   /* (claysong: the slow-frame recorder, host/slow_frames.c) */
    if (slow) CreateThread(NULL, 0, sample_all_thread, (void *)slow, 0, NULL);
    const char *watch = getenv("HOS_WATCH");
    if (watch && *watch) CreateThread(NULL, 0, watch_thread, (void *)watch, 0, NULL);
    hos_profiling_start();   /* (claysong: HOS_PROFILE=1, the profiling mode: host/profiling.c) */
}
