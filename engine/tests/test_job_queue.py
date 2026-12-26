"""The job queue's rules (`dev.py queue`, scripts/devtools/jobqueue.py): what may run beside what, the order, and the
environment a job gets.

- A timed run and a build never run at the same time, whichever came first; a job never starts ahead of a waiting one it
  would hold up (a build behind a queued timed run waits; a shared game run behind a queued exclusive one waits).
- A timed run that uses no GPU lets shared game runs go beside it; timed runs of one group go one at a time.
- Priorities and aging (another version's tickets may carry one): a low ticket that waited an hour is at normal's level,
  never above high.
- A job's environment never gains an GAME_, RX_ or A64_ variable (switches a build reads: a variable naming the job would
  give every build its own keys, so no build took another's).
- The RAM file system check takes the longest mount holding a path.
- The queue's tickets are where every version of it looks (scripts/job_queue.py before dev.py): in
  $XDG_RUNTIME_DIR/claysong-queue as <pid>.json under .lock (Windows: %LOCALAPPDATA%\\Claysong\\queue\\tickets, which
  `dev.py migrate` leaves in place); the history in the development folder's queue/, job_queue.json read from its old
  place, ~/.config/claysong, until it is moved.
- With CLAYSONG_QUEUE_ONE_GAME=1 one game runs at a time: one shared slot, and every run with the game waits for a game no
  running job started (yours, or an ended job's), a build does not; off, a shared run starts beside yours.
- Two exclusive jobs run one after the other, two shared ones together (a real queue in a temporary folder).
- Windows: a cancelled job's command and its children end, so do those of a runner killed outright (the job object), and a
  command that ends by itself leaves what it started running.
- Linux: a cancelled job's processes end too, its command's and those that left its tree (a game whose supervisor a
  SIGTERM ended, one in a session of its own), never another job's; a command that ends by itself leaves what it started
  running.
- Windows protects a player as Linux does: a longshot-game.exe with no CLAYSONG_JOB is someone playing (a timed job waits,
  status names it), one under a job or preparing shaders is not, one whose memory can't be read counts as nobody's;
  a build outside the queue is a longshot-builder (CLAYSONG_QUEUE_HEAVY: a release's longshot-builder-<v>-<p> too), any
  case, or the cargo `dev.py builder` marks with CLAYSONG_HEAVY, that is not a job's. Checked on a made-up
  process table on any OS (the Windows code, its process reads stood in for), and on Windows with real processes.
- Windows: procs.proc_start sends no Ctrl+C, with common.WINDOWS patched off too, as Environment's test does (os.kill(pid,
  0) there is a Ctrl+C to the whole console: it ended run_all.py and the shell around it at once, without a word).
- A timed run's noise is its own stalls once systemd has moved its command into the job's scope (systemd-run --scope
  starts in the runner's cgroup), the PC's until then and without a scope: never the runner's cgroup's. Checked with a
  made-up command and cgroups on any OS.

python -I -B tests/test_job_queue.py
"""
import contextlib
import json
import io
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPT = os.path.join(ROOT, "scripts", "dev.py")
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from devtools import common, procs  # noqa: E402
from devtools import jobqueue as q  # noqa: E402

SLOTS = {"shared": 3, "build": 2, "light": 4}


def T(pid, name, mode, state="waiting", t=0, prio="normal", **k):
    gpu, cpu = q.MODES[mode]
    return dict(pid=pid, name=name, mode=mode, gpu=gpu, cpu=cpu, state=state, t=t, prio=prio, **k)


class ScopeUnit(unittest.TestCase):
    def test_two_jobs_of_one_name_in_one_process_get_scopes_of_their_own(self):
        # (dev.py packs builder runs longshot-builder's compile twice in one process: the first job's scope lived on
        # (an sccache server it started stays in it), and the second's systemd-run failed: "Unit ... was already
        # loaded", the build with it)
        a, b = T(4242, "longshot-builder", "build", t=100.0), T(4242, "longshot-builder", "build", t=160.5)
        self.assertNotEqual(q.scope_unit(a), q.scope_unit(b))
        self.assertEqual(q.scope_unit(a), q.scope_unit(dict(a)), "the same job: the same scope (cancel finds it)")


class Rules(unittest.TestCase):
    def test_timing_and_builds_never_together(self):
        ts = [T(1, "b0", "build", "active"), T(2, "fps", "timing", t=1)]
        self.assertIn("builds", q.blocker(ts[1], ts, 10, SLOTS))
        ts = [T(1, "fps", "timing", "active"), T(2, "b1", "build", t=1)]
        self.assertIn("timed run", q.blocker(ts[1], ts, 10, SLOTS))
        self.assertIsNone(q.blocker(ts[1], ts, 10, SLOTS, quiet=False))   # (CLAYSONG_QUEUE_QUIET=0)

    def test_timing_and_light_jobs_never_together(self):
        # (a test suite run as light beside a timed run took the PC into swap: the run's p99 went from 13 ms to 25)
        ts = [T(1, "checks", "light", "active"), T(2, "fps", "timing", t=1)]
        self.assertIn("checks", q.blocker(ts[1], ts, 10, SLOTS))
        ts = [T(1, "fps", "timing", "active"), T(2, "checks", "light", t=1)]
        self.assertIn("timed run", q.blocker(ts[1], ts, 10, SLOTS))
        self.assertIsNone(q.blocker(ts[1], ts, 10, SLOTS, quiet=False))
        ts = [T(1, "build-time", "timing-cpu", "active"), T(2, "checks", "light", t=1)]
        self.assertIn("timed run", q.blocker(ts[1], ts, 10, SLOTS))

    def test_no_jumping_ahead(self):
        ts = [T(1, "fps", "timing", t=1), T(2, "b1", "build", t=2)]
        self.assertIn("queued ahead", q.blocker(ts[1], ts, 10, SLOTS))
        ts = [T(1, "sh0", "shared", "active"), T(2, "excl", "gpu", t=1), T(3, "sh1", "shared", t=2)]
        self.assertIn("GPU", q.blocker(ts[1], ts, 10, SLOTS))
        self.assertIn("queued ahead", q.blocker(ts[2], ts, 10, SLOTS))
        ts[1]["ready"] = False   # (a ticket waiting while you play: it keeps its place but holds nobody up)
        self.assertIsNone(q.blocker(ts[2], ts, 10, SLOTS))

    def test_slots(self):
        ts = [T(i, "b%d" % i, "build", "active") for i in (1, 2)] + [T(3, "b3", "build", t=1)]
        self.assertIn("build slots", q.blocker(ts[2], ts, 10, SLOTS))
        self.assertIsNone(q.blocker(ts[2], ts, 10, dict(SLOTS, build=3)))
        ts = [T(i, "s%d" % i, "shared", "active") for i in (1, 2, 3)] + [T(4, "s4", "shared", t=1)]
        self.assertIn("shared GPU slots", q.blocker(ts[3], ts, 10, SLOTS))
        ts = [T(1, "g", "gpu", "active"), T(2, "checks", "light", t=1), T(3, "b", "build", t=2)]
        self.assertIsNone(q.blocker(ts[1], ts, 10, SLOTS))
        self.assertIsNone(q.blocker(ts[2], ts, 10, SLOTS))

    def test_timing_without_gpu_and_groups(self):
        ts = [T(1, "build-time", "timing-cpu", "active"), T(2, "shots", "shared", t=1), T(3, "fps", "timing", t=2)]
        self.assertIsNone(q.blocker(ts[1], ts, 10, SLOTS))
        self.assertIsNotNone(q.blocker(ts[2], ts, 10, SLOTS))   # (the GPU the shot run claimed, and the measuring one)
        ts = [T(1, "area-x-1", "timing", "active"), T(2, "area-x-2", "timing", t=1), T(3, "other-1", "timing", t=2)]
        self.assertIn("one timed run per group", q.blocker(ts[1], ts, 10, SLOTS))
        self.assertNotIn("per group", q.blocker(ts[2], ts, 10, SLOTS))   # (another group's: waits for the GPU only)
        self.assertEqual(q.group(T(9, "area-x-3", "timing")), "area-x")
        self.assertEqual(q.group(T(9, "fps-forestfolk", "timing", group="mine")), "mine")

    def test_priorities_and_aging(self):
        low_hour = q.rank(T(1, "x", "build", t=0, prio="low"), 3700)
        self.assertEqual(low_hour[0], 0)
        self.assertLess(q.rank(T(2, "y", "build", t=3000, prio="high"), 3700), low_hour)
        self.assertEqual(q.rank(T(3, "z", "build", t=0, prio="normal"), 99999)[0], 0)


