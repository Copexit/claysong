// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <iterator>
#include <unordered_set>
#include <utility>
#include <vector>

#include "shader_recompiler/frontend/ir/abstract_syntax_list.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/post_order.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"

namespace Shader::Optimization {
namespace {

bool SyntaxNodeUsesBlock(const IR::AbstractSyntaxNode& node,
                         const std::unordered_set<const IR::Block*>& blocks) noexcept {
    switch (node.type) {
    case IR::AbstractSyntaxNode::Type::Block:
        return blocks.contains(node.data.block);
    case IR::AbstractSyntaxNode::Type::If:
        return blocks.contains(node.data.if_node.body) || blocks.contains(node.data.if_node.merge);
    case IR::AbstractSyntaxNode::Type::EndIf:
        return blocks.contains(node.data.end_if.merge);
    case IR::AbstractSyntaxNode::Type::Loop:
        return blocks.contains(node.data.loop.body) ||
               blocks.contains(node.data.loop.continue_block) ||
               blocks.contains(node.data.loop.merge);
    case IR::AbstractSyntaxNode::Type::Repeat:
        return blocks.contains(node.data.repeat.loop_header) ||
               blocks.contains(node.data.repeat.merge);
    case IR::AbstractSyntaxNode::Type::Break:
        return blocks.contains(node.data.break_node.merge) ||
               blocks.contains(node.data.break_node.skip);
    case IR::AbstractSyntaxNode::Type::Return:
    case IR::AbstractSyntaxNode::Type::Unreachable:
        return false;
    }
    return false;
}

std::optional<IR::Value> SyntaxCond(const IR::AbstractSyntaxNode& node) noexcept {
    switch (node.type) {
    case IR::AbstractSyntaxNode::Type::If:
        return node.data.if_node.cond;
    case IR::AbstractSyntaxNode::Type::Repeat:
        return node.data.repeat.cond;
    case IR::AbstractSyntaxNode::Type::Break:
        return node.data.break_node.cond;
    default:
        return std::nullopt;
    }
}

IR::Value UnwrapCond(IR::Value v) {
    for (int depth = 0; depth < 16; ++depth) {
        v = v.Resolve();
        if (v.IsImmediate()) {
            return v;
        }
        const IR::Inst* const inst{v.TryInstRecursive()};
        if (!inst || inst->GetOpcode() != IR::Opcode::ConditionRef) {
            return v;
        }
        v = inst->Arg(0);
    }
    return v.Resolve();
}

void ResolveAllIdentities(IR::Program& program,
                          const std::vector<std::pair<IR::Block*, IR::Inst*>>& collapsed_phis) {
    if (collapsed_phis.empty()) {
        return;
    }
    for (IR::Block* const blk : program.blocks) {
        for (IR::Inst& inst : blk->Instructions()) {
            const size_t n{inst.NumArgs()};
            for (size_t k = 0; k < n; ++k) {
                const IR::Value arg{inst.Arg(k)};
                if (arg.IsIdentity()) {
                    inst.SetArg(k, arg.Resolve());
                }
            }
        }
    }
    for (IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::If:
            if (node.data.if_node.cond.IsIdentity()) {
                node.data.if_node.cond = IR::U1{node.data.if_node.cond.Resolve()};
            }
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            if (node.data.repeat.cond.IsIdentity()) {
                node.data.repeat.cond = IR::U1{node.data.repeat.cond.Resolve()};
            }
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            if (node.data.break_node.cond.IsIdentity()) {
                node.data.break_node.cond = IR::U1{node.data.break_node.cond.Resolve()};
            }
            break;
        default:
            break;
        }
    }
    for (const auto& [blk, phi] : collapsed_phis) {
        phi->Invalidate();
        blk->Instructions().erase(IR::Block::InstructionList::s_iterator_to(*phi));
    }
}

bool TryPruneFalseIf(IR::Program& program, size_t if_idx, size_t end_idx) {
    auto& syntax{program.syntax_list};
    IR::Block* const hdr{syntax[if_idx - 1].data.block};
    IR::Block* const body{syntax[if_idx].data.if_node.body};
    IR::Block* const merge{syntax[if_idx].data.if_node.merge};

    std::vector<IR::Block*> dead_order;
    std::unordered_set<const IR::Block*> dead_set;
    for (size_t k = if_idx + 1; k < end_idx; ++k) {
        if (syntax[k].type == IR::AbstractSyntaxNode::Type::Block) {
            IR::Block* const db{syntax[k].data.block};
            dead_order.push_back(db);
            dead_set.insert(db);
        }
    }
    if (dead_order.empty() || !dead_set.contains(body) || dead_set.contains(merge) ||
        dead_set.contains(hdr)) {
        return false;
    }

    // Enforce closed-region predecessor invariant: every predecessor of a dead block must
    // itself be dead, except hdr -> body for the pruned If entry.
    for (const IR::Block* const db : dead_order) {
        for (const IR::Block* const pred : db->ImmPredecessors()) {
            if (dead_set.contains(pred)) {
                continue;
            }
            if (db == body && pred == hdr) {
                continue;
            }
            return false;
        }
    }

    for (size_t k = 0; k < syntax.size(); ++k) {
        if (k >= if_idx && k <= end_idx) {
            continue;
        }
        if (SyntaxNodeUsesBlock(syntax[k], dead_set)) {
            return false;
        }
    }

    std::unordered_set<const IR::Inst*> dead_insts;
    for (const IR::Block* const db : dead_order) {
        for (const IR::Inst& inst : db->Instructions()) {
            dead_insts.insert(&inst);
        }
    }

    for (size_t k = 0; k < syntax.size(); ++k) {
        if (k >= if_idx && k <= end_idx) {
            continue;
        }
        if (const auto cond = SyntaxCond(syntax[k])) {
            const IR::Value resolved{cond->Resolve()};
            if (const IR::Inst* const ci = resolved.TryInstRecursive();
                ci && dead_insts.contains(ci)) {
                return false;
            }
        }
    }

    for (const IR::Block* const lb : program.blocks) {
        if (dead_set.contains(lb)) {
            continue;
        }
        for (const IR::Inst& inst : lb->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::Phi) {
                size_t surviving{0};
                const size_t n{inst.NumArgs()};
                for (size_t a = 0; a < n; ++a) {
                    if (dead_set.contains(inst.PhiBlock(a))) {
                        continue;
                    }
                    const IR::Value resolved{inst.Arg(a).Resolve()};
                    if (const IR::Inst* const di = resolved.TryInstRecursive();
                        di && dead_insts.contains(di)) {
                        return false;
                    }
                    ++surviving;
                }
                if (surviving == 0) {
                    return false;
                }
            } else {
                const size_t n{inst.NumArgs()};
                for (size_t a = 0; a < n; ++a) {
                    const IR::Value resolved{inst.Arg(a).Resolve()};
                    if (const IR::Inst* const di = resolved.TryInstRecursive();
                        di && dead_insts.contains(di)) {
                        return false;
                    }
                }
            }
        }
    }

