"""A renderer-owned simulated-turf list never shrinks below the game's own size: an area without turf leaves it ready.

python -I -B tests/test_sim_turf_floor.py [--cxx clang++]

Cuts `SimTurfPrivate` out of gpu/vk/vk_draw.cpp, builds it against the real gpu/vk/sim_turf_capacity.h with stand-ins for
Vulkan's handles and the IR pass's caps, and plays Market then Overworld Field at it: 700 frames with no demand, then
Overworld Field's 17013 blades and 10069 pool records. A list released to 0 records in Market came back to Overworld Field
empty and grew list by list, and each growth's first write into the game's records stalled the replay 250 ms
(a capture's wait for write-back that timed out) while the GPU ran one submission for seconds. The check: the blade list
and the pool stay at their stock caps through the quiet window, and Overworld Field's demand fits them without a resize.
Also fails a growth allocation, then gives the renderer the same demand after memory becomes available.
"""
from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]

HARNESS = r"""
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <mutex>
#include <vector>
#include "sim_turf_capacity.h"

using VkBuffer = void*;
using VmaAllocation = void*;
#define VK_NULL_HANDLE nullptr
constexpr unsigned VK_BUFFER_USAGE_STORAGE_BUFFER_BIT = 1, VK_BUFFER_USAGE_TRANSFER_SRC_BIT = 2;
constexpr unsigned VK_BUFFER_USAGE_TRANSFER_DST_BIT = 4;
namespace Shader::Optimization {
inline constexpr uint32_t kSimTurfBladeCap = 143360;
inline constexpr uint32_t kSimTurfPoolCap = 138240;
inline constexpr uint32_t kSimTurfListHeader = 64;
}
namespace mkwvk {
namespace sim_turf_population { constexpr uint64_t ring_bytes = 65544; }
struct { struct { struct { uint64_t maxStorageBufferRange = 1u << 30; } limits; } props; } dev;
uint64_t frame_no = 100;
uint64_t texture_frame_no() { return frame_no; }
int buffer;
bool memory_available = true;
bool create_device_buffer(uint64_t, unsigned, VkBuffer& out, VmaAllocation&) {
    if (!memory_available) return false;
    out = &buffer;
    return true;
}
@TYPES@
std::vector<SimTurfPrivate> sim_turf_private[2];
std::mutex sim_turf_mu;
void sim_turf_retire(SimTurfPrivate& g) { g.buf = nullptr; }
@GROWTH@
}

#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)

int main() {
    using mkwvk::SimTurfPrivate;
    for (const bool pool : {false, true}) {
        const uint32_t stock = pool ? 138240u : 143360u;
        SimTurfPrivate g(pool, 1u << 20);
        CHECK(g.policy.capacity() == stock);
        // Demand in an empty area and in a lightly populated area stays within the installed capacity.
        g.policy.reserve(0);
        CHECK(g.policy.target() == stock);
        g.policy.reserve(pool ? 10069u : 17013u);
        CHECK(g.policy.target() == stock);
        CHECK(g.policy.capacity() == stock);
    }
    using namespace mkwvk;
    auto& list = sim_turf_private[0].emplace_back(false, 1u << 20);
    list.addr = 0x1000;
    CHECK(sim_turf_resize(list, false, 64));
    SimTurfSample samples[3]{{.addr = list.addr, .pool = false}, {.pool = true}, {.pool = true}};
    constexpr uint32_t demand = 170000;
    const auto installed = list.buf;
    sim_turf_grow_actor(samples, demand);
    CHECK(list.policy.target() >= demand);
    memory_available = false;
    CHECK(!sim_turf_resize(list, false, 64));
    CHECK(list.buf == installed && list.policy.capacity() == 143360);
    sim_turf_grow_actor(samples, demand);
    CHECK(list.policy.target() == list.policy.capacity());
    frame_no += 600;
    memory_available = true;
    sim_turf_grow_actor(samples, demand);
    CHECK(list.policy.target() >= demand);
    CHECK(sim_turf_resize(list, false, 64) && list.policy.capacity() >= demand);
    std::puts("PASS: simulated-turf lists keep the game's size and retry a failed growth");
}
"""


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="clang++")
    args = parser.parse_args()
    draw = (ROOT / "gpu" / "vk" / "vk_draw.cpp").read_text(encoding="utf-8")
    types = ";\n".join(block(draw, name) for name in ("struct SimTurfPrivate {", "struct SimTurfSample {")) + ";"
    growth = "\n".join(block(draw, name) for name in ("bool sim_turf_resize(", "void sim_turf_grow_actor("))
    with tempfile.TemporaryDirectory(prefix="sim-turf-floor-") as folder:
        src = Path(folder) / "sim_turf_floor.cpp"
        src.write_text(HARNESS.replace("@TYPES@", types).replace("@GROWTH@", growth), encoding="utf-8")
        exe = Path(folder) / "sim_turf_floor.exe"
        subprocess.run([args.cxx, "-std=c++20", "-I" + str(ROOT / "gpu" / "vk"), str(src), "-o", str(exe)], check=True)
        env = os.environ.copy()
        env["PATH"] = str(Path(args.cxx).resolve().parent) + os.pathsep + env.get("PATH", "")
        subprocess.run([str(exe)], check=True, env=env)


if __name__ == "__main__":
    main()
