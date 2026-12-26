"""The mods' budgets read a fine clock on Windows (host/hos_thread.c hos_thread_user_ns, hos_thread_cpu_ns).

GetThreadTimes counts in the scheduler's ticks (15.625 ms), so a 0.2 ms callback that ran across one read as 15.6 ms of
CPU: three of those in a minute stopped system/menu and mod-inspector. Builds the clock's own code as it is, as for
Windows, over a fake PC: a timestamp counter, a monotonic clock, the thread's cycle count (which stands still while the
thread is off its core) and a GetThreadTimes that steps by whole ticks. A second run has no usable cycle count (a system
that does not keep one): the clock is then the monotonic one, never the ticks.

python -I -B tests/test_thread_cpu_clock.py [--cc gcc]
"""
import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import between   # noqa: E402

RUN_ALL_ARGS = ["--cc", "{cc}"]

ROOT = Path(__file__).resolve().parents[1]

FIXTURE = r'''#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef _WIN32
#define _WIN32 1
#endif
typedef int BOOL;
typedef void *HANDLE;
typedef struct { uint32_t dwLowDateTime, dwHighDateTime; } FILETIME;

/* the fake PC: a 3 GHz counter, the monotonic clock and what this thread has run, all in ns */
#define TICK 15625000LL
static int64_t wall = 5000000000LL, ran = 0;
static int no_cycles;
static void run(int64_t ns) { wall += ns, ran += ns; }
static void preempted(int64_t ns) { wall += ns; }
int64_t hos_now_ns(void) { run(40); return wall; }
static uint64_t fake_tsc(void) { run(10); return (uint64_t)wall * 3; }
#define HOS_RDTSC() fake_tsc()
static HANDLE GetCurrentThread(void) { return 0; }
static BOOL QueryThreadCycleTime(HANDLE h, unsigned long long *cycles) {
    (void)h;
    run(30);
    if (no_cycles) return 0;
    *cycles = (unsigned long long)ran * 3;
    return 1;
}
static BOOL GetThreadTimes(HANDLE h, FILETIME *c, FILETIME *e, FILETIME *k, FILETIME *u) {
    (void)h;
    const uint64_t t = (uint64_t)(ran / TICK * TICK) / 100;
    memset(c, 0, sizeof *c), memset(e, 0, sizeof *e), memset(k, 0, sizeof *k);
    u->dwLowDateTime = (uint32_t)t, u->dwHighDateTime = (uint32_t)(t >> 32);
    return 1;
}
static void hos_log(const char *fmt, ...) { (void)fmt; }
/* (the calibration thread the clock starts at load: none here, so the first read measures, as the test's first read asks) */
typedef unsigned long DWORD;
#define WINAPI
static HANDLE CreateThread(void *a, size_t s, DWORD (*f)(void *), void *p, DWORD fl, DWORD *id) {
    (void)a, (void)s, (void)f, (void)p, (void)fl, (void)id;
    return 0;
}
static BOOL CloseHandle(HANDLE h) { (void)h; return 1; }

/* ---- host/hos_thread.c's own ---- */
@CLOCK@
/* ---- */

static int failed;
/* what the clock says passed over `ns` of this thread's work with `off` ns off its core in the middle */
static void check(const char *what, int64_t ns, int64_t off, int64_t low, int64_t high) {
    const int64_t u0 = hos_thread_user_ns();
    run(ns / 2), preempted(off), run(ns - ns / 2);
    const int64_t d = hos_thread_user_ns() - u0;
    if (d < low || d > high) {
        fprintf(stderr, "FAIL: %s: %lld ns read, expected %lld to %lld\n", what, (long long)d, (long long)low,
                (long long)high);
        failed = 1;
    }
}
/* the thread's work moved to `before` ns short of a scheduler tick */
static void near_tick(int64_t before) { run((ran / TICK + 2) * TICK - before - ran); }

int main(int argc, char **argv) {
    no_cycles = argc > 1;
    (void)argv;
    (void)hos_thread_user_ns();   /* (the first read may measure the counter) */
    near_tick(100000);
    check("a 0.2 ms callback across a scheduler tick", 200000, 0, 195000, 205000);
    int wrong = 0;
    int64_t sum = 0;
    for (int i = 0; i < 1000; i++) {
        const int64_t t0 = hos_thread_user_ns();
        run(200000);
        const int64_t d = hos_thread_user_ns() - t0;
        wrong += d < 195000 || d > 205000;
        sum += d;
    }
    if (wrong || sum < 199000000 || sum > 201000000) {
        fprintf(stderr, "FAIL: %d of 1000 callbacks of 0.2 ms read wrong, %lld ns in all\n", wrong, (long long)sum);
        failed = 1;
    }
    near_tick(12000000);
    check("an 8 ms callback between two ticks", 8000000, 0, 7990000, 8010000);
    if (!no_cycles) check("0.2 ms preempted for 20 ms", 200000, 20000000, 195000, 205000);
    /* (the kernel's time is not told apart from the user's: what the runtime shows as it, the difference, stays small) */
    near_tick(100000);
    const int64_t u0 = hos_thread_user_ns(), c0 = hos_thread_cpu_ns();
    run(200000);
    const int64_t kernel = (hos_thread_cpu_ns() - c0) - (hos_thread_user_ns() - u0);
    if (kernel < -5000 || kernel > 5000) {
        fprintf(stderr, "FAIL: %lld ns shown as the kernel's over 0.2 ms of work\n", (long long)kernel);
        failed = 1;
    }
    if (!failed) printf("PASS: %s\n", no_cycles ? "without a cycle count" : "from the thread's cycle count");
    return failed;
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default="gcc")
    a = p.parse_args()
    source = (ROOT / "host" / "hos_thread.c").read_text(encoding="utf-8")
    clock = between(source, "/* (game_host.h, the game side's time::thread_cpu_ns and time::major_faults",
                    "int64_t hos_thread_major_faults(void)")
    with tempfile.TemporaryDirectory(prefix="thread-cpu-clock-") as tmp:
        c = Path(tmp) / "fixture.c"
        exe = Path(tmp) / "fixture.exe"
        c.write_text(FIXTURE.replace("@CLOCK@", clock), encoding="utf-8")
        subprocess.run([a.cc, "-std=gnu11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", str(c), "-o", str(exe)],
                       check=True)
        failed = [mode for mode in ([], ["no-cycles"]) if subprocess.run([str(exe), *mode]).returncode]
    if failed:
        raise SystemExit("the Windows thread CPU clock is not fine enough for the mods' budgets")


if __name__ == "__main__":
    main()
