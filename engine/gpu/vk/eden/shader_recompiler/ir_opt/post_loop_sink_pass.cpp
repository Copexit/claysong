// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "shader_recompiler/frontend/ir/abstract_syntax_list.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/modifiers.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"

namespace Shader::Optimization {
namespace {

[[nodiscard]] bool IsConstCbufLoad(const IR::Inst& inst) noexcept {
    switch (inst.GetOpcode()) {
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
        return inst.AreAllArgsImmediates();
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::BitCastU32F32:
        if (const IR::Inst* const src = inst.Arg(0).Resolve().TryInstRecursive()) {
            return IsConstCbufLoad(*src);
        }
        return false;
    default:
        return false;
    }
}

[[nodiscard]] bool IsPureNonSfuAluOpcode(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::FPAdd32:
    case IR::Opcode::FPMul32:
    case IR::Opcode::FPFma32:
    case IR::Opcode::FPNeg32:
    case IR::Opcode::FPAbs32:
    case IR::Opcode::FPMin32:
    case IR::Opcode::FPMax32:
    case IR::Opcode::FPClamp32:
    case IR::Opcode::FPSaturate32:
    case IR::Opcode::FPOrdEqual32:
    case IR::Opcode::FPOrdNotEqual32:
    case IR::Opcode::FPOrdLessThan32:
    case IR::Opcode::FPOrdGreaterThan32:
    case IR::Opcode::FPOrdLessThanEqual32:
    case IR::Opcode::FPOrdGreaterThanEqual32:
    case IR::Opcode::IAdd32:
    case IR::Opcode::ISub32:
    case IR::Opcode::IMul32:
    case IR::Opcode::INeg32:
    case IR::Opcode::IAbs32:
    case IR::Opcode::BitwiseAnd32:
    case IR::Opcode::BitwiseOr32:
    case IR::Opcode::BitwiseXor32:
    case IR::Opcode::BitwiseNot32:
    case IR::Opcode::ShiftLeftLogical32:
    case IR::Opcode::ShiftRightLogical32:
    case IR::Opcode::ShiftRightArithmetic32:
    case IR::Opcode::BitFieldUExtract:
    case IR::Opcode::BitFieldSExtract:
    case IR::Opcode::BitFieldInsert:
    case IR::Opcode::UMin32:
    case IR::Opcode::UMax32:
    case IR::Opcode::SMin32:
    case IR::Opcode::SMax32:
    case IR::Opcode::IEqual:
    case IR::Opcode::INotEqual:
    case IR::Opcode::SLessThan:
    case IR::Opcode::SLessThanEqual:
    case IR::Opcode::SGreaterThan:
    case IR::Opcode::SGreaterThanEqual:
    case IR::Opcode::ULessThan:
    case IR::Opcode::ULessThanEqual:
    case IR::Opcode::UGreaterThan:
    case IR::Opcode::UGreaterThanEqual:
    case IR::Opcode::LogicalAnd:
    case IR::Opcode::LogicalOr:
    case IR::Opcode::LogicalXor:
    case IR::Opcode::LogicalNot:
    case IR::Opcode::SelectU1:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectF32:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::ConvertF32S32:
    case IR::Opcode::ConvertF32U32:
    case IR::Opcode::ConvertS32F32:
    case IR::Opcode::ConvertU32F32:
    case IR::Opcode::CompositeConstructU32x2:
    case IR::Opcode::CompositeConstructU32x3:
    case IR::Opcode::CompositeConstructU32x4:
    case IR::Opcode::CompositeConstructF32x2:
    case IR::Opcode::CompositeConstructF32x3:
    case IR::Opcode::CompositeConstructF32x4:
    case IR::Opcode::CompositeExtractU32x2:
    case IR::Opcode::CompositeExtractU32x3:
    case IR::Opcode::CompositeExtractU32x4:
    case IR::Opcode::CompositeExtractF32x2:
    case IR::Opcode::CompositeExtractF32x3:
    case IR::Opcode::CompositeExtractF32x4:
        return true;
    default:
        return false;
    }
}

[[nodiscard]] bool IsCbufLoadOpcode(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
        return true;
    default:
        return false;
    }
}

struct DomTree {
    std::unordered_map<const IR::Block*, u32> blk_rpo;
    std::vector<s32> idom;

    [[nodiscard]] bool Dominates(u32 a, u32 b) const noexcept {
        s32 cur{static_cast<s32>(b)};
        const s32 target{static_cast<s32>(a)};
        while (cur > target && cur >= 0) {
            cur = idom[static_cast<size_t>(cur)];
        }
        return cur == target;
    }
};

[[nodiscard]] DomTree ComputeDominators(const IR::Program& program) {
    DomTree dt;
    const size_t n_blocks{program.blocks.size()};
    dt.blk_rpo.reserve(n_blocks);
    for (size_t i = 0; i < n_blocks; ++i) {
        dt.blk_rpo.emplace(program.blocks[i], static_cast<u32>(i));
    }
    dt.idom.assign(n_blocks, -1);
    if (n_blocks == 0U) {
        return dt;
    }
    dt.idom[0] = 0;
    const auto intersect = [&](s32 b1, s32 b2) -> s32 {
        while (b1 != b2) {
            while (b1 > b2) {
                b1 = dt.idom[static_cast<size_t>(b1)];
            }
            while (b2 > b1) {
                b2 = dt.idom[static_cast<size_t>(b2)];
            }
        }
        return b1;
    };
    bool dom_changed{true};
    while (dom_changed) {
        dom_changed = false;
        for (size_t b = 1; b < n_blocks; ++b) {
            s32 new_idom{-1};
            for (const IR::Block* const pred : program.blocks[b]->ImmPredecessors()) {
                const auto pit = dt.blk_rpo.find(pred);
                if (pit == dt.blk_rpo.end()) {
                    continue;
                }
                const s32 p{static_cast<s32>(pit->second)};
                if (dt.idom[static_cast<size_t>(p)] == -1) {
                    continue;
                }
                new_idom = (new_idom == -1) ? p : intersect(p, new_idom);
            }
            if (new_idom != -1 && dt.idom[b] != new_idom) {
                dt.idom[b] = new_idom;
                dom_changed = true;
            }
        }
    }
    return dt;
}

void ResolveSyntaxListConditions(IR::Program& program) {
    for (IR::AbstractSyntaxNode& node : program.syntax_list) {
        if (node.type == IR::AbstractSyntaxNode::Type::If) {
            node.data.if_node.cond = IR::U1{node.data.if_node.cond.Resolve()};
        } else if (node.type == IR::AbstractSyntaxNode::Type::Break) {
            node.data.break_node.cond = IR::U1{node.data.break_node.cond.Resolve()};
        } else if (node.type == IR::AbstractSyntaxNode::Type::Repeat) {
            node.data.repeat.cond = IR::U1{node.data.repeat.cond.Resolve()};
        }
    }
}

[[nodiscard]] bool HasBlockDemote(const IR::Block& blk) noexcept {
    for (const IR::Inst& inst : blk.Instructions()) {
        if (inst.GetOpcode() == IR::Opcode::DemoteToHelperInvocation) {
            return true;
        }
    }
    return false;
}

