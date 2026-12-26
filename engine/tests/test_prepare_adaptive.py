"""The preparation's adaptive workers (gpu/vk/prepare_workers.h Pool / decide, vk_draw.cpp prepare_pool): every parallel
preparation step takes its items inside a Turn of one shared pool, which adds a worker while MemAvailable and the heat allow
it and parks one under pressure, between items. Builds and runs tests/prepare_adaptive_test.cpp (grow and park decisions
from synthetic readings, the rate-limited log, parked workers, every item once), and checks that each step uses the pool.

python -I -B tests/test_prepare_adaptive.py [--cxx g++]
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "g++"]

ROOT = Path(__file__).resolve().parents[1]


def check_source():
    draw = (ROOT / "gpu/vk/vk_draw.cpp").read_text(encoding="utf-8")
    for step in ('"shader programs", !background', '"state list programs"', '"state list keys"', '"state list variants"',
                 '"compute warm"', '"stage libraries"', '"noted pipelines"));', '"compute pipelines"'):
        if step not in draw:
            raise SystemExit("a preparation step no longer uses the adaptive pool: " + step)
    if draw.count("const prepare_workers::Turn turn(") != 6 or "warm_bounded::run_pooled(progs.size(), pool," not in draw:
        raise SystemExit("a preparation step takes its items outside the pool's turn")
    if 'env_int("RX_VK_PREPARE_ADAPTIVE", kAdaptive)' not in draw:
        raise SystemExit("prepare_pool no longer reads RX_VK_PREPARE_ADAPTIVE")
    if 'env_int("RX_VK_PREPARE_ANON_CAP_MB", kAnonCapMb)' not in draw or "r.anon_mb = process_anon_swap_mb();" not in draw:
        raise SystemExit("prepare_pool no longer caps the process's anon + swap (RX_VK_PREPARE_ANON_CAP_MB)")
    if '\\"cut_short\\": %llu' not in draw or draw.count("prepare_note_cut_short(") < 4:
        raise SystemExit("prepare_status.json no longer counts the steps the memory floor cut short")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    check_source()
    with tempfile.TemporaryDirectory(prefix="prepare-adaptive-") as tmp:
        exe = Path(tmp) / "prepare-adaptive"
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-pthread",
                        str(ROOT / "tests/prepare_adaptive_test.cpp"), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True, timeout=120)


if __name__ == "__main__":
    main()
