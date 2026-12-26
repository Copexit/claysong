"""The program cache's key holds the run's render settings only (gpu/vk/cache_key_canon.h kRenderSettings).

A cheat in the run's settings (CLAYSONG_SET=...,system/cheats:heart_protection=1) must never ask for a new preparation of
the shader cache (hours on a phone). The key holds what changes the programs the translator makes: the device, the
translator, its switches, and the few settings the renderer reads into a translation input. This builds and runs
tests/cache_key_settings_test.cpp (cheats, field of view, resolution and grass leave the key; render settings move it) and
checks each kRenderSettings row: its switch is that setting's switches.def SETTING row, and the renderer reads the field
from settings_start() (or device_policy_settings).
python -I -B tests/test_cache_key_settings.py [--cxx c++]
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]


def check_sources():
    canon = (ROOT / "gpu" / "vk" / "cache_key_canon.h").read_text(encoding="utf-8")
    rows = re.findall(r'\{"([a-z/_-]+):([a-z_0-9]+)", "([A-Z0-9_]+)"\}', canon)
    if len(rows) < 10:
        return ["cache_key_canon.h: kRenderSettings not found"]
    settings = dict(re.findall(r'^SETTING\(([A-Z0-9_]+), "([^"]+)"\)', (ROOT / "gpu" / "vk" / "switches.def")
                               .read_text(encoding="utf-8"), re.M))
    renderer = "".join(p.read_text(encoding="utf-8", errors="replace") for p in (ROOT / "gpu" / "vk").glob("*.cpp"))
    policy = (ROOT / "gpu" / "vk" / "device_policy.h").read_text(encoding="utf-8")   # (device_policy_settings: s.<field>)
    problems = []
    for mod, key, sw in rows:
        if settings.get(sw) != mod + ":" + key:
            problems.append("%s is not %s:%s's SETTING row in switches.def" % (sw, mod, key))
        if "settings_start()." + key not in renderer and "s." + key + "," not in policy:
            problems.append("the renderer does not read %s from settings_start(): not a translation input" % key)
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX", "c++"))
    args = parser.parse_args()
    cxx = shutil.which(args.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + args.cxx)
    problems = check_sources()
    with tempfile.TemporaryDirectory(prefix="claysong-cache-key-settings-") as folder:
        exe = Path(folder) / "t"
        r = subprocess.run([cxx, "-std=c++20", "-O0", "-Wall", "-Wextra", "-Werror",
                            str(ROOT / "tests" / "cache_key_settings_test.cpp"), "-o", str(exe)],
                           capture_output=True, text=True, timeout=120)
        if r.returncode:
            raise SystemExit("FAIL: cache_key_settings_test.cpp does not compile\n" + r.stdout + r.stderr)
        r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
        print(r.stdout, end="")
        if r.returncode:
            problems.append("cache_key_settings_test failed")
    if problems:
        raise SystemExit("FAIL:\n  " + "\n  ".join(problems))
    print("PASS: the program cache's key holds the run's render settings only")


if __name__ == "__main__":
    main()
