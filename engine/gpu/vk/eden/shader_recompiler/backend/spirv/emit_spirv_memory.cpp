// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <array>
#include <bit>
#include <cstdlib>
#include <unordered_set>

#include <boost/container/small_vector.hpp>

#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/guest_page_fast32.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"
#include "shader_recompiler/ir_opt/cbuf_word.h"
#include "shader_recompiler/profile.h"

namespace Shader::Backend::SPIRV {
namespace {
bool HasUpperBoundLt(const IR::Value& raw, u64 limit, int depth = 0) {
    if (limit == 0ULL || depth > 4) {
        return false;
    }
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        return static_cast<u64>(v.U32()) < limit;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::BitFieldUExtract:
        return inst->Arg(2).IsImmediate() && inst->Arg(2).U32() < 32U &&
               (1ULL << inst->Arg(2).U32()) <= limit;
    case IR::Opcode::BitwiseAnd32:
        for (size_t i = 0; i < 2; ++i) {
            if (inst->Arg(i).IsImmediate() && static_cast<u64>(inst->Arg(i).U32()) < limit) {
                return true;
            }
        }
        return false;
    case IR::Opcode::ShiftRightLogical32:
        return inst->Arg(1).IsImmediate() && inst->Arg(1).U32() < 32U &&
               ((1ULL << (32U - inst->Arg(1).U32())) <= limit ||
                (limit <= (1ULL << 32) &&
                 HasUpperBoundLt(inst->Arg(0), limit << inst->Arg(1).U32(), depth + 1)));
    case IR::Opcode::UMin32:
        return HasUpperBoundLt(inst->Arg(0), limit, depth + 1) ||
               HasUpperBoundLt(inst->Arg(1), limit, depth + 1);
    case IR::Opcode::UClamp32:
        return HasUpperBoundLt(inst->Arg(2), limit, depth + 1);
    case IR::Opcode::SelectU32:
        return HasUpperBoundLt(inst->Arg(1), limit, depth + 1) &&
               HasUpperBoundLt(inst->Arg(2), limit, depth + 1);
    case IR::Opcode::IMul32:
        for (size_t i = 0; i < 2; ++i) {
            if (inst->Arg(i).IsImmediate() && inst->Arg(i).U32() > 0U) {
                const u64 c{inst->Arg(i).U32()};
                if (limit / c > 0ULL && HasUpperBoundLt(inst->Arg(1 - i), limit / c, depth + 1)) {
                    return true;
                }
            }
        }
        return false;
    case IR::Opcode::IAdd32:
        return HasUpperBoundLt(inst->Arg(0), limit / 2ULL, depth + 1) &&
               HasUpperBoundLt(inst->Arg(1), limit / 2ULL, depth + 1);
    case IR::Opcode::LoadGlobalU8:
    case IR::Opcode::LoadStorageU8:
    case IR::Opcode::LoadSharedU8:
    case IR::Opcode::GetCbufU8:
        return 256ULL <= limit;
    case IR::Opcode::LoadGlobalU16:
    case IR::Opcode::LoadStorageU16:
    case IR::Opcode::LoadSharedU16:
    case IR::Opcode::GetCbufU16:
        return 65536ULL <= limit;
    case IR::Opcode::LaneId:
        return 64ULL <= limit;
    case IR::Opcode::CompositeExtractU32x3: {
        const IR::Inst* const src{inst->Arg(0).TryInstRecursive()};
        return src && src->GetOpcode() == IR::Opcode::LocalInvocationId && 1024ULL <= limit;
    }
    default:
        return false;
    }
}

bool CollectAdditiveLeaves(const IR::Value& raw, boost::container::small_vector<IR::Value, 8>& leaves,
                           u64& peeled_imm, int depth = 0) {
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        const u32 c{v.U32()};
        if (c >= 0x10000000U || peeled_imm + c >= 0x10000000ULL) {
            return false;
        }
        peeled_imm += c;
        return true;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    if (depth < 6 && inst->GetOpcode() == IR::Opcode::IAdd32) {
        return CollectAdditiveLeaves(inst->Arg(0), leaves, peeled_imm, depth + 1) &&
               CollectAdditiveLeaves(inst->Arg(1), leaves, peeled_imm, depth + 1);
    }
    if (leaves.size() >= 4) {
        return false;
    }
    leaves.push_back(v);
    return true;
}

bool IsLeafAlignedAndBounded(const IR::Value& raw, size_t element_size, u32 binding_align,
                             const Info& info, u32 binding, int depth = 0) {
    if (depth > 4) {
        return false;
    }
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        const u32 c{v.U32()};
        return c < 0x10000000U && (c % element_size) == 0U;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    const u32 align_mask{static_cast<u32>(element_size - 1U)};
    switch (inst->GetOpcode()) {
    case IR::Opcode::BitwiseAnd32: {
        for (size_t i = 0; i < 2; ++i) {
            if (!inst->Arg(i).IsImmediate()) {
                continue;
            }
            const u32 mask{inst->Arg(i).U32()};
            if (mask >= 0x20000000U) {
                continue;
            }
            const IR::Value other{inst->Arg(1 - i)};
            if ((mask & align_mask) == 0U) {
                return true;
            }
            if (mask == 63U && Optimization::MatchesDescriptorCbuf(other, info, binding) &&
                binding_align >= element_size) {
                return true;
            }
            if ((mask & (mask + 1U)) == 0U && mask >= align_mask &&
                IsLeafAlignedAndBounded(other, element_size, binding_align, info, binding,
                                        depth + 1)) {
                return true;
            }
        }
        return false;
    }
    case IR::Opcode::ShiftLeftLogical32: {
        if (!inst->Arg(1).IsImmediate()) {
            return false;
        }
        const u32 s{inst->Arg(1).U32()};
        if (s > 28U || (1ULL << s) < element_size) {
            return false;
        }
        return HasUpperBoundLt(inst->Arg(0), 1ULL << (29U - s));
    }
    case IR::Opcode::IMul32: {
        for (size_t i = 0; i < 2; ++i) {
            if (!inst->Arg(i).IsImmediate()) {
                continue;
            }
            const u32 factor{inst->Arg(i).U32()};
            if (factor > 0U && factor < 0x20000000U && (factor % element_size) == 0U &&
                HasUpperBoundLt(inst->Arg(1 - i), 0x20000000ULL / factor)) {
                return true;
            }
        }
        return false;
    }
    case IR::Opcode::UMin32: {
        const bool aligned_both{
            IsLeafAlignedAndBounded(inst->Arg(0), element_size, binding_align, info, binding,
                                    depth + 1) &&
            IsLeafAlignedAndBounded(inst->Arg(1), element_size, binding_align, info, binding,
                                    depth + 1)};
        if (aligned_both) {
            return true;
        }
        return element_size == 1U && HasUpperBoundLt(v, 0x20000000ULL);
    }
    case IR::Opcode::BitFieldUExtract:
        return element_size == 1U && HasUpperBoundLt(v, 0x20000000ULL);
    case IR::Opcode::SelectU32:
        return IsLeafAlignedAndBounded(inst->Arg(1), element_size, binding_align, info, binding,
                                       depth + 1) &&
               IsLeafAlignedAndBounded(inst->Arg(2), element_size, binding_align, info, binding,
                                       depth + 1);
    default:
        return false;
    }
}

bool TrySplitAlignedStorageOffset(const IR::Value& offset, size_t element_size, u32 binding_align,
                                  const Info& info, u32 binding,
                                  boost::container::small_vector<IR::Value, 8>& out_leaves,
                                  u32& out_const_bytes) {
    u64 peeled{0ULL};
    if (!CollectAdditiveLeaves(offset, out_leaves, peeled) || out_leaves.empty() ||
        peeled >= 0x10000000ULL || (peeled % element_size) != 0ULL) {
        return false;
    }
    for (const IR::Value& leaf : out_leaves) {
        if (!IsLeafAlignedAndBounded(leaf, element_size, binding_align, info, binding)) {
            return false;
        }
    }
    out_const_bytes = static_cast<u32>(peeled);
    return true;
}

Id StorageIndex(EmitContext& ctx, u32 binding, const IR::Value& offset, size_t element_size,
                u32 index_offset = 0) {
    if (offset.IsImmediate()) {
        const u32 imm_offset{static_cast<u32>(offset.U32() / element_size) + index_offset};
        return ctx.Const(imm_offset);
    }
    const u32 shift{static_cast<u32>(std::countr_zero(element_size))};
    if (Shader::W73CoalesceMemEnabled() && shift > 0U && binding < Info::MAX_SSBOS) {
        boost::container::small_vector<IR::Value, 8> leaves;
        u32 const_bytes{0U};
        if (TrySplitAlignedStorageOffset(offset, element_size, ctx.ssbo_cbuf_align[binding],
                                         ctx.info, binding, leaves, const_bytes) &&
            const_bytes != 0U) {
            Id base_id{};
            if (leaves.size() == 1U) {
                base_id = ctx.Def(leaves[0]);
            } else {
                const IR::Value off_r{offset.Resolve()};
                if (const IR::Inst* const off_inst = off_r.TryInstRecursive();
                    off_inst && off_inst->GetOpcode() == IR::Opcode::IAdd32) {
                    const IR::Value a0{off_inst->Arg(0).Resolve()};
                    const IR::Value a1{off_inst->Arg(1).Resolve()};
                    if (a1.IsImmediate() && !a0.IsImmediate() && a1.U32() == const_bytes) {
                        base_id = ctx.Def(a0);
                    } else if (a0.IsImmediate() && !a1.IsImmediate() && a0.U32() == const_bytes) {
                        base_id = ctx.Def(a1);
                    }
                }
                if (!Sirit::ValidId(base_id)) {
                    std::array<u32, 4> leaf_ids{};
                    for (size_t i = 0; i < leaves.size(); ++i) {
                        leaf_ids[i] = ctx.Def(leaves[i]).value;
                    }
                    std::sort(leaf_ids.begin(),
                              leaf_ids.begin() + static_cast<std::ptrdiff_t>(leaves.size()));
                    u64 h{0x9e3779b97f4a7c15ULL ^ (static_cast<u64>(shift) << 48)};
                    for (size_t i = 0; i < leaves.size(); ++i) {
                        h ^= leaf_ids[i];
                        h *= 0xbf58476d1ce4e5b9ULL;
                    }
                    if (const auto cit = ctx.bb_storage_base_idx_cache.find(h);
                        cit != ctx.bb_storage_base_idx_cache.end()) {
                        const Id base_idx{cit->second};
                        const u32 word_delta{index_offset + (const_bytes >> shift)};
                        return word_delta == 0U
                                   ? base_idx
                                   : ctx.OpIAdd(ctx.U32[1], base_idx, ctx.Const(word_delta));
                    }
                    Id sum{Id{leaf_ids[0]}};
                    for (size_t i = 1; i < leaves.size(); ++i) {
                        sum = ctx.OpIAdd(ctx.U32[1], sum, Id{leaf_ids[i]});
                    }
                    base_id = sum;
                }
            }
            const u64 key{(static_cast<u64>(base_id.value) << 32) | shift};
            Id base_idx{};
            if (const auto it = ctx.bb_storage_base_idx_cache.find(key);
                it != ctx.bb_storage_base_idx_cache.end()) {
                base_idx = it->second;
            } else {
                base_idx = ctx.OpShiftRightLogical(ctx.U32[1], base_id, ctx.Const(shift));
                ctx.bb_storage_base_idx_cache.emplace(key, base_idx);
            }
            const u32 word_delta{index_offset + (const_bytes >> shift)};
            return word_delta == 0U ? base_idx
                                    : ctx.OpIAdd(ctx.U32[1], base_idx, ctx.Const(word_delta));
        }
    }
    Id index{ctx.Def(offset)};
    if (shift != 0) {
        const Id shift_id{ctx.Const(shift)};
        index = ctx.OpShiftRightLogical(ctx.U32[1], index, shift_id);
    }
    if (index_offset != 0) {
        index = ctx.OpIAdd(ctx.U32[1], index, ctx.Const(index_offset));
    }
    return index;
}

Id StoragePointer(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                  const StorageTypeDefinition& type_def, size_t element_size,
                  Id StorageDefinitions::*member_ptr, u32 index_offset = 0) {
    if (!binding.IsImmediate()) {
        throw NotImplementedException("Dynamic storage buffer indexing");
    }
    const u32 binding_idx{binding.U32()};
    const Id ssbo{ctx.ssbos[binding_idx].*member_ptr};
    const Id index{StorageIndex(ctx, binding_idx, offset, element_size, index_offset)};
    const Id elem_ptr = (binding_idx < Info::MAX_SSBOS && ctx.ssbo_is_ro_ubo[binding_idx])
                            ? (ctx.ro_ubo_elem_types.*member_ptr)
                            : type_def.element;
    return ctx.OpAccessChain(elem_ptr, ssbo, ctx.u32_zero_value, index);
}

Id LoadStorage(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset, Id result_type,
               const StorageTypeDefinition& type_def, size_t element_size,
               Id StorageDefinitions::*member_ptr, u32 index_offset = 0) {
    const Id pointer{
        StoragePointer(ctx, binding, offset, type_def, element_size, member_ptr, index_offset)};
    return ctx.OpLoad(result_type, pointer);
}

Id LoadStorage32(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                 u32 index_offset = 0) {
    return LoadStorage(ctx, binding, offset, ctx.U32[1], ctx.storage_types.U32, sizeof(u32),
                       &StorageDefinitions::U32, index_offset);
}

void WriteStorage(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset, Id value,
                  const StorageTypeDefinition& type_def, size_t element_size,
                  Id StorageDefinitions::*member_ptr, u32 index_offset = 0) {
    const Id pointer{
        StoragePointer(ctx, binding, offset, type_def, element_size, member_ptr, index_offset)};
    ctx.OpStore(pointer, value);
}

void WriteStorage32(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset, Id value,
                    u32 index_offset = 0) {
    WriteStorage(ctx, binding, offset, value, ctx.storage_types.U32, sizeof(u32),
                 &StorageDefinitions::U32, index_offset);
}

void WriteStorageByCasLoop(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                           Id value, Id bit_offset, Id bit_count) {
    const Id pointer{StoragePointer(ctx, binding, offset, ctx.storage_types.U32, sizeof(u32),
                                    &StorageDefinitions::U32)};
    ctx.OpFunctionCall(ctx.TypeVoid(), ctx.write_storage_cas_loop_func, pointer, value, bit_offset,
                       bit_count);
}
} // Anonymous namespace

