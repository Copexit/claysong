// RX_VK_FS_FUSE: two exact control-flow reshapes of a stage's final SPIR-V (entry function only).
// Header-only (no build list change; an offline tool can compile it alone for checks).
//
// Why: the guest's `switch (light type)` reaches us as predicated code, `if (c) {X}  if (!c) {Y}` nested per case, and
// every case's result registers are merged at each level (20-30 phis a merge), then once more at the loop's back edge.
// ACO turns each of those merges into register moves and each `if` into exec-mask bookkeeping: in 701ae221's light
// loop 89 of the 178 instructions of the sun's iteration and 97 of a point light's 276 were moves.
//
// 1. Fuse:  H: if (c) {X}   M1: phis only   if (!c) {Y}   M2:      ->      H: if (c) {X} else {Y}   M2:
//    (c and !c the same id with the targets swapped, or one the OpLogicalNot of the other). M1 and its phis go:
//    inside Y a phi of M1 is its operand from H (Y only runs when X did not), at M2's phis arriving from M1 it is its
//    operand from X, and a later use gets a new phi at M2 of those two.
// 2. Continue: a chain of selection merge blocks that hold nothing but phis and a branch to the next enclosing merge,
//    ending in the block M that starts the loop's tail (M: `if (f) {A}`  E: `if (x) break`  B  CT: back edge):
//    every edge into the chain goes straight to M, M's phis take the value each edge carried through the chain, and M
//    becomes the loop's continue target. The break moves to a new back-edge block N (`E: if (!x) {B CT}  N: k = phi
//    (false from E, y from CT), branch k ? header : merge`), so CT's instructions run exactly when they did.
//
// Exactness: no computing instruction is added, removed, reordered or changed; every block runs under the same
// condition and in the same order relative to the blocks it can share a path with (X and Y never did). Only phis,
// merge declarations and branches change, plus one bool phi and (fuse) phis that select what the removed phis
// selected. Float evaluation order, operands and decorations are untouched. Anything not matching the shapes
// exactly (an unknown opcode in the function, OpSwitch, phis in the loop's merge block, a second way into CT, an
// inner loop in the region, a phi with a repeated predecessor) leaves the function as it was.
//
// (matfs3) Further steps, each its own mode bit and each described at its function: FlagsRun (bit 5, bool phis that hold
// a constant), ChainOne (bit 6, `if (c) {X}  if (c) {Y}` -> `if (c) {X Y}`), PeelOne (bit 3, the loop's iteration 0 in
// front of the loop), DeadEdgeOne (bit 4, the branch into an empty OpUnreachable block: the only step that is a
// refinement of the module's defined behaviour and not an identity on every path).
#pragma once

#include <algorithm>
#include <bit>
#include <cstdint>
#include <cstring>
#include <tuple>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include <spirv/unified1/spirv.hpp11>

namespace Shader::Backend::SPIRV::Fuse {

using W = std::uint32_t;
using Words = std::vector<W>;

/// The positions (word indices) of the value/label id operands of an instruction; false: opcode not known here
inline bool IdPos(const W* w, std::vector<W>& pos) {
    using spv::Op;
    pos.clear();
    const W n{w[0] >> 16}, op{w[0] & 0xffff};
    const auto all = [&](W first) { for (W i = first; i < n; ++i) pos.push_back(i); };
    const auto image = [&](W first, W count) {
        for (W i = first; i < first + count && i < n; ++i) pos.push_back(i);
        all(first + count + 1);
    };
    const auto in_range = [&](Op a, Op b) { return op >= static_cast<W>(a) && op <= static_cast<W>(b); };
    switch (static_cast<Op>(op)) {
    case Op::OpUndef: case Op::OpLabel: case Op::OpKill: case Op::OpReturn: case Op::OpUnreachable:
    case Op::OpTerminateInvocation: case Op::OpDemoteToHelperInvocation: case Op::OpNop: return true;
    case Op::OpExtInst: pos.push_back(3); all(5); return true;
    case Op::OpFunctionCall: all(3); return true;
    case Op::OpLoad: pos.push_back(3); return true;
    case Op::OpStore: pos.push_back(1); pos.push_back(2); return true;
    case Op::OpAccessChain: case Op::OpInBoundsAccessChain: case Op::OpPtrAccessChain: case Op::OpInBoundsPtrAccessChain:
    case Op::OpImageTexelPointer: case Op::OpVectorExtractDynamic: case Op::OpVectorInsertDynamic:
    case Op::OpCompositeConstruct: case Op::OpCopyObject: case Op::OpTranspose:
    case Op::OpAtomicFAddEXT: case Op::OpGroupNonUniformQuadBroadcast: case Op::OpGroupNonUniformQuadSwap:
        all(3); return true;
    case Op::OpArrayLength: case Op::OpCompositeExtract: case Op::OpImageSparseTexelsResident: pos.push_back(3); return true;
    case Op::OpVectorShuffle: case Op::OpCompositeInsert: pos.push_back(3); pos.push_back(4); return true;
    case Op::OpImageSampleImplicitLod: case Op::OpImageSampleExplicitLod: case Op::OpImageSampleProjImplicitLod:
    case Op::OpImageSampleProjExplicitLod: case Op::OpImageFetch: case Op::OpImageRead: image(3, 2); return true;
    case Op::OpImageSampleDrefImplicitLod: case Op::OpImageSampleDrefExplicitLod: case Op::OpImageSampleProjDrefImplicitLod:
    case Op::OpImageSampleProjDrefExplicitLod: case Op::OpImageGather: case Op::OpImageDrefGather: image(3, 3); return true;
    case Op::OpImageWrite: image(1, 3); return true;
    case Op::OpImageQuerySizeLod: case Op::OpImageQuerySize: case Op::OpImageQueryLod: case Op::OpImageQueryLevels:
    case Op::OpImageQuerySamples: case Op::OpSampledImage: case Op::OpImage: all(3); return true;
    case Op::OpControlBarrier: case Op::OpMemoryBarrier: case Op::OpAtomicStore: all(1); return true;
    case Op::OpPhi: all(3); return true;
    case Op::OpLoopMerge: pos.push_back(1); pos.push_back(2); return true;
    case Op::OpSelectionMerge: case Op::OpBranch: case Op::OpReturnValue: pos.push_back(1); return true;
    case Op::OpBranchConditional: pos.push_back(1); pos.push_back(2); pos.push_back(3); return true;
    case Op::OpGroupNonUniformBallotBitCount: pos.push_back(3); all(5); return true;
    default: break;
    }
    if (in_range(Op::OpConvertFToU, Op::OpBitcast) || in_range(Op::OpSNegate, Op::OpSMulExtended) ||
        in_range(Op::OpAny, Op::OpFUnordGreaterThanEqual) || in_range(Op::OpShiftRightLogical, Op::OpBitCount) ||
        in_range(Op::OpDPdx, Op::OpFwidthCoarse) || in_range(Op::OpAtomicLoad, Op::OpAtomicXor) ||
        in_range(Op::OpGroupNonUniformElect, Op::OpGroupNonUniformShuffleDown)) {
        all(3);
        return true;
    }
    if (in_range(Op::OpGroupNonUniformIAdd, Op::OpGroupNonUniformLogicalXor)) { pos.push_back(3); all(5); return true; }
    return false;
}

struct Block {
    W label{};
    std::vector<Words> phis, body;   // (body: everything between the phis and the merge declaration / terminator)
    Words merge, term;               // (merge empty: none)
    bool gone{};
};

inline W OpOf(const Words& i) { return i.empty() ? 0 : i[0] & 0xffff; }
inline Words Make(spv::Op op, std::initializer_list<W> operands) {
    Words r{(static_cast<W>(operands.size() + 1) << 16) | static_cast<W>(op)};
    r.insert(r.end(), operands);
    return r;
}

struct Fn {
    std::vector<Block> blocks;                 // layout order; `gone` blocks are skipped on output
    std::unordered_map<W, size_t> at;          // label -> index
    std::unordered_map<W, W> lognot;           // id -> operand of the OpLogicalNot that defines it
    std::unordered_set<W> loop_special;        // loop merge blocks and continue targets
    W bool_type{}, const_true{}, const_false{};
    W* bound{};
    std::unordered_map<W, std::vector<W>> copies;   // a duplicated instruction's result id -> its copies' (they take its decorations)
    std::unordered_map<W, W> int_const;             // (matfs3) 32-bit integer OpConstant id -> value
    std::unordered_map<W, W> f32_const;             // (w75) 32-bit float OpConstant id -> IEEE bits
    std::unordered_set<W> dropped;                  // (matfs3) result ids of blocks the peel removed (their decorations go)
    std::unordered_set<W> buffer_block_types;       // (w75) struct types decorated with BufferBlock (SSBOs)
    std::unordered_set<W> volatile_vars;            // (w75) vars/ids decorated with Volatile
    std::unordered_set<W> no_contraction;           // (w75) ids decorated with NoContraction
    std::unordered_set<W> nonuniform_ids;           // (w78) ids decorated with NonUniform
    std::unordered_set<W> strip_nonuniform;         // (w78) surviving ids whose NonUniform decoration was collapsed
    std::unordered_set<W> nonwritable_vars;         // (w78) variables decorated NonWritable
    std::unordered_set<W> uniform_ubo_vars;         // (w78) UBO / PushConstant vars (subgroup uniform loads)
    std::unordered_set<W> sb_vars;                  // (w78) StorageBuffer / BufferBlock vars
    std::unordered_set<W> sg_broadcast_types;       // (w78) scalar/vec types valid for OpGroupNonUniformBroadcastFirst
    std::unordered_map<W, W> sg_type_words;         // (w78) scalar/vec word count per type id
    std::unordered_map<W, W> zero_or_undef_of_type; // (w78) zero/undef constant id per scalar/vec type
    std::vector<std::pair<W, W>> add_undefs;        // (w78) {type, id} OpUndef constants to splice before first OpFunction
    std::unordered_map<W, std::pair<W, W>> ptr_types;   // (w75) ptr type id -> {StorageClass, pointee_type}
    std::unordered_map<W, std::pair<W, W>> ro_var_ptrs; // (w75) var id -> {StorageClass, pointee_type} if read-only class
    W u32_type{}, const_u32_3_id{};
    bool need_const_true{}, need_const_false{}, need_const_u32_3{};
    W f32_type{}, f32_const_pzero_id{}, f32_const_one_id{}, glsl_ext_id{};
    std::unordered_map<W, W> f32_const_by_bits;     // (w81, MAIN-V4-3) IEEE bits -> first 32-bit float OpConstant id
    std::unordered_set<W> relaxed_precision;        // (w81) ids decorated RelaxedPrecision
    std::unordered_set<W> other_decorated;          // (w81) ids with any other decoration (CSE never merges them)
    int alu_folds{};                                // (w81) MAIN-V4-3 algebraic folds applied (reporting only)


    bool Sel(const Block& b) const { return OpOf(b.merge) == static_cast<W>(spv::Op::OpSelectionMerge); }
    bool Loop(const Block& b) const { return OpOf(b.merge) == static_cast<W>(spv::Op::OpLoopMerge); }
    bool Cond(const Block& b) const { return OpOf(b.term) == static_cast<W>(spv::Op::OpBranchConditional) && b.term.size() == 4; }
    bool Jump(const Block& b) const { return OpOf(b.term) == static_cast<W>(spv::Op::OpBranch); }
    void Targets(const Block& b, std::vector<W>& out) const {
        out.clear();
        if (Jump(b)) out.push_back(b.term[1]);
        else if (OpOf(b.term) == static_cast<W>(spv::Op::OpBranchConditional)) out.push_back(b.term[2]), out.push_back(b.term[3]);
    }
    /// a is "not b" as written
    bool Negated(W a, W b) const {
        const auto ia{lognot.find(a)}, ib{lognot.find(b)};
        return (ia != lognot.end() && ia->second == b) || (ib != lognot.end() && ib->second == a);
    }
    /// Unwraps up to 8 OpLogicalNot hops returning {root_id, parity}
    std::pair<W, bool> LogNotRoot(W id) const {
        bool parity{false};
        for (int hop = 0; hop < 8; ++hop) {
            const auto it{lognot.find(id)};
            if (it == lognot.end()) break;
            id = it->second;
            parity = !parity;
        }
        return {id, parity};
    }
    void Retarget(Block& b, W from, W to) {
        for (size_t i = 1; i < b.term.size(); ++i)
            if (b.term[i] == from && (Jump(b) || i >= 2)) b.term[i] = to;
    }
    static void RenamePred(Block& b, W from, W to) {
        for (Words& p : b.phis)
            for (size_t i = 4; i < p.size(); i += 2)
                if (p[i] == from) p[i] = to;
    }
    /// Replaces value ids in a block's non-phi instructions (results are never in `map`)
    static bool ReplaceUses(Block& b, const std::unordered_map<W, W>& map) {
        std::vector<W> pos;
        const auto one = [&](Words& ins) {
            if (ins.empty()) return true;
            if (!IdPos(ins.data(), pos)) return false;
            for (const W p : pos)
                if (const auto it{map.find(ins[p])}; it != map.end()) ins[p] = it->second;
            return true;
        };
        for (Words& ins : b.body)
            if (!one(ins)) return false;
        return one(b.term);   // (merge declarations hold labels only)
    }
};

/// True iff `m1` has an empty body or (with mode bit 7) only droppable OpLogicalNot ops unused outside `m1`
inline bool IsM1BodyDroppable(const Fn& f, size_t m1i, unsigned mode) {
    const Block& m1{f.blocks[m1i]};
    if (m1.body.empty()) return true;
    if (!(mode & 128U)) return false;
    std::unordered_set<W> m1_phi_ids;
    for (const Words& p : m1.phis)
        if (p.size() >= 3) m1_phi_ids.insert(p[2]);
    std::unordered_set<W> body_ids;
    for (const Words& ins : m1.body) {
        if (OpOf(ins) != static_cast<W>(spv::Op::OpLogicalNot) || ins.size() != 4) return false;
        if (m1_phi_ids.count(ins[3])) return false;
        body_ids.insert(ins[2]);
    }
    std::vector<W> pos;
    const auto uses_any = [&](const Words& ins) -> bool {
        if (ins.empty()) return false;
        if (!IdPos(ins.data(), pos)) return true;
        for (const W p : pos)
            if (body_ids.count(ins[p])) return true;
        return false;
    };
    for (size_t i = 0; i < f.blocks.size(); ++i) {
        const Block& b{f.blocks[i]};
        if (b.gone || i == m1i) continue;
        for (const Words& ins : b.body)
            if (uses_any(ins)) return false;
        if (uses_any(b.term)) return false;
        for (const Words& p : b.phis)
            for (size_t k = 3; k + 1 < p.size(); k += 2)
                if (body_ids.count(p[k])) return false;
    }
    return true;
}

/// (w81, WILD-1B) An opcode the leaf-arm opposite-polarity fusion refuses inside either arm: barriers, calls,
/// subgroup / group operations (their active set is the only thing the reshape could change), invocation
/// terminators and demotes, and every operation with implicit derivatives (derivatives, implicit-LOD samples,
/// QueryLod), so helper-lane / quad behaviour can never differ between the sequential and the if-else shape.
inline bool IsOppArmForbiddenOp(W raw_op) {
    using spv::Op;
    switch (static_cast<Op>(raw_op)) {
    case Op::OpControlBarrier: case Op::OpMemoryBarrier: case Op::OpFunctionCall:
    case Op::OpKill: case Op::OpReturn: case Op::OpReturnValue: case Op::OpUnreachable:
    case Op::OpTerminateInvocation: case Op::OpDemoteToHelperInvocation: case Op::OpEmitVertex:
    case Op::OpEndPrimitive: case Op::OpBeginInvocationInterlockEXT: case Op::OpEndInvocationInterlockEXT:
    case Op::OpImageSampleImplicitLod: case Op::OpImageSampleDrefImplicitLod:
    case Op::OpImageSampleProjImplicitLod: case Op::OpImageSampleProjDrefImplicitLod: case Op::OpImageQueryLod:
    case Op::OpImageSparseSampleImplicitLod: case Op::OpImageSparseSampleDrefImplicitLod:
    case Op::OpImageSparseSampleProjImplicitLod: case Op::OpImageSparseSampleProjDrefImplicitLod:
    case Op::OpGroupNonUniformRotateKHR: case Op::OpGroupNonUniformQuadAllKHR:
    case Op::OpGroupNonUniformQuadAnyKHR: case Op::OpGroupNonUniformPartitionNV:
    case Op::OpUntypedGroupAsyncCopyKHR: case Op::OpNamedBarrierInitialize: case Op::OpMemoryNamedBarrier:
        return true;
    default: break;
    }
    const auto in_range = [&](Op a, Op b) { return raw_op >= static_cast<W>(a) && raw_op <= static_cast<W>(b); };
    return in_range(Op::OpDPdx, Op::OpFwidthCoarse) || in_range(Op::OpGroupAsyncCopy, Op::OpGroupSMax) ||
           in_range(Op::OpGroupNonUniformElect, Op::OpGroupNonUniformQuadSwap) ||
           in_range(Op::OpSubgroupBallotKHR, Op::OpSubgroupReadInvocationKHR) ||
           in_range(Op::OpGroupIAddNonUniformAMD, Op::OpGroupSMaxNonUniformAMD) ||
           in_range(Op::OpGroupIMulKHR, Op::OpGroupLogicalXorKHR);
}

/// One fusion (see the head of the file); true when the function changed.
/// (w81, WILD-1B, mode bit 13 = 8192) opp_leaf: the same reshape restricted to single-block leaf arms
/// `H: if (p) {A}  M1: phis [+ droppable OpLogicalNot]  if (!p) {B}  M2:` with neither arm holding an
/// IsOppArmForbiddenOp; runs independently of mode bit 0 and of the `(mode & 3) == 3 && !continued` guard.
inline bool FuseOne(Fn& f, unsigned mode = 0, bool opp_leaf = false) {
    const bool forbid_ctrl_barrier = opp_leaf || (mode & 512U) != 0;
    const unsigned m1_mode{opp_leaf ? (mode | 128U) : mode};
    std::vector<W> tg;
    for (size_t hi = 0; hi < f.blocks.size(); ++hi) {
        Block& h{f.blocks[hi]};
        if (h.gone || !f.Sel(h) || !f.Cond(h)) continue;
        const W m1l{h.merge[1]};
        // `if (cx) {X}` with a direct skip edge; x_true: X is the true target
        const bool x_true{h.term[3] == m1l && h.term[2] != m1l};
        if (!x_true && !(h.term[2] == m1l && h.term[3] != m1l)) continue;
        if (f.loop_special.count(m1l) || !f.at.count(m1l)) continue;
        const size_t m1i{f.at[m1l]};
        Block& m1{f.blocks[m1i]};
        if (m1i <= hi || m1.gone || !IsM1BodyDroppable(f, m1i, m1_mode) || !f.Sel(m1) || !f.Cond(m1)) continue;
        const W m2l{m1.merge[1]};
        const bool y_true{m1.term[3] == m2l && m1.term[2] != m2l};
        if (!y_true && !(m1.term[2] == m2l && m1.term[3] != m2l)) continue;
        if (!f.at.count(m2l) || f.at[m2l] <= m1i) continue;
        // Y runs exactly when X does not
        const W c1{h.term[1]}, c2{m1.term[1]};
        if (m1_mode & 128U) {
            const auto [r1, p1] = f.LogNotRoot(c1);
            const auto [r2, p2] = f.LogNotRoot(c2);
            if (!(r1 == r2 && (x_true ^ p1) != (y_true ^ p2))) continue;
        } else {
            if (!((c1 == c2 && x_true != y_true) || (f.Negated(c1, c2) && x_true == y_true))) continue;
        }
        const W xl{x_true ? h.term[2] : h.term[3]}, yl{y_true ? m1.term[2] : m1.term[3]};
        if (!f.at.count(xl) || !f.at.count(yl)) continue;
        const size_t xi{f.at[xl]}, yi{f.at[yl]}, m2i{f.at[m2l]};
        if (!(hi < xi && xi < m1i && m1i < yi && yi < m2i)) continue;
        // the regions as laid out: X = (h, m1), Y = (m1, m2); one block of each reaches its merge, nothing else leaves,
        // and nothing enters but H -> X's first block and M1 -> Y's first block
        W xend{}, yend{};
        int xn{0}, yn{0};
        bool ok{true};
        for (size_t i = 0; i < f.blocks.size() && ok; ++i) {
            if (f.blocks[i].gone || i == m1i) continue;
            const bool in_x{i > hi && i < m1i}, in_y{i > m1i && i < m2i};
            f.Targets(f.blocks[i], tg);
            for (const W t : tg) {
                const auto it{f.at.find(t)};
                if (it == f.at.end()) { ok = false; break; }
                const size_t ti{it->second};
                const bool to_x{ti > hi && ti < m1i}, to_y{ti > m1i && ti < m2i};
                if (in_x) {
                    if (ti == m1i) xend = f.blocks[i].label, ++xn;
                    else if (!to_x || t == xl) ok = false;
                } else if (in_y) {
                    if (ti == m2i) yend = f.blocks[i].label, ++yn;
                    else if (!to_y || t == yl) ok = false;
                } else if (i == hi) {
                    if (!(t == xl || ti == m1i)) ok = false;
                } else if (to_x || to_y || ti == m1i || (opp_leaf && ti == m2i)) {
                    ok = false;
                }
            }
        }
        if (!ok || xn != 1 || yn != 1) continue;
        if (opp_leaf) {
            // single-block arms: X = {xl}, Y = {yl}, each a plain jump to its merge with no forbidden operation,
            // and M2's exact predecessor set is {M1, yl}
            if (xend != xl || yend != yl || h.label == m2l || xl == yl) continue;
            for (size_t i = hi + 1; i < m2i && ok; ++i) {
                const Block& b{f.blocks[i]};
                if (b.gone || i == m1i) continue;
                if (b.label != xl && b.label != yl) { ok = false; break; }
                if (!b.merge.empty() || !f.Jump(b)) { ok = false; break; }
                for (const Words& ins : b.body)
                    if (IsOppArmForbiddenOp(OpOf(ins))) { ok = false; break; }
            }
            for (const Words& p : f.blocks[m2i].phis) {
                if (p.size() != 7 ||
                    !((p[4] == m1l && p[6] == yend) || (p[4] == yend && p[6] == m1l))) {
                    ok = false;
                    break;
                }
            }
            if (!ok) continue;
        }
        // M1's phis: (value from X's end, value from H)
        std::unordered_map<W, std::pair<W, W>> side;
        std::unordered_map<W, W> type_of, skip_val;
        for (const Words& p : m1.phis) {
            if (p.size() != 7) { ok = false; break; }
            W xv, sv;
            if (p[4] == xend && p[6] == h.label) xv = p[3], sv = p[5];
            else if (p[6] == xend && p[4] == h.label) xv = p[5], sv = p[3];
            else { ok = false; break; }
            side[p[2]] = {xv, sv}, type_of[p[2]] = p[1], skip_val[p[2]] = sv;
        }
        if (!ok) continue;
        // (a phi of M1 may name another phi of M1 only as itself: parallel phis read the old values, never each other's
        // new ones, so no chains to resolve)
        // uses outside Y and M2's phis: they need a phi at M2
        std::unordered_set<W> after;
        std::vector<W> pos;
        const auto scan = [&](const Words& ins) {
            if (ins.empty()) return true;
            if (!IdPos(ins.data(), pos)) return false;
            for (const W p : pos)
                if (side.count(ins[p])) after.insert(ins[p]);
            return true;
        };
        for (size_t i = 0; i < f.blocks.size() && ok; ++i) {
            const Block& b{f.blocks[i]};
            if (b.gone || i == m1i || (i > m1i && i < m2i)) continue;
            for (const Words& ins : b.body) ok = ok && scan(ins);
            ok = ok && scan(b.term);
            for (const Words& p : b.phis)
                for (size_t k = 3; k + 1 < p.size(); k += 2)
                    if (side.count(p[k]) && i != m2i) after.insert(p[k]);   // (M2's own phis are rewritten in place)
        }
        if (!ok) continue;
        if (forbid_ctrl_barrier) {
            for (size_t i = hi + 1; i < m2i && ok; ++i) {
                const Block& b{f.blocks[i]};
                if (b.gone) continue;
                for (const Words& ins : b.body) {
                    if (OpOf(ins) == static_cast<W>(spv::Op::OpControlBarrier)) {
                        ok = false;
                        break;
                    }
                }
            }
            if (!ok) continue;
        }
        for (size_t i = m1i + 1; i < m2i && ok; ++i) {   // (dry run of the replacement in Y: every opcode known)
            for (const Words& ins : f.blocks[i].body) ok = ok && (ins.empty() || IdPos(ins.data(), pos));
        }
        if (!ok) continue;
        // ---- rewrite
        for (size_t i = m1i + 1; i < m2i; ++i) {
            Block& b{f.blocks[i]};
            if (b.gone) continue;
            Fn::ReplaceUses(b, skip_val);
            for (Words& p : b.phis)
                for (size_t k = 3; k + 1 < p.size(); k += 2)
                    if (const auto it{skip_val.find(p[k])}; it != skip_val.end()) p[k] = it->second;
        }
        Block& m2{f.blocks[m2i]};
        for (Words& p : m2.phis)
            for (size_t k = 3; k + 1 < p.size(); k += 2) {
                const auto it{side.find(p[k])};
                if (p[k + 1] == m1l) {
                    p[k + 1] = xend;
                    if (it != side.end()) p[k] = it->second.first;
                } else if (it != side.end()) {
                    p[k] = it->second.second;
                }
            }
        std::unordered_map<W, W> renamed;
        std::vector<W> sorted(after.begin(), after.end());
        std::sort(sorted.begin(), sorted.end());
        const size_t old_phis{m2.phis.size()};
        for (const W q : sorted) {
            const W id{(*f.bound)++};
            renamed[q] = id;
            m2.phis.push_back(Make(spv::Op::OpPhi, {type_of[q], id, side[q].first, xend, side[q].second, yend}));
        }
        if (!renamed.empty())
            for (size_t i = 0; i < f.blocks.size(); ++i) {
                Block& b{f.blocks[i]};
                if (b.gone || i == m1i || (i > hi && i < m2i)) continue;
                Fn::ReplaceUses(b, renamed);
                for (size_t pi = 0; pi < (i == m2i ? old_phis : b.phis.size()); ++pi)
                    for (size_t k = 3; k + 1 < b.phis[pi].size(); k += 2)
                        if (const auto it{renamed.find(b.phis[pi][k])}; it != renamed.end()) b.phis[pi][k] = it->second;
            }
        f.Retarget(f.blocks[f.at[xend]], m1l, m2l);
        h.merge[1] = m2l;
        h.term[x_true ? 3 : 2] = yl;
        Fn::RenamePred(f.blocks[yi], m1l, h.label);
        m1.gone = true;
        for (const Words& p : m1.phis) f.dropped.insert(p[2]);
        for (const Words& ins : m1.body)
            if (ins.size() >= 3) f.dropped.insert(ins[2]);
        return true;
    }
    return false;
}

/// (w81, WILD-1B, mode bit 13 = 8192) Adjacent single-BB leaf opposite-polarity diamond fusion loop.
inline int FuseOppPolarityDiamonds(Fn& f, unsigned mode) {
    int n{0};
    while (n < 4096 && FuseOne(f, mode, true)) ++n;
    return n;
}

/// The continue reshape (see the head of the file), at most once per loop; true when the function changed
inline bool HasResult(W op) {
    using spv::Op;
    switch (static_cast<Op>(op)) {
    case Op::OpStore: case Op::OpImageWrite: case Op::OpControlBarrier: case Op::OpMemoryBarrier: case Op::OpAtomicStore:
    case Op::OpDemoteToHelperInvocation: case Op::OpNop: case Op::OpKill: case Op::OpReturn: case Op::OpReturnValue:
    case Op::OpBranch: case Op::OpBranchConditional: case Op::OpSelectionMerge: case Op::OpLoopMerge:
    case Op::OpUnreachable: case Op::OpTerminateInvocation: case Op::OpEmitVertex: case Op::OpEndPrimitive:
        return false;
    default: return true;
    }
}

inline bool ContinueOne(Fn& f, std::unordered_set<W>& done, unsigned mode = 0) {
    using spv::Op;
    std::vector<W> tg;
    std::unordered_map<W, W> sel_header;   // merge block -> its selection header
    for (const Block& b : f.blocks)
        if (!b.gone && f.Sel(b)) sel_header[b.merge[1]] = b.label;
    const auto pass = [&](W l) {   // a selection merge with phis and a branch to an enclosing selection merge, nothing else
        const auto it{f.at.find(l)};
        if (it == f.at.end() || !sel_header.count(l) || f.loop_special.count(l)) return false;
        const Block& b{f.blocks[it->second]};
        return !b.gone && b.body.empty() && b.merge.empty() && f.Jump(b) && sel_header.count(b.term[1]) && !f.loop_special.count(b.term[1]);
    };
    for (size_t lh = 0; lh < f.blocks.size(); ++lh) {
        Block& head{f.blocks[lh]};
        if (head.gone || !f.Loop(head) || done.count(head.label)) continue;
        const W mg{head.merge[1]}, ct{head.merge[2]};
        if (!f.at.count(mg) || !f.at.count(ct) || !f.blocks[f.at[mg]].phis.empty()) continue;
        const size_t cti{f.at[ct]};
        Block& ctb{f.blocks[cti]};
        // CT: the back-edge block, `branch y ? header : merge` (either order), no phis
        if (!ctb.phis.empty() || !ctb.merge.empty() || !f.Cond(ctb)) continue;
        const bool back_true{ctb.term[2] == head.label && ctb.term[3] == mg};
        if (!back_true && !(ctb.term[3] == head.label && ctb.term[2] == mg)) continue;
        // B: the only way into CT, empty; E: `branch x ? merge : B` (either order), the only way into B
        W bl{}, el{};
        int nb{0}, ne{0};
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            f.Targets(b, tg);
            for (const W t : tg)
                if (t == ct) bl = b.label, ++nb;
        }
        if (nb != 1) continue;
        Block& bb{f.blocks[f.at[bl]]};
        if (!bb.phis.empty() || !bb.body.empty() || !bb.merge.empty() || !f.Jump(bb)) continue;
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            f.Targets(b, tg);
            for (const W t : tg)
                if (t == bl) el = b.label, ++ne;
        }
        if (ne != 1) continue;
        Block& eb{f.blocks[f.at[el]]};
        if (!eb.merge.empty() || !f.Cond(eb)) continue;
        const bool break_true{eb.term[2] == mg && eb.term[3] == bl};
        if (!break_true && !(eb.term[3] == mg && eb.term[2] == bl)) continue;
        // M: E is the merge of its selection, or M is E itself
        W ml{el};
        if (const auto it{sel_header.find(el)}; it != sel_header.end()) {
            ml = it->second;
            // (every way into E comes from M's selection: checked below through the region test)
        }
        const size_t mi{f.at[ml]}, ei{f.at[el]};
        if (mi > ei || mi <= lh) continue;
        // the chain that ends in M
        const auto hk{sel_header.find(ml)};
        if (hk == sel_header.end()) continue;
        const size_t hki{f.at[hk->second]};
        if (hki <= lh || hki >= mi) continue;
        std::unordered_set<W> chain;
        for (size_t i = hki + 1; i < mi; ++i) {
            const W l{f.blocks[i].label};
            if (f.blocks[i].gone || !pass(l)) continue;
            W x{l};
            int guard{0};
            while (pass(x) && guard++ < 4096) x = f.blocks[f.at[x]].term[1];
            if (x == ml) chain.insert(l);
        }
        if (chain.size() < ((mode & 256U) ? 1u : 2u)) continue;
        // the region (H_k, M): no loop inside, nothing leaves it but to M; M..E: nothing leaves but to E; nothing
        // from outside enters either
        bool ok{true};
        for (size_t i = 0; i < f.blocks.size() && ok; ++i) {
            const Block& b{f.blocks[i]};
            if (b.gone) continue;
            const bool in_r{i > hki && i < mi}, in_t{i >= mi && i < ei};
            if (in_r && f.Loop(b)) ok = false;
            f.Targets(b, tg);
            for (const W t : tg) {
                const auto it{f.at.find(t)};
                if (it == f.at.end()) { ok = false; break; }
                const size_t ti{it->second};
                const bool to_r{ti > hki && ti < mi}, to_t{ti > mi && ti < ei};
                if (in_r && !(to_r || ti == mi)) ok = false;
                if (in_t && !(to_t || ti == ei)) ok = false;
                if (!in_r && i != hki && (to_r || ti == mi)) ok = false;
                if (!in_t && (to_t || (ti == ei && i != ei && ml != el))) ok = false;
                if (i == hki && !(to_r || ti == mi)) ok = false;
            }
        }
        if (!ok || !f.const_true || !f.const_false || !f.bool_type) continue;
        // predecessors inside the region
        std::unordered_map<W, std::vector<W>> preds;
        for (size_t i = hki; i < mi; ++i) {
            if (f.blocks[i].gone) continue;
            f.Targets(f.blocks[i], tg);
            for (const W t : tg) preds[t].push_back(f.blocks[i].label);
        }
        // what a phi operand arriving through a chain block stands for: (value, real predecessor) pairs
        struct Pair { W v, p; };
        const auto expand = [&](auto&& self, W v, W p, std::vector<Pair>& out, int depth) -> bool {
            if (depth > 64) return false;
            if (!chain.count(p)) { out.push_back({v, p}); return true; }
            const Block& cb{f.blocks[f.at[p]]};
            for (const Words& ph : cb.phis)
                if (ph[2] == v) {
                    for (size_t k = 3; k + 1 < ph.size(); k += 2)
                        if (!self(self, ph[k], ph[k + 1], out, depth + 1)) return false;
                    return true;
                }
            for (const W q : preds[p])
                if (!self(self, v, q, out, depth + 1)) return false;
            return true;
        };
        Block& mb{f.blocks[mi]};
        std::vector<Words> new_phis;
        for (const Words& ph : mb.phis) {
            std::vector<Pair> pairs;
            for (size_t k = 3; k + 1 < ph.size() && ok; k += 2) ok = expand(expand, ph[k], ph[k + 1], pairs, 0);
            std::unordered_set<W> seen;
            Words np{0, ph[1], ph[2]};
            for (const Pair& x : pairs) {
                if (!seen.insert(x.p).second) ok = false;
                np.push_back(x.v), np.push_back(x.p);
            }
            np[0] = (static_cast<W>(np.size()) << 16) | static_cast<W>(Op::OpPhi);
            new_phis.push_back(std::move(np));
        }
        if (!ok) continue;
        // (a predecessor that reaches the chain on both of its edges would be listed twice: caught by `seen`)
        // ---- rewrite
        done.insert(head.label);
        mb.phis = std::move(new_phis);
        for (size_t i = hki; i < mi; ++i) {
            Block& b{f.blocks[i]};
            if (b.gone || chain.count(b.label)) continue;
            for (size_t k = 1; k < b.term.size(); ++k)
                if ((f.Jump(b) || k >= 2) && chain.count(b.term[k])) b.term[k] = ml;
        }
        for (const W c : chain) {
            Block& cb{f.blocks[f.at[c]]};
            cb.phis.clear();
            cb.term = Make(Op::OpUnreachable, {});
        }
        // H_k's merge was M: a new unreachable merge block for it
        const W ul{(*f.bound)++}, nl{(*f.bound)++}, kid{(*f.bound)++};
        f.blocks[hki].merge[1] = ul;
        Block ub;
        ub.label = ul, ub.term = Make(Op::OpUnreachable, {});
        // the loop tail: E's break becomes a selection around B and CT; N is the back-edge block,
        // k = phi(E: leave, CT: y), branch as CT did
        const W yc{ctb.term[1]};
        eb.merge = Make(Op::OpSelectionMerge, {nl, 0});
        eb.term[break_true ? 2 : 3] = nl;
        ctb.term = Make(Op::OpBranch, {nl});
        Block nb2;
        nb2.label = nl;
        nb2.phis.push_back(Make(Op::OpPhi, {f.bool_type, kid, back_true ? f.const_false : f.const_true, el, yc, ct}));
        nb2.term = back_true ? Make(Op::OpBranchConditional, {kid, head.label, mg}) : Make(Op::OpBranchConditional, {kid, mg, head.label});
        head.merge[2] = ml;
        Fn::RenamePred(head, ct, nl);
        f.loop_special.insert(ml);
        // (laid out right after CT: N dominates the loop's merge block and must come before it. References into
        // f.blocks are dead from here)
        f.blocks.insert(f.blocks.begin() + static_cast<std::ptrdiff_t>(cti) + 1, std::move(nb2));
        f.blocks.insert(f.blocks.begin() + static_cast<std::ptrdiff_t>(cti) + 2, std::move(ub));
        f.at.clear();
        for (size_t i = 0; i < f.blocks.size(); ++i) f.at[f.blocks[i].label] = i;
        return true;
    }
    return false;
}