    if (std::ranges::find(hdr->ImmSuccessors(), merge) == hdr->ImmSuccessors().end()) {
        hdr->AddBranch(merge);
    }

    std::vector<std::pair<IR::Block*, IR::Inst*>> collapsed_phis;
    for (IR::Block* const lb : program.blocks) {
        if (dead_set.contains(lb)) {
            continue;
        }
        for (IR::Inst& inst : lb->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                break;
            }
            bool had_dead{false};
            std::vector<std::pair<IR::Block*, IR::Value>> kept;
            const size_t n{inst.NumArgs()};
            kept.reserve(n);
            for (size_t a = 0; a < n; ++a) {
                IR::Block* const pb{inst.PhiBlock(a)};
                if (dead_set.contains(pb)) {
                    had_dead = true;
                } else {
                    kept.emplace_back(pb, inst.Arg(a).Resolve());
                }
            }
            if (!had_dead) {
                continue;
            }
            if (kept.size() == 1) {
                inst.ReplaceUsesWith(kept[0].second);
                collapsed_phis.emplace_back(lb, &inst);
            } else {
                inst.ClearArgs();
                for (const auto& [pb, val] : kept) {
                    inst.AddPhiOperand(pb, val);
                }
                inst.OrderPhiArgs();
            }
        }
    }
    ResolveAllIdentities(program, collapsed_phis);

    hdr->RemoveBranch(body);
    for (IR::Block* const db : dead_order) {
        std::vector<IR::Block*> succs(db->ImmSuccessors().begin(), db->ImmSuccessors().end());
        for (IR::Block* const succ : succs) {
            db->RemoveBranch(succ);
        }
    }

    // Break Phi cycles first, then invalidate pseudo-ops before parent instructions.
    for (IR::Block* const db : dead_order) {
        for (IR::Inst& inst : db->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::Phi) {
                inst.ClearArgs();
            }
        }
    }
    for (IR::Block* const db : dead_order) {
        for (auto it = db->rbegin(); it != db->rend(); ++it) {
            if (it->IsPseudoInstruction()) {
                it->Invalidate();
            }
        }
    }
    for (auto blk_it = dead_order.rbegin(); blk_it != dead_order.rend(); ++blk_it) {
        IR::Block* const db{*blk_it};
        for (auto it = db->rbegin(); it != db->rend(); ++it) {
            it->Invalidate();
        }
        db->Instructions().clear();
    }

    syntax.erase(syntax.begin() + static_cast<std::ptrdiff_t>(if_idx),
                 syntax.begin() + static_cast<std::ptrdiff_t>(end_idx) + 1);
    std::erase_if(program.blocks, [&](const IR::Block* b) { return dead_set.contains(b); });
    return true;
}

