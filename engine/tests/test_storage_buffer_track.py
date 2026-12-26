"""The storage buffer pass's base search (Track) takes no constant buffer word that only a truth value leads to.

A global load whose address is a pointer loaded from memory plus an index is left global when no constant buffer word is
summed into it. The far rock wall of DesertClan Valley (mesh program cddf4f2cc7c3d037) reads its light probes' header, cell
entries and bricks so: the pointer from the probe pointer table, the index built with a select whose condition compares
c0[0x790] (the mesh's own vertex data buffer, 0x2a700 bytes) with a value. The search climbed through that comparison,
took c0[0x790] for the base and read the probes through the vertex data buffer, gigabytes past its end: 0, and every other
vertex of the wall lit from the wrong cell's probes (patches 3-5x too bright past x = -16, where the wall's cells stream in
at their finest density). A comparison, a select's condition or any other 1-bit value never carries a pointer.

Track, BreadthFirstSearch and the pass's small structs are cut from the real sources and compiled against a stand-in IR.
python -I -B tests/test_storage_buffer_track.py [--cxx clang++]
"""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import between, block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]   # (the runner's own C++ compiler)

ROOT = Path(__file__).resolve().parents[1]
EDEN = ROOT / "gpu" / "vk" / "eden" / "shader_recompiler"

PRELUDE = r'''#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <compare>
#include <functional>
#include <memory>
#include <optional>
#include <queue>
#include <type_traits>
#include <unordered_set>
#include <vector>
#include <algorithm>
#include <boost/container/small_vector.hpp>
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)
using u32 = std::uint32_t;
using u64 = std::uint64_t;
namespace Common {
template <typename T> constexpr bool IsAligned(T value, std::size_t alignment) { return (value & (alignment - 1)) == 0; }
}
namespace Shader::IR {   // (a stand-in for the IR: what Track and BreadthFirstSearch use of it)
enum class Opcode { GetCbufU32, GetCbufU32x2, IAdd32, IMul32, ShiftLeftLogical32, SelectU32, ULessThan, IEqual, LogicalNot,
                    LoadGlobal32, LoadGlobal64, CompositeExtractU32x2, BitFieldUExtract, Phi };
enum class Type { Void, U1, U32, U64 };
class Inst;
class Value {
public:
    Value() = default;
    Value(Inst* i) : inst_{i} {}
    explicit Value(u32 v) : imm_{true}, value_{v} {}
    bool IsImmediate() const { return imm_; }
    Inst* InstRecursive() const { return inst_; }
    u32 U32() const { return value_; }
private:
    Inst* inst_{};
    bool imm_{};
    u32 value_{};
};
using U32 = Value;
class Inst {
public:
    Inst(Opcode op, Type type, std::vector<Value> args) : op_{op}, type_{type}, args_{std::move(args)} {}
    Opcode GetOpcode() const { return op_; }
    IR::Type Type() const { return type_; }
    std::size_t NumArgs() const { return args_.size(); }
    Value Arg(std::size_t i) const { return args_[i]; }
private:
    Opcode op_;
    IR::Type type_;
    std::vector<Value> args_;
};
'''

MIDDLE = r'''
}   // namespace Shader::IR
namespace Shader::Optimization {
namespace IR = Shader::IR;
bool IsGlobalMemory(const IR::Inst& inst) {
    return inst.GetOpcode() == IR::Opcode::LoadGlobal32 || inst.GetOpcode() == IR::Opcode::LoadGlobal64;
}
'''