/// The per-case tail (mode bit 2, after the continue reshape): the loop's continue target M (`phis; body; if (f) {A}`,
/// merge E) is copied onto each edge into it, each copy reading that edge's values where M read its phis:
///   p -> M_p: body'; if (f') {A_p}  J_p: phi per phi of E   -> E (now the continue target, its phis one operand an edge)
/// M and A go. A value of M that something past A read gets a phi at E of its per-edge copies. Each path runs exactly
/// one copy of M's body and of A, in the place the one original ran: nothing is computed that was not, and nothing in
/// another order. Not done when M or A hold an implicit-derivative operation or a call. True when the function changed.
inline bool DupOne(Fn& f, std::unordered_set<W>& done, W max_edges) {
    using spv::Op;
    std::vector<W> tg, pos;
    for (size_t lh = 0; lh < f.blocks.size(); ++lh) {
        if (f.blocks[lh].gone || !f.Loop(f.blocks[lh]) || !done.count(f.blocks[lh].label)) continue;
        const W head_label{f.blocks[lh].label}, ml{f.blocks[lh].merge[2]};
        if (!f.at.count(ml)) continue;
        const size_t mi{f.at[ml]};
        {
            const Block& mb{f.blocks[mi]};
            if (mb.gone || !f.Sel(mb) || !f.Cond(mb)) continue;
        }
        const W el{f.blocks[mi].merge[1]};
        const bool a_true{f.blocks[mi].term[3] == el && f.blocks[mi].term[2] != el};
        if (!a_true && !(f.blocks[mi].term[2] == el && f.blocks[mi].term[3] != el)) continue;
        const W al{a_true ? f.blocks[mi].term[2] : f.blocks[mi].term[3]};
        if (!f.at.count(al) || !f.at.count(el)) continue;
        const size_t ai{f.at[al]}, ei{f.at[el]};
        {
            const Block& ab{f.blocks[ai]};
            if (ab.gone || !ab.phis.empty() || !ab.merge.empty() || !f.Jump(ab) || ab.term[1] != el) continue;
        }
        // predecessors: M's from anywhere (each once), A's only M, E's only M and A
        std::vector<W> preds;
        bool ok{true};
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            f.Targets(b, tg);
            int to_m{0};
            for (const W t : tg) {
                if (t == ml) ++to_m;
                if (t == al && b.label != ml) ok = false;
                if (t == el && b.label != ml && b.label != al) ok = false;
            }
            if (to_m > 1 || (to_m && (b.label == ml || b.label == al))) ok = false;
            if (to_m) preds.push_back(b.label);
        }
        if (!ok || preds.size() < 2 || preds.size() > max_edges) continue;
        // what M and A define
        std::unordered_map<W, W> type_of;      // id defined in M (phi or body) -> its type
        std::unordered_set<W> def_a;
        for (const Words& ph : f.blocks[mi].phis) {
            if (ph.size() != 3 + 2 * preds.size()) ok = false;
            type_of[ph[2]] = ph[1];
        }
        const auto defs = [&](const Block& b, bool in_m) {
            for (const Words& ins : b.body) {
                const W op{OpOf(ins)};
                if (op == static_cast<W>(Op::OpVariable) || !IdPos(ins.data(), pos)) { ok = false; return; }
                // (an implicit derivative is taken across the pixels of a quad AT one instruction: two pixels of a quad
                // that reached the tail through different cases would read it from different copies. Not exact: no copy)
                switch (static_cast<Op>(op)) {
                case Op::OpImageSampleImplicitLod: case Op::OpImageSampleDrefImplicitLod: case Op::OpImageSampleProjImplicitLod:
                case Op::OpImageSampleProjDrefImplicitLod: case Op::OpImageQueryLod: case Op::OpFunctionCall: ok = false; return;
                default: if (op >= static_cast<W>(Op::OpDPdx) && op <= static_cast<W>(Op::OpFwidthCoarse)) { ok = false; return; }
                }
                if (!HasResult(op)) continue;
                if (ins.size() < 3) { ok = false; return; }
                if (in_m) type_of[ins[2]] = ins[1];
                else def_a.insert(ins[2]);
            }
        };
        defs(f.blocks[mi], true), defs(f.blocks[ai], false);
        if (!ok) continue;
        // uses of M's values past A (not E's phi operands, those are rebuilt): each needs a phi at E
        std::vector<W> escaped;
        std::unordered_set<W> esc_set;
        const auto note = [&](W id) {
            if (type_of.count(id) && esc_set.insert(id).second) escaped.push_back(id);
            if (def_a.count(id)) ok = false;   // (A dominates nothing but itself)
        };
        for (size_t i = 0; i < f.blocks.size() && ok; ++i) {
            const Block& b{f.blocks[i]};
            if (b.gone || i == mi || i == ai) continue;
            const auto scan = [&](const Words& ins) {
                if (ins.empty()) return;
                if (OpOf(ins) != static_cast<W>(Op::OpVariable) && !IdPos(ins.data(), pos)) { ok = false; return; }
                if (OpOf(ins) == static_cast<W>(Op::OpVariable)) return;
                for (const W p : pos) note(ins[p]);
            };
            for (const Words& ins : b.body) scan(ins);
            scan(b.term);
            if (i == ei) {
                for (const Words& ph : b.phis)
                    if (ph.size() != 7 || !((ph[4] == ml && ph[6] == al) || (ph[4] == al && ph[6] == ml))) ok = false;
                continue;
            }
            for (const Words& ph : b.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2) note(ph[k]);
        }
        if (!ok) continue;
        // ---- rewrite
        const Block m_old{f.blocks[mi]}, a_old{f.blocks[ai]};
        const std::vector<Words> e_phis{f.blocks[ei].phis};
        std::vector<Block> made;
        std::vector<Words> new_e_phis(e_phis.size());
        std::unordered_map<W, Words> esc_phi;
        for (size_t k = 0; k < e_phis.size(); ++k) new_e_phis[k] = Words{0, e_phis[k][1], e_phis[k][2]};
        for (const W q : escaped) esc_phi[q] = Words{0, type_of[q], (*f.bound)++};
        for (const W p : preds) {
            std::unordered_map<W, W> map;   // M's and A's ids -> this edge's
            for (const Words& ph : m_old.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2)
                    if (ph[k + 1] == p) map[ph[2]] = ph[k];
            const auto clone = [&](const Words& ins) {
                Words c{ins};
                IdPos(c.data(), pos);
                for (const W at : pos)
                    if (const auto it{map.find(c[at])}; it != map.end()) c[at] = it->second;
                if (HasResult(OpOf(c)) && OpOf(c) != static_cast<W>(Op::OpBranchConditional) && OpOf(c) != static_cast<W>(Op::OpBranch)) {
                    const W id{(*f.bound)++};
                    f.copies[c[2]].push_back(id);
                    if (f.nonuniform_ids.count(c[2])) f.nonuniform_ids.insert(id);
                    map[c[2]] = id, c[2] = id;
                }
                return c;
            };
            const W mp{(*f.bound)++}, ap{(*f.bound)++}, jp{(*f.bound)++};
            Block bm, ba, bj;
            bm.label = mp, ba.label = ap, bj.label = jp;
            for (const Words& ins : m_old.body) bm.body.push_back(clone(ins));
            bm.merge = Make(Op::OpSelectionMerge, {jp, 0});
            {
                Words t{m_old.term};
                if (const auto it{map.find(t[1])}; it != map.end()) t[1] = it->second;
                t[a_true ? 2 : 3] = ap, t[a_true ? 3 : 2] = jp;
                bm.term = std::move(t);
            }
            for (const Words& ins : a_old.body) ba.body.push_back(clone(ins));
            ba.term = Make(Op::OpBranch, {jp});
            const auto sub = [&](W v) {
                const auto it{map.find(v)};
                return it == map.end() ? v : it->second;
            };
            for (size_t k = 0; k < e_phis.size(); ++k) {
                const Words& ph{e_phis[k]};
                const bool m_first{ph[4] == ml};
                const W vm{sub(m_first ? ph[3] : ph[5])}, va{sub(m_first ? ph[5] : ph[3])};
                const W id{(*f.bound)++};
                bj.phis.push_back(Make(Op::OpPhi, {ph[1], id, vm, mp, va, ap}));
                new_e_phis[k].push_back(id), new_e_phis[k].push_back(jp);
            }
            for (const W q : escaped) esc_phi[q].push_back(sub(q)), esc_phi[q].push_back(jp);
            bj.term = Make(Op::OpBranch, {el});
            f.Retarget(f.blocks[f.at[p]], ml, mp);
            made.push_back(std::move(bm)), made.push_back(std::move(ba)), made.push_back(std::move(bj));
        }
        std::unordered_map<W, W> renamed;
        for (const W q : escaped) renamed[q] = esc_phi[q][2];
        for (size_t i = 0; i < f.blocks.size(); ++i) {
            Block& b{f.blocks[i]};
            if (b.gone || i == mi || i == ai) continue;
            Fn::ReplaceUses(b, renamed);
            if (i == ei) continue;
            for (Words& ph : b.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2)
                    if (const auto it{renamed.find(ph[k])}; it != renamed.end()) ph[k] = it->second;
        }
        Block& eb{f.blocks[ei]};
        eb.phis.clear();
        const auto finish = [](Words& ph) { ph[0] = (static_cast<W>(ph.size()) << 16) | static_cast<W>(Op::OpPhi); };
        for (Words& ph : new_e_phis) finish(ph), eb.phis.push_back(std::move(ph));
        for (const W q : escaped) finish(esc_phi[q]), eb.phis.push_back(std::move(esc_phi[q]));
        f.blocks[mi].gone = true, f.blocks[ai].gone = true;
        f.blocks[lh].merge[2] = el;
        f.loop_special.insert(el);
        done.erase(head_label);
        // (laid out just before E: each copy comes after the edge's block, which is in the loop body above)
        f.blocks.insert(f.blocks.begin() + static_cast<std::ptrdiff_t>(ei), std::make_move_iterator(made.begin()), std::make_move_iterator(made.end()));
        f.at.clear();
        for (size_t i = 0; i < f.blocks.size(); ++i) f.at[f.blocks[i].label] = i;
        return true;
    }
    return false;
}

/// The chain (mode bit 6, matfs3):  H: if (c) {X}   M1: phis only   if (c) {Y}   M2:     ->     H: if (c) {X Y}   M2:
/// (the same condition id, the same side). M1 and its phis go: inside Y a phi of M1 is its operand from X (Y only runs
/// after X), at M2's phis arriving from M1 (the skip of the second `if`) it is its operand from H, and a later use
/// gets a new phi at M2 of those two. X and Y run under the condition they ran under, X before Y as before.
inline bool ChainOne(Fn& f, unsigned mode = 0) {
    std::vector<W> tg, pos;
    for (size_t hi = 0; hi < f.blocks.size(); ++hi) {
        Block& h{f.blocks[hi]};
        if (h.gone || !f.Sel(h) || !f.Cond(h)) continue;
        const W m1l{h.merge[1]};
        const bool x_true{h.term[3] == m1l && h.term[2] != m1l};
        if (!x_true && !(h.term[2] == m1l && h.term[3] != m1l)) continue;
        if (f.loop_special.count(m1l) || !f.at.count(m1l)) continue;
        const size_t m1i{f.at[m1l]};
        Block& m1{f.blocks[m1i]};
        if (m1i <= hi || m1.gone || !IsM1BodyDroppable(f, m1i, mode) || !f.Sel(m1) || !f.Cond(m1)) continue;
        const W m2l{m1.merge[1]};
        const bool y_true{m1.term[3] == m2l && m1.term[2] != m2l};
        if (!y_true && !(m1.term[2] == m2l && m1.term[3] != m2l)) continue;
        if (!f.at.count(m2l) || f.at[m2l] <= m1i || f.loop_special.count(m2l)) continue;
        if (mode & 128U) {
            const auto [r1, p1] = f.LogNotRoot(h.term[1]);
            const auto [r2, p2] = f.LogNotRoot(m1.term[1]);
            if (!(r1 == r2 && (x_true ^ p1) == (y_true ^ p2))) continue;
        } else {
            if (h.term[1] != m1.term[1] || x_true != y_true) continue;
        }
        const W xl{x_true ? h.term[2] : h.term[3]}, yl{y_true ? m1.term[2] : m1.term[3]};
        if (!f.at.count(xl) || !f.at.count(yl)) continue;
        const size_t xi{f.at[xl]}, yi{f.at[yl]}, m2i{f.at[m2l]};
        if (!(hi < xi && xi < m1i && m1i < yi && yi < m2i)) continue;
        W xend{}, yend{};
        int xn{0}, yn{0};
        bool ok{true};
        for (size_t i = 0; i < f.blocks.size() && ok; ++i) {
            if (f.blocks[i].gone || i == m1i) continue;
            const bool in_x{i > hi && i < m1i}, in_y{i > m1i && i < m2i};
            f.Targets(f.blocks[i], tg);
            for (const W t : tg) {
                const auto it{f.at.find(t)};
                if (it == f.at.end()) { ok = false; break; }
                const size_t ti{it->second};
                const bool to_x{ti > hi && ti < m1i}, to_y{ti > m1i && ti < m2i};
                if (in_x) {
                    if (ti == m1i) xend = f.blocks[i].label, ++xn;
                    else if (!to_x || t == xl) ok = false;
                } else if (in_y) {
                    if (ti == m2i) yend = f.blocks[i].label, ++yn;
                    else if (!to_y || t == yl) ok = false;
                } else if (i == hi) {
                    if (!(t == xl || ti == m1i)) ok = false;
                } else if (to_x || to_y || ti == m1i) {
                    ok = false;
                }
            }
        }
        if (!ok || xn != 1 || yn != 1 || !f.blocks[yi].phis.empty()) continue;
        std::unordered_map<W, W> x_val, skip_val, type_of;
        for (const Words& p : m1.phis) {
            if (p.size() != 7) { ok = false; break; }
            W xv, sv;
            if (p[4] == xend && p[6] == h.label) xv = p[3], sv = p[5];
            else if (p[6] == xend && p[4] == h.label) xv = p[5], sv = p[3];
            else { ok = false; break; }
            x_val[p[2]] = xv, skip_val[p[2]] = sv, type_of[p[2]] = p[1];
        }
        if (!ok) continue;
        std::unordered_set<W> after;
        const auto scan = [&](const Words& ins) {
            if (ins.empty()) return true;
            if (!IdPos(ins.data(), pos)) return false;
            for (const W p : pos)
                if (x_val.count(ins[p])) after.insert(ins[p]);
            return true;
        };
        for (size_t i = 0; i < f.blocks.size() && ok; ++i) {
            const Block& b{f.blocks[i]};
            if (b.gone || i == m1i) continue;
            if (i > m1i && i < m2i) {   // (dry run of the replacement in Y: every opcode known)
                for (const Words& ins : b.body) ok = ok && (ins.empty() || IdPos(ins.data(), pos));
                continue;
            }
            for (const Words& ins : b.body) ok = ok && scan(ins);
            ok = ok && scan(b.term);
            for (const Words& p : b.phis)
                for (size_t k = 3; k + 1 < p.size(); k += 2)
                    if (x_val.count(p[k]) && i != m2i) after.insert(p[k]);
        }
        // (M2's phis must name M1 and Y's end once each)
        for (const Words& p : f.blocks[m2i].phis)
            if (p.size() != 7 || !((p[4] == m1l && p[6] == yend) || (p[6] == m1l && p[4] == yend))) ok = false;
        if (!ok) continue;
        // ---- rewrite
        for (size_t i = m1i + 1; i < m2i; ++i) {
            Block& b{f.blocks[i]};
            if (b.gone) continue;
            Fn::ReplaceUses(b, x_val);
            for (Words& p : b.phis)
                for (size_t k = 3; k + 1 < p.size(); k += 2)
                    if (const auto it{x_val.find(p[k])}; it != x_val.end()) p[k] = it->second;
        }
        Block& m2{f.blocks[m2i]};
        for (Words& p : m2.phis)
            for (size_t k = 3; k + 1 < p.size(); k += 2) {
                if (p[k + 1] == m1l) {
                    p[k + 1] = h.label;
                    if (const auto it{skip_val.find(p[k])}; it != skip_val.end()) p[k] = it->second;
                } else if (const auto it{x_val.find(p[k])}; it != x_val.end()) {
                    p[k] = it->second;
                }
            }
        std::unordered_map<W, W> renamed;
        std::vector<W> sorted(after.begin(), after.end());
        std::sort(sorted.begin(), sorted.end());
        const size_t old_phis{m2.phis.size()};
        for (const W q : sorted) {
            const W id{(*f.bound)++};
            renamed[q] = id;
            m2.phis.push_back(Make(spv::Op::OpPhi, {type_of[q], id, skip_val[q], h.label, x_val[q], yend}));
        }
        if (!renamed.empty())
            for (size_t i = 0; i < f.blocks.size(); ++i) {
                Block& b{f.blocks[i]};
                if (b.gone || i == m1i || (i > hi && i < m2i)) continue;
                Fn::ReplaceUses(b, renamed);
                for (size_t pi = 0; pi < (i == m2i ? old_phis : b.phis.size()); ++pi)
                    for (size_t k = 3; k + 1 < b.phis[pi].size(); k += 2)
                        if (const auto it{renamed.find(b.phis[pi][k])}; it != renamed.end()) b.phis[pi][k] = it->second;
            }
        f.Retarget(f.blocks[f.at[xend]], m1l, yl);
        h.merge[1] = m2l;
        h.term[x_true ? 3 : 2] = m2l;
        m1.gone = true;
        for (const Words& p : m1.phis) f.dropped.insert(p[2]);
        for (const Words& ins : m1.body)
            if (ins.size() >= 3) f.dropped.insert(ins[2]);
        return true;
    }
    return false;
}