// The descriptor's range in bytes. Private simulated-turf buffers use it as their one source of truth: allocation, producer
// guards and readers therefore cannot disagree when a buffer grows, shrinks or falls back to the game's own range.
Id EmitStorageBufferLength(EmitContext& ctx, const IR::Value& binding) {
    if (!binding.IsImmediate()) throw NotImplementedException("Dynamic storage buffer length");
    const Id ssbo{ctx.ssbos[binding.U32()].U32};
    const Id words{ctx.OpArrayLength(ctx.U32[1], ssbo, 0U)};
    return ctx.OpShiftLeftLogical(ctx.U32[1], words, ctx.Const(2u));
}

// (claysong) 8- and 16-bit loads through a pointer no storage buffer was found for: the aligned 32-bit word by the same
// search as LoadGlobal32, and the byte or half of it the address names (the console's loads are naturally aligned). They
// threw "not implemented": 30 of the game's mesh programs (LoadGlobalS16) were left untranslated on every card, issue 351
namespace {
int BbPageCacheMode() {
    static const int mode{[] {
        const char* const e{std::getenv("RX_VK_BB_PAGE_CACHE")};
        return e ? std::atoi(e) : 2;
    }()};
    return mode;
}

constexpr size_t kMaxBbPageCacheEntries = 4;

struct DecomposedAddress {
    EmitContext::BbPageCacheKey key{};
    s64 const_offset{};
    bool has_dynamic_offset{};
};

DecomposedAddress DecomposeBaseOffset(const IR::Value& addr_val, int max_depth) {
    const IR::Inst* inst{addr_val.TryInstRecursive()};
    s64 total_off{0};
    bool has_dyn{false};
    const bool w97_cse{Shader::W97CsPack2AndPageCseEnabled()};
    const bool w99_cse{Shader::W99PageCseExtEnabled()};
    auto extract_u32_ext_offset = [](const IR::Inst* p, s64& small_off_out) -> bool {
        if (!p) return false;
        const IR::Inst* u32_inst{nullptr};
        if (p->GetOpcode() == IR::Opcode::ConvertU64U32) {
            u32_inst = p->Arg(0).Resolve().TryInstRecursive();
        } else if (p->GetOpcode() == IR::Opcode::PackUint2x32) {
            const IR::Inst* const vec{p->Arg(0).Resolve().TryInstRecursive()};
            if (vec && vec->GetOpcode() == IR::Opcode::CompositeConstructU32x2) {
                const IR::Value hi{vec->Arg(1).Resolve()};
                if (hi.IsImmediate() && hi.U32() == 0U) {
                    u32_inst = vec->Arg(0).Resolve().TryInstRecursive();
                }
            }
        } else {
            return false;
        }
        if (!u32_inst) return true;
        s64 acc{0};
        for (int d = 0; d < 2 && u32_inst; ++d) {
            const auto op{u32_inst->GetOpcode()};
            if (op == IR::Opcode::IAdd32 || op == IR::Opcode::BitwiseOr32) {
                const IR::Value x{u32_inst->Arg(0).Resolve()};
                const IR::Value y{u32_inst->Arg(1).Resolve()};
                if (y.IsImmediate() && !x.IsImmediate()) {
                    const s32 imm{static_cast<s32>(y.U32())};
                    if (imm >= -4096 && imm < 4096 && (op == IR::Opcode::IAdd32 || y.U32() < 4096U)) {
                        acc += static_cast<s64>(imm);
                        u32_inst = x.TryInstRecursive();
                        continue;
                    }
                }
                if (x.IsImmediate() && !y.IsImmediate()) {
                    const s32 imm{static_cast<s32>(x.U32())};
                    if (imm >= -4096 && imm < 4096 && (op == IR::Opcode::IAdd32 || x.U32() < 4096U)) {
                        acc += static_cast<s64>(imm);
                        u32_inst = y.TryInstRecursive();
                        continue;
                    }
                }
            }
            break;
        }
        small_off_out = acc;
        return true;
    };
    for (int depth = 0; depth < max_depth && inst && inst->GetOpcode() == IR::Opcode::IAdd64; ++depth) {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && !a.IsImmediate()) {
            total_off += static_cast<s64>(b.U64());
            inst = a.TryInstRecursive();
            continue;
        }
        if (a.IsImmediate() && !b.IsImmediate()) {
            total_off += static_cast<s64>(a.U64());
            inst = b.TryInstRecursive();
            continue;
        }
        if (w99_cse && !has_dyn) {
            const IR::Inst* const ai{a.TryInstRecursive()};
            const IR::Inst* const bi{b.TryInstRecursive()};
            s64 small_off{0};
            if (ai && extract_u32_ext_offset(bi, small_off)) {
                total_off += small_off;
                inst = ai;
                has_dyn = true;
                continue;
            }
            if (bi && extract_u32_ext_offset(ai, small_off)) {
                total_off += small_off;
                inst = bi;
                has_dyn = true;
                continue;
            }
        }
        if (w97_cse && !has_dyn) {
            const IR::Inst* const ai{a.TryInstRecursive()};
            const IR::Inst* const bi{b.TryInstRecursive()};
            auto is_ptr_base = [](const IR::Inst* p) -> bool {
                if (!p) return false;
                switch (p->GetOpcode()) {
                case IR::Opcode::PackUint2x32:
                case IR::Opcode::GetCbufU32x2:
                case IR::Opcode::LoadStorage64:
                case IR::Opcode::Phi:
                    return true;
                default:
                    return false;
                }
            };
            if (is_ptr_base(ai) && !is_ptr_base(bi)) {
                inst = ai;
                has_dyn = true;
                continue;
            }
            if (is_ptr_base(bi) && !is_ptr_base(ai)) {
                inst = bi;
                has_dyn = true;
                continue;
            }
        }
        break;
    }
    if (w97_cse && inst && inst->GetOpcode() == IR::Opcode::PackUint2x32) {
        const IR::Inst* const vec{inst->Arg(0).Resolve().TryInstRecursive()};
        if (vec && vec->GetOpcode() == IR::Opcode::CompositeConstructU32x2) {
            const IR::Inst* lo_inst{vec->Arg(0).Resolve().TryInstRecursive()};
            const IR::Inst* const hi_inst{vec->Arg(1).Resolve().TryInstRecursive()};
            if (lo_inst && hi_inst) {
                for (int depth = 0; depth < max_depth && lo_inst; ++depth) {
                    const auto op{lo_inst->GetOpcode()};
                    if (op == IR::Opcode::IAdd32 || op == IR::Opcode::BitwiseOr32) {
                        const IR::Value a{lo_inst->Arg(0).Resolve()};
                        const IR::Value b{lo_inst->Arg(1).Resolve()};
                        if (b.IsImmediate() && !a.IsImmediate() &&
                            (op == IR::Opcode::IAdd32 || b.U32() < 4096U)) {
                            total_off += static_cast<s64>(static_cast<s32>(b.U32()));
                            lo_inst = a.TryInstRecursive();
                            continue;
                        }
                        if (a.IsImmediate() && !b.IsImmediate() &&
                            (op == IR::Opcode::IAdd32 || a.U32() < 4096U)) {
                            total_off += static_cast<s64>(static_cast<s32>(a.U32()));
                            lo_inst = b.TryInstRecursive();
                            continue;
                        }
                    }
                    break;
                }
                if (lo_inst) {
                    return {{lo_inst, hi_inst}, total_off, has_dyn};
                }
            }
        }
    }
    return {{inst, nullptr}, total_off, has_dyn};
}

std::array<u32, SPARSE_ARENA_COUNT> SparseSubwindowHighs() {
    const u32 w0{static_cast<u32>(kGuestPageWindows[0].base >> 32)};
    const u32 w1{static_cast<u32>(kGuestPageWindows[1].base >> 32)};
    const u32 w2{static_cast<u32>(kGuestPageWindows[2].base >> 32)};
    return {w0, w0 + 1U, w1, w1 + 1U, w1 + 2U, w1 + 3U, w2};
}

// Zero-branch sparse BDA translation: maps guest_va -> arena_bda[k] + (guest_va - subwindow_base[k])
// via 7 scalar-uniform push-constant deltas, returning 0 when outside all windows or unallocated slot.
Id ExtractAddressHi(EmitContext& ctx, const IR::Value& addr_val, Id address) {
    const IR::Value resolved{addr_val.Resolve()};
    if (!resolved.IsImmediate()) {
        const IR::Inst* const inst{resolved.InstRecursive()};
        if (inst->GetOpcode() == IR::Opcode::PackUint2x32) {
            const IR::Value vec{inst->Arg(0).Resolve()};
            if (!vec.IsImmediate() &&
                vec.InstRecursive()->GetOpcode() == IR::Opcode::CompositeConstructU32x2) {
                const IR::Value hi_val{vec.InstRecursive()->Arg(1).Resolve()};
                if (hi_val.IsImmediate()) {
                    return ctx.Def(hi_val);
                }
                if (const IR::Inst* const hi_inst = hi_val.TryInstRecursive();
                    hi_inst && Sirit::ValidId(hi_inst->Definition<Id>())) {
                    return hi_inst->Definition<Id>();
                }
            }
        }
    }
    const Id words{ctx.OpBitcast(ctx.U32[2], address)};
    return ctx.OpCompositeExtract(ctx.U32[1], words, 1U);
}