class OneGame(unittest.TestCase):
    """CLAYSONG_QUEUE_ONE_GAME"""

    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.d, True)
        self.qdir = os.path.join(self.d, "q")
        self.s = dict(q.DEFAULTS, CLAYSONG_QUEUE_DIR=self.qdir, CLAYSONG_QUEUE_STATE=os.path.join(self.d, "s"),
                      CLAYSONG_QUEUE_SCOPE="0", CLAYSONG_QUEUE_ONE_GAME="1")
        p = mock.patch.dict(os.environ, {"CLAYSONG_QUEUE_PLAYING_FILE": ""})
        p.start()
        self.addCleanup(p.stop)

    def test_one_shared_slot(self):
        self.assertEqual(q.slots_now(self.s)["shared"], 1)
        self.assertEqual(q.slots_now(dict(self.s, CLAYSONG_QUEUE_ONE_GAME="0"))["shared"], 3)

    def test_whose_games_count(self):
        me = os.getpid()
        q.write_ticket(self.qdir, T(me, "run", "shared", "active", start=procs.proc_start(me), ns=procs.pidns()))
        for job, counts in (("", True), (str(me), False), ("999999", True), ("prepare", False), (None, False)):
            with mock.patch.object(q, "game_procs", return_value=[{"pid": 1, "name": "claysong", "job": job}]), \
                    mock.patch.object(q.time, "sleep"):
                self.assertEqual(q.foreign_game(self.s, self.qdir), counts, job)

    def run_beside(self, mode, one, looks):
        """Runs a job while game_procs answers looks in turn (a game of yours: True), then none; how many were used"""
        s = dict(self.s, CLAYSONG_QUEUE_ONE_GAME=one)
        left = list(looks)
        games = lambda s: [{"pid": 1, "name": "claysong", "job": ""}] if left and left.pop(0) else []
        ran = os.path.join(self.d, "ran")
        with mock.patch.object(q, "game_procs", games), mock.patch.object(q, "job_here", return_value=None), \
                mock.patch.object(q, "memory_short", return_value=None), mock.patch.object(q.time, "sleep"), \
                mock.patch.object(q, "job_env", lambda e, *a: dict(e)), contextlib.redirect_stderr(io.StringIO()) as err:
            rc = q.run("a", mode, [sys.executable, "-c", "open(%r, 'w').close()" % ran], s=s)
        self.assertEqual(rc, 0)
        self.assertTrue(os.path.exists(ran))
        return len(looks) - len(left), err.getvalue()

    def test_a_game_run_waits_for_yours(self):
        for mode in ("shared", "gpu"):
            used, err = self.run_beside(mode, "1", [True] * 6)
            self.assertEqual(used, 6, "%s: started while a game of yours ran" % mode)
            self.assertIn("a game runs", err)

    def test_it_is_looked_at_again_as_it_starts(self):
        used, _ = self.run_beside("shared", "1", [False, True, True])   # (none, then one that started meanwhile)
        self.assertEqual(used, 3)

    def test_builds_go_on_and_off_means_off(self):
        self.assertEqual(self.run_beside("build", "1", [True] * 6)[0], 0)
        self.assertEqual(self.run_beside("shared", "0", [True] * 6)[0], 0)


