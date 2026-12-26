"""Script mods' screen effects in the renderer (claysong/gfx's gfx.effect; the Modding API spec's 10.3;
docs/modding/gfx.md), game-free:

  - the effect template's check the renderer runs before a driver sees a shader (gpu/vk/fx_spirv.h), built as C with a
    small driver: the sepia example's compiled shader taken with its params by name and offset and the source -g keeps,
    the same module damaged one rule at a time refused saying why, and with glslang GLSL compiled now: counted loops taken
    with their turns, every other loop refused, nested loops and calls in loops costed;
  - the game side's list as the renderer takes it (gpu/vk/fx_list.h, built as C++ against game/game.h): only the
    GAME_PASS_SHADER passes, in the list's order, each point the effects' own (OUTPUT is before the HUD), the mod's
    switch, its params block and SPIR-V copied (the game side's list goes two generations later), one with no SPIR-V or
    an unknown point or too large a block kept with the reason it is stopped, the cap, and a pass of another kind alone
    no effect; an output effect's passes (GAME_PASS_OUTPUT_FX) taken together with their images, inputs and fills, one
    listed apart, sampling itself or filling past its block refused, and its images' sizes;
  - the wiring, in the source: fx_poll once a present (one generation compared with no mod's effect ever listed), its
    reports through MkwVkHost version 55's game_post_report, the effects before the upscale ahead of every stand-in and
    after it before frame generation's copy, the player's switch in the Mods tab's page, the shaders' headers made from
    their sources, the switches' rows.

python -I -B tests/test_gfx_effects.py [--cc gcc] [--cxx g++] [--glslang glslangValidator]
"""
import argparse
import hashlib
import json
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block   # noqa: E402
from vk_host_members import host_table  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--glslang", "{glslang}"]

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "docs/modding/examples/sepia-photo"


class Checks:
    def __init__(self):
        self.failures = []

    def true(self, what, ok, detail=""):
        if not ok:
            self.failures.append(what + ("\n    " + str(detail)[:1500] if detail else ""))

    def eq(self, what, got, want):
        self.true(what, got == want, "got %r, want %r" % (got, want))


DRIVER = r"""
#include <stdio.h>
#include "fx_spirv.h"
static uint32_t words[1 << 17];
int main(int argc, char **argv) {
    for (int i = 1; i < argc; i++) {
        FILE *f = fopen(argv[i], "rb");
        if (!f) { printf("%s: missing\n", argv[i]); continue; }
        const size_t n = fread(words, 4, 1 << 17, f);
        fclose(f);
        FxShaderInfo info;
        char why[300];
        if (!fx_spirv_check(words, n, &info, why, sizeof why)) { printf("%s: no %s\n", argv[i], why); continue; }
        printf("%s: ok params %d push %u loops %d cost %u uv %d scene %d", argv[i], info.nparams, info.push_bytes, info.loops,
               info.loop_cost, info.has_uv, info.samples_scene);
        for (int k = 0; k < info.nparams; k++)
            printf(" %s@%u/%u", info.params[k].name, info.params[k].offset, info.params[k].components);
        static char src[1 << 20];
        const long len = fx_spirv_source(words, n, src, sizeof src);
        printf(" source %ld\n", len);
    }
    return 0;
}
"""

FRAG = """#version 450
layout(set = 0, binding = 0) uniform sampler2D scene;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 color;
%s
void main() {
    color = texture(scene, uv);
%s
}
"""

