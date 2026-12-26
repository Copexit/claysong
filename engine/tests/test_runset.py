"""A run's game settings as dev.py passes them (scripts/devtools/runset.py, #2434): `dev.py queue run --set/--settings`
and `dev.py check`'s --set and "settings" files become LONGSHOT_SET entries, `<mod id>:<key>=<value>`, a value's comma
kept as `\\,`, later entries over earlier ones (game/crates/longshot-game/src/run_set.rs reads them so). No game.

python -I -B tests/test_runset.py
"""
import os
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from devtools import checks, runset  # noqa: E402


class RunSet(unittest.TestCase):
    def test_entries_are_checked_and_joined_after_the_environments(self):
        self.assertEqual(runset.check(" system/graphics:vsync=on "), "system/graphics:vsync=on")
        for bad in ("vsync=on", "system/graphics:=1", "graphics:vsync=1", "system/graphics:vsync"):
            with self.assertRaises(ValueError, msg=bad):
                runset.check(bad)
        self.assertEqual(runset.entry("a/b", "name", "x,y"), "a/b:name=x\\,y")
        self.assertEqual(runset.entry("a/b", "on", True), "a/b:on=true")
        self.assertEqual(runset.joined("", ["a/b:c=1"]), "a/b:c=1")
        self.assertEqual(runset.joined("x/y:z=2,", ["a/b:c=1"]), "x/y:z=2,a/b:c=1")

    def test_a_settings_file_is_its_settings_entries(self):
        with tempfile.TemporaryDirectory(prefix="runset-") as tmp:
            f = Path(tmp) / "s.toml"
            f.write_text('["system/graphics"]\nvsync = false\nsharpness = 40\n["system/gameplay"]\n'
                         'game_speed = "per-frame"\n', encoding="utf-8")
            self.assertEqual(runset.from_file(f), ["system/graphics:vsync=false", "system/graphics:sharpness=40",
                                                   "system/gameplay:game_speed=per-frame"])
            for text in ('vsync = 1\n', '[lines]\npad_a = "1,2"\n', 'not toml ['):
                f.write_text(text, encoding="utf-8")
                with self.assertRaises(ValueError, msg=text):
                    runset.from_file(f)

    def test_a_checks_settings_go_launch_then_group_then_set(self):
        with tempfile.TemporaryDirectory(prefix="runset-") as tmp:
            for name, value in (("all", "1"), ("launch", "2"), ("group", "3")):
                (Path(tmp) / (name + ".toml")).write_text('["a/b"]\nk = %s\n' % value, encoding="utf-8")
            spec = {"settings": "{checks}/all.toml", "launches": {"l": {"settings": "{checks}/launch.toml"}},
                    "_set": ["a/b:k=4"]}
            os.environ.pop("LONGSHOT_SET", None)
            env = checks.launch_env({"set": ["a/b:k=4"]}, spec, "l", {"checks": tmp})
            self.assertEqual(env["LONGSHOT_SET"], "a/b:k=1,a/b:k=2,a/b:k=4")
            genv = checks.group_env(spec, {"settings": "{checks}/group.toml"}, env, {"checks": tmp})
            self.assertTrue(genv["LONGSHOT_SET"].endswith("a/b:k=3,a/b:k=4"), genv["LONGSHOT_SET"])


if __name__ == "__main__":
    unittest.main()
