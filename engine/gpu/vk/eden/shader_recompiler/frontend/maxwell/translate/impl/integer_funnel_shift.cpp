// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>

#include "common/bit_field.h"
#include "common/common_types.h"
#include "shader_recompiler/frontend/maxwell/translate/impl/impl.h"

namespace Shader::Maxwell {
namespace {
enum class MaxShift : u64 {
    U32,
    Undefined,
    U64,
    S64,
};

IR::U64 PackedShift(IR::IREmitter& ir, const IR::U64& packed_int, const IR::U32& safe_shift,
                    bool right_shift, bool is_signed) {
    if (!right_shift) {
        return ir.ShiftLeftLogical(packed_int, safe_shift);
    }
    if (is_signed) {
        return ir.ShiftRightArithmetic(packed_int, safe_shift);
    }
    return ir.ShiftRightLogical(packed_int, safe_shift);
}

void SHF(TranslatorVisitor& v, u64 insn, const IR::U32& shift, const IR::U32& high_bits,
         bool right_shift) {
    union {
        u64 insn;
        BitField<0, 8, IR::Reg> dest_reg;
        BitField<8, 8, IR::Reg> lo_bits_reg;
        BitField<37, 2, MaxShift> max_shift;
        BitField<47, 1, u64> cc;
        BitField<48, 2, u64> x_mode;
        BitField<50, 1, u64> wrap;
    } const shf{insn};

    if (shf.cc != 0) {
        throw NotImplementedException("SHF CC");
    }
    if (shf.x_mode != 0) {
        throw NotImplementedException("SHF X Mode");
    }
    if (shf.max_shift == MaxShift::Undefined) {
        throw NotImplementedException("SHF Use of undefined MaxShift value");
    }
    const IR::U32 low_bits{v.X(shf.lo_bits_reg)};
    const bool is_u32{shf.max_shift == MaxShift::U32};
    const bool is_signed{shf.max_shift == MaxShift::S64};

    if (shift.IsImmediate()) {
        const u32 raw_shift{shift.U32()};
        IR::U32 result;
        if (is_u32) {
            const u32 s{shf.wrap != 0 ? (raw_shift & 31U) : (std::min)(raw_shift, 32U)};
            if (s == 0U) {
                result = right_shift ? low_bits : high_bits;
            } else if (s == 32U) {
                result = right_shift ? high_bits : low_bits;
            } else if (right_shift) {
                result = v.ir.BitwiseOr(v.ir.ShiftRightLogical(low_bits, v.ir.Imm32(s)),
                                        v.ir.ShiftLeftLogical(high_bits, v.ir.Imm32(32U - s)));
            } else {
                result = v.ir.BitwiseOr(v.ir.ShiftLeftLogical(high_bits, v.ir.Imm32(s)),
                                        v.ir.ShiftRightLogical(low_bits, v.ir.Imm32(32U - s)));
            }
        } else {
            const u32 s{shf.wrap != 0 ? (raw_shift & 63U) : (std::min)(raw_shift, 63U)};
            if (s == 0U) {
                result = right_shift ? low_bits : high_bits;
            } else if (s < 32U) {
                result = right_shift
                             ? v.ir.BitwiseOr(v.ir.ShiftRightLogical(low_bits, v.ir.Imm32(s)),
                                              v.ir.ShiftLeftLogical(high_bits, v.ir.Imm32(32U - s)))
                             : v.ir.BitwiseOr(v.ir.ShiftLeftLogical(high_bits, v.ir.Imm32(s)),
                                              v.ir.ShiftRightLogical(low_bits, v.ir.Imm32(32U - s)));
            } else {
                const u32 s31{s - 32U};
                if (s31 == 0U) {
                    result = right_shift ? high_bits : low_bits;
                } else {
                    result = right_shift ? (is_signed ? v.ir.ShiftRightArithmetic(high_bits, v.ir.Imm32(s31))
                                                      : v.ir.ShiftRightLogical(high_bits, v.ir.Imm32(s31)))
                                         : v.ir.ShiftLeftLogical(low_bits, v.ir.Imm32(s31));
                }
            }
        }
        v.X(shf.dest_reg, result);
        return;
    }

    const auto funnel_31 = [&](const IR::U32& s31) -> IR::U32 {
        const IR::U32 inv{v.ir.ISub(v.ir.Imm32(31), s31)};
        if (right_shift) {
            const IR::U32 lo_part{v.ir.ShiftRightLogical(low_bits, s31)};
            const IR::U32 hi_part{
                v.ir.ShiftLeftLogical(v.ir.ShiftLeftLogical(high_bits, v.ir.Imm32(1)), inv)};
            return v.ir.BitwiseOr(lo_part, hi_part);
        } else {
            const IR::U32 hi_part{v.ir.ShiftLeftLogical(high_bits, s31)};
            const IR::U32 lo_part{
                v.ir.ShiftRightLogical(v.ir.ShiftRightLogical(low_bits, v.ir.Imm32(1)), inv)};
            return v.ir.BitwiseOr(hi_part, lo_part);
        }
    };

    IR::U32 result;
    if (is_u32) {
        const IR::U32 s31{v.ir.BitwiseAnd(shift, v.ir.Imm32(31))};
        const IR::U32 lo_res{funnel_31(s31)};
        if (shf.wrap != 0) {
            result = lo_res;
        } else {
            const IR::U1 ge32{v.ir.IGreaterThanEqual(shift, v.ir.Imm32(32), false)};
            result = IR::U32{v.ir.Select(ge32, right_shift ? high_bits : low_bits, lo_res)};
        }
    } else {
        const IR::U32 s{shf.wrap != 0 ? v.ir.BitwiseAnd(shift, v.ir.Imm32(63))
                                      : v.ir.UMin(shift, v.ir.Imm32(63))};
        const IR::U32 s31{v.ir.BitwiseAnd(s, v.ir.Imm32(31))};
        const IR::U32 lo_res{funnel_31(s31)};
        const IR::U32 hi_res{right_shift ? (is_signed ? v.ir.ShiftRightArithmetic(high_bits, s31)
                                                      : v.ir.ShiftRightLogical(high_bits, s31))
                                         : v.ir.ShiftLeftLogical(low_bits, s31)};
        const IR::U1 ge32{v.ir.IGreaterThanEqual(s, v.ir.Imm32(32), false)};
        result = IR::U32{v.ir.Select(ge32, hi_res, lo_res)};
    }
    v.X(shf.dest_reg, result);
}
} // Anonymous namespace

void TranslatorVisitor::SHF_l_reg(u64 insn) {
    SHF(*this, insn, GetReg20(insn), GetReg39(insn), false);
}

void TranslatorVisitor::SHF_l_imm(u64 insn) {
    SHF(*this, insn, GetImm20(insn), GetReg39(insn), false);
}

void TranslatorVisitor::SHF_r_reg(u64 insn) {
    SHF(*this, insn, GetReg20(insn), GetReg39(insn), true);
}

void TranslatorVisitor::SHF_r_imm(u64 insn) {
    SHF(*this, insn, GetImm20(insn), GetReg39(insn), true);
}

} // namespace Shader::Maxwell