FIXTURE = r'''
}   // namespace Shader::Optimization
using namespace Shader;
using Op = IR::Opcode;
using Ty = IR::Type;
static std::vector<std::unique_ptr<IR::Inst>> pool;
static IR::Inst* mk(Op op, Ty type, std::vector<IR::Value> args) {
    pool.push_back(std::make_unique<IR::Inst>(op, type, std::move(args)));
    return pool.back().get();
}
static IR::Value imm(u32 v) { return IR::Value{v}; }
static IR::Inst* cbuf(u32 index, u32 offset) { return mk(Op::GetCbufU32, Ty::U32, {imm(index), imm(offset)}); }
static IR::Inst* add(IR::Value a, IR::Value b) { return mk(Op::IAdd32, Ty::U32, {a, b}); }
int main() {
    using Optimization::Track;
    // the pointer: read from the probe pointer table (a global load at c0[0x780] + 24), not a constant buffer word
    IR::Inst* const table{mk(Op::LoadGlobal64, Ty::U64, {add(cbuf(0, 0x780), imm(24))})};
    IR::Inst* const pointer{mk(Op::CompositeExtractU32x2, Ty::U32, {table, imm(0)})};
    IR::Inst* const vertex{mk(Op::LoadGlobal32, Ty::U32, {add(cbuf(0, 0x790), imm(88))})};   // (a vertex record field)
    {   // the wall: index = select(c0[0x790] < v, v * 16, v): the comparison's word is not the base
        IR::Inst* const below{mk(Op::ULessThan, Ty::U1, {cbuf(0, 0x790), vertex})};
        IR::Inst* const scaled{mk(Op::IMul32, Ty::U32, {vertex, imm(16)})};
        IR::Inst* const index{mk(Op::SelectU32, Ty::U32, {below, scaled, vertex})};
        IR::Inst* const address{add(index, pointer)};
        CHECK(!Track(IR::Value{address}, nullptr));
        CHECK(!Track(IR::Value{address}, nullptr, true));
        // through a select's condition two deep, and a negation of it: the same
        IR::Inst* const same{mk(Op::IEqual, Ty::U1, {mk(Op::BitFieldUExtract, Ty::U32, {cbuf(0, 0x790), imm(0), imm(8)}), imm(0)})};
        IR::Inst* const notsame{mk(Op::LogicalNot, Ty::U1, {same})};
        IR::Inst* const deep{add(mk(Op::SelectU32, Ty::U32, {notsame, imm(4), imm(8)}), pointer)};
        CHECK(!Track(IR::Value{deep}, nullptr));
    }
    {   // still tracked: a constant buffer word summed into the address, beside a selected index
        IR::Inst* const below{mk(Op::ULessThan, Ty::U1, {cbuf(0, 0x7a0), vertex})};
        IR::Inst* const index{mk(Op::SelectU32, Ty::U32, {below, vertex, imm(0)})};
        const auto found{Track(IR::Value{add(cbuf(0, 0x790), index)}, nullptr)};
        CHECK(found && found->index == 0 && found->offset == 0x790);
    }
    {   // still tracked: a select between two constant buffer pointers (its values, not its condition)
        IR::Inst* const below{mk(Op::ULessThan, Ty::U1, {cbuf(0, 0x7a0), vertex})};
        IR::Inst* const either{mk(Op::SelectU32, Ty::U32, {below, cbuf(0, 0x790), cbuf(0, 0x790)})};
        const auto found{Track(IR::Value{add(either, imm(64))}, nullptr)};
        CHECK(found && found->offset == 0x790);
    }
    {   // and, as before, a pointer loaded from memory is not followed back to its own descriptor
        CHECK(!Track(IR::Value{add(pointer, imm(64))}, nullptr));
    }
    std::printf("PASS: the storage buffer search takes no base that only a truth value leads to\n");
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default=os.environ.get("CXX") or shutil.which("clang++") and "clang++" or "g++")
    a = p.parse_args()
    bfs_src = (EDEN / "frontend" / "ir" / "breadth_first_search.h").read_text(encoding="utf-8")
    bfs = between(bfs_src, "template <typename Pred, typename Resolve = std::identity>", "} // namespace Shader::IR")
    pass_src = (EDEN / "ir_opt" / "global_memory_to_storage_buffer_pass.cpp").read_text(encoding="utf-8")
    parts = [block(pass_src, "struct StorageBufferAddr {") + ";",
             block(pass_src, "struct Bias {") + ";",
             block(pass_src, "bool MeetsBias(const StorageBufferAddr& storage_buffer, const Bias& bias) noexcept {"),
             block(pass_src, "std::optional<StorageBufferAddr> Track(const IR::Value& value, const Bias* bias")]
    with tempfile.TemporaryDirectory(prefix="storage-buffer-track-") as tmp:
        cpp = Path(tmp) / "fixture.cpp"
        exe = Path(tmp) / "fixture"
        cpp.write_text(PRELUDE + bfs + MIDDLE + "\n".join(parts) + FIXTURE, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-O1", "-Wno-everything" if "clang" in a.cxx else "-w",
                        "-I" + str(ROOT / "gpu" / "compat"),
                        str(cpp), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