class NoiseOfARun(unittest.TestCase):
    QUIET = {"cpu": 3.0, "memory": 0.0, "io": 0.2, "load": 9.0, "strays": 0, "beside": [], "other_cpus": 6.0}

    def samples(self, n=5, **busy):
        return [dict(self.QUIET, t=float(i), swap_pages=1000, **busy) for i in range(n)]

    def test_quiet_pc(self):
        rec = q.noise_summary(self.samples())
        self.assertEqual(rec["swap_mb"], 0)
        self.assertEqual(rec["other_cpus_busy"], 6)
        self.assertEqual(q.noise_reasons(rec), [])

    def test_each_kind_of_noise(self):
        swapping = self.samples()
        for i, x in enumerate(swapping):
            x["swap_pages"] = 1000 + i * 20000   # (80,000 pages in 4 s: 78 MB/s)
        trickle = self.samples()
        for i, x in enumerate(trickle):
            x["swap_pages"] = 1000 + i * 300   # (an idle PC's few MB/s: no noise)
        self.assertEqual(q.noise_reasons(q.noise_summary(trickle)), [])
        # (swapping alone is no noise: the game's own size swaps the rest of the PC out while it stalls on nothing)
        self.assertEqual(q.noise_summary(swapping)["swap_mb_s"], 78.0)
        self.assertEqual(q.noise_reasons(q.noise_summary(swapping)), [])
        cases = [(self.samples(memory=3.6), "memory stalls"), (self.samples(cpu=40.0), "CPU stalls"),
                 (self.samples(io=30.0), "disk stalls"), (self.samples(other_cpus=85.0), "other CPUs 85% busy"),
                 (self.samples(strays=1), "builds outside"), (self.samples(beside=["gb-3-tests (light)"]), "gb-3-tests")]
        for samples, said in cases:
            reasons = q.noise_reasons(q.noise_summary(samples))
            self.assertEqual(len(reasons), 1, reasons)
            self.assertIn(said, reasons[0])

    def test_the_runs_own_stalls(self):
        # (a job's cgroup: its own PSI, read from <cgroup>/<kind>.pressure)
        with tempfile.TemporaryDirectory() as d:
            for kind, full in (("memory", 0.05), ("io", 0.23), ("cpu", 0.06)):
                with open(os.path.join(d, kind + ".pressure"), "w") as f:
                    f.write("some avg10=0.50 avg60=0.0 avg300=0.0 total=1\nfull avg10=%.2f avg60=0.0 avg300=0.0 total=1\n" % full)
            self.assertEqual(q.pressure("memory", "full", d), 0.05)
            self.assertEqual(q.pressure("cpu", "some", d), 0.5)
            n = q.Noise(None, None, d)
            n.sample()
            self.assertTrue(n.samples[0]["own"])
            self.assertEqual(n.samples[0]["io"], 0.23)

    def test_samples_written_for_the_caller(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "noise.jsonl")
            n = q.Noise(None, path)
            n.sample([42], ["b (build)"])
            n.sample()
            with open(path, encoding="utf-8") as f:
                rows = [json.loads(line) for line in f]
            self.assertEqual([r["strays"] for r in rows], [1, 0])
            rec = n.record()
            self.assertEqual(rec["builds_outside"], 1)
            self.assertEqual(rec["beside"], ["b (build)"])

    def run_timed(self, scoped, late=False):
        """The noise samples of a timed run (q.run, timing-cpu) on any OS: its command made up (pid 999999), and its
        cgroups, the runner's and the scope systemd-run asks for. systemd-run --scope starts in the runner's cgroup and
        runs the command once systemd has moved it into the scope: here by the time run() waits for it, or late, after
        the first sample (2 s)"""
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d, True)
        runner, noise = os.path.join(d, "user.slice", "session-2.scope"), os.path.join(d, "noise.jsonl")
        os.makedirs(runner)
        where, level, started = {999999: runner}, {runner: 2.0}, []   # (the command's cgroup; each cgroup's stalls)

        def until(n):   # (n samples written)
            end = time.time() + 20
            while time.time() < end:
                try:
                    with open(noise, encoding="utf-8") as f:
                        if f.read().count("\n") >= n:
                            return
                except OSError:
                    pass
                time.sleep(0.05)

        class Child:
            pid = 999999

            def __init__(self, cmd, **_):
                started.append(cmd)
                self.scope = None
                for a in cmd:
                    if a.startswith("--unit="):
                        self.scope = os.path.join(d, "app.slice", a[len("--unit="):] + ".scope")
                        os.makedirs(self.scope)
                        level[self.scope] = 3.0

            def wait(self, timeout=None):
                if self.scope and not late:
                    where[self.pid] = self.scope
                until(1)
                if self.scope and late:
                    where[self.pid] = self.scope
                    until(2)
                return 0

            def poll(self):
                return 0

        s = dict(q.DEFAULTS, CLAYSONG_QUEUE_DIR=os.path.join(d, "q"), CLAYSONG_QUEUE_STATE=os.path.join(d, "s"),
                 CLAYSONG_QUEUE_SCOPE="1" if scoped else "0")
        stalls = lambda kind="memory", line="full", cgroup=None: level.get(cgroup, 1.0)   # (no cgroup: the PC's)
        with contextlib.ExitStack() as st:
            for target, attr, value in (
                    (common, "WINDOWS", False), (q.subprocess, "Popen", Child), (q, "scope_ok", lambda: True),
                    (q, "cgroup_of", where.get), (q, "pressure", stalls),
                    (q, "job_here", lambda *a: None),   # (in a queue's job, as the suite may be, run() runs it directly)
                    (q, "user_playing", lambda s: False), (q, "slots_now", lambda s: SLOTS),
                    (q, "heavy_procs", lambda *a: []), (q, "memory_short", lambda s: None),
                    (q, "cpu_sets", lambda s: (None, None)), (q, "job_env", lambda environ, *a, **k: dict(environ)),
                    (q, "say", lambda text: None)):
                st.enter_context(mock.patch.object(target, attr, value))
            self.assertEqual(q.run("noise-x", "timing-cpu", ["game"], environ={}, s=s, noise_file=noise), 0)
        self.assertEqual(started[0][0] == "systemd-run", scoped)
        with open(noise, encoding="utf-8") as f:
            return [json.loads(line) for line in f if line.strip()]

    def test_a_runs_own_stalls_are_its_scopes(self):
        x = self.run_timed(scoped=True)[0]
        self.assertTrue(x["own"])
        self.assertEqual((x["cpu"], x["memory"], x["io"]), (3.0, 3.0, 3.0), "its scope's, not the runner's (2.0)")

    def test_the_pcs_stalls_until_systemd_has_moved_it(self):
        first, then = self.run_timed(scoped=True, late=True)[:2]
        self.assertEqual((first["own"], first["memory"]), (False, 1.0), "the PC's, not the runner's (2.0)")
        self.assertEqual((then["own"], then["memory"]), (True, 3.0), "its scope's, once it is there")

    def test_without_a_scope_the_pcs_stalls(self):
        x = self.run_timed(scoped=False)[0]
        self.assertFalse(x["own"])
        self.assertEqual((x["cpu"], x["memory"], x["io"]), (1.0, 1.0, 1.0), "the PC's, not the runner's (2.0)")


