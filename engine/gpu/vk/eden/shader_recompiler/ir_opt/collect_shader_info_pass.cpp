// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <atomic>
#include "common/alignment.h"
#include "shader_recompiler/environment.h"
#include "shader_recompiler/frontend/ir/modifiers.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"
#include "shader_recompiler/shader_info.h"

namespace Shader::Optimization {
namespace {
void AddConstantBufferDescriptor(Info& info, u32 index, u32 count) {
    if (count != 1) {
        throw NotImplementedException("Constant buffer descriptor indexing");
    }
    if ((info.constant_buffer_mask & (1U << index)) != 0) {
        return;
    }
    info.constant_buffer_mask |= 1U << index;

    auto& cbufs{info.constant_buffer_descriptors};
    cbufs.insert(std::ranges::lower_bound(cbufs, index, {}, &ConstantBufferDescriptor::index),
                 ConstantBufferDescriptor{
                     .index = index,
                     .count = 1,
                 });
}

void AddRegisterIndexedLdc(Info& info) {
    info.uses_cbuf_indirect = true;

    for (u32 i = 0; i < Info::MAX_INDIRECT_CBUFS; i++) {
        AddConstantBufferDescriptor(info, i, 1);

        // The shader can use any possible access size
        info.constant_buffer_used_sizes[i] = 0x10'000;
    }
}

u32 GetElementSize(IR::Type& used_type, Shader::IR::Opcode opcode) {
    switch (opcode) {
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
        used_type |= IR::Type::U8;
        return 1;
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
        used_type |= IR::Type::U16;
        return 2;
    case IR::Opcode::GetCbufU32:
        used_type |= IR::Type::U32;
        return 4;
    case IR::Opcode::GetCbufF32:
        used_type |= IR::Type::F32;
        return 4;
    case IR::Opcode::GetCbufU32x2:
        used_type |= IR::Type::U32x2;
        return 8;
    case IR::Opcode::GetCbufU32x4:
        used_type |= IR::Type::U32x4;
        return 16;
    default:
        throw InvalidArgument("Invalid opcode {}", opcode);
    }
}

void GetPatch(Info& info, IR::Patch patch) {
    if (!IR::IsGeneric(patch)) {
        throw NotImplementedException("Reading non-generic patch {}", patch);
    }
    info.uses_patches.at(IR::GenericPatchIndex(patch)) = true;
}

void SetPatch(Info& info, IR::Patch patch) {
    if (IR::IsGeneric(patch)) {
        info.uses_patches.at(IR::GenericPatchIndex(patch)) = true;
        return;
    }
    switch (patch) {
    case IR::Patch::TessellationLodLeft:
    case IR::Patch::TessellationLodTop:
    case IR::Patch::TessellationLodRight:
    case IR::Patch::TessellationLodBottom:
        info.stores_tess_level_outer = true;
        break;
    case IR::Patch::TessellationLodInteriorU:
    case IR::Patch::TessellationLodInteriorV:
        info.stores_tess_level_inner = true;
        break;
    default:
        throw NotImplementedException("Set patch {}", patch);
    }
}

void CheckCBufNVN(Info& info, IR::Inst& inst) {
    const IR::Value cbuf_index{inst.Arg(0)};
    if (!cbuf_index.IsImmediate()) {
        info.nvn_buffer_used.set();
        return;
    }
    const u32 index{cbuf_index.U32()};
    if (index != 0) {
        return;
    }
    const IR::Value cbuf_offset{inst.Arg(1)};
    if (!cbuf_offset.IsImmediate()) {
        info.nvn_buffer_used.set();
        return;
    }
    const u32 offset{cbuf_offset.U32()};
    const u32 descriptor_size{0x10};
    const u32 upper_limit{info.nvn_buffer_base + descriptor_size * 16};
    if (offset >= info.nvn_buffer_base && offset < upper_limit) {
        const std::size_t nvn_index{(offset - info.nvn_buffer_base) / descriptor_size};
        info.nvn_buffer_used.set(nvn_index, true);
    }
}

void VisitUsages(Info& info, IR::Inst& inst, Stage stage) {
    switch (inst.GetOpcode()) {
    case IR::Opcode::CompositeConstructF16x2:
    case IR::Opcode::CompositeConstructF16x3:
    case IR::Opcode::CompositeConstructF16x4:
    case IR::Opcode::CompositeExtractF16x2:
    case IR::Opcode::CompositeExtractF16x3:
    case IR::Opcode::CompositeExtractF16x4:
    case IR::Opcode::CompositeInsertF16x2:
    case IR::Opcode::CompositeInsertF16x3:
    case IR::Opcode::CompositeInsertF16x4:
    case IR::Opcode::SelectF16:
    case IR::Opcode::BitCastU16F16:
    case IR::Opcode::BitCastF16U16:
    case IR::Opcode::PackFloat2x16:
    case IR::Opcode::UnpackFloat2x16:
    case IR::Opcode::ConvertS16F16:
    case IR::Opcode::ConvertS32F16:
    case IR::Opcode::ConvertS64F16:
    case IR::Opcode::ConvertU16F16:
    case IR::Opcode::ConvertU32F16:
    case IR::Opcode::ConvertU64F16:
    case IR::Opcode::ConvertF16S8:
    case IR::Opcode::ConvertF16S16:
    case IR::Opcode::ConvertF16S32:
    case IR::Opcode::ConvertF16S64:
    case IR::Opcode::ConvertF16U8:
    case IR::Opcode::ConvertF16U16:
    case IR::Opcode::ConvertF16U32:
    case IR::Opcode::ConvertF16U64:
    case IR::Opcode::ConvertF16F32:
    case IR::Opcode::ConvertF32F16:
    case IR::Opcode::FPAbs16:
    case IR::Opcode::FPAdd16:
    case IR::Opcode::FPCeil16:
    case IR::Opcode::FPFloor16:
    case IR::Opcode::FPFma16:
    case IR::Opcode::FPMax16:
    case IR::Opcode::FPMin16:
    case IR::Opcode::FPMul16:
    case IR::Opcode::FPNeg16:
    case IR::Opcode::FPRoundEven16:
    case IR::Opcode::FPSaturate16:
    case IR::Opcode::FPClamp16:
    case IR::Opcode::FPTrunc16:
    case IR::Opcode::FPOrdEqual16:
    case IR::Opcode::FPUnordEqual16:
    case IR::Opcode::FPOrdNotEqual16:
    case IR::Opcode::FPUnordNotEqual16:
    case IR::Opcode::FPOrdLessThan16:
    case IR::Opcode::FPUnordLessThan16:
    case IR::Opcode::FPOrdGreaterThan16:
    case IR::Opcode::FPUnordGreaterThan16:
    case IR::Opcode::FPOrdLessThanEqual16:
    case IR::Opcode::FPUnordLessThanEqual16:
    case IR::Opcode::FPOrdGreaterThanEqual16:
    case IR::Opcode::FPUnordGreaterThanEqual16:
    case IR::Opcode::FPIsNan16:
    case IR::Opcode::GlobalAtomicAddF16x2:
    case IR::Opcode::GlobalAtomicMinF16x2:
    case IR::Opcode::GlobalAtomicMaxF16x2:
    case IR::Opcode::StorageAtomicAddF16x2:
    case IR::Opcode::StorageAtomicMinF16x2:
    case IR::Opcode::StorageAtomicMaxF16x2:
        info.uses_fp16 = true;
        break;
    case IR::Opcode::CompositeConstructF64x2:
    case IR::Opcode::CompositeConstructF64x3:
    case IR::Opcode::CompositeConstructF64x4:
    case IR::Opcode::CompositeExtractF64x2:
    case IR::Opcode::CompositeExtractF64x3:
    case IR::Opcode::CompositeExtractF64x4:
    case IR::Opcode::CompositeInsertF64x2:
    case IR::Opcode::CompositeInsertF64x3:
    case IR::Opcode::CompositeInsertF64x4:
    case IR::Opcode::SelectF64:
    case IR::Opcode::BitCastU64F64:
    case IR::Opcode::BitCastF64U64:
    case IR::Opcode::PackDouble2x32:
    case IR::Opcode::UnpackDouble2x32:
    case IR::Opcode::FPAbs64:
    case IR::Opcode::FPAdd64:
    case IR::Opcode::FPCeil64:
    case IR::Opcode::FPFloor64:
    case IR::Opcode::FPFma64:
    case IR::Opcode::FPMax64:
    case IR::Opcode::FPMin64:
    case IR::Opcode::FPMul64:
    case IR::Opcode::FPNeg64:
    case IR::Opcode::FPRecip64:
    case IR::Opcode::FPRecipSqrt64:
    case IR::Opcode::FPRoundEven64:
    case IR::Opcode::FPSaturate64:
    case IR::Opcode::FPClamp64:
    case IR::Opcode::FPTrunc64:
    case IR::Opcode::FPOrdEqual64:
    case IR::Opcode::FPUnordEqual64:
    case IR::Opcode::FPOrdNotEqual64:
    case IR::Opcode::FPUnordNotEqual64:
    case IR::Opcode::FPOrdLessThan64:
    case IR::Opcode::FPUnordLessThan64:
    case IR::Opcode::FPOrdGreaterThan64:
    case IR::Opcode::FPUnordGreaterThan64:
    case IR::Opcode::FPOrdLessThanEqual64:
    case IR::Opcode::FPUnordLessThanEqual64:
    case IR::Opcode::FPOrdGreaterThanEqual64:
    case IR::Opcode::FPUnordGreaterThanEqual64:
    case IR::Opcode::FPIsNan64:
    case IR::Opcode::ConvertS16F64:
    case IR::Opcode::ConvertS32F64:
    case IR::Opcode::ConvertS64F64:
    case IR::Opcode::ConvertU16F64:
    case IR::Opcode::ConvertU32F64:
    case IR::Opcode::ConvertU64F64:
    case IR::Opcode::ConvertF32F64:
    case IR::Opcode::ConvertF64F32:
    case IR::Opcode::ConvertF64S8:
    case IR::Opcode::ConvertF64S16:
    case IR::Opcode::ConvertF64S32:
    case IR::Opcode::ConvertF64S64:
    case IR::Opcode::ConvertF64U8:
    case IR::Opcode::ConvertF64U16:
    case IR::Opcode::ConvertF64U32:
    case IR::Opcode::ConvertF64U64:
        info.uses_fp64 = true;
        break;
    default:
        break;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::UndefU8:
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::WriteGlobalU8:
    case IR::Opcode::WriteGlobalS8:
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadStorageS8:
    case IR::Opcode::WriteStorageU8:
    case IR::Opcode::WriteStorageS8:
    case IR::Opcode::LoadSharedU8:
    case IR::Opcode::LoadSharedS8:
    case IR::Opcode::WriteSharedU8:
    case IR::Opcode::SelectU8:
    case IR::Opcode::ConvertF16S8:
    case IR::Opcode::ConvertF16U8:
    case IR::Opcode::ConvertF32S8:
    case IR::Opcode::ConvertF32U8:
    case IR::Opcode::ConvertF64S8:
    case IR::Opcode::ConvertF64U8:
        info.uses_int8 = true;
        break;
    default:
        break;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::UndefU16:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::WriteGlobalU16:
    case IR::Opcode::WriteGlobalS16:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadStorageS16:
    case IR::Opcode::WriteStorageU16:
    case IR::Opcode::WriteStorageS16:
    case IR::Opcode::LoadSharedU16:
    case IR::Opcode::LoadSharedS16:
    case IR::Opcode::WriteSharedU16:
    case IR::Opcode::SelectU16:
    case IR::Opcode::BitCastU16F16:
    case IR::Opcode::BitCastF16U16:
    case IR::Opcode::ConvertS16F16:
    case IR::Opcode::ConvertS16F32:
    case IR::Opcode::ConvertS16F64:
    case IR::Opcode::ConvertU16F16:
    case IR::Opcode::ConvertU16F32:
    case IR::Opcode::ConvertU16F64:
    case IR::Opcode::ConvertF16S16:
    case IR::Opcode::ConvertF16U16:
    case IR::Opcode::ConvertF32S16:
    case IR::Opcode::ConvertF32U16:
    case IR::Opcode::ConvertF64S16:
    case IR::Opcode::ConvertF64U16:
        info.uses_int16 = true;
        break;
    default:
        break;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::UndefU64:
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::LoadGlobal32:
    case IR::Opcode::LoadGlobal64:
    case IR::Opcode::LoadGlobal128:
    case IR::Opcode::WriteGlobalU8:
    case IR::Opcode::WriteGlobalS8:
    case IR::Opcode::WriteGlobalU16:
    case IR::Opcode::WriteGlobalS16:
    case IR::Opcode::WriteGlobal32:
    case IR::Opcode::WriteGlobal64:
    case IR::Opcode::WriteGlobal128:
    case IR::Opcode::SelectU64:
    case IR::Opcode::BitCastU64F64:
    case IR::Opcode::BitCastF64U64:
    case IR::Opcode::PackUint2x32:
    case IR::Opcode::UnpackUint2x32:
    case IR::Opcode::IAdd64:
    case IR::Opcode::ISub64:
    case IR::Opcode::INeg64:
    case IR::Opcode::ShiftLeftLogical64:
    case IR::Opcode::ShiftRightLogical64:
    case IR::Opcode::ShiftRightArithmetic64:
    case IR::Opcode::ConvertS64F16:
    case IR::Opcode::ConvertS64F32:
    case IR::Opcode::ConvertS64F64:
    case IR::Opcode::ConvertU64F16:
    case IR::Opcode::ConvertU64F32:
    case IR::Opcode::ConvertU64F64:
    case IR::Opcode::ConvertU64U32:
    case IR::Opcode::ConvertU32U64:
    case IR::Opcode::ConvertF16U64:
    case IR::Opcode::ConvertF32U64:
    case IR::Opcode::ConvertF64U64:
    case IR::Opcode::SharedAtomicExchange64:
    case IR::Opcode::GlobalAtomicIAdd64:
    case IR::Opcode::GlobalAtomicSMin64:
    case IR::Opcode::GlobalAtomicUMin64:
    case IR::Opcode::GlobalAtomicSMax64:
    case IR::Opcode::GlobalAtomicUMax64:
    case IR::Opcode::GlobalAtomicAnd64:
    case IR::Opcode::GlobalAtomicOr64:
    case IR::Opcode::GlobalAtomicXor64:
    case IR::Opcode::GlobalAtomicExchange64:
    case IR::Opcode::StorageAtomicIAdd64:
    case IR::Opcode::StorageAtomicSMin64:
    case IR::Opcode::StorageAtomicUMin64:
    case IR::Opcode::StorageAtomicSMax64:
    case IR::Opcode::StorageAtomicUMax64:
    case IR::Opcode::StorageAtomicAnd64:
    case IR::Opcode::StorageAtomicOr64:
    case IR::Opcode::StorageAtomicXor64:
    case IR::Opcode::StorageAtomicExchange64:
        info.uses_int64 = true;
        break;
    default:
        break;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::WriteGlobalU8:
    case IR::Opcode::WriteGlobalS8:
    case IR::Opcode::WriteGlobalU16:
    case IR::Opcode::WriteGlobalS16:
    case IR::Opcode::WriteGlobal32:
    case IR::Opcode::WriteGlobal64:
    case IR::Opcode::WriteGlobal128:
    case IR::Opcode::GlobalAtomicIAdd32:
    case IR::Opcode::GlobalAtomicSMin32:
    case IR::Opcode::GlobalAtomicUMin32:
    case IR::Opcode::GlobalAtomicSMax32:
    case IR::Opcode::GlobalAtomicUMax32:
    case IR::Opcode::GlobalAtomicInc32:
    case IR::Opcode::GlobalAtomicDec32:
    case IR::Opcode::GlobalAtomicAnd32:
    case IR::Opcode::GlobalAtomicOr32:
    case IR::Opcode::GlobalAtomicXor32:
    case IR::Opcode::GlobalAtomicExchange32:
    case IR::Opcode::GlobalAtomicCompareExchange32:
    case IR::Opcode::GlobalAtomicIAdd64:
    case IR::Opcode::GlobalAtomicSMin64:
    case IR::Opcode::GlobalAtomicUMin64:
    case IR::Opcode::GlobalAtomicSMax64:
    case IR::Opcode::GlobalAtomicUMax64:
    case IR::Opcode::GlobalAtomicAnd64:
    case IR::Opcode::GlobalAtomicOr64:
    case IR::Opcode::GlobalAtomicXor64:
    case IR::Opcode::GlobalAtomicExchange64:
    case IR::Opcode::GlobalAtomicIAdd32x2:
    case IR::Opcode::GlobalAtomicSMin32x2:
    case IR::Opcode::GlobalAtomicUMin32x2:
    case IR::Opcode::GlobalAtomicSMax32x2:
    case IR::Opcode::GlobalAtomicUMax32x2:
    case IR::Opcode::GlobalAtomicAnd32x2:
    case IR::Opcode::GlobalAtomicOr32x2:
    case IR::Opcode::GlobalAtomicXor32x2:
    case IR::Opcode::GlobalAtomicExchange32x2:
    case IR::Opcode::GlobalAtomicAddF32:
    case IR::Opcode::GlobalAtomicAddF16x2:
    case IR::Opcode::GlobalAtomicAddF32x2:
    case IR::Opcode::GlobalAtomicMinF16x2:
    case IR::Opcode::GlobalAtomicMinF32x2:
    case IR::Opcode::GlobalAtomicMaxF16x2:
    case IR::Opcode::GlobalAtomicMaxF32x2:
        info.stores_global_memory = true;
        info.stores_unlowered_global_memory = true;
        [[fallthrough]];
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::LoadGlobal32:
    case IR::Opcode::LoadGlobal64:
    case IR::Opcode::LoadGlobal128:
        info.uses_int64 = true;
        info.uses_global_memory = true;
        info.uses_unlowered_global_memory = true;
        info.used_constant_buffer_types |= IR::Type::U32 | IR::Type::U32x2;
        info.used_storage_buffer_types |= IR::Type::U32 | IR::Type::U32x2 | IR::Type::U32x4;
        break;
    case IR::Opcode::LoadLocal:
    case IR::Opcode::WriteLocal:
        info.uses_local_memory = true;
        break;
    default:
        break;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::DemoteToHelperInvocation:
        info.uses_demote_to_helper_invocation = true;
        break;
    case IR::Opcode::GetAttribute:
    case IR::Opcode::GetAttributeU32:
        info.loads.mask[static_cast<size_t>(inst.Arg(0).Attribute())] = true;
        break;
    case IR::Opcode::SetAttribute:
        info.stores.mask[static_cast<size_t>(inst.Arg(0).Attribute())] = true;
        break;
    case IR::Opcode::GetPatch:
        GetPatch(info, inst.Arg(0).Patch());
        break;
    case IR::Opcode::SetPatch:
        SetPatch(info, inst.Arg(0).Patch());
        break;
    case IR::Opcode::GetAttributeIndexed:
        info.loads_indexed_attributes = true;
        break;
    case IR::Opcode::SetAttributeIndexed:
        info.stores_indexed_attributes = true;
        break;
    case IR::Opcode::SetFragColor: {
        const u32 render_target{inst.Arg(0).U32()};
        info.stores_frag_color[render_target] = true;
        // (amd-fix, Lichii #353) the components too: the guest keeps the others, AMD writes its export registers' garbage
        if (inst.Arg(1).IsImmediate() && inst.Arg(1).U32() < 4) {
            info.frag_color_components[render_target] |= static_cast<u8>(1U << inst.Arg(1).U32());
        } else {
            info.frag_color_components[render_target] = 0xF;
        }
        break;
    }
    case IR::Opcode::SetSampleMask:
        info.stores_sample_mask = true;
        break;
    case IR::Opcode::SetFragDepth:
        info.stores_frag_depth = true;
        break;
    case IR::Opcode::WorkgroupId:
        info.uses_workgroup_id = true;
        break;
    case IR::Opcode::LocalInvocationId:
        info.uses_local_invocation_id = true;
        break;
    case IR::Opcode::InvocationId:
        info.uses_invocation_id = true;
        break;
    case IR::Opcode::InvocationInfo:
        info.uses_invocation_info = true;
        break;
    case IR::Opcode::SampleId:
        info.uses_sample_id = true;
        break;
    case IR::Opcode::IsHelperInvocation:
        info.uses_is_helper_invocation = true;
        break;
    case IR::Opcode::ResolutionDownFactor:
    case IR::Opcode::IsTextureScaled:
    case IR::Opcode::IsImageScaled:
        info.uses_rescaling_uniform = true;
        break;
    case IR::Opcode::LaneId:
        info.uses_subgroup_invocation_id = true;
        break;
    case IR::Opcode::MatrixMulAddF16:
        info.uses_cooperative_matrix = true;
        info.uses_subgroup_invocation_id = true;   // (the software path's lanes)
        info.uses_fp16 = true;
        break;
    case IR::Opcode::ShuffleIndex:
    case IR::Opcode::ShuffleUp:
    case IR::Opcode::ShuffleDown:
    case IR::Opcode::ShuffleButterfly:
        info.uses_subgroup_shuffles = true;
        break;
    case IR::Opcode::SubgroupReduce:
        info.uses_subgroup_reduce = true;
        info.uses_subgroup_shuffles = true;
        break;
    case IR::Opcode::QuadBroadcast:
    case IR::Opcode::QuadSwap:
        info.uses_quad_shuffles = true;
        break;
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4: {
        const IR::Value index{inst.Arg(0)};
        const IR::Value offset{inst.Arg(1)};
        if (index.IsImmediate()) {
            AddConstantBufferDescriptor(info, index.U32(), 1);
            u32 element_size = GetElementSize(info.used_constant_buffer_types, inst.GetOpcode());
            u32& size{info.constant_buffer_used_sizes[index.U32()]};
            if (offset.IsImmediate()) {
                size = Common::AlignUp((std::max)(size, offset.U32() + element_size), 16u);
            } else {
                size = 0x10'000;
            }
        } else {
            AddRegisterIndexedLdc(info);
            GetElementSize(info.used_indirect_cbuf_types, inst.GetOpcode());
        }
        break;
    }
    case IR::Opcode::BindlessImageSampleImplicitLod:
    case IR::Opcode::BindlessImageSampleExplicitLod:
    case IR::Opcode::BindlessImageSampleDrefImplicitLod:
    case IR::Opcode::BindlessImageSampleDrefExplicitLod:
    case IR::Opcode::BindlessImageGather:
    case IR::Opcode::BindlessImageGatherDref:
    case IR::Opcode::BindlessImageFetch:
    case IR::Opcode::BindlessImageQueryDimensions:
    case IR::Opcode::BindlessImageQueryLod:
    case IR::Opcode::BindlessImageGradient:
    case IR::Opcode::BoundImageSampleImplicitLod:
    case IR::Opcode::BoundImageSampleExplicitLod:
    case IR::Opcode::BoundImageSampleDrefImplicitLod:
    case IR::Opcode::BoundImageSampleDrefExplicitLod:
    case IR::Opcode::BoundImageGather:
    case IR::Opcode::BoundImageGatherDref:
    case IR::Opcode::BoundImageFetch:
    case IR::Opcode::BoundImageQueryDimensions:
    case IR::Opcode::BoundImageQueryLod:
    case IR::Opcode::BoundImageGradient:
    case IR::Opcode::ImageGather:
    case IR::Opcode::ImageGatherDref:
    case IR::Opcode::ImageFetch:
    case IR::Opcode::ImageQueryDimensions:
    case IR::Opcode::ImageGradient: {
        const auto flags{inst.Flags<IR::TextureInstInfo>()};
        const TextureType type{flags.type};
        info.uses_sampled_1d |= type == TextureType::Color1D || type == TextureType::ColorArray1D;
        info.uses_sparse_residency |=
            inst.GetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp) != nullptr;
        // (Wave 79 MAIN-V4-5B) a Fragment gradient sample is a candidate for the runtime single-mip exact
        // ExplicitLod(0.0) lowering too: on a one-level view with min == mag filter and no anisotropy the
        // gradients only pick the (clamped) level and the filter, both fixed (vk_shader.cpp
        // handle_is_single_mip_exact). The descriptor filter below (valid_implicit_mask) still applies.
        if (inst.GetOpcode() == IR::Opcode::ImageGradient && Shader::W79GradSingleMipEnabled() &&
            stage == Stage::Fragment && !flags.has_lod_clamp && flags.descriptor_index < 64U) {
            info.implicit_lod_tex_mask |= (u64{1} << flags.descriptor_index);
        }
        break;
    }
    case IR::Opcode::ImageSampleImplicitLod:
    case IR::Opcode::ImageSampleExplicitLod:
    case IR::Opcode::ImageSampleDrefImplicitLod:
    case IR::Opcode::ImageSampleDrefExplicitLod:
    case IR::Opcode::ImageQueryLod: {
        const auto flags{inst.Flags<IR::TextureInstInfo>()};
        const TextureType type{flags.type};
        info.uses_sampled_1d |= type == TextureType::Color1D || type == TextureType::ColorArray1D;
        info.uses_shadow_lod |= flags.is_depth != 0;
        info.uses_sparse_residency |=
            inst.GetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp) != nullptr;
        if ((inst.GetOpcode() == IR::Opcode::ImageSampleImplicitLod ||
             inst.GetOpcode() == IR::Opcode::ImageSampleDrefImplicitLod) &&
            stage == Stage::Fragment && !flags.has_bias && !flags.has_lod_clamp &&
            flags.descriptor_index < 64U) {
            info.implicit_lod_tex_mask |= (u64{1} << flags.descriptor_index);
        }
        break;
    }
    case IR::Opcode::ImageRead: {
        const auto flags{inst.Flags<IR::TextureInstInfo>()};
        info.uses_typeless_image_reads |= flags.image_format == ImageFormat::Typeless;
        info.uses_image_1d |=
            flags.type == TextureType::Color1D || flags.type == TextureType::ColorArray1D;
        info.uses_sparse_residency |=
            inst.GetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp) != nullptr;
        break;
    }
    case IR::Opcode::ImageWrite: {
        const auto flags{inst.Flags<IR::TextureInstInfo>()};
        info.uses_typeless_image_writes |= flags.image_format == ImageFormat::Typeless;
        info.uses_image_buffers |= flags.type == TextureType::Buffer;
        info.uses_image_1d |=
            flags.type == TextureType::Color1D || flags.type == TextureType::ColorArray1D;
        break;
    }
    case IR::Opcode::SubgroupEqMask:
    case IR::Opcode::SubgroupLtMask:
    case IR::Opcode::SubgroupLeMask:
    case IR::Opcode::SubgroupGtMask:
    case IR::Opcode::SubgroupGeMask:
        info.uses_subgroup_mask = true;
        break;
    case IR::Opcode::VoteAll:
    case IR::Opcode::VoteAny:
    case IR::Opcode::VoteEqual:
    case IR::Opcode::SubgroupBallot:
        info.uses_subgroup_vote = true;
        break;
    case IR::Opcode::FSwizzleAdd:
        info.uses_fswzadd = true;
        break;
    case IR::Opcode::DPdxFine:
    case IR::Opcode::DPdyFine:
    case IR::Opcode::DPdxCoarse:
    case IR::Opcode::DPdyCoarse:
        info.uses_derivatives = true;
        break;
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadStorageS8:
    case IR::Opcode::WriteStorageU8:
    case IR::Opcode::WriteStorageS8:
        info.used_storage_buffer_types |= IR::Type::U8;
        break;
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadStorageS16:
    case IR::Opcode::WriteStorageU16:
    case IR::Opcode::WriteStorageS16:
        info.used_storage_buffer_types |= IR::Type::U16;
        break;
    case IR::Opcode::LoadStorage32:
    case IR::Opcode::WriteStorage32:
    case IR::Opcode::StorageAtomicIAdd32:
    case IR::Opcode::StorageAtomicUMin32:
    case IR::Opcode::StorageAtomicUMax32:
    case IR::Opcode::StorageAtomicAnd32:
    case IR::Opcode::StorageAtomicOr32:
    case IR::Opcode::StorageAtomicXor32:
    case IR::Opcode::StorageAtomicExchange32:
    case IR::Opcode::StorageAtomicCompareExchange32:
        info.used_storage_buffer_types |= IR::Type::U32;
        break;
    case IR::Opcode::LoadStorage64:
    case IR::Opcode::WriteStorage64:
    case IR::Opcode::StorageAtomicIAdd32x2:
    case IR::Opcode::StorageAtomicSMin32x2:
    case IR::Opcode::StorageAtomicUMin32x2:
    case IR::Opcode::StorageAtomicSMax32x2:
    case IR::Opcode::StorageAtomicUMax32x2:
    case IR::Opcode::StorageAtomicAnd32x2:
    case IR::Opcode::StorageAtomicOr32x2:
    case IR::Opcode::StorageAtomicXor32x2:
    case IR::Opcode::StorageAtomicExchange32x2:
        info.used_storage_buffer_types |= IR::Type::U32x2;
        break;
    case IR::Opcode::LoadStorage128:
    case IR::Opcode::WriteStorage128:
        info.used_storage_buffer_types |= IR::Type::U32x4;
        break;
    case IR::Opcode::SharedAtomicSMin32:
        info.uses_atomic_s32_min = true;
        break;
    case IR::Opcode::SharedAtomicSMax32:
        info.uses_atomic_s32_max = true;
        break;
    case IR::Opcode::SharedAtomicInc32:
        info.uses_shared_increment = true;
        break;
    case IR::Opcode::SharedAtomicDec32:
        info.uses_shared_decrement = true;
        break;
    case IR::Opcode::SharedAtomicExchange64:
        info.uses_int64_bit_atomics = true;
        break;
    case IR::Opcode::GlobalAtomicInc32:
    case IR::Opcode::StorageAtomicInc32:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_global_increment = true;
        break;
    case IR::Opcode::GlobalAtomicDec32:
    case IR::Opcode::StorageAtomicDec32:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_global_decrement = true;
        break;
    case IR::Opcode::GlobalAtomicAddF32:
    case IR::Opcode::StorageAtomicAddF32:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_f32_add = true;
        break;
    case IR::Opcode::GlobalAtomicAddF16x2:
    case IR::Opcode::StorageAtomicAddF16x2:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_f16x2_add = true;
        break;
    case IR::Opcode::GlobalAtomicAddF32x2:
    case IR::Opcode::StorageAtomicAddF32x2:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_f32x2_add = true;
        break;
    case IR::Opcode::GlobalAtomicMinF16x2:
    case IR::Opcode::StorageAtomicMinF16x2:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_f16x2_min = true;
        break;
    case IR::Opcode::GlobalAtomicMinF32x2:
    case IR::Opcode::StorageAtomicMinF32x2:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_f32x2_min = true;
        break;
    case IR::Opcode::GlobalAtomicMaxF16x2:
    case IR::Opcode::StorageAtomicMaxF16x2:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_f16x2_max = true;
        break;
    case IR::Opcode::GlobalAtomicMaxF32x2:
    case IR::Opcode::StorageAtomicMaxF32x2:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_f32x2_max = true;
        break;
    case IR::Opcode::StorageAtomicSMin32:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_s32_min = true;
        break;
    case IR::Opcode::StorageAtomicSMax32:
        info.used_storage_buffer_types |= IR::Type::U32;
        info.uses_atomic_s32_max = true;
        break;
    case IR::Opcode::GlobalAtomicIAdd64:
    case IR::Opcode::GlobalAtomicSMin64:
    case IR::Opcode::GlobalAtomicUMin64:
    case IR::Opcode::GlobalAtomicSMax64:
    case IR::Opcode::GlobalAtomicUMax64:
    case IR::Opcode::GlobalAtomicAnd64:
    case IR::Opcode::GlobalAtomicOr64:
    case IR::Opcode::GlobalAtomicXor64:
    case IR::Opcode::GlobalAtomicExchange64:
    case IR::Opcode::StorageAtomicIAdd64:
    case IR::Opcode::StorageAtomicSMin64:
    case IR::Opcode::StorageAtomicUMin64:
    case IR::Opcode::StorageAtomicSMax64:
    case IR::Opcode::StorageAtomicUMax64:
    case IR::Opcode::StorageAtomicAnd64:
    case IR::Opcode::StorageAtomicOr64:
    case IR::Opcode::StorageAtomicXor64:
        info.used_storage_buffer_types |= IR::Type::U64 | IR::Type::U32x2;
        info.uses_int64_bit_atomics = true;
        break;
    case IR::Opcode::BindlessImageAtomicIAdd32:
    case IR::Opcode::BindlessImageAtomicSMin32:
    case IR::Opcode::BindlessImageAtomicUMin32:
    case IR::Opcode::BindlessImageAtomicSMax32:
    case IR::Opcode::BindlessImageAtomicUMax32:
    case IR::Opcode::BindlessImageAtomicInc32:
    case IR::Opcode::BindlessImageAtomicDec32:
    case IR::Opcode::BindlessImageAtomicAnd32:
    case IR::Opcode::BindlessImageAtomicOr32:
    case IR::Opcode::BindlessImageAtomicXor32:
    case IR::Opcode::BindlessImageAtomicExchange32:
    case IR::Opcode::BoundImageAtomicIAdd32:
    case IR::Opcode::BoundImageAtomicSMin32:
    case IR::Opcode::BoundImageAtomicUMin32:
    case IR::Opcode::BoundImageAtomicSMax32:
    case IR::Opcode::BoundImageAtomicUMax32:
    case IR::Opcode::BoundImageAtomicInc32:
    case IR::Opcode::BoundImageAtomicDec32:
    case IR::Opcode::BoundImageAtomicAnd32:
    case IR::Opcode::BoundImageAtomicOr32:
    case IR::Opcode::BoundImageAtomicXor32:
    case IR::Opcode::BoundImageAtomicExchange32:
    case IR::Opcode::ImageAtomicIAdd32:
    case IR::Opcode::ImageAtomicSMin32:
    case IR::Opcode::ImageAtomicUMin32:
    case IR::Opcode::ImageAtomicSMax32:
    case IR::Opcode::ImageAtomicUMax32:
    case IR::Opcode::ImageAtomicInc32:
    case IR::Opcode::ImageAtomicDec32:
    case IR::Opcode::ImageAtomicAnd32:
    case IR::Opcode::ImageAtomicOr32:
    case IR::Opcode::ImageAtomicXor32:
    case IR::Opcode::ImageAtomicExchange32: {
        const auto flags{inst.Flags<IR::TextureInstInfo>()};
        info.uses_atomic_image_u32 = true;
        info.uses_image_1d |=
            flags.type == TextureType::Color1D || flags.type == TextureType::ColorArray1D;
        break;
    }
    default:
        break;
    }
}