Id ResolveSparseChosenHi(EmitContext& ctx, Id hi) {
    if (const auto hi_it = ctx.bb_sparse_hi_cache.find(hi.value);
        hi_it != ctx.bb_sparse_hi_cache.end()) {
        return hi_it->second;
    }
    const Id u64_zero{ctx.Constant(ctx.U64, u64{0})};
    const auto highs{SparseSubwindowHighs()};
    const bool use_entry_deltas{Sirit::ValidId(ctx.entry_sparse_zero_bda)};
    const Id pc_u64_ptr{use_entry_deltas
                            ? Id{}
                            : ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U64)};
    std::array<Id, SPARSE_ARENA_COUNT> h{};
    std::array<Id, SPARSE_ARENA_COUNT> d{};
    for (size_t k = 0; k < SPARSE_ARENA_COUNT; ++k) {
        h[k] = ctx.OpIEqual(ctx.U1, hi, ctx.Const(highs[k]));
        d[k] = use_entry_deltas
                   ? ctx.entry_sparse_deltas[k]
                   : ctx.OpLoad(ctx.U64,
                                ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                                  ctx.Const(ctx.sparse_arena_delta_member_indices[k])));
    }
    const Id d01{ctx.OpSelect(ctx.U64, h[0], d[0], d[1])};
    const Id hit01{ctx.OpLogicalOr(ctx.U1, h[0], h[1])};
    const Id d23{ctx.OpSelect(ctx.U64, h[2], d[2], d[3])};
    const Id hit23{ctx.OpLogicalOr(ctx.U1, h[2], h[3])};
    const Id d45{ctx.OpSelect(ctx.U64, h[4], d[4], d[5])};
    const Id hit45{ctx.OpLogicalOr(ctx.U1, h[4], h[5])};
    const Id d6z{ctx.OpSelect(ctx.U64, h[6], d[6], u64_zero)};
    const Id d0123{ctx.OpSelect(ctx.U64, hit01, d01, d23)};
    const Id hit0123{ctx.OpLogicalOr(ctx.U1, hit01, hit23)};
    const Id d456z{ctx.OpSelect(ctx.U64, hit45, d45, d6z)};
    const Id chosen{ctx.OpSelect(ctx.U64, hit0123, d0123, d456z)};
    ctx.bb_sparse_hi_cache.emplace(hi.value, chosen);
    return chosen;
}

std::optional<u64> MaxProvableU32Offset64(const IR::Value& v) {
    const IR::Value r{v.Resolve()};
    if (r.IsImmediate()) {
        if (r.U64() < (1ULL << 32)) {
            return r.U64();
        }
        return std::nullopt;
    }
    const IR::Inst* const inst{r.TryInstRecursive()};
    if (!inst) {
        return std::nullopt;
    }
    const auto max_u32_leaf = [](const IR::Value& u_val) -> u64 {
        if (u_val.IsImmediate()) {
            return static_cast<u64>(u_val.U32());
        }
        const IR::Inst* const u{u_val.TryInstRecursive()};
        if (!u) {
            return 0xFFFFFFFFULL;
        }
        switch (u->GetOpcode()) {
        case IR::Opcode::BitFieldUExtract:
            if (u->Arg(2).IsImmediate()) {
                const u32 w{u->Arg(2).U32()};
                if (w == 0U) {
                    return 0ULL;
                }
                if (w < 32U) {
                    return (1ULL << w) - 1ULL;
                }
            }
            return 0xFFFFFFFFULL;
        case IR::Opcode::BitwiseAnd32: {
            u64 best{0xFFFFFFFFULL};
            for (size_t i = 0; i < 2; ++i) {
                if (u->Arg(i).IsImmediate()) {
                    best = (std::min)(best, static_cast<u64>(u->Arg(i).U32()));
                }
            }
            return best;
        }
        case IR::Opcode::LoadGlobalU8:
        case IR::Opcode::LoadStorageU8:
        case IR::Opcode::LoadSharedU8:
        case IR::Opcode::GetCbufU8:
            return 0xFFULL;
        case IR::Opcode::LoadGlobalU16:
        case IR::Opcode::LoadStorageU16:
        case IR::Opcode::LoadSharedU16:
        case IR::Opcode::GetCbufU16:
            return 0xFFFFULL;
        default:
            return 0xFFFFFFFFULL;
        }
    };
    const auto max_u32_val = [&max_u32_leaf](const IR::Value& u_val) -> u64 {
        const IR::Inst* const u{u_val.TryInstRecursive()};
        if (u && u->GetOpcode() == IR::Opcode::IMul32) {
            for (size_t i = 0; i < 2; ++i) {
                const IR::Value c_val{u->Arg(i).Resolve()};
                if (!c_val.IsImmediate()) {
                    continue;
                }
                const u32 c{c_val.U32()};
                if (c == 12U || c == 24U || c == 48U || c == 96U) {
                    const u64 idx_max{max_u32_leaf(u->Arg(1U - i).Resolve())};
                    if (idx_max <= 0xFFFFFFFFULL / static_cast<u64>(c)) {
                        return idx_max * static_cast<u64>(c);
                    }
                }
            }
        }
        return max_u32_leaf(u_val);
    };
    if (inst->GetOpcode() == IR::Opcode::PackUint2x32) {
        const IR::Value vec{inst->Arg(0).Resolve()};
        const IR::Inst* const vec_inst{vec.TryInstRecursive()};
        if (vec_inst && vec_inst->GetOpcode() == IR::Opcode::CompositeConstructU32x2) {
            const IR::Value hi{vec_inst->Arg(1).Resolve()};
            if (hi.IsImmediate() && hi.U32() == 0U) {
                return max_u32_val(vec_inst->Arg(0).Resolve());
            }
        }
        return std::nullopt;
    }
    if (inst->GetOpcode() == IR::Opcode::ConvertU64U32) {
        return max_u32_val(inst->Arg(0).Resolve());
    }
    if (inst->GetOpcode() == IR::Opcode::ShiftLeftLogical64 && inst->Arg(1).IsImmediate()) {
        const u32 k{inst->Arg(1).U32()};
        if (k == 0U) {
            return MaxProvableU32Offset64(inst->Arg(0));
        }
        if (k >= 32U) {
            return std::nullopt;
        }
        const IR::Inst* const conv{inst->Arg(0).TryInstRecursive()};
        if (!conv || conv->GetOpcode() != IR::Opcode::ConvertU64U32) {
            return std::nullopt;
        }
        const u64 u_max{max_u32_val(conv->Arg(0).Resolve())};
        const u64 limit{1ULL << (32U - k)};
        if (u_max < limit) {
            return u_max << k;
        }
        return std::nullopt;
    }
    return std::nullopt;
}

bool IsProvablyU32Offset64(const IR::Value& v) {
    return MaxProvableU32Offset64(v).has_value();
}

enum class BaseOffsetKind : u8 {
    None,
    ExactU32,
    TwoU32,
    GeneralShift,
};

bool IsGeneralShiftOffset64(const IR::Value& v) {
    const bool w78{Shader::W78VsXmadSparseEnabled()};
    const bool w82{Shader::W82VsXmadZeroBranchEnabled()};
    if (!w78 && !w82) {
        return false;
    }
    const IR::Value r{v.Resolve()};
    const IR::Inst* const inst{r.TryInstRecursive()};
    if (!inst || inst->GetOpcode() != IR::Opcode::ShiftLeftLogical64) {
        return false;
    }
    const IR::Value sh_val{inst->Arg(1).Resolve()};
    if (!sh_val.IsImmediate() || sh_val.Type() != IR::Type::U32) {
        return false;
    }
    const u32 k{sh_val.U32()};
    const u32 max_k{w78 ? 8U : (Shader::W84dSparseShift6Enabled() ? 6U : 4U)};
    if (k < 1U || k > max_k) {
        return false;
    }
    const IR::Inst* const conv{inst->Arg(0).TryInstRecursive()};
    return conv && conv->GetOpcode() == IR::Opcode::ConvertU64U32;
}

const IR::Inst* ExtractGeneralShiftIndex(const IR::Value& addr_val, const IR::Inst* base_inst,
                                         u32& out_k) {
    out_k = 0U;
    auto match_add = [base_inst, &out_k](const IR::Inst* add) -> const IR::Inst* {
        if (!add || add->GetOpcode() != IR::Opcode::IAdd64) {
            return nullptr;
        }
        for (size_t off_idx = 0; off_idx < 2; ++off_idx) {
            if (add->Arg(1U - off_idx).TryInstRecursive() != base_inst) {
                continue;
            }
            const IR::Inst* const shl{add->Arg(off_idx).Resolve().TryInstRecursive()};
            if (!shl || shl->GetOpcode() != IR::Opcode::ShiftLeftLogical64) {
                continue;
            }
            const IR::Value sh_val{shl->Arg(1).Resolve()};
            if (!sh_val.IsImmediate() || sh_val.Type() != IR::Type::U32) {
                continue;
            }
            const IR::Inst* const conv{shl->Arg(0).TryInstRecursive()};
            if (!conv || conv->GetOpcode() != IR::Opcode::ConvertU64U32) {
                continue;
            }
            out_k = sh_val.U32();
            return conv->Arg(0).Resolve().TryInstRecursive();
        }
        return nullptr;
    };
    const IR::Inst* const add{addr_val.Resolve().TryInstRecursive()};
    if (const IR::Inst* const idx = match_add(add)) {
        return idx;
    }
    if (add && add->GetOpcode() == IR::Opcode::IAdd64) {
        for (size_t off_idx = 0; off_idx < 2; ++off_idx) {
            if (MaxProvableU32Offset64(add->Arg(off_idx))) {
                if (const IR::Inst* const idx =
                        match_add(add->Arg(1U - off_idx).Resolve().TryInstRecursive())) {
                    return idx;
                }
            }
        }
    }
    return nullptr;
}

std::pair<IR::Inst*, BaseOffsetKind> UnwrapSparseBase(const IR::Value& addr_val) {
    const IR::Value r{addr_val.Resolve()};
    IR::Inst* const inst{r.TryInstRecursive()};
    if (!inst) {
        return {nullptr, BaseOffsetKind::None};
    }
    if (inst->GetOpcode() == IR::Opcode::IAdd64) {
        for (size_t off_idx = 0; off_idx < 2; ++off_idx) {
            const IR::Value& off_arg{inst->Arg(off_idx)};
            const IR::Value& base_arg{inst->Arg(1U - off_idx)};
            if (const auto m1 = MaxProvableU32Offset64(off_arg)) {
                if (IR::Inst* const inner = base_arg.TryInstRecursive()) {
                    if (inner->GetOpcode() == IR::Opcode::IAdd64) {
                        if (Shader::W83SparseBdaFastHiEnabled()) {
                            for (size_t j = 0; j < 2; ++j) {
                                if (const auto m0 = MaxProvableU32Offset64(inner->Arg(j))) {
                                    if (IR::Inst* const base = inner->Arg(1U - j).TryInstRecursive()) {
                                        if (*m0 + *m1 < (1ULL << 32)) {
                                            return {base, BaseOffsetKind::ExactU32};
                                        }
                                        return {base, BaseOffsetKind::TwoU32};
                                    }
                                }
                            }
                        }
                        for (size_t j = 0; j < 2; ++j) {
                            if (IsGeneralShiftOffset64(inner->Arg(j))) {
                                if (IR::Inst* const base = inner->Arg(1U - j).TryInstRecursive()) {
                                    return {base, BaseOffsetKind::GeneralShift};
                                }
                            }
                        }
                    }
                    return {inner, BaseOffsetKind::ExactU32};
                }
            } else if (IsGeneralShiftOffset64(off_arg)) {
                if (IR::Inst* const base = base_arg.TryInstRecursive()) {
                    return {base, BaseOffsetKind::GeneralShift};
                }
            }
        }
    }
    return {inst, BaseOffsetKind::None};
}

