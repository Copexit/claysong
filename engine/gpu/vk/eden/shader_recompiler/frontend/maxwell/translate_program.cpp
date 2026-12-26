// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <atomic>
#include <algorithm>
#include <array>
#include <bitset>
#include <cstdlib>
#include <memory>
#include <optional>
#include <queue>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "common/settings.h"
#include "shader_recompiler/exception.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/ir_emitter.h"
#include "shader_recompiler/frontend/ir/post_order.h"
#include "shader_recompiler/frontend/maxwell/structured_control_flow.h"
#include "shader_recompiler/frontend/maxwell/translate/translate.h"
#include "shader_recompiler/frontend/maxwell/translate_program.h"
#include "shader_recompiler/host_translate_info.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/profile.h"

namespace Shader::Optimization {   // (EvilOOT: collect_shader_info_pass.cpp, declared here so no header changes)
extern thread_local u32 g_nvn2_compute_ssbo_base;
extern thread_local u32 g_nvn2_compute_ssbo_count;
extern thread_local u32 g_nvn2_compute_layout_end;
extern thread_local bool g_nvn2_miss_log_this;
extern std::atomic<u32> g_table_check_unchecked;
}

namespace Shader::Maxwell {
namespace {
IR::BlockList GenerateBlocks(const IR::AbstractSyntaxList& syntax_list) {
    size_t num_syntax_blocks{};
    for (const auto& node : syntax_list) {
        if (node.type == IR::AbstractSyntaxNode::Type::Block) {
            ++num_syntax_blocks;
        }
    }
    IR::BlockList blocks;
    blocks.reserve(num_syntax_blocks);
    u32 order_index{};
    for (const auto& node : syntax_list) {
        if (node.type == IR::AbstractSyntaxNode::Type::Block) {
            blocks.push_back(node.data.block);
            blocks.back()->SetOrder(order_index++);
        }
    }
    return blocks;
}

void RemoveUnreachableBlocks(IR::Program& program) {
    // Some blocks might be unreachable if a function call exists unconditionally
    // If this happens the number of blocks and post order blocks will mismatch
    if (program.blocks.size() == program.post_order_blocks.size()) {
        return;
    }
    const auto begin{program.blocks.begin() + 1};
    const auto end{program.blocks.end()};
    const auto pred{[](IR::Block* block) { return block->ImmPredecessors().empty(); }};
    program.blocks.erase(std::remove_if(begin, end, pred), end);
}

void CollectInterpolationInfo(Environment& env, IR::Program& program) {
    if (program.stage != Stage::Fragment) {
        return;
    }
    const ProgramHeader& sph{env.SPH()};
    for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
        std::optional<PixelImap> imap;
        for (const PixelImap value : sph.ps.GenericInputMap(static_cast<u32>(index))) {
            if (value == PixelImap::Unused) {
                continue;
            }
            if (imap && imap != value) {
                throw NotImplementedException("Per component interpolation");
            }
            imap = value;
        }
        if (!imap) {
            continue;
        }
        program.info.interpolation[index] = [&] {
            switch (*imap) {
            case PixelImap::Unused:
            case PixelImap::Perspective:
                return Interpolation::Smooth;
            case PixelImap::Constant:
                return Interpolation::Flat;
            case PixelImap::ScreenLinear:
                return Interpolation::NoPerspective;
            }
            throw NotImplementedException("Unknown interpolation {}", *imap);
        }();
    }
}

void AddGlobalTables(IR::Program& program) {
    // (claysong) task and mesh programs read through pointers kept in small storage buffers (bones, instances): memory no
    // binding names. The back end's table at c0+0x880 holds the regions those pointers reach (vk_bank.cpp pointer_table).
    // Few entries: each is searched at every read, and a program has ~150 of them (with 16, the driver took so long over each
    // pipeline that a scene never finished loading)
    // (EvilOOT) and compute programs, whose layout ends before the table (collect_shader_info_pass.cpp
    // g_nvn2_compute_layout_end): the game's culling passes reach their object lists through pointers in their records
    const bool compute_table{program.stage == Stage::Compute && Optimization::g_nvn2_compute_layout_end != 0 &&
                             Optimization::g_nvn2_compute_layout_end <= 0x880U};
    // (EvilOOT) the program's own tables first: the search takes the first buffer that holds an address, and the pointer
    // table's regions are whole pools for compute (vk_bank.cpp pointer_table), bound GPU-only. Searched before the precise
    // entries, the culling setup's count writes went through the pool's binding and the launches never saw them.
    // (claysong, as Lichii #421) none past MAX_SSBOS: the list is a static_vector, and one more threw bad_alloc
    const auto room{[&] { return program.info.storage_buffers_descriptors.size() < Info::MAX_SSBOS; }};
    for (u32 i = 0; i < program.info.num_global_tables && room(); ++i) {
        program.info.storage_buffers_descriptors.push_back({
            .cbuf_index = program.info.global_tables[i].first,
            .cbuf_offset = program.info.global_tables[i].second,
            .count = Info::kGlobalTableSize,
            .is_written = program.info.stores_global_memory,
        });
    }
    if ((program.stage == Stage::Task || program.stage == Stage::Mesh || compute_table) && program.info.uses_global_memory &&
        room()) {
        program.info.storage_buffers_descriptors.push_back({
            .cbuf_index = 0U,
            .cbuf_offset = 0x880U,
            .count = 3U,
            .is_written = compute_table && program.info.stores_global_memory,
        });
        // (EvilOOT) the global memory functions read the table's words from c0 in SPIR-V, not in the IR the bound size
        // comes from: c0 must reach past it, or those words read 0
        u32& used{program.info.constant_buffer_used_sizes[0]};
        used = std::max<u32>(used, 0x880U + 16U * 3U);
    }
}

void AddNVNStorageBuffers(IR::Program& program) {
    if (!program.info.uses_global_memory) {
        return;
    }
    const u32 driver_cbuf{0};
    const u32 descriptor_size{0x10};
    // (EvilOOT) NVN2 compute: as many slots as its table has (past them c0 holds texture handles, not buffers)
    const u32 num_buffers{program.stage == Stage::Compute && Optimization::g_nvn2_compute_ssbo_base
                              ? std::min<u32>(Optimization::g_nvn2_compute_ssbo_count, 16)
                              : 16};
    const u32 base{[&] {
        switch (program.stage) {
        case Stage::VertexA:
        case Stage::VertexB:
            return 0x110u;
        case Stage::Task:   // (claysong: NVN2's tables, gpu/vk/vk_bank.cpp)
            return 0x670u;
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
        case Stage::Compute:   // (EvilOOT: NVN2's, collect_shader_info_pass.cpp g_nvn2_compute_ssbo_base)
            return Optimization::g_nvn2_compute_ssbo_base ? Optimization::g_nvn2_compute_ssbo_base : 0x310u;
        }
        throw InvalidArgument("Invalid stage {}", program.stage);
    }()};
    auto& descs{program.info.storage_buffers_descriptors};
    for (u32 index = 0; index < num_buffers; ++index) {
        if (!program.info.nvn_buffer_used[index]) {
            continue;
        }
        const u32 offset{base + index * descriptor_size};
        const auto it{std::ranges::find(descs, offset, &StorageBufferDescriptor::cbuf_offset)};
        if (it != descs.end()) {
            it->is_written |= program.info.stores_global_memory;
            continue;
        }
        if (descs.size() >= Info::MAX_SSBOS) {
            break;   // (claysong, as Lichii #421: no bad_alloc; the slots left out read 0)
        }
        descs.push_back({
            .cbuf_index = driver_cbuf,
            .cbuf_offset = offset,
            .count = 1,
            .is_written = program.info.stores_global_memory,
        });
        // (EvilOOT) the fallbacks read this slot's address and size from c0 in SPIR-V: c0 bound at least that far
        u32& used{program.info.constant_buffer_used_sizes[driver_cbuf]};
        used = std::max<u32>(used, offset + descriptor_size);
    }
    // (EvilOOT) RX_VK_MISS_LOG=1, diagnostics: a buffer at c0+0xff0 (no real slot) that the global memory functions record
    // the addresses no binding held in (spirv_emit_context.cpp), bound by the back end per program (vk_draw.cpp)
    static const bool miss_log{std::getenv("RX_VK_MISS_LOG") != nullptr && std::atoi(std::getenv("RX_VK_MISS_LOG")) != 0};
    // (compute only: the driver crashed compiling a mesh program with it; and only the program vk_shader.cpp names when
    // RX_VK_MISS_LOG_PROG is set: Optimization::g_nvn2_miss_log_this)
    // (claysong, RX_VK_GP_TABLE=2: the vertex, fragment, compute, task and mesh stages' loads checked against the page table record
    // there too. The mesh fallback's task and mesh stages get the buffer as with the miss log, and leave it unused)
    static const bool table_check{std::getenv("RX_VK_GP_TABLE") != nullptr && std::atoi(std::getenv("RX_VK_GP_TABLE")) == 2};
    const bool graphics{program.stage == Stage::VertexB || program.stage == Stage::Fragment || program.stage == Stage::Compute ||
                        program.stage == Stage::Task || program.stage == Stage::Mesh};
    if (table_check && graphics && program.info.uses_global_memory && descs.size() >= Info::MAX_SSBOS)
        Optimization::g_table_check_unchecked.fetch_add(1, std::memory_order_relaxed);   // (no room for the check's buffer)
    if (((miss_log && (program.stage == Stage::Compute || program.stage == Stage::Mesh || program.stage == Stage::Task) &&
          Optimization::g_nvn2_miss_log_this) ||
         (table_check && graphics && program.info.uses_global_memory)) &&
        descs.size() < Info::MAX_SSBOS) {
        descs.push_back({
            .cbuf_index = driver_cbuf,
            .cbuf_offset = 0xff0U,
            .count = 1,
            .is_written = true,
        });
    }
    // (EvilOOT) the global memory fallbacks search every single storage buffer (spirv_emit_context.cpp
    // DefineGlobalMemoryFunctions): a program that stores through them may write any of them
    if (program.info.stores_global_memory) {
        for (auto& desc : descs) {
            if (desc.count == 1) {
                desc.is_written = true;
            }
        }
    }
}

using IR::IsLegacyAttribute; //rescoped to attribute.h to make it visible in load_store_attribute.cpp IPA

std::map<IR::Attribute, IR::Attribute> GenerateLegacyToGenericMappings(
    const VaryingState& state, std::queue<IR::Attribute> unused_generics,
    const std::map<IR::Attribute, IR::Attribute>& previous_stage_mapping) {
    std::map<IR::Attribute, IR::Attribute> mapping;
    auto update_mapping = [&mapping, &unused_generics, previous_stage_mapping](IR::Attribute attr,
                                                                               size_t count) {
        if (previous_stage_mapping.find(attr) != previous_stage_mapping.end()) {
            for (size_t i = 0; i < count; ++i) {
                mapping.insert({attr + i, previous_stage_mapping.at(attr + i)});
            }
        } else {
            for (size_t i = 0; i < count; ++i) {
                mapping.insert({attr + i, unused_generics.front() + i});
            }
            unused_generics.pop();
        }
    };
    for (size_t index = 0; index < 4; ++index) {
        auto attr = IR::Attribute::ColorFrontDiffuseR + index * 4;
        if (state.AnyComponent(attr)) {
            update_mapping(attr, 4);
        }
    }
    if (state[IR::Attribute::FogCoordinate]) {
        update_mapping(IR::Attribute::FogCoordinate, 1);
    }
    for (size_t index = 0; index < IR::NUM_FIXEDFNCTEXTURE; ++index) {
        auto attr = IR::Attribute::FixedFncTexture0S + index * 4;
        if (state.AnyComponent(attr)) {
            update_mapping(attr, 4);
        }
    }
    return mapping;
}

void EmitGeometryPassthrough(IR::IREmitter& ir, const IR::Program& program,
                             const Shader::VaryingState& passthrough_mask,
                             bool passthrough_position,
                             std::optional<IR::Attribute> passthrough_layer_attr,
                             std::optional<IR::Reg> viewport_mask_reg) {
    constexpr std::array CULLED_POSITION{2.0f, 2.0f, 2.0f, 1.0f};
    IR::U1 culled{ir.Imm1(false)};
    IR::U32 viewport{ir.Imm32(0)};
    if (viewport_mask_reg) {
        const IR::U32 mask{ir.GetReg(*viewport_mask_reg)};
        const IR::U32 lowest_bit{ir.BitwiseAnd(mask, IR::U32{ir.INeg(mask)})};
        culled = ir.IEqual(mask, ir.Imm32(0));
        viewport = IR::U32{ir.Select(culled, ir.Imm32(0), ir.FindUMsb(lowest_bit))};
    }
    for (u32 i = 0; i < program.output_vertices; i++) {
        // Assign generics from input
        for (u32 j = 0; j < 32; j++) {
            if (!passthrough_mask.Generic(j)) {
                continue;
            }

            const IR::Attribute attr = IR::Attribute::Generic0X + (j * 4);
            ir.SetAttribute(attr + 0, ir.GetAttribute(attr + 0, ir.Imm32(i)), ir.Imm32(0));
            ir.SetAttribute(attr + 1, ir.GetAttribute(attr + 1, ir.Imm32(i)), ir.Imm32(0));
            ir.SetAttribute(attr + 2, ir.GetAttribute(attr + 2, ir.Imm32(i)), ir.Imm32(0));
            ir.SetAttribute(attr + 3, ir.GetAttribute(attr + 3, ir.Imm32(i)), ir.Imm32(0));
        }

        if (passthrough_position) {
            // Assign position from input
            const IR::Attribute attr = IR::Attribute::PositionX;
            for (u32 component = 0; component < 4; ++component) {
                IR::F32 value{ir.GetAttribute(attr + component, ir.Imm32(i))};
                if (viewport_mask_reg) {
                    value = IR::F32{
                        ir.Select(culled, ir.Imm32(CULLED_POSITION[component]), value)};
                }
                ir.SetAttribute(attr + component, value, ir.Imm32(0));
            }
        }

        if (viewport_mask_reg) {
            ir.SetAttribute(IR::Attribute::ViewportIndex, ir.BitCast<IR::F32>(viewport),
                            ir.Imm32(0));
        }

        if (passthrough_layer_attr) {
            // Assign layer
            ir.SetAttribute(IR::Attribute::Layer, ir.GetAttribute(*passthrough_layer_attr),
                            ir.Imm32(0));
        }

        // Emit vertex
        ir.EmitVertex(ir.Imm32(0));
    }
    ir.EndPrimitive(ir.Imm32(0));
}

u32 GetOutputTopologyVertices(OutputTopology output_topology) {
    switch (output_topology) {
    case OutputTopology::PointList:
        return 1;
    case OutputTopology::LineStrip:
        return 2;
    default:
        return 3;
    }
}

std::optional<IR::Reg> FindFreeRegister(const IR::Program& program) {
    std::bitset<IR::NUM_REGS> used;
    for (IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            const IR::Opcode opcode{inst.GetOpcode()};
            if (opcode == IR::Opcode::GetRegister || opcode == IR::Opcode::SetRegister) {
                used.set(IR::RegIndex(inst.Arg(0).Reg()));
            }
        }
    }
    for (size_t index = IR::NUM_USER_REGS; index-- > 0;) {
        if (!used.test(index)) {
            return static_cast<IR::Reg>(index);
        }
    }
    return std::nullopt;
}

