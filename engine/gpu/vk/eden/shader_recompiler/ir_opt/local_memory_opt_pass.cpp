// SPDX-FileCopyrightText: Copyright 2026 Claysong Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#include <cstdlib>
#include <unordered_map>
#include <unordered_set>

#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/ir_opt/passes.h"

namespace Shader::Optimization {

void LocalMemoryOptPass(IR::Program& program) {
    static const bool enabled = [] {
        const char* const e = std::getenv("RX_VK_LOCAL_MEM_OPT");
        return !e || e[0] != '0';
    }();
    if (!enabled || program.local_memory_size == 0) {
        return;
    }
    // Pass 1: Intra-block constant-offset store-to-load forwarding & dead overwritten store removal
    for (IR::Block* const block : program.blocks) {
        std::unordered_map<u32, IR::Value> known;
        std::unordered_map<u32, IR::Inst*> last_store;
        for (auto it = block->begin(); it != block->end();) {
            IR::Inst& inst = *it++;
            const auto op = inst.GetOpcode();
            if (op == IR::Opcode::WriteLocal) {
                const IR::Value off = inst.Arg(0).Resolve();
                const IR::Value val = inst.Arg(1).Resolve();
                if (off.IsImmediate()) {
                    const u32 k = off.U32();
                    if (auto ls = last_store.find(k); ls != last_store.end()) {
                        ls->second->Invalidate();
                        block->Instructions().erase(
                            IR::Block::InstructionList::s_iterator_to(*ls->second));
                    }
                    known[k] = val;
                    last_store[k] = &inst;
                } else {
                    known.clear();
                    last_store.clear();
                }
            } else if (op == IR::Opcode::LoadLocal) {
                const IR::Value off = inst.Arg(0).Resolve();
                if (off.IsImmediate()) {
                    const u32 k = off.U32();
                    if (auto kv = known.find(k); kv != known.end()) {
                        inst.ReplaceUsesWith(kv->second);
                        continue;
                    }
                    last_store.erase(k);
                } else {
                    last_store.clear();
                }
            }
        }
    }
    // Pass 2: Whole-program dead-store elimination & unwritten-slot zero folding
    bool any_dyn_load = false;
    bool any_dyn_store = false;
    std::unordered_set<u32> loaded_slots;
    std::unordered_set<u32> written_slots;
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            const auto op = inst.GetOpcode();
            if (op == IR::Opcode::LoadLocal) {
                const IR::Value off = inst.Arg(0).Resolve();
                if (off.IsImmediate()) {
                    loaded_slots.insert(off.U32());
                } else {
                    any_dyn_load = true;
                }
            } else if (op == IR::Opcode::WriteLocal) {
                const IR::Value off = inst.Arg(0).Resolve();
                if (off.IsImmediate()) {
                    written_slots.insert(off.U32());
                } else {
                    any_dyn_store = true;
                }
            }
        }
    }
    if (!any_dyn_load || !any_dyn_store) {
        for (IR::Block* const block : program.blocks) {
            for (auto it = block->begin(); it != block->end();) {
                IR::Inst& inst = *it++;
                const auto op = inst.GetOpcode();
                if (!any_dyn_load && op == IR::Opcode::WriteLocal) {
                    const IR::Value off = inst.Arg(0).Resolve();
                    if (off.IsImmediate() && !loaded_slots.contains(off.U32())) {
                        inst.Invalidate();
                        block->Instructions().erase(
                            IR::Block::InstructionList::s_iterator_to(inst));
                    }
                } else if (!any_dyn_store && op == IR::Opcode::LoadLocal) {
                    const IR::Value off = inst.Arg(0).Resolve();
                    if (off.IsImmediate() && !written_slots.contains(off.U32())) {
                        inst.ReplaceUsesWith(IR::Value{0U});
                    }
                }
            }
        }
    }
}

} // namespace Shader::Optimization
