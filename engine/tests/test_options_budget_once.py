"""memory_budget, the preset whose mip trimming the renderer keeps, is one setting with one owner: the graphics mod's hidden
setting (game/mods/graphics/mod.toml), which the game's presets set (longshot-game engine_rules preset_lines) and the
renderer reads from the snapshot (gpu/vk/vk_menu.cpp menu_memory_tier). The renderer writes no line of its own any more: no
save(), no own lines handed back (#2434, area 2), so no key is written twice and the last of two lines never wins.

python -I -B tests/test_options_budget_once.py
"""
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from area_settings import setting  # noqa: E402

menu = (ROOT / "gpu/vk/vk_menu.cpp").read_text(encoding="utf-8")
fail = []
for gone in ("void save()", "game_options_load", "hand_line(", "OwnLines"):
    if gone in menu:
        fail.append("vk_menu.cpp writes settings back again: " + gone)
budget = setting("memory_budget")
if not budget or budget.get("store") != "options" or budget.get("hidden") is not True or "renderer" not in budget.get("abi", []):
    fail.append("memory_budget is not the graphics mod's hidden setting, kept in the settings file and read by the renderer")
tier = menu[menu.index("int menu_memory_tier() {"):]
if "s.memory_budget" not in tier[:tier.index("\n}\n")]:
    fail.append("menu_memory_tier does not read memory_budget from the snapshot")
rules = (ROOT / "game/crates/longshot-game/src/engine_rules.rs").read_text(encoding="utf-8")
if 'out.push(("memory_budget", p.clamp(0, 5)));' not in rules:
    fail.append("a Quality preset does not set memory_budget to its tier")
for f in fail:
    print("FAIL: " + f)
if not fail:
    print("ok: memory_budget is one setting, the game's, read by the renderer")
sys.exit(1 if fail else 0)
