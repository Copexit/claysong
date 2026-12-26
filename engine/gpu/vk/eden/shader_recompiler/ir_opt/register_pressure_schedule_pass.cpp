// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <cstdlib>
#include <cstdio>
#include <atomic>
#include <bit>
#include <cstddef>
#include <iterator>
#include <limits>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "common/common_types.h"
#include "shader_recompiler/frontend/ir/abstract_syntax_list.h"
#include "shader_recompiler/frontend/ir/attribute.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/type.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"

namespace {
// The liveness bitsets below take about 5 x blocks x values bits. For the largest mesh-fallback programs that reached
// gigabytes on a phone (Scudo "internal map failure", an abort no catch can stop, at 25,543 of 38,809 programs in a
// prepare, 2026-12-10). Over RX_VK_RP_SCHED_MAX_MB (default 256) the program keeps its unscheduled order: correct,
// only without this register-pressure reordering. 0 disables the cap.
bool RegisterPressureScheduleTooLarge(size_t n_blocks, size_t n_vals) {
    static const size_t cap_mb = [] {
        const char* e = std::getenv("RX_VK_RP_SCHED_MAX_MB");
        return (e && *e) ? static_cast<size_t>(std::strtoull(e, nullptr, 10)) : size_t{256};
    }();
    if (cap_mb == 0) {
        return false;
    }
    const size_t words{(n_vals + 63U) / 64U};
    const size_t bytes{5U * n_blocks * words * 8U};
    if (bytes <= cap_mb * 1024U * 1024U) {
        return false;
    }
    static std::atomic<unsigned> logged{0};
    if (logged.fetch_add(1, std::memory_order_relaxed) < 8) {
        std::fprintf(stderr, "shader: register-pressure schedule skipped (%zu blocks x %zu values would take %zu MB)\n",
                     n_blocks, n_vals, bytes >> 20);
    }
    return true;
}
} // namespace

namespace Shader::Optimization {
namespace {

constexpr u32 kMinPeakScalarsToSchedule = 80;

[[nodiscard]] u32 ScalarWidth(const IR::Inst& inst) noexcept {
    switch (inst.Type()) {
    case IR::Type::Void:
    case IR::Type::Opaque:
    case IR::Type::Reg:
    case IR::Type::Pred:
    case IR::Type::Attribute:
    case IR::Type::Patch:
        return 0;
    case IR::Type::U64:
    case IR::Type::F64:
    case IR::Type::U32x2:
    case IR::Type::F32x2:
        return 2;
    case IR::Type::U32x3:
    case IR::Type::F32x3:
        return 3;
    case IR::Type::U32x4:
    case IR::Type::F32x4:
    case IR::Type::F64x2:
        return 4;
    case IR::Type::F16x3:
    case IR::Type::F16x4:
        return 2;
    case IR::Type::F64x3:
        return 6;
    case IR::Type::F64x4:
        return 8;
    default:
        return 1;
    }
}

[[nodiscard]] bool IsPureMovableOpcode(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
    case IR::Opcode::GetAttribute:
    case IR::Opcode::GetAttributeU32:
    case IR::Opcode::GetAttributeIndexed:
    case IR::Opcode::IsbeRead:
    case IR::Opcode::WorkgroupId:
    case IR::Opcode::LocalInvocationId:
    case IR::Opcode::InvocationId:
    case IR::Opcode::InvocationInfo:
    case IR::Opcode::SampleId:
    case IR::Opcode::SR_WScaleFactorXY:
    case IR::Opcode::SR_WScaleFactorZ:
    case IR::Opcode::YDirection:
    case IR::Opcode::ResolutionDownFactor:
    case IR::Opcode::RenderArea:
    case IR::Opcode::UndefU1:
    case IR::Opcode::UndefU8:
    case IR::Opcode::UndefU16:
    case IR::Opcode::UndefU32:
    case IR::Opcode::UndefU64:
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::LoadGlobal32:
    case IR::Opcode::LoadGlobal64:
    case IR::Opcode::LoadGlobal128:
    case IR::Opcode::StorageBufferLength:
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadStorageS8:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadStorageS16:
    case IR::Opcode::LoadStorage32:
    case IR::Opcode::LoadStorage64:
    case IR::Opcode::LoadStorage128:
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
    case IR::Opcode::FPExp2:
    case IR::Opcode::FPCos:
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
    default:
        return false;
    }
}

/// Treat side-effecting ops, Phis, Identity, pseudo-ops, and parents of pseudo-ops as region anchors.
[[nodiscard]] bool IsMovableInRegion(const IR::Inst& inst) noexcept {
    if (inst.HasAssociatedPseudoOperation() || inst.IsPseudoInstruction() ||
        inst.MayHaveSideEffects()) {
        return false;
    }
    const IR::Opcode op{inst.GetOpcode()};
    if (op == IR::Opcode::Phi || op == IR::Opcode::Identity || op == IR::Opcode::Void) {
        return false;
    }
    return IsPureMovableOpcode(op);
}

[[nodiscard]] u32 KindPriority(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::LoadGlobal32:
    case IR::Opcode::LoadGlobal64:
    case IR::Opcode::LoadGlobal128:
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadStorageS8:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadStorageS16:
    case IR::Opcode::LoadStorage32:
    case IR::Opcode::LoadStorage64:
    case IR::Opcode::LoadStorage128:
        return 3;
    case IR::Opcode::GetAttribute:
    case IR::Opcode::GetAttributeU32:
    case IR::Opcode::GetAttributeIndexed:
    case IR::Opcode::IsbeRead:
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
        return 2;
    case IR::Opcode::CompositeConstructU32x2:
    case IR::Opcode::CompositeConstructU32x3:
    case IR::Opcode::CompositeConstructU32x4:
    case IR::Opcode::CompositeConstructF16x2:
    case IR::Opcode::CompositeConstructF16x3:
    case IR::Opcode::CompositeConstructF16x4:
    case IR::Opcode::CompositeConstructF32x2:
    case IR::Opcode::CompositeConstructF32x3:
    case IR::Opcode::CompositeConstructF32x4:
    case IR::Opcode::CompositeConstructF64x2:
    case IR::Opcode::CompositeConstructF64x3:
    case IR::Opcode::CompositeConstructF64x4:
        return 1;
    default:
        return 0;
    }
}

void ScheduleRegion(IR::Block& block, const std::vector<IR::Inst*>& region,
                    IR::Block::iterator region_end) {
    const u32 n{static_cast<u32>(region.size())};
    if (n < 4) {
        return;
    }
    std::unordered_map<const IR::Inst*, u32> local_idx;
    local_idx.reserve(n * 2);
    for (u32 i = 0; i < n; ++i) {
        local_idx.emplace(region[i], i);
    }

    struct ExtVal {
        const IR::Inst* inst{};
        u32 width{};
        int direct_uses{};
        u32 unique_consumers{};
        bool dies_in_region{};
    };
    std::unordered_map<const IR::Inst*, u32> ext_idx;
    std::vector<ExtVal> exts;

    std::vector<u32> out_width(n, 0);
    std::vector<u32> kind_prio(n, 0);
    std::vector<u32> indeg(n, 0);
    std::vector<std::vector<u32>> succs(n);
    std::vector<std::vector<u32>> intra_preds(n);
    std::vector<std::vector<u32>> ext_preds(n);
    std::vector<int> direct_intra_uses(n, 0);
    std::vector<u32> total_intra_consumers(n, 0);

    for (u32 i = 0; i < n; ++i) {
        const IR::Inst* const inst{region[i]};
        out_width[i] = ScalarWidth(*inst);
        kind_prio[i] = KindPriority(inst->GetOpcode());
        const size_t nargs{inst->NumArgs()};
        for (size_t k = 0; k < nargs; ++k) {
            const IR::Value raw{inst->Arg(k)};
            if (!raw.IsImmediate()) {
                if (const auto it = local_idx.find(raw.Inst()); it != local_idx.end()) {
                    ++direct_intra_uses[it->second];
                }
            }
            const IR::Value resolved{raw.Resolve()};
            if (resolved.IsImmediate()) {
                continue;
            }
            const IR::Inst* const prod{resolved.Inst()};
            if (const auto it = local_idx.find(prod); it != local_idx.end()) {
                const u32 p{it->second};
                if (p >= i) {
                    return; // Unexpected non-sequential SSA dependency within region
                }
                if (std::find(intra_preds[i].begin(), intra_preds[i].end(), p) ==
                    intra_preds[i].end()) {
                    intra_preds[i].push_back(p);
                    succs[p].push_back(i);
                    ++indeg[i];
                    ++total_intra_consumers[p];
                }
            } else {
                const auto [eit, inserted] = ext_idx.emplace(prod, static_cast<u32>(exts.size()));
                if (inserted) {
                    ExtVal ev;
                    ev.inst = prod;
                    ev.width = ScalarWidth(*prod);
                    exts.push_back(ev);
                }
                const u32 ei{eit->second};
                if (!raw.IsImmediate() && raw.Inst() == prod) {
                    ++exts[ei].direct_uses;
                }
                if (std::find(ext_preds[i].begin(), ext_preds[i].end(), ei) ==
                    ext_preds[i].end()) {
                    ext_preds[i].push_back(ei);
                    ++exts[ei].unique_consumers;
                }
            }
        }
    }

    u32 entry_live{0};
    for (ExtVal& ev : exts) {
        // Track only external values whose final consumer resides inside this region.
        ev.dies_in_region = ev.direct_uses > 0 && ev.direct_uses == ev.inst->UseCount();
        if (ev.dies_in_region) {
            entry_live += ev.width;
        }
    }
    std::vector<bool> intra_live_out(n, false);
    for (u32 i = 0; i < n; ++i) {
        intra_live_out[i] = direct_intra_uses[i] < region[i]->UseCount();
    }

    const auto simulate_peak = [&](const std::vector<u32>& order) -> u32 {
        std::vector<u32> rem_intra = total_intra_consumers;
        std::vector<u32> rem_ext(exts.size(), 0);
        for (size_t e = 0; e < exts.size(); ++e) {
            rem_ext[e] = exts[e].unique_consumers;
        }
        u32 cur{entry_live};
        u32 peak{cur};
        for (const u32 idx : order) {
            const u32 w{out_width[idx]};
            const bool dies_immediately{w != 0 && !intra_live_out[idx] && total_intra_consumers[idx] == 0};
            if (!dies_immediately) {
                cur += w;
                peak = std::max(peak, cur);
            } else {
                peak = std::max(peak, cur + w);
            }
            for (const u32 p : intra_preds[idx]) {
                if (rem_intra[p] > 0 && --rem_intra[p] == 0 && !intra_live_out[p]) {
                    cur -= out_width[p];
                }
            }
            for (const u32 ei : ext_preds[idx]) {
                if (exts[ei].dies_in_region && rem_ext[ei] > 0 && --rem_ext[ei] == 0) {
                    cur -= exts[ei].width;
                }
            }
        }
        return peak;
    };

    std::vector<u32> orig_order(n);
    for (u32 i = 0; i < n; ++i) {
        orig_order[i] = i;
    }
    const u32 orig_peak{simulate_peak(orig_order)};
    if (orig_peak <= kMinPeakScalarsToSchedule) {
        return;
    }

    // Greedy minimum-live-pressure list scheduler with consumer-first tie-breaking.
    std::vector<u32> rem_intra = total_intra_consumers;
    std::vector<u32> rem_ext(exts.size(), 0);
    for (size_t e = 0; e < exts.size(); ++e) {
        rem_ext[e] = exts[e].unique_consumers;
    }
    std::vector<u32> ready;
    ready.reserve(n);
    for (u32 i = 0; i < n; ++i) {
        if (indeg[i] == 0) {
            ready.push_back(i);
        }
    }

    std::vector<u32> sched_order;
    sched_order.reserve(n);
    while (!ready.empty()) {
        size_t best_pos{0};
        s32 best_delta{std::numeric_limits<s32>::max()};
        u32 best_prio{std::numeric_limits<u32>::max()};
        u32 best_id{std::numeric_limits<u32>::max()};
        for (size_t r = 0; r < ready.size(); ++r) {
            const u32 u{ready[r]};
            u32 freed{0};
            for (const u32 p : intra_preds[u]) {
                if (!intra_live_out[p] && rem_intra[p] == 1) {
                    freed += out_width[p];
                }
            }
            for (const u32 ei : ext_preds[u]) {
                if (exts[ei].dies_in_region && rem_ext[ei] == 1) {
                    freed += exts[ei].width;
                }
            }
            const s32 delta{static_cast<s32>(out_width[u]) - static_cast<s32>(freed)};
            const u32 prio{kind_prio[u]};
            if (delta < best_delta ||
                (delta == best_delta && (prio < best_prio || (prio == best_prio && u < best_id)))) {
                best_pos = r;
                best_delta = delta;
                best_prio = prio;
                best_id = u;
            }
        }
        const u32 chosen{ready[best_pos]};
        ready[best_pos] = ready.back();
        ready.pop_back();
        sched_order.push_back(chosen);

        for (const u32 p : intra_preds[chosen]) {
            if (rem_intra[p] > 0) {
                --rem_intra[p];
            }
        }
        for (const u32 ei : ext_preds[chosen]) {
            if (rem_ext[ei] > 0) {
                --rem_ext[ei];
            }
        }
        for (const u32 v : succs[chosen]) {
            if (--indeg[v] == 0) {
                ready.push_back(v);
            }
        }
    }

    if (sched_order.size() != n) {
        return;
    }
    const u32 sched_peak{simulate_peak(sched_order)};
    if (sched_peak >= orig_peak) {
        return;
    }

    auto& inst_list{block.Instructions()};
    for (const u32 idx : sched_order) {
        const auto cur_it{IR::Block::InstructionList::s_iterator_to(*region[idx])};
        const auto next_it{std::next(cur_it)};
        if (cur_it != region_end && next_it != region_end) {
            inst_list.splice(region_end, inst_list, cur_it, next_it);
        }
    }
}

