"""The frame phases (game/crates/game-sites' phase.rs, exported as game/phases.h's game_phase_run) and where they are
run, without a game.

The phases' own behaviour is checked by the crate's tests (phase.rs: the order callbacks run in, by order then by when
added, and none after its removal); they replaced tests/game_phases_test.c, which ran game/phases.c. Here, in the source:

- with nothing added a run is one relaxed atomic load and a return, before anything else (the parity gates' rule: an
  empty registry is a provable no-op);
- the acquire phase is run first in host/nn_vi.c's hos_vi_native_acquire, before the pacing's returns and its sleep.

(That the game compiles game/ is build-compile's own test, src/host_sources_tests.rs.)

python -I -B tests/test_game_phases.py
"""
import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block   # noqa: E402


def check(cond, what):
    if not cond:
        raise SystemExit("FAIL: " + what)


def source_checks():
    phases = (ROOT / "game" / "crates" / "game-sites" / "src" / "phase.rs").read_text(encoding="utf-8")
    run = phases[phases.index("pub fn run(phase: Phase, frame: u64) {"):]
    body = run[run.index("{") + 1:].lstrip()
    check(body.startswith("let p = phase as usize;\n    if PHASES_STATE.live[p].load(Ordering::Relaxed) == 0 {\n        return;\n    }"),
          "game-sites' phase::run does not begin with its one relaxed load and return (%r)" % body[:120])
    ffi = (ROOT / "game" / "crates" / "game-sites" / "src" / "ffi.rs").read_text(encoding="utf-8")
    check("pub extern \"C\" fn game_phase_run(phase: c_int, frame: u64) {" in ffi, "game-sites does not export game_phase_run")

    vi = (ROOT / "host" / "nn_vi.c").read_text(encoding="utf-8")
    acquire = block(vi, "void hos_vi_native_acquire(int active) {")
    at = acquire.find("game_phase_run(GAME_PHASE_ACQUIRE, acquired++);")
    check(at >= 0, "host/nn_vi.c: hos_vi_native_acquire does not run GAME_PHASE_ACQUIRE")
    for later in ("if (no_pacing || !next_frame_at) return;", "hos_sleep_ns(until - now);"):
        check(0 <= at < acquire.index(later), "host/nn_vi.c: the acquire phase runs after %r" % later)
    check('#include "../game/game.h"' in vi, "host/nn_vi.c does not include game/game.h")
    game_h = (ROOT / "game" / "game.h").read_text(encoding="utf-8")
    check('#include "phases.h"' in game_h, "game/game.h does not include game/phases.h (game_phase_run, for host/nn_vi.c)")
    native = (ROOT / "host" / "nvn_native.c").read_text(encoding="utf-8")
    texture = block(native, "NV(nvnWindowAcquireTexture) {")
    check(texture.index("hos_vcore_away()") < texture.index("hos_vi_native_acquire(") < texture.index("hos_vcore_back()"),
          "host/nvn_native.c: the acquire (and its phase) no longer runs with the virtual core given up")


def main():
    argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
    source_checks()
    print("PASS: the empty run is one relaxed load; the acquire phase runs first at the window acquire")


if __name__ == "__main__":
    main()