std::optional<IR::Reg> LowerViewportMask(const IR::Program& program) {
    const std::optional<IR::Reg> reg{FindFreeRegister(program)};
    if (!reg || program.blocks.empty()) {
        return std::nullopt;
    }
    bool stores_mask{};
    for (IR::Block* const block : program.blocks) {
        for (IR::Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::SetAttribute ||
                inst.Arg(0).Attribute() != IR::Attribute::ViewportMask) {
                continue;
            }
            IR::IREmitter ir{*block, IR::Block::InstructionList::s_iterator_to(inst)};
            ir.SetReg(*reg, ir.BitCast<IR::U32>(IR::F32{inst.Arg(1)}));
            inst.Invalidate();
            stores_mask = true;
        }
    }
    if (!stores_mask) {
        return std::nullopt;
    }
    IR::Block& entry{*program.blocks.front()};
    IR::IREmitter ir{entry, entry.begin()};
    ir.SetReg(*reg, ir.Imm32(1));
    return reg;
}

void LowerGeometryPassthrough(const IR::Program& program, const HostTranslateInfo& host_info) {
    std::optional<IR::Reg> viewport_mask_reg;
    if (!host_info.support_viewport_mask) {
        viewport_mask_reg = LowerViewportMask(program);
    }
    for (IR::Block* const block : program.blocks) {
        for (IR::Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::Epilogue) {
                IR::IREmitter ir{*block, IR::Block::InstructionList::s_iterator_to(inst)};
                EmitGeometryPassthrough(
                    ir, program, program.info.passthrough,
                    program.info.passthrough.AnyComponent(IR::Attribute::PositionX), {},
                    viewport_mask_reg);
            }
        }
    }
}

