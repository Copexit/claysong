"""The game's settings as a typed snapshot, and what the renderer alone knows (MKWVK_API_VERSION 71, #2434), wired from
the renderer to the game side, game-free, in the source:

  - vk_api.h: MkwVkRenderer's version-71 members, settings_apply, capabilities and renderer_status, right after version
    69's control_state (tests/vk_host_members.py's rule); MKWVK_API_VERSION 71 or later; it reaches the generated
    game/settings_abi.h and the hand-written game/settings_caps.h through game/game.h (test_game_boundary.py's rule);
  - gpu/vk/vk_replay.cpp's mkwvk_init sets each, renderer_guard.h guards each, vk_menu.cpp's menu_settings_apply refuses a
    snapshot of another layout and walks LS_SETTINGS_INTS, a restart's row from at_start;
  - host/rx_backend.c wraps each (rx_settings_apply, rx_capabilities, rx_renderer_status), asking for version 71;
    game_host.h and host-sys's ffi.rs declare them;
  - version 74's renderer_action and renderer_effects (the game's actions typed, a mod's screen effects) follow them, set,
    guarded and wrapped the same way (rx_renderer_action, rx_renderer_effects, asking for version 74);
  - game/settings_abi.h is schema-gen's (its first line names the generator), with LS_SETTINGS_LAYOUT.

    python -I -B tests/test_settings_hero.py
"""
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402
from vk_host_members import api_version, in_order, renderer_members, renderer_table  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
V69 = ["control_state"]
V71 = ["settings_apply", "capabilities", "renderer_status"]
V74 = ["renderer_action", "renderer_effects"]
V76 = ["output_preview"]
WRAPS = {"settings_apply": "int rx_settings_apply(const LsSettings *now, const LsSettings *at_start)",
         "capabilities": "int rx_capabilities(LsCapabilities *out)",
         "renderer_status": "int rx_renderer_status(LsRendererStatus *out)"}
WRAPS76 = {"output_preview": "int rx_output_preview(int op, uint32_t width, uint32_t height)"}
WRAPS74 = {"renderer_action": "int rx_renderer_action(const LsRendererAction *action)",
           "renderer_effects": "int rx_renderer_effects(const char *mod_id, LsEffectStatus *out, int cap)"}


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def main():
    failures = []

    def true(what, ok, detail=""):
        if not ok:
            failures.append(what + ("\n    " + str(detail)[:1500] if detail else ""))

    api = read("gpu/vk/vk_api.h")
    true("vk_api.h: MKWVK_API_VERSION 71 or later", api_version(api) >= 71)
    members = renderer_members(api)
    true("vk_api.h: the version-71 members right after control_state, then version 74's", in_order(members, V69 + V71 + V74 + V76),
         members[-8:])
    true("vk_api.h: MKWVK_API_VERSION 74 or later (renderer_action, renderer_effects)", api_version(api) >= 74)
    game_h = read("game/game.h")
    true("game/game.h (the one game header vk_api.h includes) includes the snapshot's and the capabilities' headers",
         '#include "settings_abi.h"' in game_h and '#include "settings_caps.h"' in game_h and
         '#include "../../game/game.h"' in api)
    replay = read("gpu/vk/vk_replay.cpp")
    set_ = renderer_table(replay)
    guard = read("gpu/vk/renderer_guard.h")
    for m in V71 + V74 + V76:
        true("vk_replay.cpp: mkwvk_init sets " + m, m in set_)
        true("renderer_guard.h: guard_renderer guards " + m, "MKWVK_GUARD(%s);" % m in guard)
    menu = read("gpu/vk/vk_menu.cpp")
    apply = block(menu, "int menu_settings_apply(const LsSettings* now, const LsSettings* at_start) {")
    true("vk_menu.cpp: menu_settings_apply refuses a snapshot of another layout first",
         apply.index("if (!snapshot_ok(now) || !snapshot_ok(at_start)) return 0;") < apply.index("menu::settings_appliers()"), apply)
    # (#2434 f: each module's applier takes what it holds or acts on, a restart's from at_start: take_setting(held, at_start.x))
    true("the appliers are given both snapshots", "a.apply(*now, *at_start);" in apply, apply)
    true("vk_menu.cpp: nothing of a snapshot goes back from the renderer (no save, no line handed back)",
         not re.search(r"\bsave\(\)|hand_back_lines|game_options_load", apply), apply)
    true("vk_menu.cpp: the snapshots are kept by pointer for settings_now and settings_start, before menu_init too",
         apply.index("settings_now_at.store(now, std::memory_order_release);") < apply.index("if (!menu_inited"), apply)
    backend = read("host/rx_backend.c")
    host_h = read("host/game_host.h")
    ffi = re.sub(r"\s+", " ", read("game/crates/host-sys/src/ffi.rs"))
    for m, sig in WRAPS.items():
        wrap = block(backend, sig + " {")
        true("rx_backend.c: %s asks for version 71 and calls %s" % (sig.split("(")[0], m),
             "vk->version >= 71" in wrap and ("vk->%s(" % m) in wrap, wrap)
        true("game_host.h declares " + sig, sig + ";" in host_h)
        name = sig.split("(")[0].split()[-1]
        true("host-sys ffi.rs declares " + name, ("pub fn %s(" % name) in ffi)
    for m, sig, v in [(m, s, 74) for m, s in WRAPS74.items()] + [(m, s, 76) for m, s in WRAPS76.items()]:
        wrap = block(backend, sig + " {")
        true("rx_backend.c: %s asks for version %d and calls %s" % (sig.split("(")[0], v, m),
             ("vk->version >= %d" % v) in wrap and ("vk->%s(" % m) in wrap, wrap)
        true("game_host.h declares " + sig, sig + ";" in host_h)
        name = sig.split("(")[0].split()[-1]
        true("host-sys ffi.rs declares " + name, ("pub fn %s(" % name) in ffi)
    abi = read("game/settings_abi.h")
    true("game/settings_abi.h is schema-gen's", abi.startswith("/* Generated by game/tools/schema-gen"), abi[:200])
    true("game/settings_abi.h has its layout's hash", re.search(r"#define LS_SETTINGS_LAYOUT 0x[0-9a-f]{16}ull", abi))
    if failures:
        for f in failures:
            print("FAIL: " + f)
        sys.exit(1)
    print("ok: the settings snapshot and the capabilities wired from the renderer to the game side")


if __name__ == "__main__":
    main()
