// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <array>
#include <cstdlib>
#include <optional>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"
#include "shader_recompiler/backend/spirv/mma_layout.h"
#include "shader_recompiler/backend/spirv/mma_software.h"

namespace Shader::Backend::SPIRV {
namespace {
Id SubgroupScope(EmitContext& ctx) {
    return ctx.Const(static_cast<u32>(spv::Scope::Subgroup));
}

bool StageSupportsSubgroups(EmitContext& ctx) {
    return ctx.profile.SupportsSubgroupStage(ctx.stage);
}

Id GetThreadId(EmitContext& ctx) {
    if (!StageSupportsSubgroups(ctx)) {
        return ctx.u32_zero_value;
    }
    if (Sirit::ValidId(ctx.subgroup_local_invocation_id_val)) {
        return ctx.subgroup_local_invocation_id_val;
    }
    return ctx.OpLoad(ctx.U32[1], ctx.subgroup_local_invocation_id);
}

Id WarpExtract(EmitContext& ctx, Id value) {
    if (ctx.profile.max_subgroup_size <= 64) {
        const Id hi_half{Sirit::ValidId(ctx.subgroup_hi_half)
                             ? ctx.subgroup_hi_half
                             : ctx.OpINotEqual(ctx.U1,
                                               ctx.OpBitwiseAnd(ctx.U32[1], GetThreadId(ctx),
                                                                ctx.Const(32U)),
                                               ctx.u32_zero_value)};
        return ctx.OpSelect(ctx.U32[1], hi_half, ctx.OpCompositeExtract(ctx.U32[1], value, 1U),
                            ctx.OpCompositeExtract(ctx.U32[1], value, 0U));
    }
    const Id thread_id{GetThreadId(ctx)};
    const Id local_index{ctx.OpShiftRightArithmetic(ctx.U32[1], thread_id, ctx.Const(5U))};
    if (ctx.profile.has_broken_spirv_subgroup_mask_vector_extract_dynamic) {
        const Id c0_sel{ctx.OpSelect(ctx.U32[1], ctx.OpIEqual(ctx.U1, local_index, ctx.Const(0U)),
                                     ctx.OpCompositeExtract(ctx.U32[1], value, 0U), ctx.Const(0U))};
        const Id c1_sel{ctx.OpSelect(ctx.U32[1], ctx.OpIEqual(ctx.U1, local_index, ctx.Const(1U)),
                                     ctx.OpCompositeExtract(ctx.U32[1], value, 1U), ctx.Const(0U))};
        const Id c2_sel{ctx.OpSelect(ctx.U32[1], ctx.OpIEqual(ctx.U1, local_index, ctx.Const(2U)),
                                     ctx.OpCompositeExtract(ctx.U32[1], value, 2U), ctx.Const(0U))};
        const Id c3_sel{ctx.OpSelect(ctx.U32[1], ctx.OpIEqual(ctx.U1, local_index, ctx.Const(3U)),
                                     ctx.OpCompositeExtract(ctx.U32[1], value, 3U), ctx.Const(0U))};
        const Id c0_or_c1{ctx.OpBitwiseOr(ctx.U32[1], c0_sel, c1_sel)};
        const Id c2_or_c3{ctx.OpBitwiseOr(ctx.U32[1], c2_sel, c3_sel)};
        const Id c0_or_c1_or_c2_or_c3{ctx.OpBitwiseOr(ctx.U32[1], c0_or_c1, c2_or_c3)};
        return c0_or_c1_or_c2_or_c3;
    } else {
        return ctx.OpVectorExtractDynamic(ctx.U32[1], value, local_index);
    }
}

Id LoadMask(EmitContext& ctx, Id mask) {
    const Id value{ctx.OpLoad(ctx.U32[4], mask)};
    if (!ctx.profile.warp_size_potentially_larger_than_guest) {
        return ctx.OpCompositeExtract(ctx.U32[1], value, 0U);
    }
    return WarpExtract(ctx, value);
}

void SetInBoundsFlag(IR::Inst* inst, Id result) {
    IR::Inst* const in_bounds{inst->GetAssociatedPseudoOperation(IR::Opcode::GetInBoundsFromOp)};
    if (!in_bounds) {
        return;
    }
    in_bounds->SetDefinition(result);
    in_bounds->Invalidate();
}

Id ComputeMinThreadId(EmitContext& ctx, Id thread_id, Id segmentation_mask) {
    return ctx.OpBitwiseAnd(ctx.U32[1], thread_id, segmentation_mask);
}

Id ComputeMaxThreadId(EmitContext& ctx, Id min_thread_id, Id clamp, Id not_seg_mask) {
    return ctx.OpBitwiseOr(ctx.U32[1], min_thread_id,
                           ctx.OpBitwiseAnd(ctx.U32[1], clamp, not_seg_mask));
}

Id GetMaxThreadId(EmitContext& ctx, Id thread_id, Id clamp, Id segmentation_mask) {
    const Id not_seg_mask{ctx.OpNot(ctx.U32[1], segmentation_mask)};
    const Id min_thread_id{ComputeMinThreadId(ctx, thread_id, segmentation_mask)};
    return ComputeMaxThreadId(ctx, min_thread_id, clamp, not_seg_mask);
}

Id HostThreadId(EmitContext& ctx, Id thread_id) {
    if (!ctx.profile.warp_size_potentially_larger_than_guest) {
        return thread_id;
    }
    const Id partition_base{
        Sirit::ValidId(ctx.subgroup_partition_base)
            ? ctx.subgroup_partition_base
            : ctx.OpBitwiseAnd(ctx.U32[1], GetThreadId(ctx), ctx.Const(~31u))};
    return ctx.OpBitwiseOr(ctx.U32[1], partition_base, thread_id);
}

// W79 MAIN-V4-6: the per-BB lane caches are only reused inside the SPIR-V block they were filled
// in (the per-IR-block clear in emit_spirv.cpp plus this label check).
void ValidateW79LaneCaches(EmitContext& ctx) {
    if (ctx.bb_lane_cache_label.value != ctx.current_spirv_label.value) {
        ctx.bb_guest_lane_cache.clear();
        ctx.bb_host_lane_cache.clear();
        ctx.bb_ballot_cache.clear();
        ctx.bb_first_active_host_lane = Id{};
        ctx.bb_first_lo_lane = Id{};
        ctx.bb_first_hi_lane = Id{};
        ctx.bb_lane_cache_label = ctx.current_spirv_label;
    }
}

Id EmitHalfWarpBallotCached(EmitContext& ctx, Id pred) {
    if (Shader::W83CsSubgroupCseEnabled() && !ctx.warp_shared &&
        ctx.profile.warp_size_potentially_larger_than_guest) {
        ValidateW79LaneCaches(ctx);
        if (const auto it = ctx.bb_ballot_cache.find(pred.value);
            it != ctx.bb_ballot_cache.end()) {
            Shader::GetW83GpuStats().sg_cse.fetch_add(1, std::memory_order_relaxed);
            return it->second;
        }
        const Id mask{WarpExtract(
            ctx, ctx.OpGroupNonUniformBallot(ctx.U32[4], SubgroupScope(ctx), pred))};
        ctx.bb_ballot_cache.emplace(pred.value, mask);
        return mask;
    }
    return WarpExtract(ctx, ctx.OpGroupNonUniformBallot(ctx.U32[4], SubgroupScope(ctx), pred));
}

// HostThreadId for dynamic (shuffle) lanes, cached per BB under W79WarpUniformEnabled(). Not used
// by BroadcastLane or the constant-lane paths.
Id HostThreadIdCached(EmitContext& ctx, Id thread_id) {
    if (!W79WarpUniformEnabled() || !ctx.profile.warp_size_potentially_larger_than_guest) {
        return HostThreadId(ctx, thread_id);
    }
    ValidateW79LaneCaches(ctx);
    if (const auto it = ctx.bb_host_lane_cache.find(thread_id.value);
        it != ctx.bb_host_lane_cache.end()) {
        return it->second;
    }
    const Id host{HostThreadId(ctx, thread_id)};
    ctx.bb_host_lane_cache.emplace(thread_id.value, host);
    return host;
}

Id GuestLane(EmitContext& ctx, Id index) {
    if (W69Wave64ShuffleEnabled()) {
        if (Sirit::ValidId(ctx.subgroup_guest_lane) &&
            index.value == ctx.subgroup_guest_lane.value) {
            return ctx.subgroup_guest_lane;
        }
        if (Sirit::ValidId(ctx.subgroup_local_invocation_id_val) &&
            index.value == ctx.subgroup_local_invocation_id_val.value) {
            if (Sirit::ValidId(ctx.subgroup_guest_lane)) {
                return ctx.subgroup_guest_lane;
            }
            if (!ctx.profile.warp_size_potentially_larger_than_guest &&
                ctx.profile.max_subgroup_size <= 32) {
                return ctx.subgroup_local_invocation_id_val;
            }
        }
        if (const auto it = ctx.bb_guest_lane_cache.find(index.value);
            it != ctx.bb_guest_lane_cache.end()) {
            return it->second;
        }
        const Id masked{ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(31U))};
        ctx.bb_guest_lane_cache.emplace(index.value, masked);
        return masked;
    }
    if (W79WarpUniformEnabled()) {
        // Only the per-BB `index & 31` cache; none of the rejected W69 shuffle rewrites.
        ValidateW79LaneCaches(ctx);
        if (const auto it = ctx.bb_guest_lane_cache.find(index.value);
            it != ctx.bb_guest_lane_cache.end()) {
            return it->second;
        }
        const Id masked{ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(31U))};
        ctx.bb_guest_lane_cache.emplace(index.value, masked);
        return masked;
    }
    return ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(31U));
}

bool UseShuffleFallback(EmitContext& ctx) {
    return ctx.profile.has_broken_spirv_subgroup_shuffle ||
           (ctx.profile.has_broken_spirv_fragment_shuffle && ctx.stage == Stage::Fragment);
}

Id ShuffleAbsolute(EmitContext& ctx, Id value, Id src_thread_id, bool broadcast) {
    if (!broadcast) {
        return ctx.OpGroupNonUniformShuffle(ctx.U32[1], SubgroupScope(ctx), value, src_thread_id);
    }
    Id result{ctx.u32_zero_value};
    for (u32 lane = 0; lane < ctx.profile.max_subgroup_size; ++lane) {
        const Id read{
            ctx.OpGroupNonUniformBroadcast(ctx.U32[1], SubgroupScope(ctx), value, ctx.Const(lane))};
        const Id matches{ctx.OpIEqual(ctx.U1, src_thread_id, ctx.Const(lane))};
        result = ctx.OpSelect(ctx.U32[1], matches, read, result);
    }
    return result;
}

Id ShuffleRelative(EmitContext& ctx, Id value, Id delta, Id src_thread_id, spv::Op op) {
    const bool broadcast{UseShuffleFallback(ctx)};
    if (!ctx.profile.support_shuffle_relative || ctx.cs_pack2_direct || broadcast) {
        return ShuffleAbsolute(ctx, value, HostThreadIdCached(ctx, src_thread_id), broadcast);
    }
    const Id result{ctx.OpGroupNonUniformShuffleXor(ctx.U32[1], SubgroupScope(ctx), value, delta)};
    ctx.opcode_rewrites.emplace_back(result.value, op);
    return result;
}

Id BroadcastLane(EmitContext& ctx, Id value, u32 lane) {
    if (!ctx.profile.warp_size_potentially_larger_than_guest) {
        return ctx.OpGroupNonUniformBroadcast(ctx.U32[1], SubgroupScope(ctx), value,
                                              ctx.Const(lane));
    }
    if (W69Wave64ShuffleEnabled() && !UseShuffleFallback(ctx) && StageSupportsSubgroups(ctx)) {
        const u32 masked_lane{lane & 31u};
        const Id partition_base{
            Sirit::ValidId(ctx.subgroup_partition_base)
                ? ctx.subgroup_partition_base
                : ctx.OpBitwiseAnd(ctx.U32[1], GetThreadId(ctx), ctx.Const(~31u))};
        const Id src_lane{
            masked_lane == 0u
                ? partition_base
                : ctx.OpBitwiseOr(ctx.U32[1], partition_base, ctx.Const(masked_lane))};
        return ctx.OpGroupNonUniformShuffle(ctx.U32[1], SubgroupScope(ctx), value, src_lane);
    }
    static const bool w64_bcast2 = [] {
        const char* e = std::getenv("RX_VK_W64_BCAST2");
        return !e || e[0] != '0';
    }();
    if (w64_bcast2 && ctx.profile.max_subgroup_size == 64 && lane < 32 &&
        StageSupportsSubgroups(ctx)) {
        const Id lo{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], SubgroupScope(ctx), value,
                                                   ctx.Const(lane))};
        const Id hi{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], SubgroupScope(ctx), value,
                                                   ctx.Const(32u + lane))};
        const Id hi_half{Sirit::ValidId(ctx.subgroup_hi_half)
                             ? ctx.subgroup_hi_half
                             : ctx.OpINotEqual(ctx.U1,
                                               ctx.OpBitwiseAnd(ctx.U32[1], GetThreadId(ctx),
                                                                ctx.Const(32U)),
                                               ctx.u32_zero_value)};
        return ctx.OpSelect(ctx.U32[1], hi_half, hi, lo);
    }
    if (!UseShuffleFallback(ctx)) {
        return ctx.OpGroupNonUniformShuffle(ctx.U32[1], SubgroupScope(ctx), value,
                                            HostThreadId(ctx, ctx.Const(lane)));
    }
    Id result{
        ctx.OpGroupNonUniformBroadcast(ctx.U32[1], SubgroupScope(ctx), value, ctx.Const(lane))};
    const Id partition_idx{ctx.OpShiftRightLogical(ctx.U32[1], GetThreadId(ctx), ctx.Const(5u))};
    for (u32 base = 32; base < ctx.profile.max_subgroup_size; base += 32) {
        const Id read{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], SubgroupScope(ctx), value,
                                                     ctx.Const(base + lane))};
        const Id matches{ctx.OpIEqual(ctx.U1, partition_idx, ctx.Const(base >> 5))};
        result = ctx.OpSelect(ctx.U32[1], matches, read, result);
    }
    return result;
}

// (claysong, mma_layout.h mesh_fallback_shared_warp) The shared warp: a fallback stage's 32 lanes are its workgroup's invocations,
// on however many hardware threads the driver runs them, and what a warp operation needs of the other lanes goes through words of
// workgroup memory. The lanes that run a block are its region's: the whole warp at the top, and inside an if the lanes that took
// it, which every lane of the region around it says (WarpOpenRegion) before any goes in. A site (a ballot, a vote, a shuffle) is
// reached by all of its region's lanes, since the planner (EmitContext::DefineSharedWarp) takes no stage that leaves an if early
// or has a site in a loop: each lane writes its part and its arrival, then waits for the arrivals it needs. A lane only waits
// for lanes behind it in the program, which wait for none ahead of them, so the waits end.
Id WarpWord(EmitContext& ctx, Id index) {
    return ctx.OpAccessChain(ctx.warp_word_pointer, ctx.warp_words, index);
}

Id WarpWord(EmitContext& ctx, u32 index) {
    return WarpWord(ctx, ctx.Const(index));
}

u32 WarpTake(EmitContext& ctx, u32 words) {
    if (ctx.warp_word_next + words > ctx.warp_word_count) {
        throw LogicError("Shared warp: {} words past the {} planned", ctx.warp_word_next + words, ctx.warp_word_count);
    }
    const u32 first{ctx.warp_word_next};
    ctx.warp_word_next += words;
    return first;
}

Id WarpScope(EmitContext& ctx) {
    return ctx.Const(static_cast<u32>(spv::Scope::Workgroup));
}

void WarpOr(EmitContext& ctx, u32 word, Id bits) {
    // Each arrival publishes this lane's data and carries earlier arrivals' data through the RMW chain.
    const auto semantics{spv::MemorySemanticsMask::AcquireRelease | spv::MemorySemanticsMask::WorkgroupMemory};
    ctx.OpAtomicOr(ctx.U32[1], WarpWord(ctx, word), WarpScope(ctx), ctx.Const(static_cast<u32>(semantics)), bits);
}

Id WarpRead(EmitContext& ctx, Id pointer) {
    return ctx.OpAtomicLoad(ctx.U32[1], pointer, WarpScope(ctx), ctx.u32_zero_value);
}

void WarpWait(EmitContext& ctx, u32 word, Id lanes) {
    ctx.OpFunctionCall(ctx.void_id, ctx.warp_wait, ctx.Const(word), lanes);
}

/// (RX_VK_MESH_SHARED_WARP_CHECK) one more answer compared, and one more difference where there is one: the counters past
/// the fallback's records (emit_spirv.h WARP_COUNTER_*)
void WarpCheck(EmitContext& ctx, Id differs) {
    const Id device{ctx.Const(static_cast<u32>(spv::Scope::Device))};
    ctx.OpAtomicIAdd(ctx.U32[1], ctx.MeshFallbackWarpCounter(WARP_COUNTER_COMPARED), device, ctx.u32_zero_value, ctx.Const(1U));
    ctx.OpAtomicIAdd(ctx.U32[1], ctx.MeshFallbackWarpCounter(WARP_COUNTER_DIFFERENT), device, ctx.u32_zero_value,
                     ctx.OpSelect(ctx.U32[1], differs, ctx.Const(1U), ctx.u32_zero_value));
}

/// The lanes of the block's region for which `pred` holds
Id SharedBallot(EmitContext& ctx, Id pred) {
    const u32 word{WarpTake(ctx, WARP_BALLOT_WORDS)};
    if (pred.value == ctx.true_value.value) {
        return ctx.warp_region;
    }
    WarpOr(ctx, word, ctx.OpSelect(ctx.U32[1], pred, ctx.warp_bit, ctx.u32_zero_value));
    WarpOr(ctx, word + 1, ctx.warp_bit);
    WarpWait(ctx, word + 1, ctx.warp_region);
    return WarpRead(ctx, WarpWord(ctx, word));
}

/// `value` of lane `source` (0 where that lane is not in the block's region: the subgroup's shuffle leaves it undefined)
Id SharedShuffle(EmitContext& ctx, Id value, Id source) {
    const u32 word{WarpTake(ctx, WARP_SHUFFLE_WORDS)};
    const Id lane{ctx.OpBitwiseAnd(ctx.U32[1], source, ctx.Const(31U))};
    ctx.OpAtomicExchange(ctx.U32[1], WarpWord(ctx, ctx.OpIAdd(ctx.U32[1], ctx.warp_lane, ctx.Const(word))), WarpScope(ctx),
                         ctx.u32_zero_value, value);
    WarpOr(ctx, word + 32, ctx.warp_bit);
    WarpWait(ctx, word + 32,
             ctx.OpBitwiseAnd(ctx.U32[1], ctx.OpShiftLeftLogical(ctx.U32[1], ctx.Const(1U), lane), ctx.warp_region));
    return WarpRead(ctx, WarpWord(ctx, ctx.OpIAdd(ctx.U32[1], lane, ctx.Const(word))));
}

/// `value` of the constant lane `lane`: one word, which only that lane writes
Id SharedBroadcast(EmitContext& ctx, Id value, u32 lane) {
    const u32 word{WarpTake(ctx, WARP_BROADCAST_WORDS)};
    WarpOr(ctx, word,
           ctx.OpSelect(ctx.U32[1], ctx.OpIEqual(ctx.U1, ctx.warp_lane, ctx.Const(lane)), value, ctx.u32_zero_value));
    WarpOr(ctx, word + 1, ctx.warp_bit);
    WarpWait(ctx, word + 1, ctx.OpBitwiseAnd(ctx.U32[1], ctx.Const(1U << lane), ctx.warp_region));
    return WarpRead(ctx, WarpWord(ctx, word));
}

/// A lane mask of the shared warp, from the lane's bit: lower lanes, lower or equal, higher, higher or equal
Id SharedLtMask(EmitContext& ctx) {
    return ctx.OpISub(ctx.U32[1], ctx.warp_bit, ctx.Const(1U));
}

Id SharedLeMask(EmitContext& ctx) {
    return ctx.OpBitwiseOr(ctx.U32[1], SharedLtMask(ctx), ctx.warp_bit);
}

/// (the check: where a shuffle's two answers must agree: its source in range and a lane of the region; the subgroup's answer
/// for any other lane is undefined)
Id ShuffleCounts(EmitContext& ctx, Id in_range, Id source) {
    if (!ctx.warp_shared_check) {
        return Id{};
    }
    const Id bit{ctx.OpShiftLeftLogical(ctx.U32[1], ctx.Const(1U), ctx.OpBitwiseAnd(ctx.U32[1], source, ctx.Const(31U)))};
    return ctx.OpLogicalAnd(ctx.U1, in_range,
                            ctx.OpINotEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], bit, ctx.warp_region), ctx.u32_zero_value));
}