void ScheduleBlock(IR::Block& block) {
    auto& insts{block.Instructions()};
    std::vector<IR::Inst*> region;
    auto it{insts.begin()};
    while (it != insts.end()) {
        if (!IsMovableInRegion(*it)) {
            ++it;
            continue;
        }
        region.clear();
        while (it != insts.end() && IsMovableInRegion(*it)) {
            region.push_back(&*it);
            ++it;
        }
        ScheduleRegion(block, region, it);
    }
}

// ============================================================================
// VGPR-W82-2: Demand-Pull Sethi-Ullman RegisterPressureSchedulePass v2
// ============================================================================

constexpr u32 kMinPeakScalarsToScheduleV2 = 48;

[[nodiscard]] bool IsCcPseudoOpcode(IR::Opcode op) noexcept {
    return op == IR::Opcode::GetZeroFromOp || op == IR::Opcode::GetSignFromOp ||
           op == IR::Opcode::GetCarryFromOp || op == IR::Opcode::GetOverflowFromOp;
}

[[nodiscard]] bool IsMemWriteOrAtomicOpcode(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::WriteGlobalU8:
    case IR::Opcode::WriteGlobalU16:
    case IR::Opcode::WriteGlobal32:
    case IR::Opcode::WriteGlobal64:
    case IR::Opcode::WriteGlobal128:
    case IR::Opcode::WriteStorageU8:
    case IR::Opcode::WriteStorageU16:
    case IR::Opcode::WriteStorage32:
    case IR::Opcode::WriteStorage64:
    case IR::Opcode::WriteStorage128:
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
    case IR::Opcode::StorageAtomicIAdd32:
    case IR::Opcode::StorageAtomicSMin32:
    case IR::Opcode::StorageAtomicUMin32:
    case IR::Opcode::StorageAtomicSMax32:
    case IR::Opcode::StorageAtomicUMax32:
    case IR::Opcode::StorageAtomicInc32:
    case IR::Opcode::StorageAtomicDec32:
    case IR::Opcode::StorageAtomicAnd32:
    case IR::Opcode::StorageAtomicOr32:
    case IR::Opcode::StorageAtomicXor32:
    case IR::Opcode::StorageAtomicExchange32:
    case IR::Opcode::StorageAtomicIAdd64:
    case IR::Opcode::StorageAtomicSMin64:
    case IR::Opcode::StorageAtomicUMin64:
    case IR::Opcode::StorageAtomicSMax64:
    case IR::Opcode::StorageAtomicUMax64:
    case IR::Opcode::StorageAtomicAnd64:
    case IR::Opcode::StorageAtomicOr64:
    case IR::Opcode::StorageAtomicXor64:
    case IR::Opcode::StorageAtomicExchange64:
    case IR::Opcode::StorageAtomicAddF32:
    case IR::Opcode::StorageAtomicAddF16x2:
    case IR::Opcode::StorageAtomicAddF32x2:
    case IR::Opcode::StorageAtomicMinF16x2:
    case IR::Opcode::StorageAtomicMinF32x2:
    case IR::Opcode::StorageAtomicMaxF16x2:
    case IR::Opcode::StorageAtomicMaxF32x2:
        return true;
    default:
        return false;
    }
}

[[nodiscard]] bool IsMovableBaseV2(const IR::Inst& inst, bool allow_set_attr, bool allow_mesh_isbe,
                                   Stage stage, bool any_img_written) noexcept {
    if (inst.IsPseudoInstruction()) {
        return false;
    }
    const IR::Opcode op{inst.GetOpcode()};
    if (op == IR::Opcode::Phi || op == IR::Opcode::Identity || op == IR::Opcode::Void ||
        op == IR::Opcode::GetAttributeIndexed || op == IR::Opcode::SetAttributeIndexed ||
        op == IR::Opcode::DemoteToHelperInvocation || op == IR::Opcode::IsHelperInvocation) {
        return false;
    }
    if (op == IR::Opcode::SetAttribute) {
        return allow_set_attr && !inst.HasAssociatedPseudoOperation() &&
               inst.NumArgs() >= 2 && inst.Arg(0).IsImmediate();
    }
    if (op == IR::Opcode::IsbeWriteAttribute) {
        return allow_mesh_isbe && !inst.HasAssociatedPseudoOperation();
    }
    if (inst.MayHaveSideEffects()) {
        return false;
    }
    const bool v2_ro_tex_ok =
        Shader::W84SinkAffinitySchedEnabled() &&
        (stage == Stage::VertexB || stage == Stage::Fragment ||
         (Shader::W86MeshDirectPack2Enabled() &&
          (stage == Stage::Mesh || stage == Stage::Compute))) &&
        !any_img_written &&
        !inst.HasAssociatedPseudoOperation() &&
        (op == IR::Opcode::ImageSampleImplicitLod || op == IR::Opcode::ImageSampleExplicitLod ||
         op == IR::Opcode::ImageFetch || op == IR::Opcode::ImageGather);
    if (!v2_ro_tex_ok && !IsPureMovableOpcode(op)) {
        return false;
    }
    if (inst.HasAssociatedPseudoOperation()) {
        if (inst.TryGetAssociatedPseudoOperation(IR::Opcode::GetSparseFromOp) != nullptr ||
            inst.TryGetAssociatedPseudoOperation(IR::Opcode::GetInBoundsFromOp) != nullptr) {
            return false;
        }
    }
    return true;
}

struct ScheduleUnit {
    std::vector<IR::Inst*> insts;
};

struct BitSet {
    std::vector<u64> words;
    explicit BitSet(size_t n_bits = 0) : words((n_bits + 63U) / 64U, 0ULL) {}
    void Set(u32 bit) noexcept {
        words[bit >> 6] |= (1ULL << (bit & 63U));
    }
    void Clear(u32 bit) noexcept {
        words[bit >> 6] &= ~(1ULL << (bit & 63U));
    }
    [[nodiscard]] bool Test(u32 bit) const noexcept {
        return (words[bit >> 6] & (1ULL << (bit & 63U))) != 0ULL;
    }
    bool OrWith(const BitSet& other) noexcept {
        bool changed{false};
        for (size_t i = 0; i < words.size(); ++i) {
            const u64 nw{words[i] | other.words[i]};
            if (nw != words[i]) {
                words[i] = nw;
                changed = true;
            }
        }
        return changed;
    }
};

