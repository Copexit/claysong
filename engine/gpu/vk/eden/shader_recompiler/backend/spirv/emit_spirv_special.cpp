// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <utility>
#include <vector>

#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"

namespace Shader::Backend::SPIRV {
namespace {
void ConvertDepthMode(EmitContext& ctx) {
    const Id type{ctx.F32[1]};
    const Id position{ctx.OpLoad(ctx.F32[4], ctx.output_position)};
    const Id z{ctx.OpCompositeExtract(type, position, 2u)};
    const Id w{ctx.OpCompositeExtract(type, position, 3u)};
    const Id screen_depth{ctx.OpFMul(type, ctx.OpFAdd(type, z, w), ctx.Constant(type, 0.5f))};
    const Id vector{ctx.OpCompositeInsert(ctx.F32[4], screen_depth, position, 2u)};
    ctx.OpStore(ctx.output_position, vector);
}

/// Output variable and the unscaled value it held before ScaleNoPerspectiveOutputs.
using ScaledOutputs = std::vector<std::pair<Id, Id>>;

/// Write screen-linear generic outputs times Position.w (see RuntimeInfo::noperspective_outputs).
/// Returns the unscaled values so a geometry shader can restore them after EmitVertex.
ScaledOutputs ScaleNoPerspectiveOutputs(EmitContext& ctx) {
    ScaledOutputs saved;
    if (ctx.runtime_info.noperspective_outputs.none() || !Sirit::ValidId(ctx.output_position)) {
        return saved;
    }
    const Id position{ctx.OpLoad(ctx.F32[4], ctx.output_position)};
    const Id w{ctx.OpCompositeExtract(ctx.F32[1], position, 3u)};
    if (ctx.runtime_info.pack_varyings) {
        for (size_t loc = 0; loc < ctx.packed_output_vars.size(); ++loc) {
            if (!ctx.packed_noperspective_slots.test(loc) || !Sirit::ValidId(ctx.packed_output_vars[loc])) {
                continue;
            }
            const Id id{ctx.packed_output_vars[loc]};
            const Id type{ctx.F32[4]};
            const Id value{ctx.OpLoad(type, id)};
            const Id scaled{ctx.OpVectorTimesScalar(type, value, w)};
            ctx.OpStore(id, scaled);
            saved.emplace_back(id, value);
        }
        return saved;
    }
    for (size_t index = 0; index < ctx.output_generics.size(); ++index) {
        if (!ctx.runtime_info.noperspective_outputs.test(index)) {
            continue;
        }
        Id last{};
        for (const GenericElementInfo& element : ctx.output_generics[index]) {
            if (!Sirit::ValidId(element.id) || element.id.value == last.value ||
                element.num_components == 0) {
                continue;
            }
            last = element.id;
            const Id type{ctx.F32[element.num_components]};
            const Id value{ctx.OpLoad(type, element.id)};
            const Id scaled{element.num_components == 1 ? ctx.OpFMul(type, value, w)
                                                        : ctx.OpVectorTimesScalar(type, value, w)};
            ctx.OpStore(element.id, scaled);
            saved.emplace_back(element.id, value);
        }
    }
    return saved;
}

/// A geometry shader keeps its outputs between EmitVertex calls: restore the unscaled values.
void RestoreNoPerspectiveOutputs(EmitContext& ctx, const ScaledOutputs& saved) {
    for (const auto& [id, value] : saved) {
        ctx.OpStore(id, value);
    }
}

void SetFixedPipelinePointSize(EmitContext& ctx) {
    if (ctx.runtime_info.fixed_state_point_size) {
        const float point_size{*ctx.runtime_info.fixed_state_point_size};
        ctx.OpStore(ctx.output_point_size, ctx.Const(point_size));
    }
}

Id DefaultVarying(EmitContext& ctx, u32 num_components, u32 element, Id zero, Id one,
                  Id default_vector) {
    switch (num_components) {
    case 1:
        return element == 3 ? one : zero;
    case 2:
        return ctx.ConstantComposite(ctx.F32[2], zero, element + 1 == 3 ? one : zero);
    case 3:
        return ctx.ConstantComposite(ctx.F32[3], zero, zero, element + 2 == 3 ? one : zero);
    case 4:
        return default_vector;
    }
    throw InvalidArgument("Bad element");
}

Id ComparisonFunction(EmitContext& ctx, CompareFunction comparison, Id operand_1, Id operand_2) {
    switch (comparison) {
    case CompareFunction::Never:
        return ctx.false_value;
    case CompareFunction::Less:
        return ctx.OpFOrdLessThan(ctx.U1, operand_1, operand_2);
    case CompareFunction::Equal:
        return ctx.OpFOrdEqual(ctx.U1, operand_1, operand_2);
    case CompareFunction::LessThanEqual:
        return ctx.OpFOrdLessThanEqual(ctx.U1, operand_1, operand_2);
    case CompareFunction::Greater:
        return ctx.OpFOrdGreaterThan(ctx.U1, operand_1, operand_2);
    case CompareFunction::NotEqual:
        return ctx.OpFOrdNotEqual(ctx.U1, operand_1, operand_2);
    case CompareFunction::GreaterThanEqual:
        return ctx.OpFOrdGreaterThanEqual(ctx.U1, operand_1, operand_2);
    case CompareFunction::Always:
        return ctx.true_value;
    }
    throw InvalidArgument("Comparison function {}", comparison);
}

void AlphaTest(EmitContext& ctx) {
    if (!ctx.runtime_info.alpha_test_func) {
        return;
    }
    const auto comparison{*ctx.runtime_info.alpha_test_func};
    if (comparison == CompareFunction::Always) {
        return;
    }
    if (!Sirit::ValidId(ctx.frag_color[0])) {
        return;
    }

    const Id type{ctx.F32[1]};
    const Id rt0_color{ctx.OpLoad(ctx.F32[4], ctx.frag_color[0])};
    const Id alpha{ctx.OpCompositeExtract(type, rt0_color, 3u)};

    const Id true_label{ctx.OpLabel()};
    const Id discard_label{ctx.OpLabel()};
    const Id alpha_reference{ctx.Const(ctx.runtime_info.alpha_test_reference)};
    const Id condition{ComparisonFunction(ctx, comparison, alpha, alpha_reference)};

    ctx.OpSelectionMerge(true_label, spv::SelectionControlMask::MaskNone);
    ctx.OpBranchConditional(condition, true_label, discard_label);
    ctx.AddLabel(discard_label);
    ctx.OpKill();
    ctx.AddLabel(true_label);
}
} // Anonymous namespace

void EmitPrologue(EmitContext& ctx) {
    if (ctx.stage == Stage::Fragment && ctx.runtime_info.dual_source_blend) {
        // Initialize dual-source blending outputs - prevents MoltenVK crash.
        const Id zero{ctx.Const(0.0f)};
        const Id one{ctx.Const(1.0f)};
        const Id default_color{ctx.ConstantComposite(ctx.F32[4], zero, zero, zero, one)};
        for (u32 i = 0; i < 2; ++i) {
            if (Sirit::ValidId(ctx.frag_color[i])) {
                ctx.OpStore(ctx.frag_color[i], default_color);
            }
        }
    }
    if (ctx.stage == Stage::VertexB) {
        const Id zero{ctx.Const(0.0f)};
        const Id one{ctx.Const(1.0f)};
        const Id default_vector{ctx.ConstantComposite(ctx.F32[4], zero, zero, zero, one)};
        ctx.OpStore(ctx.output_position, default_vector);
        if (ctx.runtime_info.pack_varyings) {
            for (const Id var : ctx.packed_output_vars) {
                if (!Sirit::ValidId(var)) {
                    continue;
                }
                const size_t loc = static_cast<size_t>(&var - ctx.packed_output_vars.data());
                const u8 am = ctx.packed_output_alpha_mask[loc];
                const Id value{ctx.ConstantComposite(ctx.F32[4], (am & 1u) ? one : zero,
                                                     (am & 2u) ? one : zero, (am & 4u) ? one : zero,
                                                     (am & 8u) ? one : zero)};
                ctx.OpStore(var, value);
            }
        } else {
            for (const auto& info : ctx.output_generics) {
                if (info[0].num_components == 0) {
                    continue;
                }
                u32 element{0};
                while (element < 4) {
                    const auto& element_info{info[element]};
                    const u32 num{element_info.num_components};
                    const Id value{DefaultVarying(ctx, num, element, zero, one, default_vector)};
                    ctx.OpStore(element_info.id, value);
                    element += num;
                }
            }
        }

        if (Sirit::ValidId(ctx.clip_distances)) {
            for (u32 i = 0; i < ctx.profile.max_user_clip_distances; ++i) {
                const Id idx = ctx.Const(i);
                const Id element = ctx.OpAccessChain(ctx.output_f32, ctx.clip_distances, idx);
                ctx.OpStore(element, ctx.Const(0.0f));
            }
        }
        if (Sirit::ValidId(ctx.batch_id_var)) {
            const auto load_slot = [&](u8 slot) -> Id {
                const u8 sw{ctx.runtime_info.batch_cbuf_stride_words >= 64
                                ? u8{64}
                                : (ctx.runtime_info.batch_cbuf_stride_words >= 32 ? u8{32} : u8{16})};
                const u32 sh{sw >= 64 ? 6U : (sw >= 32 ? 5U : 4U)};
                const Id bi{ctx.OpLoad(ctx.U32[1], ctx.base_instance)};
                const Id rb{ctx.OpShiftLeftLogical(ctx.U32[1], bi, ctx.Const(sh))};
                const Id idx{slot ? ctx.OpIAdd(ctx.U32[1], rb, ctx.Const(u32{slot})) : rb};
                const Id ptr{ctx.OpAccessChain(ctx.storage_types.U32.element, ctx.batch_ssbo,
                                               ctx.u32_zero_value, idx)};
                return ctx.OpLoad(ctx.U32[1], ptr);
            };
            if (ctx.runtime_info.batch_occ_slot != 0xFFu && Sirit::ValidId(ctx.batch_ssbo)) {
                ctx.OpStore(ctx.batch_id_var, load_slot(ctx.runtime_info.batch_occ_slot));
            } else if (ctx.runtime_info.batch_mat_slot != 0xFFu && Sirit::ValidId(ctx.batch_ssbo)) {
                const Id bi{ctx.OpLoad(ctx.U32[1], ctx.base_instance)};
                const Id mat{load_slot(ctx.runtime_info.batch_mat_slot)};
                const Id hi{ctx.OpShiftLeftLogical(ctx.U32[1], mat, ctx.Const(16U))};
                ctx.OpStore(ctx.batch_id_var, ctx.OpBitwiseOr(ctx.U32[1], bi, hi));
            } else {
                ctx.OpStore(ctx.batch_id_var, ctx.OpLoad(ctx.U32[1], ctx.base_instance));
            }
        }
        if (Sirit::ValidId(ctx.batch_output_layer) && ctx.runtime_info.batch_layer_slot != 0xFFu &&
            Sirit::ValidId(ctx.batch_ssbo)) {
            const u8 sw{ctx.runtime_info.batch_cbuf_stride_words >= 64
                            ? u8{64}
                            : (ctx.runtime_info.batch_cbuf_stride_words >= 32 ? u8{32} : u8{16})};
            const u32 sh{sw >= 64 ? 6U : (sw >= 32 ? 5U : 4U)};
            const Id bi{ctx.OpLoad(ctx.U32[1], ctx.base_instance)};
            const Id rb{ctx.OpShiftLeftLogical(ctx.U32[1], bi, ctx.Const(sh))};
            const u8 slot{ctx.runtime_info.batch_layer_slot};
            const Id idx{slot ? ctx.OpIAdd(ctx.U32[1], rb, ctx.Const(u32{slot})) : rb};
            const Id ptr{ctx.OpAccessChain(ctx.storage_types.U32.element, ctx.batch_ssbo,
                                           ctx.u32_zero_value, idx)};
            const Id layer_u32{ctx.OpLoad(ctx.U32[1], ptr)};
            ctx.OpStore(ctx.batch_output_layer, ctx.OpBitcast(ctx.S32[1], layer_u32));
        }
    }
    if (ctx.stage == Stage::Fragment && ctx.runtime_info.batch_mat_table_enabled &&
        Sirit::ValidId(ctx.batch_id_var)) {
        const Id raw{ctx.OpLoad(ctx.U32[1], ctx.batch_id_var)};
        ctx.batch_mat_id = ctx.OpShiftRightLogical(ctx.U32[1], raw, ctx.Const(16U));
    }
    if (ctx.stage == Stage::VertexB || ctx.stage == Stage::Geometry) {
        SetFixedPipelinePointSize(ctx);
    }
    if (ctx.stage == Stage::Task || ctx.stage == Stage::Mesh) {
        EmitMeshPrologue(ctx);
    }
}

void EmitEpilogue(EmitContext& ctx) {
    if (ctx.stage == Stage::Task || ctx.stage == Stage::Mesh) {
        EmitMeshEpilogue(ctx);
        return;
    }
    if (ctx.stage == Stage::VertexB && ctx.runtime_info.convert_depth_mode &&
        !ctx.profile.support_native_ndc) {
        ConvertDepthMode(ctx);
    }
    if (ctx.stage == Stage::VertexB || ctx.stage == Stage::TessellationEval) {
        ScaleNoPerspectiveOutputs(ctx);
    }
    if (ctx.stage == Stage::Fragment) {
        AlphaTest(ctx);
    }
}

void EmitEmitVertex(EmitContext& ctx, const IR::Value& stream) {
    if (ctx.runtime_info.convert_depth_mode && !ctx.profile.support_native_ndc) {
        ConvertDepthMode(ctx);
    }
    const ScaledOutputs scaled{ScaleNoPerspectiveOutputs(ctx)};
    if (!ctx.profile.support_geometry_streams) {
        throw NotImplementedException("Geometry streams");
    } else if (stream.IsImmediate()) {
        ctx.OpEmitStreamVertex(ctx.Def(stream));
    } else {
        LOG_WARNING(Shader_SPIRV, "Stream is not immediate");
        ctx.OpEmitStreamVertex(ctx.u32_zero_value);
    }
    // Restore fixed pipeline point size after emitting the vertex
    SetFixedPipelinePointSize(ctx);
    RestoreNoPerspectiveOutputs(ctx, scaled);
}

void EmitEndPrimitive(EmitContext& ctx, const IR::Value& stream) {
    if (!ctx.profile.support_geometry_streams) {
        throw NotImplementedException("Geometry streams");
    } else if (stream.IsImmediate()) {
        ctx.OpEndStreamPrimitive(ctx.Def(stream));
    } else {
        LOG_WARNING(Shader_SPIRV, "Stream is not immediate");
        ctx.OpEndStreamPrimitive(ctx.u32_zero_value);
    }
}

} // namespace Shader::Backend::SPIRV