/// An instruction that must not exist in two copies: an implicit derivative is taken across the pixels of a quad AT one
/// instruction (and a call may hold one)
inline bool NoCopy(W op) {
    using spv::Op;
    switch (static_cast<Op>(op)) {
    case Op::OpImageSampleImplicitLod: case Op::OpImageSampleDrefImplicitLod: case Op::OpImageSampleProjImplicitLod:
    case Op::OpImageSampleProjDrefImplicitLod: case Op::OpImageQueryLod: case Op::OpFunctionCall: case Op::OpVariable: return true;
    default: return op >= static_cast<W>(Op::OpDPdx) && op <= static_cast<W>(Op::OpFwidthCoarse);
    }
}

/// The peel (mode bit 3, matfs3; on a loop the continue reshape left as `H ... E: v = i + 1; if (v >= n) -> N else {B CT}
/// N: k = phi(false from E, y from CT); branch k ? H : MG`, i = phi(0, v)): iteration 0 is copied in front of the loop
/// with H's phis read as their initial values, and every branch whose condition is then a known `i == 0` / `i != 0`
/// (or its OpLogicalNot) followed one way only, so the copy is the sun's straight path:
///   P -> [copy of iteration 0] N': if (k') {loop, its phis starting from the copy's values}  X: phi (copy, loop) per
///   value read after the loop; then what MG held.
/// Inside the loop i is never 0 again (i starts at 0, the back edge is only taken with i + 1 < n as signed numbers, so
/// i + 1 cannot wrap), so the same tests are folded the other way and the sun's blocks leave the loop.
/// Exact: the copy holds the instructions iteration 0 executed, in their order, with the operands iteration 0 read
/// (loads, the loop guard's store included); the loop holds the instructions of iterations 1.. unchanged. Only
/// branches on the loop index are decided, both ways by proof. Refused: an implicit-derivative operation, a call or a
/// variable in the copied blocks, an inner loop, a second exit, anything else that does not match.
inline bool PeelOne(Fn& f, std::unordered_set<W>& tried, unsigned mode = 0) {
    using spv::Op;
    std::vector<W> tg, pos;
    for (size_t hi = 0; hi < f.blocks.size(); ++hi) {
        if (f.blocks[hi].gone || !f.Loop(f.blocks[hi]) || !tried.insert(f.blocks[hi].label).second) continue;
        const W hl{f.blocks[hi].label}, mgl{f.blocks[hi].merge[1]};
        if (!f.at.count(mgl) || !f.Jump(f.blocks[hi]) || !f.const_false || !f.const_true) continue;
        const size_t mgi{f.at[mgl]};
        if (mgi <= hi || !f.blocks[mgi].phis.empty() || f.blocks[mgi].gone) continue;
        // ---- the loop's blocks R: one way in (P -> H), one back edge (N -> H), one way out (N -> MG), no inner loop
        bool ok{true};
        std::unordered_set<W> in_r{hl};
        {
            std::vector<size_t> stack{hi};
            while (!stack.empty() && ok) {
                const size_t i{stack.back()};
                stack.pop_back();
                f.Targets(f.blocks[i], tg);
                for (const W t : tg) {
                    if (t == mgl) continue;
                    const auto it{f.at.find(t)};
                    if (it == f.at.end() || f.blocks[it->second].gone || it->second < hi || it->second >= mgi) { ok = false; break; }
                    if (in_r.insert(t).second) {
                        if (f.Loop(f.blocks[it->second])) ok = false;
                        stack.push_back(it->second);
                    }
                }
            }
        }
        W pl{}, nl{};
        int np{0}, nn{0}, nmg{0};
        std::unordered_map<W, std::vector<W>> preds;
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            const bool inr{in_r.count(b.label) != 0};
            f.Targets(b, tg);
            if (tg.size() == 2 && tg[0] == tg[1] && inr) ok = false;
            for (const W t : tg) {
                if (inr) preds[t].push_back(b.label);
                if (t == hl) {
                    if (inr) nl = b.label, ++nn;
                    else pl = b.label, ++np;
                } else if (!inr && in_r.count(t)) {
                    ok = false;
                }
                if (t == mgl) { ++nmg; if (b.label != nl && !inr) ok = false; }
            }
        }
        if (!ok || np != 1 || nn != 1 || nmg != 1 || !f.at.count(pl) || f.at[pl] >= hi) continue;
        const size_t ni{f.at[nl]};
        {
            const Block& nb{f.blocks[ni]};
            if (!nb.merge.empty() || !f.Cond(nb) || nb.term[2] != hl || nb.term[3] != mgl) continue;
        }
        // ---- what R defines
        std::unordered_map<W, const Words*> def;
        std::unordered_map<W, W> def_in;
        for (const W l : in_r) {
            const Block& b{f.blocks[f.at[l]]};
            for (const Words& ph : b.phis) def[ph[2]] = &ph, def_in[ph[2]] = l;
            for (const Words& ins : b.body)
                if (HasResult(OpOf(ins)) && ins.size() >= 3) def[ins[2]] = &ins, def_in[ins[2]] = l;
        }
        // ---- the index: i = phi(0 from P, v from N), v = i + 1 in E, E: `branch (v >= n) ? N : ...`, N's k false from E,
        // and every other way into N comes down from E's other edge
        W iv{};
        for (const Words& ph : f.blocks[hi].phis) {
            if (ph.size() != 7) { ok = false; break; }
            const bool p_first{ph[4] == pl};
            if (!((p_first && ph[6] == nl) || (ph[4] == nl && ph[6] == pl))) { ok = false; break; }
            const W init{p_first ? ph[3] : ph[5]}, back{p_first ? ph[5] : ph[3]};
            const auto c0{f.int_const.find(init)};
            const auto d{def.find(back)};
            if (iv || c0 == f.int_const.end() || c0->second != 0 || d == def.end()) continue;
            const Words& add{*d->second};
            if (OpOf(add) != static_cast<W>(Op::OpIAdd) || add.size() != 5) continue;
            const W other{add[3] == ph[2] ? add[4] : add[4] == ph[2] ? add[3] : 0};
            const auto c1{f.int_const.find(other)};
            if (!other || c1 == f.int_const.end() || c1->second != 1) continue;
            const W elab{def_in[back]};
            const Block& eb{f.blocks[f.at[elab]]};
            if (!f.Cond(eb) || eb.term[2] != nl || eb.term[3] == nl) continue;
            const auto x{def.find(eb.term[1])};
            if (x == def.end() || def_in[eb.term[1]] != elab || OpOf(*x->second) != static_cast<W>(Op::OpSGreaterThanEqual) ||
                x->second->size() != 5 || (*x->second)[3] != back) continue;
            const Block& nb{f.blocks[ni]};
            bool k_ok{false};
            for (const Words& kp : nb.phis)
                if (kp[2] == nb.term[1])
                    for (size_t k = 3; k + 1 < kp.size(); k += 2)
                        if (kp[k + 1] == elab && kp[k] == f.const_false) k_ok = true;
            for (const W q0 : preds[nl]) {
                W q{q0};
                int steps{0};
                while (q != elab && steps++ < 8 && preds[q].size() == 1) q = preds[q][0];
                if (q != elab) k_ok = false;
            }
            if (k_ok) iv = ph[2];
        }
        if (!ok || !iv) continue;
        // ---- inside the loop: i != 0
        const auto loop_truth = [&](auto&& self, W id, int depth, bool& out) -> bool {
            if (id == f.const_true || id == f.const_false) { out = id == f.const_true; return true; }
            const auto d{def.find(id)};
            if (d == def.end() || depth > 8) return false;
            const Words& ins{*d->second};
            const W op{OpOf(ins)};
            if ((op == static_cast<W>(Op::OpINotEqual) || op == static_cast<W>(Op::OpIEqual)) && ins.size() == 5) {
                const W other{ins[3] == iv ? ins[4] : ins[4] == iv ? ins[3] : 0};
                const auto c{f.int_const.find(other)};
                if (!other || c == f.int_const.end() || c->second != 0) return false;
                out = op == static_cast<W>(Op::OpINotEqual);
                return true;
            }
            if (op == static_cast<W>(Op::OpLogicalNot) && ins.size() == 4 && self(self, ins[3], depth + 1, out)) { out = !out; return true; }
            return false;
        };
        std::unordered_map<W, W> fold;   // block of R -> the one target it keeps
        for (const W l : in_r) {
            const Block& b{f.blocks[f.at[l]]};
            bool t;
            if (l != nl && l != hl && f.Cond(b) && (b.merge.empty() || f.Sel(b)) && loop_truth(loop_truth, b.term[1], 0, t)) fold[l] = t ? b.term[2] : b.term[3];
        }
        if (fold.empty()) continue;
        // what stays: reachable from H with the folds applied, plus the declared merge blocks of what stays
        std::unordered_set<W> stay{hl};
        {
            std::vector<W> stack{hl};
            const auto visit = [&](W t) { if (t != mgl && stay.insert(t).second) stack.push_back(t); };
            while (!stack.empty()) {
                const W l{stack.back()};
                stack.pop_back();
                const Block& b{f.blocks[f.at[l]]};
                if (const auto it{fold.find(l)}; it != fold.end()) { visit(it->second); continue; }
                f.Targets(b, tg);
                for (const W t : tg) visit(t);
                if (f.Sel(b) && in_r.count(b.merge[1])) visit(b.merge[1]);
            }
        }
        const auto edge_stays = [&](W p, W to) {
            if (!stay.count(p)) return false;
            if (const auto it{fold.find(p)}; it != fold.end()) return it->second == to;
            return true;
        };
        for (const W l : stay) {
            const Block& b{f.blocks[f.at[l]]};
            if (l == hl) continue;
            for (const Words& ph : b.phis) {
                int left{0};
                for (size_t k = 3; k + 1 < ph.size(); k += 2) left += edge_stays(ph[k + 1], l);
                if (!left) ok = false;
            }
        }
        if (!ok || !stay.count(nl)) continue;
        // ---- the copy of iteration 0
        const W bound0{*f.bound};
        const W xl{(*f.bound)++}, sl{(*f.bound)++};
        std::unordered_map<W, W> map, lab;
        std::unordered_map<W, bool> known;
        std::vector<std::pair<W, W>> copied;
        std::unordered_set<std::uint64_t> taken;
        std::unordered_set<W> reach{hl}, need;
        std::vector<Block> made;
        const auto L = [&](W l) {
            const auto [it, fresh]{lab.emplace(l, 0)};
            if (fresh) it->second = (*f.bound)++;
            return it->second;
        };
        const auto sub = [&](W v) {
            const auto it{map.find(v)};
            return it == map.end() ? v : it->second;
        };
        const auto truth = [&](W id, bool& out) {
            if (id == f.const_true || id == f.const_false) { out = id == f.const_true; return true; }
            const auto it{known.find(id)};
            if (it == known.end()) return false;
            out = it->second;
            return true;
        };
        int folds{0};
        size_t made_ins{0};
        for (size_t i = hi; i < mgi && ok; ++i) {
            const Block& b{f.blocks[i]};
            if (b.gone || !reach.count(b.label)) continue;
            const auto mark = [&](W t) {
                if (!in_r.count(t) || f.at[t] <= i) { ok = false; return; }
                reach.insert(t), taken.insert((static_cast<std::uint64_t>(b.label) << 32) | t);
            };
            Block c;
            c.label = L(b.label);
            for (const Words& ph : b.phis) {
                Words p2{0, ph[1], 0};
                for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                    if (i == hi ? ph[k + 1] != pl : !taken.count((static_cast<std::uint64_t>(ph[k + 1]) << 32) | b.label)) continue;
                    p2.push_back(sub(ph[k])), p2.push_back(i == hi ? pl : L(ph[k + 1]));
                }
                if (p2.size() == 3) { ok = false; break; }
                if (p2.size() == 5) { map[ph[2]] = p2[3]; continue; }
                p2[2] = (*f.bound)++, p2[0] = (static_cast<W>(p2.size()) << 16) | static_cast<W>(Op::OpPhi);
                map[ph[2]] = p2[2];
                c.phis.push_back(std::move(p2));
            }
            for (const Words& ins : b.body) {
                const W op{OpOf(ins)};
                if (NoCopy(op) || !IdPos(ins.data(), pos)) { ok = false; break; }
                Words cl{ins};
                for (const W at : pos) cl[at] = sub(cl[at]);
                if (HasResult(op)) {
                    if (cl.size() < 3) { ok = false; break; }
                    const W id{(*f.bound)++};
                    copied.emplace_back(cl[2], id);
                    map[cl[2]] = id, cl[2] = id;
                    bool t;
                    if ((op == static_cast<W>(Op::OpINotEqual) || op == static_cast<W>(Op::OpIEqual)) && cl.size() == 5) {
                        const auto x{f.int_const.find(cl[3])}, y{f.int_const.find(cl[4])};
                        if (x != f.int_const.end() && y != f.int_const.end()) known[id] = (x->second == y->second) == (op == static_cast<W>(Op::OpIEqual));
                    } else if (op == static_cast<W>(Op::OpLogicalNot) && cl.size() == 4 && truth(cl[3], t)) {
                        known[id] = !t;
                    }
                }
                c.body.push_back(std::move(cl));
                ++made_ins;
            }
            if (!ok) break;
            if (b.label == nl) {
                c.merge = Make(Op::OpSelectionMerge, {xl, 0});
                c.term = Make(Op::OpBranchConditional, {sub(b.term[1]), hl, sl});
            } else if (f.Cond(b)) {
                const W cc{sub(b.term[1])};
                bool t;
                if (truth(cc, t) && (b.merge.empty() || f.Sel(b))) {
                    const W to{t ? b.term[2] : b.term[3]};
                    mark(to), ++folds;
                    if (ok) c.term = Make(Op::OpBranch, {L(to)});
                } else {
                    if (!b.merge.empty()) {
                        if (!f.Sel(b) || !in_r.count(b.merge[1])) { ok = false; break; }
                        need.insert(b.merge[1]);
                        c.merge = Make(Op::OpSelectionMerge, {L(b.merge[1]), b.merge[2]});
                    }
                    mark(b.term[2]), mark(b.term[3]);
                    if (ok) c.term = Make(Op::OpBranchConditional, {cc, L(b.term[2]), L(b.term[3])});
                }
            } else if (f.Jump(b) && b.merge.empty()) {
                mark(b.term[1]);
                if (ok) c.term = Make(Op::OpBranch, {L(b.term[1])});
            } else if (OpOf(b.term) == static_cast<W>(Op::OpUnreachable) && b.merge.empty()) {
                c.term = b.term;
            } else if (i == hi && f.Jump(b)) {   // (H itself: its loop declaration stays with the loop)
                mark(b.term[1]);
                if (ok) c.term = Make(Op::OpBranch, {L(b.term[1])});
            } else {
                ok = false;
            }
            made.push_back(std::move(c));
        }
        for (const W l : need) {
            if (!ok || reach.count(l)) continue;
            const Block& b{f.blocks[f.at[l]]};
            if (!b.phis.empty() || !b.body.empty() || OpOf(b.term) != static_cast<W>(Op::OpUnreachable)) { ok = false; break; }
            Block c;
            c.label = L(l), c.term = b.term;
            made.push_back(std::move(c));
        }
        // (the copy must be iteration 0's own path, not the whole loop body: at least one decided branch, and no bigger
        // than a sun iteration can be)
        if (ok && (!reach.count(nl) || !folds || made_ins > 2048)) ok = false;
        // ---- values of the loop read after it: each needs its copy
        std::vector<W> escaped;
        std::unordered_set<W> esc_set;
        const auto note = [&](W id) {
            if (!def.count(id)) return;
            if (!map.count(id)) ok = false;
            else if (esc_set.insert(id).second) escaped.push_back(id);
        };
        for (size_t i = 0; i < f.blocks.size() && ok; ++i) {
            const Block& b{f.blocks[i]};
            if (b.gone || in_r.count(b.label)) continue;
            const auto scan = [&](const Words& ins) {
                if (ins.empty() || OpOf(ins) == static_cast<W>(Op::OpVariable)) return;
                if (!IdPos(ins.data(), pos)) { ok = false; return; }
                for (const W p : pos) note(ins[p]);
            };
            for (const Words& ins : b.body) scan(ins);
            scan(b.term);
            for (const Words& ph : b.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2) note(ph[k]);
        }
        // (a value the loop's phis take on the back edge must have its copy too: it dominates N, so it has one)
        for (const Words& ph : f.blocks[hi].phis) {
            const W back{ph[4] == pl ? ph[5] : ph[3]};
            if (def.count(back) && !map.count(back)) ok = false;
        }
        if (!ok) { *f.bound = bound0; continue; }
        // ---- rewrite. X: the phis, then what MG held
        std::unordered_map<W, W> renamed;
        Block xb;
        xb.label = xl;
        const W n_copy{L(nl)};
        const W phl{(mode & 2048U) ? (*f.bound)++ : n_copy};
        for (const W q : escaped) {
            const W id{(*f.bound)++};
            renamed[q] = id;
            xb.phis.push_back(Make(Op::OpPhi, {(*def[q])[1], id, map[q], sl, q, mgl}));
        }
        {
            // (the skip edge has a block of its own, S: spirv_to_nir writes a phi's operand at the end of the predecessor
            // block, and written in N' it would sit in front of the loop too: the loop's `OpUnreachable` path, which NIR
            // lowers to a flagged break, then keeps every copy alive across the loop to select it back: +7 VGPRs measured)
            Block sb;
            sb.label = sl, sb.term = Make(Op::OpBranch, {xl});
            made.push_back(std::move(sb));
        }
        if (mode & 2048U) {
            for (Block& mc : made) {
                if (mc.label == n_copy && f.Cond(mc)) {
                    mc.term[2] = phl;
                    break;
                }
            }
            Block phb;
            phb.label = phl;
            phb.term = Make(Op::OpBranch, {hl});
            made.push_back(std::move(phb));
        }
        {
            Block& mg{f.blocks[mgi]};
            xb.body = std::move(mg.body), xb.merge = std::move(mg.merge), xb.term = std::move(mg.term);
            mg.body.clear(), mg.merge.clear();
            mg.term = Make(Op::OpBranch, {xl});
        }
        for (size_t i = 0; i < f.blocks.size(); ++i) {
            Block& b{f.blocks[i]};
            if (b.gone || in_r.count(b.label) || i == mgi) continue;
            Fn::ReplaceUses(b, renamed);
            for (Words& ph : b.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2)
                    if (const auto it{renamed.find(ph[k])}; it != renamed.end()) ph[k] = it->second;
            Fn::RenamePred(b, mgl, xl);
        }
        Fn::ReplaceUses(xb, renamed);
        // the loop starts from the copy's values
        for (Words& ph : f.blocks[hi].phis) {
            const bool p_first{ph[4] == pl};
            ph[p_first ? 3 : 5] = sub(ph[p_first ? 5 : 3]);
            ph[p_first ? 4 : 6] = phl;
        }
        f.Retarget(f.blocks[f.at[pl]], hl, L(hl));
        // the loop without iteration 0's own blocks
        for (const W l : in_r) {
            Block& b{f.blocks[f.at[l]]};
            if (!stay.count(l)) {
                b.gone = true;
                for (const Words& ph : b.phis) f.dropped.insert(ph[2]);
                for (const Words& ins : b.body)
                    if (HasResult(OpOf(ins)) && ins.size() >= 3) f.dropped.insert(ins[2]);
                continue;
            }
            if (l != hl)
                for (Words& ph : b.phis) {
                    Words p2(ph.begin(), ph.begin() + 3);
                    for (size_t k = 3; k + 1 < ph.size(); k += 2)
                        if (edge_stays(ph[k + 1], l)) p2.push_back(ph[k]), p2.push_back(ph[k + 1]);
                    p2[0] = (static_cast<W>(p2.size()) << 16) | static_cast<W>(Op::OpPhi);
                    ph = std::move(p2);
                }
            if (const auto it{fold.find(l)}; it != fold.end()) {
                b.merge.clear();
                b.term = Make(Op::OpBranch, {it->second});
            }
        }
        // an OpSelect on the same proven condition is the operand it always picks (the copy's ones are constant
        // expressions already); layout order, so a select of a select resolves
        {
            std::unordered_map<W, W> picked;
            for (size_t i = hi; i < mgi; ++i) {
                Block& b{f.blocks[i]};
                if (b.gone || !in_r.count(b.label)) continue;
                for (const Words& ins : b.body) {
                    bool t;
                    if (OpOf(ins) == static_cast<W>(Op::OpSelect) && ins.size() == 6 && loop_truth(loop_truth, ins[3], 0, t)) {
                        const W v{t ? ins[4] : ins[5]};
                        const auto it{picked.find(v)};
                        picked[ins[2]] = it == picked.end() ? v : it->second;
                        f.dropped.insert(ins[2]);
                    }
                }
            }
            if (!picked.empty()) {
                // (`def` points into these bodies: nothing is erased before every condition has been read)
                for (const W l : in_r) {
                    Block& b{f.blocks[f.at[l]]};
                    std::erase_if(b.body, [&](const Words& ins) { return HasResult(OpOf(ins)) && ins.size() >= 3 && picked.count(ins[2]) != 0; });
                }
                const auto in_phis = [&](Block& b) {
                    for (Words& ph : b.phis)
                        for (size_t k = 3; k + 1 < ph.size(); k += 2)
                            if (const auto it{picked.find(ph[k])}; it != picked.end()) ph[k] = it->second;
                };
                for (const W l : in_r) {
                    Block& b{f.blocks[f.at[l]]};
                    if (b.gone) continue;
                    Fn::ReplaceUses(b, picked);
                    in_phis(b);
                }
                in_phis(xb);
            }
        }
        for (const auto& [from, to] : copied) {
            f.copies[from].push_back(to);
            if (f.nonuniform_ids.count(from)) f.nonuniform_ids.insert(to);
        }
        f.blocks.insert(f.blocks.begin() + static_cast<std::ptrdiff_t>(mgi) + 1, std::move(xb));
        f.blocks.insert(f.blocks.begin() + static_cast<std::ptrdiff_t>(hi), std::make_move_iterator(made.begin()), std::make_move_iterator(made.end()));
        f.at.clear();
        for (size_t i = 0; i < f.blocks.size(); ++i) f.at[f.blocks[i].label] = i;
        return true;
    }
    return false;
}

/// The dead edge (mode bit 4, matfs3): `B: if (c) {U} ...` where U is an empty block that ends in OpUnreachable (the
/// "no case matched" exit of a guest jump table) becomes a plain branch to B's other target, and U goes.
/// A path that is defined runs exactly what it ran. A path into U has no defined behaviour in SPIR-V (today NIR turns
/// it into a flagged break out of the loop that skips the rest of the stage, and pays for it on every iteration: a
/// second copy of each result register kept for that break). That path is NOT kept: this is a refinement, not an
/// identity, and it has a value of its own for that reason.
inline bool DeadEdgeOne(Fn& f) {
    using spv::Op;
    std::vector<W> tg;
    for (Block& b : f.blocks) {
        if (b.gone || !f.Sel(b) || !f.Cond(b) || b.term[2] == b.term[3]) continue;
        for (const size_t side : {size_t{2}, size_t{3}}) {
            const W ul{b.term[side]}, other{b.term[5 - side]};
            const auto it{f.at.find(ul)};
            if (it == f.at.end() || ul == b.merge[1] || f.loop_special.count(ul)) continue;
            Block& u{f.blocks[it->second]};
            if (u.gone || !u.phis.empty() || !u.body.empty() || !u.merge.empty() || OpOf(u.term) != static_cast<W>(Op::OpUnreachable)) continue;
            int preds{0}, declared{0};
            for (const Block& q : f.blocks) {
                if (q.gone) continue;
                f.Targets(q, tg);
                for (const W t : tg) preds += t == ul;
                if (!q.merge.empty() && (q.merge[1] == ul || (f.Loop(q) && q.merge[2] == ul))) ++declared;
            }
            if (preds != 1 || declared) continue;
            // (B's merge declaration: kept as a header only if its merge block is not where it now simply goes)
            if (other != b.merge[1]) continue;
            b.merge.clear();
            b.term = Make(Op::OpBranch, {other});
            u.gone = true;
            return true;
        }
    }
    return false;
}

/// Predecessors and Cooper-Harvey-Kennedy immediate dominators with edge implication queries.
struct DomCtx {
    std::unordered_map<W, std::vector<W>> preds;
    std::unordered_map<W, const Words*> logic;
    std::vector<W> rpo;
    std::unordered_map<W, int> num;
    std::vector<int> idom;

    bool Build(const Fn& f) {
        using spv::Op;
        preds.clear();
        logic.clear();
        rpo.clear();
        num.clear();
        idom.clear();
        std::vector<W> tg;
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            f.Targets(b, tg);
            for (const W t : tg) preds[t].push_back(b.label);
            for (const Words& ins : b.body) {
                const W op{OpOf(ins)};
                if ((op == static_cast<W>(Op::OpLogicalNot) && ins.size() == 4) ||
                    ((op == static_cast<W>(Op::OpLogicalOr) || op == static_cast<W>(Op::OpLogicalAnd)) && ins.size() == 5)) {
                    logic[ins[2]] = &ins;
                }
            }
        }
        size_t first{0};
        while (first < f.blocks.size() && f.blocks[first].gone) ++first;
        if (first == f.blocks.size()) return false;
        std::vector<std::pair<W, size_t>> stack;
        std::unordered_set<W> seen;
        std::vector<W> post;
        stack.emplace_back(f.blocks[first].label, 0);
        seen.insert(f.blocks[first].label);
        while (!stack.empty()) {
            const W l{stack.back().first};
            f.Targets(f.blocks[f.at.at(l)], tg);
            if (stack.back().second < tg.size()) {
                const W t{tg[stack.back().second++]};
                const auto tit{f.at.find(t)};
                if (tit != f.at.end() && !f.blocks[tit->second].gone && seen.insert(t).second) {
                    stack.emplace_back(t, 0);
                }
            } else {
                post.push_back(l);
                stack.pop_back();
            }
        }
        rpo.assign(post.rbegin(), post.rend());
        for (size_t i = 0; i < rpo.size(); ++i) num[rpo[i]] = static_cast<int>(i);
        idom.assign(rpo.size(), -1);
        if (!rpo.empty()) idom[0] = 0;
        for (bool again = true; again;) {
            again = false;
            for (size_t i = 1; i < rpo.size(); ++i) {
                int best{-1};
                for (const W q : preds[rpo[i]]) {
                    const auto qn{num.find(q)};
                    if (qn == num.end() || idom[qn->second] < 0) continue;
                    int a{qn->second}, c{best};
                    if (c < 0) { best = a; continue; }
                    while (a != c) {
                        while (a > c) a = idom[a];
                        while (c > a) c = idom[c];
                    }
                    best = a;
                }
                if (best >= 0 && idom[i] != best) idom[i] = best, again = true;
            }
        }
        return true;
    }

    bool Dominates(W a, W b) const {
        if (a == b) return true;
        const auto an{num.find(a)}, bn{num.find(b)};
        if (an == num.end() || bn == num.end()) return false;
        int x{bn->second};
        const int target{an->second};
        while (x > target && idom[x] >= 0 && idom[x] != x) x = idom[x];
        return x == target;
    }

    bool Derive(W id, bool truth, W v, int depth, bool& out) const {
        using spv::Op;
        if (id == v) { out = truth; return true; }
        const auto d{logic.find(id)};
        if (d == logic.end() || depth > 16) return false;
        const Words& ins{*d->second};
        const W op{OpOf(ins)};
        if (op == static_cast<W>(Op::OpLogicalNot)) return Derive(ins[3], !truth, v, depth + 1, out);
        if ((op == static_cast<W>(Op::OpLogicalOr) && !truth) || (op == static_cast<W>(Op::OpLogicalAnd) && truth))
            return Derive(ins[3], truth, v, depth + 1, out) || Derive(ins[4], truth, v, depth + 1, out);
        return false;
    }

    bool Implied(const Fn& f, W v, W p, W to, bool& out, bool unwrap_query_not = false) const {
        bool flip{false};
        if (unwrap_query_not) {
            for (int neg = 0; neg < 16; ++neg) {
                const auto lit{logic.find(v)};
                if (lit != logic.end() && OpOf(*lit->second) == static_cast<W>(spv::Op::OpLogicalNot)) {
                    v = (*lit->second)[3];
                    flip = !flip;
                } else {
                    break;
                }
            }
        }
        for (int steps = 0; steps < 128; ++steps) {
            const auto it{f.at.find(p)};
            if (it == f.at.end()) return false;
            const Block& b{f.blocks[it->second]};
            if (to && f.Cond(b) && b.term[2] != b.term[3] && Derive(b.term[1], to == b.term[2], v, 0, out)) {
                if (flip) out = !out;
                return true;
            }
            const auto pn{num.find(p)};
            if (pn == num.end() || pn->second == 0 || idom[pn->second] < 0) return false;
            const W d{rpo[idom[pn->second]]};
            const auto pp{preds.find(p)};
            to = pp != preds.end() && pp->second.size() == 1 && pp->second[0] == d ? p : 0;
            p = d;
        }
        return false;
    }
};