void ScheduleRegionV2(IR::Block& block, const std::vector<ScheduleUnit>& units,
                      IR::Block::iterator region_end, const BitSet& live_after_region,
                      const std::unordered_map<const IR::Inst*, u32>& val_id,
                      const std::vector<u32>& val_width, bool allow_set_attr, bool allow_mesh_isbe,
                      bool w84_sink_sched) {
    const u32 n{static_cast<u32>(units.size())};
    if (n < 4) {
        return;
    }

    std::unordered_map<const IR::Inst*, u32> local_idx;
    local_idx.reserve(n * 3);
    for (u32 i = 0; i < n; ++i) {
        for (const IR::Inst* const inst : units[i].insts) {
            local_idx.emplace(inst, i);
        }
    }

    struct ExtVal {
        const IR::Inst* inst{};
        u32 width{};
        u32 unique_consumers{};
        bool dies_in_region{};
    };
    std::unordered_map<const IR::Inst*, u32> ext_idx;
    std::vector<ExtVal> exts;

    std::vector<u32> out_width(n, 0);
    std::vector<u32> freed_width_on_dead(n, 0);
    std::vector<u32> kind_prio(n, 0);
    std::vector<u32> indeg(n, 0);
    std::vector<std::vector<u32>> succs(n);
    std::vector<std::vector<u32>> data_succs(n);
    std::vector<std::vector<u32>> intra_preds(n);
    std::vector<std::vector<u32>> ext_preds(n);
    std::vector<u32> total_intra_consumers(n, 0);
    std::vector<bool> unit_is_extract(n, false);

    const auto add_order_edge = [&](u32 p, u32 c) {
        if (std::find(succs[p].begin(), succs[p].end(), c) == succs[p].end()) {
            succs[p].push_back(c);
            ++indeg[c];
        }
    };

    std::unordered_map<u32, u32> prev_attr_op;
    std::optional<u32> prev_isbe_write;
    u32 isbe_units{0U};

    for (u32 i = 0; i < n; ++i) {
        const IR::Inst* const primary{units[i].insts[0]};
        kind_prio[i] = KindPriority(primary->GetOpcode());
        const IR::Opcode pop{primary->GetOpcode()};
        unit_is_extract[i] =
            pop == IR::Opcode::CompositeExtractF32x2 || pop == IR::Opcode::CompositeExtractF32x3 ||
            pop == IR::Opcode::CompositeExtractF32x4 || pop == IR::Opcode::CompositeExtractU32x2 ||
            pop == IR::Opcode::CompositeExtractU32x3 || pop == IR::Opcode::CompositeExtractU32x4;

        for (const IR::Inst* const inst : units[i].insts) {
            const u32 w{ScalarWidth(*inst)};
            out_width[i] += w;
            const auto vit{val_id.find(inst)};
            const bool live_out{vit != val_id.end() && live_after_region.Test(vit->second)};
            if (!live_out) {
                freed_width_on_dead[i] += w;
            }
        }

        if (allow_set_attr &&
            (pop == IR::Opcode::SetAttribute || pop == IR::Opcode::GetAttribute ||
             pop == IR::Opcode::GetAttributeU32) &&
            primary->NumArgs() >= 1 && primary->Arg(0).IsImmediate()) {
            const u32 attr_key{static_cast<u32>(primary->Arg(0).Attribute())};
            if (const auto ait = prev_attr_op.find(attr_key); ait != prev_attr_op.end()) {
                add_order_edge(ait->second, i);
            }
            prev_attr_op[attr_key] = i;
        }
        if (allow_mesh_isbe && pop == IR::Opcode::IsbeWriteAttribute) {
            if (prev_isbe_write.has_value()) {
                add_order_edge(*prev_isbe_write, i);
            }
            prev_isbe_write = i;
            ++isbe_units;
        }

        for (const IR::Inst* const inst : units[i].insts) {
            const size_t nargs{inst->NumArgs()};
            for (size_t k = 0; k < nargs; ++k) {
                const IR::Value resolved{inst->Arg(k).Resolve()};
                if (resolved.IsImmediate()) {
                    continue;
                }
                const IR::Inst* const prod{resolved.Inst()};
                if (const auto it = local_idx.find(prod); it != local_idx.end()) {
                    const u32 p{it->second};
                    if (p == i) {
                        continue; // Intra-bundle .CC reference
                    }
                    if (p > i) {
                        return; // Unexpected non-sequential SSA dependency
                    }
                    if (std::find(intra_preds[i].begin(), intra_preds[i].end(), p) ==
                        intra_preds[i].end()) {
                        intra_preds[i].push_back(p);
                        data_succs[p].push_back(i);
                        ++total_intra_consumers[p];
                        add_order_edge(p, i);
                    }
                } else {
                    const auto [eit, inserted] =
                        ext_idx.emplace(prod, static_cast<u32>(exts.size()));
                    if (inserted) {
                        ExtVal ev;
                        ev.inst = prod;
                        ev.width = ScalarWidth(*prod);
                        const auto vit{val_id.find(prod)};
                        ev.dies_in_region =
                            (vit == val_id.end()) || !live_after_region.Test(vit->second);
                        exts.push_back(ev);
                    }
                    const u32 ei{eit->second};
                    if (std::find(ext_preds[i].begin(), ext_preds[i].end(), ei) ==
                        ext_preds[i].end()) {
                        ext_preds[i].push_back(ei);
                        ++exts[ei].unique_consumers;
                    }
                }
            }
        }
    }

    // Compute exact entry_live = live-through scalars + dying external inputs.
    u32 live_through_width{0};
    for (size_t wi = 0; wi < live_after_region.words.size(); ++wi) {
        u64 w{live_after_region.words[wi]};
        while (w != 0ULL) {
            const u32 bit{static_cast<u32>((wi << 6) + static_cast<size_t>(std::countr_zero(w)))};
            w &= (w - 1ULL);
            if (bit < val_width.size()) {
                live_through_width += val_width[bit];
            }
        }
    }
    // Subtract region-defined values that are in live_after_region (they are not live at entry).
    for (u32 i = 0; i < n; ++i) {
        for (const IR::Inst* const inst : units[i].insts) {
            const auto vit{val_id.find(inst)};
            if (vit != val_id.end() && live_after_region.Test(vit->second)) {
                const u32 w{val_width[vit->second]};
                if (live_through_width >= w) {
                    live_through_width -= w;
                }
            }
        }
    }
    u32 entry_live{live_through_width};
    for (const ExtVal& ev : exts) {
        if (ev.dies_in_region) {
            entry_live += ev.width;
        }
    }

    const auto simulate_peak = [&](const std::vector<u32>& order) -> u32 {
        std::vector<u32> rem_intra = total_intra_consumers;
        std::vector<u32> rem_ext(exts.size(), 0);
        for (size_t e = 0; e < exts.size(); ++e) {
            rem_ext[e] = exts[e].unique_consumers;
        }
        u32 cur{entry_live};
        u32 peak{cur};
        for (const u32 idx : order) {
            const u32 w{out_width[idx]};
            const u32 fw{freed_width_on_dead[idx]};
            cur += w;
            peak = std::max(peak, cur);
            if (total_intra_consumers[idx] == 0 && fw > 0) {
                cur -= fw;
            }
            for (const u32 p : intra_preds[idx]) {
                if (rem_intra[p] > 0 && --rem_intra[p] == 0 && freed_width_on_dead[p] > 0) {
                    cur -= freed_width_on_dead[p];
                }
            }
            for (const u32 ei : ext_preds[idx]) {
                if (exts[ei].dies_in_region && rem_ext[ei] > 0 && --rem_ext[ei] == 0) {
                    cur -= exts[ei].width;
                }
            }
        }
        return peak;
    };

    std::vector<u32> orig_order(n);
    for (u32 i = 0; i < n; ++i) {
        orig_order[i] = i;
    }
    const u32 orig_peak{simulate_peak(orig_order)};
    if (orig_peak <= kMinPeakScalarsToScheduleV2) {
        return;
    }

    // Bottom-up Sethi-Ullman / Ershov register requirement su[u].
    std::vector<u32> su(n, 0);
    std::vector<u32> child_su;
    for (u32 i = 0; i < n; ++i) {
        child_su.clear();
        for (const u32 p : intra_preds[i]) {
            child_su.push_back(su[p]);
        }
        std::sort(child_su.begin(), child_su.end(), std::greater<u32>{});
        u32 need{out_width[i]};
        for (u32 j = 0; j < static_cast<u32>(child_su.size()); ++j) {
            need = std::max(need, child_su[j] + j);
        }
        su[i] = need;
    }

    // Demand-Pull Sethi-Ullman Band-Major List Scheduler.
    std::vector<u32> rem_intra = total_intra_consumers;
    std::vector<u32> rem_ext(exts.size(), 0);
    for (size_t e = 0; e < exts.size(); ++e) {
        rem_ext[e] = exts[e].unique_consumers;
    }
    std::vector<u32> scheduled_preds(n, 0);
    std::vector<u32> ready;
    ready.reserve(n);
    for (u32 i = 0; i < n; ++i) {
        if (indeg[i] == 0) {
            ready.push_back(i);
        }
    }

    const auto compute_delta = [&](u32 u) -> s32 {
        u32 freed{0};
        for (const u32 p : intra_preds[u]) {
            if (rem_intra[p] == 1) {
                freed += freed_width_on_dead[p];
            }
        }
        for (const u32 ei : ext_preds[u]) {
            if (exts[ei].dies_in_region && rem_ext[ei] == 1) {
                freed += exts[ei].width;
            }
        }
        const u32 net_out{(total_intra_consumers[u] == 0)
                              ? (out_width[u] - freed_width_on_dead[u])
                              : out_width[u]};
        return static_cast<s32>(net_out) - static_cast<s32>(freed);
    };

    std::vector<u32> sched_order;
    sched_order.reserve(n);
    std::vector<u8> is_scheduled(n, 0);
    const auto compute_sink_dist = [&](u32 start_u) -> u32 {
        // Bounded 6-hop forward walk to an unscheduled active reduction/accumulator sink (scheduled_preds > 0).
        u32 best_d{255U};
        struct HopNode {
            u32 node;
            u8 dist;
        };
        HopNode stack[32];
        u32 sp{0};
        stack[sp++] = {start_u, 0};
        while (sp > 0) {
            const HopNode cur{stack[--sp]};
            if (cur.dist >= 6U || cur.dist + 1U >= best_d) {
                continue;
            }
            const auto& ds{data_succs[cur.node]};
            if (ds.empty()) {
                continue;
            }
            const bool single_consumer{ds.size() == 1};
            bool extract_fanout{false};
            if (!single_consumer && ds.size() <= 4) {
                extract_fanout = true;
                for (const u32 v : ds) {
                    if (!unit_is_extract[v]) {
                        extract_fanout = false;
                        break;
                    }
                }
            }
            if (cur.dist > 0 && !single_consumer && !extract_fanout) {
                continue;
            }
            for (const u32 v : ds) {
                if (is_scheduled[v]) {
                    continue;
                }
                const u8 nd{static_cast<u8>(cur.dist + 1U)};
                if (scheduled_preds[v] > 0) {
                    if (nd < best_d) {
                        best_d = nd;
                    }
                } else if (nd < 6U && sp < 32 && (single_consumer || extract_fanout || unit_is_extract[v])) {
                    stack[sp++] = {v, nd};
                }
            }
        }
        return best_d;
    };
    while (!ready.empty()) {
        size_t best_pos{0};
        s32 best_neg_bucket{1}; // 0 if delta < 0, 1 otherwise
        s32 best_delta{std::numeric_limits<s32>::max()};
        u32 best_unlock_neg{1}; // 0 if unlocks immediate delta < 0 consumer
        u32 best_sink_dist{255U};
        u32 best_affinity{std::numeric_limits<u32>::max()};
        u32 best_prio{std::numeric_limits<u32>::max()};
        u32 best_su{std::numeric_limits<u32>::max()};
        u32 best_id{std::numeric_limits<u32>::max()};

        for (size_t r = 0; r < ready.size(); ++r) {
            const u32 u{ready[r]};
            const s32 delta{compute_delta(u)};
            const s32 neg_bucket{delta < 0 ? 0 : 1};

            u32 unlock_neg{1};
            u32 affinity{std::numeric_limits<u32>::max()};
            for (const u32 v : data_succs[u]) {
                if (indeg[v] == 1) {
                    const s32 v_delta{compute_delta(v)};
                    if (v_delta < 0 || out_width[v] == 0) {
                        unlock_neg = 0;
                    }
                }
                if (scheduled_preds[v] > 0) {
                    affinity = std::min(affinity, indeg[v]);
                } else if (unit_is_extract[v]) {
                    for (const u32 w : data_succs[v]) {
                        if (scheduled_preds[w] > 0) {
                            affinity = std::min(affinity, indeg[w] + 1U);
                        }
                    }
                }
            }
            const u32 sink_dist{w84_sink_sched ? compute_sink_dist(u) : 255U};

            const u32 prio{kind_prio[u]};
            const u32 u_su{su[u]};

            const bool better = [&]() -> bool {
                if (neg_bucket != best_neg_bucket) return neg_bucket < best_neg_bucket;
                if (neg_bucket == 0 && delta != best_delta) return delta < best_delta;
                if (unlock_neg != best_unlock_neg) return unlock_neg < best_unlock_neg;
                if (w84_sink_sched) {
                    const bool u_has_sink{sink_dist <= 6U};
                    const bool b_has_sink{best_sink_dist <= 6U};
                    if (u_has_sink != b_has_sink) return u_has_sink;
                    if (u_has_sink && sink_dist != best_sink_dist) return sink_dist < best_sink_dist;
                }
                if (affinity != best_affinity) return affinity < best_affinity;
                if (delta != best_delta) return delta < best_delta;
                if (prio != best_prio) return prio < best_prio;
                if (u_su != best_su) return u_su < best_su;
                return u < best_id;
            }();
            if (better) {
                best_pos = r;
                best_neg_bucket = neg_bucket;
                best_delta = delta;
                best_unlock_neg = unlock_neg;
                best_sink_dist = sink_dist;
                best_affinity = affinity;
                best_prio = prio;
                best_su = u_su;
                best_id = u;
            }
        }

        const u32 chosen{ready[best_pos]};
        ready[best_pos] = ready.back();
        ready.pop_back();
        sched_order.push_back(chosen);
        is_scheduled[chosen] = 1;

        for (const u32 p : intra_preds[chosen]) {
            if (rem_intra[p] > 0) {
                --rem_intra[p];
            }
        }
        for (const u32 ei : ext_preds[chosen]) {
            if (rem_ext[ei] > 0) {
                --rem_ext[ei];
            }
        }
        for (const u32 v : data_succs[chosen]) {
            ++scheduled_preds[v];
        }
        for (const u32 v : succs[chosen]) {
            if (--indeg[v] == 0) {
                ready.push_back(v);
            }
        }
    }

    if (sched_order.size() != n) {
        return;
    }
    const u32 sched_peak{simulate_peak(sched_order)};
    if (sched_peak >= orig_peak) {
        return;
    }

    Shader::GetW82VgprStats().sched_v2_regions.fetch_add(1, std::memory_order_relaxed);
    Shader::GetW82VgprStats().sched_v2_regs_saved.fetch_add(
        static_cast<u64>(orig_peak - sched_peak), std::memory_order_relaxed);
    if (isbe_units > 0U) {
        Shader::GetW86S3Stats().mesh_sched_isbe.fetch_add(isbe_units, std::memory_order_relaxed);
    }
    if (w84_sink_sched) {
        Shader::GetW84mStats().sink_sched_blocks.fetch_add(1, std::memory_order_relaxed);
        u64 sam_moved{0};
        for (const auto& u : units) {
            if (!u.insts.empty()) {
                const IR::Opcode op{u.insts[0]->GetOpcode()};
                if (op == IR::Opcode::ImageSampleImplicitLod ||
                    op == IR::Opcode::ImageSampleExplicitLod ||
                    op == IR::Opcode::ImageFetch || op == IR::Opcode::ImageGather) {
                    ++sam_moved;
                }
            }
        }
        if (sam_moved > 0) {
            Shader::GetW84mStats().sam_v2_moved.fetch_add(sam_moved, std::memory_order_relaxed);
        }
    }

    auto& inst_list{block.Instructions()};
    for (const u32 idx : sched_order) {
        for (IR::Inst* const inst : units[idx].insts) {
            const auto cur_it{IR::Block::InstructionList::s_iterator_to(*inst)};
            const auto next_it{std::next(cur_it)};
            if (cur_it != region_end && next_it != region_end) {
                inst_list.splice(region_end, inst_list, cur_it, next_it);
            }
        }
    }
}

