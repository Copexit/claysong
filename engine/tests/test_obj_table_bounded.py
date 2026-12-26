"""The sync objects' table (host/nn_os_sync.c insert_locked) stays bounded while the game makes and finalizes objects at
addresses it never used before, and still finds every live object.

The game makes and finalizes mutexes and events all the time, many of them in heap memory at a new address each time. A
finalized object is a tombstone in its slot until another address takes the slot. Each time half the slots were used,
live objects and tombstones alike, insert_locked made a table twice the size, and the old one stays allocated for the
lookups that read it without the lock. So the table, and the objects a full table holds, grew for the whole session even
with only a few objects alive: about 7 MB a minute in a memory tour (RTX 3090, Linux, a jemalloc heap profile of
obj_lookup, the same area one and three laps apart).

Compiles the real table (find_locked, bury_locked, find_dead_locked, insert_locked, find_unlocked, obj_lookup, drop) from
host/nn_os_sync.c with test_obj_cache_size.py's single-threaded harness (locks and clock stubbed, allocations of 64 KB
and up counted). Checks:

- churn: 25 objects a frame made at new addresses and finalized, for 120,000 frames (33 minutes at 60 fps), beside 3,000
  objects that stay alive: the table never grows past 2^17 slots, the counted large allocations (the tables and the
  objects' chunks: the tombstones a table holds, 30 s of graves, the spares) grow no more in the second half and stay
  under 64 MB, and every one of the 3,000 is found again as the same object at the end;
- HOS_SYNC_TABLE_COMPACT=0: the same churn succeeds and explicitly checks that the table grows past 2^17 slots;
- growth: 200,000 objects alive at once still make the table grow (at least 2^19 slots, at most half of them used), and
  each is found again as the same object.

python -I -B tests/test_obj_table_bounded.py [--cc COMPILER]   (the compiler as test_obj_cache_size.py picks it)
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
import test_obj_cache_size as cache_test  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]

MAIN = r'''
static void hos_log(const char *fmt, ...) { (void)fmt; logs++; }
static void require(int ok, const char *m) { if (!ok) { fprintf(stderr, "FAIL: %s\n", m); exit(1); } }
static Obj *counted_lookup(uint64_t key, int kind) { return obj_lookup_real(key, kind); }

static int churn(int expect_growth) {
    enum { LIVE = 3000, PER_FRAME = 25 };
    const long frames = 120000;
    static uint64_t live_keys[LIVE];
    static Obj *live_objs[LIVE];
    for (int i = 0; i < LIVE; i++) {
        live_keys[i] = 0x2000000000ull + (uint64_t)i * 0x40;
        live_objs[i] = obj_lookup_real(live_keys[i], K_MUTEX);
        require(live_objs[i] != NULL, "a live object is made");
    }
    uint64_t key = 0x3000000000ull, peak_cap = 0;
    long long peak_big = 0, half_big = 0;
    for (long f = 0; f < frames; f++) {
        if (f == frames / 2) half_big = peak_big;
        uint64_t keys[PER_FRAME];
        for (int i = 0; i < PER_FRAME; i++) {
            keys[i] = key, key += 0x40;   /* (an address never used before, as heap memory gives) */
            require(obj_lookup_real(keys[i], i & 1 ? K_EVENT : K_MUTEX) != NULL, "a short-lived object is made");
        }
        for (int i = 0; i < PER_FRAME; i++) drop(keys[i]);
        clock_ns += 16666667;
        if (cap > peak_cap) peak_cap = cap;
        if (big_live > peak_big) peak_big = big_live;
    }
    for (int i = 0; i < LIVE; i++)
        require(obj_lookup_real(live_keys[i], K_MUTEX) == live_objs[i], "a live object is found again as itself");
    printf("churn: %ld frames, %ld objects made and finalized: the table at most %llu slots, %.1f MB in large allocations "
           "at most (%.1f MB by half time; %u numbered objects)\n", frames, frames * PER_FRAME, (unsigned long long)peak_cap,
           peak_big / 1048576.0, half_big / 1048576.0, obj_count);
    if (expect_growth) {
        require(peak_cap > (1u << 17), "the table grows past 2^17 slots with compaction off");
    } else {
        require(peak_cap <= (1u << 17), "the table stays at 2^17 slots or fewer while few objects are alive");
        /* (the tombstones a table holds, the graves' 30 s and the spares: a size reached early and kept, not one that grows) */
        require(peak_big <= half_big + (1ll << 20), "the tables and the objects' chunks grow no more in the run's second half");
        require(peak_big < (64ll << 20), "the tables and the objects' chunks stay under 64 MB");
    }
    return 0;
}

static int growth(void) {
    enum { LIVE = 200000 };
    static Obj *objs[LIVE];
    for (int i = 0; i < LIVE; i++) objs[i] = obj_lookup_real(0x4000000000ull + (uint64_t)i * 0x40, K_EVENT);
    for (int i = 0; i < LIVE; i++)
        require(obj_lookup_real(0x4000000000ull + (uint64_t)i * 0x40, K_EVENT) == objs[i], "each live object is found again");
    printf("growth: %d live objects: the table %llu slots, %llu used\n", LIVE, (unsigned long long)cap, (unsigned long long)used);
    require(cap >= (1u << 19) && used * 2 <= cap, "the table grows with the live objects, at most half full");
    return 0;
}

int main(int argc, char **argv) {
    if (argc > 1 && !strcmp(argv[1], "churn")) return churn(0);
    if (argc > 1 && !strcmp(argv[1], "churn-growth")) return churn(1);
    if (argc > 1 && !strcmp(argv[1], "growth")) return growth();
    fprintf(stderr, "usage: churn | churn-growth | growth\n");
    return 2;
}
'''


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--cc")
    a = ap.parse_args()
    cc = cache_test.compiler(a.cc)
    if not cc:
        raise SystemExit("SKIP: no C compiler (--cc, CC, CLAYSONG_MINGW, or cc, clang or gcc on PATH)")
    src = (ROOT / "host/nn_os_sync.c").read_text(encoding="utf-8")
    code = (cache_test.ENV_ON_H.read_text(encoding="utf-8") + cache_test.HARNESS + "\n".join(cache_test.source_pieces(src))
            + MAIN)
    failed = []
    with tempfile.TemporaryDirectory() as tmp:
        c = os.path.join(tmp, "obj_table.c")
        exe = os.path.join(tmp, "obj_table.exe" if os.name == "nt" else "obj_table")
        Path(c).write_text(code, encoding="utf-8")
        flags = ["-O2", "-std=gnu11", "-w"]
        if os.name != "nt":
            flags += ["-fsanitize=address,undefined", "-pthread"]
        r = subprocess.run([cc, *flags, c, "-o", exe], capture_output=True, text=True)
        if r.returncode:
            sys.stderr.write(r.stdout + r.stderr)
            raise SystemExit("FAIL: the fixture does not build")
        for mode, compact in (("churn", None), ("growth", None), ("churn-growth", "0")):
            env = dict(os.environ)
            for name in ("HOS_OBJ_CACHE", "HOS_NO_OBJ_CACHE", "HOS_KEEP_DEAD_OBJECTS", "HOS_SYNC_TABLE_LOCK",
                         "HOS_MUTEX_GUEST_ID", "HOS_SYNC_TABLE_COMPACT"):
                env.pop(name, None)   # (each read by the cut code: a developer's own value would change what runs)
            if compact:
                env["HOS_SYNC_TABLE_COMPACT"] = compact
                print("HOS_SYNC_TABLE_COMPACT=%s (as before: the table should grow):" % compact)
            r = subprocess.run([exe, mode], capture_output=True, text=True, env=env, timeout=600)
            sys.stdout.write(r.stdout)
            if r.returncode:
                sys.stdout.write(r.stderr)
                failed.append(mode + (" with HOS_SYNC_TABLE_COMPACT=" + compact if compact else ""))
    if failed:
        raise SystemExit("FAIL: " + ", ".join(failed))
    print("ok: test_obj_table_bounded")


if __name__ == "__main__":
    main()
