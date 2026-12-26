// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <array>
#include <bit>
#include <boost/container/static_vector.hpp>

#include "common/settings.h"
#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/mma_layout.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"
#include "shader_recompiler/frontend/ir/modifiers.h"

namespace Shader::Backend::SPIRV {
namespace {

enum class NonUniformKind {
    SampledImage,
    StorageImage,
    UniformTexelBuffer,
    StorageTexelBuffer,
};

[[nodiscard]] bool IsNonUniformSupported(const Profile& profile, NonUniformKind kind) noexcept {
    switch (kind) {
    case NonUniformKind::SampledImage:
        return profile.support_sampled_image_array_nonuniform_indexing;
    case NonUniformKind::StorageImage:
        return profile.support_storage_image_array_nonuniform_indexing;
    case NonUniformKind::UniformTexelBuffer:
        return profile.support_uniform_texel_buffer_array_nonuniform_indexing;
    case NonUniformKind::StorageTexelBuffer:
        return profile.support_storage_texel_buffer_array_nonuniform_indexing;
    }
    return false;
}

void DecorateNonUniform(EmitContext& ctx, Id object) {
    if (ctx.non_uniform_ids.contains(object.value)) {
        return;
    }
    ctx.Decorate(object, spv::Decoration::NonUniform);
    ctx.non_uniform_ids.insert(object.value);
}
} // Anonymous namespace

bool IsSubgroupUniformIndex(const IR::Value& raw_value, int depth, bool packed_wave64) {
    if (depth > 16) {
        return false;
    }
    const IR::Value value{raw_value.Resolve()};
    if (value.IsImmediate()) {
        return true;
    }
    const IR::Inst* const inst{value.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
        return IsSubgroupUniformIndex(inst->Arg(0), depth + 1, packed_wave64) &&
               IsSubgroupUniformIndex(inst->Arg(1), depth + 1, packed_wave64);
    case IR::Opcode::WorkgroupId:
    case IR::Opcode::VoteAll:
    case IR::Opcode::VoteAny:
    case IR::Opcode::VoteEqual:
    case IR::Opcode::SubgroupBallot:
    case IR::Opcode::SubgroupReduce:
        return !packed_wave64;
    case IR::Opcode::ShuffleIndex: {
        if (packed_wave64) {
            return false;
        }
        const IR::Value lane{inst->Arg(1).Resolve()};
        const IR::Value clamp{inst->Arg(2).Resolve()};
        const IR::Value seg{inst->Arg(3).Resolve()};
        return lane.IsImmediate() && clamp.IsImmediate() && clamp.U32() == 31U &&
               seg.IsImmediate() && seg.U32() == 0U;
    }
    case IR::Opcode::GetAttribute:
    case IR::Opcode::GetAttributeU32: {
        const auto attr{inst->Arg(0).Attribute()};
        return attr == IR::Attribute::BaseVertex || attr == IR::Attribute::BaseInstance ||
               attr == IR::Attribute::DrawID;
    }
    case IR::Opcode::IAdd32:
    case IR::Opcode::ISub32:
    case IR::Opcode::IMul32:
    case IR::Opcode::ShiftLeftLogical32:
    case IR::Opcode::ShiftRightLogical32:
    case IR::Opcode::ShiftRightArithmetic32:
    case IR::Opcode::BitwiseAnd32:
    case IR::Opcode::BitwiseOr32:
    case IR::Opcode::BitwiseXor32:
    case IR::Opcode::BitwiseNot32:
    case IR::Opcode::BitFieldUExtract:
    case IR::Opcode::BitFieldSExtract:
    case IR::Opcode::BitFieldInsert:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectU1:
    case IR::Opcode::IEqual:
    case IR::Opcode::INotEqual:
    case IR::Opcode::ULessThan:
    case IR::Opcode::UGreaterThan:
    case IR::Opcode::SLessThan:
    case IR::Opcode::SGreaterThan:
    case IR::Opcode::ULessThanEqual:
    case IR::Opcode::UGreaterThanEqual:
    case IR::Opcode::SLessThanEqual:
    case IR::Opcode::SGreaterThanEqual:
    case IR::Opcode::UMin32:
    case IR::Opcode::UMax32:
    case IR::Opcode::SMin32:
    case IR::Opcode::SMax32:
    case IR::Opcode::LogicalAnd:
    case IR::Opcode::LogicalOr:
    case IR::Opcode::LogicalXor:
    case IR::Opcode::LogicalNot:
    case IR::Opcode::CompositeExtractU32x2:
    case IR::Opcode::CompositeExtractU32x3:
    case IR::Opcode::CompositeExtractU32x4:
    case IR::Opcode::CompositeConstructU32x2:
    case IR::Opcode::CompositeConstructU32x3:
    case IR::Opcode::CompositeConstructU32x4:
    case IR::Opcode::PackUint2x32:
    case IR::Opcode::UnpackUint2x32:
    case IR::Opcode::ConvertU32U16:
    case IR::Opcode::ConvertU32U8:
    case IR::Opcode::ConvertU16U32:
    case IR::Opcode::ConvertU8U32: {
        const size_t n{inst->NumArgs()};
        for (size_t i = 0; i < n; ++i) {
            if (!IsSubgroupUniformIndex(inst->Arg(i), depth + 1, packed_wave64)) {
                return false;
            }
        }
        return true;
    }
    default:
        return false;
    }
}

namespace {
[[nodiscard]] bool MarkNonUniform(EmitContext& ctx, Id idx, const IR::Value& index,
                                  NonUniformKind kind) {
    const bool packed_wave64{Shader::W166MeshPack2SafeEnabled() && ctx.mesh_pack2};
    if (IsSubgroupUniformIndex(index, 0, packed_wave64) || !IsNonUniformSupported(ctx.profile, kind)) {
        return false;
    }
    DecorateNonUniform(ctx, idx);
    switch (kind) {
    case NonUniformKind::SampledImage:
        ctx.uses_nonuniform_sampled_image = true;
        break;
    case NonUniformKind::StorageImage:
        ctx.uses_nonuniform_storage_image = true;
        break;
    case NonUniformKind::UniformTexelBuffer:
        ctx.uses_nonuniform_uniform_texel_buffer = true;
        break;
    case NonUniformKind::StorageTexelBuffer:
        ctx.uses_nonuniform_storage_texel_buffer = true;
        break;
    }
    return true;
}

class ImageOperands {
public:
    [[maybe_unused]] static constexpr bool ImageSampleOffsetAllowed = false;
    [[maybe_unused]] static constexpr bool ImageGatherOffsetAllowed = true;
    [[maybe_unused]] static constexpr bool ImageFetchOffsetAllowed = false;
    [[maybe_unused]] static constexpr bool ImageGradientOffsetAllowed = false;

    explicit ImageOperands(EmitContext& ctx, bool has_bias, bool has_lod, bool has_lod_clamp,
                           Id lod, const IR::Value& offset) {
        if (has_bias) {
            const Id bias{has_lod_clamp ? ctx.OpCompositeExtract(ctx.F32[1], lod, 0) : lod};
            Add(spv::ImageOperandsMask::Bias, bias);
        }
        if (has_lod) {
            const Id lod_value{has_lod_clamp ? ctx.OpCompositeExtract(ctx.F32[1], lod, 0) : lod};
            Add(spv::ImageOperandsMask::Lod, lod_value);
        }
        AddOffset(ctx, offset, ImageSampleOffsetAllowed);
        if (has_lod_clamp) {
            const Id lod_clamp{has_bias ? ctx.OpCompositeExtract(ctx.F32[1], lod, 1) : lod};
            Add(spv::ImageOperandsMask::MinLod, lod_clamp);
        }
    }