void RunRegisterPressureScheduleV2(IR::Program& program) {
    const size_t n_blocks{program.blocks.size()};
    if (n_blocks == 0) {
        return;
    }

    bool any_mem_write{program.info.stores_global_memory};
    if (!any_mem_write) {
        for (const auto& d : program.info.storage_buffers_descriptors) {
            if (d.is_written) {
                any_mem_write = true;
                break;
            }
        }
    }
    if (!any_mem_write && program.stage == Stage::VertexB) {
        for (const IR::Block* const blk : program.blocks) {
            for (const IR::Inst& inst : blk->Instructions()) {
                if (IsMemWriteOrAtomicOpcode(inst.GetOpcode())) {
                    any_mem_write = true;
                    break;
                }
            }
            if (any_mem_write) {
                break;
            }
        }
    }
    const bool allow_set_attr{program.stage == Stage::VertexB && !any_mem_write};
    bool has_isbe_read_output{false};
    if (program.stage == Stage::Mesh && Shader::W86MeshDirectPack2Enabled() && !any_mem_write) {
        for (const IR::Block* const blk : program.blocks) {
            for (const IR::Inst& inst : blk->Instructions()) {
                if (inst.GetOpcode() == IR::Opcode::IsbeReadOutput) {
                    has_isbe_read_output = true;
                    break;
                }
            }
            if (has_isbe_read_output) {
                break;
            }
        }
    }
    const bool allow_mesh_isbe{Shader::W86MeshDirectPack2Enabled() &&
                               program.stage == Stage::Mesh && !any_mem_write &&
                               !has_isbe_read_output};
    bool any_img_written{false};
    for (const auto& d : program.info.image_descriptors) {
        if (d.is_written) {
            any_img_written = true;
            break;
        }
    }
    if (!any_img_written) {
        for (const auto& d : program.info.image_buffer_descriptors) {
            if (d.is_written) {
                any_img_written = true;
                break;
            }
        }
    }
    const bool w84_sink_sched{
        Shader::W84SinkAffinitySchedEnabled() &&
        (program.stage == Stage::VertexB || program.stage == Stage::Fragment ||
         (Shader::W86MeshDirectPack2Enabled() &&
          (program.stage == Stage::Mesh || program.stage == Stage::Compute)))};

    // Assign dense value IDs to all instructions in the program.
    std::unordered_map<const IR::Block*, u32> blk_idx;
    blk_idx.reserve(n_blocks * 2);
    std::unordered_map<const IR::Inst*, u32> val_id;
    std::vector<u32> val_width;
    for (size_t b = 0; b < n_blocks; ++b) {
        blk_idx.emplace(program.blocks[b], static_cast<u32>(b));
        for (const IR::Inst& inst : program.blocks[b]->Instructions()) {
            const u32 w{ScalarWidth(inst)};
            if (w > 0) {
                val_id.emplace(&inst, static_cast<u32>(val_width.size()));
                val_width.push_back(w);
            }
        }
    }
    const size_t n_vals{val_width.size()};
    if (n_vals == 0) {
        return;
    }
    if (RegisterPressureScheduleTooLarge(n_blocks, n_vals)) {
        return;   // (an optional pass: skipped for this program rather than asking for a block the heap cannot map)
    }

    // Build per-block defs, uses, phi_live_out, and CFG syntax condition seeds.
    std::vector<BitSet> blk_defs(n_blocks, BitSet(n_vals));
    std::vector<BitSet> blk_uses(n_blocks, BitSet(n_vals));
    std::vector<BitSet> blk_live_out_seed(n_blocks, BitSet(n_vals));

    for (size_t b = 0; b < n_blocks; ++b) {
        const IR::Block& blk{*program.blocks[b]};
        for (const IR::Inst& inst : blk.Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::Phi) {
                const size_t nargs{inst.NumArgs()};
                for (size_t k = 0; k < nargs; ++k) {
                    const IR::Value resolved{inst.Arg(k).Resolve()};
                    if (resolved.IsImmediate()) {
                        continue;
                    }
                    const auto vit{val_id.find(resolved.Inst())};
                    const auto pit{blk_idx.find(inst.PhiBlock(k))};
                    if (vit != val_id.end() && pit != blk_idx.end()) {
                        blk_live_out_seed[pit->second].Set(vit->second);
                    }
                }
            } else {
                const size_t nargs{inst.NumArgs()};
                for (size_t k = 0; k < nargs; ++k) {
                    const IR::Value resolved{inst.Arg(k).Resolve()};
                    if (resolved.IsImmediate()) {
                        continue;
                    }
                    const auto vit{val_id.find(resolved.Inst())};
                    if (vit != val_id.end() && !blk_defs[b].Test(vit->second)) {
                        blk_uses[b].Set(vit->second);
                    }
                }
            }
            if (const auto vit = val_id.find(&inst); vit != val_id.end()) {
                blk_defs[b].Set(vit->second);
            }
        }
    }

    // Mark structured control-flow conditions live at the exit of their preceding block.
    {
        const IR::Block* last_blk{nullptr};
        for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
            if (node.type == IR::AbstractSyntaxNode::Type::Block) {
                last_blk = node.data.block;
                continue;
            }
            IR::Value cond;
            if (node.type == IR::AbstractSyntaxNode::Type::If) {
                cond = node.data.if_node.cond;
            } else if (node.type == IR::AbstractSyntaxNode::Type::Break) {
                cond = node.data.break_node.cond;
            } else if (node.type == IR::AbstractSyntaxNode::Type::Repeat) {
                cond = node.data.repeat.cond;
            } else {
                continue;
            }
            if (last_blk && !cond.IsEmpty()) {
                if (const IR::Inst* const ci = cond.Resolve().TryInstRecursive()) {
                    const auto vit{val_id.find(ci)};
                    const auto bit{blk_idx.find(last_blk)};
                    if (vit != val_id.end() && bit != blk_idx.end()) {
                        blk_live_out_seed[bit->second].Set(vit->second);
                    }
                }
            }
        }
    }

    // Iterative backward CFG dataflow for exact live_in / live_out.
    std::vector<BitSet> live_in(n_blocks, BitSet(n_vals));
    std::vector<BitSet> live_out(n_blocks, BitSet(n_vals));
    for (size_t b = 0; b < n_blocks; ++b) {
        live_out[b] = blk_live_out_seed[b];
        live_in[b] = blk_uses[b];
    }
    bool changed{true};
    while (changed) {
        changed = false;
        for (size_t bi = n_blocks; bi-- > 0;) {
            for (const IR::Block* const succ : program.blocks[bi]->ImmSuccessors()) {
                if (const auto sit = blk_idx.find(succ); sit != blk_idx.end()) {
                    if (live_out[bi].OrWith(live_in[sit->second])) {
                        changed = true;
                    }
                }
            }
            for (size_t w = 0; w < live_in[bi].words.size(); ++w) {
                const u64 nw{blk_uses[bi].words[w] |
                             (live_out[bi].words[w] & ~blk_defs[bi].words[w])};
                if (nw != live_in[bi].words[w]) {
                    live_in[bi].words[w] = nw;
                    changed = true;
                }
            }
        }
    }

    // Partition each block into regions of atomic ScheduleUnits, then schedule backward with exact live_after.
    struct RegionSpan {
        std::vector<ScheduleUnit> units;
        IR::Block::iterator region_end;
        std::vector<const IR::Inst*> trailing_anchors;
    };

    for (size_t b = 0; b < n_blocks; ++b) {
        IR::Block& block{*program.blocks[b]};
        auto& insts{block.Instructions()};
        if (insts.size() < 4) {
            continue;
        }
        std::vector<RegionSpan> regions;
        std::vector<const IR::Inst*> pending_anchors;
        auto it{insts.begin()};
        while (it != insts.end()) {
            // Try to form a movable ScheduleUnit at `it`.
            const auto try_form_unit = [&](IR::Block::iterator cur,
                                           ScheduleUnit& out_unit) -> IR::Block::iterator {
                if (!IsMovableBaseV2(*cur, allow_set_attr, allow_mesh_isbe, program.stage,
                                     any_img_written)) {
                    return cur;
                }
                out_unit.insts.clear();
                out_unit.insts.push_back(&*cur);
                auto next_it{std::next(cur)};
                if (cur->HasAssociatedPseudoOperation()) {
                    while (next_it != insts.end() && IsCcPseudoOpcode(next_it->GetOpcode()) &&
                           !next_it->Arg(0).IsImmediate() && next_it->Arg(0).Inst() == &*cur) {
                        out_unit.insts.push_back(&*next_it);
                        ++next_it;
                    }
                    // Verify every associated .CC pseudo-op of `*cur` is in our adjacent bundle.
                    const IR::Opcode cc_ops[4] = {
                        IR::Opcode::GetZeroFromOp, IR::Opcode::GetSignFromOp,
                        IR::Opcode::GetCarryFromOp, IR::Opcode::GetOverflowFromOp};
                    for (const IR::Opcode cop : cc_ops) {
                        const IR::Inst* const assoc{cur->TryGetAssociatedPseudoOperation(cop)};
                        if (assoc && std::find(out_unit.insts.begin(), out_unit.insts.end(),
                                               assoc) == out_unit.insts.end()) {
                            return cur; // Non-adjacent pseudo-op: keep as hard anchor
                        }
                    }
                }
                return next_it;
            };

            ScheduleUnit first_unit;
            auto after_first{try_form_unit(it, first_unit)};
            if (after_first == it) {
                pending_anchors.push_back(&*it);
                ++it;
                continue;
            }
            if (!regions.empty()) {
                regions.back().trailing_anchors = std::move(pending_anchors);
                pending_anchors.clear();
            } else {
                pending_anchors.clear();
            }
            RegionSpan span;
            span.units.push_back(std::move(first_unit));
            it = after_first;
            while (it != insts.end()) {
                ScheduleUnit u;
                auto after_u{try_form_unit(it, u)};
                if (after_u == it) {
                    break;
                }
                span.units.push_back(std::move(u));
                it = after_u;
            }
            span.region_end = it;
            regions.push_back(std::move(span));
        }
        if (regions.empty()) {
            continue;
        }
        regions.back().trailing_anchors = std::move(pending_anchors);

        BitSet live_after{live_out[b]};
        const auto step_back_inst = [&](const IR::Inst* inst) {
            if (const auto vit = val_id.find(inst); vit != val_id.end()) {
                live_after.Clear(vit->second);
            }
            if (inst->GetOpcode() == IR::Opcode::Phi) {
                return;
            }
            const size_t nargs{inst->NumArgs()};
            for (size_t k = 0; k < nargs; ++k) {
                const IR::Value resolved{inst->Arg(k).Resolve()};
                if (resolved.IsImmediate()) {
                    continue;
                }
                if (const auto vit = val_id.find(resolved.Inst()); vit != val_id.end()) {
                    live_after.Set(vit->second);
                }
            }
        };

        for (size_t ri = regions.size(); ri-- > 0;) {
            const auto& anchors{regions[ri].trailing_anchors};
            for (size_t ai = anchors.size(); ai-- > 0;) {
                step_back_inst(anchors[ai]);
            }
            const BitSet live_after_region{live_after};
            for (size_t ui = regions[ri].units.size(); ui-- > 0;) {
                const auto& uinsts{regions[ri].units[ui].insts};
                for (size_t ii = uinsts.size(); ii-- > 0;) {
                    step_back_inst(uinsts[ii]);
                }
            }
            ScheduleRegionV2(block, regions[ri].units, regions[ri].region_end, live_after_region,
                             val_id, val_width, allow_set_attr, allow_mesh_isbe, w84_sink_sched);
        }
    }
}

} // namespace