inline int FlagsRun(Fn& f, unsigned mode = 0) {
    if (!f.bool_type || !f.const_true || !f.const_false) return 0;
    const bool unwrap_not{(mode & 1024U) != 0};
    const auto is_const = [&](W v) { return v == f.const_true || v == f.const_false; };
    int removed{0};
    DomCtx dom;
    for (int round = 0; round < 64; ++round) {
        if (!dom.Build(f)) return removed;
        bool changed{false};
        for (Block& b : f.blocks) {
            if (b.gone) continue;
            for (Words& ph : b.phis) {
                if (ph[1] != f.bool_type) continue;
                for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                    bool t;
                    if (!is_const(ph[k]) && ph[k] != ph[2] && dom.Implied(f, ph[k], ph[k + 1], b.label, t, unwrap_not))
                        ph[k] = t ? f.const_true : f.const_false, changed = true;
                }
            }
        }
        std::unordered_map<W, W> is;   // phi -> the constant it holds
        for (const W c : {f.const_false, f.const_true}) {
            std::unordered_set<W> set;
            for (const Block& b : f.blocks)
                if (!b.gone)
                    for (const Words& ph : b.phis)
                        if (ph[1] == f.bool_type && !is.count(ph[2])) set.insert(ph[2]);
            for (bool again = true; again;) {
                again = false;
                for (const Block& b : f.blocks) {
                    if (b.gone) continue;
                    for (const Words& ph : b.phis) {
                        if (!set.count(ph[2])) continue;
                        for (size_t k = 3; k + 1 < ph.size(); k += 2)
                            if (ph[k] != c && !set.count(ph[k])) { set.erase(ph[2]), again = true; break; }
                    }
                }
            }
            for (const W id : set) is[id] = c;
        }
        if (!is.empty()) {
            changed = true;
            for (Block& b : f.blocks) {
                if (b.gone) continue;
                std::vector<Words> kept;
                for (Words& ph : b.phis) {
                    if (is.count(ph[2])) { f.dropped.insert(ph[2]), ++removed; continue; }
                    for (size_t k = 3; k + 1 < ph.size(); k += 2)
                        if (const auto it{is.find(ph[k])}; it != is.end()) ph[k] = it->second;
                    kept.push_back(std::move(ph));
                }
                b.phis = std::move(kept);
                Fn::ReplaceUses(b, is);
            }
        }
        if (!changed) break;
    }
    return removed;
}

/// (w81, MAIN-V4-3) Every DupOne / PeelOne copy takes its original's decorations at write-back; mirror that in the
/// decoration sets the folds and the CSE consult, so a copy of a NoContraction / RelaxedPrecision / otherwise
/// decorated instruction is treated exactly like its original.
inline void PropagateCopyDecorations(Fn& f) {
    const auto propagate = [&](std::unordered_set<W>& set) {
        std::vector<W> work(set.begin(), set.end());
        while (!work.empty()) {
            const W id{work.back()};
            work.pop_back();
            if (const auto it{f.copies.find(id)}; it != f.copies.end())
                for (const W c : it->second)
                    if (set.insert(c).second) work.push_back(c);
        }
    };
    propagate(f.no_contraction);
    propagate(f.relaxed_precision);
    propagate(f.other_decorated);
}

/// Replace single-block constant selection triangles (mode bit 8), post-Dup constant-0 Exp2/FMul chains,
/// and (mode bit 10) path-sensitive OpSelect use-specialization + dominance-safe trivial OpPhi collapse.
/// (w81, MAIN-V4-3, mode bit 14 = 16384) also: OpBitcast-of-constant tracing in the f32 evaluator, OpSelect(c, x, x)
/// -> x, FMul(x, 1.0) -> x, FAdd(x >= +0 finite, +0.0) -> x, Fma(+0.0, b finite >= 0, c finite >= 0) -> c and
/// FMul(c1, c2) -> an existing constant of the exactly rounded product (normal or zero operands and product only).
/// Never on a NoContraction or otherwise decorated result.
inline int FoldConstBranchesRun(Fn& f, unsigned mode = 0) {
    using spv::Op;
    const bool fold_256{(mode & 256U) != 0};
    const bool unwrap_not{(mode & 1024U) != 0};
    const bool alu_v4{(mode & 16384U) != 0};
    if (alu_v4 || fold_256) PropagateCopyDecorations(f);
    int total_folded{0};
    DomCtx dom;
    std::vector<W> pos;
    for (int round = 0; round < 32; ++round) {
        if (!dom.Build(f)) break;
        std::unordered_map<W, const Words*> defs;
        std::unordered_map<W, W> def_blk;
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            for (const Words& ph : b.phis)
                if (ph.size() >= 3) defs[ph[2]] = &ph, def_blk[ph[2]] = b.label;
            for (const Words& ins : b.body)
                if (HasResult(OpOf(ins)) && ins.size() >= 3) defs[ins[2]] = &ins, def_blk[ins[2]] = b.label;
        }
        bool round_changed{false};
        if (unwrap_not) {
            const auto resolve_select_at = [&](W id, W blk, W to) -> W {
                const auto dit{defs.find(id)};
                if (dit == defs.end() || OpOf(*dit->second) != static_cast<W>(Op::OpSelect) ||
                    dit->second->size() != 6) {
                    return 0;
                }
                const Words& sel{*dit->second};
                const W cond{sel[3]};
                bool truth{false};
                if (cond == f.const_true) truth = true;
                else if (cond == f.const_false) truth = false;
                else if (!dom.Implied(f, cond, blk, to, truth, true)) return 0;
                return truth ? sel[4] : sel[5];
            };
            for (Block& b : f.blocks) {
                if (b.gone) continue;
                for (Words& ph : b.phis) {
                    for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                        if (const W rep{resolve_select_at(ph[k], ph[k + 1], b.label)}) {
                            ph[k] = rep;
                            round_changed = true;
                        }
                    }
                }
                for (Words& ins : b.body) {
                    if (ins.empty() || !IdPos(ins.data(), pos)) continue;
                    for (const W p : pos) {
                        if (const W rep{resolve_select_at(ins[p], b.label, 0)}) {
                            ins[p] = rep;
                            round_changed = true;
                        }
                    }
                }
                if (!b.term.empty() && IdPos(b.term.data(), pos)) {
                    for (const W p : pos) {
                        if (const W rep{resolve_select_at(b.term[p], b.label, 0)}) {
                            b.term[p] = rep;
                            round_changed = true;
                        }
                    }
                }
            }
            // Dominance-safe trivial/self-loop OpPhi collapse exposed by OpSelect specialization
            std::unordered_map<W, W> phi_repl;
            for (Block& b : f.blocks) {
                if (b.gone || b.phis.empty()) continue;
                bool blk_collapsed{false};
                for (const Words& ph : b.phis) {
                    if (ph.size() < 5) continue;
                    W uniq{0};
                    bool same{true};
                    for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                        if (ph[k] == ph[2]) continue;
                        if (!uniq) uniq = ph[k];
                        else if (uniq != ph[k]) { same = false; break; }
                    }
                    bool dom_ok{false};
                    if (same && uniq && uniq != ph[2]) {
                        const auto db{def_blk.find(uniq)};
                        dom_ok = (db == def_blk.end()) || (db->second != b.label && dom.Dominates(db->second, b.label));
                    }
                    if (dom_ok) {
                        phi_repl[ph[2]] = uniq;
                        f.dropped.insert(ph[2]);
                        blk_collapsed = true;
                        round_changed = true;
                    }
                }
                if (blk_collapsed) {
                    std::erase_if(b.phis, [&](const Words& ph) {
                        return ph.size() >= 3 && phi_repl.count(ph[2]) != 0;
                    });
                }
            }
            if (!phi_repl.empty()) {
                for (auto& [k, v] : phi_repl) {
                    W cur{v};
                    for (int h = 0; h < 32; ++h) {
                        const auto it{phi_repl.find(cur)};
                        if (it == phi_repl.end() || it->second == cur) break;
                        cur = it->second;
                    }
                    v = cur;
                }
                for (Block& b : f.blocks) {
                    if (b.gone) continue;
                    Fn::ReplaceUses(b, phi_repl);
                    for (Words& ph : b.phis)
                        for (size_t k = 3; k + 1 < ph.size(); k += 2)
                            if (const auto it{phi_repl.find(ph[k])}; it != phi_repl.end()) ph[k] = it->second;
                }
            }
            if (round_changed) {
                ++total_folded;
                continue;
            }
        }
        auto eval_u32 = [&](auto&& self, W id, W at_blk, int depth, W& out) -> bool {
            if (depth > 16) return false;
            if (const auto it{f.int_const.find(id)}; it != f.int_const.end()) { out = it->second; return true; }
            const auto dit{defs.find(id)};
            if (dit == defs.end() || OpOf(*dit->second) == static_cast<W>(Op::OpPhi)) return false;
            const Words& ins{*dit->second};
            const Op op{static_cast<Op>(OpOf(ins))};
            if (op == Op::OpSelect && ins.size() == 6) {
                bool t{false};
                if (ins[3] == f.const_true) t = true;
                else if (ins[3] == f.const_false) t = false;
                else if (!dom.Implied(f, ins[3], at_blk, 0, t, unwrap_not)) return false;
                return self(self, t ? ins[4] : ins[5], at_blk, depth + 1, out);
            }
            if ((op == Op::OpBitwiseAnd || op == Op::OpBitwiseOr || op == Op::OpBitwiseXor ||
                 op == Op::OpShiftRightLogical || op == Op::OpShiftLeftLogical) && ins.size() == 5) {
                W a{0}, b{0};
                if (!self(self, ins[3], at_blk, depth + 1, a) || !self(self, ins[4], at_blk, depth + 1, b)) return false;
                switch (op) {
                case Op::OpBitwiseAnd: out = a & b; return true;
                case Op::OpBitwiseOr: out = a | b; return true;
                case Op::OpBitwiseXor: out = a ^ b; return true;
                case Op::OpShiftRightLogical: out = (b < 32u) ? (a >> b) : 0u; return true;
                case Op::OpShiftLeftLogical: out = (b < 32u) ? (a << b) : 0u; return true;
                default: return false;
                }
            }
            return false;
        };
        auto eval_bool = [&](auto&& self, W id, W at_blk, int depth, bool& out) -> bool {
            if (depth > 16) return false;
            if (id == f.const_true) { out = true; return true; }
            if (id == f.const_false) { out = false; return true; }
            if (dom.Implied(f, id, at_blk, 0, out, unwrap_not)) return true;
            const auto dit{defs.find(id)};
            if (dit == defs.end() || OpOf(*dit->second) == static_cast<W>(Op::OpPhi)) return false;
            const Words& ins{*dit->second};
            const Op op{static_cast<Op>(OpOf(ins))};
            if (op == Op::OpLogicalNot && ins.size() == 4) {
                if (!self(self, ins[3], at_blk, depth + 1, out)) return false;
                out = !out;
                return true;
            }
            if ((op == Op::OpLogicalAnd || op == Op::OpLogicalOr) && ins.size() == 5) {
                bool a{false}, b{false};
                const bool ha{self(self, ins[3], at_blk, depth + 1, a)};
                const bool hb{self(self, ins[4], at_blk, depth + 1, b)};
                if (op == Op::OpLogicalAnd) {
                    if ((ha && !a) || (hb && !b)) { out = false; return true; }
                    if (ha && hb && a && b) { out = true; return true; }
                } else {
                    if ((ha && a) || (hb && b)) { out = true; return true; }
                    if (ha && hb && !a && !b) { out = false; return true; }
                }
                return false;
            }
            if ((op == Op::OpIEqual || op == Op::OpINotEqual) && ins.size() == 5) {
                W a{0}, b{0};
                if (!eval_u32(eval_u32, ins[3], at_blk, depth + 1, a) ||
                    !eval_u32(eval_u32, ins[4], at_blk, depth + 1, b)) return false;
                out = (op == Op::OpIEqual) ? (a == b) : (a != b);
                return true;
            }
            return false;
        };
        auto eval_f32_bits = [&](auto&& self, W id, W at_blk, int depth, W& bits) -> bool {
            if (depth > 12) return false;
            if (const auto it{f.f32_const.find(id)}; it != f.f32_const.end()) { bits = it->second; return true; }
            const auto dit{defs.find(id)};
            if (dit == defs.end()) return false;
            const Words& ins{*dit->second};
            if (OpOf(ins) == static_cast<W>(Op::OpSelect) && ins.size() == 6) {
                bool t{false};
                if (!eval_bool(eval_bool, ins[3], at_blk, depth + 1, t)) return false;
                return self(self, t ? ins[4] : ins[5], at_blk, depth + 1, bits);
            }
            if (alu_v4 && OpOf(ins) == static_cast<W>(Op::OpBitcast) && ins.size() == 4 && ins[1] == f.f32_type) {
                return eval_u32(eval_u32, ins[3], at_blk, depth + 1, bits);
            }
            return false;
        };
        const auto is_finite_f32_bound = [](W bits) -> bool { return (bits & 0x7f800000u) != 0x7f800000u; };
        // (w81) a bit pattern that is +-0 or a finite normal number (no denormal, no Inf / NaN)
        const auto is_zero_or_normal = [](W bits) -> bool {
            const W e{bits & 0x7f800000u};
            return (bits & 0x7fffffffu) == 0u || (e != 0u && e != 0x7f800000u);
        };
        auto is_finite_f32 = [&](auto&& self, W id, int depth) -> bool {
            if (depth > 6) return false;
            if (const auto it{f.f32_const.find(id)}; it != f.f32_const.end()) {
                return is_zero_or_normal(it->second);
            }
            const auto dit{defs.find(id)};
            if (dit == defs.end()) return false;
            const Words& ins{*dit->second};
            const Op op{static_cast<Op>(OpOf(ins))};
            if (alu_v4 && op == Op::OpBitcast && ins.size() == 4 && ins[1] == f.f32_type) {
                const auto ci{f.int_const.find(ins[3])};
                return ci != f.int_const.end() && is_zero_or_normal(ci->second);
            }
            if (op == Op::OpFNegate && ins.size() == 4) return self(self, ins[3], depth + 1);
            if (op == Op::OpSelect && ins.size() == 6) {
                return self(self, ins[4], depth + 1) && self(self, ins[5], depth + 1);
            }
            if (op == Op::OpExtInst && f.glsl_ext_id && ins.size() >= 6 && ins[3] == f.glsl_ext_id) {
                const W ext_op{ins[4]};
                if (ext_op == 4u && ins.size() == 6) return self(self, ins[5], depth + 1);
                if ((ext_op == 81u || ext_op == 43u) && ins.size() == 8) {
                    const auto lo{f.f32_const.find(ins[6])}, hi{f.f32_const.find(ins[7])};
                    return lo != f.f32_const.end() && hi != f.f32_const.end() &&
                           is_zero_or_normal(lo->second) && is_zero_or_normal(hi->second);
                }
            }
            return false;
        };
        auto is_finite_nonneg_f32 = [&](auto&& self, W id, int depth) -> bool {
            if (depth > 6) return false;
            if (const auto it{f.f32_const.find(id)}; it != f.f32_const.end()) {
                return (it->second & 0x80000000u) == 0u && is_zero_or_normal(it->second);
            }
            const auto dit{defs.find(id)};
            if (dit == defs.end()) return false;
            const Words& ins{*dit->second};
            const Op op{static_cast<Op>(OpOf(ins))};
            if (alu_v4 && op == Op::OpBitcast && ins.size() == 4 && ins[1] == f.f32_type) {
                const auto ci{f.int_const.find(ins[3])};
                return ci != f.int_const.end() && (ci->second & 0x80000000u) == 0u && is_zero_or_normal(ci->second);
            }
            if (op == Op::OpSelect && ins.size() == 6) {
                return self(self, ins[4], depth + 1) && self(self, ins[5], depth + 1);
            }
            if (op == Op::OpExtInst && f.glsl_ext_id && ins.size() >= 6 && ins[3] == f.glsl_ext_id) {
                const W ext_op{ins[4]};
                if (alu_v4 && ext_op == 4u && ins.size() == 6) {
                    return self(self, ins[5], depth + 1) || is_finite_f32(is_finite_f32, ins[5], depth + 1);
                }
                // NClamp(x, min>=+0, max<+inf) or FClamp(x, min>=+0, max<+inf)
                if ((ext_op == 81u || ext_op == 43u) && ins.size() == 8) {
                    const auto lo{f.f32_const.find(ins[6])}, hi{f.f32_const.find(ins[7])};
                    return lo != f.f32_const.end() && hi != f.f32_const.end() &&
                           (lo->second & 0x80000000u) == 0u && is_finite_f32_bound(lo->second) &&
                           is_finite_f32_bound(hi->second);
                }
                // NMin/FMin of a finite positive bound and a proven non-negative operand
                if ((ext_op == 79u || ext_op == 37u) && ins.size() == 7) {
                    const auto c0{f.f32_const.find(ins[5])}, c1{f.f32_const.find(ins[6])};
                    const bool b0{c0 != f.f32_const.end() && (c0->second & 0x80000000u) == 0u && is_finite_f32_bound(c0->second)};
                    const bool b1{c1 != f.f32_const.end() && (c1->second & 0x80000000u) == 0u && is_finite_f32_bound(c1->second)};
                    return (b0 && self(self, ins[6], depth + 1)) || (b1 && self(self, ins[5], depth + 1));
                }
                // NMax/FMax(x, c>=+0) when x itself is finite nonneg
                if ((ext_op == 80u || ext_op == 40u) && ins.size() == 7) {
                    return self(self, ins[5], depth + 1) && self(self, ins[6], depth + 1);
                }
            }
            return false;
        };

        std::unordered_map<W, W> const_repl;
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            for (const Words& ins : b.body) {
                const Op op{static_cast<Op>(OpOf(ins))};
                if (fold_256 && op == Op::OpExtInst && f.glsl_ext_id && f.f32_const_one_id &&
                    ins.size() == 6 && ins[3] == f.glsl_ext_id && ins[4] == 29u &&
                    !f.other_decorated.count(ins[2])) {
                    W bits{0};
                    if (eval_f32_bits(eval_f32_bits, ins[5], b.label, 0, bits) && (bits & 0x7fffffffu) == 0u &&
                        f.f32_const_one_id != ins[2]) {
                        const_repl[ins[2]] = f.f32_const_one_id;
                        f.dropped.insert(ins[2]);
                    }
                } else if (alu_v4 && op == Op::OpExtInst && f.glsl_ext_id && f.f32_type &&
                           ins.size() == 8 && ins[1] == f.f32_type && ins[3] == f.glsl_ext_id && ins[4] == 50u &&
                           !f.no_contraction.count(ins[2]) && !f.other_decorated.count(ins[2])) {
                    W ba{0}, bb{0};
                    const bool ha{eval_f32_bits(eval_f32_bits, ins[5], b.label, 0, ba)};
                    const bool hb{eval_f32_bits(eval_f32_bits, ins[6], b.label, 0, bb)};
                    if (((ha && ba == 0u && is_finite_nonneg_f32(is_finite_nonneg_f32, ins[6], 0)) ||
                         (hb && bb == 0u && is_finite_nonneg_f32(is_finite_nonneg_f32, ins[5], 0))) &&
                        is_finite_nonneg_f32(is_finite_nonneg_f32, ins[7], 0) && ins[7] != ins[2]) {
                        const_repl[ins[2]] = ins[7];
                        f.dropped.insert(ins[2]);
                        ++f.alu_folds;
                    }
                } else if (alu_v4 && op == Op::OpSelect && ins.size() == 6 && ins[4] == ins[5] &&
                           ins[4] != ins[2] && !f.other_decorated.count(ins[2])) {
                    const_repl[ins[2]] = ins[4];
                    f.dropped.insert(ins[2]);
                    ++f.alu_folds;
                } else if ((fold_256 || alu_v4) && op == Op::OpFMul && ins.size() == 5 &&
                           (!alu_v4 || !f.other_decorated.count(ins[2])) && !f.no_contraction.count(ins[2])) {
                    W b0{0}, b1{0};
                    const bool h0{eval_f32_bits(eval_f32_bits, ins[3], b.label, 0, b0)};
                    const bool h1{eval_f32_bits(eval_f32_bits, ins[4], b.label, 0, b1)};
                    if (f.f32_const_pzero_id && f.f32_const_pzero_id != ins[2] &&
                        ((h0 && b0 == 0u && is_finite_nonneg_f32(is_finite_nonneg_f32, ins[4], 0)) ||
                         (h1 && b1 == 0u && is_finite_nonneg_f32(is_finite_nonneg_f32, ins[3], 0)))) {
                        const_repl[ins[2]] = f.f32_const_pzero_id;
                        f.dropped.insert(ins[2]);
                        if (alu_v4 && (!f.f32_const.count(ins[3]) && !f.f32_const.count(ins[4]))) ++f.alu_folds;
                    } else if (alu_v4 && f.f32_type && ins[1] == f.f32_type) {
                        if (h0 && b0 == 0x3f800000u && ins[4] != ins[2]) {
                            const_repl[ins[2]] = ins[4];
                            f.dropped.insert(ins[2]);
                            ++f.alu_folds;
                        } else if (h1 && b1 == 0x3f800000u && ins[3] != ins[2]) {
                            const_repl[ins[2]] = ins[3];
                            f.dropped.insert(ins[2]);
                            ++f.alu_folds;
                        } else if (h0 && h1 && is_zero_or_normal(b0) && is_zero_or_normal(b1)) {
                            const float prod{std::bit_cast<float>(b0) * std::bit_cast<float>(b1)};
                            const W pb{std::bit_cast<W>(prod)};
                            const bool exact_ok{((pb & 0x7fffffffu) == 0u)
                                                    ? ((b0 & 0x7fffffffu) == 0u || (b1 & 0x7fffffffu) == 0u)
                                                    : is_zero_or_normal(pb)};
                            if (exact_ok) {
                                if (const auto it{f.f32_const_by_bits.find(pb)};
                                    it != f.f32_const_by_bits.end() && it->second != ins[2] &&
                                    !f.other_decorated.count(it->second)) {
                                    const_repl[ins[2]] = it->second;
                                    f.dropped.insert(ins[2]);
                                    ++f.alu_folds;
                                }
                            }
                        }
                    }
                } else if (alu_v4 && op == Op::OpFAdd && f.f32_type && ins.size() == 5 && ins[1] == f.f32_type &&
                           !f.no_contraction.count(ins[2]) && !f.other_decorated.count(ins[2])) {
                    W b0{0}, b1{0};
                    const bool h0{eval_f32_bits(eval_f32_bits, ins[3], b.label, 0, b0)};
                    const bool h1{eval_f32_bits(eval_f32_bits, ins[4], b.label, 0, b1)};
                    if (h0 && b0 == 0u && is_finite_nonneg_f32(is_finite_nonneg_f32, ins[4], 0) &&
                        ins[4] != ins[2]) {
                        const_repl[ins[2]] = ins[4];
                        f.dropped.insert(ins[2]);
                        ++f.alu_folds;
                    } else if (h1 && b1 == 0u && is_finite_nonneg_f32(is_finite_nonneg_f32, ins[3], 0) &&
                               ins[3] != ins[2]) {
                        const_repl[ins[2]] = ins[3];
                        f.dropped.insert(ins[2]);
                        ++f.alu_folds;
                    }
                }
            }
        }
        if (!const_repl.empty()) {
            for (auto& [k, v] : const_repl) {
                W cur{v};
                for (int hops = 0; hops < 32; ++hops) {
                    const auto it{const_repl.find(cur)};
                    if (it == const_repl.end() || it->second == cur || it->second == k) break;
                    cur = it->second;
                }
                v = cur;
            }
            round_changed = true;
            for (Block& b : f.blocks) {
                if (b.gone) continue;
                Fn::ReplaceUses(b, const_repl);
                for (Words& ph : b.phis)
                    for (size_t k = 3; k + 1 < ph.size(); k += 2)
                        if (const auto it{const_repl.find(ph[k])}; it != const_repl.end()) ph[k] = it->second;
                std::erase_if(b.body, [&](const Words& ins) {
                    if (HasResult(OpOf(ins)) && ins.size() >= 3) {
                        const auto it{const_repl.find(ins[2])};
                        return it != const_repl.end() && !const_repl.count(it->second);
                    }
                    return false;
                });
            }
            total_folded += static_cast<int>(const_repl.size());
            continue;
        }
        if (!fold_256) {
            if (!round_changed) break;
            continue;
        }

        // Rebuild defs if we need branch folding; only fold one strict single-block selection triangle at a time
        // so Dominators + Preds are recomputed before downstream constant folds.
        for (size_t hi = 0; hi < f.blocks.size(); ++hi) {
            Block& h{f.blocks[hi]};
            if (h.gone || !f.Sel(h) || !f.Cond(h) || h.merge.size() < 2) continue;
            const W ml{h.merge[1]}, tl{h.term[2]}, fl{h.term[3]};
            if (tl == fl || f.loop_special.count(ml) || !f.at.count(ml)) continue;
            const size_t mi{f.at[ml]};
            if (f.blocks[mi].gone) continue;
            const bool b_is_true{fl == ml && tl != ml};
            const bool b_is_false{tl == ml && fl != ml};
            if (!b_is_true && !b_is_false) continue;
            const W bl{b_is_true ? tl : fl};
            if (f.loop_special.count(bl) || !f.at.count(bl)) continue;
            const size_t bi{f.at[bl]};
            Block& bb{f.blocks[bi]};
            const auto pit{dom.preds.find(bl)};
            if (bb.gone || pit == dom.preds.end() || pit->second.size() != 1 || pit->second[0] != h.label) continue;
            if (!bb.phis.empty() || !bb.merge.empty() || !f.Jump(bb) || bb.term.size() < 2 || bb.term[1] != ml) continue;
            bool truth{false};
            if (!eval_bool(eval_bool, h.term[1], h.label, 0, truth)) continue;
            const bool take_b{(truth == b_is_true)};

            // Strict Fix 2a: verify no value defined in B escapes outside B except (val_B, B) in M.phis.
            std::unordered_set<W> b_defs;
            bool safe{true};
            for (const Words& ins : bb.body) {
                if (HasResult(OpOf(ins)) && ins.size() >= 3) b_defs.insert(ins[2]);
            }
            if (!b_defs.empty()) {
                for (size_t qi = 0; qi < f.blocks.size() && safe; ++qi) {
                    if (qi == bi || f.blocks[qi].gone) continue;
                    const Block& qb{f.blocks[qi]};
                    auto scan_escape = [&](const Words& ins) -> bool {
                        if (ins.empty()) return false;
                        if (!IdPos(ins.data(), pos)) return true;
                        for (const W p : pos)
                            if (b_defs.count(ins[p])) return true;
                        return false;
                    };
                    for (const Words& ins : qb.body)
                        if (scan_escape(ins)) { safe = false; break; }
                    if (safe && scan_escape(qb.term)) safe = false;
                    for (const Words& ph : qb.phis) {
                        for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                            if (b_defs.count(ph[k]) && !(qb.label == ml && ph[k + 1] == bl)) {
                                safe = false;
                                break;
                            }
                        }
                        if (!safe) break;
                    }
                }
            }
            if (!safe) continue;

            const W dead_pred{take_b ? h.label : bl};
            h.merge.clear();
            h.term = Make(Op::OpBranch, {take_b ? bl : ml});
            if (!take_b) {
                bb.gone = true;
                for (const W id : b_defs) f.dropped.insert(id);
            }

            Block& mb{f.blocks[mi]};
            std::unordered_map<W, W> single_phis;
            std::vector<Words> kept_phis;
            for (Words& ph : mb.phis) {
                Words np{0, ph[1], ph[2]};
                for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                    if (ph[k + 1] != dead_pred) np.push_back(ph[k]), np.push_back(ph[k + 1]);
                }
                if (np.size() == 5) {
                    single_phis[np[2]] = np[3];
                    f.dropped.insert(np[2]);
                } else {
                    np[0] = (static_cast<W>(np.size()) << 16) | static_cast<W>(Op::OpPhi);
                    kept_phis.push_back(std::move(np));
                }
            }
            mb.phis = std::move(kept_phis);
            if (!single_phis.empty()) {
                for (auto& [k, v] : single_phis) {
                    W cur{v};
                    for (int h_step = 0; h_step < 16; ++h_step) {
                        const auto it{single_phis.find(cur)};
                        if (it == single_phis.end() || it->second == cur) break;
                        cur = it->second;
                    }
                    v = cur;
                }
                for (Block& b : f.blocks) {
                    if (b.gone) continue;
                    Fn::ReplaceUses(b, single_phis);
                    for (Words& ph : b.phis)
                        for (size_t k = 3; k + 1 < ph.size(); k += 2)
                            if (const auto it{single_phis.find(ph[k])}; it != single_phis.end()) ph[k] = it->second;
                }
            }
            ++total_folded;
            round_changed = true;
            break;
        }
        if (!round_changed) break;
    }
    return total_folded;
}

