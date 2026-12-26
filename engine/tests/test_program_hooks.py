"""The mods' program hooks (gfx.programs; MkwVkHost version 72, the CURVE and HISTORY hooks 73): the renderer's matching and patch
logic (gpu/vk/program_hooks.h) run game-free by tests/program_hooks_test.cpp, and the ABI wired in order: game/game.h's
list, the MkwVkHost members last (after version 66's), host/rx_backend.c's table filling them, and the draw path asking
the table. And the renderer game-free: no program key in the hooks' code, and nothing of a game's tone map in gpu/vk (the
fit's constants and PsychoV35 are the hdr system mod's, game/mods/hdr).

    python -I -B tests/test_program_hooks.py
"""
from pathlib import Path
import argparse
import os
import re
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from vk_host_members import api_version, host_members, host_sets, host_table, in_order  # noqa: E402

VK = ROOT / "gpu" / "vk"
RUN_ALL_ARGS = ["--cxx", "{cxx}"]
CXX = os.environ.get("CXX", "g++")


def read(p):
    return Path(p).read_text(encoding="utf-8")


class ProgramHooks(unittest.TestCase):
    def test_matching_and_patch(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "program_hooks_test"
            subprocess.run([CXX, "-std=c++20", "-Wall", "-Wextra", "-Werror", str(ROOT / "tests" / "program_hooks_test.cpp"),
                            "-o", str(exe)], check=True)
            subprocess.run([str(exe)], check=True)

    def test_abi_in_order(self):
        api = read(VK / "vk_api.h")
        self.assertGreaterEqual(api_version(api), 73)
        members = host_members(api)
        self.assertTrue(in_order(members, ["clipboard_put", "game_program_hooks", "game_programs_seen", "scene_rgba16f"]))
        # (later versions' members after them: the game's settings, #2434 f)
        self.assertEqual(members[members.index("scene_rgba16f"):],
                         ["scene_rgba16f", "game_settings_changed", "keyboard_counts", "turf_actor_position",
                          "game_language", "builder_bug_report", "cursor", "game_settings", "game_settings_at_start"])
        self.assertEqual(host_sets(host_table(read(ROOT / "host" / "rx_backend.c")),
                                   [("clipboard_put", "host_clipboard_put"), ("game_program_hooks", "game_program_hooks"),
                                    ("game_programs_seen", "game_programs_seen"), ("scene_rgba16f", "host_scene_rgba16f")]), [])
        game = read(ROOT / "game" / "game.h")
        for name in ("#define GAME_HOOK_WATCH 1\n", "#define GAME_HOOK_PIPELINE 2\n", "#define GAME_HOOK_CURVE 3\n",
                     "#define GAME_HOOK_CONSTANT 4\n", "#define GAME_HOOK_HISTORY 5\n", "#define GAME_PASS_AFTER_DRAW 4\n",
                     "const struct GameProgramHookList *game_program_hooks(void);"):
            self.assertIn(name, game)
        # (GamePass.program last: the passes' layout grows at its end)
        gp = re.search(r"typedef struct GamePass \{(.*?)\} GamePass;", game, re.S).group(1)
        self.assertGreater(gp.index("uint64_t program;"), gp.index("const struct GameOutStep *out;"))

    def test_draw_path_asks_the_table(self):
        draw = read(VK / "vk_draw.cpp")
        self.assertIn("hooks->patch(ub_prog_key, index, cur->mapped + at, n,", draw)
        self.assertIn("hooks->bias(p.key,", draw)
        self.assertEqual(draw.count("program_hooks_drawn("), 2, "a draw's and a dispatch's")
        self.assertIn("fx_run_after(cmd, key, tex)", draw)
        self.assertIn("ht->history(p.key)", draw)
        self.assertIn("history_blend(cmd, tex, level, layer, hk)", draw)
        self.assertIn("cb.dyn_fast.hooks_gen == hooks_gen", draw, "the fast path follows the hooks' generation")
        self.assertIn("program_hooks_poll();", read(VK / "vk_replay.cpp"))
        self.assertIn("case GAME_PASS_AFTER_DRAW: return MKWVK_FX_AFTER_DRAW;", read(VK / "fx_list.h"))

    def test_renderer_knows_no_program(self):
        # (game-free: no program key written into the hooks' own code)
        for f in ("program_hooks.h", "vk_program_hooks.cpp", "vk_program_hooks.h", "shaders/history_blend.comp"):
            self.assertIsNone(re.search(r"0x[0-9a-fA-F]{16}", read(VK / f)), f)

    def test_shadow_tweaks_are_the_shadows_mods(self):
        # (#2434 step 2: the tree-shadow mask's key and the shadow maps' biases are game/mods/shadows', not the renderer's)
        gone = ("3427a1dbefd5e02c", "RX_VK_MASK_BLEND", "RX_VK_MASK_RADIUS", "RX_VK_SHADOW_BIAS", "RX_VK_CASCADE_BIAS",
                "RX_VK_LOG_CASCADE_BIAS", "mask_weight", "MaskGuard", "mask_stabilize", "shadow_stab")
        for path in sorted(VK.rglob("*")):
            if path.suffix not in (".cpp", ".h", ".comp", ".frag", ".vert", ".def") or not path.is_file():
                continue
            text = read(path)
            for name in gone:
                if name.startswith("RX_VK_") and path.name == "switches.def":
                    self.assertNotRegex(text, rf"\bSW\({name}\b", f"{path.name}: {name} is still a switch")
                    continue
                self.assertNotIn(name, text, f"{path.relative_to(ROOT)} names {name}")
        mod = read(ROOT / "game" / "mods" / "shadows" / "src" / "draw.rs")
        self.assertIn('pub const TREE_MASK: &str = "3427a1dbefd5e02c";', mod)


class RendererKnowsNoToneMap(unittest.TestCase):
    """gpu/vk names neither a game's tone map fit (ACES's Narkowicz constants) nor PsychoV35: both are a mod's curve."""

    FIT = ("2.51f", "0.03f", "2.43f", "0.59f", "0.14f")

    def test_no_fit_constants_or_psychov35(self):
        found = []
        for f in sorted(VK.rglob("*")):
            if f.suffix not in (".cpp", ".h", ".hpp", ".c", ".comp", ".frag", ".vert", ".glsl", ".def", ".inc"):
                continue
            text = f.read_text(encoding="utf-8", errors="replace")
            for i, line in enumerate(text.splitlines(), 1):
                if line.startswith("GONE("):   # (a removed switch keeps its name, for the log of one still set)
                    continue
                if re.search(r"psycho", line, re.I) or "scene_tonemap" in line or "hdr_tonemap" in line:
                    found.append("%s:%d: %s" % (f.relative_to(ROOT), i, line.strip()[:100]))
                fit = [c for c in self.FIT if re.search(r"(?<![\d.])" + re.escape(c), line)]
                if len(fit) >= 2:
                    found.append("%s:%d: the fit's constants %s" % (f.relative_to(ROOT), i, ", ".join(fit)))
        self.assertEqual(found, [], "\n".join(found))

    def test_the_old_switch_is_gone(self):
        self.assertIn("GONE(RX_VK_PSYCHOV35_DLSS,", read(VK / "switches.def"))
        self.assertNotIn("SW(RX_VK_PSYCHOV35_DLSS", read(VK / "switches.def"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--cxx", default=CXX)
    args, rest = parser.parse_known_args()
    CXX = args.cxx
    unittest.main(argv=[__file__, *rest])