void VisitFpModifiers(Info& info, IR::Inst& inst) {
    switch (inst.GetOpcode()) {
    case IR::Opcode::FPAdd16:
    case IR::Opcode::FPFma16:
    case IR::Opcode::FPMax16:
    case IR::Opcode::FPMin16:
    case IR::Opcode::FPMul16:
    case IR::Opcode::FPRoundEven16:
    case IR::Opcode::FPFloor16:
    case IR::Opcode::FPCeil16:
    case IR::Opcode::FPTrunc16: {
        const auto control{inst.Flags<IR::FpControl>()};
        switch (control.fmz_mode) {
        case IR::FmzMode::DontCare:
            break;
        case IR::FmzMode::FTZ:
        case IR::FmzMode::FMZ:
            info.uses_fp16_denorms_flush = true;
            break;
        case IR::FmzMode::None:
            info.uses_fp16_denorms_preserve = true;
            break;
        }
        break;
    }
    case IR::Opcode::FPAdd32:
    case IR::Opcode::FPFma32:
    case IR::Opcode::FPMul32:
    case IR::Opcode::FPRoundEven32:
    case IR::Opcode::FPFloor32:
    case IR::Opcode::FPCeil32:
    case IR::Opcode::FPTrunc32:
    case IR::Opcode::FPOrdEqual32:
    case IR::Opcode::FPUnordEqual32:
    case IR::Opcode::FPOrdNotEqual32:
    case IR::Opcode::FPUnordNotEqual32:
    case IR::Opcode::FPOrdLessThan32:
    case IR::Opcode::FPUnordLessThan32:
    case IR::Opcode::FPOrdGreaterThan32:
    case IR::Opcode::FPUnordGreaterThan32:
    case IR::Opcode::FPOrdLessThanEqual32:
    case IR::Opcode::FPUnordLessThanEqual32:
    case IR::Opcode::FPOrdGreaterThanEqual32:
    case IR::Opcode::FPUnordGreaterThanEqual32:
    case IR::Opcode::ConvertF16F32:
    case IR::Opcode::ConvertF64F32: {
        const auto control{inst.Flags<IR::FpControl>()};
        switch (control.fmz_mode) {
        case IR::FmzMode::DontCare:
            break;
        case IR::FmzMode::FTZ:
        case IR::FmzMode::FMZ:
            info.uses_fp32_denorms_flush = true;
            break;
        case IR::FmzMode::None:
            info.uses_fp32_denorms_preserve = true;
            break;
        }
        break;
    }
    default:
        break;
    }
}