    explicit ImageOperands(EmitContext& ctx, const IR::Value& offset, const IR::Value& offset2) {
        if (offset2.IsEmpty()) {
            AddOffset(ctx, offset, ImageGatherOffsetAllowed);
            return;
        }
        const std::array values{offset.InstRecursive(), offset2.InstRecursive()};
        if (!values[0]->AreAllArgsImmediates() || !values[1]->AreAllArgsImmediates()) {
            LOG_WARNING(Shader_SPIRV, "Not all arguments in PTP are immediate, ignoring");
            return;
        }
        const IR::Opcode opcode{values[0]->GetOpcode()};
        if (opcode != values[1]->GetOpcode() || opcode != IR::Opcode::CompositeConstructU32x4) {
            throw LogicError("Invalid PTP arguments");
        }
        auto read{[&](unsigned int a, unsigned int b) { return static_cast<s32>(values[a]->Arg(b).U32()); }};

        const Id offsets{ctx.ConstantComposite(
            ctx.TypeArray(ctx.S32[2], ctx.Const(4U)), ctx.SConst(read(0, 0), read(0, 1)),
            ctx.SConst(read(0, 2), read(0, 3)), ctx.SConst(read(1, 0), read(1, 1)),
            ctx.SConst(read(1, 2), read(1, 3)))};
        Add(spv::ImageOperandsMask::ConstOffsets, offsets);
    }

    explicit ImageOperands(Id lod, Id ms) {
        if (Sirit::ValidId(lod)) {
            Add(spv::ImageOperandsMask::Lod, lod);
        }
        if (Sirit::ValidId(ms)) {
            Add(spv::ImageOperandsMask::Sample, ms);
        }
    }

    explicit ImageOperands(EmitContext& ctx, bool has_lod_clamp, Id derivatives,
                           u32 num_derivatives, const IR::Value& offset, Id lod_clamp) {
        if (!Sirit::ValidId(derivatives)) {
            throw LogicError("Derivatives must be present");
        }
        boost::container::static_vector<Id, 3> deriv_x_accum;
        boost::container::static_vector<Id, 3> deriv_y_accum;
        for (u32 i = 0; i < num_derivatives; ++i) {
            deriv_x_accum.push_back(ctx.OpCompositeExtract(ctx.F32[1], derivatives, i * 2));
            deriv_y_accum.push_back(ctx.OpCompositeExtract(ctx.F32[1], derivatives, i * 2 + 1));
        }
        const Id derivatives_X{ctx.OpCompositeConstruct(
            ctx.F32[num_derivatives], std::span{deriv_x_accum.data(), deriv_x_accum.size()})};
        const Id derivatives_Y{ctx.OpCompositeConstruct(
            ctx.F32[num_derivatives], std::span{deriv_y_accum.data(), deriv_y_accum.size()})};
        Add(spv::ImageOperandsMask::Grad, derivatives_X, derivatives_Y);
        AddOffset(ctx, offset, ImageGradientOffsetAllowed);
        if (has_lod_clamp) {
            Add(spv::ImageOperandsMask::MinLod, lod_clamp);
        }
    }

    explicit ImageOperands(EmitContext& ctx, bool has_lod_clamp, Id derivatives_1, Id derivatives_2,
                           const IR::Value& offset, Id lod_clamp) {
        if (!Sirit::ValidId(derivatives_1) || !Sirit::ValidId(derivatives_2)) {
            throw LogicError("Derivatives must be present");
        }
        boost::container::static_vector<Id, 3> deriv_1_accum{
            ctx.OpCompositeExtract(ctx.F32[1], derivatives_1, 0),
            ctx.OpCompositeExtract(ctx.F32[1], derivatives_1, 2),
            ctx.OpCompositeExtract(ctx.F32[1], derivatives_2, 0),
        };
        boost::container::static_vector<Id, 3> deriv_2_accum{
            ctx.OpCompositeExtract(ctx.F32[1], derivatives_1, 1),
            ctx.OpCompositeExtract(ctx.F32[1], derivatives_1, 3),
            ctx.OpCompositeExtract(ctx.F32[1], derivatives_2, 1),
        };
        const Id derivatives_id1{ctx.OpCompositeConstruct(
            ctx.F32[3], std::span{deriv_1_accum.data(), deriv_1_accum.size()})};
        const Id derivatives_id2{ctx.OpCompositeConstruct(
            ctx.F32[3], std::span{deriv_2_accum.data(), deriv_2_accum.size()})};
        Add(spv::ImageOperandsMask::Grad, derivatives_id1, derivatives_id2);
        AddOffset(ctx, offset, ImageGradientOffsetAllowed);
        if (has_lod_clamp) {
            Add(spv::ImageOperandsMask::MinLod, lod_clamp);
        }
    }

    std::span<const Id> Span() const noexcept {
        return std::span{operands.data(), operands.size()};
    }

    std::optional<spv::ImageOperandsMask> MaskOptional() const noexcept {
        return mask != spv::ImageOperandsMask{} ? std::make_optional(mask) : std::nullopt;
    }

    spv::ImageOperandsMask Mask() const noexcept {
        return mask;
    }

private:
    void AddOffset(EmitContext& ctx, const IR::Value& offset, bool runtime_offset_allowed) {
        if (offset.IsEmpty()) {
            return;
        }
        if (offset.IsImmediate()) {
            Add(spv::ImageOperandsMask::ConstOffset, ctx.SConst(static_cast<s32>(offset.U32())));
            return;
        }
        IR::Inst* const inst{offset.InstRecursive()};
        if (inst->AreAllArgsImmediates()) {
            switch (inst->GetOpcode()) {
            case IR::Opcode::CompositeConstructU32x2:
                Add(spv::ImageOperandsMask::ConstOffset,
                    ctx.SConst(static_cast<s32>(inst->Arg(0).U32()),
                               static_cast<s32>(inst->Arg(1).U32())));
                return;
            case IR::Opcode::CompositeConstructU32x3:
                Add(spv::ImageOperandsMask::ConstOffset,
                    ctx.SConst(static_cast<s32>(inst->Arg(0).U32()),
                               static_cast<s32>(inst->Arg(1).U32()),
                               static_cast<s32>(inst->Arg(2).U32())));
                return;
            case IR::Opcode::CompositeConstructU32x4:
                Add(spv::ImageOperandsMask::ConstOffset,
                    ctx.SConst(static_cast<s32>(inst->Arg(0).U32()),
                               static_cast<s32>(inst->Arg(1).U32()),
                               static_cast<s32>(inst->Arg(2).U32()),
                               static_cast<s32>(inst->Arg(3).U32())));
                return;
            default:
                break;
            }
        }
        if (runtime_offset_allowed) {
            Add(spv::ImageOperandsMask::Offset, ctx.Def(offset));
        }
    }

    void Add(spv::ImageOperandsMask new_mask, Id value) {
        mask = static_cast<spv::ImageOperandsMask>(static_cast<unsigned>(mask) |
                                                   static_cast<unsigned>(new_mask));
        operands.push_back(value);
    }

    void Add(spv::ImageOperandsMask new_mask, Id value_1, Id value_2) {
        mask = static_cast<spv::ImageOperandsMask>(static_cast<unsigned>(mask) |
                                                   static_cast<unsigned>(new_mask));
        operands.push_back(value_1);
        operands.push_back(value_2);
    }

