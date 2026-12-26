// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

#include <algorithm>
#include <iterator>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "shader_recompiler/frontend/ir/abstract_syntax_list.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/opcodes.h"
#include "shader_recompiler/frontend/ir/post_order.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/ir_opt/passes.h"

namespace Shader::Optimization {
namespace {

std::unordered_map<const IR::Block*, u32> CountSyntaxRefs(const IR::AbstractSyntaxList& syntax,
                                                          size_t reserve_hint) {
    std::unordered_map<const IR::Block*, u32> refs;
    refs.reserve(reserve_hint);
    for (const IR::AbstractSyntaxNode& node : syntax) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::Block:
            ++refs[node.data.block];
            break;
        case IR::AbstractSyntaxNode::Type::If:
            ++refs[node.data.if_node.body];
            ++refs[node.data.if_node.merge];
            break;
        case IR::AbstractSyntaxNode::Type::EndIf:
            ++refs[node.data.end_if.merge];
            break;
        case IR::AbstractSyntaxNode::Type::Loop:
            ++refs[node.data.loop.body];
            ++refs[node.data.loop.continue_block];
            ++refs[node.data.loop.merge];
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            ++refs[node.data.repeat.loop_header];
            ++refs[node.data.repeat.merge];
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            ++refs[node.data.break_node.merge];
            ++refs[node.data.break_node.skip];
            break;
        case IR::AbstractSyntaxNode::Type::Return:
        case IR::AbstractSyntaxNode::Type::Unreachable:
            break;
        }
    }
    return refs;
}

bool LeadingPhisMergeable(const IR::Block* a, const IR::Block* b) {
    std::unordered_set<const IR::Inst*> b_phis;
    for (const IR::Inst& inst : b->Instructions()) {
        if (inst.GetOpcode() != IR::Opcode::Phi) {
            break;
        }
        b_phis.insert(&inst);
    }
    for (const IR::Inst& inst : b->Instructions()) {
        if (inst.GetOpcode() != IR::Opcode::Phi) {
            break;
        }
        if (!inst.HasUses()) {
            continue;
        }
        if (inst.NumArgs() != 1 || inst.PhiBlock(0) != a) {
            return false;
        }
        if (const IR::Inst* const src = inst.Arg(0).TryInstRecursive();
            src && b_phis.contains(src)) {
            return false;
        }
    }
    return true;
}

bool ExternalPhiConflicts(const IR::Program& program, const IR::Block* a, const IR::Block* b) {
    for (const IR::Block* const blk : program.blocks) {
        if (blk == b) {
            continue;
        }
        for (const IR::Inst& inst : blk->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                break;
            }
            bool has_a{false};
            bool has_b{false};
            const size_t n{inst.NumArgs()};
            for (size_t k = 0; k < n; ++k) {
                const IR::Block* const pred{inst.PhiBlock(k)};
                if (pred == a) {
                    has_a = true;
                } else if (pred == b) {
                    has_b = true;
                }
            }
            if (has_a && has_b) {
                return true;
            }
        }
    }
    return false;
}

void DrainLeadingPhis(IR::Program& program, IR::Block* b) {
    std::vector<IR::Inst*> live_phis;
    for (auto it = b->begin(); it != b->end();) {
        if (it->GetOpcode() != IR::Opcode::Phi) {
            break;
        }
        auto next{std::next(it)};
        if (!it->HasUses()) {
            it->Invalidate();
            b->Instructions().erase(it);
        } else {
            it->ReplaceUsesWith(it->Arg(0));
            live_phis.push_back(&*it);
        }
        it = next;
    }
    if (live_phis.empty()) {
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
    for (IR::Inst* const phi : live_phis) {
        phi->Invalidate();
        b->Instructions().erase(IR::Block::InstructionList::s_iterator_to(*phi));
    }
}

void RewriteExternalPhis(IR::Program& program, IR::Block* a, const IR::Block* b) {
    for (IR::Block* const blk : program.blocks) {
        if (blk == b) {
            continue;
        }
        for (IR::Inst& inst : blk->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                break;
            }
            bool modified{false};
            const size_t n{inst.NumArgs()};
            for (size_t k = 0; k < n; ++k) {
                if (inst.PhiBlock(k) == b) {
                    inst.SetPhiBlock(k, a);
                    modified = true;
                }
            }
            if (modified) {
                inst.OrderPhiArgs();
            }
        }
    }
}

} // namespace

void LinearBlockMergePass(IR::Program& program) {
    auto& syntax{program.syntax_list};
    if (syntax.size() < 2) {
        return;
    }

    bool any_merged{false};
    while (true) {
        const auto syntax_refs{CountSyntaxRefs(syntax, program.blocks.size() * 2)};
        bool merged_in_round{false};

        for (size_t i = 0; i + 1 < syntax.size();) {
            if (syntax[i].type != IR::AbstractSyntaxNode::Type::Block ||
                syntax[i + 1].type != IR::AbstractSyntaxNode::Type::Block) {
                ++i;
                continue;
            }
            IR::Block* const a{syntax[i].data.block};
            IR::Block* const b{syntax[i + 1].data.block};
            if (!a || !b || a == b) {
                ++i;
                continue;
            }
            const auto ref_it{syntax_refs.find(b)};
            if (ref_it == syntax_refs.end() || ref_it->second != 1) {
                ++i;
                continue;
            }
            const auto a_succs{a->ImmSuccessors()};
            const auto b_preds{b->ImmPredecessors()};
            if (a_succs.size() != 1 || a_succs[0] != b || b_preds.size() != 1 || b_preds[0] != a) {
                ++i;
                continue;
            }
            if (!LeadingPhisMergeable(a, b) || ExternalPhiConflicts(program, a, b)) {
                ++i;
                continue;
            }

            DrainLeadingPhis(program, b);
            if (!b->empty()) {
                a->Instructions().splice(a->end(), b->Instructions());
            }
            a->RemoveBranch(b);
            const std::vector<IR::Block*> b_succs(b->ImmSuccessors().begin(),
                                                  b->ImmSuccessors().end());
            for (IR::Block* const succ : b_succs) {
                b->RemoveBranch(succ);
                a->AddBranch(succ);
            }
            RewriteExternalPhis(program, a, b);

            syntax.erase(syntax.begin() + static_cast<std::ptrdiff_t>(i + 1));
            std::erase(program.blocks, b);
            merged_in_round = true;
            any_merged = true;
        }

        if (!merged_in_round) {
            break;
        }
    }

    if (any_merged && !syntax.empty()) {
        program.post_order_blocks = IR::PostOrder(syntax.front());
    }
}

} // namespace Shader::Optimization