std::pair<Id, Id> ResolveSparseAddrLoad(EmitContext& ctx, const IR::Value& addr_val, Id address) {
    if (const auto it = ctx.bb_sparse_load_cache.find(address.value);
        it != ctx.bb_sparse_load_cache.end()) {
        return it->second;
    }
    const Id pc_u64_ptr{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U64)};
    Id target{};
    Id active{};
    const bool is_mesh_stage{ctx.stage == Stage::Mesh || ctx.stage == Stage::Task};
    const bool is_vs_stage{ctx.stage == Stage::VertexA || ctx.stage == Stage::VertexB};
    const bool w82_zero_branch{Shader::W82VsXmadZeroBranchEnabled()};
    const bool w83_fast_hi{Shader::W83SparseBdaFastHiEnabled()};
    const bool pbr_sparse_opt{Shader::W72SparseOptEnabled() ||
                              (is_mesh_stage && Shader::W73MeshSparseOptEnabled()) ||
                              (is_vs_stage && Shader::W78VsXmadSparseEnabled()) ||
                              w82_zero_branch || w83_fast_hi};
    const bool base_opt{w82_zero_branch || w83_fast_hi ||
                        (is_mesh_stage
                             ? Shader::W73MeshSparseOptEnabled()
                             : (is_vs_stage ? (Shader::W72SparseOptEnabled() ||
                                               Shader::W73MeshSparseOptEnabled() ||
                                               Shader::W78VsXmadSparseEnabled())
                                            : (Shader::W72SparseOptEnabled() ||
                                               Shader::W73MeshSparseOptEnabled())))};
    const Id u64_zero{ctx.Constant(ctx.U64, u64{0})};
    Id chosen{};
    if (base_opt && !addr_val.IsEmpty()) {
        const auto [base_inst, offset_kind] = UnwrapSparseBase(addr_val);
        u32 gen_shift_k{0U};
        const IR::Inst* const gen_idx_inst{
            (offset_kind == BaseOffsetKind::GeneralShift && base_inst)
                ? ExtractGeneralShiftIndex(addr_val, base_inst, gen_shift_k)
                : nullptr};
        const u32 w82_4sub_max_k{Shader::W84dSparseShift6Enabled() ? 6U : 4U};
        const bool use_w82_4sub{
            (w82_zero_branch && offset_kind == BaseOffsetKind::GeneralShift &&
             gen_shift_k >= 1U && gen_shift_k <= w82_4sub_max_k) ||
            (w83_fast_hi && offset_kind == BaseOffsetKind::TwoU32)};
        if (base_inst && Sirit::ValidId(base_inst->Definition<Id>()) &&
            (offset_kind != BaseOffsetKind::GeneralShift || use_w82_4sub ||
             (Sirit::ValidId(ctx.sparse_resolve_load_func) &&
              Sirit::ValidId(ctx.current_spirv_label)))) {
            if (const auto count_it = ctx.bb_sparse_base_counts.find(base_inst);
                count_it != ctx.bb_sparse_base_counts.end() &&
                count_it->second >= (w83_fast_hi ? 2U : 3U)) {
                auto base_it = ctx.bb_sparse_base_cache.find(base_inst);
                if (base_it == ctx.bb_sparse_base_cache.end()) {
                    const Id base_id{base_inst->Definition<Id>()};
                    const Id base_hi{ExtractAddressHi(ctx, IR::Value{base_inst}, base_id)};
                    const Id delta_0{ResolveSparseChosenHi(ctx, base_hi)};
                    base_it = ctx.bb_sparse_base_cache
                                  .emplace(base_inst, EmitContext::SparseBaseEntry{
                                                          base_hi, delta_0, {}, {}, {}, {}, {}})
                                  .first;
                }
                if (offset_kind == BaseOffsetKind::None) {
                    chosen = base_it->second.delta_0;
                } else if (offset_kind == BaseOffsetKind::ExactU32) {
                    if (!Sirit::ValidId(base_it->second.delta_1)) {
                        base_it->second.delta_1 = ResolveSparseChosenHi(
                            ctx, ctx.OpIAdd(ctx.U32[1], base_it->second.base_hi, ctx.Const(1U)));
                    }
                    const Id addr_hi{ExtractAddressHi(ctx, addr_val, address)};
                    const Id crossed{ctx.OpINotEqual(ctx.U1, addr_hi, base_it->second.base_hi)};
                    chosen = ctx.OpSelect(ctx.U64, crossed, base_it->second.delta_1,
                                          base_it->second.delta_0);
                } else if (use_w82_4sub) {
                    auto& e = base_it->second;
                    if (!Sirit::ValidId(e.delta_1)) {
                        e.delta_1 = ResolveSparseChosenHi(
                            ctx, ctx.OpIAdd(ctx.U32[1], e.base_hi, ctx.Const(1U)));
                    }
                    if (!Sirit::ValidId(e.delta_2)) {
                        e.delta_2 = ResolveSparseChosenHi(
                            ctx, ctx.OpIAdd(ctx.U32[1], e.base_hi, ctx.Const(2U)));
                    }
                    if (!Sirit::ValidId(e.delta_3)) {
                        e.delta_3 = ResolveSparseChosenHi(
                            ctx, ctx.OpIAdd(ctx.U32[1], e.base_hi, ctx.Const(3U)));
                    }
                    if (!Sirit::ValidId(ctx.bb_sparse_zero_bda)) {
                        ctx.bb_sparse_zero_bda =
                            Sirit::ValidId(ctx.entry_sparse_zero_bda)
                                ? ctx.entry_sparse_zero_bda
                                : ctx.OpLoad(
                                      ctx.U64,
                                      ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                                        ctx.Const(ctx.sparse_zero_page_member_index)));
                    }
                    const Id addr_hi{ExtractAddressHi(ctx, addr_val, address)};
                    bool hit_corner_sibling{false};
                    if (gen_idx_inst && gen_idx_inst->GetOpcode() == IR::Opcode::IAdd32) {
                        for (size_t i = 0; i < 2; ++i) {
                            const IR::Value imm_v{gen_idx_inst->Arg(i).Resolve()};
                            if (!imm_v.IsImmediate() || imm_v.Type() != IR::Type::U32) {
                                continue;
                            }
                            const u32 imm{imm_v.U32()};
                            if (imm < 1U || imm > 15U) {
                                continue;
                            }
                            const IR::Inst* const corner_inst{
                                gen_idx_inst->Arg(1U - i).Resolve().TryInstRecursive()};
                            if (!corner_inst) {
                                continue;
                            }
                            if (const auto cit = ctx.bb_sparse_corner_cache.find(corner_inst);
                                cit != ctx.bb_sparse_corner_cache.end() &&
                                cit->second.base == base_inst) {
                                const auto& c = cit->second;
                                const Id is_c0{ctx.OpIEqual(ctx.U1, addr_hi, c.corner_hi)};
                                const Id is_c1{ctx.OpIEqual(
                                    ctx.U1, addr_hi,
                                    ctx.OpIAdd(ctx.U32[1], c.corner_hi, ctx.Const(1U)))};
                                const Id is_b0{ctx.OpIEqual(ctx.U1, addr_hi, e.base_hi)};
                                chosen = ctx.OpSelect(
                                    ctx.U64, is_c0, c.c_delta_0,
                                    ctx.OpSelect(ctx.U64, is_c1, c.c_delta_1,
                                                 ctx.OpSelect(ctx.U64, is_b0, e.delta_0, u64_zero)));
                                hit_corner_sibling = true;
                                break;
                            }
                        }
                    }
                    if (!hit_corner_sibling) {
                        const Id diff{ctx.OpISub(ctx.U32[1], addr_hi, e.base_hi)};
                        const Id is0{ctx.OpIEqual(ctx.U1, diff, ctx.u32_zero_value)};
                        const Id is2{ctx.OpIEqual(ctx.U1, diff, ctx.Const(2U))};
                        const Id lt2{ctx.OpULessThan(ctx.U1, diff, ctx.Const(2U))};
                        const Id lt4{ctx.OpULessThan(ctx.U1, diff, ctx.Const(4U))};
                        const Id d01{ctx.OpSelect(ctx.U64, is0, e.delta_0, e.delta_1)};
                        const Id d23{ctx.OpSelect(ctx.U64, is2, e.delta_2, e.delta_3)};
                        chosen = ctx.OpSelect(ctx.U64, lt4, ctx.OpSelect(ctx.U64, lt2, d01, d23),
                                              u64_zero);
                        if (gen_idx_inst) {
                            const Id lt3{ctx.OpULessThan(ctx.U1, diff, ctx.Const(3U))};
                            const Id n01{ctx.OpSelect(ctx.U64, is0, e.delta_1, e.delta_2)};
                            const Id next_delta{
                                ctx.OpSelect(ctx.U64, lt3,
                                             ctx.OpSelect(ctx.U64, lt2, n01, e.delta_3), u64_zero)};
                            ctx.bb_sparse_corner_cache.emplace(
                                gen_idx_inst,
                                EmitContext::SparseCornerEntry{base_inst, addr_hi, chosen,
                                                               next_delta});
                        }
                    }
                    Shader::GetW82Ir3Stats().sparse4.fetch_add(1, std::memory_order_relaxed);
                    if (offset_kind == BaseOffsetKind::GeneralShift && gen_shift_k >= 5U &&
                        gen_shift_k <= 6U) {
                        Shader::GetW84dStats().sparse_shift6.fetch_add(1,
                                                                       std::memory_order_relaxed);
                    }
                } else {
                    if (!Sirit::ValidId(base_it->second.zero_bda)) {
                        base_it->second.zero_bda = ctx.OpLoad(
                            ctx.U64,
                            ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                              ctx.Const(ctx.sparse_zero_page_member_index)));
                        base_it->second.active_0 =
                            ctx.OpINotEqual(ctx.U1, base_it->second.delta_0, u64_zero);
                    }
                    const Id addr_hi{ExtractAddressHi(ctx, addr_val, address)};
                    const Id same_hi{ctx.OpIEqual(ctx.U1, addr_hi, base_it->second.base_hi)};
                    const Id hot_target{ctx.OpSelect(
                        ctx.U64, base_it->second.active_0,
                        ctx.OpIAdd(ctx.U64, address, base_it->second.delta_0),
                        base_it->second.zero_bda)};
                    const Id pred_hot{ctx.current_spirv_label};
                    const Id cold_label{ctx.OpLabel()};
                    const Id merge_label{ctx.OpLabel()};
                    ctx.OpSelectionMerge(merge_label, spv::SelectionControlMask::MaskNone);
                    ctx.OpBranchConditional(same_hi, merge_label, cold_label);
                    ctx.AddLabel(cold_label);
                    const Id cold_target{
                        ctx.OpFunctionCall(ctx.U64, ctx.sparse_resolve_load_func, address)};
                    ctx.OpBranch(merge_label);
                    ctx.AddLabel(merge_label);
                    ctx.SetCurrentSpirvBlock(merge_label);
                    target = ctx.OpPhi(ctx.U64, hot_target, pred_hot, cold_target, cold_label);
                    if (!pbr_sparse_opt) {
                        active = ctx.OpINotEqual(ctx.U1, target, base_it->second.zero_bda);
                    }
                }
            }
        }
    }
    if (Sirit::ValidId(target)) {
        // Resolved via GeneralShift fast-path / cold fallback above.
    } else if (Sirit::ValidId(chosen)) {
        const Id zero_bda{
            Sirit::ValidId(ctx.entry_sparse_zero_bda)
                ? ctx.entry_sparse_zero_bda
                : (Sirit::ValidId(ctx.bb_sparse_zero_bda)
                       ? ctx.bb_sparse_zero_bda
                       : ctx.OpLoad(ctx.U64,
                                    ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                                      ctx.Const(ctx.sparse_zero_page_member_index))))};
        if ((w82_zero_branch || w83_fast_hi) && !Sirit::ValidId(ctx.bb_sparse_zero_bda)) {
            ctx.bb_sparse_zero_bda = zero_bda;
        }
        active = ctx.OpINotEqual(ctx.U1, chosen, u64_zero);
        target = ctx.OpSelect(ctx.U64, active, ctx.OpIAdd(ctx.U64, address, chosen), zero_bda);
    } else if (Sirit::ValidId(ctx.sparse_resolve_load_func) &&
               !(w83_fast_hi && Sirit::ValidId(ctx.entry_sparse_zero_bda))) {
        target = ctx.OpFunctionCall(ctx.U64, ctx.sparse_resolve_load_func, address);
        if (!pbr_sparse_opt) {
            const Id zero_bda{ctx.OpLoad(
                ctx.U64, ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                           ctx.Const(ctx.sparse_zero_page_member_index)))};
            active = ctx.OpINotEqual(ctx.U1, target, zero_bda);
        }
    } else {
        const Id hi{ExtractAddressHi(ctx, addr_val, address)};
        chosen = ResolveSparseChosenHi(ctx, hi);
        const Id zero_bda{
            Sirit::ValidId(ctx.entry_sparse_zero_bda)
                ? ctx.entry_sparse_zero_bda
                : ctx.OpLoad(ctx.U64,
                             ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                               ctx.Const(ctx.sparse_zero_page_member_index)))};
        active = ctx.OpINotEqual(ctx.U1, chosen, u64_zero);
        target = ctx.OpSelect(ctx.U64, active, ctx.OpIAdd(ctx.U64, address, chosen), zero_bda);
        if (w83_fast_hi && Sirit::ValidId(ctx.entry_sparse_zero_bda)) {
            Shader::GetW83GpuStats().fast_hi.fetch_add(1, std::memory_order_relaxed);
        }
    }
    ctx.bb_sparse_load_cache.emplace(address.value, std::pair{target, active});
    return {target, active};
}

