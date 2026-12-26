// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <bit>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "common/common_types.h"
#include "shader_recompiler/frontend/ir/abstract_syntax_list.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/type.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"

namespace Shader::Optimization {
namespace {

constexpr u32 kMinPeakScalarsForRemat = 64;
constexpr size_t kMaxRemoteBlocks = 4;
constexpr u32 kMinSameBbStallDistance = 24;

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

[[nodiscard]] bool IsHighLatencyStallOpcode(IR::Opcode op) noexcept {
    switch (op) {
    case IR::Opcode::Barrier:
    case IR::Opcode::WorkgroupMemoryBarrier:
    case IR::Opcode::SubgroupBarrier:
    case IR::Opcode::DeviceMemoryBarrier:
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
        return op >= IR::Opcode::BindlessImageSampleImplicitLod &&
               op <= IR::Opcode::ImageRead;
    }
}

struct RematCandidate {
    bool eligible{};
    const IR::Inst* base_inst{}; // nullptr for Case A (zero-VGPR-input GetCbuf)
};

[[nodiscard]] RematCandidate ClassifyRematCandidate(const IR::Inst& inst) noexcept {
    if (inst.HasAssociatedPseudoOperation() || inst.IsPseudoInstruction()) {
        return {};
    }
    const IR::Opcode op{inst.GetOpcode()};
    // Case A: Zero-VGPR-input constant-offset GetCbufU32 / GetCbufF32
    if (op == IR::Opcode::GetCbufU32 || op == IR::Opcode::GetCbufF32) {
        if (inst.NumArgs() == 2 && inst.Arg(0).IsImmediate() && inst.Arg(1).IsImmediate()) {
            return {true, nullptr};
        }
        return {};
    }
    // Case B: 1-VGPR-input immediate integer ALU
    switch (op) {
    case IR::Opcode::IAdd32:
    case IR::Opcode::BitwiseAnd32: {
        if (inst.NumArgs() != 2) return {};
        const IR::Value a0{inst.Arg(0).Resolve()};
        const IR::Value a1{inst.Arg(1).Resolve()};
        if (a0.IsImmediate() == a1.IsImmediate()) return {};
        const IR::Inst* const base{a0.IsImmediate() ? a1.Inst() : a0.Inst()};
        return {base != nullptr, base};
    }
    case IR::Opcode::ShiftLeftLogical32:
    case IR::Opcode::ShiftRightLogical32: {
        if (inst.NumArgs() != 2) return {};
        const IR::Value a0{inst.Arg(0).Resolve()};
        const IR::Value a1{inst.Arg(1).Resolve()};
        if (a0.IsImmediate() || !a1.IsImmediate()) return {};
        return {a0.Inst() != nullptr, a0.Inst()};
    }
    case IR::Opcode::BitFieldUExtract: {
        if (inst.NumArgs() != 3) return {};
        const IR::Value a0{inst.Arg(0).Resolve()};
        const IR::Value a1{inst.Arg(1).Resolve()};
        const IR::Value a2{inst.Arg(2).Resolve()};
        if (a0.IsImmediate() || !a1.IsImmediate() || !a2.IsImmediate()) return {};
        return {a0.Inst() != nullptr, a0.Inst()};
    }
    default:
        return {};
    }
}

struct BitSet {
    std::vector<u64> words;
    explicit BitSet(size_t n_bits = 0) : words((n_bits + 63U) / 64U, 0ULL) {}
    void Set(u32 bit) noexcept {
        words[bit >> 6] |= (1ULL << (bit & 63U));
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
    [[nodiscard]] u32 ScalarSum(const std::vector<u32>& widths) const noexcept {
        u32 sum{0};
        for (size_t wi = 0; wi < words.size(); ++wi) {
            u64 w{words[wi]};
            while (w != 0ULL) {
                const u32 bit{static_cast<u32>((wi << 6) + static_cast<size_t>(std::countr_zero(w)))};
                w &= (w - 1ULL);
                if (bit < widths.size()) {
                    sum += widths[bit];
                }
            }
        }
        return sum;
    }
};

} // namespace

void RematerializeCrossBlockCheapAluPass(IR::Program& program) {
    const size_t n_blocks{program.blocks.size()};
    if (n_blocks == 0) {
        return;
    }

    std::unordered_map<const IR::Block*, u32> blk_idx;
    blk_idx.reserve(n_blocks * 2);
    for (size_t b = 0; b < n_blocks; ++b) {
        blk_idx.emplace(program.blocks[b], static_cast<u32>(b));
    }

    // 1. Compute loop_depth[bb] and collect syntax_list condition insts.
    std::vector<u32> loop_depth(n_blocks, 0);
    std::unordered_set<const IR::Inst*> pinned_insts;
    std::vector<std::vector<const IR::Inst*>> blk_cond_seeds(n_blocks);
    {
        u32 depth{0};
        const IR::Block* last_blk{nullptr};
        for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
            switch (node.type) {
            case IR::AbstractSyntaxNode::Type::Loop:
                ++depth;
                break;
            case IR::AbstractSyntaxNode::Type::Repeat:
                if (last_blk && !node.data.repeat.cond.IsEmpty()) {
                    if (const IR::Inst* const ci = node.data.repeat.cond.Resolve().TryInstRecursive()) {
                        pinned_insts.insert(ci);
                        if (const auto bit = blk_idx.find(last_blk); bit != blk_idx.end()) {
                            blk_cond_seeds[bit->second].push_back(ci);
                        }
                    }
                }
                if (depth > 0) {
                    --depth;
                }
                break;
            case IR::AbstractSyntaxNode::Type::Block:
                last_blk = node.data.block;
                if (const auto bit = blk_idx.find(last_blk); bit != blk_idx.end()) {
                    loop_depth[bit->second] = depth;
                }
                break;
            case IR::AbstractSyntaxNode::Type::If:
                if (last_blk && !node.data.if_node.cond.IsEmpty()) {
                    if (const IR::Inst* const ci = node.data.if_node.cond.Resolve().TryInstRecursive()) {
                        pinned_insts.insert(ci);
                        if (const auto bit = blk_idx.find(last_blk); bit != blk_idx.end()) {
                            blk_cond_seeds[bit->second].push_back(ci);
                        }
                    }
                }
                break;
            case IR::AbstractSyntaxNode::Type::Break:
                if (last_blk && !node.data.break_node.cond.IsEmpty()) {
                    if (const IR::Inst* const ci = node.data.break_node.cond.Resolve().TryInstRecursive()) {
                        pinned_insts.insert(ci);
                        if (const auto bit = blk_idx.find(last_blk); bit != blk_idx.end()) {
                            blk_cond_seeds[bit->second].push_back(ci);
                        }
                    }
                }
                break;
            default:
                break;
            }
        }
    }

