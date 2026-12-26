"""`dev.py disk`: what the development tools keep on this PC's disk, its size and when each was last used, and what of it is
safe to remove. Python's standard library only; Linux and Windows.

    dev.py disk [--btrfs]                           the listing: the development folder's stores, bases, cargo target
                                                    folders and work folders, the checkouts' runtimes beside this one,
                                                    runs/; a total and the disk's free space
    dev.py disk --prune [--older-than DAYS] [--yes] what is safe to remove and why (a dry run); --yes removes it, then
                                                    has longshot-builder keep the stores within their budget

Sizes are apparent sizes from a walk of each folder, a hard-linked file counted once in the whole listing (where it is
listed first): a runtime's files hard-linked from its base count in the base. On btrfs, copy-on-write clones share their
blocks, so a clone counts in full in each folder; --btrfs adds what `btrfs filesystem du -s` says is each folder's own
(its exclusive bytes: what removing it frees, snapshots aside). A folder's last use is the newest time of it and its files.

What --prune removes (never a store: longshot-builder's `dev storage --prune` keeps those within the cache's budget, run
by --yes as its last step; never runs/; never anything outside the development folder and the checkouts' build-linux/ or
build-windows/):
  - what this dev.py reads no more, unused for --older-than days (a checkout of an older dev.py may still read it): the
    build tools and stores of dev.py before tools-store/ and store/ (builder/, stores/); older places outside the
    development folder are only listed, for you to delete;
  - the cargo target folders and work folders of a checkout no longer there (none beside this one, nor a base's source
    checkout, has its name and hash), unused for a day, that no running process has open;
  - a shared base unused for --older-than days (14), that is not the newest base, no runtime of a checkout here names
    (its dev_packs.json), no job holds (dev_packs.busy, its <base>.lock); a base an older dev.py built (no game_source in
    its base.json: a checkout of it may still build on it) by the same rules, newest or not, and only when no running
    process has it open;
  - a checkout's runtime (build-linux/rt-*, game/, dev-work/, vk-work/), cargo target folder or work folder, unused for
    --older-than days, that no running process has open, runs in or runs from. Where this process can't see every
    process (a PID namespace of its own: a sandbox or a container), none is.
--yes refuses while the job queue has a job.
"""
import argparse
import os
import shutil
import subprocess
import sys
import time

from . import cargoenv, common, jobqueue, packs

WHO = "dev.py disk"
ROOT = common.ROOT
DAY = 86400
DAYS = 14   # (--older-than's default)
GONE_DAYS = 1   # (a gone checkout's folders: unused this long, so a checkout made a moment ago elsewhere keeps its own)
# (a checkout's own build folders, in build-linux/ and build-windows/: its runtimes, `dev.py game`'s folder and the work
# folders of `dev.py game` and `vk`)
OWN_DIRS = ("build-linux", "build-windows")
OWN_NAMES = ("game", "dev-work", "vk-work")
# (the development folder's parts this lists one folder at a time, and the kind of each folder in them)
PER_FOLDER = (("bases", "base"), ("cargo", "target"), ("target-shared", "target"), ("work", "work"),
              ("work-windows", "work"), ("builder-cache", "store"))
WHOLE = (("store", "store"), ("runs", "runs"))
INIT_PID_NS = 0xEFFFFFFC   # (Linux's PROC_PID_INIT_INO: the PID namespace that sees every process)


def say(text):
    common.say(WHO, text)


def die(text):
    common.die(WHO, text)


def old_data():
    """[(path, what)]: data the tools of before kept and nothing reads now, there on this PC: the development folder's
    builder/ (the build tools before tools-store/) and stores/ (the objects, lifts and shared shader cache before store/),
    and the stores' older places outside it"""
    home = common.dev_home()
    found = [(os.path.join(home, "builder"), "the build tools before tools-store/"),
             (os.path.join(home, "stores"), "the compiled objects, lifts and shader cache before store/")]
    if common.WINDOWS:
        local = os.path.join(os.environ.get("LOCALAPPDATA") or os.path.expanduser("~"), "Claysong")
        found += [(os.path.join(local, "objects"), "the compiled objects of dev.py before the development folder"),
                  (os.path.join(local, "lifts"), "the lifts of dev.py before the development folder")]
    else:
        cache = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
        found += [(os.path.join(cache, "claysong-objects"), "the compiled objects of dev.py before the development folder"),
                  (os.path.join(cache, "claysong-lifts"), "the lifts of dev.py before the development folder")]
    return [(p, what) for p, what in found if os.path.isdir(p) and not os.path.islink(p)]