Id ResolveSparseAddrSinkStore(EmitContext& ctx, const IR::Value& addr_val, Id address) {
    if (const auto it = ctx.bb_sparse_store_cache.find(address.value);
        it != ctx.bb_sparse_store_cache.end()) {
        return it->second;
    }
    const Id pc_u64_ptr{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U64)};
    const Id u64_zero{ctx.Constant(ctx.U64, u64{0})};
    const bool w82_zero_branch{Shader::W82VsXmadZeroBranchEnabled()};
    const bool w83_fast_hi{Shader::W83SparseBdaFastHiEnabled()};
    Id chosen{};
    if (!addr_val.IsEmpty()) {
        const auto [base_inst, offset_kind] = UnwrapSparseBase(addr_val);
        u32 gen_shift_k{0U};
        const IR::Inst* const gen_idx_inst{
            (offset_kind == BaseOffsetKind::GeneralShift && base_inst)
                ? ExtractGeneralShiftIndex(addr_val, base_inst, gen_shift_k)
                : nullptr};
        const u32 w82_4sub_max_k{Shader::W84dSparseShift6Enabled() ? 6U : 4U};
        const bool use_w82_4sub{
            (w82_zero_branch && offset_kind == BaseOffsetKind::GeneralShift &&
             gen_shift_k >= 1U && gen_shift_k <= w82_4sub_max_k) ||
            (w83_fast_hi && offset_kind == BaseOffsetKind::TwoU32)};
        if (base_inst && Sirit::ValidId(base_inst->Definition<Id>()) &&
            (offset_kind == BaseOffsetKind::None || offset_kind == BaseOffsetKind::ExactU32 ||
             use_w82_4sub)) {
            if (const auto count_it = ctx.bb_sparse_base_counts.find(base_inst);
                count_it != ctx.bb_sparse_base_counts.end() && count_it->second >= 2U) {
                auto base_it = ctx.bb_sparse_base_cache.find(base_inst);
                if (base_it == ctx.bb_sparse_base_cache.end()) {
                    const Id base_id{base_inst->Definition<Id>()};
                    const Id base_hi{ExtractAddressHi(ctx, IR::Value{base_inst}, base_id)};
                    const Id delta_0{ResolveSparseChosenHi(ctx, base_hi)};
                    base_it = ctx.bb_sparse_base_cache
                                  .emplace(base_inst, EmitContext::SparseBaseEntry{
                                                          base_hi, delta_0, {}, {}, {}, {}, {}})
                                  .first;
                }
                if (offset_kind == BaseOffsetKind::None) {
                    chosen = base_it->second.delta_0;
                } else if (offset_kind == BaseOffsetKind::ExactU32) {
                    if (!Sirit::ValidId(base_it->second.delta_1)) {
                        base_it->second.delta_1 = ResolveSparseChosenHi(
                            ctx, ctx.OpIAdd(ctx.U32[1], base_it->second.base_hi, ctx.Const(1U)));
                    }
                    const Id addr_hi{ExtractAddressHi(ctx, addr_val, address)};
                    const Id crossed{ctx.OpINotEqual(ctx.U1, addr_hi, base_it->second.base_hi)};
                    chosen = ctx.OpSelect(ctx.U64, crossed, base_it->second.delta_1,
                                          base_it->second.delta_0);
                } else if (use_w82_4sub) {
                    auto& e = base_it->second;
                    if (!Sirit::ValidId(e.delta_1)) {
                        e.delta_1 = ResolveSparseChosenHi(
                            ctx, ctx.OpIAdd(ctx.U32[1], e.base_hi, ctx.Const(1U)));
                    }
                    if (!Sirit::ValidId(e.delta_2)) {
                        e.delta_2 = ResolveSparseChosenHi(
                            ctx, ctx.OpIAdd(ctx.U32[1], e.base_hi, ctx.Const(2U)));
                    }
                    if (!Sirit::ValidId(e.delta_3)) {
                        e.delta_3 = ResolveSparseChosenHi(
                            ctx, ctx.OpIAdd(ctx.U32[1], e.base_hi, ctx.Const(3U)));
                    }
                    const Id addr_hi{ExtractAddressHi(ctx, addr_val, address)};
                    const Id diff{ctx.OpISub(ctx.U32[1], addr_hi, e.base_hi)};
                    const Id is0{ctx.OpIEqual(ctx.U1, diff, ctx.u32_zero_value)};
                    const Id is2{ctx.OpIEqual(ctx.U1, diff, ctx.Const(2U))};
                    const Id lt2{ctx.OpULessThan(ctx.U1, diff, ctx.Const(2U))};
                    const Id lt4{ctx.OpULessThan(ctx.U1, diff, ctx.Const(4U))};
                    const Id d01{ctx.OpSelect(ctx.U64, is0, e.delta_0, e.delta_1)};
                    const Id d23{ctx.OpSelect(ctx.U64, is2, e.delta_2, e.delta_3)};
                    const Id fallback_hi{ResolveSparseChosenHi(ctx, addr_hi)};
                    chosen = ctx.OpSelect(ctx.U64, lt4, ctx.OpSelect(ctx.U64, lt2, d01, d23),
                                          fallback_hi);
                    (void)gen_idx_inst;
                }
            }
        }
    }
    Id target{};
    if (!Sirit::ValidId(chosen) && Sirit::ValidId(ctx.sparse_resolve_sink_store_func) &&
        !(w83_fast_hi && Sirit::ValidId(ctx.entry_sparse_sink_bda))) {
        target = ctx.OpFunctionCall(ctx.U64, ctx.sparse_resolve_sink_store_func, address);
    } else {
        if (!Sirit::ValidId(chosen)) {
            const Id hi{ExtractAddressHi(ctx, addr_val, address)};
            chosen = ResolveSparseChosenHi(ctx, hi);
        }
        const Id sink_bda{
            Sirit::ValidId(ctx.entry_sparse_sink_bda)
                ? ctx.entry_sparse_sink_bda
                : (Sirit::ValidId(ctx.bb_sparse_sink_bda)
                       ? ctx.bb_sparse_sink_bda
                       : ctx.OpLoad(
                             ctx.U64,
                             ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                               ctx.Const(ctx.sparse_sink_page_member_index))))};
        if (!Sirit::ValidId(ctx.bb_sparse_sink_bda)) {
            ctx.bb_sparse_sink_bda = sink_bda;
        }
        const Id lo{ctx.OpCompositeExtract(ctx.U32[1], ctx.OpBitcast(ctx.U32[2], address), 0U)};
        const Id sink_off{
            ctx.OpUConvert(ctx.U64, ctx.OpBitwiseAnd(ctx.U32[1], lo, ctx.Const(0xFF0U)))};
        const Id sink_target{ctx.OpIAdd(ctx.U64, sink_bda, sink_off)};
        const Id active{ctx.OpINotEqual(ctx.U1, chosen, u64_zero)};
        target = ctx.OpSelect(ctx.U64, active, ctx.OpIAdd(ctx.U64, address, chosen), sink_target);
    }
    ctx.bb_sparse_store_cache.emplace(address.value, target);
    return target;
}

Id ResolveSparseAddrChecked(EmitContext& ctx, const IR::Value& addr_val, Id address) {
    if (const auto exact_it = ctx.bb_exact_page_cache.find(address.value);
        exact_it != ctx.bb_exact_page_cache.end()) {
        return exact_it->second;
    }
    Id host_addr{};
    const bool w83_fast_hi{Shader::W83SparseBdaFastHiEnabled() &&
                           Sirit::ValidId(ctx.entry_sparse_zero_bda)};
    if (Sirit::ValidId(ctx.sparse_resolve_store_func) && !w83_fast_hi) {
        host_addr = ctx.OpFunctionCall(ctx.U64, ctx.sparse_resolve_store_func, address);
    } else {
        const Id u64_zero{ctx.Constant(ctx.U64, u64{0})};
        const Id chosen{ResolveSparseChosenHi(ctx, ExtractAddressHi(ctx, addr_val, address))};
        const Id active{ctx.OpINotEqual(ctx.U1, chosen, u64_zero)};
        host_addr = ctx.OpSelect(ctx.U64, active, ctx.OpIAdd(ctx.U64, address, chosen), u64_zero);
        if (w83_fast_hi) {
            Shader::GetW83GpuStats().fast_hi.fetch_add(1, std::memory_order_relaxed);
        }
    }
    ctx.bb_exact_page_cache.emplace(address.value, host_addr);
    return host_addr;
}

