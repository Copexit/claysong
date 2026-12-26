"""scripts/devtools/cargoenv.py, game-free: a build job's cargo gets its checkout's own target folder under the shared
root (two checkouts never share one: cargo would take one's build for the other's) and the PC's sccache, and nothing
its environment sets already; CLAYSONG_SCCACHE=0 turns the cache off. The queue's build jobs take them (jobqueue.run).

    python -I -B tests/test_dev_cargoenv.py
"""
import os
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
from devtools import cargoenv  # noqa: E402


class CargoEnv(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.env = {"CLAYSONG_CARGO_TARGET_ROOT": os.path.join(self.d, "shared"), "PATH": ""}

    def test_one_folder_per_checkout(self):
        a = cargoenv.target_dir(os.path.join(self.d, "ws-a"), self.env)
        b = cargoenv.target_dir(os.path.join(self.d, "ws-b"), self.env)
        self.assertNotEqual(a, b)
        self.assertEqual(os.path.dirname(a), os.path.join(self.d, "shared"))
        self.assertEqual(a, cargoenv.target_dir(os.path.join(self.d, "ws-a"), self.env))

    def test_defaults_keep_what_is_set(self):
        tree = os.path.join(self.d, "ws")
        env = dict(self.env, CLAYSONG_SCCACHE="/x/sccache")
        got = cargoenv.defaults(tree, env)
        self.assertEqual(got["CARGO_TARGET_DIR"], cargoenv.target_dir(tree, env))
        self.assertEqual((got["RUSTC_WRAPPER"], got["CARGO_INCREMENTAL"]), ("/x/sccache", "0"))
        self.assertEqual(cargoenv.defaults(tree, dict(env, CARGO_TARGET_DIR="/mine", RUSTC_WRAPPER="w")), {})

    def test_sccache_off(self):
        got = cargoenv.defaults(os.path.join(self.d, "ws"), dict(self.env, CLAYSONG_SCCACHE="0"))
        self.assertNotIn("RUSTC_WRAPPER", got)

    def test_checkout(self):
        tree = os.path.join(self.d, "ws")
        os.makedirs(os.path.join(tree, ".jj"))
        os.makedirs(os.path.join(tree, "a", "b"))
        open(os.path.join(tree, "Cargo.toml"), "w").close()
        self.assertEqual(cargoenv.checkout(os.path.join(tree, "a", "b")), tree)
        self.assertIsNone(cargoenv.checkout(self.d))


if __name__ == "__main__":
    unittest.main()
