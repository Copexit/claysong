// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <iterator>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"

namespace Shader::Optimization {
namespace {
bool IsExternalMemWriteOrBarrier(const IR::Inst& inst) noexcept {
    if (!inst.MayHaveSideEffects()) {
        return false;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::ConditionRef:
    case IR::Opcode::Reference:
    case IR::Opcode::PhiMove:
    case IR::Opcode::Prologue:
    case IR::Opcode::Epilogue:
    case IR::Opcode::Join:
    case IR::Opcode::EmitVertex:
    case IR::Opcode::EndPrimitive:
    case IR::Opcode::SetAttribute:
    case IR::Opcode::SetAttributeIndexed:
    case IR::Opcode::SetPatch:
    case IR::Opcode::IsbeWriteAttribute:
    case IR::Opcode::IsbeWriteMapU8:
    case IR::Opcode::IsbeWriteMapU32:
    case IR::Opcode::SetFragColor:
    case IR::Opcode::SetSampleMask:
    case IR::Opcode::SetFragDepth:
    case IR::Opcode::WriteLocal:
    case IR::Opcode::WriteSharedU8:
    case IR::Opcode::WriteSharedU16:
    case IR::Opcode::WriteSharedU32:
    case IR::Opcode::WriteSharedU64:
    case IR::Opcode::WriteSharedU128:
        return false;
    default:
        return true;
    }
}

bool IsReadOnlyMemLoad(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadStorageS8:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadStorageS16:
    case IR::Opcode::LoadStorage32:
    case IR::Opcode::LoadStorage64:
    case IR::Opcode::LoadStorage128:
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::LoadGlobal32:
    case IR::Opcode::LoadGlobal64:
    case IR::Opcode::LoadGlobal128:
        return true;
    default:
        return false;
    }
}
} // namespace