Id ResolveGlobalPage(EmitContext& ctx, const IR::Value& addr_val, Id address, Id lo, Id hi) {
    if (const auto exact_it = ctx.bb_exact_page_cache.find(address.value);
        exact_it != ctx.bb_exact_page_cache.end()) {
        return exact_it->second;
    }
    const auto call_resolve = [&]() -> Id {
        if (ctx.slim_resolve_page) {
            return ctx.OpFunctionCall(ctx.U64, ctx.resolve_page_func, lo, hi,
                                      ctx.guest_pages_table_addr, ctx.guest_pages_table_valid);
        }
        return ctx.OpFunctionCall(ctx.U64, ctx.resolve_page_func, address,
                                  ctx.guest_pages_table_addr);
    };
    const int cache_mode{BbPageCacheMode()};
    if (cache_mode <= 0) {
        const Id page{call_resolve()};
        ctx.bb_exact_page_cache.emplace(address.value, page);
        return page;
    }
    const bool w97_cse{Shader::W97CsPack2AndPageCseEnabled()};
    const bool w99_cse{Shader::W99PageCseExtEnabled()};
    const int max_depth{w99_cse ? 6 : ((cache_mode == 1 && !w97_cse) ? 1 : 4)};
    const DecomposedAddress decomposed{DecomposeBaseOffset(addr_val, max_depth)};
    auto cache_it = ctx.bb_page_cache.end();
    if (decomposed.key.lo) {
        for (auto it = ctx.bb_page_cache.begin(); it != ctx.bb_page_cache.end(); ++it) {
            if (it->key == decomposed.key) {
                cache_it = it;
                break;
            }
        }
    }
    Id page{};
    if (cache_it != ctx.bb_page_cache.end() &&
        (decomposed.has_dynamic_offset || cache_it->has_dynamic_offset ||
         std::abs(decomposed.const_offset - cache_it->const_offset) < 4096)) {
        const auto& prev{*cache_it};
        if (ctx.slim_resolve_page) {
            page = ctx.OpFunctionCall(ctx.U64, ctx.resolve_page_cached_func,
                                      ctx.guest_pages_table_addr, ctx.guest_pages_table_valid,
                                      lo, hi, prev.lo, prev.hi, prev.page);
        } else {
            page = ctx.OpFunctionCall(ctx.U64, ctx.resolve_page_cached_func, address,
                                      ctx.guest_pages_table_addr, lo, hi, prev.lo, prev.hi, prev.page);
        }
    } else {
        page = call_resolve();
    }
    ctx.bb_exact_page_cache.emplace(address.value, page);
    if (decomposed.key.lo) {
        const EmitContext::BbPageCacheEntry entry{
            decomposed.key, address, lo, hi, page, decomposed.const_offset, decomposed.has_dynamic_offset};
        const size_t max_entries{w97_cse ? 16U : kMaxBbPageCacheEntries};
        if (cache_it != ctx.bb_page_cache.end()) {
            ctx.bb_page_cache.erase(cache_it);
            ctx.bb_page_cache.push_back(entry);
        } else {
            if (ctx.bb_page_cache.size() >= max_entries) {
                ctx.bb_page_cache.erase(ctx.bb_page_cache.begin());
            }
            ctx.bb_page_cache.push_back(entry);
        }
    }
    return page;
}

Id LoadGlobalCoalesced(EmitContext& ctx, const IR::Value& addr_val, Id address, Id result_type,
                       Id ptr_block, Id ptr_elem, u32 align, Id fallback_func) {
    if (!ctx.uses_page_load_only || !ctx.HasPageResolvePushConstants()) {
        return ctx.OpFunctionCall(result_type, fallback_func, address);
    }
    if (ctx.wants_sparse_bda) {
        const auto [target, mapped] = ResolveSparseAddrLoad(ctx, addr_val, address);
        const Id member{ctx.OpAccessChain(ptr_elem, ctx.OpConvertUToPtr(ptr_block, target), ctx.u32_zero_value)};
        const Id data{ctx.OpLoad(result_type, member, spv::MemoryAccessMask::Aligned, align)};
        if (Shader::W72SparseOptEnabled() ||
            ((ctx.stage == Stage::Mesh || ctx.stage == Stage::Task) &&
             Shader::W73MeshSparseOptEnabled()) ||
            ((ctx.stage == Stage::VertexA || ctx.stage == Stage::VertexB) &&
             Shader::W78VsXmadSparseEnabled()) ||
            Shader::W82VsXmadZeroBranchEnabled()) {
            return data;
        }
        return ctx.OpSelect(result_type, mapped, data, ctx.ConstantNull(result_type));
    }
    const Id u64_zero{ctx.Constant(ctx.U64, u64{0})};
    const Id words{ctx.OpBitcast(ctx.U32[2], address)};
    const Id lo{ctx.OpCompositeExtract(ctx.U32[1], words, 0U)};
    const Id hi{ctx.OpCompositeExtract(ctx.U32[1], words, 1U)};

    const Id resolved{ResolveGlobalPage(ctx, addr_val, address, lo, hi)};
    const Id mapped{ctx.OpINotEqual(ctx.U1, resolved, u64_zero)};
    Id target{};
    if (ctx.slim_resolve_returns_addr) {
        target = ctx.OpSelect(ctx.U64, mapped, resolved, ctx.guest_pages_table_addr);
    } else {
        const Id page_off{ctx.OpUConvert(ctx.U64, ctx.OpBitwiseAnd(ctx.U32[1], lo, ctx.Const(0xfffU)))};
        target = ctx.OpSelect(ctx.U64, mapped, ctx.OpIAdd(ctx.U64, resolved, page_off), ctx.guest_pages_table_addr);
    }
    const Id member{ctx.OpAccessChain(ptr_elem, ctx.OpConvertUToPtr(ptr_block, target), ctx.u32_zero_value)};
    const Id data{ctx.OpLoad(result_type, member, spv::MemoryAccessMask::Aligned, align)};
    return ctx.OpSelect(result_type, mapped, data, ctx.ConstantNull(result_type));
}

Id LoadGlobalNarrow(EmitContext& ctx, const IR::Value& addr_val, u32 bits, bool is_signed) {
    if (!ctx.profile.support_int64) {
        LOG_WARNING(Shader_SPIRV, "Int64 not supported, ignoring memory operation");
        return ctx.Const(0u);
    }
    const Id address{ctx.Def(addr_val)};
    if (ctx.uses_page_load_only && ctx.HasPageResolvePushConstants()) {
        if (bits == 8 && Sirit::ValidId(ctx.psb_load_u8_ptr_block)) {
            const Id val{LoadGlobalCoalesced(ctx, addr_val, address, ctx.U8,
                                             ctx.psb_load_u8_ptr_block, ctx.psb_load_u8_ptr_elem,
                                             1U, ctx.load_global_func_u32)};
            return is_signed ? ctx.OpSConvert(ctx.U32[1], val) : ctx.OpUConvert(ctx.U32[1], val);
        }
        if (bits == 16 && Sirit::ValidId(ctx.psb_load_u16_ptr_block)) {
            const Id val{LoadGlobalCoalesced(ctx, addr_val, address, ctx.U16,
                                             ctx.psb_load_u16_ptr_block, ctx.psb_load_u16_ptr_elem,
                                             2U, ctx.load_global_func_u32)};
            return is_signed ? ctx.OpSConvert(ctx.U32[1], val) : ctx.OpUConvert(ctx.U32[1], val);
        }
    }
    const Id aligned{ctx.OpBitwiseAnd(ctx.U64, address, ctx.Constant(ctx.U64, u64{~u64{3}}))};
    const Id word{LoadGlobalCoalesced(ctx, addr_val, aligned, ctx.U32[1], ctx.psb_load_u32_ptr_block,
                                      ctx.psb_load_u32_ptr_elem, 4U, ctx.load_global_func_u32)};
    const Id low{ctx.OpBitwiseAnd(ctx.U32[1], ctx.OpUConvert(ctx.U32[1], address), ctx.Const(3u))};
    const Id shift{ctx.OpShiftLeftLogical(ctx.U32[1], low, ctx.Const(3u))};
    return is_signed ? ctx.OpBitFieldSExtract(ctx.U32[1], word, shift, ctx.Const(bits))
                     : ctx.OpBitFieldUExtract(ctx.U32[1], word, shift, ctx.Const(bits));
}
} // Anonymous namespace

void PreScanSparseBaseCounts(EmitContext& ctx, const IR::Block& block) {
    std::unordered_set<const IR::Inst*> seen_addrs;
    for (const IR::Inst& inst : block.Instructions()) {
        switch (inst.GetOpcode()) {
        case IR::Opcode::LoadGlobalU8:
        case IR::Opcode::LoadGlobalS8:
        case IR::Opcode::LoadGlobalU16:
        case IR::Opcode::LoadGlobalS16:
        case IR::Opcode::LoadGlobal32:
        case IR::Opcode::LoadGlobal64:
        case IR::Opcode::LoadGlobal128: {
            const IR::Value addr{inst.Arg(0).Resolve()};
            const IR::Inst* const addr_inst{addr.TryInstRecursive()};
            if (addr_inst && !seen_addrs.insert(addr_inst).second) {
                break;
            }
            const auto [base_inst, offset_kind] = UnwrapSparseBase(addr);
            if (base_inst && (offset_kind != BaseOffsetKind::GeneralShift ||
                              Shader::W82VsXmadZeroBranchEnabled() ||
                              Sirit::ValidId(ctx.sparse_resolve_load_func))) {
                ++ctx.bb_sparse_base_counts[base_inst];
            }
            break;
        }
        case IR::Opcode::WriteGlobalU8:
        case IR::Opcode::WriteGlobalS8:
        case IR::Opcode::WriteGlobalU16:
        case IR::Opcode::WriteGlobalS16:
        case IR::Opcode::WriteGlobal32:
        case IR::Opcode::WriteGlobal64:
        case IR::Opcode::WriteGlobal128: {
            if (!ctx.uses_sparse_sink_stores) {
                break;
            }
            const IR::Value addr{inst.Arg(0).Resolve()};
            const IR::Inst* const addr_inst{addr.TryInstRecursive()};
            if (addr_inst && !seen_addrs.insert(addr_inst).second) {
                break;
            }
            const auto [base_inst, offset_kind] = UnwrapSparseBase(addr);
            if (base_inst && (offset_kind != BaseOffsetKind::GeneralShift ||
                              Shader::W82VsXmadZeroBranchEnabled())) {
                ++ctx.bb_sparse_base_counts[base_inst];
            }
            break;
        }
        default:
            break;
        }
    }
}

Id EmitLoadGlobalU8(EmitContext& ctx, const IR::Value& address) {
    return LoadGlobalNarrow(ctx, address, 8, false);
}

Id EmitLoadGlobalS8(EmitContext& ctx, const IR::Value& address) {
    return LoadGlobalNarrow(ctx, address, 8, true);
}

Id EmitLoadGlobalU16(EmitContext& ctx, const IR::Value& address) {
    return LoadGlobalNarrow(ctx, address, 16, false);
}

Id EmitLoadGlobalS16(EmitContext& ctx, const IR::Value& address) {
    return LoadGlobalNarrow(ctx, address, 16, true);
}

Id EmitLoadGlobal32(EmitContext& ctx, const IR::Value& addr_val) {
    if (ctx.profile.support_int64) {
        return LoadGlobalCoalesced(ctx, addr_val, ctx.Def(addr_val), ctx.U32[1],
                                   ctx.psb_load_u32_ptr_block, ctx.psb_load_u32_ptr_elem, 4U,
                                   ctx.load_global_func_u32);
    }
    LOG_WARNING(Shader_SPIRV, "Int64 not supported, ignoring memory operation");
    return ctx.Const(0u);
}

