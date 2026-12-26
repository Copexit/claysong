// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <optional>
#include <unordered_map>
#include <vector>
#include <boost/container/small_vector.hpp>

#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/ir_emitter.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/cbuf_word.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"

namespace Shader::Optimization {
namespace {

struct EncodedArg {
    u32 type{};
    u64 bits{};

    bool operator==(const EncodedArg& o) const noexcept {
        return type == o.type && bits == o.bits;
    }
    bool operator<(const EncodedArg& o) const noexcept {
        return type != o.type ? type < o.type : bits < o.bits;
    }
};

struct EncodedArgHash {
    size_t operator()(const EncodedArg& a) const noexcept {
        return static_cast<size_t>((static_cast<u64>(a.type) << 32) ^ a.bits);
    }
};

EncodedArg EncodeValue(const IR::Value& raw) {
    const IR::Value v{raw.Resolve()};
    const IR::Type t{v.Type()};
    if (!v.IsImmediate()) {
        return {static_cast<u32>(IR::Type::Opaque),
                reinterpret_cast<uintptr_t>(v.InstRecursive())};
    }
    switch (t) {
    case IR::Type::Void:
        return {static_cast<u32>(t), 0};
    case IR::Type::Reg:
        return {static_cast<u32>(t), static_cast<u64>(v.Reg())};
    case IR::Type::Pred:
        return {static_cast<u32>(t), static_cast<u64>(v.Pred())};
    case IR::Type::Attribute:
        return {static_cast<u32>(t), static_cast<u64>(v.Attribute())};
    case IR::Type::Patch:
        return {static_cast<u32>(t), static_cast<u64>(v.Patch())};
    case IR::Type::U1:
        return {static_cast<u32>(t), v.U1() ? 1ULL : 0ULL};
    case IR::Type::U8:
        return {static_cast<u32>(t), static_cast<u64>(v.U8())};
    case IR::Type::U16:
    case IR::Type::F16:
        return {static_cast<u32>(t), static_cast<u64>(v.U16())};
    case IR::Type::U32:
        return {static_cast<u32>(t), static_cast<u64>(v.U32())};
    case IR::Type::F32:
        return {static_cast<u32>(t), static_cast<u64>(std::bit_cast<u32>(v.F32()))};
    case IR::Type::U64:
        return {static_cast<u32>(t), v.U64()};
    case IR::Type::F64:
        return {static_cast<u32>(t), std::bit_cast<u64>(v.F64())};
    default:
        return {static_cast<u32>(t), 0};
    }
}

struct ExprKey {
    IR::Opcode op{};
    u32 flags{};
    u8 num_args{};
    std::array<EncodedArg, 5> args{};

