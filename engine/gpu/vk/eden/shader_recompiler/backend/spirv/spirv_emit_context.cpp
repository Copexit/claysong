// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <map>
#include <utility>
#include <unordered_set>
#include <array>
#include <bit>
#include <climits>
#include <cstdlib>

#include <boost/container/static_vector.hpp>

#include <fmt/ranges.h>

#include "common/alignment.h"
#include "common/common_types.h"
#include "common/div_ceil.h"
#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/guest_page_fast32.h"
#include "shader_recompiler/backend/spirv/mesh_isbe_line.h"
#include "shader_recompiler/backend/spirv/mma_layout.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"
#include "shader_recompiler/ir_opt/cbuf_word.h"
#include "shader_recompiler/profile.h"
#ifndef CLAYSONG_ENV_H   // (env_on: the switches' one rule)
#include "claysong_env.h"
#endif

namespace Shader::Backend::SPIRV {
namespace {
bool NarrowPsbEnabled() {
    static const bool enabled = [] {
        const char* const e = std::getenv("RX_VK_NARROW_PSB");
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }();
    return enabled;
}

enum class Operation {
    Increment,
    Decrement,
    FPAdd,
    FPMin,
    FPMax,
};

Id ImageType(EmitContext& ctx, const TextureDescriptor& desc) {
    const spv::ImageFormat format{spv::ImageFormat::Unknown};
    const Id type{desc.is_integer ? ctx.U32[1] : ctx.F32[1]};
    const bool depth{desc.is_depth};
    const bool ms{desc.is_multisample};
    switch (desc.type) {
    case TextureType::Color1D:
        return ctx.TypeImage(type, spv::Dim::Dim1D, depth, false, false, 1, format);
    case TextureType::ColorArray1D:
        return ctx.TypeImage(type, spv::Dim::Dim1D, depth, true, false, 1, format);
    case TextureType::Color2D:
    case TextureType::Color2DRect:
        return ctx.TypeImage(type, spv::Dim::Dim2D, depth, false, ms, 1, format);
    case TextureType::ColorArray2D:
        return ctx.TypeImage(type, spv::Dim::Dim2D, depth, true, ms, 1, format);
    case TextureType::Color3D:
        return ctx.TypeImage(type, spv::Dim::Dim3D, depth, false, false, 1, format);
    case TextureType::ColorCube:
        return ctx.TypeImage(type, spv::Dim::Cube, depth, false, false, 1, format);
    case TextureType::ColorArrayCube:
        return ctx.TypeImage(type, spv::Dim::Cube, depth, true, false, 1, format);
    case TextureType::Buffer:
        break;
    }
    throw InvalidArgument("Invalid texture type {}", desc.type);
}

spv::ImageFormat GetImageFormat(ImageFormat format) {
    switch (format) {
    case ImageFormat::Typeless:
        return spv::ImageFormat::Unknown;
    case ImageFormat::R8_UINT:
        return spv::ImageFormat::R8ui;
    case ImageFormat::R8_SINT:
        return spv::ImageFormat::R8i;
    case ImageFormat::R16_UINT:
        return spv::ImageFormat::R16ui;
    case ImageFormat::R16_SINT:
        return spv::ImageFormat::R16i;
    case ImageFormat::R32_UINT:
        return spv::ImageFormat::R32ui;
    case ImageFormat::R32G32_UINT:
        return spv::ImageFormat::Rg32ui;
    case ImageFormat::R32G32B32A32_UINT:
        return spv::ImageFormat::Rgba32ui;
    }
    throw InvalidArgument("Invalid image format {}", format);
}

Id ImageType(EmitContext& ctx, const ImageDescriptor& desc, Id sampled_type) {
    const spv::ImageFormat format{GetImageFormat(desc.format)};
    switch (desc.type) {
    case TextureType::Color1D:
        return ctx.TypeImage(sampled_type, spv::Dim::Dim1D, false, false, false, 2, format);
    case TextureType::ColorArray1D:
        return ctx.TypeImage(sampled_type, spv::Dim::Dim1D, false, true, false, 2, format);
    case TextureType::Color2D:
        return ctx.TypeImage(sampled_type, spv::Dim::Dim2D, false, false, false, 2, format);
    case TextureType::ColorArray2D:
        return ctx.TypeImage(sampled_type, spv::Dim::Dim2D, false, true, false, 2, format);
    case TextureType::Color3D:
        return ctx.TypeImage(sampled_type, spv::Dim::Dim3D, false, false, false, 2, format);
    case TextureType::Buffer:
        throw NotImplementedException("Image buffer");
    default:
        break;
    }
    throw InvalidArgument("Invalid texture type {}", desc.type);
}

Id DefineVariable(EmitContext& ctx, Id type, std::optional<spv::BuiltIn> builtin,
                  spv::StorageClass storage_class, std::optional<Id> initializer = std::nullopt) {
    const Id pointer_type{ctx.TypePointer(storage_class, type)};
    const Id id{ctx.AddGlobalVariable(pointer_type, storage_class, initializer)};
    if (builtin) {
        ctx.Decorate(id, spv::Decoration::BuiltIn, *builtin);
    }
    ctx.interfaces.push_back(id);
    return id;
}

u32 NumVertices(InputTopology input_topology) {
    switch (input_topology) {
    case InputTopology::Points:
        return 1;
    case InputTopology::Lines:
        return 2;
    case InputTopology::LinesAdjacency:
        return 4;
    case InputTopology::Triangles:
        return 3;
    case InputTopology::TrianglesAdjacency:
        return 6;
    }
    throw InvalidArgument("Invalid input topology {}", input_topology);
}

Id DefineInput(EmitContext& ctx, Id type, bool per_invocation,
               std::optional<spv::BuiltIn> builtin = std::nullopt) {
    switch (ctx.stage) {
    case Stage::TessellationControl:
    case Stage::TessellationEval:
        if (per_invocation) {
            type = ctx.TypeArray(type, ctx.Const(32u));
        }
        break;
    case Stage::Geometry:
        if (per_invocation) {
            const u32 num_vertices{NumVertices(ctx.runtime_info.input_topology)};
            type = ctx.TypeArray(type, ctx.Const(num_vertices));
        }
        break;
    default:
        break;
    }
    return DefineVariable(ctx, type, builtin, spv::StorageClass::Input);
}

Id DefineOutput(EmitContext& ctx, Id type, std::optional<u32> invocations,
                std::optional<spv::BuiltIn> builtin = std::nullopt,
                std::optional<Id> initializer = std::nullopt) {
    if (invocations && ctx.stage == Stage::TessellationControl) {
        type = ctx.TypeArray(type, ctx.Const(*invocations));
    }
    return DefineVariable(ctx, type, builtin, spv::StorageClass::Output, initializer);
}

void DefineGenericOutput(EmitContext& ctx, size_t index, std::optional<u32> invocations) {
    static constexpr std::string_view swizzle{"xyzw"};
    const size_t base_attr_index{static_cast<size_t>(IR::Attribute::Generic0X) + index * 4};
    u32 element{0};
    while (element < 4) {
        const u32 remainder{4 - element};
        const TransformFeedbackVarying* xfb_varying{};
        const size_t xfb_varying_index{base_attr_index + element};
        if (xfb_varying_index < ctx.runtime_info.xfb_count) {
            xfb_varying = &ctx.runtime_info.xfb_varyings[xfb_varying_index];
            xfb_varying = xfb_varying->components > 0 ? xfb_varying : nullptr;
        }
        const u32 num_components{xfb_varying ? xfb_varying->components : remainder};

        const Id id{DefineOutput(ctx, ctx.F32[num_components], invocations)};
        ctx.Decorate(id, spv::Decoration::Location, static_cast<u32>(index));
        if (element > 0) {
            ctx.Decorate(id, spv::Decoration::Component, element);
        }
        if (xfb_varying) {
            ctx.Decorate(id, spv::Decoration::XfbBuffer, xfb_varying->buffer);
            ctx.Decorate(id, spv::Decoration::XfbStride, xfb_varying->stride);
            ctx.Decorate(id, spv::Decoration::Offset, xfb_varying->offset);
            if (ctx.stage == Stage::Geometry && xfb_varying->stream != 0) {
                ctx.Decorate(id, spv::Decoration::Stream, xfb_varying->stream);
            }
        }
        if (num_components < 4 || element > 0) {
            const std::string_view subswizzle{swizzle.substr(element, num_components)};
            ctx.Name(id, fmt::format("out_attr{}_{}", index, subswizzle));
        } else {
            ctx.Name(id, fmt::format("out_attr{}", index));
        }
        const GenericElementInfo info{
            .id = id,
            .first_element = element,
            .num_components = num_components,
        };
        std::fill_n(ctx.output_generics[index].begin() + element, num_components, info);
        element += num_components;
    }
}

Id GetAttributeType(EmitContext& ctx, AttributeType type) {
    switch (type) {
    case AttributeType::Float:
        return ctx.F32[4];
    case AttributeType::SignedInt:
        return ctx.TypeVector(ctx.TypeInt(32, true), 4);
    case AttributeType::UnsignedInt:
        return ctx.U32[4];
    case AttributeType::SignedScaled:
        return ctx.profile.support_scaled_attributes ? ctx.F32[4]
                                                     : ctx.TypeVector(ctx.TypeInt(32, true), 4);
    case AttributeType::UnsignedScaled:
        return ctx.profile.support_scaled_attributes ? ctx.F32[4] : ctx.U32[4];
    case AttributeType::Disabled:
        break;
    }
    throw InvalidArgument("Invalid attribute type {}", type);
}

InputGenericInfo GetAttributeInfo(EmitContext& ctx, AttributeType type, Id id) {
    switch (type) {
    case AttributeType::Float:
        return InputGenericInfo{id, ctx.input_f32, ctx.F32[1], InputGenericLoadOp::None};
    case AttributeType::UnsignedInt:
        return InputGenericInfo{id, ctx.input_u32, ctx.U32[1], InputGenericLoadOp::Bitcast};
    case AttributeType::SignedInt:
        return InputGenericInfo{id, ctx.input_s32, ctx.TypeInt(32, true),
                                InputGenericLoadOp::Bitcast};
    case AttributeType::SignedScaled:
        return ctx.profile.support_scaled_attributes
                   ? InputGenericInfo{id, ctx.input_f32, ctx.F32[1], InputGenericLoadOp::None}
                   : InputGenericInfo{id, ctx.input_s32, ctx.TypeInt(32, true),
                                      InputGenericLoadOp::SToF};
    case AttributeType::UnsignedScaled:
        return ctx.profile.support_scaled_attributes
                   ? InputGenericInfo{id, ctx.input_f32, ctx.F32[1], InputGenericLoadOp::None}
                   : InputGenericInfo{id, ctx.input_u32, ctx.U32[1], InputGenericLoadOp::UToF};
    case AttributeType::Disabled:
        return InputGenericInfo{};
    }
    throw InvalidArgument("Invalid attribute type {}", type);
}

std::string_view StageName(Stage stage) {
    switch (stage) {
    case Stage::VertexA:
        return "vs_a";
    case Stage::VertexB:
        return "vs";
    case Stage::TessellationControl:
        return "tcs";
    case Stage::TessellationEval:
        return "tes";
    case Stage::Geometry:
        return "gs";
    case Stage::Fragment:
        return "fs";
    case Stage::Compute:
        return "cs";
    case Stage::Task:
        return "ts";
    case Stage::Mesh:
        return "ms";
    }
    throw InvalidArgument("Invalid stage {}", stage);
}

template <typename... Args>
void Name(EmitContext& ctx, Id object, std::string_view format_str, Args&&... args) {
    ctx.Name(object, fmt::format(fmt::runtime(format_str), StageName(ctx.stage),
                                 std::forward<Args>(args)...)
                         .c_str());
}

void DefineConstBuffers(EmitContext& ctx, const Info& info, Id UniformDefinitions::*member_type,
                        u32 binding, Id type, char type_char, u32 element_size) {
    const Id uniform_type{ctx.TypePointer(spv::StorageClass::Uniform, type)};
    ctx.uniform_types.*member_type = uniform_type;
    const bool tight_size{Shader::W82EarlyPreambleC1Enabled() && !info.uses_cbuf_indirect};
    std::unordered_map<u32, Id> sized_ptrs;
    auto get_struct_ptr = [&](u32 num_elems) -> Id {
        if (const auto it = sized_ptrs.find(num_elems); it != sized_ptrs.end()) {
            return it->second;
        }
        const Id array_type{ctx.TypeArray(type, ctx.Const(num_elems))};
        ctx.Decorate(array_type, spv::Decoration::ArrayStride, element_size);
        const Id struct_type{ctx.TypeStruct(array_type)};
        Name(ctx, struct_type, "{}_cbuf_block_{}{}_{}", ctx.stage, type_char,
             element_size * CHAR_BIT, num_elems);
        ctx.Decorate(struct_type, spv::Decoration::Block);
        ctx.MemberName(struct_type, 0, "data");
        ctx.MemberDecorate(struct_type, 0, spv::Decoration::Offset, 0U);
        const Id ptr{ctx.TypePointer(spv::StorageClass::Uniform, struct_type)};
        sized_ptrs.emplace(num_elems, ptr);
        return ptr;
    };

    for (const ConstantBufferDescriptor& desc : info.constant_buffer_descriptors) {
        if ((ctx.stage == Stage::VertexB || ctx.stage == Stage::Fragment) &&
            ((ctx.runtime_info.batch_cbuf_index >= 0 &&
              static_cast<int>(desc.index) == ctx.runtime_info.batch_cbuf_index) ||
             (ctx.runtime_info.batch_cbuf2_index >= 0 &&
              static_cast<int>(desc.index) == ctx.runtime_info.batch_cbuf2_index))) {
            continue;
        }
        u32 num_elems{65536U / element_size};
        if (tight_size && desc.count == 1 && desc.index < Info::MAX_CBUFS &&
            info.constant_buffer_used_sizes[desc.index] > 0U) {
            const u32 used{std::min<u32>(65536U, info.constant_buffer_used_sizes[desc.index])};
            num_elems = std::max<u32>(1U, (used + element_size - 1U) / element_size);
        }
        const Id struct_pointer_type{get_struct_ptr(num_elems)};
        const Id id{ctx.AddGlobalVariable(struct_pointer_type, spv::StorageClass::Uniform)};
        ctx.Decorate(id, spv::Decoration::Binding, binding);
        ctx.Decorate(id, spv::Decoration::DescriptorSet, 0U);
        ctx.Name(id, fmt::format("c{}", desc.index));
        for (size_t i = 0; i < desc.count; ++i) {
            ctx.cbufs[desc.index + i].*member_type = id;
        }
        if (ctx.profile.supported_spirv >= 0x00010400) {
            ctx.interfaces.push_back(id);
        }
        binding += desc.count;
    }
}

void DefineSsbos(EmitContext& ctx, StorageTypeDefinition& type_def,
                 Id StorageDefinitions::*member_type, const Info& info, u32 binding,
                 u32 table_binding, bool split_set1, Id type, u32 stride) {
    const Id array_type{ctx.TypeRuntimeArray(type)};
    ctx.Decorate(array_type, spv::Decoration::ArrayStride, stride);

    const Id struct_type{ctx.TypeStruct(array_type)};
    ctx.Decorate(struct_type, spv::Decoration::Block);
    ctx.MemberDecorate(struct_type, 0, spv::Decoration::Offset, 0U);

    const Id struct_pointer{ctx.TypePointer(spv::StorageClass::StorageBuffer, struct_type)};
    type_def.array = struct_pointer;
    type_def.element = ctx.TypePointer(spv::StorageClass::StorageBuffer, type);

    Id ro_ubo_struct_pointer{};
    Id dyn_ubo_struct_pointer{};
    const bool ro_ubo_type_ok =
        (stride != sizeof(u8) || ctx.profile.support_uniform_and_storage_buffer_8bit) &&
        (stride != sizeof(u16) || ctx.profile.support_uniform_and_storage_buffer_16bit);

    const bool w84_early_pre_shield =
        W84EarlyPreambleShieldEnabled() &&
        (ctx.stage == Stage::Fragment || ctx.stage == Stage::VertexB) &&
        !info.stores_global_memory &&
        info.constant_buffer_descriptors.size() >= 3 &&
        std::ranges::none_of(info.storage_buffers_descriptors,
                             [](const auto& d) { return d.is_written; }) &&
        std::ranges::none_of(info.image_descriptors, [](const auto& d) { return d.is_written; }) &&
        std::ranges::none_of(info.image_buffer_descriptors,
                             [](const auto& d) { return d.is_written; });
    bool w84_shielded_any{false};

    u32 index{};
    size_t table{};
    for (const StorageBufferDescriptor& desc : info.storage_buffers_descriptors) {
        if (IsRoUboPromoted(desc) || IsDynRoUboWin(desc)) {
            if (ro_ubo_type_ok) {
                const bool is_dyn = IsDynRoUboWin(desc);
                Id& ptr_slot = is_dyn ? dyn_ubo_struct_pointer : ro_ubo_struct_pointer;
                if (!Sirit::ValidId(ptr_slot)) {
                    const u32 win_bytes = is_dyn ? 4096U : 65536U;
                    const Id ubo_arr{ctx.TypeArray(type, ctx.Const(win_bytes / stride))};
                    ctx.Decorate(ubo_arr, spv::Decoration::ArrayStride, stride);
                    const Id ubo_st{ctx.TypeStruct(ubo_arr)};
                    ctx.Decorate(ubo_st, spv::Decoration::Block);
                    ctx.MemberDecorate(ubo_st, 0, spv::Decoration::Offset, 0U);
                    ptr_slot = ctx.TypePointer(spv::StorageClass::Uniform, ubo_st);
                    if (!Sirit::ValidId(ctx.ro_ubo_elem_types.*member_type)) {
                        ctx.ro_ubo_elem_types.*member_type =
                            ctx.TypePointer(spv::StorageClass::Uniform, type);
                    }
                }
                const Id id{ctx.AddGlobalVariable(ptr_slot, spv::StorageClass::Uniform)};
                ctx.Decorate(id, spv::Decoration::Binding, binding);
                ctx.Decorate(id, spv::Decoration::DescriptorSet, 0U);
                ctx.Name(id, fmt::format(is_dyn ? "dyn_ubo{}" : "ro_ubo{}", index));
                if (ctx.profile.supported_spirv >= 0x00010400) {
                    ctx.interfaces.push_back(id);
                }
                ctx.ssbos[index].*member_type = id;
                if (index < Info::MAX_SSBOS) {
                    ctx.ssbo_is_ro_ubo[index] = true;
                }
            }
            index += desc.count;
            binding += desc.count;
            continue;
        }
        if (desc.count > 1) {   // (claysong: a storage buffer table, Info::global_tables)
            const Id array{ctx.TypeArray(struct_type, ctx.Const(desc.count))};
            const Id id{ctx.AddGlobalVariable(ctx.TypePointer(spv::StorageClass::StorageBuffer, array),
                                              spv::StorageClass::StorageBuffer)};
            if (split_set1) {
                ctx.Decorate(id, spv::Decoration::Binding, table_binding);
                ctx.Decorate(id, spv::Decoration::DescriptorSet, 1U);
            } else {
                ctx.Decorate(id, spv::Decoration::Binding, binding);
                ctx.Decorate(id, spv::Decoration::DescriptorSet, 0U);
            }
            if (!desc.is_written && !w84_early_pre_shield &&
                (!Shader::W79RoSsboNwEnabled() || !info.stores_global_memory)) {
                ctx.Decorate(id, spv::Decoration::NonWritable);
            } else if (!desc.is_written && w84_early_pre_shield) {
                w84_shielded_any = true;
            }
            ctx.Name(id, fmt::format("ssbo_table{}", table));
            if (ctx.profile.supported_spirv >= 0x00010400) {
                ctx.interfaces.push_back(id);
            }
            if (ctx.ssbo_tables.size() <= table) {
                ctx.ssbo_tables.push_back({desc.cbuf_index, desc.cbuf_offset, desc.count, {}});
            }
            ctx.ssbo_tables[table++].vars.*member_type = id;
            if (split_set1) {
                table_binding += 1;
            } else {
                binding += 1;
            }
            continue;
        }
        const Id id{ctx.AddGlobalVariable(struct_pointer, spv::StorageClass::StorageBuffer)};
        ctx.Decorate(id, spv::Decoration::Binding, binding);
        ctx.Decorate(id, spv::Decoration::DescriptorSet, 0U);
        const bool keep_divergent_isam =
            Shader::W86PbrIsamUboEnabled() && w84_early_pre_shield && !desc.is_written &&
            desc.count == 1U && !ctx.ssbo_has_dyn_binding_uniform_load &&
            index < Info::MAX_SSBOS && !ctx.ssbo_has_uniform_load[index] &&
            (!Shader::W79RoSsboNwEnabled() || !info.stores_global_memory);
        if (keep_divergent_isam) {
            ctx.Decorate(id, spv::Decoration::NonWritable);
            ctx.Decorate(id, spv::Decoration::Restrict);
            if (member_type == &StorageDefinitions::U32) {
                Shader::GetW86S2Stats().pbr_isam_restored.fetch_add(1, std::memory_order_relaxed);
            }
        } else if (!desc.is_written && !w84_early_pre_shield &&
                   (!Shader::W79RoSsboNwEnabled() || !info.stores_global_memory)) {
            ctx.Decorate(id, spv::Decoration::NonWritable);
        } else if (!desc.is_written && w84_early_pre_shield) {
            w84_shielded_any = true;
        }
        ctx.Name(id, fmt::format("ssbo{}", index));
        if (ctx.profile.supported_spirv >= 0x00010400) {
            ctx.interfaces.push_back(id);
        }
        for (size_t i = 0; i < desc.count; ++i) {
            ctx.ssbos[index + i].*member_type = id;
        }
        index += desc.count;
        binding += desc.count;
    }
    if (w84_shielded_any && member_type == &StorageDefinitions::U32) {
        Shader::GetW84mStats().early_pre_shielded_fs.fetch_add(1, std::memory_order_relaxed);
    }
}

Id CasFunction(EmitContext& ctx, Operation operation, Id value_type) {
    const Id func_type{ctx.TypeFunction(value_type, value_type, value_type)};
    const Id func{ctx.OpFunction(value_type, spv::FunctionControlMask::MaskNone, func_type)};
    const Id op_a{ctx.OpFunctionParameter(value_type)};
    const Id op_b{ctx.OpFunctionParameter(value_type)};
    ctx.AddLabel();
    Id result{};
    switch (operation) {
    case Operation::Increment: {
        const Id pred{ctx.OpUGreaterThanEqual(ctx.U1, op_a, op_b)};
        const Id incr{ctx.OpIAdd(value_type, op_a, ctx.Constant(value_type, 1))};
        result = ctx.OpSelect(value_type, pred, ctx.u32_zero_value, incr);
        break;
    }
    case Operation::Decrement: {
        const Id lhs{ctx.OpIEqual(ctx.U1, op_a, ctx.Constant(value_type, 0u))};
        const Id rhs{ctx.OpUGreaterThan(ctx.U1, op_a, op_b)};
        const Id pred{ctx.OpLogicalOr(ctx.U1, lhs, rhs)};
        const Id decr{ctx.OpISub(value_type, op_a, ctx.Constant(value_type, 1))};
        result = ctx.OpSelect(value_type, pred, op_b, decr);
        break;
    }
    case Operation::FPAdd:
        result = ctx.OpFAdd(value_type, op_a, op_b);
        break;
    case Operation::FPMin:
        result = ctx.OpNMin(value_type, op_a, op_b);   // (amd-fix, Lichii #432)
        break;
    case Operation::FPMax:
        result = ctx.OpNMax(value_type, op_a, op_b);   // (amd-fix, Lichii #432)
        break;
    default:
        break;
    }
    ctx.OpReturnValue(result);
    ctx.OpFunctionEnd();
    return func;
}

// (claysong, issue 17) A ceiling on a compare-exchange loop's attempts. Every attempt that fails does so because
// another invocation's succeeded, so a contended word is always written in far fewer tries than this; the ceiling
// only matters when the exchange never returns what it was given, as for a word out of bounds under robust buffer
// access (seen on Intel Arc B390: no device loss, the frame never came back). One attempt counts: the condition to
// leave the loop is success, or this many attempts made.
constexpr u32 CAS_LOOP_MAX_TRIES = 1024;

Id CasTriesVariable(EmitContext& ctx) {
    const Id tries_var{ctx.AddLocalVariable(ctx.TypePointer(spv::StorageClass::Function, ctx.U32[1]),
                                            spv::StorageClass::Function)};
    ctx.OpStore(tries_var, ctx.u32_zero_value);
    return tries_var;
}

Id CasLoopDone(EmitContext& ctx, Id tries_var, Id success) {
    const Id tries{ctx.OpIAdd(ctx.U32[1], ctx.OpLoad(ctx.U32[1], tries_var), ctx.Const(1U))};
    ctx.OpStore(tries_var, tries);
    return ctx.OpLogicalOr(ctx.U1, success,
                           ctx.OpUGreaterThanEqual(ctx.U1, tries, ctx.Const(CAS_LOOP_MAX_TRIES)));
}

Id CasLoop(EmitContext& ctx, Operation operation, Id array_pointer, Id element_pointer,
           Id value_type, spv::Scope scope) {
    const bool is_shared{scope == spv::Scope::Workgroup};
    const bool is_struct{!is_shared || ctx.uses_explicit_workgroup_layout};
    const Id cas_func{CasFunction(ctx, operation, value_type)};
    const Id zero{ctx.u32_zero_value};
    const Id scope_id{ctx.Const(static_cast<u32>(scope))};

    const Id loop_header{ctx.OpLabel()};
    const Id continue_block{ctx.OpLabel()};
    const Id merge_block{ctx.OpLabel()};
    const Id func_type{is_shared
                           ? ctx.TypeFunction(value_type, ctx.U32[1], value_type)
                           : ctx.TypeFunction(value_type, ctx.U32[1], value_type, array_pointer)};

    const Id func{ctx.OpFunction(value_type, spv::FunctionControlMask::MaskNone, func_type)};
    const Id index{ctx.OpFunctionParameter(ctx.U32[1])};
    const Id op_b{ctx.OpFunctionParameter(value_type)};
    const Id base{is_shared ? ctx.shared_memory_u32 : ctx.OpFunctionParameter(array_pointer)};
    ctx.AddLabel();
    // Each attempt expects the word the previous compare-exchange returned. A plain reload can
    // keep returning a stale copy (AMD), and the invocations that lost would never match again.
    const Id expected_var{ctx.AddLocalVariable(
        ctx.TypePointer(spv::StorageClass::Function, ctx.U32[1]), spv::StorageClass::Function)};
    // (the attempt count's variable next: a function's OpVariables come before any other instruction)
    const Id tries_var{CasTriesVariable(ctx)};
    const Id word_pointer{is_struct ? ctx.OpAccessChain(element_pointer, base, zero, index)
                                    : ctx.OpAccessChain(element_pointer, base, index)};
    ctx.OpStore(expected_var, ctx.OpLoad(ctx.U32[1], word_pointer));
    ctx.OpBranch(loop_header);
    ctx.AddLabel(loop_header);

    ctx.OpLoopMerge(merge_block, continue_block, spv::LoopControlMask::MaskNone);
    ctx.OpBranch(continue_block);

    ctx.AddLabel(continue_block);
    // The word holds a u32, an f32, an f16x2, or an f32x2 packed as two halves.
    const bool packed_half{value_type.value == ctx.F32[2].value};
    const bool is_u32{value_type.value == ctx.U32[1].value};
    const auto from_word{[&](Id word) {
        if (packed_half) {
            return ctx.OpUnpackHalf2x16(ctx.F32[2], word);
        }
        return is_u32 ? word : ctx.OpBitcast(value_type, word);
    }};
    const Id expected{ctx.OpLoad(ctx.U32[1], expected_var)};
    const Id new_value{ctx.OpFunctionCall(value_type, cas_func, from_word(expected), op_b)};
    const Id new_word{packed_half ? ctx.OpPackHalf2x16(ctx.U32[1], new_value)
                      : is_u32    ? new_value
                                  : ctx.OpBitcast(ctx.U32[1], new_value)};
    const Id atomic_res{ctx.OpAtomicCompareExchange(ctx.U32[1], word_pointer, scope_id, zero, zero,
                                                    new_word, expected)};
    ctx.OpStore(expected_var, atomic_res);
    const Id success{ctx.OpIEqual(ctx.U1, atomic_res, expected)};
    ctx.OpBranchConditional(CasLoopDone(ctx, tries_var, success), merge_block, loop_header);

    ctx.AddLabel(merge_block);
    ctx.OpReturnValue(from_word(atomic_res));
    ctx.OpFunctionEnd();
    return func;
}

// Admit one active invocation per subgroup to the CAS loop at a time. Each invocation
// still adds its own value and receives its own old value, including on overflow.
Id SubgroupCasLoop(EmitContext& ctx, Id cas_func, Id array_pointer) {
    const Id subgroup{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
    const Id func_type{ctx.TypeFunction(ctx.F32[1], ctx.U32[1], ctx.F32[1], array_pointer)};
    const Id func{ctx.OpFunction(ctx.F32[1], spv::FunctionControlMask::MaskNone, func_type)};
    const Id index{ctx.OpFunctionParameter(ctx.U32[1])};
    const Id value{ctx.OpFunctionParameter(ctx.F32[1])};
    const Id base{ctx.OpFunctionParameter(array_pointer)};
    ctx.AddLabel();
    const Id result{ctx.AddLocalVariable(ctx.TypePointer(spv::StorageClass::Function, ctx.F32[1]),
                                         spv::StorageClass::Function)};
    const Id header{ctx.OpLabel()};
    const Id selected{ctx.OpLabel()};
    const Id selection_end{ctx.OpLabel()};
    const Id next{ctx.OpLabel()};
    const Id merge{ctx.OpLabel()};
    ctx.OpBranch(header);
    ctx.AddLabel(header);
    ctx.OpLoopMerge(merge, next, spv::LoopControlMask::MaskNone);
    const Id elect_block{ctx.OpLabel()};
    ctx.OpBranch(elect_block);
    ctx.AddLabel(elect_block);
    const Id elected{ctx.OpGroupNonUniformElect(ctx.U1, subgroup)};
    ctx.OpSelectionMerge(selection_end, spv::SelectionControlMask::MaskNone);
    ctx.OpBranchConditional(elected, selected, selection_end);
    ctx.AddLabel(selected);
    ctx.OpStore(result, ctx.OpFunctionCall(ctx.F32[1], cas_func, index, value, base));
    ctx.OpBranch(selection_end);
    ctx.AddLabel(selection_end);
    ctx.OpBranch(next);
    ctx.AddLabel(next);
    ctx.OpBranchConditional(elected, merge, header);
    ctx.AddLabel(merge);
    ctx.OpReturnValue(ctx.OpLoad(ctx.F32[1], result));
    ctx.OpFunctionEnd();
    return func;
}

template <typename Desc>
std::string NameOf(Stage stage, const Desc& desc, std::string_view prefix) {
    if (desc.count > 1) {
        return fmt::format("{}_{}{}_{:02x}x{}", StageName(stage), prefix, desc.cbuf_index,
                           desc.cbuf_offset, desc.count);
    } else {
        return fmt::format("{}_{}{}_{:02x}", StageName(stage), prefix, desc.cbuf_index,
                           desc.cbuf_offset);
    }
}

// (claysong) Textures, texture buffers, image buffers and images alike: a descriptor of count above 1 is an array of count,
// the descriptors the renderer writes to its binding (vk_draw.cpp, ensure_layout), indexed with an OpAccessChain to an element
// (pointer_type). Texture buffers were refused ("Array of texture buffers") and image buffers and images declared one image,
// which that OpAccessChain cannot index (invalid SPIR-V). With a count of 1 the declaration is what it was.
Id DescType(EmitContext& ctx, Id sampled_type, Id pointer_type, u32 count) {
    if (count > 1) {
        const Id array_type{ctx.TypeArray(sampled_type, ctx.Const(count))};
        return ctx.TypePointer(spv::StorageClass::UniformConstant, array_type);
    } else {
        return pointer_type;
    }
}
} // Anonymous namespace

void VectorTypes::Define(Sirit::Module& sirit_ctx, Id base_type, std::string_view name) {
    defs[0] = sirit_ctx.Name(base_type, name);

    std::array<char, 6> def_name;
    for (int i = 1; i < 4; ++i) {
        const std::string_view def_name_view(
            def_name.data(),
            fmt::format_to_n(def_name.data(), def_name.size(), "{}x{}", name, i + 1).size);
        defs[static_cast<size_t>(i)] =
            sirit_ctx.Name(sirit_ctx.TypeVector(base_type, i + 1), def_name_view);
    }
}

EmitContext::EmitContext(const Profile& profile_, const RuntimeInfo& runtime_info_,
                         IR::Program& program, Bindings& bindings)
    : Sirit::Module(profile_.supported_spirv), profile{profile_}, runtime_info{runtime_info_},
      info{program.info}, stage{program.stage}, workgroup_size{program.workgroup_size},
      texture_rescaling_index{bindings.texture_scaling_index},
      image_rescaling_index{bindings.image_scaling_index} {
    const bool is_unified{profile.unified_descriptor_binding};
    u32& uniform_binding{is_unified ? bindings.unified : bindings.uniform_buffer};
    u32& storage_binding{is_unified ? bindings.unified : bindings.storage_buffer};
    u32& texture_binding{is_unified ? bindings.unified : bindings.texture};
    u32& image_binding{is_unified ? bindings.unified : bindings.image};
    AddCapability(spv::Capability::Shader);
    if (runtime_info.mesh_fallback || runtime_info.mesh_fallback_vertex) {
        wants_mesh_fallback = true;   // (before any DefineRescalingInputPushConstant, which is made once)
    }
    DefineCommonTypes(program.info);
    DefineCommonConstants();
    if (runtime_info.cs_pack2_direct && stage == Stage::Compute &&
        profile.unified_descriptor_binding) {
        cs_pack2_direct = true;
        cs_pack2_wg_x = workgroup_size[0];
        cs_pack2_wg_y = workgroup_size[1];
        const u32 wg_total{workgroup_size[0] * workgroup_size[1] * workgroup_size[2]};
        if (program.shared_memory_size > 0U && Shader::W97CsPack2AndPageCseEnabled()) {
            cs_pack2_shared_stride_bytes = Common::AlignUp(program.shared_memory_size, 16U);
        }
        if (wg_total == 32U && profile.min_subgroup_size >= 64U &&
            Shader::W97CsPack2AndPageCseEnabled()) {
            cs_pack2_wave_barrier_only = true;
        }
        if (cs_pack2_wg_y > 1U) {
            Shader::GetW88Stats().cs_pack2_2d.fetch_add(1, std::memory_order_relaxed);
        }
        if (program.info.uses_global_memory && profile.support_int64) {
            wants_guest_pages = true;
        }
    }
    PlanSharedWarp(program);   // (claysong: before the inputs, which a stage on the shared warp declares none of the subgroup's)
    PlanShuffleTransposeLds(program);
    PlanPrivateSharedMemory(program);
    if (uses_shfl_transpose_lds && uses_dom_shfl_transpose_lds) {
        const u32 wg_threads{(cs_pack2_direct ? workgroup_size[0] * 2U : workgroup_size[0]) *
                             workgroup_size[1] * workgroup_size[2]};
        const u32 eff_shared{cs_pack2_shared_stride_bytes != 0U
                                 ? (cs_pack2_shared_stride_bytes * 2U)
                                 : (uses_priv_shared_mem ? (priv_shared_remaining_elems * 4U)
                                                         : program.shared_memory_size)};
        const u32 eff_aligned{eff_shared > 0U ? Common::AlignUp(eff_shared, 16U) : 0U};
        if (eff_aligned + wg_threads * 16U > 16384U) {
            uses_shfl_transpose_lds = false;
            uses_dom_shfl_transpose_lds = false;
            shfl_transpose_groups.clear();
            shfl_transpose_map.clear();
            shfl_transpose_store_after.clear();
        } else {
            Shader::GetW82Ir3Stats().dom_shfl.fetch_add(1, std::memory_order_relaxed);
        }
    }
    if (Shader::W79CsShflQuadEnabled() && !warp_shared &&
        profile.SupportsSubgroupStage(stage) && profile.support_subgroup_clustered) {
        PlanActiveQuadClusteredReduce(program);
    }
    DefineInterfaces(program);
    // (claysong, mma_layout.h graphics_table_loads) a native task or mesh stage's global loads read the guest page table, as the
    // other stages' do (DefineGlobalMemoryFunctions table_stage): its push block holds the table's address, so the member is
    // wanted before any block is made (RX_VK_MESH_FIRST's below makes one)
    if ((stage == Stage::Task || stage == Stage::Mesh) && !runtime_info.mesh_fallback && graphics_table_loads != 0 &&
        program.info.uses_global_memory && profile.support_int64 && profile.unified_descriptor_binding &&
        profile.supported_spirv >= 0x00010400) {
        wants_guest_pages = true;
    }
    // (RX_VK_MESH_FIRST=1, with RX_VK_MESH_ARGS=1: off, one task program with it hung or ended the game at its first draw)
    if (stage == Stage::Task && !runtime_info.mesh_fallback && env_on("RX_VK_MESH_FIRST") &&
        profile.unified_descriptor_binding && profile.support_int64) {
        // (claysong) the draw's first task workgroup, read through a pushed address (EmitIsbeRead)
        if (!Sirit::ValidId(U64)) { AddCapability(spv::Capability::Int64); U64 = Name(TypeInt(64, false), "u64"); }
        wants_mesh_first = true;
        AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
        AddExtension("SPV_KHR_physical_storage_buffer");
        SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);
        if (!Sirit::ValidId(draw_index)) {
            draw_index = DefineInput(*this, U32[1], true, spv::BuiltIn::DrawIndex);
        }
        const Id block{TypeStruct(U32[1])};
        Decorate(block, spv::Decoration::Block);
        MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
        mesh_first_block_pointer = TypePointer(spv::StorageClass::PhysicalStorageBuffer, block);
        mesh_first_member_pointer = TypePointer(spv::StorageClass::PhysicalStorageBuffer, U32[1]);
        DefineRescalingInputPushConstant();
    }
    if (runtime_info.mesh_fallback && (stage == Stage::Task || stage == Stage::Mesh)) {
        mesh_fallback = true;
        wants_mesh_fallback = true;
        wants_mesh_first = stage == Stage::Task;
        // (the push block is made below, before DefineGlobalMemoryFunctions can ask for the page table: a fallback stage
        // that follows pointers needs its member now, or the block would be made without it)
        wants_guest_pages = program.info.uses_global_memory && profile.support_int64;
        if (!Sirit::ValidId(U64)) {
            AddCapability(spv::Capability::Int64);
            U64 = Name(TypeInt(64, false), "u64");
        }
        AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
        AddExtension("SPV_KHR_physical_storage_buffer");
        SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);
        DefineRescalingInputPushConstant();
    }
    if (runtime_info.mesh_fallback_vertex) {   // (the generated vertex stage: pushes the records' address)
        AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
        AddExtension("SPV_KHR_physical_storage_buffer");
        SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);
        if (!Sirit::ValidId(U64)) {
            AddCapability(spv::Capability::Int64);
            U64 = Name(TypeInt(64, false), "u64");
        }
        mesh_info = program.mesh;
        DefineRescalingInputPushConstant();
    }
    DefineMesh(program);
    DefineLocalMemory(program);
    DefineSharedMemory(program);
    DefineSharedMemoryFunctions(program);
    {
        bool has_any_global_write_or_atomic{false};
        if ((W84EarlyPreambleShieldEnabled() || Shader::W86PbrIsamUboEnabled()) &&
            (stage == Stage::Fragment || stage == Stage::VertexB) &&
            program.info.uses_global_memory) {
            for (const IR::Block* const b : program.blocks) {
                for (const IR::Inst& inst : b->Instructions()) {
                    switch (inst.GetOpcode()) {
                    case IR::Opcode::WriteGlobalU8:  case IR::Opcode::WriteGlobalS8:
                    case IR::Opcode::WriteGlobalU16: case IR::Opcode::WriteGlobalS16:
                    case IR::Opcode::WriteGlobal32:  case IR::Opcode::WriteGlobal64:
                    case IR::Opcode::WriteGlobal128:
                    case IR::Opcode::GlobalAtomicIAdd32: case IR::Opcode::GlobalAtomicSMin32:
                    case IR::Opcode::GlobalAtomicUMin32: case IR::Opcode::GlobalAtomicSMax32:
                    case IR::Opcode::GlobalAtomicUMax32: case IR::Opcode::GlobalAtomicInc32:
                    case IR::Opcode::GlobalAtomicDec32:  case IR::Opcode::GlobalAtomicAnd32:
                    case IR::Opcode::GlobalAtomicOr32:   case IR::Opcode::GlobalAtomicXor32:
                    case IR::Opcode::GlobalAtomicExchange32:
                    case IR::Opcode::GlobalAtomicCompareExchange32:
                    case IR::Opcode::GlobalAtomicIAdd64: case IR::Opcode::GlobalAtomicSMin64:
                    case IR::Opcode::GlobalAtomicUMin64: case IR::Opcode::GlobalAtomicSMax64:
                    case IR::Opcode::GlobalAtomicUMax64: case IR::Opcode::GlobalAtomicAnd64:
                    case IR::Opcode::GlobalAtomicOr64:   case IR::Opcode::GlobalAtomicXor64:
                    case IR::Opcode::GlobalAtomicExchange64:
                    case IR::Opcode::GlobalAtomicIAdd32x2: case IR::Opcode::GlobalAtomicSMin32x2:
                    case IR::Opcode::GlobalAtomicUMin32x2: case IR::Opcode::GlobalAtomicSMax32x2:
                    case IR::Opcode::GlobalAtomicUMax32x2: case IR::Opcode::GlobalAtomicAnd32x2:
                    case IR::Opcode::GlobalAtomicOr32x2:   case IR::Opcode::GlobalAtomicXor32x2:
                    case IR::Opcode::GlobalAtomicExchange32x2:
                    case IR::Opcode::GlobalAtomicAddF32:   case IR::Opcode::GlobalAtomicAddF16x2:
                    case IR::Opcode::GlobalAtomicAddF32x2: case IR::Opcode::GlobalAtomicMinF16x2:
                    case IR::Opcode::GlobalAtomicMinF32x2: case IR::Opcode::GlobalAtomicMaxF16x2:
                    case IR::Opcode::GlobalAtomicMaxF32x2:
                        has_any_global_write_or_atomic = true;
                        break;
                    default:
                        break;
                    }
                    if (has_any_global_write_or_atomic) break;
                }
                if (has_any_global_write_or_atomic) break;
            }
        }
        const bool will_use_sparse_bda =
            Shader::W86PbrIsamUboEnabled() &&
            profile.support_sparse_bda && profile.support_int64 &&
            program.info.uses_global_memory && !runtime_info.mesh_fallback &&
            (stage == Stage::Fragment || stage == Stage::VertexB) &&
            graphics_table_loads != 0 &&
            profile.unified_descriptor_binding &&
            profile.supported_spirv >= 0x00010400;
        can_gfx_uvec4_only =
            (W84EarlyPreambleShieldEnabled() || Shader::W86PbrIsamUboEnabled()) &&
            (stage == Stage::Fragment || stage == Stage::VertexB) &&
            !program.info.uses_render_area &&
            !program.info.native_global_bounds &&
            !program.info.stores_global_memory &&
            !has_any_global_write_or_atomic &&
            graphics_table_loads == 1 &&
            profile.unified_descriptor_binding &&
            profile.supported_spirv >= 0x00010400 &&
            profile.support_sparse_bda && profile.support_int64 &&
            (rescaling_push_constants.value == 0 || wants_sparse_bda || will_use_sparse_bda);
    }
    needs_linear_cbuf0_search = ComputeNeedsLinearCbuf0Search(program);
    DefineConstantBuffers(program.info, uniform_binding);
    DefineConstantBufferIndirectFunctions(program.info);
    if (Shader::W73CoalesceMemEnabled()) {
        ssbo_cbuf_align = Optimization::ComputeSsboCbufAlignments(program);
    } else {
        ssbo_cbuf_align.fill(4U);
    }
    if (Shader::W86PbrIsamUboEnabled() &&
        (stage == Stage::Fragment || stage == Stage::VertexB) &&
        !program.info.storage_buffers_descriptors.empty()) {
        for (const IR::Block* const blk : program.blocks) {
            for (const IR::Inst& inst : blk->Instructions()) {
                switch (inst.GetOpcode()) {
                case IR::Opcode::LoadStorageU8:
                case IR::Opcode::LoadStorageS8:
                case IR::Opcode::LoadStorageU16:
                case IR::Opcode::LoadStorageS16:
                case IR::Opcode::LoadStorage32:
                case IR::Opcode::LoadStorage64:
                case IR::Opcode::LoadStorage128: {
                    const IR::Value b_val{inst.Arg(0).Resolve()};
                    const IR::Value off_val{inst.Arg(1).Resolve()};
                    if (IsSubgroupUniformValueForSpirv(this, off_val, 10, false)) {
                        if (b_val.IsImmediate()) {
                            const u32 b_idx{b_val.U32()};
                            if (b_idx < Info::MAX_SSBOS) {
                                ssbo_has_uniform_load[b_idx] = true;
                            }
                        } else {
                            ssbo_has_dyn_binding_uniform_load = true;
                        }
                    }
                    break;
                }
                default:
                    break;
                }
            }
        }
    }
    DefineStorageBuffers(program.info, storage_binding, bindings.table_unified);
    DefineTextureBuffers(program.info, texture_binding, bindings.table_unified);
    DefineImageBuffers(program.info, image_binding, bindings.table_unified);
    DefineTextures(program.info, texture_binding, bindings.table_unified, bindings.texture_scaling_index);
    DefineImages(program.info, image_binding, bindings.table_unified, bindings.image_scaling_index);
    has_shared_memory = program.shared_memory_size > 0 || uses_shfl_transpose_lds;
    has_writable_storage_memory = program.info.uses_global_memory ||
        std::ranges::any_of(program.info.storage_buffers_descriptors,
                            [](const auto& d) { return d.is_written; });
    has_writable_image_memory =
        std::ranges::any_of(program.info.image_descriptors,
                            [](const auto& d) { return d.is_written; }) ||
        std::ranges::any_of(program.info.image_buffer_descriptors,
                            [](const auto& d) { return d.is_written; });
    DefineAttributeMemAccess(program.info);
    DefineWriteStorageCasLoopFunction(program.info);
    DefineGlobalMemoryFunctions(program);
    if (cs_pack2_direct) {
        DefineRescalingInputPushConstant();
    }
    DefineRescalingInput(program.info);
    DefineRenderArea(program.info);
}

EmitContext::~EmitContext() = default;

Id EmitContext::Def(const IR::Value& value) {
    if (!value.IsImmediate()) {
        return value.InstRecursive()->Definition<Id>();
    }
    switch (value.Type()) {
    case IR::Type::Void:
        // Void instructions are used for optional arguments (e.g. texture offsets)
        // They are not meant to be used in the SPIR-V module
        return Id{};
    case IR::Type::U1:
        return value.U1() ? true_value : false_value;
    case IR::Type::U32:
        return Const(value.U32());
    case IR::Type::U64:
        return Constant(U64, value.U64());
    case IR::Type::F32:
        return Const(value.F32());
    case IR::Type::F64:
        return Constant(F64[1], value.F64());
    default:
        throw NotImplementedException("Immediate type {}", value.Type());
    }
}

Id EmitContext::BitOffset8(const IR::Value& offset) {
    if (offset.IsImmediate()) {
        return Const((offset.U32() % 4) * 8);
    }
    return OpBitwiseAnd(U32[1], OpShiftLeftLogical(U32[1], Def(offset), Const(3u)), Const(24u));
}

Id EmitContext::BitOffset16(const IR::Value& offset) {
    if (offset.IsImmediate()) {
        return Const(((offset.U32() / 2) % 2) * 16);
    }
    return OpBitwiseAnd(U32[1], OpShiftLeftLogical(U32[1], Def(offset), Const(3u)), Const(16u));
}

void EmitContext::DefineCommonTypes(const Info& info) {
    void_id = TypeVoid();

    U1 = Name(TypeBool(), "u1");

    F32.Define(*this, TypeFloat(32), "f32");
    U32.Define(*this, TypeInt(32, false), "u32");
    S32.Define(*this, TypeInt(32, true), "s32");

    private_u32 = Name(TypePointer(spv::StorageClass::Private, U32[1]), "private_u32");

    input_f32 = Name(TypePointer(spv::StorageClass::Input, F32[1]), "input_f32");
    input_u32 = Name(TypePointer(spv::StorageClass::Input, U32[1]), "input_u32");
    input_s32 = Name(TypePointer(spv::StorageClass::Input, TypeInt(32, true)), "input_s32");

    output_f32 = Name(TypePointer(spv::StorageClass::Output, F32[1]), "output_f32");
    output_u32 = Name(TypePointer(spv::StorageClass::Output, U32[1]), "output_u32");

    if (info.uses_int8 && profile.support_int8) {
        AddCapability(spv::Capability::Int8);
        U8 = Name(TypeInt(8, false), "u8");
        S8 = Name(TypeInt(8, true), "s8");
    }
    if (info.uses_int16 && profile.support_int16) {
        AddCapability(spv::Capability::Int16);
        U16 = Name(TypeInt(16, false), "u16");
        S16 = Name(TypeInt(16, true), "s16");
    }
    if (info.uses_int64 && profile.support_int64) {
        AddCapability(spv::Capability::Int64);
        U64 = Name(TypeInt(64, false), "u64");
    }
    if (info.uses_fp16) {
        AddCapability(spv::Capability::Float16);
        F16.Define(*this, TypeFloat(16), "f16");
    }
    if (info.uses_fp64) {
        AddCapability(spv::Capability::Float64);
        F64.Define(*this, TypeFloat(64), "f64");
    }
}

void EmitContext::DefineCommonConstants() {
    true_value = ConstantTrue(U1);
    false_value = ConstantFalse(U1);
    u32_zero_value = Const(0U);
    f32_zero_value = Const(0.0f);
}

void EmitContext::DefineInterfaces(const IR::Program& program) {
    DefineInputs(program);
    DefineOutputs(program);
}

void EmitContext::DefineLocalMemory(const IR::Program& program) {
    static const bool local_mem_opt = [] {
        const char* const value = std::getenv("RX_VK_LOCAL_MEM_OPT");
        return value == nullptr || value[0] != '0';
    }();
    if (program.local_memory_size == 0 || (local_mem_opt && !program.info.uses_local_memory)) {
        return;
    }
    // (NX2navi ee6fbaf, maxwell.md 3.12) Local memory read before the shader writes it: the game's code finds 0 there on the
    // Switch; a Private array with no initializer is undefined, and NVIDIA's driver hands such a read another warp lane's
    // values (ClayFlute's clustered-light loop then added other pixels' light: objects lit neon, floors in 4x8 tiles). It
    // starts at zero now. EDEN_NX2_LOCAL_ZERO=0: no initializer (the old behaviour)
    static const bool zero_local = [] {
        const char* const value = std::getenv("EDEN_NX2_LOCAL_ZERO");
        return value == nullptr || value[0] != '0';
    }();
    if (local_mem_opt) {
        // If all LoadLocal/WriteLocal use constant word offsets, emit scalar Private u32 vars
        // only for accessed slots so Turnip nir_lower_vars_to_ssa promotes them to SSA registers.
        bool all_const = true;
        std::vector<u32> const_slots;
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                const auto op = inst.GetOpcode();
                if (op == IR::Opcode::LoadLocal || op == IR::Opcode::WriteLocal) {
                    const IR::Value off = inst.Arg(0).Resolve();
                    if (!off.IsImmediate()) {
                        all_const = false;
                        break;
                    }
                    const_slots.push_back(off.U32());
                }
            }
            if (!all_const) {
                break;
            }
        }
        if (all_const && !const_slots.empty()) {
            std::sort(const_slots.begin(), const_slots.end());
            const_slots.erase(std::unique(const_slots.begin(), const_slots.end()),
                              const_slots.end());
            for (const u32 slot : const_slots) {
                const Id var = zero_local
                                   ? AddGlobalVariable(private_u32, spv::StorageClass::Private,
                                                       u32_zero_value)
                                   : AddGlobalVariable(private_u32, spv::StorageClass::Private);
                local_memory_scalars.emplace(slot, var);
                if (profile.supported_spirv >= 0x00010400) {
                    interfaces.push_back(var);
                }
            }
            return;
        }
    }
    const u32 num_elements{Common::DivCeil(program.local_memory_size, 4U)};
    const Id element_type{TypeStruct(U32[1])};
    const Id type{TypeArray(element_type, Const(num_elements))};
    const Id pointer{TypePointer(spv::StorageClass::Private, type)};
    local_memory = zero_local ? AddGlobalVariable(pointer, spv::StorageClass::Private, ConstantNull(type))
                              : AddGlobalVariable(pointer, spv::StorageClass::Private);
    if (profile.supported_spirv >= 0x00010400) {
        interfaces.push_back(local_memory);
    }
}

void EmitContext::DefineSharedMemory(const IR::Program& program) {
    uses_explicit_workgroup_layout =
        stage == Stage::Compute && !program.info.uses_cooperative_matrix &&
        profile.support_explicit_workgroup_layout &&
        (!program.info.uses_int8 || profile.support_workgroup_layout_8bit_access) &&
        (!program.info.uses_int16 || profile.support_workgroup_layout_16bit_access);
    const u32 wg_threads{(cs_pack2_direct ? workgroup_size[0] * 2U : workgroup_size[0]) *
                         workgroup_size[1] * workgroup_size[2]};
    const auto make_standalone_shfl_lds = [&] {
        const Id type{TypeArray(U32[4], Const(wg_threads))};
        const Id ptr{TypePointer(spv::StorageClass::Workgroup, type)};
        shfl_transpose_lds = AddGlobalVariable(ptr, spv::StorageClass::Workgroup);
        shfl_transpose_lds_elem_ptr = TypePointer(spv::StorageClass::Workgroup, U32[4]);
        shfl_transpose_lds_is_block = false;
        shfl_transpose_lds_base_vec4 = 0U;
        if (profile.supported_spirv >= 0x00010400) {
            interfaces.push_back(shfl_transpose_lds);
        }
    };
    if (program.shared_memory_size == 0) {
        if (uses_shfl_transpose_lds) {
            make_standalone_shfl_lds();
        }
        return;
    }
    const u32 eff_shared_size{cs_pack2_shared_stride_bytes != 0U
                                  ? (cs_pack2_shared_stride_bytes * 2U)
                                  : (uses_priv_shared_mem ? (priv_shared_remaining_elems * 4U)
                                                          : program.shared_memory_size)};
    if (eff_shared_size == 0) {
        if (uses_shfl_transpose_lds) {
            make_standalone_shfl_lds();
        }
        return;
    }
    const bool lds_in_explicit{uses_shfl_transpose_lds && uses_explicit_workgroup_layout};
    const u32 shared_alloc_bytes{
        lds_in_explicit
            ? Common::AlignUp(eff_shared_size, 16U) + wg_threads * 16U
            : eff_shared_size};
    if (lds_in_explicit) {
        shfl_transpose_lds_base_vec4 = Common::AlignUp(eff_shared_size, 16U) / 16U;
    }
    const auto make{[&](Id element_type, u32 element_size) {
        const u32 num_elements{Common::DivCeil(shared_alloc_bytes, element_size)};
        const Id array_type{TypeArray(element_type, Const(num_elements))};
        Decorate(array_type, spv::Decoration::ArrayStride, element_size);

        const Id struct_type{TypeStruct(array_type)};
        MemberDecorate(struct_type, 0U, spv::Decoration::Offset, 0U);
        Decorate(struct_type, spv::Decoration::Block);

        const Id pointer{TypePointer(spv::StorageClass::Workgroup, struct_type)};
        const Id element_pointer{TypePointer(spv::StorageClass::Workgroup, element_type)};
        const Id variable{AddGlobalVariable(pointer, spv::StorageClass::Workgroup)};
        Decorate(variable, spv::Decoration::Aliased);
        interfaces.push_back(variable);

        return std::make_tuple(variable, element_pointer, pointer);
    }};
    if (uses_explicit_workgroup_layout) {
        AddExtension("SPV_KHR_workgroup_memory_explicit_layout");
        AddCapability(spv::Capability::WorkgroupMemoryExplicitLayoutKHR);
        if (program.info.uses_int8 && profile.support_int8) {
            AddCapability(spv::Capability::WorkgroupMemoryExplicitLayout8BitAccessKHR);
            std::tie(shared_memory_u8, shared_u8, std::ignore) = make(U8, 1);
        }
        if (program.info.uses_int16 && profile.support_int16) {
            AddCapability(spv::Capability::WorkgroupMemoryExplicitLayout16BitAccessKHR);
            std::tie(shared_memory_u16, shared_u16, std::ignore) = make(U16, 2);
        }
        if (program.info.uses_int64 && profile.support_int64) {
            std::tie(shared_memory_u64, shared_u64, std::ignore) = make(U64, 8);
        }
        std::tie(shared_memory_u32, shared_u32, shared_memory_u32_type) = make(U32[1], 4);
        std::tie(shared_memory_u32x2, shared_u32x2, std::ignore) = make(U32[2], 8);
        std::tie(shared_memory_u32x4, shared_u32x4, std::ignore) = make(U32[4], 16);
        if (uses_shfl_transpose_lds) {
            shfl_transpose_lds = shared_memory_u32x4;
            shfl_transpose_lds_elem_ptr = shared_u32x4;
            shfl_transpose_lds_is_block = true;
        }
        return;
    }
    const u32 num_elements{Common::DivCeil(eff_shared_size, 4U)};
    const Id type{TypeArray(U32[1], Const(num_elements))};
    shared_memory_u32_type = TypePointer(spv::StorageClass::Workgroup, type);

    shared_u32 = TypePointer(spv::StorageClass::Workgroup, U32[1]);
    shared_memory_u32 = AddGlobalVariable(shared_memory_u32_type, spv::StorageClass::Workgroup);
    interfaces.push_back(shared_memory_u32);
    if (uses_shfl_transpose_lds) {
        make_standalone_shfl_lds();
    }

    const Id func_type{TypeFunction(void_id, U32[1], U32[1])};
    const auto make_function{[&](u32 mask, u32 size) {
        const Id loop_header{OpLabel()};
        const Id continue_block{OpLabel()};
        const Id merge_block{OpLabel()};

        const Id func{OpFunction(void_id, spv::FunctionControlMask::MaskNone, func_type)};
        const Id offset{OpFunctionParameter(U32[1])};
        const Id insert_value{OpFunctionParameter(U32[1])};
        AddLabel();
        const Id expected_var{AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]),
                                               spv::StorageClass::Function)};
        const Id tries_var{CasTriesVariable(*this)};   // (with the other variable, before any other instruction)
        const Id word_offset{OpShiftRightArithmetic(U32[1], offset, Const(2U))};
        const Id shift_offset{OpShiftLeftLogical(U32[1], offset, Const(3U))};
        const Id bit_offset{OpBitwiseAnd(U32[1], shift_offset, Const(mask))};
        const Id count{Const(size)};
        const Id word_pointer{OpAccessChain(shared_u32, shared_memory_u32, word_offset)};
        OpStore(expected_var, OpLoad(U32[1], word_pointer));
        OpBranch(loop_header);

        AddLabel(loop_header);
        OpLoopMerge(merge_block, continue_block, spv::LoopControlMask::MaskNone);
        OpBranch(continue_block);

        AddLabel(continue_block);
        const Id old_value{OpLoad(U32[1], expected_var)};
        const Id new_value{OpBitFieldInsert(U32[1], old_value, insert_value, bit_offset, count)};
        const Id atomic_res{OpAtomicCompareExchange(U32[1], word_pointer, Const(1U), u32_zero_value,
                                                    u32_zero_value, new_value, old_value)};
        OpStore(expected_var, atomic_res);
        const Id success{OpIEqual(U1, atomic_res, old_value)};
        OpBranchConditional(CasLoopDone(*this, tries_var, success), merge_block, loop_header);

        AddLabel(merge_block);
        OpReturn();
        OpFunctionEnd();
        return func;
    }};
    if (program.info.uses_int8) {
        shared_store_u8_func = make_function(24, 8);
    }
    if (program.info.uses_int16) {
        shared_store_u16_func = make_function(16, 16);
    }
}

void EmitContext::DefineSharedMemoryFunctions(const IR::Program& program) {
    if (program.info.uses_shared_increment) {
        increment_cas_shared = CasLoop(*this, Operation::Increment, shared_memory_u32_type,
                                       shared_u32, U32[1], spv::Scope::Workgroup);
    }
    if (program.info.uses_shared_decrement) {
        decrement_cas_shared = CasLoop(*this, Operation::Decrement, shared_memory_u32_type,
                                       shared_u32, U32[1], spv::Scope::Workgroup);
    }
}

void EmitContext::DefineAttributeMemAccess(const Info& info) {
    const auto make_load{[&] {
        const bool is_array{stage == Stage::Geometry};
        const Id end_block{OpLabel()};
        const Id default_label{OpLabel()};

        const Id func_type_load{is_array ? TypeFunction(F32[1], U32[1], U32[1])
                                         : TypeFunction(F32[1], U32[1])};
        const Id func{OpFunction(F32[1], spv::FunctionControlMask::MaskNone, func_type_load)};
        const Id offset{OpFunctionParameter(U32[1])};
        const Id vertex{is_array ? OpFunctionParameter(U32[1]) : Id{}};

        AddLabel();
        const Id base_index{OpShiftRightArithmetic(U32[1], offset, Const(2U))};
        const Id masked_index{OpBitwiseAnd(U32[1], base_index, Const(3U))};
        const Id compare_index{OpShiftRightArithmetic(U32[1], base_index, Const(2U))};
        std::vector<Sirit::Literal> literals;
        std::vector<Id> labels;
        if (info.loads.AnyComponent(IR::Attribute::PositionX)) {
            literals.push_back(static_cast<u32>(IR::Attribute::PositionX) >> 2);
            labels.push_back(OpLabel());
        }
        const u32 base_attribute_value = static_cast<u32>(IR::Attribute::Generic0X) >> 2;
        for (u32 index = 0; index < static_cast<u32>(IR::NUM_GENERICS); ++index) {
            if (!info.loads.Generic(index)) {
                continue;
            }
            literals.push_back(base_attribute_value + index);
            labels.push_back(OpLabel());
        }
        OpSelectionMerge(end_block, spv::SelectionControlMask::MaskNone);
        OpSwitch(compare_index, default_label, literals, labels);
        AddLabel(default_label);
        OpReturnValue(Const(0.0f));
        size_t label_index{0};
        if (info.loads.AnyComponent(IR::Attribute::PositionX)) {
            AddLabel(labels[label_index]);
            const Id pointer{[&]() {
                if (need_input_position_indirect) {
                    if (is_array)
                        return OpAccessChain(input_f32, input_position, vertex, u32_zero_value,
                                             masked_index);
                    else
                        return OpAccessChain(input_f32, input_position, u32_zero_value,
                                             masked_index);
                } else {
                    if (is_array)
                        return OpAccessChain(input_f32, input_position, vertex, masked_index);
                    else
                        return OpAccessChain(input_f32, input_position, masked_index);
                }
            }()};
            const Id result{OpLoad(F32[1], pointer)};
            OpReturnValue(result);
            ++label_index;
        }
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            if (!info.loads.Generic(index)) {
                continue;
            }
            AddLabel(labels[label_index]);
            const auto& generic{input_generics.at(index)};
            const Id generic_id{generic.id};
            if (!ValidId(generic_id)) {
                OpReturnValue(Const(0.0f));
                ++label_index;
                continue;
            }
            const Id pointer{
                is_array ? OpAccessChain(generic.pointer_type, generic_id, vertex, masked_index)
                         : OpAccessChain(generic.pointer_type, generic_id, masked_index)};
            const Id value{OpLoad(generic.component_type, pointer)};
            const Id result{[this, generic, value]() {
                switch (generic.load_op) {
                case InputGenericLoadOp::Bitcast:
                    return OpBitcast(F32[1], value);
                case InputGenericLoadOp::SToF:
                    return OpConvertSToF(F32[1], value);
                case InputGenericLoadOp::UToF:
                    return OpConvertUToF(F32[1], value);
                default:
                    return value;
                };
            }()};
            OpReturnValue(result);
            ++label_index;
        }
        AddLabel(end_block);
        OpUnreachable();
        OpFunctionEnd();
        return func;
    }};
    const auto make_store{[&] {
        const Id end_block{OpLabel()};
        const Id default_label{OpLabel()};

        const Id func_type_store{TypeFunction(void_id, U32[1], F32[1])};
        const Id func{OpFunction(void_id, spv::FunctionControlMask::MaskNone, func_type_store)};
        const Id offset{OpFunctionParameter(U32[1])};
        const Id store_value{OpFunctionParameter(F32[1])};
        AddLabel();
        const Id base_index{OpShiftRightArithmetic(U32[1], offset, Const(2U))};
        const Id masked_index{OpBitwiseAnd(U32[1], base_index, Const(3U))};
        const Id compare_index{OpShiftRightArithmetic(U32[1], base_index, Const(2U))};
        std::vector<Sirit::Literal> literals;
        std::vector<Id> labels;
        if (info.stores.AnyComponent(IR::Attribute::PositionX)) {
            literals.push_back(static_cast<u32>(IR::Attribute::PositionX) >> 2);
            labels.push_back(OpLabel());
        }
        const u32 base_attribute_value = static_cast<u32>(IR::Attribute::Generic0X) >> 2;
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            if (!info.stores.Generic(index)) {
                continue;
            }
            literals.push_back(base_attribute_value + static_cast<u32>(index));
            labels.push_back(OpLabel());
        }
        if (info.stores.ClipDistances()) {
            if (profile.max_user_clip_distances >= 4) {
                literals.push_back(static_cast<u32>(IR::Attribute::ClipDistance0) >> 2);
                labels.push_back(OpLabel());
            }
            if (profile.max_user_clip_distances >= 8) {
                literals.push_back(static_cast<u32>(IR::Attribute::ClipDistance4) >> 2);
                labels.push_back(OpLabel());
            }
        }
        OpSelectionMerge(end_block, spv::SelectionControlMask::MaskNone);
        OpSwitch(compare_index, default_label, literals, labels);
        AddLabel(default_label);
        OpReturn();
        size_t label_index{0};
        if (info.stores.AnyComponent(IR::Attribute::PositionX)) {
            AddLabel(labels[label_index]);
            const Id pointer{OpAccessChain(output_f32, output_position, masked_index)};
            OpStore(pointer, store_value);
            OpReturn();
            ++label_index;
        }
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            if (!info.stores.Generic(index)) {
                continue;
            }
            if (output_generics[index][0].num_components != 4) {
                throw NotImplementedException("Physical stores and transform feedbacks");
            }
            AddLabel(labels[label_index]);
            const Id generic_id{output_generics[index][0].id};
            const Id pointer{OpAccessChain(output_f32, generic_id, masked_index)};
            OpStore(pointer, store_value);
            OpReturn();
            ++label_index;
        }
        if (info.stores.ClipDistances()) {
            if (profile.max_user_clip_distances >= 4) {
                AddLabel(labels[label_index]);
                const Id pointer{OpAccessChain(output_f32, clip_distances, masked_index)};
                OpStore(pointer, store_value);
                OpReturn();
                ++label_index;
            }
            if (profile.max_user_clip_distances >= 8) {
                AddLabel(labels[label_index]);
                const Id fixed_index{OpIAdd(U32[1], masked_index, Const(4U))};
                const Id pointer{OpAccessChain(output_f32, clip_distances, fixed_index)};
                OpStore(pointer, store_value);
                OpReturn();
                ++label_index;
            }
        }
        AddLabel(end_block);
        OpUnreachable();
        OpFunctionEnd();
        return func;
    }};
    if (info.loads_indexed_attributes) {
        indexed_load_func = make_load();
    }
    if (info.stores_indexed_attributes) {
        indexed_store_func = make_store();
    }
}

void EmitContext::DefineWriteStorageCasLoopFunction(const Info& info) {
    if (profile.support_int8 && profile.support_int16) {
        return;
    }
    if (!info.uses_int8 && !info.uses_int16) {
        return;
    }

    AddCapability(spv::Capability::VariablePointersStorageBuffer);

    const Id ptr_type{TypePointer(spv::StorageClass::StorageBuffer, U32[1])};
    const Id func_type{TypeFunction(void_id, ptr_type, U32[1], U32[1], U32[1])};
    const Id func{OpFunction(void_id, spv::FunctionControlMask::MaskNone, func_type)};
    const Id pointer{OpFunctionParameter(ptr_type)};
    const Id value{OpFunctionParameter(U32[1])};
    const Id bit_offset{OpFunctionParameter(U32[1])};
    const Id bit_count{OpFunctionParameter(U32[1])};

    AddLabel();
    // Each attempt expects the word the previous compare-exchange returned (see CasLoop).
    const Id expected_var{
        AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]), spv::StorageClass::Function)};
    const Id tries_var{CasTriesVariable(*this)};   // (with the other variable, before any other instruction)
    OpStore(expected_var, OpLoad(U32[1], pointer));
    const Id scope_device{Const(1u)};
    const Id ordering_relaxed{u32_zero_value};
    const Id body_label{OpLabel()};
    const Id continue_label{OpLabel()};
    const Id endloop_label{OpLabel()};
    const Id beginloop_label{OpLabel()};
    OpBranch(beginloop_label);

    AddLabel(beginloop_label);
    OpLoopMerge(endloop_label, continue_label, spv::LoopControlMask::MaskNone);
    OpBranch(body_label);

    AddLabel(body_label);
    const Id expected_value{OpLoad(U32[1], expected_var)};
    const Id desired_value{OpBitFieldInsert(U32[1], expected_value, value, bit_offset, bit_count)};
    const Id actual_value{OpAtomicCompareExchange(U32[1], pointer, scope_device, ordering_relaxed,
                                                  ordering_relaxed, desired_value, expected_value)};
    OpStore(expected_var, actual_value);
    const Id store_successful{OpIEqual(U1, expected_value, actual_value)};
    OpBranchConditional(CasLoopDone(*this, tries_var, store_successful), endloop_label, continue_label);

    AddLabel(endloop_label);
    OpReturn();

    AddLabel(continue_label);
    OpBranch(beginloop_label);

    OpFunctionEnd();

    write_storage_cas_loop_func = func;
}

// (claysong) The page table of guest memory for pointers no bound buffer holds: 4 KB pages from this base, a device address each
constexpr unsigned long long kGuestPagesBase = 0x1000000000ull;
constexpr unsigned long long kGuestPagesBytes = 8ull << 30;
// (a second window, its entries after the first's: the pools the game's GPU allocator puts below 512 GB, where its storage
// buffers are. Pointers there read 0 with the first alone. 16 GB from 496 GB: the pool census saw some at 506 GB)
#ifdef __ANDROID__
constexpr unsigned long long kGuestPagesBase2 = 0x3c00000000ull;
#else
constexpr unsigned long long kGuestPagesBase2 = 0x7c00000000ull;
#endif
constexpr unsigned long long kGuestPagesBytes2 = 16ull << 30;
// (and a third, after the second's: NVN's virtual pools from 1 TB (nvn_native.c VBASE), their entries the memory behind each
// virtual page, written where a storage buffer there is bound (vk_memory.cpp memory_table_cover))
constexpr unsigned long long kGuestPagesBase3 = 0x10000000000ull;
constexpr unsigned long long kGuestPagesBytes3 = 4ull << 30;
static_assert(kGuestPageWindows[0].base == kGuestPagesBase && kGuestPageWindows[0].bytes == kGuestPagesBytes &&
                  kGuestPageWindows[1].base == kGuestPagesBase2 && kGuestPageWindows[1].bytes == kGuestPagesBytes2 &&
                  kGuestPageWindows[2].base == kGuestPagesBase3 && kGuestPageWindows[2].bytes == kGuestPagesBytes3,
              "guest_page_fast32.h's windows are these");

bool EmitContext::ComputeNeedsLinearCbuf0Search(const IR::Program& program) const {
    const Info& info{program.info};
    if (!info.uses_global_memory || !profile.support_int64) {
        return false;
    }
    static const bool lazy_gm{!getenv("RX_VK_LAZY_GM_HELPERS") || atoi(getenv("RX_VK_LAZY_GM_HELPERS")) != 0};
    bool has_load_8{!lazy_gm}, has_load_16{!lazy_gm}, has_load_32{!lazy_gm}, has_load_64{!lazy_gm}, has_load_128{!lazy_gm};
    bool has_write_8{!lazy_gm}, has_write_16{!lazy_gm}, has_write_32{!lazy_gm}, has_write_64{!lazy_gm}, has_write_128{!lazy_gm};
    std::array<bool, 9> has_atomic_u32{};
    has_atomic_u32.fill(!lazy_gm);
    bool has_atomic_cas_u32{!lazy_gm};
    bool has_atomic_add_f32{!lazy_gm};
    bool has_coalesced_load{false};
    bool has_coalesced_write{false};
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            switch (inst.GetOpcode()) {
            case IR::Opcode::LoadGlobalU8:
            case IR::Opcode::LoadGlobalS8:
                has_load_8 = true;
                break;
            case IR::Opcode::LoadGlobalU16:
            case IR::Opcode::LoadGlobalS16:
                has_load_16 = true;
                break;
            case IR::Opcode::LoadGlobal32:
                has_load_32 = true;
                break;
            case IR::Opcode::LoadGlobal64:
                has_load_64 = true;
                if (inst.Flags<u32>() != 0U) has_coalesced_load = true;
                break;
            case IR::Opcode::LoadGlobal128:
                has_load_128 = true;
                if (inst.Flags<u32>() != 0U) has_coalesced_load = true;
                break;
            case IR::Opcode::WriteGlobalU8:
            case IR::Opcode::WriteGlobalS8:
                has_write_8 = true;
                break;
            case IR::Opcode::WriteGlobalU16:
            case IR::Opcode::WriteGlobalS16:
                has_write_16 = true;
                break;
            case IR::Opcode::WriteGlobal32:
                has_write_32 = true;
                break;
            case IR::Opcode::WriteGlobal64:
                has_write_64 = true;
                if (inst.Flags<u32>() != 0U) has_coalesced_write = true;
                break;
            case IR::Opcode::WriteGlobal128:
                has_write_128 = true;
                if (inst.Flags<u32>() != 0U) has_coalesced_write = true;
                break;
            case IR::Opcode::GlobalAtomicIAdd32: has_atomic_u32[0] = true; break;
            case IR::Opcode::GlobalAtomicSMin32: has_atomic_u32[1] = true; break;
            case IR::Opcode::GlobalAtomicUMin32: has_atomic_u32[2] = true; break;
            case IR::Opcode::GlobalAtomicSMax32: has_atomic_u32[3] = true; break;
            case IR::Opcode::GlobalAtomicUMax32: has_atomic_u32[4] = true; break;
            case IR::Opcode::GlobalAtomicAnd32:  has_atomic_u32[5] = true; break;
            case IR::Opcode::GlobalAtomicOr32:   has_atomic_u32[6] = true; break;
            case IR::Opcode::GlobalAtomicXor32:  has_atomic_u32[7] = true; break;
            case IR::Opcode::GlobalAtomicExchange32: has_atomic_u32[8] = true; break;
            case IR::Opcode::GlobalAtomicCompareExchange32: has_atomic_cas_u32 = true; break;
            case IR::Opcode::GlobalAtomicAddF32: has_atomic_add_f32 = true; break;
            default:
                break;
            }
        }
    }
    if (!lazy_gm) {
        has_load_8 = has_load_16 = has_load_32 = has_load_64 = has_load_128 = true;
        has_write_8 = has_write_16 = has_write_32 = has_write_64 = has_write_128 = true;
    }
    const bool any_load{has_load_8 || has_load_16 || has_load_32 || has_load_64 || has_load_128};
    const char* const gp_test{getenv("RX_VK_GP_TEST")};
    const int gp_level{gp_test ? atoi(gp_test) : 3};
    const bool graphics_stage{stage == Stage::VertexB || stage == Stage::Fragment};
    const bool follow_pointers{stage == Stage::Compute || (graphics_stage && !info.uses_render_area)};
    const bool native_mesh_table{(stage == Stage::Task || stage == Stage::Mesh) && !mesh_fallback && wants_guest_pages};
    const bool will_want_guest_pages{wants_guest_pages || follow_pointers || native_mesh_table};
    const bool has_rescaling_pc{
        Sirit::ValidId(rescaling_push_constants) ||
        ((follow_pointers || native_mesh_table) && profile.unified_descriptor_binding)};
    static const bool follow_stores{env_on("RX_VK_FOLLOW_STORES")};
    const bool table_stage{graphics_stage || stage == Stage::Compute || stage == Stage::Task || stage == Stage::Mesh};
    const bool graphics_table{graphics_table_loads != 0 && table_stage && will_want_guest_pages &&
                              has_rescaling_pc && profile.supported_spirv >= 0x00010400};
    const bool table_alone{graphics_table && graphics_table_loads == 1};
    const bool table_check{graphics_table && graphics_table_loads == 2 &&
                           !(mesh_fallback && (stage == Stage::Task || stage == Stage::Mesh))};
    const bool fallback_pages{mesh_fallback_pages && mesh_fallback && (stage == Stage::Task || stage == Stage::Mesh) &&
                              will_want_guest_pages && has_rescaling_pc &&
                              profile.supported_spirv >= 0x00010400};
    const bool will_use_page_load_only{fallback_pages || table_alone};
    const bool will_want_sparse_bda{
        wants_sparse_bda ||
        (profile.support_sparse_bda &&
         (stage != Stage::Compute || mesh_fallback || profile.support_sparse_bda_compute) &&
         will_want_guest_pages && has_rescaling_pc)};
    const bool w83_sparse_stores{(Shader::W83SparseBdaStoresEnabled() || Shader::W96CsBdaStoresEnabled()) &&
                                 will_want_sparse_bda && follow_pointers && gp_level >= 3 && !table_check &&
                                 has_rescaling_pc};
    const bool w86_sparse_sink_stores{Shader::W86SparseSinkStoresEnabled() && will_want_sparse_bda &&
                                      follow_pointers && gp_level >= 3 && !table_check && has_rescaling_pc};
    const bool will_use_page_write_only{
        will_use_page_load_only && (follow_stores || w83_sparse_stores || w86_sparse_sink_stores) &&
        gp_level >= 3 && !table_check};
    const bool narrow_psb{NarrowPsbEnabled()};
    const bool use_psb_u8{narrow_psb && profile.support_int8 &&
                          profile.support_storage_buffer_8bit && Sirit::ValidId(U8)};
    const bool use_psb_u16{narrow_psb && profile.support_int16 &&
                           profile.support_storage_buffer_16bit && Sirit::ValidId(U16)};
    const bool will_make_write_page_u8{will_use_page_write_only && use_psb_u8 && has_write_8};
    const bool will_make_write_page_u16{will_use_page_write_only && use_psb_u16 && has_write_16};
    const bool will_make_write_page_u32{
        will_use_page_write_only &&
        (has_write_32 || (has_coalesced_write && (!will_want_sparse_bda || !has_rescaling_pc)))};
    const bool will_make_write_page_u32x2{will_use_page_write_only && has_write_64};
    const bool will_make_write_page_u32x4{will_use_page_write_only && has_write_128};
    const bool will_make_write_global_u8{
        narrow_psb && info.stores_global_memory && profile.support_descriptor_aliasing &&
        has_write_8 && !will_make_write_page_u8 && profile.support_int8 &&
        profile.support_storage_buffer_8bit && info.uses_int8 && Sirit::ValidId(U8)};
    const bool will_make_write_global_u16{
        narrow_psb && info.stores_global_memory && profile.support_descriptor_aliasing &&
        has_write_16 && !will_make_write_page_u16 && profile.support_int16 &&
        profile.support_storage_buffer_16bit && info.uses_int16 && Sirit::ValidId(U16)};
    const bool needs_narrow_cas{
        (has_write_8 && !will_make_write_global_u8 && !will_make_write_page_u8) ||
        (has_write_16 && !will_make_write_global_u16 && !will_make_write_page_u16)};
    const bool any_atomic{
        has_atomic_cas_u32 ||
        std::any_of(has_atomic_u32.begin(), has_atomic_u32.end(), [](bool v) { return v; })};
    if (table_check) return true;
    if (!will_use_page_load_only && any_load) return true;
    if (has_coalesced_load && (!will_use_page_load_only || !will_want_sparse_bda || !has_rescaling_pc)) return true;
    if (has_coalesced_write && (!will_use_page_write_only || !will_want_sparse_bda || !has_rescaling_pc)) return true;
    if (info.stores_global_memory) {
        if ((has_write_32 && !will_make_write_page_u32) ||
            (has_write_64 && !will_make_write_page_u32x2) ||
            (has_write_128 && !will_make_write_page_u32x4)) {
            return true;
        }
        if (will_make_write_global_u8 || will_make_write_global_u16) {
            return true;
        }
        if (!w83_sparse_stores && (any_atomic || needs_narrow_cas || has_atomic_add_f32)) {
            return true;
        }
    }
    return false;
}

void EmitContext::DefineGlobalMemoryFunctions(const IR::Program& program) {
    const Info& info{program.info};
    if (!info.uses_global_memory || !profile.support_int64) {
        return;
    }
    static const bool lazy_gm{!getenv("RX_VK_LAZY_GM_HELPERS") || atoi(getenv("RX_VK_LAZY_GM_HELPERS")) != 0};
    bool has_load_8{!lazy_gm}, has_load_16{!lazy_gm}, has_load_32{!lazy_gm}, has_load_64{!lazy_gm}, has_load_128{!lazy_gm};
    bool has_write_8{!lazy_gm}, has_write_16{!lazy_gm}, has_write_32{!lazy_gm}, has_write_64{!lazy_gm}, has_write_128{!lazy_gm};
    std::array<bool, 9> has_atomic_u32{};
    has_atomic_u32.fill(!lazy_gm);
    bool has_atomic_cas_u32{!lazy_gm};
    bool has_atomic_add_f32{!lazy_gm};
    bool has_coalesced_load{false};
    bool has_coalesced_write{false};
    u32 num_global_ops{0};
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            switch (inst.GetOpcode()) {
            case IR::Opcode::LoadGlobalU8:
            case IR::Opcode::LoadGlobalS8:
                has_load_8 = true;
                ++num_global_ops;
                break;
            case IR::Opcode::LoadGlobalU16:
            case IR::Opcode::LoadGlobalS16:
                has_load_16 = true;
                ++num_global_ops;
                break;
            case IR::Opcode::LoadGlobal32:
                has_load_32 = true;
                ++num_global_ops;
                break;
            case IR::Opcode::LoadGlobal64:
                has_load_64 = true;
                if (inst.Flags<u32>() != 0U) {
                    has_coalesced_load = true;
                }
                ++num_global_ops;
                break;
            case IR::Opcode::LoadGlobal128:
                has_load_128 = true;
                if (inst.Flags<u32>() != 0U) {
                    has_coalesced_load = true;
                }
                ++num_global_ops;
                break;
            case IR::Opcode::WriteGlobalU8:
            case IR::Opcode::WriteGlobalS8:
                has_write_8 = true;
                ++num_global_ops;
                break;
            case IR::Opcode::WriteGlobalU16:
            case IR::Opcode::WriteGlobalS16:
                has_write_16 = true;
                ++num_global_ops;
                break;
            case IR::Opcode::WriteGlobal32:
                has_write_32 = true;
                ++num_global_ops;
                break;
            case IR::Opcode::WriteGlobal64:
                has_write_64 = true;
                if (inst.Flags<u32>() != 0U) {
                    has_coalesced_write = true;
                }
                ++num_global_ops;
                break;
            case IR::Opcode::WriteGlobal128:
                has_write_128 = true;
                if (inst.Flags<u32>() != 0U) {
                    has_coalesced_write = true;
                }
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicIAdd32:
                has_atomic_u32[0] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicSMin32:
                has_atomic_u32[1] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicUMin32:
                has_atomic_u32[2] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicSMax32:
                has_atomic_u32[3] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicUMax32:
                has_atomic_u32[4] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicAnd32:
                has_atomic_u32[5] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicOr32:
                has_atomic_u32[6] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicXor32:
                has_atomic_u32[7] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicExchange32:
                has_atomic_u32[8] = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicCompareExchange32:
                has_atomic_cas_u32 = true;
                ++num_global_ops;
                break;
            case IR::Opcode::GlobalAtomicAddF32:
                has_atomic_add_f32 = true;
                ++num_global_ops;
                break;
            default:
                break;
            }
        }
    }
    if (!lazy_gm) {
        has_load_8 = has_load_16 = has_load_32 = has_load_64 = has_load_128 = true;
        has_write_8 = has_write_16 = has_write_32 = has_write_64 = has_write_128 = true;
    }
    const bool any_load{has_load_8 || has_load_16 || has_load_32 || has_load_64 || has_load_128};
    const bool any_write{has_write_8 || has_write_16 || has_write_32 || has_write_64 || has_write_128};
    // (claysong) A pointer that is in no bound buffer. Eden gave such a load 0, and the game's foliage culling follows pointers read from its
    // storage buffers to all of a forest's data: it read zeros, and left out every tree, fern and blade of grass. The console's GPU just reads
    // memory: here a page table (vk_memory.cpp) takes the guest address to its pool's device address.
    const char* const gp_test{getenv("RX_VK_GP_TEST")};   // (1: the addressing model alone, 2: and the table's load, 3 or unset: all of it)
    const int gp_level{gp_test ? atoi(gp_test) : 3};
    // (the culling; a graphics stage with it hung the renderer at a load)
    // (not the task and mesh stages: tried for the foliage, which it did not bring back)
    // (EvilOOT: vertex and fragment stages too, as the fallback only: an access no bound buffer holds read 0 there (ForestFolk's
    // pond came out grey, not green). The pointer pass leaves graphics stages as they were, so what was found before still is,
    // and the menus' text stays. Not where the stage has the render area's push block: a stage has one push block)
    const bool graphics_stage{stage == Stage::VertexB || stage == Stage::Fragment};
    const bool follow_pointers{stage == Stage::Compute || (graphics_stage && !info.uses_render_area)};
    // (claysong) a native task or mesh stage with the page table's member wanted (the constructor): addresses, and the push block
    // that holds the table's, for its loads through the table (table_stage below). Its searches are left as they were: no
    // follow_pointers fallback for its stores
    const bool native_mesh_table{(stage == Stage::Task || stage == Stage::Mesh) && !mesh_fallback && wants_guest_pages};
    Id ptr_u64{};
    if (follow_pointers || native_mesh_table) {
        wants_guest_pages = true;
        if (profile.unified_descriptor_binding && rescaling_push_constants.value == 0) DefineRescalingInputPushConstant();   // (the table's address is in it)
        AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
        AddExtension("SPV_KHR_physical_storage_buffer");
        SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);
        ptr_u64 = TypePointer(spv::StorageClass::PhysicalStorageBuffer, U64);
    }
    // (a load through an address as glslang makes one: a pointer to a laid-out block, its member read. A pointer to a bare scalar crashed
    // NVIDIA's shader compiler)
    std::map<u32, std::pair<Id, Id>> psb_types;   // (by the type's id)
    const auto psb_load = [&](Id type, Id address, u32 align) {
        auto it = psb_types.find(type.value);
        if (it == psb_types.end()) {
            const Id block{TypeStruct(type)};
            Decorate(block, spv::Decoration::Block);
            MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
            it = psb_types.emplace(type.value, std::make_pair(TypePointer(spv::StorageClass::PhysicalStorageBuffer, block),
                                                        TypePointer(spv::StorageClass::PhysicalStorageBuffer, type))).first;
        }
        const Id member{OpAccessChain(it->second.second, OpConvertUToPtr(it->second.first, address), Const(0U))};
        return OpLoad(type, member, spv::MemoryAccessMask::Aligned, align);
    };
    std::map<u32, std::pair<Id, Id>> psb_ro_types;
    const auto psb_load_ro = [&](Id type, Id address, u32 align) {
        auto it = psb_ro_types.find(type.value);
        if (it == psb_ro_types.end()) {
            const Id block{TypeStruct(type)};
            Decorate(block, spv::Decoration::Block);
            MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
            MemberDecorate(block, 0, spv::Decoration::NonWritable);
            it = psb_ro_types.emplace(type.value, std::make_pair(TypePointer(spv::StorageClass::PhysicalStorageBuffer, block),
                                                                 TypePointer(spv::StorageClass::PhysicalStorageBuffer, type))).first;
        }
        const Id member{OpAccessChain(it->second.second, OpConvertUToPtr(it->second.first, address), Const(0U))};
        return OpLoad(type, member, spv::MemoryAccessMask::Aligned, align);
    };
    const auto psb_member = [&](Id type, Id address) {   // (a pointer to a value at an address, for stores and atomics)
        auto it = psb_types.find(type.value);
        if (it == psb_types.end()) {
            const Id block{TypeStruct(type)};
            Decorate(block, spv::Decoration::Block);
            MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
            it = psb_types.emplace(type.value, std::make_pair(TypePointer(spv::StorageClass::PhysicalStorageBuffer, block),
                                                        TypePointer(spv::StorageClass::PhysicalStorageBuffer, type))).first;
        }
        return OpAccessChain(it->second.second, OpConvertUToPtr(it->second.first, address), Const(0U));
    };
    // (the page table's lookup of addr: hit(target) is called in the block where the page is mapped, its device address in target,
    // and must end that block (a return). Falls through after it)
    // (RX_VK_FOLLOW_STORES=1: writes and atomics through the table too; off by default, see the storage buffer pass)
    static const bool follow_stores{env_on("RX_VK_FOLLOW_STORES")};
    // (claysong, mma_layout.h graphics_table_loads) a vertex, fragment or compute stage that has the table, the task and mesh
    // stages, native and the mesh fallback's: its loads through it alone (1), or the search kept and checked against it (2, not
    // the fallback's task and mesh stages: the miss log's buffer is not theirs). Not where the render area's push block leaves
    // no table (follow_pointers). A native task or mesh stage inlines its load helpers (#994, define_load): with the search,
    // every bound storage buffer's range tested at every load
    const bool table_stage{graphics_stage || stage == Stage::Compute || stage == Stage::Task || stage == Stage::Mesh};
    const bool graphics_table{graphics_table_loads != 0 && table_stage && wants_guest_pages &&
                              rescaling_push_constants.value != 0 && profile.supported_spirv >= 0x00010400};
    const bool table_alone{graphics_table && graphics_table_loads == 1};
    const bool table_check{graphics_table && graphics_table_loads == 2 &&
                           !(mesh_fallback && (stage == Stage::Task || stage == Stage::Mesh))};
    // (claysong) size: the access's bytes. An access that runs past its 4 KB page is left to the miss path: the table maps pages one
    // by one, the next page may be another allocation's or none, and a 16-byte read at a page's end faulted the device (the culling
    // passes 53caac5f, b6122162 at a save's load)
    // (claysong) where an address's entry is in the table: inside one of its windows (page_table_census.h kPageWindows), its page
    // numbered after the windows before it
    const auto table_window = [&](Id addr) {
        const Id offset_a{OpISub(U64, addr, Constant(U64, u64{kGuestPagesBase}))};
        const Id offset_b{OpISub(U64, addr, Constant(U64, u64{kGuestPagesBase2}))};
        const Id offset_c{OpISub(U64, addr, Constant(U64, u64{kGuestPagesBase3}))};
        const Id in_a{OpULessThan(U1, offset_a, Constant(U64, u64{kGuestPagesBytes}))};
        const Id in_b{OpULessThan(U1, offset_b, Constant(U64, u64{kGuestPagesBytes2}))};
        const Id in_c{OpULessThan(U1, offset_c, Constant(U64, u64{kGuestPagesBytes3}))};
        const Id page_c{OpIAdd(U64, OpShiftRightLogical(U64, offset_c, Const(12U)),
                               Constant(U64, u64{(kGuestPagesBytes + kGuestPagesBytes2) >> 12}))};
        const Id page_b{OpIAdd(U64, OpShiftRightLogical(U64, offset_b, Const(12U)), Constant(U64, u64{kGuestPagesBytes >> 12}))};
        const Id page_index{OpSelect(U64, in_a, OpShiftRightLogical(U64, offset_a, Const(12U)), OpSelect(U64, in_b, page_b, page_c))};
        return std::pair{OpLogicalOr(U1, in_a, OpLogicalOr(U1, in_b, in_c)), page_index};
    };
    // (claysong, guest_page_fast32.h; RX_VK_GP_FAST32, from #2515's) the same lookup in 32-bit words: whether addr is in a window,
    // its entry's byte in the table (entries < 2^23, so 8 bytes each fit in 32 bits) and its byte in the page. Exactly
    // fast32_lookup's operations; GCN has no 64-bit add or compare, and its 64-bit shift is a slow one
    static const bool fast32{!getenv("RX_VK_GP_FAST32") || atoi(getenv("RX_VK_GP_FAST32")) != 0};
    struct Lookup32 {
        Id in_window, slot_bytes, offset;
    };
    const auto table_window32 = [&](Id addr) {
        const Id words{OpBitcast(U32[2], addr)};
        const Id lo{OpCompositeExtract(U32[1], words, 0U)};
        const Id hi{OpCompositeExtract(U32[1], words, 1U)};
        const auto& w{kGuestPageWindows32};
        const bool w62_opt{W62MeshOptEnabled()};
        const auto in = [&](int i) {
            const Id masked{(w62_opt && w[i].mask == ~0U)
                                ? hi
                                : OpBitwiseAnd(U32[1], hi, Const(w[i].mask))};
            return OpIEqual(U1, masked, Const(w[i].base_hi));
        };
        const Id in_a{in(0)};
        const Id in_b{in(1)};
        const Id in_c{in(2)};
        const Id delta{OpSelect(U32[1], in_a, Const(w[0].delta), OpSelect(U32[1], in_b, Const(w[1].delta), Const(w[2].delta)))};
        const Id index{OpBitwiseOr(U32[1], OpShiftLeftLogical(U32[1], OpIAdd(U32[1], hi, delta), Const(20U)),
                                   OpShiftRightLogical(U32[1], lo, Const(12U)))};
        return Lookup32{OpLogicalOr(U1, in_a, OpLogicalOr(U1, in_b, in_c)), OpShiftLeftLogical(U32[1], index, Const(3U)),
                        OpBitwiseAnd(U32[1], lo, Const(0xfffU))};
    };
    const auto guest_lookup = [&](Id addr, u32 size, auto&& hit) {
        if (!follow_pointers || gp_level < 2) return;
        const Id table{wants_guest_pages && rescaling_push_constants.value != 0
                           ? OpLoad(U64, OpAccessChain(TypePointer(spv::StorageClass::PushConstant, U64), rescaling_push_constants,
                                                       Const(guest_pages_member_index)))
                           : Constant(U64, u64{0})};   // (pushed: the table's device address, 0 for none)
        Id in_window, fits, slot_offset, page_offset;
        if (fast32) {
            const Lookup32 l{table_window32(addr)};
            in_window = l.in_window;
            fits = OpULessThanEqual(U1, l.offset, Const(0x1000U - size));
            slot_offset = OpUConvert(U64, l.slot_bytes);
            page_offset = OpUConvert(U64, l.offset);
        } else {
            const auto [in, page_index] = table_window(addr);
            in_window = in;
            fits = OpULessThanEqual(U1, OpBitwiseAnd(U64, addr, Constant(U64, u64{0xfff})), Constant(U64, u64{0x1000 - size}));
            slot_offset = OpShiftLeftLogical(U64, page_index, Const(3U));
            page_offset = OpBitwiseAnd(U64, addr, Constant(U64, u64{0xfff}));
        }
        const Id inside{OpLogicalAnd(U1, OpLogicalAnd(U1, in_window, OpINotEqual(U1, table, Constant(U64, u64{0}))), fits)};
        const Id then_label{OpLabel()};
        const Id else_label{OpLabel()};
        OpSelectionMerge(else_label, spv::SelectionControlMask::MaskNone);
        OpBranchConditional(inside, then_label, else_label);
        AddLabel(then_label);
        const Id slot{OpIAdd(U64, table, slot_offset)};
        const Id page{psb_load_ro(U64, slot, 8U)};
        const Id mapped{OpINotEqual(U1, page, Constant(U64, u64{0}))};   // (before the merge: it must stand right before its branch)
        const Id hit_label{OpLabel()};
        const Id miss_label{OpLabel()};
        OpSelectionMerge(miss_label, spv::SelectionControlMask::MaskNone);
        OpBranchConditional(mapped, hit_label, miss_label);
        AddLabel(hit_label);
        hit(OpIAdd(U64, page, page_offset));
        AddLabel(miss_label);
        OpBranch(else_label);
        AddLabel(else_label);
    };
    using DefPtr = Id StorageDefinitions::*;
    const Id zero{u32_zero_value};
    // (EvilOOT) the structure pointer type of a storage buffer of that member's elements, for OpArrayLength
    const auto struct_pointer_of{[&](DefPtr m) -> Id {
        if (m == &StorageDefinitions::U8) return storage_types.U8.array;
        if (m == &StorageDefinitions::U16) return storage_types.U16.array;
        if (m == &StorageDefinitions::U32) return storage_types.U32.array;
        if (m == &StorageDefinitions::F32) return storage_types.F32.array;   // (claysong: the native float add's, as U32's)
        if (m == &StorageDefinitions::U32x2) return storage_types.U32x2.array;
        if (m == &StorageDefinitions::U32x4) return storage_types.U32x4.array;
        return Id{};
    }};
    // (EvilOOT, RX_VK_MISS_LOG) the miss log's descriptor (translate_program.cpp: c0+0xff0), -1 none. It is a single storage
    // buffer like the real ones, so the searches skip it; an address none of them holds is recorded in it: word 0 counts
    // the misses, then the first 63 addresses (low, high)
    size_t miss_index{SIZE_MAX};
    for (size_t i = 0; i < info.storage_buffers_descriptors.size(); ++i) {
        const auto& d{info.storage_buffers_descriptors[i]};
        if (d.count == 1 && d.cbuf_index == 0 && d.cbuf_offset == 0xff0U) {
            miss_index = i;
        }
    }
    if (miss_index != SIZE_MAX && Sirit::ValidId(ssbos[miss_index].U32)) {
        probe_log = ssbos[miss_index].U32;   // (RX_VK_BLOCK_PROBE, emit_spirv.cpp Traverse)
    }
    const auto record_miss{[&](Id addr) {
        if (miss_index == SIZE_MAX || !Sirit::ValidId(ssbos[miss_index].U32)) {
            return;
        }
        const Id log{ssbos[miss_index].U32};
        const Id counter{OpAccessChain(storage_types.U32.element, log, zero, zero)};
        const Id scope{Const(static_cast<u32>(spv::Scope::Device))};
        const Id slot{OpAtomicIAdd(U32[1], counter, scope, zero, Const(1U))};
        // (the condition before the merge: OpSelectionMerge must come right before its branch; the driver crashed on it)
        const Id room{OpULessThan(U1, slot, Const(63U))};
        const Id then_label{OpLabel()};
        const Id end_label{OpLabel()};
        OpSelectionMerge(end_label, spv::SelectionControlMask::MaskNone);
        OpBranchConditional(room, then_label, end_label);
        AddLabel(then_label);
        const Id at{OpIAdd(U32[1], OpShiftLeftLogical(U32[1], slot, Const(1U)), Const(1U))};
        OpStore(OpAccessChain(storage_types.U32.element, log, zero, at), OpUConvert(U32[1], addr));
        OpStore(OpAccessChain(storage_types.U32.element, log, zero, OpIAdd(U32[1], at, Const(1U))),
                OpUConvert(U32[1], OpShiftRightLogical(U64, addr, Const(32U))));
        OpBranch(end_label);
        AddLabel(end_label);
    }};
    const auto define_body{[&](DefPtr ssbo_member, Id addr, Id element_pointer, u32 shift,
                               auto&& callback, bool add_label = true) {
        if (add_label) AddLabel();
        // (claysong, global_table_loop: the tables' entries in a loop, its counter here, where the function's variables must be.
        // The CAS loops' callers open the block themselves: theirs stay written out)
        const Id table_counter{global_table_loop && add_label && !ssbo_tables.empty()
                                   ? AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]), spv::StorageClass::Function)
                                   : Id{}};
        if (Sirit::ValidId(table_counter)) AddCapability(spv::Capability::StorageBufferArrayDynamicIndexing);   // (the tables by k)
        const size_t num_buffers{info.storage_buffers_descriptors.size()};
        // (from Fritchii) Info::native_global_bounds: the candidate pointers the storage buffer pass bound for accesses it
        // left global (any single descriptor not in the driver bank) carry no NVN size word: the address goes to the
        // candidate whose base is the nearest at or below it, within what is bound (the binding's length, vk_draw.cpp
        // binds them bare). An address none of them holds goes on to the searches below.
        std::vector<bool> candidate(num_buffers);
        if (info.native_global_bounds && Sirit::ValidId(struct_pointer_of(ssbo_member))) {
            const u64 align_mask{~(profile.min_ssbo_alignment - 1U)};
            std::vector<Id> bases(num_buffers);
            Id best_index{Const(~0U)};
            Id best_distance{Constant(U64, ~u64{0})};
            for (size_t index = 0; index < num_buffers; ++index) {
                const auto& ssbo{info.storage_buffers_descriptors[index]};
                if (index == miss_index || ssbo.count != 1 || ssbo.cbuf_index == 0 || ssbo.cbuf_offset % 8 != 0 ||
                    IsAnyRoUbo(ssbo) ||
                    !Sirit::ValidId(ssbos[index].*ssbo_member) || !Sirit::ValidId(cbufs[ssbo.cbuf_index].U32x2)) {
                    continue;
                }
                candidate[index] = true;
                const Id words_pointer{OpAccessChain(uniform_types.U32x2, cbufs[ssbo.cbuf_index].U32x2, zero,
                                                     Const(ssbo.cbuf_offset / 8))};
                bases[index] = OpBitwiseAnd(U64, OpBitcast(U64, OpLoad(U32[2], words_pointer)), Constant(U64, align_mask));
                const Id elements{OpArrayLength(U32[1], ssbos[index].*ssbo_member, 0U)};
                const Id bound_end{
                    OpIAdd(U64, bases[index], OpUConvert(U64, OpShiftLeftLogical(U32[1], elements, Const(shift))))};
                const Id distance{OpISub(U64, addr, bases[index])};
                const Id inside{OpLogicalAnd(U1, OpUGreaterThanEqual(U1, addr, bases[index]), OpULessThan(U1, addr, bound_end))};
                const Id better{OpLogicalAnd(U1, inside, OpULessThan(U1, distance, best_distance))};
                best_distance = OpSelect(U64, better, distance, best_distance);
                best_index = OpSelect(U32[1], better, Const(static_cast<u32>(index)), best_index);
            }
            for (size_t index = 0; index < num_buffers; ++index) {
                if (!candidate[index]) {
                    continue;
                }
                const Id cond{OpIEqual(U1, best_index, Const(static_cast<u32>(index)))};
                const Id then_label{OpLabel()};
                const Id else_label{OpLabel()};
                OpSelectionMerge(else_label, spv::SelectionControlMask::MaskNone);
                OpBranchConditional(cond, then_label, else_label);
                AddLabel(then_label);
                const Id ssbo_offset{OpUConvert(U32[1], OpISub(U64, addr, bases[index]))};
                const Id ssbo_index{OpShiftRightLogical(U32[1], ssbo_offset, Const(shift))};
                callback(OpAccessChain(element_pointer, ssbos[index].*ssbo_member, zero, ssbo_index));
                AddLabel(else_label);
            }
        }
        for (size_t index = 0; index < num_buffers; ++index) {
            if (index == miss_index || candidate[index]) {
                continue;
            }
            // (EvilOOT) every single storage buffer the program has is searched by its address range. The old test,
            // nvn_buffer_used[index], took a descriptor's place in the list for an NVN slot number: with the tracked
            // buffers first, the slots' own descriptors past them were skipped and their reads gave 0. A match is exact,
            // so searching a buffer the access never falls in costs a comparison and nothing else.
            // (claysong) nor a simulated-turf private one (ir_opt/sim_turf_pool_pass.h): no constant-bank word describes it, and the
            // accesses that go to it name it
            if (info.storage_buffers_descriptors[index].count > 1 ||
                IsSimTurfStorage(info.storage_buffers_descriptors[index]) ||
                IsAnyRoUbo(info.storage_buffers_descriptors[index])) {
                continue;
            }
            const auto& ssbo{info.storage_buffers_descriptors[index]};
            const Id ssbo_addr_cbuf_offset{Const(ssbo.cbuf_offset / 8)};
            const Id ssbo_size_cbuf_offset{Const(ssbo.cbuf_offset / 4 + 2)};
            const Id ssbo_addr_pointer{OpAccessChain(
                uniform_types.U32x2, cbufs[ssbo.cbuf_index].U32x2, zero, ssbo_addr_cbuf_offset)};
            const Id ssbo_size_pointer{OpAccessChain(uniform_types.U32, cbufs[ssbo.cbuf_index].U32,
                                                     zero, ssbo_size_cbuf_offset)};

            const u64 ssbo_align_mask{~(profile.min_ssbo_alignment - 1U)};
            const Id unaligned_addr{OpBitcast(U64, OpLoad(U32[2], ssbo_addr_pointer))};
            const Id ssbo_addr{OpBitwiseAnd(U64, unaligned_addr, Constant(U64, ssbo_align_mask))};
            const Id ssbo_size{OpUConvert(U64, OpLoad(U32[1], ssbo_size_pointer))};
            Id ssbo_end{OpIAdd(U64, unaligned_addr, ssbo_size)};
            // (EvilOOT) no further than what is bound: a buffer the back end could not bind is a null descriptor (length 0), and an
            // address in its range read 0 through it instead of going on to the page table (the game's ambient light probes: 0, the
            // foliage and signs black)
            if (Sirit::ValidId(struct_pointer_of(ssbo_member)) && Sirit::ValidId(ssbos[index].*ssbo_member)) {
                const Id elements{OpArrayLength(U32[1], ssbos[index].*ssbo_member, 0U)};
                const Id bound_end{OpIAdd(U64, ssbo_addr, OpUConvert(U64, OpShiftLeftLogical(U32[1], elements, Const(shift))))};
                ssbo_end = OpSelect(U64, OpULessThan(U1, bound_end, ssbo_end), bound_end, ssbo_end);
            }
            const Id cond{OpLogicalAnd(U1, OpUGreaterThanEqual(U1, addr, ssbo_addr),
                                       OpULessThan(U1, addr, ssbo_end))};
            const Id then_label{OpLabel()};
            const Id else_label{OpLabel()};
            OpSelectionMerge(else_label, spv::SelectionControlMask::MaskNone);
            OpBranchConditional(cond, then_label, else_label);
            AddLabel(then_label);
            const Id ssbo_id{ssbos[index].*ssbo_member};
            const Id ssbo_offset{OpUConvert(U32[1], OpISub(U64, addr, ssbo_addr))};
            const Id ssbo_index{OpShiftRightLogical(U32[1], ssbo_offset, Const(shift))};
            const Id ssbo_pointer{OpAccessChain(element_pointer, ssbo_id, zero, ssbo_index)};
            callback(ssbo_pointer);
            AddLabel(else_label);
        }
        for (const GlobalTableVars& table : ssbo_tables) {   // (claysong: Info::global_tables)
            const Id table_id{table.vars.*ssbo_member};
            if (!Sirit::ValidId(table_id) || !Sirit::ValidId(cbufs[table.cbuf_index].U32x2)) {
                continue;
            }
            if (Sirit::ValidId(table_counter)) {
                // (mma_layout.h global_table_loop) the same test as the written-out one below, entry k of the loop's counter, the
                // driver asked not to unroll it. k is the same in every invocation that runs it: dynamic indexing, not non-uniform.
                // The written-out form below is left as it was: other GPUs' SPIR-V, and their drivers' caches of it, do not change
                const Id header{OpLabel()};
                const Id check{OpLabel()};
                const Id body{OpLabel()};
                const Id next{OpLabel()};
                const Id done{OpLabel()};
                OpStore(table_counter, zero);
                OpBranch(header);
                AddLabel(header);
                OpLoopMerge(done, next, spv::LoopControlMask::DontUnroll);
                OpBranch(check);
                AddLabel(check);
                const Id k{OpLoad(U32[1], table_counter)};
                OpBranchConditional(OpULessThan(U1, k, Const(table.count)), body, done);
                AddLabel(body);
                // (entry k at cbuf_offset + 16k: its address in the U32x2 word cbuf_offset / 8 + 2k, its size in the next)
                const Id word{OpIAdd(U32[1], Const(table.cbuf_offset / 8), OpShiftLeftLogical(U32[1], k, Const(1U)))};
                const Id entry_pointer{OpAccessChain(uniform_types.U32x2, cbufs[table.cbuf_index].U32x2, zero, word)};
                const Id size_pointer{OpAccessChain(uniform_types.U32x2, cbufs[table.cbuf_index].U32x2, zero,
                                                    OpIAdd(U32[1], word, Const(1U)))};
                const u64 ssbo_align_mask{~(profile.min_ssbo_alignment - 1U)};
                const Id unaligned_addr{OpBitcast(U64, OpLoad(U32[2], entry_pointer))};
                const Id ssbo_addr{OpBitwiseAnd(U64, unaligned_addr, Constant(U64, ssbo_align_mask))};
                const Id size_word{OpCompositeExtract(U32[1], OpLoad(U32[2], size_pointer), 0U)};
                Id ssbo_end{OpIAdd(U64, unaligned_addr, OpUConvert(U64, size_word))};
                if (const Id struct_pointer{struct_pointer_of(ssbo_member)}; Sirit::ValidId(struct_pointer)) {
                    const Id elements{OpArrayLength(U32[1], OpAccessChain(struct_pointer, table_id, k), 0U)};
                    const Id bound_end{
                        OpIAdd(U64, ssbo_addr, OpUConvert(U64, OpShiftLeftLogical(U32[1], elements, Const(shift))))};
                    const Id capped{OpSelect(U64, OpULessThan(U1, bound_end, ssbo_end), bound_end, ssbo_end)};
                    ssbo_end = OpSelect(U64, OpIEqual(U1, size_word, zero), bound_end, capped);
                }
                const Id cond{OpLogicalAnd(U1, OpUGreaterThanEqual(U1, addr, ssbo_addr), OpULessThan(U1, addr, ssbo_end))};
                const Id then_label{OpLabel()};
                const Id else_label{OpLabel()};
                OpSelectionMerge(else_label, spv::SelectionControlMask::MaskNone);
                OpBranchConditional(cond, then_label, else_label);
                AddLabel(then_label);
                const Id ssbo_offset{OpUConvert(U32[1], OpISub(U64, addr, ssbo_addr))};
                const Id ssbo_index{OpShiftRightLogical(U32[1], ssbo_offset, Const(shift))};
                callback(OpAccessChain(element_pointer, table_id, k, zero, ssbo_index));   // (ends in a return)
                AddLabel(else_label);
                OpBranch(next);
                AddLabel(next);
                OpStore(table_counter, OpIAdd(U32[1], k, Const(1U)));
                OpBranch(header);
                AddLabel(done);
                continue;
            }
            for (u32 k = 0; k < table.count; ++k) {
                const u32 at{table.cbuf_offset + k * 16};
                const Id entry_pointer{OpAccessChain(uniform_types.U32x2, cbufs[table.cbuf_index].U32x2, zero,
                                                     Const(at / 8))};
                const Id size_pointer{OpAccessChain(uniform_types.U32x2, cbufs[table.cbuf_index].U32x2, zero,
                                                    Const(at / 8 + 1))};
                const u64 ssbo_align_mask{~(profile.min_ssbo_alignment - 1U)};
                const Id unaligned_addr{OpBitcast(U64, OpLoad(U32[2], entry_pointer))};
                const Id ssbo_addr{OpBitwiseAnd(U64, unaligned_addr, Constant(U64, ssbo_align_mask))};
                const Id size_word{OpCompositeExtract(U32[1], OpLoad(U32[2], size_pointer), 0U)};
                Id ssbo_end{OpIAdd(U64, unaligned_addr, OpUConvert(U64, size_word))};
                // (EvilOOT) an entry without a size (the game's culling setup keeps bare pointers, the size word 0: the back end
                // binds those up to 1 MB of their pool, vk_draw.cpp): the binding's own length is the end
                if (const Id struct_pointer{struct_pointer_of(ssbo_member)}; Sirit::ValidId(struct_pointer)) {
                    const Id elements{OpArrayLength(U32[1], OpAccessChain(struct_pointer, table_id, Const(k)), 0U)};
                    const Id bound_end{
                        OpIAdd(U64, ssbo_addr, OpUConvert(U64, OpShiftLeftLogical(U32[1], elements, Const(shift))))};
                    // (EvilOOT: and an entry with a size no further than what is bound either: an entry the back end could
                    // not bind (a whole pool past its imports) is a null descriptor, and its range read 0 instead of the page table)
                    const Id capped{OpSelect(U64, OpULessThan(U1, bound_end, ssbo_end), bound_end, ssbo_end)};
                    ssbo_end = OpSelect(U64, OpIEqual(U1, size_word, zero), bound_end, capped);
                }
                const Id cond{OpLogicalAnd(U1, OpUGreaterThanEqual(U1, addr, ssbo_addr), OpULessThan(U1, addr, ssbo_end))};
                const Id then_label{OpLabel()};
                const Id else_label{OpLabel()};
                OpSelectionMerge(else_label, spv::SelectionControlMask::MaskNone);
                OpBranchConditional(cond, then_label, else_label);
                AddLabel(then_label);
                const Id ssbo_offset{OpUConvert(U32[1], OpISub(U64, addr, ssbo_addr))};
                const Id ssbo_index{OpShiftRightLogical(U32[1], ssbo_offset, Const(shift))};
                callback(OpAccessChain(element_pointer, table_id, Const(k), zero, ssbo_index));
                AddLabel(else_label);
            }
        }
        if (!table_check) record_miss(addr);   // (EvilOOT, RX_VK_MISS_LOG: here no buffer held the address. Checking, the buffer
                                                // records the loads the table answers otherwise instead)
    }};
    // (claysong, mma_layout.h mesh_fallback_pages) the mesh fallback's task and mesh stages: a load is the guest page table's word,
    // 0 where it maps nothing, as the console's GPU reads memory. No branch and no search: a storage buffer bound below 1 TB is in a
    // pool the table maps (vk_memory.cpp guest_pages_set), so the search found the same words (739acd67's 243 million loads,
    // compared), and where it found none it answered 0 though the console reads the memory. A virtual pool's (from 1 TB,
    // nvn_native.c VBASE) is not in the table: a load from one reads 0 here (none at Overworld Castle). The stage is held to 32 lanes and at the register
    // file's limit: what a load keeps alive is spilled, and a branch around it cost as much again (Iris Xe, Mesa 26.2). No test
    // that the access stays in its page: the guest's loads are aligned to their size (16 bytes at most), so none crosses one.
    // Stores and atomics keep the search
    const bool fallback_pages{mesh_fallback_pages && mesh_fallback && (stage == Stage::Task || stage == Stage::Mesh) &&
                              wants_guest_pages && rescaling_push_constants.value != 0 &&
                              profile.supported_spirv >= 0x00010400};   // (a vector's OpSelect on one condition: SPIR-V 1.4)
    const bool global_loads_ro{
        !info.stores_global_memory &&
        std::none_of(info.storage_buffers_descriptors.begin(), info.storage_buffers_descriptors.end(),
                     [](const auto& desc) { return desc.is_written; })};
    const auto psb_data_load = [&](Id type, Id address, u32 align) {
        return global_loads_ro ? psb_load_ro(type, address, align) : psb_load(type, address, align);
    };
    const auto page_load = [&](Id type, Id addr, u32 align) {
        const Id table{OpLoad(U64, OpAccessChain(TypePointer(spv::StorageClass::PushConstant, U64), rescaling_push_constants,
                                                 Const(guest_pages_member_index)))};
        const Id u64_zero{Constant(U64, u64{0})};
        if (fast32) {   // (the same words: the 32-bit lookup, the entry's byte 0 outside the windows, so the table's first word)
            const Lookup32 l{table_window32(addr)};
            const Id inside{OpLogicalAnd(U1, l.in_window, OpINotEqual(U1, table, u64_zero))};
            const Id slot{OpIAdd(U64, table, OpUConvert(U64, OpSelect(U32[1], inside, l.slot_bytes, zero)))};
            const Id page{psb_load_ro(U64, slot, 8U)};
            const Id mapped{OpLogicalAnd(U1, inside, OpINotEqual(U1, page, u64_zero))};
            const Id target{OpSelect(U64, mapped, OpIAdd(U64, page, OpUConvert(U64, l.offset)), table)};
            return OpSelect(type, mapped, psb_data_load(type, target, align), ConstantNull(type));
        }
        const auto [in_window, page_index] = table_window(addr);
        const Id inside{OpLogicalAnd(U1, in_window, OpINotEqual(U1, table, u64_zero))};
        // (outside the table's windows the table's own first word is read, and the answer is 0 all the same)
        const Id slot{OpSelect(U64, inside, OpIAdd(U64, table, OpShiftLeftLogical(U64, page_index, Const(3U))), table)};
        const Id page{psb_load_ro(U64, slot, 8U)};
        const Id mapped{OpLogicalAnd(U1, inside, OpINotEqual(U1, page, u64_zero))};
        const Id target{OpSelect(U64, mapped, OpIAdd(U64, page, OpBitwiseAnd(U64, addr, Constant(U64, u64{0xfff}))), table)};
        return OpSelect(type, mapped, psb_data_load(type, target, align), ConstantNull(type));
    };
    // (Wave 64) Zero-branch Sparse BDA translation inside helper OpFunctions (PushConstant read locally):
    const auto sparse_subwindow_highs = []() -> std::array<u32, SPARSE_ARENA_COUNT> {
        const u32 w0{static_cast<u32>(kGuestPageWindows[0].base >> 32)};
        const u32 w1{static_cast<u32>(kGuestPageWindows[1].base >> 32)};
        const u32 w2{static_cast<u32>(kGuestPageWindows[2].base >> 32)};
        return {w0, w0 + 1U, w1, w1 + 1U, w1 + 2U, w1 + 3U, w2};
    };
    const auto sparse_bda_delta_select = [&](Id hi, std::array<Id, SPARSE_ARENA_COUNT> deltas) -> Id {
        const auto highs{sparse_subwindow_highs()};
        std::array<Id, SPARSE_ARENA_COUNT> h{};
        for (size_t k = 0; k < SPARSE_ARENA_COUNT; ++k) {
            h[k] = OpIEqual(U1, hi, Const(highs[k]));
        }
        const Id u64_zero_val{Constant(U64, u64{0})};
        const Id d01{OpSelect(U64, h[0], deltas[0], deltas[1])};
        const Id hit01{OpLogicalOr(U1, h[0], h[1])};
        const Id d23{OpSelect(U64, h[2], deltas[2], deltas[3])};
        const Id hit23{OpLogicalOr(U1, h[2], h[3])};
        const Id d45{OpSelect(U64, h[4], deltas[4], deltas[5])};
        const Id hit45{OpLogicalOr(U1, h[4], h[5])};
        const Id d6z{OpSelect(U64, h[6], deltas[6], u64_zero_val)};
        const Id d0123{OpSelect(U64, hit01, d01, d23)};
        const Id hit0123{OpLogicalOr(U1, hit01, hit23)};
        const Id d456z{OpSelect(U64, hit45, d45, d6z)};
        return OpSelect(U64, hit0123, d0123, d456z);
    };
    const auto sparse_bda_deltas_push = [&]() -> std::array<Id, SPARSE_ARENA_COUNT> {
        const Id pc_u64_ptr{TypePointer(spv::StorageClass::PushConstant, U64)};
        std::array<Id, SPARSE_ARENA_COUNT> deltas{};
        for (u32 k = 0; k < SPARSE_ARENA_COUNT; ++k) {
            deltas[k] = OpLoad(U64, OpAccessChain(pc_u64_ptr, rescaling_push_constants,
                                                  Const(sparse_arena_delta_member_indices[k])));
        }
        return deltas;
    };
    const auto sparse_bda_page_load = [&](Id type, Id addr, u32 align) {
        if (!wants_sparse_bda || rescaling_push_constants.value == 0) {
            return ConstantNull(type);
        }
        const std::array<Id, SPARSE_ARENA_COUNT> deltas{sparse_bda_deltas_push()};
        const Id pc_u64_ptr{TypePointer(spv::StorageClass::PushConstant, U64)};
        const Id zero_bda{OpLoad(U64, OpAccessChain(pc_u64_ptr, rescaling_push_constants,
                                                    Const(sparse_zero_page_member_index)))};
        const Id u64_zero_val{Constant(U64, u64{0})};
        const Id words{OpBitcast(U32[2], addr)};
        const Id hi{OpCompositeExtract(U32[1], words, 1U)};
        const Id chosen{sparse_bda_delta_select(hi, deltas)};
        const Id mapped{OpINotEqual(U1, chosen, u64_zero_val)};
        const Id target{OpSelect(U64, mapped, OpIAdd(U64, addr, chosen), zero_bda)};
        const Id data{psb_data_load(type, target, align)};
        return W72SparseOptEnabled() ? data : OpSelect(type, mapped, data, ConstantNull(type));
    };
    const auto sparse_bda_lookup = [&](Id addr, u32 size, auto&& hit) {
        if (!follow_pointers || gp_level < 2 || !wants_sparse_bda || rescaling_push_constants.value == 0) return;
        const std::array<Id, SPARSE_ARENA_COUNT> deltas{sparse_bda_deltas_push()};
        const Id u64_zero_val{Constant(U64, u64{0})};
        const Id words{OpBitcast(U32[2], addr)};
        const Id lo{OpCompositeExtract(U32[1], words, 0U)};
        const Id hi{OpCompositeExtract(U32[1], words, 1U)};
        const Id chosen{sparse_bda_delta_select(hi, deltas)};
        const Id active_delta{OpINotEqual(U1, chosen, u64_zero_val)};
        const Id fits{OpULessThanEqual(U1, lo, Const(static_cast<u32>(0u - size)))};
        const Id mapped{OpLogicalAnd(U1, active_delta, fits)};
        const Id hit_label{OpLabel()};
        const Id miss_label{OpLabel()};
        OpSelectionMerge(miss_label, spv::SelectionControlMask::MaskNone);
        OpBranchConditional(mapped, hit_label, miss_label);
        AddLabel(hit_label);
        hit(OpIAdd(U64, addr, chosen));
        AddLabel(miss_label);
    };
    if (fallback_pages || table_alone) {
        uses_page_load_only = true;
        const auto get_psb_pair = [&](Id type) -> std::pair<Id, Id> {
            auto& map = global_loads_ro ? psb_ro_types : psb_types;
            auto it = map.find(type.value);
            if (it == map.end()) {
                const Id block{TypeStruct(type)};
                Decorate(block, spv::Decoration::Block);
                MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
                if (global_loads_ro) {
                    MemberDecorate(block, 0, spv::Decoration::NonWritable);
                }
                it = map.emplace(type.value,
                                 std::make_pair(TypePointer(spv::StorageClass::PhysicalStorageBuffer, block),
                                                TypePointer(spv::StorageClass::PhysicalStorageBuffer, type)))
                         .first;
            }
            return it->second;
        };
        const bool narrow_psb = NarrowPsbEnabled();
        const bool use_psb_u8 = narrow_psb && profile.support_int8 &&
                                profile.support_storage_buffer_8bit && Sirit::ValidId(U8);
        const bool use_psb_u16 = narrow_psb && profile.support_int16 &&
                                 profile.support_storage_buffer_16bit && Sirit::ValidId(U16);
        if (has_load_32 || (has_load_8 && !use_psb_u8) || (has_load_16 && !use_psb_u16) ||
            (has_coalesced_load && (!wants_sparse_bda || rescaling_push_constants.value == 0))) {
            std::tie(psb_load_u32_ptr_block, psb_load_u32_ptr_elem) = get_psb_pair(U32[1]);
        }
        if (has_load_64) {
            std::tie(psb_load_u32x2_ptr_block, psb_load_u32x2_ptr_elem) = get_psb_pair(U32[2]);
        }
        if (has_load_128) {
            std::tie(psb_load_u32x4_ptr_block, psb_load_u32x4_ptr_elem) = get_psb_pair(U32[4]);
        }
        if (use_psb_u8 && has_load_8) {
            AddCapability(spv::Capability::StorageBuffer8BitAccess);
            std::tie(psb_load_u8_ptr_block, psb_load_u8_ptr_elem) = get_psb_pair(U8);
        }
        if (use_psb_u16 && has_load_16) {
            AddCapability(spv::Capability::StorageBuffer16BitAccess);
            std::tie(psb_load_u16_ptr_block, psb_load_u16_ptr_elem) = get_psb_pair(U16);
        }

        const Id u64_zero{Constant(U64, u64{0})};
        const bool w86_sparse_sink_stores{Shader::W86SparseSinkStoresEnabled() &&
                                          wants_sparse_bda && follow_pointers && gp_level >= 3 &&
                                          !table_check && rescaling_push_constants.value != 0};
        const bool w83_sparse_stores_page{(Shader::W83SparseBdaStoresEnabled() || Shader::W96CsBdaStoresEnabled()) &&
                                          wants_sparse_bda && follow_pointers && gp_level >= 3 && !table_check &&
                                          rescaling_push_constants.value != 0};
        if ((follow_stores || w83_sparse_stores_page || w86_sparse_sink_stores) && gp_level >= 3 &&
            !table_check) {
            uses_page_write_only = true;
            uses_sparse_sink_stores = w86_sparse_sink_stores;
            if (w83_sparse_stores_page && !w86_sparse_sink_stores && any_write) {
                Shader::GetW83GpuStats().bda_store_fns.fetch_add(1, std::memory_order_relaxed);
            }
        }
        static const bool slim_resolve_enabled{[] {
            const char* const e{std::getenv("RX_VK_SLIM_RESOLVE_PAGE")};
#ifdef __ANDROID__
            return !e || e[0] != '0';
#else
            return e && e[0] != '0';
#endif
        }()};
        if (any_load || (uses_page_write_only && any_write)) {
            slim_resolve_page = wants_sparse_bda || (fast32 && slim_resolve_enabled);
            slim_resolve_returns_addr = wants_sparse_bda || (slim_resolve_page && W62MeshOptEnabled());
        }
        if (uses_page_write_only && gp_level >= 3 && !table_check) {
            const auto get_psb_rw = [&](Id type) -> std::pair<Id, Id> {
                auto it = psb_types.find(type.value);
                if (it == psb_types.end()) {
                    const Id block{TypeStruct(type)};
                    Decorate(block, spv::Decoration::Block);
                    MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
                    it = psb_types.emplace(type.value,
                                           std::make_pair(TypePointer(spv::StorageClass::PhysicalStorageBuffer, block),
                                                          TypePointer(spv::StorageClass::PhysicalStorageBuffer, type)))
                             .first;
                }
                return it->second;
            };
            const auto make_write_page = [&](Id type, u32 align) -> Id {
                const auto [ptr_block, ptr_elem] = get_psb_rw(type);
                const Id vtype{TypeVoid()};
                const Id fn_type{slim_resolve_returns_addr
                                     ? TypeFunction(vtype, U64, type)
                                     : TypeFunction(vtype, U64, U32[1], type)};
                const Id fn{OpFunction(vtype, spv::FunctionControlMask::Inline, fn_type)};
                const Id p_page{OpFunctionParameter(U64)};
                const Id p_lo{slim_resolve_returns_addr ? Id{} : OpFunctionParameter(U32[1])};
                const Id p_val{OpFunctionParameter(type)};
                AddLabel();
                const Id mapped{OpINotEqual(U1, p_page, u64_zero)};
                const Id store_lbl{OpLabel()};
                const Id merge_lbl{OpLabel()};
                OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
                OpBranchConditional(mapped, store_lbl, merge_lbl);
                AddLabel(store_lbl);
                Id target{};
                if (slim_resolve_returns_addr) {
                    target = p_page;
                } else {
                    const Id page_off{OpUConvert(U64, OpBitwiseAnd(U32[1], p_lo, Const(0xfffU)))};
                    target = OpIAdd(U64, p_page, page_off);
                }
                const Id member{OpAccessChain(ptr_elem, OpConvertUToPtr(ptr_block, target), zero)};
                OpStore(member, p_val, spv::MemoryAccessMask::Aligned, align);
                OpBranch(merge_lbl);
                AddLabel(merge_lbl);
                OpReturn();
                OpFunctionEnd();
                return fn;
            };
            if (use_psb_u8 && has_write_8) {
                AddCapability(spv::Capability::StorageBuffer8BitAccess);
                if (uses_sparse_sink_stores) {
                    std::tie(psb_write_u8_ptr_block, psb_write_u8_ptr_elem) = get_psb_rw(U8);
                } else {
                    write_page_u8_func = make_write_page(U8, 1U);
                }
            }
            if (use_psb_u16 && has_write_16) {
                AddCapability(spv::Capability::StorageBuffer16BitAccess);
                if (uses_sparse_sink_stores) {
                    std::tie(psb_write_u16_ptr_block, psb_write_u16_ptr_elem) = get_psb_rw(U16);
                } else {
                    write_page_u16_func = make_write_page(U16, 2U);
                }
            }
            if (has_write_32 ||
                (has_coalesced_write && (!wants_sparse_bda || rescaling_push_constants.value == 0))) {
                if (uses_sparse_sink_stores) {
                    std::tie(psb_write_u32_ptr_block, psb_write_u32_ptr_elem) = get_psb_rw(U32[1]);
                } else {
                    write_page_u32_func = make_write_page(U32[1], 4U);
                }
            }
            if (has_write_64) {
                if (uses_sparse_sink_stores) {
                    std::tie(psb_write_u32x2_ptr_block, psb_write_u32x2_ptr_elem) =
                        get_psb_rw(U32[2]);
                } else {
                    write_page_u32x2_func = make_write_page(U32[2], 8U);
                    if (wants_sparse_bda && has_coalesced_write &&
                        rescaling_push_constants.value != 0) {
                        std::tie(psb_write_u32x2_ptr_block, psb_write_u32x2_ptr_elem) =
                            get_psb_rw(U32[2]);
                    }
                }
            }
            if (has_write_128) {
                if (uses_sparse_sink_stores) {
                    std::tie(psb_write_u32x4_ptr_block, psb_write_u32x4_ptr_elem) =
                        get_psb_rw(U32[4]);
                } else {
                    write_page_u32x4_func = make_write_page(U32[4], 16U);
                    if (wants_sparse_bda && has_coalesced_write &&
                        rescaling_push_constants.value != 0) {
                        std::tie(psb_write_u32x4_ptr_block, psb_write_u32x4_ptr_elem) =
                            get_psb_rw(U32[4]);
                    }
                }
            }
        }
        const bool allow_sparse_fn{
            stage == Stage::Compute ||
            (Shader::W73MeshSparseOptEnabled() &&
             (stage == Stage::Mesh || stage == Stage::Task)) ||
            (Shader::W78VsXmadSparseEnabled() &&
             (stage == Stage::VertexA || stage == Stage::VertexB))};
        if (wants_sparse_bda && allow_sparse_fn && num_global_ops >= 4U &&
            rescaling_push_constants.value != 0) {
            if (any_load) {
                const Id fn_type{TypeFunction(U64, U64)};
                sparse_resolve_load_func = OpFunction(U64, spv::FunctionControlMask::DontInline, fn_type);
                Name(sparse_resolve_load_func, "sparse_resolve_load");
                const Id r_addr{OpFunctionParameter(U64)};
                AddLabel();
                const Id words{OpBitcast(U32[2], r_addr)};
                const Id hi{OpCompositeExtract(U32[1], words, 1U)};
                const Id chosen{sparse_bda_delta_select(hi, sparse_bda_deltas_push())};
                const Id pc_u64_ptr{TypePointer(spv::StorageClass::PushConstant, U64)};
                const Id zero_bda{OpLoad(U64, OpAccessChain(pc_u64_ptr, rescaling_push_constants,
                                                            Const(sparse_zero_page_member_index)))};
                const Id active{OpINotEqual(U1, chosen, u64_zero)};
                OpReturnValue(OpSelect(U64, active, OpIAdd(U64, r_addr, chosen), zero_bda));
                OpFunctionEnd();
            }
            if (uses_page_write_only && any_write) {
                if (uses_sparse_sink_stores) {
                    const Id fn_type{TypeFunction(U64, U64)};
                    sparse_resolve_sink_store_func =
                        OpFunction(U64, spv::FunctionControlMask::DontInline, fn_type);
                    Name(sparse_resolve_sink_store_func, "sparse_resolve_sink_store");
                    const Id r_addr{OpFunctionParameter(U64)};
                    AddLabel();
                    const Id words{OpBitcast(U32[2], r_addr)};
                    const Id lo{OpCompositeExtract(U32[1], words, 0U)};
                    const Id hi{OpCompositeExtract(U32[1], words, 1U)};
                    const Id chosen{sparse_bda_delta_select(hi, sparse_bda_deltas_push())};
                    const Id pc_u64_ptr{TypePointer(spv::StorageClass::PushConstant, U64)};
                    const Id sink_bda{OpLoad(U64, OpAccessChain(pc_u64_ptr, rescaling_push_constants,
                                                                Const(sparse_sink_page_member_index)))};
                    const Id sink_off{OpUConvert(U64, OpBitwiseAnd(U32[1], lo, Const(0xFF0U)))};
                    const Id sink_target{OpIAdd(U64, sink_bda, sink_off)};
                    const Id active{OpINotEqual(U1, chosen, u64_zero)};
                    OpReturnValue(OpSelect(U64, active, OpIAdd(U64, r_addr, chosen), sink_target));
                    OpFunctionEnd();
                } else {
                    const Id fn_type{TypeFunction(U64, U64)};
                    sparse_resolve_store_func = OpFunction(U64, spv::FunctionControlMask::DontInline, fn_type);
                    Name(sparse_resolve_store_func, "sparse_resolve_store");
                    const Id r_addr{OpFunctionParameter(U64)};
                    AddLabel();
                    const Id words{OpBitcast(U32[2], r_addr)};
                    const Id hi{OpCompositeExtract(U32[1], words, 1U)};
                    const Id chosen{sparse_bda_delta_select(hi, sparse_bda_deltas_push())};
                    const Id active{OpINotEqual(U1, chosen, u64_zero)};
                    OpReturnValue(OpSelect(U64, active, OpIAdd(U64, r_addr, chosen), u64_zero));
                    OpFunctionEnd();
                }
            }
        }
        if ((any_load || (uses_page_write_only && any_write)) && !wants_sparse_bda) {
            if (slim_resolve_page) {
                {
                    const Id resolve_fn_type{TypeFunction(U64, U32[1], U32[1], U64, U1)};
                    resolve_page_func = OpFunction(U64, spv::FunctionControlMask::DontInline, resolve_fn_type);
                    const Id r_lo{OpFunctionParameter(U32[1])};
                    const Id r_hi{OpFunctionParameter(U32[1])};
                    const Id r_table{OpFunctionParameter(U64)};
                    const Id r_table_valid{OpFunctionParameter(U1)};
                    AddLabel();
                    const auto& w{kGuestPageWindows32};
                    const bool w62_opt{W62MeshOptEnabled()};
                    const auto in = [&](int i) {
                        const Id masked{(w62_opt && w[i].mask == ~0U)
                                            ? r_hi
                                            : OpBitwiseAnd(U32[1], r_hi, Const(w[i].mask))};
                        return OpIEqual(U1, masked, Const(w[i].base_hi));
                    };
                    const Id in_a{in(0)};
                    const Id in_b{in(1)};
                    const Id in_c{in(2)};
                    const Id delta{OpSelect(U32[1], in_a, Const(w[0].delta),
                                            OpSelect(U32[1], in_b, Const(w[1].delta), Const(w[2].delta)))};
                    const Id index{OpBitwiseOr(U32[1],
                                               OpShiftLeftLogical(U32[1], OpIAdd(U32[1], r_hi, delta), Const(20U)),
                                               OpShiftRightLogical(U32[1], r_lo, Const(12U)))};
                    const Id in_window{OpLogicalOr(U1, in_a, OpLogicalOr(U1, in_b, in_c))};
                    const Id slot_bytes{OpShiftLeftLogical(U32[1], index, Const(3U))};
                    const Id inside{OpLogicalAnd(U1, in_window, r_table_valid)};
                    const Id slot{OpIAdd(U64, r_table, OpUConvert(U64, OpSelect(U32[1], inside, slot_bytes, zero)))};
                    const Id page{psb_load_ro(U64, slot, 8U)};
                    if (slim_resolve_returns_addr) {
                        const Id page_mapped{OpLogicalAnd(U1, inside, OpINotEqual(U1, page, u64_zero))};
                        const Id page_off{OpUConvert(U64, OpBitwiseAnd(U32[1], r_lo, Const(0xfffU)))};
                        OpReturnValue(OpSelect(U64, page_mapped, OpIAdd(U64, page, page_off), u64_zero));
                    } else {
                        OpReturnValue(OpSelect(U64, inside, page, u64_zero));
                    }
                    OpFunctionEnd();
                }
                {
                    const Id cached_fn_type{TypeFunction(U64, U64, U1, U32[1], U32[1], U32[1], U32[1], U64)};
                    static const int bb_page_cache_mode{[] {
                        const char* const e{std::getenv("RX_VK_BB_PAGE_CACHE")};
                        return e ? std::atoi(e) : 2;
                    }()};
                    const spv::FunctionControlMask cached_ctrl{
                        bb_page_cache_mode == 1 ? spv::FunctionControlMask::MaskNone : spv::FunctionControlMask::Inline};
                    resolve_page_cached_func = OpFunction(U64, cached_ctrl, cached_fn_type);
                    const Id r_table{OpFunctionParameter(U64)};
                    const Id r_table_valid{OpFunctionParameter(U1)};
                    const Id lo{OpFunctionParameter(U32[1])};
                    const Id hi{OpFunctionParameter(U32[1])};
                    const Id r_prev_lo{OpFunctionParameter(U32[1])};
                    const Id r_prev_hi{OpFunctionParameter(U32[1])};
                    const Id r_prev_page{OpFunctionParameter(U64)};
                    const Id entry_lbl{OpLabel()};
                    const Id hit_lbl{slim_resolve_returns_addr ? OpLabel() : Id{}};
                    const Id miss_lbl{OpLabel()};
                    const Id merge_lbl{OpLabel()};
                    AddLabel(entry_lbl);
                    const Id same_lo{OpIEqual(U1, OpBitwiseAnd(U32[1], OpBitwiseXor(U32[1], lo, r_prev_lo), Const(~0xfffU)), u32_zero_value)};
                    const Id same_hi{OpIEqual(U1, hi, r_prev_hi)};
                    const Id same_page{OpLogicalAnd(U1, same_lo, same_hi)};
                    OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
                    if (slim_resolve_returns_addr) {
                        OpBranchConditional(same_page, hit_lbl, miss_lbl);
                        AddLabel(hit_lbl);
                        const Id delta_off{OpSConvert(U64, OpISub(U32[1], lo, r_prev_lo))};
                        const Id prev_valid{OpINotEqual(U1, r_prev_page, u64_zero)};
                        const Id hit_addr{OpSelect(U64, prev_valid, OpIAdd(U64, r_prev_page, delta_off), u64_zero)};
                        OpBranch(merge_lbl);
                        AddLabel(miss_lbl);
                        const Id fetched{OpFunctionCall(U64, resolve_page_func, lo, hi, r_table, r_table_valid)};
                        OpBranch(merge_lbl);
                        AddLabel(merge_lbl);
                        const Id out_page{OpPhi(U64, hit_addr, hit_lbl, fetched, miss_lbl)};
                        OpReturnValue(out_page);
                    } else {
                        OpBranchConditional(same_page, merge_lbl, miss_lbl);
                        AddLabel(miss_lbl);
                        const Id fetched{OpFunctionCall(U64, resolve_page_func, lo, hi, r_table, r_table_valid)};
                        OpBranch(merge_lbl);
                        AddLabel(merge_lbl);
                        const Id out_page{OpPhi(U64, r_prev_page, entry_lbl, fetched, miss_lbl)};
                        OpReturnValue(out_page);
                    }
                    OpFunctionEnd();
                }
            } else {
                {
                    const Id resolve_fn_type{TypeFunction(U64, U64, U64)};
                    resolve_page_func = OpFunction(U64, spv::FunctionControlMask::DontInline, resolve_fn_type);
                    const Id r_addr{OpFunctionParameter(U64)};
                    const Id r_table{OpFunctionParameter(U64)};
                    AddLabel();
                    Id slot{};
                    Id inside{};
                    if (fast32) {
                        const Lookup32 l{table_window32(r_addr)};
                        inside = OpLogicalAnd(U1, l.in_window, OpINotEqual(U1, r_table, u64_zero));
                        slot = OpIAdd(U64, r_table, OpUConvert(U64, OpSelect(U32[1], inside, l.slot_bytes, zero)));
                    } else {
                        const auto [in_window, page_index] = table_window(r_addr);
                        inside = OpLogicalAnd(U1, in_window, OpINotEqual(U1, r_table, u64_zero));
                        slot = OpSelect(U64, inside, OpIAdd(U64, r_table, OpShiftLeftLogical(U64, page_index, Const(3U))), r_table);
                    }
                    const Id page{psb_load_ro(U64, slot, 8U)};
                    OpReturnValue(OpSelect(U64, inside, page, u64_zero));
                    OpFunctionEnd();
                }
                {
                    const Id cached_fn_type{TypeFunction(U64, U64, U64, U32[1], U32[1], U32[1], U32[1], U64)};
                    static const int bb_page_cache_mode{[] {
                        const char* const e{std::getenv("RX_VK_BB_PAGE_CACHE")};
                        return e ? std::atoi(e) : 2;
                    }()};
                    const spv::FunctionControlMask cached_ctrl{
                        bb_page_cache_mode == 1 ? spv::FunctionControlMask::MaskNone : spv::FunctionControlMask::Inline};
                    resolve_page_cached_func = OpFunction(U64, cached_ctrl, cached_fn_type);
                    const Id r_addr{OpFunctionParameter(U64)};
                    const Id r_table{OpFunctionParameter(U64)};
                    const Id lo{OpFunctionParameter(U32[1])};
                    const Id hi{OpFunctionParameter(U32[1])};
                    const Id r_prev_lo{OpFunctionParameter(U32[1])};
                    const Id r_prev_hi{OpFunctionParameter(U32[1])};
                    const Id r_prev_page{OpFunctionParameter(U64)};
                    const Id entry_lbl{OpLabel()};
                    const Id miss_lbl{OpLabel()};
                    const Id merge_lbl{OpLabel()};
                    AddLabel(entry_lbl);
                    const Id same_lo{OpIEqual(U1, OpBitwiseAnd(U32[1], OpBitwiseXor(U32[1], lo, r_prev_lo), Const(~0xfffU)), u32_zero_value)};
                    const Id same_hi{OpIEqual(U1, hi, r_prev_hi)};
                    const Id same_page{OpLogicalAnd(U1, same_lo, same_hi)};
                    OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
                    OpBranchConditional(same_page, merge_lbl, miss_lbl);
                    AddLabel(miss_lbl);
                    const Id fetched{OpFunctionCall(U64, resolve_page_func, r_addr, r_table)};
                    OpBranch(merge_lbl);
                    AddLabel(merge_lbl);
                    const Id out_page{OpPhi(U64, r_prev_page, entry_lbl, fetched, miss_lbl)};
                    OpReturnValue(out_page);
                    OpFunctionEnd();
                }
            }
        }
    }
    // (claysong) the helpers below are DontInline: inlined at each of a culling program's hundreds of global accesses, with EvilOOT's
    // fuller buffer search, NVIDIA's compiler took 41 s on 53caac5f and the driver reset. Lichii PR 408 found the same (161 s for 68 programs)
    const auto define_load{[&](DefPtr ssbo_member, Id element_pointer, Id type, u32 shift) {
        const Id function_type{TypeFunction(type, U64)};
        // (#994, the floating trees) the task and mesh stages' load helpers are inlined (EDEN_NX2_GM_INLINE=0: not; an EDEN_
        // switch, so in the program cache's stamp). Not inlined, NVIDIA's compiler (RTX 3070, Windows) gave the game's tree task
        // 3cb76827 a wrong address for its third load: n = load(file + 4), code = load(cells[e]), then
        // load(file + (n + 9 + e) * 4) went to file + (code + 9 + e) * 4, the second call's result in place of the first's,
        // though the SPIR-V names the first. That load, the cell's end in the placement file's prefix sums, read 0 outside
        // every buffer, and min(end - start, 256) made every visible cell 256 trees, the next cells' trees drawn in its place:
        // the wall of trees in the sky. The culling's compute programs, with hundreds of global loads, keep the helper
        // (NVIDIA took 41 s on one inlined, above)
        static const bool gm_inline{!getenv("EDEN_NX2_GM_INLINE") || getenv("EDEN_NX2_GM_INLINE")[0] != '0'};
        const bool inline_here{gm_inline && (stage == Stage::Task || stage == Stage::Mesh ||
                                            (shift == 4 && runtime_info.inline_global_128_loads))};
        const Id func_id{OpFunction(type, inline_here ? spv::FunctionControlMask::Inline : spv::FunctionControlMask::DontInline,
                                    function_type)};
        const Id addr{OpFunctionParameter(U64)};
        if (fallback_pages || table_alone) {
            AddLabel();
            OpReturnValue(wants_sparse_bda ? sparse_bda_page_load(type, addr, 1U << shift)
                                           : page_load(type, addr, 1U << shift));
            OpFunctionEnd();
            return func_id;
        }
        define_body(ssbo_member, addr, element_pointer, shift, [&](Id ssbo_pointer) {
            const Id value{OpLoad(type, ssbo_pointer)};
            if (table_check) {   // (the bound buffer's words against the table's, every component)
                const Id from_table{wants_sparse_bda ? sparse_bda_page_load(type, addr, 1U << shift)
                                                     : page_load(type, addr, 1U << shift)};
                Id differ{};
                const u32 components{shift == 2 ? 1U : shift == 3 ? 2U : 4U};
                for (u32 i = 0; i < components; ++i) {
                    const Id a{components == 1 ? value : OpCompositeExtract(U32[1], value, i)};
                    const Id b{components == 1 ? from_table : OpCompositeExtract(U32[1], from_table, i)};
                    const Id x{OpBitwiseXor(U32[1], a, b)};
                    differ = i == 0 ? x : OpBitwiseOr(U32[1], differ, x);
                }
                // (the condition before the merge: OpSelectionMerge must come right before its branch, or RADV crashes)
                const Id differs{OpINotEqual(U1, differ, zero)};
                const Id then_label{OpLabel()};
                const Id end_label{OpLabel()};
                OpSelectionMerge(end_label, spv::SelectionControlMask::MaskNone);
                OpBranchConditional(differs, then_label, end_label);
                AddLabel(then_label);
                record_miss(addr);
                OpBranch(end_label);
                AddLabel(end_label);
            }
            OpReturnValue(value);
        });
        const auto fallback_hit = [&](Id target) {
            if (gp_level >= 3) OpReturnValue(psb_data_load(type, target, 1U << shift));
            else OpReturnValue(ConstantNull(type));
        };
        if (wants_sparse_bda) {
            sparse_bda_lookup(addr, 1U << shift, fallback_hit);
        } else {
            guest_lookup(addr, 1U << shift, fallback_hit);
        }
        OpReturnValue(ConstantNull(type));
        OpFunctionEnd();
        return func_id;
    }};
    const auto define_write{[&](DefPtr ssbo_member, Id element_pointer, Id type, u32 shift) {
        const Id function_type{TypeFunction(void_id, U64, type)};
        const Id func_id{OpFunction(void_id, spv::FunctionControlMask::DontInline, function_type)};
        const Id addr{OpFunctionParameter(U64)};
        const Id data{OpFunctionParameter(type)};
        define_body(ssbo_member, addr, element_pointer, shift, [&](Id ssbo_pointer) {
            OpStore(ssbo_pointer, data);
            OpReturn();
        });
        if (follow_stores) {
            const auto write_hit = [&](Id target) {   // (claysong: through the page table, as the loads: the culling's outputs)
                if (gp_level >= 3) OpStore(psb_member(type, target), data, spv::MemoryAccessMask::Aligned, 1U << shift);
                OpReturn();
            };
            if (wants_sparse_bda) sparse_bda_lookup(addr, 1U << shift, write_hit);
            else guest_lookup(addr, 1U << shift, write_hit);
        }
        OpReturn();
        OpFunctionEnd();
        return func_id;
    }};
    const bool need_load_fallback{!uses_page_load_only};
    const auto define{
        [&](DefPtr ssbo_member, const StorageTypeDefinition& type_def, Id type, size_t size,
            bool need_load, bool need_write) {
            const Id element_type{type_def.element};
            const u32 shift{static_cast<u32>(std::countr_zero(size))};
            const Id load_func{need_load ? define_load(ssbo_member, element_type, type, shift) : Id{}};
            const Id write_func{need_write ? define_write(ssbo_member, element_type, type, shift) : Id{}};
            return std::make_pair(load_func, write_func);
        }};
    const bool need_scalar_load_fallback{
        has_coalesced_load && (!uses_page_load_only || !wants_sparse_bda ||
                               rescaling_push_constants.value == 0)};
    const bool need_scalar_write_fallback{
        has_coalesced_write && (!uses_page_write_only || !wants_sparse_bda ||
                                rescaling_push_constants.value == 0)};
    std::tie(load_global_func_u32, write_global_func_u32) =
        define(&StorageDefinitions::U32, storage_types.U32, U32[1], sizeof(u32),
               (need_load_fallback && (has_load_32 || has_load_8 || has_load_16)) ||
                   need_scalar_load_fallback,
               (has_write_32 || need_scalar_write_fallback) && !Sirit::ValidId(write_page_u32_func));
    if (NarrowPsbEnabled() && info.stores_global_memory && profile.support_descriptor_aliasing) {
        if (has_write_8 && !Sirit::ValidId(write_page_u8_func) &&
            profile.support_int8 && profile.support_storage_buffer_8bit && info.uses_int8 &&
            Sirit::ValidId(U8) && Sirit::ValidId(storage_types.U8.element)) {
            AddCapability(spv::Capability::StorageBuffer8BitAccess);
            write_global_func_u8 = define_write(&StorageDefinitions::U8, storage_types.U8.element, U8, 0U);
        }
        if (has_write_16 && !Sirit::ValidId(write_page_u16_func) &&
            profile.support_int16 && profile.support_storage_buffer_16bit && info.uses_int16 &&
            Sirit::ValidId(U16) && Sirit::ValidId(storage_types.U16.element)) {
            AddCapability(spv::Capability::StorageBuffer16BitAccess);
            write_global_func_u16 = define_write(&StorageDefinitions::U16, storage_types.U16.element, U16, 1U);
        }
    }
    std::tie(load_global_func_u32x2, write_global_func_u32x2) =
        define(&StorageDefinitions::U32x2, storage_types.U32x2, U32[2], sizeof(u32[2]),
               need_load_fallback && has_load_64,
               has_write_64 && !Sirit::ValidId(write_page_u32x2_func));
    std::tie(load_global_func_u32x4, write_global_func_u32x4) =
        define(&StorageDefinitions::U32x4, storage_types.U32x4, U32[4], sizeof(u32[4]),
               need_load_fallback && has_load_128,
               has_write_128 && !Sirit::ValidId(write_page_u32x4_func));
    // (claysong) the 32-bit atomics' fallbacks, as the loads': the old value, 0 where no buffer holds the address
    using Atomic = Id (Sirit::Module::*)(Id, Id, Id, Id, Id);
    static constexpr std::array<Atomic, 9> atomics{
        &Sirit::Module::OpAtomicIAdd, &Sirit::Module::OpAtomicSMin, &Sirit::Module::OpAtomicUMin,
        &Sirit::Module::OpAtomicSMax, &Sirit::Module::OpAtomicUMax, &Sirit::Module::OpAtomicAnd,
        &Sirit::Module::OpAtomicOr,   &Sirit::Module::OpAtomicXor,  &Sirit::Module::OpAtomicExchange};
    const bool w83_sparse_stores{(Shader::W83SparseBdaStoresEnabled() || Shader::W96CsBdaStoresEnabled()) &&
                                 wants_sparse_bda && follow_pointers && gp_level >= 3 && !table_check &&
                                 rescaling_push_constants.value != 0};
    if (info.stores_global_memory) {
        for (size_t i = 0; i < atomics.size(); ++i) {
            if (!has_atomic_u32[i]) {
                continue;
            }
            const Id function_type{TypeFunction(U32[1], U64, U32[1])};
            const auto atomic_fn_ctl =
                ((w83_sparse_stores && Shader::W84cCsEpUvec4Enabled()) ||
                 (uses_sparse_sink_stores && (Shader::W93CsPack2Fp16Enabled() || Shader::W96CsFp16AtomOptEnabled())))
                    ? spv::FunctionControlMask::Inline
                    : spv::FunctionControlMask::DontInline;
            if (atomic_fn_ctl == spv::FunctionControlMask::Inline) {
                Shader::GetW84cShaderStats().cs_inline_atom.fetch_add(1, std::memory_order_relaxed);
            }
            const Id func_id{OpFunction(U32[1], atomic_fn_ctl, function_type)};
            const Id addr{OpFunctionParameter(U64)};
            const Id value{OpFunctionParameter(U32[1])};
            if (!w83_sparse_stores) {
                define_body(&StorageDefinitions::U32, addr, storage_types.U32.element, 2, [&](Id ssbo_pointer) {
                    const Id scope{Const(static_cast<u32>(spv::Scope::Device))};
                    OpReturnValue((this->*atomics[i])(U32[1], ssbo_pointer, scope, u32_zero_value, value));
                });
            } else {
                AddLabel();
                Shader::GetW83GpuStats().bda_store_fns.fetch_add(1, std::memory_order_relaxed);
            }
            if (follow_stores || w83_sparse_stores) {
                const auto atomic_hit = [&](Id target) {   // (claysong: the culling's counters, through the page table)
                    const Id scope{Const(static_cast<u32>(spv::Scope::Device))};
                    if (gp_level >= 3) OpReturnValue((this->*atomics[i])(U32[1], psb_member(U32[1], target), scope, u32_zero_value, value));
                    else OpReturnValue(u32_zero_value);
                };
                if (wants_sparse_bda) sparse_bda_lookup(addr, 4U, atomic_hit);
                else guest_lookup(addr, 4U, atomic_hit);
            }
            OpReturnValue(u32_zero_value);
            OpFunctionEnd();
            atomic_global_func_u32[i] = func_id;
        }
        // (claysong) ATOMG.CAS's: the comparator, then the value stored where the word equals it
        if (has_atomic_cas_u32) {
            const Id function_type{TypeFunction(U32[1], U64, U32[1], U32[1])};
            const auto cas_fn_ctl =
                ((w83_sparse_stores && Shader::W84cCsEpUvec4Enabled()) ||
                 (uses_sparse_sink_stores && (Shader::W93CsPack2Fp16Enabled() || Shader::W96CsFp16AtomOptEnabled())))
                    ? spv::FunctionControlMask::Inline
                    : spv::FunctionControlMask::DontInline;
            if (cas_fn_ctl == spv::FunctionControlMask::Inline) {
                Shader::GetW84cShaderStats().cs_inline_atom.fetch_add(1, std::memory_order_relaxed);
            }
            const Id func_id{OpFunction(U32[1], cas_fn_ctl, function_type)};
            const Id addr{OpFunctionParameter(U64)};
            const Id comparator{OpFunctionParameter(U32[1])};
            const Id value{OpFunctionParameter(U32[1])};
            const auto cas{[&](Id pointer) {
                const Id scope{Const(static_cast<u32>(spv::Scope::Device))};
                return OpAtomicCompareExchange(U32[1], pointer, scope, u32_zero_value, u32_zero_value, value, comparator);
            }};
            if (!w83_sparse_stores) {
                define_body(&StorageDefinitions::U32, addr, storage_types.U32.element, 2,
                            [&](Id ssbo_pointer) { OpReturnValue(cas(ssbo_pointer)); });
            } else {
                AddLabel();
                Shader::GetW83GpuStats().bda_store_fns.fetch_add(1, std::memory_order_relaxed);
            }
            if (follow_stores || w83_sparse_stores) {
                const auto cas_hit = [&](Id target) {
                    if (gp_level >= 3) OpReturnValue(cas(psb_member(U32[1], target)));
                    else OpReturnValue(u32_zero_value);
                };
                if (wants_sparse_bda) sparse_bda_lookup(addr, 4U, cas_hit);
                else guest_lookup(addr, 4U, cas_hit);
            }
            OpReturnValue(u32_zero_value);
            OpFunctionEnd();
            atomic_global_cas_func_u32 = func_id;
        }
    }
    // (claysong) 8- and 16-bit global stores: the aligned 32-bit word is changed in place with a compare-exchange loop, as
    // the storage buffers' narrow stores are (emit_spirv_memory.cpp). A plain load/store pair loses the other invocations'
    // halves of the word; the console's byte-enabled store does not.
    const bool needs_narrow_cas =
        (has_write_8 && !Sirit::ValidId(write_global_func_u8) && !Sirit::ValidId(write_page_u8_func)) ||
        (has_write_16 && !Sirit::ValidId(write_global_func_u16) && !Sirit::ValidId(write_page_u16_func));
    if (info.stores_global_memory && needs_narrow_cas) {
        const Id func_type{TypeFunction(void_id, U64, U32[1], U32[1], U32[1])};
        const Id func{OpFunction(void_id, spv::FunctionControlMask::MaskNone, func_type)};
        const Id addr{OpFunctionParameter(U64)};
        const Id value{OpFunctionParameter(U32[1])};
        const Id bit_offset{OpFunctionParameter(U32[1])};
        const Id bit_count{OpFunctionParameter(U32[1])};
        AddLabel();
        // (one variable in the entry block: OpVariable with Function storage must lead the function)
        const Id expected_var{AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]),
                                               spv::StorageClass::Function)};
        const Id tries_var{AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]),
                                            spv::StorageClass::Function)};
        const auto cas_loop{[&](Id pointer) {
            OpStore(expected_var, OpLoad(U32[1], pointer, spv::MemoryAccessMask::Aligned, 4U));
            OpStore(tries_var, u32_zero_value);
            const Id scope_device{Const(static_cast<u32>(spv::Scope::Device))};
            const Id ordering_relaxed{u32_zero_value};
            const Id begin_label{OpLabel()};
            const Id body_label{OpLabel()};
            const Id continue_label{OpLabel()};
            const Id end_label{OpLabel()};
            OpBranch(begin_label);
            AddLabel(begin_label);
            OpLoopMerge(end_label, continue_label, spv::LoopControlMask::MaskNone);
            OpBranch(body_label);
            AddLabel(body_label);
            const Id expected{OpLoad(U32[1], expected_var)};
            const Id desired{OpBitFieldInsert(U32[1], expected, value, bit_offset, bit_count)};
            const Id actual{OpAtomicCompareExchange(U32[1], pointer, scope_device, ordering_relaxed,
                                                    ordering_relaxed, desired, expected)};
            OpStore(expected_var, actual);
            const Id success{OpIEqual(U1, expected, actual)};
            OpBranchConditional(CasLoopDone(*this, tries_var, success), end_label, continue_label);
            AddLabel(end_label);
            OpReturn();
            AddLabel(continue_label);
            OpBranch(begin_label);
        }};
        if (!w83_sparse_stores) {
            define_body(&StorageDefinitions::U32, addr, storage_types.U32.element, 2,
                        [&](Id ssbo_pointer) { cas_loop(ssbo_pointer); }, false);
        } else {
            Shader::GetW83GpuStats().bda_store_fns.fetch_add(1, std::memory_order_relaxed);
        }
        const auto narrow_cas_hit = [&](Id target) {
            if (gp_level >= 3) {
                cas_loop(psb_member(U32[1], target));
            } else {
                OpReturn();
            }
        };
        if (wants_sparse_bda) sparse_bda_lookup(addr, 4U, narrow_cas_hit);
        else guest_lookup(addr, 4U, narrow_cas_hit);
        OpReturn();
        OpFunctionEnd();
        write_global_cas_loop_func = func;
    }
    // (claysong) RED/ATOM.E.ADD.F32 at an address no buffer was tracked to: the 32-bit atomics' fallback, with the float
    // sum made in a compare-exchange loop as the storage buffers' f32_add_cas does, or the GPU's own float add where
    // the storage buffers' adds are (native_f32_add: the f32 views, searched as the u32 ones)
    if (info.stores_global_memory && has_atomic_add_f32) {
        const Id func_type{TypeFunction(F32[1], U64, F32[1])};
        const Id func{OpFunction(F32[1], spv::FunctionControlMask::DontInline, func_type)};
        const Id addr{OpFunctionParameter(U64)};
        const Id value{OpFunctionParameter(F32[1])};
        AddLabel();
        const Id expected_var{native_f32_add ? Id{} : AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]),
                                                                       spv::StorageClass::Function)};
        const Id tries_var{native_f32_add ? Id{} : AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]),
                                                                    spv::StorageClass::Function)};
        const auto cas_loop{[&](Id pointer) {
            OpStore(expected_var, OpLoad(U32[1], pointer, spv::MemoryAccessMask::Aligned, 4U));
            OpStore(tries_var, u32_zero_value);   // (a ceiling of attempts, as every compare-exchange loop has: #548)
            const Id scope_device{Const(static_cast<u32>(spv::Scope::Device))};
            const Id ordering_relaxed{u32_zero_value};
            const Id begin_label{OpLabel()};
            const Id body_label{OpLabel()};
            const Id continue_label{OpLabel()};
            const Id end_label{OpLabel()};
            OpBranch(begin_label);
            AddLabel(begin_label);
            OpLoopMerge(end_label, continue_label, spv::LoopControlMask::MaskNone);
            OpBranch(body_label);
            AddLabel(body_label);
            const Id expected{OpLoad(U32[1], expected_var)};
            const Id desired{OpBitcast(U32[1], OpFAdd(F32[1], OpBitcast(F32[1], expected), value))};
            const Id actual{OpAtomicCompareExchange(U32[1], pointer, scope_device, ordering_relaxed,
                                                    ordering_relaxed, desired, expected)};
            OpStore(expected_var, actual);
            const Id success{OpIEqual(U1, expected, actual)};
            OpBranchConditional(CasLoopDone(*this, tries_var, success), end_label, continue_label);
            AddLabel(end_label);
            OpReturnValue(OpBitcast(F32[1], actual));
            AddLabel(continue_label);
            OpBranch(begin_label);
        }};
        const auto native_add{[&](Id pointer) {
            OpReturnValue(OpAtomicFAddEXT(F32[1], pointer, Const(static_cast<u32>(spv::Scope::Device)), u32_zero_value, value));
        }};
        if (!w83_sparse_stores) {
            if (native_f32_add) {
                define_body(&StorageDefinitions::F32, addr, storage_types.F32.element, 2, native_add, false);
            } else {
                define_body(&StorageDefinitions::U32, addr, storage_types.U32.element, 2,
                            [&](Id ssbo_pointer) { cas_loop(ssbo_pointer); }, false);
            }
        } else {
            Shader::GetW83GpuStats().bda_store_fns.fetch_add(1, std::memory_order_relaxed);
        }
        if (follow_stores || w83_sparse_stores) {
            const auto fadd_hit = [&](Id target) {
                if (gp_level < 3) OpReturnValue(ConstantNull(F32[1]));
                else if (native_f32_add) native_add(psb_member(F32[1], target));
                else cas_loop(psb_member(U32[1], target));
            };
            if (wants_sparse_bda) sparse_bda_lookup(addr, 4U, fadd_hit);
            else guest_lookup(addr, 4U, fadd_hit);
        }
        OpReturnValue(ConstantNull(F32[1]));
        OpFunctionEnd();
        atomic_global_add_f32_func = func;
    }
}

void EmitContext::DefineRescalingInput(const Info& info) {
    if (!info.uses_rescaling_uniform || rescaling_push_constants.value != 0) {   // (claysong: or made already, for the page table)
        return;
    }
    if (profile.unified_descriptor_binding) {
        DefineRescalingInputPushConstant();
    } else {
        DefineRescalingInputUniformConstant();
    }
}

void EmitContext::DefineRescalingInputPushConstant() {
    if (Sirit::ValidId(rescaling_push_constants)) {
        return;   // (the page table's call and the fallback's: one block)
    }
    boost::container::static_vector<Id, 20> members{};
    u32 member_index{0};

    rescaling_textures_type = TypeArray(U32[1], Const(4u));
    Decorate(rescaling_textures_type, spv::Decoration::ArrayStride, 4u);
    members.push_back(rescaling_textures_type);
    rescaling_textures_member_index = member_index++;

    rescaling_images_type = TypeArray(U32[1], Const(NUM_IMAGE_SCALING_WORDS));
    Decorate(rescaling_images_type, spv::Decoration::ArrayStride, 4u);
    members.push_back(rescaling_images_type);
    rescaling_images_member_index = member_index++;

    if (stage != Stage::Compute) {
        members.push_back(F32[1]);
        rescaling_downfactor_member_index = member_index++;
    }
    if (wants_guest_pages) {
        if (!Sirit::ValidId(U64)) {
            AddCapability(spv::Capability::Int64);
            U64 = Name(TypeInt(64, false), "u64");
        }
        members.push_back(U64);
        guest_pages_member_index = member_index++;
    }
    if (wants_mesh_first) {
        members.push_back(mesh_fallback ? U32[1] : U64);
        mesh_first_member_index = member_index++;
    } else if (cs_pack2_direct) {
        members.push_back(U32[1]);
        cs_pack2_grid_x_member_index = member_index++;
        if (Shader::W79CsPack2IndirectEnabled() && !wants_mesh_fallback &&
            profile.support_int64) {
            if (!Sirit::ValidId(U64)) {
                AddCapability(spv::Capability::Int64);
                U64 = Name(TypeInt(64, false), "u64");
            }
            AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
            AddExtension("SPV_KHR_physical_storage_buffer");
            SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64,
                           spv::MemoryModel::GLSL450);
            wants_cs_pack2_raw_addr = true;
            members.push_back(U64);
            cs_pack2_raw_addr_member_index = member_index++;
        }
    }
    if (wants_mesh_fallback) {
        members.push_back(U64);
        mesh_fallback_payload_member_index = member_index++;
        members.push_back(U64);
        mesh_fallback_records_member_index = member_index++;
        if (stage == Stage::Task) {
            members.push_back(U64);
            mesh_fallback_indirect_input_member_index = member_index++;
        }
    }
    const bool use_sparse_bda_stage{
        profile.support_sparse_bda &&
        (stage != Stage::Compute || mesh_fallback || profile.support_sparse_bda_compute)};
    const bool need_sparse_bda{use_sparse_bda_stage && wants_guest_pages};
    if (need_sparse_bda) {
        wants_sparse_bda = true;
        for (u32 k = 0; k < SPARSE_ARENA_COUNT; ++k) {
            members.push_back(U64);
            sparse_arena_delta_member_indices[k] = member_index++;
        }
        members.push_back(U64);
        sparse_zero_page_member_index = member_index++;
        members.push_back(U64);
        sparse_sink_page_member_index = member_index++;
    }
    if (wants_mesh_fallback && stage == Stage::Mesh && Shader::W83PanBurstMeshconvEnabled()) {
        wants_mesh_fallback_attr_pool = true;
        members.push_back(U64);
        mesh_fallback_attr_pool_member_index = member_index++;
    }
    const Id push_constant_struct{TypeStruct(std::span(members.data(), members.size()))};
    Decorate(push_constant_struct, spv::Decoration::Block);
    Name(push_constant_struct, "ResolutionInfo");

    MemberDecorate(push_constant_struct, rescaling_textures_member_index, spv::Decoration::Offset,
                   static_cast<u32>(offsetof(RescalingLayout, rescaling_textures)));
    MemberName(push_constant_struct, rescaling_textures_member_index, "rescaling_textures");

    MemberDecorate(push_constant_struct, rescaling_images_member_index, spv::Decoration::Offset,
                   static_cast<u32>(offsetof(RescalingLayout, rescaling_images)));
    MemberName(push_constant_struct, rescaling_images_member_index, "rescaling_images");

    if (stage != Stage::Compute) {
        MemberDecorate(push_constant_struct, rescaling_downfactor_member_index,
                       spv::Decoration::Offset,
                       static_cast<u32>(offsetof(RescalingLayout, down_factor)));
        MemberName(push_constant_struct, rescaling_downfactor_member_index, "down_factor");
    }
    if (wants_guest_pages) {
        MemberDecorate(push_constant_struct, guest_pages_member_index, spv::Decoration::Offset, GUEST_PAGES_PUSH_OFFSET);
        MemberName(push_constant_struct, guest_pages_member_index, "guest_pages");
    }
    if (wants_mesh_first) {
        MemberDecorate(push_constant_struct, mesh_first_member_index, spv::Decoration::Offset, MESH_FIRST_PUSH_OFFSET);
        MemberName(push_constant_struct, mesh_first_member_index, "mesh_first");
    } else if (cs_pack2_direct) {
        MemberDecorate(push_constant_struct, cs_pack2_grid_x_member_index, spv::Decoration::Offset,
                       MESH_FIRST_PUSH_OFFSET);
        MemberName(push_constant_struct, cs_pack2_grid_x_member_index, "cs_pack2_raw_grid_x");
        if (wants_cs_pack2_raw_addr) {
            MemberDecorate(push_constant_struct, cs_pack2_raw_addr_member_index,
                           spv::Decoration::Offset, MESH_FALLBACK_PAYLOAD_PUSH_OFFSET);
            MemberName(push_constant_struct, cs_pack2_raw_addr_member_index, "cs_pack2_raw_addr");
        }
    }
    if (wants_mesh_fallback) {
        MemberDecorate(push_constant_struct, mesh_fallback_payload_member_index, spv::Decoration::Offset,
                       MESH_FALLBACK_PAYLOAD_PUSH_OFFSET);
        MemberDecorate(push_constant_struct, mesh_fallback_records_member_index, spv::Decoration::Offset,
                       MESH_FALLBACK_RECORDS_PUSH_OFFSET);
        MemberName(push_constant_struct, mesh_fallback_payload_member_index, "mesh_fallback_payload");
        MemberName(push_constant_struct, mesh_fallback_records_member_index, "mesh_fallback_records");
        if (stage == Stage::Task) {
            MemberDecorate(push_constant_struct, mesh_fallback_indirect_input_member_index, spv::Decoration::Offset,
                           MESH_FALLBACK_INDIRECT_INPUT_PUSH_OFFSET);
        }
    }
    if (need_sparse_bda) {
        static constexpr std::array<const char*, SPARSE_ARENA_COUNT> delta_names{
            "sparse_arena_delta_0", "sparse_arena_delta_1", "sparse_arena_delta_2", "sparse_arena_delta_3",
            "sparse_arena_delta_4", "sparse_arena_delta_5", "sparse_arena_delta_6",
        };
        for (u32 k = 0; k < SPARSE_ARENA_COUNT; ++k) {
            MemberDecorate(push_constant_struct, sparse_arena_delta_member_indices[k],
                           spv::Decoration::Offset, SPARSE_ARENA_DELTAS_PUSH_OFFSET + k * 8);
            MemberName(push_constant_struct, sparse_arena_delta_member_indices[k], delta_names[k]);
        }
        MemberDecorate(push_constant_struct, sparse_zero_page_member_index,
                       spv::Decoration::Offset, SPARSE_ZERO_PAGE_PUSH_OFFSET);
        MemberName(push_constant_struct, sparse_zero_page_member_index, "sparse_zero_page");
        MemberDecorate(push_constant_struct, sparse_sink_page_member_index,
                       spv::Decoration::Offset, SPARSE_SINK_PAGE_PUSH_OFFSET);
        MemberName(push_constant_struct, sparse_sink_page_member_index, "sparse_sink_page");
    }
    if (wants_mesh_fallback_attr_pool) {
        MemberDecorate(push_constant_struct, mesh_fallback_attr_pool_member_index,
                       spv::Decoration::Offset, MESH_FALLBACK_ATTR_POOL_PUSH_OFFSET);
        MemberName(push_constant_struct, mesh_fallback_attr_pool_member_index, "mesh_fallback_attr_pool");
    }
    const Id pointer_type{TypePointer(spv::StorageClass::PushConstant, push_constant_struct)};
    rescaling_push_constants = AddGlobalVariable(pointer_type, spv::StorageClass::PushConstant);
    Name(rescaling_push_constants, "rescaling_push_constants");

    if (profile.supported_spirv >= 0x00010400) {
        interfaces.push_back(rescaling_push_constants);
    }
}

Id EmitContext::MeshFallbackWord(Id address) {
    if (!Sirit::ValidId(mesh_fallback_word_ptr)) {
        const Id block{TypeStruct(U32[1])};
        Decorate(block, spv::Decoration::Block);
        MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
        mesh_fallback_word_ptr = TypePointer(spv::StorageClass::PhysicalStorageBuffer, block);
    }
    const Id pointer_type{TypePointer(spv::StorageClass::PhysicalStorageBuffer, U32[1])};
    return OpAccessChain(pointer_type, OpConvertUToPtr(mesh_fallback_word_ptr, address), Const(0U));
}

Id EmitContext::MeshFallbackWordRO(Id address) {
    if (!Sirit::ValidId(mesh_fallback_word_ro_ptr)) {
        const Id block{TypeStruct(U32[1])};
        Decorate(block, spv::Decoration::Block);
        MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
        MemberDecorate(block, 0, spv::Decoration::NonWritable);
        mesh_fallback_word_ro_ptr = TypePointer(spv::StorageClass::PhysicalStorageBuffer, block);
    }
    const Id pointer_type{TypePointer(spv::StorageClass::PhysicalStorageBuffer, U32[1])};
    return OpAccessChain(pointer_type, OpConvertUToPtr(mesh_fallback_word_ro_ptr, address), Const(0U));
}

/// (claysong #1477 BC-1a) the same, for four words at once: a block of four, member 0 of which the vec4's address is
Id EmitContext::MeshFallbackVec4(Id address) {
    if (!Sirit::ValidId(mesh_fallback_vec4_ptr)) {
        const Id block{TypeStruct(U32[4])};
        Decorate(block, spv::Decoration::Block);
        MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
        mesh_fallback_vec4_ptr = TypePointer(spv::StorageClass::PhysicalStorageBuffer, block);
    }
    const Id pointer_type{TypePointer(spv::StorageClass::PhysicalStorageBuffer, U32[4])};
    return OpAccessChain(pointer_type, OpConvertUToPtr(mesh_fallback_vec4_ptr, address), Const(0U));
}

Id EmitContext::MeshFallbackVec4RO(Id address) {
    if (!Sirit::ValidId(mesh_fallback_vec4_ro_ptr)) {
        const Id block{TypeStruct(U32[4])};
        Decorate(block, spv::Decoration::Block);
        MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
        MemberDecorate(block, 0, spv::Decoration::NonWritable);
        mesh_fallback_vec4_ro_ptr = TypePointer(spv::StorageClass::PhysicalStorageBuffer, block);
    }
    const Id pointer_type{TypePointer(spv::StorageClass::PhysicalStorageBuffer, U32[4])};
    return OpAccessChain(pointer_type, OpConvertUToPtr(mesh_fallback_vec4_ro_ptr, address), Const(0U));
}

Id EmitContext::MeshFallbackVec2(Id address) {
    if (!Sirit::ValidId(mesh_fallback_vec2_ptr)) {
        const Id block{TypeStruct(U32[2])};
        Decorate(block, spv::Decoration::Block);
        MemberDecorate(block, 0, spv::Decoration::Offset, 0U);
        mesh_fallback_vec2_ptr = TypePointer(spv::StorageClass::PhysicalStorageBuffer, block);
    }
    const Id pointer_type{TypePointer(spv::StorageClass::PhysicalStorageBuffer, U32[2])};
    return OpAccessChain(pointer_type, OpConvertUToPtr(mesh_fallback_vec2_ptr, address), Const(0U));
}

void EmitContext::DefineRescalingInputUniformConstant() {
    const Id pointer_type{TypePointer(spv::StorageClass::UniformConstant, F32[4])};
    rescaling_uniform_constant =
        AddGlobalVariable(pointer_type, spv::StorageClass::UniformConstant);
    Decorate(rescaling_uniform_constant, spv::Decoration::Location, 0u);

    if (profile.supported_spirv >= 0x00010400) {
        interfaces.push_back(rescaling_uniform_constant);
    }
}

void EmitContext::DefineRenderArea(const Info& info) {
    if (!info.uses_render_area) {
        return;
    }

    if (profile.unified_descriptor_binding) {
        boost::container::static_vector<Id, 1> members{};
        u32 member_index{0};

        members.push_back(F32[4]);
        render_are_member_index = member_index++;

        const Id push_constant_struct{TypeStruct(std::span(members.data(), members.size()))};
        Decorate(push_constant_struct, spv::Decoration::Block);
        Name(push_constant_struct, "RenderAreaInfo");

        MemberDecorate(push_constant_struct, render_are_member_index, spv::Decoration::Offset, 0);
        MemberName(push_constant_struct, render_are_member_index, "render_area");

        const Id pointer_type{TypePointer(spv::StorageClass::PushConstant, push_constant_struct)};
        render_area_push_constant =
            AddGlobalVariable(pointer_type, spv::StorageClass::PushConstant);
        Name(render_area_push_constant, "render_area_push_constants");

        if (profile.supported_spirv >= 0x00010400) {
            interfaces.push_back(render_area_push_constant);
        }
    }
}

void EmitContext::DefineConstantBuffers(const Info& info, u32& binding) {
    if (info.constant_buffer_descriptors.empty()) {
        return;
    }
    const bool cbuf_has_sub32 =
        True(info.used_constant_buffer_types &
             (IR::Type::U8 | IR::Type::U16 | IR::Type::F16 | IR::Type::F16x2 |
              IR::Type::F16x3 | IR::Type::F16x4));
    const bool w90_cs_uvec4_ok =
        (Shader::W90CsUnifWakeEnabled() || Shader::W92CsUboSafeEnabled()) &&
        !needs_linear_cbuf0_search && !cbuf_has_sub32 &&
        (stage == Stage::Compute || stage == Stage::Task || stage == Stage::Mesh);
    const bool cs_mesh_uvec4_ok =
        w90_cs_uvec4_ok ||
        (Shader::W84cCsEpUvec4Enabled() && !needs_linear_cbuf0_search &&
         (stage == Stage::Compute || stage == Stage::Task || stage == Stage::Mesh));
    cbuf_uvec4_only = !profile.support_descriptor_aliasing ||
                      ((Shader::W82EarlyPreambleC1Enabled() || Shader::W86PbrIsamUboEnabled()) &&
                       !info.uses_cbuf_indirect &&
                       (!info.uses_global_memory || can_gfx_uvec4_only || cs_mesh_uvec4_ok));
    if (profile.support_descriptor_aliasing && info.uses_global_memory && cbuf_uvec4_only &&
        can_gfx_uvec4_only) {
        Shader::GetW84mStats().gfx_uvec4_unlocked.fetch_add(1, std::memory_order_relaxed);
        if (Shader::W86PbrIsamUboEnabled()) {
            Shader::GetW86S2Stats().pbr_uvec4_unlocked.fetch_add(1, std::memory_order_relaxed);
        }
    }
    if (cbuf_uvec4_only && cs_mesh_uvec4_ok && info.uses_global_memory) {
        Shader::GetW84cShaderStats().cs_uvec4.fetch_add(1, std::memory_order_relaxed);
        if (w90_cs_uvec4_ok) {
            Shader::GetW90ShaderStats().cs_uvec4_w90.fetch_add(1, std::memory_order_relaxed);
        }
    }
    if (cbuf_uvec4_only) {
        DefineConstBuffers(*this, info, &UniformDefinitions::U32x4, binding, U32[4], 'u',
                           sizeof(u32[4]));
        for (const ConstantBufferDescriptor& desc : info.constant_buffer_descriptors) {
            if ((stage == Stage::VertexB || stage == Stage::Fragment) &&
                ((runtime_info.batch_cbuf_index >= 0 &&
                  static_cast<int>(desc.index) == runtime_info.batch_cbuf_index) ||
                 (runtime_info.batch_cbuf2_index >= 0 &&
                  static_cast<int>(desc.index) == runtime_info.batch_cbuf2_index))) {
                continue;
            }
            binding += desc.count;
        }
        return;
    }
    IR::Type types{info.used_constant_buffer_types | info.used_indirect_cbuf_types};
    if (True(types & IR::Type::U8)) {
        if (profile.support_int8 && profile.support_uniform_and_storage_buffer_8bit) {
            DefineConstBuffers(*this, info, &UniformDefinitions::U8, binding, U8, 'u', sizeof(u8));
            DefineConstBuffers(*this, info, &UniformDefinitions::S8, binding, S8, 's', sizeof(s8));
        } else {
            types |= IR::Type::U32;
        }
    }
    if (True(types & IR::Type::U16)) {
        if (profile.support_int16 && profile.support_uniform_and_storage_buffer_16bit) {
            DefineConstBuffers(*this, info, &UniformDefinitions::U16, binding, U16, 'u',
                               sizeof(u16));
            DefineConstBuffers(*this, info, &UniformDefinitions::S16, binding, S16, 's',
                               sizeof(s16));
        } else {
            types |= IR::Type::U32;
        }
    }
    if (True(types & (IR::Type::U32 | IR::Type::F32))) {
        DefineConstBuffers(*this, info, &UniformDefinitions::U32, binding, U32[1], 'u',
                           sizeof(u32));
    }
    if (True(types & IR::Type::U32x2)) {
        DefineConstBuffers(*this, info, &UniformDefinitions::U32x2, binding, U32[2], 'u',
                           sizeof(u32[2]));
    }
    if (True(types & IR::Type::U32x4)) {
        DefineConstBuffers(*this, info, &UniformDefinitions::U32x4, binding, U32[4], 'u',
                           sizeof(u32[4]));
    }
    for (const ConstantBufferDescriptor& desc : info.constant_buffer_descriptors) {
        if ((stage == Stage::VertexB || stage == Stage::Fragment) &&
            ((runtime_info.batch_cbuf_index >= 0 &&
              static_cast<int>(desc.index) == runtime_info.batch_cbuf_index) ||
             (runtime_info.batch_cbuf2_index >= 0 &&
              static_cast<int>(desc.index) == runtime_info.batch_cbuf2_index))) {
            continue;
        }
        binding += desc.count;
    }
}

void EmitContext::DefineConstantBufferIndirectFunctions(const Info& info) {
    if (!info.uses_cbuf_indirect) {
        return;
    }
    const auto make_accessor{[&](Id buffer_type, Id UniformDefinitions::*member_ptr) {
        const Id func_type{TypeFunction(buffer_type, U32[1], U32[1])};
        const Id func{OpFunction(buffer_type, spv::FunctionControlMask::MaskNone, func_type)};
        const Id binding{OpFunctionParameter(U32[1])};
        const Id offset{OpFunctionParameter(U32[1])};

        AddLabel();

        const Id merge_label{OpLabel()};
        const Id uniform_type{uniform_types.*member_ptr};

        std::array<Id, Info::MAX_INDIRECT_CBUFS> buf_labels;
        std::array<Sirit::Literal, Info::MAX_INDIRECT_CBUFS> buf_literals;
        for (u32 i = 0; i < Info::MAX_INDIRECT_CBUFS; i++) {
            buf_labels[i] = OpLabel();
            buf_literals[i] = Sirit::Literal{i};
        }
        OpSelectionMerge(merge_label, spv::SelectionControlMask::MaskNone);
        OpSwitch(binding, buf_labels[0], buf_literals, buf_labels);
        for (u32 i = 0; i < Info::MAX_INDIRECT_CBUFS; i++) {
            AddLabel(buf_labels[i]);
            const Id cbuf{cbufs[i].*member_ptr};
            const Id access_chain{OpAccessChain(uniform_type, cbuf, u32_zero_value, offset)};
            const Id result{OpLoad(buffer_type, access_chain)};
            OpReturnValue(result);
        }
        AddLabel(merge_label);
        OpUnreachable();
        OpFunctionEnd();
        return func;
    }};
    IR::Type types{info.used_indirect_cbuf_types};
    bool supports_aliasing = !cbuf_uvec4_only && profile.support_descriptor_aliasing;
    if (supports_aliasing && True(types & IR::Type::U8)) {
        if (profile.support_int8 && profile.support_uniform_and_storage_buffer_8bit) {
            load_const_func_u8 = make_accessor(U8, &UniformDefinitions::U8);
        } else {
            types |= IR::Type::U32;
        }
    }
    if (supports_aliasing && True(types & IR::Type::U16)) {
        if (profile.support_int16 && profile.support_uniform_and_storage_buffer_16bit) {
            load_const_func_u16 = make_accessor(U16, &UniformDefinitions::U16);
        } else {
            types |= IR::Type::U32;
        }
    }
    if (supports_aliasing && True(types & (IR::Type::U32 | IR::Type::F32))) {
        load_const_func_u32 = make_accessor(U32[1], &UniformDefinitions::U32);
    }
    if (supports_aliasing && True(types & IR::Type::U32x2)) {
        load_const_func_u32x2 = make_accessor(U32[2], &UniformDefinitions::U32x2);
    }
    if (!supports_aliasing || True(types & IR::Type::U32x4)) {
        load_const_func_u32x4 = make_accessor(U32[4], &UniformDefinitions::U32x4);
    }
}

void EmitContext::DefineStorageBuffers(const Info& info, u32& binding, u32& table_binding) {
    // (claysong) RED/ATOM.ADD.F32 as the GPU's own float add where it has one, on an f32 view of the buffer: the
    // compare-exchange loop gives up after CAS_LOOP_MAX_TRIES attempts, and an add that gives up is lost. Decided before
    // the early return: DefineGlobalMemoryFunctions' fallback reads it too
    native_f32_add = profile.support_float32_atomic_add && profile.support_descriptor_aliasing && info.uses_atomic_f32_add;
    if (native_f32_add) {
        AddExtension("SPV_EXT_shader_atomic_float_add");
        AddCapability(spv::Capability::AtomicFloat32AddEXT);
    }
    const bool vs_has_batch_ssbo{
        stage == Stage::VertexB &&
        (runtime_info.batch_cbuf_index >= 0 || runtime_info.batch_cbuf2_index >= 0 ||
         runtime_info.batch_occ_slot != 0xFFu || runtime_info.batch_mat_slot != 0xFFu ||
         runtime_info.batch_layer_slot != 0xFFu)};
    const bool fs_has_batch_ssbo{
        stage == Stage::Fragment &&
        (runtime_info.batch_cbuf_index >= 0 || runtime_info.batch_cbuf2_index >= 0) &&
        runtime_info.fs_batch_ssbo_binding != UINT32_MAX};
    const bool has_batch_ssbo{vs_has_batch_ssbo || fs_has_batch_ssbo};
    if (info.storage_buffers_descriptors.empty() && !has_batch_ssbo) {
        return;
    }
    AddExtension("SPV_KHR_storage_buffer_storage_class");
    const bool split_set1{Shader::W82SplitTableSet1Enabled() && profile.unified_descriptor_binding};

    if (!info.storage_buffers_descriptors.empty()) {
        IR::Type used_types{profile.support_descriptor_aliasing ? info.used_storage_buffer_types
                                                                : IR::Type::U32};
        used_types |= IR::Type::U32;
        if (NarrowPsbEnabled() && info.stores_global_memory && profile.support_descriptor_aliasing) {
            if (info.uses_int8) {
                used_types |= IR::Type::U8;
            }
            if (info.uses_int16) {
                used_types |= IR::Type::U16;
            }
        }
        if (native_f32_add) {
            used_types |= IR::Type::F32;
        }
        if (profile.support_int8 && profile.support_storage_buffer_8bit &&
            True(used_types & IR::Type::U8)) {
            DefineSsbos(*this, storage_types.U8, &StorageDefinitions::U8, info, binding,
                        table_binding, split_set1, U8, sizeof(u8));
            DefineSsbos(*this, storage_types.S8, &StorageDefinitions::S8, info, binding,
                        table_binding, split_set1, S8, sizeof(u8));
        }
        if (profile.support_int16 && profile.support_storage_buffer_16bit &&
            True(used_types & IR::Type::U16)) {
            DefineSsbos(*this, storage_types.U16, &StorageDefinitions::U16, info, binding,
                        table_binding, split_set1, U16, sizeof(u16));
            DefineSsbos(*this, storage_types.S16, &StorageDefinitions::S16, info, binding,
                        table_binding, split_set1, S16, sizeof(u16));
        }
        if (True(used_types & IR::Type::U32)) {
            DefineSsbos(*this, storage_types.U32, &StorageDefinitions::U32, info, binding,
                        table_binding, split_set1, U32[1], sizeof(u32));
        }
        if (True(used_types & IR::Type::F32)) {
            DefineSsbos(*this, storage_types.F32, &StorageDefinitions::F32, info, binding,
                        table_binding, split_set1, F32[1], sizeof(f32));
        }
        if (True(used_types & IR::Type::U64)) {
            DefineSsbos(*this, storage_types.U64, &StorageDefinitions::U64, info, binding,
                        table_binding, split_set1, U64, sizeof(u64));
        }
        if (True(used_types & IR::Type::U32x2)) {
            DefineSsbos(*this, storage_types.U32x2, &StorageDefinitions::U32x2, info, binding,
                        table_binding, split_set1, U32[2], sizeof(u32[2]));
        }
        if (True(used_types & IR::Type::U32x4)) {
            DefineSsbos(*this, storage_types.U32x4, &StorageDefinitions::U32x4, info, binding,
                        table_binding, split_set1, U32[4], sizeof(u32[4]));
        }
        for (const StorageBufferDescriptor& desc : info.storage_buffers_descriptors) {
            if (split_set1 && desc.count > 1) {
                table_binding += 1;
            } else {
                binding += desc.count > 1 ? 1 : desc.count;   // (a table: one binding, as the back end lays it out)
            }
        }
    }
    if (has_batch_ssbo) {
        if (!Sirit::ValidId(storage_types.U32.array)) {
            const Id array_type{TypeRuntimeArray(U32[1])};
            Decorate(array_type, spv::Decoration::ArrayStride, static_cast<u32>(sizeof(u32)));
            const Id struct_type{TypeStruct(array_type)};
            Decorate(struct_type, spv::Decoration::Block);
            MemberDecorate(struct_type, 0, spv::Decoration::Offset, 0U);
            storage_types.U32.array = TypePointer(spv::StorageClass::StorageBuffer, struct_type);
            storage_types.U32.element = TypePointer(spv::StorageClass::StorageBuffer, U32[1]);
        }
        const u32 batch_binding = fs_has_batch_ssbo ? runtime_info.fs_batch_ssbo_binding : binding;
        batch_ssbo = AddGlobalVariable(storage_types.U32.array, spv::StorageClass::StorageBuffer);
        Decorate(batch_ssbo, spv::Decoration::Binding, batch_binding);
        Decorate(batch_ssbo, spv::Decoration::DescriptorSet, 0U);
        Decorate(batch_ssbo, spv::Decoration::NonWritable);
        Name(batch_ssbo, "batch_cbuf");
        if (profile.supported_spirv >= 0x00010400) {
            interfaces.push_back(batch_ssbo);
        }
        const u8 stride_vec4s{runtime_info.batch_cbuf_stride_words >= 64
                                  ? u8{16}
                                  : (runtime_info.batch_cbuf_stride_words >= 32 ? u8{8} : u8{4})};
        const bool need_batch_u32x4{
            profile.support_descriptor_aliasing &&
            (std::ranges::any_of(runtime_info.batch_cbuf_u32x4_slot,
                                 [stride_vec4s](u8 s) { return s < stride_vec4s; }) ||
             std::ranges::any_of(runtime_info.batch_cbuf2_u32x4_slot,
                                 [stride_vec4s](u8 s) { return s < stride_vec4s; }))};
        if (need_batch_u32x4) {
            if (!Sirit::ValidId(storage_types.U32x4.array)) {
                const Id array_type{TypeRuntimeArray(U32[4])};
                Decorate(array_type, spv::Decoration::ArrayStride,
                         static_cast<u32>(sizeof(u32[4])));
                const Id struct_type{TypeStruct(array_type)};
                Decorate(struct_type, spv::Decoration::Block);
                MemberDecorate(struct_type, 0, spv::Decoration::Offset, 0U);
                storage_types.U32x4.array =
                    TypePointer(spv::StorageClass::StorageBuffer, struct_type);
                storage_types.U32x4.element =
                    TypePointer(spv::StorageClass::StorageBuffer, U32[4]);
            }
            batch_ssbo_u32x4 =
                AddGlobalVariable(storage_types.U32x4.array, spv::StorageClass::StorageBuffer);
            Decorate(batch_ssbo_u32x4, spv::Decoration::Binding, batch_binding);
            Decorate(batch_ssbo_u32x4, spv::Decoration::DescriptorSet, 0U);
            Decorate(batch_ssbo_u32x4, spv::Decoration::NonWritable);
            Name(batch_ssbo_u32x4, "batch_cbuf_u32x4");
            if (profile.supported_spirv >= 0x00010400) {
                interfaces.push_back(batch_ssbo_u32x4);
            }
        }
        if (!fs_has_batch_ssbo) {
            ++binding;
        }
        if (runtime_info.batch_vb_bda_mask != 0) {
            if (!Sirit::ValidId(U64)) {
                AddCapability(spv::Capability::Int64);
                U64 = Name(TypeInt(64, false), "u64");
            }
            AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
            AddExtension("SPV_KHR_physical_storage_buffer");
            SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);
            const Id f32_block{TypeStruct(F32[1])};
            Decorate(f32_block, spv::Decoration::Block);
            MemberDecorate(f32_block, 0, spv::Decoration::Offset, 0U);
            MemberDecorate(f32_block, 0, spv::Decoration::NonWritable);
            batch_psb_f32_block_ptr =
                TypePointer(spv::StorageClass::PhysicalStorageBuffer, f32_block);
            batch_psb_f32_elem_ptr =
                TypePointer(spv::StorageClass::PhysicalStorageBuffer, F32[1]);

            bool needs_u16 = false;
            bool needs_u32 = false;
            for (u32 i = 0; i < 16; ++i) {
                if ((runtime_info.batch_vb_bda_mask & (1u << i)) != 0) {
                    const u8 fk = runtime_info.batch_vb_attrs[i].fmt_kind;
                    if (fk == 5 || fk == 6) {
                        needs_u16 = true;
                    } else if (fk >= 7) {
                        needs_u32 = true;
                    }
                }
            }
            if (needs_u32) {
                const Id u32_block{TypeStruct(U32[1])};
                Decorate(u32_block, spv::Decoration::Block);
                MemberDecorate(u32_block, 0, spv::Decoration::Offset, 0U);
                MemberDecorate(u32_block, 0, spv::Decoration::NonWritable);
                batch_psb_u32_block_ptr =
                    TypePointer(spv::StorageClass::PhysicalStorageBuffer, u32_block);
                batch_psb_u32_elem_ptr =
                    TypePointer(spv::StorageClass::PhysicalStorageBuffer, U32[1]);
            }
            if (needs_u16) {
                if (!Sirit::ValidId(U16)) {
                    AddCapability(spv::Capability::Int16);
                    U16 = Name(TypeInt(16, false), "u16");
                }
                AddExtension("SPV_KHR_16bit_storage");
                AddCapability(spv::Capability::StorageBuffer16BitAccess);
                const Id u16_block{TypeStruct(U16)};
                Decorate(u16_block, spv::Decoration::Block);
                MemberDecorate(u16_block, 0, spv::Decoration::Offset, 0U);
                MemberDecorate(u16_block, 0, spv::Decoration::NonWritable);
                batch_psb_u16_block_ptr =
                    TypePointer(spv::StorageClass::PhysicalStorageBuffer, u16_block);
                batch_psb_u16_elem_ptr =
                    TypePointer(spv::StorageClass::PhysicalStorageBuffer, U16);
            }
        }
    }
    const bool needs_function{
        info.uses_global_increment || info.uses_global_decrement || info.uses_atomic_f32_add ||
        info.uses_atomic_f16x2_add || info.uses_atomic_f16x2_min || info.uses_atomic_f16x2_max ||
        info.uses_atomic_f32x2_add || info.uses_atomic_f32x2_min || info.uses_atomic_f32x2_max};
    if (needs_function) {
        AddCapability(spv::Capability::VariablePointersStorageBuffer);
    }
    if (info.uses_global_increment) {
        increment_cas_ssbo = CasLoop(*this, Operation::Increment, storage_types.U32.array,
                                     storage_types.U32.element, U32[1], spv::Scope::Device);
    }
    if (info.uses_global_decrement) {
        decrement_cas_ssbo = CasLoop(*this, Operation::Decrement, storage_types.U32.array,
                                     storage_types.U32.element, U32[1], spv::Scope::Device);
    }
    if (info.uses_atomic_f32_add && !native_f32_add) {
        f32_add_cas = CasLoop(*this, Operation::FPAdd, storage_types.U32.array,
                              storage_types.U32.element, F32[1], spv::Scope::Device);
        if (stage == Stage::Compute && !mesh_fallback && profile.supported_spirv >= 0x00010300 &&
            profile.SupportsSubgroupStage(stage)) {
            AddCapability(spv::Capability::GroupNonUniform);
            f32_add_cas = SubgroupCasLoop(*this, f32_add_cas, storage_types.U32.array);
        }
    }
    if (info.uses_atomic_f16x2_add) {
        f16x2_add_cas = CasLoop(*this, Operation::FPAdd, storage_types.U32.array,
                                storage_types.U32.element, F16[2], spv::Scope::Device);
    }
    if (info.uses_atomic_f16x2_min) {
        f16x2_min_cas = CasLoop(*this, Operation::FPMin, storage_types.U32.array,
                                storage_types.U32.element, F16[2], spv::Scope::Device);
    }
    if (info.uses_atomic_f16x2_max) {
        f16x2_max_cas = CasLoop(*this, Operation::FPMax, storage_types.U32.array,
                                storage_types.U32.element, F16[2], spv::Scope::Device);
    }
    if (info.uses_atomic_f32x2_add) {
        f32x2_add_cas = CasLoop(*this, Operation::FPAdd, storage_types.U32.array,
                                storage_types.U32.element, F32[2], spv::Scope::Device);
    }
    if (info.uses_atomic_f32x2_min) {
        f32x2_min_cas = CasLoop(*this, Operation::FPMin, storage_types.U32.array,
                                storage_types.U32.element, F32[2], spv::Scope::Device);
    }
    if (info.uses_atomic_f32x2_max) {
        f32x2_max_cas = CasLoop(*this, Operation::FPMax, storage_types.U32.array,
                                storage_types.U32.element, F32[2], spv::Scope::Device);
    }
}

void EmitContext::DefineTextureBuffers(const Info& info, u32& binding, u32& table_binding) {
    if (info.texture_buffer_descriptors.empty()) {
        return;
    }
    const bool split_set1{Shader::W82SplitTableSet1Enabled() && profile.unified_descriptor_binding};
    const spv::ImageFormat format{spv::ImageFormat::Unknown};
    image_buffer_type = TypeImage(F32[1], spv::Dim::Buffer, 0U, false, false, 1, format);

    const Id type{TypePointer(spv::StorageClass::UniformConstant, image_buffer_type)};
    texture_buffers.reserve(info.texture_buffer_descriptors.size());
    for (const TextureBufferDescriptor& desc : info.texture_buffer_descriptors) {
        const Id desc_type{DescType(*this, image_buffer_type, type, desc.count)};
        const Id id{AddGlobalVariable(desc_type, spv::StorageClass::UniformConstant)};
        if (split_set1 && desc.count > 1) {
            Decorate(id, spv::Decoration::Binding, table_binding++);
            Decorate(id, spv::Decoration::DescriptorSet, 1U);
        } else {
            Decorate(id, spv::Decoration::Binding, binding++);
            Decorate(id, spv::Decoration::DescriptorSet, 0U);
        }
        Name(id, NameOf(stage, desc, "texbuf"));
        texture_buffers.push_back({
            .id = id,
            .pointer_type = type,
            .count = desc.count,
        });
        if (profile.supported_spirv >= 0x00010400) {
            interfaces.push_back(id);
        }
    }
}

void EmitContext::DefineImageBuffers(const Info& info, u32& binding, u32& table_binding) {
    const bool split_set1{Shader::W82SplitTableSet1Enabled() && profile.unified_descriptor_binding};
    image_buffers.reserve(info.image_buffer_descriptors.size());
    for (const ImageBufferDescriptor& desc : info.image_buffer_descriptors) {
        const spv::ImageFormat format{GetImageFormat(desc.format)};
        const Id sampled_type{desc.is_integer ? U32[1] : F32[1]};
        const Id image_type{
            TypeImage(sampled_type, spv::Dim::Buffer, false, false, false, 2, format)};
        const Id pointer_type{TypePointer(spv::StorageClass::UniformConstant, image_type)};
        const Id desc_type{DescType(*this, image_type, pointer_type, desc.count)};
        const Id id{AddGlobalVariable(desc_type, spv::StorageClass::UniformConstant)};
        if (split_set1 && desc.count > 1) {
            Decorate(id, spv::Decoration::Binding, table_binding++);
            Decorate(id, spv::Decoration::DescriptorSet, 1U);
        } else {
            Decorate(id, spv::Decoration::Binding, binding++);
            Decorate(id, spv::Decoration::DescriptorSet, 0U);
        }
        if (!desc.is_written) {
            Decorate(id, spv::Decoration::NonWritable);
        }
        if (!desc.is_read) {
            Decorate(id, spv::Decoration::NonReadable);
        }
        Name(id, NameOf(stage, desc, "imgbuf"));
        image_buffers.push_back({
            .id = id,
            .image_type = image_type,
            .pointer_type = pointer_type,
            .count = desc.count,
            .is_integer = desc.is_integer,
        });
        if (profile.supported_spirv >= 0x00010400) {
            interfaces.push_back(id);
        }
    }
}

void EmitContext::DefineTextures(const Info& info, u32& binding, u32& table_binding, u32& scaling_index) {
    const bool split_set1{Shader::W82SplitTableSet1Enabled() && profile.unified_descriptor_binding};
    textures.reserve(info.texture_descriptors.size());
    for (const TextureDescriptor& desc : info.texture_descriptors) {
        const bool mat_table = (stage == Stage::Fragment && runtime_info.batch_mat_table_enabled &&
                                desc.count == 1);
        const u32 eff_count = mat_table ? 16u : desc.count;
        const Id image_type{ImageType(*this, desc)};
        const Id sampled_type{TypeSampledImage(image_type)};
        const Id pointer_type{TypePointer(spv::StorageClass::UniformConstant, sampled_type)};
        const Id desc_type{DescType(*this, sampled_type, pointer_type, eff_count)};
        const Id id{AddGlobalVariable(desc_type, spv::StorageClass::UniformConstant)};
        if (split_set1 && desc.count > 1) {
            Decorate(id, spv::Decoration::Binding, table_binding++);
            Decorate(id, spv::Decoration::DescriptorSet, 1U);
        } else {
            Decorate(id, spv::Decoration::Binding, binding++);
            Decorate(id, spv::Decoration::DescriptorSet, 0U);
        }
        Name(id, NameOf(stage, desc, "tex"));
        textures.push_back({
            .id = id,
            .sampled_type = sampled_type,
            .pointer_type = pointer_type,
            .image_type = image_type,
            .count = eff_count,
            .is_multisample = desc.is_multisample,
            .is_integer = desc.is_integer,
            .is_mat_table = mat_table,
        });
        if (profile.supported_spirv >= 0x00010400) {
            interfaces.push_back(id);
        }
        ++scaling_index;
    }
    if (info.uses_atomic_image_u32) {
        image_u32 = TypePointer(spv::StorageClass::Image, U32[1]);
    }
}

void EmitContext::DefineImages(const Info& info, u32& binding, u32& table_binding, u32& scaling_index) {
    const bool split_set1{Shader::W82SplitTableSet1Enabled() && profile.unified_descriptor_binding};
    images.reserve(info.image_descriptors.size());
    for (const ImageDescriptor& desc : info.image_descriptors) {
        const Id sampled_type{desc.is_integer ? U32[1] : F32[1]};
        const Id image_type{ImageType(*this, desc, sampled_type)};
        const Id pointer_type{TypePointer(spv::StorageClass::UniformConstant, image_type)};
        const Id desc_type{DescType(*this, image_type, pointer_type, desc.count)};
        const Id id{AddGlobalVariable(desc_type, spv::StorageClass::UniformConstant)};
        if (split_set1 && desc.count > 1) {
            Decorate(id, spv::Decoration::Binding, table_binding++);
            Decorate(id, spv::Decoration::DescriptorSet, 1U);
        } else {
            Decorate(id, spv::Decoration::Binding, binding++);
            Decorate(id, spv::Decoration::DescriptorSet, 0U);
        }
        if (!desc.is_written) {
            Decorate(id, spv::Decoration::NonWritable);
        }
        if (!desc.is_read) {
            Decorate(id, spv::Decoration::NonReadable);
        }
        Name(id, NameOf(stage, desc, "img"));
        images.push_back({
            .id = id,
            .image_type = image_type,
            .pointer_type = pointer_type,
            .count = desc.count,
            .is_integer = desc.is_integer,
        });
        if (profile.supported_spirv >= 0x00010400) {
            interfaces.push_back(id);
        }
        ++scaling_index;
    }
}

void EmitContext::DefineInputs(const IR::Program& program) {
    const Info& info{program.info};
    const VaryingState loads{info.loads.mask | info.passthrough.mask};
    const bool noperspective_as_smooth{
        stage == Stage::Fragment && runtime_info.scaled_noperspective_inputs &&
        std::ranges::any_of(info.interpolation,
                            [](Interpolation mode) {
                                return mode == Interpolation::NoPerspective;
                            })};

    if (info.uses_workgroup_id || cs_pack2_direct ||
        (runtime_info.mesh_fallback && (stage == Stage::Task || stage == Stage::Mesh))) {
        workgroup_id = DefineInput(*this, U32[3], false, spv::BuiltIn::WorkgroupId);
    }
    if (stage == Stage::Mesh && !runtime_info.mesh_fallback && profile.need_mesh_num_workgroups) {
        // (claysong, #1285, as Lichii #1203) RADV before Mesa 26.2.5 (!45092) miscounted the mesh grid-size registers and
        // emitted an invalid SET_SH_REG packet (reg_count == 0, RING_GFP_TIMEOUT on RDNA 3/4) when a native mesh shader
        // did not read gl_NumWorkGroups
        num_workgroups = DefineInput(*this, U32[3], false, spv::BuiltIn::NumWorkgroups);
    }
    if (info.uses_local_invocation_id || cs_pack2_direct) {
        local_invocation_id = DefineInput(*this, U32[3], false, spv::BuiltIn::LocalInvocationId);
    }
    if (uses_shfl_transpose_lds || uses_priv_shared_mem) {
        local_invocation_index =
            DefineInput(*this, U32[1], false, spv::BuiltIn::LocalInvocationIndex);
    }
    if (info.uses_invocation_id) {
        invocation_id = DefineInput(*this, U32[1], false, spv::BuiltIn::InvocationId);
    }
    if (info.uses_invocation_info &&
        (stage == Shader::Stage::TessellationControl || stage == Shader::Stage::TessellationEval)) {
        patch_vertices_in = DefineInput(*this, U32[1], false, spv::BuiltIn::PatchVertices);
    }
    if (info.uses_sample_id) {
        sample_id = DefineInput(*this, U32[1], false, spv::BuiltIn::SampleId);
        if (stage == Stage::Fragment) {
            Decorate(sample_id, spv::Decoration::Flat);
        }
    }
    if (info.uses_is_helper_invocation) {
        is_helper_invocation = DefineInput(*this, U1, false, spv::BuiltIn::HelperInvocation);
    }
    // (claysong: a stage on the shared warp reads none of the subgroup's inputs, and declares none; its check keeps them)
    const bool subgroup_free{warp_shared && !warp_shared_check};
    if (info.uses_subgroup_mask && profile.SupportsSubgroupStage(stage) && !subgroup_free) {
        subgroup_mask_eq = DefineInput(*this, U32[4], false, spv::BuiltIn::SubgroupEqMaskKHR);
        subgroup_mask_lt = DefineInput(*this, U32[4], false, spv::BuiltIn::SubgroupLtMaskKHR);
        subgroup_mask_le = DefineInput(*this, U32[4], false, spv::BuiltIn::SubgroupLeMaskKHR);
        subgroup_mask_gt = DefineInput(*this, U32[4], false, spv::BuiltIn::SubgroupGtMaskKHR);
        subgroup_mask_ge = DefineInput(*this, U32[4], false, spv::BuiltIn::SubgroupGeMaskKHR);
        if (stage == Stage::Fragment) {
            Decorate(subgroup_mask_eq, spv::Decoration::Flat);
            Decorate(subgroup_mask_lt, spv::Decoration::Flat);
            Decorate(subgroup_mask_le, spv::Decoration::Flat);
            Decorate(subgroup_mask_gt, spv::Decoration::Flat);
            Decorate(subgroup_mask_ge, spv::Decoration::Flat);
        }
    }
    const bool pack2_sg_needed{
        runtime_info.mesh_fallback && stage == Stage::Mesh &&
        profile.support_mesh_pack2 && profile.support_mesh_direct_out &&
        profile.warp_size_potentially_larger_than_guest &&
        profile.min_subgroup_size >= 64U && profile.max_subgroup_size >= 64U &&
        (Shader::W166MeshPack2SafeEnabled()
             ? (workgroup_size[0] == 32U && workgroup_size[1] == 1U && workgroup_size[2] == 1U)
             : (workgroup_size[0] > 0U && workgroup_size[0] <= 32U))};
    if ((info.uses_fswzadd || info.uses_subgroup_invocation_id || info.uses_subgroup_shuffles ||
         pack2_sg_needed ||
         (profile.warp_size_potentially_larger_than_guest &&
          (info.uses_subgroup_vote || info.uses_subgroup_mask))) &&
        profile.SupportsSubgroupStage(stage) && !subgroup_free) {
        AddCapability(spv::Capability::GroupNonUniform);
        subgroup_local_invocation_id =
            DefineInput(*this, U32[1], false, spv::BuiltIn::SubgroupLocalInvocationId);
        if (stage == Stage::Fragment) {
            Decorate(subgroup_local_invocation_id, spv::Decoration::Flat);
        }
    }
    if (info.uses_fswzadd) {
        const Id f32_one{Const(1.0f)};
        const Id f32_minus_one{Const(-1.0f)};
        const Id f32_zero{Const(0.0f)};
        fswzadd_lut_a = ConstantComposite(F32[4], f32_minus_one, f32_one, f32_minus_one, f32_zero);
        fswzadd_lut_b =
            ConstantComposite(F32[4], f32_minus_one, f32_minus_one, f32_one, f32_minus_one);
    }
    if (loads[IR::Attribute::PrimitiveId]) {
        primitive_id = DefineInput(*this, U32[1], false, spv::BuiltIn::PrimitiveId);
        if (stage == Stage::Fragment) {
            Decorate(primitive_id, spv::Decoration::Flat);
        }
    }
    if (loads[IR::Attribute::Layer]) {
        AddCapability(spv::Capability::Geometry);
        layer = DefineInput(*this, U32[1], false, spv::BuiltIn::Layer);
        Decorate(layer, spv::Decoration::Flat);
    }
    if (loads.AnyComponent(IR::Attribute::PositionX) ||
        info.passthrough.AnyComponent(IR::Attribute::PositionX) || noperspective_as_smooth) {
        const bool is_fragment{stage == Stage::Fragment};
        if (!is_fragment && profile.has_broken_spirv_position_input) {
            need_input_position_indirect = true;

            const Id input_position_struct = TypeStruct(F32[4]);
            input_position = DefineInput(*this, input_position_struct, true);

            MemberDecorate(input_position_struct, 0, spv::Decoration::BuiltIn,
                           static_cast<unsigned>(spv::BuiltIn::Position));
            Decorate(input_position_struct, spv::Decoration::Block);
        } else {
            const spv::BuiltIn built_in{is_fragment ? spv::BuiltIn::FragCoord
                                                    : spv::BuiltIn::Position};
            input_position = DefineInput(*this, F32[4], true, built_in);

            if (profile.support_geometry_shader_passthrough) {
                if (info.passthrough.AnyComponent(IR::Attribute::PositionX)) {
                    Decorate(input_position, spv::Decoration::PassthroughNV);
                }
            }
        }
    }
    if (loads[IR::Attribute::InstanceId]) {
        if (profile.support_vertex_instance_id) {
            instance_id = DefineInput(*this, U32[1], true, spv::BuiltIn::InstanceId);
            if (loads[IR::Attribute::BaseInstance]) {
                base_instance = DefineInput(*this, U32[1], true, spv::BuiltIn::BaseInstance);
            }
        } else {
            instance_index = DefineInput(*this, U32[1], true, spv::BuiltIn::InstanceIndex);
            base_instance = DefineInput(*this, U32[1], true, spv::BuiltIn::BaseInstance);
        }
    } else if (loads[IR::Attribute::BaseInstance]) {
        base_instance = DefineInput(*this, U32[1], true, spv::BuiltIn::BaseInstance);
    }
    if (stage == Stage::VertexB &&
        (runtime_info.batch_cbuf_index >= 0 || runtime_info.batch_cbuf2_index >= 0 ||
         runtime_info.batch_id_location >= 0 || runtime_info.batch_layer_slot != 0xFFu) &&
        !Sirit::ValidId(base_instance)) {
        base_instance = DefineInput(*this, U32[1], true, spv::BuiltIn::BaseInstance);
    }
    if (stage == Stage::Fragment && runtime_info.batch_id_location >= 0) {
        const Id ptr_type{TypePointer(spv::StorageClass::Input, U32[1])};
        batch_id_var = AddGlobalVariable(ptr_type, spv::StorageClass::Input);
        Decorate(batch_id_var, spv::Decoration::Location,
                 static_cast<u32>(runtime_info.batch_id_location));
        Decorate(batch_id_var, spv::Decoration::Flat);
        Name(batch_id_var, "in_batch_id");
        interfaces.push_back(batch_id_var);
    }
    if (stage == Stage::VertexB && runtime_info.batch_cbuf_index >= 0 &&
        runtime_info.batch_vb_bda_mask != 0 && !Sirit::ValidId(vertex_index)) {
        vertex_index = DefineInput(*this, U32[1], true, spv::BuiltIn::VertexIndex);
    }
    if (loads[IR::Attribute::VertexId]) {
        if (profile.support_vertex_instance_id) {
            vertex_id = DefineInput(*this, U32[1], true, spv::BuiltIn::VertexId);
            if (loads[IR::Attribute::BaseVertex]) {
                base_vertex = DefineInput(*this, U32[1], true, spv::BuiltIn::BaseVertex);
            }
        } else {
            vertex_index = DefineInput(*this, U32[1], true, spv::BuiltIn::VertexIndex);
            base_vertex = DefineInput(*this, U32[1], true, spv::BuiltIn::BaseVertex);
        }
    } else if (loads[IR::Attribute::BaseVertex]) {
        base_vertex = DefineInput(*this, U32[1], true, spv::BuiltIn::BaseVertex);
    }
    if (loads[IR::Attribute::DrawID]) {
        draw_index = DefineInput(*this, U32[1], true, spv::BuiltIn::DrawIndex);
    }
    if (loads[IR::Attribute::FrontFace]) {
        front_face = DefineInput(*this, U1, true, spv::BuiltIn::FrontFacing);
    }
    if (loads[IR::Attribute::PointSpriteS] || loads[IR::Attribute::PointSpriteT] ||
        (stage == Stage::Fragment && runtime_info.point_coord_generics.any())) {
        point_coord = DefineInput(*this, F32[2], true, spv::BuiltIn::PointCoord);
    }
    if (loads[IR::Attribute::TessellationEvaluationPointU] ||
        loads[IR::Attribute::TessellationEvaluationPointV]) {
        tess_coord = DefineInput(*this, F32[3], false, spv::BuiltIn::TessCoord);
    }
    if (stage == Stage::Fragment && runtime_info.pack_varyings) {
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            if (runtime_info.point_coord_generics.test(index)) {
                continue;
            }
            const AttributeType input_type{runtime_info.generic_input_types[index]};
            if (input_type == AttributeType::Disabled) {
                continue;
            }
            for (u32 elem = 0; elem < 4; ++elem) {
                const IR::Attribute attr{IR::Attribute::Generic0X + index * 4 + elem};
                if (!runtime_info.previous_stage_stores[attr] || !loads[attr]) {
                    continue;
                }
                const VaryingSlot& slot = runtime_info.packed_varyings[index * 4 + elem];
                if (slot.location >= 32) {
                    continue;
                }
                if (!Sirit::ValidId(packed_input_vars[slot.location].id)) {
                    const Id type{GetAttributeType(*this, input_type)};
                    const Id id{DefineInput(*this, type, true)};
                    Decorate(id, spv::Decoration::Location, static_cast<u32>(slot.location));
                    Name(id, fmt::format("in_p{}", slot.location));
                    packed_input_vars[slot.location] = GetAttributeInfo(*this, input_type, id);
                    const bool is_integer = input_type == AttributeType::SignedInt ||
                                            input_type == AttributeType::UnsignedInt;
                    if (runtime_info.per_primitive_generics.test(index)) {
                        AddExtension("SPV_EXT_mesh_shader");
                        AddCapability(spv::Capability::MeshShadingEXT);
                        Decorate(id, spv::Decoration::PerPrimitiveEXT);
                        if (is_integer) {
                            Decorate(id, spv::Decoration::Flat);
                        }
                    } else if (is_integer) {
                        Decorate(id, spv::Decoration::Flat);
                    } else {
                        switch (info.interpolation[index]) {
                        case Interpolation::Smooth:
                            break;
                        case Interpolation::NoPerspective:
                            if (!runtime_info.scaled_noperspective_inputs) {
                                Decorate(id, spv::Decoration::NoPerspective);
                            } else {
                                packed_noperspective_as_smooth.set(slot.location);
                            }
                            break;
                        case Interpolation::Flat:
                            Decorate(id, spv::Decoration::Flat);
                            break;
                        }
                    }
                }
            }
        }
    } else {
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            if (stage == Stage::VertexB && index < 16 &&
                (runtime_info.batch_vb_bda_mask & (1u << index)) != 0) {
                continue;
            }
            const AttributeType input_type{runtime_info.generic_input_types[index]};
            if (!runtime_info.previous_stage_stores.Generic(index)) {
                continue;
            }
            if (!loads.Generic(index)) {
                continue;
            }
            if (input_type == AttributeType::Disabled) {
                continue;
            }
            const Id type{GetAttributeType(*this, input_type)};
            const Id id{DefineInput(*this, type, true)};
            Decorate(id, spv::Decoration::Location, static_cast<u32>(index));
            Name(id, fmt::format("in_attr{}", index));
            input_generics[index] = GetAttributeInfo(*this, input_type, id);

            if (info.passthrough.Generic(index) && profile.support_geometry_shader_passthrough) {
                Decorate(id, spv::Decoration::PassthroughNV);
            }
            if (stage != Stage::Fragment) {
                continue;
            }
            const bool is_integer = input_type == AttributeType::SignedInt ||
                                    input_type == AttributeType::UnsignedInt;
            if (runtime_info.per_primitive_generics.test(index)) {
                // Written per primitive by a mesh program: constant over the primitive.
                AddExtension("SPV_EXT_mesh_shader");
                AddCapability(spv::Capability::MeshShadingEXT);
                Decorate(id, spv::Decoration::PerPrimitiveEXT);
                if (is_integer) {
                    Decorate(id, spv::Decoration::Flat);
                }
                continue;
            }
            if (is_integer) {
                Decorate(id, spv::Decoration::Flat);
            } else {
                switch (info.interpolation[index]) {
                case Interpolation::Smooth:
                    break;
                case Interpolation::NoPerspective:
                    // The previous stage may write it times Position.w (noperspective_outputs).
                    if (!runtime_info.scaled_noperspective_inputs) {
                        Decorate(id, spv::Decoration::NoPerspective);
                    } else {
                        noperspective_as_smooth_inputs[index] = true;
                    }
                    break;
                case Interpolation::Flat:
                    Decorate(id, spv::Decoration::Flat);
                    break;
                }
            }
        }
    }
    if (runtime_info.mesh_fallback_vertex) {
        vertex_index = DefineInput(*this, U32[1], true, spv::BuiltIn::VertexIndex);
    }
    if (stage == Stage::TessellationEval) {
        for (size_t index = 0; index < info.uses_patches.size(); ++index) {
            if (!info.uses_patches[index]) {
                continue;
            }
            const Id id{DefineInput(*this, F32[4], false)};
            Decorate(id, spv::Decoration::Patch);
            Decorate(id, spv::Decoration::Location, static_cast<u32>(index));
            patches[index] = id;
        }
    }
}

/// (claysong, mma_layout.h mesh_fallback_shared_warp) Whether this fallback stage's warp can live in workgroup memory, and if so
/// how many words it takes. It can when the workgroup is one warp (32 threads), no ballot, vote or shuffle is in a loop (a
/// site's words serve one pass), nothing leaves the program inside an if (a lane that entered a region reaches its sites), and
/// nothing depends on the lanes running in one thread in program order: no quad or matrix operation, no subgroup barrier, no
/// read of the stage buffer's outputs. The ifs with a site inside become regions (emit_spirv_warp.cpp). Nothing is emitted
/// here: it runs before the stage's inputs are declared (DefineInputs), which depend on the answer.
void EmitContext::PlanSharedWarp(const IR::Program& program) {
    // (one warp a workgroup: the lane is the invocation's x, so a workgroup of more than one row would be two warps on one set of words)
    if (!runtime_info.mesh_fallback || (stage != Stage::Task && stage != Stage::Mesh) || !mesh_fallback_shared_warp ||
        program.workgroup_size[0] != 32 || program.workgroup_size[1] != 1 || program.workgroup_size[2] != 1) {
        return;
    }
    std::vector<const IR::Block*> open;
    std::unordered_set<const IR::Block*> regions;
    u32 loops{};
    u32 words{};
    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::Block:
            for (const IR::Inst& inst : std::as_const(*node.data.block).Instructions()) {
                u32 site{};
                switch (inst.GetOpcode()) {
                case IR::Opcode::SubgroupBallot:
                case IR::Opcode::VoteAll:
                case IR::Opcode::VoteAny:
                case IR::Opcode::VoteEqual:
                    site = WARP_BALLOT_WORDS;
                    break;
                case IR::Opcode::ShuffleIndex: {
                    const IR::Value lane{inst.Arg(1).Resolve()};
                    const IR::Value segment{inst.Arg(3).Resolve()};
                    site = lane.IsImmediate() && segment.IsImmediate() && segment.U32() == 0 ? WARP_BROADCAST_WORDS
                                                                                             : WARP_SHUFFLE_WORDS;
                    break;
                }
                case IR::Opcode::ShuffleUp:
                case IR::Opcode::ShuffleDown:
                case IR::Opcode::ShuffleButterfly:
                    site = WARP_SHUFFLE_WORDS;
                    break;
                case IR::Opcode::QuadBroadcast:
                case IR::Opcode::QuadSwap:
                case IR::Opcode::FSwizzleAdd:
                case IR::Opcode::MatrixMulAddF16:
                case IR::Opcode::SubgroupBarrier:
                case IR::Opcode::SubgroupReduce:
                case IR::Opcode::IsbeReadOutput:
                    return;
                default:
                    break;
                }
                if (!site) {
                    continue;
                }
                if (loops) {
                    return;
                }
                words += site;
                regions.insert(open.begin(), open.end());
            }
            break;
        case IR::AbstractSyntaxNode::Type::If:
            open.push_back(node.data.if_node.body);
            break;
        case IR::AbstractSyntaxNode::Type::EndIf:
            if (open.empty()) {
                return;
            }
            open.pop_back();
            break;
        case IR::AbstractSyntaxNode::Type::Loop:
            ++loops;
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            if (!loops) {
                return;
            }
            --loops;
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            break;
        case IR::AbstractSyntaxNode::Type::Return:
        case IR::AbstractSyntaxNode::Type::Unreachable:
            if (!open.empty() || loops) {
                return;
            }
            break;
        }
    }
    if (!open.empty() || loops) {
        return;
    }
    warp_shared = true;
    warp_shared_check = mesh_fallback_shared_warp_check;
    warp_region_ifs = std::move(regions);
    warp_word_count = (std::max)(words + WARP_REGION_WORDS * static_cast<u32>(warp_region_ifs.size()), 1U);
}

void EmitContext::PlanShuffleTransposeLds(const IR::Program& program) {
    const bool w73_on{Shader::W73W64ShflLdsEnabled()};
    const bool w82_dom_on{Shader::W82DomShflLdsEnabled()};
    const bool w86_dyn_on{Shader::W86WarpShflNoLoopEnabled() &&
                          profile.warp_size_potentially_larger_than_guest};
    if ((!w73_on && !w82_dom_on && !w86_dyn_on) || stage != Stage::Compute || warp_shared ||
        program.info.uses_cooperative_matrix || !profile.SupportsSubgroupStage(Stage::Compute) ||
        profile.has_broken_spirv_subgroup_shuffle) {
        return;
    }
    const u32 wg_threads{(cs_pack2_direct ? workgroup_size[0] * 2U : workgroup_size[0]) *
                         workgroup_size[1] * workgroup_size[2]};
    if (wg_threads == 0U || (wg_threads % 32U) != 0U || wg_threads > 256U) {
        return;
    }
    const u32 shared_aligned{
        program.shared_memory_size > 0U ? Common::AlignUp(program.shared_memory_size, 16U) : 0U};
    if (shared_aligned + wg_threads * 16U > 24576U) {
        return;
    }
    if (w73_on) {
        for (const IR::Block* const block : program.blocks) {
        std::unordered_map<const IR::Inst*, u32> def_pos;
        struct ShflSite {
            const IR::Inst* inst{};
            const IR::Inst* val{};
            u32 pos{};
        };
        std::vector<u32> barriers;
        std::vector<ShflSite> shfls;
        u32 pos{0};
        for (const IR::Inst& inst : block->Instructions()) {
            const u32 cur_pos{pos++};
            def_pos.emplace(&inst, cur_pos);
            switch (inst.GetOpcode()) {
            case IR::Opcode::Barrier:
            case IR::Opcode::WorkgroupMemoryBarrier:
            case IR::Opcode::SubgroupBarrier:
            case IR::Opcode::DeviceMemoryBarrier:
                barriers.push_back(cur_pos);
                break;
            case IR::Opcode::ShuffleIndex: {
                const IR::Value clamp_val{inst.Arg(2).Resolve()};
                const IR::Value seg_val{inst.Arg(3).Resolve()};
                const IR::Value lane_val{inst.Arg(1).Resolve()};
                const IR::Value src_val{inst.Arg(0).Resolve()};
                if (!clamp_val.IsImmediate() || clamp_val.U32() != 31U || !seg_val.IsImmediate() ||
                    seg_val.U32() != 0U || !lane_val.IsImmediate() || src_val.IsImmediate()) {
                    break;
                }
                const IR::Inst* const val_inst{src_val.TryInstRecursive()};
                if (!val_inst || val_inst->Type() != IR::Type::U32) {
                    break;
                }
                shfls.push_back({&inst, val_inst, cur_pos});
                break;
            }
            default:
                break;
            }
        }
        if (shfls.size() < 48U) {
            continue;
        }
        barriers.push_back(UINT32_MAX);
        size_t s_idx{0};
        u32 seg_start{0};
        for (const u32 seg_end : barriers) {
            struct Cand {
                const IR::Inst* val{};
                int def_p{-1};
                u32 first_use{};
                u32 last_use{};
                std::vector<const IR::Inst*> uses;
            };
            std::unordered_map<const IR::Inst*, size_t> by_val;
            std::vector<Cand> cands;
            while (s_idx < shfls.size() && shfls[s_idx].pos < seg_end) {
                const auto& site{shfls[s_idx++]};
                if (site.pos < seg_start) {
                    continue;
                }
                auto [it, inserted] = by_val.emplace(site.val, cands.size());
                if (inserted) {
                    const auto dit{def_pos.find(site.val)};
                    const int dp{dit != def_pos.end() ? static_cast<int>(dit->second) : -1};
                    cands.push_back({site.val, dp, site.pos, site.pos, {}});
                }
                Cand& c{cands[it->second]};
                c.last_use = site.pos;
                c.uses.push_back(site.inst);
            }
            std::erase_if(cands, [](const Cand& c) { return c.uses.size() < 16U; });
            // Keep only candidates defined strictly before this segment or earlier in this BB.
            std::sort(cands.begin(), cands.end(), [](const Cand& a, const Cand& b) {
                if (a.first_use != b.first_use) {
                    return a.first_use < b.first_use;
                }
                return a.uses.size() > b.uses.size();
            });
            std::vector<bool> used(cands.size(), false);
            int last_group_end{-1};
            for (size_t i = 0; i < cands.size(); ++i) {
                if (used[i] || static_cast<int>(cands[i].first_use) <= last_group_end) {
                    continue;
                }
                // Check val_inst isn't defined before seg_start if barrier separated it? No, SSA across
                // barrier inside same BB still dominates post-barrier uses cleanly.
                std::vector<size_t> grp{i};
                int max_def{cands[i].def_p};
                u32 min_first{cands[i].first_use};
                u32 max_last{cands[i].last_use};
                const IR::Inst* trigger{cands[i].uses.front()};
                for (size_t j = i + 1; j < cands.size() && grp.size() < 4U; ++j) {
                    if (used[j] || static_cast<int>(cands[j].first_use) <= last_group_end) {
                        continue;
                    }
                    const int next_max_def{(std::max)(max_def, cands[j].def_p)};
                    const u32 next_min_first{(std::min)(min_first, cands[j].first_use)};
                    if (next_max_def >= static_cast<int>(next_min_first)) {
                        continue;
                    }
                    max_def = next_max_def;
                    min_first = next_min_first;
                    if (cands[j].first_use < cands[i].first_use) {
                        trigger = cands[j].uses.front();
                    }
                    max_last = (std::max)(max_last, cands[j].last_use);
                    grp.push_back(j);
                }
                if (grp.size() < 3U) {
                    continue;
                }
                const u32 gid{static_cast<u32>(shfl_transpose_groups.size())};
                ShflTransposeGroup g{};
                g.trigger_shfl = trigger;
                g.num_srcs = static_cast<u8>(grp.size());
                for (u8 comp = 0; comp < g.num_srcs; ++comp) {
                    const Cand& c{cands[grp[comp]]};
                    used[grp[comp]] = true;
                    g.src_insts[comp] = c.val;
                    for (const IR::Inst* const u : c.uses) {
                        shfl_transpose_map.emplace(u, ShflTransposeRef{gid, comp});
                    }
                }
                shfl_transpose_groups.push_back(g);
                last_group_end = static_cast<int>(max_last);
            }
            seg_start = seg_end + 1U;
        }
        }
    }
    if (w82_dom_on && shfl_transpose_groups.empty() && !program.blocks.empty() &&
        program.blocks.size() <= 1024U) {
        // IR3-W82-2: Dominator-scope multi-BB ShuffleIndex LDS transpose
        const size_t n_blocks{program.blocks.size()};
        std::unordered_map<const IR::Block*, u32> blk_rpo;
        blk_rpo.reserve(n_blocks);
        for (size_t i = 0; i < n_blocks; ++i) {
            blk_rpo.emplace(program.blocks[i], static_cast<u32>(i));
        }
        // Compute Cooper-Harvey-Kennedy iterative dominators on RPO blocks.
        std::vector<s32> idom(n_blocks, -1);
        idom[0] = 0;
        const auto intersect = [&](s32 b1, s32 b2) -> s32 {
            while (b1 != b2) {
                while (b1 > b2) {
                    b1 = idom[static_cast<size_t>(b1)];
                }
                while (b2 > b1) {
                    b2 = idom[static_cast<size_t>(b2)];
                }
            }
            return b1;
        };
        bool changed{true};
        while (changed) {
            changed = false;
            for (size_t b = 1; b < n_blocks; ++b) {
                s32 new_idom{-1};
                for (const IR::Block* const pred : program.blocks[b]->ImmPredecessors()) {
                    const auto pit = blk_rpo.find(pred);
                    if (pit == blk_rpo.end()) {
                        continue;
                    }
                    const s32 p{static_cast<s32>(pit->second)};
                    if (idom[static_cast<size_t>(p)] == -1) {
                        continue;
                    }
                    new_idom = (new_idom == -1) ? p : intersect(p, new_idom);
                }
                if (new_idom != -1 && idom[b] != new_idom) {
                    idom[b] = new_idom;
                    changed = true;
                }
            }
        }
        const auto dominates = [&](u32 a, u32 b) -> bool {
            s32 cur{static_cast<s32>(b)};
            const s32 target{static_cast<s32>(a)};
            while (cur > target && cur >= 0) {
                cur = idom[static_cast<size_t>(cur)];
            }
            return cur == target;
        };
        // Track loop depth and loop_id per block via syntax_list.
        std::vector<u32> loop_depth(n_blocks, 0U);
        std::vector<u32> loop_id(n_blocks, 0U);
        {
            std::vector<u32> loop_stack;
            u32 next_loop_id{1U};
            for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
                switch (node.type) {
                case IR::AbstractSyntaxNode::Type::Block:
                    if (const auto it = blk_rpo.find(node.data.block); it != blk_rpo.end()) {
                        loop_depth[it->second] = static_cast<u32>(loop_stack.size());
                        loop_id[it->second] = loop_stack.empty() ? 0U : loop_stack.back();
                    }
                    break;
                case IR::AbstractSyntaxNode::Type::Loop:
                    loop_stack.push_back(next_loop_id++);
                    break;
                case IR::AbstractSyntaxNode::Type::Repeat:
                    if (!loop_stack.empty()) {
                        loop_stack.pop_back();
                    }
                    break;
                default:
                    break;
                }
            }
        }
        std::unordered_map<const IR::Inst*, std::pair<u32, u32>> def_loc;
        std::vector<bool> block_has_barrier(n_blocks, false);
        std::vector<u32> block_last_barrier_pos(n_blocks, 0U);
        std::vector<u32> block_first_barrier_pos(n_blocks, UINT32_MAX);
        struct DomShflUse {
            const IR::Inst* inst{};
            u32 rpo{};
            u32 pos{};
        };
        std::unordered_map<const IR::Inst*, std::vector<DomShflUse>> uses_by_val;
        for (u32 b = 0; b < static_cast<u32>(n_blocks); ++b) {
            u32 pos{0U};
            for (const IR::Inst& inst : program.blocks[b]->Instructions()) {
                const u32 cur_pos{pos++};
                def_loc.emplace(&inst, std::pair{b, cur_pos});
                switch (inst.GetOpcode()) {
                case IR::Opcode::Barrier:
                case IR::Opcode::WorkgroupMemoryBarrier:
                case IR::Opcode::DeviceMemoryBarrier:
                    block_has_barrier[b] = true;
                    block_first_barrier_pos[b] = (std::min)(block_first_barrier_pos[b], cur_pos);
                    block_last_barrier_pos[b] = (std::max)(block_last_barrier_pos[b], cur_pos);
                    break;
                case IR::Opcode::ShuffleIndex: {
                    const IR::Value clamp_val{inst.Arg(2).Resolve()};
                    const IR::Value seg_val{inst.Arg(3).Resolve()};
                    const IR::Value lane_val{inst.Arg(1).Resolve()};
                    const IR::Value src_val{inst.Arg(0).Resolve()};
                    if (!clamp_val.IsImmediate() || clamp_val.U32() != 31U ||
                        !seg_val.IsImmediate() || seg_val.U32() != 0U ||
                        !lane_val.IsImmediate() || src_val.IsImmediate()) {
                        break;
                    }
                    const IR::Inst* const val_inst{src_val.TryInstRecursive()};
                    if (!val_inst || val_inst->Type() != IR::Type::U32) {
                        break;
                    }
                    uses_by_val[val_inst].push_back({&inst, b, cur_pos});
                    break;
                }
                default:
                    break;
                }
            }
        }
        struct DomCand {
            const IR::Inst* val{};
            u32 def_rpo{};
            u32 def_pos{};
            u32 max_rpo_use{};
            u32 max_pos_in_max_rpo{};
            std::vector<const IR::Inst*> uses;
        };
        std::vector<DomCand> cands;
        for (auto& [val_inst, ulist] : uses_by_val) {
            if (ulist.size() < 16U) {
                continue;
            }
            const auto dit = def_loc.find(val_inst);
            if (dit == def_loc.end()) {
                continue;
            }
            const u32 def_rpo{dit->second.first};
            const u32 def_pos{dit->second.second};
            if (idom[def_rpo] == -1) {
                continue;
            }
            u32 max_rpo{def_rpo};
            u32 max_pos_at_max{def_pos};
            bool ok{true};
            for (const DomShflUse& u : ulist) {
                if (idom[u.rpo] == -1 || !dominates(def_rpo, u.rpo)) {
                    ok = false;
                    break;
                }
                if (u.rpo == def_rpo && u.pos <= def_pos) {
                    ok = false;
                    break;
                }
                if (loop_depth[def_rpo] > 0U && loop_id[u.rpo] != loop_id[def_rpo]) {
                    ok = false;
                    break;
                }
                if (loop_depth[def_rpo] == 0U && loop_depth[u.rpo] > 0U) {
                    ok = false;
                    break;
                }
                if (u.rpo > max_rpo) {
                    max_rpo = u.rpo;
                    max_pos_at_max = u.pos;
                } else if (u.rpo == max_rpo && u.pos > max_pos_at_max) {
                    max_pos_at_max = u.pos;
                }
            }
            if (!ok) {
                continue;
            }
            // Verify zero barriers between def and max_rpo_use.
            if (block_has_barrier[def_rpo]) {
                if (max_rpo > def_rpo && block_last_barrier_pos[def_rpo] > def_pos) {
                    continue;
                }
                if (max_rpo == def_rpo && block_first_barrier_pos[def_rpo] > def_pos &&
                    block_first_barrier_pos[def_rpo] < max_pos_at_max) {
                    continue;
                }
            }
            for (u32 b = def_rpo + 1U; b <= max_rpo; ++b) {
                if (block_has_barrier[b]) {
                    if (b < max_rpo || block_first_barrier_pos[b] < max_pos_at_max) {
                        ok = false;
                        break;
                    }
                }
            }
            if (!ok) {
                continue;
            }
            DomCand c{};
            c.val = val_inst;
            c.def_rpo = def_rpo;
            c.def_pos = def_pos;
            c.max_rpo_use = max_rpo;
            c.max_pos_in_max_rpo = max_pos_at_max;
            c.uses.reserve(ulist.size());
            for (const DomShflUse& u : ulist) {
                c.uses.push_back(u.inst);
            }
            cands.push_back(std::move(c));
        }
        std::sort(cands.begin(), cands.end(), [](const DomCand& a, const DomCand& b) {
            if (a.def_rpo != b.def_rpo) {
                return a.def_rpo < b.def_rpo;
            }
            if (a.def_pos != b.def_pos) {
                return a.def_pos < b.def_pos;
            }
            return a.uses.size() > b.uses.size();
        });
        // Group candidates sharing def_rpo (up to 4 per u32x4), non-overlapping RPO ranges.
        s32 prev_max_rpo{-1};
        u32 prev_max_pos{0U};
        size_t i{0U};
        while (i < cands.size()) {
            const u32 rpo{cands[i].def_rpo};
            size_t j{i};
            while (j < cands.size() && cands[j].def_rpo == rpo) {
                ++j;
            }
            // Pack candidates in [i, j) into groups of up to 4.
            for (size_t k = i; k < j;) {
                const size_t chunk_end{(std::min)(k + 4U, j)};
                size_t total_uses{0U};
                u32 grp_max_rpo{0U};
                u32 grp_max_pos{0U};
                u32 grp_max_def_pos{0U};
                const IR::Inst* last_src{nullptr};
                for (size_t m = k; m < chunk_end; ++m) {
                    total_uses += cands[m].uses.size();
                    if (cands[m].max_rpo_use > grp_max_rpo) {
                        grp_max_rpo = cands[m].max_rpo_use;
                        grp_max_pos = cands[m].max_pos_in_max_rpo;
                    } else if (cands[m].max_rpo_use == grp_max_rpo) {
                        grp_max_pos = (std::max)(grp_max_pos, cands[m].max_pos_in_max_rpo);
                    }
                    if (cands[m].def_pos >= grp_max_def_pos) {
                        grp_max_def_pos = cands[m].def_pos;
                        last_src = cands[m].val;
                    }
                }
                const size_t grp_sz{chunk_end - k};
                const bool overlap{static_cast<s32>(rpo) < prev_max_rpo ||
                                   (static_cast<s32>(rpo) == prev_max_rpo &&
                                    grp_max_def_pos <= prev_max_pos)};
                if (!overlap && last_src && (grp_sz >= 3U || total_uses >= 24U)) {
                    const u32 gid{static_cast<u32>(shfl_transpose_groups.size())};
                    ShflTransposeGroup g{};
                    g.store_after_inst = last_src;
                    g.num_srcs = static_cast<u8>(grp_sz);
                    g.is_dom_group = true;
                    for (u8 comp = 0; comp < g.num_srcs; ++comp) {
                        const DomCand& c{cands[k + comp]};
                        g.src_insts[comp] = c.val;
                        for (const IR::Inst* const u : c.uses) {
                            shfl_transpose_map.emplace(u, ShflTransposeRef{gid, comp});
                        }
                    }
                    shfl_transpose_groups.push_back(g);
                    shfl_transpose_store_after[last_src].push_back(gid);
                    prev_max_rpo = static_cast<s32>(grp_max_rpo);
                    prev_max_pos = grp_max_pos;
                    uses_dom_shfl_transpose_lds = true;
                }
                k = chunk_end;
            }
            i = j;
        }
    }
    if (w86_dyn_on && !uses_dom_shfl_transpose_lds) {
        // Wave 86 B7 Tier 3: Pack dynamic-lane ShuffleIndex(val, dyn_lane, 31, 0) into uvec4 Workgroup LDS
        // groups (1..4 unique vals per group) to eliminate sg=64 brcst.active waterfall loops.
        const bool check_1d_quad{(workgroup_size[0] % 4U) == 0U && profile.has_quad_broadcast};
        const bool check_xor_shfl{!profile.has_broken_spirv_subgroup_shuffle};
        for (const IR::Block* const block : program.blocks) {
            bool block_has_imm_group{false};
            std::unordered_map<const IR::Inst*, u32> def_pos;
            struct DynSite {
                const IR::Inst* inst{};
                const IR::Inst* val{};
                const IR::Inst* lane_inst{};
                u32 pos{};
            };
            std::vector<u32> barriers;
            std::vector<DynSite> sites;
            u32 pos{0U};
            for (const IR::Inst& inst : block->Instructions()) {
                const u32 cur_pos{pos++};
                def_pos.emplace(&inst, cur_pos);
                if (shfl_transpose_map.contains(&inst)) {
                    block_has_imm_group = true;
                    break;
                }
                switch (inst.GetOpcode()) {
                case IR::Opcode::Barrier:
                case IR::Opcode::WorkgroupMemoryBarrier:
                case IR::Opcode::SubgroupBarrier:
                case IR::Opcode::DeviceMemoryBarrier:
                    barriers.push_back(cur_pos);
                    break;
                case IR::Opcode::ShuffleIndex: {
                    const IR::Value clamp_val{inst.Arg(2).Resolve()};
                    const IR::Value seg_val{inst.Arg(3).Resolve()};
                    const IR::Value lane_val{inst.Arg(1).Resolve()};
                    const IR::Value src_val{inst.Arg(0).Resolve()};
                    if (!clamp_val.IsImmediate() || clamp_val.U32() != 31U ||
                        !seg_val.IsImmediate() || seg_val.U32() != 0U || lane_val.IsImmediate() ||
                        src_val.IsImmediate()) {
                        break;
                    }
                    if (IsFirstActiveLaneIdiomForSpirv(lane_val)) {
                        break;
                    }
                    if (check_xor_shfl && IsSubgroupXorShuffleLaneForSpirv(lane_val)) {
                        break;
                    }
                    if (check_1d_quad && IsCompute1DQuadShuffleLaneForSpirv(lane_val)) {
                        break;
                    }
                    const bool w93_cs_unif = Shader::W90CsUnifWakeEnabled() ||
                                             Shader::W92CsUboSafeEnabled() ||
                                             Shader::W93CsPack2Fp16Enabled();
                    if ((Shader::W88CsUniformShflEnabled() || w93_cs_unif) &&
                        stage == Stage::Compute &&
                        !warp_shared && profile.SupportsSubgroupStage(stage) &&
                        !profile.has_broken_spirv_fragment_shuffle) {
                        const u32 wg_t{
                            (cs_pack2_direct ? workgroup_size[0] * 2U : workgroup_size[0]) *
                            workgroup_size[1] * workgroup_size[2]};
                        const bool w90_unif = Shader::W90CsUnifWakeEnabled();
                        const bool wg_64_ok =
                            w90_unif ? (wg_t >= 64U && (wg_t % 64U) == 0U) : (wg_t == 64U);
                        const bool sg_64_ok =
                            profile.warp_size_potentially_larger_than_guest &&
                            profile.min_subgroup_size >= 64U &&
                            (w93_cs_unif ? (profile.max_subgroup_size >= 64U)
                                         : (profile.max_subgroup_size == 64U));
                        const bool shfl_reg_ok{
                            (wg_t > 0U && wg_t <= 32U) || (wg_64_ok && sg_64_ok)};
                        if (shfl_reg_ok && IsSubgroupUniformValueForSpirv(this, lane_val, 12, true)) {
                            break;
                        }
                    }
                    const IR::Inst* const val_inst{src_val.TryInstRecursive()};
                    if (!val_inst || val_inst->Type() != IR::Type::U32) {
                        break;
                    }
                    sites.push_back({&inst, val_inst, lane_val.TryInstRecursive(), cur_pos});
                    break;
                }
                default:
                    break;
                }
            }
            if (block_has_imm_group || sites.empty()) {
                continue;
            }
            barriers.push_back(UINT32_MAX);
            size_t s_idx{0U};
            u32 seg_start{0U};
            for (const u32 seg_end : barriers) {
                struct DynCand {
                    const IR::Inst* val{};
                    const IR::Inst* first_lane{};
                    int def_p{-1};
                    u32 first_use{};
                    u32 last_use{};
                    std::vector<const IR::Inst*> uses;
                };
                std::unordered_map<const IR::Inst*, size_t> by_val;
                std::vector<DynCand> cands;
                while (s_idx < sites.size() && sites[s_idx].pos < seg_end) {
                    const auto& site{sites[s_idx++]};
                    if (site.pos < seg_start) {
                        continue;
                    }
                    auto [it, inserted] = by_val.emplace(site.val, cands.size());
                    if (inserted) {
                        const auto dit{def_pos.find(site.val)};
                        const int dp{dit != def_pos.end() ? static_cast<int>(dit->second) : -1};
                        cands.push_back({site.val, site.lane_inst, dp, site.pos, site.pos, {}});
                    }
                    DynCand& c{cands[it->second]};
                    c.last_use = site.pos;
                    c.uses.push_back(site.inst);
                }
                std::sort(cands.begin(), cands.end(), [](const DynCand& a, const DynCand& b) {
                    return a.first_use < b.first_use;
                });
                std::vector<bool> used(cands.size(), false);
                int last_group_end{-1};
                for (size_t i = 0; i < cands.size(); ++i) {
                    if (used[i] || static_cast<int>(cands[i].first_use) <= last_group_end) {
                        continue;
                    }
                    std::vector<size_t> grp{i};
                    int max_def{cands[i].def_p};
                    u32 min_first{cands[i].first_use};
                    u32 max_last{cands[i].last_use};
                    const IR::Inst* trigger{cands[i].uses.front()};
                    // First pass: prefer candidates sharing the same dynamic lane index.
                    for (int pass = 0; pass < 2 && grp.size() < 4U; ++pass) {
                        for (size_t j = i + 1; j < cands.size() && grp.size() < 4U; ++j) {
                            if (used[j] || static_cast<int>(cands[j].first_use) <= last_group_end) {
                                continue;
                            }
                            if (std::find(grp.begin(), grp.end(), j) != grp.end()) {
                                continue;
                            }
                            if (pass == 0 && (!cands[i].first_lane ||
                                              cands[j].first_lane != cands[i].first_lane)) {
                                continue;
                            }
                            const int next_max_def{(std::max)(max_def, cands[j].def_p)};
                            const u32 next_min_first{(std::min)(min_first, cands[j].first_use)};
                            if (next_max_def >= static_cast<int>(next_min_first)) {
                                continue;
                            }
                            max_def = next_max_def;
                            min_first = next_min_first;
                            if (cands[j].first_use < cands[i].first_use) {
                                trigger = cands[j].uses.front();
                            }
                            max_last = (std::max)(max_last, cands[j].last_use);
                            grp.push_back(j);
                        }
                    }
                    const u32 gid{static_cast<u32>(shfl_transpose_groups.size())};
                    ShflTransposeGroup g{};
                    g.trigger_shfl = trigger;
                    g.num_srcs = static_cast<u8>(grp.size());
                    for (u8 comp = 0; comp < g.num_srcs; ++comp) {
                        const DynCand& c{cands[grp[comp]]};
                        used[grp[comp]] = true;
                        g.src_insts[comp] = c.val;
                        for (const IR::Inst* const u : c.uses) {
                            shfl_transpose_map.emplace(u, ShflTransposeRef{gid, comp});
                        }
                    }
                    shfl_transpose_groups.push_back(g);
                    last_group_end = static_cast<int>(max_last);
                }
                seg_start = seg_end + 1U;
            }
        }
    }
    uses_shfl_transpose_lds = !shfl_transpose_groups.empty();
}

void EmitContext::PlanActiveQuadClusteredReduce(const IR::Program& program) {
    const auto has_live_pseudo = [](const IR::Inst* inst) -> bool {
        return inst->HasLiveAssociatedPseudoOperation();
    };
    const auto map_reduce_op = [](IR::Opcode op) -> std::optional<spv::Op> {
        switch (op) {
        case IR::Opcode::UMax32:
            return spv::Op::OpGroupNonUniformUMax;
        case IR::Opcode::UMin32:
            return spv::Op::OpGroupNonUniformUMin;
        case IR::Opcode::SMax32:
            return spv::Op::OpGroupNonUniformSMax;
        case IR::Opcode::SMin32:
            return spv::Op::OpGroupNonUniformSMin;
        case IR::Opcode::BitwiseOr32:
            return spv::Op::OpGroupNonUniformBitwiseOr;
        case IR::Opcode::BitwiseAnd32:
            return spv::Op::OpGroupNonUniformBitwiseAnd;
        default:
            return std::nullopt;
        }
    };
    const auto is_ballot_true = [](const IR::Value& v) -> const IR::Inst* {
        const IR::Value r{v.Resolve()};
        const IR::Inst* const inst{r.IsImmediate() ? nullptr : r.InstRecursive()};
        if (!inst || inst->GetOpcode() != IR::Opcode::SubgroupBallot) {
            return nullptr;
        }
        const IR::Value pred{inst->Arg(0).Resolve()};
        return (pred.IsImmediate() && pred.U1()) ? inst : nullptr;
    };
    enum class TidKind : u8 { None, LaneId, LocalIdX };
    const auto match_tid = [&](const IR::Value& v) -> TidKind {
        IR::Value r{v.Resolve()};
        const IR::Inst* inst{r.IsImmediate() ? nullptr : r.InstRecursive()};
        while (inst && (inst->GetOpcode() == IR::Opcode::BitCastU32F32 ||
                        inst->GetOpcode() == IR::Opcode::BitCastF32U32)) {
            r = inst->Arg(0).Resolve();
            inst = r.IsImmediate() ? nullptr : r.InstRecursive();
        }
        if (!inst) {
            return TidKind::None;
        }
        if (inst->GetOpcode() == IR::Opcode::LaneId) {
            return TidKind::LaneId;
        }
        if (stage == Stage::Compute && inst->GetOpcode() == IR::Opcode::CompositeExtractU32x3) {
            const IR::Value idx{inst->Arg(1).Resolve()};
            const IR::Value vec{inst->Arg(0).Resolve()};
            const IR::Inst* const vec_inst{vec.IsImmediate() ? nullptr : vec.InstRecursive()};
            if (idx.IsImmediate() && idx.U32() == 0U && vec_inst &&
                vec_inst->GetOpcode() == IR::Opcode::LocalInvocationId) {
                const bool aligned_wg{workgroup_size[0] > 0U &&
                                      ((workgroup_size[0] % 32U) == 0U ||
                                       (workgroup_size[1] == 1U && workgroup_size[2] == 1U))};
                return aligned_wg ? TidKind::LocalIdX : TidKind::None;
            }
        }
        return TidKind::None;
    };
    const auto match_quad_shift = [&](const IR::Value& v, TidKind& out_tid) -> bool {
        const IR::Value r{v.Resolve()};
        const IR::Inst* const inst{r.IsImmediate() ? nullptr : r.InstRecursive()};
        if (!inst || inst->GetOpcode() != IR::Opcode::BitwiseAnd32) {
            return false;
        }
        const auto check = [&](const IR::Value& tid_arg, const IR::Value& mask_arg) -> bool {
            const IR::Value mr{mask_arg.Resolve()};
            if (!mr.IsImmediate()) {
                return false;
            }
            const u32 mask{mr.U32()};
            const TidKind tk{match_tid(tid_arg)};
            if (tk == TidKind::None) {
                return false;
            }
            if (mask == 28U || (mask == 0xFFFFFFFCU && tk == TidKind::LaneId)) {
                out_tid = tk;
                return true;
            }
            return false;
        };
        return check(inst->Arg(0), inst->Arg(1)) || check(inst->Arg(1), inst->Arg(0));
    };
    const auto match_quad_mask = [&](const IR::Value& v, TidKind& out_tid) -> bool {
        IR::Value target{v.Resolve()};
        const IR::Inst* inst{target.IsImmediate() ? nullptr : target.InstRecursive()};
        if (!inst) {
            return false;
        }
        if (inst->GetOpcode() == IR::Opcode::SelectU32) {
            const IR::Value cond_v{inst->Arg(0).Resolve()};
            const IR::Inst* const cond{cond_v.IsImmediate() ? nullptr : cond_v.InstRecursive()};
            if (!cond) {
                return false;
            }
            const auto is_lt_32 = [&](const IR::Inst* c, IR::Value& out_shift) -> bool {
                const IR::Value c0{c->Arg(0).Resolve()};
                const IR::Value c1{c->Arg(1).Resolve()};
                if (c->GetOpcode() == IR::Opcode::ULessThan && c1.IsImmediate() && c1.U32() == 32U) {
                    out_shift = c0;
                    return true;
                }
                if (c->GetOpcode() == IR::Opcode::UGreaterThan && c0.IsImmediate() &&
                    c0.U32() == 32U) {
                    out_shift = c1;
                    return true;
                }
                return false;
            };
            const auto is_ge_32 = [&](const IR::Inst* c, IR::Value& out_shift) -> bool {
                const IR::Value c0{c->Arg(0).Resolve()};
                const IR::Value c1{c->Arg(1).Resolve()};
                if (c->GetOpcode() == IR::Opcode::UGreaterThanEqual && c1.IsImmediate() &&
                    c1.U32() == 32U) {
                    out_shift = c0;
                    return true;
                }
                if (c->GetOpcode() == IR::Opcode::ULessThanEqual && c0.IsImmediate() &&
                    c0.U32() == 32U) {
                    out_shift = c1;
                    return true;
                }
                return false;
            };
            IR::Value shift_check;
            IR::Value shl_arm;
            IR::Value zero_arm;
            if (is_lt_32(cond, shift_check)) {
                shl_arm = inst->Arg(1).Resolve();
                zero_arm = inst->Arg(2).Resolve();
            } else if (is_ge_32(cond, shift_check)) {
                zero_arm = inst->Arg(1).Resolve();
                shl_arm = inst->Arg(2).Resolve();
            } else {
                return false;
            }
            if (!zero_arm.IsImmediate() || zero_arm.U32() != 0U) {
                return false;
            }
            TidKind check_tk{TidKind::None};
            if (!match_quad_shift(shift_check, check_tk)) {
                return false;
            }
            const IR::Inst* const shl{shl_arm.IsImmediate() ? nullptr : shl_arm.InstRecursive()};
            if (!shl || shl->GetOpcode() != IR::Opcode::ShiftLeftLogical32) {
                return false;
            }
            const IR::Value base{shl->Arg(0).Resolve()};
            if (!base.IsImmediate() || base.U32() != 15U) {
                return false;
            }
            TidKind shl_tk{TidKind::None};
            if (!match_quad_shift(shl->Arg(1), shl_tk) || shl_tk != check_tk) {
                return false;
            }
            out_tid = shl_tk;
            return true;
        }
        if (inst->GetOpcode() == IR::Opcode::ShiftLeftLogical32) {
            const IR::Value base{inst->Arg(0).Resolve()};
            if (!base.IsImmediate() || base.U32() != 15U) {
                return false;
            }
            return match_quad_shift(inst->Arg(1), out_tid);
        }
        return false;
    };
    const auto collect_and_leaves = [](const IR::Value& v,
                                       boost::container::small_vector<IR::Value, 6>& leaves) {
        boost::container::small_vector<IR::Value, 8> work{v};
        while (!work.empty()) {
            const IR::Value cur{work.back().Resolve()};
            work.pop_back();
            const IR::Inst* const inst{cur.IsImmediate() ? nullptr : cur.InstRecursive()};
            if (inst && inst->GetOpcode() == IR::Opcode::BitwiseAnd32 &&
                leaves.size() + work.size() < 6) {
                work.push_back(inst->Arg(1));
                work.push_back(inst->Arg(0));
            } else {
                leaves.push_back(cur);
            }
        }
    };

    for (const IR::Block* const block : program.blocks) {
        std::unordered_set<const IR::Inst*> block_insts;
        for (const IR::Inst& bi : block->Instructions()) {
            block_insts.insert(&bi);
        }
        for (const IR::Inst& root_ref : block->Instructions()) {
            const IR::Inst* const root{&root_ref};
            if (root->GetOpcode() != IR::Opcode::ShuffleIndex || has_live_pseudo(root)) {
                continue;
            }
            const IR::Value clamp_r{root->Arg(2).Resolve()};
            const IR::Value seg_r{root->Arg(3).Resolve()};
            if (!clamp_r.IsImmediate() || clamp_r.U32() != 31U || !seg_r.IsImmediate() ||
                seg_r.U32() != 0U) {
                continue;
            }
            const IR::Value root_lane_v{root->Arg(1).Resolve()};
            const IR::Inst* const root_lane{root_lane_v.IsImmediate() ? nullptr
                                                                      : root_lane_v.InstRecursive()};
            if (!root_lane || !block_insts.contains(root_lane) ||
                root_lane->GetOpcode() != IR::Opcode::FindUMsb32) {
                continue;
            }
            boost::container::small_vector<IR::Value, 6> root_leaves;
            collect_and_leaves(root_lane->Arg(0), root_leaves);
            if (root_leaves.size() != 2U) {
                continue;
            }
            const IR::Inst* ballot1{nullptr};
            TidKind tid1{TidKind::None};
            const auto match_root_pair = [&](const IR::Value& a, const IR::Value& b) -> bool {
                ballot1 = is_ballot_true(b);
                return ballot1 && block_insts.contains(ballot1) && match_quad_mask(a, tid1);
            };
            if (!match_root_pair(root_leaves[0], root_leaves[1]) &&
                !match_root_pair(root_leaves[1], root_leaves[0])) {
                continue;
            }

            const IR::Value m2_v{root->Arg(0).Resolve()};
            const IR::Inst* const m2{m2_v.IsImmediate() ? nullptr : m2_v.InstRecursive()};
            if (!m2 || !block_insts.contains(m2) || m2->UseCount() != 1U || has_live_pseudo(m2)) {
                continue;
            }
            const auto spv_op_opt{map_reduce_op(m2->GetOpcode())};
            if (!spv_op_opt) {
                continue;
            }

            const IR::Inst* m1{nullptr};
            const IR::Inst* s2{nullptr};
            const IR::Inst* s1{nullptr};
            const IR::Inst* s_prev2_shfl{nullptr};
            IR::Value val;

            const auto try_match_pair = [&](const IR::Value& m1_cand_v,
                                            const IR::Value& s2_cand_v) -> bool {
                const IR::Inst* const m1_cand{m1_cand_v.IsImmediate() ? nullptr
                                                                      : m1_cand_v.InstRecursive()};
                const IR::Inst* const s2_cand{s2_cand_v.IsImmediate() ? nullptr
                                                                      : s2_cand_v.InstRecursive()};
                if (!m1_cand || !s2_cand || m1_cand == s2_cand ||
                    !block_insts.contains(m1_cand) || !block_insts.contains(s2_cand) ||
                    m1_cand->GetOpcode() != m2->GetOpcode() || m1_cand->UseCount() != 2U ||
                    s2_cand->UseCount() != 1U || has_live_pseudo(m1_cand) ||
                    has_live_pseudo(s2_cand) || s2_cand->GetOpcode() != IR::Opcode::ShuffleIndex) {
                    return false;
                }
                const IR::Value s2_clamp{s2_cand->Arg(2).Resolve()};
                const IR::Value s2_seg{s2_cand->Arg(3).Resolve()};
                if (!s2_clamp.IsImmediate() || s2_clamp.U32() != 31U || !s2_seg.IsImmediate() ||
                    s2_seg.U32() != 0U || s2_cand->Arg(0).Resolve().InstRecursive() != m1_cand) {
                    return false;
                }

                const IR::Value p2_v{s2_cand->Arg(1).Resolve()};
                const IR::Inst* const p2_sel{p2_v.IsImmediate() ? nullptr : p2_v.InstRecursive()};
                if (!p2_sel || !block_insts.contains(p2_sel) ||
                    p2_sel->GetOpcode() != IR::Opcode::SelectU32 || p2_sel->UseCount() != 1U) {
                    return false;
                }
                const IR::Value ib_v{p2_sel->Arg(0).Resolve()};
                const IR::Inst* const ib_inst{ib_v.IsImmediate() ? nullptr : ib_v.InstRecursive()};
                const IR::Value sp2_v{p2_sel->Arg(1).Resolve()};
                const IR::Inst* const sp2_inst{sp2_v.IsImmediate() ? nullptr : sp2_v.InstRecursive()};
                const IR::Value prev1_v{p2_sel->Arg(2).Resolve()};
                const IR::Inst* const prev1_inst{prev1_v.IsImmediate() ? nullptr
                                                                       : prev1_v.InstRecursive()};
                if (!ib_inst || !sp2_inst || !prev1_inst ||
                    ib_inst->GetOpcode() != IR::Opcode::GetInBoundsFromOp ||
                    ib_inst->UseCount() != 1U ||
                    sp2_inst->TryGetAssociatedPseudoOperation(IR::Opcode::GetInBoundsFromOp) != ib_inst ||
                    sp2_inst->GetOpcode() != IR::Opcode::ShuffleIndex ||
                    !block_insts.contains(sp2_inst) || sp2_inst->UseCount() != 2U ||
                    sp2_inst->Arg(0).Resolve().InstRecursive() != prev1_inst ||
                    sp2_inst->Arg(1).Resolve().InstRecursive() != prev1_inst) {
                    return false;
                }
                const IR::Value sp2_clamp{sp2_inst->Arg(2).Resolve()};
                const IR::Value sp2_seg{sp2_inst->Arg(3).Resolve()};
                if (!sp2_clamp.IsImmediate() ||
                    (sp2_clamp.U32() != 30U && sp2_clamp.U32() != 31U) ||
                    !sp2_seg.IsImmediate() || sp2_seg.U32() != 0U) {
                    return false;
                }

                if (!block_insts.contains(prev1_inst) ||
                    prev1_inst->GetOpcode() != IR::Opcode::UMin32) {
                    return false;
                }
                const auto check_prev1_args = [&](const IR::Value& msb_cand_v,
                                                  const IR::Value& tid_cand_v) -> bool {
                    if (match_tid(tid_cand_v) != tid1) {
                        return false;
                    }
                    const IR::Inst* const msb_inst{msb_cand_v.IsImmediate()
                                                       ? nullptr
                                                       : msb_cand_v.InstRecursive()};
                    if (!msb_inst || !block_insts.contains(msb_inst) ||
                        msb_inst->GetOpcode() != IR::Opcode::FindUMsb32) {
                        return false;
                    }
                    boost::container::small_vector<IR::Value, 6> p_leaves;
                    collect_and_leaves(msb_inst->Arg(0), p_leaves);
                    if (p_leaves.size() != 3U) {
                        return false;
                    }
                    bool has_qmask{false};
                    bool has_ballot{false};
                    bool has_ltmask{false};
                    for (const IR::Value& leaf : p_leaves) {
                        const IR::Inst* const li{leaf.IsImmediate() ? nullptr : leaf.InstRecursive()};
                        if (!has_ltmask && li && li->GetOpcode() == IR::Opcode::SubgroupLtMask) {
                            has_ltmask = true;
                            continue;
                        }
                        if (!has_ballot) {
                            const IR::Inst* const b2{is_ballot_true(leaf)};
                            if (b2 == ballot1) {
                                has_ballot = true;
                                continue;
                            }
                        }
                        if (!has_qmask) {
                            TidKind tk2{TidKind::None};
                            if (match_quad_mask(leaf, tk2) && tk2 == tid1) {
                                has_qmask = true;
                                continue;
                            }
                        }
                        return false;
                    }
                    return has_qmask && has_ballot && has_ltmask;
                };
                if (!check_prev1_args(prev1_inst->Arg(0), prev1_inst->Arg(1)) &&
                    !check_prev1_args(prev1_inst->Arg(1), prev1_inst->Arg(0))) {
                    return false;
                }

                const auto check_m1_args = [&](const IR::Value& val_cand,
                                               const IR::Value& s1_cand_v) -> bool {
                    const IR::Inst* const s1_cand{s1_cand_v.IsImmediate()
                                                      ? nullptr
                                                      : s1_cand_v.InstRecursive()};
                    if (!s1_cand || !block_insts.contains(s1_cand) || s1_cand->UseCount() != 1U ||
                        has_live_pseudo(s1_cand) || s1_cand->GetOpcode() != IR::Opcode::ShuffleIndex) {
                        return false;
                    }
                    const IR::Value s1_clamp{s1_cand->Arg(2).Resolve()};
                    const IR::Value s1_seg{s1_cand->Arg(3).Resolve()};
                    if (!s1_clamp.IsImmediate() || s1_clamp.U32() != 31U ||
                        !s1_seg.IsImmediate() || s1_seg.U32() != 0U ||
                        s1_cand->Arg(1).Resolve().InstRecursive() != prev1_inst) {
                        return false;
                    }
                    const IR::Value s1_val{s1_cand->Arg(0).Resolve()};
                    const IR::Value m1_val{val_cand.Resolve()};
                    if (s1_val.IsImmediate() != m1_val.IsImmediate()) {
                        return false;
                    }
                    if (!s1_val.IsImmediate() && s1_val.InstRecursive() != m1_val.InstRecursive()) {
                        return false;
                    }
                    if (s1_val.IsImmediate() && s1_val.U32() != m1_val.U32()) {
                        return false;
                    }
                    s1 = s1_cand;
                    val = m1_val;
                    return true;
                };
                if (!check_m1_args(m1_cand->Arg(0), m1_cand->Arg(1)) &&
                    !check_m1_args(m1_cand->Arg(1), m1_cand->Arg(0))) {
                    return false;
                }
                m1 = m1_cand;
                s2 = s2_cand;
                s_prev2_shfl = sp2_inst;
                return true;
            };

            if (!try_match_pair(m2->Arg(0), m2->Arg(1)) &&
                !try_match_pair(m2->Arg(1), m2->Arg(0))) {
                continue;
            }
            quad_reduce_elide.insert(s1);
            quad_reduce_elide.insert(s_prev2_shfl);
            quad_reduce_elide.insert(s2);
            quad_reduce_roots.emplace(root, QuadClusteredReduceRoot{val, *spv_op_opt});
        }
    }
}

void EmitContext::PlanPrivateSharedMemory(const IR::Program& program) {
    if (!Shader::W79CsPrivSmemEnabled() || stage != Stage::Compute || cs_pack2_direct ||
        warp_shared || program.info.uses_cooperative_matrix ||
        program.info.uses_shared_increment || program.info.uses_shared_decrement) {
        return;
    }
    if (workgroup_size[0] == 0U || workgroup_size[1] == 0U || workgroup_size[2] == 0U) {
        return;
    }
    const u32 wg_threads{workgroup_size[0] * workgroup_size[1] * workgroup_size[2]};
    if (wg_threads < 128U) {
        return;
    }
    const u32 extra_lds_bytes{uses_shfl_transpose_lds ? (wg_threads * 16U + 512U) : 512U};
    if (program.shared_memory_size > 24576U ||
        program.shared_memory_size + extra_lds_bytes <= 16384U) {
        return;
    }
    const u32 stride_bytes{wg_threads * 4U};
    const u32 num_slots{program.shared_memory_size / stride_bytes};
    if (num_slots < 2U || num_slots > 16U || num_slots * stride_bytes != program.shared_memory_size) {
        return;
    }
    const u32 excess_bytes{program.shared_memory_size + extra_lds_bytes - 16384U};
    const u32 promote_count{Common::DivCeil(excess_bytes, stride_bytes)};
    if (promote_count == 0U || promote_count >= num_slots) {
        return;
    }

    std::unordered_map<const IR::Block*, u32> block_loop_depth;
    {
        u32 depth{0U};
        for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
            switch (node.type) {
            case IR::AbstractSyntaxNode::Type::Block:
                block_loop_depth.emplace(node.data.block, depth);
                break;
            case IR::AbstractSyntaxNode::Type::Loop:
                ++depth;
                break;
            case IR::AbstractSyntaxNode::Type::Repeat:
                if (depth > 0U) {
                    --depth;
                }
                break;
            default:
                break;
            }
        }
    }

    struct LinearExpr {
        std::array<u64, 3> coeff{};
        u64 c0{};
        u64 max_val{};
        u32 bit_mask{};
    };
    const auto mask_for_max = [](u64 max_v) -> u32 {
        if (max_v == 0ULL) {
            return 0U;
        }
        const int bits{64 - std::countl_zero(max_v)};
        return bits >= 32 ? 0xFFFFFFFFU : static_cast<u32>((1ULL << bits) - 1ULL);
    };
    enum class EvalKind : u8 { Fail, Ok, SelfCycle };
    struct EvalResult {
        EvalKind kind{EvalKind::Fail};
        LinearExpr expr{};
    };
    std::unordered_map<const IR::Inst*, EvalResult> memo;
    std::unordered_set<const IR::Inst*> active;

    auto eval = [&](auto& self, const IR::Value& raw_v, int depth) -> EvalResult {
        if (depth > 20) {
            return {EvalKind::Fail, {}};
        }
        const IR::Value v{raw_v.Resolve()};
        if (v.IsImmediate()) {
            if (v.Type() != IR::Type::U32) {
                return {EvalKind::Fail, {}};
            }
            const u32 u{v.U32()};
            return {EvalKind::Ok, {{}, u, u, u}};
        }
        const IR::Inst* inst{v.InstRecursive()};
        while (inst && (inst->GetOpcode() == IR::Opcode::BitCastU32F32 ||
                        inst->GetOpcode() == IR::Opcode::BitCastF32U32 ||
                        inst->GetOpcode() == IR::Opcode::Identity ||
                        inst->GetOpcode() == IR::Opcode::ConditionRef)) {
            const IR::Value inner{inst->Arg(0).Resolve()};
            if (inner.IsImmediate()) {
                if (inner.Type() != IR::Type::U32 && inner.Type() != IR::Type::F32) {
                    return {EvalKind::Fail, {}};
                }
                const u32 u{inner.Type() == IR::Type::F32 ? std::bit_cast<u32>(inner.F32())
                                                          : inner.U32()};
                return {EvalKind::Ok, {{}, u, u, u}};
            }
            inst = inner.InstRecursive();
        }
        if (!inst) {
            return {EvalKind::Fail, {}};
        }
        if (const auto mit = memo.find(inst); mit != memo.end()) {
            return mit->second;
        }
        if (!active.insert(inst).second) {
            return {inst->GetOpcode() == IR::Opcode::Phi ? EvalKind::SelfCycle : EvalKind::Fail, {}};
        }
        const auto finish = [&](EvalResult r) -> EvalResult {
            active.erase(inst);
            if (r.kind != EvalKind::SelfCycle) {
                memo.emplace(inst, r);
            }
            return r;
        };

        switch (inst->GetOpcode()) {
        case IR::Opcode::CompositeExtractU32x3: {
            const IR::Value idx{inst->Arg(1).Resolve()};
            const IR::Value vec{inst->Arg(0).Resolve()};
            const IR::Inst* const vec_inst{vec.IsImmediate() ? nullptr : vec.InstRecursive()};
            if (!idx.IsImmediate() || idx.U32() >= 3U || !vec_inst ||
                vec_inst->GetOpcode() != IR::Opcode::LocalInvocationId) {
                return finish({EvalKind::Fail, {}});
            }
            const u32 c{idx.U32()};
            LinearExpr e{};
            e.coeff[c] = 1ULL;
            e.max_val = workgroup_size[c] - 1U;
            e.bit_mask = mask_for_max(e.max_val);
            return finish({EvalKind::Ok, e});
        }
        case IR::Opcode::IAdd32: {
            const EvalResult a{self(self, inst->Arg(0), depth + 1)};
            if (a.kind != EvalKind::Ok) {
                return finish({EvalKind::Fail, {}});
            }
            const EvalResult b{self(self, inst->Arg(1), depth + 1)};
            if (b.kind != EvalKind::Ok ||
                a.expr.max_val + b.expr.max_val > 0xFFFFFFFFULL) {
                return finish({EvalKind::Fail, {}});
            }
            LinearExpr e{};
            for (size_t c = 0; c < 3; ++c) {
                e.coeff[c] = a.expr.coeff[c] + b.expr.coeff[c];
            }
            e.c0 = a.expr.c0 + b.expr.c0;
            e.max_val = a.expr.max_val + b.expr.max_val;
            e.bit_mask = mask_for_max(e.max_val);
            return finish({EvalKind::Ok, e});
        }
        case IR::Opcode::IMul32: {
            EvalResult a{self(self, inst->Arg(0), depth + 1)};
            if (a.kind != EvalKind::Ok) {
                return finish({EvalKind::Fail, {}});
            }
            EvalResult b{self(self, inst->Arg(1), depth + 1)};
            if (b.kind != EvalKind::Ok) {
                return finish({EvalKind::Fail, {}});
            }
            const auto is_const = [](const LinearExpr& x) {
                return x.coeff[0] == 0ULL && x.coeff[1] == 0ULL && x.coeff[2] == 0ULL;
            };
            if (!is_const(b.expr)) {
                if (!is_const(a.expr)) {
                    return finish({EvalKind::Fail, {}});
                }
                std::swap(a, b);
            }
            const u64 mul{b.expr.c0};
            if (mul != 0ULL && a.expr.max_val > 0xFFFFFFFFULL / mul) {
                return finish({EvalKind::Fail, {}});
            }
            LinearExpr e{};
            for (size_t c = 0; c < 3; ++c) {
                e.coeff[c] = a.expr.coeff[c] * mul;
            }
            e.c0 = a.expr.c0 * mul;
            e.max_val = a.expr.max_val * mul;
            e.bit_mask = mask_for_max(e.max_val);
            return finish({EvalKind::Ok, e});
        }
        case IR::Opcode::ShiftLeftLogical32: {
            const EvalResult a{self(self, inst->Arg(0), depth + 1)};
            if (a.kind != EvalKind::Ok) {
                return finish({EvalKind::Fail, {}});
            }
            const EvalResult s{self(self, inst->Arg(1), depth + 1)};
            if (s.kind != EvalKind::Ok || s.expr.coeff[0] != 0ULL || s.expr.coeff[1] != 0ULL ||
                s.expr.coeff[2] != 0ULL || s.expr.c0 >= 32ULL) {
                return finish({EvalKind::Fail, {}});
            }
            const u32 sh{static_cast<u32>(s.expr.c0)};
            if ((a.expr.max_val << sh) > 0xFFFFFFFFULL) {
                return finish({EvalKind::Fail, {}});
            }
            LinearExpr e{};
            for (size_t c = 0; c < 3; ++c) {
                e.coeff[c] = a.expr.coeff[c] << sh;
            }
            e.c0 = a.expr.c0 << sh;
            e.max_val = a.expr.max_val << sh;
            e.bit_mask = a.expr.bit_mask << sh;
            return finish({EvalKind::Ok, e});
        }
        case IR::Opcode::BitwiseOr32: {
            const EvalResult a{self(self, inst->Arg(0), depth + 1)};
            if (a.kind != EvalKind::Ok) {
                return finish({EvalKind::Fail, {}});
            }
            const EvalResult b{self(self, inst->Arg(1), depth + 1)};
            if (b.kind != EvalKind::Ok || (a.expr.bit_mask & b.expr.bit_mask) != 0U ||
                a.expr.max_val + b.expr.max_val > 0xFFFFFFFFULL) {
                return finish({EvalKind::Fail, {}});
            }
            LinearExpr e{};
            for (size_t c = 0; c < 3; ++c) {
                e.coeff[c] = a.expr.coeff[c] + b.expr.coeff[c];
            }
            e.c0 = a.expr.c0 + b.expr.c0;
            e.max_val = a.expr.max_val + b.expr.max_val;
            e.bit_mask = a.expr.bit_mask | b.expr.bit_mask;
            return finish({EvalKind::Ok, e});
        }
        case IR::Opcode::BitFieldInsert: {
            const EvalResult base{self(self, inst->Arg(0), depth + 1)};
            const EvalResult ins{self(self, inst->Arg(1), depth + 1)};
            const IR::Value off_v{inst->Arg(2).Resolve()};
            const IR::Value cnt_v{inst->Arg(3).Resolve()};
            if (base.kind != EvalKind::Ok || ins.kind != EvalKind::Ok || !off_v.IsImmediate() ||
                !cnt_v.IsImmediate()) {
                return finish({EvalKind::Fail, {}});
            }
            const u32 off{off_v.U32()};
            const u32 cnt{cnt_v.U32()};
            if (cnt == 0U || cnt >= 32U || off + cnt > 32U || ins.expr.max_val >= (1ULL << cnt)) {
                return finish({EvalKind::Fail, {}});
            }
            const u32 field_mask{((1U << cnt) - 1U) << off};
            if ((base.expr.bit_mask & field_mask) != 0U ||
                base.expr.max_val + (ins.expr.max_val << off) > 0xFFFFFFFFULL) {
                return finish({EvalKind::Fail, {}});
            }
            LinearExpr e{};
            for (size_t c = 0; c < 3; ++c) {
                e.coeff[c] = base.expr.coeff[c] + (ins.expr.coeff[c] << off);
            }
            e.c0 = base.expr.c0 + (ins.expr.c0 << off);
            e.max_val = base.expr.max_val + (ins.expr.max_val << off);
            e.bit_mask = base.expr.bit_mask | (ins.expr.bit_mask << off);
            return finish({EvalKind::Ok, e});
        }
        case IR::Opcode::Phi: {
            bool has_concrete{false};
            LinearExpr unified{};
            const size_t n{inst->NumArgs()};
            if (n == 0) {
                return finish({EvalKind::Fail, {}});
            }
            for (size_t i = 0; i < n; ++i) {
                const EvalResult arg{self(self, inst->Arg(i), depth + 1)};
                if (arg.kind == EvalKind::Fail) {
                    return finish({EvalKind::Fail, {}});
                }
                if (arg.kind == EvalKind::SelfCycle) {
                    continue;
                }
                if (!has_concrete) {
                    unified = arg.expr;
                    has_concrete = true;
                } else if (unified.coeff != arg.expr.coeff || unified.c0 != arg.expr.c0) {
                    return finish({EvalKind::Fail, {}});
                } else {
                    unified.max_val = (std::max)(unified.max_val, arg.expr.max_val);
                    unified.bit_mask |= arg.expr.bit_mask;
                }
            }
            return finish(has_concrete ? EvalResult{EvalKind::Ok, unified}
                                       : EvalResult{EvalKind::SelfCycle, {}});
        }
        default:
            return finish({EvalKind::Fail, {}});
        }
    };

    bool has_common_strides{false};
    std::array<u64, 3> common_strides{};
    std::array<u32, 16> slot_scores{};
    std::unordered_map<const IR::Inst*, u32> inst_slots;

    for (const IR::Block* const block : program.blocks) {
        const auto dit{block_loop_depth.find(block)};
        const u32 ldepth{dit != block_loop_depth.end() ? dit->second : 0U};
        const u32 score_weight{1U + 8U * ldepth};
        for (const IR::Inst& inst : block->Instructions()) {
            switch (inst.GetOpcode()) {
            case IR::Opcode::LoadSharedU8:
            case IR::Opcode::LoadSharedS8:
            case IR::Opcode::LoadSharedU16:
            case IR::Opcode::LoadSharedS16:
            case IR::Opcode::LoadSharedU64:
            case IR::Opcode::LoadSharedU128:
            case IR::Opcode::WriteSharedU8:
            case IR::Opcode::WriteSharedU16:
            case IR::Opcode::WriteSharedU64:
            case IR::Opcode::WriteSharedU128:
            case IR::Opcode::SharedAtomicIAdd32:
            case IR::Opcode::SharedAtomicSMin32:
            case IR::Opcode::SharedAtomicUMin32:
            case IR::Opcode::SharedAtomicSMax32:
            case IR::Opcode::SharedAtomicUMax32:
            case IR::Opcode::SharedAtomicInc32:
            case IR::Opcode::SharedAtomicDec32:
            case IR::Opcode::SharedAtomicAnd32:
            case IR::Opcode::SharedAtomicOr32:
            case IR::Opcode::SharedAtomicXor32:
            case IR::Opcode::SharedAtomicExchange32:
            case IR::Opcode::SharedAtomicExchange64:
            case IR::Opcode::SharedAtomicExchange32x2:
                return;
            case IR::Opcode::LoadSharedU32:
            case IR::Opcode::WriteSharedU32: {
                const EvalResult r{eval(eval, inst.Arg(0), 0)};
                if (r.kind != EvalKind::Ok || (r.expr.c0 % 4ULL) != 0ULL) {
                    return;
                }
                const u64 slot_u64{r.expr.c0 / 4ULL};
                if (slot_u64 >= num_slots) {
                    return;
                }
                std::array<u64, 3> strides{};
                for (size_t c = 0; c < 3; ++c) {
                    if (workgroup_size[c] == 1U) {
                        if (r.expr.coeff[c] != 0ULL) {
                            return;
                        }
                        strides[c] = 0ULL;
                    } else {
                        if ((r.expr.coeff[c] % stride_bytes) != 0ULL) {
                            return;
                        }
                        strides[c] = r.expr.coeff[c] / stride_bytes;
                    }
                }
                if (!has_common_strides) {
                    std::array<size_t, 3> axes{0, 1, 2};
                    std::sort(axes.begin(), axes.end(), [&](size_t a, size_t b) {
                        if (workgroup_size[a] == 1U) {
                            return false;
                        }
                        if (workgroup_size[b] == 1U) {
                            return true;
                        }
                        return strides[a] < strides[b];
                    });
                    u64 expected{1ULL};
                    for (const size_t c : axes) {
                        if (workgroup_size[c] == 1U) {
                            continue;
                        }
                        if (strides[c] != expected) {
                            return;
                        }
                        expected *= workgroup_size[c];
                    }
                    if (expected != wg_threads) {
                        return;
                    }
                    common_strides = strides;
                    has_common_strides = true;
                } else if (strides != common_strides) {
                    return;
                }
                const u32 slot{static_cast<u32>(slot_u64)};
                inst_slots.emplace(&inst, slot);
                slot_scores[slot] += score_weight;
                break;
            }
            default:
                break;
            }
        }
    }
    if (!has_common_strides || inst_slots.empty()) {
        return;
    }

    std::vector<u32> order(num_slots);
    for (u32 k = 0; k < num_slots; ++k) {
        order[k] = k;
    }
    std::stable_sort(order.begin(), order.end(), [&](u32 a, u32 b) {
        return slot_scores[a] > slot_scores[b];
    });
    priv_shared_slot_map.assign(num_slots, 0);
    for (u32 rank = 0; rank < num_slots; ++rank) {
        const u32 orig{order[rank]};
        priv_shared_slot_map[orig] =
            rank < promote_count ? -static_cast<s32>(rank) - 1
                                 : static_cast<s32>(rank - promote_count);
    }
    priv_shared_inst_slot = std::move(inst_slots);
    priv_shared_k = num_slots;
    priv_shared_p = promote_count;
    priv_shared_remaining_elems = wg_threads * (num_slots - promote_count);
    uses_priv_shared_mem = true;
}

/// (claysong, mma_layout.h mesh_fallback_shared_warp) The shared warp's words and the function that waits on them, for a stage
/// PlanSharedWarp took
void EmitContext::DefineSharedWarp() {
    if (!warp_shared) {
        return;
    }
    warp_word_pointer = TypePointer(spv::StorageClass::Workgroup, U32[1]);
    // (its length a signed constant: Sirit gives back the type already made for the same words, and u32 arrays of that
    // length made for a block (ResolutionInfo's u32[4]) carry an ArrayStride, which a Workgroup variable must not have)
    warp_words = DefineVariable(*this, TypeArray(U32[1], SConst(static_cast<s32>(warp_word_count))), std::nullopt,
                                spv::StorageClass::Workgroup);
    Name(warp_words, "warp_words");
    // (the wait: until every one of `lanes` has its bit in the word. The lanes waited for are the region's, which reach the
    // site as this one did; bounded all the same, as the pool's wait is, and a wait that gives up is counted past the records
    // (emit_spirv.h WARP_COUNTER_WAITS: the host logs it, vk_draw.cpp fallback_warp_counters), since the ballot or shuffle
    // after it may be wrong. A function: a block that calls it keeps its label, which later blocks' phis name)
    const Id function_type{TypeFunction(void_id, U32[1], U32[1])};
    warp_wait = OpFunction(void_id, spv::FunctionControlMask::MaskNone, function_type);
    Name(warp_wait, "warp_wait");
    const Id word{OpFunctionParameter(U32[1])};
    const Id lanes{OpFunctionParameter(U32[1])};
    AddLabel();
    const Id waited{AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]), spv::StorageClass::Function)};
    const Id pointer{OpAccessChain(warp_word_pointer, warp_words, word)};
    OpStore(waited, u32_zero_value);
    const Id header{OpLabel()};
    const Id body{OpLabel()};
    const Id next{OpLabel()};
    const Id done{OpLabel()};
    OpBranch(header);
    AddLabel(header);
    OpLoopMerge(done, next, spv::LoopControlMask::DontUnroll);
    OpBranch(body);
    AddLabel(body);
    // Observing the arrivals also acquires the data published by their RMW chain.
    const auto semantics{spv::MemorySemanticsMask::Acquire | spv::MemorySemanticsMask::WorkgroupMemory};
    const Id seen{OpAtomicLoad(U32[1], pointer, Const(static_cast<u32>(spv::Scope::Workgroup)),
                               Const(static_cast<u32>(semantics)))};
    const Id count{OpLoad(U32[1], waited)};
    const Id go{OpLogicalOr(U1, OpIEqual(U1, OpBitwiseAnd(U32[1], seen, lanes), lanes),
                            OpUGreaterThanEqual(U1, count, Const(WARP_WAIT)))};
    OpBranchConditional(go, done, next);
    AddLabel(next);
    OpStore(waited, OpIAdd(U32[1], count, Const(1U)));
    OpBranch(header);
    AddLabel(done);
    if (MeshFallbackCounters()) {
        const Id gave_up{OpUGreaterThanEqual(U1, OpLoad(U32[1], waited), Const(WARP_WAIT))};
        const Id counted{OpLabel()};
        const Id end{OpLabel()};
        OpSelectionMerge(end, spv::SelectionControlMask::MaskNone);
        OpBranchConditional(gave_up, counted, end);
        AddLabel(counted);
        OpAtomicIAdd(U32[1], MeshFallbackWarpCounter(WARP_COUNTER_WAITS), Const(static_cast<u32>(spv::Scope::Device)), u32_zero_value,
                     Const(1U));
        OpBranch(end);
        AddLabel(end);
    }
    OpReturn();
    OpFunctionEnd();
}

Id EmitContext::MeshFallbackAttrPoolBase(Id records) {
    const Id fallback_pool{OpIAdd(U64, records, Constant(U64, u64{MESH_FALLBACK_POOL_OFFSET}))};
    if (!wants_mesh_fallback_attr_pool) {
        return fallback_pool;
    }
    const Id shared_pool{OpLoad(U64, OpAccessChain(TypePointer(spv::StorageClass::PushConstant, U64),
                                                   rescaling_push_constants,
                                                   Const(mesh_fallback_attr_pool_member_index)))};
    const Id has_shared{OpINotEqual(U1, shared_pool, Constant(U64, u64{0}))};
    return OpSelect(U64, has_shared, shared_pool, fallback_pool);
}

Id EmitContext::MeshFallbackWarpCounter(u32 counter) {
    const Id records{OpLoad(U64, OpAccessChain(TypePointer(spv::StorageClass::PushConstant, U64), rescaling_push_constants,
                                               Const(mesh_fallback_records_member_index)))};
    return MeshFallbackWord(OpIAdd(U64, records, Constant(U64, MeshFallbackRecordsBytes() + counter)));
}

namespace {
struct DirectOutPreds {
    bool can_lane{};
    bool can_mask{};
    bool can_local{};
    bool can_wg{};
    bool can_inv{};
    const std::unordered_set<const IR::Inst*>* pre{};
};

bool MeshFbOptEnvEnabled() noexcept {
    static const bool enabled = [] {
        const char* const e = std::getenv("RX_VK_MESH_FB_OPT");
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }();
    return enabled;
}

bool CanEvalPureWithPreds(const DirectOutPreds& preds, const IR::Value& val,
                          std::unordered_set<const IR::Inst*>& visiting,
                          std::unordered_map<const IR::Inst*, bool>& memo, int depth = 0) {
    if (depth > 48) {
        return false;
    }
    const IR::Value resolved{val.Resolve()};
    if (resolved.IsImmediate()) {
        return resolved.Type() == IR::Type::U1 || resolved.Type() == IR::Type::U32;
    }
    const IR::Inst* const inst{resolved.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    if (preds.pre && preds.pre->contains(inst)) {
        return true;
    }
    if (const auto it = memo.find(inst); it != memo.end()) {
        return it->second;
    }
    if (!visiting.insert(inst).second) {
        return false;
    }
    bool ok{false};
    if (!inst->HasAssociatedPseudoOperation()) {
        switch (inst->GetOpcode()) {
        case IR::Opcode::LaneId:
            ok = preds.can_lane;
            break;
        case IR::Opcode::SubgroupEqMask:
        case IR::Opcode::SubgroupLtMask:
        case IR::Opcode::SubgroupLeMask:
        case IR::Opcode::SubgroupGtMask:
        case IR::Opcode::SubgroupGeMask:
            ok = preds.can_mask;
            break;
        case IR::Opcode::LocalInvocationId:
            ok = preds.can_local;
            break;
        case IR::Opcode::WorkgroupId:
            ok = preds.can_wg;
            break;
        case IR::Opcode::InvocationId:
            ok = preds.can_inv;
            break;
        case IR::Opcode::ConditionRef:
            ok = CanEvalPureWithPreds(preds, inst->Arg(0), visiting, memo, depth + 1);
            break;
        case IR::Opcode::CompositeExtractU32x2:
        case IR::Opcode::CompositeExtractU32x3:
        case IR::Opcode::CompositeExtractU32x4:
            ok = inst->Arg(1).IsImmediate() &&
                 CanEvalPureWithPreds(preds, inst->Arg(0), visiting, memo, depth + 1);
            break;
        case IR::Opcode::CompositeConstructU32x2:
        case IR::Opcode::CompositeConstructU32x3:
        case IR::Opcode::CompositeConstructU32x4:
            ok = true;
            for (size_t i = 0; i < inst->NumArgs(); ++i) {
                if (!CanEvalPureWithPreds(preds, inst->Arg(i), visiting, memo, depth + 1)) {
                    ok = false;
                    break;
                }
            }
            break;
        case IR::Opcode::UDiv32: {
            const IR::Value divisor{inst->Arg(1).Resolve()};
            ok = divisor.IsImmediate() && divisor.U32() != 0U &&
                 CanEvalPureWithPreds(preds, inst->Arg(0), visiting, memo, depth + 1);
            break;
        }
        case IR::Opcode::ShiftLeftLogical32:
        case IR::Opcode::ShiftRightLogical32:
        case IR::Opcode::ShiftRightArithmetic32:
        case IR::Opcode::IAdd32:
        case IR::Opcode::ISub32:
        case IR::Opcode::IMul32:
        case IR::Opcode::UMulHigh32:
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
        case IR::Opcode::SelectU1:
        case IR::Opcode::SelectU32:
        case IR::Opcode::SLessThan:
        case IR::Opcode::ULessThan:
        case IR::Opcode::IEqual:
        case IR::Opcode::SLessThanEqual:
        case IR::Opcode::ULessThanEqual:
        case IR::Opcode::SGreaterThan:
        case IR::Opcode::UGreaterThan:
        case IR::Opcode::INotEqual:
        case IR::Opcode::SGreaterThanEqual:
        case IR::Opcode::UGreaterThanEqual:
        case IR::Opcode::LogicalOr:
        case IR::Opcode::LogicalAnd:
        case IR::Opcode::LogicalXor:
        case IR::Opcode::LogicalNot:
            ok = true;
            for (size_t i = 0; i < inst->NumArgs(); ++i) {
                if (!CanEvalPureWithPreds(preds, inst->Arg(i), visiting, memo, depth + 1)) {
                    ok = false;
                    break;
                }
            }
            break;
        default:
            break;
        }
    }
    visiting.erase(inst);
    memo.emplace(inst, ok);
    return ok;
}

bool CanEvalVertexWithPreds(const DirectOutPreds& preds, const ResolvedMeshVertex& v,
                            std::unordered_set<const IR::Inst*>& visiting,
                            std::unordered_map<const IR::Inst*, bool>& memo) {
    if (!v.whole_vertex_v.IsEmpty()) {
        return CanEvalPureWithPreds(preds, v.whole_vertex_v, visiting, memo);
    }
    if (v.has_dyn_slot && !CanEvalPureWithPreds(preds, v.dyn_slot, visiting, memo)) {
        return false;
    }
    for (const auto& term : v.group_terms) {
        if (!CanEvalPureWithPreds(preds, term.value, visiting, memo)) {
            return false;
        }
    }
    return true;
}

bool SameDirectVertexSite(const EmitContext::DirectOutVertexSite& a,
                          const ResolvedMeshVertex& vb,
                          const boost::container::small_vector<IR::Value, 4>& gb) {
    if (a.guards.size() != gb.size()) {
        return false;
    }
    for (size_t i = 0; i < gb.size(); ++i) {
        if (a.guards[i].Resolve() != gb[i].Resolve()) {
            return false;
        }
    }
    const ResolvedMeshVertex& va{a.vertex};
    if (va.whole_vertex_v.IsEmpty() != vb.whole_vertex_v.IsEmpty()) {
        return false;
    }
    if (!va.whole_vertex_v.IsEmpty()) {
        return va.whole_vertex_v.Resolve() == vb.whole_vertex_v.Resolve();
    }
    if (va.const_group != vb.const_group || va.const_slot != vb.const_slot ||
        va.has_dyn_slot != vb.has_dyn_slot || va.dyn_slot_needs_shr2 != vb.dyn_slot_needs_shr2 ||
        va.dyn_slot_mask != vb.dyn_slot_mask ||
        va.group_terms.size() != vb.group_terms.size()) {
        return false;
    }
    if (va.has_dyn_slot && va.dyn_slot.Resolve() != vb.dyn_slot.Resolve()) {
        return false;
    }
    for (size_t i = 0; i < va.group_terms.size(); ++i) {
        if (va.group_terms[i].is_mul != vb.group_terms[i].is_mul ||
            va.group_terms[i].factor != vb.group_terms[i].factor ||
            va.group_terms[i].value.Resolve() != vb.group_terms[i].value.Resolve()) {
            return false;
        }
    }
    return true;
}

struct DirectOutAnalysis {
    std::vector<u32> line_remap;
    std::vector<EmitContext::DirectOutVertexSite> sites;
    std::unordered_set<const IR::Inst*> pre_insts;
    std::unordered_map<const IR::Inst*, ResolvedMeshVertex> resolved_attrs;
    const IR::Block* reconverge_block{};
    bool at_block_entry{};
    bool has_loop_sites{};
    bool use_conservative_max_v{};
};

bool AnalyzeMeshDirectOut(const IR::Program& program, u32 record_lines, DirectOutPreds preds,
                          DirectOutAnalysis& out) {
    const MeshInfo& mesh_info{program.mesh};
    const u32 mesh_threads{program.workgroup_size[0]};
    out.line_remap.assign(mesh_info.vertex_lines.size(), ~0U);
    if (mesh_info.fallback_lines_filtered) {
        for (u32 rec_line = 0; rec_line < record_lines; ++rec_line) {
            out.line_remap[mesh_info.fallback_vertex_lines[rec_line]] = rec_line;
        }
    } else {
        for (u32 rec_line = 0; rec_line < record_lines; ++rec_line) {
            out.line_remap[rec_line] = rec_line;
        }
    }
    struct OpenIf {
        const IR::Block* body{};
        const IR::Block* merge{};
        IR::Value cond{};
        bool pcount_branch{};
    };
    std::vector<OpenIf> if_stack;
    u32 loop_depth{0U};
    u32 pcount_writes{0U};
    const IR::Block* reconverge_block{};
    bool at_block_entry{false};
    bool reconverged{false};
    std::vector<bool> rec_line_written(record_lines, false);

    out.sites.clear();
    out.pre_insts.clear();
    out.resolved_attrs.clear();
    out.use_conservative_max_v = false;
    const bool w86_mesh_direct{Shader::W86MeshDirectPack2Enabled()};

    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::Block: {
            const IR::Block* const block{node.data.block};
            if (reconverged && at_block_entry && block == reconverge_block) {
                for (const IR::Inst& inst : std::as_const(*block).Instructions()) {
                    if (inst.GetOpcode() != IR::Opcode::Phi) {
                        break;
                    }
                    out.pre_insts.insert(&inst);
                }
            }
            for (const IR::Inst& inst : std::as_const(*block).Instructions()) {
                const IR::Opcode op{inst.GetOpcode()};
                if (!reconverged && loop_depth == 0U && if_stack.empty()) {
                    if (op != IR::Opcode::IsbeWriteMapU32) {
                        out.pre_insts.insert(&inst);
                    }
                }
                if (op == IR::Opcode::IsbeWriteMapU32) {
                    if (pcount_writes > 0U || loop_depth != 0U ||
                        (w86_mesh_direct ? if_stack.size() > 4U : if_stack.size() > 1U)) {
                        return false;
                    }
                    if (!inst.Arg(0).IsImmediate() || inst.Arg(0).U32() != 3U) {
                        return false;
                    }
                    ++pcount_writes;
                    if (if_stack.empty()) {
                        reconverge_block = block;
                        at_block_entry = false;
                        reconverged = true;
                    } else if (w86_mesh_direct) {
                        if_stack.front().pcount_branch = true;
                        reconverge_block = if_stack.front().merge;
                        at_block_entry = true;
                    } else {
                        if_stack.back().pcount_branch = true;
                        reconverge_block = if_stack.back().merge;
                        at_block_entry = true;
                    }
                } else if (op == IR::Opcode::IsbeWriteMapU8) {
                    if (!reconverged) {
                        return false;
                    }
                } else if (op == IR::Opcode::IsbeWriteAttribute) {
                    if (!reconverged) {
                        return false;
                    }
                    const auto resolved{TryResolveMeshVertex(inst.Arg(0), mesh_info, mesh_threads)};
                    if (!resolved.has_value()) {
                        return false;
                    }
                    const u32 rec_line{out.line_remap[resolved->line]};
                    out.resolved_attrs.emplace(&inst, *resolved);
                    if (rec_line == ~0U) {
                        continue;
                    }
                    rec_line_written[rec_line] = true;
                    if (loop_depth > 0U) {
                        const u32 max_loop_depth{Shader::W94CsFbOptEnabled() ? 2U : 1U};
                        if (!Shader::W84cMeshLoopStreamEnabled() || loop_depth > max_loop_depth) {
                            return false;
                        }
                        out.has_loop_sites = true;
                        continue;
                    }
                    boost::container::small_vector<IR::Value, 4> guards;
                    bool too_many_guards{false};
                    for (const OpenIf& o : if_stack) {
                        if (guards.size() >= guards.max_size()) {
                            if (!w86_mesh_direct) {
                                return false;
                            }
                            out.use_conservative_max_v = true;
                            too_many_guards = true;
                            break;
                        }
                        guards.push_back(o.cond);
                    }
                    if (too_many_guards) {
                        continue;
                    }
                    bool duplicate{false};
                    for (const auto& site : out.sites) {
                        if (SameDirectVertexSite(site, *resolved, guards)) {
                            duplicate = true;
                            break;
                        }
                    }
                    if (!duplicate) {
                        out.sites.push_back({*resolved, std::move(guards)});
                    }
                }
            }
            break;
        }
        case IR::AbstractSyntaxNode::Type::If:
            if_stack.push_back(
                {node.data.if_node.body, node.data.if_node.merge, node.data.if_node.cond, false});
            break;
        case IR::AbstractSyntaxNode::Type::EndIf:
            if (if_stack.empty()) {
                return false;
            }
            if (if_stack.back().pcount_branch) {
                if (node.data.end_if.merge != reconverge_block) {
                    return false;
                }
                reconverged = true;
            }
            if_stack.pop_back();
            break;
        case IR::AbstractSyntaxNode::Type::Loop:
            ++loop_depth;
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            if (loop_depth == 0U) {
                return false;
            }
            --loop_depth;
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            break;
        case IR::AbstractSyntaxNode::Type::Return:
        case IR::AbstractSyntaxNode::Type::Unreachable:
            if (!reconverged) {
                return false;
            }
            break;
        }
    }

    if (!reconverged || pcount_writes != 1U || !if_stack.empty() || loop_depth != 0U ||
        !reconverge_block ||
        (out.sites.empty() && !out.has_loop_sites && !out.use_conservative_max_v)) {
        return false;
    }
    for (u32 rec_line = 0; rec_line < record_lines; ++rec_line) {
        if (!rec_line_written[rec_line]) {
            return false;
        }
    }
    preds.pre = &out.pre_insts;
    std::unordered_set<const IR::Inst*> visiting;
    std::unordered_map<const IR::Inst*, bool> memo;
    if (!out.use_conservative_max_v) {
        for (const auto& site : out.sites) {
            if (!CanEvalVertexWithPreds(preds, site.vertex, visiting, memo)) {
                if (w86_mesh_direct) {
                    out.use_conservative_max_v = true;
                    break;
                }
                return false;
            }
            for (const IR::Value& g : site.guards) {
                if (!CanEvalPureWithPreds(preds, g, visiting, memo)) {
                    if (w86_mesh_direct) {
                        out.use_conservative_max_v = true;
                        break;
                    }
                    return false;
                }
            }
            if (out.use_conservative_max_v) {
                break;
            }
        }
    }
    out.reconverge_block = reconverge_block;
    out.at_block_entry = at_block_entry;
    return true;
}
} // Anonymous namespace

bool HasExternalMeshWrites(const Info& info) noexcept {
    if (info.stores_global_memory) {
        return true;
    }
    for (const auto& d : info.storage_buffers_descriptors) {
        if (d.is_written) {
            return true;
        }
    }
    for (const auto& d : info.image_descriptors) {
        if (d.is_written) {
            return true;
        }
    }
    for (const auto& d : info.image_buffer_descriptors) {
        if (d.is_written) {
            return true;
        }
    }
    return false;
}

bool CanUseMeshPack2(const Profile& profile, const RuntimeInfo& runtime_info,
                     const IR::Program& program) {
    if (!profile.support_mesh_pack2 || !profile.support_mesh_direct_out || !MeshFbOptEnvEnabled() ||
        !runtime_info.mesh_fallback || program.stage != Stage::Mesh ||
        !profile.warp_size_potentially_larger_than_guest || profile.min_subgroup_size < 64U ||
        profile.max_subgroup_size < 64U) {
        return false;
    }
    const u32 wg_x{program.workgroup_size[0]};
    const MeshInfo& mesh_info{program.mesh};
    if (static_cast<MeshFallbackLayout>(runtime_info.mesh_fallback_layout) !=
            MeshFallbackLayout::Indexed ||
        !mesh_info.primitive_lines.empty() ||
        (Shader::W166MeshPack2SafeEnabled()
             ? (wg_x != 32U || program.workgroup_size[1] != 1U || program.workgroup_size[2] != 1U)
             : (wg_x == 0U || wg_x > 32U)) ||
        program.shared_memory_size != 0U || program.info.uses_quad_shuffles ||
        program.info.uses_fswzadd ||
        mesh_info.max_vertices == 0U || mesh_info.max_primitives == 0U ||
        HasExternalMeshWrites(program.info) || mesh_fallback_shared_warp ||
        (!runtime_info.mesh_fallback_task && !W62MeshOptEnabled()) ||
        !profile.SupportsSubgroupStage(Stage::Compute) || !profile.support_vote ||
        !profile.support_subgroup_arithmetic || wg_x > profile.min_subgroup_size) {
        return false;
    }
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::IsbeReadOutput) {
                return false;
            }
        }
    }
    if (mesh_info.fallback_lines_filtered && mesh_info.fallback_vertex_lines.empty()) {
        return false;
    }
    const u32 record_lines{mesh_info.fallback_lines_filtered
                               ? static_cast<u32>(mesh_info.fallback_vertex_lines.size())
                               : static_cast<u32>(mesh_info.vertex_lines.size())};
    if (record_lines == 0U) {
        return false;
    }
    const DirectOutPreds preds{
        .can_lane = profile.SupportsSubgroupStage(program.stage),
        .can_mask = program.info.uses_subgroup_mask && profile.SupportsSubgroupStage(program.stage),
        .can_local = program.info.uses_local_invocation_id,
        .can_wg = true,
        .can_inv = program.info.uses_invocation_id,
        .pre = nullptr,
    };
    DirectOutAnalysis analysis;
    return AnalyzeMeshDirectOut(program, record_lines, preds, analysis);
}

bool EmitContext::TryInitMeshDirectOut(const IR::Program& program, u32 record_lines) {
    if (!profile.support_mesh_direct_out || !mesh_fb_opt || !mesh_fallback ||
        stage != Stage::Mesh || record_lines == 0U) {
        return false;
    }
    const u32 max_direct_threads{
        (Shader::W96VsVaryingF16AndMeshEnabled() && profile.min_subgroup_size >= 64U) ? 64U : 32U};
    if (static_cast<MeshFallbackLayout>(runtime_info.mesh_fallback_layout) !=
            MeshFallbackLayout::Indexed ||
        !mesh_info.primitive_lines.empty() || mesh_has_isbe_read_output ||
        mesh_threads == 0U || mesh_threads > max_direct_threads || warp_shared ||
        (!Shader::W99MeshFallbackOptEnabled() && Sirit::ValidId(mesh_payload)) ||
        !MeshSingleSubgroupBroadcast() || !MeshSingleSubgroupMaxV() ||
        mesh_info.max_vertices == 0U || mesh_info.max_primitives == 0U ||
        !Sirit::ValidId(workgroup_id)) {
        return false;
    }
    if (mesh_info.fallback_lines_filtered && mesh_info.fallback_vertex_lines.empty()) {
        return false;
    }
    const DirectOutPreds preds{
        .can_lane = !warp_shared && profile.SupportsSubgroupStage(stage) &&
                    Sirit::ValidId(subgroup_local_invocation_id),
        .can_mask = !warp_shared && profile.SupportsSubgroupStage(stage) &&
                    Sirit::ValidId(subgroup_mask_eq),
        .can_local = Sirit::ValidId(local_invocation_id),
        .can_wg = Sirit::ValidId(workgroup_id),
        .can_inv = Sirit::ValidId(invocation_id),
        .pre = nullptr,
    };
    DirectOutAnalysis analysis;
    if (!AnalyzeMeshDirectOut(program, record_lines, preds, analysis)) {
        mesh_direct_vertex_sites.clear();
        mesh_direct_pre_reconverge_insts.clear();
        mesh_direct_resolved_attrs.clear();
        mesh_direct_has_loop_sites = false;
        mesh_direct_conservative_max_v = false;
        return false;
    }
    mesh_direct_vertex_sites = std::move(analysis.sites);
    mesh_direct_has_loop_sites = analysis.has_loop_sites;
    mesh_direct_conservative_max_v = analysis.use_conservative_max_v;
    if (mesh_direct_has_loop_sites) {
        Shader::GetW84cShaderStats().mesh_loop_direct.fetch_add(1, std::memory_order_relaxed);
    }
    if (mesh_direct_conservative_max_v) {
        Shader::GetW86S3Stats().mesh_cons_direct.fetch_add(1, std::memory_order_relaxed);
    }
    mesh_direct_pre_reconverge_insts = std::move(analysis.pre_insts);
    mesh_direct_resolved_attrs = std::move(analysis.resolved_attrs);
    mesh_direct_reconverge_block = analysis.reconverge_block;
    mesh_direct_reconverge_at_block_entry = analysis.at_block_entry;
    mesh_line_remap = std::move(analysis.line_remap);
    return true;
}

void EmitContext::DefineMesh(const IR::Program& program) {
    if (stage != Stage::Task && stage != Stage::Mesh) {
        return;
    }
    mesh_fallback = runtime_info.mesh_fallback;
    mesh_fb_opt = mesh_fallback && MeshFbOptEnvEnabled();
    if (!mesh_fallback) {
        AddExtension("SPV_EXT_mesh_shader");
        AddCapability(spv::Capability::MeshShadingEXT);
    }
    mesh_info = program.mesh;
    mesh_threads = program.workgroup_size[0];
    DefineSharedWarp();
    // The task's output region, which its mesh workgroups read as their input region.
    // Length uses a signed constant so Sirit will not alias Workgroup/TaskPayloadWorkgroupEXT
    // arrays with ArrayStride-decorated block arrays such as ResolutionInfo's u32[4].
    const Id payload_type{TypeArray(U32[1], SConst(static_cast<s32>(mesh_info.payload_words)))};
    if (mesh_fallback) {
        // Workgroup memory still holds the stage buffer while the program runs; the epilogue copies it out. The map
        // and record buffers live in the pushed fallback buffers, one slot a workgroup. A mesh program with no task
        // reads the workgroup index from its own payload, as NVN's hardware provides it.
        const Id wg_pointer{TypePointer(spv::StorageClass::Workgroup, U32[1])};
        if (stage == Stage::Task || (!runtime_info.mesh_fallback_task && !W62MeshOptEnabled())) {
            mesh_payload = DefineVariable(*this, payload_type, std::nullopt, spv::StorageClass::Workgroup);
            Name(mesh_payload, "isbe_payload");
            mesh_payload_u32 = wg_pointer;
        }
        if (stage == Stage::Task) {
            if (!(W62MeshOptEnabled() && MeshSingleSubgroupBroadcast())) {
                mesh_fallback_base =
                    DefineVariable(*this, U32[1], std::nullopt, spv::StorageClass::Workgroup);
                Name(mesh_fallback_base, "isbe_fallback_base");
            }
            return;
        }
    } else {
        mesh_payload = DefineVariable(*this, payload_type, std::nullopt,
                                      spv::StorageClass::TaskPayloadWorkgroupEXT);
        Name(mesh_payload, "task_payload");
        mesh_payload_u32 = TypePointer(spv::StorageClass::TaskPayloadWorkgroupEXT, U32[1]);
        if (stage == Stage::Task) {
            return;
        }
    }
    // Output attribute region: groups of 32 vertices, then groups of 32 primitives, one 32-word
    // line per attribute. The map region keeps one map byte per word (or 4 packed bytes per word
    // when mesh_map_packed is enabled).
    mesh_has_isbe_read_output = false;
    bool all_isbe_writes_resolved = true;
    if (mesh_fb_opt) {
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                const IR::Opcode op{inst.GetOpcode()};
                if (op == IR::Opcode::IsbeReadOutput) {
                    mesh_has_isbe_read_output = true;
                } else if (op == IR::Opcode::IsbeWriteAttribute) {
                    if (!TryResolveMeshVertexLine(inst.Arg(0), program.mesh, mesh_threads)
                             .has_value()) {
                        all_isbe_writes_resolved = false;
                    }
                }
            }
        }
    }
    const auto asked_layout = static_cast<MeshFallbackLayout>(runtime_info.mesh_fallback_layout);
    const bool layout_compact_ok =
        (asked_layout == MeshFallbackLayout::Packed4 ||
         asked_layout == MeshFallbackLayout::Indexed) &&
        (mesh_info.primitive_lines.empty() || Shader::W91MeshDeadAttrEnabled() ||
         Shader::W90MeshPack2FixedEnabled());
    mesh_attributes_compacted = mesh_fb_opt && layout_compact_ok &&
                                mesh_info.fallback_lines_filtered &&
                                !mesh_has_isbe_read_output && all_isbe_writes_resolved &&
                                !mesh_info.fallback_vertex_lines.empty() &&
                                mesh_info.fallback_vertex_lines.size() <
                                    mesh_info.vertex_lines.size();
    if (mesh_attributes_compacted) {
        mesh_line_remap.assign(mesh_info.vertex_lines.size(), ~0U);
        for (u32 rec_line = 0; rec_line < static_cast<u32>(mesh_info.fallback_vertex_lines.size());
             ++rec_line) {
            mesh_line_remap[mesh_info.fallback_vertex_lines[rec_line]] = rec_line;
        }
    }
    const u32 vertex_lines{mesh_attributes_compacted
                               ? static_cast<u32>(mesh_info.fallback_vertex_lines.size())
                               : static_cast<u32>(mesh_info.vertex_lines.size())};
    if (TryInitMeshDirectOut(program, vertex_lines)) {
        mesh_direct_out = true;
        const bool allow_mesh_pack2{
            profile.support_mesh_pack2 ||
            (Shader::W97FallbackMegaBurstEnabled() && profile.support_mesh_direct_out &&
             !runtime_info.mesh_fallback_task)};
        mesh_pack2 = allow_mesh_pack2 &&
                     profile.warp_size_potentially_larger_than_guest &&
                     profile.min_subgroup_size >= 64U &&
                     profile.max_subgroup_size >= 64U &&
                     program.shared_memory_size == 0U &&
                     !uses_shfl_transpose_lds &&
                     !program.info.uses_quad_shuffles &&
                     !program.info.uses_fswzadd &&
                     !HasExternalMeshWrites(program.info) &&
                     runtime_info.mesh_fallback && stage == Stage::Mesh &&
                     (Shader::W166MeshPack2SafeEnabled()
                          ? (program.workgroup_size[0] == 32U && program.workgroup_size[1] == 1U &&
                             program.workgroup_size[2] == 1U)
                          : (mesh_threads > 0U && mesh_threads <= 32U)) &&
                     Sirit::ValidId(subgroup_local_invocation_id);
        if (mesh_pack2) {
            Shader::GetW88Stats().mesh_pack2_progs.fetch_add(1, std::memory_order_relaxed);
            if (Shader::W90MeshPack2FixedEnabled()) {
                Shader::GetW90ShaderStats().mesh_pack2_w90.fetch_add(1, std::memory_order_relaxed);
            }
        }
        mesh_attributes_compacted = mesh_info.fallback_lines_filtered &&
                                    vertex_lines < static_cast<u32>(mesh_info.vertex_lines.size());
        DefineMeshDirectOutFunctions(*this);
        return;
    }
    const u32 primitive_lines{static_cast<u32>(mesh_info.primitive_lines.size())};
    mesh_primitive_base = Common::DivCeil(mesh_info.max_vertices, 32U) * vertex_lines * 32;
    mesh_attribute_words = (std::max)(
        mesh_primitive_base + Common::DivCeil(mesh_info.max_primitives, 32U) * primitive_lines * 32,
        4U);
    // Whole blocks of 32 primitives, as the attributes: the program writes the index bytes of every primitive block, lanes past
    // max_primitives too (a count of 0 wraps its min(count - 1, lane) to every lane). Sized to max_primitives, those writes were
    // clamped onto the last byte, the last primitive's last corner: with 126 primitives (most of the game's) a stray vertex, flashing
    // triangles over ForestFolk's foliage and ground (as nxnative found: "primitive index bytes for every primitive block")
    mesh_map_bytes = 4 + mesh_info.Corners() * Common::DivCeil(mesh_info.max_primitives, 32U) * 32;
    mesh_map_words = Common::DivCeil(mesh_map_bytes, 4U);
    mesh_shared_u32 = TypePointer(spv::StorageClass::Workgroup, U32[1]);
    mesh_shared_u32x4 = TypePointer(spv::StorageClass::Workgroup, U32[4]);
    // (claysong, mma_layout.h mesh_fallback_global_attributes) the region in a slot of the records buffer's pool, where it fits one
    const u32 slot_bytes{(mesh_attribute_words * 4 + 255) & ~255U};
    static const bool smart_lm = [] {
        const char* e = std::getenv("RX_VK_MESH_SMART_LM");
#ifdef __ANDROID__
        return !e || std::atoi(e) != 0;
#else
        return e && std::atoi(e) != 0;
#endif
    }();
    constexpr u32 kSmartLmLimitBytes = 28672U;
    const u32 attr_bytes{mesh_attribute_words * 4U};
    const u32 unpacked_map_bytes{(mesh_map_bytes / 4U) * 16U};
    const u32 payload_bytes{(mesh_fallback && !runtime_info.mesh_fallback_task && Sirit::ValidId(mesh_payload))
                                ? mesh_info.payload_words * 4U
                                : 0U};
    const u32 shared_warp_bytes{warp_shared ? warp_word_count * 4U : 0U};
    const u32 user_shared_bytes{(program.shared_memory_size + 15U) & ~15U};
    const u32 unpacked_total_shared_bytes{
        attr_bytes + unpacked_map_bytes + payload_bytes + shared_warp_bytes + user_shared_bytes + 64U};
    const u32 pack_map_limit{Shader::W82VgprMeshSpillEnabled() ? 16384U : kSmartLmLimitBytes};
    const bool packed_by_16k{Shader::W82VgprMeshSpillEnabled() && mesh_fb_opt &&
                             unpacked_total_shared_bytes > 16384U &&
                             unpacked_total_shared_bytes <= kSmartLmLimitBytes};
    mesh_map_packed = mesh_fb_opt && (Shader::W99MeshFallbackOptEnabled() ||
                                      unpacked_total_shared_bytes > pack_map_limit);
    if (packed_by_16k) {
        Shader::GetW82VgprStats().mesh_map16k.fetch_add(1, std::memory_order_relaxed);
    }
    const u32 map_bytes{mesh_map_packed ? mesh_map_words * 4U : unpacked_map_bytes};
    const u32 total_shared_bytes{attr_bytes + map_bytes + payload_bytes + shared_warp_bytes + user_shared_bytes + 64U};
    const bool spill_to_global = !smart_lm || total_shared_bytes > kSmartLmLimitBytes;
    mesh_attributes_global = mesh_fallback && stage == Stage::Mesh && mesh_fallback_global_attributes &&
                             spill_to_global && slot_bytes <= MESH_FALLBACK_POOL_SLOT_BYTES;
    if (!mesh_attributes_global) {
        mesh_attributes = DefineVariable(*this, TypeArray(U32[4], Const(mesh_attribute_words / 4)),
                                         std::nullopt, spv::StorageClass::Workgroup);
        Name(mesh_attributes, "isbe_attributes");
    }
    if (mesh_map_packed) {
        mesh_map = DefineVariable(*this, TypeArray(U32[1], SConst(static_cast<s32>(mesh_map_words))),
                                  std::nullopt, spv::StorageClass::Workgroup);
    } else {
        mesh_map = DefineVariable(*this, TypeArray(U32[4], Const(mesh_map_bytes / 4)), std::nullopt,
                                  spv::StorageClass::Workgroup);
    }
    Name(mesh_map, "isbe_map");
    mesh_primitive_count =
        DefineVariable(*this, U32[1], std::nullopt, spv::StorageClass::Workgroup);
    Name(mesh_primitive_count, "isbe_primitive_count");
    if (mesh_fallback) {
        if (!(W62MeshOptEnabled() && MeshSingleSubgroupBroadcast())) {
            mesh_fallback_base =
                DefineVariable(*this, U32[1], std::nullopt, spv::StorageClass::Workgroup);
            Name(mesh_fallback_base, "isbe_fallback_base");
            mesh_fallback_index_base =
                DefineVariable(*this, U32[1], std::nullopt, spv::StorageClass::Workgroup);
            Name(mesh_fallback_index_base, "isbe_fallback_index_base");
        }
        if (!(W62MeshOptEnabled() && MeshSingleSubgroupMaxV())) {
            mesh_fallback_max_v =
                DefineVariable(*this, U32[1], std::nullopt, spv::StorageClass::Workgroup);
            Name(mesh_fallback_max_v, "isbe_fallback_max_v");
        }
    }

    if (mesh_attributes_global) {
        mesh_attribute_slot_bytes = slot_bytes;
        const bool single_sg_claim{MeshSingleSubgroupBroadcast()};
        if (!single_sg_claim) {
            mesh_attribute_ticket_shared =
                DefineVariable(*this, U32[1], std::nullopt, spv::StorageClass::Workgroup);
            Name(mesh_attribute_ticket_shared, "isbe_attribute_ticket");
        }
        // (thread 0 takes the next ticket, waits until the slot's holder a pool's length of tickets before has handed it on, and
        // leaves the ticket in the workgroup word (or broadcasts via subgroup when single_sg_claim). In a function of its own:
        // the prologue must not branch, its block is a phi predecessor of later ones.)
        const Id function_type{single_sg_claim ? TypeFunction(U32[1]) : TypeFunction(void_id, U32[1])};
        mesh_attribute_claim = OpFunction(single_sg_claim ? U32[1] : void_id,
                                          spv::FunctionControlMask::MaskNone, function_type);
        Name(mesh_attribute_claim, "isbe_attribute_claim");
        const Id local{single_sg_claim ? Id{} : OpFunctionParameter(U32[1])};
        AddLabel();
        const Id waited{AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]), spv::StorageClass::Function)};
        const Id ticket_local{single_sg_claim
                                  ? AddLocalVariable(TypePointer(spv::StorageClass::Function, U32[1]),
                                                     spv::StorageClass::Function)
                                  : Id{}};
        if (single_sg_claim) {
            OpStore(ticket_local, u32_zero_value);
        }
        const Id records{OpLoad(U64, OpAccessChain(TypePointer(spv::StorageClass::PushConstant, U64), rescaling_push_constants,
                                                   Const(mesh_fallback_records_member_index)))};
        const Id pool{MeshFallbackAttrPoolBase(records)};
        const auto pool_word = [&](Id word) {
            return MeshFallbackWord(OpIAdd(U64, pool, OpUConvert(U64, OpShiftLeftLogical(U32[1], word, Const(2U)))));
        };
        const Id device{Const(static_cast<u32>(spv::Scope::Device))};
        const Id subgroup{single_sg_claim ? Const(static_cast<u32>(spv::Scope::Subgroup)) : Id{}};
        const Id first_label{OpLabel()};
        const Id end_label{OpLabel()};
        const Id is_first{single_sg_claim ? OpGroupNonUniformElect(U1, subgroup)
                                          : OpIEqual(U1, local, u32_zero_value)};   // (before the merge: it must stand right before its branch)
        OpSelectionMerge(end_label, spv::SelectionControlMask::MaskNone);
        OpBranchConditional(is_first, first_label, end_label);
        AddLabel(first_label);
        const Id ticket{OpAtomicIAdd(U32[1], pool_word(u32_zero_value), device, u32_zero_value, Const(1U))};
        const Id slot{OpBitwiseAnd(U32[1], ticket, Const(MESH_FALLBACK_POOL_SLOTS - 1))};
        const Id generation{OpShiftRightLogical(U32[1], ticket, Const(MESH_FALLBACK_POOL_SLOT_SHIFT))};
        const Id slot_word{pool_word(OpIAdd(U32[1], slot, Const(1U)))};
        OpStore(waited, u32_zero_value);
        const Id header{OpLabel()};
        const Id body{OpLabel()};
        const Id next{OpLabel()};
        const Id done{OpLabel()};
        OpBranch(header);
        AddLabel(header);
        OpLoopMerge(done, next, spv::LoopControlMask::DontUnroll);
        OpBranch(body);
        AddLabel(body);
        const Id seen{OpAtomicLoad(U32[1], slot_word, device, u32_zero_value)};
        const Id count{OpLoad(U32[1], waited)};
        const Id go{OpLogicalOr(U1, OpIEqual(U1, seen, generation), OpUGreaterThanEqual(U1, count, Const(MESH_FALLBACK_POOL_WAIT)))};
        OpBranchConditional(go, done, next);
        AddLabel(next);
        OpStore(waited, OpIAdd(U32[1], count, Const(1U)));
        OpBranch(header);
        AddLabel(done);
        if (MeshFallbackCounters()) {
            const Id gave_up{OpUGreaterThanEqual(U1, OpLoad(U32[1], waited), Const(MESH_FALLBACK_POOL_WAIT))};
            const Id counted{OpLabel()};
            const Id told{OpLabel()};
            OpSelectionMerge(told, spv::SelectionControlMask::MaskNone);
            OpBranchConditional(gave_up, counted, told);
            AddLabel(counted);
            OpAtomicIAdd(U32[1], MeshFallbackWarpCounter(WARP_COUNTER_POOL_WAITS), device, u32_zero_value, Const(1U));
            OpBranch(told);
            AddLabel(told);
        }
        if (single_sg_claim) {
            OpStore(ticket_local, ticket);
        } else {
            OpStore(mesh_attribute_ticket_shared, ticket);
        }
        OpBranch(end_label);
        AddLabel(end_label);
        if (single_sg_claim) {
            const Id bcast{OpGroupNonUniformBroadcastFirst(U32[1], subgroup, OpLoad(U32[1], ticket_local))};
            OpReturnValue(bcast);
        } else {
            OpReturn();
        }
        OpFunctionEnd();
    }

    if (mesh_fallback) {
        return;   // (no mesh outputs here: the epilogue writes records)
    }

    const Id vertex_count{Const(mesh_info.max_vertices)};
    const Id primitive_count{Const(mesh_info.max_primitives)};
    const u32 corners{mesh_info.Corners()};
    mesh_primitive_indices =
        DefineVariable(*this, TypeArray(U32[corners], primitive_count),
                       corners == 1   ? spv::BuiltIn::PrimitivePointIndicesEXT
                       : corners == 2 ? spv::BuiltIn::PrimitiveLineIndicesEXT
                                      : spv::BuiltIn::PrimitiveTriangleIndicesEXT,
                       spv::StorageClass::Output);
    std::array<Id, IR::NUM_GENERICS> generics[2]{};
    Id point_size{}, primitive_layer{}, primitive_viewport{}, primitive_id_output{};
    const auto per_primitive_builtin = [&](Id& variable, spv::BuiltIn builtin) {
        if (!Sirit::ValidId(variable)) {
            variable = DefineVariable(*this, TypeArray(U32[1], primitive_count), builtin,
                                      spv::StorageClass::Output);
            Decorate(variable, spv::Decoration::PerPrimitiveEXT);
        }
        return MeshLineTarget{variable, ~0U, false};
    };
    const auto target = [&](u32 line, bool per_primitive) -> MeshLineTarget {
        const IR::Attribute attribute{line};
        if (IR::IsGeneric(attribute)) {
            const u32 index{IR::GenericAttributeIndex(attribute)};
            const u32 elem{IR::GenericAttributeElement(attribute)};
            if (runtime_info.pack_varyings) {
                const VaryingSlot& slot = runtime_info.packed_varyings[index * 4 + elem];
                if (slot.location >= 32) {
                    return {};
                }
                Id& variable{packed_output_vars[slot.location]};
                if (!Sirit::ValidId(variable)) {
                    variable = DefineVariable(
                        *this, TypeArray(F32[4], per_primitive ? primitive_count : vertex_count),
                        std::nullopt, spv::StorageClass::Output);
                    Decorate(variable, spv::Decoration::Location, static_cast<u32>(slot.location));
                    if (per_primitive) {
                        Decorate(variable, spv::Decoration::PerPrimitiveEXT);
                    }
                }
                if (!per_primitive && elem == 3) {
                    packed_output_alpha_mask[slot.location] |= (1u << slot.component);
                }
                return {variable, slot.component, true};
            }
            Id& variable{generics[per_primitive][index]};
            if (!Sirit::ValidId(variable)) {
                variable = DefineVariable(
                    *this, TypeArray(F32[4], per_primitive ? primitive_count : vertex_count),
                    std::nullopt, spv::StorageClass::Output);
                Decorate(variable, spv::Decoration::Location, index);
                if (per_primitive) {
                    Decorate(variable, spv::Decoration::PerPrimitiveEXT);
                }
            }
            return {variable, elem, true};
        }
        if (per_primitive) {
            switch (attribute) {
            case IR::Attribute::PrimitiveId:
                return per_primitive_builtin(primitive_id_output, spv::BuiltIn::PrimitiveId);
            case IR::Attribute::Layer:
                return per_primitive_builtin(primitive_layer, spv::BuiltIn::Layer);
            case IR::Attribute::ViewportIndex:
                return per_primitive_builtin(primitive_viewport, spv::BuiltIn::ViewportIndex);
            default:
                return {};
            }
        }
        switch (attribute) {
        case IR::Attribute::PositionX:
        case IR::Attribute::PositionY:
        case IR::Attribute::PositionZ:
        case IR::Attribute::PositionW:
            if (!Sirit::ValidId(output_position)) {
                output_position = DefineVariable(*this, TypeArray(F32[4], vertex_count),
                                                 spv::BuiltIn::Position, spv::StorageClass::Output);
                if (position_invariant) Decorate(output_position, spv::Decoration::Invariant);   // (amd-fix, mma_layout.h)
            }
            return {output_position,
                    static_cast<u32>(attribute) - static_cast<u32>(IR::Attribute::PositionX), true};
        case IR::Attribute::PointSize:
            if (!Sirit::ValidId(point_size)) {
                point_size = DefineVariable(*this, TypeArray(F32[1], vertex_count),
                                            spv::BuiltIn::PointSize, spv::StorageClass::Output);
            }
            return {point_size, ~0U, true};
        default:
            return {}; // per-primitive values in vertex lines have no vertex output
        }
    };
    for (const u32 line : mesh_info.vertex_lines) {
        mesh_vertex_targets.push_back(target(line, false));
    }
    // (claysong) A component of a generic output no line writes was undefined at the fragment stage (the console's: 0, and 1 for .w,
    // as the vertex stage's defaults here). The foliage is drawn by mesh programs: neon plants
    {
        if (runtime_info.pack_varyings) {
            std::array<u32, 32> written{};
            for (const u32 line : mesh_info.vertex_lines) {
                const IR::Attribute attribute{line};
                if (IR::IsGeneric(attribute)) {
                    const VaryingSlot& slot =
                        runtime_info.packed_varyings[IR::GenericAttributeIndex(attribute) * 4 +
                                                     IR::GenericAttributeElement(attribute)];
                    if (slot.location < 32) {
                        written[slot.location] |= 1U << slot.component;
                    }
                }
            }
            for (u32 loc = 0; loc < 32; ++loc) {
                if (Sirit::ValidId(packed_output_vars[loc]) && written[loc] != 0xF) {
                    mesh_vertex_defaults.push_back(
                        {packed_output_vars[loc], 0xFU & ~written[loc], packed_output_alpha_mask[loc]});
                }
            }
        } else {
            std::array<u32, IR::NUM_GENERICS> written{};
            for (const u32 line : mesh_info.vertex_lines) {
                const IR::Attribute attribute{line};
                if (IR::IsGeneric(attribute)) {
                    written[IR::GenericAttributeIndex(attribute)] |= 1U << IR::GenericAttributeElement(attribute);
                }
            }
            for (u32 index = 0; index < IR::NUM_GENERICS; ++index) {
                if (Sirit::ValidId(generics[0][index]) && written[index] != 0xF) {
                    mesh_vertex_defaults.push_back({generics[0][index], 0xFU & ~written[index]});
                }
            }
        }
    }
    for (const u32 line : mesh_info.primitive_lines) {
        mesh_primitive_targets.push_back(target(line, true));
    }
}

void EmitContext::DefineOutputs(const IR::Program& program) {
    const Info& info{program.info};
    if (stage == Stage::Task || stage == Stage::Mesh) {
        return; // DefineMesh
    }
    const std::optional<u32> invocations{program.invocations};
    if (runtime_info.convert_depth_mode || info.stores.AnyComponent(IR::Attribute::PositionX) ||
        stage == Stage::VertexB) {
        output_position = DefineOutput(*this, F32[4], invocations, spv::BuiltIn::Position);
        if (position_invariant || runtime_info.invariant_position)
            Decorate(output_position, spv::Decoration::Invariant);   // (amd-fix, mma_layout.h, W82-RAD-1)
    }
    if (stage == Stage::VertexB && runtime_info.batch_id_location >= 0) {
        const Id ptr_type{TypePointer(spv::StorageClass::Output, U32[1])};
        batch_id_var = AddGlobalVariable(ptr_type, spv::StorageClass::Output);
        Decorate(batch_id_var, spv::Decoration::Location,
                 static_cast<u32>(runtime_info.batch_id_location));
        Decorate(batch_id_var, spv::Decoration::Flat);
        Name(batch_id_var, "out_batch_id");
        interfaces.push_back(batch_id_var);
    }
    if (stage == Stage::VertexB && runtime_info.batch_layer_slot != 0xFFu) {
        batch_output_layer = DefineOutput(*this, S32[1], invocations, spv::BuiltIn::Layer);
        Name(batch_output_layer, "out_batch_layer");
    }
    if (info.stores[IR::Attribute::PointSize] || runtime_info.fixed_state_point_size) {
        if (stage == Stage::Fragment) {
            throw NotImplementedException("Storing PointSize in fragment stage");
        }
        output_point_size = DefineOutput(*this, F32[1], invocations, spv::BuiltIn::PointSize);
    }
    if (info.stores.ClipDistances()) {
        if (stage == Stage::Fragment) {
            throw NotImplementedException("Storing ClipDistance in fragment stage");
        }
        if (profile.max_user_clip_distances > 0) {
            const u32 used{(std::min)(profile.max_user_clip_distances, 8u)};
            const std::array<Id, 8> zero{f32_zero_value, f32_zero_value, f32_zero_value,
                                         f32_zero_value, f32_zero_value, f32_zero_value,
                                         f32_zero_value, f32_zero_value};
            const Id type{TypeArray(F32[1], Const(used))};
            const Id initializer{ConstantComposite(type, std::span(zero).subspan(0, used))};
            clip_distances =
                DefineOutput(*this, type, invocations, spv::BuiltIn::ClipDistance, initializer);
        }
    }
    if (info.stores[IR::Attribute::Layer] &&
        (profile.support_viewport_index_layer_non_geometry || stage == Stage::Geometry)) {
        if (stage == Stage::Fragment) {
            throw NotImplementedException("Storing Layer in fragment stage");
        }
        layer = DefineOutput(*this, U32[1], invocations, spv::BuiltIn::Layer);
    }
    if (info.stores[IR::Attribute::ViewportIndex] &&
        (profile.support_viewport_index_layer_non_geometry || stage == Stage::Geometry)) {
        if (stage == Stage::Fragment) {
            throw NotImplementedException("Storing ViewportIndex in fragment stage");
        }
        viewport_index = DefineOutput(*this, U32[1], invocations, spv::BuiltIn::ViewportIndex);
    }
    if (info.stores[IR::Attribute::ViewportMask] && profile.support_viewport_mask) {
        viewport_mask = DefineOutput(*this, TypeArray(U32[1], Const(1u)), std::nullopt,
                                     spv::BuiltIn::ViewportMaskNV);
    }
    if (stage != Stage::Fragment && runtime_info.pack_varyings) {
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            for (u32 elem = 0; elem < 4; ++elem) {
                if (!info.stores[IR::Attribute::Generic0X + index * 4 + elem]) {
                    continue;
                }
                const VaryingSlot& slot = runtime_info.packed_varyings[index * 4 + elem];
                if (slot.location >= 32) {
                    continue;
                }
                if (!Sirit::ValidId(packed_output_vars[slot.location])) {
                    const Id id{DefineOutput(*this, F32[4], invocations)};
                    Decorate(id, spv::Decoration::Location, static_cast<u32>(slot.location));
                    Name(id, fmt::format("out_p{}", slot.location));
                    packed_output_vars[slot.location] = id;
                }
                if (elem == 3) {
                    packed_output_alpha_mask[slot.location] |= (1u << slot.component);
                }
                if (runtime_info.noperspective_outputs.test(index)) {
                    packed_noperspective_slots.set(slot.location);
                }
                if (runtime_info.per_primitive_generics.test(index)) {
                    packed_flat_outputs.set(slot.location);
                }
            }
        }
    } else {
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            if (info.stores.Generic(index)) {
                DefineGenericOutput(*this, index, invocations);
            }
        }
    }
    switch (stage) {
    case Stage::TessellationControl:
        if (info.stores_tess_level_outer) {
            const Id type{TypeArray(F32[1], Const(4U))};
            output_tess_level_outer =
                DefineOutput(*this, type, std::nullopt, spv::BuiltIn::TessLevelOuter);
            Decorate(output_tess_level_outer, spv::Decoration::Patch);
        }
        if (info.stores_tess_level_inner) {
            const Id type{TypeArray(F32[1], Const(2U))};
            output_tess_level_inner =
                DefineOutput(*this, type, std::nullopt, spv::BuiltIn::TessLevelInner);
            Decorate(output_tess_level_inner, spv::Decoration::Patch);
        }
        for (size_t index = 0; index < info.uses_patches.size(); ++index) {
            if (!info.uses_patches[index]) {
                continue;
            }
            const Id id{DefineOutput(*this, F32[4], std::nullopt)};
            Decorate(id, spv::Decoration::Patch);
            Decorate(id, spv::Decoration::Location, static_cast<u32>(index));
            patches[index] = id;
        }
        break;
    case Stage::Fragment:
        for (u32 index = 0; index < 8; ++index) {
            const bool need_dual_source = runtime_info.dual_source_blend && index <= 1;
            if (!need_dual_source && !info.stores_frag_color[index] &&
                !profile.need_declared_frag_colors) {
                continue;
            }
            const Id type{GetAttributeType(*this, runtime_info.color_output_types[index])};
            frag_color[index] = DefineOutput(*this, type, std::nullopt);
            // Correct mapping for dual-source blending
            if (runtime_info.dual_source_blend && index <= 1) {
                Decorate(frag_color[index], spv::Decoration::Location, 0u);
                Decorate(frag_color[index], spv::Decoration::Index, index);
                Name(frag_color[index], index == 0 ? "frag_color0" : "frag_color0_secondary");
            } else {
                Decorate(frag_color[index], spv::Decoration::Location, index);
                Name(frag_color[index], fmt::format("frag_color{}", index));
            }
        }
        if (info.stores_frag_depth) {
            frag_depth = DefineOutput(*this, F32[1], std::nullopt);
            Decorate(frag_depth, spv::Decoration::BuiltIn, spv::BuiltIn::FragDepth);
        }
        if (info.stores_sample_mask) {
            const Id array_type{TypeArray(U32[1], Const(1U))};
            sample_mask = DefineOutput(*this, array_type, std::nullopt);
            Decorate(sample_mask, spv::Decoration::BuiltIn, spv::BuiltIn::SampleMask);
        }
        break;
    default:
        break;
    }
}

} // namespace Shader::Backend::SPIRV
