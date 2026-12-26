"""The present's and the output preview's hook sites (game/sites/sites.toml present.*), game-free.

The game's present poll, its sleeps, the presentation thread's idle wait, the wait before the window's acquisition and the
window's making were HLE code that matched the guest's return address (x30) inside nvnEventGetValue, SleepThread,
ReceiveLightMessageQueue, WaitEvent and nvnWindowInitialize. Each is a site now, with a C callback of the host's
(host/nvn_native.c keeps their state; the poll's sleep is host/hos_thread.c's), installed by game_core::engine. Checked here:

- the sites are in the table where those return addresses were (the call before each), of the form that keeps what the
  HLE did, each with its engine callback, a host slot, and its install in game/crates/game-core/src/engine.rs;
- the framework's slot is the named location present.framework, not a literal in the host's C;
- no host or renderer C matches those return addresses any more, and the HOS_PRESENT_POLL experiment is gone;
- the callbacks' logic, cut from the source and run: the poll's answer (HOS_PRESENT_NOWAIT, else the renderer's
  render thread), the poll answered at once or the call made, and the marks the queue wait and the poll's sleep leave
  for the next receive or sleep of the same thread, taken once.

python -I -B tests/test_present_sites.py [--cc cc]
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

RUN_ALL_ARGS = ["--cc", "{cc}"]

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves this folder off the path)
from srccut import block   # noqa: E402
from sitecheck import engine_callback, site   # noqa: E402

# (name, function, form, offset, engine callback, the return address the HLE matched, whether the site is on the call
# itself (the call returns to its offset + 4) or on the instruction after it)
SITES = (
    ("present.eventPoll", "f_805902c0", "replace", 0x1dc, "hos_site_present_event_poll", 0x805904a0, True),
    ("present.eventPollLoop", "f_805902c0", "replace", 0x26c, "hos_site_present_event_poll", 0x80590530, True),
    ("present.pollSleep", "f_805902c0", "before", 0x25c, "hos_site_present_poll_sleep", 0x80590520, True),
    ("present.queueWait", "f_834a3060", "before", 0x20, "hos_site_present_queue_wait", 0x834a3084, True),
    ("present.preAcquire", "f_81207a50", "before", 0x1c, "hos_site_present_pre_acquire", 0x81207a6c, False),
    ("present.windowMade", "f_8114e4f0", "replace", 0x480, "hos_site_present_window_made", 0x8114e974, True),
)
FRAMEWORK = 0x84ea2de0   # (the framework's slot, in the build the table names)


def check(cond, what):
    if not cond:
        raise SystemExit("FAIL: " + what)


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


def table():
    engine = read("game/crates/game-core/src/engine.rs")
    for name, fn, at, offset, callback, ret, on_call in SITES:
        x = site(name, fn, at, offset)
        # (a replace site, and a `before` site on the call, are on the call, which returns to ret; a `before` site
        # after the call is where the HLE's return address was)
        here = int(fn[2:], 16) + offset
        check(on_call or at == "before", "%s: only a before site sits after its call" % name)
        check(here == (ret - 4 if on_call else ret), "%s is not at the call that returned to %#x" % (name, ret))
        check(engine_callback(x.ident) == callback, "%s's row does not name %s" % (name, callback))
        short = callback.removeprefix("hos_site_")
        check('site: "%s", handler: Handler::C(host_sys::sites::%s())' % (name, short) in engine,
              "game_core::engine does not install %s on %s" % (callback, name))
        check("%s => %s;" % (short, callback) in read("game/crates/host-sys/src/sites.rs"),
              "host-sys has no host_sys::sites::%s" % short)
        check("int %s(Ctx *c);" % callback in read("host/game_host.h"), "game_host.h does not declare " + callback)
    rows = tomllib.loads(read("game/sites/sites.toml"))["location"]
    framework = [r for r in rows if r["name"] == "present.framework"]
    check(len(framework) == 1 and framework[0]["builds"]["e0f3ccfa"] == {"data": FRAMEWORK},
          "the table's present.framework is not the framework's slot %#x" % FRAMEWORK)
    check('present_framework = "present.framework",' in read("game/crates/game-core/src/locations.rs"),
          "game_core::locations does not list present.framework")


def sources():
    files = [p for d in ("host", "gpu/vk", "gpu/render") for p in (ROOT / d).rglob("*")
             if p.suffix in (".c", ".h", ".cpp", ".inl")]
    for p in files:
        text = p.read_text(encoding="utf-8", errors="replace")
        rel = p.relative_to(ROOT)
        for *_, ret, _ in SITES:
            check(not re.search(r"0x0*%x\b" % ret, text, re.I), "%s still names the return address %#x" % (rel, ret))
        check(not re.search(r"0x0*%x\b" % FRAMEWORK, text, re.I), "%s still names the framework's slot %#x" % (rel, FRAMEWORK))
        check("HOS_PRESENT_POLL" not in text, "%s still has the HOS_PRESENT_POLL experiment" % rel)
    check("HOS_PRESENT_POLL" not in read("gpu/vk/switches.def"), "switches.def still lists HOS_PRESENT_POLL")
    native = read("host/nvn_native.c")
    check("detached_probe_capture" not in block(native, "NV(nvnWindowInitialize) {"),
          "nvnWindowInitialize still records the window's owner itself (present.windowMade does)")
    check("nvn_detached_pre_acquire" not in block(read("host/nn_os_sync.c"), "HLE(_ZN2nn2os9WaitEventEPNS0_9EventTypeE) {"),
          "WaitEvent still runs the preview's acquisition (present.preAcquire does)")


FIXTURE = r'''#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "claysong_env.h"
#ifdef _WIN32   /* (no unsetenv in Windows' C runtime: "NAME=" takes the variable away) */
#define unsetenv(name) _putenv(name "=")
#endif
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x); exit(1); } } while (0)
#define A64_NOESC
#define RET(v) (c->x[0] = (uint64_t)(v))
typedef struct { uint8_t render_thread; } LsRendererStatus;   /* (game/settings_caps.h's, the field the poll reads) */
typedef struct { uint64_t x[32]; } Ctx;
typedef struct HosThread HosThread;
static int option = -1, asked, called;
static uint64_t called_at;
static LsRendererStatus status_now;
/* (the renderer's status: option its render_thread, -1 no renderer yet) */
const LsRendererStatus *rx_status(void) {
    asked++;
    status_now.render_thread = (uint8_t)(option > 0 ? option : 0);
    return option >= 0 ? &status_now : NULL;
}
void hos_game_icall(Ctx *c, uint64_t target) { called++, called_at = target; c->x[0] = 7; }
static const char *name = "Presentation Thread";
static HosThread *hos_self(void) { return (HosThread *)&name; }
static const char *hos_thread_name(HosThread *t) { return *(const char **)t; }
static int detached_idle_enabled;
@@CUT@@
static Ctx at_poll(void) {
    Ctx c;
    memset(&c, 0, sizeof c);
    c.x[0] = 0x1000, c.x[8] = 0x2000;
    return c;
}
int main(void) {
    /* the poll's answer: the switch when set, else the renderer's, -1 while it has none */
    CHECK(nvn_present_nowait("1", 0) == 1 && nvn_present_nowait("0", 1) == 0 && nvn_present_nowait("off", 1) == 0);
    CHECK(nvn_present_nowait(NULL, -1) == -1 && nvn_present_nowait(NULL, 0) == 0 && nvn_present_nowait(NULL, 1) == 1);

    /* no renderer yet: the call made, and asked again at the next poll; then the render thread: answered 1 at once,
       kept, the call no longer made */
    Ctx c = at_poll();
    unsetenv("HOS_PRESENT_NOWAIT");
    CHECK(hos_site_present_event_poll(&c) == 0 && called == 1 && called_at == 0x2000 && c.x[0] == 7);
    c = at_poll();
    option = 1;
    CHECK(hos_site_present_event_poll(&c) == 0 && called == 1 && c.x[0] == 1 && asked == 2);
    option = 0;
    c = at_poll();
    CHECK(hos_site_present_event_poll(&c) == 0 && called == 1 && c.x[0] == 1 && asked == 2);

    /* the queue wait: marked only on the presentation thread while the preview watches, and taken once */
    Ctx q;
    memset(&q, 0, sizeof q);
    hos_site_present_queue_wait(&q);
    CHECK(!nvn_detached_take_present_wait());
    detached_idle_enabled = 1;
    hos_site_present_queue_wait(&q);
    CHECK(nvn_detached_take_present_wait() && !nvn_detached_take_present_wait());
    name = "Main Thread";
    hos_site_present_queue_wait(&q);
    CHECK(!nvn_detached_take_present_wait());
    puts("PASS: the present's sites answer the poll as the HLE did and mark the presentation thread's next wait");
    return 0;
}
'''

POLLED = r'''
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x); exit(1); } } while (0)
int main(void) {
    Ctx c;
    memset(&c, 0, sizeof c);
    c.x[0] = 0x1000;
    option = 1;
    hos_site_present_event_poll(&c);
    /* (the switch off, with the render thread: polled as the game does; the switch answers, the renderer is not asked) */
    CHECK(called == 1 && c.x[0] == 7 && asked == 0);
    puts("PASS: HOS_PRESENT_NOWAIT=0 keeps the poll");
    return 0;
}
'''


def run(cc):
    native = read("host/nvn_native.c")
    cut = "\n".join(block(native, m) for m in ("int nvn_present_nowait(", "int hos_site_present_event_poll("))
    start = native.index("static _Thread_local int detached_queue_wait_next;")
    queue = native[start:native.index("int nvn_detached_take_present_wait(void) {")] + \
        block(native, "int nvn_detached_take_present_wait(void) {")
    with tempfile.TemporaryDirectory(prefix="present-sites-") as tmp:
        for label, main, env in (("sites", FIXTURE.replace("@@CUT@@", cut + "\n" + queue), {}),
                                 ("polled", FIXTURE.split("static Ctx at_poll", 1)[0].replace("@@CUT@@", cut) + POLLED,
                                  {"HOS_PRESENT_NOWAIT": "0"})):
            src = Path(tmp) / (label + ".c")
            exe = Path(tmp) / label
            src.write_text(main, encoding="utf-8")
            subprocess.run([cc, "-std=gnu11", "-Wall", "-Werror", "-Wno-unused-function", "-Wno-unused-variable",
                            "-I", str(ROOT / "gpu" / "vk" / "compat"), str(src), "-o", str(exe)], check=True)
            subprocess.run([str(exe)], check=True, timeout=10, env={**os.environ, **env} if env else None)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default=os.environ.get("CC", "cc"))
    a = p.parse_args()
    table()
    sources()
    cc = shutil.which(a.cc)
    check(cc is not None, "no C compiler %r (pass --cc)" % a.cc)
    run(cc)
    print("PASS: the present's sites are in the table, installed, and no host C matches their return addresses")


if __name__ == "__main__":
    main()