/// What the stage uses: the shared answer, or with the check the subgroup's, the two compared (`counts`: where they must agree)
template <typename Native>
Id SharedOr(EmitContext& ctx, Id shared, Native&& native, Id counts = Id{}, bool boolean = false) {
    if (!ctx.warp_shared_check) {
        return shared;
    }
    const Id subgroup{native()};
    Id differs{boolean ? ctx.OpLogicalNotEqual(ctx.U1, shared, subgroup) : ctx.OpINotEqual(ctx.U1, shared, subgroup)};
    if (Sirit::ValidId(counts)) {
        differs = ctx.OpLogicalAnd(ctx.U1, differs, counts);
    }
    WarpCheck(ctx, differs);
    return subgroup;
}
} // Anonymous namespace

void WarpOpenRegion(EmitContext& ctx, const IR::Block* body, Id cond) {
    if (!ctx.warp_shared) {
        return;
    }
    const bool region{ctx.warp_region_ifs.contains(body)};
    ctx.warp_region_opened.push_back(region);
    if (!region) {
        return;
    }
    // (every lane of the region around says whether it goes in, then that it has said so; the lanes that go in are known
    // once all of them have)
    const u32 word{WarpTake(ctx, WARP_REGION_WORDS)};
    WarpOr(ctx, word, ctx.OpSelect(ctx.U32[1], cond, ctx.warp_bit, ctx.u32_zero_value));
    WarpOr(ctx, word + 1, ctx.warp_bit);
    WarpWait(ctx, word + 1, ctx.warp_region);
    ctx.warp_regions.push_back(ctx.warp_region);
    ctx.warp_region = WarpRead(ctx, WarpWord(ctx, word));
}

void WarpCloseRegion(EmitContext& ctx) {
    if (!ctx.warp_shared || ctx.warp_region_opened.empty()) {
        return;
    }
    const bool region{ctx.warp_region_opened.back()};
    ctx.warp_region_opened.pop_back();
    if (region) {
        ctx.warp_region = ctx.warp_regions.back();
        ctx.warp_regions.pop_back();
    }
}

/// The shared warp's start, in the stage's entry block: the invocation's lane and bit, the whole warp as the region, and
/// the words at zero (the caller's barrier follows: every lane has zeroed its words before any writes one)
void WarpPrologue(EmitContext& ctx) {
    if (!ctx.warp_shared) {
        return;
    }
    ctx.warp_lane = ctx.OpCompositeExtract(ctx.U32[1], ctx.OpLoad(ctx.U32[3], ctx.local_invocation_id), 0U);
    ctx.warp_bit = ctx.OpShiftLeftLogical(ctx.U32[1], ctx.Const(1U), ctx.warp_lane);
    ctx.warp_region = ctx.Const(0xffffffffU);
    for (u32 first = 0; first < ctx.warp_word_count; first += 32) {
        const Id at{ctx.OpUMin(ctx.U32[1], ctx.OpIAdd(ctx.U32[1], ctx.warp_lane, ctx.Const(first)),
                               ctx.Const(ctx.warp_word_count - 1))};
        ctx.OpStore(WarpWord(ctx, at), ctx.u32_zero_value);
    }
}

Id EmitLaneId(EmitContext& ctx) {
    const auto subgroup = [&] {
        if (!ctx.profile.warp_size_potentially_larger_than_guest) {
            return GetThreadId(ctx);
        }
        if (Sirit::ValidId(ctx.subgroup_guest_lane)) {
            return ctx.subgroup_guest_lane;
        }
        return ctx.OpBitwiseAnd(ctx.U32[1], GetThreadId(ctx), ctx.Const(31U));
    };
    if (ctx.warp_shared) {
        return SharedOr(ctx, ctx.warp_lane, subgroup);
    }
    return subgroup();
}

Id EmitVoteAll(EmitContext& ctx, Id pred) {
    if (!StageSupportsSubgroups(ctx)) {
        return pred;
    }
    const auto subgroup = [&] {
        if (!ctx.profile.warp_size_potentially_larger_than_guest) {
            return ctx.OpGroupNonUniformAll(ctx.U1, SubgroupScope(ctx), pred);
        }
        const Id active_mask{EmitHalfWarpBallotCached(ctx, ctx.true_value)};
        const Id ballot{EmitHalfWarpBallotCached(ctx, pred)};
        return ctx.OpIEqual(ctx.U1, ballot, active_mask);
    };
    if (ctx.warp_shared) {
        return SharedOr(ctx, ctx.OpIEqual(ctx.U1, SharedBallot(ctx, pred), ctx.warp_region), subgroup, Id{}, true);
    }
    return subgroup();
}

Id EmitVoteAny(EmitContext& ctx, Id pred) {
    if (!StageSupportsSubgroups(ctx)) {
        return pred;
    }
    const auto subgroup = [&] {
        if (!ctx.profile.warp_size_potentially_larger_than_guest) {
            return ctx.OpGroupNonUniformAny(ctx.U1, SubgroupScope(ctx), pred);
        }
        const Id ballot{EmitHalfWarpBallotCached(ctx, pred)};
        return ctx.OpINotEqual(ctx.U1, ballot, ctx.u32_zero_value);
    };
    if (ctx.warp_shared) {
        return SharedOr(ctx, ctx.OpINotEqual(ctx.U1, SharedBallot(ctx, pred), ctx.u32_zero_value), subgroup, Id{}, true);
    }
    return subgroup();
}

Id EmitVoteEqual(EmitContext& ctx, Id pred) {
    if (!StageSupportsSubgroups(ctx)) {
        return ctx.true_value;
    }
    const auto subgroup = [&] {
        if (!ctx.profile.warp_size_potentially_larger_than_guest) {
            return ctx.OpGroupNonUniformAllEqual(ctx.U1, SubgroupScope(ctx), pred);
        }
        const Id active_mask{EmitHalfWarpBallotCached(ctx, ctx.true_value)};
        const Id ballot{EmitHalfWarpBallotCached(ctx, pred)};
        return ctx.OpLogicalOr(ctx.U1, ctx.OpIEqual(ctx.U1, ballot, ctx.u32_zero_value),
                               ctx.OpIEqual(ctx.U1, ballot, active_mask));
    };
    if (ctx.warp_shared) {
        const Id ballot{SharedBallot(ctx, pred)};
        return SharedOr(ctx,
                        ctx.OpLogicalOr(ctx.U1, ctx.OpIEqual(ctx.U1, ballot, ctx.u32_zero_value),
                                        ctx.OpIEqual(ctx.U1, ballot, ctx.warp_region)),
                        subgroup, Id{}, true);
    }
    return subgroup();
}

Id EmitSubgroupBallot(EmitContext& ctx, Id pred) {
    if (!StageSupportsSubgroups(ctx)) {
        return ctx.OpSelect(ctx.U32[1], pred, ctx.Const(1u), ctx.u32_zero_value);
    }
    const auto subgroup = [&] {
        if (!ctx.profile.warp_size_potentially_larger_than_guest) {
            const Id ballot{ctx.OpGroupNonUniformBallot(ctx.U32[4], SubgroupScope(ctx), pred)};
            return ctx.OpCompositeExtract(ctx.U32[1], ballot, 0U);
        }
        return EmitHalfWarpBallotCached(ctx, pred);
    };
    if (ctx.warp_shared) {
        return SharedOr(ctx, SharedBallot(ctx, pred), subgroup);
    }
    return subgroup();
}

Id EmitSubgroupEqMask(EmitContext& ctx) {
    if (!StageSupportsSubgroups(ctx)) {
        return ctx.Const(1u);
    }
    if (ctx.warp_shared) {
        return SharedOr(ctx, ctx.warp_bit, [&] { return LoadMask(ctx, ctx.subgroup_mask_eq); });
    }
    return LoadMask(ctx, ctx.subgroup_mask_eq);
}

Id EmitSubgroupLtMask(EmitContext& ctx) {
    if (!StageSupportsSubgroups(ctx)) {
        return ctx.u32_zero_value;
    }
    if (ctx.warp_shared) {
        return SharedOr(ctx, SharedLtMask(ctx), [&] { return LoadMask(ctx, ctx.subgroup_mask_lt); });
    }
    return LoadMask(ctx, ctx.subgroup_mask_lt);
}

Id EmitSubgroupLeMask(EmitContext& ctx) {
    if (!StageSupportsSubgroups(ctx)) {
        return ctx.Const(1u);
    }
    if (ctx.warp_shared) {
        return SharedOr(ctx, SharedLeMask(ctx), [&] { return LoadMask(ctx, ctx.subgroup_mask_le); });
    }
    return LoadMask(ctx, ctx.subgroup_mask_le);
}

Id EmitSubgroupGtMask(EmitContext& ctx) {
    if (!StageSupportsSubgroups(ctx)) {
        return ctx.u32_zero_value;
    }
    if (ctx.warp_shared) {
        return SharedOr(ctx, ctx.OpNot(ctx.U32[1], SharedLeMask(ctx)), [&] { return LoadMask(ctx, ctx.subgroup_mask_gt); });
    }
    return LoadMask(ctx, ctx.subgroup_mask_gt);
}

Id EmitSubgroupGeMask(EmitContext& ctx) {
    if (!StageSupportsSubgroups(ctx)) {
        return ctx.Const(1u);
    }
    if (ctx.warp_shared) {
        return SharedOr(ctx, ctx.OpNot(ctx.U32[1], SharedLtMask(ctx)), [&] { return LoadMask(ctx, ctx.subgroup_mask_ge); });
    }
    return LoadMask(ctx, ctx.subgroup_mask_ge);
}

Id EmitSubgroupReduce(EmitContext& ctx, Id value, u32 mode) {
    if (!StageSupportsSubgroups(ctx)) {
        return value;
    }
    static constexpr std::array<spv::Op, 7> ops{
        spv::Op::OpGroupNonUniformIAdd,
        spv::Op::OpGroupNonUniformUMin,
        spv::Op::OpGroupNonUniformUMax,
        spv::Op::OpGroupNonUniformSMin,
        spv::Op::OpGroupNonUniformSMax,
        spv::Op::OpGroupNonUniformBitwiseOr,
        spv::Op::OpGroupNonUniformBitwiseXor,
    };
    const spv::Op op{ops[mode < ops.size() ? mode : 0U]};
    const bool exact32{!ctx.profile.warp_size_potentially_larger_than_guest &&
                       ctx.profile.max_subgroup_size == 32};
    if (exact32 && ctx.profile.support_subgroup_arithmetic) {
        return ctx.OpGroupNonUniformReduce(op, ctx.U32[1], SubgroupScope(ctx),
                                           spv::GroupOperation::Reduce, value);
    }
    if (ctx.profile.support_subgroup_clustered) {
        return ctx.OpGroupNonUniformReduce(op, ctx.U32[1], SubgroupScope(ctx),
                                           spv::GroupOperation::ClusteredReduce, value,
                                           ctx.Const(32U));
    }
    // Software fallback for GPUs lacking Clustered/Arithmetic (or RX_VK_REDUX_CLUSTER=0)
    const Id ballot{ctx.OpGroupNonUniformBallot(ctx.U32[4], SubgroupScope(ctx), ctx.true_value)};
    const Id active{ctx.profile.warp_size_potentially_larger_than_guest
                        ? WarpExtract(ctx, ballot)
                        : ctx.OpCompositeExtract(ctx.U32[1], ballot, 0U)};
    const bool is_min{mode == 1U || mode == 3U};
    const bool is_max{mode == 2U || mode == 4U};
    const bool is_signed{mode == 3U || mode == 4U};
    Id acc{is_min ? ctx.Const(is_signed ? 0x7fffffffU : 0xffffffffU)
         : is_max ? ctx.Const(is_signed ? 0x80000000U : 0U)
                  : ctx.u32_zero_value};
    const Id identity{acc};
    const bool broadcast{UseShuffleFallback(ctx)};
    for (u32 lane = 0; lane < 32; ++lane) {
        const Id v{ShuffleAbsolute(ctx, value, HostThreadId(ctx, ctx.Const(lane)), broadcast)};
        const Id on{ctx.OpINotEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], active, ctx.Const(1U << lane)),
                                    ctx.u32_zero_value)};
        const Id contrib{ctx.OpSelect(ctx.U32[1], on, v, identity)};
        switch (mode) {
        case 1U: acc = ctx.OpUMin(ctx.U32[1], acc, contrib); break;
        case 2U: acc = ctx.OpUMax(ctx.U32[1], acc, contrib); break;
        case 3U: acc = ctx.OpSMin(ctx.U32[1], acc, contrib); break;
        case 4U: acc = ctx.OpSMax(ctx.U32[1], acc, contrib); break;
        case 5U: acc = ctx.OpBitwiseOr(ctx.U32[1], acc, contrib); break;
        case 6U: acc = ctx.OpBitwiseXor(ctx.U32[1], acc, contrib); break;
        default: acc = ctx.OpIAdd(ctx.U32[1], acc, contrib); break;
        }
    }
    return acc;
}

bool ShflFastIdiomsOn() {
    static const bool on = [] {
        const char* e = std::getenv("RX_VK_SHFL_FAST_IDIOMS");
        return !(e && e[0] == '0');
    }();
    return on;
}

bool IsBallotTrue(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    if (!inst || inst->GetOpcode() != IR::Opcode::SubgroupBallot) {
        return false;
    }
    const IR::Value pred{inst->Arg(0).Resolve()};
    return pred.IsImmediate() && pred.U1();
}

bool IsNegatedBallotTrue(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    if (inst->GetOpcode() == IR::Opcode::INeg32) {
        return IsBallotTrue(inst->Arg(0));
    }
    if (inst->GetOpcode() == IR::Opcode::ISub32) {
        const IR::Value lhs{inst->Arg(0).Resolve()};
        return lhs.IsImmediate() && lhs.U32() == 0U && IsBallotTrue(inst->Arg(1));
    }
    return false;
}

bool IsBitReverseBallotTrue(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    return inst && inst->GetOpcode() == IR::Opcode::BitReverse32 && IsBallotTrue(inst->Arg(0));
}

bool IsFindUMsbBitReverseBallotTrue(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    return inst && inst->GetOpcode() == IR::Opcode::FindUMsb32 &&
           IsBitReverseBallotTrue(inst->Arg(0));
}

bool IsXor31FindUMsbBitReverseBallot(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    if (!inst || inst->GetOpcode() != IR::Opcode::BitwiseXor32) {
        return false;
    }
    const auto check = [](const IR::Value& imm, const IR::Value& msb_val) {
        const IR::Value imm_r{imm.Resolve()};
        return imm_r.IsImmediate() && imm_r.U32() == 31U &&
               IsFindUMsbBitReverseBallotTrue(msb_val);
    };
    return check(inst->Arg(0), inst->Arg(1)) || check(inst->Arg(1), inst->Arg(0));
}

bool IsFirstActiveLaneIdiom(const IR::Value& v) {
    IR::Value cur{v.Resolve()};
    if (cur.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{cur.InstRecursive()};
    if (!inst) {
        return false;
    }
    // Unwrap redundant & 31 mask if present
    if (inst->GetOpcode() == IR::Opcode::BitwiseAnd32) {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && b.U32() == 31U) {
            return IsFirstActiveLaneIdiom(a);
        }
        if (a.IsImmediate() && a.U32() == 31U) {
            return IsFirstActiveLaneIdiom(b);
        }
    }
    // Pattern A: FindUMsb32(BitwiseAnd32(ballot, INeg32(ballot) / ISub32(0, ballot)))
    if (inst->GetOpcode() == IR::Opcode::FindUMsb32) {
        const IR::Value inner{inst->Arg(0).Resolve()};
        if (!inner.IsImmediate()) {
            const IR::Inst* and_inst{inner.InstRecursive()};
            if (and_inst && and_inst->GetOpcode() == IR::Opcode::BitwiseAnd32) {
                const IR::Value lhs{and_inst->Arg(0)};
                const IR::Value rhs{and_inst->Arg(1)};
                if ((IsBallotTrue(lhs) && IsNegatedBallotTrue(rhs)) ||
                    (IsNegatedBallotTrue(lhs) && IsBallotTrue(rhs))) {
                    return true;
                }
            }
        }
    }
    // Pattern B (direct): BitwiseXor32(31, FindUMsb32(BitReverse32(ballot)))
    if (IsXor31FindUMsbBitReverseBallot(cur)) {
        return true;
    }
    // Pattern B (select): SelectU32(IEqual(BitReverse32(ballot), 0), ..., BitwiseXor32(31, FindUMsb32(BitReverse32(ballot))))
    if (inst->GetOpcode() == IR::Opcode::SelectU32) {
        const IR::Value cond_val{inst->Arg(0).Resolve()};
        if (!cond_val.IsImmediate()) {
            const IR::Inst* cond{cond_val.InstRecursive()};
            if (cond && (cond->GetOpcode() == IR::Opcode::IEqual ||
                         cond->GetOpcode() == IR::Opcode::INotEqual)) {
                const IR::Value c0{cond->Arg(0).Resolve()};
                const IR::Value c1{cond->Arg(1).Resolve()};
                const auto is_zero_check = [](const IR::Value& z, const IR::Value& x) {
                    if (!z.IsImmediate()) {
                        return false;
                    }
                    if (z.U32() == 0U && (IsBitReverseBallotTrue(x) || IsBallotTrue(x))) {
                        return true;
                    }
                    if (z.U32() == 0xFFFFFFFFU && IsFindUMsbBitReverseBallotTrue(x)) {
                        return true;
                    }
                    return false;
                };
                if (is_zero_check(c0, c1) || is_zero_check(c1, c0)) {
                    const IR::Value active_arm{cond->GetOpcode() == IR::Opcode::IEqual
                                                   ? inst->Arg(2)
                                                   : inst->Arg(1)};
                    if (IsXor31FindUMsbBitReverseBallot(active_arm)) {
                        return true;
                    }
                }
            }
        }
    }
    return false;
}

bool SameResolvedValue(const IR::Value& a, const IR::Value& b) {
    const IR::Value ra{a.Resolve()};
    const IR::Value rb{b.Resolve()};
    if (ra.IsImmediate() != rb.IsImmediate()) {
        return false;
    }
    if (!ra.IsImmediate()) {
        return ra.InstRecursive() == rb.InstRecursive();
    }
    if (ra.Type() != rb.Type()) {
        return false;
    }
    switch (ra.Type()) {
    case IR::Type::U1:
        return ra.U1() == rb.U1();
    case IR::Type::U8:
        return ra.U8() == rb.U8();
    case IR::Type::U16:
        return ra.U16() == rb.U16();
    case IR::Type::U32:
    case IR::Type::F32:
        return ra.U32() == rb.U32();
    case IR::Type::U64:
    case IR::Type::F64:
        return ra.U64() == rb.U64();
    default:
        return false;
    }
}

bool DependsOnInst(const IR::Value& v, const IR::Inst* target, const IR::Inst* visited[16],
                   int& visited_n, int depth) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate() || depth <= 0) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    if (inst == target) {
        return true;
    }
    for (int i = 0; i < visited_n; ++i) {
        if (visited[i] == inst) {
            return false;
        }
    }
    if (visited_n >= 16) {
        return false;
    }
    visited[visited_n++] = inst;
    const size_t n{inst->NumArgs()};
    for (size_t i = 0; i < n; ++i) {
        if (DependsOnInst(inst->Arg(i), target, visited, visited_n, depth - 1)) {
            return true;
        }
    }
    return false;
}

const StorageBufferDescriptor* FindSingleSsboDescriptor(const Info& info, u32 ssbo_slot) {
    u32 index{};
    for (const StorageBufferDescriptor& desc : info.storage_buffers_descriptors) {
        if (desc.count > 1) {
            continue;
        }
        if (ssbo_slot == index) {
            return &desc;
        }
        index += desc.count;
    }
    return nullptr;
}

std::optional<u32> ExtractLocalIdComponent(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return std::nullopt;
    }
    const IR::Inst* const inst{resolved.InstRecursive()};
    if (!inst) {
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::BitCastU32F32 ||
        inst->GetOpcode() == IR::Opcode::BitCastF32U32) {
        return ExtractLocalIdComponent(inst->Arg(0));
    }
    if (inst->GetOpcode() != IR::Opcode::CompositeExtractU32x3) {
        return std::nullopt;
    }
    const IR::Value idx{inst->Arg(1).Resolve()};
    if (!idx.IsImmediate() || idx.U32() >= 3U) {
        return std::nullopt;
    }
    const IR::Value vec{inst->Arg(0).Resolve()};
    if (vec.IsImmediate()) {
        return std::nullopt;
    }
    const IR::Inst* const vec_inst{vec.InstRecursive()};
    if (!vec_inst || vec_inst->GetOpcode() != IR::Opcode::LocalInvocationId) {
        return std::nullopt;
    }
    return idx.U32();
}