    // 2. Assign dense value IDs & compute backward CFG liveness.
    std::unordered_map<const IR::Inst*, u32> val_id;
    std::vector<u32> val_width;
    for (size_t b = 0; b < n_blocks; ++b) {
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

    std::vector<BitSet> blk_defs(n_blocks, BitSet(n_vals));
    std::vector<BitSet> blk_uses(n_blocks, BitSet(n_vals));
    std::vector<BitSet> blk_live_out_seed(n_blocks, BitSet(n_vals));
    for (size_t b = 0; b < n_blocks; ++b) {
        for (const IR::Inst* const ci : blk_cond_seeds[b]) {
            if (const auto vit = val_id.find(ci); vit != val_id.end()) {
                blk_live_out_seed[b].Set(vit->second);
            }
        }
        for (const IR::Inst& inst : program.blocks[b]->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::Phi) {
                const size_t nargs{inst.NumArgs()};
                for (size_t k = 0; k < nargs; ++k) {
                    const IR::Value r{inst.Arg(k).Resolve()};
                    if (r.IsImmediate()) continue;
                    pinned_insts.insert(r.Inst());
                    const auto vit{val_id.find(r.Inst())};
                    const auto pit{blk_idx.find(inst.PhiBlock(k))};
                    if (vit != val_id.end() && pit != blk_idx.end()) {
                        blk_live_out_seed[pit->second].Set(vit->second);
                    }
                }
            } else {
                const size_t nargs{inst.NumArgs()};
                for (size_t k = 0; k < nargs; ++k) {
                    const IR::Value r{inst.Arg(k).Resolve()};
                    if (r.IsImmediate()) continue;
                    const auto vit{val_id.find(r.Inst())};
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

    // Check peak live scalars across block boundaries (and entry/exit).
    u32 peak_scalars{0};
    for (size_t b = 0; b < n_blocks; ++b) {
        peak_scalars = std::max(peak_scalars, live_in[b].ScalarSum(val_width));
        peak_scalars = std::max(peak_scalars, live_out[b].ScalarSum(val_width));
    }
    if (peak_scalars <= kMinPeakScalarsForRemat) {
        // Also check max intra-block width for single-block high-pressure shaders.
        for (size_t b = 0; b < n_blocks; ++b) {
            u32 approx{live_in[b].ScalarSum(val_width)};
            for (const IR::Inst& inst : program.blocks[b]->Instructions()) {
                if (inst.UseCount() > 0) {
                    approx += ScalarWidth(inst);
                }
            }
            if (approx > kMinPeakScalarsForRemat) {
                peak_scalars = approx;
                break;
            }
        }
    }
    if (peak_scalars <= kMinPeakScalarsForRemat) {
        return;
    }

    // 3. Index all uses of eligible candidates across the program.
    struct UseSite {
        u32 blk{};
        u32 pos{};
        IR::Inst* user{};
        size_t arg_idx{};
    };
    struct CandInfo {
        IR::Inst* inst{};
        u32 def_blk{};
        u32 def_pos{};
        const IR::Inst* base_inst{};
        u32 base_vid{UINT32_MAX};
        std::vector<UseSite> uses;
    };

    std::unordered_map<const IR::Inst*, size_t> cand_idx;
    std::vector<CandInfo> cands;
    std::vector<std::vector<u32>> blk_stall_prefix(n_blocks);
    std::unordered_map<const IR::Inst*, u32> same_bb_last_use_pos;

    for (size_t b = 0; b < n_blocks; ++b) {
        u32 pos{0};
        u32 stalls{0};
        auto& insts{program.blocks[b]->Instructions()};
        blk_stall_prefix[b].reserve(insts.size() + 1);
        for (IR::Inst& inst : insts) {
            blk_stall_prefix[b].push_back(stalls);
            if (IsHighLatencyStallOpcode(inst.GetOpcode())) {
                ++stalls;
            }
            if (inst.UseCount() > 0 && !pinned_insts.contains(&inst)) {
                const RematCandidate rc{ClassifyRematCandidate(inst)};
                if (rc.eligible) {
                    u32 bvid{UINT32_MAX};
                    if (rc.base_inst) {
                        const auto vit{val_id.find(rc.base_inst)};
                        if (vit != val_id.end()) {
                            bvid = vit->second;
                        }
                    }
                    if (!rc.base_inst || bvid != UINT32_MAX) {
                        cand_idx.emplace(&inst, cands.size());
                        cands.push_back(CandInfo{
                            .inst = &inst,
                            .def_blk = static_cast<u32>(b),
                            .def_pos = pos,
                            .base_inst = rc.base_inst,
                            .base_vid = bvid,
                            .uses = {},
                        });
                    }
                }
            }
            ++pos;
        }
        blk_stall_prefix[b].push_back(stalls);
    }

    if (cands.empty()) {
        return;
    }

    // Collect uses and track last same-BB use position for every instruction (for base liveness).
    for (size_t b = 0; b < n_blocks; ++b) {
        u32 pos{0};
        for (IR::Inst& inst : program.blocks[b]->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                const size_t nargs{inst.NumArgs()};
                for (size_t k = 0; k < nargs; ++k) {
                    const IR::Value raw{inst.Arg(k)};
                    if (raw.IsImmediate()) {
                        continue;
                    }
                    const IR::Inst* const prod{raw.Inst()};
                    same_bb_last_use_pos[prod] = std::max(same_bb_last_use_pos[prod], pos);
                    if (const auto cit = cand_idx.find(prod); cit != cand_idx.end()) {
                        cands[cit->second].uses.push_back(UseSite{
                            .blk = static_cast<u32>(b),
                            .pos = pos,
                            .user = &inst,
                            .arg_idx = k,
                        });
                    }
                }
            }
            ++pos;
        }
    }

    u64 total_clones{0};

    for (const CandInfo& ci : cands) {
        if (ci.uses.empty()) {
            continue;
        }
        // Group remote-BB uses by block.
        std::unordered_map<u32, std::vector<UseSite>> remote_by_blk;
        std::vector<UseSite> local_uses;
        for (const UseSite& u : ci.uses) {
            if (u.blk != ci.def_blk) {
                remote_by_blk[u.blk].push_back(u);
            } else {
                local_uses.push_back(u);
            }
        }

        // Cross-BB rematerialization
        if (!remote_by_blk.empty() && remote_by_blk.size() <= kMaxRemoteBlocks) {
            bool all_ok{true};
            for (const auto& [ub, ulist] : remote_by_blk) {
                if (loop_depth[ub] > loop_depth[ci.def_blk]) {
                    all_ok = false;
                    break;
                }
                if (ci.base_inst && !live_in[ub].Test(ci.base_vid)) {
                    all_ok = false;
                    break;
                }
            }
            if (all_ok) {
                for (const auto& [ub, ulist] : remote_by_blk) {
                    const UseSite* earliest{&ulist[0]};
                    for (const UseSite& u : ulist) {
                        if (u.pos < earliest->pos) {
                            earliest = &u;
                        }
                    }
                    IR::Block* const use_blk{program.blocks[ub]};
                    const auto insert_it{IR::Block::InstructionList::s_iterator_to(*earliest->user)};
                    IR::Inst* const clone{&*use_blk->PrependNewInst(insert_it, *ci.inst)};
                    for (const UseSite& u : ulist) {
                        u.user->SetArg(u.arg_idx, IR::Value{clone});
                    }
                    ++total_clones;
                }
            }
        }

        // Same-BB cross-stall rematerialization (only if no un-rematerialized cross-BB uses)
        if (!local_uses.empty() && remote_by_blk.empty()) {
            std::sort(local_uses.begin(), local_uses.end(),
                      [](const UseSite& a, const UseSite& b) { return a.pos < b.pos; });
            // Find the first local use separated by >= 24 insts and >= 1 high-latency stall from def_pos
            const auto& sp{blk_stall_prefix[ci.def_blk]};
            size_t split_idx{local_uses.size()};
            for (size_t i = 0; i < local_uses.size(); ++i) {
                const u32 upos{local_uses[i].pos};
                if (upos >= ci.def_pos + kMinSameBbStallDistance &&
                    sp[upos] > sp[ci.def_pos + 1]) {
                    split_idx = i;
                    break;
                }
            }
            if (split_idx < local_uses.size()) {
                const u32 late_pos{local_uses[split_idx].pos};
                bool base_live_at_late{true};
                if (ci.base_inst) {
                    const bool base_out{live_out[ci.def_blk].Test(ci.base_vid)};
                    const auto lit{same_bb_last_use_pos.find(ci.base_inst)};
                    const bool base_used_late{lit != same_bb_last_use_pos.end() &&
                                              lit->second >= late_pos};
                    base_live_at_late = base_out || base_used_late;
                }
                if (base_live_at_late) {
                    IR::Block* const def_blk{program.blocks[ci.def_blk]};
                    const auto insert_it{
                        IR::Block::InstructionList::s_iterator_to(*local_uses[split_idx].user)};
                    IR::Inst* const clone{&*def_blk->PrependNewInst(insert_it, *ci.inst)};
                    for (size_t i = split_idx; i < local_uses.size(); ++i) {
                        local_uses[i].user->SetArg(local_uses[i].arg_idx, IR::Value{clone});
                    }
                    ++total_clones;
                }
            }
        }
    }

    if (total_clones > 0) {
        Shader::GetW82VgprStats().remat_clones.fetch_add(total_clones, std::memory_order_relaxed);
    }
}

} // namespace Shader::Optimization
