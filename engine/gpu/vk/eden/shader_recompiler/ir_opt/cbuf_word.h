// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <algorithm>
#include <array>
#include <bit>
#include <optional>

#include "shader_recompiler/frontend/ir/ir_emitter.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/shader_info.h"

namespace Shader::Optimization {

struct MatchedCbufWord {
    u32 binding{};
    u32 byte_offset{};

    bool operator==(const MatchedCbufWord&) const noexcept = default;
};

[[nodiscard]] inline std::optional<MatchedCbufWord> MatchCbufWord(const IR::Value& raw) {
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        return std::nullopt;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst || inst->HasAssociatedPseudoOperation()) {
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::GetCbufU32) {
        const IR::Value b{inst->Arg(0).Resolve()};
        const IR::Value off{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && off.IsImmediate()) {
            return MatchedCbufWord{b.U32(), off.U32() & ~3U};
        }
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::CompositeExtractU32x2) {
        const IR::Value vec_val{inst->Arg(0).Resolve()};
        const IR::Value idx_val{inst->Arg(1).Resolve()};
        if (!idx_val.IsImmediate() || idx_val.U32() >= 2U) {
            return std::nullopt;
        }
        if (const IR::Inst* const vec = vec_val.TryInstRecursive();
            vec && vec->GetOpcode() == IR::Opcode::GetCbufU32x2 &&
            !vec->HasAssociatedPseudoOperation()) {
            const IR::Value b{vec->Arg(0).Resolve()};
            const IR::Value base{vec->Arg(1).Resolve()};
            if (b.IsImmediate() && base.IsImmediate() && (base.U32() & 7U) == 0U) {
                return MatchedCbufWord{b.U32(), base.U32() + idx_val.U32() * 4U};
            }
        }
    }
    if (inst->GetOpcode() == IR::Opcode::CompositeExtractU32x4) {
        const IR::Value vec_val{inst->Arg(0).Resolve()};
        const IR::Value idx_val{inst->Arg(1).Resolve()};
        if (!idx_val.IsImmediate() || idx_val.U32() >= 4U) {
            return std::nullopt;
        }
        if (const IR::Inst* const vec = vec_val.TryInstRecursive();
            vec && vec->GetOpcode() == IR::Opcode::GetCbufU32x4 &&
            !vec->HasAssociatedPseudoOperation()) {
            const IR::Value b{vec->Arg(0).Resolve()};
            const IR::Value base{vec->Arg(1).Resolve()};
            if (b.IsImmediate() && base.IsImmediate() && (base.U32() & 15U) == 0U) {
                return MatchedCbufWord{b.U32(), base.U32() + idx_val.U32() * 4U};
            }
        }
    }
    return std::nullopt;
}

[[nodiscard]] inline bool SameScalarOrCbuf(const IR::Value& a, const IR::Value& b) {
    const IR::Value ra{a.Resolve()};
    const IR::Value rb{b.Resolve()};
    if (ra == rb) {
        return true;
    }
    if (!ra.IsImmediate() && !rb.IsImmediate() && ra.InstRecursive() == rb.InstRecursive()) {
        return true;
    }
    if (const auto ca = MatchCbufWord(ra), cb = MatchCbufWord(rb); ca && cb) {
        return *ca == *cb;
    }
    return false;
}

struct FlattenedAdd32 {
    std::array<IR::Value, 12> terms{};
    size_t num_terms{};
    u32 const_sum{};
};

[[nodiscard]] inline bool FlattenIAdd32Tree(const IR::Value& raw, FlattenedAdd32& out,
                                            int depth = 0) {
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        out.const_sum += v.U32();
        return true;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (depth < 6 && inst && inst->GetOpcode() == IR::Opcode::IAdd32) {
        return FlattenIAdd32Tree(inst->Arg(0), out, depth + 1) &&
               FlattenIAdd32Tree(inst->Arg(1), out, depth + 1);
    }
    if (out.num_terms >= out.terms.size()) {
        return false;
    }
    out.terms[out.num_terms++] = v;
    return true;
}

