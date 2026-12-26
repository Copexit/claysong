"""A game started by itself keeps the program cache its build prepared in another shader store, through the record beside
the cache (gpu/vk/vk_progcache.cpp disk_init, claysong_shader_store_ref.txt).

Since #2629 / #2632 longshot-builder prepares in a store of its own and names it to the games it starts
(LONGSHOT_SHADER_STORE). A game started without the variable opened the player's default store, found the cache "in another
shader store" and started it over: every prepared program of the build gone. The real disk_init (cut from
vk_progcache.cpp from its globals to its end, built with tests/program_cache_store_record_test.cpp) runs once a case, in a
folder of its own, with the default store made where the game looks for it (Windows: LOCALAPPDATA; Linux: HOME, no
XDG_CACHE_HOME, so ~/.cache/claysong/shaders) and the build's store elsewhere:

- no variable, the cache's claysong_shader_store_ref.txt naming the build's store: that store opened, every key kept;
- no variable and no record (every folder prepared before the record): as main, the file starts over against the store this
  start opened, and the record is written; the next start is warm (the records added since kept);
- a record of another store than the cache's head names (a write of it that failed), a relative record, one with a control
  character (a NUL, a DEL) or a blank line after it: taken as none, so the same as no record;
- the record naming the default store and that store's files deleted (the launcher's Free up space), or its folder: as main,
  made again, the file starts over, the record names the new store, the next start is warm; also with LOCALAPPDATA in
  another case after the folder is deleted (Windows);
- the record naming a store outside the default folder, out of reach this run (its pack not there: a drive not mounted, an
  empty mount point, the store's files deleted with its lock left; its index missing or empty; its ids zeroed; a lookup that
  fails: no access, on Linux and not as root): the file kept byte for byte, no store opened, this run without the cache,
  its lock given back; also with no default folder at all;
- the record naming a store made again since (another id there now): the file starts over;
- the variable naming the build's store, no record: every key kept, and the record written (the builder's starts); a
  relative variable recorded absolute; on Linux a store folder with a tab in its name not recorded (the reader refuses it);
- a folder begun from the store's copy of a store made again since: the copy starts over, as before, also when a record of
  that store is out of reach;
- the default store, the cache's own: every key kept, and the record names the default; the default made again: starts over;
- a translator update (an old cache, a record of the build's store, the default holding this translator's copy): as main,
  begun from the default's copy; a store named through a folder removed later (Linux): recorded canonical, found; a
  recorded store reached through a symlink and .. (Linux): that store, not the default; a pipe where the record goes (Linux):
  not read; a store folder ending in a backslash, or a symlink of such a name (Linux): no record;
- as before: the variable naming another store (one made again) starts the file over; LONGSHOT_SHADER_STORE=0, no store and
  the file of a store started over; a cache of another stamp starts over; a store that does not open: kept, lock held (as
  main).

Broken variants that must fail, each in the case it names (the runner credits a variant only when that case fails):
the default's name compared with its case (Windows); the recorded default store probed (its deletion kept); a record with a blank line taken; a record with a DEL taken; the writer
taking a DEL (Linux); a Linux record ending in a backslash taken; the record's own spelling not put in its form (Linux); a
missing folder resolved only when all of it is there (Linux); a symlink
ending in a backslash recorded by its target (Linux); a recorded store out of reach started over; a folder with no record
kept (round 1's rule); a record taken with no cache of this translator; the record not read; the record not written; a
record of another store taken; a store made in a recorded folder that has none; a recorded folder without its store taken
as deleted; the keep without a default folder together with the no-write guard; a lookup that failed taken as no store
(Linux, not root); a record with a control character taken; a relative record taken; the writer taking a tab (Linux); the
lock kept when the record's store is out of reach; a head with id 0 taken as a store; the lock given back without a
record; a store whose index head is not whole opened; a Linux folder ending in a backslash recorded; a spelling with ..
recorded as given (Linux); a recorded store without its index opened; a relative folder recorded as given. Not covered by
a case: a record longer than the reader's 4 KB (it needs a working folder past PATH_MAX), and the cache file failing its
second read while the store is out of reach (the guard is argued, and the no-HOME variant reaches it). --source runs it on
another vk_progcache.cpp (main's before this change fails: no record read or written, a recorded store out of reach
started over).
Synthetic data only. python -I -B tests/test_program_cache_store_record.py [--cxx <compiler>] [--source <vk_progcache.cpp>]
"""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
STAMP = 0x5354414D50303031   # (program_cache_store_record_test.cpp program_cache_stamp)
MAGIC = 0x31505348           # (vk_progcache.cpp kDiskMagic)
WINDOWS = os.name == "nt"
RUNTIME_DIR = ""   # (main: the compiler's folder)
# (a lookup that fails, not one that finds nothing: a folder of mode 000 does it on Linux for a user that is not root; on
# Windows a path not found is reported as an error code too, and no folder of the test's own denies its lookup)
NO_ACCESS_CASE = not WINDOWS and os.geteuid() != 0
def fs_folds_case():
    with tempfile.TemporaryDirectory(prefix="store-fold-") as root:
        local = Path(root) / "local"
        local.mkdir()
        alias = local.with_name("LOCAL")
        return alias.is_dir() and alias.samefile(local)


CASE_FOLD_CASE = WINDOWS and fs_folds_case()


def fsutil_case_sensitive():
    """Whether fsutil makes a folder case-sensitive here (its per-directory flag needs the Windows Subsystem for Linux)"""
    with tempfile.TemporaryDirectory(prefix="store-record-cs-") as d:
        return subprocess.run(["fsutil", "file", "setCaseSensitiveInfo", d, "enable"], capture_output=True).returncode == 0


CASE_SENSITIVE_CASE = CASE_FOLD_CASE and fsutil_case_sensitive()


def cut(source):
    text = Path(source).read_text(encoding="utf-8")
    for anchor in ("std::mutex disk_mu;", "void put_bytes("):
        if anchor not in text:
            raise SystemExit("FAIL: %s has no '%s' (the cut's ends)" % (source, anchor))
    return text[text.index("std::mutex disk_mu;"):text.index("void put_bytes(")]


