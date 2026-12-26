"""A submission cut into parts (gpu/vk/vk_replay.cpp maybe_split) writes the stream's uniform updates into
guest memory once, at its last part, as an unsplit submission does (finish_recording), on Intel without VRAM mirrors
(pools_mirrored, the iGPUs); elsewhere, or with the split_ub_flush setting On, each part's end writes those recorded so far, as
before. Source checks plus the decision compiled
alone against a table; no game or GPU required.

Written at each part's end, the draws of the later parts that read those ranges straight from guest memory saw a state an
unsplit submission never shows: on Intel, white blocks and flashes in Forest Village and white save thumbnails, and a
whole-screen white flash every 8 frames on an Arc 140V (https://upstream.invalid/NotRexed/Upstream/issues/999). flush_ub_updates writes the entries from
ub_first_of_recording on, so a part's end must neither write them nor move that index when it does not flush.

python -I -B tests/test_split_ub_flush.py [--cxx g++]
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


# The split_ub_flush setting's value (the developer mod's hidden choice: 0 Auto, 1 Off, 2 On), the GPU's vendor, whether its
# buffer pools have VRAM mirrors, and whether a part's end writes the updates
VENDORS = {"intel": 0x8086, "amd": 0x1002, "nvidia": 0x10DE}
CASES = ([(0, "intel", 0, 0), (0, "intel", 1, 1)] +
         [(0, g, m, 1) for g in ("amd", "nvidia") for m in (0, 1)] +
         [(2, g, m, 1) for g in VENDORS for m in (0, 1)] +
         [(1, g, m, 0) for g in VENDORS for m in (0, 1)] +
         # (a value no choice has is Auto: the PC's default)
         [(3, "intel", 0, 0), (3, "intel", 1, 1)] + [(3, g, m, 1) for g in ("amd", "nvidia") for m in (0, 1)])
# The decision is device_policy.h's (split_ub_flush: the rule, then the setting by device_policy_settings), which
# split_part reads: the fixture makes the policy of a GPU of that vendor, discrete (its pools have mirrors) or integrated
# (none), with the setting's value, and reads what split_part reads
FIXTURE = r"""
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include "device_policy.h"
static struct { mkwvk::DevicePolicy policy; } dev;
static bool part_flush_for(int value, unsigned vendor, bool mirrored) {
    LsSettings s{};
    s.split_ub_flush = value;
    mkwvk::DeviceFacts f;
    f.vendor_id = vendor;
    f.device_type = mirrored ? VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU : VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU;
    dev.policy = mkwvk::device_policy(f);
    mkwvk::device_policy_settings(dev.policy, f, s);
    if (dev.policy.mirrors != mirrored) { printf("FAIL: the fixture's GPU has %s\n", mirrored ? "no mirrors" : "mirrors"); exit(1); }
    @@DECISION@@
    return part_flush;
}
int main(int argc, char** argv) {
    // (argv: the setting's value, the vendor, 1 with mirrors or 0, 1 written at each part's end or 0)
    for (int i = 1; i + 3 < argc; i += 4) {
        const int v = atoi(argv[i]);
        const unsigned vendor = (unsigned)strtoul(argv[i + 1], nullptr, 0);
        const bool mirrored = atoi(argv[i + 2]) != 0;
        const bool got = part_flush_for(v, vendor, mirrored);
        if (got != (atoi(argv[i + 3]) != 0)) {
            printf("FAIL: split_ub_flush=%d, vendor 0x%04x, %s: %s\n", v, vendor,
                   mirrored ? "mirrors" : "no mirrors", got ? "written at each part's end" : "written at the last part");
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
    src = (VK / "vk_replay.cpp").read_text(encoding="utf-8")

    split = block(src, "void split_part(VkCommandBuffer& cmd) {")   # (the part's end: maybe_split says when)
    decision = "const bool part_flush = dev.policy.split_ub_flush;"
    if decision not in split:
        raise SystemExit("FAIL: split_part writes the uniform updates at every part's end (no part_flush decision, or not "
                         "device_policy.h's)")
    code = "\n".join(line.split("//")[0] for line in split.splitlines())
    if code.count("flush_ub_updates(") != 1 or "if (part_flush) flush_ub_updates(cmd);" not in code:
        raise SystemExit("FAIL: split_part writes the uniform updates at a part's end without asking part_flush")
    if code.count("ub_first_of_recording =") != 1 or \
            "if (part_flush) ub_first_of_recording = ub_updates.size();" not in code:
        raise SystemExit("FAIL: split_part moves ub_first_of_recording when the part's end did not write the updates: "
                         "the last part would leave the earlier parts' updates unwritten")
    finish = block(src, "void finish_recording(uint64_t value) {")
    if "flush_ub_updates(r.cmd);" not in finish:
        raise SystemExit("FAIL: finish_recording no longer writes the submission's uniform updates")
    flush = block(src, "void flush_ub_updates(VkCommandBuffer cmd) {")
    if "for (size_t i = ub_first_of_recording; i < ub_updates.size(); i++)" not in flush:
        raise SystemExit("FAIL: flush_ub_updates no longer writes from ub_first_of_recording on: check what a part's "
                         "end has to keep")
    print("source: a part's end writes the updates and moves the window only under part_flush; the last part writes "
          "them all")

    with tempfile.TemporaryDirectory(prefix="split-ubflush-") as tmp:
        tmp = Path(tmp)
        cpp, exe = tmp / "t.cpp", tmp / "t.exe"
        cpp.write_text(FIXTURE.replace("@@DECISION@@", decision), encoding="utf-8")
        # (-isystem: the renderer's headers are not this check's to warn about)
        headers = ["-isystem", str(VK)] + (["-isystem", str(args.headers)] if args.headers and args.headers.resolve() not in SYSTEM_INCLUDES else [])
        r = subprocess.run([args.cxx, "-std=c++20", "-include", str(VK / "compat" / "claysong_env.h"), "-Wall",
                            "-Wextra", "-Werror", *headers, str(cpp), "-o", str(exe)], capture_output=True, text=True, timeout=120)
        if r.returncode:
            print(r.stdout + r.stderr)
            raise SystemExit("FAIL: the part_flush decision did not build alone")
        argv = []
        for value, gpu, mirrored, want in CASES:
            argv += [str(value), hex(VENDORS[gpu]), str(mirrored), str(want)]
        r = subprocess.run([str(exe), *argv], capture_output=True, text=True, timeout=30)
        if r.returncode:
            print(r.stdout + r.stderr)
            raise SystemExit("FAIL: a split submission writes its uniform updates where it should not (Intel without "
                             "mirrors: at the last part; elsewhere at each part's end; the split_ub_flush setting either "
                             "way)")
    print("decision: %d cases: Auto, Intel without mirrors at the last part, Intel with mirrors and others at each part's "
          "end; the split_ub_flush setting either way" % len(CASES))
    print("PASS")


if __name__ == "__main__":
    main()