void VisitCbufs(Info& info, IR::Inst& inst) {
    switch (inst.GetOpcode()) {
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4: {
        CheckCBufNVN(info, inst);
        break;
    }
    default:
        break;
    }
}

void Visit(Info& info, IR::Inst& inst, Stage stage) {
    VisitUsages(info, inst, stage);
    VisitFpModifiers(info, inst);
    VisitCbufs(info, inst);
}

void GatherInfoFromHeader(Environment& env, Info& info) {
    Stage stage{env.ShaderStage()};
    if (stage == Stage::Compute) {
        return;
    }
    const auto& header{env.SPH()};
    if (stage == Stage::Fragment) {
        if (!info.loads_indexed_attributes) {
            return;
        }
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            const size_t offset{static_cast<size_t>(IR::Attribute::Generic0X) + index * 4};
            const auto vector{header.ps.imap_generic_vector[index]};
            info.loads.mask[offset + 0] = vector.x != PixelImap::Unused;
            info.loads.mask[offset + 1] = vector.y != PixelImap::Unused;
            info.loads.mask[offset + 2] = vector.z != PixelImap::Unused;
            info.loads.mask[offset + 3] = vector.w != PixelImap::Unused;
        }
        return;
    }
    if (info.loads_indexed_attributes) {
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            const IR::Attribute attribute{IR::Attribute::Generic0X + index * 4};
            const auto mask = header.vtg.InputGeneric(index);
            for (size_t i = 0; i < 4; ++i) {
                info.loads.Set(attribute + i, mask[i]);
            }
        }
        for (size_t index = 0; index < 8; ++index) {
            const u16 mask{header.vtg.clip_distances};
            info.loads.Set(IR::Attribute::ClipDistance0 + index, ((mask >> index) & 1) != 0);
        }
        info.loads.Set(IR::Attribute::PrimitiveId, header.vtg.imap_systemb.primitive_array_id != 0);
        info.loads.Set(IR::Attribute::Layer, header.vtg.imap_systemb.rt_array_index != 0);
        info.loads.Set(IR::Attribute::ViewportIndex, header.vtg.imap_systemb.viewport_index != 0);
        info.loads.Set(IR::Attribute::PointSize, header.vtg.imap_systemb.point_size != 0);
        info.loads.Set(IR::Attribute::PositionX, header.vtg.imap_systemb.position_x != 0);
        info.loads.Set(IR::Attribute::PositionY, header.vtg.imap_systemb.position_y != 0);
        info.loads.Set(IR::Attribute::PositionZ, header.vtg.imap_systemb.position_z != 0);
        info.loads.Set(IR::Attribute::PositionW, header.vtg.imap_systemb.position_w != 0);
        info.loads.Set(IR::Attribute::PointSpriteS, header.vtg.point_sprite_s != 0);
        info.loads.Set(IR::Attribute::PointSpriteT, header.vtg.point_sprite_t != 0);
        info.loads.Set(IR::Attribute::FogCoordinate, header.vtg.fog_coordinate != 0);
        info.loads.Set(IR::Attribute::TessellationEvaluationPointU,
                       header.vtg.tessellation_eval_point_u != 0);
        info.loads.Set(IR::Attribute::TessellationEvaluationPointV,
                       header.vtg.tessellation_eval_point_v != 0);
        info.loads.Set(IR::Attribute::InstanceId, header.vtg.instance_id != 0);
        info.loads.Set(IR::Attribute::VertexId, header.vtg.vertex_id != 0);
        // TODO: Legacy varyings
    }
    if (info.stores_indexed_attributes) {
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            const IR::Attribute attribute{IR::Attribute::Generic0X + index * 4};
            const auto mask{header.vtg.OutputGeneric(index)};
            for (size_t i = 0; i < 4; ++i) {
                info.stores.Set(attribute + i, mask[i]);
            }
        }
        for (size_t index = 0; index < 8; ++index) {
            const u16 mask{header.vtg.omap_systemc.clip_distances};
            const bool used{((mask >> index) & 1) != 0};
            info.stores.Set(IR::Attribute::ClipDistance0 + index, used);
            if (used) {
                info.used_clip_distances = static_cast<u32>(index) + 1;
            }
        }
        info.stores.Set(IR::Attribute::PrimitiveId,
                        header.vtg.omap_systemb.primitive_array_id != 0);
        info.stores.Set(IR::Attribute::Layer, header.vtg.omap_systemb.rt_array_index != 0);
        info.stores.Set(IR::Attribute::ViewportIndex, header.vtg.omap_systemb.viewport_index != 0);
        info.stores.Set(IR::Attribute::PointSize, header.vtg.omap_systemb.point_size != 0);
        info.stores.Set(IR::Attribute::PositionX, header.vtg.omap_systemb.position_x != 0);
        info.stores.Set(IR::Attribute::PositionY, header.vtg.omap_systemb.position_y != 0);
        info.stores.Set(IR::Attribute::PositionZ, header.vtg.omap_systemb.position_z != 0);
        info.stores.Set(IR::Attribute::PositionW, header.vtg.omap_systemb.position_w != 0);
        info.stores.Set(IR::Attribute::PointSpriteS, header.vtg.omap_systemc.point_sprite_s != 0);
        info.stores.Set(IR::Attribute::PointSpriteT, header.vtg.omap_systemc.point_sprite_t != 0);
        info.stores.Set(IR::Attribute::FogCoordinate, header.vtg.omap_systemc.fog_coordinate != 0);
        info.stores.Set(IR::Attribute::TessellationEvaluationPointU,
                        header.vtg.omap_systemc.tessellation_eval_point_u != 0);
        info.stores.Set(IR::Attribute::TessellationEvaluationPointV,
                        header.vtg.omap_systemc.tessellation_eval_point_v != 0);
        info.stores.Set(IR::Attribute::InstanceId, header.vtg.omap_systemc.instance_id != 0);
        info.stores.Set(IR::Attribute::VertexId, header.vtg.omap_systemc.vertex_id != 0);
        // TODO: Legacy varyings
    }
}

