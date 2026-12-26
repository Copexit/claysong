"""The DLSS FG through setting (main #2926): who runs NVIDIA DLSS Frame Generation's frames, NVIDIA Streamline or NVIDIA's
NGX, chosen in the game. Game-free, no compiler.

With NVIDIA Streamline's files beside the game's exe, Streamline made DLSS FG's frames whenever the saved rows asked for
them (Frame generation Fixed, by DLSS FG, NVIDIA DLSS or DLAA): the only way to have NGX make them was RX_VK_DLSSG=0.
Now the graphics mod's dlss_fg_through setting chooses, where both can run (Streamline's files pass dlssg_load's checks,
and NGX's DLSS-G runtime is in a folder NGX looks in) and DLSS FG is chosen. Streamline starts before Vulkan from the
run's settings, so a change applies after a restart, said by this row alone. Checked here, from the sources:
- its declaration (game/mods/graphics/mod.toml): key, values, default, place after Frame generation by, its restart
  (LS_FG_THROUGH_RESTART), hidden and locked by the renderer's fg_through (dlssg_rules.h ThroughRow), as the C side's
  numbers say;
- the renderer reads it as the start's (saved_rows, settings_start) and as the game holds it now (rows_now,
  settings_now), says it in its status (fg_through, LS_FG_THROUGH_RESTART), and a saved NGX needs NGX's DLSS-G runtime;
- Streamline's signature is the same check dlssg_load makes, on a thread of its own where Streamline does not start;
- every strings file has the row's sentences, and the docs and the switch table name it.
The rules themselves (dlssg_rules.h through_row, through_restart) are tests/dlssg_rules_test.cpp's; the rows' data
(its lines, lock and restart from the status) are game/crates/api's rows_data_tests.

    python -I -B tests/test_dlss_fg_through.py
"""
import json
import re
import sys
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"

SENTENCES = (
    "DLSS FG through",
    "Who runs NVIDIA DLSS Frame Generation: NVIDIA Streamline, which shows its frames at even times with its own Reflex, or "
    "NVIDIA's NGX, as in a game without Streamline. Streamline runs at a Fixed multiplier with NVIDIA DLSS or DLAA. Shown "
    "where both can run. Applies after a restart.",
    "NVIDIA's NGX makes DLSS FG's frames, as in a game without NVIDIA Streamline.",
    "After a restart, NVIDIA's NGX makes DLSS FG's frames. Until then, NVIDIA Streamline makes them.",
    "NVIDIA Streamline makes a Fixed multiplier's frames only: choose Fixed on the Frame generation row for it.",
    "DLSS FG is unavailable through NGX in this run. Try Streamline with Fixed and NVIDIA DLSS or DLAA after a restart.",
)


def need(ok, why):
    if not ok:
        raise SystemExit("FAIL: " + why)


def read(path):
    return path.read_text(encoding="utf-8")