Id EmitLoadGlobal64(EmitContext& ctx, IR::Inst* inst, const IR::Value& addr_val) {
    if (!ctx.profile.support_int64) {
        LOG_WARNING(Shader_SPIRV, "Int64 not supported, ignoring memory operation");
        return ctx.Const(0u, 0u);
    }
    const u32 explicit_align{inst->Flags<u32>()};
    const u32 align{explicit_align ? explicit_align : 8U};
    const Id address{ctx.Def(addr_val)};
    if (align < 8U &&
        (!ctx.uses_page_load_only || !ctx.HasPageResolvePushConstants() || !ctx.wants_sparse_bda)) {
        const Id w0{LoadGlobalCoalesced(ctx, addr_val, address, ctx.U32[1],
                                        ctx.psb_load_u32_ptr_block, ctx.psb_load_u32_ptr_elem, 4U,
                                        ctx.load_global_func_u32)};
        const Id addr1{ctx.OpIAdd(ctx.U64, address, ctx.Constant(ctx.U64, u64{4}))};
        const Id w1{LoadGlobalCoalesced(ctx, IR::Value{}, addr1, ctx.U32[1],
                                        ctx.psb_load_u32_ptr_block, ctx.psb_load_u32_ptr_elem, 4U,
                                        ctx.load_global_func_u32)};
        return ctx.OpCompositeConstruct(ctx.U32[2], w0, w1);
    }
    return LoadGlobalCoalesced(ctx, addr_val, address, ctx.U32[2], ctx.psb_load_u32x2_ptr_block,
                               ctx.psb_load_u32x2_ptr_elem, align, ctx.load_global_func_u32x2);
}

Id EmitLoadGlobal128(EmitContext& ctx, IR::Inst* inst, const IR::Value& addr_val) {
    if (!ctx.profile.support_int64) {
        LOG_WARNING(Shader_SPIRV, "Int64 not supported, ignoring memory operation");
        return ctx.Const(0u, 0u, 0u, 0u);
    }
    const u32 explicit_align{inst->Flags<u32>()};
    const u32 align{explicit_align ? explicit_align : 16U};
    const Id address{ctx.Def(addr_val)};
    if (align < 16U &&
        (!ctx.uses_page_load_only || !ctx.HasPageResolvePushConstants() || !ctx.wants_sparse_bda)) {
        const Id w0{LoadGlobalCoalesced(ctx, addr_val, address, ctx.U32[1],
                                        ctx.psb_load_u32_ptr_block, ctx.psb_load_u32_ptr_elem, 4U,
                                        ctx.load_global_func_u32)};
        const Id w1{LoadGlobalCoalesced(
            ctx, IR::Value{}, ctx.OpIAdd(ctx.U64, address, ctx.Constant(ctx.U64, u64{4})),
            ctx.U32[1], ctx.psb_load_u32_ptr_block, ctx.psb_load_u32_ptr_elem, 4U,
            ctx.load_global_func_u32)};
        const Id w2{LoadGlobalCoalesced(
            ctx, IR::Value{}, ctx.OpIAdd(ctx.U64, address, ctx.Constant(ctx.U64, u64{8})),
            ctx.U32[1], ctx.psb_load_u32_ptr_block, ctx.psb_load_u32_ptr_elem, 4U,
            ctx.load_global_func_u32)};
        const Id w3{LoadGlobalCoalesced(
            ctx, IR::Value{}, ctx.OpIAdd(ctx.U64, address, ctx.Constant(ctx.U64, u64{12})),
            ctx.U32[1], ctx.psb_load_u32_ptr_block, ctx.psb_load_u32_ptr_elem, 4U,
            ctx.load_global_func_u32)};
        return ctx.OpCompositeConstruct(ctx.U32[4], w0, w1, w2, w3);
    }
    return LoadGlobalCoalesced(ctx, addr_val, address, ctx.U32[4], ctx.psb_load_u32x4_ptr_block,
                               ctx.psb_load_u32x4_ptr_elem, align, ctx.load_global_func_u32x4);
}

// (claysong) 8- and 16-bit stores through a pointer no storage buffer was found for: the aligned 32-bit word by the same
// search as LoadGlobal32, changed in place with a compare-exchange loop (spirv_emit_context.cpp). They threw "not
// implemented", the same gap as the narrow loads (issue 192)
namespace {
void WriteGlobalCoalesced(EmitContext& ctx, const IR::Value& addr_val, Id value,
                          Id write_page_func, Id fallback_func);

void WriteGlobalSparseSink(EmitContext& ctx, const IR::Value& addr_val, Id address, Id value,
                           Id ptr_block, Id ptr_elem, u32 align) {
    const Id target{ResolveSparseAddrSinkStore(ctx, addr_val, address)};
    const Id member{
        ctx.OpAccessChain(ptr_elem, ctx.OpConvertUToPtr(ptr_block, target), ctx.u32_zero_value)};
    ctx.OpStore(member, value, spv::MemoryAccessMask::Aligned, align);
    Shader::GetW86S3Stats().sparse_sink_stores.fetch_add(1, std::memory_order_relaxed);
}

void WriteGlobalNarrow(EmitContext& ctx, const IR::Value& addr_val, Id value, u32 bits) {
    if (!ctx.profile.support_int64) {
        LOG_WARNING(Shader_SPIRV, "Int64 not supported, ignoring memory operation");
        return;
    }
    if (ctx.uses_sparse_sink_stores && ctx.HasPageResolvePushConstants()) {
        if (bits == 8 && Sirit::ValidId(ctx.psb_write_u8_ptr_block)) {
            WriteGlobalSparseSink(ctx, addr_val, ctx.Def(addr_val), ctx.OpUConvert(ctx.U8, value),
                                  ctx.psb_write_u8_ptr_block, ctx.psb_write_u8_ptr_elem, 1U);
            return;
        }
        if (bits == 16 && Sirit::ValidId(ctx.psb_write_u16_ptr_block)) {
            WriteGlobalSparseSink(ctx, addr_val, ctx.Def(addr_val), ctx.OpUConvert(ctx.U16, value),
                                  ctx.psb_write_u16_ptr_block, ctx.psb_write_u16_ptr_elem, 2U);
            return;
        }
    }
    const bool page_write_enabled{ctx.uses_page_write_only};
    if (bits == 8 && (Sirit::ValidId(ctx.write_global_func_u8) ||
                      (page_write_enabled && ctx.HasPageResolvePushConstants() &&
                       Sirit::ValidId(ctx.write_page_u8_func)))) {
        WriteGlobalCoalesced(ctx, addr_val, ctx.OpUConvert(ctx.U8, value),
                             ctx.write_page_u8_func, ctx.write_global_func_u8);
        return;
    }
    if (bits == 16 && (Sirit::ValidId(ctx.write_global_func_u16) ||
                       (page_write_enabled && ctx.HasPageResolvePushConstants() &&
                        Sirit::ValidId(ctx.write_page_u16_func)))) {
        WriteGlobalCoalesced(ctx, addr_val, ctx.OpUConvert(ctx.U16, value),
                             ctx.write_page_u16_func, ctx.write_global_func_u16);
        return;
    }
    const Id address{ctx.Def(addr_val)};
    const Id low{ctx.OpBitwiseAnd(ctx.U32[1], ctx.OpUConvert(ctx.U32[1], address), ctx.Const(3u))};
    const Id bit_offset{ctx.OpShiftLeftLogical(ctx.U32[1], low, ctx.Const(3u))};
    ctx.OpFunctionCall(ctx.TypeVoid(), ctx.write_global_cas_loop_func, address, value, bit_offset, ctx.Const(bits));
}
} // Anonymous namespace

void EmitWriteGlobalU8(EmitContext& ctx, const IR::Value& address, Id value) {
    WriteGlobalNarrow(ctx, address, value, 8);
}

void EmitWriteGlobalS8(EmitContext& ctx, const IR::Value& address, Id value) {
    WriteGlobalNarrow(ctx, address, value, 8);
}

void EmitWriteGlobalU16(EmitContext& ctx, const IR::Value& address, Id value) {
    WriteGlobalNarrow(ctx, address, value, 16);
}

void EmitWriteGlobalS16(EmitContext& ctx, const IR::Value& address, Id value) {
    WriteGlobalNarrow(ctx, address, value, 16);
}

namespace {
void WriteGlobalCoalescedId(EmitContext& ctx, const IR::Value& addr_val, Id address, Id value,
                            Id write_page_func, Id fallback_func) {
    if (!ctx.uses_page_write_only || !ctx.HasPageResolvePushConstants() ||
        !Sirit::ValidId(write_page_func)) {
        ctx.OpFunctionCall(ctx.void_id, fallback_func, address, value);
        return;
    }
    if (ctx.wants_sparse_bda) {
        const Id page{ResolveSparseAddrChecked(ctx, addr_val, address)};
        if (ctx.slim_resolve_returns_addr) {
            ctx.OpFunctionCall(ctx.void_id, write_page_func, page, value);
        } else {
            const Id lo{ctx.OpCompositeExtract(ctx.U32[1], ctx.OpBitcast(ctx.U32[2], address), 0U)};
            ctx.OpFunctionCall(ctx.void_id, write_page_func, page, lo, value);
        }
        return;
    }
    const Id words{ctx.OpBitcast(ctx.U32[2], address)};
    const Id lo{ctx.OpCompositeExtract(ctx.U32[1], words, 0U)};
    const Id hi{ctx.OpCompositeExtract(ctx.U32[1], words, 1U)};

    const Id page{ResolveGlobalPage(ctx, addr_val, address, lo, hi)};

    if (ctx.slim_resolve_returns_addr) {
        ctx.OpFunctionCall(ctx.void_id, write_page_func, page, value);
    } else {
        ctx.OpFunctionCall(ctx.void_id, write_page_func, page, lo, value);
    }
}

void WriteGlobalCoalesced(EmitContext& ctx, const IR::Value& addr_val, Id value,
                          Id write_page_func, Id fallback_func) {
    WriteGlobalCoalescedId(ctx, addr_val, ctx.Def(addr_val), value, write_page_func, fallback_func);
}

void WriteGlobalSparseInlineAligned(EmitContext& ctx, const IR::Value& addr_val, Id address,
                                    Id value, Id ptr_block, Id ptr_elem, u32 align) {
    const Id page{ResolveSparseAddrChecked(ctx, addr_val, address)};
    const Id u64_zero{ctx.Constant(ctx.U64, u64{0})};
    const Id mapped{ctx.OpINotEqual(ctx.U1, page, u64_zero)};
    const Id store_lbl{ctx.OpLabel()};
    const Id merge_lbl{ctx.OpLabel()};
    ctx.OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
    ctx.OpBranchConditional(mapped, store_lbl, merge_lbl);
    ctx.AddLabel(store_lbl);
    const Id member{
        ctx.OpAccessChain(ptr_elem, ctx.OpConvertUToPtr(ptr_block, page), ctx.u32_zero_value)};
    ctx.OpStore(member, value, spv::MemoryAccessMask::Aligned, align);
    ctx.OpBranch(merge_lbl);
    ctx.AddLabel(merge_lbl);
    ctx.SetCurrentSpirvBlock(merge_lbl);
}
} // Anonymous namespace

void EmitWriteGlobal32(EmitContext& ctx, const IR::Value& address, Id value) {
    if (ctx.profile.support_int64) {
        if (ctx.uses_sparse_sink_stores && ctx.HasPageResolvePushConstants() &&
            Sirit::ValidId(ctx.psb_write_u32_ptr_block)) {
            WriteGlobalSparseSink(ctx, address, ctx.Def(address), value,
                                  ctx.psb_write_u32_ptr_block, ctx.psb_write_u32_ptr_elem, 4U);
            return;
        }
        WriteGlobalCoalesced(ctx, address, value, ctx.write_page_u32_func, ctx.write_global_func_u32);
        return;
    }
    LOG_WARNING(Shader_SPIRV, "Int64 not supported, ignoring memory operation");
}