// ---- Wave 79 (RX_VK_W79_EXACT_MEMO, translator_stamp bit 61): the exact constant-bank read footprint ----
// The 32-bit words of every constant bank the program can read: each GetCbuf* with an immediate bank and offset, plus the
// handle words of its texture and image descriptors (the back end reads those at draw time to pick what is bound). Exact
// only when nothing else reaches memory the program depends on through a constant word: no indexed (register) bank
// read, no global memory, no storage buffers (their address and size are c0 words, their contents memory), no handle
// programs (handles read from storage), no descriptor arrays (an index only the invocation knows), no rescaling or
// render-area uniforms. The spans are a superset when gaps had to be merged to fit kMaxSpans: never fewer words.
void CollectReadCbufSpans(const IR::Program& program, Info& info) {
    info.read_cbuf_spans = {};
    info.num_read_cbuf_spans = 0;
    info.cbuf_read_footprint_exact = false;
    info.ro_ssbo_static_end64.fill(0U);
    info.whole_cbuf_mask = 0U;
    const bool w95_exact{Shader::W95CubemapMemoExactEnabled()};
    const bool memo_ro_ext{Shader::W82MemoCubemapRoEnabled() ||
                           Shader::W84CubemapMemoTransientEnabled() ||
                           Shader::W89CubemapMemoWakeEnabled() ||
                           w95_exact};
    const bool uses_gm = (Shader::W89CubemapMemoWakeEnabled() || w95_exact)
                             ? (info.uses_unlowered_global_memory || info.num_global_tables > 0)
                             : info.uses_global_memory;
    const bool stores_gm = (Shader::W89CubemapMemoWakeEnabled() || w95_exact)
                               ? (info.stores_unlowered_global_memory || info.num_global_tables > 0)
                               : info.stores_global_memory;
    if (memo_ro_ext && !info.storage_buffers_descriptors.empty() && !uses_gm && !stores_gm) {
        std::array<u32, 16> max_end{};
        std::array<bool, 16> unbounded{};
        for (const IR::Block* const block : program.post_order_blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                u32 load_bytes{0U};
                switch (inst.GetOpcode()) {
                case IR::Opcode::LoadStorageS8:
                case IR::Opcode::LoadStorageU8:
                    load_bytes = 1U;
                    break;
                case IR::Opcode::LoadStorageS16:
                case IR::Opcode::LoadStorageU16:
                    load_bytes = 2U;
                    break;
                case IR::Opcode::LoadStorage32:
                    load_bytes = 4U;
                    break;
                case IR::Opcode::LoadStorage64:
                    load_bytes = 8U;
                    break;
                case IR::Opcode::LoadStorage128:
                    load_bytes = 16U;
                    break;
                default:
                    continue;
                }
                const IR::Value bval{inst.Arg(0)};
                const IR::Value oval{inst.Arg(1)};
                if (!bval.IsImmediate()) {
                    unbounded.fill(true);
                    break;
                }
                const u32 idx{bval.U32()};
                if (idx >= 16U || idx >= info.storage_buffers_descriptors.size()) {
                    continue;
                }
                const auto& d{info.storage_buffers_descriptors[idx]};
                if (d.is_written || d.count > 1U || IsSimTurfStorage(d) || IsDynRoUboWin(d)) {
                    continue;
                }
                if (!oval.IsImmediate() || oval.U32() >= 65536U || oval.U32() + load_bytes > 65536U) {
                    unbounded[idx] = true;
                    continue;
                }
                max_end[idx] = (std::max)(max_end[idx], oval.U32() + load_bytes);
            }
        }
        const size_t n{std::min<size_t>(info.storage_buffers_descriptors.size(), 16U)};
        for (size_t idx = 0; idx < n; ++idx) {
            const auto& d{info.storage_buffers_descriptors[idx]};
            if (!d.is_written && d.count == 1U && !IsSimTurfStorage(d) && !IsDynRoUboWin(d)) {
                if (!unbounded[idx] && max_end[idx] > 0U) {
                    info.ro_ssbo_static_end64[idx] = static_cast<u16>((max_end[idx] + 63U) >> 6);
                } else if (w95_exact) {
                    info.ro_ssbo_static_end64[idx] = 0xFFFFU;
                }
            }
        }
    }
    struct Range {
        u32 bank, lo, hi; // bytes [lo, hi), 4-byte aligned
    };
    std::vector<Range> ranges;
    bool all_ssbos_ok{info.storage_buffers_descriptors.empty()};
    if (!all_ssbos_ok && memo_ro_ext && info.storage_buffers_descriptors.size() <= 16U) {
        all_ssbos_ok = true;
        for (size_t idx = 0; idx < info.storage_buffers_descriptors.size(); ++idx) {
            const auto& d{info.storage_buffers_descriptors[idx]};
            if (d.is_written || d.count != 1U || IsSimTurfStorage(d) ||
                (!IsDynRoUboWin(d) && info.ro_ssbo_static_end64[idx] == 0U)) {
                all_ssbos_ok = false;
                break;
            }
        }
    }
    const bool w98_cm_fix{Shader::W98CubemapF122FixEnabled()};
    bool exact{(!info.uses_cbuf_indirect || w95_exact) && !uses_gm && !stores_gm &&
               all_ssbos_ok && (memo_ro_ext || info.handle_programs.empty()) &&
               (!info.uses_rescaling_uniform || (w95_exact && w98_cm_fix)) &&
               info.num_global_tables == 0 &&
               program.stage != Stage::Task && program.stage != Stage::Mesh};
    const auto add{[&](u32 bank, u32 offset, u32 size) {
        if (bank > 18U || size == 0U || offset >= 0x10000U || offset + size > 0x10000U) {
            exact = false;
            return;
        }
        ranges.push_back({bank, offset & ~3U, Common::AlignUp(offset + size, 4U)});
    }};
    for (const auto& d : info.storage_buffers_descriptors) {
        if (!exact) break;
        add(d.cbuf_index, SsboOrigOffset(d), 12U);
    }
    for (const IR::Block* const block : program.post_order_blocks) {
        if (!exact) {
            break;
        }
        for (const IR::Inst& inst : block->Instructions()) {
            switch (inst.GetOpcode()) {
            case IR::Opcode::GetCbufU8:
            case IR::Opcode::GetCbufS8:
            case IR::Opcode::GetCbufU16:
            case IR::Opcode::GetCbufS16:
            case IR::Opcode::GetCbufU32:
            case IR::Opcode::GetCbufF32:
            case IR::Opcode::GetCbufU32x2:
            case IR::Opcode::GetCbufU32x4: {
                const IR::Value index{inst.Arg(0)};
                const IR::Value offset{inst.Arg(1)};
                if (!index.IsImmediate()) {
                    exact = false;
                    break;
                }
                const u32 bank{index.U32()};
                if (!offset.IsImmediate()) {
                    if (w95_exact && memo_ro_ext && w98_cm_fix && bank == 1U) {
                        break;
                    }
                    if (w95_exact && memo_ro_ext && bank >= 3U && bank <= 18U) {
                        info.whole_cbuf_mask |= (1U << bank);
                        break;
                    }
                    exact = false;
                    break;
                }
                if (w95_exact && bank <= 18U && (info.whole_cbuf_mask & (1U << bank)) != 0U) {
                    break;
                }
                IR::Type unused{};
                add(bank, offset.U32(), GetElementSize(unused, inst.GetOpcode()));
                break;
            }
            default:
                break;
            }
            if (!exact) {
                break;
            }
        }
    }
    const auto add_handle{[&](u32 count, u32 handle_program, u32 bank, u32 offset) {
        if (count != 1U || handle_program != ~0U) {
            exact = false;
            return;
        }
        add(bank, offset, 4U);
    }};
    for (const auto& d : info.texture_descriptors) {
        if (memo_ro_ext && d.handle_program != ~0U) {
            continue; // hashed at runtime via stage_handles() in w79_memo_hash_stage_textures
        }
        add_handle(d.count, d.handle_program, d.cbuf_index, d.cbuf_offset);
        if (d.has_secondary) {
            add(d.secondary_cbuf_index, d.secondary_cbuf_offset, 4U);
        }
    }
    for (const auto& d : info.texture_buffer_descriptors) {
        add_handle(d.count, d.handle_program, d.cbuf_index, d.cbuf_offset);
        if (d.has_secondary) {
            add(d.secondary_cbuf_index, d.secondary_cbuf_offset, 4U);
        }
    }
    for (const auto& d : info.image_descriptors) {
        add_handle(d.count, d.handle_program, d.cbuf_index, d.cbuf_offset);
    }
    for (const auto& d : info.image_buffer_descriptors) {
        add_handle(d.count, d.handle_program, d.cbuf_index, d.cbuf_offset);
    }
    if (!exact) {
        info.whole_cbuf_mask = 0U;
        return;
    }
    if (w95_exact && info.whole_cbuf_mask != 0U) {
        std::erase_if(ranges, [&](const Range& r) {
            return r.bank <= 18U && (info.whole_cbuf_mask & (1U << r.bank)) != 0U;
        });
    }
    std::sort(ranges.begin(), ranges.end(), [](const Range& a, const Range& b) {
        return a.bank != b.bank ? a.bank < b.bank : a.lo < b.lo;
    });
    constexpr size_t kMaxSpans{std::tuple_size_v<decltype(info.read_cbuf_spans)>};
    constexpr u32 kMaxSpanBytes{255U * 4U};
    // Merge ranges of a bank closer than `gap` bytes (0: overlapping or touching) while a span stays within 255 words;
    // widen the gap until they fit. Every merge only adds words: the footprint stays a superset of the reads.
    std::vector<Range> merged;
    for (const u32 gap : {0U, 16U, 64U, 256U, 1024U}) {
        merged.clear();
        for (const Range& r : ranges) {
            if (!merged.empty() && merged.back().bank == r.bank && r.lo <= merged.back().hi + gap &&
                (std::max)(merged.back().hi, r.hi) - merged.back().lo <= kMaxSpanBytes) {
                merged.back().hi = (std::max)(merged.back().hi, r.hi);
                continue;
            }
            if (r.hi - r.lo > kMaxSpanBytes) {
                if (w95_exact && memo_ro_ext && r.bank >= 3U && r.bank <= 18U) {
                    info.whole_cbuf_mask |= (1U << r.bank);
                    continue;
                }
                info.whole_cbuf_mask = 0U;
                return; // (a single read wider than a span: never, U32x4 is 16 bytes)
            }
            merged.push_back(r);
        }
        if (w95_exact && info.whole_cbuf_mask != 0U) {
            std::erase_if(merged, [&](const Range& r) {
                return r.bank <= 18U && (info.whole_cbuf_mask & (1U << r.bank)) != 0U;
            });
        }
        if (merged.size() <= kMaxSpans) {
            break;
        }
    }
    if (merged.size() > kMaxSpans && w95_exact && memo_ro_ext) {
        while (merged.size() > kMaxSpans) {
            std::array<u32, 19> counts{};
            u32 best_bank = 0U, best_cnt = 0U;
            for (const Range& r : merged) {
                if (r.bank >= 3U && r.bank <= 18U) {
                    const u32 c = ++counts[r.bank];
                    if (c > best_cnt) {
                        best_cnt = c;
                        best_bank = r.bank;
                    }
                }
            }
            if (best_cnt == 0U) break;
            info.whole_cbuf_mask |= (1U << best_bank);
            std::erase_if(merged, [&](const Range& r) { return r.bank == best_bank; });
        }
    }
    if (merged.size() > kMaxSpans) {
        info.whole_cbuf_mask = 0U;
        return;
    }
    for (size_t i = 0; i < merged.size(); ++i) {
        auto& span{info.read_cbuf_spans[i]};
        span.bank = static_cast<u8>(merged[i].bank);
        span.byte_off = static_cast<u16>(merged[i].lo);
        span.word_count = static_cast<u8>((merged[i].hi - merged[i].lo) / 4U);
    }
    info.num_read_cbuf_spans = static_cast<u8>(merged.size());
    info.cbuf_read_footprint_exact = true;
}

