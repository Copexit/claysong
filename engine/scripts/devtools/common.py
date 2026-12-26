"""What the development tools share: the checkout, this PC's development folder (dev_home: everything the tools keep, apart
from the player's data), the RAM file system check and a file lock. Python's standard library only."""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time

try:
    import fcntl
except ImportError:   # (Windows: msvcrt's lock instead)
    fcntl = None
    import msvcrt

# (this PC's system, for paths and process reads: the checks set it to try the other system's. The lock below goes by the
# system Python runs on, whatever this says)
WINDOWS = os.name == "nt"
# (Windows: what goes to a pipe or a file is written in the ANSI code page there, which has no Δ, ≥ and the like the
# reports print (dev.py ab's measurements), and print raised UnicodeEncodeError: UTF-8, as on Linux. A console takes
# any character already)
if os.name == "nt":
    for _out in (sys.stdout, sys.stderr):
        if _out is not None and hasattr(_out, "reconfigure") and not _out.isatty():
            _out.reconfigure(encoding="utf-8", errors="replace")
SCRIPTS = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ROOT = os.path.dirname(SCRIPTS)
GB = float(1 << 30)
# (the game's program in a game folder, build_core::game_layout::program_name: started by the builder, never by a player)
GAME_EXE = "longshot-game.exe" if WINDOWS else "longshot-game"


def say(who, text, err=False):
    print("%s: %s" % (who, text), file=sys.stderr if err else sys.stdout, flush=True)


def die(who, text):
    sys.exit("%s: %s" % (who, text))


def dev_home():
    """This PC's development data, apart from the player's (LAYOUT lists it): CLAYSONG_DEV_HOME, else
    $XDG_DATA_HOME/claysong-dev (~/.local/share/claysong-dev; Windows %LOCALAPPDATA%\\claysong-dev). Data, not a cache: its
    bases and stores take hours to make again"""
    h = os.environ.get("CLAYSONG_DEV_HOME")
    if not h and WINDOWS:
        h = os.path.join(os.environ.get("LOCALAPPDATA") or os.path.join(os.path.expanduser("~"), "AppData", "Local"),
                         "claysong-dev")
    elif not h:
        h = os.path.join(os.environ.get("XDG_DATA_HOME") or os.path.join(os.path.expanduser("~"), ".local", "share"),
                         "claysong-dev")
    return os.path.normpath(h) if WINDOWS else h   # (D:/x as D:\x: the paths it gives a build read as one)


# (what dev_home() holds, as `dev.py paths` prints it; docs/dev/reference/build.md, Where dev data lives)
LAYOUT = (
    ("bases", "the shared bases, one per commit of main (`dev.py base`)"),
    ("tools-store", "tools.lock's build tools, one folder per tools.lock, and their downloads (`longshot-builder dev tools install`)"),
    ("store", "longshot-builder's stores every base and pack shares: compile/ (the objects), lifts/ (CLAYSONG_STORE)"),
    ("cargo", "the cargo target folders longshot-builder is compiled in, one per checkout (`dev.py builder`)"),
    ("target-shared", "the cargo target folders of build jobs and `dev.py test-changed`, one per checkout (cargoenv.py)"),
    ("sccache", "the compiler cache every checkout's cargo shares (SCCACHE_DIR, when sccache is installed)"),
    ("queue", "the job queue's history.jsonl, jobs' tmp/ and NVIDIA shader cache nvcache/ (CLAYSONG_QUEUE_STATE)"),
    ("config", "dev_build.json and job_queue.json: your settings for dev.py's builds and the queue"),
    ("builder-cache", "longshot-builder's per-user cache for every dev build (CLAYSONG_CACHE: runtimes, sources, tools), not a player's"),
    ("work", "`mise run build`'s and `dev.py rt`'s work folders, one per checkout (work-windows: the Windows game built on Linux)"),
    ("sdk", "the vendors' SDKs scripts/fetch.py downloads: ngx-linux, ngx-windows, ffx, xess, sl"),
    ("runs", "game runs' output: longshot_ctl.py's control runs, memtour.py's, cover.py's"),
    ("update", "`dev.py update`'s worktree, work folder, backups of the game folder and history"),
    ("tools", "tools the checks and profiling use: glslang, Tracy's capture tools"),
)