# ---- the checkouts ----

def is_checkout(d):
    """A Claysong checkout: its Cargo.toml and scripts/dev.py, under jj or git"""
    return (os.path.isfile(os.path.join(d, "scripts", "dev.py")) and os.path.isfile(os.path.join(d, "Cargo.toml"))
            and (os.path.exists(os.path.join(d, ".jj")) or os.path.exists(os.path.join(d, ".git"))))


def checkouts():
    """The checkouts there are: this one, the ones beside it, and the shared bases' source checkouts (<base>.src)"""
    root = ROOT
    found = [os.path.abspath(root)]
    parent = os.path.dirname(os.path.abspath(root))
    bases = common.dev_path("bases")
    for top in (parent, bases):
        for n in sorted(os.listdir(top)) if os.path.isdir(top) else ():
            d = os.path.join(top, n)
            if d not in found and os.path.isdir(d) and is_checkout(d):
                found.append(d)
    return found


def keys_of(tree):
    """The names a checkout's folders have in the development folder: its cargo target folders (cargo/, target-shared/)
    and its work folders (work/, work-windows/)"""
    return {os.path.basename(packs.builder_target(tree)), os.path.basename(cargoenv.target_dir(tree)),
            os.path.basename(common.work_dir(tree, windows=False)), os.path.basename(common.work_dir(tree, windows=True))}


# ---- the listing ----

def walk(path, seen):
    """(bytes, newest time) under path: apparent sizes, a file of several links counted once in seen (the whole
    listing's), links not followed"""
    try:
        st = os.lstat(path)
    except OSError:
        return 0, 0
    n, newest = 0, st.st_mtime
    for top, dirs, files in os.walk(path):
        for f in files + dirs:
            try:
                st = os.lstat(os.path.join(top, f))
            except OSError:
                continue
            newest = max(newest, st.st_mtime)
            if f in files and (st.st_dev, st.st_ino) not in seen:
                if st.st_nlink > 1:
                    seen.add((st.st_dev, st.st_ino))
                n += st.st_size
    return n, newest


def btrfs_exclusive(path):
    """`btrfs filesystem du -s --raw`'s exclusive bytes of path, or None (no btrfs, not btrfs, refused)"""
    exe = shutil.which("btrfs")
    if not exe:
        return None
    try:
        r = subprocess.run([exe, "filesystem", "du", "-s", "--raw", path], capture_output=True, text=True, timeout=600)
        return int(r.stdout.strip().splitlines()[-1].split()[1]) if r.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired, ValueError, IndexError):
        return None


def entry(path, kind, what="", checkout=None, **more):
    return dict(path=path, kind=kind, what=what, checkout=checkout, **more)


def found():
    """Every folder the listing names (entry()), unsized"""
    home, out, done = common.dev_home(), [], set()
    trees = checkouts()
    by_key = {k: t for t in trees for k in keys_of(t)}
    for part, kind in PER_FOLDER:
        top = common.dev_path(part)
        done.add(os.path.normcase(os.path.abspath(top)))
        for n in sorted(os.listdir(top)) if os.path.isdir(top) else ():
            p = os.path.join(top, n)
            if not os.path.isdir(p) or os.path.islink(p):
                continue
            if kind == "base":
                try:
                    b = packs.read_base(p)
                except (OSError, ValueError):
                    out.append(entry(p, "other", "a base's source checkout or a base not finished"))
                    continue
                out.append(entry(p, "base", "the base of %s" % b.get("commit", "?")[:12], base=b))
            elif kind == "store":
                out.append(entry(p, "store", "longshot-builder's cache: %s" % n))
            else:
                tree = by_key.get(n)
                out.append(entry(p, kind, "of %s" % tree if tree else "of a checkout not here any more", checkout=tree,
                                 gone=tree is None))
    for part, kind in WHOLE:
        p = common.dev_path(part)
        done.add(os.path.normcase(os.path.abspath(p)))
        if os.path.isdir(p):
            out.append(entry(p, kind, "longshot-builder's stores" if kind == "store" else "game runs' output"))
    old = old_data()
    done |= {os.path.normcase(os.path.abspath(p)) for p, _ in old}
    out += [entry(p, "old", what) for p, what in old]
    for n in sorted(os.listdir(home)) if os.path.isdir(home) else ():   # (the rest of the folder: listed, never pruned)
        p = os.path.join(home, n)
        if os.path.isdir(p) and not os.path.islink(p) and os.path.normcase(os.path.abspath(p)) not in done:
            out.append(entry(p, "other"))
    for tree in trees:
        for own in OWN_DIRS:
            top = os.path.join(tree, own)
            for n in sorted(os.listdir(top)) if os.path.isdir(top) else ():
                p = os.path.join(top, n)
                if os.path.isdir(p) and not os.path.islink(p) and (n.startswith("rt-") or n in OWN_NAMES):
                    out.append(entry(p, "runtime", "of %s" % tree, checkout=tree))
    return out


