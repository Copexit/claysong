"""scripts/perf.py names a profile's frames from the game folder the profile was written in, with no --maps
(scripts/profiling/folder.py, default_maps): the game writes a profile to <game>/diagnostics/logs/profile-<time>, three
levels below the folder with the binaries. Looking only two levels up found nothing there, so every report.md showed
bare claysong+<offset> frames.

python -I -B tests/test_perf_maps.py
"""
import os
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from profiling import folder  # noqa: E402


def main():
    os.environ.pop("RX_MAPS", None)
    with tempfile.TemporaryDirectory() as t:
        game = Path(t) / "rt-x"
        prof = game / "diagnostics" / "logs" / "profile-20261129-002536"
        prof.mkdir(parents=True)
        assert folder.default_maps(str(prof)) is None, "no binaries anywhere: no symbols"
        (game / "longshot-game").write_bytes(b"")
        got = folder.default_maps(str(prof))
        assert got == str(game), "a profile in <game>/diagnostics/logs: the game folder, not %r" % got
        copied = game / "copy" / "profile-1"
        copied.mkdir(parents=True)
        assert folder.default_maps(str(copied)) == str(game), "a profile two levels below the game folder still works"
    print("ok")


if __name__ == "__main__":
    main()
