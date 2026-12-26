"""HOS_EVENT_WAKE_AFTER_UNLOCK (host/nn_os_sync.c event_signal): the wake sent after e->lk is let go loses no wake-up.
HOS_WAKE_CHECK_FIRST (host/hos_thread.c hos_cv_sleep_ready): a wake-up that finds nothing sleeps again without its core,
and no wake-up is lost (events and message queues; the fixture's mode is a mask of the two switches).

Cuts the real event_peek, event_signal, wait_until and event_wait out of host/nn_os_sync.c and the real Linux condition
variable out of host/posix/win32_posix.c into tests/event_wake_test.c, and stress-runs ping-pong, token (one waiter: wake one)
and broadcast (manual reset, six waiters: wake all), switch off and on. A lost wake-up hangs and the fixture's watchdog fails it.

--mutant also builds the protocol without the empty lk section (the wake with no lock at all) to show the harness can see a
lost wake-up: it should hang (reported, not asserted: the window is narrow).

Linux only. python -I -B tests/test_event_wake.py [--cc gcc] [--mutant]
"""
import argparse
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def block(text, head):
    at = text.find(head)
    if at < 0:
        raise SystemExit("FAIL: not found: " + head)
    depth, i = 0, text.index("{", at)
    for j in range(i, len(text)):
        depth += {"{": 1, "}": -1}.get(text[j], 0)
        if depth == 0:
            return text[at:j + 1]
    raise SystemExit("FAIL: unbalanced: " + head)


def pieces():
    win32 = (ROOT / "host/posix/win32_posix.c").read_text(encoding="utf-8")
    sync = (ROOT / "host/nn_os_sync.c").read_text(encoding="utf-8")
    thread = (ROOT / "host/hos_thread.c").read_text(encoding="utf-8")
    posix = [block(win32, h) for h in (
        "static long futex(", "static struct timespec rel_ms(", "static void cv_wake(",
        "void WakeConditionVariable(CONDITION_VARIABLE *cv)", "void WakeAllConditionVariable(CONDITION_VARIABLE *cv)",
        "static BOOL cv_wait(", "static void srw_unlock(", "static void srw_relock(",
        "BOOL SleepConditionVariableSRW(CONDITION_VARIABLE *cv, SRWLOCK *l, DWORD ms, ULONG flags) {")]
    ready = [block(thread, "void hos_cv_sleep_ready(void *cv, void *lk, const int *ready)")]   # (the first: vcores on)
    events = [block(sync, h) for h in (
        "static int event_peek(Obj *e)", "static void event_signal(Obj *e)",
        "static int wait_until(Obj *o, int64_t deadline)", "static int event_wait(Obj *e, int64_t timeout_ns, int try_only)",
        "static int queue_put(Obj *q, uint64_t v, int jam, int try_only)",
        "static int queue_get_impl(Obj *q, uint64_t *out, int take, int64_t timeout_ns, int observe_idle)")]
    return "\n".join(posix + ready + events) + "\n"


def mutate(src):
    """the switch's path with no lk at all: the signaller never orders itself after a waiter's registration"""
    sig = block(src, "static void event_signal(Obj *e)")
    new = sig.replace("        AcquireSRWLockExclusive(&e->lk);\n", "", 1)
    new = new.replace("            ReleaseSRWLockExclusive(&e->lk);\n            if (one)", "            if (one)", 1)
    if new == sig:
        raise SystemExit("FAIL: mutant: event_signal not as expected")
    return src.replace(sig, new)


def run(cc, folder, inc, name, cases, modes):
    (folder / "event_wake.inc").write_text(inc, encoding="utf-8")
    exe = folder / name
    subprocess.run([cc, "-std=gnu11", "-O2", "-pthread", "-Wall", "-Wextra", "-Wno-unused-function",
                    "-Wno-unused-parameter", "-I", str(folder), "-I", str(ROOT / "host/posix"),
                    str(ROOT / "tests/event_wake_test.c"), "-o", str(exe)], check=True)
    bad = []
    for case in cases:
        for mode in modes:
            r = subprocess.run([str(exe), case, str(mode)], capture_output=True, text=True, timeout=120)
            print("%s: %s" % (name, r.stdout.strip() or "%s mode %d: exit %d (hung or failed)" % (case, mode, r.returncode)))
            if r.returncode:
                bad.append((case, mode))
    return bad


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--cc", default="gcc")
    ap.add_argument("--mutant", action="store_true")
    args = ap.parse_args()
    if sys.platform != "linux":
        print("SKIP: Linux only")
        return
    cc = shutil.which(args.cc) or sys.exit("no C compiler %r" % args.cc)
    inc = pieces()
    with tempfile.TemporaryDirectory(prefix="event-wake-") as t:
        folder = Path(t)
        bad = run(cc, folder, inc, "real", ("pingpong", "token", "broadcast", "queue"), (0, 1, 2, 3))
        if bad:
            raise SystemExit("FAIL: %s" % bad)
        if args.mutant:
            caught = run(cc, folder, mutate(inc), "mutant", ("pingpong", "token"), (1,))
            print("mutant (no lock before the wake): %s" % ("lost wake-ups seen in %s" % caught if caught else "not caught"))
    print("PASS: no lost wake-up with the wake after the unlock or the wake check (ping-pong, token, broadcast, queue)")


if __name__ == "__main__":
    main()