bool IsLaneIdOrAlignedLocalX(const EmitContext* ctx, const IR::Value& v) {
    IR::Value resolved{v.Resolve()};
    while (!resolved.IsImmediate()) {
        const IR::Inst* const inst{resolved.InstRecursive()};
        if (!inst) {
            break;
        }
        if (inst->GetOpcode() == IR::Opcode::BitCastU32F32 ||
            inst->GetOpcode() == IR::Opcode::BitCastF32U32) {
            resolved = inst->Arg(0).Resolve();
            continue;
        }
        if (inst->GetOpcode() == IR::Opcode::LaneId) {
            return true;
        }
        break;
    }
    if (!ctx || ctx->stage != Stage::Compute) {
        return false;
    }
    const auto comp{ExtractLocalIdComponent(v)};
    if (!comp || *comp != 0U) {
        return false;
    }
    const u32 wg_x{ctx->workgroup_size[0]};
    const u32 wg_y{ctx->workgroup_size[1]};
    const u32 wg_z{ctx->workgroup_size[2]};
    return wg_x > 0U && ((wg_x % 32U) == 0U || (wg_y == 1U && wg_z == 1U));
}

bool IsSubgroupUniformImpl(const EmitContext* ctx, const IR::Value& v, int depth,
                           const IR::Inst* visited[24], int visited_n,
                           const IR::Inst* current_shfl, bool guest_warp_only = false) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return true;
    }
    if (depth <= 0) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::WorkgroupId:
        if (ctx && ctx->mesh_pack2 && Shader::W166MeshPack2SafeEnabled()) {
            return guest_warp_only;
        }
        return true;
    case IR::Opcode::Phi: {
        for (int i = 0; i < visited_n; ++i) {
            if (visited[i] == inst) {
                return true;
            }
        }
        // W79 MAIN-V4-6 widens the visited set from 16 to 24 (the array is 24 long).
        if (visited_n >= (W79WarpUniformEnabled() ? 24 : 16)) {
            return false;
        }
        visited[visited_n] = inst;
        const size_t n{inst->NumArgs()};
        if (n == 0) {
            return false;
        }
        // Case 1: all non-self incoming args are identical and uniform (e.g. Phi(%123, %self))
        bool has_non_self{false};
        bool all_same{true};
        IR::Value first_non_self{};
        for (size_t i = 0; i < n; ++i) {
            const IR::Value arg{inst->Arg(i).Resolve()};
            if (!arg.IsImmediate() && arg.InstRecursive() == inst) {
                continue;
            }
            if (!has_non_self) {
                first_non_self = arg;
                has_non_self = true;
            } else if (!SameResolvedValue(first_non_self, arg)) {
                all_same = false;
                break;
            }
        }
        if (has_non_self && all_same) {
            return IsSubgroupUniformImpl(ctx, first_non_self, depth - 1, visited, visited_n + 1,
                                         current_shfl, guest_warp_only);
        }
        // Case 2: 2-arg loop-header Phi(init, back_edge) where one arg transitively depends on phi
        // (rejecting divergent non-loop diamond Phis) and both args are uniform.
        if (n == 2) {
            const IR::Inst* dep_vis0[16];
            int dep_n0{0};
            const bool a0_dep{DependsOnInst(inst->Arg(0), inst, dep_vis0, dep_n0, 12)};
            const IR::Inst* dep_vis1[16];
            int dep_n1{0};
            const bool a1_dep{!a0_dep && DependsOnInst(inst->Arg(1), inst, dep_vis1, dep_n1, 12)};
            if (a0_dep || a1_dep) {
                return IsSubgroupUniformImpl(ctx, inst->Arg(0), depth - 1, visited, visited_n + 1,
                                             current_shfl, guest_warp_only) &&
                       IsSubgroupUniformImpl(ctx, inst->Arg(1), depth - 1, visited, visited_n + 1,
                                             current_shfl, guest_warp_only);
            }
        }
        return false;
    }
    case IR::Opcode::ShuffleIndex: {
        if (inst == current_shfl) {
            return IsSubgroupUniformImpl(ctx, inst->Arg(0), depth - 1, visited, visited_n,
                                         current_shfl, guest_warp_only);
        }
        const IR::Value clamp_v{inst->Arg(2).Resolve()};
        const IR::Value seg_v{inst->Arg(3).Resolve()};
        if (clamp_v.IsImmediate() && clamp_v.U32() == 31U && seg_v.IsImmediate() &&
            seg_v.U32() == 0U && IsFirstActiveLaneIdiom(inst->Arg(1))) {
            return IsSubgroupUniformImpl(ctx, inst->Arg(0), depth - 1, visited, visited_n,
                                         current_shfl, guest_warp_only);
        }
        return false;
    }
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadStorageS8:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadStorageS16:
    case IR::Opcode::LoadStorage32:
    case IR::Opcode::LoadStorage64:
    case IR::Opcode::LoadStorage128: {
        if (!W66IrOptEnabled() || !ctx) {
            return false;
        }
        const IR::Value binding{inst->Arg(0).Resolve()};
        if (!binding.IsImmediate()) {
            return false;
        }
        const StorageBufferDescriptor* const desc{
            FindSingleSsboDescriptor(ctx->info, binding.U32())};
        if (!desc || desc->is_written) {
            return false;
        }
        return IsSubgroupUniformImpl(ctx, inst->Arg(1), depth - 1, visited, visited_n,
                                     current_shfl, guest_warp_only);
    }
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadGlobalS8:
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadGlobalS16:
    case IR::Opcode::LoadGlobal32:
    case IR::Opcode::LoadGlobal64:
    case IR::Opcode::LoadGlobal128:
        // W79 MAIN-V4-6: a load from a subgroup-uniform address returns the same value on every
        // active lane when nothing in the program can write memory (ProgramIsMemoryReadOnly:
        // no stores, image writes or atomics of any kind).
        if (!W79WarpUniformEnabled() || !ctx || !ctx->w79_ro_memory) {
            return false;
        }
        return IsSubgroupUniformImpl(ctx, inst->Arg(0), depth - 1, visited, visited_n,
                                     current_shfl, guest_warp_only);
    case IR::Opcode::GetCbufU8:
    case IR::Opcode::GetCbufS8:
    case IR::Opcode::GetCbufU16:
    case IR::Opcode::GetCbufS16:
    case IR::Opcode::GetCbufU32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::GetCbufU32x2:
    case IR::Opcode::GetCbufU32x4:
        // W79 MAIN-V4-6: also require a uniform bank (indirect cbuf banks).
        if (W79WarpUniformEnabled() &&
            !IsSubgroupUniformImpl(ctx, inst->Arg(0), depth - 1, visited, visited_n,
                                   current_shfl, guest_warp_only)) {
            return false;
        }
        return IsSubgroupUniformImpl(ctx, inst->Arg(1), depth - 1, visited, visited_n,
                                     current_shfl, guest_warp_only);
    case IR::Opcode::CompositeExtractU32x3: {
        if (guest_warp_only && ctx && ctx->stage == Stage::Compute &&
            Shader::W79CsShflQuadEnabled()) {
            if (const auto comp = ExtractLocalIdComponent(resolved)) {
                const u32 wg_x{ctx->workgroup_size[0]};
                const u32 wg_y{ctx->workgroup_size[1]};
                if (*comp == 1U && wg_x > 0U && (wg_x % 32U) == 0U) {
                    return true;
                }
                if (*comp == 2U && wg_x > 0U && wg_y > 0U &&
                    ((static_cast<u64>(wg_x) * wg_y) % 32ULL) == 0ULL) {
                    return true;
                }
            }
        }
        for (size_t i = 0; i < inst->NumArgs(); ++i) {
            if (!IsSubgroupUniformImpl(ctx, inst->Arg(i), depth - 1, visited, visited_n,
                                       current_shfl, guest_warp_only)) {
                return false;
            }
        }
        return true;
    }
    case IR::Opcode::ShiftRightLogical32:
    case IR::Opcode::ShiftRightArithmetic32: {
        if (guest_warp_only && ctx && ctx->stage == Stage::Compute &&
            Shader::W79CsShflQuadEnabled()) {
            const IR::Value shift_v{inst->Arg(1).Resolve()};
            if (shift_v.IsImmediate() && shift_v.U32() >= 5U && shift_v.U32() < 32U &&
                IsLaneIdOrAlignedLocalX(ctx, inst->Arg(0))) {
                return true;
            }
        }
        for (size_t i = 0; i < inst->NumArgs(); ++i) {
            if (!IsSubgroupUniformImpl(ctx, inst->Arg(i), depth - 1, visited, visited_n,
                                       current_shfl, guest_warp_only)) {
                return false;
            }
        }
        return true;
    }
    case IR::Opcode::BitwiseAnd32: {
        if (guest_warp_only && ctx && ctx->stage == Stage::Compute &&
            Shader::W79CsShflQuadEnabled()) {
            const IR::Value a{inst->Arg(0).Resolve()};
            const IR::Value b{inst->Arg(1).Resolve()};
            if (b.IsImmediate() && (b.U32() & 31U) == 0U &&
                IsLaneIdOrAlignedLocalX(ctx, a)) {
                return true;
            }
            if (a.IsImmediate() && (a.U32() & 31U) == 0U &&
                IsLaneIdOrAlignedLocalX(ctx, b)) {
                return true;
            }
        }
        for (size_t i = 0; i < inst->NumArgs(); ++i) {
            if (!IsSubgroupUniformImpl(ctx, inst->Arg(i), depth - 1, visited, visited_n,
                                       current_shfl, guest_warp_only)) {
                return false;
            }
        }
        return true;
    }
    case IR::Opcode::BitCastU16F16:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastU64F64:
    case IR::Opcode::BitCastF16U16:
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::BitCastF64U64:
    case IR::Opcode::CompositeConstructU32x2:
    case IR::Opcode::CompositeConstructU32x3:
    case IR::Opcode::CompositeConstructU32x4:
    case IR::Opcode::CompositeConstructF32x2:
    case IR::Opcode::CompositeConstructF32x3:
    case IR::Opcode::CompositeConstructF32x4:
    case IR::Opcode::CompositeExtractU32x2:
    case IR::Opcode::CompositeExtractU32x4:
    case IR::Opcode::CompositeExtractF32x2:
    case IR::Opcode::CompositeExtractF32x3:
    case IR::Opcode::CompositeExtractF32x4:
    case IR::Opcode::IAdd32:
    case IR::Opcode::ISub32:
    case IR::Opcode::IMul32:
    case IR::Opcode::INeg32:
    case IR::Opcode::IAbs32:
    case IR::Opcode::IAdd64:
    case IR::Opcode::ISub64:
    case IR::Opcode::INeg64:
    case IR::Opcode::ShiftLeftLogical32:
    case IR::Opcode::ShiftLeftLogical64:
    case IR::Opcode::ShiftRightLogical64:
    case IR::Opcode::ShiftRightArithmetic64:
    case IR::Opcode::BitwiseOr32:
    case IR::Opcode::BitwiseXor32:
    case IR::Opcode::BitwiseNot32:
    case IR::Opcode::BitReverse32:
    case IR::Opcode::BitCount32:
    case IR::Opcode::BitFieldInsert:
    case IR::Opcode::BitFieldSExtract:
    case IR::Opcode::BitFieldUExtract:
    case IR::Opcode::FindUMsb32:
    case IR::Opcode::FindSMsb32:
    case IR::Opcode::UMin32:
    case IR::Opcode::UMax32:
    case IR::Opcode::SMin32:
    case IR::Opcode::SMax32:
    case IR::Opcode::SClamp32:
    case IR::Opcode::UClamp32:
    case IR::Opcode::IEqual:
    case IR::Opcode::INotEqual:
    case IR::Opcode::SLessThan:
    case IR::Opcode::ULessThan:
    case IR::Opcode::SLessThanEqual:
    case IR::Opcode::ULessThanEqual:
    case IR::Opcode::SGreaterThan:
    case IR::Opcode::UGreaterThan:
    case IR::Opcode::SGreaterThanEqual:
    case IR::Opcode::UGreaterThanEqual:
    case IR::Opcode::LogicalAnd:
    case IR::Opcode::LogicalOr:
    case IR::Opcode::LogicalXor:
    case IR::Opcode::LogicalNot:
    case IR::Opcode::SelectU1:
    case IR::Opcode::SelectU8:
    case IR::Opcode::SelectU16:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectU64:
    case IR::Opcode::SelectF16:
    case IR::Opcode::SelectF32:
    case IR::Opcode::SelectF64:
    case IR::Opcode::FPAdd32:
    case IR::Opcode::FPMul32:
    case IR::Opcode::FPFma32:
    case IR::Opcode::FPMax32:
    case IR::Opcode::FPMin32:
    case IR::Opcode::FPAbs32:
    case IR::Opcode::FPNeg32:
    case IR::Opcode::FPSaturate32:
    case IR::Opcode::FPClamp32:
    case IR::Opcode::FPExp2:
    case IR::Opcode::FPLog2:
    case IR::Opcode::FPSin:
    case IR::Opcode::FPCos:
    case IR::Opcode::FPSqrt:
    case IR::Opcode::FPRecip32:
    case IR::Opcode::FPRecipSqrt32:
    case IR::Opcode::FPFloor32:
    case IR::Opcode::FPCeil32:
    case IR::Opcode::FPTrunc32:
    case IR::Opcode::FPRoundEven32:
    case IR::Opcode::PackUint2x32:
    case IR::Opcode::UnpackUint2x32:
    case IR::Opcode::PackHalf2x16:
    case IR::Opcode::UnpackHalf2x16:
    case IR::Opcode::ConvertS32F32:
    case IR::Opcode::ConvertU32F32:
    case IR::Opcode::ConvertF32S32:
    case IR::Opcode::ConvertF32U32:
    case IR::Opcode::ConvertF16F32:
    case IR::Opcode::ConvertF32F16:
    case IR::Opcode::ConvertU16U32:
    case IR::Opcode::ConvertU32U16:
    case IR::Opcode::ConvertU8U32:
    case IR::Opcode::ConvertU32U8:
    case IR::Opcode::ConvertS32S8:
    case IR::Opcode::ConvertS32S16: {
        for (size_t i = 0; i < inst->NumArgs(); ++i) {
            if (!IsSubgroupUniformImpl(ctx, inst->Arg(i), depth - 1, visited, visited_n,
                                       current_shfl, guest_warp_only)) {
                return false;
            }
        }
        return true;
    }
    case IR::Opcode::ConvertU64U32:
    case IR::Opcode::ConvertU32U64:
    case IR::Opcode::UMulHigh32: {
        // W79 MAIN-V4-6: pure 64-bit address helpers of sparse-BDA address trees.
        if (!W79WarpUniformEnabled()) {
            return false;
        }
        for (size_t i = 0; i < inst->NumArgs(); ++i) {
            if (!IsSubgroupUniformImpl(ctx, inst->Arg(i), depth - 1, visited, visited_n,
                                       current_shfl, guest_warp_only)) {
                return false;
            }
        }
        return true;
    }
    default:
        return false;
    }
}

bool IsSubgroupUniform(const EmitContext* ctx, const IR::Value& v,
                       const IR::Inst* current_shfl = nullptr, int depth = -1,
                       bool guest_warp_only = false) {
    if (depth < 0) {
        // W79 MAIN-V4-6: depth 12 -> 20 for deep sparse-BDA address trees.
        depth = W79WarpUniformEnabled() ? 20 : 12;
    }
    const IR::Inst* visited[24];
    return IsSubgroupUniformImpl(ctx, v, depth, visited, 0, current_shfl, guest_warp_only);
}

bool IsLocalInvocationIdX(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    if (inst->GetOpcode() == IR::Opcode::BitCastU32F32 ||
        inst->GetOpcode() == IR::Opcode::BitCastF32U32) {
        return IsLocalInvocationIdX(inst->Arg(0));
    }
    if (inst->GetOpcode() == IR::Opcode::LaneId) {
        return true;
    }
    if (inst->GetOpcode() == IR::Opcode::BitwiseAnd32) {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && (b.U32() & 31U) == 31U) {
            return IsLocalInvocationIdX(a);
        }
        if (a.IsImmediate() && (a.U32() & 31U) == 31U) {
            return IsLocalInvocationIdX(b);
        }
        return false;
    }
    if (inst->GetOpcode() == IR::Opcode::CompositeExtractU32x3) {
        const IR::Value idx{inst->Arg(1).Resolve()};
        if (!idx.IsImmediate() || idx.U32() != 0U) {
            return false;
        }
        const IR::Value vec{inst->Arg(0).Resolve()};
        if (vec.IsImmediate()) {
            return false;
        }
        const IR::Inst* vec_inst{vec.InstRecursive()};
        return vec_inst && vec_inst->GetOpcode() == IR::Opcode::LocalInvocationId;
    }
    return false;
}

bool IsQuadBaseLocalIdX(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    if (inst->GetOpcode() == IR::Opcode::BitwiseAnd32) {
        const auto check = [](const IR::Value& lhs, const IR::Value& rhs) {
            const IR::Value mask{rhs.Resolve()};
            return mask.IsImmediate() && (mask.U32() & 31U) == 28U && IsLocalInvocationIdX(lhs);
        };
        return check(inst->Arg(0), inst->Arg(1)) || check(inst->Arg(1), inst->Arg(0));
    }
    if (inst->GetOpcode() == IR::Opcode::ShiftLeftLogical32) {
        const IR::Value sh{inst->Arg(1).Resolve()};
        if (!sh.IsImmediate() || sh.U32() != 2U) {
            return false;
        }
        const IR::Inst* const inner{inst->Arg(0).Resolve().TryInstRecursive()};
        if (!inner) {
            return false;
        }
        if (inner->GetOpcode() == IR::Opcode::ShiftRightLogical32) {
            const IR::Value rsh{inner->Arg(1).Resolve()};
            return rsh.IsImmediate() && rsh.U32() == 2U && IsLocalInvocationIdX(inner->Arg(0));
        }
        if (inner->GetOpcode() == IR::Opcode::BitFieldUExtract) {
            const IR::Value off{inner->Arg(1).Resolve()};
            const IR::Value cnt{inner->Arg(2).Resolve()};
            return off.IsImmediate() && off.U32() == 2U && cnt.IsImmediate() && cnt.U32() >= 3U &&
                   IsLocalInvocationIdX(inner->Arg(0));
        }
    }
    return false;
}

bool IsRawGuestLaneId(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    const IR::Inst* const inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    if (inst->GetOpcode() == IR::Opcode::LaneId) {
        return true;
    }
    if (inst->GetOpcode() == IR::Opcode::BitCastU32F32 ||
        inst->GetOpcode() == IR::Opcode::BitCastF32U32) {
        return IsRawGuestLaneId(inst->Arg(0));
    }
    if (inst->GetOpcode() == IR::Opcode::BitwiseAnd32) {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && (b.U32() & 31U) == 31U) {
            return IsRawGuestLaneId(a);
        }
        if (a.IsImmediate() && (a.U32() & 31U) == 31U) {
            return IsRawGuestLaneId(b);
        }
    }
    return false;
}

bool IsProvenMax31(const IR::Value& v, int depth = 3) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return resolved.U32() <= 31U;
    }
    if (depth <= 0) {
        return false;
    }
    const IR::Inst* const inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::BitwiseAnd32: {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        return (a.IsImmediate() && a.U32() <= 31U) || (b.IsImmediate() && b.U32() <= 31U);
    }
    case IR::Opcode::BitFieldUExtract: {
        const IR::Value width{inst->Arg(2).Resolve()};
        return width.IsImmediate() && width.U32() <= 5U;
    }
    case IR::Opcode::ShiftRightLogical32: {
        const IR::Value sh{inst->Arg(1).Resolve()};
        return sh.IsImmediate() && sh.U32() >= 27U;
    }
    case IR::Opcode::UMin32:
        return IsProvenMax31(inst->Arg(0), depth - 1) || IsProvenMax31(inst->Arg(1), depth - 1);
    case IR::Opcode::SelectU32:
        return IsProvenMax31(inst->Arg(1), depth - 1) && IsProvenMax31(inst->Arg(2), depth - 1);
    case IR::Opcode::BitwiseOr32:
        return IsProvenMax31(inst->Arg(0), depth - 1) && IsProvenMax31(inst->Arg(1), depth - 1);
    default:
        return false;
    }
}

std::optional<IR::Value> MatchSubgroupXorMask(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return std::nullopt;
    }
    const IR::Inst* const inst{resolved.InstRecursive()};
    if (!inst) {
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::BitwiseAnd32) {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && (b.U32() & 31U) == 31U) {
            return MatchSubgroupXorMask(a);
        }
        if (a.IsImmediate() && (a.U32() & 31U) == 31U) {
            return MatchSubgroupXorMask(b);
        }
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::BitwiseXor32) {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (IsRawGuestLaneId(a) && IsProvenMax31(b)) {
            return b;
        }
        if (IsRawGuestLaneId(b) && IsProvenMax31(a)) {
            return a;
        }
    }
    return std::nullopt;
}

