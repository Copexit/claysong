"""The Steam Deck's own sensors: host/pad_sdl.c asks the builder for them (game_builder_deck_imu, build_core::deck_imu)
only where the pad path has nothing, and lets them go when it does not need them.

- asked only when no pad was read, Motion controls are on and no open pad has sensors of its own;
- released (their setting put back by the builder) when Motion goes off or a pad's own sensors take over;
- released at shutdown;
- their reading has a source of its own in motion_poll (MOTION_SRC_DECK), never a pad's.
The reader itself (the reports, the setting's framing, its timers) is build_core::deck_imu's Rust unit tests.
Run: python -I tests/test_deck_imu.py
"""
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]


def source_checks():
    pad = (ROOT / "host" / "pad_sdl.c").read_text(encoding="utf-8")
    defects = []
    if "return game_builder_deck_imu(want && on, accel, gyro);" not in pad:
        defects.append("pad_sdl.c: deck_poll does not ask the builder (game_builder_deck_imu), gated on HOS_DECK_IMU")
    if "const int deck_read = !read && want && !any && deck_poll(1, deck_a, deck_g);" not in pad:
        defects.append("pad_sdl.c: the Deck's sensors are not gated on no pad read, Motion controls on, no pad with sensors")
    if "if (!want || any) deck_poll(0, NULL, NULL);" not in pad:
        defects.append("pad_sdl.c: the Deck's sensors are not released when a pad's own sensors take over or Motion goes off")
    shutdown = pad[pad.find("rh_shutdown();"):] if "rh_shutdown();" in pad else ""
    if "deck_poll(0, NULL, NULL);" not in shutdown:
        defects.append("pad_sdl.c: the Deck's sensors are not released at shutdown")
    if "const int src = deck_read ? MOTION_SRC_DECK : pick;" not in pad:
        defects.append("pad_sdl.c: the Deck's reading has no source of its own in motion_poll (MOTION_SRC_DECK)")
    return defects


def main():
    defects = source_checks()
    for d in defects:
        print("FAIL: " + d)
    if not defects:
        print("ok: the Deck's sensors asked of the builder only as the pad path's fallback, and released")
    return 1 if defects else 0


if __name__ == "__main__":
    sys.exit(main())
