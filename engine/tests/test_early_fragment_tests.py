"""A fragment program the game asks to run after its depth and stencil tests gets EarlyFragmentTests (issue 1463).

NVN2's control section says a fragment program wants early fragment tests (GLSL's layout(early_fragment_tests)) at +0x5b:
set only in programs that write no depth, as early tests require (+0x58, +0x59 and +0x5f are set in the ones that do). The
hardware then runs the depth and stencil tests first, and the fragments they reject make no stores. The translation never
read it: no program got EarlyFragmentTests, and Vulkan runs a fragment program that stores before its tests. The camera fade's
occluder test (an 80x44 pass, one draw an object, each object's fragments in front of Hero counted with atomics) then counted
an object behind Hero as in front of him, and the game faded the fence behind the Forest Temple's warp into its pass after
the fog, crisp against the warp's light.

This cuts the real parse_code head (the control section's fields), Code, and the choice the translation makes
(fragment_tests_early, early_fragment_tests_on) out of gpu/vk/vk_shader.cpp, compiles them with stand-ins and checks:
a fragment program that asks gets the early tests; one that does not, a vertex program whose control has the same byte set
and a program that writes depth do not; RX_VK_EARLY_FRAGMENT_TESTS=0 turns them off. It also checks that both fragment
translations (after a vertex program and after a mesh program) set the runtime's force_early_z from that choice, and that the
SPIR-V back end turns force_early_z into the EarlyFragmentTests execution mode. No game or GPU is needed.
python -I -B tests/test_early_fragment_tests.py [--cxx clang++]
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from srccut import between, block  # noqa: E402

SETS = "frt.force_early_z = fragment_tests_early(*fsc, fs->program.info.stores_frag_depth);"

FIXTURE = r'''
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>
namespace Shader { struct ProgramHeader { uint8_t raw[0x50]; }; }
// (#2434: a fragment stage's words for the mods' CURVE hooks, gpu/vk/program_hooks.h: none needed here)
namespace program_hooks { struct Words { static Words of(const uint8_t*, size_t) { return {}; } }; }
@CODE@;
@HEAD@
    return c;
}
@ON@
@EARLY@
#define CHECK(c) do { if (!(c)) { std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #c); return 1; } } while (0)
static Code parse(uint16_t stage, std::initializer_list<int> set) {
    std::vector<uint8_t> ctl(216), area(256);
    std::memcpy(ctl.data() + 0x56, &stage, 2);
    for (const int at : set) ctl[at] = 1;
    return parse_head(ctl.data(), area, 7);
}
int main(int argc, char** argv) {
    const bool on = !(argc > 1 && !std::strcmp(argv[1], "off"));
    const Code asks = parse(1, {0x5b});
    CHECK(asks.early_fragment_tests);
    CHECK(fragment_tests_early(asks, false) == on);
    CHECK(!fragment_tests_early(asks, true));   // (a program that writes depth cannot be tested first)
    const Code plain = parse(1, {});
    CHECK(!plain.early_fragment_tests && !fragment_tests_early(plain, false));
    const Code depth = parse(1, {0x58, 0x59, 0x5f});   // (the bytes of a program that writes depth)
    CHECK(!depth.early_fragment_tests && !fragment_tests_early(depth, true));
    const Code vertex = parse(0, {0x5b});   // (another stage's control: not the fragment flag)
    CHECK(!vertex.early_fragment_tests && !fragment_tests_early(vertex, false));
    std::printf("early fragment tests %s: asked %d, plain %d, depth %d, vertex %d\n", on ? "on" : "off",
                (int)fragment_tests_early(asks, false), (int)fragment_tests_early(plain, false),
                (int)fragment_tests_early(depth, true), (int)fragment_tests_early(vertex, false));
    return 0;
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default=os.environ.get("CXX") or "c++")
    args = parser.parse_args()
    shader = (ROOT / "gpu" / "vk" / "vk_shader.cpp").read_text(encoding="utf-8")
    if "force_early_z" not in shader or "bool fragment_tests_early(" not in shader:
        print("FAIL: vk_shader.cpp never sets the fragment runtime's force_early_z: a program that asks for early fragment "
              "tests (control +0x5b) runs before them, and its stores count the fragments the tests reject")
        return 1
    fail = []
    if shader.count(SETS) != 2:
        fail.append("both fragment translations (after a vertex and after a mesh program) set force_early_z from "
                    "fragment_tests_early: found %d" % shader.count(SETS))
    emit = (ROOT / "gpu/vk/eden/shader_recompiler/backend/spirv/emit_spirv.cpp").read_text(encoding="utf-8")
    early = between(emit, "        if (ctx.runtime_info.force_early_z) {", "        }")
    if "spv::ExecutionMode::EarlyFragmentTests" not in early:
        fail.append("the SPIR-V back end no longer turns force_early_z into EarlyFragmentTests")
    head = between(shader, "Code parse_code(const uint8_t* ctl, const std::vector<uint8_t>& area, uint64_t key) {",
                   "    const bool graphics = st != 5;")
    text = (FIXTURE.replace("@CODE@", block(shader, "struct Code {"))
            .replace("@HEAD@", head.replace("Code parse_code(", "Code parse_head(", 1))
            .replace("@ON@", block(shader, "bool early_fragment_tests_on() {"))
            .replace("@EARLY@", block(shader, "bool fragment_tests_early(")))
    with tempfile.TemporaryDirectory() as tmp:
        cpp, exe = Path(tmp) / "early.cpp", Path(tmp) / "early.exe"
        cpp.write_text(text, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror", str(cpp), "-o", str(exe)], check=True)
        env = {k: v for k, v in os.environ.items() if k != "RX_VK_EARLY_FRAGMENT_TESTS"}
        for name, extra, value in (("on", [], None), ("off", ["off"], "0")):
            run_env = dict(env, RX_VK_EARLY_FRAGMENT_TESTS=value) if value else env
            r = subprocess.run([str(exe)] + extra, env=run_env, capture_output=True, text=True)
            sys.stdout.write(r.stdout)
            if r.returncode:
                fail.append("with the switch %s: %s" % (name, r.stderr.strip()))
    if fail:
        print("FAIL: " + "; ".join(fail))
        return 1
    print("PASS: a fragment program that asks for early fragment tests gets them (not with depth writes, not other stages, "
          "not with RX_VK_EARLY_FRAGMENT_TESTS=0); both translations set it; the back end emits it")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