[[nodiscard]] bool IsSampleBarrierOp(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::DemoteToHelperInvocation:
    case IR::Opcode::ImageWrite:
    case IR::Opcode::BindlessImageWrite:
    case IR::Opcode::BoundImageWrite:
    case IR::Opcode::Barrier:
    case IR::Opcode::WorkgroupMemoryBarrier:
    case IR::Opcode::SubgroupBarrier:
    case IR::Opcode::DeviceMemoryBarrier:
        return true;
    default:
        return false;
    }
}

struct GuardedLoopAnchor {
    u32 anchor_rpo{};
    u32 guard_rpo{UINT32_MAX};
    bool is_guarded{false};
};

[[nodiscard]] GuardedLoopAnchor ResolveGuardedLoopJoinRpo(
    const IR::Program& program, const DomTree& dom, u32 merge_rpo, u32 min_body_rpo,
    const std::unordered_set<const IR::Block*>& body_blocks) {
    GuardedLoopAnchor res{merge_rpo, UINT32_MAX, false};
    if (!Shader::W88GuardedLoopOptEnabled()) {
        return res;
    }
    const size_t n_blocks{program.blocks.size()};
    u32 cur_rpo{merge_rpo};
    // Follow up to 2 empty single-successor trampoline blocks from loop.merge_rpo to outer if-join.
    for (u32 hop = 0; hop < 2U; ++hop) {
        const IR::Block* const cur_blk{program.blocks[cur_rpo]};
        if (!cur_blk->Instructions().empty()) {
            break;
        }
        const auto succs{cur_blk->ImmSuccessors()};
        if (succs.size() != 1U) {
            break;
        }
        const auto sit = dom.blk_rpo.find(succs[0]);
        if (sit == dom.blk_rpo.end() || sit->second <= cur_rpo || sit->second >= n_blocks ||
            dom.idom[sit->second] == -1) {
            break;
        }
        cur_rpo = sit->second;
    }
    if (cur_rpo == merge_rpo) {
        return res;
    }
    const u32 join_rpo{cur_rpo};
    const IR::Block* const join_blk{program.blocks[join_rpo]};
    const auto preds{join_blk->ImmPredecessors()};
    if (preds.size() < 2U) {
        return res;
    }
    const s32 raw_guard{dom.idom[join_rpo]};
    if (raw_guard < 0) {
        return res;
    }
    const u32 guard_rpo{static_cast<u32>(raw_guard)};
    if (guard_rpo >= min_body_rpo || !dom.Dominates(guard_rpo, min_body_rpo) ||
        !dom.Dominates(guard_rpo, join_rpo)) {
        return res;
    }
    // Every predecessor of join_blk must come either from loop.merge_rpo (the loop exit) or from
    // guard_rpo directly / an acyclic side-effect-free skip block dominated by guard_rpo.
    for (const IR::Block* const pred : preds) {
        const auto pit = dom.blk_rpo.find(pred);
        if (pit == dom.blk_rpo.end() || dom.idom[pit->second] == -1) {
            return res;
        }
        const u32 prpo{pit->second};
        if (dom.Dominates(merge_rpo, prpo)) {
            continue;
        }
        if (prpo == guard_rpo) {
            continue;
        }
        if (prpo <= guard_rpo || prpo >= join_rpo || body_blocks.contains(pred) ||
            !dom.Dominates(guard_rpo, prpo)) {
            return res;
        }
        // Acyclic skip block: must have no side effects / demotes and all preds strictly before it
        // and dominated by guard_rpo.
        for (const IR::Inst& inst : pred->Instructions()) {
            if (inst.MayHaveSideEffects() ||
                inst.GetOpcode() == IR::Opcode::DemoteToHelperInvocation) {
                return res;
            }
        }
        for (const IR::Block* const sp : pred->ImmPredecessors()) {
            const auto spit = dom.blk_rpo.find(sp);
            if (spit == dom.blk_rpo.end() || spit->second >= prpo ||
                !dom.Dominates(guard_rpo, spit->second)) {
                return res;
            }
        }
    }
    res.anchor_rpo = join_rpo;
    res.guard_rpo = guard_rpo;
    res.is_guarded = true;
    return res;
}

} // namespace