std::optional<u32> MatchCompute1DQuadLane(const IR::Value& v) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return std::nullopt;
    }
    const IR::Inst* inst{resolved.InstRecursive()};
    if (!inst) {
        return std::nullopt;
    }
    // Unwrap outer & 31 if present
    if (inst->GetOpcode() == IR::Opcode::BitwiseAnd32) {
        if (IsQuadBaseLocalIdX(resolved)) {
            return 0U;
        }
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && b.U32() == 31U) {
            return MatchCompute1DQuadLane(a);
        }
        if (a.IsImmediate() && a.U32() == 31U) {
            return MatchCompute1DQuadLane(b);
        }
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::IAdd32 || inst->GetOpcode() == IR::Opcode::BitwiseOr32) {
        const auto check = [](const IR::Value& base, const IR::Value& k_val) -> std::optional<u32> {
            const IR::Value kr{k_val.Resolve()};
            if (kr.IsImmediate() && kr.U32() <= 3U && IsQuadBaseLocalIdX(base)) {
                return kr.U32();
            }
            return std::nullopt;
        };
        if (auto k = check(inst->Arg(0), inst->Arg(1))) {
            return k;
        }
        if (auto k = check(inst->Arg(1), inst->Arg(0))) {
            return k;
        }
    }
    if (inst->GetOpcode() == IR::Opcode::BitFieldInsert) {
        const IR::Value off{inst->Arg(2).Resolve()};
        const IR::Value cnt{inst->Arg(3).Resolve()};
        const IR::Value ins{inst->Arg(1).Resolve()};
        if (off.IsImmediate() && off.U32() == 0U && cnt.IsImmediate() && cnt.U32() == 2U &&
            ins.IsImmediate() && IsLocalInvocationIdX(inst->Arg(0))) {
            return ins.U32() & 3U;
        }
    }
    return std::nullopt;
}

bool IsProvenMax3(const IR::Value& v, int depth = 3) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return resolved.U32() <= 3U;
    }
    if (depth <= 0) {
        return false;
    }
    const IR::Inst* const inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::BitwiseAnd32: {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        return (a.IsImmediate() && a.U32() <= 3U) || (b.IsImmediate() && b.U32() <= 3U);
    }
    case IR::Opcode::BitFieldUExtract: {
        const IR::Value width{inst->Arg(2).Resolve()};
        return width.IsImmediate() && width.U32() <= 2U;
    }
    case IR::Opcode::ShiftRightLogical32: {
        const IR::Value sh{inst->Arg(1).Resolve()};
        return sh.IsImmediate() && sh.U32() >= 30U;
    }
    case IR::Opcode::UMin32:
        return IsProvenMax3(inst->Arg(0), depth - 1) || IsProvenMax3(inst->Arg(1), depth - 1);
    case IR::Opcode::SelectU32:
        return IsProvenMax3(inst->Arg(1), depth - 1) && IsProvenMax3(inst->Arg(2), depth - 1);
    case IR::Opcode::BitwiseOr32:
        return IsProvenMax3(inst->Arg(0), depth - 1) && IsProvenMax3(inst->Arg(1), depth - 1);
    default:
        return false;
    }
}

bool IsQuadMaskExpr(const IR::Value& v, int depth = 4) {
    if (depth <= 0) {
        return false;
    }
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return resolved.U32() == 0U;
    }
    const IR::Inst* const inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::ShiftLeftLogical32: {
        const IR::Value lhs{inst->Arg(0).Resolve()};
        return lhs.IsImmediate() && lhs.U32() <= 0xFU && IsQuadBaseLocalIdX(inst->Arg(1));
    }
    case IR::Opcode::BitwiseAnd32:
        return IsQuadMaskExpr(inst->Arg(0), depth - 1) || IsQuadMaskExpr(inst->Arg(1), depth - 1);
    case IR::Opcode::SelectU32:
        return IsQuadMaskExpr(inst->Arg(1), depth - 1) && IsQuadMaskExpr(inst->Arg(2), depth - 1);
    default:
        return false;
    }
}

bool IsQuadBoundedLane(const IR::Value& v, int depth = 5) {
    if (depth <= 0) {
        return false;
    }
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return false;
    }
    if (IsLocalInvocationIdX(resolved) || IsQuadBaseLocalIdX(resolved)) {
        return true;
    }
    const IR::Inst* const inst{resolved.InstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::BitwiseAnd32: {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && b.U32() == 31U) {
            return IsQuadBoundedLane(a, depth - 1);
        }
        if (a.IsImmediate() && a.U32() == 31U) {
            return IsQuadBoundedLane(b, depth - 1);
        }
        return false;
    }
    case IR::Opcode::BitwiseXor32: {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        return (IsLocalInvocationIdX(a) && IsProvenMax3(b)) ||
               (IsLocalInvocationIdX(b) && IsProvenMax3(a));
    }
    case IR::Opcode::IAdd32:
    case IR::Opcode::BitwiseOr32:
        return (IsQuadBaseLocalIdX(inst->Arg(0)) && IsProvenMax3(inst->Arg(1))) ||
               (IsQuadBaseLocalIdX(inst->Arg(1)) && IsProvenMax3(inst->Arg(0)));
    case IR::Opcode::UMin32: {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        const auto is_quad_msb = [&](const IR::Value& x) -> bool {
            const IR::Inst* const xi{x.TryInstRecursive()};
            return xi && xi->GetOpcode() == IR::Opcode::FindUMsb32 &&
                   IsQuadMaskExpr(xi->Arg(0));
        };
        if ((is_quad_msb(a) && IsQuadBoundedLane(b, depth - 1)) ||
            (is_quad_msb(b) && IsQuadBoundedLane(a, depth - 1))) {
            return true;
        }
        return IsQuadBoundedLane(a, depth - 1) && IsQuadBoundedLane(b, depth - 1);
    }
    case IR::Opcode::UMax32:
        return IsQuadBoundedLane(inst->Arg(0), depth - 1) &&
               IsQuadBoundedLane(inst->Arg(1), depth - 1);
    case IR::Opcode::SelectU32:
        return IsQuadBoundedLane(inst->Arg(1), depth - 1) &&
               IsQuadBoundedLane(inst->Arg(2), depth - 1);
    default:
        return false;
    }
}

std::optional<IR::Value> MatchCompute1DBoundedQuadSubLane(const IR::Value& v,
                                                          bool* is_w86_msb = nullptr) {
    const IR::Value resolved{v.Resolve()};
    if (resolved.IsImmediate()) {
        return std::nullopt;
    }
    const IR::Inst* const inst{resolved.InstRecursive()};
    if (!inst) {
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::BitwiseAnd32) {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && b.U32() == 31U) {
            return MatchCompute1DBoundedQuadSubLane(a, is_w86_msb);
        }
        if (a.IsImmediate() && a.U32() == 31U) {
            return MatchCompute1DBoundedQuadSubLane(b, is_w86_msb);
        }
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::IAdd32 || inst->GetOpcode() == IR::Opcode::BitwiseOr32) {
        if (IsQuadBaseLocalIdX(inst->Arg(0)) && IsProvenMax3(inst->Arg(1))) {
            if (is_w86_msb) {
                *is_w86_msb = true;
            }
            return inst->Arg(1).Resolve();
        }
        if (IsQuadBaseLocalIdX(inst->Arg(1)) && IsProvenMax3(inst->Arg(0))) {
            if (is_w86_msb) {
                *is_w86_msb = true;
            }
            return inst->Arg(0).Resolve();
        }
    }
    if (inst->GetOpcode() == IR::Opcode::BitFieldInsert) {
        const IR::Value off{inst->Arg(2).Resolve()};
        const IR::Value cnt{inst->Arg(3).Resolve()};
        const IR::Value ins{inst->Arg(1).Resolve()};
        if (off.IsImmediate() && off.U32() == 0U && cnt.IsImmediate() && cnt.U32() == 2U &&
            !ins.IsImmediate() && IsLocalInvocationIdX(inst->Arg(0))) {
            if (is_w86_msb) {
                *is_w86_msb = true;
            }
            return ins;
        }
    }
    if (Shader::W86WarpShflNoLoopEnabled() && IsQuadBoundedLane(resolved)) {
        if (is_w86_msb) {
            *is_w86_msb = true;
        }
        return resolved;
    }
    return std::nullopt;
}