    bool operator==(const ExprKey& o) const noexcept {
        if (op != o.op || flags != o.flags || num_args != o.num_args) {
            return false;
        }
        for (u8 i = 0; i < num_args; ++i) {
            if (!(args[i] == o.args[i])) {
                return false;
            }
        }
        return true;
    }
};

struct ExprKeyHash {
    size_t operator()(const ExprKey& k) const noexcept {
        u64 h = 0x9e3779b97f4a7c15ULL;
        const auto mix = [&](u64 v) {
            h ^= v + 0x9e3779b97f4a7c15ULL + (h << 6) + (h >> 2);
        };
        mix((static_cast<u64>(k.op) << 32) | k.flags);
        mix(k.num_args);
        for (u8 i = 0; i < k.num_args; ++i) {
            mix((static_cast<u64>(k.args[i].type) << 32) ^ k.args[i].bits);
        }
        return static_cast<size_t>(h);
    }
};

bool IsExternalMemWriteOrBarrier(const IR::Inst& inst) noexcept {
    if (!inst.MayHaveSideEffects()) {
        return false;
    }
    switch (inst.GetOpcode()) {
    case IR::Opcode::ConditionRef:
    case IR::Opcode::Reference:
    case IR::Opcode::PhiMove:
    case IR::Opcode::Prologue:
    case IR::Opcode::Epilogue:
    case IR::Opcode::Join:
    case IR::Opcode::EmitVertex:
    case IR::Opcode::EndPrimitive:
    case IR::Opcode::SetAttribute:
    case IR::Opcode::SetAttributeIndexed:
    case IR::Opcode::SetPatch:
    case IR::Opcode::IsbeWriteAttribute:
    case IR::Opcode::IsbeWriteMapU8:
    case IR::Opcode::IsbeWriteMapU32:
    case IR::Opcode::SetFragColor:
    case IR::Opcode::SetSampleMask:
    case IR::Opcode::SetFragDepth:
    case IR::Opcode::WriteLocal:
    case IR::Opcode::WriteSharedU8:
    case IR::Opcode::WriteSharedU16:
    case IR::Opcode::WriteSharedU32:
    case IR::Opcode::WriteSharedU64:
    case IR::Opcode::WriteSharedU128:
        return false;
    default:
        return true;
    }
}

bool IsSameBlockSubgroupCseOpcode(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::SubgroupBallot:
    case IR::Opcode::VoteAll:
    case IR::Opcode::VoteAny:
    case IR::Opcode::VoteEqual:
    case IR::Opcode::ShuffleIndex:
        return true;
    default:
        return false;
    }
}

bool IsPureCseOpcode(IR::Opcode op, Stage stage, bool no_mem_writes) noexcept {
    switch (op) {
    case IR::Opcode::LaneId:
    case IR::Opcode::SubgroupEqMask:
    case IR::Opcode::SubgroupLtMask:
    case IR::Opcode::SubgroupLeMask:
    case IR::Opcode::SubgroupGtMask:
    case IR::Opcode::SubgroupGeMask:
        return Shader::W83CsSubgroupCseEnabled();
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
    case IR::Opcode::WorkgroupId:
    case IR::Opcode::LocalInvocationId:
    case IR::Opcode::InvocationId:
    case IR::Opcode::InvocationInfo:
    case IR::Opcode::SampleId:
    case IR::Opcode::IsHelperInvocation:
    case IR::Opcode::YDirection:
    case IR::Opcode::ResolutionDownFactor:
    case IR::Opcode::RenderArea:
    case IR::Opcode::StorageBufferLength:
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
    case IR::Opcode::CompositeInsertF16x2:
    case IR::Opcode::CompositeInsertF16x3:
    case IR::Opcode::CompositeInsertF16x4:
    case IR::Opcode::CompositeConstructF32x2:
    case IR::Opcode::CompositeConstructF32x3:
    case IR::Opcode::CompositeConstructF32x4:
    case IR::Opcode::CompositeExtractF32x2:
    case IR::Opcode::CompositeExtractF32x3:
    case IR::Opcode::CompositeExtractF32x4:
    case IR::Opcode::CompositeInsertF32x2:
    case IR::Opcode::CompositeInsertF32x3:
    case IR::Opcode::CompositeInsertF32x4:
    case IR::Opcode::CompositeConstructF64x2:
    case IR::Opcode::CompositeConstructF64x3:
    case IR::Opcode::CompositeConstructF64x4:
    case IR::Opcode::CompositeExtractF64x2:
    case IR::Opcode::CompositeExtractF64x3:
    case IR::Opcode::CompositeExtractF64x4:
    case IR::Opcode::CompositeInsertF64x2:
    case IR::Opcode::CompositeInsertF64x3:
    case IR::Opcode::CompositeInsertF64x4:
    case IR::Opcode::SelectU1:
    case IR::Opcode::SelectU8:
    case IR::Opcode::SelectU16:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectU64:
    case IR::Opcode::SelectF16:
    case IR::Opcode::SelectF32:
    case IR::Opcode::SelectF64:
    case IR::Opcode::BitCastU16F16:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastU64F64:
    case IR::Opcode::BitCastF16U16:
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::BitCastF64U64:
    case IR::Opcode::PackUint2x32:
    case IR::Opcode::UnpackUint2x32:
    case IR::Opcode::PackFloat2x16:
    case IR::Opcode::UnpackFloat2x16:
    case IR::Opcode::PackHalf2x16:
    case IR::Opcode::UnpackHalf2x16:
    case IR::Opcode::PackDouble2x32:
    case IR::Opcode::UnpackDouble2x32:
    case IR::Opcode::FPAbs16:
    case IR::Opcode::FPAbs32:
    case IR::Opcode::FPAbs64:
    case IR::Opcode::FPAdd16:
    case IR::Opcode::FPAdd32:
    case IR::Opcode::FPAdd64:
    case IR::Opcode::FPFma16:
    case IR::Opcode::FPFma32:
    case IR::Opcode::FPFma64:
    case IR::Opcode::FPMax16:
    case IR::Opcode::FPMax32:
    case IR::Opcode::FPMax64:
    case IR::Opcode::FPMin16:
    case IR::Opcode::FPMin32:
    case IR::Opcode::FPMin64:
    case IR::Opcode::FPMul16:
    case IR::Opcode::FPMul32:
    case IR::Opcode::FPMul64:
    case IR::Opcode::FPNeg16:
    case IR::Opcode::FPNeg32:
    case IR::Opcode::FPNeg64:
    case IR::Opcode::FPRecip32:
    case IR::Opcode::FPRecip64:
    case IR::Opcode::FPRecipSqrt32:
    case IR::Opcode::FPRecipSqrt64:
    case IR::Opcode::FPSqrt:
    case IR::Opcode::FPSin:
    case IR::Opcode::FPCos:
    case IR::Opcode::FPExp2:
    case IR::Opcode::FPLog2:
    case IR::Opcode::FPSaturate16:
    case IR::Opcode::FPSaturate32:
    case IR::Opcode::FPSaturate64:
    case IR::Opcode::FPClamp16:
    case IR::Opcode::FPClamp32:
    case IR::Opcode::FPClamp64:
    case IR::Opcode::FPRoundEven16:
    case IR::Opcode::FPRoundEven32:
    case IR::Opcode::FPRoundEven64:
    case IR::Opcode::FPFloor16:
    case IR::Opcode::FPFloor32:
    case IR::Opcode::FPFloor64:
    case IR::Opcode::FPCeil16:
    case IR::Opcode::FPCeil32:
    case IR::Opcode::FPCeil64:
    case IR::Opcode::FPTrunc16:
    case IR::Opcode::FPTrunc32:
    case IR::Opcode::FPTrunc64:
    case IR::Opcode::FPOrdEqual16:
    case IR::Opcode::FPOrdEqual32:
    case IR::Opcode::FPOrdEqual64:
    case IR::Opcode::FPUnordEqual16:
    case IR::Opcode::FPUnordEqual32:
    case IR::Opcode::FPUnordEqual64:
    case IR::Opcode::FPOrdNotEqual16:
    case IR::Opcode::FPOrdNotEqual32:
    case IR::Opcode::FPOrdNotEqual64:
    case IR::Opcode::FPUnordNotEqual16:
    case IR::Opcode::FPUnordNotEqual32:
    case IR::Opcode::FPUnordNotEqual64:
    case IR::Opcode::FPOrdLessThan16:
    case IR::Opcode::FPOrdLessThan32:
    case IR::Opcode::FPOrdLessThan64:
    case IR::Opcode::FPUnordLessThan16:
    case IR::Opcode::FPUnordLessThan32:
    case IR::Opcode::FPUnordLessThan64:
    case IR::Opcode::FPOrdGreaterThan16:
    case IR::Opcode::FPOrdGreaterThan32:
    case IR::Opcode::FPOrdGreaterThan64:
    case IR::Opcode::FPUnordGreaterThan16:
    case IR::Opcode::FPUnordGreaterThan32:
    case IR::Opcode::FPUnordGreaterThan64:
    case IR::Opcode::FPOrdLessThanEqual16:
    case IR::Opcode::FPOrdLessThanEqual32:
    case IR::Opcode::FPOrdLessThanEqual64:
    case IR::Opcode::FPUnordLessThanEqual16:
    case IR::Opcode::FPUnordLessThanEqual32:
    case IR::Opcode::FPUnordLessThanEqual64:
    case IR::Opcode::FPOrdGreaterThanEqual16:
    case IR::Opcode::FPOrdGreaterThanEqual32:
    case IR::Opcode::FPOrdGreaterThanEqual64:
    case IR::Opcode::FPUnordGreaterThanEqual16:
    case IR::Opcode::FPUnordGreaterThanEqual32:
    case IR::Opcode::FPUnordGreaterThanEqual64:
    case IR::Opcode::FPIsNan16:
    case IR::Opcode::FPIsNan32:
    case IR::Opcode::FPIsNan64:
    case IR::Opcode::IAdd32:
    case IR::Opcode::IAdd64:
    case IR::Opcode::ISub32:
    case IR::Opcode::ISub64:
    case IR::Opcode::IMul32:
    case IR::Opcode::UMulHigh32:
    case IR::Opcode::SDiv32:
    case IR::Opcode::UDiv32:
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
    case IR::Opcode::BitFieldInsert:
    case IR::Opcode::BitFieldSExtract:
    case IR::Opcode::BitFieldUExtract:
    case IR::Opcode::BitReverse32:
    case IR::Opcode::BitCount32:
    case IR::Opcode::BitwiseNot32:
    case IR::Opcode::FindSMsb32:
    case IR::Opcode::FindUMsb32:
    case IR::Opcode::SMin32:
    case IR::Opcode::UMin32:
    case IR::Opcode::SMax32:
    case IR::Opcode::UMax32:
    case IR::Opcode::SClamp32:
    case IR::Opcode::UClamp32:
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
    case IR::Opcode::ConvertS16F16:
    case IR::Opcode::ConvertS16F32:
    case IR::Opcode::ConvertS16F64:
    case IR::Opcode::ConvertS32F16:
    case IR::Opcode::ConvertS32F32:
    case IR::Opcode::ConvertS32F64:
    case IR::Opcode::ConvertS64F16:
    case IR::Opcode::ConvertS64F32:
    case IR::Opcode::ConvertS64F64:
    case IR::Opcode::ConvertU16F16:
    case IR::Opcode::ConvertU16F32:
    case IR::Opcode::ConvertU16F64:
    case IR::Opcode::ConvertU32F16:
    case IR::Opcode::ConvertU32F32:
    case IR::Opcode::ConvertU32F64:
    case IR::Opcode::ConvertU64F16:
    case IR::Opcode::ConvertU64F32:
    case IR::Opcode::ConvertU64F64:
    case IR::Opcode::ConvertU64U32:
    case IR::Opcode::ConvertU32U64:
    case IR::Opcode::ConvertF16F32:
    case IR::Opcode::ConvertF32F16:
    case IR::Opcode::ConvertF32F64:
    case IR::Opcode::ConvertF64F32:
    case IR::Opcode::ConvertF16S8:
    case IR::Opcode::ConvertF16S16:
    case IR::Opcode::ConvertF16S32:
    case IR::Opcode::ConvertF16S64:
    case IR::Opcode::ConvertF16U8:
    case IR::Opcode::ConvertF16U16:
    case IR::Opcode::ConvertF16U32:
    case IR::Opcode::ConvertF16U64:
    case IR::Opcode::ConvertF32S8:
    case IR::Opcode::ConvertF32S16:
    case IR::Opcode::ConvertF32S32:
    case IR::Opcode::ConvertF32S64:
    case IR::Opcode::ConvertF32U8:
    case IR::Opcode::ConvertF32U16:
    case IR::Opcode::ConvertF32U32:
    case IR::Opcode::ConvertF32U64:
    case IR::Opcode::ConvertF64S8:
    case IR::Opcode::ConvertF64S16:
    case IR::Opcode::ConvertF64S32:
    case IR::Opcode::ConvertF64S64:
    case IR::Opcode::ConvertF64U8:
    case IR::Opcode::ConvertF64U16:
    case IR::Opcode::ConvertF64U32:
    case IR::Opcode::ConvertF64U64:
    case IR::Opcode::ConvertU16U32:
    case IR::Opcode::ConvertU32U16:
    case IR::Opcode::ConvertU8U32:
    case IR::Opcode::ConvertU32U8:
    case IR::Opcode::ConvertS32S8:
    case IR::Opcode::ConvertS32S16:
        return true;
    case IR::Opcode::GetAttribute:
    case IR::Opcode::GetAttributeU32:
        return stage == Stage::Fragment || stage == Stage::VertexA || stage == Stage::VertexB;
    case IR::Opcode::ImageSampleExplicitLod:
    case IR::Opcode::ImageSampleDrefExplicitLod:
    case IR::Opcode::ImageFetch:
    case IR::Opcode::ImageGather:
    case IR::Opcode::ImageGatherDref:
    case IR::Opcode::ImageQueryDimensions:
    case IR::Opcode::ImageQueryLod:
    case IR::Opcode::ImageGradient:
    case IR::Opcode::ImageRead:
    case IR::Opcode::BindlessImageSampleExplicitLod:
    case IR::Opcode::BindlessImageSampleDrefExplicitLod:
    case IR::Opcode::BindlessImageFetch:
    case IR::Opcode::BindlessImageGather:
    case IR::Opcode::BindlessImageGatherDref:
    case IR::Opcode::BindlessImageQueryDimensions:
    case IR::Opcode::BindlessImageQueryLod:
    case IR::Opcode::BindlessImageGradient:
    case IR::Opcode::BindlessImageRead:
    case IR::Opcode::BoundImageSampleExplicitLod:
    case IR::Opcode::BoundImageSampleDrefExplicitLod:
    case IR::Opcode::BoundImageFetch:
    case IR::Opcode::BoundImageGather:
    case IR::Opcode::BoundImageGatherDref:
    case IR::Opcode::BoundImageQueryDimensions:
    case IR::Opcode::BoundImageQueryLod:
    case IR::Opcode::BoundImageGradient:
    case IR::Opcode::BoundImageRead:
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadStorageS8:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadStorageS16:
    case IR::Opcode::LoadStorage32:
    case IR::Opcode::LoadStorage64:
    case IR::Opcode::LoadStorage128:
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::LoadGlobal32:
    case IR::Opcode::LoadGlobal64:
    case IR::Opcode::LoadGlobal128:
        return no_mem_writes;
    default:
        return false;
    }
}

bool IsCommutativePair(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::IAdd32:
    case IR::Opcode::IAdd64:
    case IR::Opcode::IMul32:
    case IR::Opcode::UMulHigh32:
    case IR::Opcode::BitwiseAnd32:
    case IR::Opcode::BitwiseOr32:
    case IR::Opcode::BitwiseXor32:
    case IR::Opcode::SMin32:
    case IR::Opcode::UMin32:
    case IR::Opcode::SMax32:
    case IR::Opcode::UMax32:
    case IR::Opcode::IEqual:
    case IR::Opcode::INotEqual:
    case IR::Opcode::LogicalOr:
    case IR::Opcode::LogicalAnd:
    case IR::Opcode::LogicalXor:
    case IR::Opcode::FPAdd16:
    case IR::Opcode::FPAdd32:
    case IR::Opcode::FPAdd64:
    case IR::Opcode::FPMul16:
    case IR::Opcode::FPMul32:
    case IR::Opcode::FPMul64:
    case IR::Opcode::FPFma16:
    case IR::Opcode::FPFma32:
    case IR::Opcode::FPFma64:
    case IR::Opcode::FPMax16:
    case IR::Opcode::FPMax32:
    case IR::Opcode::FPMax64:
    case IR::Opcode::FPMin16:
    case IR::Opcode::FPMin32:
    case IR::Opcode::FPMin64:
    case IR::Opcode::FPOrdEqual16:
    case IR::Opcode::FPOrdEqual32:
    case IR::Opcode::FPOrdEqual64:
    case IR::Opcode::FPUnordEqual16:
    case IR::Opcode::FPUnordEqual32:
    case IR::Opcode::FPUnordEqual64:
    case IR::Opcode::FPOrdNotEqual16:
    case IR::Opcode::FPOrdNotEqual32:
    case IR::Opcode::FPOrdNotEqual64:
    case IR::Opcode::FPUnordNotEqual16:
    case IR::Opcode::FPUnordNotEqual32:
    case IR::Opcode::FPUnordNotEqual64:
        return true;
    default:
        return false;
    }
}

bool IsStrictlyPositiveFiniteBounds(f32 lo, f32 hi) noexcept {
    return std::isfinite(lo) && std::isfinite(hi) && lo > 0.0f && hi >= lo && hi < 1e38f;
}

bool IsProvenStrictlyPositiveFinite(const IR::Value& v) {
    const IR::Inst* const inst{v.Resolve().TryInstRecursive()};
    if (!inst || inst->HasAssociatedPseudoOperation()) {
        return false;
    }
    const IR::Opcode op{inst->GetOpcode()};
    if (op == IR::Opcode::FPClamp32) {
        const IR::Value lo_v{inst->Arg(1).Resolve()};
        const IR::Value hi_v{inst->Arg(2).Resolve()};
        return lo_v.IsImmediate() && hi_v.IsImmediate() &&
               IsStrictlyPositiveFiniteBounds(lo_v.F32(), hi_v.F32());
    }
    if (op == IR::Opcode::FPMin32) {
        for (size_t i = 0; i < 2; ++i) {
            const IR::Value hi_v{inst->Arg(i).Resolve()};
            const IR::Inst* const inner{inst->Arg(1 - i).Resolve().TryInstRecursive()};
            if (!hi_v.IsImmediate() || !inner || inner->GetOpcode() != IR::Opcode::FPMax32 ||
                inner->HasAssociatedPseudoOperation()) {
                continue;
            }
            for (size_t j = 0; j < 2; ++j) {
                const IR::Value lo_v{inner->Arg(j).Resolve()};
                if (lo_v.IsImmediate() && IsStrictlyPositiveFiniteBounds(lo_v.F32(), hi_v.F32())) {
                    return true;
                }
            }
        }
        return false;
    }
    if (op == IR::Opcode::FPMax32) {
        for (size_t i = 0; i < 2; ++i) {
            const IR::Value lo_v{inst->Arg(i).Resolve()};
            const IR::Inst* const inner{inst->Arg(1 - i).Resolve().TryInstRecursive()};
            if (!lo_v.IsImmediate() || !inner || inner->GetOpcode() != IR::Opcode::FPMin32 ||
                inner->HasAssociatedPseudoOperation()) {
                continue;
            }
            for (size_t j = 0; j < 2; ++j) {
                const IR::Value hi_v{inner->Arg(j).Resolve()};
                if (hi_v.IsImmediate() && IsStrictlyPositiveFiniteBounds(lo_v.F32(), hi_v.F32())) {
                    return true;
                }
            }
        }
        return false;
    }
    return false;
}