class Environment(unittest.TestCase):
    def test_no_lift_key_variables(self):
        with tempfile.TemporaryDirectory() as d:
            s = dict(q.DEFAULTS, CLAYSONG_QUEUE_STATE=d)
            base = {"PATH": "/usr/bin", "TMPDIR": d}
            for mode in q.MODES:
                env = q.job_env(base, "a-job", mode, s, 42)
                added = {k for k in env if k not in base and k.startswith(q.BUILD_SWITCH_PREFIXES)}
                self.assertEqual(added, set(), mode)
                self.assertEqual(env["CLAYSONG_JOB_NAME"], "a-job")
            # (Linux's rule; Windows' for a game the sandbox confines is the next test's)
            with mock.patch.object(common, "WINDOWS", False):
                self.assertIn("__GL_SHADER_DISK_CACHE_PATH", q.job_env(base, "g", "shared", s, 42))
                # (a build too: its shader preparation runs on the GPU, and must not fill the player's game's cache)
                self.assertEqual(q.job_env(base, "b", "build", s, 42)["__GL_SHADER_DISK_CACHE_PATH"],
                                 q.job_env(base, "g", "shared", s, 42)["__GL_SHADER_DISK_CACHE_PATH"])
            own = dict(base, __GL_SHADER_DISK_CACHE_PATH="/mine")
            self.assertEqual(q.job_env(own, "b", "build", s, 42)["__GL_SHADER_DISK_CACHE_PATH"], "/mine")

    def test_no_queue_nvidia_cache_for_a_game_the_windows_sandbox_confines(self):
        # (NVIDIA's Windows driver keeps its cache in the folder __GL_SHADER_DISK_CACHE_PATH names, and none at all in one it
        # cannot open: a game confined in its AppContainer cannot open the queue's, and keeps its cache in the container's own)
        with tempfile.TemporaryDirectory() as d:
            s = dict(q.DEFAULTS, CLAYSONG_QUEUE_STATE=d)
            base = {"TMPDIR": d}
            with mock.patch.object(common, "WINDOWS", True):
                for mode in ("shared", "gpu", "timing", "profile"):
                    self.assertNotIn("__GL_SHADER_DISK_CACHE_PATH", q.job_env(base, "g", mode, s, 42), mode)
                    self.assertNotIn("__GL_SHADER_DISK_CACHE_PATH", q.job_env(dict(base, HOS_SANDBOX="strict"), "g", mode, s, 42))
                    self.assertIn("__GL_SHADER_DISK_CACHE_PATH", q.job_env(dict(base, HOS_SANDBOX="0"), "g", mode, s, 42), mode)
                # (a build's shader preparation runs the game unconfined: the queue's folder, as before)
                self.assertIn("__GL_SHADER_DISK_CACHE_PATH", q.job_env(base, "b", "build", s, 42))
                own = dict(base, __GL_SHADER_DISK_CACHE_PATH="C:\\mine")
                self.assertEqual(q.job_env(own, "g", "shared", s, 42)["__GL_SHADER_DISK_CACHE_PATH"], "C:\\mine")
            with mock.patch.object(common, "WINDOWS", False):
                self.assertIn("__GL_SHADER_DISK_CACHE_PATH", q.job_env(base, "g", "shared", s, 42))

    def test_queue_shader_cache_policy(self):
        with tempfile.TemporaryDirectory() as d:
            s = dict(q.DEFAULTS, CLAYSONG_QUEUE_STATE=d)
            base = {"TMPDIR": d, "__GL_SHADER_DISK_CACHE_SKIP_CLEANUP": "1"}
            env = q.job_env(base, "b", "build", s, 42)
            self.assertEqual(env["__GL_SHADER_DISK_CACHE_SIZE"], str(10 << 30))
            self.assertNotIn("__GL_SHADER_DISK_CACHE_SKIP_CLEANUP", env)
            own = dict(base, __GL_SHADER_DISK_CACHE_PATH="/mine", __GL_SHADER_DISK_CACHE_SIZE="123")
            env = q.job_env(own, "b", "build", s, 42)
            self.assertEqual(env["__GL_SHADER_DISK_CACHE_SIZE"], "123")
            self.assertEqual(env["__GL_SHADER_DISK_CACHE_SKIP_CLEANUP"], "1")

    def test_shader_cache_creation_failure_stops_job(self):
        with tempfile.TemporaryDirectory() as d:
            cache = os.path.join(d, "unwritable", "cache")
            s = dict(q.DEFAULTS, CLAYSONG_QUEUE_STATE=d, CLAYSONG_QUEUE_NV_CACHE=cache)
            with mock.patch.object(common, "on_ram", return_value=False), \
                 mock.patch.object(q.os, "makedirs", side_effect=OSError("denied")):
                with self.assertRaises(SystemExit) as error:
                    q.job_env({"TMPDIR": d}, "b", "build", s, 42)
            self.assertIn(cache, str(error.exception))
            self.assertIn("denied", str(error.exception))

    def test_run_named_on_screen(self):
        # (a game run says what it tests under the version: desc, else what the run set, else the job's name; a build never)
        with tempfile.TemporaryDirectory() as d:
            s = dict(q.DEFAULTS, CLAYSONG_QUEUE_STATE=d)
            base = {"PATH": "/usr/bin", "TMPDIR": d}
            self.assertEqual(q.job_env(base, "ab-main", "timing", s, 42)["CLAYSONG_BUILD_NAME"], "ab-main")
            self.assertEqual(q.job_env(base, "ab-main", "timing", s, 42, "main, Forest Village")["CLAYSONG_BUILD_NAME"],
                             "main, Forest Village")
            own = dict(base, CLAYSONG_BUILD_NAME="mine")
            self.assertEqual(q.job_env(own, "g", "shared", s, 42)["CLAYSONG_BUILD_NAME"], "mine")
            self.assertNotIn("CLAYSONG_BUILD_NAME", q.job_env(base, "b", "build", s, 42))

    def test_ram_file_system(self):
        table = [("/", "btrfs"), ("/tmp", "tmpfs"), ("/tmp/disk", "ext4")]
        self.assertTrue(common.on_ram("/tmp/x", table))
        self.assertFalse(common.on_ram("/tmp/disk/x", table))
        self.assertFalse(common.on_ram("/tmpx", table))

    def test_places_every_version_shares(self):
        with tempfile.TemporaryDirectory() as d:
            env = {k: v for k, v in os.environ.items()
                   if not k.startswith(("CLAYSONG_QUEUE_", "XDG_")) and k != "CLAYSONG_DEV_HOME"}
            env.update(XDG_RUNTIME_DIR=os.path.join(d, "run"), XDG_CACHE_HOME=os.path.join(d, "cache"),
                       XDG_CONFIG_HOME=os.path.join(d, "config"), XDG_DATA_HOME=os.path.join(d, "data"),
                       LOCALAPPDATA=os.path.join(d, "local"), APPDATA=os.path.join(d, "roaming"))
            with mock.patch.dict(os.environ, env, clear=True), mock.patch.object(common, "WINDOWS", False):
                os.makedirs(os.path.join(d, "config", "claysong"))
                with open(os.path.join(d, "config", "claysong", "job_queue.json"), "w") as f:
                    json.dump({"CLAYSONG_QUEUE_BUILD_SLOTS": 3, "other": 1}, f)
                s = q.settings()
                self.assertEqual(s["CLAYSONG_QUEUE_BUILD_SLOTS"], "3")
                self.assertEqual(q.queue_dir(s), os.path.join(d, "run", "claysong-queue"))
                self.assertEqual(q.state_dir(s), os.path.join(d, "data", "claysong-dev", "queue"))
                os.makedirs(os.path.join(d, "cache", "claysong-queue"))   # (not migrated yet: read where it is)
                self.assertEqual(q.state_dir(s), os.path.join(d, "cache", "claysong-queue"))
                t = T(os.getpid(), "old-client", "build", "active", start=procs.proc_start(os.getpid()), ns=procs.pidns())
                q.write_ticket(q.queue_dir(s), t)
                self.assertTrue(os.path.isfile(os.path.join(q.queue_dir(s), "%d.json" % os.getpid())))
                self.assertEqual([x["name"] for x in q.read_tickets(q.queue_dir(s))], ["old-client"])
            with mock.patch.dict(os.environ, env, clear=True), mock.patch.object(common, "WINDOWS", True):
                s = q.settings()
                self.assertEqual(q.state_dir(s), os.path.join(d, "local", "claysong-dev", "queue"))
                self.assertEqual(q.queue_dir(s), os.path.join(d, "local", "Claysong", "queue", "tickets"))
                os.makedirs(os.path.join(d, "local", "claysong-dev", "queue"))   # (migrated: the tickets stay)
                self.assertEqual(q.queue_dir(s), os.path.join(d, "local", "Claysong", "queue", "tickets"))

    def test_cpu_sets(self):
        s = dict(q.DEFAULTS)
        self.assertEqual(q.cpu_list("0-2,5"), {0, 1, 2, 5})
        self.assertEqual(q.cpu_text({0, 1, 2, 5}), "0-2,5")
        self.assertEqual(q.cpu_sets(s, domains=[frozenset({0})]), (None, None))   # (one L3 domain: no pinning)