void PeelLoopInvariantPhisPass(IR::Program& program) {
    if (program.stage != Stage::Fragment || program.blocks.size() < 3U) {
        return;
    }
    const DomTree dom{ComputeDominators(program)};
    const size_t n_blocks{program.blocks.size()};

    std::unordered_map<const IR::Inst*, u32> def_rpo;
    std::vector<IR::Inst*> phis;
    std::vector<u32> phi_rpo;
    std::unordered_map<const IR::Inst*, u32> phi_to_id;
    for (size_t b = 0; b < n_blocks; ++b) {
        for (IR::Inst& inst : program.blocks[b]->Instructions()) {
            def_rpo.emplace(&inst, static_cast<u32>(b));
            if (inst.GetOpcode() == IR::Opcode::Phi) {
                const u32 id{static_cast<u32>(phis.size())};
                phis.push_back(&inst);
                phi_rpo.push_back(static_cast<u32>(b));
                phi_to_id.emplace(&inst, id);
            }
        }
    }
    const u32 n_phis{static_cast<u32>(phis.size())};
    if (n_phis == 0U) {
        return;
    }

    const auto is_undef_inst = [](const IR::Inst* inst) noexcept -> bool {
        if (!inst) {
            return false;
        }
        switch (inst->GetOpcode()) {
        case IR::Opcode::UndefU1:
        case IR::Opcode::UndefU8:
        case IR::Opcode::UndefU16:
        case IR::Opcode::UndefU32:
        case IR::Opcode::UndefU64:
            return true;
        default:
            return false;
        }
    };
    const auto is_select_inst = [](const IR::Inst* inst) noexcept -> bool {
        if (!inst) {
            return false;
        }
        switch (inst->GetOpcode()) {
        case IR::Opcode::SelectU1:
        case IR::Opcode::SelectU8:
        case IR::Opcode::SelectU16:
        case IR::Opcode::SelectU32:
        case IR::Opcode::SelectU64:
        case IR::Opcode::SelectF16:
        case IR::Opcode::SelectF32:
            return true;
        default:
            return false;
        }
    };
    // Collect leaf incoming values through transparent Select* (from IfConversionPass) and BitCast pairs.
    const auto collect_phi_leaves = [&](auto&& self, const IR::Value& raw, int depth,
                                        std::vector<IR::Value>& out) -> bool {
        if (depth <= 0) {
            return false;
        }
        const IR::Value r{raw.Resolve()};
        if (r.IsEmpty() || r.Type() == IR::Type::Void) {
            return false;
        }
        if (r.IsImmediate()) {
            out.push_back(r);
            return true;
        }
        const IR::Inst* const inst{r.TryInstRecursive()};
        if (!inst) {
            return false;
        }
        if (is_undef_inst(inst)) {
            return true;
        }
        if (is_select_inst(inst)) {
            return self(self, inst->Arg(1), depth - 1, out) &&
                   self(self, inst->Arg(2), depth - 1, out);
        }
        if ((inst->GetOpcode() == IR::Opcode::BitCastF32U32 ||
             inst->GetOpcode() == IR::Opcode::BitCastU32F32)) {
            const IR::Inst* const inner{inst->Arg(0).Resolve().TryInstRecursive()};
            if (inner &&
                ((inst->GetOpcode() == IR::Opcode::BitCastF32U32 &&
                  inner->GetOpcode() == IR::Opcode::BitCastU32F32) ||
                 (inst->GetOpcode() == IR::Opcode::BitCastU32F32 &&
                  inner->GetOpcode() == IR::Opcode::BitCastF32U32))) {
                return self(self, inner->Arg(0), depth - 1, out);
            }
        }
        out.push_back(r);
        return true;
    };
    const auto same_pure_cbuf_or_attr = [](const IR::Value& a, const IR::Value& b) -> bool {
        if (a == b) {
            return true;
        }
        if (a.IsImmediate() || b.IsImmediate()) {
            return false;
        }
        const IR::Inst* const ia{a.TryInstRecursive()};
        const IR::Inst* const ib{b.TryInstRecursive()};
        if (!ia || !ib || ia->GetOpcode() != ib->GetOpcode() || ia->NumArgs() != ib->NumArgs() ||
            ia->HasAssociatedPseudoOperation() || ib->HasAssociatedPseudoOperation()) {
            return false;
        }
        switch (ia->GetOpcode()) {
        case IR::Opcode::GetCbufU32:
        case IR::Opcode::GetCbufF32:
        case IR::Opcode::GetAttribute:
            for (size_t k = 0; k < ia->NumArgs(); ++k) {
                const IR::Value va{ia->Arg(k).Resolve()};
                const IR::Value vb{ib->Arg(k).Resolve()};
                if (!va.IsImmediate() || !vb.IsImmediate() || va != vb) {
                    return false;
                }
            }
            return true;
        default:
            return false;
        }
    };

    // Precompute Phi dependency edges (traversing transparent Select* / BitCast pairs).
    std::vector<std::vector<u32>> phi_edges(n_phis);
    {
        std::vector<IR::Value> leaves;
        for (u32 i = 0; i < n_phis; ++i) {
            const IR::Inst* const phi{phis[i]};
            leaves.clear();
            for (size_t k = 0; k < phi->NumArgs(); ++k) {
                (void)collect_phi_leaves(collect_phi_leaves, phi->Arg(k), 4, leaves);
            }
            for (const IR::Value& lv : leaves) {
                const IR::Inst* const dst{lv.IsImmediate() ? nullptr : lv.TryInstRecursive()};
                if (!dst) {
                    continue;
                }
                if (const auto it = phi_to_id.find(dst); it != phi_to_id.end()) {
                    phi_edges[i].push_back(it->second);
                }
            }
        }
    }

    // Iterative Tarjan's SCC over Phi instructions (emits SCCs in reverse topological order:
    // callee/dependency SCCs before dependent SCCs).
    std::vector<s32> index(n_phis, -1);
    std::vector<s32> lowlink(n_phis, -1);
    std::vector<u8> on_stack(n_phis, 0U);
    std::vector<u32> tarjan_stack;
    tarjan_stack.reserve(n_phis);
    s32 cur_index{0};

    struct Frame {
        u32 v;
        size_t next_arg;
    };
    std::vector<Frame> call_stack;
    call_stack.reserve(64U);
    std::vector<std::vector<u32>> sccs;
    sccs.reserve(n_phis);

    for (u32 start = 0; start < n_phis; ++start) {
        if (index[start] != -1) {
            continue;
        }
        index[start] = lowlink[start] = cur_index++;
        tarjan_stack.push_back(start);
        on_stack[start] = 1U;
        call_stack.push_back({start, 0U});

        while (!call_stack.empty()) {
            Frame& top = call_stack.back();
            const u32 v = top.v;
            if (top.next_arg < phi_edges[v].size()) {
                const u32 w = phi_edges[v][top.next_arg++];
                if (index[w] == -1) {
                    index[w] = lowlink[w] = cur_index++;
                    tarjan_stack.push_back(w);
                    on_stack[w] = 1U;
                    call_stack.push_back({w, 0U});
                } else if (on_stack[w]) {
                    lowlink[v] = (std::min)(lowlink[v], index[w]);
                }
            } else {
                call_stack.pop_back();
                if (!call_stack.empty()) {
                    const u32 parent = call_stack.back().v;
                    lowlink[parent] = (std::min)(lowlink[parent], lowlink[v]);
                }
                if (lowlink[v] == index[v]) {
                    std::vector<u32> comp;
                    while (true) {
                        const u32 w = tarjan_stack.back();
                        tarjan_stack.pop_back();
                        on_stack[w] = 0U;
                        comp.push_back(w);
                        if (w == v) {
                            break;
                        }
                    }
                    sccs.push_back(std::move(comp));
                }
            }
        }
    }

    u64 peeled{0U};
    std::unordered_set<const IR::Inst*> scc_set;
    std::vector<IR::Value> leaves;
    for (const std::vector<u32>& comp : sccs) {
        scc_set.clear();
        for (const u32 id : comp) {
            scc_set.insert(phis[id]);
        }
        bool valid{true};
        bool has_ext{false};
        IR::Value v_dom{};
        u32 v_dom_rpo{UINT32_MAX};
        for (const u32 id : comp) {
            const IR::Inst* const phi = phis[id];
            if (phi->GetOpcode() != IR::Opcode::Phi || phi->NumArgs() == 0U) {
                valid = false;
                break;
            }
            for (size_t k = 0; k < phi->NumArgs(); ++k) {
                leaves.clear();
                if (!collect_phi_leaves(collect_phi_leaves, phi->Arg(k), 4, leaves)) {
                    valid = false;
                    break;
                }
                for (const IR::Value& r : leaves) {
                    if (!r.IsImmediate()) {
                        const IR::Inst* const src = r.TryInstRecursive();
                        if (!src) {
                            valid = false;
                            break;
                        }
                        if (scc_set.contains(src)) {
                            continue;
                        }
                    }
                    if (!has_ext) {
                        v_dom = r;
                        has_ext = true;
                        if (!r.IsImmediate()) {
                            const auto dit = def_rpo.find(r.TryInstRecursive());
                            v_dom_rpo = dit != def_rpo.end() ? dit->second : UINT32_MAX;
                        }
                    } else if (!same_pure_cbuf_or_attr(v_dom, r)) {
                        valid = false;
                        break;
                    } else if (!r.IsImmediate() && v_dom != r) {
                        const auto dit = def_rpo.find(r.TryInstRecursive());
                        if (dit != def_rpo.end() && dit->second < v_dom_rpo) {
                            v_dom = r;
                            v_dom_rpo = dit->second;
                        }
                    }
                }
                if (!valid) {
                    break;
                }
            }
            if (!valid) {
                break;
            }
        }
        if (!valid || !has_ext) {
            continue;
        }
        // Verify type match and dominance for every Phi in the SCC
        const IR::Inst* const v_inst{v_dom.IsImmediate() ? nullptr : v_dom.TryInstRecursive()};
        u32 v_rpo{0U};
        if (v_inst) {
            const auto dit = def_rpo.find(v_inst);
            if (dit == def_rpo.end()) {
                continue;
            }
            v_rpo = dit->second;
        }
        for (const u32 id : comp) {
            const IR::Inst* const phi = phis[id];
            if (phi->Type() != v_dom.Type()) {
                valid = false;
                break;
            }
            if (v_inst && (dom.idom[phi_rpo[id]] == -1 || !dom.Dominates(v_rpo, phi_rpo[id]))) {
                valid = false;
                break;
            }
        }
        if (!valid) {
            continue;
        }
        for (const u32 id : comp) {
            phis[id]->ReplaceUsesWith(v_dom);
            ++peeled;
        }
    }

    if (peeled > 0U) {
        ResolveSyntaxListConditions(program);
        IdentityRemovalPass(program);
        Shader::GetW86S2Stats().fs_phi_peeled.fetch_add(peeled, std::memory_order_relaxed);
    }
}