def build(cxx, text, folder):
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "progcache_cut.inc").write_text(text, encoding="utf-8")
    exe = folder / ("check.exe" if WINDOWS else "check")
    flags = ["-std=c++20", "-O1", "-g", "-Wall", "-Wextra", "-Wno-unused-function", "-Wno-unused-parameter",
             "-D_CRT_SECURE_NO_WARNINGS", "-I" + str(folder), "-I" + str(ROOT / "gpu/vk")]
    resources = []
    if WINDOWS:
        source = (ROOT / "builder/crates/build-compile/src/generated/res.rs").read_text(encoding="utf-8")
        manifest = source.split('pub const MANIFEST: &str = r#"', 1)[1].split('"#;', 1)[0].encode("utf-8")
        res = folder / "claysong_manifest.res"
        def entry(kind, name, content, flags=0, language=0):
            head = struct.pack("<IIHHHHIHHII", len(content), 32, 0xffff, kind, 0xffff, name, 0, flags, language, 0, 0)
            return head + content + bytes(-len(content) % 4)
        res.write_bytes(entry(0, 0, b"") + entry(24, 1, manifest, 0x1030, 0x0409))
        res_input = res
        if "clang" not in Path(cxx).name:
            windres = shutil.which("windres", path=RUNTIME_DIR + os.pathsep + os.environ.get("PATH", ""))
            if not windres:
                raise SystemExit("FAIL: windres is needed to symlink the Windows test manifest")
            res_input = folder / "claysong_manifest.o"
            subprocess.run([windres, "-J", "res", "-O", "coff", str(res), str(res_input)], check=True)
        resources.append(str(res_input))
    else:
        flags.append("-I" + str(ROOT / "host/posix"))
    r = subprocess.run([cxx] + flags + [str(ROOT / "tests/program_cache_store_record_test.cpp"), *resources, "-o", str(exe)],
                       capture_output=True, text=True, cwd=folder)
    if r.returncode:
        raise SystemExit("FAIL: the cut did not build:\n" + (r.stdout + r.stderr)[-4000:])
    return exe


def cache_file(path, store_id, stamp=STAMP, records=3):
    """A program cache: its head (magic, store id, stamp), then records of [key][size][the payload]"""
    path.parent.mkdir(parents=True, exist_ok=True)
    data = struct.pack("<IIQ", MAGIC, store_id, stamp)
    for k in range(records):
        payload = struct.pack("<II", 0, k)   # (its first word: the record's flags, the index's kind)
        data += struct.pack("<QQ", 0x1000 + k, len(payload)) + payload
    path.write_bytes(data)
    return data


class Case:
    def __init__(self, exe, tmp, name):
        self.exe, self.home = exe, Path(tmp) / name
        self.home.mkdir(parents=True)
        self.cache = self.home / "game" / "cache"
        self.cache.mkdir(parents=True)
        self.env = {k: v for k, v in os.environ.items()
                    if not k.startswith(("CLAYSONG_", "RX_VK_")) and k not in ("XDG_CACHE_HOME", "LOCALAPPDATA", "HOME")}
        if RUNTIME_DIR:   # (the compiler's own runtime libraries, for an exe that needs them: llvm-mingw's libc++)
            self.env["PATH"] = RUNTIME_DIR + os.pathsep + self.env.get("PATH", "")
        if WINDOWS:
            self.env["LOCALAPPDATA"] = str(self.home / "local")
            self.default = self.home / "local" / "Claysong" / "shaders"
        else:
            self.env["HOME"] = str(self.home / "user")
            self.default = self.home / "user" / ".cache" / "claysong" / "shaders"
        self.built = self.home / "builder" / "shader-store"
        self.ids = set()

    def store(self, folder):
        """A store in folder, its id none of the case's earlier stores' (random ids alike, 2^-32: the store made again)"""
        for _ in range(8):
            r = subprocess.run([str(self.exe), "make-store", str(folder)], capture_output=True, text=True, encoding="utf-8", env=self.env,
                               timeout=60)
            m = re.search(r"store ([0-9a-f]{8})", r.stdout)
            if r.returncode or not m:
                raise SystemExit("FAIL: make-store %s: exit %d %s" % (folder, r.returncode, r.stdout + r.stderr))
            got = int(m.group(1), 16)
            if got not in self.ids:
                self.ids.add(got)
                return got
            for name in ("spirv.zpack", "spirv.zidx"):
                os.remove(Path(folder) / name)
        raise SystemExit("FAIL: make-store %s: no id of its own" % folder)

    def start(self, *, timeout=60, **env):
        e = dict(self.env, **env)
        r = subprocess.run([str(self.exe), "start", str(self.cache)], capture_output=True, text=True, encoding="utf-8", env=e, timeout=timeout)
        if r.returncode:
            raise SystemExit("FAIL: start: exit %d %s" % (r.returncode, r.stdout + r.stderr))
        out = dict(re.findall(r"^(disk_on|store_on|store_id|store_folder|keys|lock_free) ?(.*)$", r.stdout, re.M))
        out["log"] = r.stdout.split("log-begin\n", 1)[-1].split("log-end", 1)[0]
        return out

    def record(self):
        """The record's (id, folder), or None"""
        p = self.cache / "claysong_shader_store_ref.txt"
        if not p.is_file():
            return None
        line = p.read_bytes().decode("utf-8", "surrogateescape").strip()   # (as the game wrote it)
        return (int(line[:8], 16), line[9:]) if re.fullmatch(r"[0-9a-f]{8} .+", line) else ("bad", line)

    def write_record(self, store_id, folder):
        line = "%08x %s" % (store_id, folder) + chr(10)
        (self.cache / "claysong_shader_store_ref.txt").write_bytes(line.encode("utf-8", "surrogateescape"))


def other(x, k):
    """An id that is not x and not 0, from x"""
    y = x ^ k
    return y if y else (~k & 0xFFFFFFFF)


def same(a, b):
    return os.path.normcase(os.path.normpath(str(a).rstrip("/\\"))) == os.path.normcase(os.path.normpath(str(b).rstrip("/\\")))