def sized(entries, btrfs=False):
    """entries with their "size", "used" (the newest time) and, with btrfs, "own" (btrfs_exclusive)"""
    seen = set()
    for e in entries:
        e["size"], e["used"] = walk(e["path"], seen)
        if btrfs:
            e["own"] = btrfs_exclusive(e["path"])
    return entries


# ---- what is safe to remove ----

def open_paths():
    """The real paths every process but this one has open, runs in or runs from (Linux's /proc: cwd, exe, fd/*), or None
    when this process can't see every process (another system, or a PID namespace of its own)"""
    if common.WINDOWS or not os.path.isdir("/proc"):
        return None
    try:
        if os.stat("/proc/self/ns/pid").st_ino != INIT_PID_NS:
            return None
    except OSError:
        return None
    me, out = os.getpid(), set()
    for pid in os.listdir("/proc"):
        if not pid.isdigit() or int(pid) == me:
            continue
        base = os.path.join("/proc", pid)
        links = [os.path.join(base, "cwd"), os.path.join(base, "exe")]
        try:
            links += [os.path.join(base, "fd", f) for f in os.listdir(os.path.join(base, "fd"))]
        except OSError:
            pass
        for symlink in links:
            try:
                out.add(os.readlink(symlink).replace(" (deleted)", ""))
            except OSError:
                pass
    return out


def in_use(path, opened):
    """Whether a path of opened (open_paths) is path or below it"""
    root = os.path.realpath(path)
    return any(p == root or p.startswith(root + os.sep) for p in opened)


def runtime_bases(entries):
    """The base commits a checkout's runtime names (its dev_packs.json "base")"""
    named = set()
    for e in entries:
        if e["kind"] == "runtime":
            made = packs.read_json(os.path.join(e["path"], "dev_packs.json")) or {}
            if isinstance(made.get("base"), str):
                named.add(made["base"])
    return named


def removable(entries, days=DAYS, now=None, opened=None):
    """[(entry, why)] of sized entries: the rules in this module's text, as coded here. opened: open_paths()'s set, or
    None (can't tell: no checkout's folder is removed)"""
    now = time.time() if now is None else now
    old = days * DAY
    bases = [e for e in entries if e["kind"] == "base" and "game_source" in e["base"]]
    newest = max(bases, key=lambda e: e["used"])["path"] if bases else None
    named = runtime_bases(entries)
    out = []
    for e in entries:
        idle = now - e["used"]
        ago = common.ago(idle)
        if e["kind"] == "old":
            if idle >= old:   # (a checkout of an older dev.py on this PC may still read it: stores/shaders)
                out.append((e, "nothing this dev.py reads, and unused for %s: %s" % (ago, e["what"])))
        elif e["kind"] == "base":
            b = e["base"]
            # (an older dev.py's base, without game_source, may still be built on or used by a checkout of it here:
            # the same rules as any base's, and no process may have it open)
            older = "game_source" not in b
            if (older or e["path"] != newest) and idle >= old and b.get("commit") not in named \
                    and not os.path.exists(os.path.join(e["path"], packs.BUSY)) \
                    and (not older or (opened is not None and not in_use(e["path"], opened))):
                out.append((e, "%s, unused for %s, no runtime here names it%s" % (
                    "a base an older dev.py built" if older else "not the newest base", ago,
                    ", and no process has it open" if older else "")))
        elif e["kind"] in ("target", "work") and e.get("gone"):
            if idle >= GONE_DAYS * DAY and opened is not None and not in_use(e["path"], opened):
                out.append((e, "its checkout is not here any more; unused for %s, and no process has it open" % ago))
        elif e["kind"] in ("target", "work", "runtime") and idle >= old and opened is not None \
                and not in_use(e["path"], opened):
            out.append((e, "unused for %s, and no process has it open" % ago))
    return out