[[maybe_unused]] static bool IsPureCbufOrImmCondTree(const IR::Value& raw_val, u32 depth = 0U) {
    if (depth > 10U) {
        return false;
    }
    const IR::Value val{raw_val.Resolve()};
    if (val.IsEmpty() || val.IsImmediate()) {
        return true;
    }
    const IR::Inst* const inst{val.TryInstRecursive()};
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
        return inst->AreAllArgsImmediates();
    case IR::Opcode::IEqual:
    case IR::Opcode::INotEqual:
    case IR::Opcode::SLessThan:
    case IR::Opcode::SLessThanEqual:
    case IR::Opcode::SGreaterThan:
    case IR::Opcode::SGreaterThanEqual:
    case IR::Opcode::ULessThan:
    case IR::Opcode::ULessThanEqual:
    case IR::Opcode::UGreaterThan:
    case IR::Opcode::UGreaterThanEqual:
    case IR::Opcode::FPOrdEqual32:
    case IR::Opcode::FPOrdNotEqual32:
    case IR::Opcode::FPOrdLessThan32:
    case IR::Opcode::FPOrdGreaterThan32:
    case IR::Opcode::FPOrdLessThanEqual32:
    case IR::Opcode::FPOrdGreaterThanEqual32:
    case IR::Opcode::LogicalAnd:
    case IR::Opcode::LogicalOr:
    case IR::Opcode::LogicalXor:
    case IR::Opcode::LogicalNot:
    case IR::Opcode::BitwiseAnd32:
    case IR::Opcode::BitwiseOr32:
    case IR::Opcode::BitwiseXor32:
    case IR::Opcode::BitwiseNot32:
    case IR::Opcode::ShiftLeftLogical32:
    case IR::Opcode::ShiftRightLogical32:
    case IR::Opcode::BitFieldUExtract:
    case IR::Opcode::IAdd32:
    case IR::Opcode::ISub32:
    case IR::Opcode::SelectU1:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectF32:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastF32U32:
        for (size_t k = 0; k < inst->NumArgs(); ++k) {
            if (!IsPureCbufOrImmCondTree(inst->Arg(k), depth + 1U)) {
                return false;
            }
        }
        return true;
    default:
        return false;
    }
}

static bool IsDirectUvSampleBarrier(IR::Opcode op) noexcept {
    return op == IR::Opcode::DemoteToHelperInvocation ||
           op == IR::Opcode::ImageWrite || op == IR::Opcode::BindlessImageWrite ||
           op == IR::Opcode::BoundImageWrite || op == IR::Opcode::Barrier ||
           op == IR::Opcode::WorkgroupMemoryBarrier || op == IR::Opcode::SubgroupBarrier ||
           op == IR::Opcode::DeviceMemoryBarrier;
}

