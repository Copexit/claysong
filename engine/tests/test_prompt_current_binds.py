"""Game-free: the controls the button prompts follow (BINDS): host/prompts_binds.c's hos_prompts_current_binds, compiled as
it is over a stand-in hos_binding: each Switch button's pad input, then its first key (the second slot's when the first is
clear or not a key), then the first key of each way the keys move. A movement key changed without the buttons' part
changing is noticed, and each set of movement keys gives its own controls.

python -I -B tests/test_prompt_current_binds.py [--cc gcc]
"""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cc", "{cc}"]

ROOT = Path(__file__).resolve().parents[1]
SW_N = 16
BIND = {0: 0, 1: 10, 3: 17}   # (a few Switch buttons' pad inputs; the others unbound: -1)
KEYS = {0: (0x45, 0), 1: (0, 0x01), 2: (0x07, 0), 4: (0x100, 0x46), 5: (0x100, 0)}   # (first, second slot)
WASD = ((0x57, 0), (0x53, 0), (0x41, 0), (0x44, 0))
MOVES = {"W A S D": WASD, "up on I": ((0x49, 0),) + WASD[1:], "up on I, second slot": ((0, 0x49),) + WASD[1:],
         "up unbound": ((0, 0),) + WASD[1:], "down past the keys": (WASD[0], (0x1FF, 0x4B)) + WASD[2:]}


def check(cond, what):
    if not cond:
        raise SystemExit("FAIL: " + what)


def first(k):
    """first_key's answer for a button's two slots"""
    a, b = k
    if a <= 0 or a > 0xFF:
        a = b
    return a if 0 < a <= 0xFF else 0


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default="gcc")
    a = p.parse_args()
    harness = "\n".join([
        "#include <stdio.h>", "#include <stdlib.h>", '#include "host/prompts_parts.h"',
        "static int move_key[4][2];",
        "int hos_binding(int set, int button, int slot) {",
        "    if (set == HOS_BIND_KEY) {",
        "        if (button >= HOS_KEY_MOVE_UP && button <= HOS_KEY_MOVE_RIGHT) return move_key[button - HOS_KEY_MOVE_UP][slot];",
        *("        if (button == %d) return slot ? %d : %d;" % (b, k[1], k[0]) for b, k in KEYS.items()),
        "        return 0;",
        "    }",
        *("    if (button == %d) return %d;" % kv for kv in BIND.items()),
        "    return -1;",
        "}",
        "int main(void) {",
        "    const char *m = getenv(\"MOVE_KEYS\");",
        "    if (!m || sscanf(m, \"%d %d %d %d %d %d %d %d\", &move_key[0][0], &move_key[0][1], &move_key[1][0], &move_key[1][1],",
        "                     &move_key[2][0], &move_key[2][1], &move_key[3][0], &move_key[3][1]) != 8) return 2;",
        "    int bind[BINDS] = {0};",
        "    hos_prompts_current_binds(bind);",
        "    for (int i = 0; i < BINDS; i++) printf(\"%d\\n\", bind[i]);",
        "    return 0;",
        "}", ""])
    with tempfile.TemporaryDirectory() as tmp:
        c, exe = Path(tmp) / "binds.c", Path(tmp) / ("binds.exe" if os.name == "nt" else "binds")
        c.write_text(harness, encoding="utf-8")
        subprocess.run([a.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-I", str(ROOT), str(c),
                        str(ROOT / "host" / "prompts_binds.c"), "-o", str(exe)], check=True)
        binds = {}
        for name, move in MOVES.items():
            env = dict(os.environ, MOVE_KEYS=" ".join("%d %d" % k for k in move))
            binds[name] = [int(x) for x in subprocess.run([str(exe)], check=True, capture_output=True, text=True,
                                                         env=env).stdout.split()]
    pads = [BIND.get(b, -1) for b in range(SW_N)]
    keys = [first(KEYS.get(b, (0, 0))) for b in range(SW_N)]
    for name, move in MOVES.items():
        got = binds[name]
        check(len(got) == 2 * SW_N + 4, "current_binds, %s: %d controls, not %d" % (name, len(got), 2 * SW_N + 4))
        check(got[:SW_N] == pads, "current_binds, %s: the pad inputs %s, not %s" % (name, got[:SW_N], pads))
        check(got[SW_N:2 * SW_N] == keys, "current_binds, %s: the first keys %s, not %s" % (name, got[SW_N:2 * SW_N], keys))
        check(got[2 * SW_N:] == [first(k) for k in move],
              "current_binds, %s: %s after the buttons, not the movement keys' first keys" % (name, got[2 * SW_N:]))
    check(len({tuple(b) for b in binds.values()}) == len({tuple(first(k) for k in m) for m in MOVES.values()}),
          "current_binds does not tell the movement keys' changes apart")
    print("ok: current_binds (%d sets of movement keys)" % len(MOVES))


if __name__ == "__main__":
    main()