void HoistPostLoopInvariantImplicitSamplesPass(IR::Program& program) {
    if (program.stage != Stage::Fragment || program.blocks.size() < 3U) {
        return;
    }
    const DomTree dom{ComputeDominators(program)};
    const size_t n_blocks{program.blocks.size()};

    struct TopLoop {
        IR::Block* preheader{};
        u32 preheader_rpo{UINT32_MAX};
        IR::Block* merge_blk{};
        u32 merge_rpo{};
        u32 min_body_rpo{UINT32_MAX};
        std::unordered_set<const IR::Block*> body_blocks;
        size_t body_inst_count{0U};
        bool has_demote{false};
    };
    std::vector<TopLoop> loops;
    std::unordered_set<const IR::Block*> any_loop_blocks;
    {
        u32 depth{0U};
        u32 if_depth{0U};
        TopLoop cur{};
        IR::Block* last_top_block{nullptr};
        for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
            switch (node.type) {
            case IR::AbstractSyntaxNode::Type::If:
                if (depth == 0U) {
                    ++if_depth;
                    last_top_block = nullptr;
                }
                break;
            case IR::AbstractSyntaxNode::Type::EndIf:
                if (depth == 0U && if_depth > 0U) {
                    --if_depth;
                    last_top_block = nullptr;
                }
                break;
            case IR::AbstractSyntaxNode::Type::Loop:
                if (depth == 0U) {
                    cur = TopLoop{};
                    cur.merge_blk = node.data.loop.merge;
                    if (if_depth == 0U && last_top_block) {
                        cur.preheader = last_top_block;
                    }
                }
                ++depth;
                break;
            case IR::AbstractSyntaxNode::Type::Repeat:
                if (depth > 0U) {
                    --depth;
                    if (depth == 0U && cur.merge_blk && cur.body_inst_count >= 8U &&
                        !cur.has_demote) {
                        const auto mit = dom.blk_rpo.find(cur.merge_blk);
                        if (mit != dom.blk_rpo.end() && cur.min_body_rpo < UINT32_MAX &&
                            dom.idom[mit->second] != -1) {
                            cur.merge_rpo = mit->second;
                            if (!cur.preheader && dom.idom[cur.min_body_rpo] >= 0) {
                                cur.preheader =
                                    program.blocks[static_cast<size_t>(dom.idom[cur.min_body_rpo])];
                            }
                            if (cur.preheader) {
                                const auto pit = dom.blk_rpo.find(cur.preheader);
                                if (pit != dom.blk_rpo.end() && pit->second < cur.min_body_rpo &&
                                    dom.Dominates(pit->second, cur.min_body_rpo) &&
                                    dom.Dominates(pit->second, cur.merge_rpo)) {
                                    cur.preheader_rpo = pit->second;
                                    loops.push_back(std::move(cur));
                                }
                            }
                        }
                    }
                    last_top_block = nullptr;
                }
                break;
            case IR::AbstractSyntaxNode::Type::Block:
                if (node.data.block) {
                    if (depth > 0U) {
                        any_loop_blocks.insert(node.data.block);
                        cur.body_blocks.insert(node.data.block);
                        cur.body_inst_count += node.data.block->Instructions().size();
                        if (HasBlockDemote(*node.data.block)) {
                            cur.has_demote = true;
                        }
                        if (const auto it = dom.blk_rpo.find(node.data.block);
                            it != dom.blk_rpo.end()) {
                            cur.min_body_rpo = (std::min)(cur.min_body_rpo, it->second);
                        }
                    } else if (if_depth == 0U) {
                        last_top_block = node.data.block;
                    }
                }
                break;
            default:
                break;
            }
        }
    }
    if (loops.empty()) {
        return;
    }

    std::unordered_map<const IR::Inst*, u32> def_rpo;
    for (size_t b = 0; b < n_blocks; ++b) {
        for (const IR::Inst& inst : program.blocks[b]->Instructions()) {
            def_rpo.emplace(&inst, static_cast<u32>(b));
        }
    }

    u64 hoisted{0U};
    u64 guarded_hoisted{0U};
    bool need_cleanup{false};
    for (const TopLoop& loop : loops) {
        if (!loop.preheader || any_loop_blocks.contains(loop.preheader)) {
            continue;
        }
        const GuardedLoopAnchor anchor{ResolveGuardedLoopJoinRpo(
            program, dom, loop.merge_rpo, loop.min_body_rpo, loop.body_blocks)};
        IR::Block* hoist_blk{loop.preheader};
        u32 hoist_rpo{loop.preheader_rpo};
        IR::Block* anchor_blk{loop.merge_blk};
        u32 anchor_rpo{loop.merge_rpo};
        bool used_guarded{false};
        if (anchor.is_guarded) {
            IR::Block* const guard_blk{program.blocks[anchor.guard_rpo]};
            if (!any_loop_blocks.contains(guard_blk) && !HasBlockDemote(*guard_blk)) {
                hoist_blk = guard_blk;
                hoist_rpo = anchor.guard_rpo;
                anchor_blk = program.blocks[anchor.anchor_rpo];
                anchor_rpo = anchor.anchor_rpo;
                used_guarded = true;
            }
        }
        const auto is_hoistable_pure_helper = [](IR::Opcode op) noexcept -> bool {
            switch (op) {
            case IR::Opcode::CompositeConstructF32x2:
            case IR::Opcode::CompositeConstructF32x3:
            case IR::Opcode::CompositeConstructF32x4:
            case IR::Opcode::CompositeExtractF32x2:
            case IR::Opcode::CompositeExtractF32x3:
            case IR::Opcode::CompositeExtractF32x4:
            case IR::Opcode::GetCbufU32:
            case IR::Opcode::GetCbufF32:
            case IR::Opcode::GetAttribute:
            case IR::Opcode::BitCastU32F32:
            case IR::Opcode::BitCastF32U32:
            case IR::Opcode::FPAdd32:
            case IR::Opcode::FPMul32:
            case IR::Opcode::FPFma32:
            case IR::Opcode::FPRecip32:
            case IR::Opcode::FPNeg32:
            case IR::Opcode::FPAbs32:
            case IR::Opcode::FPMin32:
            case IR::Opcode::FPMax32:
            case IR::Opcode::FPClamp32:
            case IR::Opcode::SelectF32:
            case IR::Opcode::SelectU32:
            case IR::Opcode::IAdd32:
            case IR::Opcode::ISub32:
            case IR::Opcode::IMul32:
            case IR::Opcode::BitwiseAnd32:
            case IR::Opcode::BitwiseOr32:
            case IR::Opcode::BitwiseXor32:
            case IR::Opcode::ShiftLeftLogical32:
            case IR::Opcode::ShiftRightLogical32:
            case IR::Opcode::BitFieldUExtract:
            case IR::Opcode::ConvertF32S32:
            case IR::Opcode::ConvertF32U32:
            case IR::Opcode::ConvertS32F32:
            case IR::Opcode::ConvertU32F32:
            case IR::Opcode::PackHalf2x16:
            case IR::Opcode::UnpackHalf2x16:
                return true;
            default:
                return false;
            }
        };
        auto collect_pre_loop_deps = [&](auto&& self, const IR::Value& val, int depth,
                                         std::vector<IR::Inst*>& out_hoist,
                                         std::unordered_set<const IR::Inst*>& seen) -> bool {
            const IR::Value r{val.Resolve()};
            if (r.IsEmpty() || r.IsImmediate()) {
                return true;
            }
            IR::Inst* const src{r.TryInstRecursive()};
            if (!src) {
                return false;
            }
            const auto dit = def_rpo.find(src);
            if (dit == def_rpo.end()) {
                return false;
            }
            if (dom.Dominates(dit->second, hoist_rpo)) {
                return true;
            }
            if (any_loop_blocks.contains(program.blocks[dit->second])) {
                return false;
            }
            if (depth <= 0 || out_hoist.size() >= 16U ||
                !is_hoistable_pure_helper(src->GetOpcode()) ||
                src->HasAssociatedPseudoOperation()) {
                return false;
            }
            for (size_t k = 0; k < src->NumArgs(); ++k) {
                if (!self(self, src->Arg(k), depth - 1, out_hoist, seen)) {
                    return false;
                }
            }
            if (seen.insert(src).second) {
                out_hoist.push_back(src);
            }
            return true;
        };
        const auto args_pre_loop = [&](const IR::Inst& inst,
                                       std::vector<IR::Inst*>& out_hoist) -> bool {
            out_hoist.clear();
            std::unordered_set<const IR::Inst*> seen;
            for (size_t k = 0; k < inst.NumArgs(); ++k) {
                if (!collect_pre_loop_deps(collect_pre_loop_deps, inst.Arg(k), 8, out_hoist,
                                           seen)) {
                    out_hoist.clear();
                    return false;
                }
            }
            return true;
        };

        // Case A: Unconditional implicit samples in anchor_blk -> splice directly to hoist_blk.
        {
            auto& m_insts = anchor_blk->Instructions();
            std::vector<IR::Inst*> to_splice;
            std::unordered_set<const IR::Inst*> queued;
            std::vector<IR::Inst*> deps;
            for (IR::Inst& inst : m_insts) {
                const IR::Opcode op{inst.GetOpcode()};
                if (IsSampleBarrierOp(op)) {
                    break;
                }
                if ((op != IR::Opcode::ImageSampleImplicitLod &&
                     op != IR::Opcode::BoundImageSampleImplicitLod &&
                     op != IR::Opcode::BindlessImageSampleImplicitLod &&
                     op != IR::Opcode::ImageSampleDrefImplicitLod &&
                     op != IR::Opcode::BoundImageSampleDrefImplicitLod &&
                     op != IR::Opcode::BindlessImageSampleDrefImplicitLod) ||
                    inst.HasAssociatedPseudoOperation()) {
                    continue;
                }
                if (args_pre_loop(inst, deps)) {
                    for (IR::Inst* const d : deps) {
                        if (queued.insert(d).second) {
                            to_splice.push_back(d);
                        }
                    }
                    if (queued.insert(&inst).second) {
                        to_splice.push_back(&inst);
                    }
                    ++hoisted;
                    if (used_guarded) {
                        ++guarded_hoisted;
                    }
                }
            }
            for (IR::Inst* const inst : to_splice) {
                const u32 src_rpo{def_rpo[inst]};
                IR::Block* const src_blk{program.blocks[src_rpo]};
                const auto it = IR::Block::InstructionList::s_iterator_to(*inst);
                hoist_blk->Instructions().splice(hoist_blk->Instructions().end(),
                                                 src_blk->Instructions(), it, std::next(it));
                def_rpo[inst] = hoist_rpo;
            }
        }

        // Case B: Conditional post-loop implicit samples in blocks dominated by anchor_blk ->
        // hoist DPdxFine/DPdyFine to hoist_blk and lower in-place to ImageGradient so helper lanes
        // can terminate before the cluster loop without speculatively executing the texture fetch.
        for (size_t b = 0; b < n_blocks; ++b) {
            IR::Block* const blk{program.blocks[b]};
            if (blk == anchor_blk || any_loop_blocks.contains(blk) ||
                dom.idom[b] == -1 || !dom.Dominates(anchor_rpo, static_cast<u32>(b))) {
                continue;
            }
            auto& b_insts = blk->Instructions();
            for (auto it = b_insts.begin(); it != b_insts.end(); ++it) {
                const IR::Opcode op{it->GetOpcode()};
                if (IsSampleBarrierOp(op)) {
                    break;
                }
                if ((op != IR::Opcode::ImageSampleImplicitLod &&
                     op != IR::Opcode::BoundImageSampleImplicitLod &&
                     op != IR::Opcode::BindlessImageSampleImplicitLod) ||
                    it->HasAssociatedPseudoOperation()) {
                    continue;
                }
                const auto info{it->Flags<IR::TextureInstInfo>()};
                if (info.has_bias || info.has_lod_clamp || info.is_depth != 0) {
                    continue;
                }
                if (!it->Arg(3).IsEmpty()) {
                    continue;
                }
                std::vector<IR::Inst*> coord_deps;
                std::unordered_set<const IR::Inst*> coord_seen;
                if (!collect_pre_loop_deps(collect_pre_loop_deps, it->Arg(1), 8, coord_deps,
                                           coord_seen)) {
                    continue;
                }
                const IR::Value coords{it->Arg(1).Resolve()};
                const IR::Type ctype{coords.Type()};
                u32 num_derivs{0U};
                IR::Opcode extract_op{IR::Opcode::Void};
                switch (info.type) {
                case TextureType::Color2D:
                    if (ctype == IR::Type::F32x2) {
                        num_derivs = 2U;
                        extract_op = IR::Opcode::CompositeExtractF32x2;
                    }
                    break;
                case TextureType::ColorArray2D:
                    if (ctype == IR::Type::F32x3) {
                        num_derivs = 2U;
                        extract_op = IR::Opcode::CompositeExtractF32x3;
                    }
                    break;
                case TextureType::Color3D:
                case TextureType::ColorCube:
                    if (ctype == IR::Type::F32x3) {
                        num_derivs = 3U;
                        extract_op = IR::Opcode::CompositeExtractF32x3;
                    }
                    break;
                case TextureType::ColorArrayCube:
                    if (ctype == IR::Type::F32x4) {
                        num_derivs = 3U;
                        extract_op = IR::Opcode::CompositeExtractF32x4;
                    }
                    break;
                default:
                    break;
                }
                if (num_derivs == 0U) {
                    continue;
                }
                const auto pre_end = hoist_blk->end();
                for (IR::Inst* const d : coord_deps) {
                    const u32 src_rpo{def_rpo[d]};
                    if (src_rpo != hoist_rpo) {
                        IR::Block* const src_blk{program.blocks[src_rpo]};
                        const auto dit_s = IR::Block::InstructionList::s_iterator_to(*d);
                        hoist_blk->Instructions().splice(pre_end, src_blk->Instructions(),
                                                         dit_s, std::next(dit_s));
                        def_rpo[d] = hoist_rpo;
                    }
                }
                const auto mk_pre = [&](IR::Opcode nop, std::initializer_list<IR::Value> args) {
                    IR::Inst* const ni{&*hoist_blk->PrependNewInst(pre_end, nop, args)};
                    def_rpo[ni] = hoist_rpo;
                    return IR::Value{ni};
                };
                const IR::Value cx{mk_pre(extract_op, {coords, IR::Value{0U}})};
                const IR::Value cy{mk_pre(extract_op, {coords, IR::Value{1U}})};
                const IR::Value dxdx{mk_pre(IR::Opcode::DPdxFine, {cx})};
                const IR::Value dxdy{mk_pre(IR::Opcode::DPdyFine, {cx})};
                const IR::Value dydx{mk_pre(IR::Opcode::DPdxFine, {cy})};
                const IR::Value dydy{mk_pre(IR::Opcode::DPdyFine, {cy})};
                const IR::Value deriv1{
                    mk_pre(IR::Opcode::CompositeConstructF32x4, {dxdx, dxdy, dydx, dydy})};
                IR::Value deriv2{};
                if (num_derivs == 3U) {
                    const IR::Value cz{mk_pre(extract_op, {coords, IR::Value{2U}})};
                    const IR::Value dzdx{mk_pre(IR::Opcode::DPdxFine, {cz})};
                    const IR::Value dzdy{mk_pre(IR::Opcode::DPdyFine, {cz})};
                    deriv2 = mk_pre(IR::Opcode::CompositeConstructF32x2, {dzdx, dzdy});
                }
                IR::TextureInstInfo new_info{info};
                new_info.num_derivatives.Assign(num_derivs);
                const IR::Opcode grad_op{
                    op == IR::Opcode::BoundImageSampleImplicitLod
                        ? IR::Opcode::BoundImageGradient
                        : (op == IR::Opcode::BindlessImageSampleImplicitLod
                               ? IR::Opcode::BindlessImageGradient
                               : IR::Opcode::ImageGradient)};
                IR::Inst* const new_grad{&*blk->PrependNewInst(
                    it, grad_op,
                    {it->Arg(0).Resolve(), coords, deriv1, deriv2, IR::Value{}}, new_info.raw)};
                def_rpo[new_grad] = static_cast<u32>(b);
                it->ReplaceUsesWith(IR::Value{new_grad});
                need_cleanup = true;
                ++hoisted;
                if (used_guarded) {
                    ++guarded_hoisted;
                }
            }
        }
    }

    if (need_cleanup) {
        ResolveSyntaxListConditions(program);
        IdentityRemovalPass(program);
        DeadCodeEliminationPass(program);
    }
    if (hoisted > 0U) {
        Shader::GetW86S2Stats().fs_postloop_hoisted.fetch_add(hoisted, std::memory_order_relaxed);
    }
    if (guarded_hoisted > 0U) {
        Shader::GetW88Stats().guarded_hoist.fetch_add(guarded_hoisted, std::memory_order_relaxed);
    }
}