void EmitShuffleTransposeStore(EmitContext& ctx, u32 group_id) {
    auto& grp{ctx.shfl_transpose_groups[group_id]};
    if (grp.emitted) {
        return;
    }
    grp.emitted = true;
    const u32 wg_threads{(ctx.cs_pack2_direct ? ctx.workgroup_size[0] * 2U : ctx.workgroup_size[0]) *
                         ctx.workgroup_size[1] * ctx.workgroup_size[2]};
    const Id scope{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
    const Id sem{ctx.Const(static_cast<u32>(spv::MemorySemanticsMask::AcquireRelease |
                                            spv::MemorySemanticsMask::WorkgroupMemory))};
    if (ctx.shfl_lds_written_in_func || ctx.in_loop > 0U) {
        ctx.OpMemoryBarrier(scope, sem);
    }
    const Id lid{ctx.OpLoad(ctx.U32[1], ctx.local_invocation_index)};
    grp.warp_base = (wg_threads == 32U) ? ctx.u32_zero_value
                                        : ctx.OpBitwiseAnd(ctx.U32[1], lid, ctx.Const(~31U));
    std::array<Id, 4> packed_lanes{
        ctx.u32_zero_value,
        ctx.u32_zero_value,
        ctx.u32_zero_value,
        ctx.u32_zero_value,
    };
    for (u8 c = 0; c < grp.num_srcs; ++c) {
        packed_lanes[c] = grp.src_insts[c]->Definition<Id>();
    }
    const Id vec4{ctx.OpCompositeConstruct(ctx.U32[4], packed_lanes[0], packed_lanes[1],
                                           packed_lanes[2], packed_lanes[3])};
    const Id dst_idx{ctx.shfl_transpose_lds_base_vec4 == 0U
                         ? lid
                         : ctx.OpIAdd(ctx.U32[1], lid, ctx.Const(ctx.shfl_transpose_lds_base_vec4))};
    const Id dst_ptr{ctx.shfl_transpose_lds_is_block
                         ? ctx.OpAccessChain(ctx.shfl_transpose_lds_elem_ptr,
                                             ctx.shfl_transpose_lds, ctx.u32_zero_value, dst_idx)
                         : ctx.OpAccessChain(ctx.shfl_transpose_lds_elem_ptr,
                                             ctx.shfl_transpose_lds, dst_idx)};
    ctx.OpStore(dst_ptr, vec4);
    ctx.OpMemoryBarrier(scope, sem);
    ctx.shfl_lds_written_in_func = true;
}

Id EmitShuffleIndex(EmitContext& ctx, IR::Inst* inst, Id value, Id index, Id clamp,
                    Id segmentation_mask) {
    const IR::Value lane{inst->Arg(1).Resolve()};
    const IR::Value clamp_val{inst->Arg(2).Resolve()};
    const IR::Value segment{inst->Arg(3).Resolve()};
    if (ctx.quad_reduce_elide.contains(inst)) {
        const bool is_prev2{!clamp_val.IsImmediate() || clamp_val.U32() != 31U};
        SetInBoundsFlag(inst, is_prev2 ? ctx.false_value : ctx.true_value);
        return value;
    }
    if (const auto qit = ctx.quad_reduce_roots.find(inst); qit != ctx.quad_reduce_roots.end()) {
        SetInBoundsFlag(inst, ctx.true_value);
        ctx.uses_clustered_reduce = true;
        return ctx.OpGroupNonUniformReduce(qit->second.spv_op, ctx.U32[1], SubgroupScope(ctx),
                                           spv::GroupOperation::ClusteredReduce,
                                           ctx.Def(qit->second.val), ctx.Const(4U));
    }
    if (clamp_val.IsImmediate() && clamp_val.U32() == 31U && segment.IsImmediate() &&
        segment.U32() == 0U) {
        SetInBoundsFlag(inst, ctx.true_value);
        if (!StageSupportsSubgroups(ctx)) {
            return value;
        }
        if (lane.IsImmediate()) {
            const u32 src_lane{lane.U32() & 31U};
            if (!ctx.warp_shared) {
                if (const auto tit = ctx.shfl_transpose_map.find(inst);
                    tit != ctx.shfl_transpose_map.end()) {
                    const auto ref{tit->second};
                    auto& grp{ctx.shfl_transpose_groups[ref.group_id]};
                    const u32 wg_threads{(ctx.cs_pack2_direct ? ctx.workgroup_size[0] * 2U
                                                                : ctx.workgroup_size[0]) *
                                         ctx.workgroup_size[1] * ctx.workgroup_size[2]};
                    if (grp.is_dom_group) {
                        if (grp.emitted) {
                            const u64 row_key{(static_cast<u64>(ref.group_id) << 5U) | src_lane};
                            auto rit = ctx.bb_shfl_transpose_rows.find(row_key);
                            if (rit == ctx.bb_shfl_transpose_rows.end()) {
                                Id lane_idx{};
                                if (wg_threads == 32U) {
                                    lane_idx =
                                        ctx.Const(ctx.shfl_transpose_lds_base_vec4 + src_lane);
                                } else if (ctx.shfl_transpose_lds_base_vec4 == 0U) {
                                    lane_idx = src_lane == 0U
                                                   ? grp.warp_base
                                                   : ctx.OpBitwiseOr(ctx.U32[1], grp.warp_base,
                                                                     ctx.Const(src_lane));
                                } else {
                                    lane_idx = ctx.OpIAdd(
                                        ctx.U32[1], grp.warp_base,
                                        ctx.Const(ctx.shfl_transpose_lds_base_vec4 + src_lane));
                                }
                                const Id src_ptr{
                                    ctx.shfl_transpose_lds_is_block
                                        ? ctx.OpAccessChain(ctx.shfl_transpose_lds_elem_ptr,
                                                            ctx.shfl_transpose_lds,
                                                            ctx.u32_zero_value, lane_idx)
                                        : ctx.OpAccessChain(ctx.shfl_transpose_lds_elem_ptr,
                                                            ctx.shfl_transpose_lds, lane_idx)};
                                rit = ctx.bb_shfl_transpose_rows
                                          .emplace(row_key, ctx.OpLoad(ctx.U32[4], src_ptr))
                                          .first;
                            }
                            return ctx.OpCompositeExtract(ctx.U32[1], rit->second, ref.comp);
                        }
                    } else {
                        if (!grp.emitted) {
                            EmitShuffleTransposeStore(ctx, ref.group_id);
                        }
                        if (!Sirit::ValidId(grp.rows[src_lane])) {
                            Id lane_idx{};
                            if (wg_threads == 32U) {
                                lane_idx = ctx.Const(ctx.shfl_transpose_lds_base_vec4 + src_lane);
                            } else if (ctx.shfl_transpose_lds_base_vec4 == 0U) {
                                lane_idx = src_lane == 0U
                                               ? grp.warp_base
                                               : ctx.OpBitwiseOr(ctx.U32[1], grp.warp_base,
                                                                 ctx.Const(src_lane));
                            } else {
                                lane_idx = ctx.OpIAdd(
                                    ctx.U32[1], grp.warp_base,
                                    ctx.Const(ctx.shfl_transpose_lds_base_vec4 + src_lane));
                            }
                            const Id src_ptr{
                                ctx.shfl_transpose_lds_is_block
                                    ? ctx.OpAccessChain(ctx.shfl_transpose_lds_elem_ptr,
                                                        ctx.shfl_transpose_lds, ctx.u32_zero_value,
                                                        lane_idx)
                                    : ctx.OpAccessChain(ctx.shfl_transpose_lds_elem_ptr,
                                                        ctx.shfl_transpose_lds, lane_idx)};
                            grp.rows[src_lane] = ctx.OpLoad(ctx.U32[4], src_ptr);
                        }
                        return ctx.OpCompositeExtract(ctx.U32[1], grp.rows[src_lane], ref.comp);
                    }
                }
            }
            const auto subgroup = [&] { return BroadcastLane(ctx, value, src_lane); };
            if (ctx.warp_shared) {
                return SharedOr(ctx, SharedBroadcast(ctx, value, src_lane), subgroup,
                                ShuffleCounts(ctx, ctx.true_value, ctx.Const(src_lane)));
            }
            return subgroup();
        }
        if (!ctx.warp_shared && ShflFastIdiomsOn()) {
            // Idiom 1: ctz(ballot(true)) -> BroadcastFirst (Wave32) or split-half 64-lane uniform brcst.active
            if (IsFirstActiveLaneIdiom(lane)) {
                if (IsSubgroupUniform(&ctx, inst->Arg(0), inst, 12, true)) {
                    return value;
                }
                if (!ctx.profile.warp_size_potentially_larger_than_guest &&
                    ctx.profile.support_vote) {
                    return ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], SubgroupScope(ctx),
                                                               value);
                }
                if (Shader::W86WarpShflNoLoopEnabled() && ctx.profile.support_vote) {
                    const u32 wg_threads{ctx.workgroup_size[0] * ctx.workgroup_size[1] *
                                         ctx.workgroup_size[2]};
                    if (ctx.stage == Stage::Compute && !ctx.cs_pack2_direct && wg_threads > 0U &&
                        wg_threads <= 32U) {
                        Shader::GetW86S3Stats().shfl_split_bcast.fetch_add(
                            1, std::memory_order_relaxed);
                        return ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], SubgroupScope(ctx),
                                                                   value);
                    }
                    if (ctx.profile.warp_size_potentially_larger_than_guest) {
                        ValidateW79LaneCaches(ctx);
                        if (!Sirit::ValidId(ctx.bb_first_lo_lane)) {
                            const Id ballot{ctx.OpGroupNonUniformBallot(
                                ctx.U32[4], SubgroupScope(ctx), ctx.true_value)};
                            const Id bx{ctx.OpCompositeExtract(ctx.U32[1], ballot, 0U)};
                            const Id by{ctx.OpCompositeExtract(ctx.U32[1], ballot, 1U)};
                            const Id lo_raw{ctx.OpFindILsb(ctx.U32[1], bx)};
                            const Id hi_raw{ctx.OpBitwiseOr(ctx.U32[1], ctx.Const(32U),
                                                            ctx.OpFindILsb(ctx.U32[1], by))};
                            const Id has_lo{ctx.OpINotEqual(ctx.U1, bx, ctx.u32_zero_value)};
                            const Id has_hi{ctx.OpINotEqual(ctx.U1, by, ctx.u32_zero_value)};
                            ctx.bb_first_lo_lane = ctx.OpSelect(ctx.U32[1], has_lo, lo_raw, hi_raw);
                            ctx.bb_first_hi_lane = ctx.OpSelect(ctx.U32[1], has_hi, hi_raw, lo_raw);
                        }
                        const Id hi_half{
                            Sirit::ValidId(ctx.subgroup_hi_half)
                                ? ctx.subgroup_hi_half
                                : ctx.OpINotEqual(
                                      ctx.U1,
                                      ctx.OpBitwiseAnd(ctx.U32[1], GetThreadId(ctx),
                                                       ctx.Const(32U)),
                                      ctx.u32_zero_value)};
                        const Id v_lo{ctx.OpGroupNonUniformShuffle(
                            ctx.U32[1], SubgroupScope(ctx), value, ctx.bb_first_lo_lane)};
                        const Id v_hi{ctx.OpGroupNonUniformShuffle(
                            ctx.U32[1], SubgroupScope(ctx), value, ctx.bb_first_hi_lane)};
                        Shader::GetW86S3Stats().shfl_split_bcast.fetch_add(
                            1, std::memory_order_relaxed);
                        return ctx.OpSelect(ctx.U32[1], hi_half, v_hi, v_lo);
                    }
                }
                if (W84BallotFirstCseEnabled() && ctx.stage == Stage::Fragment &&
                    ctx.profile.warp_size_potentially_larger_than_guest) {
                    ValidateW79LaneCaches(ctx);
                    if (!Sirit::ValidId(ctx.bb_first_active_host_lane)) {
                        const Id half_mask{EmitHalfWarpBallotCached(ctx, ctx.true_value)};
                        const Id first_guest{ctx.OpFindILsb(ctx.U32[1], half_mask)};
                        ctx.bb_first_active_host_lane = HostThreadId(ctx, first_guest);
                    } else {
                        Shader::GetW84mStats().ballot_first_cse.fetch_add(
                            1, std::memory_order_relaxed);
                    }
                    return ctx.OpGroupNonUniformShuffle(ctx.U32[1], SubgroupScope(ctx), value,
                                                        ctx.bb_first_active_host_lane);
                }
            }
            // Idiom 1.5 (Wave 87 B7): LaneId ^ mask (mask <= 31) -> single OpGroupNonUniformShuffleXor.
            // Valid on both Wave32 and Wave64 because bit 5 of mask is 0 (never crosses half-warp boundary).
            if (Shader::W86WarpShflNoLoopEnabled() && !UseShuffleFallback(ctx)) {
                if (const auto xor_mask = MatchSubgroupXorMask(lane)) {
                    Shader::GetW86S3Stats().shfl_quad_bcast.fetch_add(1, std::memory_order_relaxed);
                    if (xor_mask->IsImmediate()) {
                        const u32 m{xor_mask->U32() & 31U};
                        if (m == 0U) {
                            return value;
                        }
                        return ctx.OpGroupNonUniformShuffleXor(ctx.U32[1], SubgroupScope(ctx),
                                                               value, ctx.Const(m));
                    }
                    const Id mask_id{
                        ctx.OpBitwiseAnd(ctx.U32[1], ctx.Def(*xor_mask), ctx.Const(31U))};
                    return ctx.OpGroupNonUniformShuffleXor(ctx.U32[1], SubgroupScope(ctx), value,
                                                           mask_id);
                }
            }
            // Idiom 2: Quad-aligned Compute (workgroup_size[0] % 4 == 0) or Fragment 2x2 quad ->
            // OpGroupNonUniformQuadBroadcast (zero waterfall loops)
            const bool quad_stage_ok{
                ctx.profile.has_quad_broadcast &&
                (ctx.stage == Stage::Fragment ||
                 (ctx.stage == Stage::Compute && (ctx.workgroup_size[0] % 4U) == 0U))};
            if (quad_stage_ok) {
                if (const auto quad_lane = MatchCompute1DQuadLane(lane)) {
                    ctx.uses_quad_broadcast = true;
                    if (Shader::W86WarpShflNoLoopEnabled()) {
                        Shader::GetW86S3Stats().shfl_quad_bcast.fetch_add(
                            1, std::memory_order_relaxed);
                    }
                    return ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], SubgroupScope(ctx), value,
                                                              ctx.Const(*quad_lane));
                }
                if (Shader::W79CsShflQuadEnabled() || Shader::W86WarpShflNoLoopEnabled()) {
                    bool is_w86_msb{false};
                    if (const auto sub_val = MatchCompute1DBoundedQuadSubLane(lane, &is_w86_msb)) {
                        const Id sub_id{ctx.Def(*sub_val)};
                        const Id bit0{ctx.OpINotEqual(
                            ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], sub_id, ctx.Const(1U)),
                            ctx.u32_zero_value)};
                        const Id bit1{ctx.OpINotEqual(
                            ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], sub_id, ctx.Const(2U)),
                            ctx.u32_zero_value)};
                        const Id sg{SubgroupScope(ctx)};
                        const Id q0{ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], sg, value,
                                                                       ctx.Const(0U))};
                        const Id q1{ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], sg, value,
                                                                       ctx.Const(1U))};
                        const Id q2{ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], sg, value,
                                                                       ctx.Const(2U))};
                        const Id q3{ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], sg, value,
                                                                       ctx.Const(3U))};
                        const Id lo{ctx.OpSelect(ctx.U32[1], bit0, q1, q0)};
                        const Id hi{ctx.OpSelect(ctx.U32[1], bit0, q3, q2)};
                        ctx.uses_quad_broadcast = true;
                        if (is_w86_msb) {
                            Shader::GetW86S3Stats().shfl_quad_bcast.fetch_add(
                                1, std::memory_order_relaxed);
                        }
                        return ctx.OpSelect(ctx.U32[1], bit1, hi, lo);
                    }
                }
            }
            // Idiom 3 (Wave 88 / Wave 90 / Wave 92): Compute register-only subgroup-uniform dynamic shuffle
            // (cuts OpMemoryBarrier + Workgroup LDS on 32-lane and split-half 64-lane CS; strictly wg_threads<=64).
            const bool w92_cs_unif = Shader::W90CsUnifWakeEnabled() ||
                                     Shader::W92CsUboSafeEnabled() ||
                                     Shader::W93CsPack2Fp16Enabled();
            if ((Shader::W88CsUniformShflEnabled() || w92_cs_unif) &&
                ctx.stage == Stage::Compute &&
                !ctx.warp_shared && !UseShuffleFallback(ctx) &&
                IsSubgroupUniform(&ctx, lane, inst, 12, true)) {
                const u32 wg_threads{
                    (ctx.cs_pack2_direct ? ctx.workgroup_size[0] * 2U : ctx.workgroup_size[0]) *
                    ctx.workgroup_size[1] * ctx.workgroup_size[2]};
                if (wg_threads > 0U && wg_threads <= 32U) {
                    const Id lane32{ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(31U))};
                    Shader::GetW88Stats().cs_unif_shfl.fetch_add(1, std::memory_order_relaxed);
                    if (w92_cs_unif) {
                        Shader::GetW90ShaderStats().cs_unif_shfl_w90.fetch_add(
                            1, std::memory_order_relaxed);
                    }
                    return ctx.OpGroupNonUniformShuffle(ctx.U32[1], SubgroupScope(ctx), value,
                                                        lane32);
                }
                // Keep strictly wg_threads == 64 so lanes 64..127 are never aliased into 0..63 on 128-lane waves.
                const bool wg_64_ok = (wg_threads == 64U);
                const bool sg_64_ok =
                    ctx.profile.warp_size_potentially_larger_than_guest &&
                    ctx.profile.min_subgroup_size >= 64U &&
                    (w92_cs_unif ? (ctx.profile.max_subgroup_size >= 64U)
                                 : (ctx.profile.max_subgroup_size == 64U));
                if (wg_64_ok && sg_64_ok) {
                    const Id lo{ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(31U))};
                    const Id hi{ctx.OpBitwiseOr(ctx.U32[1], ctx.Const(32U), lo)};
                    const Id hi_half{
                        Sirit::ValidId(ctx.subgroup_hi_half)
                            ? ctx.subgroup_hi_half
                            : ctx.OpINotEqual(
                                  ctx.U1,
                                  ctx.OpBitwiseAnd(ctx.U32[1], GetThreadId(ctx), ctx.Const(32U)),
                                  ctx.u32_zero_value)};
                    const Id v_lo{
                        ctx.OpGroupNonUniformShuffle(ctx.U32[1], SubgroupScope(ctx), value, lo)};
                    const Id v_hi{
                        ctx.OpGroupNonUniformShuffle(ctx.U32[1], SubgroupScope(ctx), value, hi)};
                    Shader::GetW88Stats().cs_unif_shfl.fetch_add(1, std::memory_order_relaxed);
                    if (w92_cs_unif) {
                        Shader::GetW90ShaderStats().cs_unif_shfl_w90.fetch_add(
                            1, std::memory_order_relaxed);
                    }
                    return ctx.OpSelect(ctx.U32[1], hi_half, v_hi, v_lo);
                }
            }
        }
        // Tier 3 (Wave 86 B7): Batched uvec4 Workgroup LDS dynamic shuffle (zero waterfall loops)
        if (!ctx.warp_shared && Shader::W86WarpShflNoLoopEnabled()) {
            if (const auto tit = ctx.shfl_transpose_map.find(inst);
                tit != ctx.shfl_transpose_map.end()) {
                const auto ref{tit->second};
                auto& grp{ctx.shfl_transpose_groups[ref.group_id]};
                if (!grp.is_dom_group) {
                    if (!grp.emitted) {
                        EmitShuffleTransposeStore(ctx, ref.group_id);
                    }
                    const u64 dyn_key{(static_cast<u64>(ref.group_id) << 32U) |
                                      static_cast<u64>(index.value)};
                    auto rit = ctx.bb_shfl_dyn_rows.find(dyn_key);
                    if (rit == ctx.bb_shfl_dyn_rows.end()) {
                        const u32 wg_threads{(ctx.cs_pack2_direct ? ctx.workgroup_size[0] * 2U
                                                                  : ctx.workgroup_size[0]) *
                                             ctx.workgroup_size[1] * ctx.workgroup_size[2]};
                        const Id lane32{ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(31U))};
                        Id lane_idx{};
                        if (wg_threads == 32U) {
                            lane_idx = ctx.shfl_transpose_lds_base_vec4 == 0U
                                           ? lane32
                                           : ctx.OpIAdd(ctx.U32[1], lane32,
                                                        ctx.Const(ctx.shfl_transpose_lds_base_vec4));
                        } else {
                            const Id in_warp{ctx.OpBitwiseOr(ctx.U32[1], grp.warp_base, lane32)};
                            lane_idx = ctx.shfl_transpose_lds_base_vec4 == 0U
                                           ? in_warp
                                           : ctx.OpIAdd(ctx.U32[1], in_warp,
                                                        ctx.Const(ctx.shfl_transpose_lds_base_vec4));
                        }
                        const Id src_ptr{
                            ctx.shfl_transpose_lds_is_block
                                ? ctx.OpAccessChain(ctx.shfl_transpose_lds_elem_ptr,
                                                    ctx.shfl_transpose_lds, ctx.u32_zero_value,
                                                    lane_idx)
                                : ctx.OpAccessChain(ctx.shfl_transpose_lds_elem_ptr,
                                                    ctx.shfl_transpose_lds, lane_idx)};
                        rit = ctx.bb_shfl_dyn_rows
                                  .emplace(dyn_key, ctx.OpLoad(ctx.U32[4], src_ptr))
                                  .first;
                    }
                    Shader::GetW86S3Stats().shfl_lds_dyn.fetch_add(1, std::memory_order_relaxed);
                    return ctx.OpCompositeExtract(ctx.U32[1], rit->second, ref.comp);
                }
            }
        }
        const Id src_thread_id{GuestLane(ctx, index)};
        const auto subgroup = [&] {
            return ShuffleAbsolute(ctx, value, HostThreadIdCached(ctx, src_thread_id), UseShuffleFallback(ctx));
        };
        if (ctx.warp_shared) {
            return SharedOr(ctx, SharedShuffle(ctx, value, src_thread_id), subgroup,
                            ShuffleCounts(ctx, ctx.true_value, src_thread_id));
        }
        return subgroup();
    }
    if (W69Wave64ShuffleEnabled() && segment.IsImmediate() && segment.U32() == 0U) {
        if (lane.IsImmediate()) {
            const u32 src_lane{lane.U32() & 31U};
            const Id src_lane_id{ctx.Const(src_lane)};
            if (clamp_val.IsImmediate()) {
                const bool in_bounds{static_cast<s32>(src_lane) <=
                                     static_cast<s32>(clamp_val.U32())};
                SetInBoundsFlag(inst, in_bounds ? ctx.true_value : ctx.false_value);
                if (!in_bounds || !StageSupportsSubgroups(ctx)) {
                    return value;
                }
                const auto subgroup = [&] { return BroadcastLane(ctx, value, src_lane); };
                if (ctx.warp_shared) {
                    return SharedOr(ctx, SharedBroadcast(ctx, value, src_lane), subgroup,
                                    ShuffleCounts(ctx, ctx.true_value, src_lane_id));
                }
                return subgroup();
            }
            const Id in_range{ctx.OpSLessThanEqual(ctx.U1, src_lane_id, clamp)};
            SetInBoundsFlag(inst, in_range);
            if (!StageSupportsSubgroups(ctx)) {
                return value;
            }
            const auto subgroup = [&] { return BroadcastLane(ctx, value, src_lane); };
            if (ctx.warp_shared) {
                const Id shared{SharedBroadcast(ctx, value, src_lane)};
                return ctx.OpSelect(
                    ctx.U32[1], in_range,
                    SharedOr(ctx, shared, subgroup, ShuffleCounts(ctx, in_range, src_lane_id)),
                    value);
            }
            return ctx.OpSelect(ctx.U32[1], in_range, subgroup(), value);
        }
        if (clamp_val.IsImmediate() && static_cast<s32>(clamp_val.U32()) < 0) {
            SetInBoundsFlag(inst, ctx.false_value);
            return value;
        }
        const Id src_thread_id{GuestLane(ctx, index)};
        const bool always_in_bounds{
            clamp_val.IsImmediate() && static_cast<s32>(clamp_val.U32()) >= 31};
        const Id in_range{
            always_in_bounds ? ctx.true_value
                             : ctx.OpSLessThanEqual(ctx.U1, src_thread_id, clamp)};
        SetInBoundsFlag(inst, in_range);
        if (!StageSupportsSubgroups(ctx)) {
            return value;
        }
        const auto subgroup = [&] {
            return ShuffleAbsolute(ctx, value, HostThreadIdCached(ctx, src_thread_id),
                                   UseShuffleFallback(ctx));
        };
        if (always_in_bounds) {
            if (ctx.warp_shared) {
                return SharedOr(ctx, SharedShuffle(ctx, value, src_thread_id), subgroup,
                                ShuffleCounts(ctx, ctx.true_value, src_thread_id));
            }
            return subgroup();
        }
        if (ctx.warp_shared) {
            const Id shared{SharedShuffle(ctx, value, src_thread_id)};
            return ctx.OpSelect(
                ctx.U32[1], in_range,
                SharedOr(ctx, shared, subgroup, ShuffleCounts(ctx, in_range, src_thread_id)),
                value);
        }
        return ctx.OpSelect(ctx.U32[1], in_range, subgroup(), value);
    }
    // Wave 87 B7: Segmented 4-lane quad SHFL.IDX (segment == 28, clamp == 3) -> native QuadBroadcast.
    if (!ctx.warp_shared && ShflFastIdiomsOn() && Shader::W86WarpShflNoLoopEnabled() &&
        segment.IsImmediate() && segment.U32() == 28U && clamp_val.IsImmediate() &&
        clamp_val.U32() == 3U && ctx.profile.has_quad_broadcast &&
        (ctx.stage == Stage::Fragment ||
         (ctx.stage == Stage::Compute && (ctx.workgroup_size[0] % 4U) == 0U))) {
        SetInBoundsFlag(inst, ctx.true_value);
        if (!StageSupportsSubgroups(ctx)) {
            return value;
        }
        ctx.uses_quad_broadcast = true;
        Shader::GetW86S3Stats().shfl_quad_bcast.fetch_add(1, std::memory_order_relaxed);
        if (lane.IsImmediate()) {
            return ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], SubgroupScope(ctx), value,
                                                      ctx.Const(lane.U32() & 3U));
        }
        const Id bit0{ctx.OpINotEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(1U)),
                                      ctx.u32_zero_value)};
        const Id bit1{ctx.OpINotEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(2U)),
                                      ctx.u32_zero_value)};
        const Id sg{SubgroupScope(ctx)};
        const Id q0{ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], sg, value, ctx.Const(0U))};
        const Id q1{ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], sg, value, ctx.Const(1U))};
        const Id q2{ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], sg, value, ctx.Const(2U))};
        const Id q3{ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], sg, value, ctx.Const(3U))};
        const Id lo{ctx.OpSelect(ctx.U32[1], bit0, q1, q0)};
        const Id hi{ctx.OpSelect(ctx.U32[1], bit0, q3, q2)};
        return ctx.OpSelect(ctx.U32[1], bit1, hi, lo);
    }
    const Id not_seg_mask{ctx.OpNot(ctx.U32[1], segmentation_mask)};
    const Id thread_id{EmitLaneId(ctx)};
    const Id min_thread_id{ComputeMinThreadId(ctx, thread_id, segmentation_mask)};
    const Id max_thread_id{ComputeMaxThreadId(ctx, min_thread_id, clamp, not_seg_mask)};

    const Id lhs{ctx.OpBitwiseAnd(ctx.U32[1], GuestLane(ctx, index), not_seg_mask)};
    const Id src_thread_id{ctx.OpBitwiseOr(ctx.U32[1], lhs, min_thread_id)};
    const Id in_range{ctx.OpSLessThanEqual(ctx.U1, src_thread_id, max_thread_id)};

    SetInBoundsFlag(inst, in_range);
    if (!StageSupportsSubgroups(ctx)) {
        return value;
    }
    if (lane.IsImmediate() && segment.IsImmediate() && segment.U32() == 0) {
        const auto subgroup = [&] { return BroadcastLane(ctx, value, lane.U32() & 31); };
        if (ctx.warp_shared) {
            const Id source{ctx.Const(lane.U32() & 31)};
            const Id shared{SharedBroadcast(ctx, value, lane.U32() & 31)};
            return ctx.OpSelect(ctx.U32[1], in_range,
                                SharedOr(ctx, shared, subgroup, ShuffleCounts(ctx, in_range, source)),
                                value);
        }
        return ctx.OpSelect(ctx.U32[1], in_range, subgroup(), value);
    }
    const auto subgroup = [&] {
        return ShuffleAbsolute(ctx, value, HostThreadIdCached(ctx, src_thread_id), UseShuffleFallback(ctx));
    };
    if (ctx.warp_shared) {
        const Id shared{SharedShuffle(ctx, value, src_thread_id)};
        return ctx.OpSelect(ctx.U32[1], in_range,
                            SharedOr(ctx, shared, subgroup, ShuffleCounts(ctx, in_range, src_thread_id)),
                            value);
    }
    return ctx.OpSelect(ctx.U32[1], in_range, subgroup(), value);
}

Id EmitShuffleUp(EmitContext& ctx, IR::Inst* inst, Id value, Id index, Id clamp,
                 Id segmentation_mask) {
    if (!StageSupportsSubgroups(ctx)) {
        SetInBoundsFlag(inst, ctx.false_value);
        return value;
    }
    const Id delta{GuestLane(ctx, index)};
    const Id thread_id{EmitLaneId(ctx)};
    const Id max_thread_id{GetMaxThreadId(ctx, thread_id, clamp, segmentation_mask)};
    const Id src_thread_id{ctx.OpISub(ctx.U32[1], thread_id, delta)};
    const Id in_range{ctx.OpSGreaterThanEqual(ctx.U1, src_thread_id, max_thread_id)};

    SetInBoundsFlag(inst, in_range);
    const auto subgroup = [&] {
        return ShuffleRelative(ctx, value, delta, src_thread_id, spv::Op::OpGroupNonUniformShuffleUp);
    };
    if (ctx.warp_shared) {
        const Id shared{SharedShuffle(ctx, value, src_thread_id)};
        return ctx.OpSelect(ctx.U32[1], in_range,
                            SharedOr(ctx, shared, subgroup, ShuffleCounts(ctx, in_range, src_thread_id)),
                            value);
    }
    return ctx.OpSelect(ctx.U32[1], in_range, subgroup(), value);
}

Id EmitShuffleDown(EmitContext& ctx, IR::Inst* inst, Id value, Id index, Id clamp,
                   Id segmentation_mask) {
    if (!StageSupportsSubgroups(ctx)) {
        SetInBoundsFlag(inst, ctx.false_value);
        return value;
    }
    const Id delta{GuestLane(ctx, index)};
    const Id thread_id{EmitLaneId(ctx)};
    const Id max_thread_id{GetMaxThreadId(ctx, thread_id, clamp, segmentation_mask)};
    const Id src_thread_id{ctx.OpIAdd(ctx.U32[1], thread_id, delta)};
    const Id in_range{ctx.OpSLessThanEqual(ctx.U1, src_thread_id, max_thread_id)};

    SetInBoundsFlag(inst, in_range);
    const auto subgroup = [&] {
        return ShuffleRelative(ctx, value, delta, src_thread_id, spv::Op::OpGroupNonUniformShuffleDown);
    };
    if (ctx.warp_shared) {
        const Id shared{SharedShuffle(ctx, value, src_thread_id)};
        return ctx.OpSelect(ctx.U32[1], in_range,
                            SharedOr(ctx, shared, subgroup, ShuffleCounts(ctx, in_range, src_thread_id)),
                            value);
    }
    return ctx.OpSelect(ctx.U32[1], in_range, subgroup(), value);
}

Id EmitShuffleButterfly(EmitContext& ctx, IR::Inst* inst, Id value, Id index, Id clamp,
                        Id segmentation_mask) {
    if (!StageSupportsSubgroups(ctx)) {
        SetInBoundsFlag(inst, ctx.false_value);
        return value;
    }
    const IR::Value clamp_val{inst->Arg(2).Resolve()};
    const IR::Value segment{inst->Arg(3).Resolve()};
    if (clamp_val.IsImmediate() && clamp_val.U32() == 31U && segment.IsImmediate() &&
        segment.U32() == 0U) {
        SetInBoundsFlag(inst, ctx.true_value);
        const Id mask{GuestLane(ctx, index)};
        const auto subgroup = [&] {
            return UseShuffleFallback(ctx)
                       ? ShuffleAbsolute(ctx, value,
                                         HostThreadId(ctx, ctx.OpBitwiseXor(ctx.U32[1],
                                                                            EmitLaneId(ctx), mask)),
                                         true)
                       : ctx.OpGroupNonUniformShuffleXor(ctx.U32[1], SubgroupScope(ctx), value,
                                                         mask);
        };
        if (ctx.warp_shared) {
            const Id src_thread_id{ctx.OpBitwiseXor(ctx.U32[1], EmitLaneId(ctx), mask)};
            return SharedOr(ctx, SharedShuffle(ctx, value, src_thread_id), subgroup,
                            ShuffleCounts(ctx, ctx.true_value, src_thread_id));
        }
        return subgroup();
    }
    const Id mask{GuestLane(ctx, index)};
    const Id thread_id{EmitLaneId(ctx)};
    const Id max_thread_id{GetMaxThreadId(ctx, thread_id, clamp, segmentation_mask)};
    const Id src_thread_id{ctx.OpBitwiseXor(ctx.U32[1], thread_id, mask)};
    const Id in_range{ctx.OpSLessThanEqual(ctx.U1, src_thread_id, max_thread_id)};

    SetInBoundsFlag(inst, in_range);
    // (claysong) through the broadcasts where shuffles are broken (UseShuffleFallback: AMD's fragment stages, Lichii #273),
    // as the absolute and relative shuffles are; #273 left SHFL.BFLY native, and some of Forest Village's plants use it
    const auto subgroup = [&] {
        return UseShuffleFallback(ctx)
                   ? ShuffleAbsolute(ctx, value, HostThreadIdCached(ctx, src_thread_id), true)
                   : ctx.OpGroupNonUniformShuffleXor(ctx.U32[1], SubgroupScope(ctx), value, mask);
    };
    if (ctx.warp_shared) {
        const Id shared{SharedShuffle(ctx, value, src_thread_id)};
        return ctx.OpSelect(ctx.U32[1], in_range,
                            SharedOr(ctx, shared, subgroup, ShuffleCounts(ctx, in_range, src_thread_id)),
                            value);
    }
    return ctx.OpSelect(ctx.U32[1], in_range, subgroup(), value);
}