// ---- Wave 79 (RX_VK_W79_EXACT_MEMO metadata, consumed by RX_VK_W79_SPD_PYRAMID): a pure one-tap blit fragment program --
// out.rgb[a] = texture(tex0, varying.xy) and nothing else: one block, no constant bank reads, no memory, no other
// outputs, one plain 2D colour texture sampled once (implicit LOD, or explicit LOD of immediate 0) with no bias, LOD
// clamp, offset, depth compare or sparse residency, at coordinates that are one generic attribute's x and y (as
// interpolated: Maxwell's perspective IPA x * w * rcp(w) form allowed), its result's components written unchanged to the
// same components of colour target 0 (at least r, g, b).
bool IsPure1TapAttrCoord(const IR::Value& value, IR::Attribute& attr_out) {
    const auto is_pos_w{[](const IR::Value& v) {
        const IR::Inst* const i{v.IsImmediate() ? nullptr : v.InstRecursive()};
        return i && i->GetOpcode() == IR::Opcode::GetAttribute && i->Arg(0).IsImmediate() &&
               i->Arg(0).Attribute() == IR::Attribute::PositionW;
    }};
    const auto is_generic{[&](const IR::Value& v) {
        const IR::Inst* const i{v.IsImmediate() ? nullptr : v.InstRecursive()};
        if (!i || i->GetOpcode() != IR::Opcode::GetAttribute || !i->Arg(0).IsImmediate()) {
            return false;
        }
        const IR::Attribute a{i->Arg(0).Attribute()};
        if (!IR::IsGeneric(a)) {
            return false;
        }
        attr_out = a;
        return true;
    }};
    if (value.IsImmediate()) {
        return false;
    }
    if (is_generic(value)) {
        return true;
    }
    // FPMul(FPMul(attr, PositionW), FPRecip(PositionW)) in either operand order, without modifiers
    const IR::Inst* const outer{value.InstRecursive()};
    if (outer->GetOpcode() != IR::Opcode::FPMul32 || outer->HasAssociatedPseudoOperation()) {
        return false;
    }
    for (int k = 0; k < 2; ++k) {
        const IR::Value inner_v{outer->Arg(k)};
        const IR::Value rcp_v{outer->Arg(1 - k)};
        if (inner_v.IsImmediate() || rcp_v.IsImmediate()) {
            continue;
        }
        const IR::Inst* const rcp{rcp_v.InstRecursive()};
        const IR::Inst* const inner{inner_v.InstRecursive()};
        if (rcp->GetOpcode() != IR::Opcode::FPRecip32 || !is_pos_w(rcp->Arg(0)) ||
            inner->GetOpcode() != IR::Opcode::FPMul32) {
            continue;
        }
        if ((is_generic(inner->Arg(0)) && is_pos_w(inner->Arg(1))) ||
            (is_generic(inner->Arg(1)) && is_pos_w(inner->Arg(0)))) {
            return true;
        }
    }
    return false;
}