def main():
    # the declaration
    mod = tomllib.loads(read(ROOT / "game" / "mods" / "graphics" / "mod.toml"))
    ids = [s["id"] for s in mod["settings"]]
    need("dlss_fg_through" in ids, "graphics mod.toml: no dlss_fg_through setting")
    need(ids.index("dlss_fg_through") == ids.index("frame_generation_by") + 1,
         "dlss_fg_through: not right after Frame generation by")
    s = mod["settings"][ids.index("dlss_fg_through")]
    need(s["type"] == "choice" and s["options"] == ["Streamline", "NGX"] and s.get("default", 0) == 0,
         "dlss_fg_through: not Streamline (0, the default) or NGX (1)")
    need(s["store"] == "options" and s["abi"] == ["renderer"] and s.get("presetExempt") is True,
         "dlss_fg_through: not a saved renderer setting outside the presets")
    need(s["place"] == mod["settings"][ids.index("frame_generation_by")]["place"],
         "dlss_fg_through: not in Frame generation by's section")
    need(s["label"] == SENTENCES[0] and s["help"] == SENTENCES[1], "dlss_fg_through: its label or help is not main's")
    need(not s.get("restart"), "dlss_fg_through: restart = true asks a restart where the renderer says none")

    # (the C side's numbers the data reads: LS_FG_THROUGH_RESTART and ThroughRow)
    caps = read(ROOT / "game" / "settings_caps.h")
    need("LS_FG_THROUGH_RESTART = 1u << 4," in caps and "uint8_t fg_through;" in caps,
         "settings_caps.h: no LS_FG_THROUGH_RESTART at bit 4, or no fg_through")
    need(s["restartWhen"] == "bit(status.fgBits, 16)", "dlss_fg_through: its restart is not LS_FG_THROUGH_RESTART")
    need(s["hideWhen"] == "status.fgThrough == 0", "dlss_fg_through: not hidden at THROUGH_HIDDEN")
    rules = read(VK / "dlssg_rules.h")
    row = re.search(r"enum ThroughRow \{(.*?)\};", rules, re.S).group(1)
    names = re.findall(r"^\s*(THROUGH_\w+),", row, re.M)
    need(names == ["THROUGH_HIDDEN", "THROUGH_SWITCH", "THROUGH_AUTO", "THROUGH_UPSCALER", "THROUGH_CHOICE"],
         "dlssg_rules.h ThroughRow: not the numbers the declaration reads (0 hidden ... 4 the choice)")
    need("constexpr int kThroughStreamline = 0, kThroughNgx = 1;" in rules, "dlssg_rules.h: not Streamline 0, NGX 1")
    locks = {r["when"]: r["text"] for r in s["lockedWhen"]}
    need(locks.get("status.fgThrough == 2") == SENTENCES[4] and "status.fgThrough == 1" in locks and
         "status.fgThrough == 3" in locks and not any("== 4" in w for w in locks),
         "dlss_fg_through: not locked at RX_VK_DLSSG=0, Auto and an Upscaler Streamline is not started with only")
    need(s["hints"][1] == SENTENCES[2], "dlss_fg_through: NGX's line is not main's")

    # the renderer reads it
    whole = read(VK / "vk_dlssg.cpp")
    cut = whole.index("\n#else  // (no Streamline SDK in this build")   # (the stubs of a build without Streamline after it)
    sl, stubs = whole[:cut], whole[cut:]
    need("s.through = std::clamp(at.dlss_fg_through, 0, 1);" in block(sl, "void saved_rows(dlssg_rules::Start& s) {"),
         "saved_rows: the start does not read the DLSS FG through setting as the run started")
    now = block(sl, "dlssg_rules::Start rows_now(const State& s) {")
    need("settings_now().dlss_fg_through" in now and "dlssg_rules::through_saved(" in now and
         "dlss_fg_runtime_found()" in now, "rows_now: not the setting as the game holds it, NGX only with its runtime")
    load = block(sl, "PFN_vkGetInstanceProcAddr dlssg_load() {")
    need("s.start.through == dlssg_rules::kThroughNgx && !dlss_fg_runtime_found()" in load and
         "dlssg_rules::through_keeps_out(s.start)" in load and
         "vk: Streamline: not started: the DLSS FG through setting chooses NVIDIA's NGX" in load,
         "dlssg_load: a saved NGX without its runtime, or the setting keeping Streamline out, is not said")
    thread = load.index("std::thread([path]")
    need(load.index("!dlssg_rules::starts(s.start)") < thread < load.index("if (!dlssg_rules::starts(s.start) || !s.could)"),
         "dlssg_load: the signature's own thread is not made where Streamline does not start, before the start returns")
    need("verifyEmbeddedSignature" in load[thread:thread + 300], "dlssg_load: the thread is not dlssg_load's own check")
    need("dlssg_rules::through_restart(run_of(s), through_could(s), rows_now(s), s.start.through)" in
         block(sl, "int dlssg_through_restart() {"), "dlssg_through_restart: not dlssg_rules.h's rule")
    need("dlssg_rules::through_row(offered, now)" in block(sl, "int dlssg_through_row() {"),
         "dlssg_through_row: not dlssg_rules.h's rule")
    need("!dlssg_through_restart()" in block(sl, "int dlssg_restart_needed() {"),
         "dlssg_restart_needed: also says the restart the DLSS FG through row takes (two rows name it)")
    need("int dlssg_through_row() { return 0; }" in stubs and "int dlssg_through_restart() { return 0; }" in stubs,
         "vk_dlssg.cpp: a build without Streamline has no stubs for the row")
    fg = read(VK / "menu" / "framegen.cpp")
    need("dlssg_through_restart() ? LS_FG_THROUGH_RESTART" in block(fg, "unsigned framegen_status_bits() {"),
         "framegen_status_bits: no LS_FG_THROUGH_RESTART")
    need("out->fg_through = (uint8_t)framegen_through_row();" in read(VK / "vk_menu.cpp"),
         "vk_menu.cpp: the status has no fg_through")
    dlss = read(VK / "vk_dlss.cpp")
    found = block(dlss, "bool dlss_fg_runtime_found() {", unique=False)   # (the first: the stub follows)
    need("runtime_dirs(game)" in found and "kFgRuntimeName" in found and "static const bool found" in found,
         "dlss_fg_runtime_found: not NGX's folders for its DLSS-G runtime, once a run")
    need("bool dlss_fg_runtime_found() { return false; }" in dlss, "vk_dlss.cpp: a build without DLSS has no stub")

    # the words
    for f in sorted((ROOT / "game" / "mods" / "menu" / "strings").glob("*.json")):
        strings = json.loads(read(f))
        missing = [t for t in SENTENCES if t not in strings]
        need(not missing, "%s: no translation of %s" % (f.name, missing))
    switches = read(VK / "switches.def")
    need(re.search(r"SW\(RX_VK_DLSSG, .*DLSS FG through is Streamline.*whatever the DLSS FG through row says", switches),
         "switches.def: RX_VK_DLSSG does not name the DLSS FG through row")
    for doc in ("docs/user/graphics-and-controls.md", "docs/user/advanced.md", "docs/dev/reference/upscalers.md"):
        need("DLSS FG through" in read(ROOT / doc), "%s: does not name the DLSS FG through row" % doc)
    print("PASS: the DLSS FG through setting, its status and the renderer's reading of it")


if __name__ == "__main__":
    main()