Id EmitQuadBroadcast(EmitContext& ctx, Id value, Id lane) {
    if (ctx.profile.support_quad_shuffles) {
        return ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], SubgroupScope(ctx), value, lane);
    }
    const Id base{ctx.OpBitwiseAnd(ctx.U32[1], GetThreadId(ctx), ctx.Const(~3u))};
    const Id local_lane{ctx.OpBitwiseAnd(ctx.U32[1], lane, ctx.Const(3u))};
    const Id src_thread_id{ctx.OpBitwiseOr(ctx.U32[1], base, local_lane)};
    return ShuffleAbsolute(ctx, value, src_thread_id,
                           ctx.profile.has_broken_spirv_subgroup_shuffle);
}

Id EmitQuadSwap(EmitContext& ctx, Id value, Id direction) {
    if (ctx.profile.support_quad_shuffles) {
        const Id result{
            ctx.OpGroupNonUniformQuadBroadcast(ctx.U32[1], SubgroupScope(ctx), value, direction)};
        ctx.opcode_rewrites.emplace_back(result.value, spv::Op::OpGroupNonUniformQuadSwap);
        return result;
    }
    const Id xor_mask{ctx.OpIAdd(ctx.U32[1], direction, ctx.Const(1u))};
    // (claysong) not through UseShuffleFallback's broadcasts: a program with quad shuffles alone (uses_quad_shuffles) has
    // neither the lane id input nor the ballot capability they need, and the SPIR-V made with them crashed the start
    return ctx.OpGroupNonUniformShuffleXor(ctx.U32[1], SubgroupScope(ctx), value, xor_mask);
}

namespace {
// W79 MAIN-V4-5A: constant-swizzle FSwizzleAdd lowering. The LUT path computes, per quad lane k
// with mode m = (swizzle >> 2k) & 3:  a * lut_a[m] + b * lut_b[m]  with
// lut_a = {-1, +1, -1, 0} and lut_b = {-1, -1, +1, -1}. Multiplication by +-1 is exact (incl.
// +-0 and +-inf), so a * lut_a[m] == {-a, a, -a, a * 0} and b * lut_b[m] == {-b, -b, b, -b}
// bit for bit for every non-NaN input; the final OpFAdd is kept, so results are identical to the
// LUT path (NaN in -> NaN out in both; SPIR-V leaves NaN sign/payload unspecified in both).
// Mode 3 keeps the real a * 0.0 product (it is NaN for a = +-inf/NaN and -0 for negative a, so
// it can not be replaced by +0.0); NoContraction keeps drivers from folding it to 0.0.
// The quad lane is GetThreadId(ctx) & 3 exactly like the LUT path (Wave64 host lanes 32..63
// keep the same lane mod 4).
Id EmitFSwizzleAddImm(EmitContext& ctx, Id op_a, Id op_b, u32 swizzle) {
    std::array<u32, 4> mode{};
    for (u32 k = 0; k < 4; ++k) {
        mode[k] = (swizzle >> (k * 2U)) & 3U;
    }
    Id neg_a{};
    Id zero_a{};
    Id neg_b{};
    const auto x_of = [&](u32 m) -> Id {
        switch (m) {
        case 1:
            return op_a;
        case 3:
            if (!Sirit::ValidId(zero_a)) {
                zero_a = ctx.OpFMul(ctx.F32[1], op_a, ctx.f32_zero_value);
                ctx.Decorate(zero_a, spv::Decoration::NoContraction);
            }
            return zero_a;
        default:
            if (!Sirit::ValidId(neg_a)) {
                neg_a = ctx.OpFNegate(ctx.F32[1], op_a);
            }
            return neg_a;
        }
    };
    const auto y_of = [&](u32 m) -> Id {
        if (m == 2) {
            return op_b;
        }
        if (!Sirit::ValidId(neg_b)) {
            neg_b = ctx.OpFNegate(ctx.F32[1], op_b);
        }
        return neg_b;
    };
    const Id lane{GetThreadId(ctx)};
    if (lane.value == ctx.u32_zero_value.value) {
        // No subgroup support in this stage: the LUT path always selects quad lane 0.
        return ctx.OpFAdd(ctx.F32[1], x_of(mode[0]), y_of(mode[0]));
    }
    Id bit0{};
    Id bit1{};
    Id xor01{};
    Id lane3{};
    const Id one{ctx.Const(1U)};
    const auto get_bit0 = [&]() -> Id {
        if (!Sirit::ValidId(bit0)) {
            bit0 = ctx.OpINotEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], lane, one),
                                   ctx.u32_zero_value);
        }
        return bit0;
    };
    const auto get_bit1 = [&]() -> Id {
        if (!Sirit::ValidId(bit1)) {
            bit1 = ctx.OpINotEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], lane, ctx.Const(2U)),
                                   ctx.u32_zero_value);
        }
        return bit1;
    };
    const auto get_xor01 = [&]() -> Id {
        if (!Sirit::ValidId(xor01)) {
            const Id x{ctx.OpBitwiseXor(ctx.U32[1], lane,
                                        ctx.OpShiftRightLogical(ctx.U32[1], lane, one))};
            xor01 = ctx.OpINotEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], x, one),
                                    ctx.u32_zero_value);
        }
        return xor01;
    };
    const auto lane_in_mask = [&](u32 mask) -> Id {
        if (!Sirit::ValidId(lane3)) {
            lane3 = ctx.OpBitwiseAnd(ctx.U32[1], lane, ctx.Const(3U));
        }
        const Id bit{ctx.OpBitwiseAnd(
            ctx.U32[1], ctx.OpShiftRightLogical(ctx.U32[1], ctx.Const(mask), lane3), one)};
        return ctx.OpINotEqual(ctx.U1, bit, ctx.u32_zero_value);
    };
    // Picks v[lane & 3] with as few selects as possible.
    const auto pick = [&](const std::array<Id, 4>& v) -> Id {
        const auto eq = [&](size_t i, size_t j) { return v[i].value == v[j].value; };
        if (eq(0, 1) && eq(0, 2) && eq(0, 3)) {
            return v[0];
        }
        if (eq(0, 1) && eq(2, 3)) {
            return ctx.OpSelect(ctx.F32[1], get_bit1(), v[2], v[0]);
        }
        if (eq(0, 2) && eq(1, 3)) {
            return ctx.OpSelect(ctx.F32[1], get_bit0(), v[1], v[0]);
        }
        if (eq(0, 3) && eq(1, 2)) {
            return ctx.OpSelect(ctx.F32[1], get_xor01(), v[1], v[0]);
        }
        // Exactly two distinct values (one lane differs): one generic mask test + one select.
        u32 other_mask{0};
        size_t other{0};
        bool two_values{true};
        for (size_t k = 1; k < 4; ++k) {
            if (eq(k, 0)) {
                continue;
            }
            if (other_mask == 0) {
                other = k;
            } else if (!eq(k, other)) {
                two_values = false;
                break;
            }
            other_mask |= 1U << k;
        }
        if (two_values) {
            return ctx.OpSelect(ctx.F32[1], lane_in_mask(other_mask), v[other], v[0]);
        }
        const Id lo{eq(0, 1) ? v[0] : ctx.OpSelect(ctx.F32[1], get_bit0(), v[1], v[0])};
        const Id hi{eq(2, 3) ? v[2] : ctx.OpSelect(ctx.F32[1], get_bit0(), v[3], v[2])};
        return ctx.OpSelect(ctx.F32[1], get_bit1(), hi, lo);
    };
    std::array<Id, 4> xs{};
    std::array<Id, 4> ys{};
    for (u32 k = 0; k < 4; ++k) {
        xs[k] = x_of(mode[k]);
    }
    for (u32 k = 0; k < 4; ++k) {
        ys[k] = y_of(mode[k]);
    }
    const Id x{pick(xs)};
    const Id y{pick(ys)};
    return ctx.OpFAdd(ctx.F32[1], x, y);
}
} // Anonymous namespace

Id EmitFSwizzleAdd(EmitContext& ctx, Id op_a, Id op_b, const IR::Value& swizzle_value) {
    if (Shader::W79FswzImmEnabled()) {
        const IR::Value resolved{swizzle_value.Resolve()};
        if (resolved.IsImmediate()) {
            return EmitFSwizzleAddImm(ctx, op_a, op_b, resolved.U32());
        }
    }
    const Id swizzle{ctx.Def(swizzle_value)};
    const Id three{ctx.Const(3U)};
    Id mask{GetThreadId(ctx)};
    mask = ctx.OpBitwiseAnd(ctx.U32[1], mask, three);
    mask = ctx.OpShiftLeftLogical(ctx.U32[1], mask, ctx.Const(1U));
    mask = ctx.OpShiftRightLogical(ctx.U32[1], swizzle, mask);
    mask = ctx.OpBitwiseAnd(ctx.U32[1], mask, three);

    const Id modifier_a{ctx.OpVectorExtractDynamic(ctx.F32[1], ctx.fswzadd_lut_a, mask)};
    const Id modifier_b{ctx.OpVectorExtractDynamic(ctx.F32[1], ctx.fswzadd_lut_b, mask)};

    const Id result_a{ctx.OpFMul(ctx.F32[1], op_a, modifier_a)};
    const Id result_b{ctx.OpFMul(ctx.F32[1], op_b, modifier_b)};
    return ctx.OpFAdd(ctx.F32[1], result_a, result_b);
}

Id EmitDPdxFine(EmitContext& ctx, Id op_a) {
    return ctx.OpDPdxFine(ctx.F32[1], op_a);
}

Id EmitDPdyFine(EmitContext& ctx, Id op_a) {
    return ctx.OpDPdyFine(ctx.F32[1], op_a);
}

Id EmitDPdxCoarse(EmitContext& ctx, Id op_a) {
    return ctx.OpDPdxCoarse(ctx.F32[1], op_a);
}

Id EmitDPdyCoarse(EmitContext& ctx, Id op_a) {
    return ctx.OpDPdyCoarse(ctx.F32[1], op_a);
}

// (claysong) HMMA in software (mma_software.h): the 32 lanes' fragments through subgroup operations in one helper function,
// accumulated with FMA in f32 and rounded to f16 after every 8 columns of K, as HMMA.F16 does. It needs no cooperative matrices
// (RX_VK_MMA_SOFTWARE=1, vk_coopmat.cpp); the form is the one vk_coopmat.cpp's self-test chose for this device (mma_software_form).
void DefineSoftwareMatrixFunction(EmitContext& ctx, const IR::Program& program) {
    ctx.AddCapability(spv::Capability::GroupNonUniform);
    ctx.AddCapability(spv::Capability::GroupNonUniformShuffle);
    if (!ctx.profile.SupportsSubgroupStage(ctx.stage) || ctx.profile.has_broken_spirv_subgroup_shuffle)
        throw NotImplementedException("Software HMMA requires subgroup shuffle support");
    const auto form = static_cast<SoftwareMmaForm>(mma_software_form);
    const bool quad = form != SoftwareMmaForm::Loop && mma_software_quad;
    if (quad) ctx.AddCapability(spv::Capability::GroupNonUniformQuad);
    const SoftwareMmaTypes types{ctx.U32[1], ctx.U32[2], ctx.U32[4], ctx.F32[1], ctx.F32[2], ctx.F16[1], ctx.U1, ctx.F16[2]};
    // (B through a workgroup memory tile a subgroup, mma_software.h: where the self-test passed it, in a compute program pinned to
    // 32 lanes (profile_pinned) whose subgroups are full: the device has computeFullSubgroups (mma_software_full_subgroups) and the
    // workgroup's X width is a multiple of 32, where vk_draw.cpp pin_subgroup asks REQUIRE_FULL_SUBGROUPS; its own workgroup
    // memory and the tiles within the device's. Not in a program with an explicit workgroup layout and workgroup memory of its own
    // (EmitContext::DefineSharedMemory: every workgroup variable a Block from byte 0), a layout the self-test does not run and the
    // renderer does not enable (make_profile leaves support_explicit_workgroup_layout off): such a program keeps the shuffles)
    SoftwareMmaStagedB staged{};
    const auto& wg = program.workgroup_size;
    const u32 invocations = wg[0] * wg[1] * wg[2];
    const u32 own = (program.shared_memory_size + 15U) & ~15U, tiles = invocations / 32;
    const bool explicit_layout = ctx.uses_explicit_workgroup_layout && program.shared_memory_size != 0;
    const bool full_subgroups = mma_software_full_subgroups && ctx.stage == Stage::Compute &&
                                !ctx.profile.warp_size_potentially_larger_than_guest && ctx.profile.max_subgroup_size == 32 &&
                                invocations && wg[0] % 32 == 0;
    const bool stage_b = form != SoftwareMmaForm::Loop && mma_software_staged_b && !explicit_layout &&
                         full_subgroups && own + tiles * kSoftwareMmaTileBytes <= mma_software_staged_b;
    if (stage_b) {
        // (without an explicit layout the driver lays the variables out, and an array has no stride. Its length a signed
        // constant, as DefineSharedWarp's: Sirit gives back the type already made for the same words, and u32x4 arrays made for
        // blocks (constant buffers) carry an ArrayStride)
        const Id array{ctx.TypeArray(ctx.U32[4], ctx.SConst(static_cast<s32>(tiles * kSoftwareMmaTileVectors)))};
        staged.tile = ctx.AddGlobalVariable(ctx.TypePointer(spv::StorageClass::Workgroup, array), spv::StorageClass::Workgroup);
        ctx.Name(staged.tile, "mma_b_tiles");
        ctx.interfaces.push_back(staged.tile);
        staged.subgroup_id = ctx.AddGlobalVariable(ctx.TypePointer(spv::StorageClass::Input, ctx.U32[1]), spv::StorageClass::Input);
        ctx.Decorate(staged.subgroup_id, spv::Decoration::BuiltIn, spv::BuiltIn::SubgroupId);
        ctx.interfaces.push_back(staged.subgroup_id);
        staged.u32_pointer = ctx.TypePointer(spv::StorageClass::Workgroup, ctx.U32[1]);
        staged.u32x4_pointer = ctx.TypePointer(spv::StorageClass::Workgroup, ctx.U32[4]);
    }
    ctx.software_matrix_function =
        DefineSoftwareMma(ctx, types, ctx.subgroup_local_invocation_id, form, quad, stage_b ? &staged : nullptr);
}


bool Wmma16Fits(const Profile& profile, const IR::Program& program) {
    // (only where every subgroup is full: the cooperative matrix operations and the subgroup barriers then run with all
    // 32 lanes, as the startup test checked them. Otherwise the software multiply)
    if (program.stage != Stage::Compute || !mma_wmma16_full_subgroups || program.workgroup_size[0] == 0 || program.workgroup_size[0] % 32 != 0) return false;
    const uint64_t threads = uint64_t(program.workgroup_size[0]) * program.workgroup_size[1] * program.workgroup_size[2];
    if (!threads || threads > 32ull * mma_wmma16_max_subgroups || profile.warp_size_potentially_larger_than_guest || profile.max_subgroup_size != 32) return false;
    const uint64_t subgroups = (threads + 31) / 32;
    // (EmitContext::DefineSharedMemory uses_explicit_workgroup_layout)
    const bool explicit_layout = profile.support_explicit_workgroup_layout &&
                                 (!program.info.uses_int8 || profile.support_workgroup_layout_8bit_access) &&
                                 (!program.info.uses_int16 || profile.support_workgroup_layout_16bit_access) &&
                                 program.shared_memory_size != 0;
    const uint64_t own_bytes = explicit_layout ? (uint64_t(program.shared_memory_size) + 15) & ~15ull : (uint64_t(program.shared_memory_size) + 3) & ~3ull;
    return mma_wmma16_shared_limit == 0 || own_bytes + subgroups * mma_wmma16_tile_words * 4 + 4 <= mma_wmma16_shared_limit;
}

