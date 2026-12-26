// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <bit>
#include <cstdlib>
#include <tuple>
#include <utility>

#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/mma_layout.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"

namespace Shader::Backend::SPIRV {
namespace {
template <typename... Args>
Id AttrPointer(EmitContext& ctx, Id pointer_type, Id vertex, Id base, Args&&... args) {
    switch (ctx.stage) {
    case Stage::TessellationControl:
    case Stage::TessellationEval:
    case Stage::Geometry:
        return ctx.OpAccessChain(pointer_type, base, vertex, std::forward<Args>(args)...);
    default:
        return ctx.OpAccessChain(pointer_type, base, std::forward<Args>(args)...);
    }
}

template <typename... Args>
Id OutputAccessChain(EmitContext& ctx, Id result_type, Id base, Args&&... args) {
    if (ctx.stage == Stage::TessellationControl) {
        const Id invocation_id{ctx.OpLoad(ctx.U32[1], ctx.invocation_id)};
        return ctx.OpAccessChain(result_type, base, invocation_id, std::forward<Args>(args)...);
    } else {
        return ctx.OpAccessChain(result_type, base, std::forward<Args>(args)...);
    }
}

struct OutAttr {
    OutAttr(Id pointer_) : pointer{pointer_} {}
    OutAttr(Id pointer_, Id type_) : pointer{pointer_}, type{type_} {}