void LoopInvariantCodeMotionPass(IR::Program& program) {
    const size_t n{program.post_order_blocks.size()};
    if (n < 2) {
        return;
    }
    bool no_mem_writes{true};
    for (const IR::Block* const b : program.blocks) {
        for (const IR::Inst& inst : b->Instructions()) {
            if (IsExternalMemWriteOrBarrier(inst)) {
                no_mem_writes = false;
                break;
            }
        }
        if (!no_mem_writes) {
            break;
        }
    }
    std::unordered_map<const IR::Block*, u32> rpo;
    rpo.reserve(n * 2);
    for (size_t i = 0; i < n; ++i) {
        rpo.emplace(program.post_order_blocks[n - 1 - i], static_cast<u32>(i));
    }
    u32 total_func_cond_live_out{0U};
    for (size_t hi = 0; hi < n; ++hi) {
        IR::Block* const header{program.post_order_blocks[n - 1 - hi]};
        IR::Block* preheader{nullptr};
        bool has_backedge{false};
        int outside_preds{0};
        for (IR::Block* const pred : header->ImmPredecessors()) {
            const auto it{rpo.find(pred)};
            if (it == rpo.end()) continue;
            if (it->second >= hi) {
                has_backedge = true;
            } else {
                preheader = pred;
                ++outside_preds;
            }
        }
        if (!has_backedge || outside_preds != 1 || !preheader || preheader->ImmSuccessors().size() != 1) continue;

        std::unordered_set<const IR::Block*> loop_blocks{header};
        std::vector<const IR::Block*> back_edges;
        std::vector<IR::Block*> work;
        for (IR::Block* const pred : header->ImmPredecessors()) {
            const auto it{rpo.find(pred)};
            if (it != rpo.end() && it->second >= hi) {
                back_edges.push_back(pred);
                if (loop_blocks.insert(pred).second) {
                    work.push_back(pred);
                }
            }
        }
        bool reducible{true};
        while (!work.empty() && reducible) {
            IR::Block* const cur{work.back()};
            work.pop_back();
            for (IR::Block* const pred : cur->ImmPredecessors()) {
                if (pred == header) {
                    continue;
                }
                const auto it{rpo.find(pred)};
                if (it == rpo.end() || it->second < hi) {
                    reducible = false;
                    break;
                }
                if (loop_blocks.insert(pred).second) {
                    work.push_back(pred);
                }
            }
        }
        if (!reducible) continue;

        std::unordered_set<const IR::Inst*> loop_defs;
        for (const IR::Block* const b : loop_blocks) {
            for (const IR::Inst& inst : b->Instructions()) {
                loop_defs.insert(&inst);
            }
        }

        const bool attr_ro =
            program.stage == Stage::Fragment || program.stage == Stage::VertexA || program.stage == Stage::VertexB;
        const auto is_hoistable = [attr_ro](IR::Opcode op) -> bool {
            switch (op) {
            case IR::Opcode::GetAttribute: case IR::Opcode::GetAttributeU32:
                return attr_ro;
            case IR::Opcode::GetCbufU8: case IR::Opcode::GetCbufS8:
            case IR::Opcode::GetCbufU16: case IR::Opcode::GetCbufS16:
            case IR::Opcode::GetCbufU32: case IR::Opcode::GetCbufF32:
            case IR::Opcode::GetCbufU32x2: case IR::Opcode::GetCbufU32x4:
            case IR::Opcode::WorkgroupId: case IR::Opcode::LocalInvocationId:
            case IR::Opcode::ImageQueryDimensions: case IR::Opcode::StorageBufferLength:
            case IR::Opcode::IAdd32: case IR::Opcode::ISub32: case IR::Opcode::IMul32:
            case IR::Opcode::UMulHigh32: case IR::Opcode::BitCount32:
            case IR::Opcode::FindSMsb32: case IR::Opcode::FindUMsb32:
            case IR::Opcode::IAdd64: case IR::Opcode::ISub64:
            case IR::Opcode::PackUint2x32: case IR::Opcode::UnpackUint2x32:
            case IR::Opcode::ConvertU64U32: case IR::Opcode::ConvertU32U64:
            case IR::Opcode::ShiftLeftLogical32: case IR::Opcode::ShiftLeftLogical64:
            case IR::Opcode::ShiftRightLogical32:
            case IR::Opcode::ShiftRightArithmetic32:
            case IR::Opcode::BitwiseAnd32: case IR::Opcode::BitwiseOr32: case IR::Opcode::BitwiseXor32:
            case IR::Opcode::BitwiseNot32:
            case IR::Opcode::BitFieldUExtract: case IR::Opcode::BitFieldSExtract: case IR::Opcode::BitFieldInsert:
            case IR::Opcode::BitCastU32F32: case IR::Opcode::BitCastF32U32:
            case IR::Opcode::FPAdd16: case IR::Opcode::FPMul16: case IR::Opcode::FPFma16:
            case IR::Opcode::FPMin16: case IR::Opcode::FPMax16: case IR::Opcode::FPSaturate16: case IR::Opcode::FPClamp16:
            case IR::Opcode::FPNeg16: case IR::Opcode::FPAbs16: case IR::Opcode::SelectF16:
            case IR::Opcode::PackFloat2x16: case IR::Opcode::UnpackFloat2x16:
            case IR::Opcode::CompositeExtractF16x2: case IR::Opcode::CompositeConstructF16x2:
            case IR::Opcode::FPAdd32: case IR::Opcode::FPMul32: case IR::Opcode::FPFma32:
            case IR::Opcode::FPMin32: case IR::Opcode::FPMax32: case IR::Opcode::FPClamp32:
            case IR::Opcode::FPNeg32: case IR::Opcode::FPAbs32: case IR::Opcode::FPRecip32:
            case IR::Opcode::FPRecipSqrt32: case IR::Opcode::FPSaturate32:
            case IR::Opcode::FPSqrt: case IR::Opcode::FPExp2: case IR::Opcode::FPLog2:
            case IR::Opcode::FPSin: case IR::Opcode::FPCos:
            case IR::Opcode::FPFloor32: case IR::Opcode::FPCeil32: case IR::Opcode::FPTrunc32: case IR::Opcode::FPRoundEven32:
            case IR::Opcode::FPOrdEqual32: case IR::Opcode::FPUnordEqual32:
            case IR::Opcode::FPOrdNotEqual32: case IR::Opcode::FPUnordNotEqual32:
            case IR::Opcode::FPOrdLessThan32: case IR::Opcode::FPUnordLessThan32:
            case IR::Opcode::FPOrdGreaterThan32: case IR::Opcode::FPUnordGreaterThan32:
            case IR::Opcode::FPOrdLessThanEqual32: case IR::Opcode::FPUnordLessThanEqual32:
            case IR::Opcode::FPOrdGreaterThanEqual32: case IR::Opcode::FPUnordGreaterThanEqual32:
            case IR::Opcode::ConvertF32F16: case IR::Opcode::ConvertF16F32:
            case IR::Opcode::ConvertF32S32: case IR::Opcode::ConvertF32U32:
            case IR::Opcode::ConvertS32F32: case IR::Opcode::ConvertU32F32:
            case IR::Opcode::PackHalf2x16: case IR::Opcode::UnpackHalf2x16:
            case IR::Opcode::CompositeExtractF32x2: case IR::Opcode::CompositeExtractF32x3: case IR::Opcode::CompositeExtractF32x4:
            case IR::Opcode::CompositeExtractU32x2: case IR::Opcode::CompositeExtractU32x3: case IR::Opcode::CompositeExtractU32x4:
            case IR::Opcode::CompositeConstructF32x2: case IR::Opcode::CompositeConstructF32x4:
            case IR::Opcode::CompositeConstructU32x2: case IR::Opcode::CompositeConstructU32x4:
            case IR::Opcode::SelectU1: case IR::Opcode::SelectU32: case IR::Opcode::SelectF32:
            case IR::Opcode::UMin32: case IR::Opcode::UMax32: case IR::Opcode::SMin32: case IR::Opcode::SMax32:
            case IR::Opcode::IEqual: case IR::Opcode::INotEqual:
            case IR::Opcode::SLessThan: case IR::Opcode::ULessThan:
            case IR::Opcode::SGreaterThan: case IR::Opcode::UGreaterThan:
            case IR::Opcode::SLessThanEqual: case IR::Opcode::ULessThanEqual:
            case IR::Opcode::SGreaterThanEqual: case IR::Opcode::UGreaterThanEqual:
            case IR::Opcode::LogicalAnd: case IR::Opcode::LogicalOr: case IR::Opcode::LogicalXor: case IR::Opcode::LogicalNot:
                return true;
            default:
                return false;
            }
        };

        static const bool licm_full = [] {
            const char* e = std::getenv("RX_VK_LICM_FULL");
            return !e || e[0] != '0';
        }();
        std::vector<IR::Block*> ordered_blocks;
        if (licm_full) {
            ordered_blocks.reserve(loop_blocks.size());
            for (size_t bi = hi; bi < n; ++bi) {
                IR::Block* const b{program.post_order_blocks[n - 1 - bi]};
                if (loop_blocks.contains(b)) {
                    ordered_blocks.push_back(b);
                }
            }
        } else {
            ordered_blocks.push_back(header);
        }

        const bool frag_licm_guard{
            program.stage == Stage::Fragment && licm_full && Shader::W72LicmGuardEnabled()};
        std::unordered_set<const IR::Block*> always_exec;
        if (frag_licm_guard) {
            always_exec.insert(header);
            std::unordered_set<const IR::Block*> back_edge_set(back_edges.begin(),
                                                               back_edges.end());
            std::unordered_set<const IR::Block*> visited;
            std::vector<const IR::Block*> dfs;
            for (const IR::Block* const cand : loop_blocks) {
                if (cand == header) {
                    continue;
                }
                visited.clear();
                dfs.clear();
                visited.insert(header);
                dfs.push_back(header);
                bool reaches_back_edge{false};
                while (!dfs.empty()) {
                    const IR::Block* const cur{dfs.back()};
                    dfs.pop_back();
                    if (back_edge_set.contains(cur)) {
                        reaches_back_edge = true;
                        break;
                    }
                    for (const IR::Block* const succ : cur->ImmSuccessors()) {
                        if (succ == cand || succ == header || !loop_blocks.contains(succ)) {
                            continue;
                        }
                        if (visited.insert(succ).second) {
                            dfs.push_back(succ);
                        }
                    }
                }
                if (!reaches_back_edge) {
                    always_exec.insert(cand);
                }
            }
        }
        const auto is_cheap_zero_vgpr_op = [](IR::Opcode op) -> bool {
            switch (op) {
            case IR::Opcode::GetAttribute:
            case IR::Opcode::GetAttributeU32:
            case IR::Opcode::GetCbufU8:
            case IR::Opcode::GetCbufS8:
            case IR::Opcode::GetCbufU16:
            case IR::Opcode::GetCbufS16:
            case IR::Opcode::GetCbufU32:
            case IR::Opcode::GetCbufF32:
            case IR::Opcode::GetCbufU32x2:
            case IR::Opcode::GetCbufU32x4:
            case IR::Opcode::BitCastU32F32:
            case IR::Opcode::BitCastF32U32:
            case IR::Opcode::CompositeExtractF16x2:
            case IR::Opcode::CompositeExtractF32x2:
            case IR::Opcode::CompositeExtractF32x3:
            case IR::Opcode::CompositeExtractF32x4:
            case IR::Opcode::CompositeExtractU32x2:
            case IR::Opcode::CompositeExtractU32x3:
            case IR::Opcode::CompositeExtractU32x4:
                return true;
            default:
                return false;
            }
        };

        bool changed{true};
        while (changed) {
            changed = false;
            for (IR::Block* const blk : ordered_blocks) {
                const bool cond_restricted{frag_licm_guard && !always_exec.contains(blk)};
                for (auto it = blk->begin(); it != blk->end();) {
                    IR::Inst& inst{*it};
                    auto next = std::next(it);
                    const bool op_hoistable{
                        is_hoistable(inst.GetOpcode()) &&
                        (!cond_restricted || is_cheap_zero_vgpr_op(inst.GetOpcode()))};
                    const bool can_hoist{
                        op_hoistable ||
                        (licm_full && no_mem_writes && blk == header && IsReadOnlyMemLoad(inst.GetOpcode()))};
                    if (!inst.HasAssociatedPseudoOperation() && can_hoist) {
                        bool invariant{true};
                        for (size_t a = 0; a < inst.NumArgs(); ++a) {
                            const IR::Value v{inst.Arg(a).Resolve()};
                            if (!v.IsImmediate() && loop_defs.contains(v.InstRecursive())) {
                                invariant = false;
                                break;
                            }
                        }
                        if (invariant) {
                            preheader->Instructions().splice(preheader->end(), blk->Instructions(), it, next);
                            loop_defs.erase(&inst);
                            changed = true;
                        }
                    }
                    it = next;
                }
            }
        }

        // W79 MAIN-V4-2: VGPR-budgeted conditional-block pure FP/SFU LICM hoisting.
        // Hard function-wide live-out cap (6) prevents Wave 17-33 VGPR spill and nested stacking.
        if (frag_licm_guard && Shader::W79LoopGgxLicmEnabled() && total_func_cond_live_out < 6U) {
            const auto is_pure_cond_alu_op = [](IR::Opcode op) -> bool {
                switch (op) {
                case IR::Opcode::FPMul32:
                case IR::Opcode::FPAdd32:
                case IR::Opcode::FPFma32:
                case IR::Opcode::FPNeg32:
                case IR::Opcode::FPAbs32:
                case IR::Opcode::FPMax32:
                case IR::Opcode::FPMin32:
                case IR::Opcode::FPClamp32:
                case IR::Opcode::FPSaturate32:
                    return true;
                default:
                    return false;
                }
            };
            const auto is_sfu_op = [](IR::Opcode op) -> bool {
                return op == IR::Opcode::FPRecip32 || op == IR::Opcode::FPRecipSqrt32 ||
                       op == IR::Opcode::FPSqrt;
            };
            // Prevent speculating rcp(0)/rsq(0) = +inf before W69PostCpCse,
            // which could otherwise turn downstream Sqrt(x) -> x * rsq(x) into 0.0f * Inf = NaN.
            auto is_proven_nonneg = [](auto&& self, const IR::Value& raw, int d) -> bool {
                if (d > 4) {
                    return false;
                }
                const IR::Value v{raw.Resolve()};
                if (v.IsImmediate()) {
                    return v.Type() == IR::Type::F32 && std::isfinite(v.F32()) &&
                           v.F32() >= 0.0f && !std::signbit(v.F32());
                }
                const IR::Inst* const i{v.TryInstRecursive()};
                if (!i) {
                    return false;
                }
                switch (i->GetOpcode()) {
                case IR::Opcode::FPAbs32:
                case IR::Opcode::FPSaturate32:
                    return true;
                case IR::Opcode::FPMax32:
                    return self(self, i->Arg(0), d + 1) || self(self, i->Arg(1), d + 1);
                case IR::Opcode::FPClamp32: {
                    const IR::Value lo{i->Arg(1).Resolve()};
                    return lo.IsImmediate() && lo.Type() == IR::Type::F32 &&
                           std::isfinite(lo.F32()) && lo.F32() >= 0.0f && !std::signbit(lo.F32());
                }
                case IR::Opcode::FPMul32:
                    return i->Arg(0).Resolve() == i->Arg(1).Resolve() ||
                           (self(self, i->Arg(0), d + 1) && self(self, i->Arg(1), d + 1));
                default:
                    return false;
                }
            };
            auto is_proven_strictly_pos = [&](auto&& self, const IR::Value& raw, int d) -> bool {
                if (d > 4) {
                    return false;
                }
                const IR::Value v{raw.Resolve()};
                if (v.IsImmediate()) {
                    return v.Type() == IR::Type::F32 && std::isfinite(v.F32()) &&
                           v.F32() >= 1e-18f;
                }
                const IR::Inst* const i{v.TryInstRecursive()};
                if (!i) {
                    return false;
                }
                switch (i->GetOpcode()) {
                case IR::Opcode::FPMax32:
                    return self(self, i->Arg(0), d + 1) || self(self, i->Arg(1), d + 1);
                case IR::Opcode::FPClamp32: {
                    const IR::Value lo{i->Arg(1).Resolve()};
                    return lo.IsImmediate() && lo.Type() == IR::Type::F32 &&
                           std::isfinite(lo.F32()) && lo.F32() >= 1e-18f;
                }
                case IR::Opcode::FPAdd32:
                    return (self(self, i->Arg(0), d + 1) &&
                            is_proven_nonneg(is_proven_nonneg, i->Arg(1), d + 1)) ||
                           (self(self, i->Arg(1), d + 1) &&
                            is_proven_nonneg(is_proven_nonneg, i->Arg(0), d + 1));
                case IR::Opcode::FPMul32:
                    return self(self, i->Arg(0), d + 1) && self(self, i->Arg(1), d + 1);
                default:
                    return false;
                }
            };
            const auto is_safe_cond_hoist_inst = [&](const IR::Inst& inst) -> bool {
                const IR::Opcode op{inst.GetOpcode()};
                if (is_pure_cond_alu_op(op)) {
                    return true;
                }
                if (op == IR::Opcode::FPRecip32 || op == IR::Opcode::FPRecipSqrt32) {
                    return is_proven_strictly_pos(is_proven_strictly_pos, inst.Arg(0), 0);
                }
                if (op == IR::Opcode::FPSqrt) {
                    return is_proven_nonneg(is_proven_nonneg, inst.Arg(0), 0);
                }
                return false;
            };

            // Step 1: Collect maximal fixed-point set of loop-invariant pure FP ops in conditional blocks.
            std::unordered_set<IR::Inst*> inv_pure;
            bool grow{true};
            while (grow) {
                grow = false;
                for (IR::Block* const blk : ordered_blocks) {
                    if (always_exec.contains(blk)) {
                        continue;
                    }
                    for (IR::Inst& inst : blk->Instructions()) {
                        if (inv_pure.contains(&inst) || inst.HasAssociatedPseudoOperation() ||
                            !is_safe_cond_hoist_inst(inst)) {
                            continue;
                        }
                        bool all_inv{true};
                        for (size_t a = 0; a < inst.NumArgs(); ++a) {
                            const IR::Value v{inst.Arg(a).Resolve()};
                            if (v.IsImmediate()) {
                                continue;
                            }
                            IR::Inst* const def{v.TryInstRecursive()};
                            if (def && loop_defs.contains(def) && !inv_pure.contains(def)) {
                                all_inv = false;
                                break;
                            }
                        }
                        if (all_inv) {
                            inv_pure.insert(&inst);
                            grow = true;
                        }
                    }
                }
            }

            if (!inv_pure.empty()) {
                // Step 2: Partition inv_pure into weakly-connected dependency components (undirected)
                // so unrelated conditional blocks do not crowd out the GGX cluster.
                std::unordered_map<IR::Inst*, std::vector<IR::Inst*>> adj;
                for (IR::Block* const blk : ordered_blocks) {
                    if (always_exec.contains(blk)) {
                        continue;
                    }
                    for (IR::Inst& inst : blk->Instructions()) {
                        if (!inv_pure.contains(&inst)) {
                            continue;
                        }
                        for (size_t a = 0; a < inst.NumArgs(); ++a) {
                            IR::Inst* const d{inst.Arg(a).Resolve().TryInstRecursive()};
                            if (d && inv_pure.contains(d)) {
                                adj[&inst].push_back(d);
                                adj[d].push_back(&inst);
                            }
                        }
                    }
                }

                // Find all inv_pure instructions consumed outside inv_pure (program-wide + syntax_list).
                std::unordered_set<const IR::Inst*> live_out_set;
                for (const IR::Block* const pb : program.post_order_blocks) {
                    for (const IR::Inst& u : pb->Instructions()) {
                        if (inv_pure.contains(const_cast<IR::Inst*>(&u))) {
                            continue;
                        }
                        for (size_t a = 0; a < u.NumArgs(); ++a) {
                            const IR::Inst* const d{u.Arg(a).Resolve().TryInstRecursive()};
                            if (d && inv_pure.contains(const_cast<IR::Inst*>(d))) {
                                live_out_set.insert(d);
                            }
                        }
                    }
                }
                for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
                    const IR::Value* cond{nullptr};
                    if (node.type == IR::AbstractSyntaxNode::Type::If) {
                        cond = &node.data.if_node.cond;
                    } else if (node.type == IR::AbstractSyntaxNode::Type::Break) {
                        cond = &node.data.break_node.cond;
                    } else if (node.type == IR::AbstractSyntaxNode::Type::Repeat) {
                        cond = &node.data.repeat.cond;
                    }
                    if (cond) {
                        const IR::Inst* const d{cond->Resolve().TryInstRecursive()};
                        if (d && inv_pure.contains(const_cast<IR::Inst*>(d))) {
                            live_out_set.insert(d);
                        }
                    }
                }

                struct Comp {
                    std::vector<IR::Inst*> nodes;
                    u32 boundary{};
                    u32 sfu{};
                    s32 score{};
                };
                std::vector<Comp> comps;
                std::unordered_set<IR::Inst*> seen;
                for (IR::Block* const blk : ordered_blocks) {
                    if (always_exec.contains(blk)) {
                        continue;
                    }
                    for (IR::Inst& inst : blk->Instructions()) {
                        IR::Inst* const start{&inst};
                        if (!inv_pure.contains(start) || !seen.insert(start).second) {
                            continue;
                        }
                        Comp c;
                        std::vector<IR::Inst*> q{start};
                        while (!q.empty()) {
                            IR::Inst* const cur{q.back()};
                            q.pop_back();
                            c.nodes.push_back(cur);
                            if (live_out_set.contains(cur)) {
                                ++c.boundary;
                            }
                            if (is_sfu_op(cur->GetOpcode())) {
                                ++c.sfu;
                            }
                            for (IR::Inst* const nxt : adj[cur]) {
                                if (seen.insert(nxt).second) {
                                    q.push_back(nxt);
                                }
                            }
                        }
                        // Strictly profitable: eliminates more ALU than live-outs introduced,
                        // OR hoists a safe SFU.
                        const bool profitable{(c.nodes.size() >= 3 && c.nodes.size() > c.boundary) ||
                                              (c.sfu > 0 && c.boundary <= 2)};
                        if (profitable && c.boundary > 0 && c.boundary <= 6U) {
                            c.score = static_cast<s32>(c.nodes.size()) -
                                      static_cast<s32>(c.boundary) +
                                      static_cast<s32>(c.sfu) * 4;
                            comps.push_back(std::move(c));
                        }
                    }
                }
                std::stable_sort(comps.begin(), comps.end(),
                                 [](const Comp& a, const Comp& b) { return a.score > b.score; });

                // Function-wide cap across ALL loops (including nested loops) prevents 6 + 6 = 12 stacking.
                constexpr u32 kMaxCondHoistLiveOut{6U};
                std::unordered_set<IR::Inst*> selected;
                for (const Comp& c : comps) {
                    if (total_func_cond_live_out + c.boundary > kMaxCondHoistLiveOut) {
                        continue;
                    }
                    total_func_cond_live_out += c.boundary;
                    selected.insert(c.nodes.begin(), c.nodes.end());
                }

                // Step 3: Splice selected instructions into preheader in RPO + forward instruction order
                // (guarantees every def is spliced strictly before all its uses -> 100% SSA-valid).
                if (!selected.empty()) {
                    for (IR::Block* const blk : ordered_blocks) {
                        if (always_exec.contains(blk)) {
                            continue;
                        }
                        for (auto it = blk->begin(); it != blk->end();) {
                            auto next = std::next(it);
                            if (selected.contains(&*it)) {
                                preheader->Instructions().splice(preheader->end(),
                                                                 blk->Instructions(), it, next);
                                loop_defs.erase(&*it);
                            }
                            it = next;
                        }
                    }
                }
            }
        }
    }
}

} // namespace Shader::Optimization