void ClassifyPure1TapBlit(const IR::Program& program, Info& info) {
    info.is_pure_1tap_blit = false;
    info.pure_1tap_blit_uv_attr = 0xFF;
    const bool w90_fuse{Shader::W90FullscreenFuseEnabled()};
    if (program.stage != Stage::Fragment || program.blocks.size() != 1 ||
        (!w90_fuse && (info.constant_buffer_mask & ~(1u << 2)) != 0) ||
        info.uses_global_memory || info.stores_global_memory || !info.storage_buffers_descriptors.empty() ||
        !info.image_descriptors.empty() || !info.image_buffer_descriptors.empty() ||
        !info.texture_buffer_descriptors.empty() || info.texture_descriptors.size() != 1 ||
        !info.handle_programs.empty() || info.uses_sparse_residency) {
        return;
    }
    const TextureDescriptor& td{info.texture_descriptors[0]};
    if (td.type != TextureType::Color2D || td.count != 1 || td.is_depth || td.is_multisample || td.is_integer) {
        return;
    }
    const IR::Inst* sample{};
    std::array<const IR::Inst*, 4> color_writes{};
    for (const IR::Inst& inst : program.blocks.front()->Instructions()) {
        switch (inst.GetOpcode()) {
        case IR::Opcode::Identity:
        case IR::Opcode::Void:
        case IR::Opcode::Reference:
        case IR::Opcode::Prologue:
        case IR::Opcode::Epilogue:
        case IR::Opcode::GetAttribute:
        case IR::Opcode::FPMul32:
        case IR::Opcode::FPRecip32:
        case IR::Opcode::CompositeConstructF32x2:
        case IR::Opcode::CompositeExtractF32x4:
            break; // (pure: their use is checked through the sample's and the writes' operands below)
        case IR::Opcode::ImageSampleImplicitLod:
        case IR::Opcode::ImageSampleExplicitLod: {
            if (sample) {
                return;
            }
            const auto flags{inst.Flags<IR::TextureInstInfo>()};
            if (flags.descriptor_index != 0 || flags.has_bias || flags.has_lod_clamp || flags.is_depth ||
                flags.is_integer || inst.HasAssociatedPseudoOperation() || !inst.Arg(3).IsEmpty()) {
                return;
            }
            if (inst.GetOpcode() == IR::Opcode::ImageSampleExplicitLod) {
                const IR::Value lod{inst.Arg(2)};
                if (!lod.IsImmediate() || lod.Type() != IR::Type::F32 || lod.F32() != 0.0f) {
                    return;
                }
            } else if (!inst.Arg(2).IsEmpty()) {
                return;
            }
            sample = &inst;
            break;
        }
        case IR::Opcode::SetFragColor: {
            if (!inst.Arg(0).IsImmediate() || !inst.Arg(1).IsImmediate() || inst.Arg(0).U32() != 0U ||
                inst.Arg(1).U32() >= 4U || color_writes[inst.Arg(1).U32()]) {
                return;
            }
            color_writes[inst.Arg(1).U32()] = &inst;
            break;
        }
        default:
            return; // (anything else: a branch, a store, a discard, other outputs, arithmetic on the colour)
        }
    }
    if (!sample || !color_writes[0] || !color_writes[1] || !color_writes[2]) {
        return;
    }
    for (u32 c = 0; c < 4; ++c) {
        const IR::Inst* const w{color_writes[c]};
        if (!w) {
            continue;
        }
        const IR::Value v{w->Arg(2)};
        const IR::Inst* const ex{v.IsImmediate() ? nullptr : v.InstRecursive()};
        if (!ex || ex->GetOpcode() != IR::Opcode::CompositeExtractF32x4 || !ex->Arg(1).IsImmediate() ||
            ex->Arg(1).U32() != c || ex->Arg(0).IsImmediate() || ex->Arg(0).InstRecursive() != sample) {
            return;
        }
    }
    const IR::Value coords{sample->Arg(1)};
    const IR::Inst* const ctor{coords.IsImmediate() ? nullptr : coords.InstRecursive()};
    if (!ctor || ctor->GetOpcode() != IR::Opcode::CompositeConstructF32x2) {
        return;
    }
    IR::Attribute ax{}, ay{};
    if (!IsPure1TapAttrCoord(ctor->Arg(0), ax) || !IsPure1TapAttrCoord(ctor->Arg(1), ay)) {
        return;
    }
    if (IR::GenericAttributeIndex(ax) != IR::GenericAttributeIndex(ay) || IR::GenericAttributeElement(ax) != 0U ||
        IR::GenericAttributeElement(ay) != 1U) {
        return;
    }
    info.is_pure_1tap_blit = true;
    info.pure_1tap_blit_uv_attr = static_cast<u8>(IR::GenericAttributeIndex(ax));
}
} // Anonymous namespace