def old_places():
    """{folder or file in dev_home(): where the tools before dev_home() kept it}. `dev.py migrate` moves each into
    dev_home(), and until then dev_path reads it there. The old development folder (bases/, builder/) only while
    CLAYSONG_DEV_HOME is unset: when set, it was and is that folder"""
    if WINDOWS:
        local = os.path.join(os.environ.get("LOCALAPPDATA") or os.path.expanduser("~"), "Claysong")
        conf = os.path.join(os.environ.get("APPDATA") or os.path.expanduser("~"), "Claysong")
        old = {"": os.path.join(local, "dev"), "queue": os.path.join(local, "queue")}
    else:
        cache = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
        conf = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.join(os.path.expanduser("~"), ".config"),
                            "claysong")
        old = {"": os.path.join(cache, "claysong-dev"), "queue": os.path.join(cache, "claysong-queue")}
    # (these two files only: Tooling's sign-in and chat files share that folder and stay in it)
    for name in ("job_queue.json", "dev_build.json"):
        old["config/" + name] = os.path.join(conf, name)
    if os.environ.get("CLAYSONG_DEV_HOME"):
        del old[""]
    return old


def dev_path(rel):
    """dev_home()/rel (rel with /); while that is not there and its old place is (old_places: not migrated yet), that"""
    new = os.path.join(dev_home(), *rel.split("/"))
    if os.path.lexists(new):
        return new
    for part, old in sorted(old_places().items(), key=lambda x: -len(x[0])):
        if part and rel != part and not rel.startswith(part + "/"):
            continue
        rest = rel[len(part):].strip("/")
        p = os.path.join(old, *rest.split("/")) if rest else old
        return p if os.path.exists(p) else new
    return new


def work_dir(tree, windows=None):
    """A checkout's own work folder for `mise run build`, `dev.py builder` and `dev.py rt` (longshot-builder's --work): work/<checkout>
    (work-windows/ for the Windows game built on Linux, RX_TARGET=windows), keyed by the checkout's folder, so two checkouts
    (two agents) never build in one"""
    if windows is None:
        windows = not WINDOWS and os.environ.get("RX_TARGET", "").strip().lower() == "windows"
    tree = os.path.abspath(tree)
    name = re.sub(r"[^A-Za-z0-9._-]+", "-", os.path.basename(tree)) or "tree"
    key = "%s-%s" % (name, hashlib.sha1(os.path.normcase(tree).encode("utf-8")).hexdigest()[:8])
    return os.path.join(dev_home(), "work-windows" if windows else "work", key)


def config_file(name):
    """A settings file in dev_home()/config: job_queue.json, dev_build.json"""
    return dev_path("config/" + name)


def read_config(name):
    """A settings file's object, {} when it is missing or not one"""
    try:
        with open(config_file(name), encoding="utf-8") as f:
            c = json.load(f)
        return c if isinstance(c, dict) else {}
    except (OSError, ValueError):
        return {}


def mounts():
    try:
        with open("/proc/mounts") as f:
            return [(l.split()[1].replace("\\040", " "), l.split()[2]) for l in f if len(l.split()) >= 3]
    except OSError:
        return []


def on_ram(path, table=None):
    """The path is on a RAM file system (tmpfs, ramfs): never for builds, game folders or test output. table: a made-up
    mount table and a path of it as it is, on any OS (the test)"""
    if WINDOWS and table is None:
        return False
    p = os.path.realpath(path) if table is None else path
    best, kind = "", ""
    for mnt, fs in mounts() if table is None else table:
        if (p == mnt or p.startswith(mnt.rstrip("/") + "/")) and len(mnt) >= len(best):
            best, kind = mnt, fs
    return kind in ("tmpfs", "ramfs")


def disk_free_gb(path):
    try:
        return shutil.disk_usage(path).free / GB
    except OSError:
        return None


def ensure_dir(d):
    """d made when it isn't there yet. os.makedirs(d, exist_ok=True) on a folder that is already there still looks at each
    folder above it, and in the Beanstalk agent's Windows sandbox (an AppContainer that may open the folders it was given,
    not see the ones above them) those look missing: it climbs to C:\\ and fails there with "Access is denied"
    """
    if not os.path.isdir(d):
        os.makedirs(d, exist_ok=True)


FICLONE = 0x40049409   # (Linux's ioctl: dst shares src's blocks until either is written)


