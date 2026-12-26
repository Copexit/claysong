"""HOS_WAKE_LAT's report (host/nn_os_sync.c wake_lat_note) prints each row's thread name. The row used to keep only a pointer
to the thread's name, which may be freed before the 5 s report (#2544). The function is cut from the source and compiled with
stand-ins; a thread's name is overwritten after its row is made, as a freed HosThread would be, and the report must still
print the name the thread had.

python -I -B tests/test_wake_lat_name.py [--cxx clang]
"""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "host" / "nn_os_sync.c"

HARNESS = r"""
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { int x; } SRWLOCK;
#define SRWLOCK_INIT {0}
static void AcquireSRWLockExclusive(SRWLOCK *l) { (void)l; }
static void ReleaseSRWLockExclusive(SRWLOCK *l) { (void)l; }
typedef struct { char name[48]; } HosThread;
static HosThread *current;
static int64_t now;
static HosThread *hos_self(void) { return current; }
static void hos_thread_name_copy(HosThread *t, char *out, size_t cap) { snprintf(out, cap, "%s", t->name); }
static int64_t hos_now_ns(void) { return now; }
static void hos_log(const char *fmt, ...) { (void)fmt; }
__NOTE__
int main(void) {
    HosThread a, b;
    strcpy(a.name, "alpha");
    strcpy(b.name, "beta");
    current = &a; now = 1000;
    for (int i = 0; i < 101; i++) wake_lat_note(2, 1000);
    /* (alpha's HosThread ends and its memory is reused: the name it kept now reads otherwise) */
    strcpy(a.name, "gone!");
    /* (beta reports; the 5 s window has passed, so the report prints every row) */
    current = &b; now = 1000 + 6000000000LL;
    report_printed_name[0] = 0;
    wake_lat_note(2, 1000);
    printf("%s\n", report_printed_name);
    return 0;
}
"""


def harness_for(source_text):
    sys.path.insert(0, str(ROOT / "tests"))
    from srccut import block
    cut = block(source_text, "static void wake_lat_note(")
    # (the report's print: the name hos_log receives is kept for the check)
    body = cut.replace("hos_log(", "hos_log_name(")
    prelude = r"""
#include <stdarg.h>
static char report_printed_name[64];
/* (the report's first argument after the format is the row's thread name, as it is printed) */
static void hos_log_name(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    const char *name = va_arg(ap, const char *);
    snprintf(report_printed_name, sizeof report_printed_name, "%s", name);
    va_end(ap);
}
"""
    return HARNESS.replace("__NOTE__", prelude + body)


def main():
    sys.path.insert(0, str(ROOT / "tests"))
    from compiler_command import compiler_command, parse_compiler
    ap = argparse.ArgumentParser()
    ap.add_argument("--cxx", default=None)
    args = ap.parse_args()
    cc = parse_compiler(args.cxx) if args.cxx else compiler_command("CC", "gcc", "clang", "cc")
    if not cc or not cc[0]:
        print("SKIP: no C compiler")
        return 0
    text = SOURCE.read_text(encoding="utf-8")
    work = Path(tempfile.mkdtemp(prefix="wake_lat_"))
    try:
        c = work / "wake.c"
        c.write_text(harness_for(text), encoding="utf-8")
        exe = work / "wake.exe"
        build = subprocess.run(cc + ["-std=c11", "-Wall", "-Werror=implicit-function-declaration", "-o", str(exe), str(c)],
                               capture_output=True, text=True)
        if build.returncode:
            print(build.stderr)
            return 1
        out = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60).stdout.strip()
        if out != "alpha":
            print(f"FAIL: the report printed {out!r}, expected 'alpha' (the thread's name when its row was made)")
            return 1
        print("PASS: the report prints the thread's name from when its row was made")
        return 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