GLSL_CASES = {   # name: (declarations, body, what the check says: "ok cost N" or a part of the refusal)
    "plain": ("", "", "ok cost 1"),
    "counted": ("", "for (int i = 0; i < 8; i++) color += textureLod(scene, uv + float(i) * 0.001, 0.0);", "ok cost 8"),
    "down": ("", "for (int i = 10; i > 0; i -= 3) color *= 0.9;", "ok cost 4"),
    "unsigned": ("", "for (uint i = 0u; i <= 6u; i += 2u) color *= 0.9;", "ok cost 4"),
    "nested": ("", "for (int i = 0; i < 16; i++) for (int j = 0; j < 16; j++) color *= 0.999;", "ok cost 256"),
    "called": ("float f(float x) { for (int i = 0; i < 64; i++) x *= 0.99; return x; }",
               "for (int i = 0; i < 8; i++) color.r = f(color.r);", "ok cost 512"),
    "too many turns": ("", "for (int i = 0; i < 2000; i++) color *= 0.999;", "turns 2000 times"),
    "too deep": ("", "for (int i = 0; i < 64; i++) for (int j = 0; j < 64; j++) color *= 0.999;", "1024 in all"),
    "while": ("", "while (color.r > 0.5) color.r *= 0.5;", "a loop is to be a for loop"),
    "counter changed": ("", "for (int i = 0; i < 8; i++) { color *= 0.9; i += 1; }", "its counter is changed inside it"),
    "wrong way": ("", "for (int i = 0; i < 8; i--) color *= 0.9;", "steps away from its bound"),
    "float counter": ("", "for (float x = 0.0; x < 1.0; x += 0.1) color *= 0.9;", "not a comparison of whole numbers"),
    "discard": ("", "if (uv.x < 0.5) discard;", "discard"),
    "buffer": ("layout(set = 0, binding = 1) buffer B { vec4 v[]; } b;", "b.v[0] = color;", "buffer"),
    "storage image": ("layout(set = 0, binding = 1, rgba8) uniform writeonly image2D im;", "imageStore(im, ivec2(0), color);",
                      "an image that is not the picture"),
    # (bindings 0 to 3 are an output effect's pass's inputs, which the template takes; a fifth is past them)
    "sampler past the inputs": ("layout(set = 0, binding = 4) uniform sampler2D other;", "color += texture(other, uv);",
                                "bindings 1 to 3"),
    "uniform block": ("layout(set = 0, binding = 2) uniform U { vec4 k; } u;", "color += u.k;", "storage class 2"),
    "matrix param": ("layout(push_constant) uniform P { mat4 m; } p;", "color = p.m * color;", "member 0 is not"),
    "recursion": ("float g(float x);\nfloat g(float x) { return x > 1.0 ? g(x * 0.5) : x; }", "color.r = g(color.r);", None),
}