bool TryPruneTrueIf(IR::Program& program, size_t if_idx, size_t end_idx) {
    auto& syntax{program.syntax_list};
    IR::Block* const hdr{syntax[if_idx - 1].data.block};
    IR::Block* const body{syntax[if_idx].data.if_node.body};
    IR::Block* const merge{syntax[if_idx].data.if_node.merge};

    if (body == merge || end_idx <= if_idx + 1 || syntax[if_idx + 1].type != IR::AbstractSyntaxNode::Type::Block ||
        syntax[if_idx + 1].data.block != body) {
        return false;
    }
    if (end_idx + 1 >= syntax.size() ||
        syntax[end_idx + 1].type != IR::AbstractSyntaxNode::Type::Block ||
        syntax[end_idx + 1].data.block != merge) {
        return false;
    }
    const size_t remaining_preds{static_cast<size_t>(
        std::ranges::count_if(merge->ImmPredecessors(), [&](const IR::Block* p) { return p != hdr; }))};
    if (remaining_preds == 0) {
        return false;
    }
    for (size_t k = if_idx + 1; k < end_idx; ++k) {
        if (syntax[k].type == IR::AbstractSyntaxNode::Type::Break &&
            syntax[k].data.break_node.merge == merge) {
            return false;
        }
    }

    for (const IR::Block* const blk : program.blocks) {
        if (blk == merge) {
            continue;
        }
        for (const IR::Inst& inst : blk->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                break;
            }
            const size_t n{inst.NumArgs()};
            for (size_t a = 0; a < n; ++a) {
                if (inst.PhiBlock(a) == hdr) {
                    return false;
                }
            }
        }
    }

    for (const IR::Inst& inst : merge->Instructions()) {
        if (inst.GetOpcode() != IR::Opcode::Phi) {
            break;
        }
        size_t surviving{0};
        const size_t n{inst.NumArgs()};
        for (size_t a = 0; a < n; ++a) {
            if (inst.PhiBlock(a) != hdr) {
                ++surviving;
            }
        }
        if (surviving == 0 || (surviving == 1 && remaining_preds != 1)) {
            return false;
        }
    }

    std::vector<std::pair<IR::Block*, IR::Inst*>> collapsed_phis;
    for (IR::Inst& inst : merge->Instructions()) {
        if (inst.GetOpcode() != IR::Opcode::Phi) {
            break;
        }
        bool had_hdr{false};
        std::vector<std::pair<IR::Block*, IR::Value>> kept;
        const size_t n{inst.NumArgs()};
        kept.reserve(n);
        for (size_t a = 0; a < n; ++a) {
            IR::Block* const pb{inst.PhiBlock(a)};
            if (pb == hdr) {
                had_hdr = true;
            } else {
                kept.emplace_back(pb, inst.Arg(a).Resolve());
            }
        }
        if (!had_hdr) {
            continue;
        }
        if (kept.size() == 1) {
            inst.ReplaceUsesWith(kept[0].second);
            collapsed_phis.emplace_back(merge, &inst);
        } else {
            inst.ClearArgs();
            for (const auto& [pb, val] : kept) {
                inst.AddPhiOperand(pb, val);
            }
            inst.OrderPhiArgs();
        }
    }
    ResolveAllIdentities(program, collapsed_phis);

    hdr->RemoveBranch(merge);
    if (std::ranges::find(hdr->ImmSuccessors(), body) == hdr->ImmSuccessors().end()) {
        hdr->AddBranch(body);
    }

    syntax.erase(syntax.begin() + static_cast<std::ptrdiff_t>(end_idx));
    syntax.erase(syntax.begin() + static_cast<std::ptrdiff_t>(if_idx));
    return true;
}

} // Anonymous namespace

bool PruneConstantIfsPass(IR::Program& program) {
    if (!Shader::W73PruneConstIfEnabled() || program.syntax_list.empty()) {
        return false;
    }
    bool any_mutated{false};
    for (int round = 0; round < 4096; ++round) {
        bool mutated{false};
        const auto& syntax{program.syntax_list};
        for (size_t i = 0; i < syntax.size(); ++i) {
            if (syntax[i].type != IR::AbstractSyntaxNode::Type::If) {
                continue;
            }
            if (i == 0 || syntax[i - 1].type != IR::AbstractSyntaxNode::Type::Block) {
                continue;
            }
            const IR::Value cond{UnwrapCond(syntax[i].data.if_node.cond)};
            if (!cond.IsImmediate()) {
                continue;
            }
            size_t end_idx{0};
            bool found_end{false};
            int depth{1};
            for (size_t k = i + 1; k < syntax.size(); ++k) {
                if (syntax[k].type == IR::AbstractSyntaxNode::Type::If) {
                    ++depth;
                } else if (syntax[k].type == IR::AbstractSyntaxNode::Type::EndIf) {
                    --depth;
                    if (depth == 0) {
                        end_idx = k;
                        found_end = true;
                        break;
                    }
                }
            }
            if (!found_end ||
                syntax[end_idx].data.end_if.merge != syntax[i].data.if_node.merge) {
                continue;
            }
            mutated = cond.U1() ? TryPruneTrueIf(program, i, end_idx)
                                : TryPruneFalseIf(program, i, end_idx);
            if (mutated) {
                any_mutated = true;
                break;
            }
        }
        if (!mutated) {
            break;
        }
    }
    if (any_mutated && !program.syntax_list.empty()) {
        program.post_order_blocks = IR::PostOrder(program.syntax_list.front());
    }
    return any_mutated;
}

} // namespace Shader::Optimization
