"""RX_VK_EXTRAS_NOTE_SKIP (gpu/vk/vk_draw.cpp draw): in a note-only recording (the game's upscaler and SGSR) a draw runs the
SGSR scene note and the extras that read live state, and leaves the env-gated rest of the extras chain out. Checks, from the
source: the switch is decided per draw on the live flag, the note-only recording, the Upscaler Off, no frame generation
inputs and no dump; the scene note, hidden_depth_draw, the mods' history hooks and after-draw effects, the prune and the
memo still read draw_extras; every other extra reads `extras`; skin_check and dlss_trace_draw are left out only under
note_skip, with the SkinnedDraw skin_check would have left.

python -I -B tests/test_extras_note_skip.py
"""
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
src = (ROOT / "gpu" / "vk" / "vk_draw.cpp").read_text(encoding="utf-8")
draw = src[src.index("    const bool draw_extras = rec_draw_extras || dump_on();"):]   # (draw(), from its extras on)
draw = draw[:draw.index("\nnamespace {\n\nstruct DepthBatchPipeKey")]
flags = (ROOT / "gpu" / "vk" / "vk_live_flags.h").read_text(encoding="utf-8")

pred = re.search(r"const bool note_skip = (.*?);", draw, re.S).group(1)
for need in ("draw_extras", "live_flag(LF_EXTRAS_NOTE_SKIP)", "rec_extras_note_only", "temporal_off()",
             "!temporal_fg_inputs()", "!dump_on()"):
    assert need in pred, "note_skip lacks " + need
assert "const bool extras = draw_extras && !note_skip;" in draw
assert '"RX_VK_EXTRAS_NOTE_SKIP"' in flags and "LF_EXTRAS_NOTE_SKIP" in flags

# (draw_extras itself only where the note, the live-state extras, the prune and the memo read it)
allowed = ("const bool draw_extras", "const bool note_skip = draw_extras", "const bool extras = draw_extras",
           "if (__builtin_expect(draw_extras, 0) && at.n && at.color[0] && at.depth) {",   # (the scene note)
           "const bool prune_lifted = draw_extras", "(!draw_extras || prune_lifted)",
           "const bool extras_block_memo = draw_extras", "if (draw_extras) (extras_block_memo",
           "if (__builtin_expect(draw_extras, 0)) {\n        SkinnedDraw skinned{};")
rest = draw
for a in allowed:
    assert a in rest, "missing: " + a
    rest = rest.replace(a, "", 1)
left = [l.strip() for l in rest.splitlines() if re.search(r"\bdraw_extras\b", l) and not l.strip().startswith("//")]
assert not left, "draw_extras read where note_skip should apply: %s" % left
assert len(re.findall(r"__builtin_expect\(extras\b", draw)) >= 12

g = block(draw, "if (__builtin_expect(draw_extras, 0)) {\n        SkinnedDraw skinned{};")
guard = block(g, "if (!note_skip) {")
assert "skin_check(" in guard and "dlss_trace_draw(" in guard
for live in ("hidden_depth_draw(", "program_hooks_now()", "fx_after_any("):
    assert live in g and live not in guard, live + " must run under note_skip too"
print("OK")
