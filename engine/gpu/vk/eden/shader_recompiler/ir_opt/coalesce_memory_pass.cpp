// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <span>
#include <unordered_map>
#include <unordered_set>
#include <utility>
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
#include "shader_recompiler/shader_info.h"

namespace Shader::Optimization {
namespace {

struct SsboOffsetKey {
    u32 binding{};
    u8 num_terms{};
    std::array<const IR::Inst*, 8> terms{};

    bool operator==(const SsboOffsetKey& other) const noexcept = default;
};

struct DecomposedSsboOffset {
    SsboOffsetKey key{};
    u32 const_off{};
    u32 align{1U};
};

// Flatten an additive 32-bit byte offset without allowing wrap-around immediate leaves.
bool PeelPositiveIAdd32(const IR::Value& raw, boost::container::small_vector<const IR::Inst*, 8>& terms,
                        u64& imm_sum, int depth = 0) {
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        const u32 imm{v.U32()};
        if (imm >= 0x40000000U || imm_sum + imm >= 0x40000000ULL) {
            return false;
        }
        imm_sum += imm;
        return true;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    if (depth < 6 && inst->GetOpcode() == IR::Opcode::IAdd32) {
        return PeelPositiveIAdd32(inst->Arg(0), terms, imm_sum, depth + 1) &&
               PeelPositiveIAdd32(inst->Arg(1), terms, imm_sum, depth + 1);
    }
    if (terms.size() >= 8) {
        return false;
    }
    terms.push_back(inst);
    return true;
}

bool DecomposeSsboOffset(u32 binding, const IR::Value& offset, const Info& info,
                         const std::array<u32, Info::MAX_SSBOS>& binding_cbuf_align,
                         DecomposedSsboOffset& out) {
    if (binding >= Info::MAX_SSBOS) {
        return false;
    }
    boost::container::small_vector<const IR::Inst*, 8> terms;
    u64 imm_sum{0ULL};
    if (!PeelPositiveIAdd32(offset, terms, imm_sum)) {
        return false;
    }
    std::sort(terms.begin(), terms.end());
    out = {};
    out.key.binding = binding;
    out.key.num_terms = static_cast<u8>(terms.size());
    for (size_t i = 0; i < terms.size(); ++i) {
        out.key.terms[i] = terms[i];
    }
    out.const_off = static_cast<u32>(imm_sum);

    // Compute alignment of base_terms + const_off using conservative unsigned bounds.
    // Note: if base_terms sum >= 2^31 it could theoretically wrap past 0xFFFFFFFF only at
    // high indices; require cbuf_align >= 4 on non-narrow SSBOs and bounded terms if >4B.
    u32 a{ImmediateAlignPow2(out.const_off)};
    bool dummy_cbuf{false};
    for (const IR::Inst* const term : terms) {
        a = (std::min)(a, ExprAlignPow2(IR::Value{const_cast<IR::Inst*>(term)}, info, binding,
                                        binding_cbuf_align[binding], false, dummy_cbuf));
    }
    out.align = a;
    return true;
}

struct GlobalAddrKey {
    const IR::Inst* base{};
    bool operator==(const GlobalAddrKey& other) const noexcept = default;
};

struct DecomposedGlobalAddr {
    GlobalAddrKey key{};
    s64 const_off{};
};

bool DecomposeGlobalAddr(const IR::Value& addr, DecomposedGlobalAddr& out) {
    const IR::Value r{addr.Resolve()};
    if (r.IsImmediate()) {
        return false;
    }
    const IR::Inst* inst{r.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    s64 total_off{0};
    for (int depth = 0; depth < 4 && inst && inst->GetOpcode() == IR::Opcode::IAdd64; ++depth) {
        const IR::Value a{inst->Arg(0).Resolve()};
        const IR::Value b{inst->Arg(1).Resolve()};
        if (b.IsImmediate() && !a.IsImmediate()) {
            const s64 imm{static_cast<s64>(b.U64())};
            if (imm < -65536 || imm > 65536) {
                return false;
            }
            total_off += imm;
            inst = a.TryInstRecursive();
            continue;
        }
        if (a.IsImmediate() && !b.IsImmediate()) {
            const s64 imm{static_cast<s64>(a.U64())};
            if (imm < -65536 || imm > 65536) {
                return false;
            }
            total_off += imm;
            inst = b.TryInstRecursive();
            continue;
        }
        break;
    }
    if (!inst) {
        return false;
    }
    // Keep offsets non-negative / within small range so base + offset cannot cross negative 0.
    if (total_off < 0 || total_off > 65536) {
        return false;
    }
    out = {{inst}, total_off};
    return true;
}

enum class MemKind : u8 {
    Storage,
    Global,
};

struct MemAccess {
    MemKind kind{MemKind::Storage};
    bool is_write{false};
    u32 binding{0U};
    u32 seq{0U};
    u32 size_bytes{0U};
    u32 align{4U};
    s64 off{0};
    IR::Inst* inst{};
    IR::Value addr_or_offset{};
    IR::Value store_val{};
};

bool IsBarrierOrControlHazard(const IR::Inst& inst) noexcept {
    switch (inst.GetOpcode()) {
    case IR::Opcode::Barrier:
    case IR::Opcode::WorkgroupMemoryBarrier:
    case IR::Opcode::SubgroupBarrier:
    case IR::Opcode::DeviceMemoryBarrier:
    case IR::Opcode::DemoteToHelperInvocation:
    case IR::Opcode::EmitVertex:
    case IR::Opcode::EndPrimitive:
    case IR::Opcode::Join:
        return true;
    default:
        return false;
    }
}

bool IsAtomicOrImageOrIsbeHazard(const IR::Inst& inst) noexcept {
    switch (inst.GetOpcode()) {
    case IR::Opcode::IsbeRead:
    case IR::Opcode::IsbeReadOutput:
    case IR::Opcode::IsbeWriteAttribute:
    case IR::Opcode::IsbeWriteMapU8:
    case IR::Opcode::IsbeWriteMapU32:
    case IR::Opcode::ImageRead:
    case IR::Opcode::ImageWrite:
        return true;
    default:
        break;
    }
    const auto op{inst.GetOpcode()};
    return (op >= IR::Opcode::SharedAtomicIAdd32 && op <= IR::Opcode::StorageAtomicMaxF32x2) ||
           (op >= IR::Opcode::BindlessImageAtomicIAdd32 && op <= IR::Opcode::ImageAtomicExchange32);
}

bool IsAnyStorageRead(IR::Opcode op) noexcept {
    return op >= IR::Opcode::LoadStorageU8 && op <= IR::Opcode::LoadStorage128;
}

bool IsAnyStorageWrite(IR::Opcode op) noexcept {
    return op >= IR::Opcode::WriteStorageU8 && op <= IR::Opcode::WriteStorage128;
}

bool IsAnyGlobalRead(IR::Opcode op) noexcept {
    return op >= IR::Opcode::LoadGlobalU8 && op <= IR::Opcode::LoadGlobal128;
}

bool IsAnyGlobalWrite(IR::Opcode op) noexcept {
    return op >= IR::Opcode::WriteGlobalU8 && op <= IR::Opcode::WriteGlobal128;
}

u32 CoalescedGlobalExplicitAlign(std::span<const MemAccess> group) noexcept {
    u32 align{8U};
    for (const auto& entry : group) {
        if (entry.size_bytes == 4U) {
            return 4U;
        }
        const u32 existing{entry.inst->Flags<u32>()};
        if (existing != 0U && existing < align) {
            align = existing;
        }
    }
    return align;
}

bool OverlapsExisting(const std::vector<MemAccess>& pending, s64 off, u32 size_bytes) noexcept {
    const s64 end{off + static_cast<s64>(size_bytes)};
    for (const auto& item : pending) {
        const s64 item_end{item.off + static_cast<s64>(item.size_bytes)};
        if (off < item_end && item.off < end) {
            return true;
        }
    }
    return false;
}

bool ValueDependsOnRecentInst(const IR::Value& raw, const std::unordered_set<const IR::Inst*>& recent,
                              int depth = 0) {
    if (depth > 8) {
        return true;
    }
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        return false;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return true;
    }
    if (recent.contains(inst)) {
        return true;
    }
    if (inst->GetOpcode() == IR::Opcode::Phi) {
        return false;
    }
    for (size_t i = 0; i < inst->NumArgs(); ++i) {
        if (ValueDependsOnRecentInst(inst->Arg(i), recent, depth + 1)) {
            return true;
        }
    }
    return false;
}

bool CanPlaceMergedLoadAt(const MemAccess& earliest, const MemAccess& min_entry,
                          const IR::Block& block) {
    if (min_entry.inst == earliest.inst) {
        return true;
    }
    std::unordered_set<const IR::Inst*> between;
    bool recording{false};
    for (const IR::Inst& inst : block.Instructions()) {
        if (&inst == earliest.inst) {
            recording = true;
        }
        if (recording) {
            between.insert(&inst);
        }
        if (&inst == min_entry.inst) {
            break;
        }
    }
    return !ValueDependsOnRecentInst(min_entry.addr_or_offset, between);
}

bool FlushWritesGroup(IR::Block& block, std::vector<MemAccess>& pending) {
    if (pending.size() < 2) {
        pending.clear();
        return false;
    }
    std::sort(pending.begin(), pending.end(),
              [](const MemAccess& a, const MemAccess& b) { return a.off < b.off; });
    bool mutated{false};
    size_t idx{0};
    while (idx < pending.size()) {
        // Determine contiguous spans of exact total size 16 or 8 bytes.
        const auto find_end = [&](u32 target_bytes) -> size_t {
            s64 cur_end{pending[idx].off};
            for (size_t j = idx; j < pending.size(); ++j) {
                if (pending[j].off != cur_end) {
                    return 0;
                }
                cur_end += static_cast<s64>(pending[j].size_bytes);
                if (cur_end - pending[idx].off == static_cast<s64>(target_bytes)) {
                    return j + 1;
                }
                if (cur_end - pending[idx].off > static_cast<s64>(target_bytes)) {
                    return 0;
                }
            }
            return 0;
        };

        size_t end_idx{0};
        u32 target_bytes{0};
        if (const size_t e16 = find_end(16U);
            e16 > idx + 1 && (pending[idx].kind == MemKind::Global || pending[idx].align >= 16U)) {
            end_idx = e16;
            target_bytes = 16U;
        } else if (const size_t e8 = find_end(8U);
                   e8 > idx + 1 &&
                   (pending[idx].kind == MemKind::Global || pending[idx].align >= 8U)) {
            end_idx = e8;
            target_bytes = 8U;
        }
        if (end_idx == 0) {
            ++idx;
            continue;
        }

        const std::span<const MemAccess> group{pending.data() + idx, end_idx - idx};
        IR::Inst* latest_inst{group.front().inst};
        u32 max_seq{group.front().seq};
        for (const auto& entry : group) {
            if (entry.seq > max_seq) {
                max_seq = entry.seq;
                latest_inst = entry.inst;
            }
        }
        const auto insert_it{IR::Block::InstructionList::s_iterator_to(*latest_inst)};
        IR::IREmitter ir{block, insert_it};

        std::array<IR::Value, 4> scalars{};
        size_t scalar_idx{0};
        for (const auto& entry : group) {
            if (entry.size_bytes == 4U) {
                scalars[scalar_idx++] = entry.store_val;
            } else {
                scalars[scalar_idx++] = ir.CompositeExtract(entry.store_val, 0U);
                scalars[scalar_idx++] = ir.CompositeExtract(entry.store_val, 1U);
            }
        }
        const IR::Value vec{target_bytes == 16U
                                ? ir.CompositeConstruct(scalars[0], scalars[1], scalars[2],
                                                        scalars[3])
                                : ir.CompositeConstruct(scalars[0], scalars[1])};
        if (group.front().kind == MemKind::Storage) {
            const IR::Opcode op{target_bytes == 16U ? IR::Opcode::WriteStorage128
                                                    : IR::Opcode::WriteStorage64};
            block.PrependNewInst(insert_it, op,
                                 {IR::Value{group.front().binding}, group.front().addr_or_offset,
                                  vec});
        } else {
            const IR::Opcode op{target_bytes == 16U ? IR::Opcode::WriteGlobal128
                                                    : IR::Opcode::WriteGlobal64};
            const u32 explicit_align{CoalescedGlobalExplicitAlign(group)};
            block.PrependNewInst(insert_it, op, {group.front().addr_or_offset, vec},
                                 explicit_align);
        }
        for (const auto& entry : group) {
            entry.inst->Invalidate();
            block.Instructions().erase(IR::Block::InstructionList::s_iterator_to(*entry.inst));
        }
        mutated = true;
        idx = end_idx;
    }
    pending.clear();
    return mutated;
}

bool FlushLoadsGroup(IR::Block& block, std::vector<MemAccess>& pending) {
    if (pending.size() < 2) {
        pending.clear();
        return false;
    }
    std::sort(pending.begin(), pending.end(),
              [](const MemAccess& a, const MemAccess& b) { return a.off < b.off; });
    bool mutated{false};
    size_t idx{0};
    while (idx < pending.size()) {
        const auto find_end = [&](u32 target_bytes) -> size_t {
            s64 cur_end{pending[idx].off};
            for (size_t j = idx; j < pending.size(); ++j) {
                if (pending[j].off != cur_end) {
                    return 0;
                }
                cur_end += static_cast<s64>(pending[j].size_bytes);
                if (cur_end - pending[idx].off == static_cast<s64>(target_bytes)) {
                    return j + 1;
                }
                if (cur_end - pending[idx].off > static_cast<s64>(target_bytes)) {
                    return 0;
                }
            }
            return 0;
        };

        size_t end_idx{0};
        u32 target_bytes{0};
        if (const size_t e16 = find_end(16U);
            e16 > idx + 1 && (pending[idx].kind == MemKind::Global || pending[idx].align >= 16U)) {
            end_idx = e16;
            target_bytes = 16U;
        } else if (const size_t e8 = find_end(8U);
                   e8 > idx + 1 &&
                   (pending[idx].kind == MemKind::Global || pending[idx].align >= 8U)) {
            end_idx = e8;
            target_bytes = 8U;
        }
        if (end_idx == 0) {
            ++idx;
            continue;
        }

        const std::span<const MemAccess> group{pending.data() + idx, end_idx - idx};
        const MemAccess* earliest{&group.front()};
        for (const auto& entry : group) {
            if (entry.seq < earliest->seq) {
                earliest = &entry;
            }
        }
        if (!CanPlaceMergedLoadAt(*earliest, group.front(), block)) {
            ++idx;
            continue;
        }
        const auto insert_it{IR::Block::InstructionList::s_iterator_to(*earliest->inst)};
        IR::IREmitter ir{block, insert_it};

        IR::Inst* vec_inst{};
        if (group.front().kind == MemKind::Storage) {
            const IR::Opcode op{target_bytes == 16U ? IR::Opcode::LoadStorage128
                                                    : IR::Opcode::LoadStorage64};
            vec_inst = &*block.PrependNewInst(
                insert_it, op, {IR::Value{group.front().binding}, group.front().addr_or_offset});
        } else {
            const IR::Opcode op{target_bytes == 16U ? IR::Opcode::LoadGlobal128
                                                    : IR::Opcode::LoadGlobal64};
            const u32 explicit_align{CoalescedGlobalExplicitAlign(group)};
            vec_inst = &*block.PrependNewInst(insert_it, op, {group.front().addr_or_offset},
                                              explicit_align);
        }
        const IR::Value vec_val{vec_inst};
        u32 lane{0};
        for (const auto& entry : group) {
            if (entry.size_bytes == 4U) {
                const IR::Value extracted{ir.CompositeExtract(vec_val, lane)};
                entry.inst->ReplaceUsesWith(extracted);
                ++lane;
            } else {
                const IR::Value e0{ir.CompositeExtract(vec_val, lane)};
                const IR::Value e1{ir.CompositeExtract(vec_val, lane + 1U)};
                entry.inst->ReplaceUsesWith(ir.CompositeConstruct(e0, e1));
                lane += 2U;
            }
        }
        mutated = true;
        idx = end_idx;
    }
    pending.clear();
    return mutated;
}

bool CoalesceWritesInBlock(IR::Block& block, const Info& info,
                           const std::array<u32, Info::MAX_SSBOS>& binding_cbuf_align) {
    bool mutated{false};
    std::vector<MemAccess> pending;
    MemKind active_kind{MemKind::Storage};
    SsboOffsetKey active_ssbo_key{};
    GlobalAddrKey active_global_key{};
    u32 seq{0};

    const auto matches_active = [&](const MemAccess& cand, const SsboOffsetKey& sk,
                                    const GlobalAddrKey& gk) -> bool {
        if (pending.empty()) {
            return true;
        }
        if (cand.kind != active_kind) {
            return false;
        }
        if (cand.kind == MemKind::Storage) {
            return sk == active_ssbo_key;
        }
        return gk == active_global_key;
    };

    for (auto it = block.begin(); it != block.end();) {
        IR::Inst& inst{*it};
        ++it;
        const u32 cur_seq{seq++};
        const IR::Opcode op{inst.GetOpcode()};

        if (IsBarrierOrControlHazard(inst) || IsAtomicOrImageOrIsbeHazard(inst) ||
            IsAnyStorageRead(op) || IsAnyGlobalRead(op) || op == IR::Opcode::LoadLocal ||
            op == IR::Opcode::WriteLocal) {
            mutated |= FlushWritesGroup(block, pending);
            continue;
        }
        if (IsAnyStorageWrite(op)) {
            if (op != IR::Opcode::WriteStorage32 && op != IR::Opcode::WriteStorage64) {
                mutated |= FlushWritesGroup(block, pending);
                continue;
            }
            const IR::Value b_val{inst.Arg(0).Resolve()};
            DecomposedSsboOffset decomp{};
            if (!b_val.IsImmediate() ||
                !DecomposeSsboOffset(b_val.U32(), inst.Arg(1), info, binding_cbuf_align, decomp)) {
                mutated |= FlushWritesGroup(block, pending);
                continue;
            }
            const u32 size_bytes{op == IR::Opcode::WriteStorage32 ? 4U : 8U};
            const MemAccess cand{
                .kind = MemKind::Storage,
                .is_write = true,
                .binding = b_val.U32(),
                .seq = cur_seq,
                .size_bytes = size_bytes,
                .align = decomp.align,
                .off = static_cast<s64>(decomp.const_off),
                .inst = &inst,
                .addr_or_offset = inst.Arg(1),
                .store_val = inst.Arg(2),
            };
            if (!matches_active(cand, decomp.key, {}) ||
                OverlapsExisting(pending, cand.off, cand.size_bytes) ||
                (!pending.empty() &&
                 std::abs(cand.off - pending.front().off) > 64) ||
                pending.size() >= 8) {
                mutated |= FlushWritesGroup(block, pending);
                active_kind = MemKind::Storage;
                active_ssbo_key = decomp.key;
            } else if (pending.empty()) {
                active_kind = MemKind::Storage;
                active_ssbo_key = decomp.key;
            }
            pending.push_back(cand);
            continue;
        }
        if (IsAnyGlobalWrite(op)) {
            if (op != IR::Opcode::WriteGlobal32 && op != IR::Opcode::WriteGlobal64) {
                mutated |= FlushWritesGroup(block, pending);
                continue;
            }
            DecomposedGlobalAddr decomp{};
            if (!DecomposeGlobalAddr(inst.Arg(0), decomp)) {
                mutated |= FlushWritesGroup(block, pending);
                continue;
            }
            const u32 size_bytes{op == IR::Opcode::WriteGlobal32 ? 4U : 8U};
            const MemAccess cand{
                .kind = MemKind::Global,
                .is_write = true,
                .binding = 0U,
                .seq = cur_seq,
                .size_bytes = size_bytes,
                .align = 4U,
                .off = decomp.const_off,
                .inst = &inst,
                .addr_or_offset = inst.Arg(0),
                .store_val = inst.Arg(1),
            };
            if (!matches_active(cand, {}, decomp.key) ||
                OverlapsExisting(pending, cand.off, cand.size_bytes) ||
                (!pending.empty() &&
                 std::abs(cand.off - pending.front().off) > 64) ||
                pending.size() >= 8) {
                mutated |= FlushWritesGroup(block, pending);
                active_kind = MemKind::Global;
                active_global_key = decomp.key;
            } else if (pending.empty()) {
                active_kind = MemKind::Global;
                active_global_key = decomp.key;
            }
            pending.push_back(cand);
            continue;
        }
    }
    mutated |= FlushWritesGroup(block, pending);
    return mutated;
}

bool CoalesceLoadsInBlock(IR::Block& block, const Info& info,
                          const std::array<u32, Info::MAX_SSBOS>& binding_cbuf_align) {
    bool mutated{false};
    std::vector<MemAccess> pending;
    MemKind active_kind{MemKind::Storage};
    SsboOffsetKey active_ssbo_key{};
    GlobalAddrKey active_global_key{};
    u32 seq{0};

    const auto matches_active = [&](const MemAccess& cand, const SsboOffsetKey& sk,
                                    const GlobalAddrKey& gk) -> bool {
        if (pending.empty()) {
            return true;
        }
        if (cand.kind != active_kind) {
            return false;
        }
        if (cand.kind == MemKind::Storage) {
            return sk == active_ssbo_key;
        }
        return gk == active_global_key;
    };

    for (auto it = block.begin(); it != block.end();) {
        IR::Inst& inst{*it};
        ++it;
        const u32 cur_seq{seq++};
        const IR::Opcode op{inst.GetOpcode()};

        if (IsBarrierOrControlHazard(inst) || IsAtomicOrImageOrIsbeHazard(inst) ||
            IsAnyGlobalWrite(op) || op == IR::Opcode::WriteLocal) {
            mutated |= FlushLoadsGroup(block, pending);
            continue;
        }
        if (IsAnyStorageWrite(op)) {
            mutated |= FlushLoadsGroup(block, pending);
            continue;
        }
        if (IsAnyStorageRead(op)) {
            if (op != IR::Opcode::LoadStorage32 && op != IR::Opcode::LoadStorage64) {
                mutated |= FlushLoadsGroup(block, pending);
                continue;
            }
            const IR::Value b_val{inst.Arg(0).Resolve()};
            DecomposedSsboOffset decomp{};
            if (!b_val.IsImmediate() ||
                !DecomposeSsboOffset(b_val.U32(), inst.Arg(1), info, binding_cbuf_align, decomp)) {
                mutated |= FlushLoadsGroup(block, pending);
                continue;
            }
            const u32 size_bytes{op == IR::Opcode::LoadStorage32 ? 4U : 8U};
            const MemAccess cand{
                .kind = MemKind::Storage,
                .is_write = false,
                .binding = b_val.U32(),
                .seq = cur_seq,
                .size_bytes = size_bytes,
                .align = decomp.align,
                .off = static_cast<s64>(decomp.const_off),
                .inst = &inst,
                .addr_or_offset = inst.Arg(1),
                .store_val = {},
            };
            if (!matches_active(cand, decomp.key, {}) ||
                OverlapsExisting(pending, cand.off, cand.size_bytes) ||
                (!pending.empty() &&
                 std::abs(cand.off - pending.front().off) > 64) ||
                pending.size() >= 8) {
                mutated |= FlushLoadsGroup(block, pending);
                active_kind = MemKind::Storage;
                active_ssbo_key = decomp.key;
            } else if (pending.empty()) {
                active_kind = MemKind::Storage;
                active_ssbo_key = decomp.key;
            }
            pending.push_back(cand);
            continue;
        }
        if (IsAnyGlobalRead(op)) {
            if (op != IR::Opcode::LoadGlobal32 && op != IR::Opcode::LoadGlobal64) {
                mutated |= FlushLoadsGroup(block, pending);
                continue;
            }
            DecomposedGlobalAddr decomp{};
            if (!DecomposeGlobalAddr(inst.Arg(0), decomp)) {
                mutated |= FlushLoadsGroup(block, pending);
                continue;
            }
            const u32 size_bytes{op == IR::Opcode::LoadGlobal32 ? 4U : 8U};
            const MemAccess cand{
                .kind = MemKind::Global,
                .is_write = false,
                .binding = 0U,
                .seq = cur_seq,
                .size_bytes = size_bytes,
                .align = 4U,
                .off = decomp.const_off,
                .inst = &inst,
                .addr_or_offset = inst.Arg(0),
                .store_val = {},
            };
            if (!matches_active(cand, {}, decomp.key) ||
                OverlapsExisting(pending, cand.off, cand.size_bytes) ||
                (!pending.empty() &&
                 std::abs(cand.off - pending.front().off) > 64) ||
                pending.size() >= 8) {
                mutated |= FlushLoadsGroup(block, pending);
                active_kind = MemKind::Global;
                active_global_key = decomp.key;
            } else if (pending.empty()) {
                active_kind = MemKind::Global;
                active_global_key = decomp.key;
            }
            pending.push_back(cand);
            continue;
        }
    }
    mutated |= FlushLoadsGroup(block, pending);
    return mutated;
}

} // Anonymous namespace

bool CoalesceMemoryPass(IR::Program& program) {
    if (!Shader::W73CoalesceMemEnabled()) {
        return false;
    }
    const auto binding_cbuf_align{ComputeSsboCbufAlignments(program)};
    bool mutated{false};
    for (IR::Block* const block : program.post_order_blocks) {
        mutated |= CoalesceWritesInBlock(*block, program.info, binding_cbuf_align);
        mutated |= CoalesceLoadsInBlock(*block, program.info, binding_cbuf_align);
    }
    return mutated;
}

bool CoalesceScalarCbufVec4Pass(IR::Program& program) {
    if (program.stage != Stage::VertexA && program.stage != Stage::VertexB) {
        return false;
    }
    const bool w91_vec2{Shader::W91VsUboWakeEnabled()};
    struct Entry {
        IR::Inst* inst{};
        u32 lane{};
        bool is_f32{};
        bool is_u32x2{};
    };
    struct Group {
        u32 cbuf_idx{};
        u32 base_off{};
        u8 lane_mask{};
        std::vector<Entry> entries;
    };
    bool mutated{false};
    for (IR::Block* const block : program.post_order_blocks) {
        std::vector<Group> groups;
        std::unordered_map<u64, size_t> group_map;
        for (IR::Inst& inst : block->Instructions()) {
            if (!inst.HasUses() || inst.HasAssociatedPseudoOperation()) {
                continue;
            }
            const IR::Opcode op{inst.GetOpcode()};
            const bool is_vec2{w91_vec2 && op == IR::Opcode::GetCbufU32x2};
            if (op != IR::Opcode::GetCbufU32 && op != IR::Opcode::GetCbufF32 && !is_vec2) {
                continue;
            }
            const IR::Value b{inst.Arg(0).Resolve()};
            const IR::Value off{inst.Arg(1).Resolve()};
            if (!b.IsImmediate() || !off.IsImmediate()) {
                continue;
            }
            const u32 cbuf_idx{b.U32()};
            const u32 byte_off{off.U32()};
            if (cbuf_idx >= Info::MAX_CBUFS || (byte_off & 3u) != 0u || byte_off >= 0x10000u) {
                continue;
            }
            if (is_vec2 && (byte_off & 7u) != 0u) {
                continue;
            }
            const u32 base_off{byte_off & ~15u};
            const u32 lane{(byte_off >> 2u) & 3u};
            const u64 key{(static_cast<u64>(cbuf_idx) << 32u) | base_off};
            auto [it, inserted] = group_map.emplace(key, groups.size());
            if (inserted) {
                groups.push_back(Group{cbuf_idx, base_off, 0u, {}});
            }
            Group& g{groups[it->second]};
            g.lane_mask |= is_vec2 ? static_cast<u8>(3u << lane) : static_cast<u8>(1u << lane);
            g.entries.push_back(Entry{&inst, lane, op == IR::Opcode::GetCbufF32, is_vec2});
        }
        for (const Group& g : groups) {
            const u32 nlanes{static_cast<u32>(std::popcount(g.lane_mask))};
            if (nlanes < 3u) {
                continue;
            }
            IR::Inst* const first_inst{g.entries.front().inst};
            const auto insert_it{IR::Block::InstructionList::s_iterator_to(*first_inst)};
            const auto vec_it{block->PrependNewInst(
                insert_it, IR::Opcode::GetCbufU32x4,
                {IR::Value{g.cbuf_idx}, IR::Value{g.base_off}})};
            const IR::Value vec_val{&*vec_it};
            std::array<IR::Value, 4> lane_u32{};
            std::array<IR::Value, 4> lane_f32{};
            std::array<IR::Value, 2> pair_u32x2{};
            auto ensure_u32 = [&](u32 ln) -> IR::Value {
                if (lane_u32[ln].IsEmpty()) {
                    const auto ex_it{block->PrependNewInst(
                        insert_it, IR::Opcode::CompositeExtractU32x4,
                        {vec_val, IR::Value{ln}})};
                    lane_u32[ln] = IR::Value{&*ex_it};
                }
                return lane_u32[ln];
            };
            for (const Entry& e : g.entries) {
                if (e.is_u32x2) {
                    const u32 p_idx{e.lane >> 1u};
                    if (pair_u32x2[p_idx].IsEmpty()) {
                        const IR::Value lo{ensure_u32(e.lane)};
                        const IR::Value hi{ensure_u32(e.lane + 1u)};
                        const auto cc_it{block->PrependNewInst(
                            insert_it, IR::Opcode::CompositeConstructU32x2, {lo, hi})};
                        pair_u32x2[p_idx] = IR::Value{&*cc_it};
                    }
                    e.inst->ReplaceUsesWith(pair_u32x2[p_idx]);
                } else if (e.is_f32) {
                    const IR::Value u{ensure_u32(e.lane)};
                    if (lane_f32[e.lane].IsEmpty()) {
                        const auto bc_it{block->PrependNewInst(
                            insert_it, IR::Opcode::BitCastF32U32, {u})};
                        lane_f32[e.lane] = IR::Value{&*bc_it};
                    }
                    e.inst->ReplaceUsesWith(lane_f32[e.lane]);
                } else {
                    e.inst->ReplaceUsesWith(ensure_u32(e.lane));
                }
            }
            Shader::GetW89ShaderStats().vs_ubo_vec4.fetch_add(1, std::memory_order_relaxed);
            mutated = true;
        }
    }
    return mutated;
}

} // namespace Shader::Optimization
