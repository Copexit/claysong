"""`dev.py smoke`'s judgement (scripts/devtools/smoke.py), game-free: which bridge replies and log lines make a run PASS
or FAIL, and its plan. Run: python3 -I tests/test_dev_smoke.py"""
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "scripts"))
from devtools import smoke  # noqa: E402

PLAY = {"state": "play", "stalled": False}
MENU = {"state": "play", "overlays": {"menu_open": True, "hosted": "system/menu"}}


class Verdict(unittest.TestCase):
    def test_pass(self):
        self.assertEqual(smoke.verdict(True, PLAY, MENU, [], frames=True, shot=True), [])

    def test_never_in_play(self):
        fails = smoke.verdict(False, None, None, [], frames=True, shot=True)
        self.assertEqual(len(fails), 1)
        self.assertIn("did not reach play", fails[0])

    def test_stalled_or_left_play(self):
        self.assertIn("stalled", smoke.verdict(True, dict(PLAY, stalled=True), MENU, [], frames=True, shot=True)[0])
        title = dict(PLAY, state="title")
        self.assertIn("state title", smoke.verdict(True, title, MENU, [], frames=True, shot=True)[0])

    def test_menu(self):
        closed, no_page = {"overlays": {"menu_open": False}}, {"overlays": {"menu_open": True, "hosted": None}}
        self.assertIn("did not open the menu", smoke.verdict(True, PLAY, closed, [], frames=True, shot=True)[0])
        self.assertIn("without its page", smoke.verdict(True, PLAY, no_page, [], frames=True, shot=True)[0])
        self.assertIn("did not open the menu", smoke.verdict(True, PLAY, None, [], frames=True, shot=True)[0])

    def test_the_frames_and_the_shot_are_required(self):
        self.assertEqual(smoke.verdict(True, PLAY, MENU, [], frames=False, shot=True),
                         ["it did not present the frames in time"])
        self.assertEqual(smoke.verdict(True, PLAY, MENU, [], frames=True, shot=False), ["the screenshot was not taken"])

    def test_log_lines_fail_a_run_that_looked_fine(self):
        self.assertEqual(smoke.verdict(True, PLAY, MENU, ["FATAL: x"], frames=True, shot=True), ["its log: FATAL: x"])


class BadLines(unittest.TestCase):
    def test_lines(self):
        with tempfile.TemporaryDirectory() as d:
            log = os.path.join(d, "log.txt")
            with open(log, "w", encoding="utf-8") as f:
                f.write("vk: fine\nhost: FATAL: no image\nscript runtime: the built-in mod system/menu did not start\n"
                        "an unhandled exception in x\nFATALITY is a word\n")
            self.assertEqual(smoke.bad_lines(log), ["host: FATAL: no image",
                                                    "script runtime: the built-in mod system/menu did not start",
                                                    "an unhandled exception in x"])
            self.assertEqual(smoke.bad_lines(os.path.join(d, "none.txt")), [])


class Plan(unittest.TestCase):
    def test_plan(self):
        a = type("A", (), {"runtime": "/x/rt-mine", "save": "forestfolk-start", "frames": 900, "timeout": 300,
                           "window": False, "desc": None})()
        p = smoke.plan_of(a)
        self.assertEqual(p["runtime"], os.path.abspath("/x/rt-mine"))
        self.assertTrue(p["headless"])
        self.assertEqual(p["env"]["LONGSHOT_SET"], smoke.SKIP_TITLE)
        self.assertIn("rt-mine", p["desc"])
        self.assertIn(os.path.join("runs", "smoke"), p["folder"])


if __name__ == "__main__":
    unittest.main()