bool IsProvenNonNegativeNoNegZeroCse(const IR::Value& v) {
    const IR::Value r{v.Resolve()};
    if (r.IsImmediate() && r.Type() == IR::Type::F32) {
        return r.F32() >= 0.0f && !std::signbit(r.F32());
    }
    const IR::Inst* const inst{r.TryInstRecursive()};
    if (!inst || inst->HasAssociatedPseudoOperation()) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::FPAbs32:
    case IR::Opcode::FPSqrt:
    case IR::Opcode::FPRecipSqrt32:
    case IR::Opcode::FPExp2:
        return true;
    case IR::Opcode::FPMax32:
        for (size_t i = 0; i < 2; ++i) {
            const IR::Value c{inst->Arg(i).Resolve()};
            if (c.IsImmediate() && c.Type() == IR::Type::F32 && c.F32() > 0.0f) {
                return true;
            }
        }
        return false;
    case IR::Opcode::FPClamp32: {
        const IR::Value lo{inst->Arg(1).Resolve()};
        const IR::Value hi{inst->Arg(2).Resolve()};
        return lo.IsImmediate() && hi.IsImmediate() && lo.F32() > 0.0f && hi.F32() >= lo.F32();
    }
    default:
        return false;
    }
}

bool IsProvenNonNegativeCse(const IR::Value& v, int depth = 0) {
    if (depth > 3) {
        return false;
    }
    if (IsProvenNonNegativeNoNegZeroCse(v)) {
        return true;
    }
    const IR::Inst* const inst{v.Resolve().TryInstRecursive()};
    if (!inst || inst->HasAssociatedPseudoOperation()) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::FPSaturate32:
        return true;
    case IR::Opcode::FPMul32:
        return inst->Arg(0).Resolve() == inst->Arg(1).Resolve();
    case IR::Opcode::FPMax32:
        return IsProvenNonNegativeCse(inst->Arg(0), depth + 1) ||
               IsProvenNonNegativeCse(inst->Arg(1), depth + 1);
    case IR::Opcode::FPClamp32: {
        const IR::Value lo{inst->Arg(1).Resolve()};
        const IR::Value hi{inst->Arg(2).Resolve()};
        return lo.IsImmediate() && hi.IsImmediate() && lo.F32() >= 0.0f && hi.F32() >= lo.F32();
    }
    default:
        return false;
    }
}

void HoistSiblingIfRecip(IR::Program& program) {
    if (!Shader::W82SfuBarrierOptEnabled() || program.blocks.size() < 4U ||
        program.syntax_list.size() < 6U) {
        return;
    }
    const size_t n_blocks{program.blocks.size()};
    std::unordered_map<const IR::Block*, u32> blk_rpo;
    blk_rpo.reserve(n_blocks);
    for (size_t i = 0; i < n_blocks; ++i) {
        blk_rpo.emplace(program.blocks[i], static_cast<u32>(i));
    }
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
    std::unordered_map<const IR::Inst*, u32> def_rpo;
    for (size_t b = 0; b < n_blocks; ++b) {
        for (const IR::Inst& inst : program.blocks[b]->Instructions()) {
            def_rpo.emplace(&inst, static_cast<u32>(b));
        }
    }
    const auto& sl{program.syntax_list};
    IR::Block* last_block{nullptr};
    for (size_t i = 0; i < sl.size(); ++i) {
        if (sl[i].type == IR::AbstractSyntaxNode::Type::Block) {
            last_block = sl[i].data.block;
            continue;
        }
        if (sl[i].type != IR::AbstractSyntaxNode::Type::If || !last_block) {
            last_block = nullptr;
            continue;
        }
        IR::Block* const hdr_blk{last_block};
        IR::Block* const body1{sl[i].data.if_node.body};
        IR::Block* const merge1{sl[i].data.if_node.merge};
        last_block = nullptr;
        if (!body1 || !merge1) {
            continue;
        }
        // Find matching EndIf for If1
        int depth{1};
        size_t end1{i + 1U};
        while (end1 < sl.size() && depth > 0) {
            if (sl[end1].type == IR::AbstractSyntaxNode::Type::If) {
                ++depth;
            } else if (sl[end1].type == IR::AbstractSyntaxNode::Type::EndIf) {
                --depth;
                if (depth == 0) {
                    break;
                }
            }
            ++end1;
        }
        if (end1 >= sl.size() || depth != 0) {
            continue;
        }
        // Expect merge1 block (<= 8 pure ops) immediately followed by If2
        size_t j{end1 + 1U};
        if (j < sl.size() && sl[j].type == IR::AbstractSyntaxNode::Type::Block &&
            sl[j].data.block == merge1) {
            if (merge1->Instructions().size() > 8U) {
                continue;
            }
            bool pure_merge{true};
            for (const IR::Inst& mi : merge1->Instructions()) {
                if (mi.MayHaveSideEffects()) {
                    pure_merge = false;
                    break;
                }
            }
            if (!pure_merge) {
                continue;
            }
            ++j;
        }
        if (j >= sl.size() || sl[j].type != IR::AbstractSyntaxNode::Type::If) {
            continue;
        }
        IR::Block* const body2{sl[j].data.if_node.body};
        if (!body2 || body2 == body1) {
            continue;
        }
        const auto h_it = blk_rpo.find(hdr_blk);
        if (h_it == blk_rpo.end() || idom[h_it->second] == -1) {
            continue;
        }
        const u32 hdr_rpo{h_it->second};
        std::unordered_map<EncodedArg, std::vector<IR::Inst*>, EncodedArgHash> rcps1;
        for (IR::Inst& inst : body1->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::FPRecip32 &&
                !inst.HasAssociatedPseudoOperation() &&
                !inst.Flags<IR::FpControl>().no_contraction) {
                const IR::Value x{inst.Arg(0).Resolve()};
                if (x.IsImmediate()) {
                    continue;
                }
                const IR::Inst* const xi{x.TryInstRecursive()};
                const auto dit{xi ? def_rpo.find(xi) : def_rpo.end()};
                if (dit == def_rpo.end() || !dominates(dit->second, hdr_rpo)) {
                    continue;
                }
                rcps1[EncodeValue(x)].push_back(&inst);
            }
        }
        if (rcps1.empty()) {
            continue;
        }
        std::unordered_map<EncodedArg, std::vector<IR::Inst*>, EncodedArgHash> rcps2;
        for (IR::Inst& inst : body2->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::FPRecip32 &&
                !inst.HasAssociatedPseudoOperation() &&
                !inst.Flags<IR::FpControl>().no_contraction) {
                const EncodedArg ek{EncodeValue(inst.Arg(0).Resolve())};
                if (rcps1.contains(ek)) {
                    rcps2[ek].push_back(&inst);
                }
            }
        }
        u32 hoisted_pair{0U};
        for (auto& [ek, list2] : rcps2) {
            if (hoisted_pair >= 2U) {
                break;
            }
            auto& list1{rcps1[ek]};
            const IR::Value x_val{list1.front()->Arg(0).Resolve()};
            IR::IREmitter ir{*hdr_blk, hdr_blk->end()};
            const IR::F32 hoisted{ir.FPRecip(IR::F32{x_val})};
            for (IR::Inst* const r : list1) {
                r->ReplaceUsesWith(hoisted);
            }
            for (IR::Inst* const r : list2) {
                r->ReplaceUsesWith(hoisted);
            }
            if (IR::Inst* const hi = hoisted.TryInstRecursive()) {
                def_rpo.emplace(hi, hdr_rpo);
            }
            ++hoisted_pair;
            Shader::GetW82Ir3Stats().sfu_folds.fetch_add(1, std::memory_order_relaxed);
        }
    }
}

struct CbufBucketKey {
    u32 binding{};
    u32 base16{};
    u8 num_terms{};
    std::array<const IR::Inst*, 4> terms{};

    bool operator==(const CbufBucketKey&) const noexcept = default;
};

struct CbufBucketKeyHash {
    size_t operator()(const CbufBucketKey& k) const noexcept {
        size_t h{(static_cast<size_t>(k.binding) << 32) ^ k.base16 ^
                 (static_cast<size_t>(k.num_terms) << 24)};
        for (u8 i = 0; i < k.num_terms; ++i) {
            h ^= std::hash<const IR::Inst*>{}(k.terms[i]) + 0x9e3779b97f4a7c15ULL + (h << 6) +
                 (h >> 2);
        }
        return h;
    }
};