    boost::container::static_vector<Id, 4> operands;
    spv::ImageOperandsMask mask{};
};

Id Texture(EmitContext& ctx, IR::TextureInstInfo info, [[maybe_unused]] const IR::Value& index) {
    const TextureDefinition& def{ctx.textures.at(info.descriptor_index)};
    const bool cache_on{Shader::W72TexCacheEnabled()};
    if (def.is_mat_table && Sirit::ValidId(ctx.batch_mat_id)) {
        const Id nu_idx{ctx.OpBitwiseOr(ctx.U32[1], ctx.batch_mat_id, ctx.u32_zero_value)};
        DecorateNonUniform(ctx, nu_idx);
        ctx.uses_nonuniform_sampled_image = true;
        const Id pointer{ctx.OpAccessChain(def.pointer_type, def.id, nu_idx)};
        DecorateNonUniform(ctx, pointer);
        const Id object{ctx.OpLoad(def.sampled_type, pointer)};
        DecorateNonUniform(ctx, object);
        return object;
    }
    if (def.count > 1) {
        auto const idx = index.IsImmediate() ? ctx.Const(index.U32()) : ctx.Def(index);
        const EmitContext::TexHandleKey key{0U, info.descriptor_index, idx.value};
        if (cache_on) {
            if (const auto it = ctx.bb_tex_handle_cache.find(key);
                it != ctx.bb_tex_handle_cache.end()) {
                return it->second;
            }
        }
        const bool non_uniform{MarkNonUniform(ctx, idx, index, NonUniformKind::SampledImage)};
        const Id pointer{ctx.OpAccessChain(def.pointer_type, def.id, idx)};
        const Id object{ctx.OpLoad(def.sampled_type, pointer)};
        if (non_uniform) {
            DecorateNonUniform(ctx, pointer);
            DecorateNonUniform(ctx, object);
        }
        if (cache_on) {
            ctx.bb_tex_handle_cache.emplace(key, object);
        }
        return object;
    } else {
        const EmitContext::TexHandleKey key{0U, info.descriptor_index, 0U};
        if (cache_on) {
            if (const auto it = ctx.bb_tex_handle_cache.find(key);
                it != ctx.bb_tex_handle_cache.end()) {
                return it->second;
            }
        }
        const Id object{ctx.OpLoad(def.sampled_type, def.id)};
        if (cache_on) {
            ctx.bb_tex_handle_cache.emplace(key, object);
        }
        return object;
    }
}

Id TextureImage(EmitContext& ctx, IR::TextureInstInfo info, const IR::Value& index) {
    const bool cache_on{Shader::W72TexCacheEnabled()};
    if (info.type == TextureType::Buffer) {
        const TextureBufferDefinition& def{ctx.texture_buffers.at(info.descriptor_index)};
        if (def.count > 1) {
            const Id idx{index.IsImmediate() ? ctx.Const(index.U32()) : ctx.Def(index)};
            const EmitContext::TexHandleKey key{1U, info.descriptor_index, idx.value};
            if (cache_on) {
                if (const auto it = ctx.bb_tex_handle_cache.find(key);
                    it != ctx.bb_tex_handle_cache.end()) {
                    return it->second;
                }
            }
            const bool non_uniform{
                MarkNonUniform(ctx, idx, index, NonUniformKind::UniformTexelBuffer)};
            const Id ptr{ctx.OpAccessChain(def.pointer_type, def.id, idx)};
            const Id object{ctx.OpLoad(ctx.image_buffer_type, ptr)};
            if (non_uniform) {
                DecorateNonUniform(ctx, ptr);
                DecorateNonUniform(ctx, object);
            }
            if (cache_on) {
                ctx.bb_tex_handle_cache.emplace(key, object);
            }
            return object;
        }
        const EmitContext::TexHandleKey key{1U, info.descriptor_index, 0U};
        if (cache_on) {
            if (const auto it = ctx.bb_tex_handle_cache.find(key);
                it != ctx.bb_tex_handle_cache.end()) {
                return it->second;
            }
        }
        const Id object{ctx.OpLoad(ctx.image_buffer_type, def.id)};
        if (cache_on) {
            ctx.bb_tex_handle_cache.emplace(key, object);
        }
        return object;
    } else {
        const TextureDefinition& def{ctx.textures.at(info.descriptor_index)};
        if (def.is_mat_table && Sirit::ValidId(ctx.batch_mat_id)) {
            const Id nu_idx{ctx.OpBitwiseOr(ctx.U32[1], ctx.batch_mat_id, ctx.u32_zero_value)};
            DecorateNonUniform(ctx, nu_idx);
            ctx.uses_nonuniform_sampled_image = true;
            const Id ptr{ctx.OpAccessChain(def.pointer_type, def.id, nu_idx)};
            DecorateNonUniform(ctx, ptr);
            const Id object{ctx.OpLoad(def.sampled_type, ptr)};
            DecorateNonUniform(ctx, object);
            const Id image{ctx.OpImage(def.image_type, object)};
            DecorateNonUniform(ctx, image);
            return image;
        }
        if (def.count > 1) {
            auto const idx = index.IsImmediate() ? ctx.Const(index.U32()) : ctx.Def(index);
            const EmitContext::TexHandleKey key{2U, info.descriptor_index, idx.value};
            if (cache_on) {
                if (const auto it = ctx.bb_tex_handle_cache.find(key);
                    it != ctx.bb_tex_handle_cache.end()) {
                    return it->second;
                }
            }
            const bool non_uniform{MarkNonUniform(ctx, idx, index, NonUniformKind::SampledImage)};
            const Id ptr = ctx.OpAccessChain(def.pointer_type, def.id, idx);
            const Id object = ctx.OpLoad(def.sampled_type, ptr);
            const Id image = ctx.OpImage(def.image_type, object);
            if (non_uniform) {
                DecorateNonUniform(ctx, ptr);
                DecorateNonUniform(ctx, object);
                DecorateNonUniform(ctx, image);
            }
            if (cache_on) {
                ctx.bb_tex_handle_cache.emplace(key, image);
            }
            return image;
        }
        const EmitContext::TexHandleKey key{2U, info.descriptor_index, 0U};
        if (cache_on) {
            if (const auto it = ctx.bb_tex_handle_cache.find(key);
                it != ctx.bb_tex_handle_cache.end()) {
                return it->second;
            }
        }
        const Id image{ctx.OpImage(def.image_type, ctx.OpLoad(def.sampled_type, def.id))};
        if (cache_on) {
            ctx.bb_tex_handle_cache.emplace(key, image);
        }
        return image;
    }
}

std::pair<Id, bool> Image(EmitContext& ctx, const IR::Value& index, IR::TextureInstInfo info) {
    const bool cache_on{Shader::W72TexCacheEnabled()};
    if (info.type == TextureType::Buffer) {
        const ImageBufferDefinition def{ctx.image_buffers.at(info.descriptor_index)};
        if (def.count > 1) {
            const Id idx{index.IsImmediate() ? ctx.Const(index.U32()) : ctx.Def(index)};
            const EmitContext::TexHandleKey key{3U, info.descriptor_index, idx.value};
            if (cache_on) {
                if (const auto it = ctx.bb_tex_handle_cache.find(key);
                    it != ctx.bb_tex_handle_cache.end()) {
                    return {it->second, def.is_integer};
                }
            }
            const bool non_uniform{
                MarkNonUniform(ctx, idx, index, NonUniformKind::StorageTexelBuffer)};
            const Id ptr{ctx.OpAccessChain(def.pointer_type, def.id, idx)};
            const Id image{ctx.OpLoad(def.image_type, ptr)};
            if (non_uniform) {
                DecorateNonUniform(ctx, ptr);
                DecorateNonUniform(ctx, image);
            }
            if (cache_on) {
                ctx.bb_tex_handle_cache.emplace(key, image);
            }
            return {image, def.is_integer};
        }
        const EmitContext::TexHandleKey key{3U, info.descriptor_index, 0U};
        if (cache_on) {
            if (const auto it = ctx.bb_tex_handle_cache.find(key);
                it != ctx.bb_tex_handle_cache.end()) {
                return {it->second, def.is_integer};
            }
        }
        const Id image{ctx.OpLoad(def.image_type, def.id)};
        if (cache_on) {
            ctx.bb_tex_handle_cache.emplace(key, image);
        }
        return {image, def.is_integer};
    } else {
        const ImageDefinition def{ctx.images.at(info.descriptor_index)};
        if (def.count > 1) {
            const Id idx{index.IsImmediate() ? ctx.Const(index.U32()) : ctx.Def(index)};
            const EmitContext::TexHandleKey key{4U, info.descriptor_index, idx.value};
            if (cache_on) {
                if (const auto it = ctx.bb_tex_handle_cache.find(key);
                    it != ctx.bb_tex_handle_cache.end()) {
                    return {it->second, def.is_integer};
                }
            }
            const bool non_uniform{MarkNonUniform(ctx, idx, index, NonUniformKind::StorageImage)};
            const Id ptr{ctx.OpAccessChain(def.pointer_type, def.id, idx)};
            const Id image{ctx.OpLoad(def.image_type, ptr)};
            if (non_uniform) {
                DecorateNonUniform(ctx, ptr);
                DecorateNonUniform(ctx, image);
            }
            if (cache_on) {
                ctx.bb_tex_handle_cache.emplace(key, image);
            }
            return {image, def.is_integer};
        }
        const EmitContext::TexHandleKey key{4U, info.descriptor_index, 0U};
        if (cache_on) {
            if (const auto it = ctx.bb_tex_handle_cache.find(key);
                it != ctx.bb_tex_handle_cache.end()) {
                return {it->second, def.is_integer};
            }
        }
        const Id image{ctx.OpLoad(def.image_type, def.id)};
        if (cache_on) {
            ctx.bb_tex_handle_cache.emplace(key, image);
        }
        return {image, def.is_integer};
    }
}

bool IsTextureMsaa(EmitContext& ctx, const IR::TextureInstInfo& info) {
    if (info.type == TextureType::Buffer) {
        return false;
    }
    return ctx.textures.at(info.descriptor_index).is_multisample;
}

bool IsTextureInteger(EmitContext& ctx, const IR::TextureInstInfo& info) {
    if (info.type == TextureType::Buffer) {
        return false;
    }
    return ctx.textures.at(info.descriptor_index).is_integer;
}

Id Decorate(EmitContext& ctx, IR::Inst* inst, Id sample) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    if (info.relaxed_precision != 0) {
        ctx.MarkRelaxedPrecision(sample);
    }
    return sample;
}

bool IsBoundedSamF16(const EmitContext& ctx, const IR::Inst* inst, const IR::TextureInstInfo& info,
                     bool is_dref, bool is_integer) noexcept {
    if (ctx.stage != Stage::Fragment || !Shader::W78BoundedSamF16Enabled() || is_integer ||
        inst->HasAssociatedPseudoOperation()) {
        return false;
    }
    if (is_dref || info.is_depth != 0) {
        return true;
    }
    return info.descriptor_index < 64U &&
           ((ctx.runtime_info.bounded_unorm_tex_mask >> info.descriptor_index) & 1ULL) != 0ULL;
}

template <typename MethodPtrType, typename... Args>
Id Emit(MethodPtrType sparse_ptr, MethodPtrType non_sparse_ptr, EmitContext& ctx, IR::Inst* inst,
        Id result_type, Args&&... args) {
    IR::Inst* const sparse{inst->GetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp)};
    if (!sparse) {
        return Decorate(ctx, inst, (ctx.*non_sparse_ptr)(result_type, std::forward<Args>(args)...));
    }
    const Id struct_type{ctx.TypeStruct(ctx.U32[1], result_type)};
    const Id sample{(ctx.*sparse_ptr)(struct_type, std::forward<Args>(args)...)};
    const Id resident_code{ctx.OpCompositeExtract(ctx.U32[1], sample, 0U)};
    sparse->SetDefinition(ctx.OpImageSparseTexelsResident(ctx.U1, resident_code));
    sparse->Invalidate();
    Decorate(ctx, inst, sample);
    return ctx.OpCompositeExtract(result_type, sample, 1U);
}