def run_cases(exe, tmp):
    """The failures, one line each"""
    bad = []

    def check(what, ok, got=None):
        if not ok:
            bad.append("%s%s" % (what, "" if got is None else " (got %r)" % (got,)))

    def recorded(c, store_id, folder):
        r = c.record()
        return bool(r) and r[0] == store_id and same(r[1], folder)

    # (a) the record names the build's store: kept, that store opened
    c = Case(exe, tmp, "record")
    c.store(c.default)
    a = c.store(c.built)
    cache_file(c.cache / "longshot_programs.bin", a)
    c.write_record(a, c.built)
    o = c.start()
    check("the record: the cache on, its 3 keys kept", o.get("disk_on") == "1" and o.get("keys") == "3", o)
    check("the record: the build's store opened", o.get("store_id") == "%08x" % a and same(o.get("store_folder"), c.built), o)
    check("the record: the log says so", "claysong_shader_store_ref.txt names" in o["log"], o["log"])

    # (b) no record (every folder prepared before the record): as main, the file starts over against the store this start
    # opened, and the record is written; the next start is warm
    c = Case(exe, tmp, "no-record")
    b = c.store(c.default)
    a = c.store(c.built)
    cache_file(c.cache / "longshot_programs.bin", a)
    o = c.start()
    check("no record: the file starts over, as main", o.get("disk_on") == "1" and o.get("keys") == "0" and
          "another shader store (%08x, this one %08x): prepared again" % (a, b) in o["log"], o)
    check("no record: the record written, of the store this start opened", recorded(c, b, c.default), c.record())
    check("no record: the start keeps the cache's lock", o.get("lock_free") == "0", o)
    # (the programs this start would have translated and saved, appended as its records are; the next start keeps them)
    with open(c.cache / "longshot_programs.bin", "ab") as f:
        for k in range(2):
            payload = struct.pack("<II", 0, k)
            f.write(struct.pack("<QQ", 0x2000 + k, len(payload)) + payload)
    o = c.start()
    check("no record, the next start: warm (the 2 keys kept, nothing started over)", o.get("disk_on") == "1" and
          o.get("keys") == "2" and "another shader store" not in o["log"], o)

    # (b2) a record of another store than the head names (its write failed after the cache moved to that store): taken as
    # none, the same as no record
    c = Case(exe, tmp, "stale-record")
    d = c.store(c.default)
    a = c.store(c.built)
    stale = c.store(c.home / "named" / "shader-store")   # (three ids of their own: Case.store)
    cache_file(c.cache / "longshot_programs.bin", stale)
    c.write_record(a, c.built)
    o = c.start()
    check("a stale record: its store not opened, the file starts over against the default", o.get("keys") == "0" and
          "(%08x, this one %08x): prepared again" % (stale, d) in o["log"], o)
    check("a stale record: replaced by the default's", recorded(c, d, c.default), c.record())

    # (c) the record names a store made again since (another id in its folder): the file starts over
    c = Case(exe, tmp, "remade")
    c.store(c.default)
    a = c.store(c.built)
    cache_file(c.cache / "longshot_programs.bin", other(a, 0x5A5A5A5A))   # (an id that store no longer has)
    c.write_record(other(a, 0x5A5A5A5A), c.built)
    o = c.start()
    check("a store made again: the file starts over", o.get("disk_on") == "1" and o.get("keys") == "0" and
          "prepared again" in o["log"], o)

    # A deleted custom store leaves the primary cache intact and uses a separate warm fallback.
    c = Case(exe, tmp, "gone")
    c.store(c.default)
    cache_file(c.cache / "longshot_programs.bin", 0x12345678)
    gone = c.home / "deleted" / "shader-store"
    gone.mkdir(parents=True)
    (gone / "spirv.lock").write_bytes(b"")
    c.write_record(0x12345678, gone)
    before = (c.cache / "longshot_programs.bin").read_bytes()
    o = c.start()
    check("a recorded store's files deleted (its lock left): the file kept", (c.cache / "longshot_programs.bin").read_bytes()
          == before and "out of reach" in o["log"] and o.get("store_on") == "1", o)
    check("a recorded store's files deleted: no store made in its folder", not (gone / "spirv.zpack").exists())
    fallback = c.cache / "claysong_programs.fallback.bin"
    check("the missing store has a writable fallback cache", fallback.is_file(), o)
    if fallback.is_file():
        fallback_id = int(o["store_id"], 16)
        cache_file(fallback, fallback_id, records=2)
        warm = c.start()
        check("the missing store's next start is warm", warm.get("keys") == "2", warm)
        check("the missing store's original cache and record survive",
              (c.cache / "longshot_programs.bin").read_bytes() == before and recorded(c, 0x12345678, gone), warm)

    if not WINDOWS:
        import fcntl
        c = Case(exe, tmp, "blocked-store")
        c.store(c.default)
        a = c.store(c.built)
        original = c.cache / "longshot_programs.bin"
        before = cache_file(original, a)
        c.write_record(a, c.built)
        with (c.built / "spirv.lock").open("r+b") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            try:
                blocked = c.start(timeout=4)
            except subprocess.TimeoutExpired:
                blocked = {}
        check("a blocked store lookup uses the fallback within the launch deadline",
              blocked.get("disk_on") == "1" and "out of reach" in blocked["log"], blocked)
        back = c.start()
        check("the returning store still has the original three program keys",
              back.get("keys") == "3" and original.read_bytes() == before, back)

    # (d2) ...its folder not there at all (a drive or share not mounted: the mount point there, the folder under it not): not
    # known, kept; and the same when the lookup itself fails (no access: a folder of mode 000, on Linux and not as root)
    unreach = [("not mounted", lambda c: c.home / "mnt" / "ssd" / "shader-store",
                lambda c: (c.home / "mnt" / "ssd").mkdir(parents=True))]
    if NO_ACCESS_CASE:
        unreach.append(("no access", lambda c: c.home / "locked" / "shader-store",
                        lambda c: ((c.home / "locked" / "shader-store").mkdir(parents=True), os.chmod(c.home / "locked", 0))))
    for label, where, make in unreach:
        c = Case(exe, tmp, "unreachable-" + label.replace(" ", "-").replace("?", ""))
        c.store(c.default)
        before = cache_file(c.cache / "longshot_programs.bin", 0x12345678)
        make(c)
        c.write_record(0x12345678, where(c))
        o = c.start()
        if not WINDOWS and label == "no access":
            os.chmod(c.home / "locked", 0o755)
        check("a recorded store out of reach (%s): the cache file's bytes as they were" % label,
              (c.cache / "longshot_programs.bin").read_bytes() == before, o)
        check("a recorded store out of reach (%s): the log says so" % label, "out of reach" in o["log"], o["log"])
        check("a recorded store out of reach (%s): the fallback runs and the original lock is given back" % label,
              o.get("disk_on") == "1" and o.get("store_on") == "1" and o.get("lock_free") == "1", o)
        check("a recorded store out of reach (%s): no store made there" % label, label == "no access" or not where(c).exists())

    # (d6) the record names a folder that is there and empty (a mount point whose volume is not mounted): not known, kept
    c = Case(exe, tmp, "empty-mount-point")
    c.store(c.default)
    before = cache_file(c.cache / "longshot_programs.bin", 0x11223344)
    mp = c.home / "mnt" / "store"
    mp.mkdir(parents=True)
    c.write_record(0x11223344, mp)
    o = c.start()
    check("an empty recorded folder: the cache file's bytes as they were",
          (c.cache / "longshot_programs.bin").read_bytes() == before, o)
    check("an empty recorded folder: no store made in it", not any(mp.iterdir()), sorted(x.name for x in mp.iterdir()))
    # (d7) a record with a NUL in it: taken as none
    c = Case(exe, tmp, "nul-record")
    c.store(c.default)
    a = c.store(c.built)
    cache_file(c.cache / "longshot_programs.bin", a)
    (c.cache / "claysong_shader_store_ref.txt").write_bytes(("%08x %s" % (a, c.built)).encode("utf-8")
                                                     + bytes([0]) + bytes([10]))
    o = c.start()
    check("a record with a NUL: taken as none (the file starts over against the default, the build's store not opened)",
          o.get("keys") == "0" and "prepared again" in o["log"], o)

    # (d9) the recorded store's pack there, its index not: not known (Store::open would make the store again over the pack),
    # kept, the pack left as it is
    c = Case(exe, tmp, "no-index")
    c.store(c.default)
    a = c.store(c.built)
    before = cache_file(c.cache / "longshot_programs.bin", a)
    pack_before = (c.built / "spirv.zpack").read_bytes()
    os.remove(c.built / "spirv.zidx")
    c.write_record(a, c.built)
    o = c.start()
    check("a recorded store without its index: the file kept, the pack left as it is",
          (c.cache / "longshot_programs.bin").read_bytes() == before and (c.built / "spirv.zpack").read_bytes() == pack_before,
          o)

    # (d10) the recorded store's index cut to nothing (its pack whole): not known, kept, the pack left as it is
    c = Case(exe, tmp, "empty-index")
    c.store(c.default)
    a = c.store(c.built)
    before = cache_file(c.cache / "longshot_programs.bin", a)
    pack_before = (c.built / "spirv.zpack").read_bytes()
    (c.built / "spirv.zidx").write_bytes(b"")
    c.write_record(a, c.built)
    o = c.start()
    check("a recorded store with an empty index: the file kept, the pack left as it is",
          (c.cache / "longshot_programs.bin").read_bytes() == before and (c.built / "spirv.zpack").read_bytes() == pack_before,
          o)

    # (d11) the recorded store's heads with their id words zeroed (magic and version whole): not a store, not known, kept
    c = Case(exe, tmp, "zero-ids")
    c.store(c.default)
    a = c.store(c.built)
    before = cache_file(c.cache / "longshot_programs.bin", a)
    for name in ("spirv.zpack", "spirv.zidx"):
        data = bytearray((c.built / name).read_bytes())
        data[8:12] = bytes(4)
        (c.built / name).write_bytes(bytes(data))
    c.write_record(a, c.built)
    o = c.start()
    check("a recorded store with its ids zeroed: the file kept", (c.cache / "longshot_programs.bin").read_bytes() == before, o)

    # (d8) no default folder at all (no LOCALAPPDATA / HOME), the record's store out of reach: kept
    c = Case(exe, tmp, "no-home")
    before = cache_file(c.cache / "longshot_programs.bin", 0x0BADF00D)
    c.write_record(0x0BADF00D, c.home / "mnt" / "x" / "shader-store")
    for k in ("LOCALAPPDATA", "HOME", "XDG_CACHE_HOME"):
        c.env.pop(k, None)
    o = c.start()
    check("no default folder, the record's store out of reach: the file kept",
          (c.cache / "longshot_programs.bin").read_bytes() == before, o)

    # (d4) the record names the default store and its files are deleted (the launcher's Free up space), or its whole
    # folder: as main, the default made again there, the cache starts over against it, the record names the new store, and
    # the next start is warm
    for label, delete in (("files", lambda d: [os.remove(d / n) for n in ("spirv.zpack", "spirv.zidx")]),
                          ("folder", lambda d: shutil.rmtree(d))):
        c = Case(exe, tmp, "default-deleted-" + label)
        b = c.store(c.default)
        cache_file(c.cache / "longshot_programs.bin", b)
        c.write_record(b, c.default)
        delete(c.default)
        o = c.start()
        r = c.record()
        check("the default store's %s deleted: as main, made again, the file starts over" % label,
              o.get("disk_on") == "1" and o.get("keys") == "0" and "prepared again" in o["log"] and
              (c.default / "spirv.zpack").is_file(), o)
        check("the default store's %s deleted: the record names the new store" % label,
              bool(r) and r[0] != b and o.get("store_id") == "%08x" % r[0] and same(r[1], c.default), (r, o))
        with open(c.cache / "longshot_programs.bin", "ab") as f:
            for k in range(2):
                payload = struct.pack("<II", 0, k)
                f.write(struct.pack("<QQ", 0x3000 + k, len(payload)) + payload)
        o = c.start()
        check("the default store's %s deleted, the next start: warm (2 keys kept)" % label,
              o.get("keys") == "2" and "another shader store" not in o["log"], o)
    # (d4d) Windows: the record written with LOCALAPPDATA in one case, the default folder deleted whole, the next start with
    # LOCALAPPDATA in another case: the same folder (the file system ignores case): as main, made again, the file starts over
    if CASE_FOLD_CASE:
        c = Case(exe, tmp, "default-case-ゲーム")
        local = Path(c.env["LOCALAPPDATA"])
        local.mkdir()
        other_case = local.with_name(local.name.swapcase())
        # Only change a component this test owns, and only where that directory folds case.
        if not other_case.is_dir() or not other_case.samefile(local):
            print("case-fold check skipped: the test-owned parent is case-sensitive")
        else:
            b = c.store(c.default)
            cache_file(c.cache / "longshot_programs.bin", b)
            c.start()   # (the record, through LOCALAPPDATA as it is)
            check("the default with LOCALAPPDATA as it is: the record written (the case below needs it)",
                  recorded(c, b, c.default), c.record())
            shutil.rmtree(c.default)
            o = c.start(LOCALAPPDATA=str(other_case))
            same_id = o.get("store_id") == "%08x" % b   # (the store made again drew the deleted one's id: 2^-32, and main alike)
            r = c.record()
            check("the default folder deleted, LOCALAPPDATA in another case: as main, made again, the file starts over",
                  (c.default / "spirv.zpack").is_file() and o.get("store_on") == "1" and o.get("disk_on") == "1" and
                  bool(r) and o.get("store_id") == "%08x" % r[0] and
                  struct.unpack("<I", (c.cache / "longshot_programs.bin").read_bytes()[4:8])[0] == r[0] and
                  (same_id or (o.get("keys") == "0" and "prepared again" in o["log"])), (o, r))
    # (d4e) Windows, a case-sensitive folder (fsutil, per directory): the record names a store there, LOCALAPPDATA names
    # the same folder but for case, which is another folder there with another store: the recorded store opened, kept
    if CASE_SENSITIVE_CASE:
        c = Case(exe, tmp, "case-distinct")
        cs = c.home / "cs"
        cs.mkdir()
        if subprocess.run(["fsutil", "file", "setCaseSensitiveInfo", str(cs), "enable"], capture_output=True).returncode:
            check("a case-sensitive folder: fsutil could not make one (the case below needs it)", False)
        else:
            built = cs / "Local" / "Claysong" / "shaders"
            c.store(cs / "local" / "Claysong" / "shaders")   # (the default there, another store)
            a = c.store(built)
            cache_file(c.cache / "longshot_programs.bin", a)
            c.write_record(a, built)
            o = c.start(LOCALAPPDATA=str(cs / "local"))
            check("a case-sensitive folder, the default's name but for case: the recorded store opened, its 3 keys kept",
                  o.get("keys") == "3" and o.get("store_id") == "%08x" % a, o)   # (same() ignores case)
    # (d4c) the default named through a spelling with "/." (Linux: XDG_CACHE_HOME=<cache>/.), its folder deleted: as main
    if not WINDOWS:
        c = Case(exe, tmp, "default-dot")
        xdg = c.home / "xdg"
        c.env["XDG_CACHE_HOME"] = str(xdg) + "/."
        dflt = xdg / "claysong" / "shaders"
        b = c.store(dflt)
        cache_file(c.cache / "longshot_programs.bin", b)
        c.start()   # (the record written by the game, through that spelling)
        shutil.rmtree(dflt)
        o = c.start()
        check("the default spelled with /. and its folder deleted: as main, made again, the file starts over",
              o.get("keys") == "0" and "prepared again" in o["log"] and (dflt / "spirv.zpack").is_file(), (o, c.record()))
    if not WINDOWS:
        for label, spell in (("a record spelled with /.", lambda d: str(d) + "/."),
                             ("a record through a linked parent", None)):
            c = Case(exe, tmp, "default-" + ("dot-record" if spell else "linked-parent"))
            if spell is None:   # (XDG_CACHE_HOME a symlink to another folder: the game's record holds the symlink's target)
                real = c.home / "real-cache"
                real.mkdir()
                os.symlink(real, c.home / "xdg-symlink")
                c.env["XDG_CACHE_HOME"] = str(c.home / "xdg-symlink")
                dflt = c.home / "xdg-symlink" / "claysong" / "shaders"
                b = c.store(dflt)
                cache_file(c.cache / "longshot_programs.bin", b)
                c.start()
            else:
                c.env["XDG_CACHE_HOME"] = str(c.home / "xdg2")
                dflt = c.home / "xdg2" / "claysong" / "shaders"
                b = c.store(dflt)
                cache_file(c.cache / "longshot_programs.bin", b)
                c.write_record(b, spell(dflt))
            shutil.rmtree(dflt)
            o = c.start()
            check("the default deleted, %s: as main, made again, the file starts over" % label,
                  o.get("keys") == "0" and "prepared again" in o["log"] and (dflt / "spirv.zpack").is_file(), (o, c.record()))
    # (d4b) a record with a blank line after it, and one with a DEL in its folder: taken as none (the build's store, which
    # it names and which is there, not opened; the file starts over against the default)
    for label, raw in (("a blank line", lambda a, f: ("%08x %s" % (a, f)).encode("utf-8") + b"\n\n"),
                       ("a DEL", lambda a, f: ("%08x %s" % (a, f)).encode("utf-8") + bytes([0x7f]) +
                        b"\n")):
        c = Case(exe, tmp, "record-" + label.replace(" ", "-"))
        c.store(c.default)
        a = c.store(c.built)
        cache_file(c.cache / "longshot_programs.bin", a)
        (c.cache / "claysong_shader_store_ref.txt").write_bytes(raw(a, c.built))
        o = c.start()
        check("a record with %s: taken as none (the file starts over against the default)" % label,
              o.get("keys") == "0" and "prepared again" in o["log"], o)
    if not WINDOWS:
        c = Case(exe, tmp, "record-backslash")
        c.store(c.default)
        folder = str(c.home / "foo") + chr(92)
        a = c.store(folder + "/")   # (a store inside the folder named with a backslash at its end)
        cache_file(c.cache / "longshot_programs.bin", a)
        c.write_record(a, folder)
        o = c.start()
        check("a record ending in a backslash: taken as none (the file starts over against the default), no store beside it",
              o.get("keys") == "0" and "prepared again" in o["log"] and not os.path.exists(folder + "spirv.zpack"), o)
    # (d5) a record of a relative folder (not one this writes): taken as none (an empty folder of that name where the game
    # runs would be "out of reach" and keep the file)
    c = Case(exe, tmp, "relative-record")
    c.store(c.default)
    cache_file(c.cache / "longshot_programs.bin", 0x13572468)
    (c.cache / "claysong_shader_store_ref.txt").write_text("13572468 shader-store" + chr(10))
    (c.cache / "shader-store").mkdir()
    r = subprocess.run([str(exe), "start", str(c.cache)], capture_output=True, text=True, timeout=60, cwd=c.cache, env=c.env)
    check("a relative record: taken as none (the file starts over)", "prepared again" in r.stdout, r.stdout)

    # (d3) the default store does not open this run (its folder is a file), no record: kept for the next, the lock held (main)
    c = Case(exe, tmp, "unopened")
    a = c.store(c.built)
    before = cache_file(c.cache / "longshot_programs.bin", a)
    c.default.parent.mkdir(parents=True)
    c.default.write_bytes(b"not a folder")
    o = c.start()
    check("no store opened: the cache file's bytes as they were", (c.cache / "longshot_programs.bin").read_bytes() == before, o)
    check("no store opened: kept for the next (the old line)", "did not open" in o["log"] and o.get("disk_on") == "0", o)
    check("no store opened, no record: the cache's lock held, as main", o.get("lock_free") == "0", o)

    # (e) the variable names the build's store (the builder's starts): kept, the record written
    c = Case(exe, tmp, "named")
    c.store(c.default)
    a = c.store(c.built)
    cache_file(c.cache / "longshot_programs.bin", a)
    o = c.start(LONGSHOT_SHADER_STORE=str(c.built))
    check("the variable: the 3 keys kept", o.get("disk_on") == "1" and o.get("keys") == "3", o)
    check("the variable: the record names its store", recorded(c, a, c.built), c.record())
    # (a relative variable is recorded as the absolute folder it was)
    c = Case(exe, tmp, "relative")
    a = c.store(c.cache / "rel-store")
    cache_file(c.cache / "longshot_programs.bin", a)
    r = subprocess.run([str(exe), "start", str(c.cache)], capture_output=True, text=True, timeout=60, cwd=c.cache,
                       env=dict(c.env, LONGSHOT_SHADER_STORE="rel-store"))
    check("a relative variable: recorded absolute", r.returncode == 0 and recorded(c, a, c.cache / "rel-store"), c.record())

    # (a store folder with a tab in its name, Linux: not recorded, since the reader refuses it)
    if not WINDOWS:
        c = Case(exe, tmp, "tab")
        tab = c.home / ("tab" + chr(9) + "store")
        a = c.store(tab)
        cache_file(c.cache / "longshot_programs.bin", a)
        o = c.start(LONGSHOT_SHADER_STORE=str(tab))
        check("a store folder with a tab: opened, its keys kept, no record", o.get("keys") == "3" and c.record() is None,
              (o, c.record()))

    if not WINDOWS:
        c = Case(exe, tmp, "del-folder")
        delf = c.home / ("del" + chr(0x7f) + "store")
        a = c.store(delf)
        cache_file(c.cache / "longshot_programs.bin", a)
        o = c.start(LONGSHOT_SHADER_STORE=str(delf))
        check("a store folder with a DEL: opened, its keys kept, no record", o.get("keys") == "3" and c.record() is None,
              (o, c.record()))

    # (a store folder whose name ends in a backslash, Linux, with and without a slash after it: opened, its keys kept, no
    # record: Store::open reads the backslash as its separator)
    if not WINDOWS:
        for label, end in (("with a slash", "/"), ("without", "")):
            c = Case(exe, tmp, "backslash-" + label.replace(" ", "-"))
            bs = str(c.home / "shaders") + chr(92) + end
            a = c.store(bs)
            cache_file(c.cache / "longshot_programs.bin", a)
            o = c.start(LONGSHOT_SHADER_STORE=bs)
            check("a store folder ending in a backslash (%s): opened, its keys kept, no record" % label,
                  o.get("keys") == "3" and c.record() is None, (o, c.record()))

    if not WINDOWS:
        c = Case(exe, tmp, "backslash-symlink")
        real = c.home / "real-store"
        real.mkdir()
        symlink = str(c.home / "store") + chr(92)
        os.symlink(real, symlink)
        a = c.store(symlink)
        cache_file(c.cache / "longshot_programs.bin", a)
        o = c.start(LONGSHOT_SHADER_STORE=symlink)
        check("a symlink whose name ends in a backslash: no record (not its target)", c.record() is None, c.record())

    # (f) the default store, the cache's own: kept, the record names the default
    c = Case(exe, tmp, "default")
    b = c.store(c.default)
    cache_file(c.cache / "longshot_programs.bin", b)
    o = c.start()
    check("the default store: the 3 keys kept", o.get("disk_on") == "1" and o.get("keys") == "3", o)
    check("the default store: the record names it", recorded(c, b, c.default), c.record())
    # (f2) the record names the default store and that store was made again: the file starts over (a store known gone)
    c = Case(exe, tmp, "default-remade")
    b = c.store(c.default)
    cache_file(c.cache / "longshot_programs.bin", other(b, 0x0F0F0F0F))
    c.write_record(other(b, 0x0F0F0F0F), c.default)
    o = c.start()
    check("the default store made again (recorded): the file starts over", o.get("keys") == "0" and "prepared again" in o["log"],
          o)

    # (f4) a translator update: the folder's cache of the old translator and a record of the build's store, which has no
    # copy for this translator, while the default store has one: as main, begun from the default's copy (warm)
    c = Case(exe, tmp, "translator-update")
    b = c.store(c.default)
    a = c.store(c.built)
    cache_file(c.cache / "longshot_programs.bin", a, stamp=STAMP ^ 1)
    c.write_record(a, c.built)
    cache_file(c.default / ("spirv.pack.programs-%016x" % STAMP), b)
    o = c.start()
    check("a translator update: begun from the default store's copy, its 3 keys kept, as main",
          "begun from the shader store's copy" in o["log"] and o.get("keys") == "3" and o.get("store_id") == "%08x" % b, o)
    # (f5) the store named through a folder removed later (Linux: anchor/.., anchor then removed): the record holds the
    # folder as it was (links followed, .. gone), so the next start finds it
    if not WINDOWS:
        c = Case(exe, tmp, "default-spelling")
        b = c.store(c.default)
        cache_file(c.cache / "longshot_programs.bin", b)
        anchor = c.default.parent / "anchor"
        anchor.mkdir()
        spelled = str(anchor / ".." / c.default.name)
        o = c.start(LONGSHOT_SHADER_STORE=spelled)
        anchor.rmdir()
        o = c.start()
        check("a store named through a folder removed later: recorded as it is (canonical), the next start keeps the keys",
              o.get("disk_on") == "1" and o.get("keys") == "3" and o.get("store_id") == "%08x" % b, (o, c.record()))
    # (f7) the recorded store reached through a symlink and .. (Linux): lexically the default's name, another folder; the
    # recorded store opened, its keys kept, the default not taken for it
    if not WINDOWS:
        c = Case(exe, tmp, "symlink-dotdot")
        c.store(c.default)
        elsewhere = c.home / "ssd" / "anchor"
        elsewhere.mkdir(parents=True)
        real = c.home / "ssd" / c.default.name
        a = c.store(real)
        os.symlink(elsewhere, c.default.parent / "symlink")
        via = str(c.default.parent / "symlink" / ".." / c.default.name)
        cache_file(c.cache / "longshot_programs.bin", a)
        c.write_record(a, via)
        o = c.start()
        o2 = c.start()
        check("a recorded store through a symlink and ..: opened, its keys kept, and again from the record the game wrote",
              o.get("keys") == "3" and o.get("store_id") == "%08x" % a and o2.get("keys") == "3" and
              o2.get("store_id") == "%08x" % a and same(o2.get("store_folder"), real), (o, o2, c.record()))

    # (f6) a pipe where the record goes (Linux): not read, the start goes on as with no record
    if not WINDOWS:
        c = Case(exe, tmp, "fifo")
        b = c.store(c.default)
        cache_file(c.cache / "longshot_programs.bin", b)
        os.mkfifo(c.cache / "claysong_shader_store_ref.txt")
        try:
            o = c.start()
            check("a pipe where the record goes: not read, the 3 keys kept", o.get("keys") == "3", o)
        except subprocess.TimeoutExpired:
            check("a pipe where the record goes: the start blocked", False)
        os.remove(c.cache / "claysong_shader_store_ref.txt")

    # (f3) a folder with no cache, begun from the store's copy of a store made again since (the copy names the old id), with
    # a record of that old store out of reach: the copy starts over, as before, never kept (no cache of this translator: no
    # record taken)
    c = Case(exe, tmp, "seeded")
    b = c.store(c.default)
    old = other(b, 0x33333333)
    cache_file(c.default / ("spirv.pack.programs-%016x" % STAMP), old)
    c.write_record(old, c.home / "mnt" / "gone" / "shader-store")
    o = c.start()
    check("a copy of a store made again: begun from it, then started over", "begun from the shader store's copy" in o["log"]
          and "prepared again" in o["log"] and o.get("disk_on") == "1" and o.get("keys") == "0", o)

    # (g) as before: the variable naming another store, =0, another stamp
    c = Case(exe, tmp, "named-other")
    a = c.store(c.built)
    cache_file(c.cache / "longshot_programs.bin", a)
    o = c.start(LONGSHOT_SHADER_STORE=str(c.home / "elsewhere"))
    check("the variable naming another store: the file starts over", o.get("keys") == "0" and "prepared again" in o["log"], o)
    c = Case(exe, tmp, "zero")
    a = c.store(c.built)
    cache_file(c.cache / "longshot_programs.bin", a)
    c.write_record(a, c.built)
    o = c.start(LONGSHOT_SHADER_STORE="0")
    check("LONGSHOT_SHADER_STORE=0: no store, the record not taken", o.get("store_on") == "0" and
          "LONGSHOT_SHADER_STORE=0" in o["log"], o)
    check("LONGSHOT_SHADER_STORE=0: a file of a store starts over, as before", o.get("keys") == "0", o)
    check("LONGSHOT_SHADER_STORE=0: the record left as it is", recorded(c, a, c.built), c.record())
    c = Case(exe, tmp, "stamp")
    a = c.store(c.built)
    c.store(c.default)
    cache_file(c.cache / "longshot_programs.bin", a, stamp=STAMP ^ 1)
    o = c.start()
    check("another stamp: the file starts over", o.get("disk_on") == "1" and o.get("keys") == "0", o)
    return bad