/// Strict allowlist of pure side-effect-free value-producing opcodes (NEVER matches OpFunctionCall or OpAtomic*).
inline bool IsPureRemovable(const Fn& f, const Words& ins) {
    using spv::Op;
    if (ins.size() < 3) return false;
    const W raw_op{OpOf(ins)};
    const Op op{static_cast<Op>(raw_op)};
    switch (op) {
    case Op::OpPhi:
    case Op::OpSelect:
    case Op::OpBitcast:
    case Op::OpCompositeConstruct:
    case Op::OpCompositeExtract:
    case Op::OpCompositeInsert:
    case Op::OpVectorShuffle:
    case Op::OpVectorExtractDynamic:
    case Op::OpVectorInsertDynamic:
    case Op::OpCopyObject:
    case Op::OpTranspose:
    case Op::OpAccessChain:
    case Op::OpInBoundsAccessChain:
    case Op::OpIAdd: case Op::OpISub: case Op::OpIMul:
    case Op::OpFAdd: case Op::OpFSub: case Op::OpFMul: case Op::OpFDiv:
    case Op::OpFNegate: case Op::OpSNegate:
    case Op::OpUDiv: case Op::OpSDiv: case Op::OpUMod: case Op::OpSRem: case Op::OpSMod:
    case Op::OpFRem: case Op::OpFMod:
    case Op::OpIAddCarry: case Op::OpISubBorrow: case Op::OpUMulExtended: case Op::OpSMulExtended:
    case Op::OpBitwiseAnd: case Op::OpBitwiseOr: case Op::OpBitwiseXor: case Op::OpNot:
    case Op::OpShiftLeftLogical: case Op::OpShiftRightLogical: case Op::OpShiftRightArithmetic:
    case Op::OpBitFieldUExtract: case Op::OpBitFieldSExtract: case Op::OpBitFieldInsert:
    case Op::OpBitReverse: case Op::OpBitCount:
    case Op::OpLogicalAnd: case Op::OpLogicalOr: case Op::OpLogicalNot:
    case Op::OpLogicalEqual: case Op::OpLogicalNotEqual:
    case Op::OpIEqual: case Op::OpINotEqual:
    case Op::OpUGreaterThan: case Op::OpSGreaterThan:
    case Op::OpUGreaterThanEqual: case Op::OpSGreaterThanEqual:
    case Op::OpULessThan: case Op::OpSLessThan:
    case Op::OpULessThanEqual: case Op::OpSLessThanEqual:
    case Op::OpAny: case Op::OpAll:
    case Op::OpFOrdEqual: case Op::OpFUnordEqual: case Op::OpFOrdNotEqual: case Op::OpFUnordNotEqual:
    case Op::OpFOrdLessThan: case Op::OpFUnordLessThan: case Op::OpFOrdGreaterThan: case Op::OpFUnordGreaterThan:
    case Op::OpFOrdLessThanEqual: case Op::OpFUnordLessThanEqual:
    case Op::OpFOrdGreaterThanEqual: case Op::OpFUnordGreaterThanEqual:
    case Op::OpIsNan: case Op::OpIsInf: case Op::OpIsFinite:
    case Op::OpLessOrGreater: case Op::OpOrdered: case Op::OpUnordered:
    case Op::OpDot: case Op::OpVectorTimesScalar: case Op::OpMatrixTimesVector:
    case Op::OpConvertFToU: case Op::OpConvertFToS: case Op::OpConvertSToF: case Op::OpConvertUToF:
    case Op::OpUConvert: case Op::OpSConvert: case Op::OpFConvert: case Op::OpQuantizeToF16:
    case Op::OpImageSampleExplicitLod: case Op::OpImageSampleDrefExplicitLod:
    case Op::OpImageFetch: case Op::OpImageGather: case Op::OpImageDrefGather:
    case Op::OpImageQuerySizeLod: case Op::OpImageQuerySize: case Op::OpImageQueryLevels:
    case Op::OpImageQuerySamples: case Op::OpImage:
        return true;
    case Op::OpExtInst:
        return f.glsl_ext_id != 0 && ins.size() >= 5 && ins[3] == f.glsl_ext_id &&
               ins[4] != 35u /* Modf */ && ins[4] != 51u /* Frexp */;
    default:
        return false;
    }
}

/// Iterative SSA dead-Phi and dead-instruction elimination (mode bit 8).
inline int PruneDeadRun(Fn& f) {
    using spv::Op;
    std::unordered_map<W, const Words*> def;
    for (const Block& b : f.blocks) {
        if (b.gone) continue;
        for (const Words& ph : b.phis)
            if (ph.size() >= 3) def[ph[2]] = &ph;
        for (const Words& ins : b.body)
            if (HasResult(OpOf(ins)) && ins.size() >= 3) def[ins[2]] = &ins;
    }
    auto is_ro_load = [&](const Words& ins) -> bool {
        if (OpOf(ins) != static_cast<W>(Op::OpLoad) || ins.size() < 4) return false;
        if (ins.size() > 4 && (ins[4] & 0x1u) != 0u) return false;   // Volatile MemoryAccess
        W ptr{ins[3]};
        for (int step = 0; step < 16; ++step) {
            if (f.volatile_vars.count(ptr)) return false;
            if (f.ro_var_ptrs.count(ptr)) return true;
            const auto dit{def.find(ptr)};
            if (dit == def.end()) return false;
            const Words& pins{*dit->second};
            const Op pop{static_cast<Op>(OpOf(pins))};
            if ((pop == Op::OpAccessChain || pop == Op::OpInBoundsAccessChain || pop == Op::OpCopyObject) &&
                pins.size() >= 4) {
                ptr = pins[3];
                continue;
            }
            return false;
        }
        return false;
    };
    auto can_remove = [&](const Words& ins) -> bool {
        return IsPureRemovable(f, ins) || is_ro_load(ins);
    };

    std::unordered_set<W> live;
    std::vector<W> work, pos;
    auto push_operands = [&](const Words& ins, bool is_phi) {
        if (ins.empty()) return;
        if (is_phi) {
            for (size_t k = 3; k + 1 < ins.size(); k += 2) {
                if (!live.count(ins[k]) && def.count(ins[k])) work.push_back(ins[k]);
            }
            return;
        }
        if (!IdPos(ins.data(), pos)) return;
        for (const W p : pos) {
            const W id{ins[p]};
            if (!live.count(id) && def.count(id)) work.push_back(id);
        }
    };
    for (const Block& b : f.blocks) {
        if (b.gone) continue;
        for (const Words& ph : b.phis) {
            if (!can_remove(ph) && ph.size() >= 3) {
                live.insert(ph[2]);
                push_operands(ph, true);
            }
        }
        for (const Words& ins : b.body) {
            if (!can_remove(ins)) {
                if (HasResult(OpOf(ins)) && ins.size() >= 3) live.insert(ins[2]);
                push_operands(ins, false);
            }
        }
        push_operands(b.term, false);
    }
    while (!work.empty()) {
        const W id{work.back()};
        work.pop_back();
        if (!live.insert(id).second) continue;
        const auto dit{def.find(id)};
        if (dit == def.end()) continue;
        const Words& ins{*dit->second};
        push_operands(ins, OpOf(ins) == static_cast<W>(Op::OpPhi));
    }

    int removed{0};
    for (Block& b : f.blocks) {
        if (b.gone) continue;
        std::erase_if(b.phis, [&](const Words& ph) {
            if (can_remove(ph) && !live.count(ph[2])) {
                f.dropped.insert(ph[2]);
                ++removed;
                return true;
            }
            return false;
        });
        std::erase_if(b.body, [&](const Words& ins) {
            if (can_remove(ins) && !live.count(ins[2])) {
                f.dropped.insert(ins[2]);
                ++removed;
                return true;
            }
            return false;
        });
    }
    return removed;
}

/// (w81, MAIN-V4-3, mode bit 14 = 16384) Strictly intra-block pure ALU/Bitcast/GLSL-clamp-minmax-fma CSE
/// with a decoration-safe key (never merges across differing NoContraction / RelaxedPrecision / result types,
/// and skips any id carrying other decorations such as NonUniform or Invariant).
inline int LocalCseRun(Fn& f) {
    using spv::Op;
    struct CseKey {
        W op{};
        W res_type{};
        W ext_op{};
        W a0{}, a1{}, a2{};
        std::uint8_t flags{};   // bit 0: no_contraction, bit 1: relaxed_precision
        bool operator==(const CseKey&) const = default;
    };
    struct CseKeyHash {
        size_t operator()(const CseKey& k) const {
            std::uint64_t h{0x9e3779b97f4a7c15ULL};
            const auto mix = [&](W v) {
                h ^= v;
                h *= 0xbf58476d1ce4e5b9ULL;
                h ^= h >> 31;
            };
            mix(k.op);
            mix(k.res_type);
            mix(k.ext_op);
            mix(k.a0);
            mix(k.a1);
            mix(k.a2);
            mix(k.flags);
            return static_cast<size_t>(h);
        }
    };
    const auto build_key = [&](const Words& ins, CseKey& k) -> bool {
        if (ins.size() < 4 || f.other_decorated.count(ins[2]) != 0) return false;
        const W raw_op{OpOf(ins)};
        const Op op{static_cast<Op>(raw_op)};
        k = CseKey{};
        k.op = raw_op;
        k.res_type = ins[1];
        k.flags = static_cast<std::uint8_t>((f.no_contraction.count(ins[2]) ? 1u : 0u) |
                                            (f.relaxed_precision.count(ins[2]) ? 2u : 0u));
        switch (op) {
        case Op::OpBitcast:
        case Op::OpFNegate:
        case Op::OpNot:
            if (ins.size() != 4) return false;
            k.a0 = ins[3];
            return true;
        case Op::OpFMul:
        case Op::OpFAdd:
        case Op::OpIAdd:
        case Op::OpBitwiseAnd:
        case Op::OpBitwiseOr:
        case Op::OpBitwiseXor:
            if (ins.size() != 5) return false;
            k.a0 = std::min(ins[3], ins[4]);
            k.a1 = std::max(ins[3], ins[4]);
            return true;
        case Op::OpFSub:
        case Op::OpISub:
        case Op::OpShiftLeftLogical:
        case Op::OpShiftRightLogical:
        case Op::OpShiftRightArithmetic:
            if (ins.size() != 5) return false;
            k.a0 = ins[3];
            k.a1 = ins[4];
            return true;
        case Op::OpExtInst:
            if (!f.glsl_ext_id || ins.size() < 6 || ins[3] != f.glsl_ext_id) return false;
            k.ext_op = ins[4];
            switch (k.ext_op) {
            case 4u:   // FAbs
                if (ins.size() != 6) return false;
                k.a0 = ins[5];
                return true;
            case 37u:  // FMin
            case 40u:  // FMax
            case 79u:  // NMin
            case 80u:  // NMax
                if (ins.size() != 7) return false;
                k.a0 = std::min(ins[5], ins[6]);
                k.a1 = std::max(ins[5], ins[6]);
                return true;
            case 43u:  // FClamp
            case 81u:  // NClamp
                if (ins.size() != 8) return false;
                k.a0 = ins[5];
                k.a1 = ins[6];
                k.a2 = ins[7];
                return true;
            case 50u:  // Fma
                if (ins.size() != 8) return false;
                k.a0 = std::min(ins[5], ins[6]);
                k.a1 = std::max(ins[5], ins[6]);
                k.a2 = ins[7];
                return true;
            default:
                return false;
            }
        default:
            return false;
        }
    };

    std::vector<W> pos;
    std::unordered_map<W, W> global_repl;
    int cse_count{0};
    for (Block& b : f.blocks) {
        if (b.gone) continue;
        std::unordered_map<CseKey, W, CseKeyHash> seen;
        std::unordered_map<W, W> local_repl;
        for (Words& ins : b.body) {
            if (ins.empty()) continue;
            if (!local_repl.empty() && IdPos(ins.data(), pos)) {
                for (const W p : pos)
                    if (const auto it{local_repl.find(ins[p])}; it != local_repl.end()) ins[p] = it->second;
            }
            CseKey key;
            if (!build_key(ins, key)) continue;
            const W id{ins[2]};
            const auto [it, inserted] = seen.emplace(key, id);
            if (!inserted && it->second != id) {
                local_repl[id] = it->second;
                global_repl[id] = it->second;
                f.dropped.insert(id);
                ++cse_count;
            }
        }
    }
    if (!global_repl.empty()) {
        for (Block& b : f.blocks) {
            if (b.gone) continue;
            Fn::ReplaceUses(b, global_repl);
            for (Words& ph : b.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2)
                    if (const auto it{global_repl.find(ph[k])}; it != global_repl.end()) ph[k] = it->second;
        }
    }
    return cse_count;
}

struct Result {
    int fused{}, continued{}, duplicated{}, peeled{}, dead_edges{}, flags{}, chained{},
        const_branches{}, pruned{}, hoisted{}, hoist_capped{}, waterfalls{}, opp_fused{}, cse{},
        alu_folds{};
};

/// Post-DupOne SPIR-V LICM + Preheader CSE (mode bit 11): collapses self-invariant loop Phis
/// and hoists duplicated or SFU loop-invariant pure ALU subexpressions into preheader PH/P.
inline int HoistLoopInvariantsRun(Fn& f, bool cap_hoist_8 = false, int* capped_out = nullptr) {
    using spv::Op;
    constexpr size_t kMaxHoistedLiveOuts = 6;
    constexpr size_t kW82VgprLoopHoistCap = 8;
    size_t fn_inst_count{0};
    if (cap_hoist_8) {
        for (const Block& b : f.blocks) {
            if (!b.gone) fn_inst_count += b.phis.size() + b.body.size();
        }
    }
    const bool enforce_vgpr_cap{cap_hoist_8 && fn_inst_count > 2000};
    std::unordered_map<W, size_t> loop_hoisted_total;
    std::unordered_set<W> loop_capped_reported;
    const auto is_hoist_op = [&](const Words& ins, bool& out_sfu, bool& out_commute) -> bool {
        out_sfu = false;
        out_commute = false;
        const W raw{OpOf(ins)};
        const Op op{static_cast<Op>(raw)};
        switch (op) {
        case Op::OpBitcast:
        case Op::OpFSub:
        case Op::OpFNegate:
        case Op::OpISub:
        case Op::OpShiftLeftLogical:
        case Op::OpShiftRightLogical:
            return true;
        case Op::OpFDiv:
            out_sfu = true;
            return true;
        case Op::OpFAdd:
        case Op::OpFMul:
        case Op::OpIAdd:
        case Op::OpIMul:
        case Op::OpBitwiseXor:
        case Op::OpBitwiseAnd:
            out_commute = !f.no_contraction.count(ins[2]);
            return true;
        case Op::OpExtInst: {
            if (!f.glsl_ext_id || ins.size() < 6 || ins[3] != f.glsl_ext_id) return false;
            const W ext{ins[4]};
            if (ext == 31u /* Sqrt */ || ext == 32u /* InverseSqrt */) {
                out_sfu = true;
                return true;
            }
            return ext == 4u /* FAbs */ || ext == 37u /* FMin */ || ext == 40u /* FMax */ ||
                   ext == 43u /* FClamp */ || ext == 50u /* Fma */ || ext == 79u /* NMin */ ||
                   ext == 80u /* NMax */ || ext == 81u /* NClamp */;
        }
        default:
            return false;
        }
    };
    struct OpRef {
        bool is_node{};
        W val{};
        bool operator==(const OpRef&) const = default;
    };
    struct HoistKey {
        W op{};
        W ty{};
        W ext_op{};
        std::vector<OpRef> args;
        bool operator==(const HoistKey&) const = default;
    };
    struct HoistKeyHash {
        size_t operator()(const HoistKey& k) const {
            std::uint64_t h{0x9e3779b97f4a7c15ULL ^ k.op};
            auto mix = [&](std::uint64_t v) {
                h ^= v;
                h *= 0xbf58476d1ce4e5b9ULL;
                h ^= h >> 31;
            };
            mix(k.ty);
            mix(k.ext_op);
            for (const OpRef& a : k.args) {
                mix((a.is_node ? 1ULL : 0ULL) | (static_cast<std::uint64_t>(a.val) << 1));
            }
            return static_cast<size_t>(h);
        }
    };
    struct HoistNode {
        HoistKey key;
        W count{};
        bool is_sfu{};
        bool has_nc{};
        bool ext_used{};
        std::vector<W> orig_ids;
        W first_nc_orig{};
    };

    int total_hoisted{0};
    DomCtx dom;
    std::vector<W> tg, pos;
    for (int pass = 0; pass < 4; ++pass) {
        if (!dom.Build(f)) break;
        bool pass_changed{false};
        std::unordered_map<W, W> def_blk;
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            for (const Words& ph : b.phis)
                if (ph.size() >= 3) def_blk[ph[2]] = b.label;
            for (const Words& ins : b.body)
                if (HasResult(OpOf(ins)) && ins.size() >= 3) def_blk[ins[2]] = b.label;
        }
        for (size_t hi = f.blocks.size(); hi > 0; --hi) {
            const size_t h_idx{hi - 1};
            Block& head{f.blocks[h_idx]};
            if (head.gone || !f.Loop(head) || head.merge.size() < 3) continue;
            const W hl{head.label}, mgl{head.merge[1]};
            const auto mgi_it{f.at.find(mgl)};
            if (mgi_it == f.at.end() || mgi_it->second <= h_idx) continue;
            const size_t mgi{mgi_it->second};
            std::unordered_set<W> loop_set{hl};
            std::vector<W> stack{hl};
            bool shape_ok{true};
            while (!stack.empty() && shape_ok) {
                const W bl{stack.back()};
                stack.pop_back();
                const Block& b{f.blocks[f.at[bl]]};
                if (bl != hl && f.Loop(b)) { shape_ok = false; break; }
                f.Targets(b, tg);
                for (const W t : tg) {
                    if (t == mgl) continue;
                    const auto it{f.at.find(t)};
                    if (it == f.at.end() || f.blocks[it->second].gone ||
                        it->second < h_idx || it->second >= mgi) {
                        shape_ok = false;
                        break;
                    }
                    if (loop_set.insert(t).second) stack.push_back(t);
                }
            }
            if (!shape_ok) continue;
            std::vector<W> out_preds;
            int back_edges{0};
            const auto h_preds_it{dom.preds.find(hl)};
            if (h_preds_it == dom.preds.end()) continue;
            for (const W q : h_preds_it->second) {
                if (loop_set.count(q)) ++back_edges;
                else out_preds.push_back(q);
            }
            if (out_preds.size() != 1 || back_edges < 1) continue;
            const W pl{out_preds[0]};
            const auto pi_it{f.at.find(pl)};
            if (pi_it == f.at.end() || f.blocks[pi_it->second].gone) continue;
            const size_t p_idx{pi_it->second};
            const Block& pb{f.blocks[p_idx]};
            if (!pb.merge.empty()) continue;
            if (!f.Jump(pb) && !(f.Cond(pb) && pb.term[2] != pb.term[3])) continue;
            bool hl_is_merge{false};
            for (const Block& qb : f.blocks) {
                if (qb.gone || qb.merge.empty()) continue;
                if (qb.merge[1] == hl || (f.Loop(qb) && qb.merge[2] == hl)) {
                    hl_is_merge = true;
                    break;
                }
            }
            if (!f.Jump(pb) && hl_is_merge) continue;

            // Step 1: Collapse self-invariant loop-header Phis (%p = OpPhi %init %P %p %latch...)
            std::unordered_map<W, W> phi_repl;
            {
                std::vector<Words> kept_phis;
                for (Words& ph : head.phis) {
                    if (ph.size() < 5) { kept_phis.push_back(std::move(ph)); continue; }
                    W init_v{0};
                    bool self_inv{true};
                    for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                        if (ph[k + 1] == pl) init_v = ph[k];
                    }
                    if (!init_v || init_v == ph[2]) self_inv = false;
                    for (size_t k = 3; k + 1 < ph.size() && self_inv; k += 2) {
                        if (ph[k + 1] != pl && ph[k] != ph[2] && ph[k] != init_v) self_inv = false;
                    }
                    if (self_inv) {
                        const auto db{def_blk.find(init_v)};
                        if (db != def_blk.end() &&
                            (loop_set.count(db->second) || !dom.Dominates(db->second, hl))) {
                            self_inv = false;
                        }
                    }
                    if (self_inv) {
                        phi_repl[ph[2]] = init_v;
                        f.dropped.insert(ph[2]);
                        def_blk.erase(ph[2]);
                        pass_changed = true;
                    } else {
                        kept_phis.push_back(std::move(ph));
                    }
                }
                head.phis = std::move(kept_phis);
            }
            if (!phi_repl.empty()) {
                for (Block& b : f.blocks) {
                    if (b.gone) continue;
                    Fn::ReplaceUses(b, phi_repl);
                    for (Words& ph : b.phis)
                        for (size_t k = 3; k + 1 < ph.size(); k += 2)
                            if (const auto it{phi_repl.find(ph[k])}; it != phi_repl.end()) ph[k] = it->second;
                }
            }

            // Collect ordered loop blocks & in-loop defs
            std::vector<size_t> loop_indices;
            std::unordered_set<W> in_loop_defs;
            for (size_t bi = h_idx; bi < mgi; ++bi) {
                const Block& b{f.blocks[bi]};
                if (b.gone || !loop_set.count(b.label)) continue;
                loop_indices.push_back(bi);
                for (const Words& ph : b.phis)
                    if (ph.size() >= 3) in_loop_defs.insert(ph[2]);
                for (const Words& ins : b.body)
                    if (HasResult(OpOf(ins)) && ins.size() >= 3) in_loop_defs.insert(ins[2]);
            }

            // Step 2: Value-number hoistable invariant pure instructions inside loop_set
            std::vector<HoistNode> nodes;
            std::unordered_map<HoistKey, W, HoistKeyHash> key_to_node;
            std::unordered_map<W, W> inst_to_node;
            for (const size_t bi : loop_indices) {
                const Block& b{f.blocks[bi]};
                for (const Words& ins : b.body) {
                    if (!HasResult(OpOf(ins)) || ins.size() < 4) continue;
                    bool is_sfu{false}, commute{false};
                    if (!is_hoist_op(ins, is_sfu, commute)) continue;
                    const W op{OpOf(ins)};
                    const size_t arg_start{op == static_cast<W>(Op::OpExtInst) ? size_t{5} : size_t{3}};
                    if (arg_start >= ins.size()) continue;
                    HoistKey hk;
                    hk.op = op;
                    hk.ty = ins[1];
                    hk.ext_op = (op == static_cast<W>(Op::OpExtInst)) ? ins[4] : 0u;
                    bool args_inv{true};
                    for (size_t ai = arg_start; ai < ins.size(); ++ai) {
                        const W aid{ins[ai]};
                        if (in_loop_defs.count(aid)) {
                            const auto nit{inst_to_node.find(aid)};
                            if (nit == inst_to_node.end()) { args_inv = false; break; }
                            hk.args.push_back({true, nit->second});
                        } else {
                            hk.args.push_back({false, aid});
                        }
                    }
                    if (!args_inv) continue;
                    if (commute && hk.args.size() == 2) {
                        const OpRef a{hk.args[0]}, c{hk.args[1]};
                        if (std::tie(c.is_node, c.val) < std::tie(a.is_node, a.val)) {
                            hk.args[0] = c;
                            hk.args[1] = a;
                        }
                    }
                    const W orig_id{ins[2]};
                    auto [kit, inserted] = key_to_node.emplace(hk, static_cast<W>(nodes.size()));
                    if (inserted) {
                        HoistNode hn;
                        hn.key = std::move(hk);
                        hn.is_sfu = is_sfu;
                        nodes.push_back(std::move(hn));
                    }
                    HoistNode& hn{nodes[kit->second]};
                    ++hn.count;
                    hn.orig_ids.push_back(orig_id);
                    if (f.no_contraction.count(orig_id)) {
                        hn.has_nc = true;
                        if (!hn.first_nc_orig) hn.first_nc_orig = orig_id;
                    }
                    inst_to_node[orig_id] = kit->second;
                }
            }
            if (nodes.empty()) continue;

            // Mark nodes consumed directly by non-hoisted instructions / Phis / terminators
            for (const Block& b : f.blocks) {
                if (b.gone) continue;
                for (const Words& ph : b.phis) {
                    for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                        if (const auto it{inst_to_node.find(ph[k])}; it != inst_to_node.end()) {
                            nodes[it->second].ext_used = true;
                        }
                    }
                }
                for (const Words& ins : b.body) {
                    const W res_id{(HasResult(OpOf(ins)) && ins.size() >= 3) ? ins[2] : 0u};
                    if (res_id && inst_to_node.count(res_id)) continue;
                    if (ins.empty() || !IdPos(ins.data(), pos)) continue;
                    for (const W p : pos) {
                        if (const auto it{inst_to_node.find(ins[p])}; it != inst_to_node.end()) {
                            nodes[it->second].ext_used = true;
                        }
                    }
                }
                if (!b.term.empty() && IdPos(b.term.data(), pos)) {
                    for (const W p : pos) {
                        if (const auto it{inst_to_node.find(b.term[p])}; it != inst_to_node.end()) {
                            nodes[it->second].ext_used = true;
                        }
                    }
                }
            }

            std::vector<W> roots;
            std::vector<int> root_scores(nodes.size(), 0);
            for (W ni = 0; ni < static_cast<W>(nodes.size()); ++ni) {
                if (!nodes[ni].ext_used) continue;
                bool any_sfu{false};
                W max_dup{0};
                std::unordered_set<W> vis;
                std::vector<W> sub_stk{ni};
                while (!sub_stk.empty()) {
                    const W cur{sub_stk.back()};
                    sub_stk.pop_back();
                    if (!vis.insert(cur).second) continue;
                    any_sfu = any_sfu || nodes[cur].is_sfu;
                    max_dup = std::max(max_dup, nodes[cur].count);
                    for (const OpRef& a : nodes[cur].key.args)
                        if (a.is_node) sub_stk.push_back(a.val);
                }
                if (any_sfu || nodes[ni].count >= 2 || max_dup >= 2) {
                    root_scores[ni] = (any_sfu ? 100000 : 0) + static_cast<int>(max_dup) * 100 +
                                      static_cast<int>(vis.size());
                    roots.push_back(ni);
                }
            }
            if (roots.empty()) continue;
            std::sort(roots.begin(), roots.end(), [&](W a, W b) {
                if (root_scores[a] != root_scores[b]) return root_scores[a] > root_scores[b];
                return a < b;
            });

            std::unordered_set<W> committed, live_outs;
            for (const W r_idx : roots) {
                std::vector<W> sub_stk{r_idx};
                std::unordered_set<W> sub_all, sub_ext;
                while (!sub_stk.empty()) {
                    const W cur{sub_stk.back()};
                    sub_stk.pop_back();
                    if (!sub_all.insert(cur).second) continue;
                    if (nodes[cur].ext_used && !live_outs.count(cur)) sub_ext.insert(cur);
                    for (const OpRef& a : nodes[cur].key.args)
                        if (a.is_node) sub_stk.push_back(a.val);
                }
                if (live_outs.size() + sub_ext.size() > kMaxHoistedLiveOuts) continue;
                if (enforce_vgpr_cap &&
                    loop_hoisted_total[hl] + live_outs.size() + sub_ext.size() >
                        kW82VgprLoopHoistCap) {
                    if (capped_out && loop_capped_reported.insert(hl).second) {
                        ++(*capped_out);
                    }
                    continue;
                }
                committed.insert(sub_all.begin(), sub_all.end());
                live_outs.insert(sub_ext.begin(), sub_ext.end());
            }
            if (committed.empty()) continue;
            if (enforce_vgpr_cap) {
                loop_hoisted_total[hl] += live_outs.size();
            }

            std::vector<W> ordered_commit(committed.begin(), committed.end());
            std::sort(ordered_commit.begin(), ordered_commit.end());
            std::unordered_map<W, W> node_id, repl;
            std::vector<Words> hoisted_ins;
            for (const W ni : ordered_commit) {
                const HoistNode& hn{nodes[ni]};
                const W new_id{(*f.bound)++};
                node_id[ni] = new_id;
                Words ins;
                const W nwords{static_cast<W>(
                    (hn.key.op == static_cast<W>(Op::OpExtInst) ? 5u : 3u) + hn.key.args.size())};
                ins.push_back((nwords << 16) | hn.key.op);
                ins.push_back(hn.key.ty);
                ins.push_back(new_id);
                if (hn.key.op == static_cast<W>(Op::OpExtInst)) {
                    ins.push_back(f.glsl_ext_id);
                    ins.push_back(hn.key.ext_op);
                }
                for (const OpRef& a : hn.key.args) {
                    ins.push_back(a.is_node ? node_id.at(a.val) : a.val);
                }
                hoisted_ins.push_back(std::move(ins));
                if (hn.has_nc) {
                    f.no_contraction.insert(new_id);
                    if (hn.first_nc_orig) f.copies[hn.first_nc_orig].push_back(new_id);
                }
                for (const W oid : hn.orig_ids) {
                    repl[oid] = new_id;
                    f.dropped.insert(oid);
                    ++total_hoisted;
                }
            }

            if (f.Jump(f.blocks[p_idx])) {
                auto& pbody = f.blocks[p_idx].body;
                pbody.insert(pbody.end(), std::make_move_iterator(hoisted_ins.begin()),
                             std::make_move_iterator(hoisted_ins.end()));
            } else {
                const W ph_lbl{(*f.bound)++};
                Block phb;
                phb.label = ph_lbl;
                phb.body = std::move(hoisted_ins);
                phb.term = Make(Op::OpBranch, {hl});
                f.Retarget(f.blocks[p_idx], hl, ph_lbl);
                Fn::RenamePred(head, pl, ph_lbl);
                f.blocks.insert(f.blocks.begin() + static_cast<std::ptrdiff_t>(h_idx), std::move(phb));
                f.at.clear();
                for (size_t i = 0; i < f.blocks.size(); ++i) f.at[f.blocks[i].label] = i;
            }
            for (const size_t bi : loop_indices) {
                Block& b{f.blocks[f.at[f.blocks[bi].label]]};
                std::erase_if(b.body, [&](const Words& ins) {
                    return HasResult(OpOf(ins)) && ins.size() >= 3 && repl.count(ins[2]) != 0;
                });
            }
            for (Block& b : f.blocks) {
                if (b.gone) continue;
                Fn::ReplaceUses(b, repl);
                for (Words& ph : b.phis)
                    for (size_t k = 3; k + 1 < ph.size(); k += 2)
                        if (const auto it{repl.find(ph[k])}; it != repl.end()) ph[k] = it->second;
            }
            pass_changed = true;
            break;
        }
        if (!pass_changed) break;
    }
    return total_hoisted;
}