class InsideAJob(unittest.TestCase):
    """A process inside a job never queues again, whatever reached it: a ticket of its own would wait for jobs that wait for
    the job around it. On 2026-11-24 a build job ran `dev.py vk`, whose build environment dropped CLAYSONG_JOB on its way to
    `dev.py builder`; that queued longshot-builder's compile as a ticket, which waited behind a queued timed run, which
    waited for the build job to end: neither went on. Any queue's marker (main's, scripts/job_queue.py's GAME_STATUS_LOCK)
    says so, and so does a running job's ticket, any version's, whose runner or command is above the process"""
    CHAIN = [(300, 30), (200, 20), (100, 10), (1, 1)]   # (this process, its parent, ...: (pid, start))

    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.d, True)
        self.q = os.path.join(self.d, "q")
        self.s = dict(q.DEFAULTS, CLAYSONG_QUEUE_DIR=self.q)
        alive = mock.patch.object(q, "alive", return_value=True)   # (the made-up pids below: running)
        alive.start()
        self.addCleanup(alive.stop)

    def ticket(self, pid=200, start=20, name="outer", mode="build", state="active", **k):
        """A ticket as main's runner writes it: its own pid and start, its pid namespace, its command's pid and start"""
        t = T(pid, name, mode, state, start=start, ns=k.pop("ns", procs.pidns()), **k)
        q.write_ticket(self.q, t)
        return t

    def test_every_marker_a_queue_set(self):
        for k in q.JOB_MARKERS:
            self.assertTrue(q.inside_job({k: "x"}), k)
        self.assertIsNone(q.inside_job({"CLAYSONG_JOBS": "8", "CLAYSONG_JOB": " "}))   # (CLAYSONG_JOBS is the build's)
        self.assertEqual(q.inside_job({"CLAYSONG_JOB": "7", "CLAYSONG_JOB_NAME": "grsp"}), "grsp")

    def test_a_running_job_above(self):
        self.assertIsNone(q.job_above(self.q, self.CHAIN))   # (no ticket)
        self.ticket()   # (its runner: this process's parent)
        self.assertEqual(q.job_above(self.q, self.CHAIN)["name"], "outer")
        self.assertIsNone(q.job_above(self.q, [(300, 30), (150, 15), (1, 1)]))   # (another branch of the tree)

    def test_its_command_above(self):
        self.ticket(pid=999, start=99, child=100, child_start=10)
        self.assertEqual(q.job_above(self.q, self.CHAIN)["name"], "outer")

    def test_a_pid_used_again_or_another_namespace_is_not_it(self):
        self.ticket(start=21)
        self.assertIsNone(q.job_above(self.q, self.CHAIN))
        shutil.rmtree(self.q)
        # (this process in a made-up namespace: Windows has none, procs.pidns() is "" there and a ticket's can't be compared)
        with mock.patch.object(procs, "pidns", return_value="pid:[4026531836]"):
            self.ticket(ns="pid:[4026532001]")
            self.assertIsNone(q.job_above(self.q, self.CHAIN))

    def test_a_waiting_ticket_is_not_a_job(self):
        self.ticket(name="waits", mode="timing", state="waiting")
        self.assertIsNone(q.job_above(self.q, self.CHAIN))

    def test_unsure_is_inside(self):
        """A job runs and this process's parents can't be read: inside one, for all it can tell (directly, no ticket)"""
        self.ticket()
        self.assertIs(q.job_above(self.q, []), q.UNSURE)
        env = {k: v for k, v in os.environ.items() if k not in q.JOB_MARKERS}
        with mock.patch.dict(os.environ, env, clear=True), mock.patch.object(procs, "ancestors", return_value=None):
            self.assertEqual(q.job_here({}, self.s), (q.UNSURE["name"], {}))

    def test_job_here_gives_the_markers_back(self):
        env = {k: v for k, v in os.environ.items() if k not in q.JOB_MARKERS}
        with mock.patch.dict(os.environ, env, clear=True):
            self.assertIsNone(q.job_here({}, self.s))
            # (this process's own environment, when the one it would give its command dropped them: the build's)
            with mock.patch.dict(os.environ, {"CLAYSONG_JOB": "42", "CLAYSONG_JOB_NAME": "grsp-v1"}):
                self.assertEqual(q.job_here({}, self.s), ("grsp-v1", {"CLAYSONG_JOB": "42", "CLAYSONG_JOB_NAME": "grsp-v1"}))
            # (none left anywhere: the running job above it, its markers made from its ticket)
            with mock.patch.object(procs, "ancestors", return_value=self.CHAIN):
                self.ticket(name="grsp-v1")
                self.assertEqual(q.job_here({}, self.s), ("grsp-v1", {"CLAYSONG_JOB": "200", "CLAYSONG_JOB_NAME": "grsp-v1",
                                                                      "CLAYSONG_JOB_MODE": "build"}))

    def test_run_inside_carries_the_markers(self):
        """run() inside a job runs its command directly, with the job's markers though environ dropped them (build.py's
        environment does), and writes no ticket: what that command runs knows it is inside a job too"""
        env = {k: v for k, v in os.environ.items() if k not in q.JOB_MARKERS}
        env.update(CLAYSONG_JOB="42", CLAYSONG_JOB_NAME="grsp-v1", CLAYSONG_JOB_MODE="build")
        given = {k: v for k, v in env.items() if k not in q.JOB_MARKERS}
        with mock.patch.dict(os.environ, env, clear=True), \
                mock.patch.object(q.subprocess, "call", return_value=0) as call, \
                mock.patch.object(q, "write_ticket", side_effect=AssertionError("a ticket inside a job")), \
                contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(q.run("vk-x", "light", ["true"], environ=given, s=self.s), 0)
        got = call.call_args.kwargs["env"]
        self.assertEqual((got["CLAYSONG_JOB"], got["CLAYSONG_JOB_NAME"]), ("42", "grsp-v1"))