[[nodiscard]] inline IR::Value RebuildSumExcludingOrMasking(IR::IREmitter& ir,
                                                           const FlattenedAdd32& flat,
                                                           size_t match_idx, u32 keep_low_mask) {
    IR::U32 acc;
    bool has_acc{false};
    const auto append = [&](const IR::U32& val) {
        if (!has_acc) {
            acc = val;
            has_acc = true;
        } else {
            acc = ir.IAdd(acc, val);
        }
    };
    if (keep_low_mask != 0U) {
        if (keep_low_mask == 0xFFFFFFFFU) {
            append(IR::U32{flat.terms[match_idx]});
        } else {
            append(ir.BitwiseAnd(IR::U32{flat.terms[match_idx]}, ir.Imm32(keep_low_mask)));
        }
    }
    for (size_t i = 0; i < flat.num_terms; ++i) {
        if (i != match_idx) {
            append(IR::U32{flat.terms[i]});
        }
    }
    if (flat.const_sum != 0U) {
        append(ir.Imm32(flat.const_sum));
    }
    return has_acc ? IR::Value{acc} : IR::Value{0U};
}

[[nodiscard]] inline u32 ImmediateAlignPow2(u32 c) noexcept {
    if (c == 0U) {
        return 64U;
    }
    return 1U << (std::min<u32>)(static_cast<u32>(std::countr_zero(c)), 6U);
}

[[nodiscard]] inline bool MatchesDescriptorCbuf(const IR::Value& v, const Info& info, u32 binding) {
    if (binding >= info.storage_buffers_descriptors.size()) {
        return false;
    }
    const auto w = MatchCbufWord(v);
    if (!w) {
        return false;
    }
    const auto& desc{info.storage_buffers_descriptors[binding]};
    return w->binding == desc.cbuf_index && w->byte_offset == (desc.cbuf_offset & ~3U);
}

[[nodiscard]] inline u32 ExprAlignPow2(const IR::Value& raw, const Info& info, u32 binding,
                                       u32 cbuf_align, bool ignore_desc_cbuf, bool& saw_desc_cbuf,
                                       int depth = 0) {
    if (depth > 6) {
        return 1U;
    }
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        return ImmediateAlignPow2(v.U32());
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return 1U;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::ShiftLeftLogical32:
        if (inst->Arg(1).IsImmediate()) {
            const u32 s{inst->Arg(1).U32()};
            return s < 32U ? (1U << (std::min<u32>)(s, 6U)) : 64U;
        }
        return 1U;
    case IR::Opcode::IMul32: {
        const u32 a{ExprAlignPow2(inst->Arg(0), info, binding, cbuf_align, ignore_desc_cbuf,
                                  saw_desc_cbuf, depth + 1)};
        const u32 b{ExprAlignPow2(inst->Arg(1), info, binding, cbuf_align, ignore_desc_cbuf,
                                  saw_desc_cbuf, depth + 1)};
        return (std::min<u32>)(64U, a * b);
    }
    case IR::Opcode::IAdd32: {
        const u32 a{ExprAlignPow2(inst->Arg(0), info, binding, cbuf_align, ignore_desc_cbuf,
                                  saw_desc_cbuf, depth + 1)};
        const u32 b{ExprAlignPow2(inst->Arg(1), info, binding, cbuf_align, ignore_desc_cbuf,
                                  saw_desc_cbuf, depth + 1)};
        return (std::min)(a, b);
    }
    case IR::Opcode::BitwiseAnd32: {
        for (size_t i = 0; i < 2; ++i) {
            if (!inst->Arg(i).IsImmediate()) {
                continue;
            }
            const u32 mask{inst->Arg(i).U32()};
            if (mask == 0U) {
                return 64U;
            }
            const IR::Value other{inst->Arg(1 - i)};
            if (mask == 63U && MatchesDescriptorCbuf(other, info, binding)) {
                saw_desc_cbuf = true;
                return ignore_desc_cbuf ? 64U : cbuf_align;
            }
            const u32 tz_align{
                1U << (std::min<u32>)(static_cast<u32>(std::countr_zero(mask)), 6U)};
            if (tz_align > 1U) {
                return tz_align;
            }
            if ((mask & (mask + 1U)) == 0U) {
                const u32 inner{ExprAlignPow2(other, info, binding, cbuf_align, ignore_desc_cbuf,
                                              saw_desc_cbuf, depth + 1)};
                const u32 keep_cap{(mask >= 63U) ? 64U : (mask + 1U)};
                return (std::min)(inner, keep_cap);
            }
        }
        return 1U;
    }
    default:
        if (MatchesDescriptorCbuf(v, info, binding)) {
            saw_desc_cbuf = true;
            return ignore_desc_cbuf ? 64U : cbuf_align;
        }
        return 1U;
    }
}