void EmitWriteGlobal64(EmitContext& ctx, IR::Inst* inst, const IR::Value& addr_val, Id value) {
    if (!ctx.profile.support_int64) {
        LOG_WARNING(Shader_SPIRV, "Int64 not supported, ignoring memory operation");
        return;
    }
    const u32 explicit_align{inst->Flags<u32>()};
    const u32 align{explicit_align ? explicit_align : 8U};
    const Id address{ctx.Def(addr_val)};
    if (ctx.uses_sparse_sink_stores && ctx.HasPageResolvePushConstants() &&
        Sirit::ValidId(ctx.psb_write_u32x2_ptr_block)) {
        WriteGlobalSparseSink(ctx, addr_val, address, value, ctx.psb_write_u32x2_ptr_block,
                              ctx.psb_write_u32x2_ptr_elem, align);
        return;
    }
    if (align < 8U) {
        if (ctx.uses_page_write_only && ctx.HasPageResolvePushConstants() &&
            ctx.wants_sparse_bda && Sirit::ValidId(ctx.psb_write_u32x2_ptr_block)) {
            WriteGlobalSparseInlineAligned(ctx, addr_val, address, value,
                                           ctx.psb_write_u32x2_ptr_block,
                                           ctx.psb_write_u32x2_ptr_elem, align);
            return;
        }
        const Id w0{ctx.OpCompositeExtract(ctx.U32[1], value, 0U)};
        const Id w1{ctx.OpCompositeExtract(ctx.U32[1], value, 1U)};
        WriteGlobalCoalescedId(ctx, addr_val, address, w0, ctx.write_page_u32_func,
                               ctx.write_global_func_u32);
        WriteGlobalCoalescedId(
            ctx, IR::Value{}, ctx.OpIAdd(ctx.U64, address, ctx.Constant(ctx.U64, u64{4})), w1,
            ctx.write_page_u32_func, ctx.write_global_func_u32);
        return;
    }
    WriteGlobalCoalescedId(ctx, addr_val, address, value, ctx.write_page_u32x2_func,
                           ctx.write_global_func_u32x2);
}

void EmitWriteGlobal128(EmitContext& ctx, IR::Inst* inst, const IR::Value& addr_val, Id value) {
    if (!ctx.profile.support_int64) {
        LOG_WARNING(Shader_SPIRV, "Int64 not supported, ignoring memory operation");
        return;
    }
    const u32 explicit_align{inst->Flags<u32>()};
    const u32 align{explicit_align ? explicit_align : 16U};
    const Id address{ctx.Def(addr_val)};
    if (ctx.uses_sparse_sink_stores && ctx.HasPageResolvePushConstants() &&
        Sirit::ValidId(ctx.psb_write_u32x4_ptr_block)) {
        WriteGlobalSparseSink(ctx, addr_val, address, value, ctx.psb_write_u32x4_ptr_block,
                              ctx.psb_write_u32x4_ptr_elem, align);
        return;
    }
    if (align < 16U) {
        if (ctx.uses_page_write_only && ctx.HasPageResolvePushConstants() &&
            ctx.wants_sparse_bda && Sirit::ValidId(ctx.psb_write_u32x4_ptr_block)) {
            WriteGlobalSparseInlineAligned(ctx, addr_val, address, value,
                                           ctx.psb_write_u32x4_ptr_block,
                                           ctx.psb_write_u32x4_ptr_elem, align);
            return;
        }
        for (u32 k = 0; k < 4U; ++k) {
            const Id wk{ctx.OpCompositeExtract(ctx.U32[1], value, k)};
            const Id addr_k{k == 0U
                                ? address
                                : ctx.OpIAdd(ctx.U64, address, ctx.Constant(ctx.U64, u64{k * 4ULL}))};
            WriteGlobalCoalescedId(ctx, k == 0U ? addr_val : IR::Value{}, addr_k, wk,
                                   ctx.write_page_u32_func, ctx.write_global_func_u32);
        }
        return;
    }
    WriteGlobalCoalescedId(ctx, addr_val, address, value, ctx.write_page_u32x4_func,
                           ctx.write_global_func_u32x4);
}

Id EmitLoadStorageU8(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    const bool is_ro_ubo{binding.IsImmediate() && binding.U32() < Info::MAX_SSBOS &&
                         ctx.ssbo_is_ro_ubo[binding.U32()]};
    if (ctx.profile.support_int8 && ctx.profile.support_storage_buffer_8bit &&
        (!is_ro_ubo || ctx.profile.support_uniform_and_storage_buffer_8bit) &&
        ctx.profile.support_descriptor_aliasing) {
        return ctx.OpUConvert(ctx.U32[1],
                              LoadStorage(ctx, binding, offset, ctx.U8, ctx.storage_types.U8,
                                          sizeof(u8), &StorageDefinitions::U8));
    } else {
        return ctx.OpBitFieldUExtract(ctx.U32[1], LoadStorage32(ctx, binding, offset),
                                      ctx.BitOffset8(offset), ctx.Const(8u));
    }
}

Id EmitLoadStorageS8(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    const bool is_ro_ubo{binding.IsImmediate() && binding.U32() < Info::MAX_SSBOS &&
                         ctx.ssbo_is_ro_ubo[binding.U32()]};
    if (ctx.profile.support_int8 && ctx.profile.support_storage_buffer_8bit &&
        (!is_ro_ubo || ctx.profile.support_uniform_and_storage_buffer_8bit) &&
        ctx.profile.support_descriptor_aliasing) {
        return ctx.OpSConvert(ctx.U32[1],
                              LoadStorage(ctx, binding, offset, ctx.S8, ctx.storage_types.S8,
                                          sizeof(s8), &StorageDefinitions::S8));
    } else {
        return ctx.OpBitFieldSExtract(ctx.U32[1], LoadStorage32(ctx, binding, offset),
                                      ctx.BitOffset8(offset), ctx.Const(8u));
    }
}

Id EmitLoadStorageU16(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    const bool is_ro_ubo{binding.IsImmediate() && binding.U32() < Info::MAX_SSBOS &&
                         ctx.ssbo_is_ro_ubo[binding.U32()]};
    if (ctx.profile.support_int16 && ctx.profile.support_storage_buffer_16bit &&
        (!is_ro_ubo || ctx.profile.support_uniform_and_storage_buffer_16bit) &&
        ctx.profile.support_descriptor_aliasing) {
        return ctx.OpUConvert(ctx.U32[1],
                              LoadStorage(ctx, binding, offset, ctx.U16, ctx.storage_types.U16,
                                          sizeof(u16), &StorageDefinitions::U16));
    } else {
        return ctx.OpBitFieldUExtract(ctx.U32[1], LoadStorage32(ctx, binding, offset),
                                      ctx.BitOffset16(offset), ctx.Const(16u));
    }
}

Id EmitLoadStorageS16(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    const bool is_ro_ubo{binding.IsImmediate() && binding.U32() < Info::MAX_SSBOS &&
                         ctx.ssbo_is_ro_ubo[binding.U32()]};
    if (ctx.profile.support_int16 && ctx.profile.support_storage_buffer_16bit &&
        (!is_ro_ubo || ctx.profile.support_uniform_and_storage_buffer_16bit) &&
        ctx.profile.support_descriptor_aliasing) {
        return ctx.OpSConvert(ctx.U32[1],
                              LoadStorage(ctx, binding, offset, ctx.S16, ctx.storage_types.S16,
                                          sizeof(s16), &StorageDefinitions::S16));
    } else {
        return ctx.OpBitFieldSExtract(ctx.U32[1], LoadStorage32(ctx, binding, offset),
                                      ctx.BitOffset16(offset), ctx.Const(16u));
    }
}

Id EmitLoadStorage32(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    return LoadStorage32(ctx, binding, offset);
}

Id EmitLoadStorage64(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    if (ctx.profile.support_descriptor_aliasing) {
        return LoadStorage(ctx, binding, offset, ctx.U32[2], ctx.storage_types.U32x2,
                           sizeof(u32[2]), &StorageDefinitions::U32x2);
    } else {
        return ctx.OpCompositeConstruct(ctx.U32[2], LoadStorage32(ctx, binding, offset, 0),
                                        LoadStorage32(ctx, binding, offset, 1));
    }
}

Id EmitLoadStorage128(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset) {
    if (ctx.profile.support_descriptor_aliasing) {
        return LoadStorage(ctx, binding, offset, ctx.U32[4], ctx.storage_types.U32x4,
                           sizeof(u32[4]), &StorageDefinitions::U32x4);
    } else {
        return ctx.OpCompositeConstruct(ctx.U32[4], LoadStorage32(ctx, binding, offset, 0),
                                        LoadStorage32(ctx, binding, offset, 1),
                                        LoadStorage32(ctx, binding, offset, 2),
                                        LoadStorage32(ctx, binding, offset, 3));
    }
}

void EmitWriteStorageU8(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                        Id value) {
    if (ctx.profile.support_int8 && ctx.profile.support_storage_buffer_8bit &&
        ctx.profile.support_descriptor_aliasing) {
        WriteStorage(ctx, binding, offset, ctx.OpSConvert(ctx.U8, value), ctx.storage_types.U8,
                     sizeof(u8), &StorageDefinitions::U8);
    } else {
        WriteStorageByCasLoop(ctx, binding, offset, value, ctx.BitOffset8(offset), ctx.Const(8u));
    }
}

void EmitWriteStorageS8(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                        Id value) {
    if (ctx.profile.support_int8 && ctx.profile.support_storage_buffer_8bit &&
        ctx.profile.support_descriptor_aliasing) {
        WriteStorage(ctx, binding, offset, ctx.OpSConvert(ctx.S8, value), ctx.storage_types.S8,
                     sizeof(s8), &StorageDefinitions::S8);
    } else {
        WriteStorageByCasLoop(ctx, binding, offset, value, ctx.BitOffset8(offset), ctx.Const(8u));
    }
}

void EmitWriteStorageU16(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                         Id value) {
    if (ctx.profile.support_int16 && ctx.profile.support_storage_buffer_16bit &&
        ctx.profile.support_descriptor_aliasing) {
        WriteStorage(ctx, binding, offset, ctx.OpSConvert(ctx.U16, value), ctx.storage_types.U16,
                     sizeof(u16), &StorageDefinitions::U16);
    } else {
        WriteStorageByCasLoop(ctx, binding, offset, value, ctx.BitOffset16(offset), ctx.Const(16u));
    }
}

void EmitWriteStorageS16(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                         Id value) {
    if (ctx.profile.support_int16 && ctx.profile.support_storage_buffer_16bit &&
        ctx.profile.support_descriptor_aliasing) {
        WriteStorage(ctx, binding, offset, ctx.OpSConvert(ctx.S16, value), ctx.storage_types.S16,
                     sizeof(s16), &StorageDefinitions::S16);
    } else {
        WriteStorageByCasLoop(ctx, binding, offset, value, ctx.BitOffset16(offset), ctx.Const(16u));
    }
}

void EmitWriteStorage32(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                        Id value) {
    WriteStorage32(ctx, binding, offset, value);
}

void EmitWriteStorage64(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                        Id value) {
    if (ctx.profile.support_descriptor_aliasing) {
        WriteStorage(ctx, binding, offset, value, ctx.storage_types.U32x2, sizeof(u32[2]),
                     &StorageDefinitions::U32x2);
    } else {
        for (u32 index = 0; index < 2; ++index) {
            const Id element{ctx.OpCompositeExtract(ctx.U32[1], value, index)};
            WriteStorage32(ctx, binding, offset, element, index);
        }
    }
}

void EmitWriteStorage128(EmitContext& ctx, const IR::Value& binding, const IR::Value& offset,
                         Id value) {
    if (ctx.profile.support_descriptor_aliasing) {
        WriteStorage(ctx, binding, offset, value, ctx.storage_types.U32x4, sizeof(u32[4]),
                     &StorageDefinitions::U32x4);
    } else {
        for (u32 index = 0; index < 4; ++index) {
            const Id element{ctx.OpCompositeExtract(ctx.U32[1], value, index)};
            WriteStorage32(ctx, binding, offset, element, index);
        }
    }
}

} // namespace Shader::Backend::SPIRV
