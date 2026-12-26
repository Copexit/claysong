"""Linux's thread sampler (host/posix/prof.c: HOS_SAMPLE, HOS_SAMPLE_ALL, so HOS_PROFILE=1 and HOS_SLOW_FRAMES) walks a
thread's stack from a signal sent to it, with libgcc's unwinder, from whatever instruction the thread was stopped on. Where
the unwind data does not hold there (a driver's code, a prologue), the unwinder reads through a bad frame: on an RX 580
(Mesa RADV) that faulted in _Unwind_Backtrace on mkw_vk recorder, and inside libgcc on BaseProcExecutor5, and took the game
down mid-profile, twice in one evening. A fault in a walk now goes back to the sample that started it (walk_fault), and the
run goes on.

This compiles prof.c's sampling code (from "one thread's stack, taken inside it" through sampling_init) into a program
with a thread spinning in a function whose unwind data names a bad frame, sets it up with sampling_init, samples the
thread 200 times the way sample_one does, and needs every sample back with the process alive. A fault goes to the vectored
handlers sampling_init registered, as host/posix/win32_posix.c's on_signal sends it, so a handler that is never registered
does not count. With the code as it was on main (no walk_fault), the first sample takes the process down: SIGSEGV. Linux and x86-64 only (the walk is Linux's, the bad frame is x86-64 assembly); skipped elsewhere.

python -I -B tests/test_prof_walk_fault.py [--cc cc]
"""
import argparse
import os
import platform
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

RUN_ALL_ARGS = ["--cc", "{cc}"]

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from srccut import between  # noqa: E402

# (what prof.c's piece needs from host/posix/windows.h and its includes, and nothing more)
PRELUDE = r"""
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/syscall.h>
#include <ucontext.h>
#include <unistd.h>
#include <unwind.h>
typedef int32_t LONG;
typedef struct { uint32_t ExceptionCode; void *ExceptionAddress; } EXCEPTION_RECORD;
typedef struct { EXCEPTION_RECORD *ExceptionRecord; void *ContextRecord; } EXCEPTION_POINTERS;
#define EXCEPTION_ACCESS_VIOLATION 0xC0000005u
#define EXCEPTION_CONTINUE_SEARCH 0
typedef LONG (*PVECTORED_EXCEPTION_HANDLER)(EXCEPTION_POINTERS *);
/* (as host/posix/win32_posix.c's: the handlers on_fault calls, first ones ahead) */
static PVECTORED_EXCEPTION_HANDLER handlers[16];
static int nhandlers;
void *AddVectoredExceptionHandler(unsigned first, PVECTORED_EXCEPTION_HANDLER h) {
    if (nhandlers < 16) {
        if (first) { memmove(&handlers[1], &handlers[0], sizeof handlers[0] * (size_t)nhandlers); handlers[0] = h; }
        else handlers[nhandlers] = h;
        nhandlers++;
    }
    return (void *)h;
}
"""

HARNESS = r"""
/* a function whose unwind data says its frame is at r12, which holds 0x10: an unwinder that trusts it reads near 0 */
__asm__(".text\n.globl bad_cfi\n.type bad_cfi,@function\nbad_cfi:\n.cfi_startproc\n"
        "mov $0x10, %r12\n.cfi_def_cfa %r12, 0\n1: pause\njmp 1b\n.cfi_endproc\n.size bad_cfi,.-bad_cfi\n");
void bad_cfi(void);
static int spinner;
static void *spin(void *p) { (void)p; __atomic_store_n(&spinner, (int)syscall(SYS_gettid), __ATOMIC_RELEASE); bad_cfi(); return 0; }
/* as host/posix/win32_posix.c's on_signal: the vectored handlers first, else the default */
static void on_fault(int sig, siginfo_t *si, void *uctx) {
    (void)uctx;
    EXCEPTION_RECORD rec = {EXCEPTION_ACCESS_VIOLATION, si->si_addr};
    EXCEPTION_POINTERS ep = {&rec, 0};
    for (int i = 0; i < nhandlers; i++)
        if (handlers[i](&ep) != EXCEPTION_CONTINUE_SEARCH) return;
    signal(sig, SIG_DFL);
}
int main(void) {
    struct sigaction sa;
    memset(&sa, 0, sizeof sa);
    sa.sa_sigaction = on_fault;
    sa.sa_flags = SA_SIGINFO | SA_NODEFER;
    sigaction(SIGSEGV, &sa, 0);
    sigaction(SIGBUS, &sa, 0);
    sampling_init();   /* (as sample_thread and sample_all_thread: the sample signal, the handlers, the unwinder) */
    pthread_t t;
    pthread_create(&t, 0, spin, 0);
    int tid;
    while (!(tid = __atomic_load_n(&spinner, __ATOMIC_ACQUIRE))) usleep(1000);
    usleep(20000);
    int got = 0;
    for (int i = 0; i < 200; i++) {   /* (as sample_one) */
        __atomic_store_n(&sample_done, 0, __ATOMIC_RELAXED);
        __atomic_store_n(&sample_tid, tid, __ATOMIC_RELEASE);
        syscall(SYS_tgkill, getpid(), tid, SAMPLE_SIG);
        while (!__atomic_load_n(&sample_done, __ATOMIC_ACQUIRE)) usleep(50);
        got += sample_n >= 1 && sample_pcs[0];
    }
    printf("samples %d\n", got);
    return got == 200 ? 0 : 1;
}
"""


def need(ok, what):
    if not ok:
        raise SystemExit("prof walk fault: " + what)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cc", default=os.environ.get("CC") or "cc")
    a = ap.parse_args()
    if sys.platform != "linux" or platform.machine() not in ("x86_64", "AMD64"):
        print("skip: the walk is Linux's, the bad frame x86-64's")
        return
    src = (ROOT / "host/posix/prof.c").read_text(encoding="utf-8")
    piece = between(src, "/* ---- one thread's stack, taken inside it ---- */",
                    "/* the thread's frames, leaf first, into pcs;")
    unit = PRELUDE + piece + HARNESS
    with tempfile.TemporaryDirectory() as tmp:
        f, exe = Path(tmp) / "walk.c", Path(tmp) / "walk"
        f.write_text(unit, encoding="utf-8")
        try:
            r = subprocess.run([*shlex.split(a.cc), "-std=gnu11", "-O1", "-pthread", "-Wall", "-Werror", str(f), "-o", str(exe)],
                               capture_output=True, text=True, timeout=120)
        except (OSError, subprocess.TimeoutExpired):
            print("skip: no %s" % a.cc)
            return
        need(r.returncode == 0, "prof.c's sampling code doesn't compile on its own:\n" + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
    need(r.returncode >= 0, "a walk through bad unwind data took the process down (signal %d), as on the RX 580"
         % -r.returncode)
    need(r.returncode == 0, "not every sample came back: " + r.stdout.strip())
    print("PASS: 200 walks through bad unwind data, each sample back and the process alive")


if __name__ == "__main__":
    main()
