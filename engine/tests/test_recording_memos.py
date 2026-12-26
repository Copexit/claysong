"""RX_VK_PICK_OP_MEMO and RX_VK_ANSWER_FMT_MEMO give what the calls they skip would give (no game, no GPU, no Vulkan).

- answer_now (gpu/vk/vk_shader_runtime.cpp) against the real answer_of (cut out of vk_shader.cpp, unedited): random programs,
  answers, handles, re-registrations of texture and sampler slots (each bumps its slot version, as vk_bank.cpp does) and
  anisotropy row changes; with W78 on and off. Every memo answer must equal answer_of's, and the memo must hit.
- program_for_fast's op memo (gpu/vk/vk_draw.cpp, PickOpScope from vk_draw.h): a second identical pick in one scope reuses the
  first; outside a scope, with the switch off, after any other pick, after any generation moved, or for a program not ready,
  the L1 pick runs.
python -I -B tests/test_recording_memos.py [--cxx clang++]
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"


def block(text, marker):
    if text.count(marker) != 1:
        raise SystemExit("FAIL: expected one %r" % marker)
    start = text.index(marker)
    at = text.index("{", start) + 1
    depth = 1
    while depth:
        depth += (text[at] == "{") - (text[at] == "}")
        at += 1
    if text[at:at + 1] == ";":
        at += 1
    return text[start:at] + "\n"


ANSWER_FIXTURE = r'''
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <random>
#include <vector>
constexpr int VK_SHADER_STAGE_FRAGMENT_BIT = 0x10, VK_SHADER_STAGE_VERTEX_BIT = 1;
bool g_w78 = true;
namespace Shader { inline bool W78BoundedSamF16Enabled() { return g_w78; } }
namespace mkwvk {
enum LiveFlag { LF_ANSWER_FMT_MEMO };
int live_flag(LiveFlag) { return 1; }
struct TexDesc { bool is_integer = false, is_depth = false; uint32_t count = 1; };
struct Info { uint64_t implicit_lod_tex_mask = 0; std::vector<TexDesc> texture_descriptors; };
struct Stage { int vk_stage = 0; Info info; };
struct Program {
    struct Answer { uint16_t stage, desc; uint8_t type; bool image; };
    std::vector<Stage> stages;
};
// (the registry: what texture_of / sampler_of would read, and the slot versions every change bumps)
struct Tex { uint8_t type = 0; bool integer = false, unorm = false; uint32_t levels = 1; };
std::vector<Tex> tex(64);
std::vector<uint32_t> tver(64, 1);
std::vector<uint8_t> samp_ok(16, 1);
std::vector<uint32_t> sver(16, 1);
uint32_t aniso = 0;
int64_t locks = 0;
uint32_t texture_slot_version(int id) { return tver[id]; }
uint32_t sampler_slot_version(int id) { return sver[id]; }
uint32_t sampler_aniso_override() { return aniso; }
uint8_t texture_answer(uint32_t h) { ++locks; const Tex& t = tex[h & 63]; return (uint8_t)(t.type | (t.integer ? 0x80 : 0)); }
bool handle_is_single_mip_exact(uint32_t h) {
    ++locks;
    return tex[h & 63].levels == 1 && (tex[h & 63].type & 1 || aniso <= 1) && samp_ok[(h >> 20) & 15];
}
bool handle_is_unorm_or_snorm(uint32_t h) { ++locks; return tex[h & 63].unorm; }
#include "answer_of.inc"
std::atomic<uint64_t> st_answer_memo_hits{0}, st_answer_memo_locks{0}, st_answer_memo_fills{0};
#include "answer_now.inc"
}  // namespace mkwvk
using namespace mkwvk;
int main() {
    std::mt19937 rng(7);
    auto r = [&](uint32_t n) { return (uint32_t)(rng() % n); };
    int64_t calls = 0, bad = 0;
    for (int w78 = 0; w78 < 2; w78++) {
        g_w78 = w78 != 0;
        std::vector<Program> progs(40);
        for (Program& p : progs) {
            p.stages.resize(1 + r(3));
            for (Stage& st : p.stages) {
                st.vk_stage = r(2) ? VK_SHADER_STAGE_FRAGMENT_BIT : VK_SHADER_STAGE_VERTEX_BIT;
                st.info.implicit_lod_tex_mask = rng() | (uint64_t)rng() << 32;
                st.info.texture_descriptors.resize(70);
                for (TexDesc& d : st.info.texture_descriptors) d = {r(4) == 0, r(5) == 0, r(4) == 0 ? 4u : 1u};
            }
        }
        for (int i = 0; i < 400000; i++) {
            switch (r(2000)) {   // (a registration changes: its slot's version moves, as in vk_bank.cpp)
            case 0: { const uint32_t id = r(64); tex[id] = {(uint8_t)r(8), r(3) == 0, r(2) == 0, 1 + r(2)}; tver[id]++; break; }
            case 1: { const uint32_t id = r(16); samp_ok[id] = (uint8_t)r(2); sver[id]++; break; }
            case 2: if (r(10) == 0) aniso = r(3) * 8; break;
            default: break;
            }
            const Program& p = progs[r(40)];
            const Program::Answer a{(uint16_t)r(4), (uint16_t)r(70), 0, r(6) == 0};
            if (a.stage < p.stages.size() && a.desc >= p.stages[a.stage].info.texture_descriptors.size()) continue;
            const uint32_t h = r(8) == 0 ? 0u : (r(64) | r(16) << 20);
            const uint8_t want = answer_of(p, a, h), got = answer_now(p, a, h);
            calls++;
            if (want != got && bad++ < 5) std::printf("FAIL: handle %#x stage %u desc %u image %d: memo %02x, answer_of %02x\n", h, a.stage, a.desc, (int)a.image, got, want);
        }
    }
    const uint64_t hits = st_answer_memo_hits.load(), avoided = st_answer_memo_locks.load();
    std::printf("answer memo: %lld calls, %llu hits, %llu W78 locks avoided, %lld wrong\n", (long long)calls, (unsigned long long)hits,
                (unsigned long long)avoided, (long long)bad);
    return bad || hits < (uint64_t)calls / 2 || !avoided;
}
'''

PICK_FIXTURE = r'''
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstring>
namespace program_hooks { struct Table { uint64_t curves_hash = 0; }; }
namespace mkwvk {
constexpr int kNvnStages = 8;
enum class ProgramKind { Graphics, Compute, Mesh };
enum LiveFlag { LF_PICK_OP_MEMO };
int g_flag = 1;
int live_flag(LiveFlag) { return g_flag; }
struct NvnProgRef { uint64_t serial = 1; };
struct NvnState {
    bool has_prog = true;
    uint64_t prog_gen = 1, vattr_gen = 1, bind_gen = 1;
    NvnProgRef prog;
    uint64_t tex_gen[kNvnStages]{}, ssbo_gen[kNvnStages]{};
};
struct Program { std::atomic<bool> ready{true}; bool failed = false; };
uint64_t g_reg = 1, g_sreg = 1, g_ub = 1, g_submit = 1, g_destroy = 1, g_mem = 1;
uint64_t registrations_generation() { return g_reg; }
uint64_t sampler_registrations_generation() { return g_sreg; }
uint64_t ub_generation() { return g_ub; }
uint64_t draw_submit_generation() { return g_submit; }
uint64_t texture_destroy_generation() { return g_destroy; }
uint64_t memory_generation() { return g_mem; }
program_hooks::Table g_table;
const program_hooks::Table* program_hooks_now() { return &g_table; }
#include "pick_key.inc"
struct ProgL1Cache {
    uint64_t op_next = 0, op_live = 0;
    PickOpMemo op_memo{};
};
ProgL1Cache g_cache;
ProgL1Cache& prog_l1() { return g_cache; }
Program progs[4];
int l1_calls = 0;
const Program* program_for_fast_l1(ProgL1Cache&, const NvnState& s, ProgramKind kind, const uint8_t ct[8], bool turf) {
    l1_calls++;
    return s.has_prog ? &progs[(s.prog_gen + (uint64_t)kind + ct[0] + (turf ? 1 : 0)) % 4] : nullptr;
}
namespace {
std::atomic<uint64_t> st_pick_op_scopes{0}, st_pick_op_hits{0};
#include "pick_fast.inc"
}  // namespace
#include "pick_scope_decl.inc"
#include "pick_scope.inc"
}  // namespace mkwvk
using namespace mkwvk;
int failed = 0;
void check(bool ok, const char* what) {
    if (!ok) failed++, std::printf("FAIL: %s\n", what);
}
// (two picks of one draw op in a scope, a step between them: whether the second one ran the L1 pick, and the same answer)
bool second_picked(void (*between)(NvnState&), NvnState s = {}) {
    const uint8_t ct[8]{};
    PickOpScope scope;
    const Program* a = program_for_fast(s, ProgramKind::Graphics, ct, false);
    between(s);
    const int before = l1_calls;
    const Program* b = program_for_fast(s, ProgramKind::Graphics, ct, false);
    const Program* want = program_for_fast_l1(g_cache, s, ProgramKind::Graphics, ct, false);
    l1_calls--;
    check(b == want, "the memo gave another program than the pick");
    (void)a;
    return l1_calls != before;
}
int main() {
    const uint8_t ct[8]{}, ct2[8]{1};
    check(!second_picked([](NvnState&) {}), "an identical second pick in the scope was not reused");
    check(st_pick_op_hits.load() == 1, "the hit was not counted");
    check(second_picked([](NvnState& s) { s.prog_gen++; }), "a program change was not seen");
    check(second_picked([](NvnState& s) { s.vattr_gen++; }), "a vertex attribute change was not seen");
    check(second_picked([](NvnState& s) { s.bind_gen++; }), "a binding change was not seen");
    check(second_picked([](NvnState& s) { s.tex_gen[3]++; }), "a texture binding change was not seen");
    check(second_picked([](NvnState& s) { s.ssbo_gen[5]++; }), "a storage buffer change was not seen");
    check(second_picked([](NvnState& s) { s.prog.serial++; }), "a program serial change was not seen");
    check(second_picked([](NvnState&) { g_reg++; }), "a registration was not seen");
    check(second_picked([](NvnState&) { g_sreg++; }), "a sampler registration was not seen");
    check(second_picked([](NvnState&) { g_ub++; }), "a uniform update was not seen");
    check(second_picked([](NvnState&) { g_submit++; }), "a submission was not seen");
    check(second_picked([](NvnState&) { g_destroy++; }), "a texture destruction was not seen");
    check(second_picked([](NvnState&) { g_mem++; }), "a guest memory write was not seen");
    check(second_picked([](NvnState&) { g_table.curves_hash++; }), "a curve change was not seen");
    check(second_picked([](NvnState& s) {   // (another pick in between, even of another state: the memo is dropped)
              NvnState other = s;
              const uint8_t c[8]{};
              program_for_fast(other, ProgramKind::Graphics, c, false);
          }),
          "a pick in between did not drop the memo");
    {   // (another state object, other colour types, kind or turf: not the same pick)
        NvnState s, s2;
        PickOpScope scope;
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        int before = l1_calls;
        program_for_fast(s2, ProgramKind::Graphics, ct, false);
        check(l1_calls != before, "another state object took the memo");
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        before = l1_calls;
        program_for_fast(s, ProgramKind::Graphics, ct2, false);
        check(l1_calls != before, "other colour types took the memo");
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        before = l1_calls;
        program_for_fast(s, ProgramKind::Mesh, ct, false);
        check(l1_calls != before, "another kind took the memo");
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        before = l1_calls;
        program_for_fast(s, ProgramKind::Graphics, ct, true);
        check(l1_calls != before, "another turf took the memo");
    }
    {   // (a new scope: the last scope's pick is never taken)
        NvnState s;
        { PickOpScope scope; program_for_fast(s, ProgramKind::Graphics, ct, false); }
        PickOpScope scope;
        const int before = l1_calls;
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        check(l1_calls != before, "a pick of an earlier scope was taken");
    }
    {   // (no scope: always the pick)
        NvnState s;
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        const int before = l1_calls;
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        check(l1_calls != before, "a pick outside a scope was memoised");
    }
    {   // (switch off: the scope does nothing)
        g_flag = 0;
        check(second_picked([](NvnState&) {}), "the memo ran with the switch off");
        g_flag = 1;
    }
    {   // (a program not ready, or failed: never kept)
        NvnState s;
        const Program& p = progs[(s.prog_gen + 0) % 4];
        const_cast<Program&>(p).ready = false;
        check(second_picked([](NvnState&) {}, s), "a program not ready was kept");
        const_cast<Program&>(p).ready = true;
        const_cast<Program&>(p).failed = true;
        check(second_picked([](NvnState&) {}, s), "a failed program was kept");
        const_cast<Program&>(p).failed = false;
        PickOpScope scope;   // (ready when kept, failed by the time it is taken: picked again)
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        const_cast<Program&>(p).failed = true;
        const int before = l1_calls;
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        check(l1_calls != before, "a program that failed after it was kept was taken");
        const_cast<Program&>(p).failed = false;
    }
    {   // (nested scopes: the outer one's memo does not survive the inner one)
        NvnState s;
        PickOpScope outer;
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        { PickOpScope inner; }
        const int before = l1_calls;
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        check(l1_calls == before, "the outer scope lost its memo to an empty inner scope");
        { PickOpScope inner; NvnState t; program_for_fast(t, ProgramKind::Graphics, ct, false); }
        const int before2 = l1_calls;
        program_for_fast(s, ProgramKind::Graphics, ct, false);
        check(l1_calls != before2, "an inner scope's pick left the outer memo standing");
    }
    if (failed) return 1;
    std::printf("pick op memo: ok (%llu hits of %llu scopes)\n", (unsigned long long)st_pick_op_hits.load(),
                (unsigned long long)st_pick_op_scopes.load());
}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="clang++")
    args = parser.parse_args()
    shader = (VK / "vk_shader.cpp").read_text(encoding="utf-8")
    runtime = (VK / "vk_shader_runtime.cpp").read_text(encoding="utf-8")
    draw = (VK / "vk_draw.cpp").read_text(encoding="utf-8")
    draw_h = (VK / "vk_draw.h").read_text(encoding="utf-8")
    if "answer_now(p, a, h)" not in block(runtime, "bool still_valid(const NvnState& s, const Program& p, bool subset) {"):
        raise SystemExit("FAIL: still_valid does not ask answer_now")
    files = {
        "answer_of.inc": block(shader, "uint8_t answer_of(const Program& p, const Program::Answer& a, uint32_t handle) {"),
        "answer_now.inc": block(runtime, "uint8_t answer_now(const Program& p, const Program::Answer& a, uint32_t h) {"),
        "pick_key.inc": block(draw, "struct PickOpKey {") + block(draw, "struct PickOpMemo {"),
        "pick_fast.inc": block(draw, "static inline const Program* program_for_fast(const NvnState& s,"),
        "pick_scope_decl.inc": block(draw_h, "struct PickOpScope {"),
        "pick_scope.inc": block(draw, "PickOpScope::PickOpScope()") + block(draw, "PickOpScope::~PickOpScope() {"),
    }
    with tempfile.TemporaryDirectory(prefix="recording-memos-") as tmp:
        tmp = Path(tmp)
        for name, text in files.items():
            (tmp / name).write_text(text, encoding="utf-8")
        for name, src in (("answer", ANSWER_FIXTURE), ("pick", PICK_FIXTURE)):
            (tmp / (name + ".cpp")).write_text(src, encoding="utf-8")
            exe = tmp / (name + ".exe")
            subprocess.run([args.cxx, "-std=c++20", "-O1", "-Wall", "-Wno-unused-function", "-I", str(tmp), str(tmp / (name + ".cpp")),
                            "-o", str(exe)], check=True)
            subprocess.run([str(exe)], check=True, timeout=120)
    print("PASS: the recording memos give what the skipped calls give")


if __name__ == "__main__":
    main()
