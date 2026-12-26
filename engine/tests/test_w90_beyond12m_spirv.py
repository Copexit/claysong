"""Wave 90 host unit test & spirv-val verification for Mesh Pack2 LDS guard, dead attr pruning, FS ExplicitLod/Fetch hoist, and 128-thread CS unif_shfl + uvec4."""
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
    env["RX_VK_SHFL_FAST_IDIOMS"] = "1"
    env["RX_VK_W79_EXACT_MEMO"] = "1"
    env["RX_VK_W82_EARLY_PREAMBLE_C1"] = "1"
    env["RX_VK_W88_SAFE_FP16_RELAXED"] = "1"
    env["RX_VK_W90_MESH_PACK2_FIXED"] = "1"
    env["RX_VK_W90_FULLSCREEN_FUSE"] = "1"
    env["RX_VK_W90_CS_UNIF_WAKE"] = "1"
    with tempfile.TemporaryDirectory(prefix="w90-beyond12m-") as temp:
        folder = Path(temp).resolve()
        exe = folder / "w90_beyond12m.exe"
        build_fixture(args.cxx, flags, [ROOT / "tests/w90_beyond12m_ir.cpp", *sources], exe)
        emitted = subprocess.run([str(exe), str(folder)], env=env, capture_output=True, text=True)
        print(emitted.stdout, end="", flush=True)
        print(emitted.stderr, end="", flush=True)
        emitted.check_returncode()
        assert "ALL_W90_BEYOND12M_TESTS_OK" in emitted.stdout
        for name in ("w90_mesh_prim_pruned_cs", "w90_mesh_prim_pruned_vs",
                     "w90_fs_lod0_fetch_hoist", "w90_cs128_unif_shfl"):
            spv_path = folder / (name + ".spv")
            res = subprocess.run([args.spirv_val, "--target-env", "vulkan1.3",
                                  "--uniform-buffer-standard-layout", str(spv_path)],
                                 capture_output=True, text=True)
            print(f"spirv-val {name}: exit={res.returncode}", flush=True)
            if res.returncode != 0:
                print(res.stdout, res.stderr, flush=True)
                raise AssertionError(f"spirv-val failed for {name}")
    print("PASS: Wave 90 Beyond-12M unit tests + spirv-val 100% pass")


if __name__ == "__main__":
    main()