def allowed_roots(trees):
    """The folders --prune may remove anything in: the development folder's parts it lists, and the checkouts' own build
    folders"""
    roots = [common.dev_home()] + [common.dev_path(part) for part, _ in PER_FOLDER + WHOLE]
    return [os.path.realpath(r) for r in roots] + [os.path.realpath(os.path.join(t, own)) for t in trees for own in OWN_DIRS]


def inside(path, roots):
    p = os.path.realpath(path)
    return any(p != r and p.startswith(r + os.sep) for r in roots)


def remove(e):
    """e's folder removed: a base under its lock (a job on it holds it), its lock file after. True when removed"""
    p = e["path"]
    if e["kind"] == "base":
        try:
            with common.Lock(p.rstrip("/" + os.sep) + ".lock", wait=False):
                shutil.rmtree(p)
        except BlockingIOError:
            say("%s is in use: left" % p)
            return False
        try:
            os.remove(p + ".lock")
        except OSError:
            pass
    else:
        shutil.rmtree(p)
    return True


def storage_prune():
    """longshot-builder's own pruning of its stores to their budget (`dev storage --prune`), through `dev.py builder`"""
    cmd = [sys.executable, "-I", os.path.join(common.SCRIPTS, "dev.py"), "builder", "--", "dev", "storage", "--prune",
           "--store", packs.store()]
    say("the stores: %s" % " ".join(cmd))
    if subprocess.call(cmd):
        say("longshot-builder dev storage --prune failed: the stores are left as they are")


# ---- the command ----

def gb(n):
    return "%7.1f GB" % (n / common.GB) if n is not None else "      ? GB"


def cmd_disk(a):
    entries = sized(found(), btrfs=a.btrfs)
    now = time.time()
    total = 0
    for e in sorted(entries, key=lambda e: -e["size"]):
        total += e["size"]
        own = " %s own" % gb(e.get("own")) if a.btrfs else ""
        print("%s%s  %-7s used %8s ago  %s%s" % (gb(e["size"]), own, e["kind"], common.ago(now - e["used"]), e["path"],
                                                 "  (%s)" % e["what"] if e["what"] else ""))
    free = common.disk_free_gb(common.dev_home())
    print("%s in all (apparent sizes, a hard-linked file once%s); %s free on the development folder's disk" % (
        gb(total).strip(), "; own: btrfs filesystem du -s's exclusive bytes" if a.btrfs else
        "; on btrfs a clone counts in full in each folder: --btrfs says what each holds alone",
        "%.1f GB" % free if free is not None else "? GB"))
    if not a.prune:
        return 0
    opened = open_paths()
    if opened is None:
        say("this process can't see every process (another system, or a PID namespace of its own): no checkout's "
            "runtime, target or work folder is pruned")
    trees = checkouts()
    roots = allowed_roots(trees)
    found_ = removable(entries, a.older_than, now, opened)
    gone = [(e, why) for e, why in found_ if inside(e["path"], roots)]
    for e, why in found_:
        if (e, why) not in gone:
            print("%s  %s  %s: outside the development folder, delete it by hand" % (gb(e["size"]), e["path"], why))
    for e, why in gone:
        print("%s  %s  %s" % (gb(e["size"]), e["path"], why))
    freed = sum(e["size"] for e, _ in gone)
    if not a.yes:
        print("%s to remove: `dev.py disk --prune --yes` removes it (the stores: longshot-builder's own `dev storage "
              "--prune`)" % gb(freed).strip() if gone else "nothing to remove")
        return 0
    qdir = jobqueue.queue_dir(jobqueue.settings())
    with common.Lock(os.path.join(qdir, ".lock"), waiting="%s: waiting for the job queue's lock" % WHO):
        jobs = jobqueue.read_tickets(qdir, clean=False)
        if jobs:
            die("the job queue has %d job(s): prune when `dev.py queue status` shows none" % len(jobs))
        for e, _ in gone:
            if remove(e):
                say("removed %s" % e["path"])
    storage_prune()
    return 0


def add_commands(sub):
    p = sub.add_parser("disk", help="what the development tools keep on disk, and what is safe to remove",
                       description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--btrfs", action="store_true", help="each folder's own bytes too (btrfs filesystem du -s)")
    p.add_argument("--prune", action="store_true", help="list what is safe to remove and why (a dry run)")
    p.add_argument("--older-than", type=float, default=DAYS, metavar="DAYS",
                   help="with --prune: unused for this many days (default %d)" % DAYS)
    p.add_argument("--yes", action="store_true", help="with --prune: remove it, then prune the stores to their budget")
    p.set_defaults(func=cmd_disk)