// (claysong, AMD RDNA 3/4) HMMA_nx2 on 16x16x16 cooperative matrices (mma_layout.h mma_wmma16). Each subgroup has 512
// words of workgroup memory past the program's own: A (row major), B's K halves 0-7 and 8-15 (column major, the
// other half's rows zero) and C/D (row major), every 16x16 f16. The lanes write their fragments at the console's
// positions (PTX m16n8k16) and zeros where B and C have no columns 8-15, the device loads the tiles in its own
// layout, D = A*B_hi + (A*B_lo + C) is rounded to f16 between the two as HMMA.F16 does, and each lane reads its two
// words of D back. False when the tiles do not fit the device's shared memory: the program then takes the software
// multiply.
bool DefineWmma16MatrixFunction(EmitContext& ctx, const IR::Program& program) {
    if (!Wmma16Fits(ctx.profile, program)) return false;
    const u32 threads = std::max(1U, program.workgroup_size[0] * program.workgroup_size[1] * program.workgroup_size[2]);
    const u32 subgroups = (threads + 31) / 32;
    const bool explicit_layout = ctx.uses_explicit_workgroup_layout && program.shared_memory_size != 0;
    const u32 offset_bytes = explicit_layout ? (program.shared_memory_size + 15U) & ~15U : 0U;
    const u32 words = subgroups * mma_wmma16_tile_words;

    const Id u32ty{ctx.U32[1]};
    const Id word_pointer{ctx.TypePointer(spv::StorageClass::Workgroup, u32ty)};
    const Id array_type{ctx.TypeArray(u32ty, ctx.Const(words))};
    Id scratch{};
    if (explicit_layout) {
        // (all the Workgroup variables are blocks over the same memory: these words follow the program's. The second
        // member keeps the structure distinct from the program's own single-member ones, decorated at offset 0)
        ctx.Decorate(array_type, spv::Decoration::ArrayStride, 4U);
        const Id block{ctx.TypeStruct(array_type, u32ty)};
        ctx.MemberDecorate(block, 0U, spv::Decoration::Offset, offset_bytes);
        ctx.MemberDecorate(block, 1U, spv::Decoration::Offset, offset_bytes + words * 4);
        ctx.Decorate(block, spv::Decoration::Block);
        scratch = ctx.AddGlobalVariable(ctx.TypePointer(spv::StorageClass::Workgroup, block),
                                        spv::StorageClass::Workgroup);
        ctx.Decorate(scratch, spv::Decoration::Aliased);
    } else {
        scratch = ctx.AddGlobalVariable(ctx.TypePointer(spv::StorageClass::Workgroup, array_type),
                                        spv::StorageClass::Workgroup);
    }
    ctx.interfaces.push_back(scratch);
    ctx.AddCapability(spv::Capability::GroupNonUniform);
    const Id subgroup_id{ctx.AddGlobalVariable(ctx.TypePointer(spv::StorageClass::Input, u32ty),
                                               spv::StorageClass::Input)};
    ctx.Decorate(subgroup_id, spv::Decoration::BuiltIn, spv::BuiltIn::SubgroupId);
    ctx.interfaces.push_back(subgroup_id);

    const auto imm = [&](u32 v) { return ctx.Const(v); };
    const auto add = [&](Id a, Id b) { return ctx.OpIAdd(u32ty, a, b); };
    const auto at = [&](Id index) {
        return explicit_layout ? ctx.OpAccessChain(word_pointer, scratch, ctx.u32_zero_value, index)
                               : ctx.OpAccessChain(word_pointer, scratch, index);
    };
    const auto store = [&](Id index, Id value) { ctx.OpStore(at(index), value, spv::MemoryAccessMask::NonPrivatePointer); };
    const auto load = [&](Id index) { return ctx.OpLoad(u32ty, at(index), spv::MemoryAccessMask::NonPrivatePointer); };
    const Id subgroup_scope{imm(static_cast<u32>(spv::Scope::Subgroup))};
    const auto barrier = [&] {
        ctx.OpControlBarrier(subgroup_scope, subgroup_scope,
                             imm(static_cast<u32>(spv::MemorySemanticsMask::AcquireRelease |
                                                  spv::MemorySemanticsMask::WorkgroupMemory |
                                                  spv::MemorySemanticsMask::MakeAvailable |
                                                  spv::MemorySemanticsMask::MakeVisible)));
    };
    const Id f16{ctx.F16[1]};
    const auto type = [&](spv::CooperativeMatrixUse use) {
        return ctx.TypeCooperativeMatrixKHR(f16, subgroup_scope, imm(16), imm(16), imm(static_cast<u32>(use)));
    };
    const Id a_type{type(spv::CooperativeMatrixUse::MatrixAKHR)};
    const Id b_type{type(spv::CooperativeMatrixUse::MatrixBKHR)};
    const Id c_type{type(spv::CooperativeMatrixUse::MatrixAccumulatorKHR)};

    const Id fn_type{ctx.TypeFunction(ctx.U32[2], ctx.U32[4], ctx.U32[2], ctx.U32[2])};
    const Id fn{ctx.OpFunction(ctx.U32[2], spv::FunctionControlMask::DontInline, fn_type)};
    ctx.wmma16_function = fn;
    const Id matrix_a{ctx.OpFunctionParameter(ctx.U32[4])};
    const Id matrix_b{ctx.OpFunctionParameter(ctx.U32[2])};
    const Id matrix_c{ctx.OpFunctionParameter(ctx.U32[2])};
    ctx.AddLabel();
    const Id lane{ctx.OpBitwiseAnd(u32ty, ctx.OpLoad(u32ty, ctx.subgroup_local_invocation_id), imm(31))};
    const Id base{ctx.OpIMul(u32ty, ctx.OpLoad(u32ty, subgroup_id), imm(mma_wmma16_tile_words))};
    const Id g{ctx.OpShiftRightLogical(u32ty, lane, imm(2))};
    const Id i{ctx.OpBitwiseAnd(u32ty, lane, imm(3))};
    // the word of row (or column) g (+8) at word i (+4) of a region
    const auto word = [&](u32 region, u32 plus_rows, u32 plus_words) {
        return add(add(base, imm(region * 128 + plus_rows * 8 + plus_words)),
                   add(ctx.OpShiftLeftLogical(u32ty, g, imm(3)), i));
    };
    const Id zero{ctx.u32_zero_value};
    const auto part = [&](Id words, u32 index) { return ctx.OpCompositeExtract(u32ty, words, index); };
    constexpr u32 region_a = 0, region_b_lo = 1, region_b_hi = 2, region_c = 3;
    // Wait for any trailing region_c reads from a prior WMMA16 helper before writing region_c.
    barrier();
    store(word(region_a, 0, 0), part(matrix_a, 0));
    store(word(region_a, 8, 0), part(matrix_a, 1));
    store(word(region_a, 0, 4), part(matrix_a, 2));
    store(word(region_a, 8, 4), part(matrix_a, 3));
    store(word(region_b_lo, 0, 0), part(matrix_b, 0));
    store(word(region_b_lo, 0, 4), mma_wmma16_fast ? part(matrix_b, 1) : zero);
    store(word(region_b_lo, 8, 0), zero);
    store(word(region_b_lo, 8, 4), zero);
    if (!mma_wmma16_fast) {
        store(word(region_b_hi, 0, 0), zero);
        store(word(region_b_hi, 0, 4), part(matrix_b, 1));
        store(word(region_b_hi, 8, 0), zero);
        store(word(region_b_hi, 8, 4), zero);
    }
    store(word(region_c, 0, 0), part(matrix_c, 0));
    store(word(region_c, 8, 0), part(matrix_c, 1));
    store(word(region_c, 0, 4), zero);
    store(word(region_c, 8, 4), zero);
    barrier();
    const Id row_major{imm(0)}, column_major{imm(1)}, stride{imm(8)};
    const auto tile = [&](Id matrix_type, u32 region, Id layout) {
        return ctx.OpCooperativeMatrixLoadKHR(matrix_type, at(add(base, imm(region * 128))), layout, stride,
                                              spv::MemoryAccessMask::NonPrivatePointer);
    };
    const Id a{tile(a_type, region_a, row_major)};
    Id d{ctx.OpCooperativeMatrixMulAddKHR(c_type, a, tile(b_type, region_b_lo, column_major),
                                           tile(c_type, region_c, row_major))};
    if (!mma_wmma16_fast)
        d = ctx.OpCooperativeMatrixMulAddKHR(c_type, a, tile(b_type, region_b_hi, column_major), d);
    barrier();
    ctx.OpCooperativeMatrixStoreKHR(at(add(base, imm(region_c * 128))), d, row_major, stride,
                                    spv::MemoryAccessMask::NonPrivatePointer);
    barrier();
    const Id d0{load(word(region_c, 0, 0))};
    const Id d1{load(word(region_c, 8, 0))};
    ctx.OpReturnValue(ctx.OpCompositeConstruct(ctx.U32[2], d0, d1));
    ctx.OpFunctionEnd();
    return true;
}

