// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <bit>
#include <cstdlib>
#include <optional>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "shader_recompiler/frontend/ir/abstract_syntax_list.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/post_order.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/type.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"

namespace Shader::Optimization {
namespace {

bool W60IrOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W60_IR_OPT")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    return enabled;
}

std::optional<IR::Opcode> SelectOpcodeForType(IR::Type type) noexcept {
    switch (type) {
    case IR::Type::U1:
        return IR::Opcode::SelectU1;
    case IR::Type::U16:
        return IR::Opcode::SelectU16;
    case IR::Type::U32:
        return IR::Opcode::SelectU32;
    case IR::Type::U64:
        return IR::Opcode::SelectU64;
    case IR::Type::F16:
        return IR::Opcode::SelectF16;
    case IR::Type::F32:
        return IR::Opcode::SelectF32;
    case IR::Type::F64:
        return IR::Opcode::SelectF64;
    default:
        return std::nullopt;
    }
}

bool IsPureSpeculatableAlu(const IR::Inst& inst) noexcept {
    if (inst.HasAssociatedPseudoOperation() || inst.MayHaveSideEffects()) {
        return false;
    }
    switch (inst.GetOpcode()) {
    // Pure integer arithmetic (no div/mod)
    case IR::Opcode::IAdd32:
    case IR::Opcode::IAdd64:
    case IR::Opcode::ISub32:
    case IR::Opcode::ISub64:
    case IR::Opcode::IMul32:
    case IR::Opcode::UMulHigh32:
    case IR::Opcode::INeg32:
    case IR::Opcode::INeg64:
    case IR::Opcode::IAbs32:
    case IR::Opcode::IAbs64:
    case IR::Opcode::ShiftLeftLogical32:
    case IR::Opcode::ShiftLeftLogical64:
    case IR::Opcode::ShiftRightLogical32:
    case IR::Opcode::ShiftRightLogical64:
    case IR::Opcode::ShiftRightArithmetic32:
    case IR::Opcode::ShiftRightArithmetic64:
    case IR::Opcode::BitwiseAnd32:
    case IR::Opcode::BitwiseOr32:
    case IR::Opcode::BitwiseXor32:
    case IR::Opcode::BitwiseNot32:
    case IR::Opcode::BitFieldInsert:
    case IR::Opcode::BitFieldSExtract:
    case IR::Opcode::BitFieldUExtract:
    case IR::Opcode::BitReverse32:
    case IR::Opcode::BitCount32:
    case IR::Opcode::FindSMsb32:
    case IR::Opcode::FindUMsb32:
    case IR::Opcode::SMin32:
    case IR::Opcode::UMin32:
    case IR::Opcode::SMax32:
    case IR::Opcode::UMax32:
    case IR::Opcode::SClamp32:
    case IR::Opcode::UClamp32:
    case IR::Opcode::IEqual:
    case IR::Opcode::INotEqual:
    case IR::Opcode::SLessThan:
    case IR::Opcode::ULessThan:
    case IR::Opcode::SLessThanEqual:
    case IR::Opcode::ULessThanEqual:
    case IR::Opcode::SGreaterThan:
    case IR::Opcode::UGreaterThan:
    case IR::Opcode::SGreaterThanEqual:
    case IR::Opcode::UGreaterThanEqual:
    // Logical
    case IR::Opcode::LogicalAnd:
    case IR::Opcode::LogicalOr:
    case IR::Opcode::LogicalXor:
    case IR::Opcode::LogicalNot:
    // Select
    case IR::Opcode::SelectU1:
    case IR::Opcode::SelectU16:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectU64:
    case IR::Opcode::SelectF16:
    case IR::Opcode::SelectF32:
    case IR::Opcode::SelectF64:
    // Pure FP ALU (no SFU/transcendentals)
    case IR::Opcode::FPAbs16:
    case IR::Opcode::FPAbs32:
    case IR::Opcode::FPAdd16:
    case IR::Opcode::FPAdd32:
    case IR::Opcode::FPFma16:
    case IR::Opcode::FPFma32:
    case IR::Opcode::FPMax16:
    case IR::Opcode::FPMax32:
    case IR::Opcode::FPMin16:
    case IR::Opcode::FPMin32:
    case IR::Opcode::FPMul16:
    case IR::Opcode::FPMul32:
    case IR::Opcode::FPNeg16:
    case IR::Opcode::FPNeg32:
    case IR::Opcode::FPSaturate16:
    case IR::Opcode::FPSaturate32:
    case IR::Opcode::FPClamp16:
    case IR::Opcode::FPClamp32:
    case IR::Opcode::FPRoundEven16:
    case IR::Opcode::FPRoundEven32:
    case IR::Opcode::FPFloor16:
    case IR::Opcode::FPFloor32:
    case IR::Opcode::FPCeil16:
    case IR::Opcode::FPCeil32:
    case IR::Opcode::FPTrunc16:
    case IR::Opcode::FPTrunc32:
    case IR::Opcode::FPOrdEqual16:
    case IR::Opcode::FPOrdEqual32:
    case IR::Opcode::FPUnordEqual16:
    case IR::Opcode::FPUnordEqual32:
    case IR::Opcode::FPOrdNotEqual16:
    case IR::Opcode::FPOrdNotEqual32:
    case IR::Opcode::FPUnordNotEqual16:
    case IR::Opcode::FPUnordNotEqual32:
    case IR::Opcode::FPOrdLessThan16:
    case IR::Opcode::FPOrdLessThan32:
    case IR::Opcode::FPUnordLessThan16:
    case IR::Opcode::FPUnordLessThan32:
    case IR::Opcode::FPOrdGreaterThan16:
    case IR::Opcode::FPOrdGreaterThan32:
    case IR::Opcode::FPUnordGreaterThan16:
    case IR::Opcode::FPUnordGreaterThan32:
    case IR::Opcode::FPOrdLessThanEqual16:
    case IR::Opcode::FPOrdLessThanEqual32:
    case IR::Opcode::FPUnordLessThanEqual16:
    case IR::Opcode::FPUnordLessThanEqual32:
    case IR::Opcode::FPOrdGreaterThanEqual16:
    case IR::Opcode::FPOrdGreaterThanEqual32:
    case IR::Opcode::FPUnordGreaterThanEqual16:
    case IR::Opcode::FPUnordGreaterThanEqual32:
    case IR::Opcode::FPIsNan16:
    case IR::Opcode::FPIsNan32:
    // Bitcasts, packs, conversions, composites
    case IR::Opcode::BitCastU16F16:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastF16U16:
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::PackUint2x32:
    case IR::Opcode::UnpackUint2x32:
    case IR::Opcode::PackFloat2x16:
    case IR::Opcode::UnpackFloat2x16:
    case IR::Opcode::PackHalf2x16:
    case IR::Opcode::UnpackHalf2x16:
    case IR::Opcode::ConvertS16F16:
    case IR::Opcode::ConvertS16F32:
    case IR::Opcode::ConvertS32F16:
    case IR::Opcode::ConvertS32F32:
    case IR::Opcode::ConvertU16F16:
    case IR::Opcode::ConvertU16F32:
    case IR::Opcode::ConvertU32F16:
    case IR::Opcode::ConvertU32F32:
    case IR::Opcode::ConvertU64U32:
    case IR::Opcode::ConvertU32U64:
    case IR::Opcode::ConvertF16F32:
    case IR::Opcode::ConvertF32F16:
    case IR::Opcode::ConvertF16S32:
    case IR::Opcode::ConvertF16U32:
    case IR::Opcode::ConvertF32S32:
    case IR::Opcode::ConvertF32U32:
    case IR::Opcode::ConvertU16U32:
    case IR::Opcode::ConvertU32U16:
    case IR::Opcode::ConvertU8U32:
    case IR::Opcode::ConvertU32U8:
    case IR::Opcode::ConvertS32S8:
    case IR::Opcode::ConvertS32S16:
    case IR::Opcode::CompositeConstructU32x2:
    case IR::Opcode::CompositeConstructU32x3:
    case IR::Opcode::CompositeConstructU32x4:
    case IR::Opcode::CompositeExtractU32x2:
    case IR::Opcode::CompositeExtractU32x3:
    case IR::Opcode::CompositeExtractU32x4:
    case IR::Opcode::CompositeInsertU32x2:
    case IR::Opcode::CompositeInsertU32x3:
    case IR::Opcode::CompositeInsertU32x4:
    case IR::Opcode::CompositeConstructF16x2:
    case IR::Opcode::CompositeConstructF16x3:
    case IR::Opcode::CompositeConstructF16x4:
    case IR::Opcode::CompositeExtractF16x2:
    case IR::Opcode::CompositeExtractF16x3:
    case IR::Opcode::CompositeExtractF16x4:
    case IR::Opcode::CompositeConstructF32x2:
    case IR::Opcode::CompositeConstructF32x3:
    case IR::Opcode::CompositeConstructF32x4:
    case IR::Opcode::CompositeExtractF32x2:
    case IR::Opcode::CompositeExtractF32x3:
    case IR::Opcode::CompositeExtractF32x4:
    case IR::Opcode::CompositeInsertF32x2:
    case IR::Opcode::CompositeInsertF32x3:
    case IR::Opcode::CompositeInsertF32x4:
        return true;
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
        return W60IrOptEnabled() && inst.Arg(0).IsImmediate() && inst.Arg(1).IsImmediate();
    default:
        return false;
    }
}

bool SameValue(const IR::Value& a_in, const IR::Value& b_in) noexcept {
    const IR::Value a{a_in.Resolve()};
    const IR::Value b{b_in.Resolve()};
    if (a.IsImmediate() != b.IsImmediate()) {
        return false;
    }
    if (!a.IsImmediate()) {
        return a.Inst() == b.Inst();
    }
    if (a.Type() != b.Type()) {
        return false;
    }
    switch (a.Type()) {
    case IR::Type::U1:
        return a.U1() == b.U1();
    case IR::Type::U8:
        return a.U8() == b.U8();
    case IR::Type::U16:
        return a.U16() == b.U16();
    case IR::Type::U32:
        return a.U32() == b.U32();
    case IR::Type::U64:
        return a.U64() == b.U64();
    case IR::Type::F32:
        return std::bit_cast<u32>(a.F32()) == std::bit_cast<u32>(b.F32());
    default:
        return false;
    }
}

IR::Value UnwrapCond(IR::Value v) {
    for (int depth = 0; depth < 16; ++depth) {
        v = v.Resolve();
        if (v.IsImmediate()) {
            return v;
        }
        const IR::Inst* const inst{v.TryInstRecursive()};
        if (!inst || inst->GetOpcode() != IR::Opcode::ConditionRef) {
            return v;
        }
        v = inst->Arg(0);
    }
    return v.Resolve();
}

std::pair<IR::Value, bool> UnwrapCondWithParity(IR::Value v) {
    bool inverted{false};
    for (int depth = 0; depth < 16; ++depth) {
        v = v.Resolve();
        if (v.IsImmediate()) {
            if (v.Type() == IR::Type::U1 && inverted) {
                return {IR::Value(!v.U1()), false};
            }
            return {v, inverted};
        }
        const IR::Inst* const inst{v.TryInstRecursive()};
        if (!inst) {
            return {v, inverted};
        }
        const IR::Opcode op{inst->GetOpcode()};
        if (op == IR::Opcode::ConditionRef) {
            v = inst->Arg(0);
            continue;
        }
        if (op == IR::Opcode::LogicalNot) {
            v = inst->Arg(0);
            inverted = !inverted;
            continue;
        }
        return {v, inverted};
    }
    v = v.Resolve();
    if (v.IsImmediate() && v.Type() == IR::Type::U1 && inverted) {
        return {IR::Value(!v.U1()), false};
    }
    return {v, inverted};
}

bool SameCondPolarity(const IR::Value& a, const IR::Value& b) {
    const auto [ba, na]{UnwrapCondWithParity(a)};
    const auto [bb, nb]{UnwrapCondWithParity(b)};
    return na == nb && SameValue(ba, bb);
}

bool OppositeCondPolarity(const IR::Value& a, const IR::Value& b) {
    const auto [ba, na]{UnwrapCondWithParity(a)};
    const auto [bb, nb]{UnwrapCondWithParity(b)};
    if (ba.IsImmediate() && bb.IsImmediate() && ba.Type() == IR::Type::U1 &&
        bb.Type() == IR::Type::U1) {
        return (ba.U1() ^ na) != (bb.U1() ^ nb);
    }
    return na != nb && SameValue(ba, bb);
}

bool IsSelectOpcode(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::SelectU1:
    case IR::Opcode::SelectU8:
    case IR::Opcode::SelectU16:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectU64:
    case IR::Opcode::SelectF16:
    case IR::Opcode::SelectF32:
    case IR::Opcode::SelectF64:
        return true;
    default:
        return false;
    }
}

