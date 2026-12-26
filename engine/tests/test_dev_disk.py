"""`dev.py disk` (scripts/devtools/disk.py): the listing of what the development tools keep on disk and each rule of
--prune, on a made-up development folder and made-up checkouts. No build, no game, no real process looked at.

    python -I -B tests/test_dev_disk.py
"""
import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
import time
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from devtools import cargoenv, common, disk, jobqueue, packs  # noqa: E402

DAY = 86400


def write(path, data="x"):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write(data)
    return path


def age(path, days):
    """path and everything under it last used days ago"""
    t = time.time() - days * DAY
    for top, dirs, files in os.walk(path):
        for n in dirs + files:
            os.utime(os.path.join(top, n), (t, t))
    os.utime(path, (t, t))


def checkout(path):
    for f in ("scripts/dev.py", "Cargo.toml", ".jj/repo"):
        write(os.path.join(path, f))
    return path


class Disk(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="dev-disk-")
        self.addCleanup(shutil.rmtree, self.tmp, True)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAYSONG_", "XDG_"))}
        env.update(CLAYSONG_DEV_HOME=os.path.join(self.tmp, "home"), XDG_CACHE_HOME=os.path.join(self.tmp, "xdg"),
                   LOCALAPPDATA=os.path.join(self.tmp, "local"), CLAYSONG_QUEUE_DIR=os.path.join(self.tmp, "queue"))
        # (an older dev.py's compiled objects, outside the development folder, where this system's kept them)
        self.old_objects = (os.path.join(self.tmp, "local", "Claysong", "objects") if common.WINDOWS
                            else os.path.join(self.tmp, "xdg", "claysong-objects"))
        e = mock.patch.dict(os.environ, env, clear=True)
        e.start()
        self.addCleanup(e.stop)
        self.home = common.dev_home()
        projects = os.path.join(self.tmp, "projects")
        self.me, self.other = checkout(os.path.join(projects, "Claysong")), checkout(os.path.join(projects, "Claysong-b"))
        os.makedirs(os.path.join(projects, "notes"))   # (no checkout)
        r = mock.patch.object(disk, "ROOT", self.me)
        r.start()
        self.addCleanup(r.stop)

    def base(self, name, days, **b):
        d = os.path.join(self.home, "bases", name)
        write(os.path.join(d, "base.json"), json.dumps(dict({"commit": name * 4, "game_source": "g.nup"}, **b)))
        write(os.path.join(d, "game", "longshot-game"), "game" * 100)
        age(d, days)
        return d

    def entries(self):
        return disk.sized(disk.found())

    def by_path(self, entries):
        return {e["path"]: e for e in entries}

    def removed(self, opened=frozenset(), days=14):
        return {e["path"]: why for e, why in disk.removable(self.entries(), days, opened=opened)}

    def test_listing(self):
        """Every part named once, its kind, its checkout (by the names its folders have), a hard-linked file counted once"""
        base = self.base("aaa", 1)
        mine = os.path.join(self.home, "cargo", os.path.basename(packs.builder_target(self.me)))
        write(os.path.join(mine, "release", "longshot-builder"))
        theirs = os.path.join(self.home, "target-shared", os.path.basename(cargoenv.target_dir(self.other)))
        write(os.path.join(theirs, "debug", "x"))
        gone = os.path.join(self.home, "work", "Claysong-gone-12345678")
        write(os.path.join(gone, "build", "a.o"))
        rt = os.path.join(self.other, "build-linux", "rt-b")
        os.makedirs(rt)
        os.link(os.path.join(base, "game", "longshot-game"), os.path.join(rt, "longshot-game"))
        write(os.path.join(self.other, "build-linux", "longshot-builder"))   # (a program, not a folder: not listed)
        write(os.path.join(self.home, "builder-cache", "shader-store", "s.bin"))
        write(os.path.join(self.home, "store", "compile", "o"))
        write(os.path.join(self.home, "runs", "ab", "r.json"))
        write(os.path.join(self.home, "stores", "shaders", "x"))
        write(os.path.join(self.home, "tools-store", "k", "t"))
        got = self.by_path(self.entries())
        kinds = {p: e["kind"] for p, e in got.items()}
        self.assertEqual(kinds, {base: "base", mine: "target", theirs: "target", gone: "work", rt: "runtime",
                                 os.path.join(self.home, "builder-cache", "shader-store"): "store",
                                 os.path.join(self.home, "store"): "store", os.path.join(self.home, "runs"): "runs",
                                 os.path.join(self.home, "stores"): "old", os.path.join(self.home, "tools-store"): "other"})
        self.assertEqual((got[mine]["checkout"], got[theirs]["checkout"], got[rt]["checkout"]), (self.me, self.other, self.other))
        self.assertTrue(got[gone]["gone"])
        self.assertEqual(got[base]["size"] + got[rt]["size"], 400 + os.path.getsize(os.path.join(base, "base.json")))
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            disk.cmd_disk(mock.Mock(btrfs=False, prune=False))
        self.assertIn("in all (apparent sizes, a hard-linked file once", out.getvalue())
        self.assertIn("free on the development folder's disk", out.getvalue())

    def test_bases(self):
        """A base: removed when unused for the days, not the newest, named by no runtime here, not busy; an older
        dev.py's by the same rules (never because it is older), and only when no process has it open"""
        newest = self.base("new", 30)
        idle = self.base("idl", 40)
        recent = self.base("rec", 3)
        named = self.base("nam", 40)
        busy = self.base("bsy", 40)
        write(os.path.join(busy, packs.BUSY), "1 pack")
        age(busy, 40)
        older = os.path.join(self.home, "bases", "old")
        write(os.path.join(older, "base.json"), json.dumps({"commit": "o" * 40}))
        age(older, 40)
        older_recent = os.path.join(self.home, "bases", "old-recent")
        write(os.path.join(older_recent, "base.json"), json.dumps({"commit": "r" * 40}))
        age(older_recent, 3)
        older_busy = os.path.join(self.home, "bases", "old-busy")
        write(os.path.join(older_busy, "base.json"), json.dumps({"commit": "b" * 40}))
        write(os.path.join(older_busy, packs.BUSY), "1 pack")
        age(older_busy, 40)
        age(newest, 2)   # (the newest of them)
        write(os.path.join(self.other, "build-linux", "rt-b", "dev_packs.json"), json.dumps({"base": "nam" * 4}))
        got = self.removed()
        self.assertIn(idle, got)
        self.assertIn(older, got)
        for kept in (newest, recent, named, busy, older_recent, older_busy):
            self.assertNotIn(kept, got)
        self.assertNotIn(older, self.removed(opened={os.path.realpath(older)}), "a process has it open")
        self.assertNotIn(older, self.removed(opened=None), "can't tell what is open")

    def test_a_gone_checkout_s_folders(self):
        gone = os.path.join(self.home, "cargo", "Claysong-gone-0123456789ab")
        write(os.path.join(gone, "x"))
        fresh = os.path.join(self.home, "work", "Claysong-new-12345678")
        write(os.path.join(fresh, "x"))
        age(gone, 2)
        got = self.removed()
        self.assertIn("not here any more", got[gone])
        self.assertNotIn(fresh, got, "made a moment ago: kept")
        self.assertNotIn(gone, self.removed({os.path.realpath(gone)}), "a process runs in it: kept")
        self.assertNotIn(gone, self.removed(None), "processes unseen: kept")

    def test_old_data_once_idle(self):
        """stores/ (an older dev.py's shared shader cache: a checkout of it on this PC may still read it) only when unused
        for the days"""
        stores = os.path.join(self.home, "stores")
        write(os.path.join(stores, "shaders", "x"))
        self.assertNotIn(stores, self.removed())
        age(stores, 20)
        self.assertIn(stores, self.removed())

    def test_a_checkout_s_runtime_and_targets(self):
        """A runtime, target or work folder of a checkout here: removed only when unused for the days and no process
        has it open; a warm runtime in use is kept, and so is everything when processes can't be seen"""
        idle = os.path.join(self.other, "build-linux", "rt-b")
        write(os.path.join(idle, "cache", "longshot_programs.bin"))
        warm = os.path.join(self.me, "build-linux", "rt-Claysong")
        write(os.path.join(warm, "longshot-game"))
        recent = os.path.join(self.me, "build-linux", "game")
        write(os.path.join(recent, "x"))
        target = os.path.join(self.home, "target-shared", os.path.basename(cargoenv.target_dir(self.me)))
        write(os.path.join(target, "debug", "x"))
        for p in (idle, warm, target):
            age(p, 30)
        opened = {os.path.realpath(os.path.join(warm, "longshot-game"))}   # (the game started from it)
        got = self.removed(opened)
        self.assertIn(idle, got)
        self.assertIn(target, got)
        self.assertNotIn(warm, got)
        self.assertNotIn(recent, got)
        self.assertEqual(self.removed(None).keys() & {idle, target, warm}, set(), "processes unseen: nothing removed")
        self.assertNotIn(idle, self.removed(set(), days=60))
        self.assertTrue(disk.in_use(warm, {os.path.realpath(warm)}), "its cwd")
        self.assertFalse(disk.in_use(warm, {os.path.realpath(warm) + "-other/x"}))

    def test_never_a_store_or_runs(self):
        for p in ("builder-cache/store/x", "store/compile/o", "runs/ab/r"):
            write(os.path.join(self.home, p))
        age(self.home, 400)
        self.assertEqual(self.removed(), {})

    def run_prune(self, yes, opened=frozenset()):
        out = io.StringIO()
        with mock.patch.object(disk, "open_paths", lambda: opened), \
                mock.patch.object(disk, "storage_prune") as stores, contextlib.redirect_stdout(out):
            disk.cmd_disk(mock.Mock(btrfs=False, prune=True, yes=yes, older_than=14))
        return out.getvalue(), stores

    def test_prune_yes(self):
        """A dry run removes nothing; --yes removes what it listed, leaves a base whose lock a job holds and what lies
        outside the development folder, then prunes the stores; never while the job queue has a job"""
        idle, held = self.base("idl", 40), self.base("hld", 40)
        self.base("new", 1)
        rt = os.path.join(self.other, "build-linux", "rt-b")
        write(os.path.join(rt, "x"))
        age(rt, 30)
        outside = self.old_objects
        write(os.path.join(outside, "o"))
        age(outside, 30)
        out, stores = self.run_prune(False)
        self.assertIn(idle, out)
        self.assertIn("delete it by hand", out)
        self.assertTrue(os.path.isdir(idle) and os.path.isdir(rt))
        stores.assert_not_called()
        with common.Lock(held + ".lock"):
            out, stores = self.run_prune(True)
        self.assertFalse(os.path.exists(idle) or os.path.exists(rt))
        self.assertTrue(os.path.isdir(held) and os.path.isdir(outside))
        stores.assert_called_once()
        qdir = jobqueue.queue_dir(jobqueue.settings())
        jobqueue.write_ticket(qdir, {"name": "x", "pid": os.getpid(), "start": None, "state": "active"})
        with self.assertRaises(SystemExit):
            self.run_prune(True)
        self.assertTrue(os.path.isdir(held))

    def test_only_inside_its_folders(self):
        roots = disk.allowed_roots([self.me])
        self.assertTrue(disk.inside(os.path.join(self.me, "build-linux", "rt-x"), roots))
        self.assertTrue(disk.inside(os.path.join(self.home, "bases", "x"), roots))
        self.assertFalse(disk.inside(os.path.join(self.me, "host"), roots))
        self.assertFalse(disk.inside(self.home, roots))
        self.assertFalse(disk.inside(os.path.join(self.tmp, "xdg", "claysong-objects"), roots))

    def test_checkouts(self):
        """This one, the checkouts beside it, a base's source checkout; their folders' names as the tools make them"""
        src = checkout(os.path.join(self.home, "bases", "abc.src"))
        self.assertEqual(disk.checkouts(), [self.me, self.other, src])
        self.assertEqual(disk.keys_of(self.me), {os.path.basename(packs.builder_target(self.me)),
                                                 os.path.basename(cargoenv.target_dir(self.me)),
                                                 os.path.basename(common.work_dir(self.me, windows=False)),
                                                 os.path.basename(common.work_dir(self.me, windows=True))})


if __name__ == "__main__":
    unittest.main()