# (what is broken, the cut's exact text, what replaces it): each must make a case fail
BROKEN = [
    ("the default's name compared with its case (Windows)",
     "    return CompareStringOrdinal(wa.data(), na, wb.data(), nb, TRUE) == CSTR_EQUAL;",
     "    return CompareStringOrdinal(wa.data(), na, wb.data(), nb, FALSE) == CSTR_EQUAL;",
     "LOCALAPPDATA in another case", CASE_FOLD_CASE),
    ("the default's name but for case taken before the file system (Windows)",
     "              !std::filesystem::exists(std::filesystem::path(rec.folder), ec2) && !ec2));",
     "                      true));",
     "a case-sensitive folder, the default's name", CASE_SENSITIVE_CASE),
    ("the recorded default store probed (its deletion kept as out of reach)",
     "if (!def.empty() && (same_name ||", "if (false && !def.empty() && (same_name ||",
     "the default store's files deleted"),
    ("a record with a blank line after it taken",
     [("    if (!s.empty() && s.back() == '\\n') s.pop_back();",
       "    while (!s.empty() && (s.back() == '\\n' || s.back() == '\\r')) s.pop_back();"),
      ("    if (!s.empty() && s.back() == '\\r') s.pop_back();\n", "")], None, "a record with a blank line"),
    ("the writer taking a DEL", "        if ((unsigned char)ch < 0x20 || (unsigned char)ch == 0x7f) return;\n",
     "        if ((unsigned char)ch < 0x20) return;\n", "a store folder with a DEL", not WINDOWS),
    ("a Linux record ending in a backslash taken", "    if (s.back() == '\\\\') return r;", "",
     "a record ending in a backslash", not WINDOWS),
    ("the record's own spelling not put in its form (Linux)",
     [("(def_form == rec.folder || def_form == rec_form ||", "(def_form == rec.folder ||"),
      ("same_recorded_name(def_form, rec.folder) || same_recorded_name(def_form, rec_form)) &&",
       "same_recorded_name(def_form, rec.folder)) &&")], None,
     "a record spelled with /.", not WINDOWS),
    ("a missing folder resolved only when all of it is there (Linux)",
     "std::filesystem::weakly_canonical(p, real); !real) p = c;", "std::filesystem::canonical(p, real); !real) p = c;",
     "a record through a linked parent", not WINDOWS),
    ("a record with a DEL taken", "if ((unsigned char)ch < 0x20 || (unsigned char)ch == 0x7f) return r;",
     "if ((unsigned char)ch < 0x20) return r;", "a record with a DEL"),
    ("a symlink whose name ends in a backslash recorded by its target",
     "        if (!given.empty() && given.back() == '\\\\') return std::string();\n", "",
     "a symlink whose name ends in a backslash", not WINDOWS),
    ("a recorded store out of reach started over",
     'path = cache_path("claysong_programs.fallback.bin");', 'path = cache_path("longshot_programs.bin");',
     "a recorded store out of reach ("),
    ("a folder with no record kept (round 1's rule)",
     "} else if (!disk_zstd) {\n            store_on", "} else if (!disk_zstd && rec_ok) {\n            store_on",
     "no record: the file starts over"),
    ("a record taken with no cache of this translator (a translator update: the default's copy passed over)",
     "const bool rec_ok = !rec.folder.empty() && wanted && rec.id == wanted;",
     "const bool rec_ok = !rec.folder.empty() && (!wanted || rec.id == wanted);",
     'a translator update'),
    ("the record not read", "store_named || disk_zstd ? StoreRecord{} : store_record();", "StoreRecord{};",
     'the record: the cache on'),
    ("the record not written", "if (disk_on && store_on && !fallback)", "if (false && disk_on && store_on && !fallback)",
     "no record: the record written"),
    ("a record of another store taken", "const bool rec_ok = !rec.folder.empty() && wanted && rec.id == wanted;",
     "const bool rec_ok = !rec.folder.empty() && wanted;",
     'a stale record'),
    ("a store made in a recorded folder that has none (every guard before Store::open gone)",
     [("candidate.open_existing(rec.folder, rec.id)", "candidate.open(rec.folder)"),
      ("        if (!pack) return RecordedStore::unknown;\n", ""),
      ("        if (at(dir / \"spirv.zidx\", fs::file_type::regular) <= 0) return RecordedStore::unknown;\n", ""),
      ("        if (pack_id < 0 || idx_id < 0 || pack_id != idx_id) return RecordedStore::unknown;\n", ""),
      ("        if (pack_id != rec.id) return RecordedStore::gone;", "")], None,
     "a recorded store's files deleted: no store made in its folder"),
    ("a recorded folder without its store taken as deleted", "        if (!pack) return RecordedStore::unknown;\n",
     "        if (!pack) return RecordedStore::gone;\n",
     "a recorded store's files deleted (its lock left): the file kept"),
    ("the keep needing a default folder (no HOME)",
     "const bool fallback = rec_ok && probe.status == RecordedStore::unknown;",
     "const bool fallback = rec_ok && probe.status == RecordedStore::unknown && !default_store.empty();",
     "no default folder"),
    ("a lookup that failed taken as no store", "if (pack < 0) return RecordedStore::unknown;",
     "if (pack < 0) return RecordedStore::gone;",
     'out of reach (no access)', NO_ACCESS_CASE),
    ("a record with a control character taken",
     "if ((unsigned char)ch < 0x20 || (unsigned char)ch == 0x7f) return r;", ";",
     'a record with a NUL'),
    ("a relative record taken", "if (!std::filesystem::path(s.substr(9)).is_absolute()) return r;", "",
     'a relative record'),
    ("the writer taking a tab", "        if ((unsigned char)ch < 0x20 || (unsigned char)ch == 0x7f) return;\n",
     "        if (ch && false) return;\n",
     'a store folder with a tab', not WINDOWS),
    ("the lock kept when the record's store is out of reach",
     "            let_lock_go();", "            if (false) let_lock_go();",
     "the original lock is given back"),
    ("a head with id 0 mistaken for a different generation",
     "spirv_pack::kVersion && h[2] ? (int64_t)h[2] : -1;",
     "spirv_pack::kVersion ? (int64_t)h[2] : -1;",
     "ids zeroed"),
    ("the lock given back without a record",
     "            // Keep records whose store could not be opened;",
     "            if (!fallback && !rec_ok && !store_on && !default_store.empty()) let_lock_go();\n            // Keep records whose store could not be opened;",
     "the cache's lock held, as main"),
    ("a store whose index head is not whole opened (made again over its pack)",
     [("candidate.open_existing(rec.folder, rec.id)", "candidate.open(rec.folder)"),
      ("        if (pack_id < 0 || idx_id < 0 || pack_id != idx_id) return RecordedStore::unknown;\n", "")], None,
     "an empty index"),
    ("a Linux folder ending in a backslash recorded",
     [("        if (!given.empty() && given.back() == '\\\\') return std::string();\n", ""),
      ("        if (!where.empty() && where.back() == '\\\\') return std::string();\n", "")], None,
     'a store folder ending in a backslash', not WINDOWS),
    ("a spelling with .. recorded as given (Linux)",
     [("if (const std::filesystem::path c = std::filesystem::weakly_canonical(p, real); !real) p = c;", ";"),
      ("        else p = p.lexically_normal();", "")], None,
     'a store named through a folder removed later', not WINDOWS),
    ("a recorded store without its index opened (made again over its pack)",
     [("candidate.open_existing(rec.folder, rec.id)", "candidate.open(rec.folder)"),
      ("        if (at(dir / \"spirv.zidx\", fs::file_type::regular) <= 0) return RecordedStore::unknown;\n", ""),
      ("        if (pack_id < 0 || idx_id < 0 || pack_id != idx_id) return RecordedStore::unknown;\n", "")], None,
     'a recorded store without its index'),
    ("a relative folder recorded as given", "where = record_form(p.string());", "where = record_form(folder);",
     'a relative variable'),
    ("a recorded lookup waited for on the startup thread",
     "probe = probe_recorded_with_deadline(rec, default_store);", "probe = probe_recorded(rec, default_store);",
     "a blocked store lookup", not WINDOWS),
]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--cxx", default=shutil.which("clang++") or shutil.which("g++") or "c++")
    ap.add_argument("--source", default=str(ROOT / "gpu/vk/vk_progcache.cpp"))
    ap.add_argument("--no-variants", action="store_true")
    args = ap.parse_args()
    global RUNTIME_DIR
    found = shutil.which(args.cxx)
    RUNTIME_DIR = os.path.dirname(os.path.abspath(found)) if found else ""
    text = cut(args.source)
    with tempfile.TemporaryDirectory(prefix="store-record-") as tmp:
        exe = build(args.cxx, text, Path(tmp) / "build")
        bad = run_cases(exe, Path(tmp) / "cases")
        if bad:
            raise SystemExit("FAIL:\n  " + "\n  ".join(bad))
        if not args.no_variants:
            for i, (what, old, new, target, *runs) in enumerate(BROKEN):
                if runs and not runs[0]:
                    print("broken variant not run here (its case is of another system, or needs Linux and a user that is not root): " + what)
                    continue
                broken = text
                for o, n in (old if isinstance(old, list) else [(old, new)]):   # (a list: several places changed together)
                    if broken.count(o) != 1:
                        raise SystemExit("FAIL: broken variant '%s': its text is not once in the cut: %s" % (what, o))
                    broken = broken.replace(o, n)
                exe = build(args.cxx, broken, Path(tmp) / ("broken%d" % i))
                found = run_cases(exe, Path(tmp) / ("cases%d" % i))
                if not found:
                    raise SystemExit("FAIL: broken variant passes: " + what)
                mine = [f for f in found if target in f]   # (credited only when the case it names fails)
                if not mine:
                    raise SystemExit("FAIL: broken variant '%s' fails only other cases than its own (%s): %s" %
                                     (what, target, found[0][:200]))
                print("broken variant fails as it should: %s (%s)" % (what, mine[0][:160]))
    print("PASS: recorded stores reopen, unavailable stores use a warm fallback, and the primary cache survives")


if __name__ == "__main__":
    sys.exit(main())
