"""The rendering sites and their wiring, game-free: Native HDR's scene format (render.sceneFormat), the dynamic
resolution's three (dynres.fixedPath, dynres.dynamicFrame, dynres.fixedScale) and the fixed scale's two
(render.fixedScaleApply, render.fixedScaleFlags) are in the supported build's table at the places the old builder's text
patches were, each with its host slot and an engine callback; the core installs its Rust there (game/crates/game-core/src/render.rs,
listed by game_core::engine), the host's C callbacks (host/render_sites.c) are gone, and the host still sets the switches they
read at each present (host/nn_vi.c) from the renderer's rows.

What the callbacks do, against the C they replaced (and its text patch before it) over every setting, is tested in Rust:
game/crates/game-core/src/render/tests.rs. This file was tests/test_scene_format.py, test_dynres_sites.py and
test_fixed_scale_sites.py, whose C fixtures cut the callbacks from host/render_sites.c.

python -I -B tests/test_render_sites.py
"""
import re
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block   # noqa: E402
from sitecheck import engine_callback, site   # noqa: E402

# (name, function, form, offset, the Rust callback game_core::render installs there)
SITES = (
    ("render.sceneFormat", "f_80672260", "replace", 0xec, "on_scene_format"),
    ("dynres.fixedPath", "f_80825aa0", "branch", 0x130, "on_fixed_path"),
    ("dynres.dynamicFrame", "f_80825aa0", "before", 0x134, "on_dynamic_frame"),
    ("dynres.fixedScale", "f_80825aa0", "replace", 0x980, "on_fixed_scale"),
    ("render.fixedScaleApply", "f_831f3200", "before", 0xcfc, "on_fixed_scale_apply"),
    ("render.fixedScaleFlags", "f_831f3200", "after", 0xd08, "on_fixed_scale_flags"),
)


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


class RenderSitesTests(unittest.TestCase):
    def test_the_sites_are_where_the_patches_were(self):
        for name, function, at, offset, _ in SITES:
            with self.subTest(name):
                x = site(name, function, at, offset)
                self.assertIsNotNone(engine_callback(x.ident), "%s's row names no engine callback" % name)
        self.assertIn("w9:u32:format", site("render.sceneFormat", "f_80672260", "replace", 0xec).args)

    def test_the_core_installs_its_rust_there(self):
        render = read("game/crates/game-core/src/render.rs")
        for name, _, _, _, fn in SITES:
            self.assertRegex(render, r'\("%s", %s\)' % (re.escape(name), fn), "%s's callback is not listed" % name)
        self.assertIn("crate::render::ENGINE_CALLBACKS", read("game/crates/game-core/src/engine.rs"))
        self.assertFalse((ROOT / "host/render_sites.c").exists(), "the host's C callbacks are gone")
        self.assertNotRegex(read("host/game_host.h"), r"hos_site_(scene_format|dynres_|fixed_scale)")

    def test_the_host_sets_the_switches_at_each_present(self):
        vi = read("host/nn_vi.c")
        step = block(vi, "static void realtime_step(")
        self.assertIn("hos_scene_rgba16f = hos_scene_rgba16f_wanted && st && st->hdr_native;", step,
                      "the scene's RGBA16F is not taken at each present from a mod's ask and Native HDR alone")
        self.assertIn("volatile int hos_scene_rgba16f = 0;", vi, "host/nn_vi.c does not define hos_scene_rgba16f, off at start")
        self.assertIn("volatile int hos_scene_rgba16f_wanted = 0;", vi, "no mod asks for the RGBA16F scene at start")
        self.assertIn("volatile uint32_t hos_fixed_scale_bits = 0x3f800000;", vi, "the fixed scale is not 1.0 at start")
        # (the renderer asks the host for the scene's format, MkwVkHost.scene_rgba16f; the tone mapper is no option of its)
        self.assertIn("static int host_scene_rgba16f(void) { return hos_scene_rgba16f; }", read("host/rx_backend.c"))
        self.assertIn("host->scene_rgba16f && host->scene_rgba16f() != 0", read("gpu/vk/vk_menu.cpp"))
        code = re.sub(r"/\*.*?\*/|//[^\n]*", "", read("gpu/vk/vk_api.h") + read("gpu/vk/vk_replay.cpp") + vi, flags=re.S)
        self.assertNotIn("HOS_OPT_HDR_TONEMAP", code)   # (a comment may still say what 47 was)
        # (a mod asks through the core's render module: the hdr system mod)
        self.assertIn("pub fn want_scene_rgba16f(on: bool)", read("game/crates/game-core/src/render.rs"))


if __name__ == "__main__":
    unittest.main()
