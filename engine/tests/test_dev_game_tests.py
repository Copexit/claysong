"""`dev.py game-tests` (scripts/devtools/gametests.py), its parts that need no game, build or queue: which mods a target holds
(a mod, a folder of mods), the plan (the runtime, the save, the switches the game's test mode is started with, the queue's
description, the test files it runs as they are), `--dry-run`, the arguments it refuses, and the results printed as
`Longshot.exe mod test` prints a fake-game run. The run itself is the game's: asked for, never made here; its start is one job
of the PC's queue in shared mode. With the control bridge stood in for (its start_session plays the game's part: it writes the reports, or
not, and the game exits with a code), what a run takes as its results: the reports of its own folder alone (HOS_MOD_TESTS_OUT,
a folder each run), only whole (results.json and junit.xml, both read) and only when the game's exit code is the one they
say; a stale report of an earlier run in the runtime is never taken; and the game switches of the caller's shell (HOS_,
RX_, A64_, GAME_, CLAYSONG_ but the queue's and the development folder's) left out of the run, said, and given back.

    python -I -B tests/test_dev_game_tests.py
"""
import io
import json
import os
import subprocess
import sys
import tempfile
import types
import unittest
from contextlib import redirect_stderr, redirect_stdout
from types import SimpleNamespace
from unittest import mock

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from devtools import gametests  # noqa: E402

DEV = [sys.executable, "-I", "-B", os.path.join(ROOT, "scripts", "dev.py")]


def make_mod(folder, mod_id):
    os.makedirs(folder, exist_ok=True)
    with open(os.path.join(folder, "mod.toml"), "w", encoding="utf-8") as f:
        f.write('id = "%s"\nname = "%s"\nversion = "1.0.0"\napi = "0.1"\nruntime = "js"\nentry = "main.js"\n' % (mod_id, mod_id))
    return folder


class GameTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="longshot-game-tests-")
        self.dir = self.tmp.name

    def tearDown(self):
        self.tmp.cleanup()

    def test_mods_of(self):
        one = make_mod(os.path.join(self.dir, "one"), "a/one")
        self.assertEqual(gametests.mods_of(one), [one])
        suite = os.path.join(self.dir, "suite")
        b, a = make_mod(os.path.join(suite, "b"), "s/b"), make_mod(os.path.join(suite, "a"), "s/a")
        make_mod(os.path.join(suite, "_off"), "s/off")   # (a name the game's mods folder leaves off is left off here too)
        os.makedirs(os.path.join(suite, "not-a-mod"))
        self.assertEqual(gametests.mods_of(suite), [a, b])
        self.assertEqual(gametests.mods_of(os.path.join(self.dir, "none")), [])

    def test_plan(self):
        mod = make_mod(os.path.join(self.dir, "m"), "a/m")
        a = SimpleNamespace(target=mod, runtime=os.path.join(self.dir, "rt"), save="forestfolk-start", window=False,
                            timeout=900)
        p = gametests.plan_of(a)
        self.assertEqual(p["mods"], [mod])
        self.assertEqual(p["env"]["HOS_MOD_TESTS"], os.path.abspath(mod))
        self.assertEqual(p["env"]["HOS_MOD_TESTS_SAVE"], "forestfolk-start")
        self.assertEqual(p["env"]["HOS_MOD_TESTS_TIMEOUT"], "900")
        self.assertTrue(p["headless"], "headless unless --window")
        self.assertFalse(gametests.plan_of(SimpleNamespace(**dict(vars(a), window=True)))["headless"])
        self.assertIn("mod tests:", p["desc"])
        self.assertIn("save forestfolk-start", p["desc"])
        self.assertTrue(p["folder"].endswith("-m"))
        self.assertEqual(gametests.test_files(mod), [], "no test/: no test files")
        for rel in ("test/a.test.ts", "test/deep/b.test.js", "test/c.ts", "test/.d.test.ts", "test/node_modules/e.test.ts",
                    "test/f.test.mts", "test/g.d.ts"):
            os.makedirs(os.path.dirname(os.path.join(mod, rel)), exist_ok=True)
            open(os.path.join(mod, rel), "w").close()
        self.assertEqual(gametests.test_files(mod), ["test/a.test.ts", "test/deep/b.test.js", "test/f.test.mts"],
                         "the test files the game runs as they are (nothing is built: no dist/)")
        self.assertNotIn("build:", gametests.plan_text(p), "nothing is built before a run")
        for rel in ("test/h.test.cts", "test/a/b/c/d/deep.test.ts", "test/a/b/c/d/e/deeper.test.ts"):
            os.makedirs(os.path.dirname(os.path.join(mod, rel)), exist_ok=True)
            open(os.path.join(mod, rel), "w").close()
        found = gametests.test_files(mod)
        self.assertIn("test/a/b/c/d/deep.test.ts", found, "four folders deep, as the game's find_tests")
        self.assertNotIn("test/a/b/c/d/e/deeper.test.ts", found, "five folders deep: the game does not look there")
        self.assertNotIn("test/h.test.cts", found, "the game takes no .cts")

    def test_dry_run_and_refusals(self):
        mod = make_mod(os.path.join(self.dir, "m"), "a/m")
        r = subprocess.run(DEV + ["game-tests", mod, "--dry-run", "--save", "forestfolk-start"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("HOS_MOD_TESTS=%s" % mod, r.stdout)
        self.assertIn("queue: shared", r.stdout)
        self.assertIn("window: none (HOS_HEADLESS=1)", r.stdout)
        r = subprocess.run(DEV + ["game-tests", mod, "--save", "Not A Save"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)
        self.assertIn("a repository save's name", r.stderr)
        r = subprocess.run(DEV + ["game-tests", mod, "--save", "no-such-save"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)
        self.assertIn("no such repository save", r.stderr)
        r = subprocess.run(DEV + ["game-tests", mod, "--timeout", "5"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)
        r = subprocess.run(DEV + ["game-tests"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2, "a target is needed: there is no suite to default to")
        self.assertIn("target", r.stderr)
        r = subprocess.run(DEV + ["game-tests", mod, "--savee", "x"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 2, "an option abbreviated or misspelt is refused (allow_abbrev=False)")
        r = subprocess.run(DEV + ["game-tests", os.path.join(self.dir, "empty"), "--dry-run"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 3)
        self.assertIn("no mod in", r.stderr)
        r = subprocess.run(DEV + ["game-tests", mod, "--runtime", os.path.join(self.dir, "no-rt")], capture_output=True,
                           text=True, env=dict(os.environ, PATH=os.environ.get("PATH", "")))
        self.assertEqual(r.returncode, 2)
        self.assertIn("no runtime at", r.stderr)

    def test_the_mod_tools_arguments(self):
        # (what a tool passes a checkout's dev.py: the target, --json, --runtime, --save, --window, all taken)
        mod = make_mod(os.path.join(self.dir, "m"), "a/m")
        r = subprocess.run(DEV + ["game-tests", mod, "--json", "--runtime", os.path.join(self.dir, "rt"), "--save",
                                  "forestfolk-start", "--window", "--dry-run"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("window: shown (--window)", r.stdout)
        self.assertIn("runtime: %s" % os.path.join(self.dir, "rt"), r.stdout)

    def test_the_queue(self):
        w = gametests.queue_wrapper("mod tests: m")
        self.assertEqual(w[1:3], ["-I", os.path.join(ROOT, "scripts", "dev.py")])
        self.assertEqual(w[3:], ["queue", "run", "game-tests", "--mode", "shared", "--desc", "mod tests: m", "--"])
        self.assertEqual(gametests.queue_wrapper("s", "smoke")[3:6], ["queue", "run", "smoke"])   # (dev.py smoke's job)

    def test_results_printed(self):
        results = {"passed": 1, "failed": 2, "skipped": 1, "mods": [
            {"mod": "a/m", "tests": [{"file": "test/a.test.ts", "name": "x", "status": "passed"},
                                     {"file": "test/a.test.ts", "name": "y", "status": "failed",
                                      "message": "AssertionError: no", "stack": "AssertionError: no\n    at y"},
                                     {"file": "test/a.test.ts", "name": "z", "status": "skipped",
                                      "message": "fake game only"}]},
            {"mod": "a/n", "error": "the mod did not start: boom", "tests": []}]}
        out = io.StringIO()
        with redirect_stdout(out):
            gametests.print_results(results)
        text = out.getvalue()
        self.assertIn("ok - test/a.test.ts: x\n", text)
        self.assertIn("not ok - test/a.test.ts: y\n    AssertionError: no\n        at y\n", text)
        self.assertIn("ok - test/a.test.ts: z # skip fake game only\n", text)
        self.assertIn("not ok - a/n: the mod did not start: boom\n", text)
        self.assertIn("1 passed, 2 failed, 1 skipped (in the game)", text)


PASSED = {"where": "game", "passed": 1, "failed": 0, "skipped": 0, "exit": 0,
          "mods": [{"mod": "a/m", "tests": [{"file": "test/a.test.ts", "name": "x", "status": "passed"}]}]}
JUNIT = ('<?xml version="1.0" encoding="UTF-8"?>\n<testsuites name="claysong mod tests (the game)" tests="1" failures="0">\n'
         '  <testsuite name="a/m" tests="1" failures="0" errors="0" skipped="0">\n'
         '    <testcase classname="a/m.test/a.test" name="x"/>\n  </testsuite>\n</testsuites>\n')


class FailFast(unittest.TestCase):
    """The run's log read as it grows: a mod under test that did not start or a fault fails it at once; the test mode's
    last line decides it"""

    def test_verdicts(self):
        v = gametests.log_verdict
        self.assertEqual(v("boot\n", ["a"]), (None, None))
        self.assertEqual(v("script runtime: a did not start: syntax\n", ["a"])[0], "failed")
        self.assertEqual(v("script runtime: other did not start: x\n", ["a"]), (None, None), "not a mod under test")
        self.assertEqual(v("script runtime: the built-in mod menu did not start: x\n", [])[0], "failed")
        self.assertEqual(v("[hos 1] FATAL: guest fault\n", ["a"])[0], "failed")
        self.assertEqual(v("mod tests: 3 passed, 0 failed, 1 skipped: x/results.json (exit 0)\n", ["a"])[0], "decided")
        self.assertEqual(v("mod tests: 3 passed, 0 failed, 0 skipped\n[hos 1] FATAL: x\n", ["a"])[0], "failed",
                         "a fault wins over a decision")


class Run(unittest.TestCase):
    """cmd_game_tests with the control bridge stood in for: no queue, no game"""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="longshot-game-tests-run-")
        self.dir = self.tmp.name
        self.rt = os.path.join(self.dir, "rt")
        os.makedirs(self.rt)
        open(gametests.claysong_exe(self.rt), "w").close()
        self.mod = make_mod(os.path.join(self.dir, "m"), "a/m")
        self.sessions = []

    def tearDown(self):
        self.tmp.cleanup()

    def run_tests(self, game, exit_code=0, environ=None, window=False):
        """The run, the bridge's start_session standing in for the queue and the game: game(kw) plays the game's part
        (writes its reports, or not), and the game then exits with exit_code. (its code, its stdout, its stderr)"""
        test = self
        bridge = types.ModuleType("claysong_bridge")

        class Failed(Exception):
            pass

        class Session:
            def __init__(self, info):
                self._info = info

            def info(self):
                return dict(self._info)

            def stop(self, timeout=None, terminate=False):
                return dict(self._info)

        def start_session(game_dir, **kw):
            test.sessions.append({"kw": kw, "environ": dict(os.environ)})
            game(kw)
            return Session({"state": "finished", "exit_code": exit_code, "log": None})
        bridge.Failed, bridge.start_session = Failed, start_session
        a = SimpleNamespace(target=self.mod, runtime=self.rt, save="forestfolk-start", window=window, timeout=900, json=True,
                            dry_run=False)
        env = dict(environ or {}, CLAYSONG_DEV_HOME=os.path.join(self.dir, "home"))
        out, err = io.StringIO(), io.StringIO()
        with mock.patch.dict(sys.modules, {"claysong_bridge": bridge}), mock.patch.dict(os.environ, env), \
                redirect_stdout(out), redirect_stderr(err):
            code = gametests.cmd_game_tests(a)
            self.after = dict(os.environ)   # (the caller's environment once the run is over)
        return code, out.getvalue(), err.getvalue()

    def reports(self, kw, results=PASSED, junit=JUNIT):
        """The game's reports where the run told it (HOS_MOD_TESTS_OUT), else where it writes them by default: the
        runtime's logs/mod-tests/"""
        out = kw["env"].get("HOS_MOD_TESTS_OUT") or os.path.join(self.rt, "logs", "mod-tests")
        os.makedirs(out, exist_ok=True)
        if results is not None:
            with open(os.path.join(out, "results.json"), "w", encoding="utf-8") as f:
                f.write(results if isinstance(results, str) else json.dumps(results))
        if junit is not None:
            with open(os.path.join(out, "junit.xml"), "w", encoding="utf-8") as f:
                f.write(junit)

    def test_reports_of_its_own_folder(self):
        code, out, err = self.run_tests(self.reports)
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out), PASSED)
        code, _, err = self.run_tests(self.reports)
        self.assertEqual(code, 0, err)
        folders = []
        for s in self.sessions:
            where = s["kw"]["env"].get("HOS_MOD_TESTS_OUT")
            self.assertTrue(where, "the game was not told where this run's reports go (HOS_MOD_TESTS_OUT)")
            self.assertTrue(where.startswith(os.path.dirname(s["kw"]["run"])), "the reports go outside the run's folder")
            self.assertFalse(where.startswith(self.rt), "the reports go into the shared runtime")
            folders.append(where)
        self.assertNotEqual(folders[0], folders[1], "two runs shared a reports folder")

    def test_a_stale_report_is_not_taken(self):
        # (an earlier run's passing report in the runtime, and a launch that fails before the game clears it)
        stale = os.path.join(self.rt, "logs", "mod-tests")
        os.makedirs(stale)
        with open(os.path.join(stale, "results.json"), "w", encoding="utf-8") as f:
            json.dump(PASSED, f)
        with open(os.path.join(stale, "junit.xml"), "w", encoding="utf-8") as f:
            f.write(JUNIT)
        code, out, err = self.run_tests(lambda kw: None, exit_code=1)
        self.assertEqual(code, 2, "a stale report passed the run")
        self.assertIn("no results", err)

    def test_the_exit_code_is_the_one_the_reports_say(self):
        for exit_code in (1, None):   # (a game that crashed after writing; one stopped at the timeout)
            code, _, err = self.run_tests(self.reports, exit_code=exit_code)
            self.assertEqual(code, 2, "the game exited %s, its report says 0: taken as a pass" % exit_code)
            self.assertIn("exited", err)

    def test_reports_whole_only(self):
        for why, results, junit in (("no junit.xml", PASSED, None), ("results.json cut short", '{"passed": 1', JUNIT),
                                    ("results.json without its counts", {"passed": 1}, JUNIT),
                                    ("junit.xml cut short", PASSED, JUNIT[:60])):
            with self.subTest(why):
                code, _, err = self.run_tests(lambda kw: self.reports(kw, results, junit))
                self.assertEqual(code, 2, "%s: taken as a whole report" % why)

    def test_inherited_switches_left_out(self):
        # (a shell's game switches reach the run only as the run declares them: HOS_NO_MODS would leave the
        # suite out, HOS_HEADLESS defeat --window. The queue's settings and the development folder's stay)
        shell = {"HOS_HEADLESS": "1", "HOS_NO_MODS": "1", "HOS_MOD_TESTS_OUT": "/elsewhere",
                 "RX_VK_NO_STATE_LIST": "1", "A64_HOT_CHUNK": "0", "GAME_WORK": "/w", "CLAYSONG_TRACY": "1",
                 "CLAYSONG_QUEUE_GPU_SHARED": "2"}
        code, _, err = self.run_tests(self.reports, environ=shell, window=True)
        self.assertEqual(code, 0, err)
        s = self.sessions[0]
        self.assertEqual(sorted(k for k in shell if k in s["environ"]), ["CLAYSONG_QUEUE_GPU_SHARED"],
                         "the shell's game switches reached the run")
        self.assertIn("CLAYSONG_DEV_HOME", s["environ"])
        self.assertFalse(s["kw"]["headless"], "--window")
        self.assertNotIn("HOS_HEADLESS", s["kw"]["env"])
        self.assertEqual(s["kw"]["env"]["HOS_MOD_TESTS"], os.path.abspath(self.mod))
        self.assertTrue(s["kw"]["env"]["HOS_MOD_TESTS_OUT"].startswith(os.path.dirname(s["kw"]["run"])))
        self.assertIn("HOS_NO_MODS", err, "what was left out is not said")
        self.assertEqual(s["kw"]["wrapper"][3:8], ["queue", "run", "game-tests", "--mode", "shared"],
                         "the game was not started as a job of the queue")
        self.assertEqual({k: self.after.get(k) for k in shell}, shell, "the caller's environment was not given back")


if __name__ == "__main__":
    unittest.main()