void HoistFragmentDirectUvSamplesPass(IR::Program& program) {
    if (program.stage != Stage::Fragment || program.blocks.empty()) {
        return;
    }
    const bool w86_diamond_hoist{Shader::W86FsPhiSinkHoistEnabled()};
    const bool w88_persp_hoist{Shader::W88GuardedLoopOptEnabled()};
    const bool w90_fs_hoist{Shader::W90FullscreenFuseEnabled()};
    const u32 sample_cap{(w88_persp_hoist || w90_fs_hoist) ? 16U : (w86_diamond_hoist ? 8U : 4U)};

    IR::Block& entry{*program.blocks.front()};
    auto& entry_insts{entry.Instructions()};
    auto hoist_pos{entry_insts.begin()};
    while (hoist_pos != entry_insts.end() && hoist_pos->GetOpcode() == IR::Opcode::Phi) {
        ++hoist_pos;
    }

    // Collect top-level blocks reachable from entry across pure uniform cbuf If-diamonds
    // (no Loop/Return/Break/Demote/ImageWrite/Barrier in any intervening block).
    std::vector<IR::Block*> scan_blocks;
    if ((w86_diamond_hoist || w88_persp_hoist) && !program.syntax_list.empty()) {
        u32 if_depth{0U};
        bool stopped{false};
        for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
            if (stopped) {
                break;
            }
            switch (node.type) {
            case IR::AbstractSyntaxNode::Type::Block:
                if (!node.data.block) {
                    break;
                }
                if (if_depth == 0U) {
                    scan_blocks.push_back(node.data.block);
                    for (const IR::Inst& inst : node.data.block->Instructions()) {
                        if (IsDirectUvSampleBarrier(inst.GetOpcode())) {
                            stopped = true;
                            break;
                        }
                    }
                } else {
                    for (const IR::Inst& inst : node.data.block->Instructions()) {
                        if (IsDirectUvSampleBarrier(inst.GetOpcode())) {
                            stopped = true;
                            break;
                        }
                    }
                }
                break;
            case IR::AbstractSyntaxNode::Type::If:
                // Any demote-free, side-effect-free, return/break-free diamond unconditionally
                // reconverges to if_depth == 0, so post-diamond top-level blocks execute for every
                // live fragment just like entry.
                ++if_depth;
                break;
            case IR::AbstractSyntaxNode::Type::EndIf:
                if (if_depth > 0U) {
                    --if_depth;
                }
                break;
            case IR::AbstractSyntaxNode::Type::Loop:
            case IR::AbstractSyntaxNode::Type::Repeat:
            case IR::AbstractSyntaxNode::Type::Break:
            case IR::AbstractSyntaxNode::Type::Return:
                stopped = true;
                break;
            default:
                break;
            }
        }
    }
    if (scan_blocks.empty()) {
        scan_blocks.push_back(&entry);
    }

    std::unordered_map<const IR::Inst*, IR::Block*> inst_owner;
    for (IR::Block* const blk : scan_blocks) {
        for (const IR::Inst& inst : blk->Instructions()) {
            inst_owner.emplace(&inst, blk);
        }
    }

    std::unordered_set<const IR::Inst*> already_hoisted;
    u32 hoisted_samples{0U};
    u32 diamond_hoisted{0U};
    u32 persp_hoisted{0U};
    u32 lod0_hoisted{0U};
    std::vector<IR::Inst*> to_hoist;
    const auto is_persp_uv_op = [w90_fs_hoist](IR::Opcode op) noexcept -> bool {
        switch (op) {
        case IR::Opcode::GetAttribute:
        case IR::Opcode::GetCbufU8:
        case IR::Opcode::GetCbufS8:
        case IR::Opcode::GetCbufU16:
        case IR::Opcode::GetCbufS16:
        case IR::Opcode::GetCbufU32:
        case IR::Opcode::GetCbufF32:
        case IR::Opcode::GetCbufU32x2:
        case IR::Opcode::GetCbufU32x4:
        case IR::Opcode::BitCastF32U32:
        case IR::Opcode::BitCastU32F32:
        case IR::Opcode::CompositeExtractF32x2:
        case IR::Opcode::CompositeExtractF32x3:
        case IR::Opcode::CompositeExtractF32x4:
        case IR::Opcode::CompositeExtractU32x2:
        case IR::Opcode::CompositeExtractU32x3:
        case IR::Opcode::CompositeExtractU32x4:
        case IR::Opcode::CompositeConstructF32x2:
        case IR::Opcode::CompositeConstructF32x3:
        case IR::Opcode::CompositeConstructF32x4:
        case IR::Opcode::FPRecip32:
        case IR::Opcode::FPMul32:
        case IR::Opcode::FPAdd32:
        case IR::Opcode::FPFma32:
        case IR::Opcode::FPAbs32:
        case IR::Opcode::FPNeg32:
            return true;
        case IR::Opcode::ConvertS32F32:
        case IR::Opcode::ConvertU32F32:
        case IR::Opcode::BitFieldUExtract:
        case IR::Opcode::BitFieldSExtract:
        case IR::Opcode::IAdd32:
        case IR::Opcode::ISub32:
        case IR::Opcode::IMul32:
        case IR::Opcode::ShiftRightLogical32:
        case IR::Opcode::ShiftLeftLogical32:
        case IR::Opcode::BitwiseAnd32:
        case IR::Opcode::CompositeConstructU32x2:
        case IR::Opcode::CompositeConstructU32x3:
        case IR::Opcode::CompositeConstructU32x4:
            return w90_fs_hoist;
        default:
            return false;
        }
    };
    for (IR::Block* const blk : scan_blocks) {
        if (hoisted_samples >= sample_cap) {
            break;
        }
        auto& insts{blk->Instructions()};
        auto start_it{insts.begin()};
        while (start_it != insts.end() && start_it->GetOpcode() == IR::Opcode::Phi) {
            ++start_it;
        }
        for (auto it = start_it; it != insts.end() && hoisted_samples < sample_cap; ++it) {
            const IR::Opcode op{it->GetOpcode()};
            if (IsDirectUvSampleBarrier(op)) {
                break;
            }
            const bool is_implicit{op == IR::Opcode::ImageSampleImplicitLod ||
                                   op == IR::Opcode::BoundImageSampleImplicitLod ||
                                   (w88_persp_hoist && op == IR::Opcode::BindlessImageSampleImplicitLod)};
            const bool is_explicit_lod{w90_fs_hoist &&
                                       (op == IR::Opcode::ImageSampleExplicitLod ||
                                        op == IR::Opcode::BoundImageSampleExplicitLod ||
                                        op == IR::Opcode::BindlessImageSampleExplicitLod)};
            const bool is_image_fetch{w90_fs_hoist &&
                                      (op == IR::Opcode::ImageFetch ||
                                       op == IR::Opcode::BoundImageFetch ||
                                       op == IR::Opcode::BindlessImageFetch)};
            if ((!is_implicit && !is_explicit_lod && !is_image_fetch) ||
                it->HasAssociatedPseudoOperation()) {
                continue;
            }
            // Check all non-coord args are immediate/empty (or Arg(0) is a pure GetCbufU32(imm, imm) handle,
            // and for ExplicitLod Arg(2) is immediate 0.0f or pure GetCbufF32(imm, imm)).
            IR::Inst* handle_cbuf{nullptr};
            IR::Inst* lod_cbuf{nullptr};
            bool non_coord_imm{true};
            for (size_t k = 0; k < it->NumArgs(); ++k) {
                if (k == 1U) {
                    continue;
                }
                const IR::Value r{it->Arg(k).Resolve()};
                if (!r.IsImmediate() && !r.IsEmpty()) {
                    if (k == 0U && (w86_diamond_hoist || w88_persp_hoist || w90_fs_hoist)) {
                        IR::Inst* const h{r.TryInstRecursive()};
                        if (h && inst_owner.contains(h) &&
                            h->GetOpcode() == IR::Opcode::GetCbufU32 && h->AreAllArgsImmediates()) {
                            handle_cbuf = h;
                            continue;
                        }
                    }
                    if (k == 2U && is_explicit_lod) {
                        IR::Inst* const l{r.TryInstRecursive()};
                        if (l && inst_owner.contains(l) &&
                            l->GetOpcode() == IR::Opcode::GetCbufF32 && l->AreAllArgsImmediates()) {
                            lod_cbuf = l;
                            continue;
                        }
                    }
                    non_coord_imm = false;
                    break;
                } else if (k == 2U && is_explicit_lod && !r.IsEmpty() && r.IsImmediate()) {
                    if (r.Type() != IR::Type::F32 || r.F32() != 0.0f) {
                        non_coord_imm = false;
                        break;
                    }
                } else if (k == 3U && is_image_fetch && !r.IsEmpty() && r.IsImmediate()) {
                    if (r.Type() != IR::Type::U32 || r.U32() != 0U) {
                        non_coord_imm = false;
                        break;
                    }
                }
            }
            if (!non_coord_imm) {
                continue;
            }
            IR::Inst* const coord{it->Arg(1).Resolve().TryInstRecursive()};
            if (!coord || !inst_owner.contains(coord)) {
                continue;
            }
            bool matched_direct{false};
            if (coord->GetOpcode() == IR::Opcode::CompositeConstructF32x2) {
                IR::Inst* const u_attr{coord->Arg(0).Resolve().TryInstRecursive()};
                IR::Inst* const v_attr{coord->Arg(1).Resolve().TryInstRecursive()};
                if (u_attr && v_attr && inst_owner.contains(u_attr) && inst_owner.contains(v_attr) &&
                    u_attr->GetOpcode() == IR::Opcode::GetAttribute &&
                    v_attr->GetOpcode() == IR::Opcode::GetAttribute &&
                    u_attr->Arg(0).IsImmediate() && v_attr->Arg(0).IsImmediate()) {
                    const IR::Attribute au{u_attr->Arg(0).Attribute()};
                    const IR::Attribute av{v_attr->Arg(0).Attribute()};
                    if (IR::IsGeneric(au) && IR::IsGeneric(av) &&
                        IR::GenericAttributeIndex(au) == IR::GenericAttributeIndex(av) &&
                        IR::GenericAttributeElement(au) + 1U == IR::GenericAttributeElement(av) &&
                        (u_attr->NumArgs() <= 1U || u_attr->Arg(1).IsEmpty() ||
                         u_attr->Arg(1).IsImmediate()) &&
                        (v_attr->NumArgs() <= 1U || v_attr->Arg(1).IsEmpty() ||
                         v_attr->Arg(1).IsImmediate())) {
                        if (handle_cbuf) {
                            to_hoist.push_back(handle_cbuf);
                        }
                        if (lod_cbuf) {
                            to_hoist.push_back(lod_cbuf);
                        }
                        to_hoist.push_back(u_attr);
                        to_hoist.push_back(v_attr);
                        to_hoist.push_back(coord);
                        to_hoist.push_back(&*it);
                        ++hoisted_samples;
                        if (is_explicit_lod || is_image_fetch) {
                            ++lod0_hoisted;
                        }
                        if (blk != &entry || handle_cbuf != nullptr || hoisted_samples > 4U) {
                            ++diamond_hoisted;
                        }
                        matched_direct = true;
                    }
                }
            }
            if (!matched_direct && (w88_persp_hoist || w90_fs_hoist)) {
                std::vector<IR::Inst*> slice;
                std::unordered_set<const IR::Inst*> seen;
                bool has_attr{false};
                auto collect_slice = [&](auto&& self, const IR::Value& v, int depth) -> bool {
                    const IR::Value r{v.Resolve()};
                    if (r.IsEmpty() || r.IsImmediate()) {
                        return true;
                    }
                    IR::Inst* const inst{r.TryInstRecursive()};
                    if (!inst || !inst_owner.contains(inst) ||
                        inst->HasAssociatedPseudoOperation()) {
                        return false;
                    }
                    if (seen.contains(inst)) {
                        return true;
                    }
                    const IR::Opcode sop{inst->GetOpcode()};
                    if (!is_persp_uv_op(sop) || depth <= 0 || slice.size() >= 10U) {
                        return false;
                    }
                    if (sop == IR::Opcode::GetAttribute) {
                        has_attr = true;
                        for (size_t k = 0; k < inst->NumArgs(); ++k) {
                            if (!inst->Arg(k).IsEmpty() && !inst->Arg(k).IsImmediate()) {
                                return false;
                            }
                        }
                    } else if (sop == IR::Opcode::GetCbufU8 || sop == IR::Opcode::GetCbufS8 ||
                               sop == IR::Opcode::GetCbufU16 || sop == IR::Opcode::GetCbufS16 ||
                               sop == IR::Opcode::GetCbufU32 || sop == IR::Opcode::GetCbufF32 ||
                               sop == IR::Opcode::GetCbufU32x2 || sop == IR::Opcode::GetCbufU32x4) {
                        if (!inst->AreAllArgsImmediates()) {
                            return false;
                        }
                    } else {
                        for (size_t k = 0; k < inst->NumArgs(); ++k) {
                            if (!self(self, inst->Arg(k), depth - 1)) {
                                return false;
                            }
                        }
                    }
                    if (slice.size() >= 10U) {
                        return false;
                    }
                    seen.insert(inst);
                    slice.push_back(inst);
                    return true;
                };
                if (collect_slice(collect_slice, IR::Value{coord}, 6) && has_attr) {
                    if (handle_cbuf) {
                        to_hoist.push_back(handle_cbuf);
                    }
                    if (lod_cbuf) {
                        to_hoist.push_back(lod_cbuf);
                    }
                    for (IR::Inst* const s : slice) {
                        to_hoist.push_back(s);
                    }
                    to_hoist.push_back(&*it);
                    ++hoisted_samples;
                    if (is_explicit_lod || is_image_fetch) {
                        ++lod0_hoisted;
                    } else {
                        ++persp_hoisted;
                    }
                }
            }
        }
    }
    for (IR::Inst* const inst : to_hoist) {
        if (!already_hoisted.insert(inst).second) {
            continue;
        }
        IR::Block* const src_blk{inst_owner[inst]};
        auto& src_insts{src_blk->Instructions()};
        const auto cur_it{IR::Block::InstructionList::s_iterator_to(*inst)};
        if (src_blk != &entry) {
            entry_insts.splice(hoist_pos, src_insts, cur_it, std::next(cur_it));
            inst_owner[inst] = &entry;
        } else if (cur_it != hoist_pos) {
            entry_insts.splice(hoist_pos, entry_insts, cur_it, std::next(cur_it));
        } else {
            ++hoist_pos;
        }
    }
    if (hoisted_samples > 0U) {
        Shader::GetW82Ir3Stats().tex_pref.fetch_add(hoisted_samples, std::memory_order_relaxed);
    }
    if (diamond_hoisted > 0U) {
        Shader::GetW86S2Stats().fs_diamond_tex_pref.fetch_add(diamond_hoisted,
                                                              std::memory_order_relaxed);
    }
    if (persp_hoisted > 0U) {
        Shader::GetW88Stats().persp_pref.fetch_add(persp_hoisted, std::memory_order_relaxed);
    }
    if (lod0_hoisted > 0U) {
        Shader::GetW90ShaderStats().fs_lod0_pref.fetch_add(lod0_hoisted, std::memory_order_relaxed);
    }
}