// The lines of a 32-element group in a mesh program's stage buffer: one per attribute an output
// map enables, in attribute order (system values, then generics).
void AddMeshLines(const ProgramHeader& sph, boost::container::static_vector<u32, 136>& lines) {
    const auto& c{sph.vtg.omap_systemc};
    if (c.clip_distances != 0 || c.point_sprite_s != 0 || c.point_sprite_t != 0 ||
        c.fog_coordinate != 0 || c.tessellation_eval_point_u != 0 ||
        c.tessellation_eval_point_v != 0 || c.instance_id != 0 || c.vertex_id != 0) {
        throw NotImplementedException("Mesh outputs past the generic attributes");
    }
    for (u32 bit = 0; bit < 8; ++bit) {
        if (((sph.vtg.omap_systemb.raw >> bit) & 1) != 0) {
            lines.push_back(static_cast<u32>(IR::Attribute::PrimitiveId) + bit);
        }
    }
    for (u32 generic = 0; generic < 32; ++generic) {
        const std::array<bool, 4> mask{sph.vtg.OutputGeneric(generic)};
        for (u32 element = 0; element < 4; ++element) {
            if (mask[element]) {
                lines.push_back(static_cast<u32>(IR::Attribute::Generic0X) + generic * 4 + element);
            }
        }
    }
}

void TightenOutputVertices(IR::Program& program) {
    if (program.stage != Stage::Geometry || program.is_geometry_passthrough) {
        return;
    }
    const bool has_loops = std::ranges::any_of(program.syntax_list, [](const auto& node) {
        return node.type == IR::AbstractSyntaxNode::Type::Loop;
    });
    if (has_loops) {
        return;
    }
    u32 num_emits = 0;
    for (IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::EmitVertex) {
                ++num_emits;
            }
        }
    }
    if (num_emits != 0) {
        program.output_vertices = (std::min)(program.output_vertices, num_emits);
    }
}

struct C3SliceState {
    u8 mark{};      // 0 = unvisited, 1 = visiting, 2 = done
    bool pure_c3{}; // true iff non-immediate leaves in allowed ops are all cbuf3 < 4096
    bool has_c3{};  // true iff slice touched >= 1 cbuf3 word < 4096
};

bool IsC3AllowedFpCompare(IR::Opcode op) noexcept {
    switch (op) {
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
        return true;
    default:
        return false;
    }
}

bool IsC3AllowedSliceOp(IR::Opcode op) noexcept {
    if (IsC3AllowedFpCompare(op)) {
        return true;
    }
    switch (op) {
    case IR::Opcode::ConditionRef:
    case IR::Opcode::LogicalOr:
    case IR::Opcode::LogicalAnd:
    case IR::Opcode::LogicalXor:
    case IR::Opcode::LogicalNot:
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
    case IR::Opcode::BitwiseAnd32:
    case IR::Opcode::BitwiseOr32:
    case IR::Opcode::BitwiseXor32:
    case IR::Opcode::BitwiseNot32:
    case IR::Opcode::BitFieldInsert:
    case IR::Opcode::BitFieldSExtract:
    case IR::Opcode::BitFieldUExtract:
    case IR::Opcode::BitReverse32:
    case IR::Opcode::BitCount32:
    case IR::Opcode::FindSMsb32:
    case IR::Opcode::FindUMsb32:
    case IR::Opcode::SMin32:
    case IR::Opcode::UMin32:
    case IR::Opcode::SMax32:
    case IR::Opcode::UMax32:
    case IR::Opcode::SClamp32:
    case IR::Opcode::UClamp32:
    case IR::Opcode::IAdd32:
    case IR::Opcode::ISub32:
    case IR::Opcode::INeg32:
    case IR::Opcode::IAbs32:
    case IR::Opcode::ShiftLeftLogical32:
    case IR::Opcode::ShiftRightLogical32:
    case IR::Opcode::ShiftRightArithmetic32:
    case IR::Opcode::BitCastU16F16:
    case IR::Opcode::BitCastU32F32:
    case IR::Opcode::BitCastF16U16:
    case IR::Opcode::BitCastF32U32:
    case IR::Opcode::ConvertF16F32:
    case IR::Opcode::ConvertF32F16:
    case IR::Opcode::SelectU1:
    case IR::Opcode::SelectU8:
    case IR::Opcode::SelectU16:
    case IR::Opcode::SelectU32:
    case IR::Opcode::SelectU64:
    case IR::Opcode::SelectF16:
    case IR::Opcode::SelectF32:
    case IR::Opcode::SelectF64:
        return true;
    default:
        return false;
    }
}