bool IsPhiSupportedType(IR::Type type) noexcept {
    switch (type) {
    case IR::Type::U1:
    case IR::Type::U32:
    case IR::Type::F32:
        return true;
    default:
        return false;
    }
}

bool IsPureMerge1Inst(const IR::Inst& inst) noexcept {
    if (inst.HasAssociatedPseudoOperation() || inst.MayHaveSideEffects()) {
        return false;
    }
    if (IsPureSpeculatableAlu(inst)) {
        return true;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::SelectU8:
    case IR::Opcode::FPRecip32:
    case IR::Opcode::FPRecip64:
    case IR::Opcode::FPRecipSqrt32:
    case IR::Opcode::FPRecipSqrt64:
    case IR::Opcode::FPSqrt:
    case IR::Opcode::FPSin:
    case IR::Opcode::FPCos:
    case IR::Opcode::FPExp2:
    case IR::Opcode::FPLog2:
    case IR::Opcode::FPAbs64:
    case IR::Opcode::FPNeg64:
    case IR::Opcode::FPAdd64:
    case IR::Opcode::FPMul64:
    case IR::Opcode::FPFma64:
    case IR::Opcode::FPMax64:
    case IR::Opcode::FPMin64:
    case IR::Opcode::BitCastU64F64:
    case IR::Opcode::BitCastF64U64:
        return true;
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
        return inst.Arg(0).IsImmediate() && inst.Arg(1).IsImmediate();
    default:
        return false;
    }
}

} // namespace