void PostLoopSinkPass(IR::Program& program) {
    if (program.stage != Stage::Fragment || program.blocks.size() < 3U) {
        return;
    }
    const size_t n_blocks{program.blocks.size()};
    const DomTree dom{ComputeDominators(program)};
    const auto& blk_rpo = dom.blk_rpo;
    const auto& idom = dom.idom;
    const auto dominates = [&](u32 a, u32 b) -> bool { return dom.Dominates(a, b); };

    // Identify top-level loops with >= 200 instructions in body_blocks
    struct TopLoop {
        IR::Block* merge_blk{};
        u32 merge_rpo{};
        u32 min_body_rpo{UINT32_MAX};
        std::unordered_set<const IR::Block*> body_blocks;
        size_t body_inst_count{0U};
    };
    std::vector<TopLoop> loops;
    {
        u32 depth{0U};
        TopLoop cur{};
        for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
            switch (node.type) {
            case IR::AbstractSyntaxNode::Type::Loop:
                if (depth == 0U) {
                    cur = TopLoop{};
                    cur.merge_blk = node.data.loop.merge;
                }
                ++depth;
                break;
            case IR::AbstractSyntaxNode::Type::Repeat:
                if (depth > 0U) {
                    --depth;
                    if (depth == 0U && cur.merge_blk && cur.body_inst_count >= 200U) {
                        if (const auto mit = blk_rpo.find(cur.merge_blk); mit != blk_rpo.end()) {
                            cur.merge_rpo = mit->second;
                            if (cur.min_body_rpo < UINT32_MAX && idom[cur.merge_rpo] != -1) {
                                loops.push_back(std::move(cur));
                            }
                        }
                    }
                }
                break;
            case IR::AbstractSyntaxNode::Type::Block:
                if (depth > 0U && node.data.block) {
                    cur.body_blocks.insert(node.data.block);
                    cur.body_inst_count += node.data.block->Instructions().size();
                    if (const auto it = blk_rpo.find(node.data.block); it != blk_rpo.end()) {
                        cur.min_body_rpo = (std::min)(cur.min_body_rpo, it->second);
                    }
                }
                break;
            default:
                break;
            }
        }
    }
    if (loops.empty()) {
        return;
    }

    // Collect instructions used by control-flow conditions in syntax_list (never sink these)
    std::unordered_set<const IR::Inst*> cfg_cond_insts;
    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        IR::Value cond;
        if (node.type == IR::AbstractSyntaxNode::Type::If) {
            cond = node.data.if_node.cond;
        } else if (node.type == IR::AbstractSyntaxNode::Type::Break) {
            cond = node.data.break_node.cond;
        } else if (node.type == IR::AbstractSyntaxNode::Type::Repeat) {
            cond = node.data.repeat.cond;
        } else {
            continue;
        }
        if (const IR::Inst* const ci = cond.Resolve().TryInstRecursive()) {
            cfg_cond_insts.insert(ci);
        }
    }

    u64 total_sunk{0U};
    u64 guarded_sunk{0U};
    for (const TopLoop& loop : loops) {
        const GuardedLoopAnchor anchor{ResolveGuardedLoopJoinRpo(
            program, dom, loop.merge_rpo, loop.min_body_rpo, loop.body_blocks)};
        IR::Block* const anchor_blk{program.blocks[anchor.anchor_rpo]};
        const u32 anchor_rpo{anchor.anchor_rpo};
        // Map every inst -> defining block & RPO
        std::unordered_map<const IR::Inst*, IR::Block*> def_blk;
        std::unordered_map<const IR::Inst*, u32> def_rpo;
        std::unordered_map<const IR::Inst*, u32> def_pos;
        for (size_t b = 0; b < n_blocks; ++b) {
            u32 pos{0U};
            for (IR::Inst& inst : program.blocks[b]->Instructions()) {
                def_blk.emplace(&inst, program.blocks[b]);
                def_rpo.emplace(&inst, static_cast<u32>(b));
                def_pos.emplace(&inst, pos++);
            }
        }
        // Build user list per instruction (and flag any use outside anchor_blk-dominated region
        // or inside a Phi of anchor_blk itself).
        std::unordered_map<const IR::Inst*, std::vector<const IR::Inst*>> users;
        std::unordered_set<const IR::Inst*> non_post_loop_used;
        std::unordered_set<const IR::Inst*> cross;
        for (size_t b = 0; b < n_blocks; ++b) {
            const IR::Block* const blk{program.blocks[b]};
            const bool in_body{loop.body_blocks.contains(blk)};
            const bool post_dom{idom[b] != -1 && dominates(anchor_rpo, static_cast<u32>(b)) &&
                                !in_body};
            for (const IR::Inst& inst : blk->Instructions()) {
                const bool is_merge_phi{blk == anchor_blk &&
                                        inst.GetOpcode() == IR::Opcode::Phi};
                for (size_t k = 0; k < inst.NumArgs(); ++k) {
                    const IR::Inst* const src{inst.Arg(k).Resolve().TryInstRecursive()};
                    if (!src) {
                        continue;
                    }
                    users[src].push_back(&inst);
                    const auto dit = def_rpo.find(src);
                    if (dit == def_rpo.end()) {
                        continue;
                    }
                    const bool is_pre_loop{dit->second < loop.min_body_rpo &&
                                           dominates(dit->second, anchor_rpo)};
                    if (!is_pre_loop) {
                        continue;
                    }
                    if (in_body || post_dom) {
                        cross.insert(src);
                    }
                    if (!post_dom || is_merge_phi) {
                        non_post_loop_used.insert(src);
                    }
                }
            }
        }
        for (const IR::Inst* const ci : cfg_cond_insts) {
            non_post_loop_used.insert(ci);
        }

        // Insertion point in anchor_blk: right after leading Phi instructions
        auto& merge_list{anchor_blk->Instructions()};
        auto insert_it{merge_list.begin()};
        while (insert_it != merge_list.end() && insert_it->GetOpcode() == IR::Opcode::Phi) {
            ++insert_it;
        }

        std::unordered_set<const IR::Inst*> sunk_set;
        // Fixed-point sinking of strictly non-expanding post-loop-only instructions
        bool progress{true};
        while (progress) {
            progress = false;
            std::vector<IR::Inst*> batch;
            for (const IR::Inst* const cand_c : cross) {
                if (sunk_set.contains(cand_c) || non_post_loop_used.contains(cand_c)) {
                    continue;
                }
                IR::Inst* const cand{const_cast<IR::Inst*>(cand_c)};
                if (cand->MayHaveSideEffects() || cand->HasAssociatedPseudoOperation()) {
                    continue;
                }
                const IR::Opcode op{cand->GetOpcode()};
                if (op == IR::Opcode::Phi || op == IR::Opcode::IsHelperInvocation) {
                    continue;
                }
                // Check all users are either in post_dom or already sunk
                bool all_users_post{true};
                if (const auto uit = users.find(cand); uit != users.end()) {
                    for (const IR::Inst* const u : uit->second) {
                        if (sunk_set.contains(u)) {
                            continue;
                        }
                        const auto udit = def_rpo.find(u);
                        if (udit == def_rpo.end() || idom[udit->second] == -1 ||
                            !dominates(anchor_rpo, udit->second)) {
                            all_users_post = false;
                            break;
                        }
                        if (def_blk[u] == anchor_blk && u->GetOpcode() == IR::Opcode::Phi) {
                            all_users_post = false;
                            break;
                        }
                    }
                }
                if (!all_users_post) {
                    continue;
                }
                // Strictly non-expanding profitability invariant:
                // (a) constant-offset GetCbuf* (0 VGPR inputs), OR
                // (b) pure non-SFU ALU op with <= 1 newly exposed non-imm, non-cbuf, non-cross op
                bool profitable{false};
                if (IsConstCbufLoad(*cand)) {
                    profitable = true;
                } else if (IsPureNonSfuAluOpcode(op)) {
                    std::unordered_set<const IR::Inst*> newly_exposed;
                    bool bad_arg{false};
                    for (size_t k = 0; k < cand->NumArgs(); ++k) {
                        const IR::Value r{cand->Arg(k).Resolve()};
                        if (r.IsImmediate() || r.IsEmpty()) {
                            continue;
                        }
                        const IR::Inst* const src{r.TryInstRecursive()};
                        if (!src) {
                            bad_arg = true;
                            break;
                        }
                        if (IsConstCbufLoad(*src)) {
                            continue;
                        }
                        if (cross.contains(src) || sunk_set.contains(src)) {
                            continue;
                        }
                        newly_exposed.insert(src);
                    }
                    if (!bad_arg && newly_exposed.size() <= 1U) {
                        profitable = true;
                    }
                }
                if (profitable) {
                    batch.push_back(cand);
                }
            }
            if (batch.empty()) {
                break;
            }
            // Sort batch in reverse-RPO / reverse-position order so splicing at insert_it
            // (and updating insert_it to each newly spliced inst) preserves def-before-use!
            std::sort(batch.begin(), batch.end(), [&](const IR::Inst* a, const IR::Inst* b) {
                const u32 ra{def_rpo[a]};
                const u32 rb{def_rpo[b]};
                if (ra != rb) {
                    return ra > rb;
                }
                return def_pos[a] > def_pos[b];
            });
            for (IR::Inst* const x : batch) {
                IR::Block* const src_blk{def_blk[x]};
                if (!src_blk || src_blk == anchor_blk) {
                    continue;
                }
                auto& src_list{src_blk->Instructions()};
                const auto x_it{IR::Block::InstructionList::s_iterator_to(*x)};
                merge_list.splice(insert_it, src_list, x_it, std::next(x_it));
                insert_it = x_it;
                def_blk[x] = anchor_blk;
                def_rpo[x] = anchor_rpo;
                sunk_set.insert(x);
                cross.erase(x);
                for (size_t k = 0; k < x->NumArgs(); ++k) {
                    const IR::Inst* const src{x->Arg(k).Resolve().TryInstRecursive()};
                    if (!src || sunk_set.contains(src)) {
                        continue;
                    }
                    const auto dit = def_rpo.find(src);
                    if (dit != def_rpo.end() && dit->second < loop.min_body_rpo &&
                        dominates(dit->second, anchor_rpo)) {
                        cross.insert(src);
                    }
                }
                ++total_sunk;
                if (anchor.is_guarded) {
                    ++guarded_sunk;
                }
                progress = true;
            }
        }
    }
    if (total_sunk > 0U) {
        Shader::GetW82Ir3Stats().fs_sunk.fetch_add(total_sunk, std::memory_order_relaxed);
    }
    if (guarded_sunk > 0U) {
        Shader::GetW88Stats().guarded_sunk.fetch_add(guarded_sunk, std::memory_order_relaxed);
    }
}