// (claysong, AMD RDNA 3/3.5/4) Fused WMMA16 N-pair, zero-C, quad-A, and K-chain DontInline helpers + planner.
// Zero-C pairs skip region_c LDS stores/loads via OpCompositeConstruct(c_type, f16_zero) and cut barriers from 4 to 2.
// Quad-A fuses two zero-C pairs sharing canonical A, keeping A in a cooperative matrix register across both pairs.
// K-chain fuses a zero-C producer pair into its consuming accumulator pair, keeping the accumulator in registers.
void DefineWmma16PairFunction(EmitContext& ctx, const IR::Program& program) {
    if (ctx.interfaces.size() < 2) return;
    auto& fs = ctx.wmma16_fused;

    struct CanonKey4 {
        std::array<uintptr_t, 4> e{};
        bool operator==(const CanonKey4&) const = default;
    };
    struct CanonKey4Hash {
        size_t operator()(const CanonKey4& k) const noexcept {
            size_t h = 0;
            for (uintptr_t v : k.e) h ^= std::hash<uintptr_t>{}(v) + 0x9e3779b97f4a7c15ULL + (h << 6) + (h >> 2);
            return h;
        }
    };
    const auto encode_val = [](IR::Value v) -> uintptr_t {
        v = v.Resolve();
        if (v.IsEmpty()) return 0u;
        if (v.IsImmediate()) return (static_cast<uintptr_t>(v.U32()) << 2) | 1u;
        return reinterpret_cast<uintptr_t>(v.Inst());
    };
    const auto canon_a = [&](IR::Value a) -> CanonKey4 {
        a = a.Resolve();
        if (!a.IsEmpty() && !a.IsImmediate() && a.Inst()->GetOpcode() == IR::Opcode::CompositeConstructU32x4) {
            const IR::Inst* cc = a.Inst();
            return CanonKey4{{encode_val(cc->Arg(0)), encode_val(cc->Arg(1)), encode_val(cc->Arg(2)), encode_val(cc->Arg(3))}};
        }
        return CanonKey4{{encode_val(a), 0, 0, 0}};
    };
    const auto is_zero_c = [](IR::Value c) -> bool {
        c = c.Resolve();
        if (c.IsEmpty()) return false;
        if (c.IsImmediate()) return c.U32() == 0;
        const IR::Inst* inst = c.Inst();
        if (inst->GetOpcode() != IR::Opcode::CompositeConstructU32x2) return false;
        const IR::Value c0 = inst->Arg(0).Resolve(), c1 = inst->Arg(1).Resolve();
        return !c0.IsEmpty() && c0.IsImmediate() && c0.U32() == 0 &&
               !c1.IsEmpty() && c1.IsImmediate() && c1.U32() == 0;
    };
    const auto c_src_mma = [](IR::Value c) -> IR::Inst* {
        c = c.Resolve();
        if (c.IsEmpty() || c.IsImmediate()) return nullptr;
        IR::Inst* inst = c.Inst();
        if (inst->GetOpcode() == IR::Opcode::MatrixMulAddF16) return inst;
        if (inst->GetOpcode() != IR::Opcode::CompositeConstructU32x2) return nullptr;
        IR::Inst* src = nullptr;
        for (u32 idx = 0; idx < 2; ++idx) {
            const IR::Value e = inst->Arg(idx).Resolve();
            if (e.IsEmpty() || e.IsImmediate()) return nullptr;
            IR::Inst* ei = e.Inst();
            if (ei->GetOpcode() != IR::Opcode::CompositeExtractU32x2) return nullptr;
            const IR::Value k = ei->Arg(1).Resolve();
            if (k.IsEmpty() || !k.IsImmediate() || k.U32() != idx) return nullptr;
            const IR::Value m = ei->Arg(0).Resolve();
            if (m.IsEmpty() || m.IsImmediate() || m.Inst()->GetOpcode() != IR::Opcode::MatrixMulAddF16) return nullptr;
            if (src && src != m.Inst()) return nullptr;
            src = m.Inst();
        }
        return src;
    };
    const auto is_seg_barrier = [](IR::Opcode op) -> bool {
        return op == IR::Opcode::Barrier || op == IR::Opcode::WorkgroupMemoryBarrier ||
               op == IR::Opcode::DeviceMemoryBarrier;
    };

    std::unordered_map<const IR::Inst*, u32> global_uses;
    for (IR::Block* const blk : program.blocks) {
        for (IR::Inst& inst : blk->Instructions()) {
            const size_t nargs = inst.NumArgs();
            for (size_t k = 0; k < nargs; ++k) {
                const IR::Value v = inst.Arg(k);
                if (!v.IsEmpty() && !v.IsImmediate()) {
                    ++global_uses[v.Inst()];
                }
            }
        }
    }

    u32 next_a_id = 1;
    for (IR::Block* const block : program.blocks) {
        std::unordered_map<const IR::Inst*, u32> inst_pos;
        std::unordered_map<const IR::Inst*, u32> inst_seg;
        std::unordered_map<const IR::Inst*, std::vector<IR::Inst*>> uses;
        std::vector<IR::Inst*> mmas;
        u32 pos = 0, seg = 0;
        for (IR::Inst& inst : block->Instructions()) {
            inst_pos[&inst] = pos++;
            inst_seg[&inst] = seg;
            if (is_seg_barrier(inst.GetOpcode())) ++seg;
            const size_t nargs = inst.NumArgs();
            for (size_t k = 0; k < nargs; ++k) {
                const IR::Value v = inst.Arg(k);
                if (!v.IsEmpty() && !v.IsImmediate()) {
                    uses[v.Inst()].push_back(&inst);
                }
            }
            if (inst.GetOpcode() == IR::Opcode::MatrixMulAddF16) mmas.push_back(&inst);
        }
        if (mmas.size() < 2) continue;

        auto collect_defer = [&](IR::Inst* root, u32 limit_pos, std::vector<IR::Inst*>& out,
                                 std::unordered_set<const IR::Inst*>& seen) -> bool {
            bool ok = true;
            auto dfs = [&](auto& self, IR::Inst* node) -> void {
                auto it = uses.find(node);
                if (it == uses.end()) return;
                for (IR::Inst* u : it->second) {
                    const bool pure = (u->GetOpcode() == IR::Opcode::CompositeExtractU32x2 && node == root) ||
                                      (u->GetOpcode() == IR::Opcode::Identity && node != root);
                    if (pure) {
                        if (inst_pos[u] < limit_pos && seen.insert(u).second) out.push_back(u);
                        self(self, u);
                    } else if (inst_pos[u] <= limit_pos) {
                        ok = false;
                    }
                }
            };
            dfs(dfs, root);
            return ok;
        };

        auto has_no_external_uses = [&](const IR::Inst* node) -> bool {
            const auto git = global_uses.find(node);
            const u32 g = git == global_uses.end() ? 0u : git->second;
            const auto lit = uses.find(node);
            const u32 l = lit == uses.end() ? 0u : static_cast<u32>(lit->second.size());
            return g == l;
        };

        auto is_pure_k_feed = [&](IR::Inst* prod, IR::Inst* cons, std::vector<IR::Inst*>& dead_chain) -> bool {
            if (!has_no_external_uses(prod)) return false;
            const IR::Value cv = cons->Arg(2).Resolve();
            if (cv.IsEmpty() || cv.IsImmediate()) return false;
            IR::Inst* const c_node = cv.Inst();
            if (c_node == prod) {
                auto it = uses.find(prod);
                return it != uses.end() && it->second.size() == 1 && it->second[0] == cons;
            }
            if (c_node->GetOpcode() != IR::Opcode::CompositeConstructU32x2) return false;
            if (!has_no_external_uses(c_node)) return false;
            auto cit = uses.find(c_node);
            if (cit == uses.end() || cit->second.size() != 1 || cit->second[0] != cons) return false;
            bool ok = true;
            std::unordered_set<const IR::Inst*> seen;
            auto dfs = [&](auto& self, IR::Inst* node) -> void {
                if (!has_no_external_uses(node)) {
                    ok = false;
                    return;
                }
                auto it = uses.find(node);
                if (it == uses.end()) return;
                for (IR::Inst* u : it->second) {
                    if (u == c_node) continue;
                    const bool pure = (u->GetOpcode() == IR::Opcode::CompositeExtractU32x2 && node == prod) ||
                                      (u->GetOpcode() == IR::Opcode::Identity && node != prod);
                    if (pure) {
                        if (seen.insert(u).second) dead_chain.push_back(u);
                        self(self, u);
                    } else {
                        ok = false;
                    }
                }
            };
            dfs(dfs, prod);
            if (ok) dead_chain.push_back(c_node);
            return ok;
        };

        std::unordered_map<CanonKey4, u32, CanonKey4Hash> a_ids;
        std::unordered_map<u64, std::vector<IR::Inst*>> groups;
        std::vector<u64> group_order;
        for (IR::Inst* m : mmas) {
            const CanonKey4 ck = canon_a(m->Arg(0));
            auto [it, ins] = a_ids.emplace(ck, next_a_id);
            if (ins) ++next_a_id;
            const u64 gk = (static_cast<u64>(inst_seg[m]) << 32) | it->second;
            auto& vec = groups[gk];
            if (vec.empty()) group_order.push_back(gk);
            vec.push_back(m);
        }

        struct PlannedPair {
            u64 gk{};
            u32 seg{};
            IR::Inst* m0{};
            IR::Inst* m1{};
            bool zero_c{};
            bool consumed{};
            std::vector<IR::Inst*> deferred;
        };
        std::vector<PlannedPair> pairs;
        std::unordered_map<const IR::Inst*, size_t> pair_of_m0;

        for (u64 gk : group_order) {
            const auto& grp = groups[gk];
            size_t idx = 0;
            while (idx + 1 < grp.size()) {
                IR::Inst* m0 = grp[idx];
                IR::Inst* m1 = grp[idx + 1];
                std::vector<IR::Inst*> to_defer;
                std::unordered_set<const IR::Inst*> seen_defer;
                if (!collect_defer(m0, inst_pos[m1], to_defer, seen_defer)) {
                    ++idx;
                    continue;
                }
                std::sort(to_defer.begin(), to_defer.end(),
                          [&](const IR::Inst* a, const IR::Inst* b) { return inst_pos[a] < inst_pos[b]; });
                const bool zc = is_zero_c(m0->Arg(2)) && is_zero_c(m1->Arg(2));
                pair_of_m0[m0] = pairs.size();
                pairs.push_back({gk, inst_seg[m0], m0, m1, zc, false, std::move(to_defer)});
                idx += 2;
            }
        }

        // Pass 1: Fuse pure 2-step K-chains (zero-C producer pair -> consuming accumulator pair) into PairK2ZeroC.
        for (size_t ci = 0; ci < pairs.size(); ++ci) {
            auto& cp = pairs[ci];
            if (cp.consumed || cp.zero_c) continue;
            IR::Inst* const p0 = c_src_mma(cp.m0->Arg(2));
            IR::Inst* const p1 = c_src_mma(cp.m1->Arg(2));
            if (!p0 || !p1) continue;
            auto pit = pair_of_m0.find(p0);
            if (pit == pair_of_m0.end()) continue;
            auto& pp = pairs[pit->second];
            if (pp.consumed || !pp.zero_c || pp.m1 != p1 || pp.seg != cp.seg) continue;
            std::vector<IR::Inst*> dead_chain;
            if (!is_pure_k_feed(p0, cp.m0, dead_chain) || !is_pure_k_feed(p1, cp.m1, dead_chain)) continue;

            pp.consumed = true;
            cp.consumed = true;
            for (IR::Inst* d : dead_chain) fs.skip_insts.insert(d);
            for (IR::Inst* d : cp.deferred) fs.skip_insts.insert(d);
            for (IR::Inst* sk_m : {p0, p1, cp.m0}) {
                EmitContext::Wmma16Step sk{};
                sk.kind = EmitContext::Wmma16Step::Kind::Skip;
                fs.steps[sk_m] = std::move(sk);
            }
            EmitContext::Wmma16Step st{};
            st.kind = EmitContext::Wmma16Step::Kind::PairK2ZeroC;
            st.m0 = p0;
            st.m1 = p1;
            st.m2 = cp.m0;
            st.m3 = cp.m1;
            st.deferred_extracts = std::move(cp.deferred);
            fs.steps[cp.m1] = std::move(st);
        }

        // Pass 2: Fuse adjacent unconsumed zero-C pairs sharing canonical A into QuadZeroC.
        for (size_t i = 0; i + 1 < pairs.size(); ++i) {
            auto& p0 = pairs[i];
            auto& p1 = pairs[i + 1];
            if (p0.consumed || p1.consumed || !p0.zero_c || !p1.zero_c || p0.gk != p1.gk) continue;
            std::vector<IR::Inst*> to_defer;
            std::unordered_set<const IR::Inst*> seen_defer;
            const u32 lim = inst_pos[p1.m1];
            if (!collect_defer(p0.m0, lim, to_defer, seen_defer) ||
                !collect_defer(p0.m1, lim, to_defer, seen_defer) ||
                !collect_defer(p1.m0, lim, to_defer, seen_defer)) {
                continue;
            }
            std::sort(to_defer.begin(), to_defer.end(),
                      [&](const IR::Inst* a, const IR::Inst* b) { return inst_pos[a] < inst_pos[b]; });
            p0.consumed = true;
            p1.consumed = true;
            for (IR::Inst* d : to_defer) fs.skip_insts.insert(d);
            for (IR::Inst* sk_m : {p0.m0, p0.m1, p1.m0}) {
                EmitContext::Wmma16Step sk{};
                sk.kind = EmitContext::Wmma16Step::Kind::Skip;
                fs.steps[sk_m] = std::move(sk);
            }
            EmitContext::Wmma16Step st{};
            st.kind = EmitContext::Wmma16Step::Kind::QuadZeroC;
            st.m0 = p0.m0;
            st.m1 = p0.m1;
            st.m2 = p1.m0;
            st.m3 = p1.m1;
            st.deferred_extracts = std::move(to_defer);
            fs.steps[p1.m1] = std::move(st);
            ++i;
        }

        // Pass 3: Remaining pairs -> PairZeroC or Pair.
        for (auto& p : pairs) {
            if (p.consumed) continue;
            for (IR::Inst* d : p.deferred) fs.skip_insts.insert(d);
            EmitContext::Wmma16Step sk{};
            sk.kind = EmitContext::Wmma16Step::Kind::Skip;
            sk.m0 = p.m0;
            sk.m1 = p.m1;
            fs.steps[p.m0] = std::move(sk);

            EmitContext::Wmma16Step st{};
            st.kind = p.zero_c ? EmitContext::Wmma16Step::Kind::PairZeroC : EmitContext::Wmma16Step::Kind::Pair;
            st.m0 = p.m0;
            st.m1 = p.m1;
            st.deferred_extracts = std::move(p.deferred);
            fs.steps[p.m1] = std::move(st);
        }
    }

    if (fs.steps.empty()) return;

    const Id scratch{ctx.interfaces[ctx.interfaces.size() - 2]};
    const Id subgroup_id{ctx.interfaces.back()};
    const bool explicit_layout = ctx.uses_explicit_workgroup_layout && program.shared_memory_size != 0;

    const Id u32ty{ctx.U32[1]};
    const Id word_pointer{ctx.TypePointer(spv::StorageClass::Workgroup, u32ty)};
    const auto imm = [&](u32 v) { return ctx.Const(v); };
    const auto add = [&](Id a, Id b) { return ctx.OpIAdd(u32ty, a, b); };
    const auto at = [&](Id index) {
        return explicit_layout ? ctx.OpAccessChain(word_pointer, scratch, ctx.u32_zero_value, index)
                               : ctx.OpAccessChain(word_pointer, scratch, index);
    };
    const auto store = [&](Id index, Id value) { ctx.OpStore(at(index), value, spv::MemoryAccessMask::NonPrivatePointer); };
    const auto load = [&](Id index) { return ctx.OpLoad(u32ty, at(index), spv::MemoryAccessMask::NonPrivatePointer); };
    const Id subgroup_scope{imm(static_cast<u32>(spv::Scope::Subgroup))};
    const auto barrier = [&] {
        ctx.OpControlBarrier(subgroup_scope, subgroup_scope,
                             imm(static_cast<u32>(spv::MemorySemanticsMask::AcquireRelease |
                                                  spv::MemorySemanticsMask::WorkgroupMemory |
                                                  spv::MemorySemanticsMask::MakeAvailable |
                                                  spv::MemorySemanticsMask::MakeVisible)));
    };
    const Id f16{ctx.F16[1]};
    const auto type = [&](spv::CooperativeMatrixUse use) {
        return ctx.TypeCooperativeMatrixKHR(f16, subgroup_scope, imm(16), imm(16), imm(static_cast<u32>(use)));
    };
    const Id a_type{type(spv::CooperativeMatrixUse::MatrixAKHR)};
    const Id b_type{type(spv::CooperativeMatrixUse::MatrixBKHR)};
    const Id c_type{type(spv::CooperativeMatrixUse::MatrixAccumulatorKHR)};
    const Id f16_zero{ctx.Constant(f16, 0U)};
    const Id zero{ctx.u32_zero_value};
    const Id row_major{imm(0)}, column_major{imm(1)}, stride{imm(8)};
    const auto part = [&](Id words, u32 index) { return ctx.OpCompositeExtract(u32ty, words, index); };
    constexpr u32 region_a = 0, region_b_lo = 1, region_b_hi = 2, region_c = 3;

    fs.active = true;

    const auto emit_addr_setup = [&] {
        const Id plane{ctx.OpBitwiseAnd(u32ty, ctx.OpLoad(u32ty, ctx.subgroup_local_invocation_id), imm(31))};
        const Id pbase{ctx.OpIMul(u32ty, ctx.OpLoad(u32ty, subgroup_id), imm(mma_wmma16_tile_words))};
        const Id pg{ctx.OpShiftRightLogical(u32ty, plane, imm(2))};
        const Id pi{ctx.OpBitwiseAnd(u32ty, plane, imm(3))};
        const Id pgi{add(ctx.OpShiftLeftLogical(u32ty, pg, imm(3)), pi)};
        return std::pair{pbase, pgi};
    };
    const auto emit_store_a = [&](Id pbase, Id pgi, Id pa) {
        const auto pword = [&](u32 region, u32 plus_rows, u32 plus_words) {
            return add(add(pbase, imm(region * 128 + plus_rows * 8 + plus_words)), pgi);
        };
        store(pword(region_a, 0, 0), part(pa, 0));
        store(pword(region_a, 8, 0), part(pa, 1));
        store(pword(region_a, 0, 4), part(pa, 2));
        store(pword(region_a, 8, 4), part(pa, 3));
    };
    const auto emit_store_b = [&](Id pbase, Id pgi, Id pb0, Id pb1) {
        const auto pword = [&](u32 region, u32 plus_rows, u32 plus_words) {
            return add(add(pbase, imm(region * 128 + plus_rows * 8 + plus_words)), pgi);
        };
        if (mma_wmma16_fast) {
            store(pword(region_b_lo, 0, 0), part(pb0, 0));
            store(pword(region_b_lo, 0, 4), part(pb0, 1));
            store(pword(region_b_lo, 8, 0), part(pb1, 0));
            store(pword(region_b_lo, 8, 4), part(pb1, 1));
        } else {
            store(pword(region_b_lo, 0, 0), part(pb0, 0));
            store(pword(region_b_lo, 0, 4), zero);
            store(pword(region_b_lo, 8, 0), part(pb1, 0));
            store(pword(region_b_lo, 8, 4), zero);
            store(pword(region_b_hi, 0, 0), zero);
            store(pword(region_b_hi, 0, 4), part(pb0, 1));
            store(pword(region_b_hi, 8, 0), zero);
            store(pword(region_b_hi, 8, 4), part(pb1, 1));
        }
    };
    const auto emit_load_d = [&](Id pbase, Id pgi) {
        const auto pw = [&](u32 plus_rows, u32 plus_words) {
            return add(add(pbase, imm(region_c * 128 + plus_rows * 8 + plus_words)), pgi);
        };
        const Id d0_0{load(pw(0, 0))};
        const Id d0_1{load(pw(8, 0))};
        const Id d1_0{load(pw(0, 4))};
        const Id d1_1{load(pw(8, 4))};
        return ctx.OpCompositeConstruct(ctx.U32[4], d0_0, d0_1, d1_0, d1_1);
    };
    const auto ptile = [&](Id pbase, Id matrix_type, u32 region, Id layout) {
        return ctx.OpCooperativeMatrixLoadKHR(matrix_type, at(add(pbase, imm(region * 128))), layout, stride,
                                              spv::MemoryAccessMask::NonPrivatePointer);
    };

    // 1. General N-pair with non-zero C: pair_fn(a, b0, b1, c0, c1) -> U32[4]
    {
        const Id fn_type{ctx.TypeFunction(ctx.U32[4], ctx.U32[4], ctx.U32[2], ctx.U32[2], ctx.U32[2], ctx.U32[2])};
        fs.pair_fn = ctx.OpFunction(ctx.U32[4], spv::FunctionControlMask::DontInline, fn_type);
        const Id pa{ctx.OpFunctionParameter(ctx.U32[4])};
        const Id pb0{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pb1{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pc0{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pc1{ctx.OpFunctionParameter(ctx.U32[2])};
        ctx.AddLabel();
        const auto [pbase, pgi] = emit_addr_setup();
        barrier();
        emit_store_a(pbase, pgi, pa);
        emit_store_b(pbase, pgi, pb0, pb1);
        const auto pword = [&](u32 region, u32 plus_rows, u32 plus_words) {
            return add(add(pbase, imm(region * 128 + plus_rows * 8 + plus_words)), pgi);
        };
        store(pword(region_c, 0, 0), part(pc0, 0));
        store(pword(region_c, 8, 0), part(pc0, 1));
        store(pword(region_c, 0, 4), part(pc1, 0));
        store(pword(region_c, 8, 4), part(pc1, 1));
        barrier();
        const Id pa_mat{ptile(pbase, a_type, region_a, row_major)};
        Id pd{ctx.OpCooperativeMatrixMulAddKHR(c_type, pa_mat, ptile(pbase, b_type, region_b_lo, column_major),
                                               ptile(pbase, c_type, region_c, row_major))};
        if (!mma_wmma16_fast)
            pd = ctx.OpCooperativeMatrixMulAddKHR(c_type, pa_mat, ptile(pbase, b_type, region_b_hi, column_major), pd);
        barrier();
        ctx.OpCooperativeMatrixStoreKHR(at(add(pbase, imm(region_c * 128))), pd, row_major, stride,
                                        spv::MemoryAccessMask::NonPrivatePointer);
        barrier();
        ctx.OpReturnValue(emit_load_d(pbase, pgi));
        ctx.OpFunctionEnd();
    }

    // 2. Zero-C N-pair: pair_zero_c_fn(a, b0, b1) -> U32[4] (2 barriers, no C LDS store/load)
    {
        const Id fn_type{ctx.TypeFunction(ctx.U32[4], ctx.U32[4], ctx.U32[2], ctx.U32[2])};
        fs.pair_zero_c_fn = ctx.OpFunction(ctx.U32[4], spv::FunctionControlMask::DontInline, fn_type);
        const Id pa{ctx.OpFunctionParameter(ctx.U32[4])};
        const Id pb0{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pb1{ctx.OpFunctionParameter(ctx.U32[2])};
        ctx.AddLabel();
        const Id null_c{ctx.OpCompositeConstruct(c_type, f16_zero)};
        const auto [pbase, pgi] = emit_addr_setup();
        emit_store_a(pbase, pgi, pa);
        emit_store_b(pbase, pgi, pb0, pb1);
        barrier();
        const Id pa_mat{ptile(pbase, a_type, region_a, row_major)};
        Id pd{ctx.OpCooperativeMatrixMulAddKHR(c_type, pa_mat, ptile(pbase, b_type, region_b_lo, column_major), null_c)};
        if (!mma_wmma16_fast)
            pd = ctx.OpCooperativeMatrixMulAddKHR(c_type, pa_mat, ptile(pbase, b_type, region_b_hi, column_major), pd);
        ctx.OpCooperativeMatrixStoreKHR(at(add(pbase, imm(region_c * 128))), pd, row_major, stride,
                                        spv::MemoryAccessMask::NonPrivatePointer);
        barrier();
        ctx.OpReturnValue(emit_load_d(pbase, pgi));
        ctx.OpFunctionEnd();
    }

    // 3. Zero-C Quad-A: quad_zero_c_fn(a, b0, b1, b2, b3) -> {U32[4], U32[4]} (keeps A in cooperative matrix VGPRs)
    fs.quad_ret_type = ctx.TypeStruct(ctx.U32[4], ctx.U32[4]);
    {
        const Id fn_type{ctx.TypeFunction(fs.quad_ret_type, ctx.U32[4], ctx.U32[2], ctx.U32[2], ctx.U32[2], ctx.U32[2])};
        fs.quad_zero_c_fn = ctx.OpFunction(fs.quad_ret_type, spv::FunctionControlMask::DontInline, fn_type);
        const Id pa{ctx.OpFunctionParameter(ctx.U32[4])};
        const Id pb0{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pb1{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pb2{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pb3{ctx.OpFunctionParameter(ctx.U32[2])};
        ctx.AddLabel();
        const Id null_c{ctx.OpCompositeConstruct(c_type, f16_zero)};
        const auto [pbase, pgi] = emit_addr_setup();
        emit_store_a(pbase, pgi, pa);
        emit_store_b(pbase, pgi, pb0, pb1);
        barrier();
        const Id pa_mat{ptile(pbase, a_type, region_a, row_major)};
        Id pd0{ctx.OpCooperativeMatrixMulAddKHR(c_type, pa_mat, ptile(pbase, b_type, region_b_lo, column_major), null_c)};
        if (!mma_wmma16_fast)
            pd0 = ctx.OpCooperativeMatrixMulAddKHR(c_type, pa_mat, ptile(pbase, b_type, region_b_hi, column_major), pd0);
        ctx.OpCooperativeMatrixStoreKHR(at(add(pbase, imm(region_c * 128))), pd0, row_major, stride,
                                        spv::MemoryAccessMask::NonPrivatePointer);
        barrier();
        const Id res0{emit_load_d(pbase, pgi)};
        emit_store_b(pbase, pgi, pb2, pb3);
        barrier();
        Id pd1{ctx.OpCooperativeMatrixMulAddKHR(c_type, pa_mat, ptile(pbase, b_type, region_b_lo, column_major), null_c)};
        if (!mma_wmma16_fast)
            pd1 = ctx.OpCooperativeMatrixMulAddKHR(c_type, pa_mat, ptile(pbase, b_type, region_b_hi, column_major), pd1);
        ctx.OpCooperativeMatrixStoreKHR(at(add(pbase, imm(region_c * 128))), pd1, row_major, stride,
                                        spv::MemoryAccessMask::NonPrivatePointer);
        barrier();
        const Id res1{emit_load_d(pbase, pgi)};
        ctx.OpReturnValue(ctx.OpCompositeConstruct(fs.quad_ret_type, res0, res1));
        ctx.OpFunctionEnd();
    }

    // 4. Zero-C 2-step K-chain pair: pair_k2_zero_c_fn(a0, b00, b01, a1, b10, b11) -> U32[4]
    // Keeps the intermediate K-step accumulator in cooperative matrix VGPRs (eliminates intermediate CoopStore/load/C-store/CoopLoad).
    {
        const Id fn_type{ctx.TypeFunction(ctx.U32[4], ctx.U32[4], ctx.U32[2], ctx.U32[2], ctx.U32[4], ctx.U32[2], ctx.U32[2])};
        fs.pair_k2_zero_c_fn = ctx.OpFunction(ctx.U32[4], spv::FunctionControlMask::DontInline, fn_type);
        const Id pa0{ctx.OpFunctionParameter(ctx.U32[4])};
        const Id pb00{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pb01{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pa1{ctx.OpFunctionParameter(ctx.U32[4])};
        const Id pb10{ctx.OpFunctionParameter(ctx.U32[2])};
        const Id pb11{ctx.OpFunctionParameter(ctx.U32[2])};
        ctx.AddLabel();
        const Id null_c{ctx.OpCompositeConstruct(c_type, f16_zero)};
        const auto [pbase, pgi] = emit_addr_setup();
        emit_store_a(pbase, pgi, pa0);
        emit_store_b(pbase, pgi, pb00, pb01);
        barrier();
        const Id pa0_mat{ptile(pbase, a_type, region_a, row_major)};
        Id pd{ctx.OpCooperativeMatrixMulAddKHR(c_type, pa0_mat, ptile(pbase, b_type, region_b_lo, column_major), null_c)};
        if (!mma_wmma16_fast)
            pd = ctx.OpCooperativeMatrixMulAddKHR(c_type, pa0_mat, ptile(pbase, b_type, region_b_hi, column_major), pd);
        barrier();
        emit_store_a(pbase, pgi, pa1);
        emit_store_b(pbase, pgi, pb10, pb11);
        barrier();
        const Id pa1_mat{ptile(pbase, a_type, region_a, row_major)};
        pd = ctx.OpCooperativeMatrixMulAddKHR(c_type, pa1_mat, ptile(pbase, b_type, region_b_lo, column_major), pd);
        if (!mma_wmma16_fast)
            pd = ctx.OpCooperativeMatrixMulAddKHR(c_type, pa1_mat, ptile(pbase, b_type, region_b_hi, column_major), pd);
        ctx.OpCooperativeMatrixStoreKHR(at(add(pbase, imm(region_c * 128))), pd, row_major, stride,
                                        spv::MemoryAccessMask::NonPrivatePointer);
        barrier();
        ctx.OpReturnValue(emit_load_d(pbase, pgi));
        ctx.OpFunctionEnd();
    }
}

void EmitMatrixMulAddF16Fused(EmitContext& ctx, IR::Inst* inst) {
    auto& fs = ctx.wmma16_fused;
    const auto it = fs.steps.find(inst);
    if (it == fs.steps.end() || it->second.kind == EmitContext::Wmma16Step::Kind::Single) {
        const Id res = EmitMatrixMulAddF16(ctx, ctx.Def(inst->Arg(0)), ctx.Def(inst->Arg(1)), ctx.Def(inst->Arg(2)));
        inst->SetDefinition(res);
        return;
    }
    const auto& step = it->second;
    if (step.kind == EmitContext::Wmma16Step::Kind::Skip) return;

    const Id u32ty{ctx.U32[1]};
    const auto unpack_pair = [&](Id packed, IR::Inst* dst0, IR::Inst* dst1) {
        const Id d0_0{ctx.OpCompositeExtract(u32ty, packed, 0U)};
        const Id d0_1{ctx.OpCompositeExtract(u32ty, packed, 1U)};
        const Id d1_0{ctx.OpCompositeExtract(u32ty, packed, 2U)};
        const Id d1_1{ctx.OpCompositeExtract(u32ty, packed, 3U)};
        dst0->SetDefinition(ctx.OpCompositeConstruct(ctx.U32[2], d0_0, d0_1));
        dst1->SetDefinition(ctx.OpCompositeConstruct(ctx.U32[2], d1_0, d1_1));
    };

    if (step.kind == EmitContext::Wmma16Step::Kind::Pair) {
        const Id packed{ctx.OpFunctionCall(ctx.U32[4], fs.pair_fn,
                                           ctx.Def(step.m0->Arg(0)),
                                           ctx.Def(step.m0->Arg(1)), ctx.Def(step.m1->Arg(1)),
                                           ctx.Def(step.m0->Arg(2)), ctx.Def(step.m1->Arg(2)))};
        unpack_pair(packed, step.m0, step.m1);
    } else if (step.kind == EmitContext::Wmma16Step::Kind::PairZeroC) {
        const Id packed{ctx.OpFunctionCall(ctx.U32[4], fs.pair_zero_c_fn,
                                           ctx.Def(step.m0->Arg(0)),
                                           ctx.Def(step.m0->Arg(1)), ctx.Def(step.m1->Arg(1)))};
        unpack_pair(packed, step.m0, step.m1);
    } else if (step.kind == EmitContext::Wmma16Step::Kind::QuadZeroC) {
        const Id ret{ctx.OpFunctionCall(fs.quad_ret_type, fs.quad_zero_c_fn,
                                        ctx.Def(step.m0->Arg(0)),
                                        ctx.Def(step.m0->Arg(1)), ctx.Def(step.m1->Arg(1)),
                                        ctx.Def(step.m2->Arg(1)), ctx.Def(step.m3->Arg(1)))};
        unpack_pair(ctx.OpCompositeExtract(ctx.U32[4], ret, 0U), step.m0, step.m1);
        unpack_pair(ctx.OpCompositeExtract(ctx.U32[4], ret, 1U), step.m2, step.m3);
    } else if (step.kind == EmitContext::Wmma16Step::Kind::PairK2ZeroC) {
        const Id packed{ctx.OpFunctionCall(ctx.U32[4], fs.pair_k2_zero_c_fn,
                                           ctx.Def(step.m0->Arg(0)),
                                           ctx.Def(step.m0->Arg(1)), ctx.Def(step.m1->Arg(1)),
                                           ctx.Def(step.m2->Arg(0)),
                                           ctx.Def(step.m2->Arg(1)), ctx.Def(step.m3->Arg(1)))};
        unpack_pair(packed, step.m2, step.m3);
    }

    for (IR::Inst* ext : step.deferred_extracts) {
        if (ext->GetOpcode() == IR::Opcode::CompositeExtractU32x2) {
            ext->SetDefinition(ctx.OpCompositeExtract(u32ty, ctx.Def(ext->Arg(0)), ext->Arg(1).U32()));
        } else if (ext->GetOpcode() == IR::Opcode::Identity) {
            ext->SetDefinition(ctx.Def(ext->Arg(0)));
        }
    }
}


// (claysong) HMMA_nx2: D(16x8) = A(16x16) * B(16x8) + C on the subgroup's cooperative matrices. Each
// lane's fragment registers hold its elements in the console's order (two f16 a word); they go to and come
// from the device's elements in its own order (mma_layout.h, measured by vk_coopmat.cpp).
Id EmitMatrixMulAddF16(EmitContext& ctx, Id a, Id b, Id c) {
    if (ctx.wmma16_function.value != 0) return ctx.OpFunctionCall(ctx.U32[2], ctx.wmma16_function, a, b, c);
    if (ctx.software_matrix_function.value != 0)
        return ctx.OpFunctionCall(ctx.U32[2], ctx.software_matrix_function, a, b, c);
    const Id f16{ctx.F16[1]};
    const Id scope{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
    const auto type = [&](u32 rows, u32 columns, spv::CooperativeMatrixUse use) {
        return ctx.TypeCooperativeMatrixKHR(f16, scope, ctx.Const(rows), ctx.Const(columns),
                                            ctx.Const(static_cast<u32>(use)));
    };
    const Id a_type{type(16, 16, spv::CooperativeMatrixUse::MatrixAKHR)};
    const Id b_type{type(16, 8, spv::CooperativeMatrixUse::MatrixBKHR)};
    const Id c_type{type(16, 8, spv::CooperativeMatrixUse::MatrixAccumulatorKHR)};
    const Id zero{ctx.Constant(f16, 0U)};
    const auto load = [&](Id matrix_type, Id words, u32 count, const auto& order) {
        Id m{ctx.OpCompositeConstruct(matrix_type, zero)};
        for (u32 w = 0; w < count; ++w) {
            const Id word{count == 1 ? words : ctx.OpCompositeExtract(ctx.U32[1], words, w)};
            const Id pair{ctx.OpBitcast(ctx.F16[2], word)};
            for (u32 h = 0; h < 2; ++h) {
                m = ctx.OpCompositeInsert(matrix_type, ctx.OpCompositeExtract(f16, pair, h), m, order[w * 2 + h]);
            }
        }
        return m;
    };
    const Id d{ctx.OpCooperativeMatrixMulAddKHR(c_type, load(a_type, a, 4, mma_order_a), load(b_type, b, 2, mma_order_b),
                                                    load(c_type, c, 2, mma_order_c))};
    Id out[2];
    for (u32 w = 0; w < 2; ++w) {
        const Id pair{ctx.OpCompositeConstruct(ctx.F16[2], ctx.OpCompositeExtract(f16, d, mma_order_c[w * 2]),
                                               ctx.OpCompositeExtract(f16, d, mma_order_c[w * 2 + 1]))};
        out[w] = ctx.OpBitcast(ctx.U32[1], pair);
    }
    return ctx.OpCompositeConstruct(ctx.U32[2], out[0], out[1]);
}

bool IsSubgroupUniformValueForSpirv(const EmitContext* ctx, const IR::Value& v, int depth,
                                    bool guest_warp_only) {
    return IsSubgroupUniform(ctx, v, nullptr, depth, guest_warp_only);
}

bool IsFirstActiveLaneIdiomForSpirv(const IR::Value& v) {
    return IsFirstActiveLaneIdiom(v);
}

bool IsCompute1DQuadShuffleLaneForSpirv(const IR::Value& v) {
    return MatchCompute1DQuadLane(v).has_value() || MatchCompute1DBoundedQuadSubLane(v).has_value();
}

bool IsSubgroupXorShuffleLaneForSpirv(const IR::Value& v) {
    return MatchSubgroupXorMask(v).has_value();
}

} // namespace Shader::Backend::SPIRV
