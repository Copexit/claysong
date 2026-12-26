// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"

namespace Shader::Backend::SPIRV {

Id EmitSelectU1(EmitContext& ctx, Id cond, Id true_value, Id false_value) {
    return ctx.OpSelect(ctx.U1, cond, true_value, false_value);
}

Id EmitSelectU8(EmitContext&, Id, Id, Id) {
    throw NotImplementedException("SPIR-V Instruction");
}

Id EmitSelectU16(EmitContext& ctx, Id cond, Id true_value, Id false_value) {
    return ctx.OpSelect(ctx.U16, cond, true_value, false_value);
}

Id EmitSelectU32(EmitContext& ctx, const IR::Value& cond_val, const IR::Value& true_val,
                 const IR::Value& false_val) {
    const IR::Value t_val{true_val.Resolve()};
    const IR::Value f_val{false_val.Resolve()};
    if (t_val.IsImmediate() && t_val.U32() == 1U && f_val.IsImmediate() && f_val.U32() == 0U) {
        if (W66IrOptEnabled()) {
            if (const IR::Inst* const cond_inst{cond_val.TryInstRecursive()}) {
                if (const auto it = ctx.carry_inst_to_u32.find(cond_inst);
                    it != ctx.carry_inst_to_u32.end()) {
                    return it->second;
                }
            }
        }
        const Id cond{ctx.Def(cond_val)};
        if (Sirit::ValidId(cond)) {
            if (const auto it = ctx.carry_bool_to_u32.find(cond.value);
                it != ctx.carry_bool_to_u32.end()) {
                return it->second;
            }
        }
        return ctx.OpSelect(ctx.U32[1], cond, ctx.Def(true_val), ctx.Def(false_val));
    }
    return ctx.OpSelect(ctx.U32[1], ctx.Def(cond_val), ctx.Def(true_val), ctx.Def(false_val));
}

Id EmitSelectU64(EmitContext& ctx, Id cond, Id true_value, Id false_value) {
    return ctx.OpSelect(ctx.U64, cond, true_value, false_value);
}

Id EmitSelectF16(EmitContext& ctx, Id cond, Id true_value, Id false_value) {
    return ctx.OpSelect(ctx.F16[1], cond, true_value, false_value);
}

Id EmitSelectF32(EmitContext& ctx, Id cond, Id true_value, Id false_value) {
    return ctx.OpSelect(ctx.F32[1], cond, true_value, false_value);
}

Id EmitSelectF64(EmitContext& ctx, Id cond, Id true_value, Id false_value) {
    return ctx.OpSelect(ctx.F64[1], cond, true_value, false_value);
}

} // namespace Shader::Backend::SPIRV