[[nodiscard]] inline std::array<u32, Info::MAX_SSBOS> ComputeSsboCbufAlignments(
    const IR::Program& program) {
    std::array<bool, Info::MAX_SSBOS> has_narrow{};
    std::array<bool, Info::MAX_SSBOS> has_aligned_8{};
    std::array<bool, Info::MAX_SSBOS> has_unaligned_8{};
    std::array<bool, Info::MAX_SSBOS> has_aligned_16{};
    std::array<bool, Info::MAX_SSBOS> has_unaligned_16{};

    const auto& blk_list{program.post_order_blocks.empty() ? program.blocks
                                                           : program.post_order_blocks};
    for (const IR::Block* const block : blk_list) {
        for (const IR::Inst& inst : block->Instructions()) {
            u32 size_bytes{0U};
            switch (inst.GetOpcode()) {
            case IR::Opcode::LoadStorageU8:
            case IR::Opcode::LoadStorageS8:
            case IR::Opcode::WriteStorageU8:
            case IR::Opcode::WriteStorageS8:
            case IR::Opcode::LoadStorageU16:
            case IR::Opcode::LoadStorageS16:
            case IR::Opcode::WriteStorageU16:
            case IR::Opcode::WriteStorageS16: {
                const IR::Value b{inst.Arg(0).Resolve()};
                if (b.IsImmediate() && b.U32() < Info::MAX_SSBOS) {
                    has_narrow[b.U32()] = true;
                }
                continue;
            }
            case IR::Opcode::LoadStorage64:
            case IR::Opcode::WriteStorage64:
                size_bytes = 8U;
                break;
            case IR::Opcode::LoadStorage128:
            case IR::Opcode::WriteStorage128:
                size_bytes = 16U;
                break;
            default:
                continue;
            }
            const IR::Value b_val{inst.Arg(0).Resolve()};
            if (!b_val.IsImmediate() || b_val.U32() >= Info::MAX_SSBOS) {
                continue;
            }
            const u32 b{b_val.U32()};
            FlattenedAdd32 flat{};
            if (!FlattenIAdd32Tree(inst.Arg(1), flat)) {
                if (size_bytes == 8U) {
                    has_unaligned_8[b] = true;
                } else {
                    has_unaligned_16[b] = true;
                }
                continue;
            }
            u32 non_cbuf_align{ImmediateAlignPow2(flat.const_sum)};
            bool saw_cbuf{false};
            for (size_t i = 0; i < flat.num_terms; ++i) {
                const u32 ta{ExprAlignPow2(flat.terms[i], program.info, b, 1U, true, saw_cbuf)};
                non_cbuf_align = (std::min)(non_cbuf_align, ta);
            }
            if (size_bytes == 16U) {
                if (saw_cbuf && non_cbuf_align >= 16U) {
                    has_aligned_16[b] = true;
                } else {
                    has_unaligned_16[b] = true;
                }
                if (saw_cbuf && non_cbuf_align >= 8U) {
                    has_aligned_8[b] = true;
                } else if (non_cbuf_align < 8U) {
                    has_unaligned_8[b] = true;
                }
            } else {
                if (saw_cbuf && non_cbuf_align >= 8U) {
                    has_aligned_8[b] = true;
                } else {
                    has_unaligned_8[b] = true;
                }
            }
        }
    }

    std::array<u32, Info::MAX_SSBOS> result{};
    for (u32 b = 0; b < Info::MAX_SSBOS; ++b) {
        if (has_narrow[b]) {
            result[b] = 1U;
        } else if (has_aligned_16[b] && !has_unaligned_16[b]) {
            result[b] = 16U;
        } else if (has_aligned_8[b] && !has_unaligned_8[b]) {
            result[b] = 8U;
        } else {
            result[b] = 4U;
        }
    }
    return result;
}

} // namespace Shader::Optimization
