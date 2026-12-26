"""`dev.py test-changed` (scripts/devtools/testchanged.py), its choice with no cargo, queue or test run: the crates a
change lies in and the workspace crates that depend on them (from a cargo metadata stand-in), the whole workspace for
Cargo.toml or Cargo.lock, modtool in a cargo of its own, and the Python checks run_all.py --changed picks.

    python -I -B tests/test_dev_test_changed.py
"""
import os
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from devtools import testchanged  # noqa: E402

R = "/repo"


def pkg(name, d, deps=()):
    return {"id": name + " 0.1.0", "name": name, "manifest_path": "%s/%s/Cargo.toml" % (R, d),
            "dependencies": [{"name": x, "path": "%s/x" % R} for x in deps] + [{"name": "serde"}]}


META = {"workspace_members": [n + " 0.1.0" for n in ("schema", "api", "longshot-game", "modtool", "lift", "builder")],
        "packages": [pkg("schema", "game/crates/schema"), pkg("api", "game/crates/api", ["schema"]),
                     pkg("longshot-game", "game/crates/longshot-game", ["api"]),
                     pkg("modtool", "game/crates/modtool", ["api"]), pkg("lift", "builder/crates/lift"),
                     pkg("builder", "builder/crates/longshot-builder", ["lift"])]}
WS = testchanged.workspace(META, R)


class Rust(unittest.TestCase):
    def test_workspace(self):
        self.assertEqual(WS["api"], ("game/crates/api", {"schema"}))
        self.assertEqual(WS["schema"][1], set())

    def test_owner_and_dependents(self):
        self.assertEqual(testchanged.rust_plan(["game/crates/schema/src/lib.rs"], WS),
                         (["api", "longshot-game", "modtool", "schema"], False))
        self.assertEqual(testchanged.rust_plan(["game/crates/longshot-game/src/x.rs", "docs/a.md"], WS),
                         (["longshot-game"], False))
        self.assertEqual(testchanged.rust_plan(["builder/crates/lift/src/a.rs"], WS), (["builder", "lift"], False))
        self.assertEqual(testchanged.rust_plan(["docs/dev/developing.md", "host/control.c"], WS), ([], False))

    def test_whole(self):
        for f in ("Cargo.lock", "Cargo.toml", ".cargo/config.toml", "rust-toolchain.toml"):
            with self.subTest(f=f):
                self.assertEqual(testchanged.rust_plan([f], WS)[1], True)

    def test_commands(self):
        self.assertEqual(testchanged.rust_commands(["api", "modtool", "schema"], False),
                         [["cargo", "test", "--locked", "-p", "api", "-p", "schema"],
                          ["cargo", "test", "--locked", "-p", "modtool"]])
        self.assertEqual(testchanged.rust_commands(["modtool"], False), [["cargo", "test", "--locked", "-p", "modtool"]])
        self.assertEqual(testchanged.rust_commands(sorted(WS), True)[0],
                         ["cargo", "test", "--workspace", "--locked", "--exclude", "modtool"])
        self.assertEqual(testchanged.rust_commands([], False), [])


class Python(unittest.TestCase):
    def test_reads(self):
        tests = ["tests/test_a.py", "tests/test_b.py"]
        reads = lambda ts, changed: ([t for t in ts if "a" in "".join(changed)], False)  # noqa: E731
        self.assertEqual(testchanged.python_plan(["x/a.c"], tests, reads), (["tests/test_a.py", "tests/test_b.py"], False))
        self.assertEqual(testchanged.python_plan(["x/z.c"], tests, reads), ([], False))

    def test_run_all_choice(self):
        picked, everything = testchanged.python_plan(["scripts/devtools/testchanged.py"])
        self.assertIn("tests/test_dev_test_changed.py", picked)
        self.assertFalse(everything)
        self.assertTrue(testchanged.python_plan(["tests/run_all.py"])[1])

    def test_command(self):
        self.assertIsNone(testchanged.python_command([], False))
        self.assertEqual(testchanged.python_command(["tests/test_a.py"], False)[-2:], ["--exact", "tests/test_a.py"])
        self.assertNotIn("--exact", testchanged.python_command([], True))


if __name__ == "__main__":
    unittest.main()