namespace detail_w78 {

inline Words MakeStringOp(spv::Op op, const char* text) {
    const size_t len{std::strlen(text) + 1};
    const size_t nwords{(len + 3) / 4};
    Words w(1 + nwords, 0);
    w[0] = (static_cast<W>(1 + nwords) << 16) | static_cast<W>(op);
    std::memcpy(&w[1], text, len);
    return w;
}

inline W GetZeroOrUndef(Fn& f, W ty) {
    if (const auto it{f.zero_or_undef_of_type.find(ty)}; it != f.zero_or_undef_of_type.end()) {
        return it->second;
    }
    const W uid{(*f.bound)++};
    f.zero_or_undef_of_type[ty] = uid;
    f.add_undefs.emplace_back(ty, uid);
    return uid;
}

inline bool EnsureWaterfallConsts(Fn& f) {
    if (!f.bool_type || !f.u32_type) return false;
    if (!f.const_true) { f.const_true = (*f.bound)++; f.need_const_true = true; }
    if (!f.const_false) { f.const_false = (*f.bound)++; f.need_const_false = true; }
    if (!f.const_u32_3_id) { f.const_u32_3_id = (*f.bound)++; f.need_const_u32_3 = true; }
    return true;
}

inline bool IsRegionForbiddenOp(W raw_op) {
    using spv::Op;
    const Op op{static_cast<Op>(raw_op)};
    switch (op) {
    case Op::OpImageSampleImplicitLod:
    case Op::OpImageSampleDrefImplicitLod:
    case Op::OpImageSampleProjImplicitLod:
    case Op::OpImageSampleProjDrefImplicitLod:
    case Op::OpImageQueryLod:
    case Op::OpControlBarrier:
    case Op::OpMemoryBarrier:
    case Op::OpKill:
    case Op::OpDemoteToHelperInvocation:
    case Op::OpTerminateInvocation:
    case Op::OpReturn:
    case Op::OpReturnValue:
    case Op::OpFunctionCall:
    case Op::OpStore:
    case Op::OpImageWrite:
    case Op::OpAtomicStore:
    case Op::OpAtomicFAddEXT:
    case Op::OpGroupNonUniformQuadBroadcast:
    case Op::OpGroupNonUniformQuadSwap:
    case Op::OpGroupNonUniformBallotBitCount:
        return true;
    default:
        break;
    }
    if (raw_op >= static_cast<W>(Op::OpDPdx) && raw_op <= static_cast<W>(Op::OpFwidthCoarse)) return true;
    if (raw_op >= static_cast<W>(Op::OpAtomicLoad) && raw_op <= static_cast<W>(Op::OpAtomicXor)) return true;
    if (raw_op >= static_cast<W>(Op::OpGroupNonUniformElect) &&
        raw_op <= static_cast<W>(Op::OpGroupNonUniformLogicalXor)) return true;
    return false;
}

inline bool IsPureUniformPropOp(W raw_op) {
    using spv::Op;
    const Op op{static_cast<Op>(raw_op)};
    if (op == Op::OpBitcast || op == Op::OpCopyObject || op == Op::OpCompositeExtract ||
        op == Op::OpCompositeConstruct || op == Op::OpCompositeInsert || op == Op::OpSelect) {
        return true;
    }
    return (raw_op >= static_cast<W>(Op::OpConvertFToU) && raw_op <= static_cast<W>(Op::OpQuantizeToF16)) ||
           (raw_op >= static_cast<W>(Op::OpSNegate) && raw_op <= static_cast<W>(Op::OpSMulExtended)) ||
           (raw_op >= static_cast<W>(Op::OpAny) && raw_op <= static_cast<W>(Op::OpFUnordGreaterThanEqual)) ||
           (raw_op >= static_cast<W>(Op::OpShiftRightLogical) && raw_op <= static_cast<W>(Op::OpBitCount));
}

inline std::unordered_set<W> ComputeSubgroupUniformIds(const Fn& f) {
    using spv::Op;
    std::unordered_set<W> uni;
    for (const auto& [k, v] : f.int_const) uni.insert(k);
    for (const auto& [k, v] : f.f32_const) uni.insert(k);
    for (const auto& [k, v] : f.zero_or_undef_of_type) uni.insert(v);
    if (f.const_true) uni.insert(f.const_true);
    if (f.const_false) uni.insert(f.const_false);
    if (f.const_u32_3_id) uni.insert(f.const_u32_3_id);
    for (const W ubo : f.uniform_ubo_vars) uni.insert(ubo);

    std::vector<W> pos;
    for (int iter = 0; iter < 6; ++iter) {
        bool changed{false};
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            for (const Words& ins : b.body) {
                const W op{OpOf(ins)};
                if (!HasResult(op) || ins.size() < 4 || uni.count(ins[2])) continue;
                if (op == static_cast<W>(Op::OpLoad) && !(ins.size() > 4 && (ins[4] & 1u))) {
                    if (uni.count(ins[3])) { uni.insert(ins[2]); changed = true; }
                    continue;
                }
                if ((op == static_cast<W>(Op::OpAccessChain) || op == static_cast<W>(Op::OpInBoundsAccessChain)) &&
                    f.uniform_ubo_vars.count(ins[3])) {
                    bool ok{true};
                    for (size_t i = 4; i < ins.size(); ++i)
                        if (!uni.count(ins[i])) { ok = false; break; }
                    if (ok) { uni.insert(ins[2]); changed = true; }
                    continue;
                }
                if (op == static_cast<W>(Op::OpGroupNonUniformBroadcastFirst) ||
                    op == static_cast<W>(Op::OpGroupNonUniformAll) ||
                    op == static_cast<W>(Op::OpGroupNonUniformAny) ||
                    op == static_cast<W>(Op::OpGroupNonUniformElect)) {
                    uni.insert(ins[2]);
                    changed = true;
                    continue;
                }
                if (IsPureUniformPropOp(op) && IdPos(ins.data(), pos)) {
                    bool ok{true};
                    for (const W p : pos)
                        if (!uni.count(ins[p])) { ok = false; break; }
                    if (ok) { uni.insert(ins[2]); changed = true; }
                }
            }
        }
        if (!changed) break;
    }
    return uni;
}

struct DescriptorHoistSpec {
    bool active{};
    W arr_var{};
    W ptr_ty{};
    W sampled_ty{};
    W clamp_kind{};   // 0 = none, 1 = GLSL UMin, 2 = OpBitwiseAnd
    W clamp_bound{};
    std::unordered_set<W> dead_load_ids;
    std::unordered_set<W> dead_ptr_ids;
    std::unordered_set<W> dead_clamp_ids;
};

struct WaterfallSpec {
    size_t pre_idx{};
    std::vector<W> region_labels;   // ordered, region_labels[0] is Entry
    std::unordered_set<W> region_set;
    W exit_label{};
    W idx_id{};
    W idx_type{};
    DescriptorHoistSpec desc;
    size_t max_live_outs{16};
};

inline bool WrapRegionInWaterfall(Fn& f, const WaterfallSpec& spec) {
    using spv::Op;
    if (spec.region_labels.empty() || !f.at.count(spec.exit_label)) return false;
    const size_t exit_idx{f.at.at(spec.exit_label)};
    const W pre_label{f.blocks[spec.pre_idx].label};
    const W entry_label{spec.region_labels[0]};
    std::vector<W> tg, pos;

    // Collect defs inside R
    std::unordered_map<W, W> defs_in_R;
    for (const W l : spec.region_labels) {
        const Block& b{f.blocks[f.at.at(l)]};
        for (const Words& ph : b.phis)
            if (ph.size() >= 3) defs_in_R[ph[2]] = ph[1];
        for (const Words& ins : b.body)
            if (HasResult(OpOf(ins)) && ins.size() >= 3) defs_in_R[ins[2]] = ins[1];
    }

    // Collect exit predecessors in R
    std::vector<W> exit_preds;
    std::unordered_set<W> exit_pred_set;
    for (const W l : spec.region_labels) {
        const Block& b{f.blocks[f.at.at(l)]};
        f.Targets(b, tg);
        for (const W t : tg) {
            if (t == spec.exit_label) {
                if (exit_pred_set.insert(l).second) exit_preds.push_back(l);
                break;
            }
        }
    }
    if (exit_preds.empty()) return false;

    // Collect live-outs across R -> Exit Phis & direct outside uses
    struct WfOutSpec {
        W ty{};
        bool is_exit_phi{};
        size_t exit_phi_idx{};
        W direct_orig_id{};
        std::vector<std::pair<W, W>> r_pairs;   // (val, pred_in_R)
        W invariant_passthrough{};              // non-zero if all R preds pass exact same non-R value
    };
    std::vector<WfOutSpec> phi_outs;
    std::unordered_map<size_t, W> invariant_phi_passthrough;
    const Block& exit_blk{f.blocks[exit_idx]};
    for (size_t pi = 0; pi < exit_blk.phis.size(); ++pi) {
        const Words& ph{exit_blk.phis[pi]};
        if (ph.size() < 5) continue;
        std::vector<std::pair<W, W>> r_pairs;
        for (size_t k = 3; k + 1 < ph.size(); k += 2) {
            if (exit_pred_set.count(ph[k + 1])) r_pairs.emplace_back(ph[k], ph[k + 1]);
        }
        if (r_pairs.empty()) continue;
        bool all_same{true};
        const W v0{r_pairs[0].first};
        for (const auto& [v, p] : r_pairs)
            if (v != v0) { all_same = false; break; }
        if (all_same && !defs_in_R.count(v0)) {
            invariant_phi_passthrough[pi] = v0;
            continue;
        }
        if (f.ptr_types.count(ph[1])) return false;
        WfOutSpec o;
        o.ty = ph[1];
        o.is_exit_phi = true;
        o.exit_phi_idx = pi;
        o.r_pairs = std::move(r_pairs);
        phi_outs.push_back(std::move(o));
    }

    std::vector<W> direct_escaped;
    std::unordered_set<W> esc_seen;
    const auto note_esc = [&](W id) -> bool {
        if (!defs_in_R.count(id)) return true;
        if (f.ptr_types.count(defs_in_R[id])) return false;
        if (esc_seen.insert(id).second) direct_escaped.push_back(id);
        return true;
    };
    for (size_t bi = 0; bi < f.blocks.size(); ++bi) {
        const Block& b{f.blocks[bi]};
        if (b.gone || spec.region_set.count(b.label)) continue;
        for (const Words& ins : b.body) {
            if (ins.empty() || OpOf(ins) == static_cast<W>(Op::OpVariable)) continue;
            if (!IdPos(ins.data(), pos)) return false;
            for (const W p : pos)
                if (!note_esc(ins[p])) return false;
        }
        if (!b.term.empty()) {
            if (!IdPos(b.term.data(), pos)) return false;
            for (const W p : pos)
                if (!note_esc(b.term[p])) return false;
        }
        for (const Words& ph : b.phis) {
            for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                if (bi == exit_idx && exit_pred_set.count(ph[k + 1])) continue;
                if (!note_esc(ph[k])) return false;
            }
        }
    }
    if (phi_outs.size() + direct_escaped.size() > spec.max_live_outs) return false;
    if (!EnsureWaterfallConsts(f)) return false;

    bool needs_continue_wrap{false};
    for (const W l : spec.region_labels) {
        const Block& b{f.blocks[f.at.at(l)]};
        if (!b.merge.empty() && b.merge[1] != spec.exit_label && f.at.count(b.merge[1])) {
            const Block& mb{f.blocks[f.at.at(b.merge[1])]};
            if (mb.phis.empty() && mb.body.empty() && mb.merge.empty() &&
                OpOf(mb.term) == static_cast<W>(Op::OpUnreachable)) {
                needs_continue_wrap = true;
                break;
            }
        }
    }

    const std::unordered_set<W> global_uniform{ComputeSubgroupUniformIds(f)};
    const W wf_head{(*f.bound)++}, wf_try{(*f.bound)++}, wf_body_entry{(*f.bound)++};
    const W r_merge{(*f.bound)++}, wf_try_merge{(*f.bound)++}, wf_cont{(*f.bound)++}, wf_exit{(*f.bound)++};
    const W wf_r_loop{needs_continue_wrap ? (*f.bound)++ : 0u};
    const W wf_r_done{needs_continue_wrap ? (*f.bound)++ : 0u};
    const W wf_run_once{needs_continue_wrap ? (*f.bound)++ : 0u};
    const W wf_done{(*f.bound)++}, wf_done_next{(*f.bound)++};
    const W u_idx{(*f.bound)++}, wf_match{(*f.bound)++};

    std::vector<W> wf_out_ids, wf_out_next_ids, r_out_ids;
    std::vector<Words> r_merge_phis;
    const size_t total_outs{phi_outs.size() + direct_escaped.size()};
    wf_out_ids.reserve(total_outs);
    wf_out_next_ids.reserve(total_outs);
    r_out_ids.reserve(total_outs);

    for (const W eid : direct_escaped) {
        WfOutSpec o;
        o.ty = defs_in_R.at(eid);
        o.is_exit_phi = false;
        o.direct_orig_id = eid;
        phi_outs.push_back(std::move(o));
    }

    Block wf_head_blk, wf_try_blk, wf_body_entry_blk, wf_r_loop_blk, r_merge_blk, wf_r_done_blk,
          wf_try_merge_blk, wf_cont_blk, wf_exit_blk;
    wf_head_blk.label = wf_head;
    wf_try_blk.label = wf_try;
    wf_body_entry_blk.label = wf_body_entry;
    wf_r_loop_blk.label = wf_r_loop;
    r_merge_blk.label = r_merge;
    wf_r_done_blk.label = wf_r_done;
    wf_try_merge_blk.label = wf_try_merge;
    wf_cont_blk.label = wf_cont;
    wf_exit_blk.label = wf_exit;

    wf_head_blk.phis.push_back(
        Make(Op::OpPhi, {f.bool_type, wf_done, f.const_false, pre_label, wf_done_next, wf_cont}));
    for (size_t i = 0; i < phi_outs.size(); ++i) {
        const W ty{phi_outs[i].ty};
        const W w_out{(*f.bound)++}, w_next{(*f.bound)++};
        const W init_v{GetZeroOrUndef(f, ty)};
        wf_out_ids.push_back(w_out);
        wf_out_next_ids.push_back(w_next);
        wf_head_blk.phis.push_back(Make(Op::OpPhi, {ty, w_out, init_v, pre_label, w_next, wf_cont}));
    }
    wf_head_blk.merge = Make(Op::OpLoopMerge, {wf_exit, wf_cont, 0});
    wf_head_blk.term = Make(Op::OpBranchConditional, {wf_done, wf_exit, wf_try});

    wf_try_blk.body.push_back(Make(Op::OpGroupNonUniformBroadcastFirst,
                                   {spec.idx_type, u_idx, f.const_u32_3_id, spec.idx_id}));
    wf_try_blk.body.push_back(Make(Op::OpIEqual, {f.bool_type, wf_match, spec.idx_id, u_idx}));
    wf_try_blk.merge = Make(Op::OpSelectionMerge, {wf_try_merge, 0});
    wf_try_blk.term = Make(Op::OpBranchConditional, {wf_match, wf_body_entry, wf_try_merge});

    std::unordered_set<W> uniform_in_wf{global_uniform};
    uniform_in_wf.insert(u_idx);
    W u_tex_obj{0};
    if (spec.desc.active) {
        W u_arg{u_idx};
        if (spec.desc.clamp_kind == 1 && f.glsl_ext_id) {
            const W u_clamped{(*f.bound)++};
            wf_body_entry_blk.body.push_back(
                Make(Op::OpExtInst, {spec.idx_type, u_clamped, f.glsl_ext_id, 38u, u_idx, spec.desc.clamp_bound}));
            uniform_in_wf.insert(u_clamped);
            u_arg = u_clamped;
        } else if (spec.desc.clamp_kind == 2) {
            const W u_clamped{(*f.bound)++};
            wf_body_entry_blk.body.push_back(
                Make(Op::OpBitwiseAnd, {spec.idx_type, u_clamped, u_idx, spec.desc.clamp_bound}));
            uniform_in_wf.insert(u_clamped);
            u_arg = u_clamped;
        }
        const W u_ptr{(*f.bound)++};
        u_tex_obj = (*f.bound)++;
        wf_body_entry_blk.body.push_back(
            Make(Op::OpAccessChain, {spec.desc.ptr_ty, u_ptr, spec.desc.arr_var, u_arg}));
        wf_body_entry_blk.body.push_back(Make(Op::OpLoad, {spec.desc.sampled_ty, u_tex_obj, u_ptr}));
        uniform_in_wf.insert(u_ptr);
        uniform_in_wf.insert(u_tex_obj);
    }
    wf_body_entry_blk.term = Make(Op::OpBranch, {needs_continue_wrap ? wf_r_loop : entry_label});

    // Rewrite R internals: rename idx -> u_idx, erase dead NonUniform texture accesses, broadcast RO SSBO loads
    std::unordered_map<W, W> r_repl;
    r_repl[spec.idx_id] = u_idx;
    if (spec.desc.active) {
        for (const W dl : spec.desc.dead_load_ids) {
            r_repl[dl] = u_tex_obj;
            f.dropped.insert(dl);
        }
        for (const W dp : spec.desc.dead_ptr_ids) f.dropped.insert(dp);
        for (const W dc : spec.desc.dead_clamp_ids) f.dropped.insert(dc);
    }
    std::unordered_map<W, W> bcast_repl;
    for (const W l : spec.region_labels) {
        Block& b{f.blocks[f.at.at(l)]};
        if (spec.desc.active) {
            std::erase_if(b.body, [&](const Words& ins) {
                if (!HasResult(OpOf(ins)) || ins.size() < 3) return false;
                const W id{ins[2]};
                return spec.desc.dead_load_ids.count(id) || spec.desc.dead_ptr_ids.count(id) ||
                       spec.desc.dead_clamp_ids.count(id);
            });
        }
        Fn::ReplaceUses(b, r_repl);
        for (Words& ph : b.phis)
            for (size_t k = 3; k + 1 < ph.size(); k += 2)
                if (const auto it{r_repl.find(ph[k])}; it != r_repl.end()) ph[k] = it->second;
        if (l == entry_label) Fn::RenamePred(b, pre_label, needs_continue_wrap ? wf_r_loop : wf_body_entry);
        if (!b.merge.empty() && b.merge[1] == spec.exit_label) b.merge[1] = r_merge;
        f.Retarget(b, spec.exit_label, r_merge);
    }

    // Forward pass inside R for uniform_in_wf + OpGroupNonUniformBroadcastFirst on read-only SSBO loads
    std::unordered_set<W> ro_sb_ptrs_in_R;
    std::unordered_set<W> bcast_inst_ids;
    for (const W l : spec.region_labels) {
        Block& b{f.blocks[f.at.at(l)]};
        if (!bcast_repl.empty()) {
            Fn::ReplaceUses(b, bcast_repl);
            for (Words& ph : b.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2)
                    if (const auto it{bcast_repl.find(ph[k])}; it != bcast_repl.end()) ph[k] = it->second;
        }
        std::vector<Words> new_body;
        new_body.reserve(b.body.size());
        for (Words ins : b.body) {
            if (!bcast_repl.empty() && IdPos(ins.data(), pos)) {
                for (const W p : pos)
                    if (const auto it{bcast_repl.find(ins[p])}; it != bcast_repl.end()) ins[p] = it->second;
            }
            const W op{OpOf(ins)};
            const bool is_ac{op == static_cast<W>(Op::OpAccessChain) ||
                             op == static_cast<W>(Op::OpInBoundsAccessChain)};
            if (is_ac && ins.size() >= 5 && f.sb_vars.count(ins[3]) && f.nonwritable_vars.count(ins[3])) {
                bool all_uni{true};
                for (size_t ai = 4; ai < ins.size(); ++ai)
                    if (!uniform_in_wf.count(ins[ai])) { all_uni = false; break; }
                if (all_uni) {
                    ro_sb_ptrs_in_R.insert(ins[2]);
                    uniform_in_wf.insert(ins[2]);
                }
            } else if (op == static_cast<W>(Op::OpLoad) && ins.size() >= 4 &&
                       !(ins.size() > 4 && (ins[4] & 1u)) && ro_sb_ptrs_in_R.count(ins[3]) &&
                       f.sg_broadcast_types.count(ins[1])) {
                const W ld_id{ins[2]}, ty{ins[1]};
                const W bc_id{(*f.bound)++};
                new_body.push_back(std::move(ins));
                new_body.push_back(Make(Op::OpGroupNonUniformBroadcastFirst,
                                        {ty, bc_id, f.const_u32_3_id, ld_id}));
                bcast_repl[ld_id] = bc_id;
                bcast_inst_ids.insert(bc_id);
                uniform_in_wf.insert(bc_id);
                continue;
            } else if (HasResult(op) && ins.size() >= 4 && IsPureUniformPropOp(op) && IdPos(ins.data(), pos)) {
                bool all_uni{true};
                for (const W p : pos)
                    if (!uniform_in_wf.count(ins[p])) { all_uni = false; break; }
                if (all_uni) uniform_in_wf.insert(ins[2]);
            }
            new_body.push_back(std::move(ins));
        }
        b.body = std::move(new_body);
        if (!bcast_repl.empty() && !b.term.empty() && IdPos(b.term.data(), pos)) {
            for (const W p : pos)
                if (const auto it{bcast_repl.find(b.term[p])}; it != bcast_repl.end()) b.term[p] = it->second;
        }
    }
    if (!bcast_repl.empty()) {
        for (const W l : spec.region_labels) {
            Block& b{f.blocks[f.at.at(l)]};
            for (Words& ph : b.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2)
                    if (const auto it{bcast_repl.find(ph[k])}; it != bcast_repl.end()) ph[k] = it->second;
            for (Words& ins : b.body) {
                if (HasResult(OpOf(ins)) && ins.size() >= 3 && bcast_inst_ids.count(ins[2])) continue;
                if (IdPos(ins.data(), pos)) {
                    for (const W p : pos)
                        if (const auto it{bcast_repl.find(ins[p])}; it != bcast_repl.end()) ins[p] = it->second;
                }
            }
            if (!b.term.empty() && IdPos(b.term.data(), pos)) {
                for (const W p : pos)
                    if (const auto it{bcast_repl.find(b.term[p])}; it != bcast_repl.end()) b.term[p] = it->second;
            }
        }
    }

    const auto remap_r_val = [&](W v) -> W {
        if (const auto it{r_repl.find(v)}; it != r_repl.end()) v = it->second;
        if (const auto it2{bcast_repl.find(v)}; it2 != bcast_repl.end()) v = it2->second;
        return v;
    };

    // Build R_Merge Phis & WF_TryMerge Phis
    if (needs_continue_wrap) {
        wf_r_loop_blk.phis.push_back(
            Make(Op::OpPhi, {f.bool_type, wf_run_once, f.const_true, wf_body_entry, f.const_false, r_merge}));
    }
    for (size_t i = 0; i < phi_outs.size(); ++i) {
        const W ty{phi_outs[i].ty};
        W r_out{0};
        if (phi_outs[i].is_exit_phi) {
            const auto& pairs{phi_outs[i].r_pairs};
            if (pairs.size() == 1) {
                r_out = remap_r_val(pairs[0].first);
            } else {
                const W v0{remap_r_val(pairs[0].first)};
                bool same{true};
                for (const auto& [v, p] : pairs)
                    if (remap_r_val(v) != v0) { same = false; break; }
                if (same && !defs_in_R.count(v0)) {
                    r_out = v0;
                } else {
                    r_out = (*f.bound)++;
                    Words ph{0, ty, r_out};
                    for (const auto& [v, p] : pairs) {
                        ph.push_back(remap_r_val(v));
                        ph.push_back(p);
                    }
                    ph[0] = (static_cast<W>(ph.size()) << 16) | static_cast<W>(Op::OpPhi);
                    r_merge_blk.phis.push_back(std::move(ph));
                }
            }
        } else {
            r_out = remap_r_val(phi_outs[i].direct_orig_id);
        }
        r_out_ids.push_back(r_out);
        if (needs_continue_wrap) {
            const W r_hdr_v{(*f.bound)++};
            wf_r_loop_blk.phis.push_back(
                Make(Op::OpPhi, {ty, r_hdr_v, GetZeroOrUndef(f, ty), wf_body_entry, r_out, r_merge}));
            wf_try_merge_blk.phis.push_back(
                Make(Op::OpPhi, {ty, wf_out_next_ids[i], wf_out_ids[i], wf_try, r_hdr_v, wf_r_done}));
        } else {
            wf_try_merge_blk.phis.push_back(
                Make(Op::OpPhi, {ty, wf_out_next_ids[i], wf_out_ids[i], wf_try, r_out, r_merge}));
        }
    }
    if (needs_continue_wrap) {
        wf_r_loop_blk.merge = Make(Op::OpLoopMerge, {wf_r_done, r_merge, 0});
        wf_r_loop_blk.term = Make(Op::OpBranchConditional, {wf_run_once, entry_label, wf_r_done});
        r_merge_blk.term = Make(Op::OpBranch, {wf_r_loop});
        wf_r_done_blk.term = Make(Op::OpBranch, {wf_try_merge});
        wf_try_merge_blk.phis.push_back(
            Make(Op::OpPhi, {f.bool_type, wf_done_next, f.const_false, wf_try, f.const_true, wf_r_done}));
    } else {
        wf_try_merge_blk.phis.push_back(
            Make(Op::OpPhi, {f.bool_type, wf_done_next, f.const_false, wf_try, f.const_true, r_merge}));
        r_merge_blk.term = Make(Op::OpBranch, {wf_try_merge});
    }
    wf_try_merge_blk.term = Make(Op::OpBranch, {wf_cont});
    wf_cont_blk.term = Make(Op::OpBranch, {wf_head});
    wf_exit_blk.term = Make(Op::OpBranch, {spec.exit_label});

    // Update exit_blk Phis & outside direct escaped uses
    std::unordered_map<W, W> phi_out_by_idx;
    for (size_t i = 0; i < phi_outs.size(); ++i)
        if (phi_outs[i].is_exit_phi) phi_out_by_idx[phi_outs[i].exit_phi_idx] = wf_out_ids[i];
    std::unordered_map<W, W> outside_repl;
    for (size_t i = 0; i < phi_outs.size(); ++i)
        if (!phi_outs[i].is_exit_phi) outside_repl[phi_outs[i].direct_orig_id] = wf_out_ids[i];

    std::unordered_map<W, W> exit_single_phis;
    {
        Block& ex{f.blocks[exit_idx]};
        std::vector<Words> kept_phis;
        for (size_t pi = 0; pi < ex.phis.size(); ++pi) {
            const Words& ph{ex.phis[pi]};
            const auto out_it{phi_out_by_idx.find(pi)};
            const auto inv_it{invariant_phi_passthrough.find(pi)};
            if (out_it == phi_out_by_idx.end() && inv_it == invariant_phi_passthrough.end()) {
                kept_phis.push_back(ph);
                continue;
            }
            Words np{0, ph[1], ph[2]};
            for (size_t k = 3; k + 1 < ph.size(); k += 2) {
                if (!exit_pred_set.count(ph[k + 1])) np.push_back(ph[k]), np.push_back(ph[k + 1]);
            }
            const W incoming_v{out_it != phi_out_by_idx.end() ? out_it->second : inv_it->second};
            np.push_back(incoming_v);
            np.push_back(wf_exit);
            if (np.size() == 5) {
                exit_single_phis[np[2]] = np[3];
                outside_repl[np[2]] = np[3];
                f.dropped.insert(np[2]);
            } else {
                np[0] = (static_cast<W>(np.size()) << 16) | static_cast<W>(Op::OpPhi);
                kept_phis.push_back(std::move(np));
            }
        }
        ex.phis = std::move(kept_phis);
    }

    if (!outside_repl.empty()) {
        for (auto& [k, v] : outside_repl) {
            W cur{v};
            for (int h = 0; h < 16; ++h) {
                const auto it{exit_single_phis.find(cur)};
                if (it == exit_single_phis.end() || it->second == cur) break;
                cur = it->second;
            }
            v = cur;
        }
        for (Block& b : f.blocks) {
            if (b.gone || spec.region_set.count(b.label)) continue;
            Fn::ReplaceUses(b, outside_repl);
            for (Words& ph : b.phis)
                for (size_t k = 3; k + 1 < ph.size(); k += 2)
                    if (const auto it{outside_repl.find(ph[k])}; it != outside_repl.end()) ph[k] = it->second;
        }
    }

    f.Retarget(f.blocks[spec.pre_idx], entry_label, wf_head);

    // Move R blocks + new WF blocks contiguously right after Pre
    std::vector<Block> seq;
    seq.reserve(spec.region_labels.size() + 9);
    seq.push_back(std::move(wf_head_blk));
    seq.push_back(std::move(wf_try_blk));
    seq.push_back(std::move(wf_body_entry_blk));
    if (needs_continue_wrap) seq.push_back(std::move(wf_r_loop_blk));
    for (const W l : spec.region_labels) seq.push_back(std::move(f.blocks[f.at.at(l)]));
    seq.push_back(std::move(r_merge_blk));
    if (needs_continue_wrap) seq.push_back(std::move(wf_r_done_blk));
    seq.push_back(std::move(wf_try_merge_blk));
    seq.push_back(std::move(wf_cont_blk));
    seq.push_back(std::move(wf_exit_blk));

    std::vector<Block> rebuilt;
    rebuilt.reserve(f.blocks.size() + 9);
    for (size_t i = 0; i < f.blocks.size(); ++i) {
        if (spec.region_set.count(f.blocks[i].label)) continue;
        rebuilt.push_back(std::move(f.blocks[i]));
        if (i == spec.pre_idx) {
            for (Block& sb : seq) rebuilt.push_back(std::move(sb));
        }
    }
    f.blocks = std::move(rebuilt);
    f.loop_special.insert(wf_exit);
    f.loop_special.insert(wf_cont);
    if (needs_continue_wrap) {
        f.loop_special.insert(wf_r_done);
        f.loop_special.insert(r_merge);
    }
    f.at.clear();
    for (size_t i = 0; i < f.blocks.size(); ++i) f.at[f.blocks[i].label] = i;
    return true;
}