def clone(src, dst):
    """A copy of src at dst with its times and mode (shutil.copy2), made a copy-on-write clone where the file system has them
    (btrfs, XFS): a game folder or a work folder is copied in no time, and a write to the copy never touches the original. A
    plain copy elsewhere. Returns dst, as shutil's copy functions do"""
    if fcntl and not os.path.islink(src):
        try:
            with open(src, "rb") as s, open(dst, "wb") as d:
                fcntl.ioctl(d.fileno(), FICLONE, s.fileno())
            shutil.copystat(src, dst)
            return dst
        except OSError:
            pass
    return shutil.copy2(src, dst)


# (a work folder's top-level folder never copied into another: an older builder's game Rust, whose freshness cargo judges
# by paths. The builder now keeps the game's Rust in the store by its inputs' key and links it into work/rust/)
RUST_TARGET = ("rust-target",)


def copy_tree(src, dst, skip=()):
    """src's tree copied into dst (a new folder): copy-on-write clones of its files, its links as links, the top-level
    names in skip left out. The number of files"""
    n = 0
    for top, dirs, files in os.walk(src):
        rel = os.path.relpath(top, src)
        if rel == ".":
            dirs[:] = [x for x in dirs if x not in skip]
            files = [f for f in files if f not in skip]
        out = os.path.join(dst, rel) if rel != "." else dst
        os.makedirs(out, exist_ok=True)
        for x in list(dirs):
            p = os.path.join(top, x)
            if os.path.islink(p):   # (a symlink to a folder: a symlink, never walked)
                os.symlink(os.readlink(p), os.path.join(out, x))
                dirs.remove(x)
        for f in files:
            p, t = os.path.join(top, f), os.path.join(out, f)
            if os.path.islink(p):
                os.symlink(os.readlink(p), t)
            else:
                clone(p, t)
            n += 1
    return n



def organized_game(game):
    """Whether game is a folder longshot-builder organized (its data/image.bin): its logs and traces are then in
    diagnostics/logs/ and its crash records in diagnostics/bug-reports/ (gpu/vk/vk_paths.h organized_game and log_path,
    game/crates/longshot-game/src/layout.rs); a folder it did not organize keeps them in logs/ and bug-reports/"""
    return os.path.isfile(os.path.join(game, "data", "image.bin"))


def game_diagnostics(game, rel):
    """<game>/<rel> where the game writes rel ("logs", "bug-reports", or a path under them): under diagnostics/ in a folder
    longshot-builder organized"""
    parts = rel.split("/")
    return os.path.join(game, "diagnostics", *parts) if organized_game(game) else os.path.join(game, *parts)


def ago(sec):
    sec = int(sec)
    return "%d s" % sec if sec < 120 else "%d min" % (sec // 60) if sec < 7200 else "%.1f h" % (sec / 3600)


def output(who, cmd, cwd=ROOT):
    """A command's output; a failure stops the tool with what it said"""
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if r.returncode:
        sys.exit("%s: %s failed: %s" % (who, " ".join(cmd[:3]), (r.stderr or r.stdout).strip()[-400:]))
    return r.stdout.strip()


class Lock:
    """An exclusive lock on a file, waited for: flock, or msvcrt's on the file's first byte on Windows (its LK_LOCK gives up
    after 10 s, so a loop). waiting: said once when another holds it; wait=False: BlockingIOError instead of waiting. The job
    queue's .lock and a shared base's <base>.lock are taken this way by every version of these tools"""

    def __init__(self, path, waiting=None, wait=True):
        self.path, self.waiting, self.wait = path, waiting, wait

    def __enter__(self):
        os.makedirs(os.path.dirname(self.path), exist_ok=True)
        self.f = open(self.path, "a+")
        said = False
        while True:
            try:
                if fcntl:
                    fcntl.flock(self.f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                else:
                    self.f.seek(0)
                    msvcrt.locking(self.f.fileno(), msvcrt.LK_NBLCK, 1)
                return self
            except OSError:
                if not self.wait:
                    self.f.close()
                    raise BlockingIOError("%s is held" % self.path)
                if self.waiting and not said:
                    print(self.waiting, flush=True)
                    said = True
                if fcntl:
                    fcntl.flock(self.f, fcntl.LOCK_EX)
                    return self
                time.sleep(0.05)

    def __exit__(self, *exc):
        if not fcntl:
            try:
                self.f.seek(0)
                msvcrt.locking(self.f.fileno(), msvcrt.LK_UNLCK, 1)
            except OSError:
                pass
        self.f.close()