@unittest.skipIf(os.name == "nt", "the shell commands below")
class NoTicketInsideAJob(unittest.TestCase):
    """Real processes: a job started by main's runner (only its ticket, as main writes it: this test process stands in
    for the runner) runs `env -i ... sh -c 'dev.py queue run inner ...'`, every marker gone, while a timed run waits in
    the queue for that job to end. The inner run starts at once, directly, and writes no ticket; before, it queued behind
    the timed run and neither ever went on (here: the time limit)"""

    def test_through_env_and_sh(self):
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d, True)
        qdir, me = os.path.join(d, "q"), os.getpid()
        q.write_ticket(qdir, T(me, "outer", "build", "active", start=procs.proc_start(me), ns=procs.pidns(), t=0,
                               since=time.time(), cmd="env SNAP=x sh verify.sh", cwd=d))
        # (a timed run queued after it: it waits for the build to end; a build queued after it would wait for it. Its
        # runner: this process too, so that it reads as alive)
        with open(os.path.join(qdir, "b3.json"), "w") as f:
            json.dump(T(me, "meas-b3", "timing", "waiting", start=None, ns=procs.pidns(), t=1), f)
        ran = os.path.join(d, "ran")
        inner = "exec %s -I %s queue run inner --mode build -- %s -c \"open('%s', 'w').write('ok')\"" % (
            sys.executable, SCRIPT, sys.executable, ran)
        env = ["PATH=" + os.environ.get("PATH", ""), "HOME=" + d, "TMPDIR=" + d, "CLAYSONG_QUEUE_DIR=" + qdir,
               "CLAYSONG_QUEUE_STATE=" + os.path.join(d, "s"), "CLAYSONG_QUEUE_SCOPE=0"]
        r = subprocess.run(["env", "-i"] + env + ["sh", "-c", inner], capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("inside job outer", r.stderr)
        with open(ran) as f:
            self.assertEqual(f.read(), "ok")
        self.assertEqual(sorted(t["name"] for t in q.read_tickets(qdir, clean=False)), ["meas-b3", "outer"])


@unittest.skipIf(os.name == "nt", "the shell commands below")
class RealQueue(unittest.TestCase):
    def run_two(self, mode):
        with tempfile.TemporaryDirectory() as d:
            env = dict(os.environ, CLAYSONG_QUEUE_DIR=os.path.join(d, "q"), CLAYSONG_QUEUE_STATE=os.path.join(d, "s"),
                       CLAYSONG_QUEUE_SCOPE="0", CLAYSONG_QUEUE_MIN_FREE_GB="0", CLAYSONG_QUEUE_MAX_PRESSURE="100",
                       CLAYSONG_QUEUE_MAX_SWAP_GB="100000")
            for k in q.JOB_MARKERS:   # (every marker: one left makes the queue run the jobs directly, as inside a job)
                env.pop(k, None)
            marks = os.path.join(d, "marks")
            cmd = lambda n: [sys.executable, "-I", SCRIPT, "queue", "run", n, "--mode", mode, "--",
                             sys.executable, "-c", "import time; f=open(%r, 'a'); f.write('%s+ %%f\\n' %% time.time()); "
                             "f.flush(); time.sleep(1.5); f.write('%s- %%f\\n' %% time.time())" % (marks, n, n)]
            a = subprocess.Popen(cmd("a"), env=env, stderr=subprocess.DEVNULL)
            time.sleep(0.4)
            b = subprocess.Popen(cmd("b"), env=env, stderr=subprocess.DEVNULL)
            self.assertEqual((a.wait(30), b.wait(30)), (0, 0))
            with open(marks) as f:
                t = {line.split()[0]: float(line.split()[1]) for line in f}
            # (the two ran at once: their spans overlap. On a loaded machine b can reach the queue before a, so which one
            # started first is not asked)
            return max(t["a+"], t["b+"]) < min(t["a-"], t["b-"])

    def test_exclusive_one_at_a_time_shared_together(self):
        self.assertFalse(self.run_two("gpu"))
        self.assertTrue(self.run_two("shared"))


class WindowsPlayers(unittest.TestCase):
    """The Windows code over a made-up process table: Toolhelp's (pid: parent, program) and each process's command line and
    environment as its PEB holds them. Main returned "nobody" on Windows whatever ran"""
    PROCS = {   # (pid: (parent, program, command line, environment block; None: its memory can't be read))
        4: (0, "System", None, None),
        40: (4, "longshot-game.exe", '"C:\\Games\\Claysong\\longshot-game.exe"', "=C:=C:\\Games\0PATH=C:\\x\0"),
        41: (4, "Longshot.exe", "longshot-game.exe --x", "CLAYSONG_JOB=fps\0PATH=C:\\x\0"),
        42: (4, "longshot-game.exe", "longshot-game.exe --prepare-shaders", "PATH=C:\\x\0"),
        43: (4, "longshot-game.exe", None, None),
        50: (4, "longshot-builder.exe", 'longshot-builder.exe build --game g.nup --out C:\\g', "PATH=C:\\x\0"),
        51: (4, "longshot-builder.exe", "longshot-builder.exe build", "CLAYSONG_JOB=b1\0"),
        52: (4, "python.exe", "python.exe -c pass", "PATH=C:\\x\0"),
        53: (60, "Claysong-Builder.exe", "longshot-builder.exe compile", "PATH=C:\\x\0"),
        54: (4, "longshot-builder-nightly-80-ab12-windows-x64.exe", "x build", "PATH=C:\\x\0"),   # (a release's name)
        55: (4, "cargo.exe", "cargo build -p longshot-builder", "CLAYSONG_HEAVY=cargo\0"),   # (dev.py builder's)
        56: (4, "cargo.exe", "cargo test", "PATH=C:\\x\0"),   # (anyone else's cargo: no build of ours)
        60: (4, "cmd.exe", "cmd /c x", "PATH=C:\\x\0"),
        61: (60, "notepad.exe", "notepad", "PATH=C:\\x\0"),
        62: (61, "conhost.exe", "conhost", "PATH=C:\\x\0"),   # (61 is a pid used again: started before its "parent")
    }
    BORN = {60: 10, 61: 15, 53: 20, 62: 1}

    def setUp(self):
        self.read = []
        self.PROCS = dict(self.PROCS)

        def params(pid):
            self.read.append(pid)
            p = self.PROCS.get(pid)
            return None if p is None or p[2] is None else (p[2], p[3] + "\0")
        split = lambda cmd: [a.strip('"') for a in cmd.split()]   # (CommandLineToArgvW enough for these)
        self.patches = [mock.patch.object(common, "WINDOWS", True),
                        mock.patch.object(procs, "_win_snapshot", lambda: {k: v[:2] for k, v in self.PROCS.items()}),
                        mock.patch.object(procs, "_win_params", params),
                        mock.patch.object(procs, "_win_split", split),
                        mock.patch.object(procs, "_win_start", lambda pid: self.BORN.get(pid, 0) if pid in self.PROCS else None),
                        mock.patch.dict(os.environ, {"CLAYSONG_QUEUE_PLAYING_FILE": ""})]
        for m in self.patches:
            m.start()
        self.s = dict(q.DEFAULTS)

    def tearDown(self):
        for m in reversed(self.patches):
            m.stop()

    def test_games(self):
        games = {g["pid"]: g["job"] for g in q.game_procs(self.s)}
        self.assertEqual(games, {40: "", 41: "fps", 42: "prepare", 43: None})
        self.assertFalse({4, 52, 60, 61} & set(self.read), "only the games' and the builders' memory is read")
        self.assertEqual(procs.env_of(40), {"PATH": "C:\\x"}, "the block's =C: entries are no variables")

    def test_playing(self):
        with mock.patch.object(q.time, "sleep"):
            self.assertTrue(q.user_playing(self.s), "a longshot-game.exe of nobody's job: someone is playing")
            del self.PROCS[40]
            self.assertFalse(q.user_playing(self.s), "a job's game, shader preparation, an unreadable one: nobody")

    def test_status(self):
        out = io.StringIO()
        with mock.patch.object(q, "read_tickets", lambda *a, **k: []), \
                contextlib.redirect_stdout(out):
            q.status(self.s)
        self.assertIn("playing: longshot-game.exe (pid 40)", out.getvalue())
        self.assertIn("game: Longshot.exe pid 41 under job fps", out.getvalue())
        self.assertIn("a build outside the queue: pid 50", out.getvalue())

    def test_builds_outside(self):
        self.assertEqual(q.heavy_procs(self.s), [50, 53, 54, 55])
        self.assertEqual(q.heavy_procs(self.s, procs.tree(60)), [50, 54, 55], "a job's tree is its own")

    def test_tree(self):
        self.assertEqual(sorted(procs.tree(60)), [53, 60, 61], "61's 62 is older than 61: a pid used again")


@unittest.skipUnless(os.name == "nt", "Windows' processes")
class WindowsPlayersReal(unittest.TestCase):
    """Real processes: a copy of ping.exe named longshot-game.exe, with and without CLAYSONG_JOB, read through Toolhelp and PEB"""
    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.exe = os.path.join(self.d, "longshot-game.exe")
        shutil.copy(os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "PING.EXE"), self.exe)
        self.procs = []

    def tearDown(self):
        for p in self.procs:
            p.kill()
            p.wait()
        shutil.rmtree(self.d, ignore_errors=True)

    def start(self, job=None, args=("-n", "60", "127.0.0.1"), exe=None):
        """Without the CLAYSONG_JOB of a suite the queue runs (dev.py queue run), with job's when given"""
        env = {k: v for k, v in os.environ.items() if k != "CLAYSONG_JOB"}
        if job:
            env["CLAYSONG_JOB"] = job
        p = subprocess.Popen([exe or self.exe, *args], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.procs.append(p)
        return p.pid

    def test_a_game_and_a_jobs_game(self):
        mine, jobs = self.start(), self.start(job="probe")
        time.sleep(0.5)
        s = dict(q.DEFAULTS)
        games = {g["pid"]: g for g in q.game_procs(s)}
        self.assertEqual((games[mine]["job"], games[jobs]["job"]), ("", "probe"))
        self.assertEqual(procs.argv_of(jobs)[1:], ["-n", "60", "127.0.0.1"])
        with mock.patch.dict(os.environ, {"CLAYSONG_QUEUE_PLAYING_FILE": ""}):
            self.assertTrue(q.user_playing(s))
        self.assertIn(jobs, procs.tree(os.getpid()), "the test's own children are in its tree")

    def test_a_build_outside_the_queue(self):
        # (a program named longshot-builder.exe: Windows' own ping under that name, which runs for a minute)
        exe = os.path.join(self.d, "longshot-builder.exe")
        shutil.copyfile(self.exe, exe)
        build, jobs = self.start(exe=exe), self.start(job="b1", exe=exe)
        time.sleep(0.5)
        self.assertIn(build, q.heavy_procs(dict(q.DEFAULTS)))
        self.assertNotIn(build, q.heavy_procs(dict(q.DEFAULTS), procs.tree(os.getpid())))
        self.assertNotIn(jobs, q.heavy_procs(dict(q.DEFAULTS)), "a job's build is the job's")


@unittest.skipUnless(os.name == "nt", "Windows' job object")
class WindowsTree(unittest.TestCase):
    """On Windows a job's command and what it starts end with the job (a real queue in a temporary folder): cancel ends the
    command's own children too, so does a runner killed outright (its job object), and a command that ends by itself leaves
    what it started running. Before the job object a cancelled job's children ran on: builds and games beside the next job"""
    GRAND = ("import os, sys, time; open(sys.argv[1] + '.tmp', 'w').write(str(os.getpid())); "
             "os.replace(sys.argv[1] + '.tmp', sys.argv[1]); time.sleep(120)")

    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.env = dict(os.environ, CLAYSONG_QUEUE_DIR=os.path.join(self.d, "q"), CLAYSONG_QUEUE_STATE=os.path.join(self.d, "s"),
                        CLAYSONG_QUEUE_SCOPE="0", CLAYSONG_QUEUE_MIN_FREE_GB="0", CLAYSONG_QUEUE_MAX_PRESSURE="100",
                        CLAYSONG_QUEUE_MAX_SWAP_GB="100000")
        for k in q.JOB_MARKERS:   # (every marker: one left makes the queue run the jobs directly, as inside a job)
            self.env.pop(k, None)
        self.pidfile = os.path.join(self.d, "grandchild")
        self.grand = None

    def tearDown(self):
        if self.grand and procs._win_start(self.grand) is not None:
            subprocess.run(["taskkill", "/F", "/PID", str(self.grand)], capture_output=True)
        subprocess.run(["cmd", "/c", "rmdir", "/s", "/q", self.d], capture_output=True)

    def start(self, waits):
        """A runner whose command starts a grandchild, then waits for it (waits) or ends at once; the grandchild's pid"""
        inner = "import subprocess, sys; p = subprocess.Popen([sys.executable, '-c', %r, %r])%s" % (
            self.GRAND, self.pidfile, "; p.wait()" if waits else "")
        runner = subprocess.Popen([sys.executable, "-I", SCRIPT, "queue", "run", "tree", "--mode", "light", "--",
                                   sys.executable, "-c", inner], env=self.env, stderr=subprocess.DEVNULL)
        for _ in range(200):
            if os.path.exists(self.pidfile):
                break
            time.sleep(0.1)
        with open(self.pidfile) as f:
            self.grand = int(f.read())
        return runner

    def gone(self, pid):
        for _ in range(50):
            if procs._win_start(pid) is None:
                return True
            time.sleep(0.1)
        return False

    def test_cancel_ends_the_commands_children(self):
        runner = self.start(waits=True)
        subprocess.run([sys.executable, "-I", SCRIPT, "queue", "cancel", "tree"], env=self.env, capture_output=True, check=True)
        runner.wait(20)
        self.assertTrue(self.gone(self.grand), "the cancelled job's grandchild still runs")

    def test_a_runner_killed_outright_ends_them(self):
        runner = self.start(waits=True)
        runner.kill()   # (TerminateProcess: no finally runs, as cancel's os.kill did; only the job object is left to act)
        runner.wait(20)
        self.assertTrue(self.gone(self.grand), "a killed runner's grandchild still runs")

    def test_a_command_that_ends_leaves_what_it_started(self):
        runner = self.start(waits=False)
        self.assertEqual(runner.wait(30), 0)
        time.sleep(1)
        self.assertIsNotNone(procs._win_start(self.grand), "the job's end took what its command left running")


@unittest.skipIf(os.name == "nt", "Linux's processes (Windows: WindowsTree)")
class PosixTree(unittest.TestCase):
    """On Linux a cancelled job's processes end too, wherever they went (a real queue in a temporary folder). The command
    stands in for claysong_bridge.py's supervisor: a python that a SIGTERM ends before it stops the game it started. Main
    stopped the runner and its command only, so the game ran on as an orphan, its job gone from the queue, holding the GPU
    and memory the next job waited for. A game in a session of its own ends as well; a process of another job, and what a
    command that ended by itself left running, go on"""
    GRAND = ("import os, sys, time; open(sys.argv[1] + '.tmp', 'w').write(str(os.getpid())); "
             "os.replace(sys.argv[1] + '.tmp', sys.argv[1]); time.sleep(120)")

    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.env = dict(os.environ, CLAYSONG_QUEUE_DIR=os.path.join(self.d, "q"), CLAYSONG_QUEUE_STATE=os.path.join(self.d, "s"),
                        CLAYSONG_QUEUE_SCOPE="0", CLAYSONG_QUEUE_MIN_FREE_GB="0", CLAYSONG_QUEUE_MAX_PRESSURE="100",
                        CLAYSONG_QUEUE_MAX_SWAP_GB="100000", CLAYSONG_QUEUE_MIN_DISK_GB="0")
        for k in [k for k in self.env if k == "CLAYSONG_JOB" or k.startswith("CLAYSONG_JOB_")]:
            del self.env[k]
        self.pidfile = os.path.join(self.d, "grandchild")
        self.kids = []   # ((pid, start) to end after the test, whatever it found)

    def tearDown(self):
        for pid, born in self.kids:
            if procs.proc_start(pid) == born:
                try:
                    os.kill(pid, 9)
                except OSError:
                    pass
        shutil.rmtree(self.d, ignore_errors=True)

    def start(self, waits=True, detach=False):
        """A runner whose command starts a game (a grandchild, in a new session when detach), then waits for it (waits) or
        ends at once; the runner, and the grandchild's (pid, start)"""
        inner = "import subprocess, sys; p = subprocess.Popen([sys.executable, '-c', %r, %r], start_new_session=%r)%s" % (
            self.GRAND, self.pidfile, detach, "; p.wait()" if waits else "")
        runner = subprocess.Popen([sys.executable, "-I", SCRIPT, "queue", "run", "tree", "--mode", "light", "--",
                                   sys.executable, "-c", inner], env=self.env, stderr=subprocess.DEVNULL)
        for _ in range(200):
            if os.path.exists(self.pidfile):
                break
            time.sleep(0.1)
        with open(self.pidfile) as f:
            grand = int(f.read())
        self.kids.append((grand, procs.proc_start(grand)))
        return runner, self.kids[-1]

    @staticmethod
    def running(pid, born):
        """The process is there and not a zombie (one that ended and waits for its parent)"""
        try:
            with open("/proc/%d/stat" % pid) as f:
                state = f.read().rsplit(")", 1)[1].split()[0]
        except (OSError, IndexError):
            return False
        return state not in ("Z", "X") and procs.proc_start(pid) == born

    def gone(self, grand):
        for _ in range(150):
            if not self.running(*grand):
                return True
            time.sleep(0.1)
        return False

    def cancel(self, runner):
        subprocess.run([sys.executable, "-I", SCRIPT, "queue", "cancel", "tree"], env=self.env, capture_output=True, check=True)
        runner.wait(30)

    def test_cancel_ends_the_game_its_supervisor_started(self):
        runner, grand = self.start()
        self.cancel(runner)
        self.assertTrue(self.gone(grand), "the cancelled job's game still runs")

    def test_cancel_ends_a_game_in_a_session_of_its_own(self):
        runner, grand = self.start(detach=True)
        self.cancel(runner)
        self.assertTrue(self.gone(grand), "the cancelled job's game, in a session of its own, still runs")

    def test_cancel_leaves_another_jobs_process(self):
        other = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(120)"],
                                 env=dict(self.env, CLAYSONG_JOB="1", CLAYSONG_JOB_NAME="tree"))
        self.kids.append((other.pid, procs.proc_start(other.pid)))
        runner, grand = self.start()
        self.cancel(runner)
        self.assertTrue(self.gone(grand), "the cancelled job's game still runs")
        self.assertIsNone(other.poll(), "cancel ended another job's process")
        other.kill()
        other.wait()

    def test_a_command_that_ends_leaves_what_it_started(self):
        runner, grand = self.start(waits=False)
        self.assertEqual(runner.wait(30), 0)
        time.sleep(1)
        self.assertTrue(self.running(*grand), "the job's end took what its command left running")


