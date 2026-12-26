"""scripts/scenarios.py: scenario files checked, grouped one session per save, run in order through a fake session,
and the fail-fast rules (a failed step ends its scenario; a fault in the log ends the session, the rest not run).

python -I -B tests/test_scenarios.py
"""
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import claysong_bridge  # noqa: E402
import scenarios  # noqa: E402


class FakeSession:
    def __init__(self, fail=(), fault_after=None):
        self.sent, self.text, self.fail, self.fault_after, self.stopped = [], "boot\n", set(fail), fault_after, False

    def request(self, cmd, **args):
        self.sent.append((cmd, args))
        self.text += "sent %s\n" % cmd
        if self.fault_after is not None and len(self.sent) >= self.fault_after:
            self.text += "[hos 1] FATAL: guest fault\n"
        if cmd in self.fail:
            raise claysong_bridge.Failed("%s failed" % cmd)
        return {"ok": True}

    def log(self, lines=100, since=None, limit=65536):
        data = self.text.encode()
        start = len(data) if since is None else since
        return {"text": data[start:].decode(), "cursor": len(data)}

    def expect_log(self, pattern, since, timeout=10, regex=False):
        import re
        if not re.search(pattern, self.text.encode()[since:].decode()):
            raise claysong_bridge.Failed("not seen")

    def info(self):
        return {"state": "running"}

    def stop(self, timeout=10):
        self.stopped = True


def write(d, name, obj):
    p = os.path.join(d, name)
    with open(p, "w", encoding="utf-8") as f:
        json.dump(obj, f)
    return p


class Scenarios(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = self.tmp.name

    def tearDown(self):
        self.tmp.cleanup()

    def test_load(self):
        s = scenarios.load(write(self.d, "Shop_UI.json", {"save": "forestfolk-start"}))
        self.assertEqual(s["name"], "shop-ui")
        for bad in ({}, {"save": "x", "steps": [{"cmd": "quit"}]}, {"save": "x", "oops": 1},
                    {"save": "x", "expect_log": ["("]}, {"save": "x", "age": "old"}, {"save": "x", "name": "Bad Name"}):
            with self.assertRaises(scenarios.Bad, msg=bad):
                scenarios.load(write(self.d, "b.json", bad))

    def test_groups_one_session_per_save(self):
        ss = [{"name": n, "save": s} for n, s in (("a", "x"), ("b", "y"), ("c", "x"))]
        self.assertEqual([(k, [s["name"] for s in g]) for k, g in scenarios.groups(ss)], [("x", ["a", "c"]), ("y", ["b"])])

    def test_run_in_one_session(self):
        started, fake = [], FakeSession()

        def start(save):
            started.append(save)
            return fake
        ss = [{"name": "a", "save": "x", "teleport": 3, "age": None, "steps": [{"cmd": "press", "buttons": "A"}],
               "expect_log": ["sent press"], "shot": False},
              {"name": "b", "save": "x", "steps": [{"cmd": "press", "buttons": "B"}], "expect_log": ["never"]}]
        results = []
        scenarios.run_group(start, "x", ss, self.d, results)
        self.assertEqual(started, ["x"], "one start for the save's scenarios")
        self.assertEqual(fake.sent[0], ("teleport", {"to": 3, "wait": True, "timeout": 60}))
        self.assertEqual([r["result"] for r in results], ["passed", "failed"])
        self.assertTrue(fake.stopped)

    def test_fail_fast(self):
        fake = FakeSession(fail={"press"}, fault_after=1)
        ss = [{"name": n, "save": "x", "steps": [{"cmd": "press"}], "expect_log": []} for n in ("a", "b", "c")]
        results = []
        scenarios.run_group(lambda save: fake, "x", ss, self.d, results)
        self.assertEqual([r["result"] for r in results], ["failed", "not run", "not run"])
        self.assertIn("FATAL", results[1]["why"])
        self.assertEqual(len(fake.sent), 1, "nothing sent after the fault")

    def test_no_start(self):
        def start(save):
            raise claysong_bridge.Failed("no game")
        results = []
        scenarios.run_group(start, "x", [{"name": "a", "save": "x"}], self.d, results)
        self.assertEqual(results[0]["result"], "not run")


if __name__ == "__main__":
    unittest.main()
