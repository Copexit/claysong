"""Field of view's hook site and its wiring, game-free: the site camera.lens (after the camera update's load of its
vertical angle, game/sites/sites.toml) is in the supported build's table at its place, with its words, and its row
gives it a slot and names its engine callback; the core installs its engine callback there (game/crates/game-core/src/engine.rs: the mods' field-of-view
factors and their cameras, game_core::camera::lens), and the Field of view system mod is TypeScript over claysong/camera's
setFovScale (game/mods/fov, no site of its own); the setting keeps the Insert menu row's key, range and old option id
(51), so longshot_options.ini and input movies read the same.

The lens itself (the factor, the bounds, camera zero's gameplay view, events, broken links, the register written only
when it changes) is tested in Rust: game/crates/game-core/src/camera/lens.rs, and its parity with the native mod it replaced
was that file's test in the commit before the mod's crate went. The mod's factors are its own test (game/mods/fov/test,
Longshot.exe mod test). This file was the C's check too (tests/fixtures/game_fov.c, compiled with the site's hook); that
C and #2411's hos_game_fov export are gone.

python -I -B tests/test_game_fov.py
"""
import os
import re
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
sys.path.insert(0, os.path.join(ROOT, "scripts"))   # (devtools.mod_manifest: a mod's mod.toml)
from devtools import mod_manifest  # noqa: E402
from sitecheck import engine_callback, host_sites, site  # noqa: E402


# (the angle load, the half-angle's multiply and the projection angle's store, as main's nx2/game_fov.py checked them)
WORDS = (0xbd413e60, 0x1e210808, 0xbd00a280)


def lens():
    return site("camera.lens", "f_804e48c0", "after", 0xa38)


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


class FieldOfViewTests(unittest.TestCase):
    def test_site(self):
        x = lens()
        self.assertEqual(x.signature_offset, x.offset, "camera.lens's signature does not start at the angle's load")
        self.assertEqual([w for w, _ in x.signature], list(WORDS))
        self.assertTrue(all(m == 0xffffffff for _, m in x.signature))
        self.assertEqual(host_sites().get(x.ident), "camera.lens", "the host has no slot for camera.lens")
        self.assertIsNotNone(engine_callback(x.ident), "camera.lens's row names no engine callback")

    def test_the_core_is_on_the_site_and_the_mod_sets_its_factor(self):
        engine = read("game/crates/game-core/src/engine.rs")
        self.assertRegex(engine, r'rust\("camera\.lens", on_camera_lens\)', "the core's callback is not installed on camera.lens")
        self.assertIn("crate::camera::lens::lens(cx.guest())", engine, "the core's lens is not the mods' factor")
        manifest = mod_manifest.read(ROOT / "game/mods/fov")
        self.assertEqual((manifest["runtime"], manifest["entry"]), ("js", "src/main.ts"))
        self.assertNotIn("sites", manifest, "the Field of view mod has no site of its own: the lens is the core's")
        self.assertEqual(manifest["permissions"], ["camera.write"])
        self.assertIn("camera.setFovScale(", read("game/mods/fov/src/main.ts"))
        self.assertFalse((ROOT / "game/mods/fov/Cargo.toml").exists(), "the native crate is gone")
        self.assertFalse((ROOT / "game/crates/game-core/src/sysmods/fov.rs").exists())
        core = read("game/crates/game-core/src/lib.rs")
        self.assertNotRegex(core, r"pub mod fov;|no_mangle", "game-core exports nothing: #2411's hos_game_fov is gone")
        self.assertFalse((ROOT / "game/crates/game-core/src/fov.rs").exists())

    def test_the_setting_keeps_the_rows_key_range_and_id(self):
        (row,) = mod_manifest.read(ROOT / "game/mods/fov")["settings"]
        self.assertEqual((row["id"], row["type"], row["min"], row["max"], row["step"], row["default"]),
                         ("field_of_view", "slider", 50, 150, 5, 100))
        self.assertEqual((row["store"], row["legacyId"], row["defaultText"]), ("options", 51, "100% (original)"))
        frozen = read("tests/test_menu_ini_keys.py")
        self.assertTrue(re.search(r'"field_of_view"', frozen), "field_of_view is not in test_menu_ini_keys.py's FROZEN")


if __name__ == "__main__":
    result = unittest.TextTestRunner().run(unittest.defaultTestLoader.loadTestsFromTestCase(FieldOfViewTests))
    raise SystemExit(0 if result.wasSuccessful() else 1)