/// (EvilOOT) NVN2 compute's storage buffer table in c0 for the program being translated on this thread, set by
/// gpu/vk/vk_shader.cpp from the control section (vk_bank.cpp cs_layout): right after the push constants and the uniform
/// buffer table (0x40 for the game's culling passes), not Maxwell's 0x310, where c0 holds nothing. With 0x310 every compute
/// access left to the global memory fallbacks searched an empty table: it read 0 and its writes were lost (the GPU-culled
/// draw lists all came out empty: no foliage, grass, falling leaves or fireflies). 0: Maxwell's.
thread_local u32 g_nvn2_compute_ssbo_base{0};
thread_local u32 g_nvn2_compute_ssbo_count{16};
/// (and where that layout ends: 0 unknown. Below 0x880 the program gets the back end's pointer table there, as task and
/// mesh programs do: translate_program.cpp AddGlobalTables, vk_bank.cpp pointer_table)
thread_local u32 g_nvn2_compute_layout_end{0};
/// (RX_VK_MISS_LOG: whether the program being translated gets the miss log; vk_shader.cpp sets it per program)
thread_local bool g_nvn2_miss_log_this{true};
/// (claysong, RX_VK_GP_TABLE=2: vertex, fragment, compute, task and mesh programs with global loads whose storage buffers left no room for the
/// check's buffer: their loads are not checked, and vk_draw.cpp's check line counts them)
std::atomic<u32> g_table_check_unchecked{0};
/// (RX_VK_ALL_GLOBAL_PROGS=<key prefix>[,...], a test: the program's memory accesses all left global, none bound)
thread_local bool g_all_global_this{false};
thread_local bool g_gm_port_this{false};   // (claysong: EDEN_NX2_GM_PORT_PROGS names the program being translated)