void CoalesceIntraBlockCbufLoads(IR::Program& program) {
    const bool is_frag{program.stage == Stage::Fragment};
    const bool is_w76_cs{(program.stage == Stage::Compute || program.stage == Stage::Mesh ||
                          program.stage == Stage::Task) &&
                         Shader::W76CsCbufSpanEnabled()};
    const u32 max_span{(is_frag || is_w76_cs) ? 32U : UINT32_MAX};
    const bool frag_cross_dedup{(is_frag && Shader::W72FragCbuf4Enabled()) || is_w76_cs};
    struct CbufLoadEntry {
        IR::Inst* inst{};
        IR::Opcode op{};
        u32 lane{};
        u32 inst_idx{};
        u8 mask{};
    };
    struct CbufBucket {
        CbufBucketKey bkey{};
        std::vector<CbufLoadEntry> entries;
    };

    for (IR::Block* const block : program.blocks) {
        std::vector<CbufBucket> buckets;
        std::unordered_map<CbufBucketKey, size_t, CbufBucketKeyHash> bucket_map;
        u32 cur_idx{0U};
        for (IR::Inst& inst : block->Instructions()) {
            const u32 idx{cur_idx++};
            if (!inst.HasUses() || inst.HasAssociatedPseudoOperation()) {
                continue;
            }
            const IR::Opcode op{inst.GetOpcode()};
            if (op != IR::Opcode::GetCbufU32 && op != IR::Opcode::GetCbufF32 &&
                op != IR::Opcode::GetCbufU32x2 && op != IR::Opcode::GetCbufU32x4) {
                continue;
            }
            const IR::Value b{inst.Arg(0).Resolve()};
            const IR::Value off{inst.Arg(1).Resolve()};
            if (!b.IsImmediate()) {
                continue;
            }
            const u32 binding{b.U32()};
            if (binding >= Info::MAX_CBUFS) {
                continue;
            }
            CbufBucketKey bkey{.binding = binding};
            u32 raw_off{0U};
            if (off.IsImmediate()) {
                raw_off = off.U32();
                if (raw_off >= 65536U) {
                    continue;
                }
            } else if (Shader::W78ComputeMeshOptEnabled()) {
                boost::container::small_vector<const IR::Inst*, 4> raw_terms;
                const auto peel_pos = [&](auto& self, const IR::Value& v_in, u64& imm_acc,
                                          int depth) -> bool {
                    const IR::Value rv{v_in.Resolve()};
                    if (rv.IsImmediate()) {
                        if (rv.Type() != IR::Type::U32) {
                            return false;
                        }
                        const u32 imm{rv.U32()};
                        if (imm >= 65536U || imm_acc + imm >= 65536ULL) {
                            return false;
                        }
                        imm_acc += imm;
                        return true;
                    }
                    const IR::Inst* const ti{rv.TryInstRecursive()};
                    if (!ti) {
                        return false;
                    }
                    if (depth < 6 && ti->GetOpcode() == IR::Opcode::IAdd32 &&
                        !ti->HasAssociatedPseudoOperation()) {
                        return self(self, ti->Arg(0), imm_acc, depth + 1) &&
                               self(self, ti->Arg(1), imm_acc, depth + 1);
                    }
                    if (raw_terms.size() >= 4U) {
                        return false;
                    }
                    raw_terms.push_back(ti);
                    return true;
                };
                u64 imm_sum{0ULL};
                if (!peel_pos(peel_pos, off, imm_sum, 0) || raw_terms.empty()) {
                    continue;
                }
                bool aligned16{true};
                for (const IR::Inst* const ti : raw_terms) {
                    bool dummy_cbuf{false};
                    if (ExprAlignPow2(IR::Value{const_cast<IR::Inst*>(ti)}, program.info, 0U, 1U,
                                      false, dummy_cbuf) < 16U) {
                        aligned16 = false;
                        break;
                    }
                }
                if (!aligned16) {
                    continue;
                }
                std::sort(raw_terms.begin(), raw_terms.end());
                bkey.num_terms = static_cast<u8>(raw_terms.size());
                for (size_t i = 0; i < raw_terms.size(); ++i) {
                    bkey.terms[i] = raw_terms[i];
                }
                raw_off = static_cast<u32>(imm_sum);
            } else {
                continue;
            }
            u32 lane{0U};
            u8 mask{0U};
            if (op == IR::Opcode::GetCbufU32x4) {
                if ((raw_off & 15U) != 0U) {
                    continue;
                }
                mask = 0xFU;
            } else if (op == IR::Opcode::GetCbufU32x2) {
                if ((raw_off & 7U) != 0U) {
                    continue;
                }
                lane = (raw_off & 15U) >> 2;
                mask = static_cast<u8>(3U << lane);
            } else {
                const u32 word_off{raw_off & ~3U};
                lane = (word_off & 15U) >> 2;
                mask = static_cast<u8>(1U << lane);
            }
            bkey.base16 = raw_off & ~15U;
            auto [it, inserted] = bucket_map.emplace(bkey, buckets.size());
            if (inserted) {
                buckets.push_back(CbufBucket{bkey, {}});
            }
            buckets[it->second].entries.push_back(CbufLoadEntry{&inst, op, lane, idx, mask});
        }

        const auto build_offset_val = [&](IR::Block::iterator insert_before,
                                          const CbufBucketKey& bkey, u32 sub_off) -> IR::Value {
            if (bkey.num_terms == 0U) {
                return IR::Value{sub_off};
            }
            IR::Value acc{const_cast<IR::Inst*>(bkey.terms[0])};
            for (u8 i = 1; i < bkey.num_terms; ++i) {
                const auto add_it{block->PrependNewInst(
                    insert_before, IR::Opcode::IAdd32,
                    {acc, IR::Value{const_cast<IR::Inst*>(bkey.terms[i])}})};
                acc = IR::Value{&*add_it};
            }
            if (sub_off != 0U) {
                const auto add_imm{block->PrependNewInst(
                    insert_before, IR::Opcode::IAdd32, {acc, IR::Value{sub_off}})};
                acc = IR::Value{&*add_imm};
            }
            return acc;
        };

        const auto emit_coalesced = [&](const std::vector<CbufLoadEntry>& group, IR::Opcode vec_op,
                                        IR::Opcode extract_op, const CbufBucketKey& bkey,
                                        u32 base_offset, u32 lane_mod) {
            IR::Inst* const earliest{group.front().inst};
            const bool reuse_earliest{earliest->GetOpcode() == vec_op};
            IR::Block::iterator extract_point{};
            IR::Value vec{};
            if (reuse_earliest) {
                vec = IR::Value{earliest};
                extract_point = std::next(IR::Block::InstructionList::s_iterator_to(*earliest));
            } else {
                const auto earliest_it{IR::Block::InstructionList::s_iterator_to(*earliest)};
                const IR::Value off_val{build_offset_val(earliest_it, bkey, base_offset)};
                const auto v_it{block->PrependNewInst(
                    earliest_it, vec_op, {IR::Value{bkey.binding}, off_val})};
                vec = IR::Value{&*v_it};
                extract_point = IR::Block::InstructionList::s_iterator_to(*earliest);
            }
            std::array<IR::Value, 4> u32_lanes{};
            std::array<IR::Value, 4> f32_lanes{};
            const auto get_u32 = [&](u32 idx) -> IR::Value {
                if (u32_lanes[idx].IsEmpty()) {
                    const auto ext{
                        block->PrependNewInst(extract_point, extract_op, {vec, IR::Value{idx}})};
                    u32_lanes[idx] = IR::Value{&*ext};
                }
                return u32_lanes[idx];
            };
            const auto get_f32 = [&](u32 idx) -> IR::Value {
                if (f32_lanes[idx].IsEmpty()) {
                    const auto bc{block->PrependNewInst(extract_point, IR::Opcode::BitCastF32U32,
                                                        {get_u32(idx)})};
                    f32_lanes[idx] = IR::Value{&*bc};
                }
                return f32_lanes[idx];
            };
            for (const CbufLoadEntry& e : group) {
                if (reuse_earliest && e.inst == earliest) {
                    continue;
                }
                if (e.op == vec_op) {
                    e.inst->ReplaceUsesWith(vec);
                } else if (e.op == IR::Opcode::GetCbufU32) {
                    e.inst->ReplaceUsesWith(get_u32(e.lane & lane_mod));
                } else if (e.op == IR::Opcode::GetCbufF32) {
                    e.inst->ReplaceUsesWith(get_f32(e.lane & lane_mod));
                } else {
                    const IR::Value lo{get_u32(e.lane & lane_mod)};
                    const IR::Value hi{get_u32((e.lane + 1U) & lane_mod)};
                    const auto pair{block->PrependNewInst(
                        extract_point, IR::Opcode::CompositeConstructU32x2, {lo, hi})};
                    e.inst->ReplaceUsesWith(IR::Value{&*pair});
                }
            }
        };

        const auto dedup_single_lane = [&](const std::vector<CbufLoadEntry>& lane_entries,
                                           const CbufBucketKey& bkey, u32 byte_off) {
            bool has_u32{false};
            bool has_f32{false};
            for (const CbufLoadEntry& e : lane_entries) {
                if (e.op == IR::Opcode::GetCbufU32) {
                    has_u32 = true;
                } else if (e.op == IR::Opcode::GetCbufF32) {
                    has_f32 = true;
                }
            }
            IR::Inst* const earliest{lane_entries.front().inst};
            if (!has_u32 || !has_f32) {
                const IR::Value keep{earliest};
                for (size_t i = 1; i < lane_entries.size(); ++i) {
                    lane_entries[i].inst->ReplaceUsesWith(keep);
                }
                return;
            }
            IR::Block::iterator insert_point{};
            IR::Value u32_val{};
            if (earliest->GetOpcode() == IR::Opcode::GetCbufU32) {
                u32_val = IR::Value{earliest};
                insert_point = std::next(IR::Block::InstructionList::s_iterator_to(*earliest));
            } else {
                const auto earliest_it{IR::Block::InstructionList::s_iterator_to(*earliest)};
                const IR::Value off_val{build_offset_val(earliest_it, bkey, byte_off)};
                const auto u_it{block->PrependNewInst(
                    earliest_it, IR::Opcode::GetCbufU32, {IR::Value{bkey.binding}, off_val})};
                u32_val = IR::Value{&*u_it};
                insert_point = IR::Block::InstructionList::s_iterator_to(*earliest);
            }
            IR::Value f32_val{};
            const auto get_f32 = [&]() -> IR::Value {
                if (f32_val.IsEmpty()) {
                    const auto bc{block->PrependNewInst(insert_point, IR::Opcode::BitCastF32U32,
                                                        {u32_val})};
                    f32_val = IR::Value{&*bc};
                }
                return f32_val;
            };
            for (const CbufLoadEntry& e : lane_entries) {
                if (e.inst == earliest && e.op == IR::Opcode::GetCbufU32) {
                    continue;
                }
                if (e.op == IR::Opcode::GetCbufU32) {
                    e.inst->ReplaceUsesWith(u32_val);
                } else {
                    e.inst->ReplaceUsesWith(get_f32());
                }
            }
        };

        for (const CbufBucket& bucket : buckets) {
            const u32 eff_span{
                (bucket.bkey.num_terms > 0U) ? (std::min)(max_span, 32U) : max_span};
            size_t start{0U};
            while (start < bucket.entries.size()) {
                size_t end{start + 1U};
                while (end < bucket.entries.size() &&
                       bucket.entries[end].inst_idx - bucket.entries[start].inst_idx <= eff_span) {
                    ++end;
                }
                std::vector<CbufLoadEntry> cluster(
                    bucket.entries.begin() + static_cast<std::ptrdiff_t>(start),
                    bucket.entries.begin() + static_cast<std::ptrdiff_t>(end));
                start = end;
                u8 cluster_mask{0U};
                for (const CbufLoadEntry& e : cluster) {
                    cluster_mask |= e.mask;
                }
                if (std::popcount(cluster_mask) >= 3) {
                    if (cluster.size() >= 2) {
                        emit_coalesced(cluster, IR::Opcode::GetCbufU32x4,
                                       IR::Opcode::CompositeExtractU32x4, bucket.bkey,
                                       bucket.bkey.base16, 3U);
                    }
                    continue;
                }

                std::array<bool, 2> half_coalesced{false, false};
                for (u32 half = 0U; half < 2U; ++half) {
                    if (((cluster_mask >> (half * 2U)) & 3U) != 3U) {
                        continue;
                    }
                    std::vector<CbufLoadEntry> half_entries;
                    for (const CbufLoadEntry& e : cluster) {
                        if (e.op == IR::Opcode::GetCbufU32x2) {
                            if (e.lane == half * 2U) {
                                half_entries.push_back(e);
                            }
                        } else if (e.lane == half * 2U || e.lane == half * 2U + 1U) {
                            half_entries.push_back(e);
                        }
                    }
                    if (half_entries.size() >= 2) {
                        emit_coalesced(half_entries, IR::Opcode::GetCbufU32x2,
                                       IR::Opcode::CompositeExtractU32x2, bucket.bkey,
                                       bucket.bkey.base16 + half * 8U, 1U);
                        half_coalesced[half] = true;
                    }
                }

                if (frag_cross_dedup) {
                    for (u32 lane = 0U; lane < 4U; ++lane) {
                        if (half_coalesced[lane >> 1]) {
                            continue;
                        }
                        std::vector<CbufLoadEntry> lane_entries;
                        for (const CbufLoadEntry& e : cluster) {
                            if (e.lane == lane &&
                                (e.op == IR::Opcode::GetCbufU32 || e.op == IR::Opcode::GetCbufF32)) {
                                lane_entries.push_back(e);
                            }
                        }
                        if (lane_entries.size() >= 2) {
                            dedup_single_lane(lane_entries, bucket.bkey,
                                              bucket.bkey.base16 + lane * 4U);
                        }
                    }
                }
            }
        }
    }
}

} // namespace

