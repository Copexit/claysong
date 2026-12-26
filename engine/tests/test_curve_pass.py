"""The curve pass (gpu/vk/eden/shader_recompiler/ir_opt/curve_pass.h, the mods' CURVE program hooks) on synthetic IR: a
tone map fit's shape takes the curve with each channel where its luminance weight says, the exposure and the peak its own
constant buffer words, including a shared exp2 adaptation multiplier; the shapes it must not take are left as they are
(tests/curve_pass_ir.cpp). And the wiring: the program's key and translation agree on it, the picks are dropped when the
curves change.

python -I -B tests/test_curve_pass.py [--cxx clang++]
"""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import concurrent.futures
import os
import re
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"
ENV_ON_H = str(VK / "compat" / "claysong_env.h")


def build_and_run(cxx):
    sources = sorted((VK / "eden" / "shader_recompiler" / "frontend" / "ir").glob("*.cpp"))
    flags = ["-std=c++20", "-include", ENV_ON_H, "-O1", "-D_CRT_SECURE_NO_WARNINGS", "-DMKWVK_INCLUDES=2"]
    for header in ("algorithm", "cstdio", "cstdlib", "cstring", "functional", "string", "vector"):
        flags += ["-include", header]
    flags += ["-I" + str(p) for p in (VK / "compat", ROOT / "gpu" / "compat", VK / "eden", ROOT / "gpu" / "third_party" / "suyu")]
    with tempfile.TemporaryDirectory(prefix="curve-pass-") as temp:
        folder = Path(temp)
        sources = [ROOT / "tests" / "curve_pass_ir.cpp", *sources]
        objs = [folder / ("%03d.o" % i) for i in range(len(sources))]
        with concurrent.futures.ThreadPoolExecutor(os.cpu_count() or 2) as pool:
            list(pool.map(lambda job: subprocess.run([cxx, *flags, "-c", str(job[0]), "-o", str(job[1])], check=True),
                          zip(sources, objs)))
        exe = folder / "fixture.exe"
        subprocess.run([cxx, *map(str, objs), "-o", str(exe)], check=True)
        run = subprocess.run([str(exe)], capture_output=True, text=True)
        print(run.stdout, end="")
        print(run.stderr, end="")
        if run.returncode != 0 or "PASS" not in run.stdout:
            raise SystemExit("FAIL: the curve pass on synthetic IR")


def wiring():
    shader = (VK / "vk_shader.cpp").read_text(encoding="utf-8")
    fails = []
    # (a program's key holds the curve it takes, and the program is translated so: each place that makes one decides once)
    if "if (curve) key = hash_bytes(&curve->hash, sizeof curve->hash, hash_bytes(\"curve\", 5, key));" not in shader:
        fails.append("graphics_key does not keep a curve's programs apart")
    for made in re.finditer(r"graphics_key\(([^;]*)\);", shader):
        args = made.group(1)
        if "const Code& vs" in args:
            continue
        if not re.search(r"curve(\.get\(\))?\s*\)?$", args.strip()) and "fs_head" not in args:
            fails.append("graphics_key(%s) without the curve" % args)
    if "p->curve = std::move(curve);" not in shader or "if (!mesh) p->curve = curve_for(fs);" not in shader:
        fails.append("a program made without its curve")
    if "if (p.curve && p.curve->find.size() >= 2) {" not in shader or "CurvePass(fs->program, spec)" not in shader:
        fails.append("translate_into does not run the pass for p.curve")
    guard = shader.find("Shader::Optimization::GuardFragmentOutputs(fs->program")
    if not (0 <= shader.find("CurvePass(fs->program, spec)") < guard):
        fails.append("the pass after the NaN guard: its output unguarded")
    if "picks.clear();\n            prog_fast[0].on = prog_fast[1].on = false;" not in shader:
        fails.append("the picks not dropped when the curves change")
    if "curves_now != curves_seen" not in shader:
        fails.append("the picks not dropped by the curves' hash")
    if fails:
        raise SystemExit("FAIL: " + "; ".join(fails))
    print("wiring: the key, the translation and the picks agree")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="clang++")
    a = p.parse_args()
    wiring()
    build_and_run(a.cxx)
    print("PASS: the curve pass")


if __name__ == "__main__":
    main()