void IfConversionPass(IR::Program& program) {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_IF_CONVERT")};
        return !e || e[0] != '0';
    }()};
    if (!enabled || program.syntax_list.size() < 4) {
        return;
    }
    static const size_t max_alu{[] {
        const char* const e{std::getenv("RX_VK_IF_CONVERT_MAX_ALU")};
        if (!e) {
            return size_t{5};
        }
        const int v{std::atoi(e)};
        return v < 0 ? size_t{0} : static_cast<size_t>(v);
    }()};

    auto& syntax{program.syntax_list};
    std::unordered_map<const IR::Block*, u32> syntax_refs;
    syntax_refs.reserve(program.blocks.size() * 2);
    for (const IR::AbstractSyntaxNode& node : syntax) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::Block:
            ++syntax_refs[node.data.block];
            break;
        case IR::AbstractSyntaxNode::Type::If:
            ++syntax_refs[node.data.if_node.body];
            ++syntax_refs[node.data.if_node.merge];
            break;
        case IR::AbstractSyntaxNode::Type::EndIf:
            ++syntax_refs[node.data.end_if.merge];
            break;
        case IR::AbstractSyntaxNode::Type::Loop:
            ++syntax_refs[node.data.loop.body];
            ++syntax_refs[node.data.loop.continue_block];
            ++syntax_refs[node.data.loop.merge];
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            ++syntax_refs[node.data.repeat.loop_header];
            ++syntax_refs[node.data.repeat.merge];
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            ++syntax_refs[node.data.break_node.merge];
            ++syntax_refs[node.data.break_node.skip];
            break;
        case IR::AbstractSyntaxNode::Type::Return:
        case IR::AbstractSyntaxNode::Type::Unreachable:
            break;
        }
    }

    std::unordered_map<const IR::Block*, u32> phi_refs;
    phi_refs.reserve(program.blocks.size() * 2);
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                break;
            }
            const size_t n{inst.NumArgs()};
            for (size_t k = 0; k < n; ++k) {
                ++phi_refs[inst.PhiBlock(k)];
            }
        }
    }

    std::vector<bool> erase_node(syntax.size(), false);
    std::unordered_set<IR::Block*> removed_blocks;

    for (size_t i = 1; i + 3 < syntax.size(); ++i) {
        if (syntax[i].type != IR::AbstractSyntaxNode::Type::If ||
            syntax[i - 1].type != IR::AbstractSyntaxNode::Type::Block ||
            syntax[i + 1].type != IR::AbstractSyntaxNode::Type::Block ||
            syntax[i + 2].type != IR::AbstractSyntaxNode::Type::EndIf ||
            syntax[i + 3].type != IR::AbstractSyntaxNode::Type::Block) {
            continue;
        }
        IR::Block* const cond_block{syntax[i - 1].data.block};
        IR::Block* const then_block{syntax[i].data.if_node.body};
        IR::Block* const merge_block{syntax[i].data.if_node.merge};
        if (syntax[i + 1].data.block != then_block ||
            syntax[i + 2].data.end_if.merge != merge_block ||
            syntax[i + 3].data.block != merge_block) {
            continue;
        }
        if (cond_block == then_block || cond_block == merge_block || then_block == merge_block) {
            continue;
        }
        // then_block must only appear in If.body + Block(then_block)
        // merge_block must only appear in If.merge + EndIf.merge + Block(merge_block)
        if (syntax_refs[then_block] != 2 || syntax_refs[merge_block] != 3) {
            continue;
        }

        const IR::Value raw_cond{syntax[i].data.if_node.cond};
        const IR::Value cond_val{Shader::W69PostCpCseEnabled() ? UnwrapCond(raw_cond) : raw_cond};
        if (!IR::AreTypesCompatible(cond_val.Type(), IR::Type::U1)) {
            continue;
        }

        // Phase 1 (0 insts) or Phase 2 (<= max_alu strictly pure ALU insts)
        size_t alu_count{0};
        bool then_ok{true};
        for (const IR::Inst& inst : then_block->Instructions()) {
            if (++alu_count > max_alu || !IsPureSpeculatableAlu(inst)) {
                then_ok = false;
                break;
            }
        }
        if (!then_ok) {
            continue;
        }

        // Validate all leading Phis in merge_block
        bool phis_ok{true};
        u32 merge_then_phi_refs{0};
        struct PhiRewrite {
            IR::Inst* phi;
            IR::Value true_val;
            IR::Value false_val;
            std::optional<IR::Opcode> select_op;
            bool identical;
        };
        std::vector<PhiRewrite> rewrites;
        for (IR::Inst& inst : merge_block->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                break;
            }
            if (inst.NumArgs() != 2) {
                phis_ok = false;
                break;
            }
            const IR::Block* const b0{inst.PhiBlock(0)};
            const IR::Block* const b1{inst.PhiBlock(1)};
            IR::Value v_true{};
            IR::Value v_false{};
            if (b0 == then_block && b1 == cond_block) {
                v_true = inst.Arg(0);
                v_false = inst.Arg(1);
                ++merge_then_phi_refs;
            } else if (b0 == cond_block && b1 == then_block) {
                v_false = inst.Arg(0);
                v_true = inst.Arg(1);
                ++merge_then_phi_refs;
            } else {
                phis_ok = false;
                break;
            }
            const bool identical{SameValue(v_true, v_false)};
            std::optional<IR::Opcode> select_op{};
            if (!identical) {
                const IR::Type phi_type{inst.Flags<IR::Type>()};
                select_op = SelectOpcodeForType(phi_type);
                if (!select_op || !IR::AreTypesCompatible(v_true.Type(), phi_type) ||
                    !IR::AreTypesCompatible(v_false.Type(), phi_type)) {
                    phis_ok = false;
                    break;
                }
            }
            rewrites.push_back({&inst, v_true, v_false, select_op, identical});
        }
        if (!phis_ok || merge_then_phi_refs != phi_refs[then_block]) {
            continue;
        }

        // Fold the diamond: splice then_block's pure ALU into cond_block, then emit Selects
        if (!then_block->empty()) {
            cond_block->Instructions().splice(cond_block->end(), then_block->Instructions());
        }
        for (const PhiRewrite& rw : rewrites) {
            if (rw.identical) {
                rw.phi->ReplaceUsesWith(rw.true_val);
            } else if (cond_val.IsImmediate()) {
                rw.phi->ReplaceUsesWith(cond_val.U1() ? rw.true_val : rw.false_val);
            } else {
                const auto sel_it{cond_block->PrependNewInst(
                    cond_block->end(), *rw.select_op, {cond_val, rw.true_val, rw.false_val})};
                rw.phi->ReplaceUsesWith(IR::Value(&*sel_it));
            }
        }

        cond_block->RemoveBranch(then_block);
        then_block->RemoveBranch(merge_block);

        erase_node[i] = true;
        erase_node[i + 1] = true;
        erase_node[i + 2] = true;
        removed_blocks.insert(then_block);
        i += 2;
    }

    bool any_block_removed{!removed_blocks.empty()};
    if (any_block_removed) {
        IR::AbstractSyntaxList new_syntax;
        new_syntax.reserve(syntax.size());
        for (size_t i = 0; i < syntax.size(); ++i) {
            if (!erase_node[i]) {
                new_syntax.push_back(syntax[i]);
            }
        }
        syntax = std::move(new_syntax);

        std::erase_if(program.blocks,
                      [&](IR::Block* b) { return removed_blocks.contains(b); });
    }

    const bool w60_merge{W60IrOptEnabled()};
    const bool w79_pred_fuse{Shader::W79PredFuseEnabled()};
    if ((!w60_merge && !w79_pred_fuse) || syntax.size() < 9) {
        if (any_block_removed && !syntax.empty()) {
            program.post_order_blocks = IR::PostOrder(syntax.front());
        }
        return;
    }

    // Wave 60-B (+ WILD-1 Part 1A when W79PredFuseEnabled()):
    // Merge adjacent single-block Ifs sharing the exact same U1 condition:
    //   Block(H) -> If(c, A, M1) -> Block(A) -> EndIf(M1) -> Block(M1)
    //            -> If(c, B, M2) -> Block(B) -> EndIf(M2) -> Block(M2)
    // becomes:
    //   Block(H) -> If(c, A, M2) -> Block(A;B) -> EndIf(M2) -> Block(M2)
    while (syntax.size() >= 9) {
        syntax_refs.clear();
        for (const IR::AbstractSyntaxNode& node : syntax) {
            switch (node.type) {
            case IR::AbstractSyntaxNode::Type::Block:
                ++syntax_refs[node.data.block];
                break;
            case IR::AbstractSyntaxNode::Type::If:
                ++syntax_refs[node.data.if_node.body];
                ++syntax_refs[node.data.if_node.merge];
                break;
            case IR::AbstractSyntaxNode::Type::EndIf:
                ++syntax_refs[node.data.end_if.merge];
                break;
            case IR::AbstractSyntaxNode::Type::Loop:
                ++syntax_refs[node.data.loop.body];
                ++syntax_refs[node.data.loop.continue_block];
                ++syntax_refs[node.data.loop.merge];
                break;
            case IR::AbstractSyntaxNode::Type::Repeat:
                ++syntax_refs[node.data.repeat.loop_header];
                ++syntax_refs[node.data.repeat.merge];
                break;
            case IR::AbstractSyntaxNode::Type::Break:
                ++syntax_refs[node.data.break_node.merge];
                ++syntax_refs[node.data.break_node.skip];
                break;
            case IR::AbstractSyntaxNode::Type::Return:
            case IR::AbstractSyntaxNode::Type::Unreachable:
                break;
            }
        }
        phi_refs.clear();
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                if (inst.GetOpcode() != IR::Opcode::Phi) {
                    break;
                }
                const size_t n{inst.NumArgs()};
                for (size_t k = 0; k < n; ++k) {
                    ++phi_refs[inst.PhiBlock(k)];
                }
            }
        }

        std::vector<bool> merge_erase(syntax.size(), false);
        std::unordered_set<IR::Block*> merged_removed;

        for (size_t i = 1; i + 7 < syntax.size(); ++i) {
            if (merge_erase[i - 1] ||
                syntax[i - 1].type != IR::AbstractSyntaxNode::Type::Block ||
                syntax[i].type != IR::AbstractSyntaxNode::Type::If ||
                syntax[i + 1].type != IR::AbstractSyntaxNode::Type::Block ||
                syntax[i + 2].type != IR::AbstractSyntaxNode::Type::EndIf ||
                syntax[i + 3].type != IR::AbstractSyntaxNode::Type::Block ||
                syntax[i + 4].type != IR::AbstractSyntaxNode::Type::If ||
                syntax[i + 5].type != IR::AbstractSyntaxNode::Type::Block ||
                syntax[i + 6].type != IR::AbstractSyntaxNode::Type::EndIf ||
                syntax[i + 7].type != IR::AbstractSyntaxNode::Type::Block) {
                continue;
            }
            IR::Block* const hdr{syntax[i - 1].data.block};
            IR::Block* const body_a{syntax[i].data.if_node.body};
            IR::Block* const merge1{syntax[i].data.if_node.merge};
            IR::Block* const body_b{syntax[i + 4].data.if_node.body};
            IR::Block* const merge2{syntax[i + 4].data.if_node.merge};
            if (syntax[i + 1].data.block != body_a ||
                syntax[i + 2].data.end_if.merge != merge1 ||
                syntax[i + 3].data.block != merge1 ||
                syntax[i + 5].data.block != body_b ||
                syntax[i + 6].data.end_if.merge != merge2 ||
                syntax[i + 7].data.block != merge2) {
                continue;
            }
            if (hdr == body_a || hdr == merge1 || hdr == body_b || hdr == merge2 ||
                body_a == merge1 || body_a == body_b || body_a == merge2 ||
                merge1 == body_b || merge1 == merge2 || body_b == merge2) {
                continue;
            }
            const IR::Value cond1{syntax[i].data.if_node.cond};
            const IR::Value cond2{syntax[i + 4].data.if_node.cond};
            if (w79_pred_fuse ? !SameCondPolarity(cond1, cond2) : !SameValue(cond1, cond2)) {
                continue;
            }
            if (syntax_refs[body_a] != 2 || syntax_refs[merge1] != 3 ||
                syntax_refs[body_b] != 2 || syntax_refs[merge2] != 3) {
                continue;
            }
            bool b_has_phi{false};
            for (const IR::Inst& inst : body_b->Instructions()) {
                if (inst.GetOpcode() == IR::Opcode::Phi) {
                    b_has_phi = true;
                    break;
                }
            }
            if (b_has_phi) {
                continue;
            }

            if (!w79_pred_fuse) {
                // Legacy Wave 60-B path (byte-identical when W79PredFuseEnabled() is off):
                // Verify merge1 contains ONLY 2-arg Phis with predecessors {hdr, body_a}
                bool m1_ok{true};
                u32 m1_a_refs{0};
                std::unordered_map<const IR::Inst*, std::pair<IR::Value, IR::Value>> m1_phis;
                for (const IR::Inst& inst : merge1->Instructions()) {
                    if (inst.GetOpcode() != IR::Opcode::Phi || inst.NumArgs() != 2) {
                        m1_ok = false;
                        break;
                    }
                    const IR::Block* const b0{inst.PhiBlock(0)};
                    const IR::Block* const b1{inst.PhiBlock(1)};
                    IR::Value v_true{};
                    IR::Value v_false{};
                    if (b0 == body_a && b1 == hdr) {
                        v_true = inst.Arg(0);
                        v_false = inst.Arg(1);
                    } else if (b0 == hdr && b1 == body_a) {
                        v_false = inst.Arg(0);
                        v_true = inst.Arg(1);
                    } else {
                        m1_ok = false;
                        break;
                    }
                    ++m1_a_refs;
                    m1_phis.emplace(&inst, std::pair{v_true, v_false});
                }
                if (!m1_ok || m1_a_refs != phi_refs[body_a]) {
                    continue;
                }
                if (!m1_phis.empty()) {
                    const IR::Value resolved_cond{cond2.Resolve()};
                    if (!resolved_cond.IsImmediate() && m1_phis.contains(resolved_cond.Inst())) {
                        continue;
                    }
                    bool m1_self_ref{false};
                    for (const auto& [phi_ptr, vals] : m1_phis) {
                        const IR::Value rt{vals.first.Resolve()};
                        const IR::Value rf{vals.second.Resolve()};
                        if ((!rt.IsImmediate() && m1_phis.contains(rt.Inst())) ||
                            (!rf.IsImmediate() && m1_phis.contains(rf.Inst()))) {
                            m1_self_ref = true;
                            break;
                        }
                    }
                    if (m1_self_ref) {
                        continue;
                    }
                }

                // Verify merge2's leading Phis are 2-arg with predecessors {merge1, body_b}
                bool m2_ok{true};
                u32 m2_m1_refs{0};
                u32 m2_b_refs{0};
                struct M2PhiRewrite {
                    IR::Inst* phi;
                    IR::Value v_true;
                    IR::Value v_false;
                };
                std::vector<M2PhiRewrite> m2_phis;
                for (IR::Inst& inst : merge2->Instructions()) {
                    if (inst.GetOpcode() != IR::Opcode::Phi) {
                        break;
                    }
                    if (inst.NumArgs() != 2) {
                        m2_ok = false;
                        break;
                    }
                    const IR::Block* const b0{inst.PhiBlock(0)};
                    const IR::Block* const b1{inst.PhiBlock(1)};
                    IR::Value v_true{};
                    IR::Value v_false{};
                    if (b0 == body_b && b1 == merge1) {
                        v_true = inst.Arg(0);
                        v_false = inst.Arg(1);
                    } else if (b0 == merge1 && b1 == body_b) {
                        v_false = inst.Arg(0);
                        v_true = inst.Arg(1);
                    } else {
                        m2_ok = false;
                        break;
                    }
                    ++m2_m1_refs;
                    ++m2_b_refs;
                    m2_phis.push_back({&inst, v_true, v_false});
                }
                if (!m2_ok || m2_m1_refs != phi_refs[merge1] || m2_b_refs != phi_refs[body_b]) {
                    continue;
                }

                // Substitute merge1 Phi uses inside body_b with their then-arm (body_a) values
                if (!m1_phis.empty()) {
                    for (IR::Inst& inst : body_b->Instructions()) {
                        const size_t n{inst.NumArgs()};
                        for (size_t k = 0; k < n; ++k) {
                            const IR::Value arg{inst.Arg(k).Resolve()};
                            if (arg.IsImmediate()) {
                                continue;
                            }
                            if (const auto it{m1_phis.find(arg.Inst())}; it != m1_phis.end()) {
                                inst.SetArg(k, it->second.first);
                            }
                        }
                    }
                }

                // Rewire merge2's Phis from predecessors {merge1, body_b} to {hdr, body_a}
                for (const M2PhiRewrite& rw : m2_phis) {
                    IR::Value new_true{rw.v_true};
                    if (const IR::Value rt{new_true.Resolve()}; !rt.IsImmediate()) {
                        if (const auto it{m1_phis.find(rt.Inst())}; it != m1_phis.end()) {
                            new_true = it->second.first;
                        }
                    }
                    IR::Value new_false{rw.v_false};
                    if (const IR::Value rf{new_false.Resolve()}; !rf.IsImmediate()) {
                        if (const auto it{m1_phis.find(rf.Inst())}; it != m1_phis.end()) {
                            new_false = it->second.second;
                        }
                    }
                    rw.phi->ClearArgs();
                    rw.phi->AddPhiOperand(hdr, new_false);
                    rw.phi->AddPhiOperand(body_a, new_true);
                    rw.phi->OrderPhiArgs();
                }

                // Splice body_b into body_a and merge1's Phis (still {hdr, body_a}) into merge2
                if (!body_b->empty()) {
                    body_a->Instructions().splice(body_a->end(), body_b->Instructions());
                }
                if (!merge1->empty()) {
                    merge2->Instructions().splice(merge2->begin(), merge1->Instructions());
                }
            } else {
                // WILD-1 Part 1A: Cross-Select & Pure-Interstitial Same-Predicate Fusion.
                // Dry-run classification (<= 48 non-Phi instructions in merge1), zero mutation
                // until every SSA dominance and safety invariant passes.
                bool m1_ok{true};
                bool seen_non_phi{false};
                u32 m1_a_refs{0};
                size_t non_phi_count{0};
                std::unordered_map<const IR::Inst*, std::pair<IR::Value, IR::Value>> m1_phis;
                std::unordered_set<const IR::Inst*> merge1_insts;
                for (const IR::Inst& inst : merge1->Instructions()) {
                    merge1_insts.insert(&inst);
                    if (inst.GetOpcode() == IR::Opcode::Phi) {
                        if (seen_non_phi || inst.NumArgs() != 2) {
                            m1_ok = false;
                            break;
                        }
                        const IR::Block* const b0{inst.PhiBlock(0)};
                        const IR::Block* const b1{inst.PhiBlock(1)};
                        IR::Value v_true{};
                        IR::Value v_false{};
                        if (b0 == body_a && b1 == hdr) {
                            v_true = inst.Arg(0);
                            v_false = inst.Arg(1);
                        } else if (b0 == hdr && b1 == body_a) {
                            v_false = inst.Arg(0);
                            v_true = inst.Arg(1);
                        } else {
                            m1_ok = false;
                            break;
                        }
                        ++m1_a_refs;
                        m1_phis.emplace(&inst, std::pair{v_true, v_false});
                    } else {
                        seen_non_phi = true;
                        if (++non_phi_count > 48) {
                            m1_ok = false;
                            break;
                        }
                    }
                }
                if (!m1_ok || m1_a_refs != phi_refs[body_a]) {
                    continue;
                }

                std::unordered_set<const IR::Inst*> body_a_insts;
                for (const IR::Inst& inst : body_a->Instructions()) {
                    body_a_insts.insert(&inst);
                }
                std::unordered_set<const IR::Inst*> body_b_insts;
                for (const IR::Inst& inst : body_b->Instructions()) {
                    body_b_insts.insert(&inst);
                }
                std::unordered_set<const IR::Inst*> merge2_insts;
                for (const IR::Inst& inst : merge2->Instructions()) {
                    merge2_insts.insert(&inst);
                }

                // Verify cond2 base does not depend on merge1 Phis or merge1 instructions,
                // and merge1 Phis do not reference merge1 instructions (or body_a on hdr arm).
                const auto [base_cond1, _inv1]{UnwrapCondWithParity(cond1)};
                const auto [base_cond2, _inv2]{UnwrapCondWithParity(cond2)};
                if (!base_cond2.IsImmediate() && merge1_insts.contains(base_cond2.Inst())) {
                    continue;
                }
                if (!m1_phis.empty()) {
                    bool m1_bad_ref{false};
                    for (const auto& [phi_ptr, vals] : m1_phis) {
                        const IR::Value rt{vals.first.Resolve()};
                        const IR::Value rf{vals.second.Resolve()};
                        if ((!rt.IsImmediate() && merge1_insts.contains(rt.Inst())) ||
                            (!rf.IsImmediate() &&
                             (merge1_insts.contains(rf.Inst()) ||
                              body_a_insts.contains(rf.Inst()) ||
                              body_b_insts.contains(rf.Inst()) ||
                              merge2_insts.contains(rf.Inst())))) {
                            m1_bad_ref = true;
                            break;
                        }
                    }
                    if (m1_bad_ref) {
                        continue;
                    }
                }

                // Verify merge2's leading Phis are 2-arg with predecessors {merge1, body_b}
                bool m2_ok{true};
                u32 m2_m1_refs{0};
                u32 m2_b_refs{0};
                struct M2PhiRewrite {
                    IR::Inst* phi;
                    IR::Value v_true;
                    IR::Value v_false;
                };
                std::vector<M2PhiRewrite> m2_phis;
                for (IR::Inst& inst : merge2->Instructions()) {
                    if (inst.GetOpcode() != IR::Opcode::Phi) {
                        break;
                    }
                    if (inst.NumArgs() != 2) {
                        m2_ok = false;
                        break;
                    }
                    const IR::Block* const b0{inst.PhiBlock(0)};
                    const IR::Block* const b1{inst.PhiBlock(1)};
                    IR::Value v_true{};
                    IR::Value v_false{};
                    if (b0 == body_b && b1 == merge1) {
                        v_true = inst.Arg(0);
                        v_false = inst.Arg(1);
                    } else if (b0 == merge1 && b1 == body_b) {
                        v_false = inst.Arg(0);
                        v_true = inst.Arg(1);
                    } else {
                        m2_ok = false;
                        break;
                    }
                    ++m2_m1_refs;
                    ++m2_b_refs;
                    m2_phis.push_back({&inst, v_true, v_false});
                }
                if (!m2_ok || m2_m1_refs != phi_refs[merge1] || m2_b_refs != phi_refs[body_b]) {
                    continue;
                }

                // Collect condition references from all OTHER live syntax nodes
                std::unordered_set<const IR::Inst*> other_syntax_conds;
                for (size_t j = 0; j < syntax.size(); ++j) {
                    if (j == i + 4 || merge_erase[j]) {
                        continue;
                    }
                    IR::Value c{};
                    if (syntax[j].type == IR::AbstractSyntaxNode::Type::If) {
                        c = syntax[j].data.if_node.cond;
                    } else if (syntax[j].type == IR::AbstractSyntaxNode::Type::Repeat) {
                        c = syntax[j].data.repeat.cond;
                    } else if (syntax[j].type == IR::AbstractSyntaxNode::Type::Break) {
                        c = syntax[j].data.break_node.cond;
                    } else {
                        continue;
                    }
                    if (!c.IsImmediate()) {
                        other_syntax_conds.insert(c.Inst());
                    }
                    const IR::Value cr{c.Resolve()};
                    if (!cr.IsImmediate()) {
                        other_syntax_conds.insert(cr.Inst());
                    }
                }

                struct SunkSelect {
                    IR::Inst* inst;
                    IR::Type type;
                    IR::Value v_t_resolved;
                    IR::Value v_f_resolved;
                };
                std::vector<IR::Inst*> hoist_to_hdr;
                std::unordered_set<const IR::Inst*> hoist_to_hdr_set;
                std::vector<IR::Inst*> sink_pure;
                std::unordered_set<const IR::Inst*> sink_pure_set;
                std::unordered_map<const IR::Inst*, int> sink_pure_allowed_uses;
                std::vector<IR::Inst*> sunk_sel_order;
                std::unordered_map<const IR::Inst*, SunkSelect> sunk_sels;
                std::unordered_map<const IR::Inst*, int> sunk_sel_internal_uses;
                std::vector<IR::Inst*> drop_cond_refs;
                std::unordered_set<const IR::Inst*> drop_cond_refs_set;
                std::vector<IR::Inst*> drop_voids;
                std::unordered_set<const IR::Inst*> drop_voids_set;

                const IR::Inst* const cond2_direct_inst{cond2.TryInstRecursive()};

                bool classify_ok{true};
                for (IR::Inst& inst : merge1->Instructions()) {
                    if (inst.GetOpcode() == IR::Opcode::Phi) {
                        continue;
                    }
                    const IR::Opcode op{inst.GetOpcode()};
                    if (op == IR::Opcode::Void) {
                        if (inst.UseCount() == 0 && !other_syntax_conds.contains(&inst)) {
                            drop_voids.push_back(&inst);
                            drop_voids_set.insert(&inst);
                            continue;
                        }
                        classify_ok = false;
                        break;
                    }
                    if (op == IR::Opcode::ConditionRef) {
                        if (&inst == cond2_direct_inst && inst.UseCount() == 0 &&
                            !other_syntax_conds.contains(&inst)) {
                            drop_cond_refs.push_back(&inst);
                            drop_cond_refs_set.insert(&inst);
                            continue;
                        }
                        classify_ok = false;
                        break;
                    }
                    if (!IsPureMerge1Inst(inst)) {
                        classify_ok = false;
                        break;
                    }

                    // Check for Select*(cond1, v_t, v_f) or Select*(!cond1, v_f, v_t)
                    const bool is_same_sel{IsSelectOpcode(op) && !base_cond1.IsImmediate() &&
                                           SameCondPolarity(inst.Arg(0), cond1)};
                    const bool is_opp_sel{!is_same_sel && IsSelectOpcode(op) &&
                                          !base_cond1.IsImmediate() &&
                                          OppositeCondPolarity(inst.Arg(0), cond1)};
                    if (is_same_sel || is_opp_sel) {
                        const IR::Value cond_arg{inst.Arg(0)};
                        if (!cond_arg.IsImmediate() &&
                            (sink_pure_set.contains(cond_arg.Inst()) ||
                             drop_cond_refs_set.contains(cond_arg.Inst()) ||
                             drop_voids_set.contains(cond_arg.Inst()))) {
                            classify_ok = false;
                            break;
                        }
                        const IR::Value raw_t{is_opp_sel ? inst.Arg(2) : inst.Arg(1)};
                        const IR::Value raw_f{is_opp_sel ? inst.Arg(1) : inst.Arg(2)};

                        // Resolve v_t_resolved (for body_a path)
                        IR::Value vt{raw_t.Resolve()};
                        if (!vt.IsImmediate()) {
                            const IR::Inst* const vt_inst{vt.Inst()};
                            if (const auto it{m1_phis.find(vt_inst)}; it != m1_phis.end()) {
                                vt = it->second.first.Resolve();
                            } else if (const auto it{sunk_sels.find(vt_inst)};
                                       it != sunk_sels.end()) {
                                vt = it->second.v_t_resolved;
                            } else if (drop_cond_refs_set.contains(vt_inst) ||
                                       drop_voids_set.contains(vt_inst) ||
                                       body_b_insts.contains(vt_inst) ||
                                       merge2_insts.contains(vt_inst)) {
                                classify_ok = false;
                                break;
                            }
                        }

                        // Resolve v_f_resolved (for hdr -> merge2 false path):
                        // MUST strictly dominate hdr (never depend on body_a, sink_pure, etc.)
                        IR::Value vf{raw_f.Resolve()};
                        if (!vf.IsImmediate()) {
                            const IR::Inst* const vf_inst{vf.Inst()};
                            if (const auto it{m1_phis.find(vf_inst)}; it != m1_phis.end()) {
                                vf = it->second.second.Resolve();
                            } else if (const auto it{sunk_sels.find(vf_inst)};
                                       it != sunk_sels.end()) {
                                vf = it->second.v_f_resolved;
                            } else if (sink_pure_set.contains(vf_inst) ||
                                       drop_cond_refs_set.contains(vf_inst) ||
                                       drop_voids_set.contains(vf_inst)) {
                                classify_ok = false;
                                break;
                            }
                        }
                        if (!vf.IsImmediate()) {
                            const IR::Inst* const vf_inst{vf.Inst()};
                            if (body_a_insts.contains(vf_inst) ||
                                body_b_insts.contains(vf_inst) ||
                                merge2_insts.contains(vf_inst) ||
                                (merge1_insts.contains(vf_inst) &&
                                 !hoist_to_hdr_set.contains(vf_inst))) {
                                classify_ok = false;
                                break;
                            }
                        }

                        if (!raw_t.IsImmediate() && sink_pure_set.contains(raw_t.Inst())) {
                            ++sink_pure_allowed_uses[raw_t.Inst()];
                        }
                        sunk_sel_order.push_back(&inst);
                        sunk_sels.emplace(&inst,
                                          SunkSelect{&inst, IR::TypeOf(op), vt, vf});
                        continue;
                    }

                    // Partition non-sunk-Select pure instruction into HoistToHdr vs SinkToBody
                    bool depends_on_m1_or_sink{false};
                    const size_t n{inst.NumArgs()};
                    for (size_t k = 0; k < n; ++k) {
                        const IR::Value arg{inst.Arg(k).Resolve()};
                        if (arg.IsImmediate()) {
                            continue;
                        }
                        const IR::Inst* const a_inst{arg.Inst()};
                        if (drop_cond_refs_set.contains(a_inst) ||
                            drop_voids_set.contains(a_inst) ||
                            body_a_insts.contains(a_inst) ||
                            body_b_insts.contains(a_inst) ||
                            merge2_insts.contains(a_inst)) {
                            classify_ok = false;
                            break;
                        }
                        if (m1_phis.contains(a_inst) || sink_pure_set.contains(a_inst) ||
                            sunk_sels.contains(a_inst)) {
                            depends_on_m1_or_sink = true;
                        }
                    }
                    if (!classify_ok) {
                        break;
                    }

                    if (!depends_on_m1_or_sink) {
                        hoist_to_hdr.push_back(&inst);
                        hoist_to_hdr_set.insert(&inst);
                    } else {
                        if (other_syntax_conds.contains(&inst)) {
                            classify_ok = false;
                            break;
                        }
                        for (size_t k = 0; k < n; ++k) {
                            const IR::Value raw_arg{inst.Arg(k)};
                            if (!raw_arg.IsImmediate() && sink_pure_set.contains(raw_arg.Inst())) {
                                ++sink_pure_allowed_uses[raw_arg.Inst()];
                            }
                        }
                        sink_pure.push_back(&inst);
                        sink_pure_set.insert(&inst);
                    }
                }
                if (!classify_ok) {
                    continue;
                }

                // Count internal/allowed uses for sink_pure and sunk_sels in merge1, body_b, m2_phis
                for (const IR::Inst* const sp : sink_pure) {
                    const size_t n{sp->NumArgs()};
                    for (size_t k = 0; k < n; ++k) {
                        const IR::Value raw_arg{sp->Arg(k)};
                        if (!raw_arg.IsImmediate() && sunk_sels.contains(raw_arg.Inst())) {
                            ++sunk_sel_internal_uses[raw_arg.Inst()];
                        }
                    }
                }
                for (const IR::Inst* const sel_ptr : sunk_sel_order) {
                    const size_t n{sel_ptr->NumArgs()};
                    for (size_t k = 0; k < n; ++k) {
                        const IR::Value raw_arg{sel_ptr->Arg(k)};
                        if (!raw_arg.IsImmediate() && sunk_sels.contains(raw_arg.Inst())) {
                            ++sunk_sel_internal_uses[raw_arg.Inst()];
                        }
                    }
                }
                for (const IR::Inst* const cr : drop_cond_refs) {
                    const size_t n{cr->NumArgs()};
                    for (size_t k = 0; k < n; ++k) {
                        const IR::Value raw_arg{cr->Arg(k)};
                        if (!raw_arg.IsImmediate() && sunk_sels.contains(raw_arg.Inst())) {
                            ++sunk_sel_internal_uses[raw_arg.Inst()];
                        }
                    }
                }
                for (const IR::Inst& inst : body_b->Instructions()) {
                    const size_t n{inst.NumArgs()};
                    for (size_t k = 0; k < n; ++k) {
                        const IR::Value raw_arg{inst.Arg(k)};
                        if (raw_arg.IsImmediate()) {
                            continue;
                        }
                        if (sink_pure_set.contains(raw_arg.Inst())) {
                            ++sink_pure_allowed_uses[raw_arg.Inst()];
                        } else if (sunk_sels.contains(raw_arg.Inst())) {
                            ++sunk_sel_internal_uses[raw_arg.Inst()];
                        }
                    }
                }
                bool m2_uses_ok{true};
                for (const M2PhiRewrite& rw : m2_phis) {
                    if (!rw.v_true.IsImmediate()) {
                        if (sink_pure_set.contains(rw.v_true.Inst())) {
                            ++sink_pure_allowed_uses[rw.v_true.Inst()];
                        } else if (sunk_sels.contains(rw.v_true.Inst())) {
                            ++sunk_sel_internal_uses[rw.v_true.Inst()];
                        }
                    }
                    if (!rw.v_false.IsImmediate()) {
                        if (sink_pure_set.contains(rw.v_false.Inst())) {
                            m2_uses_ok = false;
                            break;
                        }
                        if (sunk_sels.contains(rw.v_false.Inst())) {
                            ++sunk_sel_internal_uses[rw.v_false.Inst()];
                        }
                    }
                    const IR::Value rf{rw.v_false.Resolve()};
                    if (!rf.IsImmediate() && sink_pure_set.contains(rf.Inst())) {
                        m2_uses_ok = false;
                        break;
                    }
                }
                if (!m2_uses_ok) {
                    continue;
                }

                // Safety invariant: every sink_pure instruction must have ALL uses accounted for
                // inside merge1 SinkToBody, body_b, or m2_phis.v_true (never after merge2 Phis
                // or on the false path).
                bool sink_uses_ok{true};
                for (const IR::Inst* const sp : sink_pure) {
                    if (sink_pure_allowed_uses[sp] != sp->UseCount()) {
                        sink_uses_ok = false;
                        break;
                    }
                }
                if (!sink_uses_ok) {
                    continue;
                }

                // Safety invariant: any sunk Select with remaining post-header uses must be
                // representable as a supported SPIR-V Phi type (U1/U32/F32) unless identical.
                bool sel_phi_ok{true};
                for (const IR::Inst* const sel_ptr : sunk_sel_order) {
                    const SunkSelect& info{sunk_sels.at(sel_ptr)};
                    const bool has_post_uses{
                        (sunk_sel_internal_uses[sel_ptr] < sel_ptr->UseCount()) ||
                        other_syntax_conds.contains(sel_ptr)};
                    if (has_post_uses && !SameValue(info.v_t_resolved, info.v_f_resolved)) {
                        if (!IsPhiSupportedType(info.type) ||
                            !IR::AreTypesCompatible(info.v_t_resolved.Type(), info.type) ||
                            !IR::AreTypesCompatible(info.v_f_resolved.Type(), info.type)) {
                            sel_phi_ok = false;
                            break;
                        }
                    }
                }
                if (!sel_phi_ok) {
                    continue;
                }

                // --- All dry-run checks passed! Execute the 6-step deterministic rewrite ---

                // Step 1 (Hoist): splice HoistToHdr instructions to end of hdr
                for (IR::Inst* const inst : hoist_to_hdr) {
                    const auto it{IR::Block::InstructionList::s_iterator_to(*inst)};
                    hdr->Instructions().splice(hdr->end(), merge1->Instructions(), it,
                                               std::next(it));
                }

                // Step 2 (Sink pure producers): rewrite m1_phis / sunk_sels args to body_a values
                // and splice into end of body_a
                for (IR::Inst* const inst : sink_pure) {
                    const size_t n{inst->NumArgs()};
                    for (size_t k = 0; k < n; ++k) {
                        const IR::Value arg{inst->Arg(k).Resolve()};
                        if (arg.IsImmediate()) {
                            continue;
                        }
                        if (const auto it{m1_phis.find(arg.Inst())}; it != m1_phis.end()) {
                            inst->SetArg(k, it->second.first);
                        } else if (const auto sit{sunk_sels.find(arg.Inst())};
                                   sit != sunk_sels.end()) {
                            inst->SetArg(k, sit->second.v_t_resolved);
                        }
                    }
                    const auto it{IR::Block::InstructionList::s_iterator_to(*inst)};
                    body_a->Instructions().splice(body_a->end(), merge1->Instructions(), it,
                                                  std::next(it));
                }

                // Step 3 (Rewrite body_b uses): substitute m1_phis and sunk_sels with true-arm vals
                if (!m1_phis.empty() || !sunk_sels.empty()) {
                    for (IR::Inst& inst : body_b->Instructions()) {
                        const size_t n{inst.NumArgs()};
                        for (size_t k = 0; k < n; ++k) {
                            const IR::Value arg{inst.Arg(k).Resolve()};
                            if (arg.IsImmediate()) {
                                continue;
                            }
                            if (const auto it{m1_phis.find(arg.Inst())}; it != m1_phis.end()) {
                                inst.SetArg(k, it->second.first);
                            } else if (const auto sit{sunk_sels.find(arg.Inst())};
                                       sit != sunk_sels.end()) {
                                inst.SetArg(k, sit->second.v_t_resolved);
                            }
                        }
                    }
                }

                // Step 4 (Rewrite existing m2_phis WITHOUT creating Phi-uses-Phi)
                for (const M2PhiRewrite& rw : m2_phis) {
                    IR::Value new_true{rw.v_true};
                    if (const IR::Value rt{new_true.Resolve()}; !rt.IsImmediate()) {
                        if (const auto it{m1_phis.find(rt.Inst())}; it != m1_phis.end()) {
                            new_true = it->second.first;
                        } else if (const auto sit{sunk_sels.find(rt.Inst())};
                                   sit != sunk_sels.end()) {
                            new_true = sit->second.v_t_resolved;
                        }
                    }
                    IR::Value new_false{rw.v_false};
                    if (const IR::Value rf{new_false.Resolve()}; !rf.IsImmediate()) {
                        if (const auto it{m1_phis.find(rf.Inst())}; it != m1_phis.end()) {
                            new_false = it->second.second;
                        } else if (const auto sit{sunk_sels.find(rf.Inst())};
                                   sit != sunk_sels.end()) {
                            new_false = sit->second.v_f_resolved;
                        }
                    }
                    rw.phi->ClearArgs();
                    rw.phi->AddPhiOperand(hdr, new_false);
                    rw.phi->AddPhiOperand(body_a, new_true);
                    rw.phi->OrderPhiArgs();
                }

                // Release all internal operand refs from sunk_sels and dropped ConditionRefs
                // BEFORE checking remaining post-header UseCount() on sunk_sels and m1_phis.
                for (IR::Inst* const cr : drop_cond_refs) {
                    cr->Invalidate();
                    merge1->Instructions().erase(
                        IR::Block::InstructionList::s_iterator_to(*cr));
                }
                for (IR::Inst* const vd : drop_voids) {
                    vd->Invalidate();
                    merge1->Instructions().erase(
                        IR::Block::InstructionList::s_iterator_to(*vd));
                }
                for (IR::Inst* const sel_ptr : sunk_sel_order) {
                    sel_ptr->ClearArgs();
                }

                // Step 5 (Emit new merge2 Phis ONLY for remaining post-Phi uses of sunk Selects)
                std::unordered_map<const IR::Inst*, IR::Value> sel_replacements;
                for (IR::Inst* const sel_ptr : sunk_sel_order) {
                    if (sel_ptr->UseCount() > 0 || other_syntax_conds.contains(sel_ptr)) {
                        const SunkSelect& info{sunk_sels.at(sel_ptr)};
                        if (SameValue(info.v_t_resolved, info.v_f_resolved)) {
                            sel_replacements.emplace(sel_ptr, info.v_t_resolved);
                        } else {
                            auto phi_it{
                                merge2->PrependNewInst(merge2->begin(), IR::Opcode::Phi)};
                            phi_it->SetFlags(info.type);
                            phi_it->AddPhiOperand(hdr, info.v_f_resolved);
                            phi_it->AddPhiOperand(body_a, info.v_t_resolved);
                            phi_it->OrderPhiArgs();
                            sel_replacements.emplace(sel_ptr, IR::Value(&*phi_it));
                        }
                    }
                }
                if (!sel_replacements.empty()) {
                    for (IR::Block* const blk : program.blocks) {
                        if (blk == merge1 || merged_removed.contains(blk)) {
                            continue;
                        }
                        for (IR::Inst& inst : blk->Instructions()) {
                            const size_t n{inst.NumArgs()};
                            for (size_t k = 0; k < n; ++k) {
                                const IR::Value raw_arg{inst.Arg(k)};
                                if (raw_arg.IsImmediate()) {
                                    continue;
                                }
                                if (const auto it{sel_replacements.find(raw_arg.Inst())};
                                    it != sel_replacements.end()) {
                                    inst.SetArg(k, it->second);
                                }
                            }
                        }
                    }
                    for (size_t j = 0; j < syntax.size(); ++j) {
                        if (j == i + 4 || merge_erase[j]) {
                            continue;
                        }
                        if (syntax[j].type == IR::AbstractSyntaxNode::Type::If) {
                            const IR::Value c{syntax[j].data.if_node.cond};
                            if (!c.IsImmediate()) {
                                if (const auto it{sel_replacements.find(c.Inst())};
                                    it != sel_replacements.end()) {
                                    syntax[j].data.if_node.cond = IR::U1{it->second};
                                }
                            }
                        } else if (syntax[j].type == IR::AbstractSyntaxNode::Type::Repeat) {
                            const IR::Value c{syntax[j].data.repeat.cond};
                            if (!c.IsImmediate()) {
                                if (const auto it{sel_replacements.find(c.Inst())};
                                    it != sel_replacements.end()) {
                                    syntax[j].data.repeat.cond = IR::U1{it->second};
                                }
                            }
                        } else if (syntax[j].type == IR::AbstractSyntaxNode::Type::Break) {
                            const IR::Value c{syntax[j].data.break_node.cond};
                            if (!c.IsImmediate()) {
                                if (const auto it{sel_replacements.find(c.Inst())};
                                    it != sel_replacements.end()) {
                                    syntax[j].data.break_node.cond = IR::U1{it->second};
                                }
                            }
                        }
                    }
                }
                for (IR::Inst* const sel_ptr : sunk_sel_order) {
                    sel_ptr->Invalidate();
                    merge1->Instructions().erase(
                        IR::Block::InstructionList::s_iterator_to(*sel_ptr));
                }

                // Step 6 (Drop dead merge1 Phis & splice survivors to merge2->begin(),
                // splice body_b to body_a->end())
                for (auto it = merge1->begin(); it != merge1->end();) {
                    if (it->UseCount() == 0 && !other_syntax_conds.contains(&*it)) {
                        it->Invalidate();
                        it = merge1->Instructions().erase(it);
                    } else {
                        ++it;
                    }
                }
                if (!body_b->empty()) {
                    body_a->Instructions().splice(body_a->end(), body_b->Instructions());
                }
                if (!merge1->empty()) {
                    merge2->Instructions().splice(merge2->begin(), merge1->Instructions());
                }
            }

            hdr->RemoveBranch(merge1);
            if (std::ranges::find(hdr->ImmSuccessors(), merge2) == hdr->ImmSuccessors().end()) {
                hdr->AddBranch(merge2);
            }
            body_a->RemoveBranch(merge1);
            if (std::ranges::find(body_a->ImmSuccessors(), merge2) ==
                body_a->ImmSuccessors().end()) {
                body_a->AddBranch(merge2);
            }
            merge1->RemoveBranch(body_b);
            merge1->RemoveBranch(merge2);
            body_b->RemoveBranch(merge2);

            syntax[i].data.if_node.merge = merge2;
            syntax[i + 2].data.end_if.merge = merge2;
            merge_erase[i + 3] = true;
            merge_erase[i + 4] = true;
            merge_erase[i + 5] = true;
            merge_erase[i + 6] = true;
            merged_removed.insert(merge1);
            merged_removed.insert(body_b);
            i += 6;
        }

        if (merged_removed.empty()) {
            break;
        }
        IR::AbstractSyntaxList next_syntax;
        next_syntax.reserve(syntax.size());
        for (size_t i = 0; i < syntax.size(); ++i) {
            if (!merge_erase[i]) {
                next_syntax.push_back(syntax[i]);
            }
        }
        syntax = std::move(next_syntax);
        std::erase_if(program.blocks,
                      [&](IR::Block* b) { return merged_removed.contains(b); });
        any_block_removed = true;
    }
    if (any_block_removed && !syntax.empty()) {
        program.post_order_blocks = IR::PostOrder(syntax.front());
    }
}

} // namespace Shader::Optimization
