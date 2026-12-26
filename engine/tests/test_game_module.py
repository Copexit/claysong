"""The runtime loads the game module (host/game_module.c), without a game: fake modules (tests/game_module_fake.c),
built as shared libraries, loaded the way the builder's play has the runtime load game.so (CLAYSONG_GAME_MODULE), and
each refusal's sentence.

- a module of this table ABI and lift ABI loads: the image's constants reach the runtime's names (hos_image_base ...),
  a call and a lookup go through the module's, the replace sites' callee is the module's, and a mark the runtime sets
  through A64_DIRTY is the module's own;
- a missing file, a library without ls_game_module, a module of another table ABI, one lifted with another lift ABI
  (a64_config.h's base) and one whose table is incomplete are each refused with their sentence, and nothing is taken;
- a runtime with no game linked in and no CLAYSONG_GAME_MODULE loads game.so beside it, and without one says so.

Linux (dlopen); on Windows the same code loads game.dll by LoadLibraryExW, which this check does not run.

python -I -B tests/test_game_module.py [--cc clang]
"""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cc", "{clang}"]
RUN_ALL_SKIP = {"windows": "the module load is checked on Linux, by dlopen"}

ROOT = Path(__file__).resolve().parents[1]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--cc", default="clang")
    a = p.parse_args()
    if os.name == "nt" or sys.platform == "darwin":
        print("PASS (skipped: the module load is checked on Linux)")
        return
    inc = ["-I", str(ROOT / "host" / "posix"), "-I", str(ROOT / "host"), "-I", str(ROOT / "builder" / "rt"),
           "-I", str(ROOT / "third_party" / "opus" / "include")]
    with tempfile.TemporaryDirectory(prefix="game-module-") as tmp:
        tmp = Path(tmp)
        fakes = {"good": [], "abi": ["-DFAKE_ABI=99"], "base": ["-DFAKE_BASE=0x200000000000ULL"],
                 "incomplete": ["-DFAKE_INCOMPLETE"], "noentry": ["-DFAKE_NO_ENTRY"]}
        for name, defs in fakes.items():
            subprocess.run([a.cc, "-std=c11", "-O1", "-fPIC", "-shared", "-Wall", "-Werror", "-mcx16", *defs, "-I",
                            str(ROOT / "builder" / "rt"), str(ROOT / "tests" / "game_module_fake.c"), "-o",
                            str(tmp / ("%s.so" % name))], check=True)
        exe = tmp / "game_module_test"
        subprocess.run([a.cc, "-std=gnu11", "-O1", "-g", "-mcx16", "-D_GNU_SOURCE", "-DA64_RUNTIME", *inc,
                        str(ROOT / "tests" / "game_module_test.c"), str(ROOT / "host" / "game_module.c"), "-ldl", "-o",
                        str(exe)], check=True)
        cases = [("good.so", "ok"), ("missing.so", "did not load"), ("noentry.so", "is not a game module"),
                 ("abi.so", "does not speak this runtime's module ABI"), ("base.so", "another lift ABI"),
                 ("incomplete.so", "its table is incomplete"), ("-", "has no game in it")]
        for module, expect in cases:
            path = "-" if module == "-" else str(tmp / module)
            env = {k: v for k, v in os.environ.items() if k != "CLAYSONG_GAME_MODULE"}
            r = subprocess.run([str(exe), path, expect], capture_output=True, text=True, timeout=60, env=env)
            if r.returncode:
                raise SystemExit("FAIL: %s\n%s%s" % (module, r.stdout, r.stderr))
        # (no CLAYSONG_GAME_MODULE and no game linked in: game.so beside the executable, as RX_GAME_MODULE's game folder
        # holds it)
        (tmp / "game.so").write_bytes((tmp / "good.so").read_bytes())
        r = subprocess.run([str(exe), "-", "ok"], capture_output=True, text=True, timeout=60, env=env)
        if r.returncode:
            raise SystemExit("FAIL: game.so beside the executable\n%s%s" % (r.stdout, r.stderr))
    print("PASS: a fitting game module loads and the runtime sees its constants, calls, callee and marks; a missing "
          "file, no ls_game_module, another table ABI, another lift ABI, an incomplete table and no module at all are "
          "each refused with their sentence; game.so beside the runtime loads")


if __name__ == "__main__":
    main()