@unittest.skipUnless(os.name == "nt", "Windows' consoles")
class WindowsConsole(unittest.TestCase):
    """proc_start, with common.WINDOWS off as Environment's test patches it, in a python started the way run_all.py starts a
    check (the same console), under a python with a hidden console of its own that stands in for run_all.py and its shell:
    that one says whether a Ctrl+C reached it"""
    CALLER = ("import os, sys; sys.path.insert(0, sys.argv[1]); from devtools import common, procs; common.WINDOWS = False; "
              "procs.proc_start(os.getpid())")
    BYSTANDER = ("import signal, subprocess, sys, time; got = []; signal.signal(signal.SIGINT, lambda *_: got.append(1)); "
                 "subprocess.run([sys.executable, '-I', '-c', sys.argv[3], sys.argv[1]]); time.sleep(1); "
                 "open(sys.argv[2], 'w').write('ctrl-c' if got else 'quiet')")

    def test_proc_start_sends_no_ctrl_c(self):
        with tempfile.TemporaryDirectory() as d:
            said = os.path.join(d, "said")
            hidden = subprocess.STARTUPINFO()
            hidden.dwFlags |= subprocess.STARTF_USESHOWWINDOW   # (wShowWindow 0: SW_HIDE)
            subprocess.run([sys.executable, "-I", "-c", self.BYSTANDER, os.path.join(ROOT, "scripts"), said, self.CALLER],
                           creationflags=subprocess.CREATE_NEW_CONSOLE, startupinfo=hidden, timeout=60, check=True)
            with open(said) as f:
                self.assertEqual(f.read(), "quiet", "proc_start sent a Ctrl+C to every process of its console")


if __name__ == "__main__":
    unittest.main()
