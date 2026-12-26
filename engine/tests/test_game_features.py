"""The game's Rust (longshot-rs) never builds with the features the builder's mod tools turn on: host-sys's `fake`
host (and game-sites' and game-core's) or serde_json's `preserve_order`. modtool depends on them, so they must never reach
the game's own dependency graph; CI checks modtool in a cargo invocation of its own for the same reason."""

import shutil
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class GameFeaturesTest(unittest.TestCase):

    @unittest.skipUnless(shutil.which("cargo"), "no cargo")
    def test_the_game_has_no_fake_host_and_no_preserve_order(self):
        r = subprocess.run(["cargo", "tree", "-p", "longshot-rs", "--locked", "--offline", "--prefix", "none",
                            "--format", "{p} [{f}]"], cwd=ROOT, capture_output=True, text=True, timeout=600)
        if r.returncode != 0 and "offline" in r.stderr:
            self.skipTest("the crates are not in cargo's cache (run cargo fetch)")
        self.assertEqual(r.returncode, 0, r.stderr)
        crates = {}
        for line in r.stdout.splitlines():
            name, _, rest = line.partition(" ")
            features = rest[rest.rfind("[") + 1:rest.rfind("]")].split(",") if "[" in rest else []
            crates.setdefault(name, set()).update(f for f in features if f)
        for name in ("host-sys", "game-sites", "game-core"):
            self.assertIn(name, crates)
            self.assertNotIn("fake", crates[name], f"{name} has its fake host in the game's build")
        self.assertNotIn("preserve_order", crates.get("serde_json", set()), "serde_json's preserve_order is in the game")
        self.assertNotIn("modtool", crates, "the game depends on modtool")

if __name__ == "__main__":
    unittest.main()