bool IsDynamicPtp(IR::Inst* inst, const IR::Value& offset, const IR::Value& offset2) {
    if (offset2.IsEmpty() || offset.IsEmpty() ||
        inst->GetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp)) {
        return false;
    }
    const auto constant{[](const IR::Value& value) {
        return value.IsImmediate() || value.InstRecursive()->AreAllArgsImmediates();
    }};
    return !constant(offset) || !constant(offset2);
}

// Per-tap offsets the IR could not fold to constants (ConstOffsets must be constant): one gather
// per tap with a runtime Offset, keeping the i0,j0 texel (w) of each footprint, which is the
// texel a per-tap gather returns for that tap.
template <typename GatherFn>
Id GatherDynamicPtp(EmitContext& ctx, bool is_integer, Id result_type, const IR::Value& offset,
                    const IR::Value& offset2, GatherFn&& gather) {
    const std::array packed{ctx.Def(offset), ctx.Def(offset2)};
    const Id component_type{is_integer ? ctx.U32[1] : ctx.F32[1]};
    std::array<Id, 4> texels;
    for (u32 tap = 0; tap < 4; ++tap) {
        const Id vector{packed[tap / 2]};
        const u32 first{(tap % 2) * 2};
        const Id x{ctx.OpBitcast(ctx.S32[1], ctx.OpCompositeExtract(ctx.U32[1], vector, first))};
        const Id y{ctx.OpBitcast(ctx.S32[1], ctx.OpCompositeExtract(ctx.U32[1], vector, first + 1))};
        const Id tap_offset{ctx.OpCompositeConstruct(ctx.S32[2], x, y)};
        texels[tap] = ctx.OpCompositeExtract(component_type, gather(tap_offset), 3U);
    }
    return ctx.OpCompositeConstruct(result_type, std::span<const Id>{texels.data(), texels.size()});
}

Id IsScaled(EmitContext& ctx, const IR::Value& index, Id member_index, u32 base_index) {
    const Id push_constant_u32{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U32[1])};
    Id bit{};
    if (index.IsImmediate()) {
        // Use BitwiseAnd instead of BitfieldExtract for better codegen on Nvidia OpenGL.
        // LOP32I.NZ is used to set the predicate rather than BFE+ISETP.
        const u32 index_value{index.U32() + base_index};
        const Id word_index{ctx.Const(index_value / 32)};
        const Id bit_index_mask{ctx.Const(1u << (index_value % 32))};
        const Id pointer{ctx.OpAccessChain(push_constant_u32, ctx.rescaling_push_constants,
                                           member_index, word_index)};
        const Id word{ctx.OpLoad(ctx.U32[1], pointer)};
        bit = ctx.OpBitwiseAnd(ctx.U32[1], word, bit_index_mask);
    } else {
        Id index_value{ctx.Def(index)};
        if (base_index != 0) {
            index_value = ctx.OpIAdd(ctx.U32[1], index_value, ctx.Const(base_index));
        }
        const Id word_index{ctx.OpShiftRightLogical(ctx.U32[1], index_value, ctx.Const(5u))};
        const Id bit_index{ctx.OpBitwiseAnd(ctx.U32[1], index_value, ctx.Const(31u))};
        const Id pointer{ctx.OpAccessChain(push_constant_u32, ctx.rescaling_push_constants,
                                           member_index, word_index)};
        const Id word{ctx.OpLoad(ctx.U32[1], pointer)};
        const Id bit_index_mask{ctx.OpShiftLeftLogical(ctx.U32[1], ctx.Const(1u), bit_index)};
        bit = ctx.OpBitwiseAnd(ctx.U32[1], word, bit_index_mask);
    }
    return ctx.OpINotEqual(ctx.U1, bit, ctx.u32_zero_value);
}

Id BitTest(EmitContext& ctx, Id mask, Id bit) {
    const Id shifted{ctx.OpShiftRightLogical(ctx.U32[1], mask, bit)};
    const Id bit_value{ctx.OpBitwiseAnd(ctx.U32[1], shifted, ctx.Const(1u))};
    return ctx.OpINotEqual(ctx.U1, bit_value, ctx.u32_zero_value);
}

