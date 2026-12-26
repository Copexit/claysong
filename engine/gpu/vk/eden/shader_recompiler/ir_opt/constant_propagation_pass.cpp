// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <functional>
#include <optional>
#include <tuple>
#include <type_traits>
#include <unordered_map>
#include <unordered_set>
#include <vector>
#include <bit>
#include <numeric>
#include <span>
#include <utility>
#include "shader_recompiler/environment.h"
#include "shader_recompiler/exception.h"
#include "shader_recompiler/frontend/ir/ir_emitter.h"
#include "shader_recompiler/frontend/ir/modifiers.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/cbuf_word.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/ir_opt/predicate_mask.h"
#include "shader_recompiler/profile.h"

namespace Shader::Optimization {
namespace {
bool W59IrOptEnabled() {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W59_IR_OPT")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    return enabled;
}

// Metaprogramming stuff to get arguments information out of a lambda
template <typename Func>
struct LambdaTraits : LambdaTraits<decltype(&std::remove_reference_t<Func>::operator())> {};

template <typename ReturnType, typename LambdaType, typename... Args>
struct LambdaTraits<ReturnType (LambdaType::*)(Args...) const> {
    template <size_t I>
    using ArgType = std::tuple_element_t<I, std::tuple<Args...>>;

    static constexpr size_t NUM_ARGS{sizeof...(Args)};
};

template <typename T>
[[nodiscard]] T Arg(const IR::Value& value) {
    if constexpr (std::is_same_v<T, bool>) {
        return value.U1();
    } else if constexpr (std::is_same_v<T, u32>) {
        return value.U32();
    } else if constexpr (std::is_same_v<T, s32>) {
        return static_cast<s32>(value.U32());
    } else if constexpr (std::is_same_v<T, f32>) {
        return value.F32();
    } else if constexpr (std::is_same_v<T, u64>) {
        return value.U64();
    }
}

template <typename T, typename ImmFn>
bool FoldCommutative(IR::Inst& inst, ImmFn&& imm_fn) {
    const IR::Value lhs{inst.Arg(0)};
    const IR::Value rhs{inst.Arg(1)};

    const bool is_lhs_immediate{lhs.IsImmediate()};
    const bool is_rhs_immediate{rhs.IsImmediate()};

    if (is_lhs_immediate && is_rhs_immediate) {
        const auto result{imm_fn(Arg<T>(lhs), Arg<T>(rhs))};
        inst.ReplaceUsesWith(IR::Value{result});
        return false;
    }
    if (is_lhs_immediate && !is_rhs_immediate) {
        IR::Inst* const rhs_inst{rhs.InstRecursive()};
        if (rhs_inst->GetOpcode() == inst.GetOpcode() && rhs_inst->Arg(1).IsImmediate()) {
            const auto combined{imm_fn(Arg<T>(lhs), Arg<T>(rhs_inst->Arg(1)))};
            inst.SetArg(0, rhs_inst->Arg(0));
            inst.SetArg(1, IR::Value{combined});
        } else {
            // Normalize
            inst.SetArg(0, rhs);
            inst.SetArg(1, lhs);
        }
    }
    if (!is_lhs_immediate && is_rhs_immediate) {
        const IR::Inst* const lhs_inst{lhs.InstRecursive()};
        if (lhs_inst->GetOpcode() == inst.GetOpcode() && lhs_inst->Arg(1).IsImmediate()) {
            const auto combined{imm_fn(Arg<T>(rhs), Arg<T>(lhs_inst->Arg(1)))};
            inst.SetArg(0, lhs_inst->Arg(0));
            inst.SetArg(1, IR::Value{combined});
        }
    }
    return true;
}

[[nodiscard]] bool HasLivePseudoOp(const IR::Inst& inst) {
    return inst.HasLiveAssociatedPseudoOperation();
}

[[nodiscard]] bool TryFoldImmediateU32WithCC(IR::Inst& inst, const IR::Value& res) {
    if (!Shader::W79CsPrivSmemEnabled() || res.Type() != IR::Type::U32 ||
        inst.TryGetAssociatedPseudoOperation(IR::Opcode::GetCarryFromOp) != nullptr ||
        inst.TryGetAssociatedPseudoOperation(IR::Opcode::GetOverflowFromOp) != nullptr ||
        inst.TryGetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp) != nullptr ||
        inst.TryGetAssociatedPseudoOperation(IR::Opcode::GetInBoundsFromOp) != nullptr) {
        return false;
    }
    const u32 u{res.U32()};
    if (IR::Inst* const z_op = inst.TryGetAssociatedPseudoOperation(IR::Opcode::GetZeroFromOp)) {
        z_op->ReplaceUsesWith(IR::Value{u == 0U});
    }
    if (IR::Inst* const s_op = inst.TryGetAssociatedPseudoOperation(IR::Opcode::GetSignFromOp)) {
        s_op->ReplaceUsesWith(IR::Value{static_cast<s32>(u) < 0});
    }
    if (!HasLivePseudoOp(inst)) {
        inst.ReplaceUsesWith(res);
        return true;
    }
    return false;
}

template <typename Func>
bool FoldWhenAllImmediates(IR::Inst& inst, Func&& func) {
    if (!inst.AreAllArgsImmediates()) {
        return false;
    }
    if (HasLivePseudoOp(inst)) {
        if (inst.Type() != IR::Type::U32) {
            return false;
        }
        using Indices = std::make_index_sequence<LambdaTraits<decltype(func)>::NUM_ARGS>;
        return TryFoldImmediateU32WithCC(inst, EvalImmediates(inst, func, Indices{}));
    }
    using Indices = std::make_index_sequence<LambdaTraits<decltype(func)>::NUM_ARGS>;
    inst.ReplaceUsesWith(EvalImmediates(inst, func, Indices{}));
    return true;
}

/// Return true when all values in a range are equal
template <typename Range>
bool AreEqual(const Range& range) {
    auto resolver{[](const auto& value) { return value.Resolve(); }};
    auto equal{[](const IR::Value& lhs, const IR::Value& rhs) {
        if (W66IrOptEnabled()) {
            return SameScalarOrCbuf(lhs, rhs);
        }
        if (lhs == rhs) {
            return true;
        }
        // Not equal, but try to match if they read the same constant buffer
        if (!lhs.IsImmediate() && !rhs.IsImmediate() &&
            lhs.Inst()->GetOpcode() == IR::Opcode::GetCbufU32 &&
            rhs.Inst()->GetOpcode() == IR::Opcode::GetCbufU32 &&
            lhs.Inst()->Arg(0) == rhs.Inst()->Arg(0) && lhs.Inst()->Arg(1) == rhs.Inst()->Arg(1)) {
            return true;
        }
        return false;
    }};
    return std::ranges::adjacent_find(range, std::not_fn(equal), resolver) == std::end(range);
}

void FoldGetRegister(IR::Inst& inst) {
    if (inst.Arg(0).Reg() == IR::Reg::RZ) {
        inst.ReplaceUsesWith(IR::Value{u32{0}});
    }
}

void FoldGetPred(IR::Inst& inst) {
    if (inst.Arg(0).Pred() == IR::Pred::PT) {
        inst.ReplaceUsesWith(IR::Value{true});
    }
}

/// Replaces the XMAD pattern generated by an integer FMA
bool FoldXmadMultiplyAdd(IR::Block& block, IR::Inst& inst) {
    /*
     * We are looking for this specific pattern:
     *   %6      = BitFieldUExtract %op_b, #0, #16
     *   %7      = BitFieldUExtract %op_a', #16, #16
     *   %8      = IMul32 %6, %7
     *   %10     = BitFieldUExtract %op_a', #0, #16
     *   %11     = BitFieldInsert %8, %10, #16, #16
     *   %15     = BitFieldUExtract %op_b, #0, #16
     *   %16     = BitFieldUExtract %op_a, #0, #16
     *   %17     = IMul32 %15, %16
     *   %18     = IAdd32 %17, %op_c
     *   %22     = BitFieldUExtract %op_b, #16, #16
     *   %23     = BitFieldUExtract %11, #16, #16
     *   %24     = IMul32 %22, %23
     *   %25     = ShiftLeftLogical32 %24, #16
     *   %26     = ShiftLeftLogical32 %11, #16
     *   %27     = IAdd32 %26, %18
     *   %result = IAdd32 %25, %27
     *
     * And replace it with:
     *  %temp   = IMul32 %op_a, %op_b
     *  %result = IAdd32 %temp, %op_c
     *
     * This optimization has been proven safe by Nvidia's compiler logic being reversed.
     * (If Nvidia generates this code from 'fma(a, b, c)', we can do the same in the reverse order.)
     */
    const IR::Value zero{0u};
    const IR::Value sixteen{16u};
    IR::Inst* const _25{inst.Arg(0).TryInstRecursive()};
    IR::Inst* const _27{inst.Arg(1).TryInstRecursive()};
    if (!_25 || !_27) {
        return false;
    }
    if (_27->GetOpcode() != IR::Opcode::IAdd32) {
        return false;
    }
    if (_25->GetOpcode() != IR::Opcode::ShiftLeftLogical32 || _25->Arg(1) != sixteen) {
        return false;
    }
    IR::Inst* const _24{_25->Arg(0).TryInstRecursive()};
    if (!_24 || _24->GetOpcode() != IR::Opcode::IMul32) {
        return false;
    }
    IR::Inst* const _22{_24->Arg(0).TryInstRecursive()};
    IR::Inst* const _23{_24->Arg(1).TryInstRecursive()};
    if (!_22 || !_23) {
        return false;
    }
    if (_22->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    if (_23->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    if (_22->Arg(1) != sixteen || _22->Arg(2) != sixteen) {
        return false;
    }
    if (_23->Arg(1) != sixteen || _23->Arg(2) != sixteen) {
        return false;
    }
    IR::Inst* const _11{_23->Arg(0).TryInstRecursive()};
    if (!_11 || _11->GetOpcode() != IR::Opcode::BitFieldInsert) {
        return false;
    }
    if (_11->Arg(2) != sixteen || _11->Arg(3) != sixteen) {
        return false;
    }
    IR::Inst* const _8{_11->Arg(0).TryInstRecursive()};
    IR::Inst* const _10{_11->Arg(1).TryInstRecursive()};
    if (!_8 || !_10) {
        return false;
    }
    if (_8->GetOpcode() != IR::Opcode::IMul32) {
        return false;
    }
    if (_10->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    IR::Inst* const _6{_8->Arg(0).TryInstRecursive()};
    IR::Inst* const _7{_8->Arg(1).TryInstRecursive()};
    if (!_6 || !_7) {
        return false;
    }
    if (_6->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    if (_7->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    if (_6->Arg(1) != zero || _6->Arg(2) != sixteen) {
        return false;
    }
    if (_7->Arg(1) != sixteen || _7->Arg(2) != sixteen) {
        return false;
    }
    IR::Inst* const _26{_27->Arg(0).TryInstRecursive()};
    IR::Inst* const _18{_27->Arg(1).TryInstRecursive()};
    if (!_26 || !_18) {
        return false;
    }
    if (_26->GetOpcode() != IR::Opcode::ShiftLeftLogical32 || _26->Arg(1) != sixteen) {
        return false;
    }
    if (_26->Arg(0).InstRecursive() != _11) {
        return false;
    }
    if (_18->GetOpcode() != IR::Opcode::IAdd32) {
        return false;
    }
    IR::Inst* const _17{_18->Arg(0).TryInstRecursive()};
    if (!_17 || _17->GetOpcode() != IR::Opcode::IMul32) {
        return false;
    }
    IR::Inst* const _15{_17->Arg(0).TryInstRecursive()};
    IR::Inst* const _16{_17->Arg(1).TryInstRecursive()};
    if (!_15 || !_16) {
        return false;
    }
    if (_15->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    if (_16->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    if (_15->Arg(1) != zero || _16->Arg(1) != zero || _10->Arg(1) != zero) {
        return false;
    }
    if (_15->Arg(2) != sixteen || _16->Arg(2) != sixteen || _10->Arg(2) != sixteen) {
        return false;
    }
    const std::array<IR::Value, 3> op_as{
        _7->Arg(0).Resolve(),
        _16->Arg(0).Resolve(),
        _10->Arg(0).Resolve(),
    };
    const std::array<IR::Value, 3> op_bs{
        _22->Arg(0).Resolve(),
        _6->Arg(0).Resolve(),
        _15->Arg(0).Resolve(),
    };
    const IR::U32 op_c{_18->Arg(1)};
    if (!AreEqual(op_as) || !AreEqual(op_bs)) {
        return false;
    }
    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
    inst.ReplaceUsesWith(ir.IAdd(ir.IMul(IR::U32{op_as[0]}, IR::U32{op_bs[1]}), op_c));
    return true;
}

/// Replaces the pattern generated by two XMAD multiplications
bool FoldXmadMultiply(IR::Block& block, IR::Inst& inst) {
    /*
     * We are looking for this pattern:
     *   %rhs_bfe = BitFieldUExtract %factor_a, #0, #16
     *   %rhs_mul = IMul32 %rhs_bfe, %factor_b
     *   %lhs_bfe = BitFieldUExtract %factor_a, #16, #16
     *   %rhs_mul = IMul32 %lhs_bfe, %factor_b
     *   %lhs_shl = ShiftLeftLogical32 %rhs_mul, #16
     *   %result  = IAdd32 %lhs_shl, %rhs_mul
     *
     * And replacing it with
     *   %result  = IMul32 %factor_a, %factor_b
     *
     * This optimization has been proven safe by LLVM and MSVC.
     */
    IR::Inst* const lhs_shl{inst.Arg(0).TryInstRecursive()};
    IR::Inst* const rhs_mul{inst.Arg(1).TryInstRecursive()};
    if (!lhs_shl || !rhs_mul) {
        return false;
    }
    if (lhs_shl->GetOpcode() != IR::Opcode::ShiftLeftLogical32 ||
        lhs_shl->Arg(1) != IR::Value{16U}) {
        return false;
    }
    IR::Inst* const lhs_mul{lhs_shl->Arg(0).TryInstRecursive()};
    if (!lhs_mul) {
        return false;
    }
    if (lhs_mul->GetOpcode() != IR::Opcode::IMul32 || rhs_mul->GetOpcode() != IR::Opcode::IMul32) {
        return false;
    }
    const IR::U32 factor_b{lhs_mul->Arg(1)};
    if (factor_b.Resolve() != rhs_mul->Arg(1).Resolve()) {
        return false;
    }
    IR::Inst* const lhs_bfe{lhs_mul->Arg(0).TryInstRecursive()};
    IR::Inst* const rhs_bfe{rhs_mul->Arg(0).TryInstRecursive()};
    if (!lhs_bfe || !rhs_bfe) {
        return false;
    }
    if (lhs_bfe->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    if (rhs_bfe->GetOpcode() != IR::Opcode::BitFieldUExtract) {
        return false;
    }
    if (lhs_bfe->Arg(1) != IR::Value{16U} || lhs_bfe->Arg(2) != IR::Value{16U}) {
        return false;
    }
    if (rhs_bfe->Arg(1) != IR::Value{0U} || rhs_bfe->Arg(2) != IR::Value{16U}) {
        return false;
    }
    const IR::U32 factor_a{lhs_bfe->Arg(0)};
    if (factor_a.Resolve() != rhs_bfe->Arg(0).Resolve()) {
        return false;
    }
    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
    inst.ReplaceUsesWith(ir.IMul(factor_a, factor_b));
    return true;
}

[[nodiscard]] std::optional<u32> ResolveU32Imm(const IR::Value& raw) {
    const IR::Value r{raw.Resolve()};
    if (r.IsImmediate() && r.Type() == IR::Type::U32) {
        return r.U32();
    }
    return std::nullopt;
}

[[nodiscard]] std::optional<IR::Value> MatchHalf16(const IR::Value& raw, u32 offset) {
    IR::Inst* const n{raw.TryInstRecursive()};
    if (!n || n->HasAssociatedPseudoOperation()) {
        return std::nullopt;
    }
    if (n->GetOpcode() == IR::Opcode::BitFieldUExtract &&
        ResolveU32Imm(n->Arg(1)) == offset && ResolveU32Imm(n->Arg(2)) == 16U) {
        return n->Arg(0).Resolve();
    }
    if (offset == 0U && n->GetOpcode() == IR::Opcode::BitwiseAnd32) {
        for (size_t i = 0; i < 2; ++i) {
            if (ResolveU32Imm(n->Arg(i)) == 0xFFFFU) {
                return n->Arg(1U - i).Resolve();
            }
        }
    }
    if (offset == 16U && n->GetOpcode() == IR::Opcode::ShiftRightLogical32 &&
        ResolveU32Imm(n->Arg(1)) == 16U) {
        return n->Arg(0).Resolve();
    }
    return std::nullopt;
}

/// Replaces (BitFieldUExtract(a, 16, 16) << (16 + k)) + (BitFieldUExtract(a, 0, 16) << k) with
/// a (for k == 0) or a << k (for 1 <= k <= 15): what an XMAD multiplication by 2^k leaves once
/// its products by 0 and 2^k are folded.
bool FoldHalvesRecombine(IR::Inst& inst) {
    for (size_t arg = 0; arg < 2; ++arg) {
        IR::Inst* const shl{inst.Arg(arg).TryInstRecursive()};
        IR::Inst* const low{inst.Arg(1 - arg).TryInstRecursive()};
        if (!shl || !low || shl->GetOpcode() != IR::Opcode::ShiftLeftLogical32 ||
            shl->HasAssociatedPseudoOperation()) {
            continue;
        }
        const auto hi_shift{ResolveU32Imm(shl->Arg(1))};
        if (!hi_shift) {
            continue;
        }
        if (*hi_shift == 16U) {
            const auto low_x{MatchHalf16(IR::Value{low}, 0U)};
            const auto high_x{MatchHalf16(shl->Arg(0), 16U)};
            if (!low_x || !high_x || *high_x != *low_x) {
                continue;
            }
            inst.ReplaceUsesWith(*low_x);
            return true;
        }
        if ((W59IrOptEnabled() || Shader::W78VsXmadSparseEnabled() ||
             Shader::W82VsXmadZeroBranchEnabled()) &&
            *hi_shift >= 17U && *hi_shift <= 31U) {
            const u32 k{*hi_shift - 16U};
            if (low->GetOpcode() != IR::Opcode::ShiftLeftLogical32 ||
                low->HasAssociatedPseudoOperation() ||
                ResolveU32Imm(low->Arg(1)) != k) {
                continue;
            }
            const auto low_x{MatchHalf16(low->Arg(0), 0U)};
            const auto high_x{MatchHalf16(shl->Arg(0), 16U)};
            if (!low_x || !high_x || *high_x != *low_x) {
                continue;
            }
            inst.ReplaceOpcode(IR::Opcode::ShiftLeftLogical32);
            inst.SetArg(0, *low_x);
            inst.SetArg(1, IR::Value{k});
            if (Shader::W82VsXmadZeroBranchEnabled()) {
                Shader::GetW82Ir3Stats().xmad_vs.fetch_add(1, std::memory_order_relaxed);
            }
            return true;
        }
    }
    return false;
}

/// Replaces the high 32-bit carry of x << k (1 <= k <= 15) produced by XMAD halves:
///   hi16((hi16(x) << k) + hi16((lo16(x) << k))) -> x >> (32 - k)
/// where hi16(v) is BitFieldUExtract(v, 16, 16) or ShiftRightLogical32(v, 16).
bool FoldShiftedHalvesCarry(IR::Block& block, IR::Inst& inst, const IR::Value& sum_val) {
    IR::Inst* const add{sum_val.TryInstRecursive()};
    if (!add || add->GetOpcode() != IR::Opcode::IAdd32) {
        return false;
    }
    for (size_t arg = 0; arg < 2; ++arg) {
        IR::Inst* const hi_shl{add->Arg(arg).TryInstRecursive()};
        if (!hi_shl || hi_shl->GetOpcode() != IR::Opcode::ShiftLeftLogical32 ||
            hi_shl->HasAssociatedPseudoOperation()) {
            continue;
        }
        const auto k{ResolveU32Imm(hi_shl->Arg(1))};
        if (!k || *k < 1U || *k > 15U) {
            continue;
        }
        const auto hi_x{MatchHalf16(hi_shl->Arg(0), 16U)};
        if (!hi_x) {
            continue;
        }
        const auto lo_shl_val{MatchHalf16(add->Arg(1 - arg), 16U)};
        if (!lo_shl_val) {
            continue;
        }
        IR::Inst* const lo_shl{lo_shl_val->TryInstRecursive()};
        if (!lo_shl || lo_shl->GetOpcode() != IR::Opcode::ShiftLeftLogical32 ||
            lo_shl->HasAssociatedPseudoOperation() || ResolveU32Imm(lo_shl->Arg(1)) != *k) {
            continue;
        }
        const auto lo_x{MatchHalf16(lo_shl->Arg(0), 0U)};
        if (!lo_x || *hi_x != *lo_x) {
            continue;
        }
        IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
        inst.ReplaceUsesWith(ir.ShiftRightLogical(IR::U32{*lo_x}, ir.Imm32(32U - *k)));
        return true;
    }
    return false;
}

/// Fold (PackFloat2x16({hi, 0.0h}) << 16) + PackFloat2x16({lo, 0.0h}) -> PackFloat2x16({lo, hi})
/// Also folds F2FP.MERGE_C: (a << 16) + PackFloat2x16({lo, 0.0h}) for any U32 value a.
bool FoldPackFloat2x16Combine(IR::Block& block, IR::Inst& inst) {
    auto extract_low_f16 = [&](const IR::Value& val, bool allow_any, IR::IREmitter& ir) -> std::optional<IR::F16> {
        IR::Inst* const node{val.TryInstRecursive()};
        if (node && node->GetOpcode() == IR::Opcode::PackFloat2x16) {
            IR::Inst* const vec{node->Arg(0).TryInstRecursive()};
            if (!vec || vec->GetOpcode() != IR::Opcode::CompositeConstructF16x2) return std::nullopt;
            IR::Inst* const hi{vec->Arg(1).TryInstRecursive()};
            if (!hi || hi->GetOpcode() != IR::Opcode::ConvertF16F32 ||
                !hi->Arg(0).IsImmediate() || std::bit_cast<u32>(hi->Arg(0).F32()) != 0U) {
                return std::nullopt;
            }
            return IR::F16{vec->Arg(0)};
        }
        if (allow_any) {
            const IR::Value src{(node && node->GetOpcode() == IR::Opcode::BitFieldUExtract &&
                                 node->Arg(1) == IR::Value{0U} && node->Arg(2) == IR::Value{16U})
                                    ? node->Arg(0) : val};
            return IR::F16{ir.CompositeExtract(ir.UnpackFloat2x16(IR::U32{src}), 0U)};
        }
        return std::nullopt;
    };
    for (size_t arg = 0; arg < 2; ++arg) {
        IR::Inst* const shl{inst.Arg(arg).TryInstRecursive()};
        if (!shl || shl->GetOpcode() != IR::Opcode::ShiftLeftLogical32 ||
            shl->Arg(1) != IR::Value{16U}) continue;
        IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
        const auto lo_f16{extract_low_f16(inst.Arg(1 - arg), false, ir)};
        if (!lo_f16) continue;
        const auto hi_f16{extract_low_f16(shl->Arg(0), true, ir)};
        if (!hi_f16) continue;
        inst.ReplaceUsesWith(ir.PackFloat2x16(ir.CompositeConstruct(*lo_f16, *hi_f16)));
        return true;
    }
    return false;
}

/// Replaces the 3x XMAD + ISCADD pattern emitted by Ampere lower_to_maxwell.h::multiply_low
bool FoldAmpereMultiplyLow(IR::Block& block, IR::Inst& inst) {
    const IR::Value zero{0u};
    const IR::Value sixteen{16u};
    IR::Inst* const shl{inst.Arg(0).TryInstRecursive()};
    IR::Inst* const rhs{inst.Arg(1).TryInstRecursive()};
    if (!shl || !rhs || shl->GetOpcode() != IR::Opcode::ShiftLeftLogical32 ||
        shl->Arg(1) != sixteen) {
        return false;
    }
    IR::Inst* const cross{shl->Arg(0).TryInstRecursive()};
    if (!cross) return false;
    const auto match_bfe = [&](const IR::Value& v, const IR::Value& offset) -> std::optional<IR::Value> {
        IR::Inst* const bfe{v.TryInstRecursive()};
        if (!bfe || bfe->GetOpcode() != IR::Opcode::BitFieldUExtract ||
            bfe->Arg(1) != offset || bfe->Arg(2) != sixteen) {
            return std::nullopt;
        }
        return bfe->Arg(0).Resolve();
    };
    const auto match_half_mul_imm16 = [&](IR::Inst* node,
                                          const IR::Value& offset) -> std::optional<std::pair<IR::Value, u32>> {
        if (!node) return std::nullopt;
        if (node->GetOpcode() == IR::Opcode::BitFieldUExtract &&
            node->Arg(1) == offset && node->Arg(2) == sixteen) {
            return std::pair{node->Arg(0).Resolve(), 1u};
        }
        if (node->GetOpcode() == IR::Opcode::IMul32) {
            for (size_t i = 0; i < 2; ++i) {
                const IR::Value imm{node->Arg(1 - i)};
                if (!imm.IsImmediate() || imm.U32() > 0xFFFFu) continue;
                if (const auto src = match_bfe(node->Arg(i), offset)) return std::pair{*src, imm.U32()};
            }
        }
        return std::nullopt;
    };
    IR::Inst* p0_inst{rhs};
    std::optional<IR::Value> addend_c;
    if (rhs->GetOpcode() == IR::Opcode::IAdd32) {
        p0_inst = rhs->Arg(0).TryInstRecursive();
        addend_c = rhs->Arg(1);
    }
    if (!p0_inst) return false;
    if (cross->GetOpcode() == IR::Opcode::IAdd32 && p0_inst->GetOpcode() == IR::Opcode::IMul32) {
        IR::Inst* const p2{cross->Arg(0).TryInstRecursive()};
        IR::Inst* const p1{cross->Arg(1).TryInstRecursive()};
        if (p2 && p1 && p2->GetOpcode() == IR::Opcode::IMul32 &&
            p1->GetOpcode() == IR::Opcode::IMul32) {
            const auto a0 = match_bfe(p0_inst->Arg(0), zero);
            const auto b0 = match_bfe(p0_inst->Arg(1), zero);
            const auto a1 = match_bfe(p1->Arg(0), sixteen);
            const auto b1 = match_bfe(p1->Arg(1), zero);
            const auto a2 = match_bfe(p2->Arg(0), zero);
            const auto b2 = match_bfe(p2->Arg(1), sixteen);
            if (a0 && b0 && a1 && b1 && a2 && b2 &&
                AreEqual(std::array{*a0, *a1, *a2}) &&
                AreEqual(std::array{*b0, *b1, *b2})) {
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                IR::U32 prod{ir.IMul(IR::U32{*a0}, IR::U32{*b0})};
                inst.ReplaceUsesWith(addend_c ? IR::Value{ir.IAdd(prod, IR::U32{*addend_c})} : IR::Value{prod});
                return true;
            }
        }
    }
    if (const auto m0 = match_half_mul_imm16(p0_inst, zero)) {
        const auto [a0, b_lo] = *m0;
        if (cross->GetOpcode() == IR::Opcode::IAdd32) {
            const auto m2 = match_half_mul_imm16(cross->Arg(0).TryInstRecursive(), zero);
            const auto m1 = match_half_mul_imm16(cross->Arg(1).TryInstRecursive(), sixteen);
            if (m2 && m1 && m1->second == b_lo && AreEqual(std::array{a0, m1->first, m2->first})) {
                const u32 b_imm{(m2->second << 16) | b_lo};
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                IR::U32 prod{ir.IMul(IR::U32{a0}, ir.Imm32(b_imm))};
                inst.ReplaceUsesWith(addend_c ? IR::Value{ir.IAdd(prod, IR::U32{*addend_c})} : IR::Value{prod});
                return true;
            }
        } else {
            const auto m1 = match_half_mul_imm16(cross, sixteen);
            if (m1 && m1->second == b_lo && AreEqual(std::array{a0, m1->first})) {
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                IR::U32 prod{b_lo == 1u ? IR::U32{a0} : ir.IMul(IR::U32{a0}, ir.Imm32(b_lo))};
                inst.ReplaceUsesWith(addend_c ? IR::Value{ir.IAdd(prod, IR::U32{*addend_c})} : IR::Value{prod});
                return true;
            }
        }
    }
    return false;
}

/// Replaces the 4x XMAD + SHR 16 + IADD high-word multiply emitted by Ampere lower_to_maxwell.h
/// (IMAD.HI / IMAD.WIDE / UIMAD.WIDE) with UMulHigh32(a, b) -> SPIR-V OpUMulExtended.
bool FoldAmpereMultiplyHigh(IR::Block& block, IR::Inst& inst) {
    const IR::Value zero{0u};
    const IR::Value sixteen{16u};
    const auto match_bfe = [&](const IR::Value& v, const IR::Value& offset) -> std::optional<IR::Value> {
        IR::Inst* const bfe{v.TryInstRecursive()};
        if (!bfe || bfe->GetOpcode() != IR::Opcode::BitFieldUExtract ||
            bfe->Arg(1) != offset || bfe->Arg(2) != sixteen) {
            return std::nullopt;
        }
        return bfe->Arg(0).Resolve();
    };
    const auto match_half_mul_imm16 = [&](IR::Inst* node,
                                          const IR::Value& offset) -> std::optional<std::pair<IR::Value, u32>> {
        if (!node) return std::nullopt;
        if (node->GetOpcode() == IR::Opcode::BitFieldUExtract &&
            node->Arg(1) == offset && node->Arg(2) == sixteen) {
            return std::pair{node->Arg(0).Resolve(), 1u};
        }
        if (node->GetOpcode() == IR::Opcode::IMul32) {
            for (size_t i = 0; i < 2; ++i) {
                const IR::Value imm{node->Arg(1 - i)};
                if (!imm.IsImmediate() || imm.U32() > 0xFFFFu) continue;
                if (const auto src = match_bfe(node->Arg(i), offset)) return std::pair{*src, imm.U32()};
            }
        }
        return std::nullopt;
    };
    IR::Inst* shr{};
    IR::Inst* s3{};
    for (size_t i = 0; i < 2; ++i) {
        IR::Inst* const cand{inst.Arg(i).TryInstRecursive()};
        if (cand && cand->GetOpcode() == IR::Opcode::ShiftRightLogical32 && cand->Arg(1) == sixteen) {
            shr = cand;
            s3 = inst.Arg(1 - i).TryInstRecursive();
            break;
        }
    }
    if (!shr || !s3 || s3->GetOpcode() != IR::Opcode::IAdd32) return false;
    IR::Inst* const s2{shr->Arg(0).TryInstRecursive()};
    if (!s2 || s2->GetOpcode() != IR::Opcode::IAdd32) return false;
    const auto s1_from_s2 = match_bfe(s2->Arg(1), zero);
    const auto s1_from_s3 = match_bfe(s3->Arg(1), sixteen);
    if (!s1_from_s2 || !s1_from_s3 || *s1_from_s2 != *s1_from_s3) return false;
    IR::Inst* const s1{s1_from_s2->TryInstRecursive()};
    if (!s1 || s1->GetOpcode() != IR::Opcode::IAdd32) return false;
    const auto p0_val = match_bfe(s1->Arg(1), sixteen);
    if (!p0_val) return false;
    IR::Inst* const p0{p0_val->TryInstRecursive()};
    IR::Inst* const p1{s1->Arg(0).TryInstRecursive()};
    IR::Inst* const p2{s2->Arg(0).TryInstRecursive()};
    IR::Inst* const p3{s3->Arg(0).TryInstRecursive()};
    if (!p0 || !p1 || !p2 || !p3) return false;
    if (p0->GetOpcode() == IR::Opcode::IMul32 && p1->GetOpcode() == IR::Opcode::IMul32 &&
        p2->GetOpcode() == IR::Opcode::IMul32 && p3->GetOpcode() == IR::Opcode::IMul32) {
        const auto a0 = match_bfe(p0->Arg(0), zero);
        const auto b0 = match_bfe(p0->Arg(1), zero);
        const auto a1 = match_bfe(p1->Arg(0), sixteen);
        const auto b1 = match_bfe(p1->Arg(1), zero);
        const auto a2 = match_bfe(p2->Arg(0), zero);
        const auto b2 = match_bfe(p2->Arg(1), sixteen);
        const auto a3 = match_bfe(p3->Arg(0), sixteen);
        const auto b3 = match_bfe(p3->Arg(1), sixteen);
        if (a0 && b0 && a1 && b1 && a2 && b2 && a3 && b3 &&
            AreEqual(std::array{*a0, *a1, *a2, *a3}) &&
            AreEqual(std::array{*b0, *b1, *b2, *b3})) {
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            inst.ReplaceUsesWith(ir.UMulHigh(IR::U32{*a0}, IR::U32{*b0}));
            return true;
        }
    }
    const auto m0 = match_half_mul_imm16(p0, zero);
    const auto m1 = match_half_mul_imm16(p1, sixteen);
    const auto m2 = match_half_mul_imm16(p2, zero);
    const auto m3 = match_half_mul_imm16(p3, sixteen);
    if (m0 && m1 && m2 && m3 && m0->second == m1->second && m2->second == m3->second &&
        AreEqual(std::array{m0->first, m1->first, m2->first, m3->first})) {
        const u32 b_imm{(m2->second << 16) | m0->second};
        IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
        inst.ReplaceUsesWith(ir.UMulHigh(IR::U32{m0->first}, ir.Imm32(b_imm)));
        return true;
    }
    return false;
}

/// Folds 16-bit split XMAD constant multiplication mod 2^32 (with optional + D) under either
/// operand ordering: ((hi16(x) * C) << 16) + ((lo16(x) * C) [+ D]) -> x * C [+ D].
bool FoldXmadConstMul32(IR::Block& block, IR::Inst& inst) {
    if (!Shader::W78VsXmadSparseEnabled() && !Shader::W82VsXmadZeroBranchEnabled()) {
        return false;
    }
    const auto match_half_mul_const =
        [](const IR::Value& raw, u32 offset) -> std::optional<std::pair<IR::Value, u32>> {
        IR::Inst* const node{raw.TryInstRecursive()};
        if (!node || node->HasAssociatedPseudoOperation()) {
            return std::nullopt;
        }
        if (const auto direct_x = MatchHalf16(raw, offset)) {
            return std::pair{*direct_x, 1U};
        }
        if (node->GetOpcode() == IR::Opcode::IMul32) {
            for (size_t i = 0; i < 2; ++i) {
                const auto c{ResolveU32Imm(node->Arg(1U - i))};
                if (!c || *c < 1U || *c >= 65536U) {
                    continue;
                }
                if (const auto x = MatchHalf16(node->Arg(i), offset)) {
                    return std::pair{*x, *c};
                }
            }
        }
        if (node->GetOpcode() == IR::Opcode::ShiftLeftLogical32) {
            const auto sh{ResolveU32Imm(node->Arg(1))};
            if (sh && *sh >= 1U && *sh < 16U) {
                if (const auto x = MatchHalf16(node->Arg(0), offset)) {
                    return std::pair{*x, 1U << *sh};
                }
            }
        }
        return std::nullopt;
    };
    const auto match_hi_shifted =
        [&](const IR::Value& raw) -> std::optional<std::pair<IR::Value, u32>> {
        IR::Inst* const shl{raw.TryInstRecursive()};
        if (!shl || shl->GetOpcode() != IR::Opcode::ShiftLeftLogical32 ||
            shl->HasAssociatedPseudoOperation()) {
            return std::nullopt;
        }
        const auto sh{ResolveU32Imm(shl->Arg(1))};
        if (!sh) {
            return std::nullopt;
        }
        if (*sh == 16U) {
            return match_half_mul_const(shl->Arg(0), 16U);
        }
        if (*sh >= 17U && *sh <= 31U) {
            if (const auto x = MatchHalf16(shl->Arg(0), 16U)) {
                return std::pair{*x, 1U << (*sh - 16U)};
            }
        }
        return std::nullopt;
    };
    for (size_t arg = 0; arg < 2; ++arg) {
        const auto hi_m{match_hi_shifted(inst.Arg(arg))};
        if (!hi_m) {
            continue;
        }
        const IR::Value other{inst.Arg(1U - arg).Resolve()};
        const auto try_emit = [&](const std::optional<std::pair<IR::Value, u32>>& lo_m,
                                  const std::optional<IR::Value>& addend_d) -> bool {
            if (!lo_m || lo_m->second != hi_m->second || lo_m->first != hi_m->first) {
                return false;
            }
            const u32 c{lo_m->second};
            const IR::Value x{lo_m->first};
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            IR::U32 prod{IR::U32{x}};
            if (c != 1U) {
                prod = std::has_single_bit(c)
                           ? IR::U32{ir.ShiftLeftLogical(
                                 IR::U32{x}, ir.Imm32(static_cast<u32>(std::countr_zero(c))))}
                           : ir.IMul(IR::U32{x}, ir.Imm32(c));
            }
            inst.ReplaceUsesWith(addend_d ? IR::Value{ir.IAdd(prod, IR::U32{*addend_d})}
                                          : IR::Value{prod});
            if (Shader::W82VsXmadZeroBranchEnabled()) {
                Shader::GetW82Ir3Stats().xmad_vs.fetch_add(1, std::memory_order_relaxed);
            }
            return true;
        };
        if (try_emit(match_half_mul_const(other, 0U), std::nullopt)) {
            return true;
        }
        if (IR::Inst* const inner = other.TryInstRecursive();
            inner && inner->GetOpcode() == IR::Opcode::IAdd32 &&
            !inner->HasAssociatedPseudoOperation()) {
            for (size_t j = 0; j < 2; ++j) {
                if (try_emit(match_half_mul_const(inner->Arg(j), 0U), inner->Arg(1U - j))) {
                    return true;
                }
            }
        }
    }
    return false;
}

template <typename T>
void FoldAdd(IR::Block& block, IR::Inst& inst) {
    if constexpr (std::is_same_v<T, u32>) {
        if (HasLivePseudoOp(inst)) {
            if (inst.AreAllArgsImmediates()) {
                TryFoldImmediateU32WithCC(
                    inst, IR::Value{Arg<u32>(inst.Arg(0)) + Arg<u32>(inst.Arg(1))});
            }
            return;
        }
    }
    if (inst.HasAssociatedPseudoOperation()) {
        return;
    }
    if (!FoldCommutative<T>(inst, [](T a, T b) { return a + b; })) {
        return;
    }
    const IR::Value rhs{inst.Arg(1)};
    if (rhs.IsImmediate() && Arg<T>(rhs) == 0) {
        inst.ReplaceUsesWith(inst.Arg(0));
        return;
    }
    if constexpr (std::is_same_v<T, u32>) {
        if (FoldHalvesRecombine(inst)) {
            return;
        }
        if (FoldPackFloat2x16Combine(block, inst)) {
            return;
        }
        if (FoldXmadMultiply(block, inst)) {
            return;
        }
        if (FoldXmadMultiplyAdd(block, inst)) {
            return;
        }
        if (FoldAmpereMultiplyLow(block, inst)) {
            return;
        }
        if (FoldAmpereMultiplyHigh(block, inst)) {
            return;
        }
        if (FoldXmadConstMul32(block, inst)) {
            return;
        }
    }
}

/// Folds products by 0 and 1. An XMAD multiplication by a 16-bit immediate leaves them behind (the
/// cross term of the high halves), and ClayFlute's IMAD.WIDE pointer + offset then hid the pointer
/// from storage buffer tracking, which bound the offset word as the buffer instead.
void FoldIMul32(IR::Inst& inst) {
    if (FoldWhenAllImmediates(inst, [](u32 a, u32 b) { return a * b; })) {
        return;
    }
    for (size_t arg = 0; arg < 2; ++arg) {
        const IR::Value factor{inst.Arg(arg)};
        if (!factor.IsImmediate()) {
            continue;
        }
        if (factor.U32() == 0) {
            inst.ReplaceUsesWith(IR::Value{0U});
            return;
        }
        if (factor.U32() == 1) {
            const IR::Value other{inst.Arg(1 - arg)};
            inst.ReplaceUsesWith(other);
            return;
        }
        if (!inst.HasAssociatedPseudoOperation() && std::has_single_bit(factor.U32())) {
            const IR::Value other{inst.Arg(1 - arg)};
            const u32 shift{static_cast<u32>(std::countr_zero(factor.U32()))};
            inst.ReplaceOpcode(IR::Opcode::ShiftLeftLogical32);
            inst.SetArg(0, other);
            inst.SetArg(1, IR::Value{shift});
            return;
        }
    }
}

void FoldISub32(IR::Block& block, IR::Inst& inst) {
    if (FoldWhenAllImmediates(inst, [](u32 a, u32 b) { return a - b; })) {
        return;
    }
    if (!inst.HasAssociatedPseudoOperation()) {
        if (inst.Arg(1).IsImmediate() && inst.Arg(1).U32() == 0U) {
            inst.ReplaceUsesWith(inst.Arg(0));
            return;
        }
        if (inst.Arg(0).Resolve() == inst.Arg(1).Resolve()) {
            inst.ReplaceUsesWith(IR::Value{0U});
            return;
        }
    }
    if (inst.Arg(0).IsImmediate() || inst.Arg(1).IsImmediate()) {
        return;
    }
    if (W66IrOptEnabled() && !inst.HasAssociatedPseudoOperation()) {
        const IR::Value lhs{inst.Arg(0).Resolve()};
        const IR::Value rhs{inst.Arg(1).Resolve()};
        if (SameScalarOrCbuf(lhs, rhs)) {
            inst.ReplaceUsesWith(IR::Value{u32{0}});
            return;
        }
        FlattenedAdd32 flat{};
        if (!lhs.IsImmediate() && FlattenIAdd32Tree(lhs, flat)) {
            auto try_fold_sub_target = [&](const IR::Value& target, u32 keep_low_mask) -> bool {
                size_t match_idx{flat.num_terms};
                for (size_t i = 0; i < flat.num_terms; ++i) {
                    if (SameScalarOrCbuf(flat.terms[i], target)) {
                        match_idx = i;
                        break;
                    }
                }
                if (match_idx == flat.num_terms) {
                    return false;
                }
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                inst.ReplaceUsesWith(
                    RebuildSumExcludingOrMasking(ir, flat, match_idx, keep_low_mask));
                if (keep_low_mask != 0U && Shader::W82SfuBarrierOptEnabled()) {
                    Shader::GetW82Ir3Stats().mod_mask.fetch_add(1, std::memory_order_relaxed);
                }
                return true;
            };
            if (const IR::Inst* const rhs_inst = rhs.TryInstRecursive();
                rhs_inst && rhs_inst->GetOpcode() == IR::Opcode::BitwiseAnd32 &&
                !rhs_inst->HasAssociatedPseudoOperation()) {
                const IR::Value a0{rhs_inst->Arg(0).Resolve()};
                const IR::Value a1{rhs_inst->Arg(1).Resolve()};
                if (a1.IsImmediate() && try_fold_sub_target(a0, ~a1.U32())) {
                    return;
                }
                if (a0.IsImmediate() && try_fold_sub_target(a1, ~a0.U32())) {
                    return;
                }
            }
            if (try_fold_sub_target(rhs, 0U)) {
                return;
            }
        }
    }
    if (Shader::W82SfuBarrierOptEnabled() && !inst.HasAssociatedPseudoOperation()) {
        // Exact mod-2^32 identity: ISub32(IAdd32(a, b), BitwiseAnd32(a, ~m)) -> IAdd32(BitwiseAnd32(a, m), b)
        const IR::Inst* const lhs_add{inst.Arg(0).Resolve().TryInstRecursive()};
        const IR::Inst* const rhs_and{inst.Arg(1).Resolve().TryInstRecursive()};
        if (lhs_add && rhs_and && lhs_add->GetOpcode() == IR::Opcode::IAdd32 &&
            rhs_and->GetOpcode() == IR::Opcode::BitwiseAnd32 &&
            !rhs_and->HasAssociatedPseudoOperation()) {
            for (size_t ri = 0; ri < 2; ++ri) {
                const IR::Value mask_hi_v{rhs_and->Arg(ri).Resolve()};
                if (!mask_hi_v.IsImmediate() || mask_hi_v.Type() != IR::Type::U32) {
                    continue;
                }
                const u32 m{~mask_hi_v.U32()};
                if (m == 0U || m == UINT32_MAX || (m & (m + 1U)) != 0U) {
                    continue;
                }
                const IR::Value a_val{rhs_and->Arg(1U - ri).Resolve()};
                for (size_t li = 0; li < 2; ++li) {
                    if (lhs_add->Arg(li).Resolve() == a_val) {
                        const IR::Value b_val{lhs_add->Arg(1U - li).Resolve()};
                        IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                        inst.ReplaceUsesWith(
                            ir.IAdd(ir.BitwiseAnd(IR::U32{a_val}, ir.Imm32(m)), IR::U32{b_val}));
                        Shader::GetW82Ir3Stats().mod_mask.fetch_add(1, std::memory_order_relaxed);
                        return;
                    }
                }
            }
        }
    }
    // ISub32 is generally used to subtract two constant buffers, compare and replace this with
    // zero if they equal.
    const auto equal_cbuf{[](IR::Inst* a, IR::Inst* b) {
        return a->GetOpcode() == IR::Opcode::GetCbufU32 &&
               b->GetOpcode() == IR::Opcode::GetCbufU32 && a->Arg(0) == b->Arg(0) &&
               a->Arg(1) == b->Arg(1);
    }};
    IR::Inst* op_a{inst.Arg(0).InstRecursive()};
    IR::Inst* op_b{inst.Arg(1).InstRecursive()};
    if (equal_cbuf(op_a, op_b)) {
        inst.ReplaceUsesWith(IR::Value{u32{0}});
        return;
    }
    // It's also possible a value is being added to a cbuf and then subtracted
    if (op_b->GetOpcode() == IR::Opcode::IAdd32) {
        // Canonicalize local variables to simplify the following logic
        std::swap(op_a, op_b);
    }
    if (op_b->GetOpcode() != IR::Opcode::GetCbufU32) {
        return;
    }
    IR::Inst* const inst_cbuf{op_b};
    if (op_a->GetOpcode() != IR::Opcode::IAdd32) {
        return;
    }
    IR::Value add_op_a{op_a->Arg(0)};
    IR::Value add_op_b{op_a->Arg(1)};
    if (add_op_b.IsImmediate()) {
        // Canonicalize
        std::swap(add_op_a, add_op_b);
    }
    if (add_op_b.IsImmediate()) {
        return;
    }
    IR::Inst* const add_cbuf{add_op_b.InstRecursive()};
    if (equal_cbuf(add_cbuf, inst_cbuf)) {
        inst.ReplaceUsesWith(add_op_a);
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

void FoldPhi(IR::Inst& inst) {
    if (!W69PostCpCseEnabled() || inst.HasAssociatedPseudoOperation()) {
        return;
    }
    const size_t n{inst.NumArgs()};
    if (n == 0) {
        return;
    }
    bool has_non_self{false};
    IR::Value common{};
    for (size_t i = 0; i < n; ++i) {
        const IR::Value arg{inst.Arg(i).Resolve()};
        if (arg.IsEmpty()) {
            return;
        }
        if (!arg.IsImmediate() && arg.InstRecursive() == &inst) {
            continue;
        }
        if (!has_non_self) {
            common = arg;
            has_non_self = true;
        } else if (arg != common) {
            return;
        }
    }
    if (has_non_self && IR::AreTypesCompatible(common.Type(), inst.Flags<IR::Type>())) {
        inst.ReplaceUsesWith(common);
    }
}

void FoldInvariantPhiCycles(IR::Program& program) {
    if (!Shader::W72PhiCycleEnabled()) {
        return;
    }
    enum class Lattice : u8 { Top, Value, Varying };
    struct PhiState {
        Lattice kind{Lattice::Top};
        IR::Value val{};
    };
    std::vector<IR::Inst*> phis;
    std::unordered_map<const IR::Inst*, size_t> phi_idx;
    for (IR::Block* const block : program.blocks) {
        for (IR::Inst& inst : block->Instructions()) {
            const IR::Opcode op{inst.GetOpcode()};
            if (op == IR::Opcode::Phi) {
                phi_idx.emplace(&inst, phis.size());
                phis.push_back(&inst);
            } else if (op != IR::Opcode::Identity && op != IR::Opcode::Void) {
                break;
            }
        }
    }
    if (phis.empty()) {
        return;
    }
    std::vector<PhiState> state(phis.size());
    for (size_t i = 0; i < phis.size(); ++i) {
        if (phis[i]->HasAssociatedPseudoOperation() || phis[i]->NumArgs() == 0) {
            state[i].kind = Lattice::Varying;
        }
    }
    bool changed{true};
    while (changed) {
        changed = false;
        for (size_t i = 0; i < phis.size(); ++i) {
            if (state[i].kind == Lattice::Varying) {
                continue;
            }
            PhiState next{state[i]};
            const size_t n{phis[i]->NumArgs()};
            for (size_t a = 0; a < n; ++a) {
                const IR::Value arg{phis[i]->Arg(a).Resolve()};
                if (arg.IsEmpty()) {
                    next.kind = Lattice::Varying;
                    break;
                }
                IR::Value cand{arg};
                if (!arg.IsImmediate()) {
                    if (const auto it = phi_idx.find(arg.InstRecursive()); it != phi_idx.end()) {
                        const PhiState& ps{state[it->second]};
                        if (ps.kind == Lattice::Top) {
                            continue;
                        }
                        if (ps.kind == Lattice::Varying) {
                            next.kind = Lattice::Varying;
                            break;
                        }
                        cand = ps.val;
                    }
                }
                if (next.kind == Lattice::Top) {
                    next.kind = Lattice::Value;
                    next.val = cand;
                } else if (next.val != cand) {
                    next.kind = Lattice::Varying;
                    break;
                }
            }
            if (next.kind != state[i].kind ||
                (next.kind == Lattice::Value && next.val != state[i].val)) {
                state[i] = next;
                changed = true;
            }
        }
    }
    for (size_t i = 0; i < phis.size(); ++i) {
        if (state[i].kind == Lattice::Value &&
            IR::AreTypesCompatible(state[i].val.Type(), phis[i]->Flags<IR::Type>())) {
            phis[i]->ReplaceUsesWith(state[i].val);
        }
    }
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

bool IsSelectSimplifyWrapper(const IR::Inst& inst) noexcept {
    if (inst.HasAssociatedPseudoOperation()) {
        return false;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::BitCastU16F16:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastU64F64:
    case IR::Opcode::BitCastF16U16:
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::BitCastF64U64:
    case IR::Opcode::FPNeg16:
    case IR::Opcode::FPNeg32:
    case IR::Opcode::FPNeg64:
    case IR::Opcode::FPSaturate16:
    case IR::Opcode::FPSaturate32:
    case IR::Opcode::FPSaturate64:
    case IR::Opcode::FPClamp16:
    case IR::Opcode::FPClamp32:
    case IR::Opcode::FPClamp64:
    case IR::Opcode::BitwiseXor32:
        return true;
    default:
        return false;
    }
}

std::optional<IR::Value> SimplifySameCondSelectArm(IR::Block& block, IR::Inst& outer,
                                                   const IR::Value& cond, const IR::Value& arm,
                                                   bool want_true, int depth) {
    const IR::Value cur{arm.Resolve()};
    if (cur.IsImmediate()) {
        return std::nullopt;
    }
    IR::Inst* const cur_inst{cur.TryInstRecursive()};
    if (!cur_inst || cur_inst == &outer) {
        return std::nullopt;
    }
    if (IsSelectOpcode(cur_inst->GetOpcode()) && !cur_inst->HasAssociatedPseudoOperation()) {
        const IR::Value inner_cond{UnwrapCond(cur_inst->Arg(0))};
        if (inner_cond == cond) {
            return want_true ? cur_inst->Arg(1) : cur_inst->Arg(2);
        }
        if (const IR::Inst* const not_inst = inner_cond.TryInstRecursive();
            not_inst && not_inst->GetOpcode() == IR::Opcode::LogicalNot &&
            UnwrapCond(not_inst->Arg(0)) == cond) {
            return want_true ? cur_inst->Arg(2) : cur_inst->Arg(1);
        }
        return std::nullopt;
    }
    if (depth >= 2 || !IsSelectSimplifyWrapper(*cur_inst)) {
        return std::nullopt;
    }
    const auto insert_it{IR::Block::InstructionList::s_iterator_to(outer)};
    switch (cur_inst->GetOpcode()) {
    case IR::Opcode::BitCastU16F16:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastU64F64:
    case IR::Opcode::BitCastF16U16:
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::BitCastF64U64:
    case IR::Opcode::FPNeg16:
    case IR::Opcode::FPNeg32:
    case IR::Opcode::FPNeg64:
    case IR::Opcode::FPSaturate16:
    case IR::Opcode::FPSaturate32:
    case IR::Opcode::FPSaturate64: {
        if (const auto inner = SimplifySameCondSelectArm(block, outer, cond, cur_inst->Arg(0),
                                                         want_true, depth + 1)) {
            const auto rebuilt{block.PrependNewInst(insert_it, cur_inst->GetOpcode(), {*inner},
                                                    cur_inst->Flags<u32>())};
            return IR::Value{&*rebuilt};
        }
        return std::nullopt;
    }
    case IR::Opcode::FPClamp16:
    case IR::Opcode::FPClamp32:
    case IR::Opcode::FPClamp64: {
        if (const auto inner = SimplifySameCondSelectArm(block, outer, cond, cur_inst->Arg(0),
                                                         want_true, depth + 1)) {
            const auto rebuilt{block.PrependNewInst(
                insert_it, cur_inst->GetOpcode(), {*inner, cur_inst->Arg(1), cur_inst->Arg(2)},
                cur_inst->Flags<u32>())};
            return IR::Value{&*rebuilt};
        }
        return std::nullopt;
    }
    case IR::Opcode::BitwiseXor32: {
        if (const auto inner = SimplifySameCondSelectArm(block, outer, cond, cur_inst->Arg(0),
                                                         want_true, depth + 1)) {
            const auto rebuilt{block.PrependNewInst(insert_it, IR::Opcode::BitwiseXor32,
                                                    {*inner, cur_inst->Arg(1)},
                                                    cur_inst->Flags<u32>())};
            return IR::Value{&*rebuilt};
        }
        if (const auto inner = SimplifySameCondSelectArm(block, outer, cond, cur_inst->Arg(1),
                                                         want_true, depth + 1)) {
            const auto rebuilt{block.PrependNewInst(insert_it, IR::Opcode::BitwiseXor32,
                                                    {cur_inst->Arg(0), *inner},
                                                    cur_inst->Flags<u32>())};
            return IR::Value{&*rebuilt};
        }
        return std::nullopt;
    }
    default:
        return std::nullopt;
    }
}

void FoldSelect(IR::Block& block, IR::Inst& inst) {
    const bool w69_post_cp{W69PostCpCseEnabled()};
    IR::Value cond{w69_post_cp ? UnwrapCond(inst.Arg(0)) : inst.Arg(0)};
    if (w69_post_cp && cond != inst.Arg(0)) {
        inst.SetArg(0, cond);
    }
    if (cond.IsImmediate()) {
        inst.ReplaceUsesWith(cond.U1() ? inst.Arg(1) : inst.Arg(2));
        return;
    }
    if (inst.Arg(1).Resolve() == inst.Arg(2).Resolve()) {
        inst.ReplaceUsesWith(inst.Arg(1));
        return;
    }
    while (IR::Inst* const cond_inst = cond.TryInstRecursive()) {
        if (cond_inst->GetOpcode() != IR::Opcode::LogicalNot) {
            break;
        }
        const IR::Value t_val{inst.Arg(1)};
        const IR::Value f_val{inst.Arg(2)};
        cond = w69_post_cp ? UnwrapCond(cond_inst->Arg(0)) : cond_inst->Arg(0);
        inst.SetArg(0, cond);
        inst.SetArg(1, f_val);
        inst.SetArg(2, t_val);
        if (!w69_post_cp) {
            return;
        }
    }
    if (cond.IsImmediate()) {
        inst.ReplaceUsesWith(cond.U1() ? inst.Arg(1) : inst.Arg(2));
        return;
    }
    if (w69_post_cp && !inst.HasAssociatedPseudoOperation()) {
        for (int iter = 0; iter < 4; ++iter) {
            bool changed{false};
            if (const auto s_true =
                    SimplifySameCondSelectArm(block, inst, cond, inst.Arg(1), true, 0)) {
                inst.SetArg(1, *s_true);
                changed = true;
            }
            if (const auto s_false =
                    SimplifySameCondSelectArm(block, inst, cond, inst.Arg(2), false, 0)) {
                inst.SetArg(2, *s_false);
                changed = true;
            }
            if (!changed) {
                break;
            }
            if (inst.Arg(1).Resolve() == inst.Arg(2).Resolve()) {
                inst.ReplaceUsesWith(inst.Arg(1));
                return;
            }
        }
    }
    if (inst.GetOpcode() == IR::Opcode::SelectU1 && inst.Arg(1).IsImmediate() &&
        inst.Arg(2).IsImmediate()) {
        const bool t{inst.Arg(1).U1()};
        const bool f{inst.Arg(2).U1()};
        if (t && !f) {
            inst.ReplaceUsesWith(cond);
        } else if (!t && f) {
            inst.SetArg(1, IR::Value{});
            inst.SetArg(2, IR::Value{});
            inst.ReplaceOpcode(IR::Opcode::LogicalNot);
        }
    }
}

void FoldShiftLeftLogical32(IR::Inst& inst) {
    if (HasLivePseudoOp(inst)) {
        const IR::Value lhs{inst.Arg(0)};
        const IR::Value rhs{inst.Arg(1)};
        if (lhs.IsImmediate() && rhs.IsImmediate() && rhs.U32() < 32U) {
            TryFoldImmediateU32WithCC(inst, IR::Value{lhs.U32() << rhs.U32()});
        }
        return;
    }
    if (inst.HasAssociatedPseudoOperation()) {
        return;
    }
    const IR::Value lhs{inst.Arg(0)};
    const IR::Value rhs{inst.Arg(1)};
    if (lhs.IsImmediate() && rhs.IsImmediate() && rhs.U32() < 32U) {
        inst.ReplaceUsesWith(IR::Value{lhs.U32() << rhs.U32()});
        return;
    }
    if (rhs.IsImmediate() && rhs.U32() == 0U) {
        inst.ReplaceUsesWith(lhs);
        return;
    }
    if (lhs.IsImmediate() && lhs.U32() == 0U) {
        inst.ReplaceUsesWith(IR::Value{0U});
        return;
    }
    if (rhs.IsImmediate()) {
        if (IR::Inst* const inner{lhs.TryInstRecursive()};
            inner && inner->GetOpcode() == IR::Opcode::ShiftLeftLogical32 &&
            inner->Arg(1).IsImmediate()) {
            const u32 total{inner->Arg(1).U32() + rhs.U32()};
            if (total >= 32U) {
                inst.ReplaceUsesWith(IR::Value{0U});
            } else {
                inst.SetArg(0, inner->Arg(0));
                inst.SetArg(1, IR::Value{total});
            }
        }
    }
}

void FoldShiftRightLogical32(IR::Block& block, IR::Inst& inst) {
    if (HasLivePseudoOp(inst)) {
        const auto lhs_imm{ResolveU32Imm(inst.Arg(0).Resolve())};
        const auto rhs_imm{ResolveU32Imm(inst.Arg(1).Resolve())};
        if (lhs_imm && rhs_imm && *rhs_imm < 32U) {
            TryFoldImmediateU32WithCC(inst, IR::Value{*lhs_imm >> *rhs_imm});
        }
        return;
    }
    if (inst.HasAssociatedPseudoOperation()) {
        return;
    }
    const IR::Value lhs{inst.Arg(0).Resolve()};
    const IR::Value rhs{inst.Arg(1).Resolve()};
    const auto lhs_imm{ResolveU32Imm(lhs)};
    const auto rhs_imm{ResolveU32Imm(rhs)};
    if (lhs_imm && rhs_imm && *rhs_imm < 32U) {
        inst.ReplaceUsesWith(IR::Value{*lhs_imm >> *rhs_imm});
        return;
    }
    if (rhs_imm && *rhs_imm == 0U) {
        inst.ReplaceUsesWith(lhs);
        return;
    }
    if (lhs_imm && *lhs_imm == 0U) {
        inst.ReplaceUsesWith(IR::Value{0U});
        return;
    }
    if (rhs_imm) {
        if (IR::Inst* const inner{lhs.TryInstRecursive()}; inner) {
            if (inner->GetOpcode() == IR::Opcode::ShiftRightLogical32) {
                if (const auto inner_rhs = ResolveU32Imm(inner->Arg(1))) {
                    const u32 total{*inner_rhs + *rhs_imm};
                    if (total >= 32U) {
                        inst.ReplaceUsesWith(IR::Value{0U});
                    } else {
                        inst.SetArg(0, inner->Arg(0));
                        inst.SetArg(1, IR::Value{total});
                    }
                    return;
                }
            }
            if (inner->GetOpcode() == IR::Opcode::BitFieldUExtract) {
                if (const auto width = ResolveU32Imm(inner->Arg(2))) {
                    if ((W59IrOptEnabled() || W66IrOptEnabled() ||
                         Shader::W78VsXmadSparseEnabled() ||
                         Shader::W82VsXmadZeroBranchEnabled()) &&
                        *rhs_imm < 32U && *rhs_imm >= *width) {
                        inst.ReplaceUsesWith(IR::Value{0U});
                        if (Shader::W82VsXmadZeroBranchEnabled()) {
                            Shader::GetW82Ir3Stats().xmad_vs.fetch_add(1, std::memory_order_relaxed);
                        }
                        return;
                    }
                    if ((Shader::W78VsXmadSparseEnabled() ||
                         Shader::W82VsXmadZeroBranchEnabled()) &&
                        *rhs_imm > 0U && *rhs_imm < *width) {
                        if (const auto offset = ResolveU32Imm(inner->Arg(1));
                            offset && *offset == 0U) {
                            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                            inst.ReplaceUsesWith(ir.BitFieldExtract(
                                IR::U32{inner->Arg(0)}, ir.Imm32(*rhs_imm),
                                ir.Imm32(*width - *rhs_imm), false));
                            if (Shader::W82VsXmadZeroBranchEnabled()) {
                                Shader::GetW82Ir3Stats().xmad_vs.fetch_add(
                                    1, std::memory_order_relaxed);
                            }
                            return;
                        }
                    }
                }
            }
            if (W66IrOptEnabled() && inner->GetOpcode() == IR::Opcode::BitwiseAnd32 &&
                *rhs_imm < 32U) {
                if (const auto mask = ResolveU32Imm(inner->Arg(1));
                    mask && (*mask >> *rhs_imm) == 0U) {
                    inst.ReplaceUsesWith(IR::Value{0U});
                    return;
                }
            }
            if ((W59IrOptEnabled() || Shader::W78VsXmadSparseEnabled() ||
                 Shader::W82VsXmadZeroBranchEnabled()) &&
                *rhs_imm == 16U && FoldShiftedHalvesCarry(block, inst, lhs)) {
                if (Shader::W82VsXmadZeroBranchEnabled()) {
                    Shader::GetW82Ir3Stats().xmad_vs.fetch_add(1, std::memory_order_relaxed);
                }
                return;
            }
        }
    }
}

void FoldBitwiseAnd32(IR::Block& block, IR::Inst& inst) {
    if (HasLivePseudoOp(inst)) {
        if (inst.AreAllArgsImmediates()) {
            TryFoldImmediateU32WithCC(
                inst, IR::Value{Arg<u32>(inst.Arg(0)) & Arg<u32>(inst.Arg(1))});
        }
        return;
    }
    if (inst.HasAssociatedPseudoOperation()) {
        return;
    }
    if (!FoldCommutative<u32>(inst, [](u32 a, u32 b) { return a & b; })) {
        return;
    }
    const IR::Value rhs{inst.Arg(1)};
    if (rhs.IsImmediate()) {
        const u32 mask{rhs.U32()};
        if (mask == 0U) {
            inst.ReplaceUsesWith(IR::Value{0U});
            return;
        }
        if (mask == 0xFFFFFFFFU) {
            inst.ReplaceUsesWith(inst.Arg(0));
            return;
        }
        if ((mask & (mask + 1U)) == 0U) {
            const u32 bits{static_cast<u32>(std::countr_one(mask))};
            if (IR::Inst* const lhs_inst{inst.Arg(0).TryInstRecursive()}; lhs_inst) {
                if (lhs_inst->GetOpcode() == IR::Opcode::ShiftRightLogical32 &&
                    lhs_inst->Arg(1).IsImmediate()) {
                    const u32 shift{lhs_inst->Arg(1).U32()};
                    if (shift >= 32U) {
                        inst.ReplaceUsesWith(IR::Value{0U});
                    } else {
                        IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                        inst.ReplaceUsesWith(ir.BitFieldExtract(
                            IR::U32{lhs_inst->Arg(0)}, ir.Imm32(shift),
                            ir.Imm32(std::min(bits, 32U - shift)), false));
                    }
                    return;
                }
                if (lhs_inst->GetOpcode() == IR::Opcode::BitFieldUExtract &&
                    lhs_inst->Arg(1).IsImmediate() && lhs_inst->Arg(2).IsImmediate()) {
                    const u32 count{lhs_inst->Arg(2).U32()};
                    if (bits >= count) {
                        inst.ReplaceUsesWith(inst.Arg(0));
                        return;
                    }
                    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                    inst.ReplaceUsesWith(ir.BitFieldExtract(
                        IR::U32{lhs_inst->Arg(0)}, IR::U32{lhs_inst->Arg(1)}, ir.Imm32(bits), false));
                    return;
                }
            }
        }
    }
    if (inst.Arg(0).Resolve() == inst.Arg(1).Resolve()) {
        inst.ReplaceUsesWith(inst.Arg(0));
        return;
    }
    for (size_t i = 0; i < 2; ++i) {
        if (IR::Inst* const not_inst{inst.Arg(i).TryInstRecursive()};
            not_inst && not_inst->GetOpcode() == IR::Opcode::BitwiseNot32 &&
            not_inst->Arg(0).Resolve() == inst.Arg(1 - i).Resolve()) {
            inst.ReplaceUsesWith(IR::Value{0U});
            return;
        }
    }
}

void FoldBitwiseOr32(IR::Inst& inst) {
    if (HasLivePseudoOp(inst)) {
        if (inst.AreAllArgsImmediates()) {
            TryFoldImmediateU32WithCC(
                inst, IR::Value{Arg<u32>(inst.Arg(0)) | Arg<u32>(inst.Arg(1))});
        }
        return;
    }
    if (inst.HasAssociatedPseudoOperation()) {
        return;
    }
    if (!FoldCommutative<u32>(inst, [](u32 a, u32 b) { return a | b; })) {
        return;
    }
    const IR::Value rhs{inst.Arg(1)};
    if (rhs.IsImmediate()) {
        if (rhs.U32() == 0U) {
            inst.ReplaceUsesWith(inst.Arg(0));
            return;
        }
        if (rhs.U32() == 0xFFFFFFFFU) {
            inst.ReplaceUsesWith(IR::Value{0xFFFFFFFFU});
            return;
        }
    }
    if (inst.Arg(0).Resolve() == inst.Arg(1).Resolve()) {
        inst.ReplaceUsesWith(inst.Arg(0));
        return;
    }
    for (size_t i = 0; i < 2; ++i) {
        if (IR::Inst* const not_inst{inst.Arg(i).TryInstRecursive()};
            not_inst && not_inst->GetOpcode() == IR::Opcode::BitwiseNot32 &&
            not_inst->Arg(0).Resolve() == inst.Arg(1 - i).Resolve()) {
            inst.ReplaceUsesWith(IR::Value{0xFFFFFFFFU});
            return;
        }
    }
}

void FoldBitwiseXor32(IR::Inst& inst) {
    if (HasLivePseudoOp(inst)) {
        if (inst.AreAllArgsImmediates()) {
            TryFoldImmediateU32WithCC(
                inst, IR::Value{Arg<u32>(inst.Arg(0)) ^ Arg<u32>(inst.Arg(1))});
        }
        return;
    }
    if (inst.HasAssociatedPseudoOperation()) {
        return;
    }
    if (!FoldCommutative<u32>(inst, [](u32 a, u32 b) { return a ^ b; })) {
        return;
    }
    const IR::Value rhs{inst.Arg(1)};
    if (rhs.IsImmediate()) {
        if (rhs.U32() == 0U) {
            inst.ReplaceUsesWith(inst.Arg(0));
            return;
        }
        if (rhs.U32() == 0xFFFFFFFFU) {
            inst.SetArg(1, IR::Value{});
            inst.ReplaceOpcode(IR::Opcode::BitwiseNot32);
            return;
        }
    }
    if (inst.Arg(0).Resolve() == inst.Arg(1).Resolve()) {
        inst.ReplaceUsesWith(IR::Value{0U});
        return;
    }
    for (size_t i = 0; i < 2; ++i) {
        if (IR::Inst* const not_inst{inst.Arg(i).TryInstRecursive()};
            not_inst && not_inst->GetOpcode() == IR::Opcode::BitwiseNot32 &&
            not_inst->Arg(0).Resolve() == inst.Arg(1 - i).Resolve()) {
            inst.ReplaceUsesWith(IR::Value{0xFFFFFFFFU});
            return;
        }
    }
}

void FoldFPAdd32(IR::Block& block, IR::Inst& inst) {
    if (FoldWhenAllImmediates(inst, [](f32 a, f32 b) { return a + b; })) {
        return;
    }
    const IR::Value lhs_value{inst.Arg(0)};
    const IR::Value rhs_value{inst.Arg(1)};
    const auto check_neutral = [](const IR::Value& one_operand) {
        return one_operand.IsImmediate() && std::abs(one_operand.F32()) == 0.0f;
    };
    if (check_neutral(lhs_value)) {
        inst.ReplaceUsesWith(rhs_value);
        return;
    }
    if (check_neutral(rhs_value)) {
        inst.ReplaceUsesWith(lhs_value);
        return;
    }
    const auto add_ctrl{inst.Flags<IR::FpControl>()};
    if (!add_ctrl.no_contraction && !inst.HasAssociatedPseudoOperation()) {
        for (size_t i = 0; i < 2; ++i) {
            IR::Inst* const mul{inst.Arg(i).TryInstRecursive()};
            if (!mul || mul->GetOpcode() != IR::Opcode::FPMul32 || mul->HasAssociatedPseudoOperation() ||
                mul->Flags<IR::FpControl>().no_contraction) {
                continue;
            }
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            inst.ReplaceUsesWith(ir.FPFma(IR::F32{mul->Arg(0)}, IR::F32{mul->Arg(1)},
                                          IR::F32{inst.Arg(1 - i)}, add_ctrl));
            return;
        }
    }
}

void FoldFPFma32(IR::Inst& inst) {
    if (FoldWhenAllImmediates(inst, [](f32 a, f32 b, f32 c) { return std::fma(a, b, c); })) {
        return;
    }
    if (inst.HasAssociatedPseudoOperation()) {
        return;
    }
    const IR::Value a{inst.Arg(0)};
    const IR::Value b{inst.Arg(1)};
    const IR::Value c{inst.Arg(2)};
    if ((a.IsImmediate() && a.F32() == 0.0f) || (b.IsImmediate() && b.F32() == 0.0f)) {
        inst.ReplaceUsesWith(c);
        return;
    }
    if (c.IsImmediate() && c.F32() == 0.0f) {
        inst.SetArg(2, IR::Value{});
        inst.ReplaceOpcode(IR::Opcode::FPMul32);
        return;
    }
    if (a.IsImmediate() && a.F32() == 1.0f) {
        inst.SetArg(0, b);
        inst.SetArg(1, c);
        inst.SetArg(2, IR::Value{});
        inst.ReplaceOpcode(IR::Opcode::FPAdd32);
        return;
    }
    if (b.IsImmediate() && b.F32() == 1.0f) {
        inst.SetArg(1, c);
        inst.SetArg(2, IR::Value{});
        inst.ReplaceOpcode(IR::Opcode::FPAdd32);
        return;
    }
}

bool FoldDerivativeYFromCorrection(IR::Inst& inst) {
    const IR::Value lhs_value{inst.Arg(0)};
    const IR::Value rhs_value{inst.Arg(1)};
    IR::Inst* const lhs_op{lhs_value.InstRecursive()};
    IR::Inst* const rhs_op{rhs_value.InstRecursive()};
    if (lhs_op->GetOpcode() == IR::Opcode::YDirection) {
        if (rhs_op->GetOpcode() != IR::Opcode::DPdyFine) {
            return false;
        }
        inst.ReplaceUsesWith(rhs_value);
        return true;
    }
    if (rhs_op->GetOpcode() != IR::Opcode::YDirection) {
        return false;
    }
    if (lhs_op->GetOpcode() != IR::Opcode::DPdyFine) {
        return false;
    }
    inst.ReplaceUsesWith(lhs_value);
    return true;
}

[[nodiscard]] bool IsProvenNonNegative(IR::Value v, int depth = 0) {
    if (depth > 4) {
        return false;
    }
    v = v.Resolve();
    if (v.IsImmediate()) {
        const f32 f{v.F32()};
        return f >= 0.0f && !std::signbit(f);
    }
    const IR::Inst* const ins{v.TryInstRecursive()};
    if (!ins) {
        return false;
    }
    switch (ins->GetOpcode()) {
    case IR::Opcode::FPAbs32:
    case IR::Opcode::FPSaturate32:
        return true;
    case IR::Opcode::FPMax32:
        return IsProvenNonNegative(ins->Arg(0), depth + 1) ||
               IsProvenNonNegative(ins->Arg(1), depth + 1);
    case IR::Opcode::FPMin32:
        return IsProvenNonNegative(ins->Arg(0), depth + 1) &&
               IsProvenNonNegative(ins->Arg(1), depth + 1);
    case IR::Opcode::FPClamp32: {
        const IR::Value lo{ins->Arg(1).Resolve()};
        const IR::Value hi{ins->Arg(2).Resolve()};
        if (lo.IsImmediate() && hi.IsImmediate()) {
            const f32 lo_f{lo.F32()}, hi_f{hi.F32()};
            if (lo_f >= 0.0f && !std::signbit(lo_f) && hi_f >= lo_f) {
                return true;
            }
        }
        return IsProvenNonNegative(lo, depth + 1) && IsProvenNonNegative(hi, depth + 1);
    }
    case IR::Opcode::FPSqrt:
        return IsProvenNonNegative(ins->Arg(0), depth + 1);
    case IR::Opcode::FPMul32:
        return ins->Arg(0).Resolve() == ins->Arg(1).Resolve() ||
               (IsProvenNonNegative(ins->Arg(0), depth + 1) &&
                IsProvenNonNegative(ins->Arg(1), depth + 1));
    case IR::Opcode::SelectF32:
        return IsProvenNonNegative(ins->Arg(1), depth + 1) &&
               IsProvenNonNegative(ins->Arg(2), depth + 1);
    default:
        return false;
    }
}

void FoldFPExp2(IR::Block& block, IR::Inst& inst) {
    if (!Shader::W75PowFoldEnabled()) {
        return;
    }
    if (FoldWhenAllImmediates(inst, [](f32 a) { return std::exp2(a); })) {
        return;
    }
    if (inst.HasAssociatedPseudoOperation() || inst.Flags<IR::FpControl>().no_contraction) {
        return;
    }
    IR::Inst* const mul_inst{inst.Arg(0).TryInstRecursive()};
    if (!mul_inst || mul_inst->GetOpcode() != IR::Opcode::FPMul32 ||
        mul_inst->HasAssociatedPseudoOperation() ||
        mul_inst->Flags<IR::FpControl>().no_contraction) {
        return;
    }
    for (size_t i = 0; i < 2; ++i) {
        const IR::Value c_val{mul_inst->Arg(i).Resolve()};
        if (!c_val.IsImmediate()) {
            continue;
        }
        const f32 c{c_val.F32()};
        if (c != 0.5f && c != 2.0f && c != 4.0f) {
            continue;
        }
        IR::Inst* const log_inst{mul_inst->Arg(1 - i).TryInstRecursive()};
        if (!log_inst || log_inst->GetOpcode() != IR::Opcode::FPLog2 ||
            log_inst->HasAssociatedPseudoOperation() ||
            log_inst->Flags<IR::FpControl>().no_contraction) {
            continue;
        }
        const IR::Value x{log_inst->Arg(0)};
        if (!IsProvenNonNegative(x)) {
            continue;
        }
        IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
        if (c == 0.5f) {
            inst.ReplaceUsesWith(ir.FPSqrt(IR::F32{x}));
            return;
        }
        const auto ctrl{inst.Flags<IR::FpControl>()};
        if (c == 2.0f) {
            inst.ReplaceUsesWith(ir.FPMul(IR::F32{x}, IR::F32{x}, ctrl));
            return;
        }
        if (c == 4.0f) {
            const IR::F32 t{ir.FPMul(IR::F32{x}, IR::F32{x}, ctrl)};
            inst.ReplaceUsesWith(ir.FPMul(t, t, ctrl));
            return;
        }
    }
}

// W79 (MAIN-V4-1 / MAIN-V4-4): stages whose blocks are tracked in `in_block`.
bool IsW79SfuStage(Stage stage) noexcept {
    return stage == Stage::Fragment || stage == Stage::Compute || stage == Stage::Mesh ||
           stage == Stage::Task;
}

bool IsW79PlainFpInst(const IR::Inst* i) noexcept {
    return i && !i->HasAssociatedPseudoOperation() && !i->Flags<IR::FpControl>().no_contraction;
}

// Lower bound proof `v >= min_eps > 0` (upper bound 1e12 for immediates); see MAIN-V4-1.
bool IsProvenLowerBoundedPos(const IR::Value& raw, f32 min_eps, int depth = 0) {
    if (depth > 4) {
        return false;
    }
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        if (v.Type() != IR::Type::F32) {
            return false;
        }
        const f32 f{v.F32()};
        return std::isfinite(f) && f >= min_eps && f <= 1e12f;
    }
    const IR::Inst* const i{v.TryInstRecursive()};
    if (!i || i->HasAssociatedPseudoOperation()) {
        return false;
    }
    if (i->GetOpcode() == IR::Opcode::FPMax32) {
        for (size_t k = 0; k < 2; ++k) {
            const IR::Value c{i->Arg(k).Resolve()};
            if (c.IsImmediate() && c.Type() == IR::Type::F32 && std::isfinite(c.F32()) &&
                c.F32() >= min_eps && c.F32() <= 1e6f) {
                return true;
            }
        }
        return false;
    }
    if (i->GetOpcode() == IR::Opcode::FPMul32 && !i->Flags<IR::FpControl>().no_contraction) {
        const f32 sub_eps{std::sqrt(min_eps)};
        return IsProvenLowerBoundedPos(i->Arg(0), sub_eps, depth + 1) &&
               IsProvenLowerBoundedPos(i->Arg(1), sub_eps, depth + 1);
    }
    return false;
}

// Smith-Schlick G1_L * G1_V = Fma(1-k, NdotL, k) * Fma(1-k, NdotV, k), k = (r' * 0.5) * r',
// r' = Fma(roughness, 0.5, 0.5).
bool IsSmithSchlickVisDenom(const IR::Value& raw) {
    const IR::Inst* const mul{raw.Resolve().TryInstRecursive()};
    if (!mul || mul->GetOpcode() != IR::Opcode::FPMul32 || mul->HasAssociatedPseudoOperation()) {
        return false;
    }
    const IR::Inst* const g1{mul->Arg(0).Resolve().TryInstRecursive()};
    const IR::Inst* const g2{mul->Arg(1).Resolve().TryInstRecursive()};
    if (!g1 || !g2 || g1->GetOpcode() != IR::Opcode::FPFma32 ||
        g2->GetOpcode() != IR::Opcode::FPFma32) {
        return false;
    }
    const IR::Value k1{g1->Arg(2).Resolve()};
    const IR::Value k2{g2->Arg(2).Resolve()};
    if (k1.IsImmediate() || k1 != k2) {
        return false;
    }
    const auto is_imm_f32 = [](const IR::Value& v, f32 want) {
        return v.IsImmediate() && v.Type() == IR::Type::F32 && v.F32() == want;
    };
    const auto has_one_minus_k = [&](const IR::Inst* fma, const IR::Value& k) -> bool {
        for (size_t a = 0; a < 2; ++a) {
            const IR::Inst* const omk{fma->Arg(a).Resolve().TryInstRecursive()};
            if (!omk || omk->GetOpcode() != IR::Opcode::FPAdd32) {
                continue;
            }
            for (size_t b = 0; b < 2; ++b) {
                const IR::Value one{omk->Arg(b).Resolve()};
                const IR::Inst* const neg{omk->Arg(1 - b).Resolve().TryInstRecursive()};
                if (is_imm_f32(one, 1.0f) && neg && neg->GetOpcode() == IR::Opcode::FPNeg32 &&
                    neg->Arg(0).Resolve() == k) {
                    return true;
                }
            }
        }
        return false;
    };
    if (!has_one_minus_k(g1, k1) || !has_one_minus_k(g2, k1)) {
        return false;
    }
    const IR::Inst* const kmul{k1.TryInstRecursive()};
    if (!kmul || kmul->GetOpcode() != IR::Opcode::FPMul32) {
        return false;
    }
    for (size_t i = 0; i < 2; ++i) {
        const IR::Value rp{kmul->Arg(i).Resolve()};
        const IR::Inst* const half_rp{kmul->Arg(1 - i).Resolve().TryInstRecursive()};
        if (rp.IsImmediate() || !half_rp || half_rp->GetOpcode() != IR::Opcode::FPMul32) {
            continue;
        }
        const bool match_half{
            (half_rp->Arg(0).Resolve() == rp && is_imm_f32(half_rp->Arg(1).Resolve(), 0.5f)) ||
            (half_rp->Arg(1).Resolve() == rp && is_imm_f32(half_rp->Arg(0).Resolve(), 0.5f))};
        if (!match_half) {
            continue;
        }
        const IR::Inst* const rp_fma{rp.TryInstRecursive()};
        if (rp_fma && rp_fma->GetOpcode() == IR::Opcode::FPFma32 &&
            is_imm_f32(rp_fma->Arg(2).Resolve(), 0.5f)) {
            return true;
        }
    }
    return false;
}

// `v >= 0` (or NaN) proof for MAIN-V4-4.
bool W79IsProvenNonNeg(const IR::Value& raw, int depth = 0) {
    if (depth > 3) {
        return false;
    }
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        return v.Type() == IR::Type::F32 && v.F32() >= 0.0f;
    }
    const IR::Inst* const i{v.TryInstRecursive()};
    if (!i || i->HasAssociatedPseudoOperation()) {
        return false;
    }
    switch (i->GetOpcode()) {
    case IR::Opcode::FPAbs32:
        return true;
    case IR::Opcode::FPMul32:
        return i->Arg(0).Resolve() == i->Arg(1).Resolve();
    case IR::Opcode::FPFma32:
        return i->Arg(0).Resolve() == i->Arg(1).Resolve() &&
               W79IsProvenNonNeg(i->Arg(2), depth + 1);
    case IR::Opcode::FPAdd32:
        return W79IsProvenNonNeg(i->Arg(0), depth + 1) && W79IsProvenNonNeg(i->Arg(1), depth + 1);
    case IR::Opcode::FPMax32:
        for (size_t k = 0; k < 2; ++k) {
            const IR::Value c{i->Arg(k).Resolve()};
            if (c.IsImmediate() && c.Type() == IR::Type::F32 && c.F32() >= 0.0f) {
                return true;
            }
        }
        return false;
    default:
        return false;
    }
}

// Strict `v > 0` proof (never +-0 / negative, positive bound is a normal float so FTZ cannot
// flush it) for MAIN-V4-4. `finite` reports whether `v` is also proven finite.
bool W79IsProvenStrictlyPositive(const IR::Value& raw, bool& finite, int depth = 0) {
    finite = false;
    if (depth > 3) {
        return false;
    }
    const auto is_pos_normal = [](const IR::Value& c) {
        return c.IsImmediate() && c.Type() == IR::Type::F32 && std::isnormal(c.F32()) &&
               c.F32() > 0.0f;
    };
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        finite = true;
        return is_pos_normal(v);
    }
    const IR::Inst* const i{v.TryInstRecursive()};
    if (!i || i->HasAssociatedPseudoOperation()) {
        return false;
    }
    switch (i->GetOpcode()) {
    case IR::Opcode::FPMax32:
        for (size_t k = 0; k < 2; ++k) {
            if (is_pos_normal(i->Arg(k).Resolve())) {
                return true;
            }
        }
        return false;
    case IR::Opcode::FPClamp32: {
        const IR::Value lo{i->Arg(1).Resolve()};
        const IR::Value hi{i->Arg(2).Resolve()};
        if (is_pos_normal(lo) && hi.IsImmediate() && hi.Type() == IR::Type::F32 &&
            std::isfinite(hi.F32()) && hi.F32() >= lo.F32()) {
            finite = true;
            return true;
        }
        return false;
    }
    case IR::Opcode::FPAdd32:
        for (size_t k = 0; k < 2; ++k) {
            if (is_pos_normal(i->Arg(k).Resolve()) && W79IsProvenNonNeg(i->Arg(1 - k), depth + 1)) {
                return true;
            }
        }
        return false;
    case IR::Opcode::FPFma32:
        return i->Arg(0).Resolve() == i->Arg(1).Resolve() && is_pos_normal(i->Arg(2).Resolve());
    default:
        return false;
    }
}

void FoldFPRecip32(IR::Block& block, IR::Inst& inst, Stage stage,
                   std::unordered_set<const IR::Inst*>& in_block) {
    // MAIN-V4-4: rcp(Sqrt(x)) -> rsq(x) for proven strictly positive x.
    if (Shader::W79CseSfuOrderEnabled() && IsW79SfuStage(stage) && IsW79PlainFpInst(&inst)) {
        IR::Inst* const sq_inst{inst.Arg(0).Resolve().TryInstRecursive()};
        bool x_finite{false};
        if (sq_inst && sq_inst->GetOpcode() == IR::Opcode::FPSqrt && IsW79PlainFpInst(sq_inst) &&
            in_block.contains(sq_inst) &&
            W79IsProvenStrictlyPositive(sq_inst->Arg(0), x_finite)) {
            const IR::F32 x{sq_inst->Arg(0).Resolve()};
            if (sq_inst->UseCount() == 1) {
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                const IR::F32 inv{ir.FPRecipSqrt(x)};
                if (IR::Inst* const inv_i = inv.TryInstRecursive()) {
                    in_block.insert(inv_i);
                }
                inst.ReplaceUsesWith(inv);
                return;
            }
            // x * rsq(x) == Sqrt(x) needs 0 < x < inf; only rewrite when x is proven finite.
            if (x_finite) {
                IR::IREmitter ir_sq{block, IR::Block::InstructionList::s_iterator_to(*sq_inst)};
                const IR::F32 inv{ir_sq.FPRecipSqrt(x)};
                const IR::F32 mul{ir_sq.FPMul(x, inv, sq_inst->Flags<IR::FpControl>())};
                if (IR::Inst* const inv_i = inv.TryInstRecursive()) {
                    in_block.insert(inv_i);
                }
                if (IR::Inst* const mul_i = mul.TryInstRecursive()) {
                    in_block.insert(mul_i);
                }
                sq_inst->ReplaceUsesWith(mul);
                inst.ReplaceUsesWith(inv);
                return;
            }
        }
    }
    // MAIN-V4-1 (1D): rcp(a * rcp(b)) -> b * rcp(a) for b >= 1e-6 (breaks the serial SFU chain).
    if (Shader::W79GgxSfuEnabled() && IsW79SfuStage(stage) && IsW79PlainFpInst(&inst)) {
        IR::Inst* const mul{inst.Arg(0).Resolve().TryInstRecursive()};
        if (mul && mul->GetOpcode() == IR::Opcode::FPMul32 && IsW79PlainFpInst(mul) &&
            mul->UseCount() == 1 && in_block.contains(mul)) {
            for (size_t k = 0; k < 2; ++k) {
                IR::Inst* const rcp_b{mul->Arg(k).Resolve().TryInstRecursive()};
                const IR::Value a_val{mul->Arg(1 - k).Resolve()};
                if (!rcp_b || rcp_b->GetOpcode() != IR::Opcode::FPRecip32 ||
                    rcp_b->HasAssociatedPseudoOperation() || !in_block.contains(rcp_b) ||
                    a_val.IsImmediate() || !IsProvenLowerBoundedPos(rcp_b->Arg(0), 1e-6f)) {
                    continue;
                }
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                const IR::F32 rcp_a{ir.FPRecip(IR::F32{a_val})};
                const IR::F32 res{ir.FPMul(IR::F32{rcp_b->Arg(0).Resolve()}, rcp_a,
                                           mul->Flags<IR::FpControl>())};
                if (IR::Inst* const ri = rcp_a.TryInstRecursive()) {
                    in_block.insert(ri);
                }
                if (IR::Inst* const si = res.TryInstRecursive()) {
                    in_block.insert(si);
                }
                inst.ReplaceUsesWith(res);
                return;
            }
        }
    }
    const bool sfu_opt{(stage == Stage::Fragment && Shader::W72PbrSfuEnabled()) ||
                       ((stage == Stage::Compute || stage == Stage::Mesh ||
                         stage == Stage::Task) &&
                        Shader::W76CsSfuOptEnabled())};
    if (!sfu_opt || inst.HasAssociatedPseudoOperation()) {
        return;
    }
    IR::Inst* const max_inst{inst.Arg(0).TryInstRecursive()};
    if (!max_inst || max_inst->GetOpcode() != IR::Opcode::FPMax32 ||
        max_inst->HasAssociatedPseudoOperation() || !in_block.contains(max_inst)) {
        return;
    }
    for (size_t i = 0; i < 2; ++i) {
        const IR::Value eps_val{max_inst->Arg(i).Resolve()};
        if (!eps_val.IsImmediate()) {
            continue;
        }
        const f32 eps{eps_val.F32()};
        if (!std::isfinite(eps) || !(eps > 1e-18f && eps < 1e18f)) {
            continue;
        }
        IR::Inst* const sq_inst{max_inst->Arg(1 - i).TryInstRecursive()};
        if (!sq_inst || sq_inst->GetOpcode() != IR::Opcode::FPSqrt || sq_inst->UseCount() != 1 ||
            sq_inst->HasAssociatedPseudoOperation()) {
            continue;
        }
        const IR::Value x{sq_inst->Arg(0)};
        const f32 eps2{eps * eps};
        if (max_inst->UseCount() == 1) {
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            const IR::F32 m2{ir.FPMax(IR::F32{x}, ir.Imm32(eps2))};
            const IR::F32 inv{ir.FPRecipSqrt(m2)};
            if (IR::Inst* const m2_i = m2.TryInstRecursive()) {
                in_block.insert(m2_i);
            }
            if (IR::Inst* const inv_i = inv.TryInstRecursive()) {
                in_block.insert(inv_i);
            }
            inst.ReplaceUsesWith(inv);
        } else {
            IR::IREmitter ir_max{block, IR::Block::InstructionList::s_iterator_to(*max_inst)};
            const IR::F32 m2{ir_max.FPMax(IR::F32{x}, ir_max.Imm32(eps2))};
            const IR::F32 inv{ir_max.FPRecipSqrt(m2)};
            const IR::F32 mul{ir_max.FPMul(m2, inv)};
            if (IR::Inst* const m2_i = m2.TryInstRecursive()) {
                in_block.insert(m2_i);
            }
            if (IR::Inst* const inv_i = inv.TryInstRecursive()) {
                in_block.insert(inv_i);
            }
            if (IR::Inst* const mul_i = mul.TryInstRecursive()) {
                in_block.insert(mul_i);
            }
            max_inst->ReplaceUsesWith(mul);
            inst.ReplaceUsesWith(inv);
        }
        return;
    }
}

// MAIN-V4-1 (1C): c2 * (... (c1 * r) ...) -> (... r ...) * (c1 * c2) through a chain of 2..4
// single-use, in-block, contractable FPMul32s. The adjacent case (c2 * (c1 * r)) is left to the
// existing W78 fold. Returns true when `inst` was replaced.
bool W79CollectNonAdjacentConst(IR::Block& block, IR::Inst& inst,
                                std::unordered_set<const IR::Inst*>& in_block) {
    const auto in_range = [](const IR::Value& v) {
        if (!v.IsImmediate() || v.Type() != IR::Type::F32) {
            return false;
        }
        const f32 a{std::fabs(v.F32())};
        return std::isfinite(a) && a >= 1e-4f && a <= 1e4f;
    };
    const IR::Value l{inst.Arg(0).Resolve()};
    const IR::Value r{inst.Arg(1).Resolve()};
    if (l.IsImmediate() == r.IsImmediate()) {
        return false;
    }
    const IR::Value c2_val{l.IsImmediate() ? l : r};
    if (!in_range(c2_val)) {
        return false;
    }
    IR::Inst* const top{(l.IsImmediate() ? r : l).TryInstRecursive()};
    struct Step {
        IR::Inst* node;
        size_t arg;
    };
    std::array<Step, 4> path{};
    IR::Inst* found{nullptr};
    size_t found_imm{0};
    size_t found_depth{0};
    const auto chain_ok = [&](const IR::Inst* n) {
        return n && n->GetOpcode() == IR::Opcode::FPMul32 && n->UseCount() == 1 &&
               IsW79PlainFpInst(n) && in_block.contains(n);
    };
    // Depth-first search; depth 1 is `top`.
    const auto search = [&](auto& self, IR::Inst* node, size_t depth) -> bool {
        if (!chain_ok(node)) {
            return false;
        }
        const IR::Value a0{node->Arg(0).Resolve()};
        const IR::Value a1{node->Arg(1).Resolve()};
        if (a0.IsImmediate() || a1.IsImmediate()) {
            if (depth < 2 || a0.IsImmediate() == a1.IsImmediate()) {
                return false;
            }
            const size_t imm_idx{a0.IsImmediate() ? 0U : 1U};
            if (!in_range(imm_idx == 0 ? a0 : a1)) {
                return false;
            }
            found = node;
            found_imm = imm_idx;
            found_depth = depth;
            return true;
        }
        if (depth >= 4) {
            return false;
        }
        for (size_t k = 0; k < 2; ++k) {
            if (self(self, node->Arg(k).Resolve().TryInstRecursive(), depth + 1)) {
                path[depth - 1] = Step{node, k};
                return true;
            }
        }
        return false;
    };
    if (!top || !search(search, top, 1) || !found || found_depth < 2) {
        return false;
    }
    const f32 c1{found->Arg(found_imm).Resolve().F32()};
    const f32 c12{c1 * c2_val.F32()};
    if (!std::isnormal(c12)) {
        return false;
    }
    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
    const auto track = [&](const IR::Value& v) {
        if (IR::Inst* const ni = v.TryInstRecursive()) {
            in_block.insert(ni);
        }
    };
    IR::F32 cur{found->Arg(1 - found_imm).Resolve()};
    for (size_t d = found_depth - 1; d >= 1; --d) {
        const Step& s{path[d - 1]};
        const IR::F32 other{s.node->Arg(1 - s.arg).Resolve()};
        const auto ctrl{s.node->Flags<IR::FpControl>()};
        cur = IR::F32{s.arg == 0 ? ir.FPMul(cur, other, ctrl) : ir.FPMul(other, cur, ctrl)};
        track(cur);
    }
    if (c12 == 1.0f) {
        inst.ReplaceUsesWith(cur);
        return true;
    }
    if (c12 == -1.0f) {
        const IR::F32 neg{ir.FPNeg(cur)};
        track(neg);
        inst.ReplaceUsesWith(neg);
        return true;
    }
    const IR::F32 res{ir.FPMul(cur, ir.Imm32(c12), inst.Flags<IR::FpControl>())};
    track(res);
    inst.ReplaceUsesWith(res);
    return true;
}

// MAIN-V4-1 (1A): ((a * rcp(d))^2 * c1) * [FMax(0, )](c2 * rcp(g))
//              -> [FMax(0, )](((a * a) * (c1 * c2)) * rcp((d * d) * g)).
// Returns true when `inst` was replaced.
bool W79FuseGgxSfu(IR::Block& block, IR::Inst& inst,
                   std::unordered_set<const IR::Inst*>& in_block) {
    const auto is_local_rcp = [&](const IR::Inst* op) -> bool {
        return op && op->GetOpcode() == IR::Opcode::FPRecip32 && op->UseCount() == 1 &&
               !op->HasAssociatedPseudoOperation() && in_block.contains(op);
    };
    const auto is_local_mul = [&](const IR::Inst* op) -> bool {
        return op && op->GetOpcode() == IR::Opcode::FPMul32 && op->UseCount() == 1 &&
               IsW79PlainFpInst(op) && in_block.contains(op);
    };
    const auto pos_imm = [](const IR::Value& v) {
        return v.IsImmediate() && v.Type() == IR::Type::F32 && std::isfinite(v.F32()) &&
               v.F32() > 0.0f;
    };
    // D = ((a * rcp(d)) * (a * rcp(d))) [* c1]
    const auto match_d = [&](const IR::Value& raw, IR::Value& out_a, IR::Value& out_d, f32& out_c1,
                             const IR::Inst*& out_rcp) -> bool {
        IR::Inst* cur{raw.Resolve().TryInstRecursive()};
        if (!is_local_mul(cur)) {
            return false;
        }
        out_c1 = 1.0f;
        for (size_t k = 0; k < 2; ++k) {
            const IR::Value cv{cur->Arg(k).Resolve()};
            if (pos_imm(cv)) {
                out_c1 = cv.F32();
                cur = cur->Arg(1 - k).Resolve().TryInstRecursive();
                if (!is_local_mul(cur)) {
                    return false;
                }
                break;
            }
        }
        const IR::Value u0{cur->Arg(0).Resolve()};
        const IR::Value u1{cur->Arg(1).Resolve()};
        if (u0.IsImmediate() || u0 != u1) {
            return false;
        }
        IR::Inst* const u_inst{u0.TryInstRecursive()};
        if (!u_inst || u_inst->UseCount() != 2 || u_inst->HasAssociatedPseudoOperation() ||
            !in_block.contains(u_inst)) {
            return false;
        }
        if (u_inst->GetOpcode() == IR::Opcode::FPRecip32) {
            out_a = IR::Value{1.0f};
            out_d = u_inst->Arg(0).Resolve();
            out_rcp = u_inst;
            return true;
        }
        if (u_inst->GetOpcode() != IR::Opcode::FPMul32 ||
            u_inst->Flags<IR::FpControl>().no_contraction) {
            return false;
        }
        for (size_t k = 0; k < 2; ++k) {
            IR::Inst* const rcp{u_inst->Arg(k).Resolve().TryInstRecursive()};
            if (is_local_rcp(rcp)) {
                out_a = u_inst->Arg(1 - k).Resolve();
                out_d = rcp->Arg(0).Resolve();
                out_rcp = rcp;
                return true;
            }
        }
        return false;
    };
    // G = [FMax(+0, )] ([c2 *] rcp(g))
    const auto match_g = [&](const IR::Value& raw, IR::Value& out_g, f32& out_c2, bool& out_fmax0,
                             const IR::Inst*& out_rcp) -> bool {
        out_fmax0 = false;
        out_c2 = 1.0f;
        IR::Inst* cur{raw.Resolve().TryInstRecursive()};
        if (!cur || cur->UseCount() != 1 || cur->HasAssociatedPseudoOperation() ||
            !in_block.contains(cur)) {
            return false;
        }
        if (cur->GetOpcode() == IR::Opcode::FPMax32) {
            bool matched_zero{false};
            for (size_t k = 0; k < 2; ++k) {
                const IR::Value zv{cur->Arg(k).Resolve()};
                if (zv.IsImmediate() && zv.Type() == IR::Type::F32 && zv.F32() == 0.0f &&
                    !std::signbit(zv.F32())) {
                    out_fmax0 = true;
                    cur = cur->Arg(1 - k).Resolve().TryInstRecursive();
                    matched_zero = true;
                    break;
                }
            }
            if (!matched_zero || !cur || cur->UseCount() != 1 ||
                cur->HasAssociatedPseudoOperation() || !in_block.contains(cur)) {
                return false;
            }
        }
        if (is_local_rcp(cur)) {
            out_g = cur->Arg(0).Resolve();
            out_rcp = cur;
            return true;
        }
        if (!is_local_mul(cur)) {
            return false;
        }
        for (size_t k = 0; k < 2; ++k) {
            const IR::Value cv{cur->Arg(k).Resolve()};
            IR::Inst* const rcp{cur->Arg(1 - k).Resolve().TryInstRecursive()};
            if (pos_imm(cv) && is_local_rcp(rcp)) {
                out_c2 = cv.F32();
                out_g = rcp->Arg(0).Resolve();
                out_rcp = rcp;
                return true;
            }
        }
        return false;
    };
    for (size_t side = 0; side < 2; ++side) {
        IR::Value a_val, d_val, g_val;
        f32 c1{1.0f};
        f32 c2{1.0f};
        bool has_fmax0{false};
        const IR::Inst* rcp_d{nullptr};
        const IR::Inst* rcp_g{nullptr};
        if (!match_d(inst.Arg(side), a_val, d_val, c1, rcp_d) ||
            !match_g(inst.Arg(1 - side), g_val, c2, has_fmax0, rcp_g) || rcp_d == rcp_g) {
            continue;
        }
        const f32 c12{c1 * c2};
        if (!std::isnormal(c12) || c12 <= 0.0f) {
            continue;
        }
        if (!IsProvenLowerBoundedPos(d_val, 1e-6f)) {
            continue;
        }
        if (!IsSmithSchlickVisDenom(g_val) && !IsProvenLowerBoundedPos(g_val, 1e-12f)) {
            continue;
        }
        bool a_ok{false};
        if (a_val.IsImmediate()) {
            a_ok = a_val.Type() == IR::Type::F32 && std::isfinite(a_val.F32()) &&
                   std::fabs(a_val.F32()) <= 1e6f;
        } else {
            for (const IR::Inst* const cand : in_block) {
                if (cand->GetOpcode() == IR::Opcode::FPMul32 && cand->UseCount() > 0 &&
                    cand->Arg(0).Resolve() == a_val && cand->Arg(1).Resolve() == a_val) {
                    a_ok = true;
                    break;
                }
            }
        }
        if (!a_ok) {
            continue;
        }
        IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
        const auto ctrl{inst.Flags<IR::FpControl>()};
        const auto track = [&](const IR::Value& v) {
            if (IR::Inst* const ni = v.TryInstRecursive()) {
                in_block.insert(ni);
            }
        };
        IR::F32 num{};
        if (a_val.IsImmediate()) {
            const f32 a2{a_val.F32() * a_val.F32()};
            num = ir.Imm32(c12 == 1.0f ? a2 : a2 * c12);
        } else {
            const IR::F32 a2{ir.FPMul(IR::F32{a_val}, IR::F32{a_val}, ctrl)};
            track(a2);
            num = c12 == 1.0f ? a2 : IR::F32{ir.FPMul(a2, ir.Imm32(c12), ctrl)};
            track(num);
        }
        const IR::F32 d2{ir.FPMul(IR::F32{d_val}, IR::F32{d_val}, ctrl)};
        const IR::F32 denom{ir.FPMul(d2, IR::F32{g_val}, ctrl)};
        const IR::F32 inv{ir.FPRecip(denom)};
        const IR::F32 prod{ir.FPMul(num, inv, ctrl)};
        track(d2);
        track(denom);
        track(inv);
        track(prod);
        IR::F32 res{prod};
        if (has_fmax0) {
            res = IR::F32{ir.FPMax(ir.Imm32(0.0f), prod)};
            track(res);
        }
        inst.ReplaceUsesWith(res);
        return true;
    }
    return false;
}

void FoldFPMul32(IR::Block& block, IR::Inst& inst, Stage stage,
                 std::unordered_set<const IR::Inst*>& in_block) {
    if (FoldWhenAllImmediates(inst, [](f32 a, f32 b) { return a * b; })) {
        return;
    }
    // Fold interpolation operations
    const IR::Value lhs_value{inst.Arg(0)};
    const IR::Value rhs_value{inst.Arg(1)};
    if (!inst.HasAssociatedPseudoOperation()) {
        for (size_t i = 0; i < 2; ++i) {
            const IR::Value f{inst.Arg(i)};
            if (!f.IsImmediate()) {
                continue;
            }
            if (f.F32() == 1.0f) {
                inst.ReplaceUsesWith(inst.Arg(1 - i));
                return;
            }
            if (f.F32() == -1.0f) {
                const IR::Value other{inst.Arg(1 - i)};
                inst.SetArg(0, other);
                inst.SetArg(1, IR::Value{});
                inst.ReplaceOpcode(IR::Opcode::FPNeg32);
                return;
            }
        }
    }
    const IR::Value lhs_res{lhs_value.Resolve()};
    const IR::Value rhs_res{rhs_value.Resolve()};
    if (Shader::W79GgxSfuEnabled() && IsW79SfuStage(stage) && IsW79PlainFpInst(&inst) &&
        W79CollectNonAdjacentConst(block, inst, in_block)) {
        return;
    }
    if (Shader::W82SfuBarrierOptEnabled() && !inst.HasAssociatedPseudoOperation() &&
        !inst.Flags<IR::FpControl>().no_contraction) {
        // IR3-W82-6: FPMul32(FPSqrt(d), FPMul32(v, FPRecipSqrt32(d))) -> v (when d > 0) or Select(d > 0, v, 0)
        for (size_t i = 0; i < 2; ++i) {
            const IR::Inst* const sq{inst.Arg(i).Resolve().TryInstRecursive()};
            const IR::Inst* const inner_mul{inst.Arg(1U - i).Resolve().TryInstRecursive()};
            if (!sq || sq->GetOpcode() != IR::Opcode::FPSqrt || sq->HasAssociatedPseudoOperation() ||
                !inner_mul || inner_mul->GetOpcode() != IR::Opcode::FPMul32 ||
                inner_mul->HasAssociatedPseudoOperation() ||
                inner_mul->Flags<IR::FpControl>().no_contraction) {
                continue;
            }
            const IR::Value d_val{sq->Arg(0).Resolve()};
            for (size_t j = 0; j < 2; ++j) {
                const IR::Inst* const rsq{inner_mul->Arg(j).Resolve().TryInstRecursive()};
                if (!rsq || rsq->GetOpcode() != IR::Opcode::FPRecipSqrt32 ||
                    rsq->HasAssociatedPseudoOperation() || rsq->Arg(0).Resolve() != d_val) {
                    continue;
                }
                const IR::Value v_val{inner_mul->Arg(1U - j).Resolve()};
                bool d_finite{false};
                if (W79IsProvenStrictlyPositive(d_val, d_finite)) {
                    inst.ReplaceUsesWith(v_val);
                } else {
                    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                    const IR::U1 gt0{ir.FPGreaterThan(IR::F32{d_val}, ir.Imm32(0.0f), {}, true)};
                    inst.ReplaceUsesWith(ir.Select(gt0, IR::F32{v_val}, ir.Imm32(0.0f)));
                }
                Shader::GetW82Ir3Stats().sfu_folds.fetch_add(1, std::memory_order_relaxed);
                return;
            }
        }
    }
    if (lhs_value.IsImmediate() || rhs_value.IsImmediate() ||
        (Shader::W78ComputeMeshOptEnabled() &&
         (lhs_res.IsImmediate() || rhs_res.IsImmediate()))) {
        if (Shader::W78ComputeMeshOptEnabled() && stage != Stage::VertexA &&
            stage != Stage::VertexB && !inst.HasAssociatedPseudoOperation() &&
            !inst.Flags<IR::FpControl>().no_contraction &&
            (lhs_res.IsImmediate() != rhs_res.IsImmediate())) {
            const IR::Value out_imm{lhs_res.IsImmediate() ? lhs_res : rhs_res};
            const IR::Value out_var{lhs_res.IsImmediate() ? rhs_res : lhs_res};
            IR::Inst* const inner{out_var.TryInstRecursive()};
            if (out_imm.Type() == IR::Type::F32 && inner &&
                inner->GetOpcode() == IR::Opcode::FPMul32 &&
                !inner->HasAssociatedPseudoOperation() &&
                !inner->Flags<IR::FpControl>().no_contraction) {
                const IR::Value in0{inner->Arg(0).Resolve()};
                const IR::Value in1{inner->Arg(1).Resolve()};
                if (in0.IsImmediate() != in1.IsImmediate()) {
                    const IR::Value in_imm{in0.IsImmediate() ? in0 : in1};
                    const IR::Value x{in0.IsImmediate() ? in1 : in0};
                    if (in_imm.Type() == IR::Type::F32) {
                        const f32 c1{in_imm.F32()};
                        const f32 c2{out_imm.F32()};
                        const f32 ac1{std::fabs(c1)};
                        const f32 ac2{std::fabs(c2)};
                        const f32 prod{c1 * c2};
                        const f32 aprod{std::fabs(prod)};
                        if (std::isfinite(c1) && std::isfinite(c2) && std::isfinite(prod) &&
                            ac1 >= 1.0e-6f && ac1 <= 1.0e6f && ac2 >= 1.0e-6f && ac2 <= 1.0e6f &&
                            aprod >= 1.0e-6f && aprod <= 1.0e6f) {
                            if (prod == 1.0f) {
                                inst.ReplaceUsesWith(x);
                                return;
                            }
                            if (inner->UseCount() == 1U) {
                                if (prod == -1.0f) {
                                    inst.SetArg(0, x);
                                    inst.SetArg(1, IR::Value{});
                                    inst.ReplaceOpcode(IR::Opcode::FPNeg32);
                                    return;
                                }
                                IR::IREmitter ir{
                                    block, IR::Block::InstructionList::s_iterator_to(inst)};
                                const IR::F32 folded{ir.FPMul(IR::F32{x}, ir.Imm32(prod),
                                                              inst.Flags<IR::FpControl>())};
                                if (IR::Inst* const fi = folded.TryInstRecursive()) {
                                    in_block.insert(fi);
                                }
                                inst.ReplaceUsesWith(folded);
                                return;
                            }
                        }
                    }
                }
            }
        }
        return;
    }
    if (FoldDerivativeYFromCorrection(inst)) {
        return;
    }
    IR::Inst* const lhs_op{lhs_value.TryInstRecursive()};
    IR::Inst* const rhs_op{rhs_value.TryInstRecursive()};
    if (!lhs_op || !rhs_op) {
        return;
    }
    const bool sfu_opt{(stage == Stage::Fragment && Shader::W72PbrSfuEnabled()) ||
                       ((stage == Stage::Compute || stage == Stage::Mesh ||
                         stage == Stage::Task) &&
                        Shader::W76CsSfuOptEnabled())};
    if (sfu_opt && !inst.HasAssociatedPseudoOperation()) {
        const auto is_local_rcp = [&](const IR::Inst* op) -> bool {
            return op && op->GetOpcode() == IR::Opcode::FPRecip32 && op->UseCount() == 1 &&
                   !op->HasAssociatedPseudoOperation() && in_block.contains(op);
        };
        // PBR-2A: rcp(a) * rcp(b) -> rcp(a * b)
        if (is_local_rcp(lhs_op) && is_local_rcp(rhs_op)) {
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            const IR::F32 prod{ir.FPMul(IR::F32{lhs_op->Arg(0)}, IR::F32{rhs_op->Arg(0)},
                                        inst.Flags<IR::FpControl>())};
            const IR::F32 rcp{ir.FPRecip(prod)};
            if (IR::Inst* const prod_i = prod.TryInstRecursive()) {
                in_block.insert(prod_i);
            }
            if (IR::Inst* const rcp_i = rcp.TryInstRecursive()) {
                in_block.insert(rcp_i);
            }
            inst.ReplaceUsesWith(rcp);
            return;
        }
        // PBR-2A chained: (rcp(a) * c) * rcp(b) -> c * rcp(a * b)
        for (size_t i = 0; i < 2; ++i) {
            IR::Inst* const mul_ac{inst.Arg(i).TryInstRecursive()};
            IR::Inst* const rcp_b{inst.Arg(1 - i).TryInstRecursive()};
            if (!mul_ac || mul_ac->GetOpcode() != IR::Opcode::FPMul32 ||
                mul_ac->UseCount() != 1 || mul_ac->HasAssociatedPseudoOperation() ||
                !in_block.contains(mul_ac) || !is_local_rcp(rcp_b)) {
                continue;
            }
            for (size_t j = 0; j < 2; ++j) {
                IR::Inst* const rcp_a{mul_ac->Arg(j).TryInstRecursive()};
                if (!is_local_rcp(rcp_a) || rcp_a == rcp_b) {
                    continue;
                }
                const IR::Value c{mul_ac->Arg(1 - j)};
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                const IR::F32 prod{ir.FPMul(IR::F32{rcp_a->Arg(0)}, IR::F32{rcp_b->Arg(0)},
                                            mul_ac->Flags<IR::FpControl>())};
                const IR::F32 rcp{ir.FPRecip(prod)};
                const IR::F32 res{ir.FPMul(IR::F32{c}, rcp, inst.Flags<IR::FpControl>())};
                if (IR::Inst* const prod_i = prod.TryInstRecursive()) {
                    in_block.insert(prod_i);
                }
                if (IR::Inst* const rcp_i = rcp.TryInstRecursive()) {
                    in_block.insert(rcp_i);
                }
                if (IR::Inst* const res_i = res.TryInstRecursive()) {
                    in_block.insert(res_i);
                }
                inst.ReplaceUsesWith(res);
                return;
            }
        }
        // PBR-2C: sqrt(d2) * (v * rsq(d2)) -> v
        for (size_t i = 0; i < 2; ++i) {
            IR::Inst* const sq{inst.Arg(i).TryInstRecursive()};
            IR::Inst* const mul{inst.Arg(1 - i).TryInstRecursive()};
            if (!sq || sq->GetOpcode() != IR::Opcode::FPSqrt ||
                sq->HasAssociatedPseudoOperation() || !mul ||
                mul->GetOpcode() != IR::Opcode::FPMul32 || mul->HasAssociatedPseudoOperation()) {
                continue;
            }
            const IR::Value d2{sq->Arg(0).Resolve()};
            for (size_t j = 0; j < 2; ++j) {
                IR::Inst* const rsq{mul->Arg(j).TryInstRecursive()};
                if (rsq && rsq->GetOpcode() == IR::Opcode::FPRecipSqrt32 &&
                    !rsq->HasAssociatedPseudoOperation() && rsq->Arg(0).Resolve() == d2) {
                    inst.ReplaceUsesWith(mul->Arg(1 - j));
                    return;
                }
            }
        }
    }
    if (Shader::W79GgxSfuEnabled() && IsW79SfuStage(stage) && IsW79PlainFpInst(&inst)) {
        // MAIN-V4-1 (1A): GGX D * G two-reciprocal fusion.
        if (W79FuseGgxSfu(block, inst, in_block)) {
            return;
        }
        // MAIN-V4-1 (1B): commutative (attr * w) * rcp(w) -> attr for gl_FragCoord.w, all four
        // operand orders. Falls through to the original rule below when nothing matches.
        if (stage == Stage::Fragment) {
            for (size_t i = 0; i < 2; ++i) {
                IR::Inst* const mul{inst.Arg(i).Resolve().TryInstRecursive()};
                IR::Inst* const rcp{inst.Arg(1 - i).Resolve().TryInstRecursive()};
                if (!mul || mul->GetOpcode() != IR::Opcode::FPMul32 || !IsW79PlainFpInst(mul) ||
                    !rcp || rcp->GetOpcode() != IR::Opcode::FPRecip32 ||
                    rcp->HasAssociatedPseudoOperation()) {
                    continue;
                }
                IR::Inst* const attr_a{rcp->Arg(0).Resolve().TryInstRecursive()};
                if (!attr_a || attr_a->GetOpcode() != IR::Opcode::GetAttribute ||
                    attr_a->Arg(0).Attribute() != IR::Attribute::PositionW) {
                    continue;
                }
                for (size_t j = 0; j < 2; ++j) {
                    IR::Inst* const attr_b{mul->Arg(j).Resolve().TryInstRecursive()};
                    if (attr_b && attr_b->GetOpcode() == IR::Opcode::GetAttribute &&
                        attr_b->Arg(0).Attribute() == IR::Attribute::PositionW &&
                        attr_a->Arg(1).Resolve() == attr_b->Arg(1).Resolve()) {
                        inst.ReplaceUsesWith(mul->Arg(1 - j));
                        return;
                    }
                }
            }
        }
    }
    if (lhs_op->GetOpcode() != IR::Opcode::FPMul32 ||
        rhs_op->GetOpcode() != IR::Opcode::FPRecip32) {
        return;
    }
    const IR::Value recip_source{rhs_op->Arg(0)};
    const IR::Value lhs_mul_source{lhs_op->Arg(1).Resolve()};
    if (recip_source.IsImmediate() || lhs_mul_source.IsImmediate()) {
        return;
    }
    IR::Inst* const attr_a{recip_source.InstRecursive()};
    IR::Inst* const attr_b{lhs_mul_source.InstRecursive()};
    if (attr_a->GetOpcode() != IR::Opcode::GetAttribute ||
        attr_b->GetOpcode() != IR::Opcode::GetAttribute) {
        return;
    }
    if (attr_a->Arg(0).Attribute() == attr_b->Arg(0).Attribute()) {
        inst.ReplaceUsesWith(lhs_op->Arg(0));
    }
}

void FoldLogicalAnd(IR::Inst& inst) {
    if (!FoldCommutative<bool>(inst, [](bool a, bool b) { return a && b; })) {
        return;
    }
    const IR::Value rhs{inst.Arg(1)};
    if (rhs.IsImmediate()) {
        if (rhs.U1()) {
            inst.ReplaceUsesWith(inst.Arg(0));
        } else {
            inst.ReplaceUsesWith(IR::Value{false});
        }
    }
}

void FoldLogicalOr(IR::Inst& inst) {
    if (!FoldCommutative<bool>(inst, [](bool a, bool b) { return a || b; })) {
        return;
    }
    const IR::Value rhs{inst.Arg(1)};
    if (rhs.IsImmediate()) {
        if (rhs.U1()) {
            inst.ReplaceUsesWith(IR::Value{true});
        } else {
            inst.ReplaceUsesWith(inst.Arg(0));
        }
    }
}

void FoldLogicalNot(IR::Inst& inst) {
    const IR::U1 value{inst.Arg(0)};
    if (value.IsImmediate()) {
        inst.ReplaceUsesWith(IR::Value{!value.U1()});
        return;
    }
    IR::Inst* const arg{value.InstRecursive()};
    if (arg->GetOpcode() == IR::Opcode::LogicalNot) {
        inst.ReplaceUsesWith(arg->Arg(0));
    }
}

template <IR::Opcode op, typename Dest, typename Source>
void FoldBitCast(IR::Block& block, IR::Inst& inst, IR::Opcode reverse, Stage stage) {
    const IR::Value value{inst.Arg(0)};
    if (value.IsImmediate()) {
        inst.ReplaceUsesWith(IR::Value{std::bit_cast<Dest>(Arg<Source>(value))});
        return;
    }
    IR::Inst* const arg_inst{value.InstRecursive()};
    if (arg_inst->GetOpcode() == reverse) {
        inst.ReplaceUsesWith(arg_inst->Arg(0));
        return;
    }
    if constexpr (op == IR::Opcode::BitCastF32U32) {
        if (Shader::W82SfuBarrierOptEnabled() && !inst.HasAssociatedPseudoOperation() &&
            arg_inst->GetOpcode() == IR::Opcode::BitwiseXor32 &&
            !arg_inst->HasAssociatedPseudoOperation()) {
            // IR3-W82-6: BitCastF32U32(BitwiseXor32(BitwiseAnd32(BitCastU32F32(x), 0x7FFFFFFF), 0x80000000)) -> FPNeg32(FPAbs32(x))
            for (size_t xi = 0; xi < 2; ++xi) {
                const IR::Value sign_v{arg_inst->Arg(xi).Resolve()};
                if (!sign_v.IsImmediate() || sign_v.Type() != IR::Type::U32 ||
                    sign_v.U32() != 0x80000000U) {
                    continue;
                }
                const IR::Inst* const and_inst{arg_inst->Arg(1U - xi).Resolve().TryInstRecursive()};
                if (!and_inst || and_inst->GetOpcode() != IR::Opcode::BitwiseAnd32 ||
                    and_inst->HasAssociatedPseudoOperation()) {
                    continue;
                }
                for (size_t ai = 0; ai < 2; ++ai) {
                    const IR::Value mask_v{and_inst->Arg(ai).Resolve()};
                    if (!mask_v.IsImmediate() || mask_v.Type() != IR::Type::U32 ||
                        mask_v.U32() != 0x7FFFFFFFU) {
                        continue;
                    }
                    const IR::Inst* const bc_u32{
                        and_inst->Arg(1U - ai).Resolve().TryInstRecursive()};
                    if (!bc_u32 || bc_u32->GetOpcode() != IR::Opcode::BitCastU32F32 ||
                        bc_u32->HasAssociatedPseudoOperation()) {
                        continue;
                    }
                    const IR::Value x_val{bc_u32->Arg(0).Resolve()};
                    const IR::Inst* const x_inst{x_val.TryInstRecursive()};
                    if (x_inst && (x_inst->GetOpcode() == IR::Opcode::GetCbufF32 ||
                                   x_inst->GetOpcode() == IR::Opcode::GetCbufU32 ||
                                   x_inst->GetOpcode() == IR::Opcode::GetCbufU32x2 ||
                                   x_inst->GetOpcode() == IR::Opcode::GetCbufU32x4)) {
                        continue;
                    }
                    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                    inst.ReplaceUsesWith(ir.FPNeg(ir.FPAbs(IR::F32{x_val})));
                    Shader::GetW82Ir3Stats().sfu_folds.fetch_add(1, std::memory_order_relaxed);
                    return;
                }
            }
        }
        const bool w98_fp_unwrap{Shader::W98FpSignSelectUnwrapEnabled()};
        const bool select_f32_opt{(stage == Stage::Fragment && Shader::W72SelectF32Enabled()) ||
                                  ((stage == Stage::Compute || stage == Stage::Mesh ||
                                    stage == Stage::Task) &&
                                   Shader::W76CsSfuOptEnabled()) ||
                                  w98_fp_unwrap};
        if (select_f32_opt &&
            !inst.HasAssociatedPseudoOperation() &&
            arg_inst->GetOpcode() == IR::Opcode::SelectU32 &&
            (arg_inst->UseCount() == 1 || (w98_fp_unwrap && arg_inst->UseCount() <= 4)) &&
            !arg_inst->HasAssociatedPseudoOperation()) {
            const auto extract_f32 = [](const IR::Value& v) -> std::optional<IR::Value> {
                const IR::Value r{v.Resolve()};
                if (r.IsImmediate()) {
                    const u32 bits{r.U32()};
                    if ((bits & 0x7F800000U) == 0x7F800000U && (bits & 0x007FFFFFU) != 0U) {
                        return std::nullopt; // Never touch NaN bit payloads
                    }
                    return IR::Value{std::bit_cast<f32>(bits)};
                }
                if (IR::Inst* const src = r.TryInstRecursive();
                    src && src->GetOpcode() == IR::Opcode::BitCastU32F32) {
                    return src->Arg(0);
                }
                return std::nullopt;
            };
            const auto is_wrappable_fp_u32 = [](const IR::Value& v) -> bool {
                const IR::Value r{v.Resolve()};
                if (r.IsImmediate()) {
                    return false;
                }
                const IR::Inst* const src = r.TryInstRecursive();
                if (!src) {
                    return false;
                }
                switch (src->GetOpcode()) {
                case IR::Opcode::SelectU32:
                case IR::Opcode::Phi:
                case IR::Opcode::GetCbufU32:
                    return true;
                case IR::Opcode::BitwiseXor32:
                    return (src->Arg(0).Resolve().IsImmediate() &&
                            src->Arg(0).Resolve().Type() == IR::Type::U32 &&
                            src->Arg(0).Resolve().U32() == 0x80000000U) ||
                           (src->Arg(1).Resolve().IsImmediate() &&
                            src->Arg(1).Resolve().Type() == IR::Type::U32 &&
                            src->Arg(1).Resolve().U32() == 0x80000000U);
                case IR::Opcode::BitwiseAnd32:
                    return (src->Arg(0).Resolve().IsImmediate() &&
                            src->Arg(0).Resolve().Type() == IR::Type::U32 &&
                            src->Arg(0).Resolve().U32() == 0x7FFFFFFFU) ||
                           (src->Arg(1).Resolve().IsImmediate() &&
                            src->Arg(1).Resolve().Type() == IR::Type::U32 &&
                            src->Arg(1).Resolve().U32() == 0x7FFFFFFFU);
                default:
                    return false;
                }
            };
            auto fa{extract_f32(arg_inst->Arg(1))};
            auto fb{extract_f32(arg_inst->Arg(2))};
            if (w98_fp_unwrap && (!fa || !fb)) {
                const bool a_wrap{!fa && is_wrappable_fp_u32(arg_inst->Arg(1))};
                const bool b_wrap{!fb && is_wrappable_fp_u32(arg_inst->Arg(2))};
                if ((fa && b_wrap) || (fb && a_wrap) || (a_wrap && b_wrap)) {
                    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                    if (!fa) {
                        fa = IR::Value{ir.BitCast<IR::F32>(IR::U32{arg_inst->Arg(1).Resolve()})};
                    }
                    if (!fb) {
                        fb = IR::Value{ir.BitCast<IR::F32>(IR::U32{arg_inst->Arg(2).Resolve()})};
                    }
                }
            }
            if (fa && fb) {
                if (fa->Resolve() == fb->Resolve()) {
                    inst.ReplaceUsesWith(*fa);
                    return;
                }
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                inst.ReplaceUsesWith(
                    ir.Select(IR::U1{arg_inst->Arg(0)}, IR::F32{*fa}, IR::F32{*fb}));
                return;
            }
        }
        const bool cs_cbuf_span{(stage == Stage::Compute || stage == Stage::Mesh ||
                                 stage == Stage::Task) &&
                                Shader::W76CsCbufSpanEnabled()};
        if (arg_inst->GetOpcode() == IR::Opcode::GetCbufU32 &&
            (!(Shader::W69CbufCoalesceEnabled() ||
               (stage == Stage::Fragment && Shader::W72FragCbuf4Enabled()) || cs_cbuf_span) ||
             arg_inst->UseCount() == 1)) {
            // Replace the bitcast with a typed constant buffer read
            inst.ReplaceOpcode(IR::Opcode::GetCbufF32);
            inst.SetArg(0, arg_inst->Arg(0));
            inst.SetArg(1, arg_inst->Arg(1));
            return;
        }
        const IR::Opcode bit_op{arg_inst->GetOpcode()};
        if (bit_op == IR::Opcode::BitwiseAnd32 || bit_op == IR::Opcode::BitwiseXor32) {
            const u32 target_mask{bit_op == IR::Opcode::BitwiseAnd32 ? 0x7fffffffU : 0x80000000U};
            for (size_t i = 0; i < 2; ++i) {
                const IR::Value mask_val{arg_inst->Arg(i)};
                const IR::Value src_val{arg_inst->Arg(1 - i)};
                if (!mask_val.IsImmediate() || mask_val.U32() != target_mask || src_val.IsImmediate()) {
                    continue;
                }
                const IR::Opcode fp_op{bit_op == IR::Opcode::BitwiseAnd32 ? IR::Opcode::FPAbs32
                                                                          : IR::Opcode::FPNeg32};
                IR::Inst* const src_inst{src_val.InstRecursive()};
                if (src_inst->GetOpcode() == IR::Opcode::BitCastU32F32) {
                    inst.ReplaceOpcode(fp_op);
                    inst.SetArg(0, src_inst->Arg(0));
                    return;
                }
                if (W59IrOptEnabled()) {
                    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                    const IR::F32 f_val{src_inst->GetOpcode() == IR::Opcode::GetCbufU32
                                            ? ir.GetFloatCbuf(IR::U32{src_inst->Arg(0)},
                                                              IR::U32{src_inst->Arg(1)})
                                            : ir.BitCast<IR::F32>(IR::U32{src_val})};
                    inst.ReplaceOpcode(fp_op);
                    inst.SetArg(0, f_val);
                    return;
                }
            }
        }
        // MAIN-V4-1 (1D) / Wave 98: BitCastF32U32(Xor(u, 0x80000000)) -> FPNeg32(BitCastF32U32(u))
        // and BitCastF32U32(And(u, 0x7FFFFFFF)) -> FPAbs32(BitCastF32U32(u)).
        if ((Shader::W79GgxSfuEnabled() || w98_fp_unwrap) && !inst.HasAssociatedPseudoOperation() &&
            (bit_op == IR::Opcode::BitwiseXor32 ||
             (w98_fp_unwrap && bit_op == IR::Opcode::BitwiseAnd32)) &&
            !arg_inst->HasAssociatedPseudoOperation()) {
            const u32 target_mask{bit_op == IR::Opcode::BitwiseAnd32 ? 0x7FFFFFFFU : 0x80000000U};
            const IR::Opcode fp_op{bit_op == IR::Opcode::BitwiseAnd32 ? IR::Opcode::FPAbs32
                                                                      : IR::Opcode::FPNeg32};
            for (size_t i = 0; i < 2; ++i) {
                const IR::Value mask_val{arg_inst->Arg(i).Resolve()};
                const IR::Value src_val{arg_inst->Arg(1 - i).Resolve()};
                if (!mask_val.IsImmediate() || mask_val.Type() != IR::Type::U32 ||
                    mask_val.U32() != target_mask || src_val.IsImmediate()) {
                    continue;
                }
                IR::Inst* const src_inst{src_val.TryInstRecursive()};
                if (!src_inst) {
                    break;
                }
                if (!w98_fp_unwrap) {
                    switch (src_inst->GetOpcode()) {
                    case IR::Opcode::GetCbufU8:
                    case IR::Opcode::GetCbufS8:
                    case IR::Opcode::GetCbufU16:
                    case IR::Opcode::GetCbufS16:
                    case IR::Opcode::GetCbufU32:
                    case IR::Opcode::GetCbufF32:
                    case IR::Opcode::GetCbufU32x2:
                    case IR::Opcode::GetCbufU32x4:
                    case IR::Opcode::CompositeExtractU32x2:
                    case IR::Opcode::CompositeExtractU32x3:
                    case IR::Opcode::CompositeExtractU32x4:
                        return;
                    default:
                        break;
                    }
                }
                if (src_inst->GetOpcode() == IR::Opcode::BitCastU32F32) {
                    inst.ReplaceOpcode(fp_op);
                    inst.SetArg(0, src_inst->Arg(0));
                    return;
                }
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                const IR::F32 f_val{ir.BitCast<IR::F32>(IR::U32{src_val})};
                inst.ReplaceOpcode(fp_op);
                inst.SetArg(0, f_val);
                return;
            }
        }
    }
    if constexpr (op == IR::Opcode::BitCastU32F32) {
        // Workaround for new NVIDIA driver bug, where:
        // uint attr = ftou(itof(gl_InstanceID));
        // always returned 0.
        // We can instead manually optimize this and work around the driver bug:
        // uint attr = uint(gl_InstanceID);
        if (arg_inst->GetOpcode() == IR::Opcode::GetAttribute) {
            const IR::Attribute attr{arg_inst->Arg(0).Attribute()};
            switch (attr) {
            case IR::Attribute::PrimitiveId:
            case IR::Attribute::InstanceId:
            case IR::Attribute::VertexId:
            case IR::Attribute::BaseVertex:
            case IR::Attribute::BaseInstance:
            case IR::Attribute::DrawID:
                break;
            default:
                return;
            }
            // Replace the bitcasts with an integer attribute get
            inst.ReplaceOpcode(IR::Opcode::GetAttributeU32);
            inst.SetArg(0, arg_inst->Arg(0));
            inst.SetArg(1, arg_inst->Arg(1));
            return;
        }
    }
}

void FoldInverseFunc(IR::Inst& inst, IR::Opcode reverse) {
    const IR::Value value{inst.Arg(0)};
    if (value.IsImmediate()) {
        return;
    }
    IR::Inst* const arg_inst{value.InstRecursive()};
    if (arg_inst->GetOpcode() == reverse) {
        inst.ReplaceUsesWith(arg_inst->Arg(0));
        return;
    }
}

template <typename Func, size_t... I>
IR::Value EvalImmediates(const IR::Inst& inst, Func&& func, std::index_sequence<I...>) {
    using Traits = LambdaTraits<decltype(func)>;
    return IR::Value{func(Arg<typename Traits::template ArgType<I>>(inst.Arg(I))...)};
}

std::optional<IR::Value> FoldCompositeExtractImpl(IR::Value inst_value, IR::Opcode insert,
                                                  IR::Opcode construct, u32 first_index) {
    IR::Inst* const inst{inst_value.InstRecursive()};
    if (inst->GetOpcode() == construct) {
        return inst->Arg(first_index);
    }
    if (inst->GetOpcode() != insert) {
        return std::nullopt;
    }
    IR::Value value_index{inst->Arg(2)};
    if (!value_index.IsImmediate()) {
        return std::nullopt;
    }
    const u32 second_index{value_index.U32()};
    if (first_index != second_index) {
        IR::Value value_composite{inst->Arg(0)};
        if (value_composite.IsImmediate()) {
            return std::nullopt;
        }
        return FoldCompositeExtractImpl(value_composite, insert, construct, first_index);
    }
    return inst->Arg(1);
}

void FoldCompositeExtract(IR::Inst& inst, IR::Opcode construct, IR::Opcode insert) {
    const IR::Value value_1{inst.Arg(0)};
    const IR::Value value_2{inst.Arg(1)};
    if (value_1.IsImmediate()) {
        return;
    }
    if (!value_2.IsImmediate()) {
        return;
    }
    const u32 first_index{value_2.U32()};
    const std::optional result{FoldCompositeExtractImpl(value_1, insert, construct, first_index)};
    if (!result) {
        return;
    }
    inst.ReplaceUsesWith(*result);
}

IR::Value GetThroughCast(IR::Value value, IR::Opcode expected_cast) {
    if (value.IsImmediate()) {
        return value;
    }
    IR::Inst* const inst{value.InstRecursive()};
    if (inst->GetOpcode() == expected_cast) {
        return inst->Arg(0).Resolve();
    }
    return value;
}

u32 QuadButterflyMask(const IR::Inst& inst) {
    if (inst.GetOpcode() == IR::Opcode::QuadSwap) {
        const IR::Value direction{inst.Arg(1)};
        if (!direction.IsImmediate()) {
            return 0;
        }
        return direction.U32() + 1;
    }
    if (inst.GetOpcode() != IR::Opcode::ShuffleButterfly) {
        return 0;
    }
    const IR::Value index{inst.Arg(1)};
    const IR::Value clamp{inst.Arg(2)};
    const IR::Value segmentation_mask{inst.Arg(3)};
    if (!index.IsImmediate() || !clamp.IsImmediate() || !segmentation_mask.IsImmediate()) {
        return 0;
    }
    if (clamp.U32() != 3 || segmentation_mask.U32() != 28) {
        return 0;
    }
    return index.U32();
}

void FoldFSwizzleAdd(IR::Block& block, IR::Inst& inst) {
    const IR::Value swizzle{inst.Arg(2)};
    if (!swizzle.IsImmediate()) {
        return;
    }
    const IR::Value value_1{GetThroughCast(inst.Arg(0).Resolve(), IR::Opcode::BitCastF32U32)};
    const IR::Value value_2{GetThroughCast(inst.Arg(1).Resolve(), IR::Opcode::BitCastF32U32)};
    if (value_1.IsImmediate()) {
        return;
    }
    const u32 swizzle_value{swizzle.U32()};
    if (swizzle_value != 0x99 && swizzle_value != 0xA5) {
        return;
    }
    IR::Inst* const inst2{value_1.InstRecursive()};
    const u32 lane_mask{QuadButterflyMask(*inst2)};
    if (lane_mask == 0) {
        return;
    }
    const IR::Value value_3{GetThroughCast(inst2->Arg(0).Resolve(), IR::Opcode::BitCastU32F32)};
    if (value_2 != value_3) {
        if (!value_2.IsImmediate() || !value_3.IsImmediate()) {
            return;
        }
        if (std::bit_cast<u32>(value_2.F32()) != value_3.U32()) {
            return;
        }
    }
    if (swizzle_value == 0x99) {
        // DPdxFine
        if (lane_mask == 1) {
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            inst.ReplaceUsesWith(ir.DPdxFine(IR::F32{inst.Arg(1)}));
        }
    } else if (swizzle_value == 0xA5) {
        // DPdyFine
        if (lane_mask == 2) {
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            inst.ReplaceUsesWith(ir.DPdyFine(IR::F32{inst.Arg(1)}));
        }
    }
}

bool FindGradient3DDerivatives(std::array<IR::Value, 3>& results, IR::Value coord) {
    if (coord.IsImmediate()) {
        return false;
    }
    const auto check_through_shuffle = [](IR::Value input, IR::Value& result) {
        const IR::Value value_1{GetThroughCast(input.Resolve(), IR::Opcode::BitCastF32U32)};
        IR::Inst* const inst2{value_1.InstRecursive()};
        if (inst2->GetOpcode() == IR::Opcode::QuadBroadcast) {
            if (!inst2->Arg(1).Resolve().IsImmediate()) {
                return false;
            }
            result = GetThroughCast(inst2->Arg(0).Resolve(), IR::Opcode::BitCastU32F32);
            return true;
        }
        if (inst2->GetOpcode() != IR::Opcode::ShuffleIndex) {
            return false;
        }
        const IR::Value index{inst2->Arg(1).Resolve()};
        const IR::Value clamp{inst2->Arg(2).Resolve()};
        const IR::Value segmentation_mask{inst2->Arg(3).Resolve()};
        if (!index.IsImmediate() || !clamp.IsImmediate() || !segmentation_mask.IsImmediate()) {
            return false;
        }
        if (index.U32() != 3 && clamp.U32() != 3) {
            return false;
        }
        result = GetThroughCast(inst2->Arg(0).Resolve(), IR::Opcode::BitCastU32F32);
        return true;
    };
    IR::Inst* const inst = coord.InstRecursive();
    if (inst->GetOpcode() != IR::Opcode::FSwizzleAdd) {
        return false;
    }
    std::array<IR::Value, 3> temporary_values;
    IR::Value value_1 = inst->Arg(0).Resolve();
    IR::Value value_2 = inst->Arg(1).Resolve();
    IR::Value value_3 = inst->Arg(2).Resolve();
    std::array<u32, 4> swizzles_mask_a{};
    std::array<u32, 4> swizzles_mask_b{};
    const auto resolve_mask = [](std::array<u32, 4>& mask_results, IR::Value mask) {
        u32 value = mask.U32();
        for (size_t i = 0; i < 4; i++) {
            mask_results[i] = (value >> (i * 2)) & 0x3;
        }
    };
    resolve_mask(swizzles_mask_a, value_3);
    size_t coordinate_index = 0;
    const auto resolve_pending = [&](IR::Value resolve_v) {
        IR::Inst* const inst_r = resolve_v.InstRecursive();
        if (inst_r->GetOpcode() != IR::Opcode::FSwizzleAdd) {
            return false;
        }
        if (!check_through_shuffle(inst_r->Arg(0).Resolve(), temporary_values[1])) {
            return false;
        }
        if (!check_through_shuffle(inst_r->Arg(1).Resolve(), temporary_values[2])) {
            return false;
        }
        resolve_mask(swizzles_mask_b, inst_r->Arg(2).Resolve());
        return true;
    };
    if (value_1.IsImmediate() || value_2.IsImmediate()) {
        return false;
    }
    bool should_continue = false;
    if (resolve_pending(value_1)) {
        should_continue = check_through_shuffle(value_2, temporary_values[0]);
        coordinate_index = 0;
    }
    if (resolve_pending(value_2)) {
        should_continue = check_through_shuffle(value_1, temporary_values[0]);
        coordinate_index = 2;
    }
    if (!should_continue) {
        return false;
    }
    // figure which is which
    size_t zero_mask_a = 0;
    size_t zero_mask_b = 0;
    for (size_t i = 0; i < 4; i++) {
        if (swizzles_mask_a[i] == 2 || swizzles_mask_b[i] == 2) {
            // last operand can be inversed, we cannot determine a result.
            return false;
        }
        zero_mask_a |= static_cast<size_t>(swizzles_mask_a[i] == 3 ? 1 : 0) << i;
        zero_mask_b |= static_cast<size_t>(swizzles_mask_b[i] == 3 ? 1 : 0) << i;
    }
    static constexpr size_t ddx_pattern = 0b1010;
    static constexpr size_t ddx_pattern_inv = ~ddx_pattern & 0b00001111;
    if (std::popcount(zero_mask_a) != 2) {
        return false;
    }
    if (std::popcount(zero_mask_b) != 2) {
        return false;
    }
    if (zero_mask_a == zero_mask_b) {
        return false;
    }
    results[0] = temporary_values[coordinate_index];

    if (coordinate_index == 0) {
        if (zero_mask_b == ddx_pattern || zero_mask_b == ddx_pattern_inv) {
            results[1] = temporary_values[1];
            results[2] = temporary_values[2];
            return true;
        }
        results[2] = temporary_values[1];
        results[1] = temporary_values[2];
    } else {
        const auto assign_result = [&results](IR::Value temporary_value, size_t mask) {
            if (mask == ddx_pattern || mask == ddx_pattern_inv) {
                results[1] = temporary_value;
                return;
            }
            results[2] = temporary_value;
        };
        assign_result(temporary_values[1], zero_mask_b);
        assign_result(temporary_values[0], zero_mask_a);
    }

    return true;
}

void ConvertDerivatives(std::array<IR::Value, 3>& results, IR::IREmitter& ir) {
    for (size_t i = 0; i < 3; i++) {
        if (results[i].Type() == IR::Type::U32) {
            results[i] = results[i].IsImmediate() ? ir.Imm32(std::bit_cast<f32>(results[i].U32()))
                                                  : ir.BitCast<IR::F32>(IR::U32(results[i]));
        }
    }
}

void FoldImageSampleImplicitLod(IR::Block& block, IR::Inst& inst) {
    IR::TextureInstInfo info = inst.Flags<IR::TextureInstInfo>();
    auto orig_opcode = inst.GetOpcode();
    if (info.ndv_is_active == 0) {
        return;
    }
    if (info.type != TextureType::Color3D) {
        return;
    }
    const IR::Value handle{inst.Arg(0)};
    const IR::Value coords{inst.Arg(1)};
    const IR::Value bias_lc{inst.Arg(2)};
    const IR::Value offset{inst.Arg(3)};
    if (!offset.IsImmediate()) {
        return;
    }
    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
    IR::Inst* const inst2 = coords.InstRecursive();
    std::array<std::array<IR::Value, 3>, 3> results_matrix;
    for (size_t i = 0; i < 3; i++) {
        if (!FindGradient3DDerivatives(results_matrix[i], inst2->Arg(i).Resolve())) {
            return;
        }
        ConvertDerivatives(results_matrix[i], ir);
    }
    IR::F32 lod_clamp{};
    if (info.has_lod_clamp != 0) {
        if (!bias_lc.IsImmediate()) {
            lod_clamp = IR::F32{bias_lc.InstRecursive()->Arg(1).Resolve()};
        } else {
            lod_clamp = IR::F32{bias_lc};
        }
    }
    IR::Value new_coords =
        ir.CompositeConstruct(results_matrix[0][0], results_matrix[1][0], results_matrix[2][0]);
    IR::Value derivatives_1 = ir.CompositeConstruct(results_matrix[0][1], results_matrix[0][2],
                                                    results_matrix[1][1], results_matrix[1][2]);
    IR::Value derivatives_2 = ir.CompositeConstruct(results_matrix[2][1], results_matrix[2][2]);
    info.num_derivatives.Assign(3);
    IR::Value new_gradient_instruction =
        ir.ImageGradient(handle, new_coords, derivatives_1, derivatives_2, lod_clamp, info);
    IR::Inst* const new_inst = new_gradient_instruction.InstRecursive();
    if (orig_opcode == IR::Opcode::ImageSampleImplicitLod) {
        new_inst->ReplaceOpcode(IR::Opcode::ImageGradient);
    }
    inst.ReplaceUsesWith(new_gradient_instruction);
}

void FoldConstBuffer(Environment& env, IR::Block& block, IR::Inst& inst) {
    const IR::Value bank{inst.Arg(0)};
    const IR::Value offset{inst.Arg(1)};
    if (!bank.IsImmediate() || !offset.IsImmediate()) {
        return;
    }
    const auto bank_value = bank.U32();
    const auto offset_value = offset.U32();
    auto replacement = env.GetReplaceConstBuffer(bank_value, offset_value);
    if (!replacement) {
        return;
    }
    const auto new_attribute = [replacement]() {
        switch (*replacement) {
        case ReplaceConstant::BaseInstance:
            return IR::Attribute::BaseInstance;
        case ReplaceConstant::BaseVertex:
            return IR::Attribute::BaseVertex;
        case ReplaceConstant::DrawID:
            return IR::Attribute::DrawID;
        default:
            throw NotImplementedException("Not implemented replacement variable {}", *replacement);
        }
    }();
    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
    if (inst.GetOpcode() == IR::Opcode::GetCbufU32) {
        inst.ReplaceUsesWith(ir.GetAttributeU32(new_attribute));
    } else {
        inst.ReplaceUsesWith(ir.GetAttribute(new_attribute));
    }
}

/// (w82) Prove an inclusive upper bound `idx <= out_max` (with `out_max <= 32`) for a U32 index.
bool TryProveSmallIndexBound(const IR::Value& raw, u32& out_max, int depth = 0) {
    if (depth > 4) {
        return false;
    }
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        if (v.U32() <= 32U) {
            out_max = v.U32();
            return true;
        }
        return false;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::UMin32:
        for (size_t i = 0; i < 2; ++i) {
            if (inst->Arg(i).IsImmediate() && inst->Arg(i).U32() <= 32U) {
                out_max = inst->Arg(i).U32();
                return true;
            }
        }
        return false;
    case IR::Opcode::UClamp32:
        if (inst->Arg(2).IsImmediate() && inst->Arg(2).U32() <= 32U) {
            out_max = inst->Arg(2).U32();
            return true;
        }
        return false;
    case IR::Opcode::BitwiseAnd32:
        for (size_t i = 0; i < 2; ++i) {
            if (inst->Arg(i).IsImmediate() && inst->Arg(i).U32() <= 32U) {
                out_max = inst->Arg(i).U32();
                return true;
            }
        }
        return false;
    case IR::Opcode::BitFieldUExtract:
        if (inst->Arg(2).IsImmediate() && inst->Arg(2).U32() <= 5U) {
            const u32 mx{(1U << inst->Arg(2).U32()) - 1U};
            if (mx <= 32U) {
                out_max = mx;
                return true;
            }
        }
        return false;
    case IR::Opcode::ShiftRightLogical32:
        if (inst->Arg(1).IsImmediate() && inst->Arg(1).U32() >= 27U && inst->Arg(1).U32() < 32U) {
            const u32 mx{(1U << (32U - inst->Arg(1).U32())) - 1U};
            if (mx <= 32U) {
                out_max = mx;
                return true;
            }
        }
        return false;
    case IR::Opcode::SelectU32: {
        u32 a_max{0}, b_max{0};
        if (TryProveSmallIndexBound(inst->Arg(1), a_max, depth + 1) &&
            TryProveSmallIndexBound(inst->Arg(2), b_max, depth + 1)) {
            out_max = (std::max)(a_max, b_max);
            return out_max <= 32U;
        }
        return false;
    }
    default:
        return false;
    }
}

/// (w82) Extract `base_imm + idx * 4` from a byte offset into immutable Code::c1.
bool TryExtractScaled4C1Offset(const IR::Value& raw, u32& out_base, IR::Value& out_idx) {
    u32 base{0U};
    IR::Value cur{raw.Resolve()};
    for (int depth = 0; depth < 4; ++depth) {
        const IR::Inst* const inst{cur.TryInstRecursive()};
        if (!inst) {
            return false;
        }
        if (inst->GetOpcode() == IR::Opcode::IAdd32) {
            const IR::Value a0{inst->Arg(0).Resolve()};
            const IR::Value a1{inst->Arg(1).Resolve()};
            if (a0.IsImmediate() && a0.U32() < 0x10000U && (a0.U32() & 3U) == 0U) {
                base += a0.U32();
                cur = a1;
                continue;
            }
            if (a1.IsImmediate() && a1.U32() < 0x10000U && (a1.U32() & 3U) == 0U) {
                base += a1.U32();
                cur = a0;
                continue;
            }
            return false;
        }
        if (inst->GetOpcode() == IR::Opcode::ShiftLeftLogical32 &&
            inst->Arg(1).IsImmediate() && inst->Arg(1).U32() == 2U) {
            out_base = base;
            out_idx = inst->Arg(0).Resolve();
            return base < 0x10000U;
        }
        if (inst->GetOpcode() == IR::Opcode::IMul32) {
            const IR::Value a0{inst->Arg(0).Resolve()};
            const IR::Value a1{inst->Arg(1).Resolve()};
            if (a0.IsImmediate() && a0.U32() == 4U) {
                out_base = base;
                out_idx = a1;
                return base < 0x10000U;
            }
            if (a1.IsImmediate() && a1.U32() == 4U) {
                out_base = base;
                out_idx = a0;
                return base < 0x10000U;
            }
        }
        return false;
    }
    return false;
}

/// (w82) W82-RAD-2B: Fold immediate and bounded BRX/LUT reads from immutable Code::c1.
bool TryFoldC1ConstBuffer(Environment& env, IR::Block& block, IR::Inst& inst) {
    if (!Shader::W82EarlyPreambleC1Enabled()) {
        return false;
    }
    const IR::Value bank{inst.Arg(0)};
    if (!bank.IsImmediate() || bank.U32() != 1U) {
        return false;
    }
    const IR::Value offset{inst.Arg(1)};
    const IR::Opcode op{inst.GetOpcode()};
    if (offset.IsImmediate()) {
        const u32 off{offset.U32()};
        if (off >= 0x10000U) {
            return false;
        }
        const u32 aligned{off & ~3U};
        switch (op) {
        case IR::Opcode::GetCbufU32:
            inst.ReplaceUsesWith(IR::Value{env.ReadCbufValue(1U, aligned)});
            Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
            return true;
        case IR::Opcode::GetCbufF32:
            inst.ReplaceUsesWith(IR::Value{std::bit_cast<f32>(env.ReadCbufValue(1U, aligned))});
            Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
            return true;
        case IR::Opcode::GetCbufU8: {
            const u32 w{env.ReadCbufValue(1U, aligned)};
            inst.ReplaceUsesWith(IR::Value{(w >> ((off & 3U) * 8U)) & 0xFFU});
            Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
            return true;
        }
        case IR::Opcode::GetCbufS8: {
            const u32 w{env.ReadCbufValue(1U, aligned)};
            const s32 s{static_cast<s8>((w >> ((off & 3U) * 8U)) & 0xFFU)};
            inst.ReplaceUsesWith(IR::Value{static_cast<u32>(s)});
            Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
            return true;
        }
        case IR::Opcode::GetCbufU16: {
            const u32 w{env.ReadCbufValue(1U, aligned)};
            inst.ReplaceUsesWith(IR::Value{(w >> ((off & 2U) * 8U)) & 0xFFFFU});
            Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
            return true;
        }
        case IR::Opcode::GetCbufS16: {
            const u32 w{env.ReadCbufValue(1U, aligned)};
            const s32 s{static_cast<s16>((w >> ((off & 2U) * 8U)) & 0xFFFFU)};
            inst.ReplaceUsesWith(IR::Value{static_cast<u32>(s)});
            Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
            return true;
        }
        case IR::Opcode::GetCbufU32x2: {
            if (aligned + 8U > 0x10000U) {
                return false;
            }
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            const u32 w0{env.ReadCbufValue(1U, aligned)};
            const u32 w1{env.ReadCbufValue(1U, aligned + 4U)};
            inst.ReplaceUsesWith(ir.CompositeConstruct(ir.Imm32(w0), ir.Imm32(w1)));
            Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
            return true;
        }
        case IR::Opcode::GetCbufU32x4: {
            if (aligned + 16U > 0x10000U) {
                return false;
            }
            IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
            const u32 w0{env.ReadCbufValue(1U, aligned)};
            const u32 w1{env.ReadCbufValue(1U, aligned + 4U)};
            const u32 w2{env.ReadCbufValue(1U, aligned + 8U)};
            const u32 w3{env.ReadCbufValue(1U, aligned + 12U)};
            inst.ReplaceUsesWith(
                ir.CompositeConstruct(ir.Imm32(w0), ir.Imm32(w1), ir.Imm32(w2), ir.Imm32(w3)));
            Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
            return true;
        }
        default:
            return false;
        }
    }
    if (op != IR::Opcode::GetCbufU32 && op != IR::Opcode::GetCbufF32) {
        return false;
    }
    u32 base_imm{0U};
    IR::Value idx_val{};
    u32 max_idx{0U};
    if (!TryExtractScaled4C1Offset(offset, base_imm, idx_val) ||
        !TryProveSmallIndexBound(idx_val, max_idx) || max_idx > 32U ||
        base_imm + (max_idx + 1U) * 4U > 0x10000U) {
        return false;
    }
    std::array<u32, 33> vals{};
    bool all_same{true};
    for (u32 j = 0; j <= max_idx; ++j) {
        vals[j] = env.ReadCbufValue(1U, base_imm + j * 4U);
        if (vals[j] != vals[0]) {
            all_same = false;
        }
    }
    if (all_same) {
        if (op == IR::Opcode::GetCbufU32) {
            inst.ReplaceUsesWith(IR::Value{vals[0]});
        } else {
            inst.ReplaceUsesWith(IR::Value{std::bit_cast<f32>(vals[0])});
        }
        Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
        return true;
    }
    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
    IR::U32 idx_u32{idx_val};
    IR::U32 acc{ir.Imm32(vals[max_idx])};
    for (u32 j = max_idx; j-- > 0;) {
        const IR::U1 eq{ir.IEqual(idx_u32, ir.Imm32(j))};
        acc = IR::U32{ir.Select(eq, ir.Imm32(vals[j]), acc)};
    }
    if (op == IR::Opcode::GetCbufF32) {
        inst.ReplaceUsesWith(ir.BitCast<IR::F32>(acc));
    } else {
        inst.ReplaceUsesWith(acc);
    }
    Shader::GetW82RadStats().c1_brx_folded.fetch_add(1, std::memory_order_relaxed);
    return true;
}

void FoldDriverConstBuffer(Environment& env, IR::Block& block, IR::Inst& inst, u32 which_bank,
                           u32 offset_start = 0, u32 offset_end = (std::numeric_limits<u16>::max)()) {
    const IR::Value bank{inst.Arg(0)};
    const IR::Value offset{inst.Arg(1)};
    if (!bank.IsImmediate() || !offset.IsImmediate()) {
        return;
    }
    const auto bank_value = bank.U32();
    if (bank_value != which_bank) {
        return;
    }
    const auto offset_value = offset.U32();
    if (offset_value < offset_start || offset_value >= offset_end) {
        return;
    }
    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
    if (inst.GetOpcode() == IR::Opcode::GetCbufU32) {
        inst.ReplaceUsesWith(IR::Value{env.ReadCbufValue(bank_value, offset_value)});
    } else {
        inst.ReplaceUsesWith(
            IR::Value{std::bit_cast<f32>(env.ReadCbufValue(bank_value, offset_value))});
    }
}

void FoldSMax32(IR::Block& block, IR::Inst& inst) {
    // guest shaders normalize predicate masks with max(x, -x): it is 1 for -1 and 1, and 0 for
    // 0. NVIDIA's compiler miscompiles the max form which crashes with a vkDeviceLost
    for (size_t index = 0; index < 2; ++index) {
        const IR::Value value{inst.Arg(index).Resolve()};
        const IR::Inst* const negation{inst.Arg(1 - index).TryInstRecursive()};
        if (!negation || negation->GetOpcode() != IR::Opcode::INeg32 ||
            negation->Arg(0).Resolve() != value) {
            continue;
        }
        IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
        const IR::Inst* const select{value.TryInstRecursive()};
        if (select && select->GetOpcode() == IR::Opcode::SelectU32 &&
            IsMaskConstant(select->Arg(1).Resolve()) &&
            IsMaskConstant(select->Arg(2).Resolve())) {
            // absolute value on both arms
            const IR::Value true_value{select->Arg(1).Resolve()};
            const IR::Value false_value{select->Arg(2).Resolve()};
            inst.ReplaceUsesWith(ir.Select(IR::U1{select->Arg(0)},
                                           ir.Imm32(true_value.U32() != 0 ? 1U : 0U),
                                           ir.Imm32(false_value.U32() != 0 ? 1U : 0U)));
            return;
        }
        // mask merged by predicated moves (phi of -s and 1 - s) is still -1, 0 or 1 when the
        // it can be proven it, and max(x, -x) of such a mask is exactly x & 1.
        if (MaskValues(value) != MaskUnknown) {
            inst.ReplaceUsesWith(ir.BitwiseAnd(IR::U32{value}, ir.Imm32(1)));
            return;
        }
        if (!inst.HasAssociatedPseudoOperation()) {
            inst.ReplaceUsesWith(ir.IAbs(IR::U32{value}));
            return;
        }
    }
}
void FoldPackUint2x32CarryAdd(IR::Block& block, IR::Inst& inst) {
    IR::Inst* const vec{inst.Arg(0).TryInstRecursive()};
    if (!vec || vec->GetOpcode() != IR::Opcode::CompositeConstructU32x2) {
        return;
    }
    IR::Inst* const lo_inst{vec->Arg(0).TryInstRecursive()};
    IR::Inst* const hi_inst{vec->Arg(1).TryInstRecursive()};
    if (!lo_inst || lo_inst->GetOpcode() != IR::Opcode::IAdd32) {
        return;
    }
    if (!hi_inst || hi_inst->GetOpcode() != IR::Opcode::IAdd32 ||
        hi_inst->HasAssociatedPseudoOperation()) {
        return;
    }
    IR::Inst* const carry{lo_inst->GetAssociatedPseudoOperation(IR::Opcode::GetCarryFromOp)};
    if (!carry || carry->UseCount() != 1) {
        return;
    }
    if (lo_inst->GetAssociatedPseudoOperation(IR::Opcode::GetZeroFromOp) ||
        lo_inst->GetAssociatedPseudoOperation(IR::Opcode::GetSignFromOp) ||
        lo_inst->GetAssociatedPseudoOperation(IR::Opcode::GetOverflowFromOp)) {
        return;
    }
    const auto is_carry_u32 = [carry](const IR::Value& v) -> bool {
        const IR::Inst* const sel{v.TryInstRecursive()};
        if (!sel || sel->GetOpcode() != IR::Opcode::SelectU32 || sel->UseCount() != 1) {
            return false;
        }
        return sel->Arg(0).TryInstRecursive() == carry &&
               ResolveU32Imm(sel->Arg(1)) == 1U && ResolveU32Imm(sel->Arg(2)) == 0U;
    };
    IR::Value hi_other;
    if (is_carry_u32(hi_inst->Arg(1))) {
        hi_other = hi_inst->Arg(0);
    } else if (is_carry_u32(hi_inst->Arg(0))) {
        hi_other = hi_inst->Arg(1);
    } else {
        return;
    }

    const auto unpack_source = [](const IR::Value& v, u32 idx) -> const IR::Inst* {
        const IR::Inst* const ext{v.TryInstRecursive()};
        if (!ext || ext->GetOpcode() != IR::Opcode::CompositeExtractU32x2 ||
            ResolveU32Imm(ext->Arg(1)) != idx) {
            return nullptr;
        }
        const IR::Inst* const unp{ext->Arg(0).TryInstRecursive()};
        if (!unp || unp->GetOpcode() != IR::Opcode::UnpackUint2x32) {
            return nullptr;
        }
        return unp;
    };
    const auto make_u64 = [&](IR::IREmitter& ir, const IR::Value& lo, const IR::Value& hi) -> IR::U64 {
        const IR::Value lo_r{lo.Resolve()};
        const IR::Value hi_r{hi.Resolve()};
        const auto lo_imm{ResolveU32Imm(lo_r)};
        const auto hi_imm{ResolveU32Imm(hi_r)};
        if (lo_imm && hi_imm) {
            return ir.Imm64(static_cast<u64>(*lo_imm) | (static_cast<u64>(*hi_imm) << 32));
        }
        if (hi_imm && *hi_imm == 0U) {
            return ir.UConvert(64, IR::U32{lo_r});
        }
        if (const IR::Inst* const u = unpack_source(lo_r, 0U);
            u && unpack_source(hi_r, 1U) == u) {
            return IR::U64{u->Arg(0)};
        }
        if (Shader::W72SparseOptEnabled() || Shader::W78VsXmadSparseEnabled() ||
            Shader::W82VsXmadZeroBranchEnabled()) {
            if (const IR::Inst* const lo_shl = lo_r.TryInstRecursive(),
                                      * const hi_shr = hi_r.TryInstRecursive();
                lo_shl && hi_shr) {
                if (lo_shl->GetOpcode() == IR::Opcode::ShiftLeftLogical32) {
                    const auto k{ResolveU32Imm(lo_shl->Arg(1))};
                    if (k && *k >= 1U && *k <= 31U &&
                        lo_shl->Arg(0).Resolve() == hi_shr->Arg(0).Resolve()) {
                        bool hi_ok = false;
                        if (hi_shr->GetOpcode() == IR::Opcode::ShiftRightLogical32) {
                            const auto rk{ResolveU32Imm(hi_shr->Arg(1))};
                            hi_ok = rk && *rk == 32U - *k;
                        } else if (hi_shr->GetOpcode() == IR::Opcode::BitFieldUExtract) {
                            const auto off{ResolveU32Imm(hi_shr->Arg(1))};
                            const auto cnt{ResolveU32Imm(hi_shr->Arg(2))};
                            hi_ok = off && cnt && *off == 32U - *k && *cnt == *k;
                        }
                        if (hi_ok) {
                            return ir.ShiftLeftLogical(ir.UConvert(64, IR::U32{lo_shl->Arg(0).Resolve()}),
                                                       ir.Imm32(*k));
                        }
                    }
                }
                if (lo_shl->GetOpcode() == IR::Opcode::CompositeExtractU32x2 &&
                    hi_shr->GetOpcode() == IR::Opcode::CompositeExtractU32x2 &&
                    ResolveU32Imm(lo_shl->Arg(1)) == 0U &&
                    ResolveU32Imm(hi_shr->Arg(1)) == 1U &&
                    lo_shl->Arg(0).Resolve() == hi_shr->Arg(0).Resolve()) {
                    return ir.PackUint2x32(lo_shl->Arg(0).Resolve());
                }
            }
        }
        return ir.PackUint2x32(ir.CompositeConstruct(IR::U32{lo_r}, IR::U32{hi_r}));
    };
    const auto same_pair = [](const IR::Value& lo, const IR::Value& hi) -> bool {
        const IR::Inst* const lo_inst{lo.TryInstRecursive()};
        const IR::Inst* const hi_inst_p{hi.TryInstRecursive()};
        if (!lo_inst || !hi_inst_p) {
            return false;
        }
        if (lo_inst->GetOpcode() == IR::Opcode::ShiftLeftLogical32) {
            const auto k{ResolveU32Imm(lo_inst->Arg(1))};
            if (k && *k >= 1U && *k <= 31U &&
                lo_inst->Arg(0).Resolve() == hi_inst_p->Arg(0).Resolve()) {
                if (hi_inst_p->GetOpcode() == IR::Opcode::ShiftRightLogical32) {
                    const auto rk{ResolveU32Imm(hi_inst_p->Arg(1))};
                    return rk && *rk == 32U - *k;
                }
                if (hi_inst_p->GetOpcode() == IR::Opcode::BitFieldUExtract) {
                    const auto off{ResolveU32Imm(hi_inst_p->Arg(1))};
                    const auto cnt{ResolveU32Imm(hi_inst_p->Arg(2))};
                    return off && cnt && *off == 32U - *k && *cnt == *k;
                }
            }
            return false;
        }
        if (lo_inst->GetOpcode() == IR::Opcode::CompositeExtractU32x2 &&
            hi_inst_p->GetOpcode() == IR::Opcode::CompositeExtractU32x2) {
            return ResolveU32Imm(lo_inst->Arg(1)) == 0U &&
                   ResolveU32Imm(hi_inst_p->Arg(1)) == 1U &&
                   lo_inst->Arg(0).Resolve() == hi_inst_p->Arg(0).Resolve();
        }
        return false;
    };

    IR::Value a_lo{lo_inst->Arg(0)};
    IR::Value b_lo{lo_inst->Arg(1)};
    IR::Value a_hi;
    IR::Value b_hi;
    if (IR::Inst* const hi_add{hi_other.TryInstRecursive()};
        hi_add && hi_add->GetOpcode() == IR::Opcode::IAdd32 &&
        !hi_add->HasAssociatedPseudoOperation()) {
        a_hi = hi_add->Arg(0);
        b_hi = hi_add->Arg(1);
        const IR::Inst* const u_alo{unpack_source(a_lo, 0U)};
        const IR::Inst* const u_blo{unpack_source(b_lo, 0U)};
        const bool w78_swap{(Shader::W78VsXmadSparseEnabled() ||
                             Shader::W82VsXmadZeroBranchEnabled()) &&
                            (same_pair(a_lo, b_hi) || same_pair(b_lo, a_hi))};
        if ((u_alo && u_alo == unpack_source(b_hi, 1U)) ||
            (u_blo && u_blo == unpack_source(a_hi, 1U)) || w78_swap) {
            std::swap(a_hi, b_hi);
        }
    } else {
        a_hi = hi_other;
        b_hi = IR::Value{u32{0}};
        const IR::Inst* const u_blo{unpack_source(b_lo, 0U)};
        const bool w78_swap{(Shader::W78VsXmadSparseEnabled() ||
                             Shader::W82VsXmadZeroBranchEnabled()) &&
                            same_pair(b_lo, a_hi)};
        if ((u_blo && u_blo == unpack_source(a_hi, 1U)) || w78_swap ||
            (a_lo.Resolve().IsImmediate() && !b_lo.Resolve().IsImmediate())) {
            std::swap(a_lo, b_lo);
        }
    }
    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
    inst.ReplaceUsesWith(ir.IAdd(make_u64(ir, a_lo, a_hi), make_u64(ir, b_lo, b_hi)));
}

std::optional<u32> LookupC3SpecWord(std::span<const std::pair<u16, u32>> spec_words,
                                    u32 word_offset) noexcept {
    if (spec_words.empty() || word_offset >= 4096U || (word_offset & 3U) != 0U) {
        return std::nullopt;
    }
    const auto it = std::lower_bound(
        spec_words.begin(), spec_words.end(), static_cast<u16>(word_offset),
        [](const std::pair<u16, u32>& entry, u16 key) { return entry.first < key; });
    if (it != spec_words.end() && it->first == static_cast<u16>(word_offset)) {
        return it->second;
    }
    return std::nullopt;
}

bool TryFoldC3SpecCbuf(IR::Inst& inst, std::span<const std::pair<u16, u32>> spec_words) {
    if (spec_words.empty() || inst.HasAssociatedPseudoOperation()) {
        return false;
    }
    if (!inst.Arg(0).IsImmediate() || inst.Arg(0).U32() != 3U || !inst.Arg(1).IsImmediate()) {
        return false;
    }
    const u32 off{inst.Arg(1).U32()};
    const u32 word_off{off & ~3U};
    const u32 byte_in_word{off & 3U};
    const auto word{LookupC3SpecWord(spec_words, word_off)};
    if (!word) {
        return false;
    }
    const u32 shifted{*word >> (byte_in_word * 8U)};
    switch (inst.GetOpcode()) {
    case IR::Opcode::GetCbufU8:
        inst.ReplaceUsesWith(IR::Value{shifted & 0xFFU});
        return true;
    case IR::Opcode::GetCbufS8:
        inst.ReplaceUsesWith(
            IR::Value{static_cast<u32>(static_cast<s32>(static_cast<s8>(shifted & 0xFFU)))});
        return true;
    case IR::Opcode::GetCbufU16:
        if ((byte_in_word & 1U) == 0U && byte_in_word <= 2U) {
            inst.ReplaceUsesWith(IR::Value{shifted & 0xFFFFU});
            return true;
        }
        return false;
    case IR::Opcode::GetCbufS16:
        if ((byte_in_word & 1U) == 0U && byte_in_word <= 2U) {
            inst.ReplaceUsesWith(
                IR::Value{static_cast<u32>(static_cast<s32>(static_cast<s16>(shifted & 0xFFFFU)))});
            return true;
        }
        return false;
    case IR::Opcode::GetCbufU32:
        if (byte_in_word == 0U) {
            inst.ReplaceUsesWith(IR::Value{*word});
            return true;
        }
        return false;
    case IR::Opcode::GetCbufF32:
        if (byte_in_word == 0U) {
            inst.ReplaceUsesWith(IR::Value{std::bit_cast<f32>(*word)});
            return true;
        }
        return false;
    default:
        return false;
    }
}

bool HasUpperBitsZero(const IR::Value& value, u32 width) {
    if (width >= 32U) {
        return true;
    }
    const u64 max_exclusive{1ULL << width};
    const IR::Value resolved{value.Resolve()};
    if (resolved.IsImmediate()) {
        return resolved.U32() < max_exclusive;
    }
    const IR::Inst* const inst{resolved.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::BitFieldUExtract:
        return inst->Arg(2).IsImmediate() && inst->Arg(2).U32() <= width;
    case IR::Opcode::BitwiseAnd32: {
        const u64 hi_mask{~(max_exclusive - 1ULL) & 0xFFFFFFFFULL};
        if (inst->Arg(1).IsImmediate() && (inst->Arg(1).U32() & hi_mask) == 0ULL) {
            return true;
        }
        if (inst->Arg(0).IsImmediate() && (inst->Arg(0).U32() & hi_mask) == 0ULL) {
            return true;
        }
        return false;
    }
    case IR::Opcode::ShiftRightLogical32: {
        if (!inst->Arg(1).IsImmediate()) {
            return false;
        }
        const u32 s{inst->Arg(1).U32()};
        return s >= 32U || (32U - s) <= width;
    }
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadSharedU8:
    case IR::Opcode::GetCbufU8:
        return width >= 8U;
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadSharedU16:
    case IR::Opcode::GetCbufU16:
        return width >= 16U;
    case IR::Opcode::SelectU32:
        return HasUpperBitsZero(inst->Arg(1), width) && HasUpperBitsZero(inst->Arg(2), width);
    default:
        return false;
    }
}

void ConstantPropagation(Environment& env, IR::Block& block, IR::Inst& inst, bool fold_carry_add,
                         Stage stage, std::unordered_set<const IR::Inst*>& in_block,
                         std::span<const std::pair<u16, u32>> c3_spec_words) {
    switch (inst.GetOpcode()) {
    case IR::Opcode::Phi:
        return FoldPhi(inst);
    case IR::Opcode::GetRegister:
        return FoldGetRegister(inst);
    case IR::Opcode::GetPred:
        return FoldGetPred(inst);
    case IR::Opcode::IAdd32:
        return FoldAdd<u32>(block, inst);
    case IR::Opcode::ISub32:
        return FoldISub32(block, inst);
    case IR::Opcode::SMax32:
        return FoldSMax32(block, inst);
    case IR::Opcode::IMul32:
        return FoldIMul32(inst);
    case IR::Opcode::IAbs32:
        FoldWhenAllImmediates(inst, [](s32 a) {
            return a < 0 ? static_cast<u32>(0U - static_cast<u32>(a)) : static_cast<u32>(a);
        });
        return;
    case IR::Opcode::ShiftLeftLogical32:
        return FoldShiftLeftLogical32(inst);
    case IR::Opcode::ShiftRightLogical32:
        return FoldShiftRightLogical32(block, inst);
    case IR::Opcode::ShiftRightArithmetic32:
        if (FoldWhenAllImmediates(inst, [](s32 a, s32 b) { return static_cast<u32>(a >> b); })) {
            return;
        }
        if (!inst.HasAssociatedPseudoOperation()) {
            if (inst.Arg(1).IsImmediate() && inst.Arg(1).U32() == 0U) {
                inst.ReplaceUsesWith(inst.Arg(0));
            } else if (inst.Arg(0).IsImmediate() && inst.Arg(0).U32() == 0U) {
                inst.ReplaceUsesWith(IR::Value{0U});
            }
        }
        return;
    case IR::Opcode::BitCastF32U32:
        return FoldBitCast<IR::Opcode::BitCastF32U32, f32, u32>(block, inst,
                                                                IR::Opcode::BitCastU32F32, stage);
    case IR::Opcode::BitCastU32F32:
        return FoldBitCast<IR::Opcode::BitCastU32F32, u32, f32>(block, inst,
                                                                IR::Opcode::BitCastF32U32, stage);
    case IR::Opcode::IAdd64:
        return FoldAdd<u64>(block, inst);
    case IR::Opcode::PackUint2x32:
        if (fold_carry_add) {
            FoldPackUint2x32CarryAdd(block, inst);
        }
        return;
    case IR::Opcode::PackHalf2x16:
        return FoldInverseFunc(inst, IR::Opcode::UnpackHalf2x16);
    case IR::Opcode::UnpackHalf2x16:
        return FoldInverseFunc(inst, IR::Opcode::PackHalf2x16);
    case IR::Opcode::PackFloat2x16:
        return FoldInverseFunc(inst, IR::Opcode::UnpackFloat2x16);
    case IR::Opcode::UnpackFloat2x16:
        return FoldInverseFunc(inst, IR::Opcode::PackFloat2x16);
    case IR::Opcode::SelectU1:
    case IR::Opcode::SelectU8:
    case IR::Opcode::SelectU16:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectU64:
    case IR::Opcode::SelectF16:
    case IR::Opcode::SelectF32:
    case IR::Opcode::SelectF64:
        return FoldSelect(block, inst);
    case IR::Opcode::FPAbs32:
        if (FoldWhenAllImmediates(inst, [](f32 a) { return std::abs(a); })) {
            return;
        }
        if (IR::Inst* const src{inst.Arg(0).TryInstRecursive()}; src) {
            if (src->GetOpcode() == IR::Opcode::FPAbs32) {
                inst.ReplaceUsesWith(inst.Arg(0));
            } else if (src->GetOpcode() == IR::Opcode::FPNeg32) {
                inst.SetArg(0, src->Arg(0));
            } else if (((stage == Stage::Fragment && Shader::W72PbrSfuEnabled()) ||
                        ((stage == Stage::Compute || stage == Stage::Mesh ||
                          stage == Stage::Task) &&
                         Shader::W76CsSfuOptEnabled())) &&
                       !inst.HasAssociatedPseudoOperation() &&
                       src->GetOpcode() == IR::Opcode::FPMax32 &&
                       !src->HasAssociatedPseudoOperation()) {
                for (size_t i = 0; i < 2; ++i) {
                    const IR::Value c{src->Arg(i).Resolve()};
                    if (c.IsImmediate()) {
                        const f32 f{c.F32()};
                        if (f >= 0.0f && !std::signbit(f)) {
                            inst.ReplaceUsesWith(inst.Arg(0));
                            return;
                        }
                    }
                }
            } else if (Shader::W82SfuBarrierOptEnabled() &&
                       !inst.HasAssociatedPseudoOperation() &&
                       !src->HasAssociatedPseudoOperation()) {
                // IR3-W82-6: FPAbs32(x) -> x when x is strictly non-negative and cannot be -0.0f
                bool pos_no_neg_zero{false};
                const IR::Opcode sop{src->GetOpcode()};
                if (sop == IR::Opcode::FPSqrt || sop == IR::Opcode::FPExp2 ||
                    sop == IR::Opcode::FPRecipSqrt32) {
                    pos_no_neg_zero = true;
                } else if (sop == IR::Opcode::FPClamp32) {
                    const IR::Value lo{src->Arg(1).Resolve()};
                    const IR::Value hi{src->Arg(2).Resolve()};
                    if (lo.IsImmediate() && hi.IsImmediate() && lo.F32() > 0.0f &&
                        hi.F32() >= lo.F32()) {
                        pos_no_neg_zero = true;
                    }
                } else if (sop == IR::Opcode::FPMax32) {
                    for (size_t i = 0; i < 2; ++i) {
                        const IR::Value c{src->Arg(i).Resolve()};
                        if (c.IsImmediate() && c.F32() > 0.0f) {
                            pos_no_neg_zero = true;
                            break;
                        }
                    }
                }
                if (pos_no_neg_zero) {
                    inst.ReplaceUsesWith(inst.Arg(0));
                    Shader::GetW82Ir3Stats().sfu_folds.fetch_add(1, std::memory_order_relaxed);
                    return;
                }
            }
        }
        return;
    case IR::Opcode::FPNeg32:
        if (FoldWhenAllImmediates(inst, [](f32 a) { return -a; })) {
            return;
        }
        if (IR::Inst* const src{inst.Arg(0).TryInstRecursive()};
            src && src->GetOpcode() == IR::Opcode::FPNeg32) {
            inst.ReplaceUsesWith(src->Arg(0));
        }
        return;
    case IR::Opcode::FPAdd32:
        FoldFPAdd32(block, inst);
        return;
    case IR::Opcode::FPAbs16:
        if (IR::Inst* const src{inst.Arg(0).TryInstRecursive()}; src) {
            if (src->GetOpcode() == IR::Opcode::FPAbs16) {
                inst.ReplaceUsesWith(inst.Arg(0));
            } else if (src->GetOpcode() == IR::Opcode::FPNeg16) {
                inst.SetArg(0, src->Arg(0));
            }
        }
        return;
    case IR::Opcode::FPNeg16:
        if (IR::Inst* const src{inst.Arg(0).TryInstRecursive()};
            src && src->GetOpcode() == IR::Opcode::FPNeg16) {
            inst.ReplaceUsesWith(src->Arg(0));
        }
        return;
    case IR::Opcode::FPAdd16: {
        const auto add_ctrl{inst.Flags<IR::FpControl>()};
        if (!add_ctrl.no_contraction && !inst.HasAssociatedPseudoOperation()) {
            for (size_t i = 0; i < 2; ++i) {
                IR::Inst* const mul{inst.Arg(i).TryInstRecursive()};
                if (!mul || mul->GetOpcode() != IR::Opcode::FPMul16 ||
                    mul->HasAssociatedPseudoOperation() ||
                    mul->Flags<IR::FpControl>().no_contraction) {
                    continue;
                }
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                inst.ReplaceUsesWith(ir.FPFma(IR::F16{mul->Arg(0)}, IR::F16{mul->Arg(1)},
                                              IR::F16{inst.Arg(1 - i)}, add_ctrl));
                return;
            }
        }
        return;
    }
    case IR::Opcode::FPFma32:
        return FoldFPFma32(inst);
    case IR::Opcode::FPExp2:
        return FoldFPExp2(block, inst);
    case IR::Opcode::FPRecip32:
        return FoldFPRecip32(block, inst, stage, in_block);
    case IR::Opcode::FPOrdGreaterThan32:
    case IR::Opcode::FPOrdLessThan32:
        // MAIN-V4-4: Sqrt(x) > +-0 <=> x > +-0 (x > 0: sqrt > 0; x == +-0: +-0; x < 0 / NaN:
        // NaN, ordered compare false; x == +inf: +inf). Same for 0 < Sqrt(x).
        if (Shader::W79CseSfuOrderEnabled() && !inst.HasAssociatedPseudoOperation()) {
            const bool gt{inst.GetOpcode() == IR::Opcode::FPOrdGreaterThan32};
            const size_t zero_idx{gt ? 1U : 0U};
            const IR::Value zero{inst.Arg(zero_idx).Resolve()};
            if (zero.IsImmediate() && zero.Type() == IR::Type::F32 && zero.F32() == 0.0f) {
                IR::Inst* const sq{inst.Arg(1 - zero_idx).Resolve().TryInstRecursive()};
                if (sq && sq->GetOpcode() == IR::Opcode::FPSqrt &&
                    !sq->HasAssociatedPseudoOperation()) {
                    inst.SetArg(1 - zero_idx, sq->Arg(0));
                }
            }
        }
        return;
    case IR::Opcode::FPMul32:
        return FoldFPMul32(block, inst, stage, in_block);
    case IR::Opcode::LogicalAnd:
        return FoldLogicalAnd(inst);
    case IR::Opcode::LogicalOr:
        return FoldLogicalOr(inst);
    case IR::Opcode::LogicalNot:
        return FoldLogicalNot(inst);
    case IR::Opcode::SLessThan:
        FoldWhenAllImmediates(inst, [](s32 a, s32 b) { return a < b; });
        return;
    case IR::Opcode::ULessThan:
        FoldWhenAllImmediates(inst, [](u32 a, u32 b) { return a < b; });
        return;
    case IR::Opcode::SLessThanEqual:
        FoldWhenAllImmediates(inst, [](s32 a, s32 b) { return a <= b; });
        return;
    case IR::Opcode::ULessThanEqual:
        FoldWhenAllImmediates(inst, [](u32 a, u32 b) { return a <= b; });
        return;
    case IR::Opcode::SGreaterThan:
        FoldWhenAllImmediates(inst, [](s32 a, s32 b) { return a > b; });
        return;
    case IR::Opcode::UGreaterThan:
        FoldWhenAllImmediates(inst, [](u32 a, u32 b) { return a > b; });
        return;
    case IR::Opcode::SGreaterThanEqual:
        FoldWhenAllImmediates(inst, [](s32 a, s32 b) { return a >= b; });
        return;
    case IR::Opcode::UGreaterThanEqual:
        FoldWhenAllImmediates(inst, [](u32 a, u32 b) { return a >= b; });
        return;
    case IR::Opcode::IEqual:
        if (FoldWhenAllImmediates(inst, [](u32 a, u32 b) { return a == b; })) {
            return;
        }
        if (!inst.HasAssociatedPseudoOperation() && inst.Arg(0).Resolve() == inst.Arg(1).Resolve()) {
            inst.ReplaceUsesWith(IR::Value{true});
        }
        return;
    case IR::Opcode::INotEqual:
        if (FoldWhenAllImmediates(inst, [](u32 a, u32 b) { return a != b; })) {
            return;
        }
        if (!inst.HasAssociatedPseudoOperation() && inst.Arg(0).Resolve() == inst.Arg(1).Resolve()) {
            inst.ReplaceUsesWith(IR::Value{false});
        }
        return;
    case IR::Opcode::BitwiseAnd32:
        return FoldBitwiseAnd32(block, inst);
    case IR::Opcode::BitwiseOr32:
        return FoldBitwiseOr32(inst);
    case IR::Opcode::BitwiseXor32:
        return FoldBitwiseXor32(inst);
    case IR::Opcode::BitwiseNot32:
        if (FoldWhenAllImmediates(inst, [](u32 a) { return ~a; })) {
            return;
        }
        if (!inst.HasAssociatedPseudoOperation()) {
            if (IR::Inst* const inner{inst.Arg(0).TryInstRecursive()};
                inner && inner->GetOpcode() == IR::Opcode::BitwiseNot32) {
                inst.ReplaceUsesWith(inner->Arg(0));
            }
        }
        return;
    case IR::Opcode::BitFieldUExtract:
        if (FoldWhenAllImmediates(inst, [](u32 base, u32 shift, u32 count) {
                if (static_cast<size_t>(shift) + static_cast<size_t>(count) > 32) {
                    throw LogicError("Undefined result in {}({}, {}, {})", IR::Opcode::BitFieldUExtract,
                                     base, shift, count);
                }
                return (base >> shift) & ((1U << count) - 1);
            })) {
            return;
        }
        if (!inst.HasAssociatedPseudoOperation() && inst.Arg(1).IsImmediate() && inst.Arg(2).IsImmediate()) {
            u32 shift{inst.Arg(1).U32()};
            u32 count{inst.Arg(2).U32()};
            if (count == 0U) {
                inst.ReplaceUsesWith(IR::Value{0U});
                return;
            }
            if (shift == 0U && count == 32U) {
                inst.ReplaceUsesWith(inst.Arg(0));
                return;
            }
            if (Shader::W73W64ShflLdsEnabled() && shift <= 32U && count <= 32U &&
                shift + count <= 32U) {
                for (int step = 0; step < 8; ++step) {
                    IR::Inst* const bfi{inst.Arg(0).TryInstRecursive()};
                    if (!bfi || bfi->GetOpcode() != IR::Opcode::BitFieldInsert ||
                        !bfi->Arg(2).IsImmediate() || !bfi->Arg(3).IsImmediate()) {
                        break;
                    }
                    const u32 off1{bfi->Arg(2).U32()};
                    const u32 bits1{bfi->Arg(3).U32()};
                    if (bits1 == 0U || bits1 > 32U || off1 > 32U || off1 + bits1 > 32U) {
                        break;
                    }
                    if (shift + count <= off1 || off1 + bits1 <= shift) {
                        // Disjoint range: peel inner BitFieldInsert cleanly
                        inst.SetArg(0, bfi->Arg(0));
                        continue;
                    }
                    if (shift >= off1 && shift + count <= off1 + bits1) {
                        // Contained range: redirect directly to inserted source
                        const u32 new_off{shift - off1};
                        if (new_off == 0U && HasUpperBitsZero(bfi->Arg(1), count)) {
                            inst.ReplaceUsesWith(bfi->Arg(1));
                            return;
                        }
                        inst.SetArg(0, bfi->Arg(1));
                        inst.SetArg(1, IR::Value{new_off});
                        shift = new_off;
                    }
                    break;
                }
                if (FoldWhenAllImmediates(inst, [](u32 base, u32 sh, u32 cnt) {
                        if (cnt == 32U && sh == 0U) {
                            return base;
                        }
                        return static_cast<u32>((base >> sh) & ((1ULL << cnt) - 1ULL));
                    })) {
                    return;
                }
            }
            if (IR::Inst* const inner{inst.Arg(0).TryInstRecursive()};
                inner && inner->GetOpcode() == IR::Opcode::BitFieldUExtract &&
                inner->Arg(1).IsImmediate() && inner->Arg(2).IsImmediate()) {
                const u32 s1{inner->Arg(1).U32()};
                const u32 c1{inner->Arg(2).U32()};
                if (shift >= c1) {
                    inst.ReplaceUsesWith(IR::Value{0U});
                } else {
                    inst.SetArg(0, inner->Arg(0));
                    inst.SetArg(1, IR::Value{s1 + shift});
                    inst.SetArg(2, IR::Value{std::min(count, c1 - shift)});
                }
                return;
            }
            if (W69PostCpCseEnabled() && shift == 0U && count >= 8U && count <= 32U) {
                if (IR::Inst* const src{inst.Arg(0).TryInstRecursive()}; src) {
                    switch (src->GetOpcode()) {
                    case IR::Opcode::LoadGlobalU8:
                    case IR::Opcode::LoadStorageU8:
                    case IR::Opcode::LoadSharedU8:
                    case IR::Opcode::GetCbufU8:
                        inst.ReplaceUsesWith(inst.Arg(0));
                        return;
                    case IR::Opcode::LoadGlobalS8:
                    case IR::Opcode::LoadStorageS8:
                    case IR::Opcode::LoadSharedS8:
                    case IR::Opcode::GetCbufS8: {
                        bool single_use_chain{src->UseCount() == 1 &&
                                              !src->HasAssociatedPseudoOperation()};
                        IR::Value cur_v{inst.Arg(0)};
                        while (single_use_chain && cur_v.IsIdentity()) {
                            if (cur_v.Inst()->UseCount() != 1) {
                                single_use_chain = false;
                                break;
                            }
                            cur_v = cur_v.Inst()->Arg(0);
                        }
                        if (count == 8U && single_use_chain) {
                            IR::Opcode u8_op{};
                            switch (src->GetOpcode()) {
                            case IR::Opcode::LoadGlobalS8:
                                u8_op = IR::Opcode::LoadGlobalU8;
                                break;
                            case IR::Opcode::LoadStorageS8:
                                u8_op = IR::Opcode::LoadStorageU8;
                                break;
                            case IR::Opcode::LoadSharedS8:
                                u8_op = IR::Opcode::LoadSharedU8;
                                break;
                            case IR::Opcode::GetCbufS8:
                                u8_op = IR::Opcode::GetCbufU8;
                                break;
                            default:
                                break;
                            }
                            src->ReplaceOpcode(u8_op);
                            inst.ReplaceUsesWith(IR::Value{src});
                            return;
                        }
                        break;
                    }
                    default:
                        break;
                    }
                }
            }
            if ((W59IrOptEnabled() || Shader::W78VsXmadSparseEnabled() ||
                 Shader::W82VsXmadZeroBranchEnabled()) &&
                shift == 16U && count == 16U && FoldShiftedHalvesCarry(block, inst, inst.Arg(0))) {
                if (Shader::W82VsXmadZeroBranchEnabled()) {
                    Shader::GetW82Ir3Stats().xmad_vs.fetch_add(1, std::memory_order_relaxed);
                }
                return;
            }
        }
        return;
    case IR::Opcode::BitFieldSExtract:
        FoldWhenAllImmediates(inst, [](s32 base, u32 shift, u32 count) {
            const size_t back_shift{static_cast<size_t>(shift) + static_cast<size_t>(count)};
            const size_t left_shift{32 - back_shift};
            const size_t right_shift{static_cast<size_t>(32 - count)};
            if (back_shift > 32 || left_shift >= 32 || right_shift >= 32) {
                throw LogicError("Undefined result in {}({}, {}, {})", IR::Opcode::BitFieldSExtract,
                                 base, shift, count);
            }
            return static_cast<u32>((base << left_shift) >> right_shift);
        });
        return;
    case IR::Opcode::BitFieldInsert:
        if (FoldWhenAllImmediates(inst, [](u32 base, u32 insert, u32 offset, u32 bits) {
            if (bits >= 32 || offset >= 32) {
                throw LogicError("Undefined result in {}({}, {}, {}, {})",
                                 IR::Opcode::BitFieldInsert, base, insert, offset, bits);
            }
            return (base & ~(~(~0u << bits) << offset)) | (insert << offset);
        })) {
            return;
        }
        if (inst.Arg(2).IsImmediate() && inst.Arg(3).IsImmediate()) {
            const u32 offset{inst.Arg(2).U32()};
            const u32 bits{inst.Arg(3).U32()};
            if (bits == 0U) {
                inst.ReplaceUsesWith(inst.Arg(0));
            } else if (offset == 0U && bits == 32U) {
                inst.ReplaceUsesWith(inst.Arg(1));
            } else if (Shader::W73W64ShflLdsEnabled() && bits <= 32U && offset <= 32U &&
                       offset + bits <= 32U && !inst.HasAssociatedPseudoOperation()) {
                for (int step = 0; step < 8; ++step) {
                    IR::Inst* const inner{inst.Arg(0).TryInstRecursive()};
                    if (!inner || inner->GetOpcode() != IR::Opcode::BitFieldInsert ||
                        !inner->Arg(2).IsImmediate() || !inner->Arg(3).IsImmediate()) {
                        break;
                    }
                    const u32 off1{inner->Arg(2).U32()};
                    const u32 bits1{inner->Arg(3).U32()};
                    if (bits1 == 0U || bits1 > 32U || off1 > 32U || off1 + bits1 > 32U) {
                        break;
                    }
                    if (offset <= off1 && offset + bits >= off1 + bits1) {
                        inst.SetArg(0, inner->Arg(0));
                        continue;
                    }
                    break;
                }
                if (inst.Arg(0).IsImmediate() && inst.Arg(0).U32() == 0U && offset == 0U) {
                    IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                    inst.ReplaceUsesWith(ir.BitFieldExtract(IR::U32{inst.Arg(1)}, ir.Imm32(0U), ir.Imm32(bits), false));
                }
            } else if (inst.Arg(0).IsImmediate() && inst.Arg(0).U32() == 0U && offset == 0U) {
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                inst.ReplaceUsesWith(ir.BitFieldExtract(IR::U32{inst.Arg(1)}, ir.Imm32(0U), ir.Imm32(bits), false));
            }
        }
        return;
    case IR::Opcode::CompositeExtractU32x2:
        if (!c3_spec_words.empty() && !inst.HasAssociatedPseudoOperation() &&
            inst.Arg(1).IsImmediate()) {
            const IR::Inst* const vec_src{inst.Arg(0).TryInstRecursive()};
            if (vec_src && vec_src->GetOpcode() == IR::Opcode::GetCbufU32x2 &&
                vec_src->Arg(0).IsImmediate() && vec_src->Arg(0).U32() == 3U &&
                vec_src->Arg(1).IsImmediate()) {
                const u32 lane{inst.Arg(1).U32()};
                if (lane < 2U) {
                    const u32 word_off{vec_src->Arg(1).U32() + lane * 4U};
                    if (const auto word = LookupC3SpecWord(c3_spec_words, word_off)) {
                        inst.ReplaceUsesWith(IR::Value{*word});
                        return;
                    }
                }
            }
        }
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructU32x2,
                                    IR::Opcode::CompositeInsertU32x2);
    case IR::Opcode::CompositeExtractU32x3:
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructU32x3,
                                    IR::Opcode::CompositeInsertU32x3);
    case IR::Opcode::CompositeExtractU32x4:
        if (!c3_spec_words.empty() && !inst.HasAssociatedPseudoOperation() &&
            inst.Arg(1).IsImmediate()) {
            const IR::Inst* const vec_src{inst.Arg(0).TryInstRecursive()};
            if (vec_src && vec_src->GetOpcode() == IR::Opcode::GetCbufU32x4 &&
                vec_src->Arg(0).IsImmediate() && vec_src->Arg(0).U32() == 3U &&
                vec_src->Arg(1).IsImmediate()) {
                const u32 lane{inst.Arg(1).U32()};
                if (lane < 4U) {
                    const u32 word_off{vec_src->Arg(1).U32() + lane * 4U};
                    if (const auto word = LookupC3SpecWord(c3_spec_words, word_off)) {
                        inst.ReplaceUsesWith(IR::Value{*word});
                        return;
                    }
                }
            }
        }
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructU32x4,
                                    IR::Opcode::CompositeInsertU32x4);
    case IR::Opcode::CompositeExtractF32x2:
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructF32x2,
                                    IR::Opcode::CompositeInsertF32x2);
    case IR::Opcode::CompositeExtractF32x3:
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructF32x3,
                                    IR::Opcode::CompositeInsertF32x3);
    case IR::Opcode::CompositeExtractF32x4:
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructF32x4,
                                    IR::Opcode::CompositeInsertF32x4);
    case IR::Opcode::CompositeExtractF16x2:
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructF16x2,
                                    IR::Opcode::CompositeInsertF16x2);
    case IR::Opcode::CompositeExtractF16x3:
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructF16x3,
                                    IR::Opcode::CompositeInsertF16x3);
    case IR::Opcode::CompositeExtractF16x4:
        return FoldCompositeExtract(inst, IR::Opcode::CompositeConstructF16x4,
                                    IR::Opcode::CompositeInsertF16x4);
    case IR::Opcode::FSwizzleAdd:
        return FoldFSwizzleAdd(block, inst);
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
        if (TryFoldC1ConstBuffer(env, block, inst)) {
            break;
        }
        TryFoldC3SpecCbuf(inst, c3_spec_words);
        break;
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
        TryFoldC1ConstBuffer(env, block, inst);
        break;
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32:
        if (TryFoldC1ConstBuffer(env, block, inst)) {
            break;
        }
        if (TryFoldC3SpecCbuf(inst, c3_spec_words)) {
            break;
        }
        if (env.HasHLEMacroState()) {
            FoldConstBuffer(env, block, inst);
        }
        if (env.IsProprietaryDriver()) {
            FoldDriverConstBuffer(env, block, inst, 1);
        }
        break;
    case IR::Opcode::BindlessImageSampleImplicitLod:
    case IR::Opcode::BoundImageSampleImplicitLod:
    case IR::Opcode::ImageSampleImplicitLod:
        FoldImageSampleImplicitLod(block, inst);
        break;
    case IR::Opcode::ConvertF16F32: {
        IR::Inst* const src{inst.Arg(0).TryInstRecursive()};
        if (src && src->GetOpcode() == IR::Opcode::ConvertF32F16) {
            inst.ReplaceUsesWith(src->Arg(0));
            break;
        }
        if (src && (src->GetOpcode() == IR::Opcode::FPMin32 ||
                    src->GetOpcode() == IR::Opcode::FPMax32)) {
            const auto is_f16_src = [](const IR::Value& v) -> bool {
                if (const IR::Inst* i = v.TryInstRecursive()) {
                    return i->GetOpcode() == IR::Opcode::ConvertF32F16;
                }
                if (!v.IsImmediate()) return false;
                const f32 f{v.F32()};
                const u32 bits{std::bit_cast<u32>(f)};
                const u32 exp{(bits >> 23) & 0xFFU};
                const u32 mant{bits & 0x7FFFFFU};
                return (bits & 0x7FFFFFFFU) == 0U || (exp == 0xFFU && mant == 0U) ||
                       (exp >= 113U && exp <= 142U && (mant & 0x1FFFU) == 0U);
            };
            if ((src->Arg(0).TryInstRecursive() || src->Arg(1).TryInstRecursive()) &&
                is_f16_src(src->Arg(0)) && is_f16_src(src->Arg(1))) {
                IR::IREmitter ir{block, IR::Block::InstructionList::s_iterator_to(inst)};
                const auto to_f16 = [&](const IR::Value& v) -> IR::F16 {
                    if (IR::Inst* i = v.TryInstRecursive()) return IR::F16{i->Arg(0)};
                    return ir.FPConvert(16, IR::F32{v});
                };
                const IR::F16 a{to_f16(src->Arg(0))};
                const IR::F16 b{to_f16(src->Arg(1))};
                inst.ReplaceUsesWith(src->GetOpcode() == IR::Opcode::FPMin32 ? ir.FPMin(a, b)
                                                                             : ir.FPMax(a, b));
            }
        }
        break;
    }
    default:
        break;
    }
}

} // Anonymous namespace

void ConstantPropagationPass(Environment& env, IR::Program& program, bool fold_carry_add,
                             std::span<const std::pair<u16, u32>> c3_spec_words) {
    FoldInvariantPhiCycles(program);
    const bool track_block{(program.stage == Stage::Fragment && Shader::W72PbrSfuEnabled()) ||
                           ((program.stage == Stage::Compute || program.stage == Stage::Mesh ||
                             program.stage == Stage::Task) &&
                            Shader::W76CsSfuOptEnabled()) ||
                           (IsW79SfuStage(program.stage) &&
                            (Shader::W79GgxSfuEnabled() || Shader::W79CseSfuOrderEnabled()))};
    std::unordered_set<const IR::Inst*> in_block;
    const auto end{program.post_order_blocks.rend()};
    for (auto it = program.post_order_blocks.rbegin(); it != end; ++it) {
        IR::Block* const block{*it};
        in_block.clear();
        if (track_block) {
            for (const IR::Inst& inst : block->Instructions()) {
                in_block.insert(&inst);
            }
        }
        for (IR::Inst& inst : block->Instructions()) {
            ConstantPropagation(env, *block, inst, fold_carry_add, program.stage, in_block,
                                c3_spec_words);
        }
    }
}

} // namespace Shader::Optimization