void CommonSubexpressionEliminationPass(IR::Program& program) {
    const size_t n{program.post_order_blocks.size()};
    if (n == 0) {
        return;
    }

    static const bool cse_mem_on = [] {
        const char* e = std::getenv("RX_VK_CSE_MEM");
        return !e || e[0] != '0';
    }();
    bool no_mem_writes{cse_mem_on};
    if (no_mem_writes) {
        for (const IR::Block* const b : program.blocks) {
            for (const IR::Inst& inst : b->Instructions()) {
                if (IsExternalMemWriteOrBarrier(inst)) {
                    no_mem_writes = false;
                    break;
                }
            }
            if (!no_mem_writes) {
                break;
            }
        }
    }

    std::vector<IR::Block*> rpo(n);
    std::unordered_map<const IR::Block*, int> block_to_rpo;
    block_to_rpo.reserve(n * 2);
    for (size_t i = 0; i < n; ++i) {
        IR::Block* const b{program.post_order_blocks[n - 1 - i]};
        rpo[i] = b;
        block_to_rpo.emplace(b, static_cast<int>(i));
    }

    std::vector<int> idom(n, -1);
    idom[0] = 0;
    const auto intersect = [&](int b1, int b2) -> int {
        while (b1 != b2) {
            while (b1 > b2) {
                b1 = idom[b1];
            }
            while (b2 > b1) {
                b2 = idom[b2];
            }
        }
        return b1;
    };

    bool changed = true;
    while (changed) {
        changed = false;
        for (size_t i = 1; i < n; ++i) {
            int new_idom = -1;
            for (IR::Block* const pred : rpo[i]->ImmPredecessors()) {
                const auto it{block_to_rpo.find(pred)};
                if (it == block_to_rpo.end()) {
                    continue;
                }
                const int p{it->second};
                if (idom[p] == -1) {
                    continue;
                }
                new_idom = (new_idom == -1) ? p : intersect(p, new_idom);
            }
            if (new_idom != -1 && idom[i] != new_idom) {
                idom[i] = new_idom;
                changed = true;
            }
        }
    }

    std::vector<std::vector<int>> dom_children(n);
    for (size_t i = 1; i < n; ++i) {
        if (idom[i] >= 0) {
            dom_children[static_cast<size_t>(idom[i])].push_back(static_cast<int>(i));
        }
    }

    std::unordered_map<ExprKey, IR::Inst*, ExprKeyHash> table;
    table.reserve(256);
    std::vector<ExprKey> trail;
    trail.reserve(256);

    struct Frame {
        int node;
        size_t child_idx;
        size_t trail_mark;
        bool entered;
    };
    std::vector<Frame> stack;
    stack.reserve(n);
    stack.push_back({0, 0, 0, false});

    static const bool cbuf_cross_enabled{[] {
        const char* const e{std::getenv("RX_VK_CSE_CBUF_CROSS")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    const bool allow_cbuf_cross{cbuf_cross_enabled && program.stage != Stage::Fragment};

    static const bool w59_ir_opt{[] {
        const char* const e{std::getenv("RX_VK_W59_IR_OPT")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};

    const bool w66_ir_opt{W66IrOptEnabled()};
    const bool w69_cbuf{W69CbufCoalesceEnabled()};
    const bool is_cs_mesh_task{program.stage == Stage::Compute || program.stage == Stage::Mesh ||
                               program.stage == Stage::Task};
    const bool w72_pbr_sfu{(program.stage == Stage::Fragment && Shader::W72PbrSfuEnabled()) ||
                           (is_cs_mesh_task && Shader::W76CsSfuOptEnabled())};
    const bool w79_cse_sfu_order{Shader::W79CseSfuOrderEnabled()};
    const auto insert_alias = [&](const ExprKey& alias_key, IR::Inst* target) {
        if (table.emplace(alias_key, target).second) {
            trail.push_back(alias_key);
        }
    };
    const auto make_cbuf_u32_key = [](const MatchedCbufWord& w) {
        ExprKey k{};
        k.op = IR::Opcode::GetCbufU32;
        k.flags = 0;
        k.num_args = 2;
        k.args[0] = {static_cast<u32>(IR::Type::U32), w.binding};
        k.args[1] = {static_cast<u32>(IR::Type::U32), w.byte_offset};
        return k;
    };
    const auto make_cbuf_f32_key = [](const MatchedCbufWord& w) {
        ExprKey k{};
        k.op = IR::Opcode::GetCbufF32;
        k.flags = 0;
        k.num_args = 2;
        k.args[0] = {static_cast<u32>(IR::Type::U32), w.binding};
        k.args[1] = {static_cast<u32>(IR::Type::U32), w.byte_offset};
        return k;
    };

    struct BbSfuTrack {
        u32 first_order{};
        std::vector<IR::Inst*> insts;
    };
    std::vector<std::unordered_map<EncodedArg, IR::Inst*, EncodedArgHash>> rsq_by_node(n);
    std::unordered_map<EncodedArg, std::vector<IR::Inst*>, EncodedArgHash> sqrt_in_bb;
    std::unordered_map<EncodedArg, u32, EncodedArgHash> sqrt_first_order;
    std::unordered_map<EncodedArg, IR::Value, EncodedArgHash> rcp_in_bb;
    std::unordered_map<EncodedArg, BbSfuTrack, EncodedArgHash> rcp_inst_in_bb;
    std::unordered_map<const IR::Inst*, IR::Inst*> w59_sqrt_rsq;
    std::unordered_map<EncodedArg, u32, EncodedArgHash> rcp_mul_factor_count;
    // MAIN-V4-4: plain FPSqrt(x) per dominator-tree node, for the 1-hop idom Sqrt -> x * rsq rewrite.
    std::vector<std::unordered_map<EncodedArg, IR::Inst*, EncodedArgHash>> sqrt_by_node(
        w79_cse_sfu_order ? n : 0);

    while (!stack.empty()) {
        Frame& f{stack.back()};
        if (!f.entered) {
            f.entered = true;
            f.trail_mark = trail.size();
            IR::Block* const block{rpo[static_cast<size_t>(f.node)]};
            auto& rsq_in_bb{rsq_by_node[static_cast<size_t>(f.node)]};
            const int idom_node{idom[static_cast<size_t>(f.node)]};
            const auto lookup_rsq_1hop = [&](const EncodedArg& x_key) -> IR::Inst* {
                if (const auto it = rsq_in_bb.find(x_key); it != rsq_in_bb.end()) {
                    return it->second;
                }
                if (w72_pbr_sfu && f.node > 0 && idom_node >= 0 && idom_node != f.node) {
                    const auto& parent_rsq{rsq_by_node[static_cast<size_t>(idom_node)]};
                    if (const auto it = parent_rsq.find(x_key); it != parent_rsq.end()) {
                        return it->second;
                    }
                }
                return nullptr;
            };
            if (w59_ir_opt || w72_pbr_sfu) {
                sqrt_in_bb.clear();
            }
            if (w72_pbr_sfu) {
                sqrt_first_order.clear();
                rcp_in_bb.clear();
                rcp_inst_in_bb.clear();
                w59_sqrt_rsq.clear();
                rcp_mul_factor_count.clear();
                for (const IR::Inst& scan_inst : block->Instructions()) {
                    if (scan_inst.GetOpcode() != IR::Opcode::FPRecip32 ||
                        scan_inst.MayHaveSideEffects() || scan_inst.IsPseudoInstruction() ||
                        scan_inst.HasAssociatedPseudoOperation()) {
                        continue;
                    }
                    const IR::Inst* const mul{scan_inst.Arg(0).TryInstRecursive()};
                    if (!mul || mul->GetOpcode() != IR::Opcode::FPMul32 ||
                        mul->HasAssociatedPseudoOperation()) {
                        continue;
                    }
                    const EncodedArg e0{EncodeValue(mul->Arg(0))};
                    const EncodedArg e1{EncodeValue(mul->Arg(1))};
                    ++rcp_mul_factor_count[e0];
                    if (!(e1 == e0)) {
                        ++rcp_mul_factor_count[e1];
                    }
                }
            }
            const auto find_known_rsq = [&](const IR::Value& fv) -> IR::Inst* {
                const IR::Inst* const fi{fv.TryInstRecursive()};
                if (!fi) {
                    return nullptr;
                }
                if (const auto wit = w59_sqrt_rsq.find(fi); wit != w59_sqrt_rsq.end()) {
                    return wit->second;
                }
                if (fi->GetOpcode() == IR::Opcode::FPSqrt) {
                    return lookup_rsq_1hop(EncodeValue(fi->Arg(0)));
                }
                return nullptr;
            };
            u32 bb_inst_order{0U};
            // MAIN-V4-4: rsq(x) in `block` while plain Sqrt(x) lives in the sole predecessor (== idom)
            // and x > 0 is proven on entry to `block` -> rsq(x) and x * rsq(x) at the top of `block`,
            // rewriting the Sqrt uses inside `block` (and its outgoing Phi operands). Nothing is
            // spliced around the instruction being visited.
            const auto w79_idom_sqrt_rsq = [&](IR::Inst& rsq_inst, const ExprKey& rsq_key,
                                               const EncodedArg& x_key) -> bool {
                if (f.node <= 0 || idom_node < 0 || idom_node == f.node) {
                    return false;
                }
                const auto& parent_sqrt{sqrt_by_node[static_cast<size_t>(idom_node)]};
                const auto sit{parent_sqrt.find(x_key)};
                if (sit == parent_sqrt.end()) {
                    return false;
                }
                IR::Inst* const sq_inst{sit->second};
                if (sq_inst->GetOpcode() != IR::Opcode::FPSqrt || sq_inst->UseCount() <= 0 ||
                    sq_inst->HasAssociatedPseudoOperation() ||
                    sq_inst->Flags<IR::FpControl>().no_contraction) {
                    return false;
                }
                IR::Block* const idom_blk{rpo[static_cast<size_t>(idom_node)]};
                const auto preds{block->ImmPredecessors()};
                if (preds.size() != 1 || preds.front() != idom_blk) {
                    return false;
                }
                const IR::Value x_val{sq_inst->Arg(0).Resolve()};
                if (x_val.IsImmediate() || !(rsq_inst.Arg(0).Resolve() == x_val)) {
                    return false;
                }
                bool proven{IsProvenStrictlyPositiveFinite(x_val)};
                if (!proven) {
                    const auto is_zero = [](const IR::Value& v) {
                        return v.IsImmediate() && v.Type() == IR::Type::F32 && v.F32() == 0.0f;
                    };
                    // Sqrt(x) > 0 implies x > 0 as well.
                    const auto is_x = [&](const IR::Value& v) {
                        if (v == x_val) {
                            return true;
                        }
                        const IR::Inst* const s{v.TryInstRecursive()};
                        return s && s->GetOpcode() == IR::Opcode::FPSqrt &&
                               !s->HasAssociatedPseudoOperation() && s->Arg(0).Resolve() == x_val;
                    };
                    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
                        if (node.type != IR::AbstractSyntaxNode::Type::If ||
                            node.data.if_node.body != block) {
                            continue;
                        }
                        const IR::Inst* const cmp{
                            IR::Value{node.data.if_node.cond}.Resolve().TryInstRecursive()};
                        if (!cmp || cmp->HasAssociatedPseudoOperation()) {
                            break;
                        }
                        const IR::Value c0{cmp->Arg(0).Resolve()};
                        if (cmp->GetOpcode() == IR::Opcode::FPOrdGreaterThan32) {
                            proven = is_x(c0) && is_zero(cmp->Arg(1).Resolve());
                        } else if (cmp->GetOpcode() == IR::Opcode::FPOrdLessThan32) {
                            proven = is_zero(c0) && is_x(cmp->Arg(1).Resolve());
                        }
                        break;
                    }
                }
                if (!proven) {
                    return false;
                }
                auto insert_it{block->begin()};
                while (insert_it != block->end() && insert_it->GetOpcode() == IR::Opcode::Phi) {
                    ++insert_it;
                }
                const IR::F32 x_f32{x_val};
                IR::IREmitter hoist_ir{*block, insert_it};
                const IR::F32 new_rsq{hoist_ir.FPRecipSqrt(x_f32)};
                const IR::F32 mul{hoist_ir.FPMul(x_f32, new_rsq, sq_inst->Flags<IR::FpControl>())};
                IR::Inst* const new_rsq_inst{new_rsq.Inst()};
                IR::Inst* const mul_inst{mul.Inst()};
                rsq_inst.ReplaceUsesWith(new_rsq);
                table.emplace(rsq_key, new_rsq_inst);
                trail.push_back(rsq_key);
                rsq_in_bb.emplace(x_key, new_rsq_inst);
                if (w72_pbr_sfu) {
                    w59_sqrt_rsq[mul_inst] = new_rsq_inst;
                }
                for (auto u_it = std::next(IR::Block::InstructionList::s_iterator_to(*mul_inst));
                     u_it != block->end(); ++u_it) {
                    if (&*u_it == &rsq_inst) {
                        continue;
                    }
                    for (size_t a = 0; a < u_it->NumArgs(); ++a) {
                        if (u_it->Arg(a).Resolve().TryInstRecursive() == sq_inst) {
                            u_it->SetArg(a, mul);
                        }
                    }
                }
                for (IR::Block* const succ : block->ImmSuccessors()) {
                    for (IR::Inst& phi : succ->Instructions()) {
                        if (phi.GetOpcode() != IR::Opcode::Phi) {
                            break;
                        }
                        for (size_t a = 0; a < phi.NumArgs(); ++a) {
                            if (phi.PhiBlock(a) == block &&
                                phi.Arg(a).Resolve().TryInstRecursive() == sq_inst) {
                                phi.SetArg(a, mul);
                            }
                        }
                    }
                }
                return true;
            };
            std::unordered_map<ExprKey, IR::Inst*, ExprKeyHash> bb_subgroup_cse;
            for (IR::Inst& inst : block->Instructions()) {
                const u32 cur_order{bb_inst_order++};
                const IR::Opcode op{inst.GetOpcode()};
                const bool pure_dom{IsPureCseOpcode(op, program.stage, no_mem_writes)};
                const bool pure_bb_sg{!pure_dom && Shader::W83CsSubgroupCseEnabled() &&
                                      IsSameBlockSubgroupCseOpcode(op)};
                if (!pure_dom && !pure_bb_sg) {
                    if (IsExternalMemWriteOrBarrier(inst) ||
                        op == IR::Opcode::DemoteToHelperInvocation) {
                        bb_subgroup_cse.clear();
                    }
                    continue;
                }
                if (inst.MayHaveSideEffects() || inst.IsPseudoInstruction() ||
                    inst.HasAssociatedPseudoOperation()) {
                    continue;
                }
                const size_t num_args{inst.NumArgs()};
                if (num_args > 5) {
                    continue;
                }

                ExprKey key{};
                key.op = op;
                key.flags = inst.Flags<u32>();
                key.num_args = static_cast<u8>(num_args);
                for (size_t i = 0; i < num_args; ++i) {
                    key.args[i] = EncodeValue(inst.Arg(i));
                }
                if (num_args >= 2 && IsCommutativePair(op) && key.args[1] < key.args[0]) {
                    std::swap(key.args[0], key.args[1]);
                }

                if (pure_bb_sg) {
                    if (const auto sit = bb_subgroup_cse.find(key); sit != bb_subgroup_cse.end()) {
                        inst.ReplaceUsesWith(IR::Value{sit->second});
                        Shader::GetW83GpuStats().sg_cse.fetch_add(1, std::memory_order_relaxed);
                    } else {
                        bb_subgroup_cse.emplace(key, &inst);
                    }
                    continue;
                }

                if (const auto it = table.find(key); it != table.end()) {
                    inst.ReplaceUsesWith(IR::Value{it->second});
                    if (w72_pbr_sfu && op == IR::Opcode::FPRecip32) {
                        rcp_in_bb.emplace(key.args[0], IR::Value{it->second});
                    }
                } else if ((w66_ir_opt && op == IR::Opcode::CompositeExtractU32x2) ||
                           (w69_cbuf && op == IR::Opcode::CompositeExtractU32x4)) {
                    if (const auto cw = MatchCbufWord(IR::Value{&inst})) {
                        const ExprKey word_key{make_cbuf_u32_key(*cw)};
                        if (const auto wit = table.find(word_key); wit != table.end()) {
                            inst.ReplaceUsesWith(IR::Value{wit->second});
                        } else if (w69_cbuf && allow_cbuf_cross) {
                            const ExprKey f32_key{make_cbuf_f32_key(*cw)};
                            if (const auto fit = table.find(f32_key); fit != table.end()) {
                                IR::IREmitter ir{
                                    *block, IR::Block::InstructionList::s_iterator_to(inst)};
                                const IR::U32 cast{ir.BitCast<IR::U32>(IR::F32{fit->second})};
                                IR::Inst* const cast_inst{cast.Inst()};
                                inst.ReplaceUsesWith(cast);
                                if (cast_inst) {
                                    insert_alias(key, cast_inst);
                                    insert_alias(word_key, cast_inst);
                                }
                            } else {
                                insert_alias(key, &inst);
                                insert_alias(word_key, &inst);
                            }
                        } else {
                            insert_alias(key, &inst);
                            insert_alias(word_key, &inst);
                        }
                    } else {
                        insert_alias(key, &inst);
                    }
                } else if ((w59_ir_opt || w72_pbr_sfu) && op == IR::Opcode::FPSqrt &&
                           !inst.Flags<IR::FpControl>().no_contraction &&
                           !inst.Arg(0).Resolve().IsImmediate()) {
                    const EncodedArg x_key{key.args[0]};
                    IR::Inst* const existing_rsq{w59_ir_opt ? lookup_rsq_1hop(x_key) : nullptr};
                    if (existing_rsq) {
                        IR::IREmitter ir{*block, IR::Block::InstructionList::s_iterator_to(inst)};
                        const IR::F32 x_f32{inst.Arg(0).Resolve()};
                        const IR::F32 zero{ir.Imm32(0.0f)};
                        const IR::U1 gt_zero{ir.FPGreaterThan(x_f32, zero, {}, true)};
                        const IR::F32 prod{ir.FPMul(x_f32, IR::F32{existing_rsq},
                                                    inst.Flags<IR::FpControl>())};
                        const IR::Value repl{ir.Select(gt_zero, prod, zero)};
                        inst.ReplaceUsesWith(repl);
                        if (IR::Inst* const repl_inst{repl.TryInstRecursive()}; repl_inst) {
                            table.emplace(key, repl_inst);
                            trail.push_back(key);
                            if (w72_pbr_sfu) {
                                w59_sqrt_rsq[repl_inst] = existing_rsq;
                            }
                        }
                    } else if (w72_pbr_sfu && rcp_inst_in_bb.contains(x_key) &&
                               !rcp_inst_in_bb[x_key].insts.empty() &&
                               IsProvenStrictlyPositiveFinite(inst.Arg(0))) {
                        // Rule 2G: FPRecip32(x) followed by FPSqrt(x) in same BB on positive finite clamp
                        auto& rcp_track{rcp_inst_in_bb[x_key]};
                        IR::Inst* const first_rcp{rcp_track.insts.front()};
                        IR::Inst* const earliest{(rcp_track.first_order < cur_order) ? first_rcp
                                                                                     : &inst};
                        const IR::Value x_val{inst.Arg(0).Resolve()};
                        IR::IREmitter hoist_ir{
                            *block, IR::Block::InstructionList::s_iterator_to(*earliest)};
                        const IR::F32 new_rsq{hoist_ir.FPRecipSqrt(IR::F32{x_val})};
                        IR::Inst* const rsq_inst{new_rsq.Inst()};
                        for (IR::Inst* const r : rcp_track.insts) {
                            const u32 r_flags{r->Flags<u32>()};
                            IR::IREmitter r_ir{*block, IR::Block::InstructionList::s_iterator_to(*r)};
                            const IR::F32 r_repl{r_ir.FPMul(new_rsq, new_rsq)};
                            r->ReplaceUsesWith(r_repl);
                            rcp_in_bb[x_key] = r_repl;
                            if (IR::Inst* const r_ri{r_repl.Inst()}) {
                                ExprKey r_key{};
                                r_key.op = IR::Opcode::FPRecip32;
                                r_key.flags = r_flags;
                                r_key.num_args = 1;
                                r_key.args[0] = x_key;
                                if (const auto tit = table.find(r_key); tit != table.end()) {
                                    tit->second = r_ri;
                                }
                            }
                        }
                        rcp_inst_in_bb.erase(x_key);
                        IR::IREmitter sq_ir{*block, IR::Block::InstructionList::s_iterator_to(inst)};
                        const IR::F32 sq_repl{
                            sq_ir.FPMul(IR::F32{x_val}, new_rsq, inst.Flags<IR::FpControl>())};
                        inst.ReplaceUsesWith(sq_repl);
                        if (IR::Inst* const sq_ri{sq_repl.Inst()}) {
                            table.emplace(key, sq_ri);
                            trail.push_back(key);
                            if (rsq_inst) {
                                w59_sqrt_rsq[sq_ri] = rsq_inst;
                            }
                        }
                        if (rsq_inst) {
                            rsq_in_bb.emplace(x_key, rsq_inst);
                            ExprKey rsq_key{};
                            rsq_key.op = IR::Opcode::FPRecipSqrt32;
                            rsq_key.flags = 0;
                            rsq_key.num_args = 1;
                            rsq_key.args[0] = x_key;
                            insert_alias(rsq_key, rsq_inst);
                        }
                    } else {
                        table.emplace(key, &inst);
                        trail.push_back(key);
                        if (w79_cse_sfu_order) {
                            sqrt_by_node[static_cast<size_t>(f.node)].emplace(x_key, &inst);
                        }
                        auto& sq_vec{sqrt_in_bb[x_key]};
                        if (sq_vec.empty() && w72_pbr_sfu) {
                            sqrt_first_order[x_key] = cur_order;
                        }
                        sq_vec.push_back(&inst);
                    }
                } else if (w59_ir_opt && op == IR::Opcode::FPRecipSqrt32 &&
                           !inst.Arg(0).Resolve().IsImmediate()) {
                    const EncodedArg x_key{key.args[0]};
                    if (const auto sq_it = sqrt_in_bb.find(x_key);
                        sq_it != sqrt_in_bb.end() && !sq_it->second.empty()) {
                        IR::Inst* const first_sq{sq_it->second.front()};
                        const IR::F32 x_f32{first_sq->Arg(0).Resolve()};
                        IR::IREmitter hoist_ir{
                            *block, IR::Block::InstructionList::s_iterator_to(*first_sq)};
                        const IR::F32 new_rsq{hoist_ir.FPRecipSqrt(x_f32)};
                        IR::Inst* const rsq_inst{new_rsq.Inst()};
                        for (IR::Inst* const sq : sq_it->second) {
                            IR::IREmitter sq_ir{
                                *block, IR::Block::InstructionList::s_iterator_to(*sq)};
                            const IR::F32 zero{sq_ir.Imm32(0.0f)};
                            const IR::U1 gt_zero{sq_ir.FPGreaterThan(x_f32, zero, {}, true)};
                            const IR::F32 prod{sq_ir.FPMul(x_f32, new_rsq,
                                                           sq->Flags<IR::FpControl>())};
                            const IR::Value sq_repl{sq_ir.Select(gt_zero, prod, zero)};
                            sq->ReplaceUsesWith(sq_repl);
                            if (w72_pbr_sfu && rsq_inst) {
                                if (IR::Inst* const sq_repl_inst{sq_repl.TryInstRecursive()};
                                    sq_repl_inst) {
                                    w59_sqrt_rsq[sq_repl_inst] = rsq_inst;
                                }
                            }
                        }
                        sqrt_in_bb.erase(sq_it);
                        sqrt_first_order.erase(x_key);
                        inst.ReplaceUsesWith(new_rsq);
                        if (rsq_inst) {
                            table.emplace(key, rsq_inst);
                            trail.push_back(key);
                            rsq_in_bb.emplace(x_key, rsq_inst);
                        }
                    } else if (w79_cse_sfu_order && !inst.Flags<IR::FpControl>().no_contraction &&
                               w79_idom_sqrt_rsq(inst, key, x_key)) {
                        // MAIN-V4-4: handled by the 1-hop idom Sqrt -> x * rsq rewrite.
                    } else {
                        table.emplace(key, &inst);
                        trail.push_back(key);
                        rsq_in_bb.emplace(x_key, &inst);
                    }
                } else if (w72_pbr_sfu && op == IR::Opcode::FPRecip32) {
                    bool handled{false};
                    IR::Inst* const arg0_inst{inst.Arg(0).TryInstRecursive()};
                    // Rule 2G: FPSqrt(x) followed by FPRecip32(x) in same BB on positive finite clamp
                    if (!inst.Flags<IR::FpControl>().no_contraction) {
                        const EncodedArg x_key{key.args[0]};
                        if (const auto sq_it = sqrt_in_bb.find(x_key);
                            sq_it != sqrt_in_bb.end() && !sq_it->second.empty() &&
                            IsProvenStrictlyPositiveFinite(inst.Arg(0))) {
                            IR::Inst* const first_sq{sq_it->second.front()};
                            const auto ord_it{sqrt_first_order.find(x_key)};
                            const u32 sq_order{ord_it != sqrt_first_order.end() ? ord_it->second
                                                                                : cur_order};
                            IR::Inst* const earliest{(cur_order < sq_order) ? &inst : first_sq};
                            const IR::Value x_val{inst.Arg(0).Resolve()};
                            IR::IREmitter hoist_ir{
                                *block, IR::Block::InstructionList::s_iterator_to(*earliest)};
                            const IR::F32 new_rsq{hoist_ir.FPRecipSqrt(IR::F32{x_val})};
                            IR::Inst* const rsq_inst{new_rsq.Inst()};
                            for (IR::Inst* const sq : sq_it->second) {
                                const u32 sq_flags{sq->Flags<u32>()};
                                const IR::FpControl sq_fp_ctrl{sq->Flags<IR::FpControl>()};
                                IR::IREmitter sq_ir{
                                    *block, IR::Block::InstructionList::s_iterator_to(*sq)};
                                const IR::F32 sq_repl{sq_ir.FPMul(IR::F32{x_val}, new_rsq,
                                                                  sq_fp_ctrl)};
                                sq->ReplaceUsesWith(sq_repl);
                                if (IR::Inst* const sq_ri{sq_repl.Inst()}) {
                                    ExprKey sq_key{};
                                    sq_key.op = IR::Opcode::FPSqrt;
                                    sq_key.flags = sq_flags;
                                    sq_key.num_args = 1;
                                    sq_key.args[0] = x_key;
                                    if (const auto tit = table.find(sq_key); tit != table.end()) {
                                        tit->second = sq_ri;
                                    }
                                    if (rsq_inst) {
                                        w59_sqrt_rsq[sq_ri] = rsq_inst;
                                    }
                                }
                            }
                            sqrt_in_bb.erase(sq_it);
                            sqrt_first_order.erase(x_key);
                            IR::IREmitter r_ir{
                                *block, IR::Block::InstructionList::s_iterator_to(inst)};
                            const IR::F32 r_repl{r_ir.FPMul(new_rsq, new_rsq)};
                            inst.ReplaceUsesWith(r_repl);
                            rcp_in_bb.emplace(x_key, r_repl);
                            if (IR::Inst* const r_ri{r_repl.Inst()}) {
                                table.emplace(key, r_ri);
                                trail.push_back(key);
                            }
                            if (rsq_inst) {
                                rsq_in_bb.emplace(x_key, rsq_inst);
                                ExprKey rsq_key{};
                                rsq_key.op = IR::Opcode::FPRecipSqrt32;
                                rsq_key.flags = 0;
                                rsq_key.num_args = 1;
                                rsq_key.args[0] = x_key;
                                insert_alias(rsq_key, rsq_inst);
                            }
                            handled = true;
                        }
                    }
                    // PBR-2D: 1.0 / (max(a, c)^2) with dominating rcp(a) -> Select(a > c, rcp(a), 1/c)^2
                    if (!handled && arg0_inst && arg0_inst->GetOpcode() == IR::Opcode::FPMul32 &&
                        !arg0_inst->HasAssociatedPseudoOperation() &&
                        arg0_inst->Arg(0).Resolve() == arg0_inst->Arg(1).Resolve()) {
                        const IR::Inst* const m_inst{arg0_inst->Arg(0).TryInstRecursive()};
                        if (m_inst && m_inst->GetOpcode() == IR::Opcode::FPMax32 &&
                            !m_inst->HasAssociatedPseudoOperation()) {
                            for (size_t i = 0; i < 2; ++i) {
                                const IR::Value c_val{m_inst->Arg(i).Resolve()};
                                if (!c_val.IsImmediate()) {
                                    continue;
                                }
                                const f32 c{c_val.F32()};
                                if (!std::isfinite(c) || !(c > 1e-18f && c < 1e18f)) {
                                    continue;
                                }
                                const IR::Value a_val{m_inst->Arg(1 - i)};
                                if (const auto rcp_it = rcp_in_bb.find(EncodeValue(a_val));
                                    rcp_it != rcp_in_bb.end()) {
                                    IR::IREmitter ir{
                                        *block, IR::Block::InstructionList::s_iterator_to(inst)};
                                    const IR::U1 gt{
                                        ir.FPGreaterThan(IR::F32{a_val}, ir.Imm32(c), {}, true)};
                                    const IR::F32 inv_m{IR::F32{ir.Select(
                                        gt, IR::F32{rcp_it->second}, ir.Imm32(1.0f / c))}};
                                    const IR::F32 sq{ir.FPMul(inv_m, inv_m)};
                                    inst.ReplaceUsesWith(sq);
                                    if (IR::Inst* const sqi = sq.TryInstRecursive()) {
                                        table.emplace(key, sqi);
                                        trail.push_back(key);
                                    }
                                    rcp_in_bb.emplace(key.args[0], sq);
                                    handled = true;
                                    break;
                                }
                            }
                        }
                    }
                    // PBR-2E Rule (1): shared-factor rcp(a * known_rsq_factor) -> rcp(a) * rsq(x)
                    if (!handled && arg0_inst && arg0_inst->GetOpcode() == IR::Opcode::FPMul32 &&
                        !arg0_inst->HasAssociatedPseudoOperation()) {
                        for (size_t i = 0; i < 2; ++i) {
                            const IR::Value a_val{arg0_inst->Arg(i)};
                            IR::Inst* const rsq_x{find_known_rsq(arg0_inst->Arg(1 - i))};
                            if (!rsq_x) {
                                continue;
                            }
                            const EncodedArg a_key{EncodeValue(a_val)};
                            const auto rcp_it{rcp_in_bb.find(a_key)};
                            const auto cnt_it{rcp_mul_factor_count.find(a_key)};
                            if (rcp_it == rcp_in_bb.end() &&
                                (cnt_it == rcp_mul_factor_count.end() || cnt_it->second < 2U)) {
                                continue;
                            }
                            IR::IREmitter ir{*block,
                                             IR::Block::InstructionList::s_iterator_to(inst)};
                            IR::F32 rcp_a{};
                            if (rcp_it != rcp_in_bb.end()) {
                                rcp_a = IR::F32{rcp_it->second};
                            } else {
                                ExprKey rcp_key{};
                                rcp_key.op = IR::Opcode::FPRecip32;
                                rcp_key.flags = 0;
                                rcp_key.num_args = 1;
                                rcp_key.args[0] = a_key;
                                if (const auto tit = table.find(rcp_key); tit != table.end()) {
                                    rcp_a = IR::F32{tit->second};
                                } else {
                                    rcp_a = ir.FPRecip(IR::F32{a_val});
                                    if (IR::Inst* const rcp_ai = rcp_a.TryInstRecursive()) {
                                        insert_alias(rcp_key, rcp_ai);
                                    }
                                }
                                rcp_in_bb.emplace(a_key, rcp_a);
                            }
                            const IR::F32 val{ir.FPMul(rcp_a, IR::F32{rsq_x},
                                                       arg0_inst->Flags<IR::FpControl>())};
                            inst.ReplaceUsesWith(val);
                            rcp_in_bb.emplace(key.args[0], val);
                            if (IR::Inst* const vi = val.TryInstRecursive()) {
                                insert_alias(key, vi);
                            }
                            handled = true;
                            break;
                        }
                    }
                    // PBR-2E Rule (2): rcp(a * sqrt(y)) with UseCount==1 when rcp(a) dominates
                    if (!handled && arg0_inst && arg0_inst->GetOpcode() == IR::Opcode::FPMul32 &&
                        !arg0_inst->HasAssociatedPseudoOperation() && arg0_inst->UseCount() == 1) {
                        for (size_t i = 0; i < 2; ++i) {
                            const IR::Value a_val{arg0_inst->Arg(i)};
                            IR::Inst* const sq_inst{arg0_inst->Arg(1 - i).TryInstRecursive()};
                            if (!sq_inst || sq_inst->GetOpcode() != IR::Opcode::FPSqrt ||
                                sq_inst->UseCount() != 1 || sq_inst->HasAssociatedPseudoOperation()) {
                                continue;
                            }
                            const EncodedArg a_key{EncodeValue(a_val)};
                            const auto rcp_it{rcp_in_bb.find(a_key)};
                            bool materialize_rcp_a{false};
                            if (rcp_it == rcp_in_bb.end()) {
                                // MAIN-V4-4: order-independent Rule (2) -- mirror Rule (1) and
                                // materialize rcp(a) when `a` is a factor of >= 2 rcp(mul)s here.
                                if (!w79_cse_sfu_order || a_val.Resolve().IsImmediate()) {
                                    continue;
                                }
                                const auto cnt_it{rcp_mul_factor_count.find(a_key)};
                                if (cnt_it == rcp_mul_factor_count.end() || cnt_it->second < 2U) {
                                    continue;
                                }
                                materialize_rcp_a = true;
                            }
                            IR::IREmitter ir{*block,
                                             IR::Block::InstructionList::s_iterator_to(inst)};
                            IR::F32 rcp_a{};
                            if (!materialize_rcp_a) {
                                rcp_a = IR::F32{rcp_it->second};
                            } else {
                                ExprKey rcp_key{};
                                rcp_key.op = IR::Opcode::FPRecip32;
                                rcp_key.flags = 0;
                                rcp_key.num_args = 1;
                                rcp_key.args[0] = a_key;
                                if (const auto tit = table.find(rcp_key); tit != table.end()) {
                                    rcp_a = IR::F32{tit->second};
                                } else {
                                    rcp_a = ir.FPRecip(IR::F32{a_val});
                                    if (IR::Inst* const rcp_ai = rcp_a.TryInstRecursive()) {
                                        insert_alias(rcp_key, rcp_ai);
                                    }
                                }
                                rcp_in_bb.emplace(a_key, rcp_a);
                            }
                            const IR::F32 rsq_y{ir.FPRecipSqrt(IR::F32{sq_inst->Arg(0)})};
                            const IR::F32 val{ir.FPMul(rcp_a, rsq_y,
                                                       arg0_inst->Flags<IR::FpControl>())};
                            inst.ReplaceUsesWith(val);
                            rcp_in_bb.emplace(key.args[0], val);
                            if (IR::Inst* const vi = val.TryInstRecursive()) {
                                insert_alias(key, vi);
                            }
                            if (IR::Inst* const rsq_yi = rsq_y.TryInstRecursive();
                                rsq_yi && !sq_inst->Arg(0).Resolve().IsImmediate()) {
                                const EncodedArg y_key{EncodeValue(sq_inst->Arg(0))};
                                rsq_in_bb.emplace(y_key, rsq_yi);
                                ExprKey rsq_key{};
                                rsq_key.op = IR::Opcode::FPRecipSqrt32;
                                rsq_key.flags = 0;
                                rsq_key.num_args = 1;
                                rsq_key.args[0] = y_key;
                                insert_alias(rsq_key, rsq_yi);
                            }
                            handled = true;
                            break;
                        }
                    }
                    if (!handled && Shader::W82SfuBarrierOptEnabled() &&
                        !inst.Flags<IR::FpControl>().no_contraction && arg0_inst &&
                        arg0_inst->GetOpcode() == IR::Opcode::FPMul32 &&
                        !arg0_inst->HasAssociatedPseudoOperation() &&
                        arg0_inst->Arg(0).Resolve() == arg0_inst->Arg(1).Resolve()) {
                        // IR3-W82-6: Strictly guarded rcp(FMax(x, 1)^2) -> FClamp(rcp(x), 0, 1)^2
                        const IR::Inst* const m_inst{
                            arg0_inst->Arg(0).Resolve().TryInstRecursive()};
                        if (m_inst && m_inst->GetOpcode() == IR::Opcode::FPMax32 &&
                            !m_inst->HasAssociatedPseudoOperation()) {
                            for (size_t mi = 0; mi < 2; ++mi) {
                                const IR::Value c1{m_inst->Arg(mi).Resolve()};
                                if (!c1.IsImmediate() || c1.Type() != IR::Type::F32 ||
                                    c1.F32() != 1.0f) {
                                    continue;
                                }
                                const IR::Value x_val{m_inst->Arg(1U - mi).Resolve()};
                                if (x_val.IsImmediate()) {
                                    continue;
                                }
                                IR::Value r_reuse{};
                                const bool strictly_pos{IsProvenStrictlyPositiveFinite(x_val)};
                                const bool nonneg_no_nz{IsProvenNonNegativeNoNegZeroCse(x_val)};
                                const bool nonneg{strictly_pos || nonneg_no_nz ||
                                                  IsProvenNonNegativeCse(x_val)};
                                if (strictly_pos || nonneg_no_nz) {
                                    // Case A & safe Case B: x cannot be < 0 or -0.0f
                                    if (const auto rit = rcp_in_bb.find(EncodeValue(x_val));
                                        rit != rcp_in_bb.end()) {
                                        r_reuse = rit->second;
                                    }
                                } else if (nonneg) {
                                    // Case B (possible -0.0f): ONLY via rcp(FPAbs32(x))
                                    for (const auto& [rk, rv] : rcp_in_bb) {
                                        const IR::Inst* const r_inst{rv.TryInstRecursive()};
                                        if (r_inst &&
                                            r_inst->GetOpcode() == IR::Opcode::FPRecip32) {
                                            const IR::Inst* const abs_i{
                                                r_inst->Arg(0).Resolve().TryInstRecursive()};
                                            if (abs_i &&
                                                abs_i->GetOpcode() == IR::Opcode::FPAbs32 &&
                                                abs_i->Arg(0).Resolve() == x_val) {
                                                r_reuse = rv;
                                                break;
                                            }
                                        }
                                    }
                                }
                                if (!r_reuse.IsEmpty()) {
                                    IR::IREmitter ir{
                                        *block, IR::Block::InstructionList::s_iterator_to(inst)};
                                    const IR::F32 c{ir.FPClamp(IR::F32{r_reuse}, ir.Imm32(0.0f),
                                                               ir.Imm32(1.0f))};
                                    const IR::F32 sq{
                                        ir.FPMul(c, c, arg0_inst->Flags<IR::FpControl>())};
                                    inst.ReplaceUsesWith(sq);
                                    rcp_in_bb.emplace(key.args[0], sq);
                                    if (IR::Inst* const sqi = sq.TryInstRecursive()) {
                                        insert_alias(key, sqi);
                                    }
                                    Shader::GetW82Ir3Stats().sfu_folds.fetch_add(
                                        1, std::memory_order_relaxed);
                                    handled = true;
                                }
                                break;
                            }
                        }
                    }
                    if (!handled) {
                        table.emplace(key, &inst);
                        trail.push_back(key);
                        rcp_in_bb.emplace(key.args[0], IR::Value{&inst});
                        if (!inst.Arg(0).Resolve().IsImmediate() &&
                            !inst.Flags<IR::FpControl>().no_contraction) {
                            auto& rcp_track{rcp_inst_in_bb[key.args[0]]};
                            if (rcp_track.insts.empty()) {
                                rcp_track.first_order = cur_order;
                            }
                            rcp_track.insts.push_back(&inst);
                        }
                    }
                } else if (allow_cbuf_cross &&
                           (op == IR::Opcode::GetCbufU32 || op == IR::Opcode::GetCbufF32)) {
                    std::optional<MatchedCbufWord> cw;
                    if (w69_cbuf || (w66_ir_opt && op == IR::Opcode::GetCbufU32)) {
                        const IR::Value b{inst.Arg(0).Resolve()};
                        const IR::Value off{inst.Arg(1).Resolve()};
                        if (b.IsImmediate() && off.IsImmediate()) {
                            cw = MatchedCbufWord{b.U32(), off.U32() & ~3U};
                        }
                    }
                    if (cw) {
                        const ExprKey same_key{op == IR::Opcode::GetCbufU32
                                                   ? make_cbuf_u32_key(*cw)
                                                   : make_cbuf_f32_key(*cw)};
                        if (const auto sit = table.find(same_key); sit != table.end()) {
                            inst.ReplaceUsesWith(IR::Value{sit->second});
                            continue;
                        }
                    }
                    ExprKey alt_key{cw ? (op == IR::Opcode::GetCbufU32 ? make_cbuf_f32_key(*cw)
                                                                       : make_cbuf_u32_key(*cw))
                                       : key};
                    if (!cw) {
                        alt_key.op = (op == IR::Opcode::GetCbufU32) ? IR::Opcode::GetCbufF32
                                                                    : IR::Opcode::GetCbufU32;
                    }
                    if (const auto alt_it = table.find(alt_key); alt_it != table.end()) {
                        IR::IREmitter ir{*block, IR::Block::InstructionList::s_iterator_to(inst)};
                        IR::Inst* cast_inst{};
                        if (op == IR::Opcode::GetCbufF32) {
                            const IR::F32 cast{ir.BitCast<IR::F32>(IR::U32{alt_it->second})};
                            cast_inst = cast.Inst();
                            inst.ReplaceUsesWith(cast);
                        } else {
                            const IR::U32 cast{ir.BitCast<IR::U32>(IR::F32{alt_it->second})};
                            cast_inst = cast.Inst();
                            inst.ReplaceUsesWith(cast);
                        }
                        if (cast_inst) {
                            insert_alias(key, cast_inst);
                            if (cw) {
                                insert_alias(op == IR::Opcode::GetCbufU32
                                                 ? make_cbuf_u32_key(*cw)
                                                 : make_cbuf_f32_key(*cw),
                                             cast_inst);
                            }
                        }
                    } else {
                        insert_alias(key, &inst);
                        if (cw) {
                            insert_alias(op == IR::Opcode::GetCbufU32 ? make_cbuf_u32_key(*cw)
                                                                      : make_cbuf_f32_key(*cw),
                                         &inst);
                        }
                    }
                } else if (w66_ir_opt && op == IR::Opcode::GetCbufU32) {
                    if (const auto cw = MatchCbufWord(IR::Value{&inst})) {
                        const ExprKey word_key{make_cbuf_u32_key(*cw)};
                        if (const auto wit = table.find(word_key); wit != table.end()) {
                            inst.ReplaceUsesWith(IR::Value{wit->second});
                        } else {
                            insert_alias(key, &inst);
                            insert_alias(word_key, &inst);
                        }
                    } else {
                        insert_alias(key, &inst);
                    }
                } else {
                    table.emplace(key, &inst);
                    trail.push_back(key);
                }
            }
        }

        const auto& children{dom_children[static_cast<size_t>(f.node)]};
        if (f.child_idx < children.size()) {
            const int next{children[f.child_idx++]};
            stack.push_back({next, 0, 0, false});
        } else {
            while (trail.size() > f.trail_mark) {
                table.erase(trail.back());
                trail.pop_back();
            }
            stack.pop_back();
        }
    }
    bool w94_high_phi_cs{false};
    if (Shader::W94CsFbOptEnabled() && program.stage == Stage::Compute) {
        u32 phi_count{0};
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                if (inst.GetOpcode() != IR::Opcode::Phi) {
                    break;
                }
                if (++phi_count > 600U) {
                    w94_high_phi_cs = true;
                    break;
                }
            }
            if (w94_high_phi_cs) {
                break;
            }
        }
    }
    const bool is_w76_cbuf{!w94_high_phi_cs &&
                           (program.stage == Stage::Compute || program.stage == Stage::Mesh ||
                            program.stage == Stage::Task) &&
                           Shader::W76CsCbufSpanEnabled()};
    if ((w69_cbuf && program.stage != Stage::Fragment) ||
        (program.stage == Stage::Fragment && Shader::W72FragCbuf4Enabled()) || is_w76_cbuf) {
        CoalesceIntraBlockCbufLoads(program);
    }
    if (Shader::W82SfuBarrierOptEnabled()) {
        HoistSiblingIfRecip(program);
    }
}

} // namespace Shader::Optimization
