"""The host shaders (gpu/vk/host_shaders/*.comp) compile with the pinned glslang, twice to the same bytes.

Nothing compiled is checked in: builder/crates/gen-shaders (host) makes gpu/vk/host_shaders/*_comp_spv.h at every build (dev, CI,
the release), each opening with its <name>.notice. This compiles each one into a scratch folder, so a source that no
longer compiles, or compiles differently from one run to the next, is caught here.

python -I -B tests/test_host_shaders.py [--glslang glslangValidator]
"""
import argparse
import subprocess
from pathlib import Path

RUN_ALL_ARGS = ["--cargo", "{cargo}", "--glslang", "{glslang}"]
# (glslang: a Linux runner package. The headers it checks are SPIR-V, the same on every platform)
RUN_ALL_SKIP = {"windows": "needs glslang: checked on Linux"}

ROOT = Path(__file__).resolve().parents[1]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cargo", default="cargo")
    p.add_argument("--glslang")
    a = p.parse_args()
    cmd = [a.cargo, "run", "-q", "--locked", "-p", "gen-shaders", "--", "host", "--check"]
    if a.glslang:
        cmd += ["--glslang", a.glslang]
    subprocess.run(cmd, cwd=ROOT, check=True)


if __name__ == "__main__":
    main()
