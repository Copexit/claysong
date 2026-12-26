"""Wave 86.1 host unit test & spirv-val verification for woken B6/B7/B2 passes."""
import argparse
import concurrent.futures
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
ENV_ON_H = str(ROOT / "gpu" / "vk" / "compat" / "claysong_env.h")
DEFAULT_HEADERS = ROOT / "build-linux/deps/cpm/spirv-headers/vulkan-sdk-1.4.341.0/include"


def build_fixture(cxx, flags, sources, exe):
    (exe.parent / "obj").mkdir()
    objs = [exe.parent / "obj" / ("%03d.o" % i) for i in range(len(sources))]
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count() or 4) as pool:
        list(pool.map(lambda job: subprocess.run([cxx, *flags, "-c", str(job[0]), "-o", str(job[1])], check=True),
                      zip(sources, objs)))
    subprocess.run([cxx, *map(str, objs), "-o", str(exe)], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    parser.add_argument("--headers", type=Path, default=DEFAULT_HEADERS)
    parser.add_argument("--spirv-val", default="spirv-val")
    args = parser.parse_args()
    vk = ROOT / "gpu/vk"
    sources = sorted({
        p for directory in ("eden/shader_recompiler/backend/spirv",
                            "eden/shader_recompiler/frontend/ir",
                            "eden/shader_recompiler/ir_opt",
                            "sirit/src")
        for p in (vk / directory).rglob("*.cpp")
    })
    flags = [
        "-std=c++20" if "clang" in args.cxx else "-std=c++23",
        "-include", ENV_ON_H, "-O1", "-Wno-everything" if "clang" in args.cxx else "-w",
        "-D_CRT_SECURE_NO_WARNINGS", "-DVK_NO_PROTOTYPES", "-DMKWVK_INCLUDES=2",
    ]
    for header in ("algorithm", "cstdio", "cstdlib", "cstring", "functional", "string", "vector"):
        flags += ["-include", header]
    flags += ["-I" + str(p) for p in (
        vk / "compat", ROOT / "gpu/compat", vk / "eden",
        ROOT / "gpu/third_party/suyu", vk / "sirit/include", vk / "sirit/src",
        args.headers, args.headers / "spirv/unified1",
    )]
    env = os.environ.copy()
    env["RX_VK_W86_SPARSE_SINK_STORES"] = "1"
    env["RX_VK_W86_WARP_SHFL_NO_LOOP"] = "1"
    env["RX_VK_W86_FS_PHI_SINK_HOIST"] = "1"
    env["RX_VK_W82_TEX_PREFETCH_OPT"] = "1"
    with tempfile.TemporaryDirectory(prefix="w86-1-wake-") as temp:
        folder = Path(temp).resolve()
        exe = folder / "w86_1_wake.exe"
        build_fixture(args.cxx, flags, [ROOT / "tests/w86_1_wake_ir.cpp", *sources], exe)
        emitted = subprocess.run([str(exe), str(folder)], env=env, capture_output=True, text=True)
        print(emitted.stdout, end="", flush=True)
        print(emitted.stderr, end="", flush=True)
        emitted.check_returncode()
        assert "ALL_W86_1_WAKE_TESTS_OK" in emitted.stdout
        for name in ("b6_sparse_sink", "b7_quad_cs2d", "b7_quad_fs", "b2_postloop_hoist",
                     "b2_diamond_tex_pref", "w87_b7_xor_shfl", "w87_b2_select_fma"):
            spv_path = folder / (name + ".spv")
            res = subprocess.run([args.spirv_val, "--target-env", "vulkan1.3",
                                  "--uniform-buffer-standard-layout", str(spv_path)],
                                 capture_output=True, text=True)
            print(f"spirv-val {name}: exit={res.returncode}", flush=True)
            if res.returncode != 0:
                print(res.stdout, res.stderr, flush=True)
                raise AssertionError(f"spirv-val failed for {name}")
    print("PASS: Wave 86.1 B6/B7/B2 wake tests + spirv-val 100% pass")


if __name__ == "__main__":
    main()