void CollectC3GateWords(IR::Program& program) {
    if (program.stage != Stage::Compute) {
        return;
    }
    const bool v2{Shader::W76C3SpecV2Enabled()};
    const auto& blk_list{program.post_order_blocks.empty() ? program.blocks
                                                           : program.post_order_blocks};
    for (const IR::Block* const block : blk_list) {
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
                const IR::Value cidx{inst.Arg(0).Resolve()};
                if (!cidx.IsImmediate()) {
                    return;
                }
                if (!v2 && cidx.U32() == 3U && !inst.Arg(1).Resolve().IsImmediate()) {
                    return;
                }
                break;
            }
            default:
                break;
            }
        }
    }

    const auto try_c3_scalar_word = [](const IR::Inst* inst, u32* out_word_off) -> bool {
        if (!inst) {
            return false;
        }
        switch (inst->GetOpcode()) {
        case IR::Opcode::GetCbufU8:
        case IR::Opcode::GetCbufS8:
        case IR::Opcode::GetCbufU16:
        case IR::Opcode::GetCbufS16:
        case IR::Opcode::GetCbufU32:
        case IR::Opcode::GetCbufF32: {
            const IR::Value cidx{inst->Arg(0).Resolve()};
            const IR::Value boff{inst->Arg(1).Resolve()};
            if (!cidx.IsImmediate() || !boff.IsImmediate() || cidx.U32() != 3U) {
                return false;
            }
            const u32 w{boff.U32() & ~3U};
            if (w >= 4096U) {
                return false;
            }
            if (out_word_off) {
                *out_word_off = w;
            }
            return true;
        }
        case IR::Opcode::CompositeExtractU32x2:
        case IR::Opcode::CompositeExtractU32x4: {
            const IR::Value vec{inst->Arg(0).Resolve()};
            const IR::Value lane_v{inst->Arg(1).Resolve()};
            if (!lane_v.IsImmediate()) {
                return false;
            }
            const u32 lane{lane_v.U32()};
            const IR::Inst* const vi{vec.TryInstRecursive()};
            if (!vi) {
                return false;
            }
            const IR::Opcode vop{vi->GetOpcode()};
            if (!((vop == IR::Opcode::GetCbufU32x2 && lane < 2U) ||
                  (vop == IR::Opcode::GetCbufU32x4 && lane < 4U))) {
                return false;
            }
            const IR::Value cidx{vi->Arg(0).Resolve()};
            const IR::Value boff{vi->Arg(1).Resolve()};
            if (!cidx.IsImmediate() || !boff.IsImmediate() || cidx.U32() != 3U) {
                return false;
            }
            const u32 base_off{boff.U32()};
            const u32 byte_off{base_off + lane * 4U};
            if (byte_off < base_off) {
                return false;
            }
            const u32 w{byte_off & ~3U};
            if (w >= 4096U) {
                return false;
            }
            if (out_word_off) {
                *out_word_off = w;
            }
            return true;
        }
        default:
            return false;
        }
    };

    std::unordered_map<const IR::Inst*, u32> word_tag;
    std::unordered_map<u32, bool> has_fp_consumer;
    std::unordered_map<u32, bool> is_prng_churn;
    if (v2) {
        const auto is_fp_opcode = [](IR::Opcode op) -> bool {
            return (op >= IR::Opcode::FPAbs16 && op <= IR::Opcode::FPIsNan64) ||
                   op == IR::Opcode::FSwizzleAdd || IR::NameOf(op).starts_with("FP");
        };
        const auto walk_block = [&](const IR::Block* block) {
            for (const IR::Inst& inst : block->Instructions()) {
                u32 w{};
                if (try_c3_scalar_word(&inst, &w)) {
                    word_tag[&inst] = w;
                    if (inst.GetOpcode() == IR::Opcode::GetCbufF32) {
                        has_fp_consumer[w] = true;
                    }
                    continue;
                }
                const IR::Opcode op{inst.GetOpcode()};
                const bool is_fp_cons{op == IR::Opcode::BitCastF32U32 ||
                                      op == IR::Opcode::BitCastF16U16 || is_fp_opcode(op)};
                const bool is_mul_churn{op == IR::Opcode::IMul32 ||
                                        op == IR::Opcode::UMulHigh32};
                const size_t n{inst.NumArgs()};
                std::optional<u32> prop_w;
                for (size_t i = 0; i < n; ++i) {
                    const IR::Inst* const arg_i{inst.Arg(i).Resolve().TryInstRecursive()};
                    if (!arg_i) {
                        continue;
                    }
                    const auto it{word_tag.find(arg_i)};
                    if (it == word_tag.end()) {
                        continue;
                    }
                    const u32 aw{it->second};
                    if (is_fp_cons) {
                        has_fp_consumer[aw] = true;
                    }
                    if (is_mul_churn) {
                        is_prng_churn[aw] = true;
                    } else if (op == IR::Opcode::BitwiseXor32 && n == 2) {
                        const IR::Value other{inst.Arg(1U - i).Resolve()};
                        if (!other.IsImmediate() ||
                            (other.U32() != 0x80000000U && other.U32() != 0xFFFFFFFFU)) {
                            is_prng_churn[aw] = true;
                        }
                    }
                    if (!prop_w) {
                        prop_w = aw;
                    }
                }
                if (prop_w) {
                    switch (op) {
                    case IR::Opcode::IAdd32:
                    case IR::Opcode::ISub32:
                    case IR::Opcode::ShiftLeftLogical32:
                    case IR::Opcode::ShiftRightLogical32:
                    case IR::Opcode::ShiftRightArithmetic32:
                    case IR::Opcode::BitwiseAnd32:
                    case IR::Opcode::BitFieldUExtract:
                    case IR::Opcode::BitFieldSExtract:
                        word_tag[&inst] = *prop_w;
                        break;
                    default:
                        break;
                    }
                }
            }
        };
        if (!program.post_order_blocks.empty()) {
            for (auto it = program.post_order_blocks.rbegin();
                 it != program.post_order_blocks.rend(); ++it) {
                walk_block(*it);
            }
        } else {
            for (const IR::Block* const block : program.blocks) {
                walk_block(block);
            }
        }
    }

    std::unordered_map<const IR::Inst*, C3SliceState> memo;
    std::vector<u16> offsets;

    const auto push_word = [&](u32 word_off) -> bool {
        if (word_off >= 4096U) {
            return false;
        }
        offsets.push_back(static_cast<u16>(word_off));
        return true;
    };

    auto slice_value = [&](auto& self, const IR::Value& raw, int depth) -> C3SliceState {
        const IR::Value v{raw.Resolve()};
        if (v.IsImmediate()) {
            return {2, true, false};
        }
        if (depth > 32) {
            return {2, false, false};
        }
        const IR::Inst* const inst{v.TryInstRecursive()};
        if (!inst) {
            return {2, false, false};
        }
        if (const auto it = memo.find(inst); it != memo.end()) {
            if (it->second.mark == 1) {
                return {2, false, false};
            }
            return it->second;
        }
        memo[inst] = C3SliceState{1, false, false};
        C3SliceState out{2, false, false};
        const IR::Opcode op{inst->GetOpcode()};
        if (v2) {
            u32 w{};
            if (try_c3_scalar_word(inst, &w)) {
                if (!is_prng_churn[w]) {
                    out = {2, true, true};
                } else {
                    out = {2, false, false};
                }
                memo[inst] = out;
                return out;
            }
            switch (op) {
            case IR::Opcode::GetCbufU8:
            case IR::Opcode::GetCbufS8:
            case IR::Opcode::GetCbufU16:
            case IR::Opcode::GetCbufS16:
            case IR::Opcode::GetCbufU32:
            case IR::Opcode::GetCbufF32:
            case IR::Opcode::GetCbufU32x2:
            case IR::Opcode::GetCbufU32x4:
                out = {2, false, false};
                break;
            case IR::Opcode::CompositeExtractU32x2:
            case IR::Opcode::CompositeExtractU32x4: {
                const IR::Value vec{inst->Arg(0).Resolve()};
                const IR::Value lane_v{inst->Arg(1).Resolve()};
                if (lane_v.IsImmediate()) {
                    const u32 lane{lane_v.U32()};
                    if (const IR::Inst* const vi = vec.TryInstRecursive()) {
                        const IR::Opcode vop{vi->GetOpcode()};
                        if ((vop == IR::Opcode::CompositeConstructU32x2 && lane < 2U) ||
                            (vop == IR::Opcode::CompositeConstructU32x4 && lane < 4U)) {
                            out = self(self, vi->Arg(lane), depth + 1);
                            break;
                        }
                    }
                }
                break;
            }
            default:
                if (IsC3AllowedSliceOp(op)) {
                    const size_t n{inst->NumArgs()};
                    bool all_pure{true};
                    bool any_c3{false};
                    for (size_t i = 0; i < n; ++i) {
                        const C3SliceState sub{self(self, inst->Arg(i), depth + 1)};
                        all_pure &= sub.pure_c3;
                        any_c3 |= sub.has_c3;
                    }
                    out.pure_c3 = all_pure && any_c3;
                    out.has_c3 = any_c3;
                }
                break;
            }
        } else {
            switch (op) {
            case IR::Opcode::GetCbufU8:
            case IR::Opcode::GetCbufS8:
            case IR::Opcode::GetCbufU16:
            case IR::Opcode::GetCbufS16:
            case IR::Opcode::GetCbufU32:
            case IR::Opcode::GetCbufF32: {
                const u32 cidx{inst->Arg(0).Resolve().U32()};
                const u32 byte_off{inst->Arg(1).Resolve().U32()};
                if (cidx == 3U && push_word(byte_off & ~3U)) {
                    out.pure_c3 = true;
                    out.has_c3 = true;
                }
                break;
            }
            case IR::Opcode::CompositeExtractU32x2:
            case IR::Opcode::CompositeExtractU32x4: {
                const IR::Value vec{inst->Arg(0).Resolve()};
                const IR::Value lane_v{inst->Arg(1).Resolve()};
                if (lane_v.IsImmediate()) {
                    const u32 lane{lane_v.U32()};
                    if (const IR::Inst* const vi = vec.TryInstRecursive()) {
                        const IR::Opcode vop{vi->GetOpcode()};
                        if ((vop == IR::Opcode::GetCbufU32x2 && lane < 2U) ||
                            (vop == IR::Opcode::GetCbufU32x4 && lane < 4U)) {
                            const u32 cidx{vi->Arg(0).Resolve().U32()};
                            const u32 base_off{vi->Arg(1).Resolve().U32()};
                            if (cidx == 3U && push_word((base_off + lane * 4U) & ~3U)) {
                                out.pure_c3 = true;
                                out.has_c3 = true;
                            }
                            break;
                        }
                        if ((vop == IR::Opcode::CompositeConstructU32x2 && lane < 2U) ||
                            (vop == IR::Opcode::CompositeConstructU32x4 && lane < 4U)) {
                            out = self(self, vi->Arg(lane), depth + 1);
                            break;
                        }
                    }
                }
                break;
            }
            default:
                if (IsC3AllowedSliceOp(op)) {
                    const size_t n{inst->NumArgs()};
                    bool all_pure{true};
                    bool any_c3{false};
                    for (size_t i = 0; i < n; ++i) {
                        const C3SliceState sub{self(self, inst->Arg(i), depth + 1)};
                        all_pure &= sub.pure_c3;
                        any_c3 |= sub.has_c3;
                    }
                    out.pure_c3 = all_pure && any_c3;
                    out.has_c3 = any_c3;
                }
                break;
            }
        }
        memo[inst] = out;
        return out;
    };

    const auto collect_pure_words = [&](const IR::Value& root, std::vector<u16>& out_offsets) {
        std::unordered_set<const IR::Inst*> visited;
        auto rec = [&](auto& self, const IR::Value& val) -> void {
            const IR::Value rv{val.Resolve()};
            if (rv.IsImmediate()) {
                return;
            }
            const IR::Inst* const inst{rv.TryInstRecursive()};
            if (!inst || !visited.insert(inst).second) {
                return;
            }
            const auto it{memo.find(inst)};
            if (it == memo.end() || !it->second.pure_c3 || !it->second.has_c3) {
                return;
            }
            u32 w{};
            if (try_c3_scalar_word(inst, &w)) {
                out_offsets.push_back(static_cast<u16>(w));
                return;
            }
            const IR::Opcode op{inst->GetOpcode()};
            if (op == IR::Opcode::CompositeExtractU32x2 || op == IR::Opcode::CompositeExtractU32x4) {
                const IR::Value vec{inst->Arg(0).Resolve()};
                const IR::Value lane_v{inst->Arg(1).Resolve()};
                if (lane_v.IsImmediate()) {
                    const u32 lane{lane_v.U32()};
                    if (const IR::Inst* const vi = vec.TryInstRecursive()) {
                        const IR::Opcode vop{vi->GetOpcode()};
                        if ((vop == IR::Opcode::CompositeConstructU32x2 && lane < 2U) ||
                            (vop == IR::Opcode::CompositeConstructU32x4 && lane < 4U)) {
                            self(self, vi->Arg(lane));
                        }
                    }
                }
                return;
            }
            const size_t n{inst->NumArgs()};
            for (size_t i = 0; i < n; ++i) {
                self(self, inst->Arg(i));
            }
        };
        rec(rec, root);
    };

    const auto is_comparison_op = [](IR::Opcode op) -> bool {
        if (IsC3AllowedFpCompare(op)) {
            return true;
        }
        switch (op) {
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
            return true;
        default:
            return false;
        }
    };

    auto has_pure_c3_gate = [&](auto& self, const IR::Value& cond) -> bool {
        const C3SliceState st{slice_value(slice_value, cond, 0)};
        if (st.pure_c3 && st.has_c3) {
            if (v2) {
                collect_pure_words(cond, offsets);
            }
            return true;
        }
        if (!st.has_c3) {
            return false;
        }
        const IR::Inst* const ci{cond.Resolve().TryInstRecursive()};
        if (!ci) {
            return false;
        }
        const IR::Opcode cop{ci->GetOpcode()};
        if (v2) {
            if (cop == IR::Opcode::ConditionRef || cop == IR::Opcode::LogicalNot) {
                return self(self, ci->Arg(0));
            }
            if (cop == IR::Opcode::LogicalAnd || cop == IR::Opcode::LogicalOr) {
                const bool lhs_pure{self(self, ci->Arg(0))};
                const bool rhs_pure{self(self, ci->Arg(1))};
                return lhs_pure || rhs_pure;
            }
            if (is_comparison_op(cop) && ci->NumArgs() == 2) {
                const C3SliceState lhs{slice_value(slice_value, ci->Arg(0), 0)};
                const C3SliceState rhs{slice_value(slice_value, ci->Arg(1), 0)};
                bool found{false};
                if (lhs.pure_c3 && lhs.has_c3) {
                    collect_pure_words(ci->Arg(0), offsets);
                    found = true;
                }
                if (rhs.pure_c3 && rhs.has_c3) {
                    collect_pure_words(ci->Arg(1), offsets);
                    found = true;
                }
                return found;
            }
            return false;
        }
        // Handle LogicalAnd / LogicalOr combining a pure-c3 flag with runtime thread bounds.
        if (cop != IR::Opcode::LogicalAnd && cop != IR::Opcode::LogicalOr) {
            return false;
        }
        const C3SliceState lhs{slice_value(slice_value, ci->Arg(0), 0)};
        const C3SliceState rhs{slice_value(slice_value, ci->Arg(1), 0)};
        return (lhs.pure_c3 && lhs.has_c3) || (rhs.pure_c3 && rhs.has_c3);
    };

    u32 foldable_ifs{0U};
    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::If:
            if (has_pure_c3_gate(has_pure_c3_gate, node.data.if_node.cond)) {
                ++foldable_ifs;
            }
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            if (has_pure_c3_gate(has_pure_c3_gate, node.data.repeat.cond)) {
                ++foldable_ifs;
            }
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            if (has_pure_c3_gate(has_pure_c3_gate, node.data.break_node.cond)) {
                ++foldable_ifs;
            }
            break;
        default:
            break;
        }
    }

    u32 foldable_selects{0U};
    for (const IR::Block* const block : blk_list) {
        for (const IR::Inst& inst : block->Instructions()) {
            switch (inst.GetOpcode()) {
            case IR::Opcode::SelectU1:
            case IR::Opcode::SelectU8:
            case IR::Opcode::SelectU16:
            case IR::Opcode::SelectU32:
            case IR::Opcode::SelectU64:
            case IR::Opcode::SelectF16:
            case IR::Opcode::SelectF32:
            case IR::Opcode::SelectF64:
                if (has_pure_c3_gate(has_pure_c3_gate, inst.Arg(0))) {
                    ++foldable_selects;
                }
                break;
            default:
                break;
            }
        }
    }

    if (offsets.empty() ||
        (v2 ? (foldable_ifs == 0U && foldable_selects < 16U)
            : (foldable_ifs < 4U && foldable_selects < 16U))) {
        return;
    }
    std::sort(offsets.begin(), offsets.end());
    offsets.erase(std::unique(offsets.begin(), offsets.end()), offsets.end());
    const size_t max_offsets{v2 ? program.info.c3_gate_offsets.size() : size_t{32U}};
    if (offsets.empty() || offsets.size() > max_offsets) {
        return;
    }
    u64 zero_only_mask{0ULL};
    for (size_t i = 0; i < offsets.size(); ++i) {
        program.info.c3_gate_offsets[i] = offsets[i];
        if (v2 && has_fp_consumer[offsets[i]]) {
            zero_only_mask |= (1ULL << i);
        }
    }
    program.info.c3_zero_only_mask = zero_only_mask;
    program.info.num_c3_gate_offsets = static_cast<u8>(offsets.size());
    program.info.c3_spec_eligible = true;
}
} // Anonymous namespace

