"""The game's thread wrapper and core-cache addresses are named locations (game/sites/sites.toml thread.*), game-free.

host/hos_thread.c's CPU pinning matched the game's thread-wrapper entry and read its core cache's TLS key and that key's
owner at addresses of build e0f3ccfa written in the C. They are the named locations thread.wrapperEntry,
thread.coreTlsKey and thread.coreTlsOwner now, read through hos_locations_resolved. Checked here:

- the table gives each one, for e0f3ccfa, the address the C had, of the right kind, and game_core::locations lists it;
- no host or renderer C names those addresses any more, and hos_thread.c reads each by its name;
- the lookup, cut from the source and run: build e0f3ccfa's table gives the old addresses; a build that names none (or
  a table without thread.*) leaves them 0, and the wrapper's mask and the TLS key then match nothing (inert).

python -I -B tests/test_thread_locations.py [--cc cc]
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
from srccut import between   # noqa: E402

# (name, entry kind, its value in e0f3ccfa's entry, the address host/hos_thread.c had)
LOCATIONS = (
    ("thread.wrapperEntry", "fn", "f_834a2e50", 0x834a2e50),
    ("thread.coreTlsKey", "data", 0x84e9f7ac, 0x84e9f7ac),
    ("thread.coreTlsOwner", "data", 0x84e9f668, 0x84e9f668),
)


def check(cond, what):
    if not cond:
        raise SystemExit("FAIL: " + what)


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


def table():
    rows = {r["name"]: r for r in tomllib.loads(read("game/sites/sites.toml"))["location"]}
    rust = read("game/crates/game-core/src/locations.rs")
    for name, kind, value, old in LOCATIONS:
        check(name in rows, "sites.toml has no location " + name)
        check(rows[name]["builds"].get("e0f3ccfa") == {kind: value},
              "%s's e0f3ccfa entry is not { %s = %r }" % (name, kind, value))
        got = int(value[2:], 16) if kind == "fn" else value
        check(got == old, "%s resolves to %#x in e0f3ccfa, not the old %#x" % (name, got, old))
        check('%s = "%s",' % (name.replace(".", "_"), name) in rust, "game_core::locations does not list " + name)


def sources():
    files = [p for d in ("host", "gpu") for p in (ROOT / d).rglob("*") if p.suffix in (".c", ".h", ".cpp", ".hpp", ".inl")]
    for p in files:
        text = p.read_text(encoding="utf-8", errors="replace")
        for name, _, _, old in LOCATIONS:
            check(not re.search(r"0x0*%x\b" % old, text, re.I), "%s still names %s's address %#x" % (p.relative_to(ROOT), name, old))
    host = read("host/hos_thread.c")
    for name, *_ in LOCATIONS:
        check('"%s"' % name in host, "host/hos_thread.c does not read %s by its name" % name)


FIXTURE = r'''#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x); exit(1); } } while (0)
typedef struct { uint64_t entry, arg, guest_tt; } HosThread;
static uint8_t guest[0x200];
static void *hos_guest_range(uint64_t a, size_t n) { (void)n; return a >= 0x1000 && a - 0x1000 + n <= sizeof guest ? guest + (a - 0x1000) : NULL; }
static const char *const *table_names;
static const uint64_t *table_at;
const char *const *hos_locations_resolved(const uint64_t **at) { *at = table_at; return table_names; }
/*CUT*/
int main(int argc, char **argv) {
    (void)argv;
    if (argc > 1) {   /* (a build that names none: nothing resolves, nothing matches) */
        HosThread t = {0, 0x1000, 0};
        CHECK(!hos_thread_wrapper_mask(&t, NULL));
        CHECK(!thread_loc.ready && !thread_loc.wrapper_entry && !thread_loc.core_tls_key && !thread_loc.core_tls_owner);
        static const char *const other[] = {"camera.viewInputs", 0};
        static const uint64_t other_at[] = {0x84c9ede0ULL};
        table_names = other, table_at = other_at;
        CHECK(!hos_thread_wrapper_mask(&t, NULL));
        CHECK(thread_loc.ready && !thread_loc.wrapper_entry && !thread_loc.core_tls_key && !thread_loc.core_tls_owner);
        return 0;
    }
    static const char *const names[] = {"camera.viewInputs", "thread.coreTlsKey", "thread.coreTlsOwner", "thread.wrapperEntry", 0};
    static const uint64_t at[] = {0x84c9ede0ULL, 0x84e9f7acULL, 0x84e9f668ULL, 0x834a2e50ULL};
    table_names = names, table_at = at;
    HosThread t = {0x834a2e50ULL, 0x1000, 0x55};
    memcpy(guest + 0xb8, &t.guest_tt, 8);
    const uint32_t mask = 0xb;
    memcpy(guest + 0xb0, &mask, 4);
    uint32_t got = 0;
    CHECK(hos_thread_wrapper_mask(&t, &got) && got == 0xb);
    CHECK(thread_loc.wrapper_entry == 0x834a2e50ULL && thread_loc.core_tls_key == 0x84e9f7acULL &&
          thread_loc.core_tls_owner == 0x84e9f668ULL);
    t.entry = 0x834a2e54ULL;
    CHECK(!hos_thread_wrapper_mask(&t, NULL));
    return 0;
}
'''


def run(cc):
    host = read("host/hos_thread.c")
    cut = between(host, "static struct {\n    uint64_t wrapper_entry", "void hos_thread_boost(int level) {")
    check("0x8" not in cut, "the lookup or the wrapper's mask still has a guest address")
    with tempfile.TemporaryDirectory() as d:
        src, exe = os.path.join(d, "t.c"), os.path.join(d, "t")
        with open(src, "w", encoding="utf-8") as f:
            f.write(FIXTURE.replace("/*CUT*/", cut))
        r = subprocess.run([cc, "-std=c11", "-O1", "-Wall", "-Werror", "-Wno-unused-function", src, "-o", exe],
                           capture_output=True, text=True)
        check(r.returncode == 0, "the fixture does not compile:\n" + r.stderr)
        for args in ([], ["none"]):
            r = subprocess.run([exe, *args], capture_output=True, text=True)
            check(r.returncode == 0, "the fixture failed%s:\n%s" % (" (no thread.*)" if args else "", r.stderr))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cc", default=shutil.which("cc") or "cc")
    a = ap.parse_args()
    table()
    sources()
    run(a.cc)
    print("PASS test_thread_locations")


if __name__ == "__main__":
    main()