void MergeSameCondIfPass(IR::Program& program) {
    if (!Shader::W88GuardedLoopOptEnabled() || program.syntax_list.size() < 8U) {
        return;
    }
    auto has_merge_barrier = [](const IR::Block& blk) noexcept -> bool {
        for (const IR::Inst& inst : blk.Instructions()) {
            const IR::Opcode op{inst.GetOpcode()};
            if (op == IR::Opcode::Phi || op == IR::Opcode::DemoteToHelperInvocation ||
                op == IR::Opcode::Barrier || op == IR::Opcode::WorkgroupMemoryBarrier ||
                op == IR::Opcode::SubgroupBarrier || op == IR::Opcode::DeviceMemoryBarrier) {
                return true;
            }
        }
        return false;
    };
    u64 merged_count{0U};
    auto& syn = program.syntax_list;
    size_t i = 1U;
    while (i + 7U < syn.size()) {
        if (syn[i - 1].type != IR::AbstractSyntaxNode::Type::Block ||
            syn[i].type != IR::AbstractSyntaxNode::Type::If ||
            syn[i + 1].type != IR::AbstractSyntaxNode::Type::Block ||
            syn[i + 2].type != IR::AbstractSyntaxNode::Type::EndIf ||
            syn[i + 3].type != IR::AbstractSyntaxNode::Type::Block ||
            syn[i + 4].type != IR::AbstractSyntaxNode::Type::If ||
            syn[i + 5].type != IR::AbstractSyntaxNode::Type::Block ||
            syn[i + 6].type != IR::AbstractSyntaxNode::Type::EndIf ||
            syn[i + 7].type != IR::AbstractSyntaxNode::Type::Block) {
            ++i;
            continue;
        }
        IR::Block* const hdr{syn[i - 1].data.block};
        IR::Block* const body1{syn[i].data.if_node.body};
        IR::Block* const merge1{syn[i].data.if_node.merge};
        IR::Block* const body2{syn[i + 4].data.if_node.body};
        IR::Block* const merge2{syn[i + 4].data.if_node.merge};
        const IR::Inst* const c1{syn[i].data.if_node.cond.Resolve().TryInstRecursive()};
        const IR::Inst* const c2{syn[i + 4].data.if_node.cond.Resolve().TryInstRecursive()};
        if (!hdr || !body1 || !merge1 || !body2 || !merge2 || !c1 || c1 != c2 ||
            syn[i + 1].data.block != body1 || syn[i + 2].data.end_if.merge != merge1 ||
            syn[i + 3].data.block != merge1 || syn[i + 5].data.block != body2 ||
            syn[i + 6].data.end_if.merge != merge2 || syn[i + 7].data.block != merge2 ||
            hdr == body1 || hdr == merge1 || hdr == body2 || hdr == merge2 ||
            body1 == merge1 || body1 == body2 || body1 == merge2 ||
            merge1 == body2 || merge1 == merge2 || body2 == merge2) {
            ++i;
            continue;
        }
        if (has_merge_barrier(*body1) || has_merge_barrier(*body2)) {
            ++i;
            continue;
        }
        // Verify merge1/merge2 predecessor structure is strictly the two diamond arms
        if (merge1->ImmPredecessors().size() != 2U || merge2->ImmPredecessors().size() != 2U) {
            ++i;
            continue;
        }
        // Verify merge1 contains only Phis with predecessors (body1, hdr)
        bool merge1_ok{true};
        std::unordered_map<const IR::Inst*, std::pair<IR::Value, IR::Value>> m1_phis;
        for (const IR::Inst& inst : merge1->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi || inst.NumArgs() != 2U) {
                merge1_ok = false;
                break;
            }
            IR::Block* const b0{inst.PhiBlock(0)};
            IR::Block* const b1{inst.PhiBlock(1)};
            if (b0 == body1 && b1 == hdr) {
                m1_phis.emplace(&inst, std::make_pair(inst.Arg(0), inst.Arg(1)));
            } else if (b0 == hdr && b1 == body1) {
                m1_phis.emplace(&inst, std::make_pair(inst.Arg(1), inst.Arg(0)));
            } else {
                merge1_ok = false;
                break;
            }
        }
        if (!merge1_ok) {
            ++i;
            continue;
        }
        // Verify no other syntax_list node or Phi outside merge2 references merge1 or body2
        bool external_ref{false};
        for (size_t k = 0; k < syn.size(); ++k) {
            if (k >= i && k <= i + 6U) {
                continue;
            }
            const auto& n = syn[k];
            const auto bad = [&](const IR::Block* b) { return b == merge1 || b == body2; };
            if ((n.type == IR::AbstractSyntaxNode::Type::Block && bad(n.data.block)) ||
                (n.type == IR::AbstractSyntaxNode::Type::If &&
                 (bad(n.data.if_node.body) || bad(n.data.if_node.merge))) ||
                (n.type == IR::AbstractSyntaxNode::Type::EndIf && bad(n.data.end_if.merge)) ||
                (n.type == IR::AbstractSyntaxNode::Type::Loop &&
                 (bad(n.data.loop.body) || bad(n.data.loop.continue_block) ||
                  bad(n.data.loop.merge))) ||
                (n.type == IR::AbstractSyntaxNode::Type::Break &&
                 (bad(n.data.break_node.merge) || bad(n.data.break_node.skip)))) {
                external_ref = true;
                break;
            }
        }
        if (!external_ref) {
            for (const IR::Block* const blk : program.blocks) {
                if (blk == merge2) {
                    continue;
                }
                for (const IR::Inst& inst : blk->Instructions()) {
                    if (inst.GetOpcode() != IR::Opcode::Phi) {
                        break;
                    }
                    for (size_t a = 0; a < inst.NumArgs(); ++a) {
                        const IR::Block* const pb{inst.PhiBlock(a)};
                        if (pb == merge1 || pb == body2) {
                            external_ref = true;
                            break;
                        }
                    }
                    if (external_ref) {
                        break;
                    }
                }
                if (external_ref) {
                    break;
                }
            }
        }
        if (external_ref) {
            ++i;
            continue;
        }
        // Rewrite uses of merge1 Phis inside body2 to their then-arm values (cond is true in body2)
        if (!m1_phis.empty()) {
            for (IR::Inst& inst : body2->Instructions()) {
                for (size_t a = 0; a < inst.NumArgs(); ++a) {
                    const IR::Inst* const src{inst.Arg(a).Resolve().TryInstRecursive()};
                    if (const auto mit = m1_phis.find(src); mit != m1_phis.end()) {
                        inst.SetArg(a, mit->second.first);
                    }
                }
            }
        }
        // Update merge2 Phis: body2 -> body1, merge1 -> hdr (and resolve merge1 Phi on else-arm)
        for (IR::Inst& inst : merge2->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                break;
            }
            for (size_t a = 0; a < inst.NumArgs(); ++a) {
                IR::Block* const pb{inst.PhiBlock(a)};
                if (pb == body2) {
                    inst.SetPhiBlock(a, body1);
                } else if (pb == merge1) {
                    inst.SetPhiBlock(a, hdr);
                    const IR::Inst* const src{inst.Arg(a).Resolve().TryInstRecursive()};
                    if (const auto mit = m1_phis.find(src); mit != m1_phis.end()) {
                        inst.SetArg(a, mit->second.second);
                    }
                }
            }
        }
        // Splice body2 instructions into body1 and merge1 Phis into front of merge2
        body1->Instructions().splice(body1->Instructions().end(), body2->Instructions());
        merge2->Instructions().splice(merge2->Instructions().begin(), merge1->Instructions());
        // Update CFG edges: hdr -> (body1, merge2), body1 -> merge2
        hdr->RemoveBranch(merge1);
        hdr->AddBranch(merge2);
        body1->RemoveBranch(merge1);
        body1->AddBranch(merge2);
        merge1->RemoveBranch(body2);
        merge1->RemoveBranch(merge2);
        body2->RemoveBranch(merge2);
        // Update syntax_list: If1/EndIf1 merge -> merge2; erase Block(merge1), If2, Block(body2), EndIf2
        syn[i].data.if_node.merge = merge2;
        syn[i + 2].data.end_if.merge = merge2;
        syn.erase(syn.begin() + static_cast<ptrdiff_t>(i + 3U),
                  syn.begin() + static_cast<ptrdiff_t>(i + 7U));
        // Remove merge1 and body2 from program.blocks
        std::erase_if(program.blocks,
                      [&](const IR::Block* b) { return b == merge1 || b == body2; });
        ++merged_count;
        // Keep i unchanged to collapse 3+ adjacent same-cond diamonds in one sweep
    }
    if (merged_count > 0U) {
        Shader::GetW88Stats().same_cond_merged.fetch_add(merged_count, std::memory_order_relaxed);
    }
}

} // namespace Shader::Optimization