IR::Program TranslateProgram(ObjectPool<IR::Inst>& inst_pool, ObjectPool<IR::Block>& block_pool,
                             Environment& env, Flow::CFG& cfg, const HostTranslateInfo& host_info,
                             std::span<const std::pair<u16, u32>> c3_spec_words) {
    HostTranslateInfo normalized_host_info{host_info};
    normalized_host_info.ApplyDescriptorLimitPolicy();

    IR::Program program;
    program.syntax_list = BuildASL(inst_pool, block_pool, env, cfg, normalized_host_info);
    program.blocks = GenerateBlocks(program.syntax_list);
    program.post_order_blocks = PostOrder(program.syntax_list.front());
    program.stage = env.ShaderStage();
    program.local_memory_size = env.LocalMemorySize();
    switch (program.stage) {
    case Stage::TessellationControl: {
        const ProgramHeader& sph{env.SPH()};
        program.invocations = sph.common2.threads_per_input_primitive;
        break;
    }
    case Stage::Geometry: {
        const ProgramHeader& sph{env.SPH()};
        program.output_topology = sph.common3.output_topology;
        program.output_vertices = sph.common4.max_output_vertices;
        program.invocations = sph.common2.threads_per_input_primitive;
        program.is_geometry_passthrough = sph.common0.geometry_passthrough != 0;
        if (program.is_geometry_passthrough) {
            const auto& mask{env.GpPassthroughMask()};
            for (size_t i = 0; i < mask.size() * 32; ++i) {
                program.info.passthrough.mask[i] = ((mask[i / 32] >> (i % 32)) & 1) == 0;
            }

            if (!normalized_host_info.support_geometry_shader_passthrough) {
                program.output_vertices = GetOutputTopologyVertices(program.output_topology);
                LowerGeometryPassthrough(program, normalized_host_info);
            }
        }
        break;
    }
    case Stage::Compute:
        program.workgroup_size = env.WorkgroupSize();
        program.shared_memory_size = env.SharedMemorySize();
        break;
    case Stage::Task:
    case Stage::Mesh: {
        // SET_MESH_SHADER_A: topology 3:0, max vertex 12:4, max primitive 22:13;
        // SET_MESH_SHADER_B: mesh threads 25:20; SET_MESH_INIT_SHADER: task threads 5:0, local
        // buffer lines 20:12, lines passed to the mesh stage 30:22 (lines are 128 bytes).
        const auto& registers{env.MeshRegisters()};
        const u32 shader_a{registers[0]}, shader_b{registers[1]}, init{registers[2]};
        const u32 lines{(std::max)((init >> 12) & 0x1ff, (init >> 22) & 0x1ff)};
        program.mesh.payload_words = (std::max)(lines, 1U) * 32;
        program.mesh.topology = shader_a & 0xf;
        program.mesh.max_vertices = (shader_a >> 4) & 0x1ff;
        program.mesh.max_primitives = (shader_a >> 13) & 0x3ff;
        const u32 threads{program.stage == Stage::Task ? init & 0x3f : (shader_b >> 20) & 0x3f};
        program.workgroup_size = {(std::max)(threads, 1U), 1, 1};
        if (program.stage == Stage::Mesh) {
            if (program.mesh.topology != 4 && program.mesh.topology != 1 &&
                program.mesh.topology != 0) {   // (GL's numbers: 0 points, 1 lines, 4 triangles)
                throw NotImplementedException("Mesh output topology {} (SET_MESH_SHADER_A {:#010x})",
                                              program.mesh.topology, shader_a);
            }
            AddMeshLines(env.SPH(), program.mesh.vertex_lines);
            AddMeshLines(env.MeshPrimitiveHeader(), program.mesh.primitive_lines);
        }
        break;
    }
    default:
        break;
    }
    RemoveUnreachableBlocks(program);

    // Replace instructions before the SSA rewrite
    if (!normalized_host_info.support_float64) {
        Optimization::LowerFp64ToFp32(program);
    }
    if (!normalized_host_info.support_float16) {
        Optimization::LowerFp16ToFp32(program);
    }
    if (!normalized_host_info.support_int64) {
        Optimization::LowerInt64ToInt32(program);
    }
    if (!normalized_host_info.support_conditional_barrier) {
        Optimization::ConditionalBarrierPass(program);
    }
    Optimization::SsaRewritePass(program);

    Optimization::ConstantPropagationPass(env, program, false, c3_spec_words);
    if (Optimization::PruneConstantIfsPass(program)) {
        Optimization::ConstantPropagationPass(env, program, false, c3_spec_words);
        Optimization::IdentityRemovalPass(program);
        Optimization::DeadCodeEliminationPass(program);
    }

    Optimization::PositionPass(env, program);
    Optimization::BlitConstantsPass(env, program);

    Optimization::GlobalMemoryToStorageBufferPass(env, program, normalized_host_info);
    Optimization::GeometryCompactionPass(program, normalized_host_info);
    Optimization::TexturePass(env, program, normalized_host_info);

    if (Settings::values.resolution_info.active) {
        Optimization::RescalingPass(program);
    }
    Optimization::IdentityRemovalPass(program);
    static const bool enable_fold_carry_add{[] {
        const char* const e{std::getenv("RX_VK_FOLD_CARRY_ADD")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    const bool fold_carry_add{normalized_host_info.support_int64 && enable_fold_carry_add};
    if (W66IrOptEnabled()) {
        Optimization::DeadCodeEliminationPass(program);
    }
    Optimization::ConstantPropagationPass(env, program, fold_carry_add, c3_spec_words);
    if (Optimization::PruneConstantIfsPass(program)) {
        Optimization::ConstantPropagationPass(env, program, fold_carry_add, c3_spec_words);
        Optimization::IdentityRemovalPass(program);
        Optimization::DeadCodeEliminationPass(program);
    }
    static const bool enable_licm{[] {
        const char* const e{std::getenv("RX_VK_LICM")};
        return !e || e[0] != '0';
    }()};
    if (enable_licm) {
        Optimization::LoopInvariantCodeMotionPass(program);
    }
    Optimization::CommonSubexpressionEliminationPass(program);
    Optimization::LocalMemoryOptPass(program);
    Optimization::ConstantPropagationPass(env, program, fold_carry_add, c3_spec_words);
    Optimization::IdentityRemovalPass(program);
    Optimization::DeadCodeEliminationPass(program);
    if (Optimization::PruneConstantIfsPass(program)) {
        Optimization::ConstantPropagationPass(env, program, fold_carry_add, c3_spec_words);
        Optimization::IdentityRemovalPass(program);
        Optimization::DeadCodeEliminationPass(program);
    }
    Optimization::IfConversionPass(program);
    if (Shader::W69BbMergeEnabled()) {
        Optimization::LinearBlockMergePass(program);
    }
    Optimization::IdentityRemovalPass(program);
    Optimization::DeadCodeEliminationPass(program);
    if (Shader::W86FsPhiSinkHoistEnabled() && program.stage == Stage::Fragment) {
        Optimization::PeelLoopInvariantPhisPass(program);
    }
    if (Shader::W69PostCpCseEnabled() || Shader::W72PhiCycleEnabled() ||
        Shader::W72SelectF32Enabled() || Shader::W73PruneConstIfEnabled() ||
        Shader::W73CoalesceMemEnabled() || Shader::W78ComputeMeshOptEnabled() ||
        Shader::W98FpSignSelectUnwrapEnabled() ||
        !c3_spec_words.empty()) {
        Optimization::ConstantPropagationPass(env, program, fold_carry_add, c3_spec_words);
        if (Optimization::PruneConstantIfsPass(program)) {
            Optimization::ConstantPropagationPass(env, program, fold_carry_add, c3_spec_words);
            Optimization::IdentityRemovalPass(program);
            Optimization::DeadCodeEliminationPass(program);
            if (Shader::W69BbMergeEnabled()) {
                Optimization::LinearBlockMergePass(program);
            }
        }
        Optimization::CommonSubexpressionEliminationPass(program);
        Optimization::IdentityRemovalPass(program);
        Optimization::DeadCodeEliminationPass(program);
    }
    if (Optimization::CoalesceMemoryPass(program)) {
        Optimization::IdentityRemovalPass(program);
        Optimization::DeadCodeEliminationPass(program);
    }
    if ((Shader::W89DepthMdiUnblockEnabled() || Shader::W91VsUboWakeEnabled()) &&
        (program.stage == Stage::VertexA || program.stage == Stage::VertexB) &&
        Optimization::CoalesceScalarCbufVec4Pass(program)) {
        Optimization::IdentityRemovalPass(program);
        Optimization::DeadCodeEliminationPass(program);
    }
    if ((Shader::W86FsPhiSinkHoistEnabled() || Shader::W88GuardedLoopOptEnabled()) &&
        program.stage == Stage::Fragment) {
        if (Shader::W86FsPhiSinkHoistEnabled()) {
            Optimization::PeelLoopInvariantPhisPass(program);
        }
        Optimization::HoistPostLoopInvariantImplicitSamplesPass(program);
    }
    if ((Shader::W82FragVgprOptEnabled() || Shader::W86FsPhiSinkHoistEnabled() ||
         Shader::W88GuardedLoopOptEnabled()) &&
        program.stage == Stage::Fragment) {
        Optimization::PostLoopSinkPass(program);
    }
    if ((Shader::W82TexPrefetchOptEnabled() || Shader::W86FsPhiSinkHoistEnabled() ||
         Shader::W88GuardedLoopOptEnabled()) &&
        program.stage == Stage::Fragment) {
        Optimization::HoistFragmentDirectUvSamplesPass(program);
    }
    if (Shader::W88GuardedLoopOptEnabled() && program.stage == Stage::Fragment) {
        Optimization::MergeSameCondIfPass(program);
    }
    if (Shader::W82VgprCsGmRematEnabled()) {
        Optimization::RematerializeCrossBlockCheapAluPass(program);
    }
    const bool run_vs_sched{
        (W75VsSchedEnabled() || Shader::W82VgprSchedV2Enabled()) &&
        (program.stage == Stage::VertexA || program.stage == Stage::VertexB)};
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
    const bool run_cs_mesh_sched{
        !w94_high_phi_cs &&
        (W78ComputeMeshOptEnabled() || Shader::W82VgprSchedV2Enabled()) &&
        (program.stage == Stage::Compute || program.stage == Stage::Mesh ||
         program.stage == Stage::Task)};
    const bool run_fs_sched{
        (Shader::W82FragVgprOptEnabled() || Shader::W82VgprSchedV2Enabled()) &&
        program.stage == Stage::Fragment};
    if (run_vs_sched || run_cs_mesh_sched || run_fs_sched) {
        Optimization::RegisterPressureSchedulePass(program);
    }
    if (Shader::W84cCsLoadPrefetchEnabled() &&
        (program.stage == Stage::Compute || program.stage == Stage::Mesh)) {
        Optimization::BatchCsMeshMemoryLoadsPass(program);
    }
    TightenOutputVertices(program);
    if (program.stage == Stage::Compute && c3_spec_words.empty() && Shader::W73C3SpecEnabled()) {
        CollectC3GateWords(program);
    }
    if (Settings::values.renderer_debug) {
        Optimization::VerificationPass(program);
    }
    Optimization::CollectShaderInfoPass(env, program);
    program.info.is_task = program.stage == Stage::Task;
    program.info.is_mesh = program.stage == Stage::Mesh;
    if (program.stage == Stage::Mesh) {
        // Its outputs come from the stage buffer lines, not attribute stores; the next stage
        // reads what they name.
        for (const u32 line : program.mesh.vertex_lines) {
            program.info.stores.Set(static_cast<IR::Attribute>(line), true);
        }
        for (const u32 line : program.mesh.primitive_lines) {
            program.info.stores.Set(static_cast<IR::Attribute>(line), true);
        }
    }
    Optimization::LayerPass(program, normalized_host_info);
    Optimization::VendorWorkaroundPass(program);

    CollectInterpolationInfo(env, program);
    AddNVNStorageBuffers(program);
    AddGlobalTables(program);   // (claysong: after the NVN ones, which the fallbacks index as they come)
    return program;
}

IR::Program MergeDualVertexPrograms(IR::Program& vertex_a, IR::Program& vertex_b,
                                    Environment& env_vertex_b) {
    IR::Program result{};
    Optimization::VertexATransformPass(vertex_a);
    Optimization::VertexBTransformPass(vertex_b);
    for (const auto& term : vertex_a.syntax_list) {
        if (term.type != IR::AbstractSyntaxNode::Type::Return) {
            result.syntax_list.push_back(term);
        }
    }
    result.syntax_list.insert(result.syntax_list.end(), vertex_b.syntax_list.begin(),
                              vertex_b.syntax_list.end());
    result.blocks = GenerateBlocks(result.syntax_list);
    result.post_order_blocks = vertex_b.post_order_blocks;
    for (const auto& block : vertex_a.post_order_blocks) {
        result.post_order_blocks.push_back(block);
    }
    result.stage = Stage::VertexB;
    result.info = vertex_a.info;
    result.local_memory_size = (std::max)(vertex_a.local_memory_size, vertex_b.local_memory_size);
    result.info.loads.mask |= vertex_b.info.loads.mask;
    result.info.stores.mask |= vertex_b.info.stores.mask;

    Optimization::JoinTextureInfo(result.info, vertex_b.info);
    Optimization::JoinStorageInfo(result.info, vertex_b.info);
    Optimization::DeadCodeEliminationPass(result);
    if (Settings::values.renderer_debug) {
        Optimization::VerificationPass(result);
    }
    Optimization::CollectShaderInfoPass(env_vertex_b, result);
    return result;
}

void ConvertLegacyToGeneric(IR::Program& program, const Shader::RuntimeInfo& runtime_info) {
    auto& stores = program.info.stores;
    if (stores.Legacy()) {
        std::queue<IR::Attribute> unused_output_generics{};
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            if (!stores.Generic(index)) {
                unused_output_generics.push(IR::Attribute::Generic0X + index * 4);
            }
        }
        program.info.legacy_stores_mapping =
            GenerateLegacyToGenericMappings(stores, unused_output_generics, {});
        for (IR::Block* const block : program.post_order_blocks) {
            for (IR::Inst& inst : block->Instructions()) {
                switch (inst.GetOpcode()) {
                case IR::Opcode::SetAttribute: {
                    const auto attr = inst.Arg(0).Attribute();
                    if (IsLegacyAttribute(attr)) {
                        stores.Set(program.info.legacy_stores_mapping[attr], true);
                        inst.SetArg(0, Shader::IR::Value(program.info.legacy_stores_mapping[attr]));
                    }
                    break;
                }
                default:
                    break;
                }
            }
        }
    }

    auto& loads = program.info.loads;
    if (loads.Legacy()) {
        std::queue<IR::Attribute> unused_input_generics{};
        for (size_t index = 0; index < IR::NUM_GENERICS; ++index) {
            const AttributeType input_type{runtime_info.generic_input_types[index]};
            if (!runtime_info.previous_stage_stores.Generic(index) || !loads.Generic(index) ||
                input_type == AttributeType::Disabled) {
                unused_input_generics.push(IR::Attribute::Generic0X + index * 4);
            }
        }
        auto mappings = GenerateLegacyToGenericMappings(
            loads, unused_input_generics, runtime_info.previous_stage_legacy_stores_mapping);
        for (IR::Block* const block : program.post_order_blocks) {
            for (IR::Inst& inst : block->Instructions()) {
                switch (inst.GetOpcode()) {
                case IR::Opcode::GetAttribute: {
                    const auto attr = inst.Arg(0).Attribute();
                    if (IsLegacyAttribute(attr)) {
                        loads.Set(mappings[attr], true);
                        inst.SetArg(0, Shader::IR::Value(mappings[attr]));
                    }
                    break;
                }
                default:
                    break;
                }
            }
        }
    }
}

IR::Program GenerateGeometryPassthrough(ObjectPool<IR::Inst>& inst_pool,
                                        ObjectPool<IR::Block>& block_pool,
                                        const HostTranslateInfo& host_info,
                                        IR::Program& source_program,
                                        Shader::OutputTopology output_topology) {
    IR::Program program;
    program.stage = Stage::Geometry;
    program.output_topology = output_topology;
    program.output_vertices = GetOutputTopologyVertices(output_topology);

    program.is_geometry_passthrough = false;
    program.info.loads.mask = source_program.info.stores.mask;
    program.info.stores.mask = source_program.info.stores.mask;
    program.info.stores.Set(IR::Attribute::Layer, true);
    program.info.stores.Set(source_program.info.emulated_layer, false);

    IR::Block* current_block = block_pool.Create(inst_pool);
    auto& node{program.syntax_list.emplace_back()};
    node.type = IR::AbstractSyntaxNode::Type::Block;
    node.data.block = current_block;

    IR::IREmitter ir{*current_block};
    EmitGeometryPassthrough(ir, program, program.info.stores, true,
                            source_program.info.emulated_layer, std::nullopt);

    IR::Block* return_block{block_pool.Create(inst_pool)};
    IR::IREmitter{*return_block}.Epilogue();
    current_block->AddBranch(return_block);

    auto& merge{program.syntax_list.emplace_back()};
    merge.type = IR::AbstractSyntaxNode::Type::Block;
    merge.data.block = return_block;
    program.syntax_list.emplace_back().type = IR::AbstractSyntaxNode::Type::Return;

    program.blocks = GenerateBlocks(program.syntax_list);
    program.post_order_blocks = PostOrder(program.syntax_list.front());
    Optimization::SsaRewritePass(program);

    return program;
}

} // namespace Shader::Maxwell
