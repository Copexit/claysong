"""Game-free: a compute network already remembered as left out on this card (left_out_keys) is not logged as "vk: in play:".

The 11 movie-upscaler networks the phone leaves out were said in play on every launch, though translate_into throws them out
before translating (left_out_known, the file claysong_left_out_<stamp>.bin). Checked on the source (gpu/vk/vk_shader.cpp):
  - program_pick asks left_out_known before miss_note, for computes;
  - translate_into still asks it first, before any translation.
On the phone: the second launch after a build has 0 'vk: in play: compute' lines for them.

python -I -B tests/test_left_out_not_in_play.py
"""
from pathlib import Path
import sys

SRC = Path(__file__).resolve().parents[1] / "gpu" / "vk" / "vk_shader.cpp"


def body(text, head):
    i = text.index(head)
    j = text.index("{", i)
    depth = 0
    for k in range(j, len(text)):
        depth += {"{": 1, "}": -1}.get(text[k], 0)
        if depth == 0:
            return text[j:k + 1]
    raise AssertionError("unbalanced braces after " + head)


def main():
    text = SRC.read_text(encoding="utf-8")
    pick = body(text, "const Program* program_pick(")
    note = pick.find("miss_note(")
    guard = pick.find("left_out_known(key)")
    if note < 0 or guard < 0 or guard > note:
        sys.exit("FAIL: program_pick logs a known left-out network as in play (no left_out_known before miss_note)")
    tr = body(text, "void translate_into(Program& p")
    if tr.find("left_out_known(p.key)") < 0 or tr.find("left_out_known(p.key)") > tr.find("translate(env"):
        sys.exit("FAIL: translate_into no longer throws a known left-out network out before translating it")
    print("ok")


if __name__ == "__main__":
    main()