    Id pointer{};
    Id type{};
};

std::optional<OutAttr> OutputAttrPointer(EmitContext& ctx, IR::Attribute attr) {
    if (IR::IsGeneric(attr)) {
        const u32 index{IR::GenericAttributeIndex(attr)};
        const u32 element{IR::GenericAttributeElement(attr)};
        if (ctx.stage != Stage::Fragment && ctx.runtime_info.pack_varyings) {
            const VaryingSlot& slot = ctx.runtime_info.packed_varyings[index * 4 + element];
            if (slot.location >= 32) {
                return std::nullopt;
            }
            const Id var = ctx.packed_output_vars[slot.location];
            if (!Sirit::ValidId(var)) {
                return std::nullopt;
            }
            return OutputAccessChain(ctx, ctx.output_f32, var, ctx.Const(static_cast<u32>(slot.component)));
        }
        const GenericElementInfo& info{ctx.output_generics.at(index).at(element)};
        if (info.num_components == 1) {
            return info.id;
        } else {
            const u32 index_element{element - info.first_element};
            const Id index_id{ctx.Const(index_element)};
            return OutputAccessChain(ctx, ctx.output_f32, info.id, index_id);
        }
    }

    switch (attr) {
    case IR::Attribute::PointSize:
        return ctx.output_point_size;
    case IR::Attribute::PositionX:
    case IR::Attribute::PositionY:
    case IR::Attribute::PositionZ:
    case IR::Attribute::PositionW: {
        const u32 element{static_cast<u32>(attr) % 4};
        const Id element_id{ctx.Const(element)};
        return OutputAccessChain(ctx, ctx.output_f32, ctx.output_position, element_id);
    }
    case IR::Attribute::ClipDistance0:
    case IR::Attribute::ClipDistance1:
    case IR::Attribute::ClipDistance2:
    case IR::Attribute::ClipDistance3:
    case IR::Attribute::ClipDistance4:
    case IR::Attribute::ClipDistance5:
    case IR::Attribute::ClipDistance6:
    case IR::Attribute::ClipDistance7: {
        const u32 base{static_cast<u32>(IR::Attribute::ClipDistance0)};
        const u32 index{static_cast<u32>(attr) - base};
        if (index >= ctx.profile.max_user_clip_distances) {
            LOG_WARNING(Shader, "Ignoring clip distance store {} >= {} supported", index,
                        ctx.profile.max_user_clip_distances);
            return std::nullopt;
        }
        const Id clip_num{ctx.Const(index)};
        return OutputAccessChain(ctx, ctx.output_f32, ctx.clip_distances, clip_num);
    }
    case IR::Attribute::Layer:
        if (ctx.profile.support_viewport_index_layer_non_geometry ||
            ctx.stage == Shader::Stage::Geometry) {
            return OutAttr{ctx.layer, ctx.U32[1]};
        }
        return std::nullopt;
    case IR::Attribute::ViewportIndex:
        if (!ctx.profile.support_multi_viewport) {
            LOG_WARNING(Shader, "Ignoring viewport index store on non-supporting driver");
            return std::nullopt;
        }
        if (ctx.profile.support_viewport_index_layer_non_geometry ||
            ctx.stage == Shader::Stage::Geometry) {
            return OutAttr{ctx.viewport_index, ctx.U32[1]};
        }
        return std::nullopt;
    case IR::Attribute::ViewportMask:
        if (!ctx.profile.support_viewport_mask) {
            return std::nullopt;
        }
        return OutAttr{ctx.OpAccessChain(ctx.output_u32, ctx.viewport_mask, ctx.u32_zero_value),
                       ctx.U32[1]};
    default:
        throw NotImplementedException("Read attribute {}", attr);
    }
}

Id LoadBatchRowId(EmitContext& ctx) {
    if (ctx.stage == Stage::Fragment && Sirit::ValidId(ctx.batch_id_var)) {
        const Id raw{ctx.OpLoad(ctx.U32[1], ctx.batch_id_var)};
        if (ctx.runtime_info.batch_mat_table_enabled) {
            return ctx.OpBitwiseAnd(ctx.U32[1], raw, ctx.Const(0xFFFFu));
        }
        return raw;
    }
    return ctx.OpLoad(ctx.U32[1], ctx.base_instance);
}

Id LoadBatchCbufSlot(EmitContext& ctx, u8 slot) {
    const u8 stride_words{ctx.runtime_info.batch_cbuf_stride_words >= 64
                              ? u8{64}
                              : (ctx.runtime_info.batch_cbuf_stride_words >= 32 ? u8{32} : u8{16})};
    if (slot >= stride_words) {
        return ctx.u32_zero_value;
    }
    const u32 shift_w{stride_words >= 64 ? 6U : (stride_words >= 32 ? 5U : 4U)};
    const Id bi{LoadBatchRowId(ctx)};
    const Id row_base{ctx.OpShiftLeftLogical(ctx.U32[1], bi, ctx.Const(shift_w))};
    const Id idx{slot ? ctx.OpIAdd(ctx.U32[1], row_base, ctx.Const(u32{slot})) : row_base};
    const Id ptr{
        ctx.OpAccessChain(ctx.storage_types.U32.element, ctx.batch_ssbo, ctx.u32_zero_value, idx)};
    return ctx.OpLoad(ctx.U32[1], ptr);
}

Id LoadBatchCbufWord(EmitContext& ctx, u32 word, bool is_second = false) {
    const auto& wmap = is_second ? ctx.runtime_info.batch_cbuf2_word_map
                                 : ctx.runtime_info.batch_cbuf_word_map;
    if (word >= wmap.size()) {
        return ctx.u32_zero_value;
    }
    return LoadBatchCbufSlot(ctx, wmap[word]);
}

Id LoadBatchVbBdaAttr(EmitContext& ctx, u32 index, u32 element) {
    const auto& ba = ctx.runtime_info.batch_vb_attrs[index];
    u32 num_comps = 0;
    bool is_f16 = false;
    switch (ba.fmt_kind) {
    case 1: case 21: case 25: num_comps = 1; break;
    case 2: case 9: case 10: case 17: case 18: case 22: case 26: num_comps = 2; break;
    case 3: case 23: case 27: num_comps = 3; break;
    case 4: case 7: case 8: case 11: case 12: case 13: case 14: case 15: case 16:
    case 19: case 20: case 24: case 28: case 29: case 30: num_comps = 4; break;
    case 5: num_comps = 2; is_f16 = true; break;
    case 6: num_comps = 4; is_f16 = true; break;
    default: break;
    }
    if (element >= num_comps) {
        return ctx.Const(element == 3 ? 1.0f : 0.0f);
    }
    const Id lo{LoadBatchCbufSlot(ctx, ba.bda_slot)};
    const Id hi{LoadBatchCbufSlot(ctx, static_cast<u8>(ba.bda_slot + 1))};
    const Id lo64{ctx.OpUConvert(ctx.U64, lo)};
    const Id hi64{ctx.OpShiftLeftLogical(ctx.U64, ctx.OpUConvert(ctx.U64, hi), ctx.Const(32U))};
    const Id stream_bda{ctx.OpBitwiseOr(ctx.U64, lo64, hi64)};

    Id addr{stream_bda};
    if (ba.vb_stride != 0) {
        const Id vidx64{ctx.OpUConvert(ctx.U64, ctx.OpLoad(ctx.U32[1], ctx.vertex_index))};
        const Id v_off{ctx.OpIMul(ctx.U64, vidx64, ctx.Constant(ctx.U64, static_cast<u64>(ba.vb_stride)))};
        addr = ctx.OpIAdd(ctx.U64, addr, v_off);
    }
    u64 elem_byte_off = 0;
    if (ba.fmt_kind <= 4 || (ba.fmt_kind >= 21 && ba.fmt_kind <= 28)) {
        elem_byte_off = static_cast<u64>(element) * 4ull;
    } else if (is_f16) {
        elem_byte_off = static_cast<u64>(element) * 2ull;
    } else if (ba.fmt_kind == 11 || ba.fmt_kind == 12 || ba.fmt_kind == 19 || ba.fmt_kind == 20) {
        elem_byte_off = static_cast<u64>(element >> 1) * 4ull;
    }
    const u64 byte_off = static_cast<u64>(ba.attr_offset) + elem_byte_off;
    if (byte_off != 0) {
        addr = ctx.OpIAdd(ctx.U64, addr, ctx.Constant(ctx.U64, byte_off));
    }
    const u32 align = ba.psb_align >= 4 ? 4u : 2u;
    if (is_f16) {
        const Id blk_ptr{ctx.OpConvertUToPtr(ctx.batch_psb_u16_block_ptr, addr)};
        const Id elem_ptr{ctx.OpAccessChain(ctx.batch_psb_u16_elem_ptr, blk_ptr, ctx.u32_zero_value)};
        const Id u16_val{ctx.OpLoad(ctx.U16, elem_ptr, spv::MemoryAccessMask::Aligned, align)};
        const Id u32_val{ctx.OpUConvert(ctx.U32[1], u16_val)};
        const Id f32x2{ctx.OpUnpackHalf2x16(ctx.F32[2], u32_val)};
        return ctx.OpCompositeExtract(ctx.F32[1], f32x2, 0u);
    }
    if (ba.fmt_kind >= 7) {
        const Id blk_ptr{ctx.OpConvertUToPtr(ctx.batch_psb_u32_block_ptr, addr)};
        const Id elem_ptr{ctx.OpAccessChain(ctx.batch_psb_u32_elem_ptr, blk_ptr, ctx.u32_zero_value)};
        const Id u32_val{ctx.OpLoad(ctx.U32[1], elem_ptr, spv::MemoryAccessMask::Aligned, 4u)};
        switch (ba.fmt_kind) {
        case 7: { // R8G8B8A8_UNORM
            const Id v4{ctx.OpUnpackUnorm4x8(ctx.F32[4], u32_val)};
            return ctx.OpCompositeExtract(ctx.F32[1], v4, element);
        }
        case 8: { // R8G8B8A8_SNORM
            const Id v4{ctx.OpUnpackSnorm4x8(ctx.F32[4], u32_val)};
            return ctx.OpCompositeExtract(ctx.F32[1], v4, element);
        }
        case 9:   // R16G16_UNORM
        case 11: { // R16G16B16A16_UNORM
            const Id v2{ctx.OpUnpackUnorm2x16(ctx.F32[2], u32_val)};
            return ctx.OpCompositeExtract(ctx.F32[1], v2, element & 1u);
        }
        case 10:  // R16G16_SNORM
        case 12: { // R16G16B16A16_SNORM
            const Id v2{ctx.OpUnpackSnorm2x16(ctx.F32[2], u32_val)};
            return ctx.OpCompositeExtract(ctx.F32[1], v2, element & 1u);
        }
        case 13: { // A2B10G10R10_UNORM_PACK32
            const u32 bit_off = (element < 3u) ? (element * 10u) : 30u;
            const u32 bit_cnt = (element < 3u) ? 10u : 2u;
            const float inv_max = (element < 3u) ? (1.0f / 1023.0f) : (1.0f / 3.0f);
            const Id ext{ctx.OpBitFieldUExtract(ctx.U32[1], u32_val, ctx.Const(bit_off), ctx.Const(bit_cnt))};
            return ctx.OpFMul(ctx.F32[1], ctx.OpConvertUToF(ctx.F32[1], ext), ctx.Const(inv_max));
        }
        case 14: { // A2B10G10R10_SNORM_PACK32 (Vulkan 3.9.1: max(c / (2^(b-1)-1), -1.0f))
            const u32 bit_off = (element < 3u) ? (element * 10u) : 30u;
            const u32 bit_cnt = (element < 3u) ? 10u : 2u;
            const Id ext{ctx.OpBitFieldSExtract(ctx.U32[1], u32_val, ctx.Const(bit_off), ctx.Const(bit_cnt))};
            Id fval{ctx.OpConvertSToF(ctx.F32[1], ext)};
            if (element < 3u) {
                fval = ctx.OpFMul(ctx.F32[1], fval, ctx.Const(1.0f / 511.0f));
            }
            return ctx.OpFMax(ctx.F32[1], fval, ctx.Const(-1.0f));
        }
        case 15: { // R8G8B8A8_USCALED
            const Id ext{ctx.OpBitFieldUExtract(ctx.U32[1], u32_val, ctx.Const(element * 8u), ctx.Const(8u))};
            return ctx.OpConvertUToF(ctx.F32[1], ext);
        }
        case 16: { // R8G8B8A8_SSCALED
            const Id ext{ctx.OpBitFieldSExtract(ctx.U32[1], u32_val, ctx.Const(element * 8u), ctx.Const(8u))};
            return ctx.OpConvertSToF(ctx.F32[1], ext);
        }
        case 17:   // R16G16_USCALED
        case 19: { // R16G16B16A16_USCALED
            const Id ext{ctx.OpBitFieldUExtract(ctx.U32[1], u32_val, ctx.Const((element & 1u) * 16u), ctx.Const(16u))};
            return ctx.OpConvertUToF(ctx.F32[1], ext);
        }
        case 18:   // R16G16_SSCALED
        case 20: { // R16G16B16A16_SSCALED
            const Id ext{ctx.OpBitFieldSExtract(ctx.U32[1], u32_val, ctx.Const((element & 1u) * 16u), ctx.Const(16u))};
            return ctx.OpConvertSToF(ctx.F32[1], ext);
        }
        case 21: case 22: case 23: case 24: // R32..RGBA32_USCALED
            return ctx.OpConvertUToF(ctx.F32[1], u32_val);
        case 25: case 26: case 27: case 28: // R32..RGBA32_SSCALED
            return ctx.OpConvertSToF(ctx.F32[1], u32_val);
        case 29: { // A2B10G10R10_USCALED_PACK32
            const u32 bit_off = (element < 3u) ? (element * 10u) : 30u;
            const u32 bit_cnt = (element < 3u) ? 10u : 2u;
            const Id ext{ctx.OpBitFieldUExtract(ctx.U32[1], u32_val, ctx.Const(bit_off), ctx.Const(bit_cnt))};
            return ctx.OpConvertUToF(ctx.F32[1], ext);
        }
        case 30: { // A2B10G10R10_SSCALED_PACK32
            const u32 bit_off = (element < 3u) ? (element * 10u) : 30u;
            const u32 bit_cnt = (element < 3u) ? 10u : 2u;
            const Id ext{ctx.OpBitFieldSExtract(ctx.U32[1], u32_val, ctx.Const(bit_off), ctx.Const(bit_cnt))};
            return ctx.OpConvertSToF(ctx.F32[1], ext);
        }
        default:
            return ctx.Const(element == 3 ? 1.0f : 0.0f);
        }
    }
    const Id blk_ptr{ctx.OpConvertUToPtr(ctx.batch_psb_f32_block_ptr, addr)};
    const Id elem_ptr{ctx.OpAccessChain(ctx.batch_psb_f32_elem_ptr, blk_ptr, ctx.u32_zero_value)};
    return ctx.OpLoad(ctx.F32[1], elem_ptr, spv::MemoryAccessMask::Aligned, align);
}

Id GetCbuf(EmitContext& ctx, Id result_type, Id UniformDefinitions::*member_ptr, u32 element_size,
           const IR::Value& binding, const IR::Value& offset, const Id indirect_func) {
    const bool stage_batch_ok = (ctx.stage == Stage::VertexB) ||
                                (ctx.stage == Stage::Fragment && Sirit::ValidId(ctx.batch_ssbo) &&
                                 Sirit::ValidId(ctx.batch_id_var));
    if (stage_batch_ok && binding.IsImmediate() && offset.IsImmediate()) {
        const int bidx = static_cast<int>(binding.U32());
        const bool is_first = ctx.runtime_info.batch_cbuf_index >= 0 && bidx == ctx.runtime_info.batch_cbuf_index;
        const bool is_second = !is_first && ctx.runtime_info.batch_cbuf2_index >= 0 && bidx == ctx.runtime_info.batch_cbuf2_index;
        if (is_first || is_second) {
            const u32 byte_off{offset.U32()};
            if (element_size == sizeof(u32)) {
                return LoadBatchCbufWord(ctx, byte_off / 4, is_second);
            } else if (element_size == sizeof(u32[2])) {
                const u32 w{(byte_off / 8) * 2};
                return ctx.OpCompositeConstruct(ctx.U32[2], LoadBatchCbufWord(ctx, w, is_second),
                                                LoadBatchCbufWord(ctx, w + 1, is_second));
            } else if (element_size == sizeof(u32[4])) {
                const u32 q{byte_off / 16};
                const u8 stride_vec4s{ctx.runtime_info.batch_cbuf_stride_words >= 64
                                          ? u8{16}
                                          : (ctx.runtime_info.batch_cbuf_stride_words >= 32 ? u8{8} : u8{4})};
                const auto& u32x4_map = is_second ? ctx.runtime_info.batch_cbuf2_u32x4_slot
                                                  : ctx.runtime_info.batch_cbuf_u32x4_slot;
                const u8 vec4_slot{(byte_off & 15u) == 0 && q < u32x4_map.size()
                                       ? u32x4_map[q]
                                       : u8{0xFF}};
                if (vec4_slot < stride_vec4s && Sirit::ValidId(ctx.batch_ssbo_u32x4)) {
                    const u32 shift_v4{ctx.runtime_info.batch_cbuf_stride_words >= 64
                                           ? 4U
                                           : (ctx.runtime_info.batch_cbuf_stride_words >= 32 ? 3U : 2U)};
                    const Id bi{LoadBatchRowId(ctx)};
                    const Id row_base{ctx.OpShiftLeftLogical(ctx.U32[1], bi, ctx.Const(shift_v4))};
                    const Id idx{vec4_slot ? ctx.OpIAdd(ctx.U32[1], row_base, ctx.Const(u32{vec4_slot}))
                                           : row_base};
                    const Id ptr{ctx.OpAccessChain(ctx.storage_types.U32x4.element,
                                                   ctx.batch_ssbo_u32x4, ctx.u32_zero_value, idx)};
                    return ctx.OpLoad(ctx.U32[4], ptr);
                }
                const u32 w{q * 4};
                return ctx.OpCompositeConstruct(ctx.U32[4], LoadBatchCbufWord(ctx, w, is_second),
                                                LoadBatchCbufWord(ctx, w + 1, is_second),
                                                LoadBatchCbufWord(ctx, w + 2, is_second),
                                                LoadBatchCbufWord(ctx, w + 3, is_second));
            } else if (element_size == 1 || element_size == 2) {
                const u32 bits{element_size * 8};
                const Id raw{LoadBatchCbufWord(ctx, byte_off / 4, is_second)};
                const Id bit_off{element_size == 1 ? ctx.BitOffset8(offset) : ctx.BitOffset16(offset)};
                const Id ex{ctx.OpBitFieldUExtract(ctx.U32[1], raw, bit_off, ctx.Const(bits))};
                if (result_type.value == ctx.S8.value) {
                    return ctx.OpBitcast(ctx.S8, ctx.OpUConvert(ctx.U8, ex));
                }
                if (result_type.value == ctx.S16.value) {
                    return ctx.OpBitcast(ctx.S16, ctx.OpUConvert(ctx.U16, ex));
                }
                return ctx.OpUConvert(result_type, ex);
            }
        }
    }
    Id buffer_offset;
    const Id uniform_type{ctx.uniform_types.*member_ptr};
    if (offset.IsImmediate()) {
        // Hardware been proved to read the aligned offset (e.g. LDC.U32 at 6 will read offset 4)
        const Id imm_offset{ctx.Const(offset.U32() / element_size)};
        buffer_offset = imm_offset;
    } else if (element_size > 1) {
        const u32 log2_element_size{static_cast<u32>(std::countr_zero(element_size))};
        const Id shift{ctx.Const(log2_element_size)};
        buffer_offset = ctx.OpShiftRightLogical(ctx.U32[1], ctx.Def(offset), shift);
    } else {
        buffer_offset = ctx.Def(offset);
    }
    if (!binding.IsImmediate()) {
        return ctx.OpFunctionCall(result_type, indirect_func, ctx.Def(binding), buffer_offset);
    }

    const Id cbuf{ctx.cbufs[binding.U32()].*member_ptr};
    const Id access_chain{ctx.OpAccessChain(uniform_type, cbuf, ctx.u32_zero_value, buffer_offset)};
    const Id val = ctx.OpLoad(result_type, access_chain);

    if (offset.IsImmediate() || !ctx.profile.has_broken_robust) {
        return val;
    }

    const Id cond = ctx.OpULessThanEqual(ctx.TypeBool(), buffer_offset, ctx.Const(0xFFFFu));
    const Id zero = ctx.ConstantNull(result_type);
    return ctx.OpSelect(result_type, cond, val, zero);
}

Id GetCbufU32(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    return GetCbuf(ctx, ctx.U32[1], &UniformDefinitions::U32, sizeof(u32), binding, offset,
                   ctx.load_const_func_u32);
}

Id GetCbufU32x4(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    return GetCbuf(ctx, ctx.U32[4], &UniformDefinitions::U32x4, sizeof(u32[4]), binding, offset,
                   ctx.load_const_func_u32x4);
}

Id GetCbufElement(EmitContext& ctx, Id vector, const IR::Value& offset, u32 index_offset) {
    if (offset.IsImmediate()) {
        const u32 element{(offset.U32() / 4) % 4 + index_offset};
        return ctx.OpCompositeExtract(ctx.U32[1], vector, element);
    }
    const Id shift{ctx.OpShiftRightLogical(ctx.U32[1], ctx.Def(offset), ctx.Const(2u))};
    Id element{ctx.OpBitwiseAnd(ctx.U32[1], shift, ctx.Const(3u))};
    if (index_offset > 0) {
        element = ctx.OpIAdd(ctx.U32[1], element, ctx.Const(index_offset));
    }
    return ctx.OpVectorExtractDynamic(ctx.U32[1], vector, element);
}
} // Anonymous namespace

void EmitGetRegister(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitSetRegister(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetPred(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitSetPred(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitSetGotoVariable(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetGotoVariable(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitSetIndirectBranchVariable(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetIndirectBranchVariable(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitGetCbufU8(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    const bool alias{!ctx.cbuf_uvec4_only && ctx.profile.support_descriptor_aliasing};
    if (alias && ctx.profile.support_int8 &&
        ctx.profile.support_uniform_and_storage_buffer_8bit) {
        const Id load{GetCbuf(ctx, ctx.U8, &UniformDefinitions::U8, sizeof(u8), binding, offset,
                              ctx.load_const_func_u8)};
        return ctx.OpUConvert(ctx.U32[1], load);
    }
    Id element{};
    if (alias) {
        element = GetCbufU32(ctx, binding, offset);
    } else {
        const Id vector{GetCbufU32x4(ctx, binding, offset)};
        element = GetCbufElement(ctx, vector, offset, 0u);
    }
    const Id bit_offset{ctx.BitOffset8(offset)};
    return ctx.OpBitFieldUExtract(ctx.U32[1], element, bit_offset, ctx.Const(8u));
}

Id EmitGetCbufS8(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    const bool alias{!ctx.cbuf_uvec4_only && ctx.profile.support_descriptor_aliasing};
    if (alias && ctx.profile.support_int8 &&
        ctx.profile.support_uniform_and_storage_buffer_8bit) {
        const Id load{GetCbuf(ctx, ctx.S8, &UniformDefinitions::S8, sizeof(s8), binding, offset,
                              ctx.load_const_func_u8)};
        return ctx.OpSConvert(ctx.U32[1], load);
    }
    Id element{};
    if (alias) {
        element = GetCbufU32(ctx, binding, offset);
    } else {
        const Id vector{GetCbufU32x4(ctx, binding, offset)};
        element = GetCbufElement(ctx, vector, offset, 0u);
    }
    const Id bit_offset{ctx.BitOffset8(offset)};
    return ctx.OpBitFieldSExtract(ctx.U32[1], element, bit_offset, ctx.Const(8u));
}

Id EmitGetCbufU16(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    const bool alias{!ctx.cbuf_uvec4_only && ctx.profile.support_descriptor_aliasing};
    if (alias && ctx.profile.support_int16 &&
        ctx.profile.support_uniform_and_storage_buffer_16bit) {
        const Id load{GetCbuf(ctx, ctx.U16, &UniformDefinitions::U16, sizeof(u16), binding, offset,
                              ctx.load_const_func_u16)};
        return ctx.OpUConvert(ctx.U32[1], load);
    }
    Id element{};
    if (alias) {
        element = GetCbufU32(ctx, binding, offset);
    } else {
        const Id vector{GetCbufU32x4(ctx, binding, offset)};
        element = GetCbufElement(ctx, vector, offset, 0u);
    }
    const Id bit_offset{ctx.BitOffset16(offset)};
    return ctx.OpBitFieldUExtract(ctx.U32[1], element, bit_offset, ctx.Const(16u));
}

Id EmitGetCbufS16(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    const bool alias{!ctx.cbuf_uvec4_only && ctx.profile.support_descriptor_aliasing};
    if (alias && ctx.profile.support_int16 &&
        ctx.profile.support_uniform_and_storage_buffer_16bit) {
        const Id load{GetCbuf(ctx, ctx.S16, &UniformDefinitions::S16, sizeof(s16), binding, offset,
                              ctx.load_const_func_u16)};
        return ctx.OpSConvert(ctx.U32[1], load);
    }
    Id element{};
    if (alias) {
        element = GetCbufU32(ctx, binding, offset);
    } else {
        const Id vector{GetCbufU32x4(ctx, binding, offset)};
        element = GetCbufElement(ctx, vector, offset, 0u);
    }
    const Id bit_offset{ctx.BitOffset16(offset)};
    return ctx.OpBitFieldSExtract(ctx.U32[1], element, bit_offset, ctx.Const(16u));
}

Id EmitGetCbufU32(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    if (!ctx.cbuf_uvec4_only && ctx.profile.support_descriptor_aliasing) {
        return GetCbufU32(ctx, binding, offset);
    } else {
        const Id vector{GetCbufU32x4(ctx, binding, offset)};
        return GetCbufElement(ctx, vector, offset, 0u);
    }
}

Id EmitGetCbufF32(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    if (!ctx.cbuf_uvec4_only && ctx.profile.support_descriptor_aliasing) {
        return ctx.OpBitcast(ctx.F32[1], GetCbufU32(ctx, binding, offset));
    } else {
        const Id vector{GetCbufU32x4(ctx, binding, offset)};
        return ctx.OpBitcast(ctx.F32[1], GetCbufElement(ctx, vector, offset, 0u));
    }
}

Id EmitGetCbufU32x2(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    if (!ctx.cbuf_uvec4_only && ctx.profile.support_descriptor_aliasing) {
        return GetCbuf(ctx, ctx.U32[2], &UniformDefinitions::U32x2, sizeof(u32[2]), binding, offset,
                       ctx.load_const_func_u32x2);
    } else {
        const Id vector{GetCbufU32x4(ctx, binding, offset)};
        return ctx.OpCompositeConstruct(ctx.U32[2], GetCbufElement(ctx, vector, offset, 0u),
                                        GetCbufElement(ctx, vector, offset, 1u));
    }
}

Id EmitGetCbufU32x4(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    return GetCbufU32x4(ctx, binding, offset);
}

Id EmitGetAttribute(EmitContext& ctx, IR::Attribute attr, Id vertex) {
    const u32 element{static_cast<u32>(attr) % 4};
    if (IR::IsGeneric(attr)) {
        const u32 index{IR::GenericAttributeIndex(attr)};
        if (ctx.stage == Stage::VertexB && index < 16 &&
            (ctx.runtime_info.batch_vb_bda_mask & (1u << index)) != 0) {
            return LoadBatchVbBdaAttr(ctx, index, element);
        }
        if (ctx.stage == Stage::Fragment && ctx.runtime_info.point_coord_generics.test(index)) {
            // (claysong) the point sprite's coordinate in place of the generic (RuntimeInfo::point_coord_generics)
            if (element < 2) {
                return ctx.OpLoad(ctx.F32[1],
                                  ctx.OpAccessChain(ctx.input_f32, ctx.point_coord, ctx.Const(element)));
            }
            return ctx.Const(element == 3 ? 1.0f : 0.0f);
        }
        const InputGenericInfo& generic = [&]() -> const InputGenericInfo& {
            if (ctx.stage == Stage::Fragment && ctx.runtime_info.pack_varyings) {
                const VaryingSlot& slot = ctx.runtime_info.packed_varyings[index * 4 + element];
                if (slot.location < 32) {
                    return ctx.packed_input_vars[slot.location];
                }
                static const InputGenericInfo kEmpty{};
                return kEmpty;
            }
            return ctx.input_generics.at(index);
        }();
        if (!ValidId(generic.id)) {
            // Attribute is disabled or varying component is not written
            return ctx.Const(element == 3 ? 1.0f : 0.0f);
        }
        const u32 load_element =
            (ctx.stage == Stage::Fragment && ctx.runtime_info.pack_varyings)
                ? static_cast<u32>(ctx.runtime_info.packed_varyings[index * 4 + element].component)
                : element;
        const bool scale_nopersp =
            (ctx.stage == Stage::Fragment && ctx.runtime_info.pack_varyings)
                ? ctx.packed_noperspective_as_smooth.test(
                      ctx.runtime_info.packed_varyings[index * 4 + element].location)
                : ctx.noperspective_as_smooth_inputs[index];
        const Id pointer{
            AttrPointer(ctx, generic.pointer_type, vertex, generic.id, ctx.Const(load_element))};
        Id value{ctx.OpLoad(generic.component_type, pointer)};
        if (ctx.stage == Stage::Fragment && scale_nopersp) {
            // Written times Position.w and interpolated perspective-correct: undo with 1/w.
            // Only float inputs are marked, and DefineInputs forces FragCoord for them.
            ASSERT(generic.load_op == InputGenericLoadOp::None && ValidId(ctx.input_position));
            const Id frag_w{ctx.OpLoad(
                ctx.F32[1],
                ctx.OpAccessChain(ctx.input_f32, ctx.input_position, ctx.Const(3u)))};
            value = ctx.OpFMul(ctx.F32[1], value, frag_w);
        }
        return [&ctx, generic, value]() {
            switch (generic.load_op) {
            case InputGenericLoadOp::Bitcast:
                return ctx.OpBitcast(ctx.F32[1], value);
            case InputGenericLoadOp::SToF:
                return ctx.OpConvertSToF(ctx.F32[1], value);
            case InputGenericLoadOp::UToF:
                return ctx.OpConvertUToF(ctx.F32[1], value);
            default:
                return value;
            };
        }();
    }
    switch (attr) {
    case IR::Attribute::PrimitiveId:
        return ctx.OpBitcast(ctx.F32[1], ctx.OpLoad(ctx.U32[1], ctx.primitive_id));
    case IR::Attribute::Layer:
        return ctx.OpBitcast(ctx.F32[1], ctx.OpLoad(ctx.U32[1], ctx.layer));
    case IR::Attribute::PositionX:
    case IR::Attribute::PositionY:
    case IR::Attribute::PositionZ:
    case IR::Attribute::PositionW:
        return ctx.OpLoad(
            ctx.F32[1],
            ctx.need_input_position_indirect
                ? AttrPointer(ctx, ctx.input_f32, vertex, ctx.input_position, ctx.u32_zero_value,
                              ctx.Const(element))
                : AttrPointer(ctx, ctx.input_f32, vertex, ctx.input_position, ctx.Const(element)));
    case IR::Attribute::InstanceId:
        if (ctx.profile.support_vertex_instance_id) {
            return ctx.OpBitcast(ctx.F32[1], ctx.OpLoad(ctx.U32[1], ctx.instance_id));
        } else {
            const Id index{ctx.OpLoad(ctx.U32[1], ctx.instance_index)};
            const Id base{ctx.OpLoad(ctx.U32[1], ctx.base_instance)};
            return ctx.OpBitcast(ctx.F32[1], ctx.OpISub(ctx.U32[1], index, base));
        }
    case IR::Attribute::VertexId:
        if (ctx.profile.support_vertex_instance_id) {
            return ctx.OpBitcast(ctx.F32[1], ctx.OpLoad(ctx.U32[1], ctx.vertex_id));
        } else {
            return ctx.OpBitcast(ctx.F32[1], ctx.OpLoad(ctx.U32[1], ctx.vertex_index));
        }
    case IR::Attribute::BaseInstance:
        return ctx.OpBitcast(ctx.F32[1], ctx.OpLoad(ctx.U32[1], ctx.base_instance));
    case IR::Attribute::BaseVertex:
        return ctx.OpBitcast(ctx.F32[1], ctx.OpLoad(ctx.U32[1], ctx.base_vertex));
    case IR::Attribute::DrawID:
        return ctx.OpBitcast(ctx.F32[1], ctx.OpLoad(ctx.U32[1], ctx.draw_index));
    case IR::Attribute::FrontFace:
        return ctx.OpSelect(ctx.F32[1], ctx.OpLoad(ctx.U1, ctx.front_face),
                            ctx.OpBitcast(ctx.F32[1], ctx.Const((std::numeric_limits<u32>::max)())),
                            ctx.f32_zero_value);
    case IR::Attribute::PointSpriteS:
        return ctx.OpLoad(ctx.F32[1],
                          ctx.OpAccessChain(ctx.input_f32, ctx.point_coord, ctx.u32_zero_value));
    case IR::Attribute::PointSpriteT:
        return ctx.OpLoad(ctx.F32[1],
                          ctx.OpAccessChain(ctx.input_f32, ctx.point_coord, ctx.Const(1U)));
    case IR::Attribute::TessellationEvaluationPointU:
        return ctx.OpLoad(ctx.F32[1],
                          ctx.OpAccessChain(ctx.input_f32, ctx.tess_coord, ctx.u32_zero_value));
    case IR::Attribute::TessellationEvaluationPointV:
        return ctx.OpLoad(ctx.F32[1],
                          ctx.OpAccessChain(ctx.input_f32, ctx.tess_coord, ctx.Const(1U)));
    default:
        throw NotImplementedException("Read attribute {}", attr);
    }
}

Id EmitGetAttributeU32(EmitContext& ctx, IR::Attribute attr, Id) {
    switch (attr) {
    case IR::Attribute::PrimitiveId:
        return ctx.OpLoad(ctx.U32[1], ctx.primitive_id);
    case IR::Attribute::InstanceId:
        if (ctx.profile.support_vertex_instance_id) {
            return ctx.OpLoad(ctx.U32[1], ctx.instance_id);
        } else {
            const Id index{ctx.OpLoad(ctx.U32[1], ctx.instance_index)};
            const Id base{ctx.OpLoad(ctx.U32[1], ctx.base_instance)};
            return ctx.OpISub(ctx.U32[1], index, base);
        }
    case IR::Attribute::VertexId:
        if (ctx.profile.support_vertex_instance_id) {
            return ctx.OpLoad(ctx.U32[1], ctx.vertex_id);
        } else {
            return ctx.OpLoad(ctx.U32[1], ctx.vertex_index);
        }
    case IR::Attribute::BaseInstance:
        return ctx.OpLoad(ctx.U32[1], ctx.base_instance);
    case IR::Attribute::BaseVertex:
        return ctx.OpLoad(ctx.U32[1], ctx.base_vertex);
    case IR::Attribute::DrawID:
        return ctx.OpLoad(ctx.U32[1], ctx.draw_index);
    default:
        throw NotImplementedException("Read U32 attribute {}", attr);
    }
}

void EmitSetAttribute(EmitContext& ctx, IR::Attribute attr, Id value, [[maybe_unused]] Id vertex) {
    const std::optional<OutAttr> output{OutputAttrPointer(ctx, attr)};
    if (!output) {
        return;
    }
    if (Sirit::ValidId(output->type)) {
        value = ctx.OpBitcast(output->type, value);
    }

    ctx.OpStore(output->pointer, value);
}

Id EmitGetAttributeIndexed(EmitContext& ctx, Id offset, Id vertex) {
    switch (ctx.stage) {
    case Stage::TessellationControl:
    case Stage::TessellationEval:
    case Stage::Geometry:
        return ctx.OpFunctionCall(ctx.F32[1], ctx.indexed_load_func, offset, vertex);
    default:
        return ctx.OpFunctionCall(ctx.F32[1], ctx.indexed_load_func, offset);
    }
}

void EmitSetAttributeIndexed(EmitContext& ctx, Id offset, Id value, [[maybe_unused]] Id vertex) {
    ctx.OpFunctionCall(ctx.void_id, ctx.indexed_store_func, offset, value);
}

Id EmitGetPatch(EmitContext& ctx, IR::Patch patch) {
    if (!IR::IsGeneric(patch)) {
        throw NotImplementedException("Non-generic patch load");
    }
    const u32 index{IR::GenericPatchIndex(patch)};
    const Id element{ctx.Const(IR::GenericPatchElement(patch))};
    const Id type{ctx.stage == Stage::TessellationControl ? ctx.output_f32 : ctx.input_f32};
    const Id pointer{ctx.OpAccessChain(type, ctx.patches.at(index), element)};
    return ctx.OpLoad(ctx.F32[1], pointer);
}

void EmitSetPatch(EmitContext& ctx, IR::Patch patch, Id value) {
    const Id pointer{[&] {
        if (IR::IsGeneric(patch)) {
            const u32 index{IR::GenericPatchIndex(patch)};
            const Id element{ctx.Const(IR::GenericPatchElement(patch))};
            return ctx.OpAccessChain(ctx.output_f32, ctx.patches.at(index), element);
        }
        switch (patch) {
        case IR::Patch::TessellationLodLeft:
        case IR::Patch::TessellationLodRight:
        case IR::Patch::TessellationLodTop:
        case IR::Patch::TessellationLodBottom: {
            const u32 index{static_cast<u32>(patch) - u32(IR::Patch::TessellationLodLeft)};
            const Id index_id{ctx.Const(index)};
            return ctx.OpAccessChain(ctx.output_f32, ctx.output_tess_level_outer, index_id);
        }
        case IR::Patch::TessellationLodInteriorU:
            return ctx.OpAccessChain(ctx.output_f32, ctx.output_tess_level_inner,
                                     ctx.u32_zero_value);
        case IR::Patch::TessellationLodInteriorV:
            return ctx.OpAccessChain(ctx.output_f32, ctx.output_tess_level_inner, ctx.Const(1u));
        default:
            throw NotImplementedException("Patch {}", patch);
        }
    }()};
    ctx.OpStore(pointer, value);
}

void EmitSetFragColor(EmitContext& ctx, IR::Inst* inst, u32 index, u32 component, Id value) {
    const Id component_id{ctx.Const(component)};
    const AttributeType type{ctx.runtime_info.color_output_types[index]};
    if (type == AttributeType::Float) {
        const Id pointer{ctx.OpAccessChain(ctx.output_f32, ctx.frag_color.at(index), component_id)};
        if ((frag_nan_guard || ctx.frag_fp16_active) && !inst->Arg(2).IsImmediate()) {
            const bool w99_smart{Shader::W99SmartNanGuardEnabled()};
            const bool target_is_fixed{
                w99_smart && ctx.runtime_info.color_output_masks_valid && index < 8U &&
                ((ctx.runtime_info.color_output_float_mask & (1U << index)) == 0U)};
            const bool w155_fp16_close{Shader::W155FsFp16CloseEnabled()};
            const bool target_is_ufloat{
                (w99_smart || w155_fp16_close) && ctx.runtime_info.color_output_masks_valid && index < 8U &&
                ((ctx.runtime_info.color_output_ufloat_mask & (1U << index)) != 0U)};
            const IR::Inst* const val_inst{inst->Arg(2).TryInstRecursive()};
            auto is_bounded_clamp = [](const IR::Inst* vi) -> bool {
                if (!vi) return false;
                if (vi->GetOpcode() == IR::Opcode::FPSaturate32) return true;
                if (vi->GetOpcode() == IR::Opcode::FPClamp32 &&
                    vi->Arg(1).IsImmediate() && vi->Arg(2).IsImmediate()) {
                    const f32 lo{vi->Arg(1).F32()};
                    const f32 hi{vi->Arg(2).F32()};
                    return lo >= 0.0f && hi <= 64512.0f && lo <= hi;
                }
                return false;
            };
            const bool w99_elide_guard{w99_smart && (target_is_fixed || is_bounded_clamp(val_inst))};
            if (!w99_elide_guard) {
                static const bool allow_fp16_epilogue{[] {
                    const char* const e{std::getenv("RX_VK_FP16_EPILOGUE")};
                    return (e && e[0] == '1') || Shader::W108FragFp16EpilogueEnabled() ||
                           Shader::W155FsFp16CloseEnabled();
                }()};
                const bool fp16_epilogue{ctx.frag_fp16_active && allow_fp16_epilogue};
                const bool val_relaxed{fp16_epilogue && val_inst &&
                                       ctx.relaxed_fp32_insts.contains(val_inst)};
                const f32 limit{64512.0f};
                if (target_is_ufloat) {
                    const Id nmax{ctx.OpNMax(ctx.F32[1], value, ctx.Const(0.0f))};
                    value = ctx.OpNMin(ctx.F32[1], nmax, ctx.Const(limit));
                    if (val_relaxed || w155_fp16_close) {
                        ctx.Decorate(nmax, spv::Decoration::RelaxedPrecision);
                        ctx.Decorate(value, spv::Decoration::RelaxedPrecision);
                    }
                } else {
                    const bool already_saturated{fp16_epilogue && val_inst &&
                                                 val_inst->GetOpcode() == IR::Opcode::FPSaturate32};
                    Id clamped{value};
                    if (!already_saturated) {
                        clamped = !ctx.profile.has_broken_spirv_clamp
                                      ? ctx.OpFClamp(ctx.F32[1], value, ctx.Const(-limit), ctx.Const(limit))
                                      : ctx.OpNMin(ctx.F32[1], ctx.OpNMax(ctx.F32[1], value, ctx.Const(-limit)), ctx.Const(limit));
                        if (val_relaxed) {
                            ctx.Decorate(clamped, spv::Decoration::RelaxedPrecision);
                        }
                    }
                    const Id is_nan{IsNan(ctx, value, 32)};
                    if (val_relaxed && !nan_bits) {
                        ctx.Decorate(is_nan, spv::Decoration::RelaxedPrecision);
                    }
                    value = ctx.OpSelect(ctx.F32[1], is_nan, ctx.Const(0.0f), clamped);
                    if (val_relaxed) {
                        ctx.Decorate(value, spv::Decoration::RelaxedPrecision);
                    }
                }
            }
        }
        ctx.OpStore(pointer, value);
    } else if (type == AttributeType::UnsignedInt) {
        const Id pointer{ctx.OpAccessChain(ctx.output_u32, ctx.frag_color.at(index), component_id)};
        ctx.OpStore(pointer, ctx.OpBitcast(ctx.U32[1], value));
    } else if (type == AttributeType::SignedInt) {
        const Id output_s32{ctx.TypePointer(spv::StorageClass::Output, ctx.S32[1])};
        const Id pointer{ctx.OpAccessChain(output_s32, ctx.frag_color.at(index), component_id)};
        ctx.OpStore(pointer, ctx.OpBitcast(ctx.S32[1], value));
    } else {
        // Disabled or unknown, treat as float
        const Id pointer{ctx.OpAccessChain(ctx.output_f32, ctx.frag_color.at(index), component_id)};
        ctx.OpStore(pointer, value);
    }
}

void EmitSetSampleMask(EmitContext& ctx, Id value) {
    const Id pointer{ctx.OpAccessChain(ctx.output_u32, ctx.sample_mask, ctx.u32_zero_value)};
    ctx.OpStore(pointer, value);
}

void EmitSetFragDepth(EmitContext& ctx, Id value) {
    if (!ctx.runtime_info.convert_depth_mode || ctx.profile.support_native_ndc) {
        ctx.OpStore(ctx.frag_depth, value);
        return;
    }
    const Id unit{ctx.Const(0.5f)};
    const Id new_depth{ctx.OpFma(ctx.F32[1], value, unit, unit)};
    ctx.OpStore(ctx.frag_depth, new_depth);
}

void EmitGetZFlag(EmitContext&) {
    throw NotImplementedException("SPIR-V Instruction");
}

void EmitGetSFlag(EmitContext&) {
    throw NotImplementedException("SPIR-V Instruction");
}

void EmitGetCFlag(EmitContext&) {
    throw NotImplementedException("SPIR-V Instruction");
}

void EmitGetOFlag(EmitContext&) {
    throw NotImplementedException("SPIR-V Instruction");
}

void EmitSetZFlag(EmitContext&) {
    throw NotImplementedException("SPIR-V Instruction");
}

void EmitSetSFlag(EmitContext&) {
    throw NotImplementedException("SPIR-V Instruction");
}

void EmitSetCFlag(EmitContext&) {
    throw NotImplementedException("SPIR-V Instruction");
}

void EmitSetOFlag(EmitContext&) {
    throw NotImplementedException("SPIR-V Instruction");
}

Id EmitWorkgroupId(EmitContext& ctx) {
    if (ctx.mesh_fallback && ctx.stage == Stage::Mesh && ctx.runtime_info.mesh_fallback_task) {
        // (claysong) a fallback mesh workgroup is a slot (its task's map gives it, EmitMeshPrologue): its id is its index in its
        // task, as a task launches them from 0
        const Id slot{Sirit::ValidId(ctx.mesh_fallback_slot)
                          ? ctx.mesh_fallback_slot
                          : (ctx.mesh_pack2 ? ctx.mesh_pack2_wg_id
                                            : ctx.OpCompositeExtract(ctx.U32[1], ctx.OpLoad(ctx.U32[3], ctx.workgroup_id), 0U))};
        const Id x{ctx.OpUMod(ctx.U32[1], slot, ctx.Const(ctx.runtime_info.mesh_fallback_task_threads))};
        return ctx.OpCompositeConstruct(ctx.U32[3], x, ctx.u32_zero_value, ctx.u32_zero_value);
    }
    if (ctx.mesh_pack2) {
        return ctx.OpCompositeConstruct(ctx.U32[3], ctx.mesh_pack2_wg_id, ctx.u32_zero_value, ctx.u32_zero_value);
    }
    if (ctx.cs_pack2_direct) {
        const Id wg3{ctx.OpLoad(ctx.U32[3], ctx.workgroup_id)};
        const Id y{ctx.OpCompositeExtract(ctx.U32[1], wg3, 1U)};
        const Id z{ctx.OpCompositeExtract(ctx.U32[1], wg3, 2U)};
        return ctx.OpCompositeConstruct(ctx.U32[3], ctx.cs_pack2_raw_wg_x, y, z);
    }
    return ctx.OpLoad(ctx.U32[3], ctx.workgroup_id);
}

Id EmitLocalInvocationId(EmitContext& ctx) {
    if (ctx.mesh_pack2) {
        return ctx.OpCompositeConstruct(ctx.U32[3], ctx.subgroup_guest_lane, ctx.u32_zero_value,
                                        ctx.u32_zero_value);
    }
    if (ctx.cs_pack2_direct) {
        return ctx.OpCompositeConstruct(ctx.U32[3], ctx.cs_pack2_local_x, ctx.cs_pack2_local_y,
                                        ctx.u32_zero_value);
    }
    return ctx.OpLoad(ctx.U32[3], ctx.local_invocation_id);
}

Id EmitInvocationId(EmitContext& ctx) {
    return ctx.OpLoad(ctx.U32[1], ctx.invocation_id);
}

Id EmitInvocationInfo(EmitContext& ctx) {
    switch (ctx.stage) {
    case Stage::TessellationControl:
    case Stage::TessellationEval:
        return ctx.OpShiftLeftLogical(ctx.U32[1], ctx.OpLoad(ctx.U32[1], ctx.patch_vertices_in), ctx.Const(16u));
    case Stage::Geometry:
        return ctx.OpShiftLeftLogical(ctx.U32[1], ctx.Const(InputTopologyVertices::vertices(ctx.runtime_info.input_topology)), ctx.Const(16u));
    default:
        LOG_WARNING(Shader, "(STUBBED) called");
        return ctx.Const(0x00ff0000u);
    }
}

Id EmitSampleId(EmitContext& ctx) {
    return ctx.OpLoad(ctx.U32[1], ctx.sample_id);
}

Id EmitIsHelperInvocation(EmitContext& ctx) {
    return ctx.OpLoad(ctx.U1, ctx.is_helper_invocation);
}

Id EmitSR_WScaleFactorXY(EmitContext& ctx) {
    LOG_WARNING(Shader, "(STUBBED) called");
    return ctx.Const(0x00ff0000u);
}

Id EmitSR_WScaleFactorZ(EmitContext& ctx) {
    LOG_WARNING(Shader, "(STUBBED) called");
    return ctx.Const(0x00ff0000u);
}

Id EmitYDirection(EmitContext& ctx) {
    return ctx.Const(ctx.runtime_info.y_negate ? -1.0f : 1.0f);
}

Id EmitResolutionDownFactor(EmitContext& ctx) {
    if (ctx.profile.unified_descriptor_binding) {
        const Id pointer_type{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.F32[1])};
        const Id index{ctx.Const(ctx.rescaling_downfactor_member_index)};
        const Id pointer{ctx.OpAccessChain(pointer_type, ctx.rescaling_push_constants, index)};
        return ctx.OpLoad(ctx.F32[1], pointer);
    } else {
        const Id composite{ctx.OpLoad(ctx.F32[4], ctx.rescaling_uniform_constant)};
        return ctx.OpCompositeExtract(ctx.F32[1], composite, 2u);
    }
}

Id EmitRenderArea(EmitContext& ctx) {
    if (ctx.profile.unified_descriptor_binding) {
        const Id pointer_type{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.F32[4])};
        const Id index{ctx.Const(ctx.render_are_member_index)};
        const Id pointer{ctx.OpAccessChain(pointer_type, ctx.render_area_push_constant, index)};
        return ctx.OpLoad(ctx.F32[4], pointer);
    } else {
        throw NotImplementedException("SPIR-V Instruction");
    }
}

Id EmitLoadLocal(EmitContext& ctx, const IR::Value& word_offset) {
    if (!ctx.local_memory_scalars.empty()) {
        const IR::Value resolved{word_offset.Resolve()};
        if (resolved.IsImmediate()) {
            if (const auto it = ctx.local_memory_scalars.find(resolved.U32());
                it != ctx.local_memory_scalars.end()) {
                return ctx.OpLoad(ctx.U32[1], it->second);
            }
        }
    }
    const Id pointer{
        ctx.OpAccessChain(ctx.private_u32, ctx.local_memory, ctx.Def(word_offset), ctx.Const(0U))};
    return ctx.OpLoad(ctx.U32[1], pointer);
}

void EmitWriteLocal(EmitContext& ctx, const IR::Value& word_offset, Id value) {
    if (!ctx.local_memory_scalars.empty()) {
        const IR::Value resolved{word_offset.Resolve()};
        if (resolved.IsImmediate()) {
            if (const auto it = ctx.local_memory_scalars.find(resolved.U32());
                it != ctx.local_memory_scalars.end()) {
                ctx.OpStore(it->second, value);
                return;
            }
        }
    }
    const Id pointer{
        ctx.OpAccessChain(ctx.private_u32, ctx.local_memory, ctx.Def(word_offset), ctx.Const(0U))};
    ctx.OpStore(pointer, value);
}

} // namespace Shader::Backend::SPIRV