def words_of(path):
    data = Path(path).read_bytes()
    return list(struct.unpack("<%dI" % (len(data) // 4), data))


def write_words(path, w):
    Path(path).write_bytes(struct.pack("<%dI" % len(w), *w))


def instructions(w):
    """(offset, opcode, length) of each instruction"""
    out, i = [], 5
    while i < len(w):
        n = w[i] >> 16
        out.append((i, w[i] & 0xFFFF, n))
        i += n
    return out


def damaged(w):
    """The example's module made to break one rule at a time: name -> (words, a part of the refusal)"""
    out = {"not spir-v": ([0x12345678] + w[1:], "not SPIR-V")}
    for at, op, n in instructions(w):
        if op == 15:   # OpEntryPoint: a vertex shader
            v = list(w)
            v[at + 1] = 0
            out["vertex"] = (v, "fragment shader's main")
        if op == 32 and w[at + 2] == 9:   # the push block's pointer type: StorageBuffer
            v = list(w)
            v[at + 2] = 12
            out["storage buffer"] = (v, "storage class 12")
        if op == 17:   # OpCapability: one the template lacks (Int64)
            v = list(w)
            v[at + 1] = 11
            out["capability"] = (v, "a capability the template does not have")
            v = w[:at] + [(2 << 16) | 10, 0x00000000] + w[at:]   # an OpExtension before it ("")
            out["extension"] = (v, "an extension")
        if op == 62:   # an OpStore: made OpImageWrite's opcode (99)
            v = list(w)
            v[at] = (n << 16) | 99
            out["image store"] = (v, "an image store")
    return out


def check_template(cc, glslang, tmp, c):
    (tmp / "driver.c").write_text(DRIVER, encoding="utf-8")
    exe = tmp / "fx_check"
    r = subprocess.run([cc, "-std=c99", "-O1", "-Wall", "-Werror", "-I", str(ROOT / "gpu/vk"), str(tmp / "driver.c"), "-o",
                        str(exe)], capture_output=True, text=True, timeout=120)
    if r.returncode:
        c.true("template: fx_spirv.h builds as C", False, r.stdout + r.stderr)
        return

    def run(*files):
        r = subprocess.run([str(exe), *map(str, files)], capture_output=True, text=True, timeout=60)
        return dict(line.split(": ", 1) for line in r.stdout.splitlines() if ": " in line)

    check_shared_cases(exe, tmp, c)

    # (the example ships no .spv: the game compiles its .glsl; compiled here as the game's compiler does, -g kept)
    if not glslang:
        print("SKIP: no glslang (--glslang): the example's shader was not compiled, the template's cases did not run")
        return
    spv = tmp / "sepia.glsl.spv"
    subprocess.run([glslang, "-V", "-g", "-S", "frag", "--target-env", "vulkan1.0", "-o", str(spv), "sepia.glsl"],
                   check=True, capture_output=True, cwd=EXAMPLE / "effects")
    got = run(spv)[str(spv)]
    c.true("template: the example's shader is taken, its params by name and offset",
           got.startswith("ok params 3 push 28 loops 0 cost 1 uv 1 scene 1 amount@0/1 vignette@4/1 tint@16/3"), got)
    glsl = (EXAMPLE / "effects/sepia.glsl").read_bytes().replace(b"\r\n", b"\n")
    c.true("template: the source -g keeps is the .glsl's, whole", got.endswith(" source %d" % len(glsl)), got)
    files = {}
    for name, (v, why) in damaged(words_of(spv)).items():
        f = tmp / ("bad-%s.spv" % name.replace(" ", "-"))
        write_words(f, v)
        files[str(f)] = (name, why)
    said = run(*files)
    for f, (name, why) in files.items():
        c.true("template: the example's shader damaged (%s) is refused, saying why" % name,
               said.get(f, "").startswith("no ") and why in said.get(f, ""), said.get(f, ""))
    c.eq("template: every damage was made", sorted(n for n, _ in files.values()),
         sorted(["not spir-v", "vertex", "storage buffer", "capability", "extension", "image store"]))
    if not glslang:
        print("SKIP: no glslang (--glslang): the GLSL cases of the template did not run")
        return
    made = {}
    for name, (decl, body, want) in GLSL_CASES.items():
        src = tmp / ("%s.frag" % name.replace(" ", "-"))
        src.write_text(FRAG % (decl, body), encoding="utf-8")
        out = tmp / ("%s.spv" % name.replace(" ", "-"))
        r = subprocess.run([glslang, "-V", "-g", "-S", "frag", "--target-env", "vulkan1.0", "-o", str(out), str(src)],
                           capture_output=True, text=True)
        if r.returncode:
            if want is None:   # (glslang refuses recursion itself: the template need not see it)
                continue
            c.true("template: %s compiles" % name, False, r.stdout + r.stderr)
            continue
        made[str(out)] = (name, want)
    said = run(*made)
    for f, (name, want) in made.items():
        got = said.get(f, "")
        if want is None:
            c.true("template: %s is refused" % name, got.startswith("no "), got)
        elif want.startswith("ok cost "):
            c.true("template: %s is taken, its loops costed" % name,
                   got.startswith("ok ") and (" cost %s " % want.split()[-1]) in got, got)
        else:
            c.true("template: %s is refused, saying why" % name, got.startswith("no ") and want in got, got)


def check_shared_cases(exe, tmp, c):
    """The cases the game side's Rust check shares (tests/data/spirv_cases.json, tests/spirv_cases.py): the renderer's C
    says the same of each, word for word"""
    made = subprocess.run([sys.executable, "-I", "-B", str(ROOT / "tests/spirv_cases.py"), "--check"],
                          capture_output=True, text=True, timeout=60)
    c.true("shared cases: tests/data/spirv_cases.json is tests/spirv_cases.py's", made.returncode == 0, made.stdout)
    cases = json.loads((ROOT / "tests/data/spirv_cases.json").read_text(encoding="utf-8"))
    files = {}
    for k, case in enumerate(cases):
        f = tmp / ("case-%d.spv" % k)
        write_words(f, case["words"])
        files[str(f)] = case
    r = subprocess.run([str(exe), *files], capture_output=True, text=True, timeout=60)
    said = dict(line.split(": ", 1) for line in r.stdout.splitlines() if ": " in line)
    for f, case in files.items():
        got = said.get(f, "")
        if case["expect"] == "ok":
            c.true("shared case: %s is taken" % case["name"], got.startswith("ok "), got)
        else:
            c.eq("shared case: %s is refused" % case["name"], got, "no " + case["expect"])


LIST_FIXTURE = r"""
#include "fx_list.h"
#include "fx_spirv.h"
#include <cstdio>
#include <cstring>
#define CHECK(x) do { if (!(x)) { std::printf("FAIL:%d %s\n", __LINE__, #x); return 1; } } while (0)
int main() {
    static const uint32_t spirv[3] = {0x07230203u, 0x00010000u, 7u};
    static const uint8_t block[8] = {1, 2, 3, 4, 5, 6, 7, 8};
    static uint8_t big[200];
    GamePass p[7] = {};
    p[0].id = 1, p[0].kind = 1, p[0].point = GAME_PASS_OUTPUT, p[0].owner = "system/old";   // (a kind that is no effect)
    p[1].id = 10, p[1].kind = GAME_PASS_SHADER, p[1].point = GAME_PASS_BEFORE_UPSCALE, p[1].spirv = spirv, p[1].spirv_words = 3;
    p[1].block = block, p[1].block_len = 8, p[1].enabled = 1, p[1].revision = 4, p[1].owner = "local/sepia";
    p[2].id = 11, p[2].kind = GAME_PASS_SHADER, p[2].point = GAME_PASS_OUTPUT, p[2].spirv = spirv, p[2].spirv_words = 3;
    p[2].enabled = 0, p[2].owner = "local/sepia";
    p[3].id = 12, p[3].kind = GAME_PASS_SHADER, p[3].point = GAME_PASS_AFTER_UPSCALE, p[3].owner = "local/none";
    p[4].id = 13, p[4].kind = GAME_PASS_SHADER, p[4].point = 9, p[4].spirv = spirv, p[4].spirv_words = 3, p[4].owner = "x/y";
    p[5].id = 14, p[5].kind = GAME_PASS_SHADER, p[5].point = GAME_PASS_AFTER_UPSCALE, p[5].spirv = spirv, p[5].spirv_words = 3;
    p[5].block = big, p[5].block_len = sizeof big, p[5].owner = "x/big";
    p[6].id = 15, p[6].kind = GAME_PASS_SHADER, p[6].point = GAME_PASS_AFTER_UPSCALE, p[6].spirv = spirv, p[6].spirv_words = 3;
    p[6].owner = "x/huge";
    GamePassList l{3, 7, p};
    // (one larger than a shader may be: the renderer's cap given as 2 words here)
    std::vector<fx_list::Taken> t = fx_list::take(&l, 3);
    CHECK(t.size() == 6);   // (a pass of another kind is not an effect)
    CHECK(t[0].e.id == 10 && t[0].e.point == MKWVK_FX_BEFORE_UPSCALE && t[0].e.on == 1 && t[0].e.revision == 4);
    CHECK(t[0].e.push_bytes == 8 && !std::memcmp(t[0].e.params, block, 8) && !std::strcmp(t[0].e.mod, "local/sepia"));
    CHECK(!t[0].why && t[0].words.size() == 3 && t[0].words[0] == 0x07230203u && t[0].words.data() != spirv);
    CHECK(t[1].e.point == MKWVK_FX_BEFORE_HUD && t[1].e.on == 0 && !t[1].why);   // (OUTPUT: before the HUD; switched off)
    CHECK(t[2].why && std::strstr(t[2].why, "no SPIR-V") && t[2].words.empty());
    CHECK(t[3].why && std::strstr(t[3].why, "point"));
    CHECK(t[4].why && std::strstr(t[4].why, "128 bytes") && t[4].e.push_bytes == 0);
    std::vector<fx_list::Taken> small = fx_list::take(&l, 2);
    CHECK(small[0].why && std::strstr(small[0].why, "larger than a shader may be"));
    CHECK(fx_list::point_of(GAME_PASS_AFTER_UPSCALE) == MKWVK_FX_AFTER_UPSCALE && fx_list::point_of(7) == -1);
    CHECK(fx_list::any_shader(&l) && !fx_list::any_shader(nullptr));
    GamePassList other{1, 1, p};
    CHECK(!fx_list::any_shader(&other) && fx_list::take(&other, 3).empty());
    // (an output effect: its passes listed together under its id, each with its images; one listed apart refused)
    GameOutStep raster{}, tube{};
    raster.size = GAME_OUT_SIZE_LINES, raster.lines = 240, raster.max_scale = 0.5f, raster.format = GAME_OUT_RGBA8;
    raster.ninputs = 1, raster.inputs[0].from = GAME_OUT_FROM_PICTURE;
    raster.nfills = 1, raster.fills[0] = {GAME_FILL_OUTPUT_SIZE, 0};
    tube.ninputs = 2, tube.inputs[0] = {GAME_OUT_FROM_PREVIOUS, 0, 1, 1}, tube.inputs[1] = {GAME_OUT_FROM_STEP, 0, 0, 0};
    static const uint8_t fx_block[16] = {};
    GamePass q[3] = {};
    for (int k = 0; k < 2; k++) {
        q[k].id = 40, q[k].kind = GAME_PASS_OUTPUT_FX, q[k].point = GAME_PASS_PRESENT, q[k].spirv = spirv, q[k].spirv_words = 3;
        q[k].enabled = 1, q[k].owner = "system/crt", q[k].step = (uint32_t)k, q[k].steps = 2, q[k].hdr = 1;
        q[k].when = GAME_OUT_NO_WORLD, q[k].block = fx_block, q[k].block_len = 16, q[k].out = k ? &tube : &raster;
    }
    q[2] = p[1];
    GamePassList fx{5, 3, q};
    CHECK(fx_list::any_shader(&fx));
    std::vector<fx_list::Taken> o = fx_list::take(&fx, 3);
    CHECK(o.size() == 2 && o[0].e.id == 40 && o[0].e.point == MKWVK_FX_OUTPUT && !o[0].why && o[0].steps.size() == 2);
    CHECK(o[0].hdr == 1 && o[0].when == GAME_OUT_NO_WORLD && o[0].words.empty() && o[1].e.id == 10);
    CHECK(o[0].steps[0].out.lines == 240 && o[0].steps[1].out.ninputs == 2 && o[0].steps[1].words.size() == 3);
    CHECK(o[0].steps[0].push_bytes == 16 && o[0].steps[0].words.data() != spirv);
    q[1].step = 0;   // (its second pass not where it belongs)
    o = fx_list::take(&fx, 3);
    CHECK(o.size() == 3 && o[0].why && std::strstr(o[0].why, "listed together") && o[0].steps.empty());
    q[1].step = 1, tube.inputs[1].step = 1;   // (a pass that samples itself)
    o = fx_list::take(&fx, 3);
    CHECK(o[0].why && std::strstr(o[0].why, "not before it"));
    tube.inputs[1].step = 0, raster.fills[0].offset = 14;   // (a fill past its block)
    o = fx_list::take(&fx, 3);
    CHECK(o[0].why && std::strstr(o[0].why, "outside its block"));
    // (the sizes: lines capped at half the output, as wide as its aspect; the last pass the output's)
    raster.fills[0].offset = 0;
    CHECK(fx_list::step_size(raster, false, 1920, 1080).w == 427 && fx_list::step_size(raster, false, 1920, 1080).h == 240);
    CHECK(fx_list::step_size(raster, true, 1920, 1080).h == 1080);
    // (the cap: MKWVK_FX_MAX effects of every mod together)
    std::vector<GamePass> many(MKWVK_FX_MAX + 5, p[1]);
    for (size_t i = 0; i < many.size(); i++) many[i].id = 100 + i;
    GamePassList lots{4, (uint32_t)many.size(), many.data()};
    CHECK(fx_list::take(&lots, FX_SPIRV_MAX_WORDS).size() == (size_t)MKWVK_FX_MAX);
    // (the states the renderer reports are game_post_report's)
    static_assert((int)MKWVK_FX_WAITING == (int)GAME_PASS_WAITING && (int)MKWVK_FX_RUNNING == (int)GAME_PASS_RUNNING &&
                  (int)MKWVK_FX_STOPPED == (int)GAME_PASS_STOPPED && (int)MKWVK_FX_UNSUPPORTED == (int)GAME_PASS_UNSUPPORTED,
                  "the states");
    static_assert((int)MKWVK_FX_PARAM_BYTES == (int)FX_PARAM_BYTES, "the params block");
    std::printf("PASS: fx_list.h\n");
    return 0;
}
"""


def check_list(cxx, tmp, c):
    src = tmp / "fx_list_test.cpp"
    src.write_text(LIST_FIXTURE, encoding="utf-8")
    exe = tmp / "fx_list_test"
    r = subprocess.run([cxx, "-std=c++17", "-O0", "-Wall", "-Wextra", "-Werror", "-I", str(ROOT / "gpu/vk"), str(src), "-o",
                        str(exe)], capture_output=True, text=True, timeout=120)
    if r.returncode:
        c.true("list: fx_list.h builds against game/game.h", False, r.stdout + r.stderr)
        return
    r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
    c.true("list: the game side's shader passes as the renderer's effects (fx_list.h)", r.returncode == 0, r.stdout + r.stderr)


def check_wiring(c):
    vk = ROOT / "gpu/vk"
    fx = (vk / "vk_effects.cpp").read_text(encoding="utf-8")
    poll = block(fx, "void fx_poll() {")
    c.true("renderer: fx_poll asks for game_post_passes and game_post_report",
           "if (!host || !host->game_post_passes || !host->game_post_report) return;" in poll, poll[:300])
    c.true("renderer: with no mod's effect ever listed, fx_poll compares a generation, before its lock or anything else",
           poll.index("if (gen == seen_gen.load(std::memory_order_relaxed)) return;") <
           poll.index("if (!fx_list::any_shader(l)) return;") < poll.index("std::lock_guard"), poll)
    c.true("renderer: a new list is taken only when its generation moved", "if (gen != s.gen) s.gen = gen, refresh(s, l);" in poll)
    run = block(fx, "bool fx_run(VkCommandBuffer cmd, int point, Texture* target, VkFormat view_format) {")
    c.true("renderer: fx_run returns at once with no effect on", run.split("\n")[1].strip() ==
           "if (!any_on.load(std::memory_order_relaxed)) return false;", run[:300])
    c.true("renderer: fx_run draws only an effect both switches leave on", "if (ef.e.point == p && runs(s, ef))" in run)
    times_src = block(fx, "void read_times(State& s) {")
    c.true("renderer: Claysong's own effects are never stopped by the budget, and one slow sample stops none",
           "!fx_budget_exempt(ef.e.mod)" in times_src and "ef.spikes >= kSpikes" in times_src
           and "|| us > 8.0 * s.budget_us)) {" not in times_src, times_src[:1500])
    draw = (vk / "vk_draw.cpp").read_text(encoding="utf-8")
    runner = block(fx, "                 VkFormat view_format) {")
    c.true("renderer: an effect that ran makes every caller's next draw bind its own pipeline and push all again",
           "~Disturbed() { draw_state_disturbed(); }" in runner, runner[:400])
    c.true("renderer: draw_state_disturbed forgets the bound pipeline as well as the pushes",
           "void draw_state_disturbed() {\n    descriptors_disturbed();\n    bound().reset();\n}" in draw)
    make = block(fx, "bool make_effect(")
    c.true("renderer: the effects' shaders are checked again before a driver sees them",
           make.index("fx_spirv_check") < make.index("extern_guarded_shader_module"))
    times = block(fx, "void read_times(State& s) {")
    c.true("renderer: each effect's state and GPU time reported through game_post_report",
           "host->game_post_report(ef.e.id, state, us, why);" in times)
    for wait in ("vkWaitForFences", "vkWaitSemaphores", "vkQueueWaitIdle", "vkDeviceWaitIdle", "vk_timeline_wait"):
        c.true("renderer: the effects never wait on the GPU (%s)" % wait, wait not in fx)
    c.true("renderer: the effects' SPIR-V comes from the game side's list (fx_list.h), not a host function of its own",
           "fx_list::take(l, FX_SPIRV_MAX_WORDS)" in fx and "fx_code" not in fx)
    draw = (vk / "vk_draw.cpp").read_text(encoding="utf-8")
    pic = block(draw, "static Texture* upscale_picture(")
    c.true("renderer: the upscale's picture is looked for only with frame interpolation, an effect on, a world layer or ReShade",
           " ".join(pic[pic.index(") {") + 3:].split()).startswith(
               "if (p.stages.empty() || (!framegen_hud_wanted() && !fx_any() && !world_layer_any() && "
               "!reshade::enabled.load(std::memory_order_relaxed))) return nullptr;"), pic[:400])
    written = block(draw, "static void finish_upscale_picture(VkCommandBuffer cmd, Texture* picture, uint32_t level, bool mods = true) {")
    c.true("renderer: the effects after the upscale run before ReShade's and frame generation's HUD-less copy",
           written.index("fx_run(cmd, MKWVK_FX_AFTER_UPSCALE") < written.index("reshade::record") <
           written.index("framegen_hud_before"), written)
    c.true("renderer: the effects before the upscale run before every stand-in",
           draw.index("fx_run(cmd, MKWVK_FX_BEFORE_UPSCALE") <
           draw.index("if (fsr3_stand_in(cmd, s, p)) return finish_upscale_picture"))
    c.eq("renderer: every way the gameplay upscale is written reaches finish_upscale_picture",
         len(re.findall(r"return finish_upscale_picture\(cmd, picture, picture_level\)", draw)), 3)
    replay = (vk / "vk_replay.cpp").read_text(encoding="utf-8")
    c.true("renderer: fx_poll once a present, beside temporal_idle (ReShade's tick between them)",
           re.search(r"temporal_idle\(\);[^\n]*\n(?:\s*if \(reshade::[^\n]*\n)?\s*fx_poll\(\);", replay))
    api = (vk / "vk_api.h").read_text(encoding="utf-8")
    c.true("vk_api.h: MKWVK_API_VERSION is 55 or later", int(re.search(r"#define MKWVK_API_VERSION (\d+)", api).group(1)) >= 55)
    host = api[api.index("typedef struct MkwVkHost {"):api.index("} MkwVkHost;")]
    fns = re.findall(r"\(\*(\w+)\)", host)
    c.true("vk_api.h: game_post_report in MkwVkHost, after version 54's", "game_post_report" in fns and
           fns.index("game_post_report") > fns.index("game_texture_replacement_free"))
    backend = (ROOT / "host/rx_backend.c").read_text(encoding="utf-8")
    c.eq("host/rx_backend.c: vk_host sets game_post_report to the game side's", host_table(backend).get("game_post_report"),
         "game_post_report")
    menu = (vk / "vk_menu.cpp").read_text(encoding="utf-8")
    tab = (ROOT / "game/mods/mods-tab/src/main.tsx").read_text(encoding="utf-8")
    c.true("Mods tab: a mod's page lists its screen effects, each with the player's switch (the renderer's fx_player_set)",
           '<Section title={t("Screen effects")}>' in tab and 'edit("effect", {' in tab and "fx_player_set(" in menu)
    c.true("Mods tab: an effect's help gives its GPU time", 't("{ms} ms of the GPU a frame.", { ms: ' in tab)
    for src, header in (("fx.vert", "fx_vert_spv.h"), ("fx_load.comp", "fx_load_comp_spv.h"),
                        ("fx_store.comp", "fx_store_comp_spv.h"), ("fx_store.comp", "fx_store_rgba_comp_spv.h"),
                        ("fx_copy.frag", "fx_copy_frag_spv.h")):
        digest = hashlib.sha256((vk / "shaders" / src).read_bytes()).hexdigest()
        first = (vk / "shaders" / header).read_text(encoding="utf-8").splitlines()[0]
        c.true("shaders: %s is made from %s as it is" % (header, src), digest in first, first)
    rows = (vk / "switches.def").read_text(encoding="utf-8")
    c.true("switches: RX_VK_FX and RX_VK_FX_BUDGET_US have rows", "SW(RX_VK_FX, " in rows and "SETTING(RX_VK_FX_BUDGET_US, " in rows)
    hosts = (ROOT / "game/crates/longshot-game/src/hosts.rs").read_text(encoding="utf-8")
    c.true("game side: the renderer is said to draw the effects (has(\"gfx.effect\") true)",
           re.search(r"Drawn \{[^}]*\beffects: true\b[^}]*\}", hosts) is not None)


def check_headers(glslang, tmp, c):
    """With glslang: each effects shader header is its source compiled now"""
    if not glslang:
        return
    vk = ROOT / "gpu/vk/shaders"
    for src, header, vn, extra in (("fx.vert", "fx_vert_spv.h", "FX_VERT_SPV", []),
                                   ("fx_load.comp", "fx_load_comp_spv.h", "FX_LOAD_COMP_SPV", []),
                                   ("fx_store.comp", "fx_store_comp_spv.h", "FX_STORE_COMP_SPV", []),
                                   ("fx_store.comp", "fx_store_rgba_comp_spv.h", "FX_STORE_RGBA_COMP_SPV", ["-DFX_RGBA16F"]),
                                   ("fx_copy.frag", "fx_copy_frag_spv.h", "FX_COPY_FRAG_SPV", [])):
        out = tmp / header
        subprocess.run([glslang, "-V", "--target-env", "vulkan1.2", *extra, "--vn", vn, "-o", str(out), str(vk / src)],
                       check=True, capture_output=True)
        want = "".join((vk / header).read_text(encoding="utf-8").splitlines(True)[1:])
        c.true("shaders: %s is %s compiled now" % (header, src), out.read_text(encoding="utf-8") == want)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default="gcc")
    p.add_argument("--cxx", default="g++")
    p.add_argument("--glslang", default=None, help="glslangValidator (default: on the PATH, else the GLSL cases are skipped)")
    a = p.parse_args()
    cc = shutil.which(a.cc) or shutil.which("cc")
    if not cc:
        raise SystemExit("C compiler not found: " + a.cc)
    glslang = a.glslang or shutil.which("glslangValidator") or shutil.which("glslang")
    c = Checks()
    with tempfile.TemporaryDirectory(prefix="gfx-effects-") as tmp:
        tmp = Path(tmp)
        for name, fn in (("template", lambda d: check_template(cc, glslang, d, c)),
                         ("list", lambda d: check_list(a.cxx, d, c)),
                         ("headers", lambda d: check_headers(glslang, d, c))):
            d = tmp / name
            d.mkdir()
            fn(d)
    check_wiring(c)
    if c.failures:
        print("FAIL: " + "\n".join(c.failures))
        sys.exit(1)
    print("PASS: screen effects (the template, the game side's list as the renderer's, the renderer's wiring)")


if __name__ == "__main__":
    main()
