"""The uniform snapshot (gpu/vk/vk_draw.cpp ub_snapshot_wanted, the ub_snapshot setting) is on by default on every Intel GPU,
its discrete Arc cards with VRAM mirrors included, and off elsewhere; uniform_range asks it. The decision compiled alone
against a table; no game or GPU required.

Bound where the game keeps them, a frame's uniforms are read by the GPU after the game has written the next frame's over
them: on an Arc B580 (101.9154, mirrors on) the Forest Village floor and the treehouses went to sky, with white glowing
blocks and pots that came and went, as on the Intel iGPUs the snapshot was first made for.

python -I -B tests/test_ub_snapshot_default.py [--cxx g++]
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]
# (a headers folder the compiler searches anyway, /usr/include: no -isystem for it, which would put it before the C++
# library's own and break <cstdlib>'s #include_next <stdlib.h>)
SYSTEM_INCLUDES = (Path("/usr/include"), Path("/usr/local/include"))
VK = ROOT / "gpu" / "vk"


def block(text, marker):
    """From marker to the brace closing its first one"""
    start = text.index(marker)
    end = text.index("{", start) + 1
    depth = 1
    while depth:
        depth += (text[end] == "{") - (text[end] == "}")
        end += 1
    return text[start:end]


# The ub_snapshot setting's value (the developer mod's hidden choice: 0 Auto, 1 Off, 2 On), the GPU's vendor, and whether
# the uniforms are snapshotted
VENDORS = {"intel": 0x8086, "amd": 0x1002, "nvidia": 0x10DE}
CASES = ([(0, "intel", 1), (0, "amd", 0), (0, "nvidia", 0)] +
         [(2, g, 1) for g in VENDORS] + [(1, g, 0) for g in VENDORS] +
         # (a value no choice has is Auto: the PC's default)
         [(3, "intel", 1), (3, "amd", 0), (3, "nvidia", 0)])
# The decision is device_policy.h's (ub_snapshot: the rule, then the setting by device_policy_settings), which
# ub_snapshot_wanted returns: the fixture makes the policy of a GPU of that vendor with the setting's value, and asks the
# function cut from vk_draw.cpp
FIXTURE = r"""
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include "device_policy.h"
static struct { mkwvk::DevicePolicy policy; } dev;
@@DECISION@@
int main(int argc, char** argv) {
    // (argv: the setting's value, the vendor, 1 snapshotted or 0)
    for (int i = 1; i + 2 < argc; i += 3) {
        LsSettings s{};
        s.ub_snapshot = atoi(argv[i]);
        mkwvk::DeviceFacts f;
        f.vendor_id = (unsigned)strtoul(argv[i + 1], nullptr, 0);
        dev.policy = mkwvk::device_policy(f);
        mkwvk::device_policy_settings(dev.policy, f, s);
        const bool got = ub_snapshot_wanted();
        if (got != (atoi(argv[i + 2]) != 0)) {
            printf("FAIL: ub_snapshot=%d, vendor 0x%04x: %s\n", (int)s.ub_snapshot,
                   (unsigned)f.vendor_id, got ? "snapshotted" : "bound in place");
            return 1;
        }
    }
    return 0;
}
"""


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    p.add_argument("--headers", type=Path, default=None)   # (the Vulkan headers device_policy.h needs; else the compiler's own)
    args = p.parse_args()
    src = (VK / "vk_draw.cpp").read_text(encoding="utf-8")

    ranges = block(src, "VkDescriptorBufferInfo uniform_range(const NvnState& s, const Stage& st, uint32_t index) {")
    code = "\n".join(line.split("//")[0] for line in ranges.splitlines())
    if "static const bool snapshot = ub_snapshot_wanted();" not in code:
        raise SystemExit("FAIL: uniform_range no longer asks ub_snapshot_wanted whether to snapshot the uniforms")
    if "snapshot && !gpu_written ? BufferRef{} : fast_read_bind(" not in code:
        raise SystemExit("FAIL: uniform_range binds a uniform buffer in place although the snapshot is on (and the GPU did "
                         "not write it earlier in the submission: tests/test_ub_snapshot_gpu_writes.py)")
    print("source: uniform_range copies the uniforms into the stream when ub_snapshot_wanted says so")

    decision = block(src, "bool ub_snapshot_wanted() {")
    with tempfile.TemporaryDirectory(prefix="ub-snapshot-") as tmp:
        tmp = Path(tmp)
        cpp, exe = tmp / "t.cpp", tmp / "t.exe"
        if "return dev.policy.ub_snapshot;" not in decision:
            raise SystemExit("FAIL: ub_snapshot_wanted no longer returns device_policy.h's ub_snapshot (a second rule?)")
        cpp.write_text(FIXTURE.replace("@@DECISION@@", decision), encoding="utf-8")
        # (-isystem: the renderer's headers are not this check's to warn about)
        headers = ["-isystem", str(VK)] + (["-isystem", str(args.headers)] if args.headers and args.headers.resolve() not in SYSTEM_INCLUDES else [])
        r = subprocess.run([args.cxx, "-std=c++20", "-include", str(VK / "compat" / "claysong_env.h"), "-Wall",
                            "-Wextra", "-Werror", *headers, str(cpp), "-o", str(exe)], capture_output=True, text=True, timeout=120)
        if r.returncode:
            print(r.stdout + r.stderr)
            raise SystemExit("FAIL: ub_snapshot_wanted did not build alone")
        argv = []
        for value, gpu, want in CASES:
            argv += [str(value), hex(VENDORS[gpu]), str(want)]
        r = subprocess.run([str(exe), *argv], capture_output=True, text=True, timeout=30)
        if r.returncode:
            print(r.stdout + r.stderr)
            raise SystemExit("FAIL: the uniform snapshot's default is wrong (on for every Intel GPU, mirrors or not; off "
                             "elsewhere; the ub_snapshot setting either way)")
    print("decision: %d cases: Auto, on for Intel (discrete Arc included), off for AMD and NVIDIA; the ub_snapshot "
          "setting either way" % len(CASES))
    print("PASS")


if __name__ == "__main__":
    main()