void RegisterPressureSchedulePass(IR::Program& program) {
    if (program.stage == Stage::Fragment) {
        Shader::GetW82Ir3Stats().fs_sched.fetch_add(1, std::memory_order_relaxed);
    }
    if (Shader::W82VgprSchedV2Enabled()) {
        RunRegisterPressureScheduleV2(program);
        return;
    }
    for (IR::Block* const block : program.blocks) {
        ScheduleBlock(*block);
    }
}

namespace {

[[nodiscard]] bool IsCsMeshPrefetchLoad(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::LoadGlobal32:
    case IR::Opcode::LoadGlobal64:
    case IR::Opcode::LoadGlobal128:
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadStorageS8:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadStorageS16:
    case IR::Opcode::LoadStorage32:
    case IR::Opcode::LoadStorage64:
    case IR::Opcode::LoadStorage128:
        return true;
    default:
        return false;
    }
}

[[nodiscard]] bool IsPureAddrOp(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::IAdd32:
    case IR::Opcode::IAdd64:
    case IR::Opcode::ISub32:
    case IR::Opcode::ISub64:
    case IR::Opcode::IMul32:
    case IR::Opcode::ShiftLeftLogical32:
    case IR::Opcode::ShiftLeftLogical64:
    case IR::Opcode::ShiftRightLogical32:
    case IR::Opcode::ShiftRightLogical64:
    case IR::Opcode::ShiftRightArithmetic32:
    case IR::Opcode::BitwiseAnd32:
    case IR::Opcode::BitwiseOr32:
    case IR::Opcode::BitwiseXor32:
    case IR::Opcode::BitFieldUExtract:
    case IR::Opcode::BitFieldSExtract:
    case IR::Opcode::BitFieldInsert:
    case IR::Opcode::PackUint2x32:
    case IR::Opcode::UnpackUint2x32:
    case IR::Opcode::CompositeConstructU32x2:
    case IR::Opcode::CompositeExtractU32x2:
    case IR::Opcode::CompositeExtractU32x3:
    case IR::Opcode::CompositeExtractU32x4:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufU32x2:
        return true;
    default:
        return false;
    }
}

} // namespace