void CollectShaderInfoPass(Environment& env, IR::Program& program) {
    Info& info{program.info};
    const u32 base{[&] {
        switch (program.stage) {
        case Stage::VertexA:
        case Stage::VertexB:
            return 0x110u;
        case Stage::Task:   // (claysong: NVN2's tables, gpu/vk/vk_bank.cpp. At the vertex and tessellation stages' here no buffer of
            return 0x670u;  // these programs counted as used, and every read through a pointer into one gave 0)
        case Stage::Mesh:
            return 0x770u;
        case Stage::TessellationControl:
            return 0x210u;
        case Stage::TessellationEval:
            return 0x310u;
        case Stage::Geometry:
            return 0x410u;
        case Stage::Fragment:
            return 0x510u;
        case Stage::Compute:
            return g_nvn2_compute_ssbo_base ? g_nvn2_compute_ssbo_base : 0x310u;
        }
        throw InvalidArgument("Invalid stage {}", program.stage);
    }()};
    info.nvn_buffer_base = base;
    if (program.stage == Stage::Task || program.stage == Stage::Mesh) {
        // The stage buffer reads the workgroup index; the epilogue splits work by invocation.
        info.uses_workgroup_id = true;
        info.uses_local_invocation_id = true;
    }

    info.uses_unlowered_global_memory = false;
    info.stores_unlowered_global_memory = false;
    for (IR::Block* const block : program.post_order_blocks) {
        for (IR::Inst& inst : block->Instructions()) {
            Visit(info, inst, program.stage);
        }
    }
    if (Shader::W79ExactMemoEnabled()) {
        CollectReadCbufSpans(program, info);
        ClassifyPure1TapBlit(program, info);
    }
    u64 valid_implicit_mask{0};
    for (size_t i = 0; i < info.texture_descriptors.size() && i < 64U; ++i) {
        const auto& d{info.texture_descriptors[i]};
        const bool single_or_depth_table{
            d.count == 1U || (d.count > 1U && d.is_depth && d.handle_program != ~0U)};
        if (single_or_depth_table && d.type != TextureType::Color2DRect &&
            d.type != TextureType::Buffer) {
            valid_implicit_mask |= (u64{1} << i);
        }
    }
    info.implicit_lod_tex_mask &= valid_implicit_mask;
    GatherInfoFromHeader(env, info);
}

} // namespace Shader::Optimization