Id ImageGatherSubpixelOffset(EmitContext& ctx, const IR::TextureInstInfo& info, Id texture,
                             Id coords) {
    // Apply a subpixel offset of 1/512 the texel size of the texture to ensure same rounding on
    // AMD hardware as on Maxwell or other Nvidia architectures.
    switch (info.type) {
    case TextureType::Color2D:
    case TextureType::Color2DRect: {
        const Id nudge{ctx.Const(0x1p-9f)};
        const Id image_size{ctx.OpImageQuerySizeLod(ctx.U32[2], texture, ctx.u32_zero_value)};
        const Id offset{ctx.OpFDiv(ctx.F32[2], ctx.ConstantComposite(ctx.F32[2], nudge, nudge),
                                   ctx.OpConvertUToF(ctx.F32[2], image_size))};
        return ctx.OpFAdd(ctx.F32[2], coords, offset);
    }
    case TextureType::ColorArray2D: {
        const Id nudge{ctx.Const(0x1p-9f)};
        const Id image_size{ctx.OpImageQuerySizeLod(ctx.U32[3], texture, ctx.u32_zero_value)};
        const Id size_xy{ctx.OpVectorShuffle(ctx.U32[2], image_size, image_size, 0, 1)};
        const Id coords_xy{ctx.OpVectorShuffle(ctx.F32[2], coords, coords, 0, 1)};
        const Id layer{ctx.OpCompositeExtract(ctx.F32[1], coords, 2)};
        const Id nudged_xy{ctx.OpFAdd(
            ctx.F32[2], coords_xy,
            ctx.OpFDiv(ctx.F32[2], ctx.ConstantComposite(ctx.F32[2], nudge, nudge),
                       ctx.OpConvertUToF(ctx.F32[2], size_xy)))};
        return ctx.OpCompositeConstruct(ctx.F32[3], ctx.OpCompositeExtract(ctx.F32[1], nudged_xy, 0),
                                        ctx.OpCompositeExtract(ctx.F32[1], nudged_xy, 1), layer);
    }
    default:
        // (claysong) a cube's coordinates are a direction: no texel to nudge by, and its size query has two components, not
        // three (the cube case here made invalid SPIR-V: OpImageQuerySizeLod's result of three components on a cube)
        return coords;
    }
}

void AddOffsetToCoordinates(EmitContext& ctx, const IR::TextureInstInfo& info, Id& coords,
                            Id offset) {
    if (!Sirit::ValidId(offset)) {
        return;
    }

    Id result_type{};
    switch (info.type) {
    case TextureType::Buffer:
    case TextureType::Color1D: {
        result_type = ctx.U32[1];
        break;
    }
    case TextureType::ColorArray1D:
        offset = ctx.OpCompositeConstruct(ctx.U32[2], offset, ctx.u32_zero_value);
        [[fallthrough]];
    case TextureType::Color2D:
    case TextureType::Color2DRect: {
        result_type = ctx.U32[2];
        break;
    }
    case TextureType::ColorArray2D:
        offset = ctx.OpCompositeConstruct(ctx.U32[3], ctx.OpCompositeExtract(ctx.U32[1], offset, 0),
                                          ctx.OpCompositeExtract(ctx.U32[1], offset, 1),
                                          ctx.u32_zero_value);
        [[fallthrough]];
    case TextureType::Color3D: {
        result_type = ctx.U32[3];
        break;
    }
    case TextureType::ColorCube:
    case TextureType::ColorArrayCube:
        return;
    }
    coords = ctx.OpIAdd(result_type, coords, offset);
}
// (claysong, mma_layout.h fetch_bounds) Whether a texel fetch of image at coords (with its level, or its sample, when it has one)
// is inside the image, as U1; coords, lod and sample are made ones that are (a coordinate out of range 0, a level or sample past
// the last 0), so that the fetch itself never leaves the image, and the caller answers zero for it. NVIDIA's GPUs answer an
// out-of-bounds fetch with zero (measured on an RTX 3090 with robustness off: every texture type, past each edge, past the last
// level and the last sample; the alpha of a format without one is 1 there, as in range, and 0 here: the translation does not
// know the format). Vulkan leaves such a fetch undefined without robustImageAccess, and on AMD the ground fog's depth reads at
// points projected off screen took the other branch: a pale box at the screen's edges (found by ClayFlute of Lain's author on
// an RX 9070). Id{}: a type left as it was: a texel buffer while robustBufferAccess2 is on (on by default: the Robust buffers
// row), which answers its out-of-bounds reads with zero already (fetch_bounds_buffers), and the cube types, which no fetch reads
Id FetchInBounds(EmitContext& ctx, const IR::TextureInstInfo& info, Id image, Id& coords, Id& lod, Id& sample) {
    u32 dims{};
    switch (info.type) {
    case TextureType::Buffer:
        if (!fetch_bounds_buffers) {
            return Id{};
        }
        dims = 1;
        break;
    case TextureType::Color1D:
        dims = 1;
        break;
    case TextureType::ColorArray1D:
    case TextureType::Color2D:
    case TextureType::Color2DRect:
        dims = 2;
        break;
    case TextureType::ColorArray2D:
    case TextureType::Color3D:
        dims = 3;
        break;
    default:
        return Id{};
    }
    const Id size_type{ctx.U32[dims]};
    Id level_ok{};
    Id size{};
    if (Sirit::ValidId(lod)) {
        const Id levels{ctx.OpImageQueryLevels(ctx.U32[1], image)};
        level_ok = ctx.OpULessThan(ctx.U1, lod, levels);
        lod = ctx.OpSelect(ctx.U32[1], level_ok, lod, ctx.u32_zero_value);
        size = ctx.OpImageQuerySizeLod(size_type, image, lod);
    } else {
        size = ctx.OpImageQuerySize(size_type, image);   // (a texel buffer, or a multisampled image)
    }
    // (unsigned: a negative coordinate is past the end too)
    const Id inside{ctx.OpULessThan(dims == 1 ? ctx.U1 : ctx.TypeVector(ctx.U1, dims), coords, size)};
    coords = ctx.OpSelect(size_type, inside, coords, ctx.ConstantNull(size_type));
    Id in_bounds{dims == 1 ? inside : ctx.OpAll(ctx.U1, inside)};
    if (Sirit::ValidId(level_ok)) {
        in_bounds = ctx.OpLogicalAnd(ctx.U1, in_bounds, level_ok);
    }
    if (Sirit::ValidId(sample)) {
        const Id sample_ok{ctx.OpULessThan(ctx.U1, sample, ctx.OpImageQuerySamples(ctx.U32[1], image))};
        sample = ctx.OpSelect(ctx.U32[1], sample_ok, sample, ctx.u32_zero_value);
        in_bounds = ctx.OpLogicalAnd(ctx.U1, in_bounds, sample_ok);
    }
    return in_bounds;
}
} // Anonymous namespace

Id EmitBindlessImageSampleImplicitLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageSampleExplicitLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageSampleDrefImplicitLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageSampleDrefExplicitLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageGather(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageGatherDref(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageFetch(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageQueryDimensions(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageQueryLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageGradient(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageRead(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBindlessImageWrite(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageSampleImplicitLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageSampleExplicitLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageSampleDrefImplicitLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageSampleDrefExplicitLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageGather(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageGatherDref(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageFetch(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageQueryDimensions(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageQueryLod(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageGradient(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageRead(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

Id EmitBoundImageWrite(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

template <typename EmitFn>
Id EmitWithMatTableFastPath(EmitContext& ctx, IR::TextureInstInfo info, Id result_type,
                            EmitFn&& emit_fn) {
    const TextureDefinition& def{ctx.textures.at(info.descriptor_index)};
    const Id mat_id{ctx.batch_mat_id};
    const Id sg_scope{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
    const Id all_eq{ctx.OpGroupNonUniformAllEqual(ctx.U1, sg_scope, mat_id)};
    const Id fast_lbl{ctx.OpLabel()};
    const Id slow_lbl{ctx.OpLabel()};
    const Id merge_lbl{ctx.OpLabel()};
    ctx.OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
    ctx.OpBranchConditional(all_eq, fast_lbl, slow_lbl);
    ctx.AddLabel(fast_lbl);
    const Id uni_idx{ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], sg_scope, mat_id)};
    const Id fast_ptr{ctx.OpAccessChain(def.pointer_type, def.id, uni_idx)};
    const Id fast_obj{ctx.OpLoad(def.sampled_type, fast_ptr)};
    const Id fast_res{emit_fn(fast_obj)};
    ctx.OpBranch(merge_lbl);
    ctx.AddLabel(slow_lbl);
    const Id nu_idx{ctx.OpBitwiseOr(ctx.U32[1], mat_id, ctx.u32_zero_value)};
    DecorateNonUniform(ctx, nu_idx);
    ctx.uses_nonuniform_sampled_image = true;
    const Id slow_ptr{ctx.OpAccessChain(def.pointer_type, def.id, nu_idx)};
    DecorateNonUniform(ctx, slow_ptr);
    const Id slow_obj{ctx.OpLoad(def.sampled_type, slow_ptr)};
    DecorateNonUniform(ctx, slow_obj);
    const Id slow_res{emit_fn(slow_obj)};
    ctx.OpBranch(merge_lbl);
    ctx.AddLabel(merge_lbl);
    return ctx.OpPhi(result_type, fast_res, fast_lbl, slow_res, slow_lbl);
}

Id EmitImageSampleImplicitLod(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords,
                              Id bias_lc, const IR::Value& offset) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const bool is_integer{IsTextureInteger(ctx, info)};
    const Id result_type{is_integer ? ctx.U32[4] : ctx.F32[4]};
    const bool single_mip_exact{
        ctx.stage == Stage::Fragment && !info.has_bias && !info.has_lod_clamp &&
        info.descriptor_index < 64U &&
        ((ctx.runtime_info.single_mip_exact_tex_mask >> info.descriptor_index) & 1ULL) != 0ULL};
    const bool use_mat_fast{ctx.textures.at(info.descriptor_index).is_mat_table &&
                            Sirit::ValidId(ctx.batch_mat_id) && !inst->GetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp)};
    Id color;
    if (ctx.stage == Stage::Fragment && !single_mip_exact) {
        const ImageOperands operands(ctx, info.has_bias != 0, false, info.has_lod_clamp != 0,
                                     bias_lc, offset);
        if (use_mat_fast) {
            color = EmitWithMatTableFastPath(ctx, info, result_type, [&](Id tex) {
                return Emit(&EmitContext::OpImageSparseSampleImplicitLod,
                            &EmitContext::OpImageSampleImplicitLod, ctx, inst, result_type, tex,
                            coords, operands.MaskOptional(), operands.Span());
            });
        } else {
            color = Emit(&EmitContext::OpImageSparseSampleImplicitLod,
                        &EmitContext::OpImageSampleImplicitLod, ctx, inst, result_type,
                        Texture(ctx, info, index), coords, operands.MaskOptional(), operands.Span());
        }
    } else {
        // We can't use implicit lods on non-fragment stages on SPIR-V. Maxwell hardware behaves as
        // if the lod was explicitly zero.  This may change on Turing with implicit compute
        // derivatives. Also used in Fragment when runtime verified single-mip exactness.
        const Id lod{ctx.Const(0.0f)};
        const ImageOperands operands(ctx, false, true, info.has_lod_clamp != 0, lod, offset);
        if (use_mat_fast) {
            color = EmitWithMatTableFastPath(ctx, info, result_type, [&](Id tex) {
                return Emit(&EmitContext::OpImageSparseSampleExplicitLod,
                            &EmitContext::OpImageSampleExplicitLod, ctx, inst, result_type, tex,
                            coords, operands.Mask(), operands.Span());
            });
        } else {
            color = Emit(&EmitContext::OpImageSparseSampleExplicitLod,
                        &EmitContext::OpImageSampleExplicitLod, ctx, inst, result_type,
                        Texture(ctx, info, index), coords, operands.Mask(), operands.Span());
        }
    }
    if (IsBoundedSamF16(ctx, inst, info, false, is_integer)) {
        ctx.MarkRelaxedPrecision(color);
        ctx.bounded_sam_f16_insts.insert(inst);
    }
    return is_integer ? ctx.OpBitcast(ctx.F32[4], color) : color;
}

Id EmitImageSampleExplicitLod(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords,
                              Id lod, const IR::Value& offset) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const bool is_integer{IsTextureInteger(ctx, info)};
    const Id result_type{is_integer ? ctx.U32[4] : ctx.F32[4]};
    const ImageOperands operands(ctx, false, true, false, lod, offset);

    const bool use_mat_fast{ctx.textures.at(info.descriptor_index).is_mat_table &&
                            Sirit::ValidId(ctx.batch_mat_id) && !inst->GetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp)};
    Id result = use_mat_fast
                    ? EmitWithMatTableFastPath(ctx, info, result_type, [&](Id tex) {
                          return Emit(&EmitContext::OpImageSparseSampleExplicitLod,
                                      &EmitContext::OpImageSampleExplicitLod, ctx, inst,
                                      result_type, tex, coords, operands.Mask(), operands.Span());
                      })
                    : Emit(&EmitContext::OpImageSparseSampleExplicitLod,
                           &EmitContext::OpImageSampleExplicitLod, ctx, inst, result_type,
                           Texture(ctx, info, index), coords, operands.Mask(), operands.Span());
    const bool bounded{IsBoundedSamF16(ctx, inst, info, false, is_integer)};
    if (bounded) {
        ctx.MarkRelaxedPrecision(result);
        ctx.bounded_sam_f16_insts.insert(inst);
    }
#ifdef __ANDROID__
    if (!is_integer && Settings::values.fix_bloom_effects.GetValue()) {
        result = ctx.OpVectorTimesScalar(ctx.F32[4], result, ctx.Const(0.98f));
        if (bounded) {
            ctx.MarkRelaxedPrecision(result);
        }
    }
#endif
    return is_integer ? ctx.OpBitcast(ctx.F32[4], result) : result;
}

Id EmitImageSampleDrefImplicitLod(EmitContext& ctx, IR::Inst* inst, const IR::Value& index,
                                  Id coords, Id dref, Id bias_lc, const IR::Value& offset) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const bool single_mip_exact{
        ctx.stage == Stage::Fragment && !info.has_bias && !info.has_lod_clamp &&
        info.descriptor_index < 64U &&
        ((ctx.runtime_info.single_mip_exact_tex_mask >> info.descriptor_index) & 1ULL) != 0ULL};
    Id result{};
    if (ctx.stage == Stage::Fragment && !single_mip_exact) {
        const ImageOperands operands(ctx, info.has_bias != 0, false, info.has_lod_clamp != 0,
                                     bias_lc, offset);
        result = Emit(&EmitContext::OpImageSparseSampleDrefImplicitLod,
                      &EmitContext::OpImageSampleDrefImplicitLod, ctx, inst, ctx.F32[1],
                      Texture(ctx, info, index), coords, dref, operands.MaskOptional(),
                      operands.Span());
    } else {
        // Implicit lods in compute behave on hardware as if sampling from LOD 0.
        // This check is to ensure all drivers behave this way.
        const Id lod{ctx.Const(0.0f)};
        const ImageOperands operands(ctx, false, true, false, lod, offset);
        result = Emit(&EmitContext::OpImageSparseSampleDrefExplicitLod,
                      &EmitContext::OpImageSampleDrefExplicitLod, ctx, inst, ctx.F32[1],
                      Texture(ctx, info, index), coords, dref, operands.Mask(), operands.Span());
    }
    if (IsBoundedSamF16(ctx, inst, info, true, false)) {
        ctx.MarkRelaxedPrecision(result);
        ctx.bounded_sam_f16_insts.insert(inst);
    }
    return result;
}

Id EmitImageSampleDrefExplicitLod(EmitContext& ctx, IR::Inst* inst, const IR::Value& index,
                                  Id coords, Id dref, Id lod, const IR::Value& offset) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const ImageOperands operands(ctx, false, true, false, lod, offset);
    const Id result{Emit(&EmitContext::OpImageSparseSampleDrefExplicitLod,
                         &EmitContext::OpImageSampleDrefExplicitLod, ctx, inst, ctx.F32[1],
                         Texture(ctx, info, index), coords, dref, operands.Mask(), operands.Span())};
    if (IsBoundedSamF16(ctx, inst, info, true, false)) {
        ctx.MarkRelaxedPrecision(result);
        ctx.bounded_sam_f16_insts.insert(inst);
    }
    return result;
}

Id EmitImageGather(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords,
                   const IR::Value& offset, const IR::Value& offset2) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const bool is_integer{IsTextureInteger(ctx, info)};
    const Id result_type{is_integer ? ctx.U32[4] : ctx.F32[4]};
    if (ctx.profile.need_gather_subpixel_offset) {
        coords = ImageGatherSubpixelOffset(ctx, info, TextureImage(ctx, info, index), coords);
    }
    if (IsDynamicPtp(inst, offset, offset2)) {
        const Id texture{Texture(ctx, info, index)};
        const Id component{ctx.Const(info.gather_component)};
        const Id color{GatherDynamicPtp(ctx, is_integer, result_type, offset, offset2, [&](Id tap_offset) {
            return Decorate(ctx, inst,
                            ctx.OpImageGather(result_type, texture, coords, component,
                                              spv::ImageOperandsMask::Offset,
                                              std::span<const Id>{&tap_offset, 1}));
        })};
        if (Shader::W82VgprLoopU16SamEnabled() && ctx.stage == Stage::Fragment && !is_integer &&
            info.is_depth == 0 && !inst->HasAssociatedPseudoOperation() &&
            info.descriptor_index < 64U &&
            ((ctx.runtime_info.bounded_unorm_tex_mask >> info.descriptor_index) & 1ULL) != 0ULL) {
            ctx.MarkRelaxedPrecision(color);
            ctx.bounded_sam_f16_insts.insert(inst);
            Shader::GetW82VgprStats().sam_gather_grad_f16.fetch_add(1, std::memory_order_relaxed);
        }
        return is_integer ? ctx.OpBitcast(ctx.F32[4], color) : color;
    }
    const ImageOperands operands(ctx, offset, offset2);
    const Id color{Emit(&EmitContext::OpImageSparseGather, &EmitContext::OpImageGather, ctx, inst,
                        result_type, Texture(ctx, info, index), coords,
                        ctx.Const(info.gather_component), operands.MaskOptional(),
                        operands.Span())};
    if (Shader::W82VgprLoopU16SamEnabled() && ctx.stage == Stage::Fragment && !is_integer &&
        info.is_depth == 0 && !inst->HasAssociatedPseudoOperation() &&
        info.descriptor_index < 64U &&
        ((ctx.runtime_info.bounded_unorm_tex_mask >> info.descriptor_index) & 1ULL) != 0ULL) {
        ctx.MarkRelaxedPrecision(color);
        ctx.bounded_sam_f16_insts.insert(inst);
        Shader::GetW82VgprStats().sam_gather_grad_f16.fetch_add(1, std::memory_order_relaxed);
    }
    return is_integer ? ctx.OpBitcast(ctx.F32[4], color) : color;
}

Id EmitImageGatherDref(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords,
                       const IR::Value& offset, const IR::Value& offset2, Id dref) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const bool is_integer{IsTextureInteger(ctx, info)};
    const Id result_type{is_integer ? ctx.U32[4] : ctx.F32[4]};
    if (ctx.profile.need_gather_subpixel_offset) {
        coords = ImageGatherSubpixelOffset(ctx, info, TextureImage(ctx, info, index), coords);
    }
    if (IsDynamicPtp(inst, offset, offset2)) {
        const Id texture{Texture(ctx, info, index)};
        const Id color{GatherDynamicPtp(ctx, is_integer, result_type, offset, offset2, [&](Id tap_offset) {
            return Decorate(ctx, inst,
                            ctx.OpImageDrefGather(result_type, texture, coords, dref,
                                                  spv::ImageOperandsMask::Offset,
                                                  std::span<const Id>{&tap_offset, 1}));
        })};
        if (Shader::W82VgprLoopU16SamEnabled() &&
            (ctx.stage == Stage::Fragment || ctx.stage == Stage::Compute) && !is_integer &&
            !inst->HasAssociatedPseudoOperation()) {
            ctx.MarkRelaxedPrecision(color);
            ctx.bounded_sam_f16_insts.insert(inst);
            Shader::GetW82VgprStats().sam_gather_grad_f16.fetch_add(1, std::memory_order_relaxed);
        }
        return is_integer ? ctx.OpBitcast(ctx.F32[4], color) : color;
    }
    const ImageOperands operands(ctx, offset, offset2);
    const Id color{Emit(&EmitContext::OpImageSparseDrefGather, &EmitContext::OpImageDrefGather,
                        ctx, inst, result_type, Texture(ctx, info, index), coords, dref,
                        operands.MaskOptional(), operands.Span())};
    if (Shader::W82VgprLoopU16SamEnabled() &&
        (ctx.stage == Stage::Fragment || ctx.stage == Stage::Compute) && !is_integer &&
        !inst->HasAssociatedPseudoOperation()) {
        ctx.MarkRelaxedPrecision(color);
        ctx.bounded_sam_f16_insts.insert(inst);
        Shader::GetW82VgprStats().sam_gather_grad_f16.fetch_add(1, std::memory_order_relaxed);
    }
    return is_integer ? ctx.OpBitcast(ctx.F32[4], color) : color;
}

Id EmitImageFetch(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords, Id offset,
                  Id lod, Id ms) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const bool is_integer{IsTextureInteger(ctx, info)};
    const Id result_type{is_integer ? ctx.U32[4] : ctx.F32[4]};
    AddOffsetToCoordinates(ctx, info, coords, offset);
    if (info.type == TextureType::Buffer) {
        lod = Id{};
    }
    if (Sirit::ValidId(ms)) {
        // This image is multisampled, lod must be implicit
        lod = Id{};
    }
    if (fetch_bounds) {   // (claysong: FetchInBounds)
        const Id image{TextureImage(ctx, info, index)};
        const Id in_bounds{FetchInBounds(ctx, info, image, coords, lod, ms)};
        const ImageOperands operands(lod, ms);
        Id color{Emit(&EmitContext::OpImageSparseFetch, &EmitContext::OpImageFetch, ctx, inst,
                      result_type, image, coords, operands.MaskOptional(), operands.Span())};
        if (Sirit::ValidId(in_bounds)) {
            color = ctx.OpSelect(result_type, in_bounds, color, ctx.ConstantNull(result_type));
        }
        return is_integer ? ctx.OpBitcast(ctx.F32[4], color) : color;
    }
    const ImageOperands operands(lod, ms);
    const Id color{Emit(&EmitContext::OpImageSparseFetch, &EmitContext::OpImageFetch, ctx, inst,
                        result_type, TextureImage(ctx, info, index), coords,
                        operands.MaskOptional(), operands.Span())};
    return is_integer ? ctx.OpBitcast(ctx.F32[4], color) : color;
}

Id EmitImageQueryDimensions(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id lod,
                            const IR::Value& skip_mips_val) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const Id image{TextureImage(ctx, info, index)};
    const Id zero{ctx.u32_zero_value};
    const bool skip_mips{skip_mips_val.U1()};
    const auto mips{[&] { return skip_mips ? zero : ctx.OpImageQueryLevels(ctx.U32[1], image); }};
    const bool is_msaa{IsTextureMsaa(ctx, info)};
    const bool uses_lod{!is_msaa && info.type != TextureType::Buffer};
    const auto query{[&](Id type) {
        return uses_lod ? ctx.OpImageQuerySizeLod(type, image, lod)
                        : ctx.OpImageQuerySize(type, image);
    }};
    switch (info.type) {
    case TextureType::Color1D:
        return ctx.OpCompositeConstruct(ctx.U32[4], query(ctx.U32[1]), zero, zero, mips());
    case TextureType::ColorArray1D:
    case TextureType::Color2D:
    case TextureType::ColorCube:
    case TextureType::Color2DRect:
        return ctx.OpCompositeConstruct(ctx.U32[4], query(ctx.U32[2]), zero, mips());
    case TextureType::ColorArray2D:
    case TextureType::Color3D:
    case TextureType::ColorArrayCube:
        return ctx.OpCompositeConstruct(ctx.U32[4], query(ctx.U32[3]), mips());
    case TextureType::Buffer:
        return ctx.OpCompositeConstruct(ctx.U32[4], query(ctx.U32[1]), zero, zero, mips());
    }
    throw LogicError("Unspecified image type {}", info.type.Value());
}

Id EmitImageQueryLod(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const Id zero{ctx.f32_zero_value};
    const Id sampler{Texture(ctx, info, index)};
    return ctx.OpCompositeConstruct(ctx.F32[4], ctx.OpImageQueryLod(ctx.F32[2], sampler, coords),
                                    zero, zero);
}

Id EmitImageGradient(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords,
                     Id derivatives, const IR::Value& offset, Id lod_clamp) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const bool is_integer{IsTextureInteger(ctx, info)};
    const Id result_type{is_integer ? ctx.U32[4] : ctx.F32[4]};
    // W79 MAIN-V4-5B: when the bound texture/sampler pair is runtime-verified single-mip exact
    // (one effective level, min filter == mag filter, no anisotropy; see
    // handle_is_single_mip_exact), the gradients can only select level 0 and the min/mag filter
    // (which are identical), so Grad sampling equals an explicit Lod 0.0 sample. Only 1D/2D
    // gradients (num_derivatives < 3: the 3-derivative form reuses `offset` as the second
    // derivative vector), no lod clamp, Fragment stage, non-table descriptor index < 64.
    if (Shader::W79GradSingleMipEnabled() && ctx.stage == Stage::Fragment &&
        info.num_derivatives < 3 && !info.has_lod_clamp && !info.has_bias &&
        info.descriptor_index < 64U &&
        ((ctx.runtime_info.single_mip_exact_tex_mask >> info.descriptor_index) & 1ULL) != 0ULL) {
        const Id lod{ctx.Const(0.0f)};
        const ImageOperands lod_operands(ctx, false, true, false, lod, offset);
        const Id lod_color{Emit(&EmitContext::OpImageSparseSampleExplicitLod,
                                &EmitContext::OpImageSampleExplicitLod, ctx, inst, result_type,
                                Texture(ctx, info, index), coords, lod_operands.Mask(),
                                lod_operands.Span())};
        if (Shader::W82VgprLoopU16SamEnabled() && ctx.stage == Stage::Fragment && !is_integer &&
            info.is_depth == 0 && !inst->HasAssociatedPseudoOperation() &&
            info.descriptor_index < 64U &&
            ((ctx.runtime_info.bounded_unorm_tex_mask >> info.descriptor_index) & 1ULL) != 0ULL) {
            ctx.MarkRelaxedPrecision(lod_color);
            ctx.bounded_sam_f16_insts.insert(inst);
            Shader::GetW82VgprStats().sam_gather_grad_f16.fetch_add(1, std::memory_order_relaxed);
        }
        return is_integer ? ctx.OpBitcast(ctx.F32[4], lod_color) : lod_color;
    }
    const auto operands = info.num_derivatives == 3
                              ? ImageOperands(ctx, info.has_lod_clamp != 0, derivatives,
                                              ctx.Def(offset), {}, lod_clamp)
                              : ImageOperands(ctx, info.has_lod_clamp != 0, derivatives,
                                              info.num_derivatives, offset, lod_clamp);
    const Id color{Emit(&EmitContext::OpImageSparseSampleExplicitLod,
                        &EmitContext::OpImageSampleExplicitLod, ctx, inst, result_type,
                        Texture(ctx, info, index), coords, operands.Mask(), operands.Span())};
    if (Shader::W82VgprLoopU16SamEnabled() && ctx.stage == Stage::Fragment && !is_integer &&
        info.is_depth == 0 && !inst->HasAssociatedPseudoOperation() &&
        info.descriptor_index < 64U &&
        ((ctx.runtime_info.bounded_unorm_tex_mask >> info.descriptor_index) & 1ULL) != 0ULL) {
        ctx.MarkRelaxedPrecision(color);
        ctx.bounded_sam_f16_insts.insert(inst);
        Shader::GetW82VgprStats().sam_gather_grad_f16.fetch_add(1, std::memory_order_relaxed);
    }
    return is_integer ? ctx.OpBitcast(ctx.F32[4], color) : color;
}

Id EmitImageRead(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    if (info.image_format == ImageFormat::Typeless && !ctx.profile.support_typeless_image_loads) {
        LOG_WARNING(Shader_SPIRV, "Typeless image read not supported by host");
        return ctx.ConstantNull(ctx.U32[4]);
    }
    const auto [image, is_integer] = Image(ctx, index, info);
    const Id result_type{is_integer ? ctx.U32[4] : ctx.F32[4]};
    Id color{Emit(&EmitContext::OpImageSparseRead, &EmitContext::OpImageRead, ctx, inst,
                  result_type, image, coords, std::nullopt, std::span<const Id>{})};
    if (!is_integer) {
        if (ctx.current_inst_relaxed && info.relaxed_precision == 0) {
            ctx.MarkRelaxedPrecision(color);
        }
        ctx.float_image_read_f32.emplace(inst, color);
        color = ctx.OpBitcast(ctx.U32[4], color);
    }
    return color;
}

void EmitImageWrite(EmitContext& ctx, IR::Inst* inst, const IR::Value& index, Id coords, Id color) {
    const auto info{inst->Flags<IR::TextureInstInfo>()};
    const auto [image, is_integer] = Image(ctx, index, info);
    if (!is_integer) {
        Id direct_color{};
        bool all_relaxed{ctx.frag_fp16_active};
        if (const IR::Inst* const ctor = inst->Arg(2).TryInstRecursive();
            ctor && ctor->GetOpcode() == IR::Opcode::CompositeConstructU32x4) {
            std::array<Id, 4> elems{};
            bool ok{true};
            for (size_t i = 0; i < 4; ++i) {
                const IR::Value arg{ctor->Arg(i).Resolve()};
                if (arg.IsImmediate()) {
                    elems[i] = ctx.Const(std::bit_cast<f32>(arg.U32()));
                } else if (const IR::Inst* const bc = arg.TryInstRecursive();
                           bc && bc->GetOpcode() == IR::Opcode::BitCastU32F32) {
                    elems[i] = ctx.Def(bc->Arg(0));
                    if (const IR::Inst* const f_inst = bc->Arg(0).TryInstRecursive();
                        f_inst && !ctx.relaxed_fp32_insts.contains(f_inst)) {
                        all_relaxed = false;
                    }
                } else {
                    ok = false;
                    break;
                }
            }
            if (ok) {
                direct_color = ctx.OpCompositeConstruct(ctx.F32[4], elems[0], elems[1], elems[2], elems[3]);
                if (all_relaxed) {
                    ctx.MarkRelaxedPrecision(direct_color);
                }
            }
        }
        color = Sirit::ValidId(direct_color) ? direct_color : ctx.OpBitcast(ctx.F32[4], color);
    }
    ctx.OpImageWrite(image, coords, color);
}

Id EmitIsTextureScaled(EmitContext& ctx, const IR::Value& index) {
    if (ctx.profile.unified_descriptor_binding) {
        const Id member_index{ctx.Const(ctx.rescaling_textures_member_index)};
        return IsScaled(ctx, index, member_index, ctx.texture_rescaling_index);
    } else {
        const Id composite{ctx.OpLoad(ctx.F32[4], ctx.rescaling_uniform_constant)};
        const Id mask_f32{ctx.OpCompositeExtract(ctx.F32[1], composite, 0u)};
        const Id mask{ctx.OpBitcast(ctx.U32[1], mask_f32)};
        return BitTest(ctx, mask, ctx.Def(index));
    }
}

Id EmitIsImageScaled(EmitContext& ctx, const IR::Value& index) {
    if (ctx.profile.unified_descriptor_binding) {
        const Id member_index{ctx.Const(ctx.rescaling_images_member_index)};
        return IsScaled(ctx, index, member_index, ctx.image_rescaling_index);
    } else {
        const Id composite{ctx.OpLoad(ctx.F32[4], ctx.rescaling_uniform_constant)};
        const Id mask_f32{ctx.OpCompositeExtract(ctx.F32[1], composite, 1u)};
        const Id mask{ctx.OpBitcast(ctx.U32[1], mask_f32)};
        return BitTest(ctx, mask, ctx.Def(index));
    }
}

} // namespace Shader::Backend::SPIRV