inline void MarkStripNonUniformIfUnused(Fn& f, W idx_id, const std::unordered_set<W>& erased_ptrs,
                                        const std::unordered_set<W>& erased_clamps) {
    if (!f.nonuniform_ids.count(idx_id)) return;
    std::vector<W> pos;
    for (const Block& b : f.blocks) {
        if (b.gone) continue;
        for (const Words& ins : b.body) {
            const W op{OpOf(ins)};
            if ((op == static_cast<W>(spv::Op::OpAccessChain) ||
                 op == static_cast<W>(spv::Op::OpInBoundsAccessChain) ||
                 op == static_cast<W>(spv::Op::OpImageTexelPointer)) &&
                HasResult(op) && ins.size() >= 4 && f.nonuniform_ids.count(ins[2]) &&
                !erased_ptrs.count(ins[2])) {
                for (size_t i = 3; i < ins.size(); ++i)
                    if (ins[i] == idx_id) return;
            }
            if ((op == static_cast<W>(spv::Op::OpExtInst) || op == static_cast<W>(spv::Op::OpBitwiseAnd)) &&
                HasResult(op) && ins.size() >= 5 && f.nonuniform_ids.count(ins[2]) &&
                !erased_clamps.count(ins[2]) && IdPos(ins.data(), pos)) {
                for (const W p : pos)
                    if (ins[p] == idx_id) return;
            }
        }
    }
    f.strip_nonuniform.insert(idx_id);
}

inline bool ValidateSingleEntrySingleExit(const Fn& f, size_t pre_idx, W entry_label, W exit_label,
                                          std::vector<W>& out_labels, std::unordered_set<W>& out_set) {
    std::vector<W> tg;
    out_labels.clear();
    out_set.clear();
    out_set.insert(entry_label);
    std::vector<W> stack{entry_label};
    while (!stack.empty()) {
        const W bl{stack.back()};
        stack.pop_back();
        const auto bit{f.at.find(bl)};
        if (bit == f.at.end() || f.blocks[bit->second].gone) return false;
        const Block& b{f.blocks[bit->second]};
        if (!b.merge.empty()) {
            const W mg{b.merge[1]};
            if (f.Loop(b)) {
                const W ct{b.merge.size() >= 3 ? b.merge[2] : 0u};
                if (!ct || mg == exit_label || ct == exit_label) return false;
                if (!f.at.count(mg) || !f.at.count(ct)) return false;
                if (out_set.insert(mg).second) stack.push_back(mg);
                if (out_set.insert(ct).second) stack.push_back(ct);
            } else {
                if (mg != exit_label) {
                    if (!f.at.count(mg)) return false;
                    if (out_set.insert(mg).second) stack.push_back(mg);
                }
            }
        }
        f.Targets(b, tg);
        const bool is_empty_unreach{b.phis.empty() && b.body.empty() && b.merge.empty() &&
                                    OpOf(b.term) == static_cast<W>(spv::Op::OpUnreachable)};
        if (tg.empty() && !is_empty_unreach) return false;   // OpReturn / OpKill inside region
        for (const W t : tg) {
            if (t == exit_label) continue;
            if (!f.at.count(t) || f.blocks[f.at.at(t)].gone) return false;
            if (out_set.insert(t).second) stack.push_back(t);
        }
        if (f.Cond(b) && tg.size() == 2 && tg[0] == exit_label && tg[1] == exit_label) return false;
    }
    const W pre_label{f.blocks[pre_idx].label};
    for (size_t i = 0; i < f.blocks.size(); ++i) {
        const Block& b{f.blocks[i]};
        if (b.gone) continue;
        if (out_set.count(b.label)) {
            out_labels.push_back(b.label);
            if (!b.merge.empty()) {
                if (f.Loop(b)) {
                    if (!out_set.count(b.merge[1]) || !out_set.count(b.merge[2])) return false;
                } else {
                    if (b.merge[1] != exit_label && !out_set.count(b.merge[1])) return false;
                }
            }
            for (const Words& ins : b.body) {
                if (IsRegionForbiddenOp(OpOf(ins))) return false;
                if (!IdPos(ins.data(), tg) && OpOf(ins) != static_cast<W>(spv::Op::OpVariable)) return false;
            }
            continue;
        }
        f.Targets(b, tg);
        for (const W t : tg) {
            if (out_set.count(t) && (b.label != pre_label || t != entry_label)) return false;
        }
        if (!b.merge.empty() && (out_set.count(b.merge[1]) || (f.Loop(b) && out_set.count(b.merge[2])))) {
            return false;
        }
    }
    if (out_labels.empty() || out_labels[0] != entry_label) return false;
    return true;
}

} // namespace detail_w78

/// Pillar 2A (mode bit 12): Collapse >= 4 identical NonUniform UniformConstant descriptor array loads
/// inside a derivative-free single-entry/single-exit selection region into 1 BroadcastFirst waterfall.
inline bool CollapseNonUniformRegionRun(Fn& f, std::unordered_set<W>& tried_headers) {
    using spv::Op;
    using namespace detail_w78;
    std::unordered_map<W, const Words*> defs;
    std::unordered_map<W, W> def_blk;
    std::unordered_map<W, W> use_counts;
    std::vector<W> pos;
    for (const Block& b : f.blocks) {
        if (b.gone) continue;
        for (const Words& ph : b.phis)
            if (ph.size() >= 3) defs[ph[2]] = &ph, def_blk[ph[2]] = b.label;
        for (const Words& ins : b.body) {
            if (HasResult(OpOf(ins)) && ins.size() >= 3) defs[ins[2]] = &ins, def_blk[ins[2]] = b.label;
            if (!ins.empty() && IdPos(ins.data(), pos))
                for (const W p : pos) ++use_counts[ins[p]];
        }
        if (!b.term.empty() && IdPos(b.term.data(), pos))
            for (const W p : pos) ++use_counts[b.term[p]];
        for (const Words& ph : b.phis)
            for (size_t k = 3; k + 1 < ph.size(); k += 2) ++use_counts[ph[k]];
    }

    for (size_t hi = 0; hi < f.blocks.size(); ++hi) {
        const Block& h{f.blocks[hi]};
        if (h.gone || !f.Sel(h) || !f.Cond(h) || h.merge.size() < 2 || tried_headers.count(h.label)) continue;
        const W ml{h.merge[1]};
        if (!f.at.count(ml) || f.at.at(ml) <= hi) continue;
        const bool t_enters{h.term[3] == ml && h.term[2] != ml};
        const bool f_enters{h.term[2] == ml && h.term[3] != ml};
        if (!t_enters && !f_enters) continue;
        const W entry_lbl{t_enters ? h.term[2] : h.term[3]};
        if (!f.at.count(entry_lbl) || f.at.at(entry_lbl) <= hi) continue;

        std::vector<W> r_labels;
        std::unordered_set<W> r_set;
        if (!ValidateSingleEntrySingleExit(f, hi, entry_lbl, ml, r_labels, r_set)) continue;

        struct NuMatch {
            W arr_var{}, raw_idx{}, clamp_kind{}, clamp_bound{}, ptr_ty{}, sampled_ty{};
            bool operator==(const NuMatch&) const = default;
        };
        struct NuMatchHash {
            size_t operator()(const NuMatch& m) const {
                std::uint64_t x{m.arr_var ^ (static_cast<std::uint64_t>(m.raw_idx) << 32)};
                x ^= static_cast<std::uint64_t>(m.clamp_kind) * 0x9e3779b97f4a7c15ULL;
                x ^= static_cast<std::uint64_t>(m.clamp_bound) * 0xbf58476d1ce4e5b9ULL;
                return static_cast<size_t>(x ^ (x >> 31));
            }
        };
        struct NuSite { W load_id{}, ptr_id{}, clamp_id{}; };
        std::unordered_map<NuMatch, std::vector<NuSite>, NuMatchHash> groups;

        for (const W bl : r_labels) {
            const Block& b{f.blocks[f.at.at(bl)]};
            for (const Words& ins : b.body) {
                if (OpOf(ins) != static_cast<W>(Op::OpLoad) || ins.size() < 4) continue;
                const W ld_id{ins[2]}, ptr_id{ins[3]};
                const auto pit{defs.find(ptr_id)};
                if (pit == defs.end()) continue;
                const Words& pins{*pit->second};
                const W pop{OpOf(pins)};
                if ((pop != static_cast<W>(Op::OpAccessChain) &&
                     pop != static_cast<W>(Op::OpInBoundsAccessChain)) ||
                    pins.size() != 5) continue;
                const W arr_var{pins[3]}, idx_expr{pins[4]};
                const auto rit{f.ro_var_ptrs.find(arr_var)};
                if (rit == f.ro_var_ptrs.end() ||
                    rit->second.first != static_cast<W>(spv::StorageClass::UniformConstant)) continue;
                if (!f.nonuniform_ids.count(ld_id) && !f.nonuniform_ids.count(ptr_id)) continue;

                W raw_idx{idx_expr}, clamp_kind{0}, clamp_bound{0}, clamp_id{0};
                if (const auto cit{defs.find(idx_expr)}; cit != defs.end()) {
                    const Words& cins{*cit->second};
                    const W cop{OpOf(cins)};
                    if (cop == static_cast<W>(Op::OpExtInst) && f.glsl_ext_id && cins.size() == 7 &&
                        cins[3] == f.glsl_ext_id && cins[4] == 38u /* UMin */) {
                        if (f.int_const.count(cins[6])) {
                            raw_idx = cins[5]; clamp_kind = 1; clamp_bound = cins[6]; clamp_id = idx_expr;
                        } else if (f.int_const.count(cins[5])) {
                            raw_idx = cins[6]; clamp_kind = 1; clamp_bound = cins[5]; clamp_id = idx_expr;
                        }
                    } else if (cop == static_cast<W>(Op::OpBitwiseAnd) && cins.size() == 5) {
                        if (f.int_const.count(cins[4])) {
                            raw_idx = cins[3]; clamp_kind = 2; clamp_bound = cins[4]; clamp_id = idx_expr;
                        } else if (f.int_const.count(cins[3])) {
                            raw_idx = cins[4]; clamp_kind = 2; clamp_bound = cins[3]; clamp_id = idx_expr;
                        }
                    }
                }
                if (const auto rdb{def_blk.find(raw_idx)}; rdb != def_blk.end() && r_set.count(rdb->second)) {
                    continue;   // idx must dominate WF_Head
                }
                NuMatch key{arr_var, raw_idx, clamp_kind, clamp_bound, pins[1], ins[1]};
                groups[key].push_back({ld_id, ptr_id, clamp_id});
            }
        }
        if (groups.empty()) continue;

        const NuMatch* best_key{nullptr};
        size_t best_count{0};
        for (const auto& [k, sites] : groups) {
            if (sites.size() >= 4 && sites.size() > best_count) {
                best_count = sites.size();
                best_key = &k;
            }
        }
        if (!best_key) continue;

        W idx_type{f.u32_type};
        if (const auto idit{defs.find(best_key->raw_idx)}; idit != defs.end() && idit->second->size() >= 2) {
            idx_type = (*idit->second)[1];
        }
        if (!idx_type || !f.sg_broadcast_types.count(idx_type)) continue;

        std::unordered_map<W, size_t> ptr_erased_uses, clamp_erased_uses;
        DescriptorHoistSpec dspec;
        dspec.active = true;
        dspec.arr_var = best_key->arr_var;
        dspec.ptr_ty = best_key->ptr_ty;
        dspec.sampled_ty = best_key->sampled_ty;
        dspec.clamp_kind = best_key->clamp_kind;
        dspec.clamp_bound = best_key->clamp_bound;
        for (const NuSite& s : groups[*best_key]) {
            if (dspec.dead_load_ids.insert(s.load_id).second && r_set.count(def_blk[s.ptr_id])) {
                ++ptr_erased_uses[s.ptr_id];
            }
        }
        for (const auto& [pid, cnt] : ptr_erased_uses) {
            if (use_counts[pid] == cnt) {
                dspec.dead_ptr_ids.insert(pid);
                const Words& pins{*defs[pid]};
                if (best_key->clamp_kind && r_set.count(def_blk[pins[4]])) {
                    ++clamp_erased_uses[pins[4]];
                }
            }
        }
        for (const auto& [cid, cnt] : clamp_erased_uses) {
            if (use_counts[cid] == cnt) dspec.dead_clamp_ids.insert(cid);
        }

        tried_headers.insert(h.label);
        WaterfallSpec ws;
        ws.pre_idx = hi;
        ws.region_labels = std::move(r_labels);
        ws.region_set = std::move(r_set);
        ws.exit_label = ml;
        ws.idx_id = best_key->raw_idx;
        ws.idx_type = idx_type;
        ws.desc = std::move(dspec);
        ws.max_live_outs = 16;
        if (WrapRegionInWaterfall(f, ws)) {
            MarkStripNonUniformIfUnused(f, ws.idx_id, ws.desc.dead_ptr_ids, ws.desc.dead_clamp_ids);
            return true;
        }
    }
    return false;
}

/// Pillar 2B (mode bit 12 + allow_light_loop_wf): Promotes PBR light-loop indexed ssbo1 loads
/// to subgroup-uniform scalar u# registers by wrapping the light body from after %light_idx -> %C.
inline bool PromoteLightLoopWaterfallRun(Fn& f, std::unordered_set<W>& tried_loops) {
    using spv::Op;
    using namespace detail_w78;
    const std::unordered_set<W> global_uni{ComputeSubgroupUniformIds(f)};
    std::vector<W> tg, pos;

    for (size_t hi = 0; hi < f.blocks.size(); ++hi) {
        const Block& head{f.blocks[hi]};
        if (head.gone || !f.Loop(head) || head.merge.size() < 3 || tried_loops.count(head.label)) continue;
        const W mgl{head.merge[1]}, ctl{head.merge[2]};
        const auto ct_it{f.at.find(ctl)}, mg_it{f.at.find(mgl)};
        if (ct_it == f.at.end() || mg_it == f.at.end() || ct_it->second <= hi ||
            ct_it->second >= mg_it->second) {
            continue;
        }

        // Collect all blocks in loop to inspect for forbidden ops
        std::unordered_set<W> loop_set{head.label};
        std::vector<W> stack{head.label};
        bool loop_clean{true};
        while (!stack.empty() && loop_clean) {
            const W bl{stack.back()};
            stack.pop_back();
            const Block& b{f.blocks[f.at[bl]]};
            if (bl != head.label && f.Loop(b)) { loop_clean = false; break; }
            for (const Words& ins : b.body) {
                const W raw{OpOf(ins)};
                const Op op{static_cast<Op>(raw)};
                if (IsRegionForbiddenOp(raw) ||
                    (op >= Op::OpImageSampleImplicitLod && op <= Op::OpImage) ||
                    op == Op::OpSampledImage || op == Op::OpImageSparseTexelsResident) {
                    loop_clean = false;
                    break;
                }
            }
            f.Targets(b, tg);
            for (const W t : tg) {
                if (t == mgl) continue;
                const auto it{f.at.find(t)};
                if (it == f.at.end() || f.blocks[it->second].gone) { loop_clean = false; break; }
                if (loop_set.insert(t).second) stack.push_back(t);
            }
        }
        if (!loop_clean) continue;

        std::unordered_map<W, const Words*> defs;
        std::unordered_map<W, W> def_blk;
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            for (const Words& ph : b.phis)
                if (ph.size() >= 3) defs[ph[2]] = &ph, def_blk[ph[2]] = b.label;
            for (const Words& ins : b.body)
                if (HasResult(OpOf(ins)) && ins.size() >= 3) defs[ins[2]] = &ins, def_blk[ins[2]] = b.label;
        }

        // Find scalar u32 OpLoad (%light_idx) from read-only SSBO inside a non-header, non-continue loop block
        for (const W b_load_lbl : loop_set) {
            if (b_load_lbl == head.label || b_load_lbl == ctl || tried_loops.count(head.label)) continue;
            const size_t b_load_idx{f.at[b_load_lbl]};
            Block& b_load{f.blocks[b_load_idx]};
            if (b_load.gone || (!b_load.merge.empty() && f.Loop(b_load))) continue;
            // Must be single-entry into downstream region up to ctl (after b_load)
            std::vector<W> down_labels;
            std::unordered_set<W> down_set;
            std::vector<W> b_tg;
            f.Targets(b_load, b_tg);
            if (b_tg.empty() || (f.Cond(b_load) && b_tg.size() == 2 && b_tg[0] == ctl && b_tg[1] == ctl)) {
                continue;
            }
            bool down_ok{true};
            for (const W dt : b_tg) {
                if (dt == ctl) continue;
                if (!f.at.count(dt)) { down_ok = false; break; }
                if (down_set.insert(dt).second) {
                    std::vector<W> d_stk{dt};
                    while (!d_stk.empty() && down_ok) {
                        const W bl{d_stk.back()};
                        d_stk.pop_back();
                        const Block& db{f.blocks[f.at[bl]]};
                        if (bl == ctl || bl == mgl || f.Loop(db)) { down_ok = false; break; }
                        if (!db.merge.empty()) {
                            const W mg{db.merge[1]};
                            if (mg != ctl) {
                                if (!f.at.count(mg)) { down_ok = false; break; }
                                if (down_set.insert(mg).second) d_stk.push_back(mg);
                            }
                        }
                        f.Targets(db, tg);
                        const bool is_empty_unreach{db.phis.empty() && db.body.empty() && db.merge.empty() &&
                                                    OpOf(db.term) == static_cast<W>(Op::OpUnreachable)};
                        if ((tg.empty() && !is_empty_unreach) ||
                            (f.Cond(db) && tg.size() == 2 && tg[0] == ctl && tg[1] == ctl)) {
                            down_ok = false;
                            break;
                        }
                        for (const W t2 : tg) {
                            if (t2 == ctl) continue;
                            if (t2 == mgl || !f.at.count(t2)) { down_ok = false; break; }
                            if (down_set.insert(t2).second) d_stk.push_back(t2);
                        }
                    }
                }
            }
            if (!down_ok) continue;
            if (!b_load.merge.empty() && b_load.merge[1] != ctl && !down_set.count(b_load.merge[1])) {
                continue;
            }
            // Verify single-entry into down_set via b_load
            for (const Block& qb : f.blocks) {
                if (qb.gone || down_set.count(qb.label) || qb.label == b_load_lbl) continue;
                f.Targets(qb, tg);
                for (const W t : tg)
                    if (down_set.count(t)) { down_ok = false; break; }
                if (!qb.merge.empty() && (down_set.count(qb.merge[1]) || (f.Loop(qb) && down_set.count(qb.merge[2])))) {
                    down_ok = false;
                }
                if (!down_ok) break;
            }
            if (!down_ok) continue;

            // Find last candidate SSBO light_idx load inside b_load driving >= 4 SSBO loads (>= 12 words)
            for (size_t si = 0; si < b_load.body.size(); ++si) {
                const Words& lins{b_load.body[si]};
                if (OpOf(lins) != static_cast<W>(Op::OpLoad) || lins.size() < 4 || lins[1] != f.u32_type) {
                    continue;
                }
                const auto pit{defs.find(lins[3])};
                if (pit == defs.end()) continue;
                const Words& pins{*pit->second};
                const W pop{OpOf(pins)};
                if ((pop != static_cast<W>(Op::OpAccessChain) &&
                     pop != static_cast<W>(Op::OpInBoundsAccessChain)) ||
                    pins.size() < 5 || !f.sb_vars.count(pins[3]) || !f.nonwritable_vars.count(pins[3])) {
                    continue;
                }
                const W cand_idx{lins[2]};

                // Simulate forward subgroup uniformity in {b_load tail .. down_set} from cand_idx + global_uni
                std::unordered_set<W> sim_uni{global_uni};
                sim_uni.insert(cand_idx);
                std::unordered_set<W> sim_ptrs;
                int driven_loads{0}, driven_words{0};
                const auto check_inst_uni = [&](const Words& ins) {
                    const W op{OpOf(ins)};
                    const bool is_ac{op == static_cast<W>(Op::OpAccessChain) ||
                                     op == static_cast<W>(Op::OpInBoundsAccessChain)};
                    if (is_ac && ins.size() >= 5 && f.sb_vars.count(ins[3]) &&
                        f.nonwritable_vars.count(ins[3])) {
                        bool ok{true};
                        for (size_t ai = 4; ai < ins.size(); ++ai)
                            if (!sim_uni.count(ins[ai])) { ok = false; break; }
                        if (ok) { sim_ptrs.insert(ins[2]); sim_uni.insert(ins[2]); }
                    } else if (op == static_cast<W>(Op::OpLoad) && ins.size() >= 4 &&
                               !(ins.size() > 4 && (ins[4] & 1u)) && sim_ptrs.count(ins[3]) &&
                               f.sg_broadcast_types.count(ins[1])) {
                        ++driven_loads;
                        const auto tw_it{f.sg_type_words.find(ins[1])};
                        driven_words += static_cast<int>(tw_it != f.sg_type_words.end() ? tw_it->second : 1u);
                        sim_uni.insert(ins[2]);
                    } else if (HasResult(op) && ins.size() >= 4 && IsPureUniformPropOp(op) &&
                               IdPos(ins.data(), pos)) {
                        bool ok{true};
                        for (const W p : pos)
                            if (!sim_uni.count(ins[p])) { ok = false; break; }
                        if (ok) sim_uni.insert(ins[2]);
                    }
                };
                for (size_t ti = si + 1; ti < b_load.body.size(); ++ti) check_inst_uni(b_load.body[ti]);
                for (const Block& b : f.blocks) {
                    if (b.gone || !down_set.count(b.label)) continue;
                    for (const Words& ins : b.body) check_inst_uni(ins);
                }
                if (driven_loads < 4 || driven_words < 12) continue;

                // Split b_load after instruction si -> new Entry block inherits tail + merge + term
                tried_loops.insert(head.label);
                Fn saved_f{f};
                const W saved_bound{*f.bound};
                const W entry_lbl{(*f.bound)++};
                Block entry_blk;
                entry_blk.label = entry_lbl;
                if (si + 1 < b_load.body.size()) {
                    entry_blk.body.assign(std::make_move_iterator(b_load.body.begin() + si + 1),
                                          std::make_move_iterator(b_load.body.end()));
                    b_load.body.erase(b_load.body.begin() + si + 1, b_load.body.end());
                }
                entry_blk.merge = std::move(b_load.merge);
                entry_blk.term = std::move(b_load.term);
                b_load.merge.clear();
                b_load.term = Make(Op::OpBranch, {entry_lbl});

                // Rename predecessor references to b_load -> entry_lbl in down_set + ctl
                for (Block& b : f.blocks) {
                    if (b.gone) continue;
                    if (down_set.count(b.label) || b.label == ctl) Fn::RenamePred(b, b_load_lbl, entry_lbl);
                }

                std::vector<W> r_labels{entry_lbl};
                for (const Block& b : f.blocks)
                    if (!b.gone && down_set.count(b.label)) r_labels.push_back(b.label);
                down_set.insert(entry_lbl);

                f.blocks.insert(f.blocks.begin() + static_cast<std::ptrdiff_t>(b_load_idx) + 1,
                                std::move(entry_blk));
                f.at.clear();
                for (size_t i = 0; i < f.blocks.size(); ++i) f.at[f.blocks[i].label] = i;

                WaterfallSpec ws;
                ws.pre_idx = b_load_idx;
                ws.region_labels = std::move(r_labels);
                ws.region_set = std::move(down_set);
                ws.exit_label = ctl;
                ws.idx_id = cand_idx;
                ws.idx_type = f.u32_type;
                ws.max_live_outs = 12;
                if (WrapRegionInWaterfall(f, ws)) {
                    return true;
                }
                f = std::move(saved_f);
                *f.bound = saved_bound;
                break;
            }
        }
    }
    return false;
}

