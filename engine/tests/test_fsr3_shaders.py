"""The FSR 3.1 passes compile from the FidelityFX SDK's sources with the pinned glslang, twice to the same bytes.

gpu/vk/shaders/fsr3_*_comp_spv.h are compiled from third_party/fidelityfx-sdk by builder/crates/gen-shaders (fsr3) at every build
(dev, CI, the release; nothing compiled is checked in). This compiles every variant into a scratch folder and validates
each module, so a pass that no longer compiles, or compiles but is not valid SPIR-V, is caught here rather than on a
device.

python -I -B tests/test_fsr3_shaders.py [--glslang glslangValidator] [--spirv-val spirv-val]
"""
import argparse
import subprocess
from pathlib import Path

RUN_ALL_ARGS = ["--cargo", "{cargo}", "--glslang", "{glslang}", "--spirv-val", "{spirv_val}"]
# (glslang: a Linux runner package. The headers it checks are SPIR-V, the same on every platform)
RUN_ALL_SKIP = {"windows": "needs glslang: checked on Linux"}

ROOT = Path(__file__).resolve().parents[1]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cargo", default="cargo")
    p.add_argument("--glslang")
    p.add_argument("--spirv-val")
    a = p.parse_args()
    cmd = [a.cargo, "run", "-q", "--locked", "-p", "gen-shaders", "--", "fsr3", "--check"]
    if a.glslang:
        cmd += ["--glslang", a.glslang]
    if a.spirv_val:
        cmd += ["--spirv-val", a.spirv_val]
    subprocess.run(cmd, cwd=ROOT, check=True)


if __name__ == "__main__":
    main()