void BatchCsMeshMemoryLoadsPass(IR::Program& program) {
    if (!Shader::W84cCsLoadPrefetchEnabled() ||
        (program.stage != Stage::Compute && program.stage != Stage::Mesh)) {
        return;
    }
    const size_t n_blocks{program.blocks.size()};
    if (n_blocks == 0) {
        return;
    }

    std::unordered_map<const IR::Block*, u32> blk_idx;
    blk_idx.reserve(n_blocks * 2);
    std::unordered_map<const IR::Inst*, u32> val_id;
    std::vector<u32> val_width;
    for (size_t b = 0; b < n_blocks; ++b) {
        blk_idx.emplace(program.blocks[b], static_cast<u32>(b));
        for (const IR::Inst& inst : program.blocks[b]->Instructions()) {
            const u32 w{ScalarWidth(inst)};
            if (w > 0) {
                val_id.emplace(&inst, static_cast<u32>(val_width.size()));
                val_width.push_back(w);
            }
        }
    }
    const size_t n_vals{val_width.size()};
    if (n_vals == 0) {
        return;
    }
    if (RegisterPressureScheduleTooLarge(n_blocks, n_vals)) {
        return;   // (an optional pass: skipped for this program rather than asking for a block the heap cannot map)
    }

    std::vector<BitSet> blk_defs(n_blocks, BitSet(n_vals));
    std::vector<BitSet> blk_uses(n_blocks, BitSet(n_vals));
    std::vector<BitSet> blk_live_out_seed(n_blocks, BitSet(n_vals));
    for (size_t b = 0; b < n_blocks; ++b) {
        const IR::Block& blk{*program.blocks[b]};
        for (const IR::Inst& inst : blk.Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::Phi) {
                const size_t nargs{inst.NumArgs()};
                for (size_t k = 0; k < nargs; ++k) {
                    const IR::Value resolved{inst.Arg(k).Resolve()};
                    if (resolved.IsImmediate()) continue;
                    const auto vit{val_id.find(resolved.Inst())};
                    const auto pit{blk_idx.find(inst.PhiBlock(k))};
                    if (vit != val_id.end() && pit != blk_idx.end()) {
                        blk_live_out_seed[pit->second].Set(vit->second);
                    }
                }
            } else {
                const size_t nargs{inst.NumArgs()};
                for (size_t k = 0; k < nargs; ++k) {
                    const IR::Value resolved{inst.Arg(k).Resolve()};
                    if (resolved.IsImmediate()) continue;
                    const auto vit{val_id.find(resolved.Inst())};
                    if (vit != val_id.end() && !blk_defs[b].Test(vit->second)) {
                        blk_uses[b].Set(vit->second);
                    }
                }
            }
            if (const auto vit = val_id.find(&inst); vit != val_id.end()) {
                blk_defs[b].Set(vit->second);
            }
        }
    }
    {
        const IR::Block* last_blk{nullptr};
        for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
            if (node.type == IR::AbstractSyntaxNode::Type::Block) {
                last_blk = node.data.block;
                continue;
            }
            IR::Value cond;
            if (node.type == IR::AbstractSyntaxNode::Type::If) {
                cond = node.data.if_node.cond;
            } else if (node.type == IR::AbstractSyntaxNode::Type::Break) {
                cond = node.data.break_node.cond;
            } else if (node.type == IR::AbstractSyntaxNode::Type::Repeat) {
                cond = node.data.repeat.cond;
            } else {
                continue;
            }
            if (last_blk && !cond.IsEmpty()) {
                if (const IR::Inst* const ci = cond.Resolve().TryInstRecursive()) {
                    const auto vit{val_id.find(ci)};
                    const auto bit{blk_idx.find(last_blk)};
                    if (vit != val_id.end() && bit != blk_idx.end()) {
                        blk_live_out_seed[bit->second].Set(vit->second);
                    }
                }
            }
        }
    }

    std::vector<BitSet> live_in(n_blocks, BitSet(n_vals));
    std::vector<BitSet> live_out(n_blocks, BitSet(n_vals));
    for (size_t b = 0; b < n_blocks; ++b) {
        live_out[b] = blk_live_out_seed[b];
        live_in[b] = blk_uses[b];
    }
    bool changed{true};
    while (changed) {
        changed = false;
        for (size_t bi = n_blocks; bi-- > 0;) {
            for (const IR::Block* const succ : program.blocks[bi]->ImmSuccessors()) {
                if (const auto sit = blk_idx.find(succ); sit != blk_idx.end()) {
                    if (live_out[bi].OrWith(live_in[sit->second])) {
                        changed = true;
                    }
                }
            }
            for (size_t w = 0; w < live_in[bi].words.size(); ++w) {
                const u64 nw{blk_uses[bi].words[w] |
                             (live_out[bi].words[w] & ~blk_defs[bi].words[w])};
                if (nw != live_in[bi].words[w]) {
                    live_in[bi].words[w] = nw;
                    changed = true;
                }
            }
        }
    }

    // Compute exact post-ScheduleV2 per-block live scalar curves and program peak.
    u32 program_peak_scalars{0U};
    std::vector<std::vector<u32>> blk_live_scalars(n_blocks);
    for (size_t b = 0; b < n_blocks; ++b) {
        IR::Block& blk{*program.blocks[b]};
        std::vector<const IR::Inst*> insts;
        for (const IR::Inst& inst : blk.Instructions()) {
            insts.push_back(&inst);
        }
        auto& curve = blk_live_scalars[b];
        curve.resize(insts.size(), 0U);
        BitSet live{live_out[b]};
        u32 cur_scalars{0U};
        for (size_t v = 0; v < n_vals; ++v) {
            if (live.Test(v)) {
                cur_scalars += val_width[v];
            }
        }
        if (cur_scalars > program_peak_scalars) {
            program_peak_scalars = cur_scalars;
        }
        for (size_t idx = insts.size(); idx-- > 0;) {
            const IR::Inst* const inst{insts[idx]};
            if (const auto vit = val_id.find(inst); vit != val_id.end()) {
                if (live.Test(vit->second)) {
                    live.Clear(vit->second);
                    cur_scalars -= val_width[vit->second];
                }
            }
            if (inst->GetOpcode() != IR::Opcode::Phi) {
                const size_t nargs{inst->NumArgs()};
                for (size_t k = 0; k < nargs; ++k) {
                    const IR::Value resolved{inst->Arg(k).Resolve()};
                    if (resolved.IsImmediate()) continue;
                    if (const auto vit = val_id.find(resolved.Inst()); vit != val_id.end()) {
                        if (!live.Test(vit->second)) {
                            live.Set(vit->second);
                            cur_scalars += val_width[vit->second];
                        }
                    }
                }
            }
            curve[idx] = cur_scalars;
            if (cur_scalars > program_peak_scalars) {
                program_peak_scalars = cur_scalars;
            }
        }
    }

    const u32 cliff_cap = (program_peak_scalars <= 88U)
                              ? 88U
                              : ((program_peak_scalars <= 118U) ? 118U : 168U);
    constexpr u32 kMaxBurstLoads = 6U;
    constexpr size_t kMaxSpan = 64U;
    constexpr size_t kMaxAddrOps = 5U;
    u64 hoisted_total{0U};

    for (size_t b = 0; b < n_blocks; ++b) {
        IR::Block& blk{*program.blocks[b]};
        auto& blk_insts = blk.Instructions();
        std::vector<IR::Inst*> insts;
        for (IR::Inst& inst : blk_insts) {
            insts.push_back(&inst);
        }
        const size_t n{insts.size()};
        if (n < 4) continue;

        auto& curve = blk_live_scalars[b];
        std::unordered_map<const IR::Inst*, size_t> pos_map;
        pos_map.reserve(n * 2);
        std::vector<size_t> first_use(n, std::numeric_limits<size_t>::max());
        for (size_t i = 0; i < n; ++i) {
            pos_map.emplace(insts[i], i);
        }
        for (size_t i = 0; i < n; ++i) {
            const IR::Inst* const inst{insts[i]};
            if (inst->GetOpcode() == IR::Opcode::Phi) continue;
            const size_t nargs{inst->NumArgs()};
            for (size_t k = 0; k < nargs; ++k) {
                const IR::Value resolved{inst->Arg(k).Resolve()};
                if (resolved.IsImmediate()) continue;
                if (const auto pit = pos_map.find(resolved.Inst()); pit != pos_map.end()) {
                    if (i < first_use[pit->second]) {
                        first_use[pit->second] = i;
                    }
                }
            }
        }

        auto is_slice_barrier = [](const IR::Inst& inst) noexcept {
            if (inst.GetOpcode() == IR::Opcode::Phi) return true;
            if (inst.IsPseudoInstruction() || inst.HasAssociatedPseudoOperation()) return true;
            return !IsPureMovableOpcode(inst.GetOpcode());
        };

        size_t slice_start{0};
        while (slice_start < n) {
            while (slice_start < n && is_slice_barrier(*insts[slice_start])) {
                ++slice_start;
            }
            size_t slice_end{slice_start};
            while (slice_end < n && !is_slice_barrier(*insts[slice_end])) {
                ++slice_end;
            }
            if (slice_end - slice_start >= 4) {
                size_t burst_pos{slice_start};
                u32 burst_count{0U};
                for (size_t i = slice_start; i < slice_end; ++i) {
                    IR::Inst* const load_inst{insts[i]};
                    if (!IsCsMeshPrefetchLoad(load_inst->GetOpcode())) continue;
                    const size_t fu{first_use[i]};
                    if (fu == std::numeric_limits<size_t>::max() || fu < i || (fu - i) > 3U) {
                        continue;
                    }

                    // Collect a dependency-closed mini-chain [addr_alu..., load_inst] (<= kMaxAddrOps).
                    std::vector<size_t> chain_indices;
                    chain_indices.push_back(i);
                    std::unordered_set<size_t> in_chain;
                    in_chain.insert(i);
                    bool chain_ok{true};
                    for (size_t ci = 0; ci < chain_indices.size() && chain_ok; ++ci) {
                        const IR::Inst* const cur{insts[chain_indices[ci]]};
                        const size_t nargs{cur->NumArgs()};
                        for (size_t k = 0; k < nargs; ++k) {
                            const IR::Value resolved{cur->Arg(k).Resolve()};
                            if (resolved.IsImmediate()) continue;
                            const auto pit{pos_map.find(resolved.Inst())};
                            if (pit == pos_map.end()) continue;
                            const size_t dep_idx{pit->second};
                            if (dep_idx < slice_start || dep_idx >= i) continue;
                            if (in_chain.contains(dep_idx)) continue;
                            const IR::Inst* const dep_inst{insts[dep_idx]};
                            if (IsPureAddrOp(dep_inst->GetOpcode()) &&
                                !dep_inst->HasAssociatedPseudoOperation() &&
                                !dep_inst->IsPseudoInstruction() &&
                                dep_inst->UseCount() == 1U &&
                                chain_indices.size() <= kMaxAddrOps) {
                                in_chain.insert(dep_idx);
                                chain_indices.push_back(dep_idx);
                            }
                        }
                    }
                    std::sort(chain_indices.begin(), chain_indices.end());

                    // Compute earliest legal position min_pos after all external operands in slice.
                    size_t min_pos{slice_start};
                    for (const size_t idx : chain_indices) {
                        const IR::Inst* const cur{insts[idx]};
                        const size_t nargs{cur->NumArgs()};
                        for (size_t k = 0; k < nargs; ++k) {
                            const IR::Value resolved{cur->Arg(k).Resolve()};
                            if (resolved.IsImmediate()) continue;
                            const auto pit{pos_map.find(resolved.Inst())};
                            if (pit == pos_map.end()) continue;
                            const size_t dep_idx{pit->second};
                            if (dep_idx >= slice_start && dep_idx < slice_end && !in_chain.contains(dep_idx)) {
                                if (dep_idx + 1U > min_pos) {
                                    min_pos = dep_idx + 1U;
                                }
                            }
                        }
                    }

                    size_t cand_pos{min_pos};
                    if (burst_count > 0U && burst_count < kMaxBurstLoads && burst_pos >= min_pos &&
                        burst_pos < i) {
                        cand_pos = burst_pos;
                    }
                    if (cand_pos >= i || (i - cand_pos) > kMaxSpan) {
                        continue;
                    }
                    // Ensure all chain elements are at or after cand_pos.
                    if (chain_indices.front() < cand_pos) {
                        continue;
                    }

                    const u32 load_w{ScalarWidth(*load_inst)};
                    u32 max_live{0U};
                    for (size_t k = cand_pos; k < i; ++k) {
                        if (curve[k] > max_live) {
                            max_live = curve[k];
                        }
                    }
                    if (max_live + load_w > cliff_cap) {
                        continue;
                    }

                    // Splice chain instructions right before insts[cand_pos] in blk_insts.
                    IR::Inst* const anchor_inst{insts[cand_pos]};
                    auto anchor_it{IR::Block::InstructionList::s_iterator_to(*anchor_inst)};
                    std::vector<IR::Inst*> moved;
                    moved.reserve(chain_indices.size());
                    for (const size_t idx : chain_indices) {
                        moved.push_back(insts[idx]);
                    }
                    for (IR::Inst* const mi : moved) {
                        const auto mi_it{IR::Block::InstructionList::s_iterator_to(*mi)};
                        if (mi_it != anchor_it) {
                            blk_insts.splice(anchor_it, blk_insts, mi_it, std::next(mi_it));
                        } else {
                            ++anchor_it;
                        }
                    }

                    // Rebuild [cand_pos .. i] in insts, pos_map, and curve.
                    std::vector<IR::Inst*> rebuilt;
                    std::vector<u32> rebuilt_curve;
                    rebuilt.reserve(i - cand_pos + 1U);
                    rebuilt_curve.reserve(i - cand_pos + 1U);
                    const u32 base_live = curve[cand_pos];
                    for (IR::Inst* const mi : moved) {
                        rebuilt.push_back(mi);
                        rebuilt_curve.push_back(base_live + load_w);
                    }
                    for (size_t k = cand_pos; k <= i; ++k) {
                        if (!in_chain.contains(k)) {
                            rebuilt.push_back(insts[k]);
                            rebuilt_curve.push_back(curve[k] + load_w);
                        }
                    }
                    for (size_t off = 0; off < rebuilt.size(); ++off) {
                        insts[cand_pos + off] = rebuilt[off];
                        curve[cand_pos + off] = rebuilt_curve[off];
                        pos_map[rebuilt[off]] = cand_pos + off;
                    }

                    burst_pos = cand_pos + moved.size();
                    burst_count = (cand_pos == min_pos && burst_count >= kMaxBurstLoads)
                                      ? 1U
                                      : (burst_count + 1U);
                    if (burst_count >= kMaxBurstLoads) {
                        burst_count = 0U;
                    }
                    ++hoisted_total;
                }
            }
            slice_start = slice_end + 1U;
        }
    }

    if (hoisted_total > 0U) {
        Shader::GetW84cShaderStats().cs_ld_hoisted.fetch_add(hoisted_total, std::memory_order_relaxed);
    }
}

} // namespace Shader::Optimization