/// Reshapes the entry function of `code`.
/// mode bit 0: fuse, bit 1: continue (3: both or nothing), bit 2: per-case tail, bit 3: peel,
/// bit 4: dead edge, bit 5: flags, bit 6: chain, bit 7: LogNotRoot, bit 8: const-branch/prune,
/// bit 10 (1024U): DomCtx OpLogicalNot unwrap + OpSelect use-specialization,
/// bit 11 (2048U): post-DupOne SPIR-V LICM,
/// bit 12 (4096U): subgroup waterfall collapse & light-loop scalar promotion.
inline Result Run(Words& code, unsigned mode = 3, bool allow_sg_ucf = false,
                  bool allow_light_loop_wf = false, bool cap_hoist_8 = false) {
    using spv::Op;
    Result r;
    if (code.size() < 5) return r;

    struct HeaderMeta {
        W main{0};
        size_t fn_begin{0}, fn_end{0};
        size_t first_fn_begin{0};
        size_t last_cap_end{5}, last_ext_end{5}, last_exec_end{5};
        bool has_cap_gn{}, has_cap_gn_ballot{}, has_ext_sg_ucf{}, has_exec_sg_ucf{};
        Words head_ins;
        W bound{0};
    };

    const auto parse = [&](Fn& f, HeaderMeta& hm) -> bool {
        hm = HeaderMeta{};
        hm.bound = code[3];
        f = Fn{};
        f.bound = &hm.bound;
        int entry_points{0};
        size_t at{5};
        std::unordered_set<W> int_types;
        std::unordered_map<W, W> array_elem;
        std::unordered_set<W> scalar_types;
        auto is_buffer_block_type = [&](W ty) {
            for (int depth = 0; depth < 8; ++depth) {
                if (f.buffer_block_types.count(ty)) return true;
                const auto ait{array_elem.find(ty)};
                if (ait == array_elem.end()) break;
                ty = ait->second;
            }
            return false;
        };
        auto match_ext_str = [](const W* w, W n, const char* expected) {
            const size_t elen{std::strlen(expected)};
            const char* s{reinterpret_cast<const char*>(&w[1])};
            const size_t max_len{static_cast<size_t>(n - 1) * 4u};
            size_t slen{0};
            while (slen < max_len && s[slen] != '\0') ++slen;
            return slen == elen && slen < max_len && std::memcmp(s, expected, elen) == 0;
        };
        for (; at < code.size();) {
            const W* w{&code[at]};
            const W n{w[0] >> 16};
            const Op o{static_cast<Op>(w[0] & 0xffff)};
            if (n == 0 || at + n > code.size()) return false;
            const size_t next_at{at + n};
            if (o == Op::OpCapability && n >= 2 && !hm.first_fn_begin) {
                hm.last_cap_end = next_at;
                if (hm.last_ext_end < next_at) hm.last_ext_end = next_at;
                if (w[1] == static_cast<W>(spv::Capability::GroupNonUniform)) hm.has_cap_gn = true;
                else if (w[1] == static_cast<W>(spv::Capability::GroupNonUniformBallot)) hm.has_cap_gn_ballot = true;
            } else if (o == Op::OpExtension && n >= 2 && !hm.first_fn_begin) {
                hm.last_ext_end = next_at;
                if (match_ext_str(w, n, "SPV_KHR_subgroup_uniform_control_flow")) hm.has_ext_sg_ucf = true;
            } else if (o == Op::OpEntryPoint) {
                ++entry_points;
                hm.main = w[2];
                if (hm.last_exec_end < next_at) hm.last_exec_end = next_at;
            } else if ((o == Op::OpExecutionMode || o == Op::OpExecutionModeId) && !hm.first_fn_begin) {
                hm.last_exec_end = next_at;
                if (o == Op::OpExecutionMode && n >= 3 && w[1] == hm.main &&
                    w[2] == static_cast<W>(spv::ExecutionMode::SubgroupUniformControlFlowKHR)) {
                    hm.has_exec_sg_ucf = true;
                }
            } else if (o == Op::OpExtInstImport && n >= 3) {
                const char* s{reinterpret_cast<const char*>(&w[2])};
                const size_t max_len{static_cast<size_t>(n - 2) * 4u};
                size_t slen{0};
                while (slen < max_len && s[slen] != '\0') ++slen;
                if (slen == 12u && slen < max_len && std::memcmp(s, "GLSL.std.450", 12u) == 0) f.glsl_ext_id = w[1];
            } else if (o == Op::OpDecorate && n >= 3) {
                const W dec{w[2]};
                if (dec == static_cast<W>(spv::Decoration::BufferBlock)) f.buffer_block_types.insert(w[1]);
                else if (dec == static_cast<W>(spv::Decoration::Volatile)) f.volatile_vars.insert(w[1]);
                else if (dec == static_cast<W>(spv::Decoration::NoContraction)) f.no_contraction.insert(w[1]);
                else if (dec == static_cast<W>(spv::Decoration::NonUniform)) f.nonuniform_ids.insert(w[1]);
                else if (dec == static_cast<W>(spv::Decoration::NonWritable)) f.nonwritable_vars.insert(w[1]);
                if (dec == static_cast<W>(spv::Decoration::RelaxedPrecision)) f.relaxed_precision.insert(w[1]);
                else if (dec != static_cast<W>(spv::Decoration::NoContraction)) f.other_decorated.insert(w[1]);
            } else if ((o == Op::OpDecorateId || o == Op::OpDecorateString || o == Op::OpMemberDecorate) && n >= 3) {
                f.other_decorated.insert(w[1]);
            } else if (o == Op::OpGroupDecorate && n >= 3) {
                for (W k = 2; k < n; ++k) f.other_decorated.insert(w[k]);
            } else if (o == Op::OpTypeBool) {
                f.bool_type = w[1];
                scalar_types.insert(w[1]);
                f.sg_broadcast_types.insert(w[1]);
                f.sg_type_words[w[1]] = 1;
            } else if (o == Op::OpConstantTrue) {
                f.const_true = w[2];
            } else if (o == Op::OpConstantFalse) {
                f.const_false = w[2];
                if (f.bool_type && !f.zero_or_undef_of_type.count(f.bool_type)) {
                    f.zero_or_undef_of_type[f.bool_type] = w[2];
                }
            } else if (o == Op::OpTypeInt && n == 4) {
                if (w[2] == 32) {
                    int_types.insert(w[1]);
                    if (w[3] == 0 && !f.u32_type) f.u32_type = w[1];
                }
                if (w[2] == 32 || w[2] == 16) {
                    scalar_types.insert(w[1]);
                    f.sg_broadcast_types.insert(w[1]);
                    f.sg_type_words[w[1]] = 1;
                }
            } else if (o == Op::OpTypeFloat && n == 3) {
                if (w[2] == 32) f.f32_type = w[1];
                if (w[2] == 32 || w[2] == 16) {
                    scalar_types.insert(w[1]);
                    f.sg_broadcast_types.insert(w[1]);
                    f.sg_type_words[w[1]] = 1;
                }
            } else if (o == Op::OpTypeVector && n == 4) {
                if (scalar_types.count(w[2])) {
                    f.sg_broadcast_types.insert(w[1]);
                    f.sg_type_words[w[1]] = w[3];
                }
            } else if ((o == Op::OpTypeArray || o == Op::OpTypeRuntimeArray) && n >= 3) {
                array_elem[w[1]] = w[2];
            } else if (o == Op::OpTypePointer && n == 4) {
                f.ptr_types[w[1]] = {w[2], w[3]};
            } else if (o == Op::OpVariable && n >= 4 && !hm.first_fn_begin) {
                if (const auto pt{f.ptr_types.find(w[1])}; pt != f.ptr_types.end()) {
                    const spv::StorageClass sc{static_cast<spv::StorageClass>(pt->second.first)};
                    const bool is_buf_blk{sc == spv::StorageClass::Uniform && is_buffer_block_type(pt->second.second)};
                    const bool is_ro_sc = sc == spv::StorageClass::UniformConstant ||
                                          sc == spv::StorageClass::Input ||
                                          sc == spv::StorageClass::PushConstant ||
                                          (sc == spv::StorageClass::Uniform && !is_buf_blk);
                    if (is_ro_sc) f.ro_var_ptrs[w[2]] = pt->second;
                    if (sc == spv::StorageClass::PushConstant ||
                        (sc == spv::StorageClass::Uniform && !is_buf_blk)) {
                        f.uniform_ubo_vars.insert(w[2]);
                    }
                    if (sc == spv::StorageClass::StorageBuffer || is_buf_blk) {
                        f.sb_vars.insert(w[2]);
                    }
                }
            } else if (o == Op::OpConstant && n == 4 && int_types.count(w[1])) {
                f.int_const[w[2]] = w[3];
                if (w[3] == 3u && !f.const_u32_3_id && (!f.u32_type || w[1] == f.u32_type)) {
                    f.const_u32_3_id = w[2];
                }
                if (w[3] == 0u && !f.zero_or_undef_of_type.count(w[1])) {
                    f.zero_or_undef_of_type[w[1]] = w[2];
                }
            } else if (o == Op::OpConstant && n == 4 && f.f32_type && w[1] == f.f32_type) {
                f.f32_const[w[2]] = w[3];
                f.f32_const_by_bits.emplace(w[3], w[2]);
                if (w[3] == 0x00000000u && !f.f32_const_pzero_id) f.f32_const_pzero_id = w[2];
                if (w[3] == 0x3f800000u && !f.f32_const_one_id) f.f32_const_one_id = w[2];
                if (w[3] == 0x00000000u && !f.zero_or_undef_of_type.count(w[1])) {
                    f.zero_or_undef_of_type[w[1]] = w[2];
                }
            } else if ((o == Op::OpConstantNull || o == Op::OpUndef) && n == 3 && !hm.first_fn_begin) {
                if (!f.zero_or_undef_of_type.count(w[1])) f.zero_or_undef_of_type[w[1]] = w[2];
            } else if (o == Op::OpFunction) {
                if (!hm.first_fn_begin) hm.first_fn_begin = at;
                if (w[2] == hm.main) hm.fn_begin = at;
            } else if (o == Op::OpFunctionEnd && hm.fn_begin && !hm.fn_end) {
                hm.fn_end = at;
            }
            at = next_at;
        }
        if (entry_points != 1 || !hm.fn_begin || !hm.fn_end) return false;
        std::vector<W> pos;
        Block* cur{nullptr};
        for (at = hm.fn_begin; at < hm.fn_end;) {
            const W* w{&code[at]};
            const W n{w[0] >> 16};
            const Op o{static_cast<Op>(w[0] & 0xffff)};
            Words ins(w, w + n);
            at += n;
            if (o == Op::OpFunction || o == Op::OpFunctionParameter) {
                if (cur) return false;
                hm.head_ins.insert(hm.head_ins.end(), ins.begin(), ins.end());
                continue;
            }
            if (o == Op::OpLabel) {
                if (cur && cur->term.empty()) return false;
                f.blocks.emplace_back();
                cur = &f.blocks.back();
                cur->label = w[1];
                continue;
            }
            if (!cur || !cur->term.empty()) return false;
            if (o == Op::OpSwitch || o == Op::OpLine || o == Op::OpNoLine ||
                (o != Op::OpVariable && !IdPos(w, pos))) {
                return false;
            }
            if (o == Op::OpPhi) {
                if (!cur->body.empty() || !cur->merge.empty() || n < 5 || (n & 1) == 0) return false;
                cur->phis.push_back(std::move(ins));
            } else if (o == Op::OpSelectionMerge || o == Op::OpLoopMerge) {
                if (o == Op::OpLoopMerge) f.loop_special.insert(w[1]), f.loop_special.insert(w[2]);
                cur->merge = std::move(ins);
            } else if (o == Op::OpBranch || o == Op::OpBranchConditional || o == Op::OpReturn ||
                       o == Op::OpReturnValue || o == Op::OpKill || o == Op::OpUnreachable ||
                       o == Op::OpTerminateInvocation) {
                cur->term = std::move(ins);
            } else {
                if (!cur->merge.empty()) return false;
                if (o == Op::OpLogicalNot && n == 4) f.lognot[w[2]] = w[3];
                cur->body.push_back(std::move(ins));
            }
        }
        if (f.blocks.empty() || f.blocks.back().term.empty()) return false;
        for (size_t i = 0; i < f.blocks.size(); ++i)
            if (!f.at.emplace(f.blocks[i].label, i).second) return false;
        return true;
    };

    Fn f;
    HeaderMeta hm;
    if (!parse(f, hm)) return r;
    const auto refresh_lognot = [&] {
        f.lognot.clear();
        for (const Block& b : f.blocks) {
            if (b.gone) continue;
            for (const Words& ins : b.body)
                if (OpOf(ins) == static_cast<W>(Op::OpLogicalNot) && ins.size() == 4) f.lognot[ins[2]] = ins[3];
        }
    };
    if (mode & 8192U) r.opp_fused += FuseOppPolarityDiamonds(f, mode);
    if (mode & 1U)
        while (r.fused < 4096 && FuseOne(f, mode)) ++r.fused;
    if (mode & 2U) {
        std::unordered_set<W> done;
        while (r.continued < 64 && ContinueOne(f, done, mode)) ++r.continued;
        if (mode & 4U)
            while (r.duplicated < 64 && DupOne(f, done, 16)) ++r.duplicated;
    }
    if ((mode & (128U | 8192U)) && r.duplicated) refresh_lognot();
    if ((mode & 64U) && r.continued)
        while (r.chained < 4096 && ChainOne(f, mode)) ++r.chained;
    if ((mode & 32U) && r.continued) r.flags = FlagsRun(f, mode);
    if ((mode & 16U) && r.continued)
        while (r.dead_edges < 64 && DeadEdgeOne(f)) ++r.dead_edges;
    if ((mode & (128U | 8192U)) && r.continued) {
        refresh_lognot();
        bool again{true};
        while (again) {
            again = false;
            if ((mode & 8192U) && r.opp_fused < 4096 && FuseOne(f, mode, true)) {
                ++r.opp_fused;
                again = true;
            }
            if ((mode & 1U) && r.fused < 4096 && FuseOne(f, mode)) {
                ++r.fused;
                again = true;
            }
            if ((mode & 64U) && r.chained < 4096 && ChainOne(f, mode)) {
                ++r.chained;
                again = true;
            }
        }
    }
    if ((mode & (256U | 16384U)) && (r.continued || r.fused || r.opp_fused)) {
        r.const_branches += FoldConstBranchesRun(f, mode);
    }
    if ((mode & 8U) && r.continued) {
        std::unordered_set<W> tried;
        while (r.peeled < 64 && PeelOne(f, tried, mode)) ++r.peeled;
    }
    if ((mode & (256U | 16384U)) && r.peeled) {
        if (mode & 32U) r.flags += FlagsRun(f, mode);
        if (mode & 16U)
            while (r.dead_edges < 64 && DeadEdgeOne(f)) ++r.dead_edges;
        r.const_branches += FoldConstBranchesRun(f, mode);
    }
    if ((mode & 8192U) && ((mode & 3U) != 3U || r.continued || r.fused == 0)) {
        refresh_lognot();
        r.opp_fused += FuseOppPolarityDiamonds(f, mode);
    }
    if ((mode & 16384U) && (r.continued || r.fused || r.opp_fused || r.peeled || r.const_branches)) {
        PropagateCopyDecorations(f);
        r.cse += LocalCseRun(f);
    }
    if (((mode & (256U | 16384U)) &&
         (r.continued || r.fused || r.opp_fused || r.peeled || r.const_branches || r.cse)) ||
        r.opp_fused) {
        r.pruned += PruneDeadRun(f);
    }
    if ((mode & 2048U) && (r.continued || r.fused || r.opp_fused || r.peeled)) {
        r.hoisted += HoistLoopInvariantsRun(f, cap_hoist_8, &r.hoist_capped);
        if (r.hoisted) r.pruned += PruneDeadRun(f);
    }
    if ((mode & 3U) == 3U && !r.continued && r.fused > 0) {
        if (!(mode & 4096U)) return Result{};
        r = Result{};
        if (!parse(f, hm)) return r;
    }
    if (mode & 4096U) {
        std::unordered_set<W> tried_wf_headers;
        while (r.waterfalls < 16 && CollapseNonUniformRegionRun(f, tried_wf_headers)) ++r.waterfalls;
        if (allow_light_loop_wf) {
            std::unordered_set<W> tried_wf_loops;
            while (r.waterfalls < 16 && PromoteLightLoopWaterfallRun(f, tried_wf_loops)) ++r.waterfalls;
        }
        if (r.waterfalls) r.pruned += PruneDeadRun(f);
    }
    r.alu_folds = f.alu_folds;
    if (!r.fused && !r.continued && !r.opp_fused && !r.waterfalls) return r;
    if ((mode & 3U) == 3U && !r.continued && r.fused > 0 && !r.waterfalls) return Result{};
    // ---- write back
    Words out(code.begin(), code.begin() + 5);
    std::unordered_set<W> alive;
    for (const Block& b : f.blocks) {
        if (b.gone) continue;
        for (const Words& p : b.phis) alive.insert(p[2]);
        for (const Words& i : b.body)
            if (HasResult(OpOf(i)) && i.size() >= 3) alive.insert(i[2]);
    }
    struct DecKey {
        Words w;
        bool operator==(const DecKey&) const = default;
    };
    struct DecKeyHash {
        size_t operator()(const DecKey& k) const {
            std::uint64_t h{0x9e3779b97f4a7c15ULL};
            for (const W x : k.w) {
                h ^= x;
                h *= 0xbf58476d1ce4e5b9ULL;
                h ^= h >> 31;
            }
            return static_cast<size_t>(h);
        }
    };
    std::unordered_set<DecKey, DecKeyHash> emitted_dec;
    std::unordered_set<W> named_ids;
    const auto emit_splices = [&](size_t next_pos) {
        if (r.waterfalls <= 0) return;
        if (next_pos == hm.last_cap_end) {
            if (!hm.has_cap_gn) {
                const Words cap{Make(Op::OpCapability, {static_cast<W>(spv::Capability::GroupNonUniform)})};
                out.insert(out.end(), cap.begin(), cap.end());
            }
            if (!hm.has_cap_gn_ballot) {
                const Words cap{Make(Op::OpCapability, {static_cast<W>(spv::Capability::GroupNonUniformBallot)})};
                out.insert(out.end(), cap.begin(), cap.end());
            }
        }
        if (next_pos == hm.last_ext_end && allow_sg_ucf && !hm.has_ext_sg_ucf) {
            const Words ext{detail_w78::MakeStringOp(Op::OpExtension, "SPV_KHR_subgroup_uniform_control_flow")};
            out.insert(out.end(), ext.begin(), ext.end());
        }
        if (next_pos == hm.last_exec_end && allow_sg_ucf && !hm.has_exec_sg_ucf) {
            const Words em{Make(Op::OpExecutionMode,
                                {hm.main, static_cast<W>(spv::ExecutionMode::SubgroupUniformControlFlowKHR)})};
            out.insert(out.end(), em.begin(), em.end());
        }
        if (next_pos == hm.first_fn_begin) {
            if (f.need_const_true && f.bool_type && f.const_true) {
                const Words c{Make(Op::OpConstantTrue, {f.bool_type, f.const_true})};
                out.insert(out.end(), c.begin(), c.end());
            }
            if (f.need_const_false && f.bool_type && f.const_false) {
                const Words c{Make(Op::OpConstantFalse, {f.bool_type, f.const_false})};
                out.insert(out.end(), c.begin(), c.end());
            }
            if (f.need_const_u32_3 && f.u32_type && f.const_u32_3_id) {
                const Words c{Make(Op::OpConstant, {f.u32_type, f.const_u32_3_id, 3u})};
                out.insert(out.end(), c.begin(), c.end());
            }
            for (const auto& [ty, uid] : f.add_undefs) {
                const Words c{Make(Op::OpUndef, {ty, uid})};
                out.insert(out.end(), c.begin(), c.end());
            }
        }
    };
    for (size_t at = 5; at < hm.fn_begin;) {
        const W* w{&code[at]};
        const W n{w[0] >> 16};
        const Op o{static_cast<Op>(w[0] & 0xffff)};
        const size_t next_at{at + n};
        if (o == Op::OpDecorate && n >= 3 &&
            w[2] == static_cast<W>(spv::Decoration::NonUniform) && f.strip_nonuniform.count(w[1]) &&
            !f.copies.count(w[1])) {
            at = next_at;
            emit_splices(next_at);
            continue;
        }
        if ((o == Op::OpDecorate || o == Op::OpName) && n >= 2 && (f.copies.count(w[1]) || f.dropped.count(w[1]))) {
            const auto emit = [&](auto&& self, W id) -> void {
                const bool strip_nu{o == Op::OpDecorate && n >= 3 &&
                                    w[2] == static_cast<W>(spv::Decoration::NonUniform) &&
                                    f.strip_nonuniform.count(id)};
                if (alive.count(id) && !strip_nu) {
                    if (o == Op::OpName) {
                        if (named_ids.insert(id).second) {
                            const size_t first{out.size()};
                            out.insert(out.end(), w, w + n);
                            out[first + 1] = id;
                        }
                    } else {
                        DecKey dk;
                        dk.w.reserve(n);
                        dk.w.push_back(id);
                        dk.w.insert(dk.w.end(), w + 2, w + n);
                        if (emitted_dec.insert(std::move(dk)).second) {
                            const size_t first{out.size()};
                            out.insert(out.end(), w, w + n);
                            out[first + 1] = id;
                        }
                    }
                }
                if (const auto it{f.copies.find(id)}; it != f.copies.end())
                    for (const W c : it->second) self(self, c);
            };
            emit(emit, w[1]);
        } else {
            out.insert(out.end(), w, w + n);
        }
        at = next_at;
        emit_splices(next_at);
    }
    out.insert(out.end(), hm.head_ins.begin(), hm.head_ins.end());
    for (const Block& b : f.blocks) {
        if (b.gone) continue;
        out.push_back((2U << 16) | static_cast<W>(Op::OpLabel)), out.push_back(b.label);
        for (const Words& p : b.phis) out.insert(out.end(), p.begin(), p.end());
        for (const Words& i : b.body) out.insert(out.end(), i.begin(), i.end());
        out.insert(out.end(), b.merge.begin(), b.merge.end());
        out.insert(out.end(), b.term.begin(), b.term.end());
    }
    out.insert(out.end(), code.begin() + static_cast<std::ptrdiff_t>(hm.fn_end), code.end());
    out[3] = hm.bound;
    code = std::move(out);
    return r;
}

}   // namespace Shader::Backend::SPIRV::Fuse
