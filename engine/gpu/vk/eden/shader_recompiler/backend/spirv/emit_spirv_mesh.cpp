// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// Switch 2 (NVN) task and mesh programs. They talk to the hardware through the stage buffer
// (ISBE): a task program writes the number of mesh workgroups at byte 4 of its output region and
// its payload after it; each mesh workgroup reads that region (its own index at byte 0) and
// writes its vertices and primitives to an attribute region in groups of 32, one 32-word line per
// attribute, plus the primitive count and 8-bit vertex indices to a map region. Here the task's
// output region is the task payload, the mesh output regions live in workgroup memory, and the
// epilogue (reached by every invocation, see structured_control_flow.cpp) hands them to Vulkan.

#include <algorithm>
#include <array>
#include <bit>
#include <cstdlib>
#include <span>
#include <unordered_map>
#include <vector>

#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/mesh_isbe_line.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"
#include "shader_recompiler/profile.h"
#ifndef CLAYSONG_ENV_H   // (env_on: the switches' one rule)
#include "claysong_env.h"
#endif

namespace Shader::Backend::SPIRV {
namespace {
void Barrier(EmitContext& ctx) {
    if (ctx.mesh_attributes_global) {   // (claysong: the attribute region in device memory, its writes seen across the workgroup too)
        ctx.OpControlBarrier(ctx.Const(static_cast<u32>(spv::Scope::Workgroup)),
                             ctx.Const(static_cast<u32>(spv::Scope::Workgroup)),
                             ctx.Const(static_cast<u32>(spv::MemorySemanticsMask::AcquireRelease |
                                                        spv::MemorySemanticsMask::WorkgroupMemory |
                                                        spv::MemorySemanticsMask::UniformMemory)));
        return;
    }
    if (W62MeshOptEnabled() && ctx.MeshSingleSubgroupBroadcast()) {
        ctx.OpMemoryBarrier(ctx.Const(static_cast<u32>(spv::Scope::Subgroup)),
                            ctx.Const(static_cast<u32>(spv::MemorySemanticsMask::AcquireRelease |
                                                       spv::MemorySemanticsMask::WorkgroupMemory)));
        return;
    }
    ctx.OpControlBarrier(ctx.Const(static_cast<u32>(spv::Scope::Workgroup)),
                         ctx.Const(static_cast<u32>(spv::Scope::Workgroup)),
                         ctx.Const(static_cast<u32>(spv::MemorySemanticsMask::AcquireRelease |
                                                    spv::MemorySemanticsMask::WorkgroupMemory)));
}

Id LocalInvocation(EmitContext& ctx) {
    return ctx.OpCompositeExtract(ctx.U32[1], ctx.OpLoad(ctx.U32[3], ctx.local_invocation_id), 0U);
}

Id Clamped(EmitContext& ctx, Id index, u32 count) {
    return ctx.OpUMin(ctx.U32[1], index, ctx.Const(count - 1));
}

Id PushU64(EmitContext& ctx, u32 member);
Id PushU32(EmitContext& ctx, u32 member) {
    const Id pointer{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U32[1])};
    return ctx.OpLoad(ctx.U32[1], ctx.OpAccessChain(pointer, ctx.rescaling_push_constants, ctx.Const(member)));
}
Id WorkgroupId(EmitContext& ctx);
Id FallbackSlot(EmitContext& ctx);
Id BufferWordAt(EmitContext& ctx, Id base, Id word);
Id BufferWord(EmitContext& ctx, u32 member, Id word);

Id PayloadWord(EmitContext& ctx, Id index) {
    if (ctx.mesh_fallback && ctx.stage == Stage::Mesh && ctx.runtime_info.mesh_fallback_task) {
        // (the task wrote it out: the mesh workgroups are a later dispatch, and read their task workgroup's payload, a slot
        // being task workgroup * threads + its index in the task; base hoisted once in EmitMeshPrologue)
        const Id off{ctx.OpShiftLeftLogical(ctx.U32[1], Clamped(ctx, index, ctx.mesh_info.payload_words), ctx.Const(2U))};
        return ctx.MeshFallbackWordRO(ctx.OpIAdd(ctx.U64, ctx.mesh_fallback_payload_base, ctx.OpUConvert(ctx.U64, off)));
    }
    return ctx.OpAccessChain(ctx.mesh_payload_u32, ctx.mesh_payload,
                             Clamped(ctx, index, ctx.mesh_info.payload_words));
}

Id SharedWord(EmitContext& ctx, Id array, Id index) {
    return ctx.OpAccessChain(ctx.mesh_shared_u32, array,
                             ctx.OpShiftRightLogical(ctx.U32[1], index, ctx.Const(2U)),
                             ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(3U)));
}

Id LoadMapByte(EmitContext& ctx, Id byte_addr) {
    if (ctx.mesh_map_packed) {
        const Id word_idx{ctx.OpShiftRightLogical(ctx.U32[1], byte_addr, ctx.Const(2U))};
        const Id shift{ctx.OpShiftLeftLogical(
            ctx.U32[1], ctx.OpBitwiseAnd(ctx.U32[1], byte_addr, ctx.Const(3U)), ctx.Const(3U))};
        const Id word{
            ctx.OpLoad(ctx.U32[1], ctx.OpAccessChain(ctx.mesh_shared_u32, ctx.mesh_map, word_idx))};
        return ctx.OpBitwiseAnd(ctx.U32[1], ctx.OpShiftRightLogical(ctx.U32[1], word, shift),
                                ctx.Const(0xffU));
    }
    return ctx.OpLoad(ctx.U32[1], SharedWord(ctx, ctx.mesh_map, byte_addr));
}

Id LoadMap4Bytes(EmitContext& ctx, Id group_idx) {
    const Id word_idx{ctx.OpIAdd(ctx.U32[1], group_idx, ctx.Const(1U))};
    if (ctx.mesh_map_packed) {
        const Id word{
            ctx.OpLoad(ctx.U32[1], ctx.OpAccessChain(ctx.mesh_shared_u32, ctx.mesh_map, word_idx))};
        const Id b0{ctx.OpBitwiseAnd(ctx.U32[1], word, ctx.Const(0xffU))};
        const Id b1{ctx.OpBitFieldUExtract(ctx.U32[1], word, ctx.Const(8U), ctx.Const(8U))};
        const Id b2{ctx.OpBitFieldUExtract(ctx.U32[1], word, ctx.Const(16U), ctx.Const(8U))};
        const Id b3{ctx.OpShiftRightLogical(ctx.U32[1], word, ctx.Const(24U))};
        return ctx.OpCompositeConstruct(ctx.U32[4], b0, b1, b2, b3);
    }
    return ctx.OpLoad(ctx.U32[4], ctx.OpAccessChain(ctx.mesh_shared_u32x4, ctx.mesh_map, word_idx));
}

// Runs body under `if (condition)`.
template <typename Func>
void If(EmitContext& ctx, Id condition, Func&& body) {
    const Id then_label{ctx.OpLabel()};
    const Id merge_label{ctx.OpLabel()};
    ctx.OpSelectionMerge(merge_label, spv::SelectionControlMask::MaskNone);
    ctx.OpBranchConditional(condition, then_label, merge_label);
    ctx.AddLabel(then_label);
    body();
    ctx.OpBranch(merge_label);
    ctx.AddLabel(merge_label);
    ctx.SetCurrentSpirvBlock(merge_label);
}

// Copies the lines of element `index` (a vertex or a primitive) from the attribute region.
void CopyLines(EmitContext& ctx, Id index, u32 base, u32 num_lines,
               const std::vector<EmitContext::MeshLineTarget>& targets) {
    // Word of line 0: base + (index / 32) * num_lines * 32 + index % 32.
    const Id group{ctx.OpShiftRightLogical(ctx.U32[1], index, ctx.Const(5U))};
    const Id slot{ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(31U))};
    const Id first{ctx.OpIAdd(ctx.U32[1],
                              ctx.OpIMul(ctx.U32[1], group, ctx.Const(num_lines * 32)),
                              ctx.OpIAdd(ctx.U32[1], slot, ctx.Const(base)))};
    for (u32 line = 0; line < num_lines; ++line) {
        const EmitContext::MeshLineTarget& target{targets[line]};
        if (!Sirit::ValidId(target.variable)) {
            continue;
        }
        const Id word{ctx.OpLoad(
            ctx.U32[1],
            SharedWord(ctx, ctx.mesh_attributes, ctx.OpIAdd(ctx.U32[1], first, ctx.Const(line * 32))))};
        const Id value{target.is_float ? ctx.OpBitcast(ctx.F32[1], word) : word};
        const Id pointer_type{target.is_float ? ctx.output_f32 : ctx.output_u32};
        const Id pointer{target.element == ~0U
                             ? ctx.OpAccessChain(pointer_type, target.variable, index)
                             : ctx.OpAccessChain(pointer_type, target.variable, index,
                                                 ctx.Const(target.element))};
        ctx.OpStore(pointer, value);
    }
}

// OpenGL-style clip space: z = (z + w) / 2, from the stage buffer's position lines.
void ConvertDepth(EmitContext& ctx, Id vertex) {
    const auto& lines{ctx.mesh_info.vertex_lines};
    const auto z_line{std::ranges::find(lines, static_cast<u32>(IR::Attribute::PositionZ))};
    const auto w_line{std::ranges::find(lines, static_cast<u32>(IR::Attribute::PositionW))};
    if (z_line == lines.end() || w_line == lines.end()) {
        return;
    }
    const u32 num_lines{static_cast<u32>(lines.size())};
    const Id group{ctx.OpShiftRightLogical(ctx.U32[1], vertex, ctx.Const(5U))};
    const Id slot{ctx.OpBitwiseAnd(ctx.U32[1], vertex, ctx.Const(31U))};
    const Id first{ctx.OpIAdd(ctx.U32[1], ctx.OpIMul(ctx.U32[1], group, ctx.Const(num_lines * 32)),
                              slot)};
    const auto read = [&](auto line) {
        const u32 offset{static_cast<u32>(line - lines.begin()) * 32};
        return ctx.OpBitcast(ctx.F32[1],
                             ctx.OpLoad(ctx.U32[1], SharedWord(ctx, ctx.mesh_attributes,
                                                               ctx.OpIAdd(ctx.U32[1], first,
                                                                          ctx.Const(offset)))));
    };
    const Id z{ctx.OpFMul(ctx.F32[1], ctx.OpFAdd(ctx.F32[1], read(z_line), read(w_line)),
                          ctx.Const(0.5f))};
    ctx.OpStore(ctx.OpAccessChain(ctx.output_f32, ctx.output_position, vertex, ctx.Const(2U)), z);
}

/// (claysong) The fallback's records: one per primitive corner, its validity word and the stage buffer's vertex and
/// primitive lines. A mesh workgroup writes its workgroup index and a fixed number of records for it; the generated
/// vertex stage reads one record per vertex.
u32 FallbackRecordWords(const MeshInfo& mesh) {
    const u32 v_lines = mesh.fallback_lines_filtered
                            ? static_cast<u32>(mesh.fallback_vertex_lines.size())
                            : static_cast<u32>(mesh.vertex_lines.size());
    return 1 + v_lines + static_cast<u32>(mesh.primitive_lines.size());
}

Id PushU64(EmitContext& ctx, u32 member) {
    const Id pointer_type{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U64)};
    return ctx.OpLoad(
        ctx.U64, ctx.OpAccessChain(pointer_type, ctx.rescaling_push_constants, ctx.Const(member)));
}

/// The word at a device address.
Id BufferWordAt(EmitContext& ctx, Id base, Id word) {
    const Id address{
        ctx.OpIAdd(ctx.U64, base,
                   ctx.OpUConvert(ctx.U64, ctx.OpIMul(ctx.U32[1], word, ctx.Const(4U))))};
    return ctx.MeshFallbackWord(address);
}

/// The four words at a device address whose word number is a multiple of four (BC-1a's runs of four lines). (#1477 CS-1:
/// the declaration says 16 now, because both halves of the promise are made: the word arithmetic lands every vector access
/// at (base + 16k), and fallback_buffers_of() demands and checks 16-byte alignment on the records buffer's device address,
/// so the base is 16 too. The word accesses below keep their 4: the tail lines' addresses are not multiples of 16.)
Id BufferVecAt(EmitContext& ctx, Id base, Id word) {
    const Id address{
        ctx.OpIAdd(ctx.U64, base,
                   ctx.OpUConvert(ctx.U64, ctx.OpIMul(ctx.U32[1], word, ctx.Const(4U))))};
    return ctx.MeshFallbackVec4(address);
}

Id BufferWordAtRO(EmitContext& ctx, Id base, Id word) {
    const Id address{
        ctx.OpIAdd(ctx.U64, base,
                   ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], word, ctx.Const(2U))))};
    return ctx.MeshFallbackWordRO(address);
}

Id BufferVecAtRO(EmitContext& ctx, Id base, Id word) {
    const Id address{
        ctx.OpIAdd(ctx.U64, base,
                   ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], word, ctx.Const(2U))))};
    return ctx.MeshFallbackVec4RO(address);
}

Id LoadVec(EmitContext& ctx, Id pointer) {
    return ctx.OpLoad(ctx.U32[4], pointer, spv::MemoryAccessMask::Aligned, 16U);
}

void StoreVec(EmitContext& ctx, Id pointer, Id value) {
    ctx.OpStore(pointer, value, spv::MemoryAccessMask::Aligned, 16U);
}

/// The word at a pushed device address.
Id BufferWord(EmitContext& ctx, u32 member, Id word) {
    return BufferWordAt(ctx, PushU64(ctx, member), word);
}

/// A load and a store of such a word. (PhysicalStorageBuffer accesses must say their alignment: spirv-val rejects them
/// without it.) Workgroup words take the same, which is valid there too.
Id LoadWord(EmitContext& ctx, Id pointer) {
    return ctx.OpLoad(ctx.U32[1], pointer, spv::MemoryAccessMask::Aligned, 4U);
}

void StoreWord(EmitContext& ctx, Id pointer, Id value) {
    ctx.OpStore(pointer, value, spv::MemoryAccessMask::Aligned, 4U);
}

/// (claysong, mma_layout.h mesh_fallback_global_attributes) word `index` of the attribute region: in the workgroup's pool slot, or in
/// workgroup memory as before
Id LoadAttribute(EmitContext& ctx, Id index) {
    if (ctx.mesh_attributes_global) {
        return LoadWord(ctx, BufferWordAt(ctx, ctx.mesh_attribute_base, index));
    }
    return ctx.OpLoad(ctx.U32[1], SharedWord(ctx, ctx.mesh_attributes, index));
}

void StoreAttribute(EmitContext& ctx, Id index, Id value) {
    if (ctx.mesh_attributes_global) {
        StoreWord(ctx, BufferWordAt(ctx, ctx.mesh_attribute_base, index), value);
        return;
    }
    ctx.OpStore(SharedWord(ctx, ctx.mesh_attributes, index), value);
}

/// (the same) the pool's word `word`: 0 the ticket counter, 1 + slot the generation that may take that slot next
Id PoolWord(EmitContext& ctx, Id word) {
    const Id pool{ctx.MeshFallbackAttrPoolBase(PushU64(ctx, ctx.mesh_fallback_records_member_index))};
    return BufferWordAt(ctx, pool, word);
}

Id WorkgroupId(EmitContext& ctx) {
    if (ctx.mesh_pack2) {
        return ctx.mesh_pack2_wg_id;
    }
    return ctx.OpCompositeExtract(ctx.U32[1], ctx.OpLoad(ctx.U32[3], ctx.workgroup_id), 0U);
}

/// A fallback mesh workgroup's slot: the one its task's map gave it (EmitMeshPrologue), else its workgroup id
Id FallbackSlot(EmitContext& ctx) {
    return Sirit::ValidId(ctx.mesh_fallback_slot) ? ctx.mesh_fallback_slot : WorkgroupId(ctx);
}

/// Runs body once for each index invocation, invocation + threads, ... below count. (Unrolled: count and threads are
/// known here. A loop's index variable declared at the call, mid-function, was invalid SPIR-V: a function's OpVariables
/// must open its first block)
template <typename Func>
void Strided(EmitContext& ctx, u32 count, u32 threads, Id invocation, Func&& body) {
    for (u32 first = 0; first < count; first += std::max(threads, 1U)) {
        const Id index{first ? ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first)) : invocation};
        If(ctx, ctx.OpULessThan(ctx.U1, index, ctx.Const(count)), [&] { body(index); });
    }
}

/// The attribute region's index of line `line` (a value) for element `element` (a vertex or a primitive): base + (element / 32)
/// * num_lines * 32 + element % 32 + line * 32.
Id LineIndex(EmitContext& ctx, Id element, u32 base, u32 num_lines, Id line) {
    const Id group{ctx.OpShiftRightLogical(ctx.U32[1], element, ctx.Const(5U))};
    const Id slot{ctx.OpBitwiseAnd(ctx.U32[1], element, ctx.Const(31U))};
    const Id first{ctx.OpIAdd(
        ctx.U32[1], ctx.OpIMul(ctx.U32[1], group, ctx.Const(num_lines * 32)),
        ctx.OpIAdd(ctx.U32[1], slot, ctx.Const(base)))};
    return ctx.OpIAdd(ctx.U32[1], first, ctx.OpShiftLeftLogical(ctx.U32[1], line, ctx.Const(5U)));
}

/// (claysong) A loop that is not unrolled: body(index) for index = first, first + step, ... below end. var is a function variable
/// of the entry block (EmitMeshPrologue): one declared at the call, mid-function, is invalid SPIR-V
template <typename Func>
void Loop(EmitContext& ctx, Id var, Id first, Id end, u32 step, Func&& body) {
    ctx.OpStore(var, first);
    const Id header{ctx.OpLabel()}, block{ctx.OpLabel()}, next{ctx.OpLabel()}, done{ctx.OpLabel()};
    ctx.OpBranch(header);
    ctx.AddLabel(header);
    const Id at{ctx.OpLoad(ctx.U32[1], var)};
    const Id more{ctx.OpULessThan(ctx.U1, at, end)};   // (before the merge: it must be the branch's neighbour)
    ctx.OpLoopMerge(done, next, spv::LoopControlMask::DontUnroll);
    ctx.OpBranchConditional(more, block, done);
    ctx.AddLabel(block);
    body(at);
    ctx.OpBranch(next);
    ctx.AddLabel(next);
    ctx.OpStore(var, ctx.OpIAdd(ctx.U32[1], at, ctx.Const((std::max)(step, 1U))));
    ctx.OpBranch(header);
    ctx.AddLabel(done);
}

/// The Soa layout's records (MeshFallbackLayout): record k of the workgroup's, base + k, is corner k % corners of primitive
/// k / corners, its index byte at 4 + k. The threads take the records in turn, and each line's words are neighbours: line l of
/// record r at H + l * fit + r.
/// (claysong) Two loops, not unrolled: thread t takes records t, t + threads, ... below taken, and writes each one's lines in
/// turn, so at each step the threads write one line's neighbouring words, as the unrolled form did. Unrolled, a thread had a
/// store of its own for every line of every record it could take (348 for 126 primitives of 3 corners and 28 lines), which
/// Mesa's Intel compiler took minutes and gigabytes over, as it did the Aos form's (MeshFallbackEpilogue)
void WriteFallbackLines(EmitContext& ctx, Id base, Id taken, Id dyn_fit = Id{},
                        u32 hdr_words = MESH_FALLBACK_HEADER_WORDS) {
    const MeshInfo& mesh{ctx.mesh_info};
    const u32 corners{mesh.Corners()};
    const u32 words{FallbackRecordWords(mesh)};
    const u32 fit{MeshFallbackFit(words)};
    const Id stride_id{Sirit::ValidId(dyn_fit) ? dyn_fit : ctx.Const(fit)};
    const u32 orig_vertex_lines{static_cast<u32>(mesh.vertex_lines.size())};
    const u32 record_vertex_lines{mesh.fallback_lines_filtered
                                      ? static_cast<u32>(mesh.fallback_vertex_lines.size())
                                      : orig_vertex_lines};
    const u32 primitive_lines{static_cast<u32>(mesh.primitive_lines.size())};
    const Id records{PushU64(ctx, ctx.mesh_fallback_records_member_index)};
    const Id first{ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words), base)};   // (line 0 of record base)
    Loop(ctx, ctx.mesh_fallback_epilogue_word, LocalInvocation(ctx), taken, ctx.mesh_threads, [&](Id k) {
        // (an index byte the program left unwritten is held to the vertex count)
        const Id vertex{Clamped(ctx, LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], k, ctx.Const(4U))),
                                mesh.max_vertices)};
        const Id primitive{corners == 1 ? k : ctx.OpUDiv(ctx.U32[1], k, ctx.Const(corners))};
        const Id at{ctx.OpIAdd(ctx.U32[1], first, k)};
        if (mesh.fallback_lines_filtered && record_vertex_lines < orig_vertex_lines) {
            // (w90/w92) Filtered vertex lines with primitive lines: emit validity, live vertex lines, then primitive lines.
            const u32 isbe_v_lines{ctx.mesh_attributes_compacted ? record_vertex_lines : orig_vertex_lines};
            StoreWord(ctx, BufferWordAt(ctx, records, at), ctx.Const(1U));
            for (u32 rl = 0; rl < record_vertex_lines; ++rl) {
                const u32 src_line{ctx.mesh_attributes_compacted ? rl : mesh.fallback_vertex_lines[rl]};
                const Id v_idx{Clamped(ctx, LineIndex(ctx, vertex, 0, isbe_v_lines, ctx.Const(src_line)),
                                       ctx.mesh_attribute_words)};
                const Id v_val{LoadAttribute(ctx, v_idx)};
                StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], at, ctx.OpIMul(ctx.U32[1], ctx.Const(1U + rl), stride_id))),
                          v_val);
            }
            for (u32 pl = 0; pl < primitive_lines; ++pl) {
                const Id p_idx{Clamped(ctx, LineIndex(ctx, primitive, ctx.mesh_primitive_base, primitive_lines, ctx.Const(pl)),
                                       ctx.mesh_attribute_words)};
                const Id p_val{LoadAttribute(ctx, p_idx)};
                StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], at, ctx.OpIMul(ctx.U32[1], ctx.Const(1U + record_vertex_lines + pl), stride_id))),
                          p_val);
            }
            return;
        }
        Loop(ctx, ctx.mesh_fallback_epilogue_line, ctx.u32_zero_value, ctx.Const(words), 1, [&](Id word) {
            // (word 0 the validity, 1 .. orig_vertex_lines its vertex's lines, then its primitive's: one load, its index clamped into
            // the region, as word 0 and the lines of the other kind ask for one past it)
            const Id line{ctx.OpISub(ctx.U32[1], word, ctx.Const(1U))};
            const Id of_vertex{ctx.OpULessThan(ctx.U1, line, ctx.Const(orig_vertex_lines))};
            const Id vertex_index{LineIndex(ctx, vertex, 0, orig_vertex_lines, line)};
            const Id primitive_index{LineIndex(ctx, primitive, ctx.mesh_primitive_base, primitive_lines,
                                               ctx.OpISub(ctx.U32[1], line, ctx.Const(orig_vertex_lines)))};
            const Id index{Clamped(ctx, ctx.OpSelect(ctx.U32[1], of_vertex, vertex_index, primitive_index),
                                   ctx.mesh_attribute_words)};
            const Id line_value{LoadAttribute(ctx, index)};
            const Id value{ctx.OpSelect(ctx.U32[1], ctx.OpIEqual(ctx.U1, word, ctx.u32_zero_value), ctx.Const(1U), line_value)};
            StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], at, ctx.OpIMul(ctx.U32[1], word, stride_id))),
                      value);
        });
    });
}

/// (claysong #1477 BC-1a) the layout a program is laid out in: Packed4 where its records are only their vertex lines,
/// and Soa where Packed4 was asked but the program has per-primitive lines (its records have no fixed vertex part to
/// pack, and Soa's line columns are the wide form it can have). Both the mesh stage's epilogue and the generated vertex
/// stage ask this of the same program's MeshInfo, translated in one call, so a program's write and read cannot disagree;
/// asked Packed4 where it cannot apply, the translation is Soa's bytes, the same module the switch's own soa gives.

/// The Packed4 layout's records (#1477 BC-1a): record k of the workgroup's, base + k, is corner k % corners of primitive
/// k / corners, its index byte at 4 + k, exactly as the Soa one, but a record is its vertex lines alone (no validity word:
/// the draw's count is the records taken, and every one of them was written). The threads take the records in turn; the
/// lines go out in groups of four a record at a time, 16 bytes a store, and any remainder keeps Soa's line columns. Group
/// g's words of record r are at H + g * 4 * fit + r * 4 (a whole number of 16-byte units, H the header's 8); tail line
MeshFallbackLayout LaidOutLayout(const RuntimeInfo& rt, const MeshInfo& mesh) {
    const auto asked = static_cast<MeshFallbackLayout>(rt.mesh_fallback_layout);
    if (asked == MeshFallbackLayout::Packed4 || asked == MeshFallbackLayout::Indexed)
        return mesh.primitive_lines.empty() ? asked : MeshFallbackLayout::Soa;
    return asked;
}

u32 PackedRecordVertexLines(const MeshInfo& mesh) {
    return mesh.fallback_lines_filtered ? static_cast<u32>(mesh.fallback_vertex_lines.size())
                                        : static_cast<u32>(mesh.vertex_lines.size());
}

u32 PackedSourceLine(const MeshInfo& mesh, u32 record_line) {
    return mesh.fallback_lines_filtered ? mesh.fallback_vertex_lines[record_line] : record_line;
}

/// The Packed4 layout's records (#1477 BC-1a): record k of the workgroup's, base + k, is corner k % corners of primitive
/// k / corners, its index byte at 4 + k, exactly as the Soa one, but a record is its vertex lines alone (no validity word:
/// the draw's count is the records taken, and every one of them was written). The threads take the records in turn; the
/// lines go out in groups of four a record at a time, 16 bytes a store, and any remainder keeps Soa's line columns. Group
/// g's words of record r are at H + g * 4 * fit + r * 4 (a whole number of 16-byte units, H the header's 8); tail line
/// 4 * groups + t of record r at H + (4 * groups + t) * fit + r. fit = the area's words / V, so the area holds a few more
/// records than Soa's (its records hold no validity word); the allocator above holds base + taken within it. (Why the
/// groups: the hot programs' records are 21 to 26 lines, their lines read and written one word each; four at a time is
/// the widest access the layout can offer without an index buffer, which #906 measured as worth nothing.)
void WritePackedRecords(EmitContext& ctx, Id base, Id taken, Id dyn_fit = Id{},
                        u32 hdr_words = MESH_FALLBACK_HEADER_WORDS) {
    const MeshInfo& mesh{ctx.mesh_info};
    const u32 record_lines{PackedRecordVertexLines(mesh)};
    const u32 isbe_vertex_lines{ctx.mesh_attributes_compacted
                                    ? record_lines
                                    : static_cast<u32>(mesh.vertex_lines.size())};
    const u32 groups{record_lines / 4};
    const u32 tail{record_lines % 4};
    const u32 fit{MeshFallbackFitPacked4(record_lines)};
    const bool use_dyn{Sirit::ValidId(dyn_fit)};
    const Id records{PushU64(ctx, ctx.mesh_fallback_records_member_index)};
    Loop(ctx, ctx.mesh_fallback_epilogue_word, LocalInvocation(ctx), taken, ctx.mesh_threads, [&](Id k) {
        // (an index byte the program left unwritten is held to the vertex count; the record's primitive, for its lines,
        // which Packed4 programs have none of)
        const Id vertex{Clamped(ctx, LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], k, ctx.Const(4U))),
                                mesh.max_vertices)};
        // (the record's own number in the area, as the Soa one has it: the allocator's check above holds base + taken within
        // fit, so every record written here has room in both regions: the groups' words end at 4 * groups * fit and the
        // tail's at V * fit, the area's words)
        const Id record{ctx.OpIAdd(ctx.U32[1], base, k)};
        const Id v_group{ctx.OpShiftRightLogical(ctx.U32[1], vertex, ctx.Const(5U))};
        const Id v_slot{ctx.OpBitwiseAnd(ctx.U32[1], vertex, ctx.Const(31U))};
        const Id v_first{ctx.OpIAdd(ctx.U32[1],
                                    ctx.OpIMul(ctx.U32[1], v_group, ctx.Const(isbe_vertex_lines * 32)),
                                    v_slot)};
        const auto load_line = [&](u32 rec_line) {
            const u32 src_line{ctx.mesh_attributes_compacted ? rec_line : PackedSourceLine(mesh, rec_line)};
            return LoadAttribute(ctx, ctx.OpIAdd(ctx.U32[1], v_first, ctx.Const(src_line * 32)));
        };
        {
            for (u32 g = 0; g < groups; ++g) {
                const Id values{ctx.OpCompositeConstruct(
                    ctx.U32[4], load_line(4 * g), load_line(4 * g + 1), load_line(4 * g + 2), load_line(4 * g + 3))};
                const Id col_base{use_dyn
                                      ? ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words),
                                                   ctx.OpIMul(ctx.U32[1], dyn_fit, ctx.Const(g * 4)))
                                      : ctx.Const(hdr_words + g * 4 * fit)};
                StoreVec(ctx, BufferVecAt(ctx, records,
                                          ctx.OpIAdd(ctx.U32[1], col_base,
                                                     ctx.OpIMul(ctx.U32[1], record, ctx.Const(4U)))),
                         values);
            }
            // (the remainder's lines: Soa's columns, one word a store)
            for (u32 t = 0; t < tail; ++t) {
                const Id value{load_line(4 * groups + t)};
                const Id col_base{use_dyn
                                      ? ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words),
                                                   ctx.OpIMul(ctx.U32[1], dyn_fit, ctx.Const(4 * groups + t)))
                                      : ctx.Const(hdr_words + (4 * groups + t) * fit)};
                StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], col_base, record)),
                          value);
            }
        }
    });
}

bool FindPackedPositionLines(const MeshInfo& mesh, std::array<u32, 4>& pos_rl) {
    const u32 record_lines{PackedRecordVertexLines(mesh)};
    pos_rl.fill(~0U);
    for (u32 rl = 0; rl < record_lines; ++rl) {
        const u32 src_line{PackedSourceLine(mesh, rl)};
        if (src_line >= mesh.vertex_lines.size()) {
            continue;
        }
        const u32 raw{static_cast<u32>(mesh.vertex_lines[src_line])};
        if (raw >= static_cast<u32>(IR::Attribute::PositionX) &&
            raw <= static_cast<u32>(IR::Attribute::PositionW)) {
            pos_rl[raw - static_cast<u32>(IR::Attribute::PositionX)] = rl;
        }
    }
    return pos_rl[0] != ~0U && pos_rl[1] != ~0U && pos_rl[2] != ~0U && pos_rl[3] != ~0U;
}

/// mesh_clip_cull.h MeshClipCull::Outside, the same comparisons (its comment says why they are exact). `mode` is the header's
/// MESH_FALLBACK_CLIP_CULL_WORD: 0 culls nothing, 1 the exact test, 2 every triangle (the engagement check). No duplicate-index
/// test: a degenerate triangle draws its edges under a line polygon mode, and costs nothing under fill.
Id EmitTriangleClipCullTest(EmitContext& ctx, Id mode,
                            const std::array<Id, 4>& p0,
                            const std::array<Id, 4>& p1,
                            const std::array<Id, 4>& p2) {
    const auto all3 = [&](auto cmp) {
        return ctx.OpLogicalAnd(ctx.U1, cmp(p0), ctx.OpLogicalAnd(ctx.U1, cmp(p1), cmp(p2)));
    };
    const Id all_w_le0{all3([&](const std::array<Id, 4>& p) {
        return ctx.OpFOrdLessThanEqual(ctx.U1, p[3], ctx.f32_zero_value);
    })};
    const Id out_l{all3([&](const std::array<Id, 4>& p) {
        return ctx.OpFOrdLessThan(ctx.U1, p[0], ctx.OpFNegate(ctx.F32[1], p[3]));
    })};
    const Id out_r{all3([&](const std::array<Id, 4>& p) { return ctx.OpFOrdGreaterThan(ctx.U1, p[0], p[3]); })};
    const Id out_b{all3([&](const std::array<Id, 4>& p) {
        return ctx.OpFOrdLessThan(ctx.U1, p[1], ctx.OpFNegate(ctx.F32[1], p[3]));
    })};
    const Id out_t{all3([&](const std::array<Id, 4>& p) { return ctx.OpFOrdGreaterThan(ctx.U1, p[1], p[3]); })};
    const Id outside{ctx.OpLogicalOr(
        ctx.U1, all_w_le0,
        ctx.OpLogicalOr(ctx.U1, ctx.OpLogicalOr(ctx.U1, out_l, out_r), ctx.OpLogicalOr(ctx.U1, out_b, out_t)))};
    const Id exact{ctx.OpLogicalAnd(ctx.U1, ctx.OpIEqual(ctx.U1, mode, ctx.Const(1U)), outside)};
    return ctx.OpLogicalOr(ctx.U1, ctx.OpIEqual(ctx.U1, mode, ctx.Const(2U)), exact);
}

void EmitDirectOutClipCull(EmitContext& ctx) {
    if (!Shader::W112MeshClipCullEnabled() || !ctx.mesh_direct_alloc_emitted ||
        !Sirit::ValidId(ctx.mesh_fallback_epilogue_word)) {
        return;
    }
    const MeshInfo& mesh{ctx.mesh_info};
    if (mesh.Corners() != 3U) {
        return;
    }
    std::array<u32, 4> pos_rl{};
    if (!FindPackedPositionLines(mesh, pos_rl)) {
        return;
    }
    // (the host's live mode, MESH_FALLBACK_CLIP_CULL_WORD: one word of the header every workgroup of the draw reads, so the
    // branch is uniform and the barrier inside it is reached by the whole workgroup or by none of it)
    const Id mode{LoadWord(ctx, BufferWordAtRO(ctx, ctx.mesh_direct_records, ctx.Const(MESH_FALLBACK_CLIP_CULL_WORD)))};
    If(ctx, ctx.OpINotEqual(ctx.U1, mode, ctx.u32_zero_value), [&] {
    // Synchronize all lanes' direct-out vertex & index stores in records before triangle culling.
    ctx.OpControlBarrier(ctx.Const(static_cast<u32>(spv::Scope::Workgroup)),
                         ctx.Const(static_cast<u32>(spv::Scope::Device)),
                         ctx.Const(static_cast<u32>(spv::MemorySemanticsMask::AcquireRelease |
                                                    spv::MemorySemanticsMask::UniformMemory)));
    const Id valid_alloc{ctx.OpINotEqual(ctx.U1, ctx.mesh_direct_v_base, ctx.Const(0xFFFFFFFFU))};
    If(ctx, valid_alloc, [&] {
        const Id prim_count{ctx.OpUDiv(ctx.U32[1], ctx.mesh_direct_taken, ctx.Const(3U))};
        const Id records{ctx.mesh_direct_records};
        const bool tiered{ctx.profile.fb_tiered_arena};
        const u32 hdr_words{tiered ? MESH_FALLBACK_TIERED_HEADER_WORDS : MESH_FALLBACK_HEADER_WORDS};
        const u32 record_lines{PackedRecordVertexLines(mesh)};
        const bool aos_vtx{MeshFallbackAosVtxActive(true, record_lines)};
        const u32 aos_stride_words{MeshFallbackAosStrideWords(record_lines)};
        const u32 v_fit{MeshFallbackFitIndexed(record_lines)};
        const u32 groups{record_lines / 4U};
        const Id dyn_v_fit{(tiered && !aos_vtx)
                               ? LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VFIT_WORD)))
                               : ctx.Const(v_fit)};
        const Id dyn_vtx_off{tiered
                                 ? LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VTX_OFF_WORD)))
                                 : ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET)};
        const Id idx_first{ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words), ctx.mesh_direct_i_base)};
        const bool pos_vec4_fast{(pos_rl[0] % 4U == 0U) && pos_rl[1] == pos_rl[0] + 1U &&
                                 pos_rl[2] == pos_rl[0] + 2U && pos_rl[3] == pos_rl[0] + 3U &&
                                 (pos_rl[0] / 4U) < groups};
        const auto load_pos = [&](Id dst_v) -> std::array<Id, 4> {
            std::array<Id, 4> pos{};
            if (pos_vec4_fast) {
                const u32 g{pos_rl[0] / 4U};
                Id word{};
                if (aos_vtx) {
                    const Id v_base_word{ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                    ctx.OpIMul(ctx.U32[1], dst_v, ctx.Const(aos_stride_words)))};
                    word = g == 0U ? v_base_word : ctx.OpIAdd(ctx.U32[1], v_base_word, ctx.Const(g * 4U));
                } else {
                    const Id col_base{g == 0U ? dyn_vtx_off
                                              : ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                           ctx.OpIMul(ctx.U32[1], dyn_v_fit, ctx.Const(g * 4U)))};
                    word = ctx.OpIAdd(ctx.U32[1], col_base, ctx.OpShiftLeftLogical(ctx.U32[1], dst_v, ctx.Const(2U)));
                }
                const Id v4{LoadVec(ctx, BufferVecAt(ctx, records, word))};
                for (u32 c = 0; c < 4U; ++c) {
                    pos[c] = ctx.OpBitcast(ctx.F32[1], ctx.OpCompositeExtract(ctx.U32[1], v4, c));
                }
                return pos;
            }
            for (u32 c = 0; c < 4U; ++c) {
                const u32 rl{pos_rl[c]};
                Id word{};
                if (aos_vtx) {
                    const Id v_base_word{ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                    ctx.OpIMul(ctx.U32[1], dst_v, ctx.Const(aos_stride_words)))};
                    word = rl == 0U ? v_base_word : ctx.OpIAdd(ctx.U32[1], v_base_word, ctx.Const(rl));
                } else if (rl < groups * 4U) {
                    const u32 g{rl / 4U};
                    const u32 lane{rl % 4U};
                    const Id col_base{g == 0U ? dyn_vtx_off
                                              : ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                           ctx.OpIMul(ctx.U32[1], dyn_v_fit, ctx.Const(g * 4U)))};
                    const Id v_off{ctx.OpIAdd(ctx.U32[1], col_base,
                                              ctx.OpShiftLeftLogical(ctx.U32[1], dst_v, ctx.Const(2U)))};
                    word = lane == 0U ? v_off : ctx.OpIAdd(ctx.U32[1], v_off, ctx.Const(lane));
                } else {
                    const Id col_base{ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                 ctx.OpIMul(ctx.U32[1], dyn_v_fit, ctx.Const(rl)))};
                    word = ctx.OpIAdd(ctx.U32[1], col_base, dst_v);
                }
                pos[c] = ctx.OpBitcast(ctx.F32[1], LoadWord(ctx, BufferWordAt(ctx, records, word)));
            }
            return pos;
        };
        const Id local_lane{ctx.mesh_pack2
                                ? ctx.OpBitwiseAnd(ctx.U32[1], LocalInvocation(ctx), ctx.Const(31U))
                                : LocalInvocation(ctx)};
        const u32 stride{ctx.mesh_pack2 ? 32U : (std::max)(ctx.mesh_threads, 1U)};
        Loop(ctx, ctx.mesh_fallback_epilogue_word, local_lane, prim_count, stride, [&](Id tri) {
            const Id tri_base{ctx.OpIAdd(ctx.U32[1], idx_first, ctx.OpIMul(ctx.U32[1], tri, ctx.Const(3U)))};
            const Id w0{tri_base};
            const Id w1{ctx.OpIAdd(ctx.U32[1], tri_base, ctx.Const(1U))};
            const Id w2{ctx.OpIAdd(ctx.U32[1], tri_base, ctx.Const(2U))};
            const Id g0{LoadWord(ctx, BufferWordAt(ctx, records, w0))};
            const Id g1{LoadWord(ctx, BufferWordAt(ctx, records, w1))};
            const Id g2{LoadWord(ctx, BufferWordAt(ctx, records, w2))};
            const Id culled{EmitTriangleClipCullTest(ctx, mode, load_pos(g0), load_pos(g1), load_pos(g2))};
            If(ctx, culled, [&] {
                StoreWord(ctx, BufferWordAt(ctx, records, w0), ctx.mesh_direct_v_base);
                StoreWord(ctx, BufferWordAt(ctx, records, w1), ctx.mesh_direct_v_base);
                StoreWord(ctx, BufferWordAt(ctx, records, w2), ctx.mesh_direct_v_base);
            });
        });
    });
    });
}

void WriteIndexedRecords(EmitContext& ctx, Id v_base, Id v_count, Id i_base, Id taken_indices,
                         Id dyn_v_fit = Id{}, Id dyn_vtx_off = Id{},
                         u32 hdr_words = MESH_FALLBACK_HEADER_WORDS) {
    const MeshInfo& mesh{ctx.mesh_info};
    const u32 record_lines{PackedRecordVertexLines(mesh)};
    const u32 isbe_vertex_lines{ctx.mesh_attributes_compacted
                                    ? record_lines
                                    : static_cast<u32>(mesh.vertex_lines.size())};
    const u32 groups{record_lines / 4};
    const u32 tail{record_lines % 4};
    const bool aos_vtx{MeshFallbackAosVtxActive(true, record_lines)};
    const u32 aos_stride_words{MeshFallbackAosStrideWords(record_lines)};
    const u32 v_fit{MeshFallbackFitIndexed(record_lines)};
    const bool use_dyn{Sirit::ValidId(dyn_v_fit) && Sirit::ValidId(dyn_vtx_off)};
    const Id records{PushU64(ctx, ctx.mesh_fallback_records_member_index)};
    const Id local{LocalInvocation(ctx)};
    if (Shader::W161MeshEpilogueOptEnabled()) {
        const Id sec_off{use_dyn ? dyn_vtx_off : ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET)};
        const Id vtx_base_u64{ctx.OpIAdd(
            ctx.U64, records,
            ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], sec_off, ctx.Const(2U))))};
        const Id aos_base_u64{
            aos_vtx ? ctx.OpIAdd(ctx.U64, vtx_base_u64,
                                 ctx.OpUConvert(ctx.U64, ctx.OpIMul(ctx.U32[1], v_base,
                                                                    ctx.Const(aos_stride_words * 4U))))
                    : Id{}};
        const Id v_base_b16{
            (!aos_vtx && groups > 0U)
                ? ctx.OpIAdd(ctx.U64, vtx_base_u64,
                             ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], v_base, ctx.Const(4U))))
                : Id{}};
        const Id vfit16{
            (!aos_vtx && groups > 1U)
                ? (use_dyn ? ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], dyn_v_fit, ctx.Const(4U)))
                           : ctx.Constant(ctx.U64, static_cast<u64>(v_fit) * 16ULL))
                : Id{}};
        const Id v_base_b4{
            (!aos_vtx && tail > 0U)
                ? ctx.OpIAdd(ctx.U64, vtx_base_u64,
                             ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], v_base, ctx.Const(2U))))
                : Id{}};
        const Id vfit4{
            (!aos_vtx && tail > 1U)
                ? (use_dyn ? ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], dyn_v_fit, ctx.Const(2U)))
                           : ctx.Constant(ctx.U64, static_cast<u64>(v_fit) * 4ULL))
                : Id{}};
        const Id tail_base_b4{
            (!aos_vtx && tail > 0U)
                ? (groups == 0U
                       ? v_base_b4
                       : ctx.OpIAdd(
                             ctx.U64, v_base_b4,
                             use_dyn ? ctx.OpUConvert(ctx.U64, ctx.OpIMul(ctx.U32[1], dyn_v_fit,
                                                                          ctx.Const(4U * groups * 4U)))
                                     : ctx.Constant(ctx.U64, static_cast<u64>(4U * groups) * v_fit * 4ULL)))
                : Id{}};
        const bool slot_inv{(ctx.mesh_threads & 31U) == 0U};
        const bool lane_inv{(ctx.mesh_threads & 3U) == 0U};
        const Id hoisted_slot{slot_inv ? ctx.OpBitwiseAnd(ctx.U32[1], local, ctx.Const(31U)) : Id{}};
        const Id hoisted_slot_vec4{
            (slot_inv && !ctx.mesh_attributes_global)
                ? ctx.OpShiftRightLogical(ctx.U32[1], hoisted_slot, ctx.Const(2U))
                : Id{}};
        const Id hoisted_lane{
            (lane_inv && !ctx.mesh_attributes_global)
                ? ctx.OpBitwiseAnd(ctx.U32[1], local, ctx.Const(3U))
                : Id{}};
        const auto copy_vertex = [&](Id v) {
            const Id v_group{ctx.OpShiftRightLogical(ctx.U32[1], v, ctx.Const(5U))};
            const Id v_slot{slot_inv ? hoisted_slot : ctx.OpBitwiseAnd(ctx.U32[1], v, ctx.Const(31U))};
            Id v_first{};
            Id v_vec4_base{};
            Id v_lane{};
            if (ctx.mesh_attributes_global) {
                v_first = ctx.OpIAdd(ctx.U32[1],
                                     ctx.OpIMul(ctx.U32[1], v_group, ctx.Const(isbe_vertex_lines * 32U)),
                                     v_slot);
            } else {
                const Id slot_vec4{slot_inv ? hoisted_slot_vec4
                                            : ctx.OpShiftRightLogical(ctx.U32[1], v_slot, ctx.Const(2U))};
                v_vec4_base = ctx.OpIAdd(ctx.U32[1],
                                         ctx.OpIMul(ctx.U32[1], v_group, ctx.Const(isbe_vertex_lines * 8U)),
                                         slot_vec4);
                v_lane = lane_inv ? hoisted_lane : ctx.OpBitwiseAnd(ctx.U32[1], v_slot, ctx.Const(3U));
            }
            const auto load_line = [&](u32 rec_line) {
                const u32 src_line{ctx.mesh_attributes_compacted ? rec_line : PackedSourceLine(mesh, rec_line)};
                if (ctx.mesh_attributes_global) {
                    return LoadAttribute(ctx, ctx.OpIAdd(ctx.U32[1], v_first, ctx.Const(src_line * 32U)));
                }
                const Id vec4_idx{src_line == 0U
                                      ? v_vec4_base
                                      : ctx.OpIAdd(ctx.U32[1], v_vec4_base, ctx.Const(src_line * 8U))};
                return ctx.OpLoad(ctx.U32[1],
                                  ctx.OpAccessChain(ctx.mesh_shared_u32, ctx.mesh_attributes, vec4_idx, v_lane));
            };
            if (aos_vtx) {
                const Id v_addr{ctx.OpIAdd(
                    ctx.U64, aos_base_u64,
                    ctx.OpUConvert(ctx.U64, ctx.OpIMul(ctx.U32[1], v, ctx.Const(aos_stride_words * 4U))))};
                for (u32 g = 0; g < groups; ++g) {
                    const Id values{ctx.OpCompositeConstruct(
                        ctx.U32[4], load_line(4 * g), load_line(4 * g + 1), load_line(4 * g + 2),
                        load_line(4 * g + 3))};
                    const Id addr{g == 0U ? v_addr : ctx.OpIAdd(ctx.U64, v_addr, ctx.Constant(ctx.U64, static_cast<u64>(g) * 16ULL))};
                    StoreVec(ctx, ctx.MeshFallbackVec4(addr), values);
                }
                for (u32 t = 0; t < tail; ++t) {
                    const Id value{load_line(4 * groups + t)};
                    const Id addr{ctx.OpIAdd(ctx.U64, v_addr, ctx.Constant(ctx.U64, static_cast<u64>(4U * groups + t) * 4ULL))};
                    StoreWord(ctx, ctx.MeshFallbackWord(addr), value);
                }
            } else {
                if (groups > 0U) {
                    Id addr{ctx.OpIAdd(ctx.U64, v_base_b16,
                                       ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], v, ctx.Const(4U))))};
                    for (u32 g = 0; g < groups; ++g) {
                        const Id values{ctx.OpCompositeConstruct(
                            ctx.U32[4], load_line(4 * g), load_line(4 * g + 1), load_line(4 * g + 2),
                            load_line(4 * g + 3))};
                        StoreVec(ctx, ctx.MeshFallbackVec4(addr), values);
                        if (g + 1U < groups) {
                            addr = ctx.OpIAdd(ctx.U64, addr, vfit16);
                        }
                    }
                }
                if (tail > 0U) {
                    Id addr{ctx.OpIAdd(ctx.U64, tail_base_b4,
                                       ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], v, ctx.Const(2U))))};
                    for (u32 t = 0; t < tail; ++t) {
                        const Id value{load_line(4 * groups + t)};
                        StoreWord(ctx, ctx.MeshFallbackWord(addr), value);
                        if (t + 1U < tail) {
                            addr = ctx.OpIAdd(ctx.U64, addr, vfit4);
                        }
                    }
                }
            }
        };
        if (mesh.max_vertices <= 64U && mesh.max_vertices <= ctx.mesh_threads) {
            If(ctx, ctx.OpULessThan(ctx.U1, local, v_count), [&] { copy_vertex(local); });
        } else {
            Loop(ctx, ctx.mesh_fallback_epilogue_word, local, v_count, ctx.mesh_threads, copy_vertex);
        }
    } else {
    Loop(ctx, ctx.mesh_fallback_epilogue_word, local, v_count, ctx.mesh_threads, [&](Id v) {
        const Id dst_v{ctx.OpIAdd(ctx.U32[1], v_base, v)};
        const Id v_group{ctx.OpShiftRightLogical(ctx.U32[1], v, ctx.Const(5U))};
        const Id v_slot{ctx.OpBitwiseAnd(ctx.U32[1], v, ctx.Const(31U))};
        const Id v_first{ctx.OpIAdd(ctx.U32[1],
                                    ctx.OpIMul(ctx.U32[1], v_group, ctx.Const(isbe_vertex_lines * 32)),
                                    v_slot)};
        const auto load_line = [&](u32 rec_line) {
            const u32 src_line{ctx.mesh_attributes_compacted ? rec_line : PackedSourceLine(mesh, rec_line)};
            return LoadAttribute(ctx, ctx.OpIAdd(ctx.U32[1], v_first, ctx.Const(src_line * 32)));
        };
        if (aos_vtx) {
            const Id sec_off{use_dyn ? dyn_vtx_off : ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET)};
            const Id v_base_word{ctx.OpIAdd(ctx.U32[1], sec_off,
                                            ctx.OpIMul(ctx.U32[1], dst_v, ctx.Const(aos_stride_words)))};
            for (u32 g = 0; g < groups; ++g) {
                const Id values{ctx.OpCompositeConstruct(
                    ctx.U32[4], load_line(4 * g), load_line(4 * g + 1), load_line(4 * g + 2), load_line(4 * g + 3))};
                const Id word_at{g == 0U ? v_base_word : ctx.OpIAdd(ctx.U32[1], v_base_word, ctx.Const(g * 4U))};
                StoreVec(ctx, BufferVecAt(ctx, records, word_at), values);
            }
            for (u32 t = 0; t < tail; ++t) {
                const Id value{load_line(4 * groups + t)};
                const Id word_at{ctx.OpIAdd(ctx.U32[1], v_base_word, ctx.Const(4 * groups + t))};
                StoreWord(ctx, BufferWordAt(ctx, records, word_at), value);
            }
        } else {
            for (u32 g = 0; g < groups; ++g) {
                const Id values{ctx.OpCompositeConstruct(
                    ctx.U32[4], load_line(4 * g), load_line(4 * g + 1), load_line(4 * g + 2), load_line(4 * g + 3))};
                const Id col_base{use_dyn
                                      ? (g == 0U ? dyn_vtx_off
                                                 : ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                              ctx.OpIMul(ctx.U32[1], dyn_v_fit, ctx.Const(g * 4))))
                                      : ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET + g * 4 * v_fit)};
                StoreVec(ctx,
                         BufferVecAt(ctx, records,
                                     ctx.OpIAdd(ctx.U32[1], col_base,
                                                ctx.OpIMul(ctx.U32[1], dst_v, ctx.Const(4U)))),
                         values);
            }
            for (u32 t = 0; t < tail; ++t) {
                const Id value{load_line(4 * groups + t)};
                const Id col_base{use_dyn
                                      ? ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                   ctx.OpIMul(ctx.U32[1], dyn_v_fit, ctx.Const(4 * groups + t)))
                                      : ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET + (4 * groups + t) * v_fit)};
                StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], col_base, dst_v)),
                          value);
            }
        }
    });
    }
    const Id idx_first{ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words), i_base)};
    std::array<u32, 4> pos_rl{};
    if (Shader::W112MeshClipCullEnabled() && mesh.Corners() == 3U && FindPackedPositionLines(mesh, pos_rl)) {
        const Id prim_count{ctx.OpUDiv(ctx.U32[1], taken_indices, ctx.Const(3U))};
        // (the host's live mode, MESH_FALLBACK_CLIP_CULL_WORD; 0 writes the indices as the path below does)
        const Id mode{LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_CLIP_CULL_WORD)))};
        const auto load_local_pos = [&](Id lv) -> std::array<Id, 4> {
            const Id v_group{ctx.OpShiftRightLogical(ctx.U32[1], lv, ctx.Const(5U))};
            const Id v_slot{ctx.OpBitwiseAnd(ctx.U32[1], lv, ctx.Const(31U))};
            const Id v_first{ctx.OpIAdd(ctx.U32[1],
                                        ctx.OpIMul(ctx.U32[1], v_group, ctx.Const(isbe_vertex_lines * 32U)),
                                        v_slot)};
            std::array<Id, 4> pos{};
            for (u32 c = 0; c < 4U; ++c) {
                const u32 src_line{ctx.mesh_attributes_compacted ? pos_rl[c] : PackedSourceLine(mesh, pos_rl[c])};
                pos[c] = ctx.OpBitcast(ctx.F32[1],
                                       LoadAttribute(ctx, ctx.OpIAdd(ctx.U32[1], v_first, ctx.Const(src_line * 32U))));
            }
            return pos;
        };
        Loop(ctx, ctx.mesh_fallback_epilogue_line, local, prim_count, ctx.mesh_threads, [&](Id tri) {
            const Id off0{ctx.OpIMul(ctx.U32[1], tri, ctx.Const(3U))};
            const Id off1{ctx.OpIAdd(ctx.U32[1], off0, ctx.Const(1U))};
            const Id off2{ctx.OpIAdd(ctx.U32[1], off0, ctx.Const(2U))};
            const Id i0{Clamped(ctx, LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], off0, ctx.Const(4U))), mesh.max_vertices)};
            const Id i1{Clamped(ctx, LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], off1, ctx.Const(4U))), mesh.max_vertices)};
            const Id i2{Clamped(ctx, LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], off2, ctx.Const(4U))), mesh.max_vertices)};
            const Id culled{EmitTriangleClipCullTest(ctx, mode, load_local_pos(i0), load_local_pos(i1), load_local_pos(i2))};
            const Id g0{ctx.OpSelect(ctx.U32[1], culled, v_base, ctx.OpIAdd(ctx.U32[1], v_base, i0))};
            const Id g1{ctx.OpSelect(ctx.U32[1], culled, v_base, ctx.OpIAdd(ctx.U32[1], v_base, i1))};
            const Id g2{ctx.OpSelect(ctx.U32[1], culled, v_base, ctx.OpIAdd(ctx.U32[1], v_base, i2))};
            StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], idx_first, off0)), g0);
            StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], idx_first, off1)), g1);
            StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], idx_first, off2)), g2);
        });
        return;
    }
    const Id vec_count{ctx.OpShiftRightLogical(ctx.U32[1], taken_indices, ctx.Const(2U))};
    const Id max_v_c{ctx.Const(mesh.max_vertices - 1)};
    const Id max_v_vec4{ctx.OpCompositeConstruct(ctx.U32[4], max_v_c, max_v_c, max_v_c, max_v_c)};
    const Id v_base_vec4{ctx.OpCompositeConstruct(ctx.U32[4], v_base, v_base, v_base, v_base)};
    Loop(ctx, ctx.mesh_fallback_epilogue_line, local, vec_count, ctx.mesh_threads, [&](Id g) {
        const Id raw4{LoadMap4Bytes(ctx, g)};
        const Id clamped4{ctx.OpUMin(ctx.U32[4], raw4, max_v_vec4)};
        const Id global4{ctx.OpIAdd(ctx.U32[4], v_base_vec4, clamped4)};
        ctx.OpStore(BufferVecAt(ctx, records,
                                ctx.OpIAdd(ctx.U32[1], idx_first,
                                           ctx.OpShiftLeftLogical(ctx.U32[1], g, ctx.Const(2U)))),
                    global4, spv::MemoryAccessMask::Aligned, 4U);
    });
    const Id tail_base{ctx.OpShiftLeftLogical(ctx.U32[1], vec_count, ctx.Const(2U))};
    const Id tail_k{ctx.OpIAdd(ctx.U32[1], tail_base, local)};
    If(ctx, ctx.OpULessThan(ctx.U1, tail_k, taken_indices), [&] {
        const Id local_v{Clamped(
            ctx, LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], tail_k, ctx.Const(4U))),
            mesh.max_vertices)};
        StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], idx_first, tail_k)),
                  ctx.OpIAdd(ctx.U32[1], v_base, local_v));
    });
}

/// A mesh workgroup takes records for its primitives' corners from the records buffer's allocator and writes them; the vertex
/// stage's indirect draw covers the records taken (MESH_FALLBACK_DRAW_WORD). A task's flag first bounds its count.
/// (claysong) The records are written by one loop over their words, the workgroup's threads side by side: thread t writes
/// words t, t + threads, ... of the workgroup's records, each word a load from the attribute region and a store. They were
/// written out unrolled, a primitive's corners and every line of each, its own address each: 348 stores a thread for a mesh
/// of 126 primitives and 28 lines, which Mesa's Intel compiler (Iris Xe, 32 lanes) took 207 s and 3.8 GB to build (41 s and
/// 1.5 GB without them). Side by side, the stores of a step are one run of memory, too.
void MeshFallbackEpilogue(EmitContext& ctx) {
    const MeshInfo& mesh{ctx.mesh_info};
    const u32 corners{mesh.Corners()};
    const u32 words{FallbackRecordWords(mesh)};
    // (BC-1a: a Packed4 program's records are its vertex lines alone, so its area holds a few more records; the gate and
    // the writer must use the same count, and the vertex stage reads through the same answer (LaidOutLayout))
    const MeshFallbackLayout layout{LaidOutLayout(ctx.runtime_info, mesh)};
    const bool packed{layout == MeshFallbackLayout::Packed4};
    const bool indexed{layout == MeshFallbackLayout::Indexed};
    const u32 fit{packed ? MeshFallbackFitPacked4(PackedRecordVertexLines(mesh))
                : indexed ? MeshFallbackFitIndexed(PackedRecordVertexLines(mesh))
                         : MeshFallbackFit(words)};
    const bool tiered{ctx.profile.fb_tiered_arena};
    const u32 hdr_words{tiered ? MESH_FALLBACK_TIERED_HEADER_WORDS : MESH_FALLBACK_HEADER_WORDS};
    const Id none{ctx.Const(0xFFFFFFFFU)};
    Barrier(ctx);
    const auto atomic_add = [&](u32 word, Id value) {
        return ctx.OpAtomicIAdd(ctx.U32[1], BufferWord(ctx, ctx.mesh_fallback_records_member_index, ctx.Const(word)),
                                ctx.Const(static_cast<u32>(spv::Scope::Device)), ctx.u32_zero_value, value);
    };
    const auto emit_write_records = [&](Id base, Id actual_v_count, Id index_base, Id taken,
                                        Id dyn_v_fit, Id dyn_vtx_off) {
        if (indexed) {
            if (!tiered) {
                WriteIndexedRecords(ctx, base, actual_v_count, index_base, taken);
            } else {
                WriteIndexedRecords(ctx, base, actual_v_count, index_base, taken, dyn_v_fit, dyn_vtx_off, hdr_words);
            }
            return;
        }
        if (packed) {   // (#1477 BC-1a) asked Packed4 and no per-primitive lines: the wide one
            if (!tiered) {
                WritePackedRecords(ctx, base, taken);
            } else {
                WritePackedRecords(ctx, base, taken, dyn_v_fit, hdr_words);
            }
            return;
        }
        if (layout == MeshFallbackLayout::Soa) {
            if (!tiered) {
                WriteFallbackLines(ctx, base, taken);
            } else {
                WriteFallbackLines(ctx, base, taken, dyn_v_fit, hdr_words);
            }
            return;
        }
        const u32 vertex_lines{static_cast<u32>(mesh.vertex_lines.size())};
        const u32 primitive_lines{static_cast<u32>(mesh.primitive_lines.size())};
        // (the workgroup's records are words first .. first + taken * words: its first record's, then each record's validity,
        // its vertex's lines and its primitive's lines)
        const Id records{PushU64(ctx, ctx.mesh_fallback_records_member_index)};
        const Id first{ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words),
                                  ctx.OpIMul(ctx.U32[1], base, ctx.Const(words)))};
        const Id total{ctx.OpIMul(ctx.U32[1], taken, ctx.Const(words))};
        const Id at_var{ctx.mesh_fallback_epilogue_word};   // (declared in the entry block: EmitMeshPrologue)
        ctx.OpStore(at_var, LocalInvocation(ctx));
        const Id header{ctx.OpLabel()}, body{ctx.OpLabel()}, next{ctx.OpLabel()}, done{ctx.OpLabel()};
        ctx.OpBranch(header);
        ctx.AddLabel(header);
        const Id at{ctx.OpLoad(ctx.U32[1], at_var)};
        const Id more{ctx.OpULessThan(ctx.U1, at, total)};   // (before the merge: it must be the branch's neighbour)
        ctx.OpLoopMerge(done, next, spv::LoopControlMask::DontUnroll);
        ctx.OpBranchConditional(more, body, done);
        ctx.AddLabel(body);
        // (record r is corner r % corners of primitive r / corners: its index byte is the map's byte 4 + r)
        const Id record{ctx.OpUDiv(ctx.U32[1], at, ctx.Const(words))};
        const Id word{ctx.OpISub(ctx.U32[1], at, ctx.OpIMul(ctx.U32[1], record, ctx.Const(words)))};
        const Id primitive{ctx.OpUDiv(ctx.U32[1], record, ctx.Const(corners))};
        // (an index byte the program left unwritten is held to the vertex count)
        const Id vertex{Clamped(
            ctx, LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], record, ctx.Const(4U))),
            mesh.max_vertices)};
        // (word 0 the validity, 1 .. vertex_lines its vertex's lines, then its primitive's: one load, its index clamped into the
        // region, as the word 0 and the lines of the other kind ask for one past it)
        const Id line{ctx.OpISub(ctx.U32[1], word, ctx.Const(1U))};
        const Id of_vertex{ctx.OpULessThan(ctx.U1, line, ctx.Const(vertex_lines))};
        const Id vertex_index{LineIndex(ctx, vertex, 0, vertex_lines, line)};
        const Id primitive_index{LineIndex(ctx, primitive, ctx.mesh_primitive_base, primitive_lines,
                                           ctx.OpISub(ctx.U32[1], line, ctx.Const(vertex_lines)))};
        const Id index{Clamped(ctx, ctx.OpSelect(ctx.U32[1], of_vertex, vertex_index, primitive_index),
                               ctx.mesh_attribute_words)};
        const Id line_value{LoadAttribute(ctx, index)};
        const Id value{ctx.OpSelect(ctx.U32[1], ctx.OpIEqual(ctx.U1, word, ctx.u32_zero_value), ctx.Const(1U), line_value)};
        StoreWord(ctx, BufferWordAt(ctx, records, ctx.OpIAdd(ctx.U32[1], first, at)), value);
        ctx.OpBranch(next);
        ctx.AddLabel(next);
        ctx.OpStore(at_var, ctx.OpIAdd(ctx.U32[1], at, ctx.Const((std::max)(ctx.mesh_threads, 1U))));
        ctx.OpBranch(header);
        ctx.AddLabel(done);
    };
    if (Shader::W161MeshEpilogueOptEnabled()) {
        // (with a task program every workgroup dispatched was started by it: the dispatch is the map's, TaskEpilogue)
        const Id slot{FallbackSlot(ctx)};
        const Id in_range{ctx.OpULessThan(ctx.U1, slot, ctx.Const(MESH_FALLBACK_CAPACITY))};
        Id count{ctx.OpUMin(ctx.U32[1], ctx.OpLoad(ctx.U32[1], ctx.mesh_primitive_count),
                            ctx.Const(mesh.max_primitives))};
        count = ctx.OpSelect(ctx.U32[1], in_range, count, ctx.u32_zero_value);
        const Id taken{ctx.OpIMul(ctx.U32[1], count, ctx.Const(corners))};
        // Uniform workgroup fast-exit when taken == 0: skips header loads, max_v scan, leader alloc, barrier, and writes.
        If(ctx, ctx.OpINotEqual(ctx.U1, taken, ctx.u32_zero_value), [&] {
            const Id records_hdr{tiered ? PushU64(ctx, ctx.mesh_fallback_records_member_index) : Id{}};
            Id dyn_idx_cap{ctx.Const(MESH_FALLBACK_INDEX_WORDS)};
            Id dyn_v_fit{ctx.Const(fit)};
            Id dyn_vtx_off{ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET)};
            if (tiered) {
                const bool subgroup_free{ctx.warp_shared && !ctx.warp_shared_check};
                Id hdr12_15{};
                if (ctx.profile.SupportsSubgroupStage(Stage::Compute) && ctx.profile.support_vote &&
                    !subgroup_free && Sirit::ValidId(ctx.mesh_fallback_epilogue_hdr)) {
                    ctx.AddCapability(spv::Capability::GroupNonUniform);
                    ctx.AddCapability(spv::Capability::GroupNonUniformBallot);
                    const Id sg_hdr{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
                    If(ctx, ctx.OpGroupNonUniformElect(ctx.U1, sg_hdr), [&] {
                        ctx.OpStore(ctx.mesh_fallback_epilogue_hdr,
                                    LoadVec(ctx, BufferVecAtRO(ctx, records_hdr,
                                                               ctx.Const(MESH_FALLBACK_INDEX_CAP_WORD))));
                    });
                    hdr12_15 = ctx.OpGroupNonUniformBroadcastFirst(
                        ctx.U32[4], sg_hdr, ctx.OpLoad(ctx.U32[4], ctx.mesh_fallback_epilogue_hdr));
                } else {
                    hdr12_15 = LoadVec(ctx, BufferVecAtRO(ctx, records_hdr,
                                                          ctx.Const(MESH_FALLBACK_INDEX_CAP_WORD)));
                }
                dyn_v_fit = ctx.OpCompositeExtract(ctx.U32[1], hdr12_15, 1U);
                if (indexed) {
                    dyn_idx_cap = ctx.OpCompositeExtract(ctx.U32[1], hdr12_15, 0U);
                    dyn_vtx_off = ctx.OpCompositeExtract(ctx.U32[1], hdr12_15, 2U);
                }
            }
            Id actual_v_count{ctx.Const(mesh.max_vertices)};
            if (indexed && mesh.max_vertices > 64U) {
                const bool single_sg{ctx.MeshSingleSubgroupMaxV()};
                const Id local{LocalInvocation(ctx)};
                const Id vec_count{ctx.OpShiftRightLogical(ctx.U32[1], taken, ctx.Const(2U))};
                ctx.OpStore(ctx.mesh_fallback_epilogue_line, ctx.u32_zero_value);
                Loop(ctx, ctx.mesh_fallback_epilogue_word, local, vec_count, ctx.mesh_threads, [&](Id g) {
                    const Id raw4{LoadMap4Bytes(ctx, g)};
                    const Id m01{ctx.OpUMax(ctx.U32[1], ctx.OpCompositeExtract(ctx.U32[1], raw4, 0U),
                                            ctx.OpCompositeExtract(ctx.U32[1], raw4, 1U))};
                    const Id m23{ctx.OpUMax(ctx.U32[1], ctx.OpCompositeExtract(ctx.U32[1], raw4, 2U),
                                            ctx.OpCompositeExtract(ctx.U32[1], raw4, 3U))};
                    const Id m4{ctx.OpUMax(ctx.U32[1], m01, m23)};
                    const Id cur{ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_epilogue_line)};
                    ctx.OpStore(ctx.mesh_fallback_epilogue_line, ctx.OpUMax(ctx.U32[1], cur, m4));
                });
                const Id tail_k{ctx.OpIAdd(ctx.U32[1], ctx.OpShiftLeftLogical(ctx.U32[1], vec_count, ctx.Const(2U)), local)};
                If(ctx, ctx.OpULessThan(ctx.U1, tail_k, taken), [&] {
                    const Id lv{LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], tail_k, ctx.Const(4U)))};
                    const Id cur{ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_epilogue_line)};
                    ctx.OpStore(ctx.mesh_fallback_epilogue_line, ctx.OpUMax(ctx.U32[1], cur, lv));
                });
                const Id local_max{ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_epilogue_line)};
                if (ctx.profile.SupportsSubgroupStage(Stage::Compute) && ctx.profile.support_subgroup_arithmetic) {
                    const Id subgroup{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
                    const Id sg_max{ctx.OpGroupNonUniformReduce(spv::Op::OpGroupNonUniformUMax, ctx.U32[1],
                                                                subgroup, spv::GroupOperation::Reduce, local_max)};
                    if (single_sg) {
                        ctx.OpStore(ctx.mesh_fallback_epilogue_line, sg_max);
                    } else {
                        If(ctx, ctx.OpGroupNonUniformElect(ctx.U1, subgroup), [&] {
                            ctx.OpAtomicUMax(ctx.U32[1], ctx.mesh_fallback_max_v,
                                             ctx.Const(static_cast<u32>(spv::Scope::Workgroup)), ctx.u32_zero_value, sg_max);
                        });
                    }
                } else {
                    ctx.OpAtomicUMax(ctx.U32[1], ctx.mesh_fallback_max_v,
                                     ctx.Const(static_cast<u32>(spv::Scope::Workgroup)), ctx.u32_zero_value, local_max);
                }
                if (single_sg) {
                    actual_v_count = ctx.OpUMin(
                        ctx.U32[1],
                        ctx.OpIAdd(ctx.U32[1], ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_epilogue_line), ctx.Const(1U)),
                        ctx.Const(mesh.max_vertices));
                } else {
                    Barrier(ctx);
                    actual_v_count = ctx.OpUMin(
                        ctx.U32[1],
                        ctx.OpIAdd(ctx.U32[1], ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_max_v), ctx.Const(1U)),
                        ctx.Const(mesh.max_vertices));
                }
            }
            // Thread 0 hands the others its first record in mesh_fallback_base (or via subgroup broadcast when single-SG).
            const bool single_sg_bcast{ctx.MeshSingleSubgroupBroadcast()};
            const Id base_var{single_sg_bcast ? ctx.mesh_fallback_epilogue_word : ctx.mesh_fallback_base};
            const Id index_base_var{single_sg_bcast ? ctx.mesh_fallback_epilogue_line : ctx.mesh_fallback_index_base};
            const Id subgroup{single_sg_bcast ? ctx.Const(static_cast<u32>(spv::Scope::Subgroup)) : Id{}};
            const Id is_leader{single_sg_bcast
                                   ? ctx.OpGroupNonUniformElect(ctx.U1, subgroup)
                                   : ctx.OpIEqual(ctx.U1, LocalInvocation(ctx), ctx.u32_zero_value)};
            If(ctx, is_leader, [&] {
                ctx.OpStore(base_var, none);
                if (single_sg_bcast && indexed) {
                    ctx.OpStore(index_base_var, ctx.u32_zero_value);
                }
                const auto emit_overflow = [&] {
                    ctx.OpAtomicOr(
                        ctx.U32[1],
                        BufferWord(ctx, ctx.mesh_fallback_records_member_index, ctx.Const(MESH_FALLBACK_OVERFLOW_WORD)),
                        ctx.Const(static_cast<u32>(spv::Scope::Device)), ctx.u32_zero_value, ctx.Const(1U));
                };
                if (indexed) {
                    const Id v_count{actual_v_count};
                    if (W62MeshOptEnabled()) {
                        const Id v_base{atomic_add(MESH_FALLBACK_VERTEX_ALLOC_WORD, v_count)};
                        const Id i_base{atomic_add(MESH_FALLBACK_ALLOC_WORD, taken)};
                        const Id v_fits{ctx.OpLogicalAnd(
                            ctx.U1, ctx.OpULessThanEqual(ctx.U1, v_base, dyn_v_fit),
                            ctx.OpULessThanEqual(ctx.U1, v_count,
                                                 ctx.OpISub(ctx.U32[1], dyn_v_fit, v_base)))};
                        const Id i_fits{ctx.OpLogicalAnd(
                            ctx.U1, ctx.OpULessThanEqual(ctx.U1, i_base, dyn_idx_cap),
                            ctx.OpULessThanEqual(ctx.U1, taken,
                                                 ctx.OpISub(ctx.U32[1], dyn_idx_cap, i_base)))};
                        const Id both_fit{ctx.OpLogicalAnd(ctx.U1, v_fits, i_fits)};
                        If(ctx, both_fit, [&] {
                            atomic_add(MESH_FALLBACK_DRAW_WORD, taken);
                            ctx.OpStore(base_var, v_base);
                            ctx.OpStore(index_base_var, i_base);
                        });
                        if (tiered) {
                            If(ctx, ctx.OpLogicalNot(ctx.U1, both_fit), emit_overflow);
                        }
                    } else {
                        const Id v_base{atomic_add(MESH_FALLBACK_VERTEX_ALLOC_WORD, v_count)};
                        const Id v_fits{ctx.OpLogicalAnd(ctx.U1, ctx.OpULessThanEqual(ctx.U1, v_base, dyn_v_fit),
                                                         ctx.OpULessThanEqual(ctx.U1, v_count,
                                                                              ctx.OpISub(ctx.U32[1], dyn_v_fit, v_base)))};
                        If(ctx, v_fits, [&] {
                            const Id i_base{atomic_add(MESH_FALLBACK_ALLOC_WORD, taken)};
                            const Id i_fits{ctx.OpLogicalAnd(
                                ctx.U1, ctx.OpULessThanEqual(ctx.U1, i_base, dyn_idx_cap),
                                ctx.OpULessThanEqual(ctx.U1, taken,
                                                     ctx.OpISub(ctx.U32[1], dyn_idx_cap, i_base)))};
                            If(ctx, i_fits, [&] {
                                atomic_add(MESH_FALLBACK_DRAW_WORD, taken);
                                ctx.OpStore(base_var, v_base);
                                ctx.OpStore(index_base_var, i_base);
                            });
                            if (tiered) {
                                If(ctx, ctx.OpLogicalNot(ctx.U1, i_fits), emit_overflow);
                            }
                        });
                        if (tiered) {
                            If(ctx, ctx.OpLogicalNot(ctx.U1, v_fits), emit_overflow);
                        }
                    }
                } else {
                    const Id base{atomic_add(MESH_FALLBACK_ALLOC_WORD, taken)};
                    const Id fits{ctx.OpLogicalAnd(ctx.U1, ctx.OpULessThanEqual(ctx.U1, base, dyn_v_fit),
                                                   ctx.OpULessThanEqual(ctx.U1, taken,
                                                                        ctx.OpISub(ctx.U32[1], dyn_v_fit, base)))};
                    If(ctx, fits, [&] {
                        atomic_add(MESH_FALLBACK_DRAW_WORD, taken);
                        ctx.OpStore(base_var, base);
                    });
                    if (tiered) {
                        If(ctx, ctx.OpLogicalNot(ctx.U1, fits), emit_overflow);
                    }
                }
            });
            Id base{};
            Id index_base{};
            if (single_sg_bcast) {
                base = ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], subgroup, ctx.OpLoad(ctx.U32[1], base_var));
                if (indexed) {
                    index_base = ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], subgroup,
                                                                     ctx.OpLoad(ctx.U32[1], index_base_var));
                }
            } else {
                Barrier(ctx);
                base = ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_base);
                if (indexed) {
                    index_base = ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_index_base);
                }
            }
            If(ctx, ctx.OpINotEqual(ctx.U1, base, none), [&] {
                emit_write_records(base, actual_v_count, index_base, taken, dyn_v_fit, dyn_vtx_off);
            });
        });
    } else {
    const Id records_hdr{tiered ? PushU64(ctx, ctx.mesh_fallback_records_member_index) : Id{}};
    const Id dyn_idx_cap{(tiered && indexed)
                             ? LoadWord(ctx, BufferWordAtRO(ctx, records_hdr, ctx.Const(MESH_FALLBACK_INDEX_CAP_WORD)))
                             : ctx.Const(MESH_FALLBACK_INDEX_WORDS)};
    const Id dyn_v_fit{tiered
                           ? LoadWord(ctx, BufferWordAtRO(ctx, records_hdr, ctx.Const(MESH_FALLBACK_VFIT_WORD)))
                           : ctx.Const(fit)};
    const Id dyn_vtx_off{(tiered && indexed)
                             ? LoadWord(ctx, BufferWordAtRO(ctx, records_hdr, ctx.Const(MESH_FALLBACK_VTX_OFF_WORD)))
                             : ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET)};
    // (with a task program every workgroup dispatched was started by it: the dispatch is the map's, TaskEpilogue)
    const Id slot{FallbackSlot(ctx)};
    const Id in_range{ctx.OpULessThan(ctx.U1, slot, ctx.Const(MESH_FALLBACK_CAPACITY))};
    Id count{ctx.OpUMin(ctx.U32[1], ctx.OpLoad(ctx.U32[1], ctx.mesh_primitive_count),
                        ctx.Const(mesh.max_primitives))};
    count = ctx.OpSelect(ctx.U32[1], in_range, count, ctx.u32_zero_value);
    const Id taken{ctx.OpIMul(ctx.U32[1], count, ctx.Const(corners))};
    Id actual_v_count{ctx.Const(mesh.max_vertices)};
    if (indexed) {
        const bool single_sg{ctx.MeshSingleSubgroupMaxV()};
        if (single_sg) {
            ctx.OpStore(ctx.mesh_fallback_epilogue_line, ctx.u32_zero_value);
        }
        If(ctx, ctx.OpINotEqual(ctx.U1, taken, ctx.u32_zero_value), [&] {
            const Id local{LocalInvocation(ctx)};
            const Id vec_count{ctx.OpShiftRightLogical(ctx.U32[1], taken, ctx.Const(2U))};
            const Id max_v_c{ctx.Const(mesh.max_vertices - 1)};
            const Id max_v_vec4{ctx.OpCompositeConstruct(ctx.U32[4], max_v_c, max_v_c, max_v_c, max_v_c)};
            ctx.OpStore(ctx.mesh_fallback_epilogue_line, ctx.u32_zero_value);
            Loop(ctx, ctx.mesh_fallback_epilogue_word, local, vec_count, ctx.mesh_threads, [&](Id g) {
                const Id raw4{LoadMap4Bytes(ctx, g)};
                const Id c4{ctx.OpUMin(ctx.U32[4], raw4, max_v_vec4)};
                const Id m01{ctx.OpUMax(ctx.U32[1], ctx.OpCompositeExtract(ctx.U32[1], c4, 0U),
                                        ctx.OpCompositeExtract(ctx.U32[1], c4, 1U))};
                const Id m23{ctx.OpUMax(ctx.U32[1], ctx.OpCompositeExtract(ctx.U32[1], c4, 2U),
                                        ctx.OpCompositeExtract(ctx.U32[1], c4, 3U))};
                const Id m4{ctx.OpUMax(ctx.U32[1], m01, m23)};
                const Id cur{ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_epilogue_line)};
                ctx.OpStore(ctx.mesh_fallback_epilogue_line, ctx.OpUMax(ctx.U32[1], cur, m4));
            });
            const Id tail_k{ctx.OpIAdd(ctx.U32[1], ctx.OpShiftLeftLogical(ctx.U32[1], vec_count, ctx.Const(2U)), local)};
            If(ctx, ctx.OpULessThan(ctx.U1, tail_k, taken), [&] {
                const Id lv{Clamped(
                    ctx, LoadMapByte(ctx, ctx.OpIAdd(ctx.U32[1], tail_k, ctx.Const(4U))),
                    mesh.max_vertices)};
                const Id cur{ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_epilogue_line)};
                ctx.OpStore(ctx.mesh_fallback_epilogue_line, ctx.OpUMax(ctx.U32[1], cur, lv));
            });
            const Id local_max{ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_epilogue_line)};
            if (ctx.profile.SupportsSubgroupStage(Stage::Compute) && ctx.profile.support_subgroup_arithmetic) {
                const Id subgroup{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
                const Id sg_max{ctx.OpGroupNonUniformReduce(spv::Op::OpGroupNonUniformUMax, ctx.U32[1],
                                                            subgroup, spv::GroupOperation::Reduce, local_max)};
                if (single_sg) {
                    ctx.OpStore(ctx.mesh_fallback_epilogue_line, sg_max);
                } else {
                    If(ctx, ctx.OpGroupNonUniformElect(ctx.U1, subgroup), [&] {
                        ctx.OpAtomicUMax(ctx.U32[1], ctx.mesh_fallback_max_v,
                                         ctx.Const(static_cast<u32>(spv::Scope::Workgroup)), ctx.u32_zero_value, sg_max);
                    });
                }
            } else {
                ctx.OpAtomicUMax(ctx.U32[1], ctx.mesh_fallback_max_v,
                                 ctx.Const(static_cast<u32>(spv::Scope::Workgroup)), ctx.u32_zero_value, local_max);
            }
        });
        if (single_sg) {
            actual_v_count = ctx.OpUMin(
                ctx.U32[1],
                ctx.OpIAdd(ctx.U32[1], ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_epilogue_line), ctx.Const(1U)),
                ctx.Const(mesh.max_vertices));
        } else {
            Barrier(ctx);
            actual_v_count = ctx.OpUMin(
                ctx.U32[1],
                ctx.OpIAdd(ctx.U32[1], ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_max_v), ctx.Const(1U)),
                ctx.Const(mesh.max_vertices));
        }
    }
    // Thread 0 hands the others its first record in mesh_fallback_base (or via subgroup broadcast when single-SG).
    const bool single_sg_bcast{ctx.MeshSingleSubgroupBroadcast()};
    const Id base_var{single_sg_bcast ? ctx.mesh_fallback_epilogue_word : ctx.mesh_fallback_base};
    const Id index_base_var{single_sg_bcast ? ctx.mesh_fallback_epilogue_line : ctx.mesh_fallback_index_base};
    const Id subgroup{single_sg_bcast ? ctx.Const(static_cast<u32>(spv::Scope::Subgroup)) : Id{}};
    const Id is_leader{single_sg_bcast
                           ? ctx.OpGroupNonUniformElect(ctx.U1, subgroup)
                           : ctx.OpIEqual(ctx.U1, LocalInvocation(ctx), ctx.u32_zero_value)};
    If(ctx, is_leader, [&] {
        ctx.OpStore(base_var, none);
        if (single_sg_bcast && indexed) {
            ctx.OpStore(index_base_var, ctx.u32_zero_value);
        }
        If(ctx, ctx.OpINotEqual(ctx.U1, taken, ctx.u32_zero_value), [&] {
            const auto emit_overflow = [&] {
                ctx.OpAtomicOr(
                    ctx.U32[1],
                    BufferWord(ctx, ctx.mesh_fallback_records_member_index, ctx.Const(MESH_FALLBACK_OVERFLOW_WORD)),
                    ctx.Const(static_cast<u32>(spv::Scope::Device)), ctx.u32_zero_value, ctx.Const(1U));
            };
            if (indexed) {
                const Id v_count{actual_v_count};
                if (W62MeshOptEnabled()) {
                    const Id v_base{atomic_add(MESH_FALLBACK_VERTEX_ALLOC_WORD, v_count)};
                    const Id i_base{atomic_add(MESH_FALLBACK_ALLOC_WORD, taken)};
                    const Id v_fits{ctx.OpLogicalAnd(
                        ctx.U1, ctx.OpULessThanEqual(ctx.U1, v_base, dyn_v_fit),
                        ctx.OpULessThanEqual(ctx.U1, v_count,
                                             ctx.OpISub(ctx.U32[1], dyn_v_fit, v_base)))};
                    const Id i_fits{ctx.OpLogicalAnd(
                        ctx.U1, ctx.OpULessThanEqual(ctx.U1, i_base, dyn_idx_cap),
                        ctx.OpULessThanEqual(ctx.U1, taken,
                                             ctx.OpISub(ctx.U32[1], dyn_idx_cap, i_base)))};
                    const Id both_fit{ctx.OpLogicalAnd(ctx.U1, v_fits, i_fits)};
                    If(ctx, both_fit, [&] {
                        atomic_add(MESH_FALLBACK_DRAW_WORD, taken);
                        ctx.OpStore(base_var, v_base);
                        ctx.OpStore(index_base_var, i_base);
                    });
                    if (tiered) {
                        If(ctx, ctx.OpLogicalNot(ctx.U1, both_fit), emit_overflow);
                    }
                } else {
                    const Id v_base{atomic_add(MESH_FALLBACK_VERTEX_ALLOC_WORD, v_count)};
                    const Id v_fits{ctx.OpLogicalAnd(ctx.U1, ctx.OpULessThanEqual(ctx.U1, v_base, dyn_v_fit),
                                                     ctx.OpULessThanEqual(ctx.U1, v_count,
                                                                          ctx.OpISub(ctx.U32[1], dyn_v_fit, v_base)))};
                    If(ctx, v_fits, [&] {
                        const Id i_base{atomic_add(MESH_FALLBACK_ALLOC_WORD, taken)};
                        const Id i_fits{ctx.OpLogicalAnd(
                            ctx.U1, ctx.OpULessThanEqual(ctx.U1, i_base, dyn_idx_cap),
                            ctx.OpULessThanEqual(ctx.U1, taken,
                                                 ctx.OpISub(ctx.U32[1], dyn_idx_cap, i_base)))};
                        If(ctx, i_fits, [&] {
                            atomic_add(MESH_FALLBACK_DRAW_WORD, taken);
                            ctx.OpStore(base_var, v_base);
                            ctx.OpStore(index_base_var, i_base);
                        });
                        if (tiered) {
                            If(ctx, ctx.OpLogicalNot(ctx.U1, i_fits), emit_overflow);
                        }
                    });
                    if (tiered) {
                        If(ctx, ctx.OpLogicalNot(ctx.U1, v_fits), emit_overflow);
                    }
                }
            } else {
                const Id base{atomic_add(MESH_FALLBACK_ALLOC_WORD, taken)};
                const Id fits{ctx.OpLogicalAnd(ctx.U1, ctx.OpULessThanEqual(ctx.U1, base, dyn_v_fit),
                                               ctx.OpULessThanEqual(ctx.U1, taken,
                                                                    ctx.OpISub(ctx.U32[1], dyn_v_fit, base)))};
                If(ctx, fits, [&] {
                    atomic_add(MESH_FALLBACK_DRAW_WORD, taken);
                    ctx.OpStore(base_var, base);
                });
                if (tiered) {
                    If(ctx, ctx.OpLogicalNot(ctx.U1, fits), emit_overflow);
                }
            }
        });
    });
    Id base{};
    Id index_base{};
    if (single_sg_bcast) {
        base = ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], subgroup, ctx.OpLoad(ctx.U32[1], base_var));
        if (indexed) {
            index_base = ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], subgroup,
                                                             ctx.OpLoad(ctx.U32[1], index_base_var));
        }
    } else {
        Barrier(ctx);
        base = ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_base);
        if (indexed) {
            index_base = ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_index_base);
        }
    }
    If(ctx, ctx.OpINotEqual(ctx.U1, base, none), [&] {
        emit_write_records(base, actual_v_count, index_base, taken, dyn_v_fit, dyn_vtx_off);
    });
    }
    if (ctx.mesh_attributes_global) {
        // (every thread has read what it copies from the region: thread 0 hands the slot on to the ticket a pool's length later)
        Barrier(ctx);
        If(ctx, ctx.OpIEqual(ctx.U1, LocalInvocation(ctx), ctx.u32_zero_value), [&] {
            const Id ticket{ctx.mesh_attribute_ticket};
            const Id slot{ctx.OpBitwiseAnd(ctx.U32[1], ticket, ctx.Const(MESH_FALLBACK_POOL_SLOTS - 1))};
            const Id next{ctx.OpIAdd(ctx.U32[1], ctx.OpShiftRightLogical(ctx.U32[1], ticket, ctx.Const(MESH_FALLBACK_POOL_SLOT_SHIFT)),
                                     ctx.Const(1U))};
            // (an exchange: Sirit's OpAtomicStore is emitted a word too long, and spirv-val and the driver reject it)
            ctx.OpAtomicExchange(ctx.U32[1], PoolWord(ctx, ctx.OpIAdd(ctx.U32[1], slot, ctx.Const(1U))),
                                 ctx.Const(static_cast<u32>(spv::Scope::Device)), ctx.u32_zero_value, next);
        });
    }
}

void StorePosition(EmitContext& ctx, u32 element, Id value) {
    ctx.OpStore(ctx.OpAccessChain(ctx.output_f32, ctx.output_position, ctx.Const(element)), value);
}

void StoreFallbackOutput(EmitContext& ctx, IR::Attribute attribute, Id value) {
    if (IR::IsGeneric(attribute)) {
        const u32 index{IR::GenericAttributeIndex(attribute)};
        const u32 element{IR::GenericAttributeElement(attribute)};
        if (ctx.runtime_info.pack_varyings) {
            const VaryingSlot& slot = ctx.runtime_info.packed_varyings[index * 4 + element];
            if (slot.location >= 32) {
                return;
            }
            const Id var{ctx.packed_output_vars[slot.location]};
            if (!Sirit::ValidId(var)) {
                return;
            }
            ctx.OpStore(ctx.OpAccessChain(ctx.output_f32, var, ctx.Const(static_cast<u32>(slot.component))), value);
            return;
        }
        const GenericElementInfo& info{ctx.output_generics.at(index).at(element)};
        if (!Sirit::ValidId(info.id)) {
            return;
        }
        if (info.num_components == 1) {
            ctx.OpStore(info.id, value);
        } else {
            ctx.OpStore(ctx.OpAccessChain(ctx.output_f32, info.id,
                                          ctx.Const(element - info.first_element)),
                        value);
        }
        return;
    }
    if (attribute == IR::Attribute::PointSize && Sirit::ValidId(ctx.output_point_size)) {
        ctx.OpStore(ctx.output_point_size, value);
    }
}

u32 task_cap(u32 threads) {   // (mma_layout.h task_mesh_cap, the task_mesh_cap setting: mesh workgroups a task may start; 0: one a thread)
    const u32 n = task_mesh_cap;
    return n ? n : threads;
}

void TaskEpilogue(EmitContext& ctx) {
    Barrier(ctx);
    // (claysong) at most one mesh workgroup a task thread: each thread keeps or culls one meshlet (the programs compact them by subgroup
    // ballot). It was 65535, and a payload word a task left unwritten is anything: when the task culled everything, tens of thousands of
    // mesh workgroups for a draw held the GPU past Windows' two seconds, and the device was lost, on about half the first starts
    const Id count{ctx.OpUMin(ctx.U32[1], LoadWord(ctx, PayloadWord(ctx, ctx.Const(1U))),
                              ctx.Const(task_cap(ctx.mesh_threads)))};
    if (ctx.mesh_fallback) {
        // (no OpEmitMeshTasksEXT: lane 0 claims all started slots for this task workgroup in one
        // atomic (MESH_FALLBACK_DISPATCH_WORD) and broadcasts the base through workgroup memory.)
        const Id local{LocalInvocation(ctx)};
        const Id task{WorkgroupId(ctx)};
        const Id first_slot{ctx.OpIMul(ctx.U32[1], task, ctx.Const(ctx.mesh_threads))};
        const Id in_cap{ctx.OpULessThan(ctx.U1, first_slot, ctx.Const(MESH_FALLBACK_CAPACITY))};
        const Id remaining{ctx.OpISub(ctx.U32[1], ctx.Const(MESH_FALLBACK_CAPACITY), first_slot)};
        const Id capped{ctx.OpUMin(ctx.U32[1], count, ctx.Const(ctx.mesh_threads))};
        const Id started_count{ctx.OpSelect(ctx.U32[1], in_cap,
                                            ctx.OpUMin(ctx.U32[1], capped, remaining),
                                            ctx.u32_zero_value)};
        const Id has_work{ctx.OpINotEqual(ctx.U1, started_count, ctx.u32_zero_value)};
        If(ctx, has_work, [&] {
            const bool single_sg_bcast{ctx.MeshSingleSubgroupBroadcast()};
            const Id subgroup{single_sg_bcast ? ctx.Const(static_cast<u32>(spv::Scope::Subgroup)) : Id{}};
            const Id base_var{single_sg_bcast ? ctx.mesh_fallback_epilogue_word : ctx.mesh_fallback_base};
            const Id is_leader{single_sg_bcast
                                   ? ctx.OpGroupNonUniformElect(ctx.U1, subgroup)
                                   : ctx.OpIEqual(ctx.U1, local, ctx.u32_zero_value)};
            If(ctx, is_leader, [&] {
                const Id base{ctx.OpAtomicIAdd(
                    ctx.U32[1],
                    BufferWord(ctx, ctx.mesh_fallback_records_member_index,
                               ctx.Const(MESH_FALLBACK_DISPATCH_WORD)),
                    ctx.Const(static_cast<u32>(spv::Scope::Device)), ctx.u32_zero_value,
                    started_count)};
                ctx.OpStore(base_var, base);
            });
            Id base{};
            if (single_sg_bcast) {
                base = ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], subgroup,
                                                           ctx.OpLoad(ctx.U32[1], base_var));
            } else {
                Barrier(ctx);
                base = ctx.OpLoad(ctx.U32[1], ctx.mesh_fallback_base);
            }
            const Id payload_buf{PushU64(ctx, ctx.mesh_fallback_payload_member_index)};
            If(ctx, ctx.OpULessThan(ctx.U1, local, started_count), [&] {
                const Id index{ctx.OpIAdd(ctx.U32[1], base, local)};
                const Id slot{ctx.OpIAdd(ctx.U32[1], first_slot, local)};
                StoreWord(ctx, BufferWordAt(ctx, payload_buf, index), slot);
            });
            // (the payload once a task workgroup, its threads sharing the words, where its mesh workgroups read it (PayloadWord).
            // A copy a slot was 32 times the writes and the memory: 52 MB a draw at 16384 slots)
            const Id first{ctx.OpIAdd(
                ctx.U32[1], ctx.Const(MESH_FALLBACK_CAPACITY),
                ctx.OpIMul(ctx.U32[1], task, ctx.Const(ctx.mesh_info.payload_words)))};
            Strided(ctx, ctx.mesh_info.payload_words, ctx.mesh_threads, local, [&](Id index) {
                StoreWord(ctx, BufferWordAt(ctx, payload_buf, ctx.OpIAdd(ctx.U32[1], first, index)),
                          LoadWord(ctx, PayloadWord(ctx, index)));
            });
        });
        return;
    }
    const Id one{ctx.Const(1U)};
    // Marker for OpEmitMeshTasksEXT count, 1, 1, payload (PatchMeshInstructions).
    ctx.OpStore(count, one);
    ctx.OpStore(one, ctx.mesh_payload);
    ctx.mesh_tasks_marker = {count, one, one, ctx.mesh_payload};
}

void MeshEpilogue(EmitContext& ctx) {
    const MeshInfo& mesh{ctx.mesh_info};
    if (ctx.mesh_fallback) {
        if (ctx.mesh_direct_out) {
            FlushDirectAttrWrites(ctx);
            FlushDirectIdxWrites(ctx);
            EmitDirectOutClipCull(ctx);
            return;
        }
        MeshFallbackEpilogue(ctx);
        return;
    }
    Barrier(ctx);
    Id count{ctx.OpUMin(ctx.U32[1], ctx.OpLoad(ctx.U32[1], ctx.mesh_primitive_count),
                        ctx.Const(mesh.max_primitives))};
    if (Sirit::ValidId(ctx.num_workgroups)) {
        // (claysong, #1285, as Lichii #1203) keep the NumWorkgroups load live through NIR's dead-code elimination into
        // ac_nir_lower_ngg_ms so RADV < 26.2.5 reserves the mesh grid-size registers (NumWorkgroups.x > 0 for every
        // launched mesh workgroup)
        const Id grid_x{ctx.OpCompositeExtract(ctx.U32[1], ctx.OpLoad(ctx.U32[3], ctx.num_workgroups), 0U)};
        count = ctx.OpSelect(ctx.U32[1], ctx.OpINotEqual(ctx.U1, grid_x, ctx.u32_zero_value), count, ctx.u32_zero_value);
    }
    const Id max_vertices{ctx.Const(mesh.max_vertices)};
    // Marker for OpSetMeshOutputsEXT max_vertices, count (PatchMeshInstructions).
    ctx.OpStore(max_vertices, count);
    ctx.mesh_outputs_marker = {max_vertices, count};

    const Id invocation{LocalInvocation(ctx)};
    const u32 threads{ctx.mesh_threads};
    const bool convert_depth{ctx.runtime_info.convert_depth_mode && !ctx.profile.support_native_ndc &&
                             Sirit::ValidId(ctx.output_position)};
    const u32 vertex_lines{static_cast<u32>(mesh.vertex_lines.size())};
    for (u32 first = 0; first < mesh.max_vertices; first += threads) {
        const Id vertex{ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first))};
        const auto copy = [&] {
            for (const auto& d : ctx.mesh_vertex_defaults) {
                for (u32 c = 0; c < 4; ++c) {
                    if (d.missing & (1U << c)) {
                        ctx.OpStore(ctx.OpAccessChain(ctx.output_f32, d.variable, vertex, ctx.Const(c)),
                                    ctx.Const((d.alpha_mask & (1U << c)) ? 1.0f : 0.0f));
                    }
                }
            }
            CopyLines(ctx, vertex, 0, vertex_lines, ctx.mesh_vertex_targets);
            if (convert_depth) {
                ConvertDepth(ctx, vertex);
            }
        };
        if (first + threads > mesh.max_vertices) {
            If(ctx, ctx.OpULessThan(ctx.U1, vertex, max_vertices), copy);
        } else {
            copy();
        }
    }
    const u32 primitive_lines{static_cast<u32>(mesh.primitive_lines.size())};
    for (u32 first = 0; first < mesh.max_primitives; first += threads) {
        const Id primitive{ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first))};
        If(ctx, ctx.OpULessThan(ctx.U1, primitive, count), [&] {
            // Vertex indices: map bytes 4 + 3 * primitive (lines: 4 + 2 * primitive, points: 4 + primitive).
            const u32 corners{mesh.Corners()};
            const Id byte{ctx.OpIAdd(ctx.U32[1], ctx.OpIMul(ctx.U32[1], primitive, ctx.Const(corners)),
                                     ctx.Const(4U))};
            std::array<Id, 3> indices;
            for (u32 element = 0; element < corners; ++element) {
                const Id address{ctx.OpIAdd(ctx.U32[1], byte, ctx.Const(element))};
                // (claysong) within the vertices: an index byte the program left unwritten is anything, and an index
                // past the vertex count is undefined (a device fault on NVIDIA)
                indices[element] = Clamped(ctx, LoadMapByte(ctx, address),
                                           mesh.max_vertices);
            }
            const Id output_indices{ctx.TypePointer(spv::StorageClass::Output, ctx.U32[corners])};
            ctx.OpStore(ctx.OpAccessChain(output_indices, ctx.mesh_primitive_indices, primitive),
                        corners == 1 ? indices[0]   // (a point's index is a scalar)
                                     : ctx.OpCompositeConstruct(ctx.U32[corners],
                                                                std::span<const Id>(indices.data(), corners)));
            CopyLines(ctx, primitive, ctx.mesh_primitive_base, primitive_lines,
                      ctx.mesh_primitive_targets);
        });
    }
}
} // Anonymous namespace

namespace {
EmitContext::DirectVertexKey MakeDirectVertexKey(const ResolvedMeshVertex& v, u32 g) {
    EmitContext::DirectVertexKey k{};
    if (!v.whole_vertex_v.IsEmpty()) {
        const IR::Value w{v.whole_vertex_v.Resolve()};
        k.has_whole_vertex = true;
        if (w.IsImmediate()) {
            k.whole_vertex_imm = w.U32();
        } else {
            k.whole_vertex_inst = w.TryInstRecursive();
        }
    } else {
        k.const_group = v.const_group;
        k.const_slot = v.const_slot;
        k.has_dyn_slot = v.has_dyn_slot;
        k.dyn_slot_needs_shr2 = v.dyn_slot_needs_shr2;
        k.dyn_slot_mask = v.dyn_slot_mask;
        if (v.has_dyn_slot) {
            const IR::Value d{v.dyn_slot.Resolve()};
            if (d.IsImmediate()) {
                k.dyn_slot_imm = d.U32();
            } else {
                k.dyn_slot_inst = d.TryInstRecursive();
            }
        }
        k.num_group_terms = static_cast<u32>(v.group_terms.size());
        for (u32 i = 0; i < k.num_group_terms; ++i) {
            const IR::Value gv{v.group_terms[i].value.Resolve()};
            if (gv.IsImmediate()) {
                k.group_imms[i] = gv.U32();
            } else {
                k.group_insts[i] = gv.TryInstRecursive();
            }
            k.group_factors[i] = v.group_terms[i].factor;
            k.group_is_mul[i] = v.group_terms[i].is_mul;
        }
    }
    k.group = g;
    return k;
}

bool SameVertexPart(const EmitContext::DirectVertexKey& a,
                    const EmitContext::DirectVertexKey& b) noexcept {
    return a.whole_vertex_inst == b.whole_vertex_inst &&
           a.whole_vertex_imm == b.whole_vertex_imm &&
           a.has_whole_vertex == b.has_whole_vertex &&
           a.const_group == b.const_group &&
           a.const_slot == b.const_slot &&
           a.dyn_slot_inst == b.dyn_slot_inst &&
           a.dyn_slot_imm == b.dyn_slot_imm &&
           a.dyn_slot_mask == b.dyn_slot_mask &&
           a.has_dyn_slot == b.has_dyn_slot &&
           a.dyn_slot_needs_shr2 == b.dyn_slot_needs_shr2 &&
           a.num_group_terms == b.num_group_terms &&
           a.group_insts == b.group_insts &&
           a.group_imms == b.group_imms &&
           a.group_factors == b.group_factors &&
           a.group_is_mul == b.group_is_mul;
}

void FlushSingleDirectVertexGroup(EmitContext& ctx, Id local_v,
                                  std::span<const size_t> entry_indices, Id records_v_sec,
                                  u32 groups, bool aos_vtx, u64 aos_stride_bytes, u32 v_fit,
                                  bool tiered);

template <typename EvalFn>
Id EvalDirectVertex(EmitContext& ctx, const ResolvedMeshVertex& v, EvalFn&& eval) {
    if (!v.whole_vertex_v.IsEmpty()) {
        return eval(v.whole_vertex_v);
    }
    Id grp{ctx.Const(v.const_group)};
    for (size_t i = 0; i < v.group_terms.size(); ++i) {
        const auto& term{v.group_terms[i]};
        Id val{eval(term.value)};
        if (term.is_mul && term.factor != 1U) {
            val = ctx.OpIMul(ctx.U32[1], val, ctx.Const(term.factor));
        }
        grp = (v.const_group == 0U && i == 0U) ? val : ctx.OpIAdd(ctx.U32[1], grp, val);
    }
    Id vertex{v.const_group == 0U && v.group_terms.empty()
                  ? ctx.u32_zero_value
                  : ctx.OpShiftLeftLogical(ctx.U32[1], grp, ctx.Const(5U))};
    if (v.has_dyn_slot) {
        Id s{eval(v.dyn_slot)};
        if (v.dyn_slot_needs_shr2) {
            s = ctx.OpShiftRightLogical(ctx.U32[1], s, ctx.Const(2U));
        }
        if (v.dyn_slot_mask != ~0U) {
            s = ctx.OpBitwiseAnd(ctx.U32[1], s, ctx.Const(v.dyn_slot_mask));
        }
        vertex = (v.const_group == 0U && v.group_terms.empty())
                     ? s
                     : ctx.OpIAdd(ctx.U32[1], vertex, s);
    } else if (v.const_slot != 0U) {
        vertex = (v.const_group == 0U && v.group_terms.empty())
                     ? ctx.Const(v.const_slot)
                     : ctx.OpIAdd(ctx.U32[1], vertex, ctx.Const(v.const_slot));
    }
    return vertex;
}
} // Anonymous namespace

void EmitMeshFallbackVertexBody(EmitContext& ctx) {
    // (the fragment stage's inputs for the mesh program's per-primitive generics are Flat: the generated vertex
    // stage's outputs must match, and DefineOutputs only knows the stores, not which of them are per-primitive)
    if (ctx.runtime_info.pack_varyings) {
        const Id zero{ctx.f32_zero_value};
        const Id one{ctx.Const(1.0f)};
        for (u32 loc = 0; loc < 32; ++loc) {
            const Id var{ctx.packed_output_vars[loc]};
            if (!Sirit::ValidId(var)) {
                continue;
            }
            if (ctx.packed_flat_outputs.test(loc)) {
                ctx.Decorate(var, spv::Decoration::Flat);
            }
            const u8 am = ctx.packed_output_alpha_mask[loc];
            ctx.OpStore(var, ctx.ConstantComposite(ctx.F32[4], (am & 1u) ? one : zero,
                                                   (am & 2u) ? one : zero, (am & 4u) ? one : zero,
                                                   (am & 8u) ? one : zero));
        }
    } else {
        for (u32 index = 0; index < IR::NUM_GENERICS; ++index) {
            if (!ctx.runtime_info.per_primitive_generics.test(index)) {
                continue;
            }
            for (u32 element = 0; element < 4; ++element) {
                const Id id{ctx.output_generics[index][element].id};
                if (!Sirit::ValidId(id)) {
                    continue;
                }
                bool seen{};
                for (u32 before = 0; before < element; ++before) {
                    seen |= ctx.output_generics[index][before].id.value == id.value;
                }
                if (!seen) {
                    ctx.Decorate(id, spv::Decoration::Flat);
                }
            }
        }
        // (every output component starts at (0,0,0,1), as the native mesh stage's do (6dcf6f1) and a vertex stage's; the record's
        // lines below go over the ones the mesh program wrote. Left undefined, AMD's driver gave the fragment stage whatever its
        // registers held: specks of colour in Forest Village's bushes on an RX 5500M)
        for (u32 index = 0; index < IR::NUM_GENERICS; ++index) {
            for (u32 element = 0; element < 4; ++element) {
                const GenericElementInfo& info{ctx.output_generics[index][element]};
                if (!Sirit::ValidId(info.id)) {
                    continue;
                }
                const Id value{element == 3 ? ctx.Const(1.0f) : ctx.f32_zero_value};
                if (info.num_components == 1) {
                    ctx.OpStore(info.id, value);
                } else {
                    ctx.OpStore(ctx.OpAccessChain(ctx.output_f32, info.id, ctx.Const(element - info.first_element)), value);
                }
            }
        }
    }
    if (Sirit::ValidId(ctx.output_point_size)) {
        ctx.OpStore(ctx.output_point_size, ctx.Const(1.0f));
    }
    for (const auto& [attr_raw, const_bits] : ctx.mesh_info.fallback_const_vertex_attrs) {
        StoreFallbackOutput(ctx, static_cast<IR::Attribute>(attr_raw),
                            ctx.OpBitcast(ctx.F32[1], ctx.Const(const_bits)));
    }
    const MeshInfo& mesh{ctx.mesh_info};
    const u32 vertex_lines{static_cast<u32>(mesh.vertex_lines.size())};
    const u32 primitive_lines{static_cast<u32>(mesh.primitive_lines.size())};
    const u32 words{FallbackRecordWords(mesh)};
    // (BC-1a: the same answer the mesh stage's epilogue took for this program (LaidOutLayout of the same MeshInfo), so a
    // record's read and write agree whatever the switch said)
    const MeshFallbackLayout layout{LaidOutLayout(ctx.runtime_info, mesh)};
    const bool packed{layout == MeshFallbackLayout::Packed4};
    const bool indexed{layout == MeshFallbackLayout::Indexed};
    // (a record a vertex, in the order the mesh workgroups took them (MeshFallbackEpilogue): the indirect draw's count is the
    // records taken, so every one it reaches was written. Its words a record apart (Aos) or a line apart (Soa))
    const bool lines{layout == MeshFallbackLayout::Soa};
    const u32 stride{lines ? MeshFallbackFit(words) : 1U};
    if (packed || indexed) {
        const u32 record_lines{PackedRecordVertexLines(mesh)};
        const u32 groups{record_lines / 4};
        const u32 tail{record_lines % 4};
        const bool use_vfd{MeshFallbackUsesVfd(indexed, record_lines)};
        std::array<Id, 4> position{};
        const auto take = [&](u32 rec_line, Id word_value) {
            const u32 raw{static_cast<u32>(mesh.vertex_lines[PackedSourceLine(mesh, rec_line)])};
            if (raw >= static_cast<u32>(IR::Attribute::PositionX) &&
                raw <= static_cast<u32>(IR::Attribute::PositionW)) {
                position[raw - static_cast<u32>(IR::Attribute::PositionX)] = ctx.OpBitcast(ctx.F32[1], word_value);
            } else {
                StoreFallbackOutput(ctx, IR::Attribute{raw}, ctx.OpBitcast(ctx.F32[1], word_value));
            }
        };
        if (use_vfd) {
            const auto declare_input = [&](Id type, u32 location) {
                const Id ptr_type{ctx.TypePointer(spv::StorageClass::Input, type)};
                const Id var{ctx.AddGlobalVariable(ptr_type, spv::StorageClass::Input)};
                ctx.Decorate(var, spv::Decoration::Location, location);
                ctx.interfaces.push_back(var);
                return var;
            };
            for (u32 g = 0; g < groups; ++g) {
                const Id var{declare_input(ctx.U32[4], g)};
                const Id four{ctx.OpLoad(ctx.U32[4], var)};
                for (u32 c = 0; c < 4; ++c) {
                    take(4 * g + c, ctx.OpCompositeExtract(ctx.U32[1], four, c));
                }
            }
            for (u32 t = 0; t < tail; ++t) {
                const Id var{declare_input(ctx.U32[1], groups + t)};
                take(4 * groups + t, ctx.OpLoad(ctx.U32[1], var));
            }
        } else {
            const Id vertex{ctx.OpLoad(ctx.U32[1], ctx.vertex_index)};
            const bool aos_vtx{MeshFallbackAosVtxActive(indexed, record_lines)};
            const u32 aos_stride_words{MeshFallbackAosStrideWords(record_lines)};
            const u32 fit{indexed ? MeshFallbackFitIndexed(record_lines) : MeshFallbackFitPacked4(record_lines)};
            const u32 base_word{indexed ? MESH_FALLBACK_INDEXED_VERTEX_OFFSET : MESH_FALLBACK_HEADER_WORDS};
            const Id records{PushU64(ctx, ctx.mesh_fallback_records_member_index)};
            const bool tiered{ctx.profile.fb_tiered_arena};
            const Id dyn_v_fit{(tiered && !aos_vtx) ? LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VFIT_WORD))) : Id{}};
            const Id dyn_vtx_off{tiered
                                     ? (indexed ? LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VTX_OFF_WORD)))
                                                : ctx.Const(MESH_FALLBACK_TIERED_HEADER_WORDS))
                                     : Id{}};
            const Id aos_v_base{aos_vtx
                                    ? ctx.OpIAdd(ctx.U32[1], tiered ? dyn_vtx_off : ctx.Const(base_word),
                                                 ctx.OpIMul(ctx.U32[1], vertex, ctx.Const(aos_stride_words)))
                                    : Id{}};
            const auto read4 = [&](u32 g) {
                if (aos_vtx) {
                    const Id word_at{g == 0U ? aos_v_base : ctx.OpIAdd(ctx.U32[1], aos_v_base, ctx.Const(g * 4U))};
                    return LoadVec(ctx, BufferVecAtRO(ctx, records, word_at));
                }
                const Id col_base{tiered
                                      ? (g == 0U ? dyn_vtx_off
                                                 : ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                              ctx.OpIMul(ctx.U32[1], dyn_v_fit, ctx.Const(g * 4U))))
                                      : ctx.Const(base_word + g * 4 * fit)};
                return LoadVec(ctx, BufferVecAtRO(ctx, records,
                                                  ctx.OpIAdd(ctx.U32[1], col_base,
                                                             ctx.OpIMul(ctx.U32[1], vertex, ctx.Const(4U)))));
            };
            const auto read1 = [&](u32 line_col) {
                if (aos_vtx) {
                    return LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.OpIAdd(ctx.U32[1], aos_v_base, ctx.Const(line_col))));
                }
                const Id col_base{tiered
                                      ? ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                   ctx.OpIMul(ctx.U32[1], dyn_v_fit, ctx.Const(line_col)))
                                      : ctx.Const(base_word + line_col * fit)};
                return LoadWord(ctx, BufferWordAtRO(ctx, records,
                                                    ctx.OpIAdd(ctx.U32[1], col_base, vertex)));
            };
            for (u32 g = 0; g < groups; ++g) {
                const Id four{read4(g)};
                for (u32 c = 0; c < 4; ++c) {
                    take(4 * g + c, ctx.OpCompositeExtract(ctx.U32[1], four, c));
                }
            }
            for (u32 t = 0; t < tail; ++t) {
                take(4 * groups + t, read1(4 * groups + t));
            }
        }
        // (OpenGL-style clip space, as the mesh epilogue's ConvertDepth). A record no workgroup wrote, which the draw's
        // count should never reach, holds the area's old bytes: what the vertex outputs from them does not matter
        if (ctx.runtime_info.convert_depth_mode && !ctx.profile.support_native_ndc &&
            Sirit::ValidId(position[2]) && Sirit::ValidId(position[3])) {
            position[2] = ctx.OpFMul(ctx.F32[1], ctx.OpFAdd(ctx.F32[1], position[2], position[3]),
                                     ctx.Const(0.5f));
        }
        for (u32 element = 0; element < 4; ++element) {
            if (Sirit::ValidId(position[element])) {
                StorePosition(ctx, element, position[element]);
            }
        }
        return;
    }
    const bool tiered{ctx.profile.fb_tiered_arena};
    const u32 hdr_words{tiered ? MESH_FALLBACK_TIERED_HEADER_WORDS : MESH_FALLBACK_HEADER_WORDS};
    const Id vertex{ctx.OpLoad(ctx.U32[1], ctx.vertex_index)};
    const Id first{lines ? ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words), vertex)
                         : ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words),
                                      ctx.OpIMul(ctx.U32[1], vertex, ctx.Const(words)))};
    const Id records_ro{(tiered && lines) ? PushU64(ctx, ctx.mesh_fallback_records_member_index) : Id{}};
    const Id dyn_stride{(tiered && lines) ? LoadWord(ctx, BufferWordAtRO(ctx, records_ro, ctx.Const(MESH_FALLBACK_VFIT_WORD)))
                                          : Id{}};
    const Id valid{LoadWord(ctx, BufferWord(ctx, ctx.mesh_fallback_records_member_index, first))};
    const auto read = [&](u32 word) {
        const Id off{Sirit::ValidId(dyn_stride) ? ctx.OpIMul(ctx.U32[1], ctx.Const(word), dyn_stride)
                                                : ctx.Const(word * stride)};
        return ctx.OpBitcast(
            ctx.F32[1],
            LoadWord(ctx, BufferWord(ctx, ctx.mesh_fallback_records_member_index,
                                              ctx.OpIAdd(ctx.U32[1], first, off))));
    };
    std::array<Id, 4> position{};
    const u32 record_vertex_lines{PackedRecordVertexLines(mesh)};
    for (u32 line = 0; line < record_vertex_lines; ++line) {
        const IR::Attribute attribute{mesh.vertex_lines[PackedSourceLine(mesh, line)]};
        const Id value{read(1U + line)};
        const u32 raw{static_cast<u32>(attribute)};
        if (raw >= static_cast<u32>(IR::Attribute::PositionX) &&
            raw <= static_cast<u32>(IR::Attribute::PositionW)) {
            position[raw - static_cast<u32>(IR::Attribute::PositionX)] = value;
        } else {
            StoreFallbackOutput(ctx, attribute, value);
        }
    }
    for (u32 line = 0; line < primitive_lines; ++line) {
        StoreFallbackOutput(ctx, IR::Attribute{mesh.primitive_lines[line]},
                            read(1U + record_vertex_lines + line));
    }
    // (OpenGL-style clip space, as the mesh epilogue's ConvertDepth)
    if (ctx.runtime_info.convert_depth_mode && !ctx.profile.support_native_ndc &&
        Sirit::ValidId(position[2]) && Sirit::ValidId(position[3])) {
        position[2] = ctx.OpFMul(ctx.F32[1], ctx.OpFAdd(ctx.F32[1], position[2], position[3]),
                                 ctx.Const(0.5f));
    }
    for (u32 element = 0; element < 4; ++element) {
        if (Sirit::ValidId(position[element])) {
            StorePosition(ctx, element, position[element]);
        }
    }
    // (a record no mesh workgroup wrote, which the draw's count should never reach: outside the clip volume)
    If(ctx, ctx.OpIEqual(ctx.U1, valid, ctx.u32_zero_value),
       [&] {
           StorePosition(ctx, 0, ctx.f32_zero_value);
           StorePosition(ctx, 1, ctx.f32_zero_value);
           StorePosition(ctx, 2, ctx.f32_zero_value);
           StorePosition(ctx, 3, ctx.Const(-1.0f));
       });
}

Id EmitIsbeRead(EmitContext& ctx, Id address) {
    const auto mesh_workgroup = [&] {
        return ctx.mesh_pack2 ? ctx.mesh_pack2_wg_id
                              : ctx.OpCompositeExtract(ctx.U32[1], ctx.OpLoad(ctx.U32[3], ctx.workgroup_id), 0U);
    };
    if (ctx.stage == Stage::Task) {
        const Id workgroup{mesh_workgroup()};
        if (ctx.mesh_fallback) {
            const Id input{PushU64(ctx, ctx.mesh_fallback_indirect_input_member_index)};
            const Id indirect{ctx.OpINotEqual(ctx.U1, input, ctx.Constant(ctx.U64, u64{0}))};
            // On a direct draw the header's instance count is a valid, read-only word for the unused load.
            const Id base{ctx.OpSelect(ctx.U64, indirect, input, PushU64(ctx, ctx.mesh_fallback_records_member_index))};
            const Id gpu_first{LoadWord(ctx, BufferWordAt(ctx, base, ctx.Const(1U)))};
            const Id first{ctx.OpSelect(ctx.U32[1], indirect, gpu_first, PushU32(ctx, ctx.mesh_first_member_index))};
            return ctx.OpIAdd(ctx.U32[1], workgroup, first);
        }
        if (ctx.wants_mesh_first && Sirit::ValidId(ctx.rescaling_push_constants)) {
            // (claysong) + the draw's first workgroup: NVN draws [first, first + count). Without it every draw began at 0: the
            // foliage's draws (first up to ~1900) drew the first records again and again, and the forest had no leaves
            const Id table{ctx.OpLoad(ctx.U64, ctx.OpAccessChain(ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U64),
                                                                  ctx.rescaling_push_constants, ctx.Const(ctx.mesh_first_member_index)))};
            const Id draw{ctx.OpLoad(ctx.U32[1], ctx.draw_index)};
            const Id at{ctx.OpIAdd(ctx.U64, table, ctx.OpUConvert(ctx.U64, ctx.OpIMul(ctx.U32[1], draw, ctx.Const(16U))))};
            const Id member{ctx.OpAccessChain(ctx.mesh_first_member_pointer, ctx.OpConvertUToPtr(ctx.mesh_first_block_pointer, at),
                                              ctx.Const(0U))};
            const Id first{ctx.OpLoad(ctx.U32[1], member, spv::MemoryAccessMask::Aligned, 4U)};
            return ctx.OpIAdd(ctx.U32[1], workgroup, first);
        }
        return workgroup; // the input region holds the workgroup index (VERTEX_ID)
    }
    if (ctx.mesh_fallback && !ctx.runtime_info.mesh_fallback_task && !Sirit::ValidId(ctx.mesh_payload)) {
        const Id is_word0{ctx.OpIEqual(ctx.U1, ctx.OpShiftRightLogical(ctx.U32[1], address, ctx.Const(2U)),
                                       ctx.u32_zero_value)};
        return ctx.OpSelect(ctx.U32[1], is_word0, mesh_workgroup(), ctx.u32_zero_value);
    }
    const Id index{ctx.OpShiftRightLogical(ctx.U32[1], address, ctx.Const(2U))};
    const Id pointer{PayloadWord(ctx, index)};
    const Id word{ctx.mesh_fallback ? LoadWord(ctx, pointer) : ctx.OpLoad(ctx.U32[1], pointer)};   // (the fallback's: a device address)
    // (claysong) a fallback mesh workgroup is a slot, task workgroup * threads + its index: address 0 is that index in its task,
    // from 0 as OpEmitMeshTasksEXT numbers them. It was the slot, which picked a meshlet past the end of every task's list
    const Id within{ctx.mesh_fallback && ctx.runtime_info.mesh_fallback_task
                        ? ctx.OpUMod(ctx.U32[1], FallbackSlot(ctx), ctx.Const(ctx.runtime_info.mesh_fallback_task_threads))
                        : mesh_workgroup()};
    return ctx.OpSelect(ctx.U32[1], ctx.OpIEqual(ctx.U1, address, ctx.u32_zero_value), within,
                        word);
}

/// (claysong) ISBERD.O: the word EmitIsbeWriteAttribute writes at that address, read back (a task program reads its
/// payload: one of the game's task programs stopped at it)
Id EmitIsbeReadOutput(EmitContext& ctx, Id address) {
    const Id index{ctx.OpShiftRightLogical(ctx.U32[1], address, ctx.Const(2U))};
    if (ctx.stage == Stage::Task) {
        return ctx.OpLoad(ctx.U32[1], PayloadWord(ctx, index));
    }
    return LoadAttribute(ctx, Clamped(ctx, index, ctx.mesh_attribute_words));
}

namespace {
[[nodiscard]] inline bool MeshVertGroupActive() noexcept {
    return Shader::W76MeshVertGroupEnabled() || Shader::W84cMeshLoopStreamEnabled();
}
} // namespace

void EmitIsbeWriteAttribute(EmitContext& ctx, IR::Inst* inst, Id address, Id value) {
    if (ctx.mesh_direct_out) {
        const auto it{ctx.mesh_direct_resolved_attrs.find(inst)};
        if (it == ctx.mesh_direct_resolved_attrs.end()) {
            return;
        }
        const u32 rec_line{ctx.mesh_line_remap[it->second.line]};
        if (rec_line == ~0U) {
            return;
        }
        const u32 record_lines{PackedRecordVertexLines(ctx.mesh_info)};
        const u32 groups{record_lines / 4U};
        const u32 group{rec_line / 4U};
        const u32 comp{rec_line % 4U};
        const auto eval = [&](const IR::Value& v) { return ctx.Def(v); };
        const EmitContext::DirectVertexKey key{MakeDirectVertexKey(it->second, group)};
        EmitContext::PendingDirectVec4* slot{};
        for (auto& entry : ctx.bb_direct_pending) {
            if (entry.key == key) {
                slot = &entry;
                break;
            }
        }
        if (!slot) {
            Id vertex_id{};
            if (MeshVertGroupActive()) {
                for (const auto& entry : ctx.bb_direct_pending) {
                    if (SameVertexPart(entry.key, key)) {
                        vertex_id = entry.vertex;
                        break;
                    }
                }
            }
            if (!Sirit::ValidId(vertex_id)) {
                vertex_id = EvalDirectVertex(ctx, it->second, eval);
            }
            ctx.bb_direct_pending.push_back({
                .key = key,
                .vertex = vertex_id,
                .vals = {},
                .lane_mask = 0U,
            });
            slot = &ctx.bb_direct_pending.back();
        }
        slot->vals[comp] = value;
        slot->lane_mask |= static_cast<u8>(1U << comp);
        if (MeshVertGroupActive() && Shader::W82VgprMeshSpillEnabled()) {
            bool ready_to_flush{false};
            for (auto& vc : ctx.bb_vertex_remaining_writes) {
                if (SameVertexPart(vc.key, key)) {
                    if (vc.remaining > 0U) {
                        --vc.remaining;
                    }
                    ready_to_flush = (vc.remaining == 0U);
                    break;
                }
            }
            if (ready_to_flush && ctx.mesh_direct_alloc_emitted &&
                Sirit::ValidId(ctx.mesh_direct_v_count)) {
                const Id local_v{slot->vertex};
                std::vector<size_t> flush_indices;
                flush_indices.reserve(ctx.bb_direct_pending.size());
                for (size_t idx = 0; idx < ctx.bb_direct_pending.size(); ++idx) {
                    if (ctx.bb_direct_pending[idx].vertex.value == local_v.value &&
                        SameVertexPart(ctx.bb_direct_pending[idx].key, key)) {
                        flush_indices.push_back(idx);
                    }
                }
                if (!flush_indices.empty()) {
                    const u32 rec_lines{PackedRecordVertexLines(ctx.mesh_info)};
                    const u32 rec_groups{rec_lines / 4U};
                    const bool aos_vtx{MeshFallbackAosVtxActive(true, rec_lines)};
                    const u64 aos_stride_bytes{MeshFallbackAosStrideBytes(rec_lines)};
                    const u32 v_fit{MeshFallbackFitIndexed(rec_lines)};
                    const bool tiered{ctx.profile.fb_tiered_arena};
                    const Id records_v_sec{
                        tiered
                            ? (Shader::W94TieredZeroOhEnabled()
                                   ? ctx.OpIAdd(ctx.U64, ctx.mesh_direct_records,
                                                ctx.OpShiftLeftLogical(ctx.U64, ctx.OpUConvert(ctx.U64, ctx.mesh_tiered_vtx_off),
                                                                       ctx.Const(2U)))
                                   : ctx.mesh_tiered_vtx_sec)
                            : ctx.OpIAdd(ctx.U64, ctx.mesh_direct_records,
                                         ctx.Constant(ctx.U64, u64{MESH_FALLBACK_INDEXED_VERTEX_OFFSET} * 4ULL))};
                    FlushSingleDirectVertexGroup(ctx, local_v, flush_indices, records_v_sec,
                                                 rec_groups, aos_vtx, aos_stride_bytes, v_fit,
                                                 tiered);
                    Shader::GetW82VgprStats().mesh_vgrp_stream.fetch_add(1, std::memory_order_relaxed);
                    if (Shader::W84cMeshLoopStreamEnabled()) {
                        Shader::GetW84cShaderStats().mesh_vgrp_flushes.fetch_add(1, std::memory_order_relaxed);
                    }
                    size_t dst{0};
                    size_t fi{0};
                    for (size_t idx = 0; idx < ctx.bb_direct_pending.size(); ++idx) {
                        if (fi < flush_indices.size() && flush_indices[fi] == idx) {
                            ++fi;
                            continue;
                        }
                        if (dst != idx) {
                            ctx.bb_direct_pending[dst] = ctx.bb_direct_pending[idx];
                        }
                        ++dst;
                    }
                    ctx.bb_direct_pending.resize(dst);
                }
            }
            return;
        }
        if (!MeshVertGroupActive() && slot->lane_mask == 0xFU && group < groups) {
            const Id packed{ctx.OpCompositeConstruct(ctx.U32[4], slot->vals[0], slot->vals[1],
                                                     slot->vals[2], slot->vals[3])};
            ctx.OpFunctionCall(ctx.void_id, ctx.mesh_direct_store_vec4_func,
                               ctx.mesh_direct_records, slot->vertex, ctx.Const(group), packed,
                               ctx.mesh_direct_v_base, ctx.mesh_direct_v_count);
            *slot = ctx.bb_direct_pending.back();
            ctx.bb_direct_pending.pop_back();
        }
        return;
    }
    const Id index{ctx.OpShiftRightLogical(ctx.U32[1], address, ctx.Const(2U))};
    if (ctx.stage == Stage::Task) {
        StoreWord(ctx, PayloadWord(ctx, index), value);
        return;
    }
    if (ctx.mesh_attributes_compacted) {
        const auto resolved{TryResolveMeshVertexLine(inst->Arg(0), ctx.mesh_info, ctx.mesh_threads)};
        const u32 src_line{*resolved};
        const u32 dst_line{ctx.mesh_line_remap[src_line]};
        if (dst_line == ~0U) {
            return;
        }
        const u32 orig_lines{static_cast<u32>(ctx.mesh_info.vertex_lines.size())};
        const u32 compact_lines{static_cast<u32>(ctx.mesh_info.fallback_vertex_lines.size())};
        const u32 vertex_groups{Common::DivCeil(ctx.mesh_info.max_vertices, 32U)};
        const Id slot{ctx.OpBitwiseAnd(ctx.U32[1], index, ctx.Const(31U))};
        Id compact_index{ctx.OpIAdd(ctx.U32[1], slot, ctx.Const(dst_line * 32U))};
        if (vertex_groups == 2U) {
            const Id line_idx{ctx.OpShiftRightLogical(ctx.U32[1], index, ctx.Const(5U))};
            const Id in_second{ctx.OpUGreaterThanEqual(ctx.U1, line_idx, ctx.Const(orig_lines))};
            const Id group_off{ctx.OpSelect(ctx.U32[1], in_second, ctx.Const(compact_lines * 32U),
                                            ctx.u32_zero_value)};
            compact_index = ctx.OpIAdd(ctx.U32[1], compact_index, group_off);
        } else if (vertex_groups > 2U) {
            const Id line_idx{ctx.OpShiftRightLogical(ctx.U32[1], index, ctx.Const(5U))};
            const Id group{ctx.OpUDiv(ctx.U32[1], line_idx, ctx.Const(orig_lines))};
            const Id group_off{ctx.OpIMul(ctx.U32[1], group, ctx.Const(compact_lines * 32U))};
            compact_index = ctx.OpIAdd(ctx.U32[1], compact_index, group_off);
        }
        StoreAttribute(ctx, Clamped(ctx, compact_index, ctx.mesh_attribute_words), value);
        return;
    }
    StoreAttribute(ctx, Clamped(ctx, index, ctx.mesh_attribute_words), value);
}

namespace {
bool PeelDirectIdxAddr(const IR::Value& raw, boost::container::small_vector<const IR::Inst*, 4>& terms,
                       u64& imm_sum, int depth = 0) {
    const IR::Value v{raw.Resolve()};
    if (v.IsImmediate()) {
        const u32 c{v.U32()};
        if (c >= 0x10000000U || imm_sum + c >= 0x10000000ULL) {
            return false;
        }
        imm_sum += c;
        return true;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    if (depth < 6 && inst->GetOpcode() == IR::Opcode::IAdd32) {
        return PeelDirectIdxAddr(inst->Arg(0), terms, imm_sum, depth + 1) &&
               PeelDirectIdxAddr(inst->Arg(1), terms, imm_sum, depth + 1);
    }
    if (terms.size() >= 4) {
        return false;
    }
    terms.push_back(inst);
    return true;
}

bool DecomposeDirectIdxAddr(const IR::Value& addr_val, EmitContext::DirectIdxKey& out_key,
                            u32& out_const_off) {
    boost::container::small_vector<const IR::Inst*, 4> terms;
    u64 imm_sum{0ULL};
    if (!PeelDirectIdxAddr(addr_val, terms, imm_sum)) {
        return false;
    }
    std::sort(terms.begin(), terms.end());
    out_key = {};
    out_key.num_terms = static_cast<u8>(terms.size());
    for (size_t i = 0; i < terms.size(); ++i) {
        out_key.base_terms[i] = terms[i];
    }
    if (imm_sum >= 4ULL) {
        out_key.sub4 = false;
        out_const_off = static_cast<u32>(imm_sum - 4ULL);
    } else {
        out_key.sub4 = true;
        out_const_off = static_cast<u32>(imm_sum);
    }
    return true;
}
} // Anonymous namespace

void EmitIsbeWriteMapU8(EmitContext& ctx, const IR::Value& addr_val, Id value) {
    if (ctx.stage != Stage::Mesh) {
        throw NotImplementedException("Stage buffer map write outside mesh programs");
    }
    if (ctx.mesh_direct_out) {
        if (Shader::W73MeshDirectIdxVecEnabled()) {
            EmitContext::DirectIdxKey key{};
            u32 const_off{0U};
            if (DecomposeDirectIdxAddr(addr_val, key, const_off)) {
                auto& p{ctx.bb_direct_idx_pending};
                if (p.active && p.key == key &&
                    const_off == p.start_const + p.count && p.count < 8U) {
                    p.raw_vals[p.count++] = value;
                    return;
                }
                if (p.active) {
                    FlushDirectIdxWrites(ctx);
                }
                p.active = true;
                p.key = key;
                p.start_const = const_off;
                p.count = 1U;
                p.raw_vals[0] = value;
                return;
            }
            if (ctx.bb_direct_idx_pending.active) {
                FlushDirectIdxWrites(ctx);
            }
        }
        const Id address{ctx.Def(addr_val)};
        const Id idx_off{ctx.OpISub(ctx.U32[1], address, ctx.Const(4U))};
        if (Shader::W82MeshInlineIdxEnabled()) {
            st_w82_mesh_inline_idx_sites.fetch_add(1, std::memory_order_relaxed);
            const u32 hdr_words{ctx.profile.fb_tiered_arena ? MESH_FALLBACK_TIERED_HEADER_WORDS
                                                            : MESH_FALLBACK_HEADER_WORDS};
            If(ctx, ctx.OpULessThan(ctx.U1, idx_off, ctx.mesh_direct_taken), [&] {
                const Id clamped_v{ctx.OpUMin(ctx.U32[1], ctx.OpBitwiseAnd(ctx.U32[1], value, ctx.Const(0xffU)),
                                              ctx.OpISub(ctx.U32[1], ctx.mesh_direct_v_count, ctx.Const(1U)))};
                const Id global_idx{ctx.OpIAdd(ctx.U32[1], ctx.mesh_direct_v_base, clamped_v)};
                const Id word{ctx.OpIAdd(ctx.U32[1],
                                         ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words), ctx.mesh_direct_i_base),
                                         idx_off)};
                StoreWord(ctx, BufferWordAt(ctx, ctx.mesh_direct_records, word), global_idx);
            });
        } else {
            ctx.OpFunctionCall(ctx.void_id, ctx.mesh_direct_store_idx_func, ctx.mesh_direct_records,
                               idx_off, value, ctx.mesh_direct_v_base, ctx.mesh_direct_i_base,
                               ctx.mesh_direct_v_count, ctx.mesh_direct_taken);
        }
        return;
    }
    const Id address{ctx.Def(addr_val)};
    const Id idx{Clamped(ctx, address, ctx.mesh_map_bytes)};
    if (ctx.mesh_map_packed) {
        const Id word_idx{ctx.OpShiftRightLogical(ctx.U32[1], idx, ctx.Const(2U))};
        const Id shift{ctx.OpShiftLeftLogical(
            ctx.U32[1], ctx.OpBitwiseAnd(ctx.U32[1], idx, ctx.Const(3U)), ctx.Const(3U))};
        const Id ptr{ctx.OpAccessChain(ctx.mesh_shared_u32, ctx.mesh_map, word_idx)};
        const Id wg{ctx.Const(static_cast<u32>(spv::Scope::Workgroup))};
        const Id clear_mask{
            ctx.OpNot(ctx.U32[1], ctx.OpShiftLeftLogical(ctx.U32[1], ctx.Const(0xffU), shift))};
        ctx.OpAtomicAnd(ctx.U32[1], ptr, wg, ctx.u32_zero_value, clear_mask);
        const Id byte_val{ctx.OpShiftLeftLogical(
            ctx.U32[1], ctx.OpBitwiseAnd(ctx.U32[1], value, ctx.Const(0xffU)), shift)};
        ctx.OpAtomicOr(ctx.U32[1], ptr, wg, ctx.u32_zero_value, byte_val);
        return;
    }
    ctx.OpStore(SharedWord(ctx, ctx.mesh_map, idx),
                ctx.OpBitwiseAnd(ctx.U32[1], value, ctx.Const(0xffU)));
}

void EmitIsbeWriteMapU32(EmitContext& ctx, const IR::Value& address, Id value) {
    // The primitive count: the map is written from its end, so its first word is at byte 3.
    if (ctx.stage != Stage::Mesh || !address.IsImmediate() || address.U32() != 3) {
        throw NotImplementedException("32-bit stage buffer map write");
    }
    if (ctx.mesh_direct_out) {
        ctx.OpStore(ctx.mesh_direct_pcount_var, value);
        if (!ctx.mesh_direct_reconverge_at_block_entry) {
            EmitDirectOutReconvergeAlloc(ctx);
        }
        return;
    }
    ctx.OpStore(ctx.mesh_primitive_count, value);
}

namespace {
Id EvalPureAtReconverge(EmitContext& ctx, const IR::Value& val,
                        std::unordered_map<const IR::Inst*, Id>& memo) {
    const IR::Value resolved{val.Resolve()};
    if (resolved.IsImmediate()) {
        return ctx.Def(resolved);
    }
    const IR::Inst* const inst{resolved.TryInstRecursive()};
    if (!inst) {
        throw LogicError("Invalid non-inst value in EvalPureAtReconverge");
    }
    if (ctx.mesh_direct_pre_reconverge_insts.contains(inst)) {
        const Id def{inst->Definition<Id>()};
        if (!Sirit::ValidId(def)) {
            throw LogicError("Missing pre-reconverge definition in EvalPureAtReconverge");
        }
        return def;
    }
    if (const auto it = memo.find(inst); it != memo.end()) {
        return it->second;
    }
    const auto eval = [&](const IR::Value& arg) -> Id {
        return EvalPureAtReconverge(ctx, arg, memo);
    };
    Id result{};
    switch (inst->GetOpcode()) {
    case IR::Opcode::LaneId:
        result = EmitLaneId(ctx);
        break;
    case IR::Opcode::SubgroupEqMask:
        result = EmitSubgroupEqMask(ctx);
        break;
    case IR::Opcode::SubgroupLtMask:
        result = EmitSubgroupLtMask(ctx);
        break;
    case IR::Opcode::SubgroupLeMask:
        result = EmitSubgroupLeMask(ctx);
        break;
    case IR::Opcode::SubgroupGtMask:
        result = EmitSubgroupGtMask(ctx);
        break;
    case IR::Opcode::SubgroupGeMask:
        result = EmitSubgroupGeMask(ctx);
        break;
    case IR::Opcode::LocalInvocationId:
        result = EmitLocalInvocationId(ctx);
        break;
    case IR::Opcode::WorkgroupId:
        result = EmitWorkgroupId(ctx);
        break;
    case IR::Opcode::InvocationId:
        result = EmitInvocationId(ctx);
        break;
    case IR::Opcode::ConditionRef:
        result = eval(inst->Arg(0));
        break;
    case IR::Opcode::CompositeExtractU32x2:
    case IR::Opcode::CompositeExtractU32x3:
    case IR::Opcode::CompositeExtractU32x4:
        result = ctx.OpCompositeExtract(ctx.U32[1], eval(inst->Arg(0)), inst->Arg(1).U32());
        break;
    case IR::Opcode::CompositeConstructU32x2:
        result = ctx.OpCompositeConstruct(ctx.U32[2], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::CompositeConstructU32x3:
        result = ctx.OpCompositeConstruct(ctx.U32[3], eval(inst->Arg(0)), eval(inst->Arg(1)),
                                          eval(inst->Arg(2)));
        break;
    case IR::Opcode::CompositeConstructU32x4:
        result = ctx.OpCompositeConstruct(ctx.U32[4], eval(inst->Arg(0)), eval(inst->Arg(1)),
                                          eval(inst->Arg(2)), eval(inst->Arg(3)));
        break;
    case IR::Opcode::ShiftLeftLogical32:
        result = ctx.OpShiftLeftLogical(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::ShiftRightLogical32:
        result = ctx.OpShiftRightLogical(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::ShiftRightArithmetic32:
        result = ctx.OpShiftRightArithmetic(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::IAdd32:
        result = ctx.OpIAdd(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::ISub32:
        result = ctx.OpISub(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::IMul32:
        result = ctx.OpIMul(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::UMulHigh32:
        result = EmitUMulHigh32(ctx, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::UDiv32:
        result = ctx.OpUDiv(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::BitwiseAnd32:
        result = ctx.OpBitwiseAnd(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::BitwiseOr32:
        result = ctx.OpBitwiseOr(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::BitwiseXor32:
        result = ctx.OpBitwiseXor(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::BitwiseNot32:
        result = ctx.OpNot(ctx.U32[1], eval(inst->Arg(0)));
        break;
    case IR::Opcode::BitFieldInsert:
        result = ctx.OpBitFieldInsert(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)),
                                      eval(inst->Arg(2)), eval(inst->Arg(3)));
        break;
    case IR::Opcode::BitFieldSExtract:
        result = ctx.OpBitFieldSExtract(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)),
                                        eval(inst->Arg(2)));
        break;
    case IR::Opcode::BitFieldUExtract:
        result = ctx.OpBitFieldUExtract(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)),
                                        eval(inst->Arg(2)));
        break;
    case IR::Opcode::BitReverse32:
        result = ctx.OpBitReverse(ctx.U32[1], eval(inst->Arg(0)));
        break;
    case IR::Opcode::BitCount32:
        result = ctx.OpBitCount(ctx.U32[1], eval(inst->Arg(0)));
        break;
    case IR::Opcode::FindSMsb32:
        result = ctx.OpFindSMsb(ctx.U32[1], eval(inst->Arg(0)));
        break;
    case IR::Opcode::FindUMsb32:
        result = ctx.OpFindUMsb(ctx.U32[1], eval(inst->Arg(0)));
        break;
    case IR::Opcode::SMin32:
        result = EmitSMin32(ctx, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::UMin32:
        result = ctx.OpUMin(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::SMax32:
        result = EmitSMax32(ctx, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::UMax32:
        result = ctx.OpUMax(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::SClamp32: {
        Id value{eval(inst->Arg(0))};
        Id min{eval(inst->Arg(1))};
        Id max{eval(inst->Arg(2))};
        if (ctx.profile.has_broken_signed_operations || ctx.profile.has_broken_spirv_clamp) {
            value = ctx.OpBitcast(ctx.S32[1], value);
            min = ctx.OpBitcast(ctx.S32[1], min);
            max = ctx.OpBitcast(ctx.S32[1], max);
            result = ctx.profile.has_broken_spirv_clamp
                         ? ctx.OpSMax(ctx.S32[1], ctx.OpSMin(ctx.S32[1], value, max), min)
                         : ctx.OpSClamp(ctx.S32[1], value, min, max);
            result = ctx.OpBitcast(ctx.U32[1], result);
        } else {
            result = ctx.OpSClamp(ctx.U32[1], value, min, max);
        }
        break;
    }
    case IR::Opcode::UClamp32: {
        const Id value{eval(inst->Arg(0))};
        const Id min{eval(inst->Arg(1))};
        const Id max{eval(inst->Arg(2))};
        result = ctx.profile.has_broken_spirv_clamp
                     ? ctx.OpUMax(ctx.U32[1], ctx.OpUMin(ctx.U32[1], value, max), min)
                     : ctx.OpUClamp(ctx.U32[1], value, min, max);
        break;
    }
    case IR::Opcode::SelectU1:
        result = ctx.OpSelect(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)), eval(inst->Arg(2)));
        break;
    case IR::Opcode::SelectU32:
        result =
            ctx.OpSelect(ctx.U32[1], eval(inst->Arg(0)), eval(inst->Arg(1)), eval(inst->Arg(2)));
        break;
    case IR::Opcode::SLessThan:
        result = ctx.OpSLessThan(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::ULessThan:
        result = ctx.OpULessThan(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::IEqual:
        result = ctx.OpIEqual(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::SLessThanEqual:
        result = ctx.OpSLessThanEqual(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::ULessThanEqual:
        result = ctx.OpULessThanEqual(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::SGreaterThan:
        result = ctx.OpSGreaterThan(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::UGreaterThan:
        result = ctx.OpUGreaterThan(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::INotEqual:
        result = ctx.OpINotEqual(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::SGreaterThanEqual:
        result = ctx.OpSGreaterThanEqual(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::UGreaterThanEqual:
        result = ctx.OpUGreaterThanEqual(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::LogicalOr:
        result = ctx.OpLogicalOr(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::LogicalAnd:
        result = ctx.OpLogicalAnd(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::LogicalXor:
        result = ctx.OpLogicalNotEqual(ctx.U1, eval(inst->Arg(0)), eval(inst->Arg(1)));
        break;
    case IR::Opcode::LogicalNot:
        result = ctx.OpLogicalNot(ctx.U1, eval(inst->Arg(0)));
        break;
    default:
        throw LogicError("Unsupported opcode {} in EvalPureAtReconverge", inst->GetOpcode());
    }
    memo.emplace(inst, result);
    return result;
}
} // Anonymous namespace

void DeclareMeshEntryVariables(EmitContext& ctx) {
    const Id fn_u32_ptr{ctx.TypePointer(spv::StorageClass::Function, ctx.U32[1])};
    if (ctx.mesh_direct_out) {
        ctx.mesh_direct_pcount_var =
            ctx.AddLocalVariable(fn_u32_ptr, spv::StorageClass::Function);
        if (Shader::W112MeshClipCullEnabled()) {
            ctx.mesh_fallback_epilogue_word =
                ctx.AddLocalVariable(fn_u32_ptr, spv::StorageClass::Function);
        }
        return;
    }
    if (ctx.mesh_fallback &&
        (ctx.stage == Stage::Mesh ||
         (ctx.stage == Stage::Task && ctx.MeshSingleSubgroupBroadcast()))) {
        ctx.mesh_fallback_epilogue_word =
            ctx.AddLocalVariable(fn_u32_ptr, spv::StorageClass::Function);
        if (ctx.stage == Stage::Mesh) {
            ctx.mesh_fallback_epilogue_line =
                ctx.AddLocalVariable(fn_u32_ptr, spv::StorageClass::Function);
            if (Shader::W161MeshEpilogueOptEnabled() && ctx.profile.fb_tiered_arena) {
                ctx.mesh_fallback_epilogue_hdr = ctx.AddLocalVariable(
                    ctx.TypePointer(spv::StorageClass::Function, ctx.U32[4]),
                    spv::StorageClass::Function);
            }
        }
    }
}

void DefineMeshDirectOutFunctions(EmitContext& ctx) {
    const MeshInfo& mesh{ctx.mesh_info};
    const u32 corners{mesh.Corners()};
    const u32 record_lines{PackedRecordVertexLines(mesh)};
    const u32 v_fit{MeshFallbackFitIndexed(record_lines)};
    const bool tiered{ctx.profile.fb_tiered_arena};
    const u32 hdr_words{tiered ? MESH_FALLBACK_TIERED_HEADER_WORDS : MESH_FALLBACK_HEADER_WORDS};
    const Id subgroup{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
    const Id device{ctx.Const(static_cast<u32>(spv::Scope::Device))};
    const Id fn_u32_ptr{ctx.TypePointer(spv::StorageClass::Function, ctx.U32[1])};

    {
        const Id fn_type{ctx.mesh_pack2
                               ? ctx.TypeFunction(ctx.U32[4], ctx.U64, ctx.U32[1], ctx.U32[1],
                                                  ctx.U1, ctx.U32[1])
                               : ctx.TypeFunction(ctx.U32[4], ctx.U64, ctx.U32[1], ctx.U32[1],
                                                  ctx.U1)};
        ctx.mesh_direct_alloc_func =
            ctx.OpFunction(ctx.U32[4], spv::FunctionControlMask::MaskNone, fn_type);
        ctx.Name(ctx.mesh_direct_alloc_func, "mesh_direct_alloc");
        const Id records{ctx.OpFunctionParameter(ctx.U64)};
        const Id pcount{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id local_max_v{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id in_range{ctx.OpFunctionParameter(ctx.U1)};
        const Id lane_id{ctx.mesh_pack2 ? ctx.OpFunctionParameter(ctx.U32[1]) : Id{}};
        ctx.AddLabel();
        const Id v_base_var{ctx.AddLocalVariable(fn_u32_ptr, spv::StorageClass::Function)};
        const Id i_base_var{ctx.AddLocalVariable(fn_u32_ptr, spv::StorageClass::Function)};
        const Id v_count_var{ctx.AddLocalVariable(fn_u32_ptr, spv::StorageClass::Function)};
        const Id taken_var{ctx.AddLocalVariable(fn_u32_ptr, spv::StorageClass::Function)};
        ctx.OpStore(v_base_var, ctx.Const(0xFFFFFFFFU));
        ctx.OpStore(i_base_var, ctx.u32_zero_value);
        ctx.OpStore(v_count_var, ctx.u32_zero_value);
        ctx.OpStore(taken_var, ctx.u32_zero_value);

        const Id guest_lane{ctx.mesh_pack2
                                  ? ctx.OpBitwiseAnd(ctx.U32[1], lane_id, ctx.Const(31U))
                                  : Id{}};
        const Id hi_half{ctx.mesh_pack2
                               ? ctx.OpINotEqual(ctx.U1,
                                                 ctx.OpBitwiseAnd(ctx.U32[1], lane_id,
                                                                  ctx.Const(32U)),
                                                 ctx.u32_zero_value)
                               : Id{}};
        const auto reduce_max32 = [&](Id val) -> Id {
            if (!ctx.mesh_pack2) {
                return ctx.OpGroupNonUniformReduce(spv::Op::OpGroupNonUniformUMax, ctx.U32[1],
                                                   subgroup, spv::GroupOperation::Reduce, val);
            }
            if (!Shader::W166MeshPack2SafeEnabled() &&
                ctx.profile.support_subgroup_clustered &&
                !ctx.profile.has_broken_spirv_subgroup_shuffle) {
                return ctx.OpGroupNonUniformReduce(spv::Op::OpGroupNonUniformUMax, ctx.U32[1],
                                                   subgroup,
                                                   spv::GroupOperation::ClusteredReduce, val,
                                                   ctx.Const(32U));
            }
            Id acc{val};
            for (u32 mask : {16U, 8U, 4U, 2U, 1U}) {
                const Id peer{ctx.OpGroupNonUniformShuffleXor(ctx.U32[1], subgroup, acc,
                                                              ctx.Const(mask))};
                acc = ctx.OpUMax(ctx.U32[1], acc, peer);
            }
            return acc;
        };

        const Id clamped_pcount{ctx.OpUMin(ctx.U32[1], pcount, ctx.Const(mesh.max_primitives))};
        const Id sg_pcount{reduce_max32(clamped_pcount)};
        const Id count{ctx.OpSelect(ctx.U32[1], in_range, sg_pcount, ctx.u32_zero_value)};
        const Id raw_taken{ctx.OpIMul(ctx.U32[1], count, ctx.Const(corners))};
        const Id sg_max_v{reduce_max32(local_max_v)};
        const Id raw_v_count{ctx.OpUMin(ctx.U32[1], ctx.OpIAdd(ctx.U32[1], sg_max_v, ctx.Const(1U)),
                                        ctx.Const(mesh.max_vertices))};

        const Id is_leader{ctx.mesh_pack2
                               ? ctx.OpIEqual(ctx.U1, guest_lane, ctx.u32_zero_value)
                               : ctx.OpGroupNonUniformElect(ctx.U1, subgroup)};
        Id dyn_idx_cap{};
        Id dyn_v_fit{};
        if (tiered && Shader::W94TieredZeroOhEnabled()) {
            const Id hdr12_15{LoadVec(ctx, BufferVecAtRO(ctx, records, ctx.Const(MESH_FALLBACK_INDEX_CAP_WORD)))};
            dyn_idx_cap = ctx.OpCompositeExtract(ctx.U32[1], hdr12_15, 0U);
            dyn_v_fit = ctx.OpCompositeExtract(ctx.U32[1], hdr12_15, 1U);
        } else {
            dyn_idx_cap = tiered
                              ? LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_INDEX_CAP_WORD)))
                              : ctx.Const(MESH_FALLBACK_INDEX_WORDS);
            dyn_v_fit = tiered
                            ? LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VFIT_WORD)))
                            : ctx.Const(v_fit);
        }
        if (ctx.mesh_pack2 && Shader::W106FbPack2AtomCoalesceEnabled() &&
            !Shader::W166MeshPack2SafeEnabled()) {
            // Wave 106 GPU #5: coalesce lo (lane 0) + hi (lane 32) half-warp allocations into
            // a single atomic per counter on lane 0 (-50% L2 atomics on Adreno 750).
            const Id nz_taken{ctx.OpINotEqual(ctx.U1, raw_taken, ctx.u32_zero_value)};
            const Id eff_v{ctx.OpSelect(ctx.U32[1], nz_taken, raw_v_count, ctx.u32_zero_value)};
            const Id v_lo{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, eff_v, ctx.Const(0U))};
            const Id v_hi{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, eff_v, ctx.Const(32U))};
            const Id i_lo{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, raw_taken, ctx.Const(0U))};
            const Id i_hi{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, raw_taken, ctx.Const(32U))};
            const Id total_v{ctx.OpIAdd(ctx.U32[1], v_lo, v_hi)};
            const Id total_i{ctx.OpIAdd(ctx.U32[1], i_lo, i_hi)};
            const Id is_lane0{ctx.OpIEqual(ctx.U1, lane_id, ctx.u32_zero_value)};
            If(ctx, ctx.OpINotEqual(ctx.U1, total_i, ctx.u32_zero_value), [&] {
                If(ctx, is_lane0, [&] {
                    const Id v_base{ctx.OpAtomicIAdd(
                        ctx.U32[1], BufferWordAt(ctx, records, ctx.Const(MESH_FALLBACK_VERTEX_ALLOC_WORD)),
                        device, ctx.u32_zero_value, total_v)};
                    const Id i_base{ctx.OpAtomicIAdd(
                        ctx.U32[1], BufferWordAt(ctx, records, ctx.Const(MESH_FALLBACK_ALLOC_WORD)),
                        device, ctx.u32_zero_value, total_i)};
                    const Id v_fits{ctx.OpLogicalAnd(
                        ctx.U1, ctx.OpULessThanEqual(ctx.U1, v_base, dyn_v_fit),
                        ctx.OpULessThanEqual(ctx.U1, total_v, ctx.OpISub(ctx.U32[1], dyn_v_fit, v_base)))};
                    const Id i_fits{ctx.OpLogicalAnd(
                        ctx.U1, ctx.OpULessThanEqual(ctx.U1, i_base, dyn_idx_cap),
                        ctx.OpULessThanEqual(ctx.U1, total_i, ctx.OpISub(ctx.U32[1], dyn_idx_cap, i_base)))};
                    const Id both_fit{ctx.OpLogicalAnd(ctx.U1, v_fits, i_fits)};
                    If(ctx, both_fit, [&] {
                        ctx.OpAtomicIAdd(ctx.U32[1],
                                         BufferWordAt(ctx, records, ctx.Const(MESH_FALLBACK_DRAW_WORD)),
                                         device, ctx.u32_zero_value, total_i);
                        ctx.OpStore(v_base_var, v_base);
                        ctx.OpStore(i_base_var, i_base);
                        ctx.OpStore(taken_var, ctx.Const(1U));
                    });
                    if (tiered) {
                        If(ctx, ctx.OpLogicalNot(ctx.U1, both_fit), [&] {
                            ctx.OpAtomicOr(ctx.U32[1],
                                           BufferWordAt(ctx, records, ctx.Const(MESH_FALLBACK_OVERFLOW_WORD)),
                                           device, ctx.u32_zero_value, ctx.Const(1U));
                        });
                    }
                });
            });
            const Id fit_ok{ctx.OpINotEqual(
                ctx.U1,
                ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, ctx.OpLoad(ctx.U32[1], taken_var), ctx.Const(0U)),
                ctx.u32_zero_value)};
            const Id base_v0{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, ctx.OpLoad(ctx.U32[1], v_base_var), ctx.Const(0U))};
            const Id base_i0{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, ctx.OpLoad(ctx.U32[1], i_base_var), ctx.Const(0U))};
            const Id half_ok{ctx.OpLogicalAnd(ctx.U1, fit_ok, nz_taken)};
            const Id my_v_base{ctx.OpSelect(ctx.U32[1], hi_half, ctx.OpIAdd(ctx.U32[1], base_v0, v_lo), base_v0)};
            const Id my_i_base{ctx.OpSelect(ctx.U32[1], hi_half, ctx.OpIAdd(ctx.U32[1], base_i0, i_lo), base_i0)};
            const Id out_v_base{ctx.OpSelect(ctx.U32[1], half_ok, my_v_base, ctx.Const(0xFFFFFFFFU))};
            const Id out_i_base{ctx.OpSelect(ctx.U32[1], half_ok, my_i_base, ctx.u32_zero_value)};
            const Id out_v_count{ctx.OpSelect(ctx.U32[1], half_ok, raw_v_count, ctx.u32_zero_value)};
            const Id out_taken{ctx.OpSelect(ctx.U32[1], half_ok, raw_taken, ctx.u32_zero_value)};
            ctx.OpReturnValue(
                ctx.OpCompositeConstruct(ctx.U32[4], out_v_base, out_i_base, out_v_count, out_taken));
            ctx.OpFunctionEnd();
        } else {
        If(ctx, ctx.OpINotEqual(ctx.U1, raw_taken, ctx.u32_zero_value), [&] {
            If(ctx, is_leader, [&] {
                const Id v_base{ctx.OpAtomicIAdd(
                    ctx.U32[1], BufferWordAt(ctx, records, ctx.Const(MESH_FALLBACK_VERTEX_ALLOC_WORD)),
                    device, ctx.u32_zero_value, raw_v_count)};
                const Id i_base{ctx.OpAtomicIAdd(
                    ctx.U32[1], BufferWordAt(ctx, records, ctx.Const(MESH_FALLBACK_ALLOC_WORD)),
                    device, ctx.u32_zero_value, raw_taken)};
                const Id v_fits{ctx.OpLogicalAnd(
                    ctx.U1, ctx.OpULessThanEqual(ctx.U1, v_base, dyn_v_fit),
                    ctx.OpULessThanEqual(ctx.U1, raw_v_count,
                                         ctx.OpISub(ctx.U32[1], dyn_v_fit, v_base)))};
                const Id i_fits{ctx.OpLogicalAnd(
                    ctx.U1, ctx.OpULessThanEqual(ctx.U1, i_base, dyn_idx_cap),
                    ctx.OpULessThanEqual(
                        ctx.U1, raw_taken,
                        ctx.OpISub(ctx.U32[1], dyn_idx_cap, i_base)))};
                const Id both_fit{ctx.OpLogicalAnd(ctx.U1, v_fits, i_fits)};
                If(ctx, both_fit, [&] {
                    ctx.OpAtomicIAdd(ctx.U32[1],
                                     BufferWordAt(ctx, records, ctx.Const(MESH_FALLBACK_DRAW_WORD)),
                                     device, ctx.u32_zero_value, raw_taken);
                    ctx.OpStore(v_base_var, v_base);
                    ctx.OpStore(i_base_var, i_base);
                    ctx.OpStore(v_count_var, raw_v_count);
                    ctx.OpStore(taken_var, raw_taken);
                });
                if (tiered) {
                    If(ctx, ctx.OpLogicalNot(ctx.U1, both_fit), [&] {
                        ctx.OpAtomicOr(ctx.U32[1],
                                       BufferWordAt(ctx, records, ctx.Const(MESH_FALLBACK_OVERFLOW_WORD)),
                                       device, ctx.u32_zero_value, ctx.Const(1U));
                    });
                }
            });
        });

        const auto bcast_u32 = [&](Id var) -> Id {
            const Id val{ctx.OpLoad(ctx.U32[1], var)};
            if (!ctx.mesh_pack2) {
                return ctx.OpGroupNonUniformBroadcastFirst(ctx.U32[1], subgroup, val);
            }
            const Id lo{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, val, ctx.Const(0U))};
            const Id hi{ctx.OpGroupNonUniformBroadcast(ctx.U32[1], subgroup, val, ctx.Const(32U))};
            return ctx.OpSelect(ctx.U32[1], hi_half, hi, lo);
        };
        const Id out_v_base{bcast_u32(v_base_var)};
        const Id out_i_base{bcast_u32(i_base_var)};
        const Id out_v_count{bcast_u32(v_count_var)};
        const Id out_taken{bcast_u32(taken_var)};
        ctx.OpReturnValue(
            ctx.OpCompositeConstruct(ctx.U32[4], out_v_base, out_i_base, out_v_count, out_taken));
        ctx.OpFunctionEnd();
        }
    }

    const bool aos_vtx{MeshFallbackAosVtxActive(true, record_lines)};
    const u32 aos_stride_words{MeshFallbackAosStrideWords(record_lines)};
    {
        const Id fn_type{ctx.TypeFunction(ctx.void_id, ctx.U64, ctx.U32[1], ctx.U32[1], ctx.U32[4],
                                          ctx.U32[1], ctx.U32[1])};
        ctx.mesh_direct_store_vec4_func =
            ctx.OpFunction(ctx.void_id, spv::FunctionControlMask::MaskNone, fn_type);
        ctx.Name(ctx.mesh_direct_store_vec4_func, "mesh_direct_store_vec4");
        const Id records{ctx.OpFunctionParameter(ctx.U64)};
        const Id local_v{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id group{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id values{ctx.OpFunctionParameter(ctx.U32[4])};
        const Id v_base{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id v_count{ctx.OpFunctionParameter(ctx.U32[1])};
        ctx.AddLabel();
        If(ctx, ctx.OpULessThan(ctx.U1, local_v, v_count), [&] {
            const Id dst_v{ctx.OpIAdd(ctx.U32[1], v_base, local_v)};
            Id word{};
            if (aos_vtx) {
                const Id sec_off{tiered ? LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VTX_OFF_WORD)))
                                        : ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET)};
                word = ctx.OpIAdd(ctx.U32[1], sec_off,
                                  ctx.OpIAdd(ctx.U32[1], ctx.OpIMul(ctx.U32[1], dst_v, ctx.Const(aos_stride_words)),
                                             ctx.OpShiftLeftLogical(ctx.U32[1], group, ctx.Const(2U))));
            } else {
                word = tiered
                           ? [&] {
                                 const Id dyn_v_fit{LoadWord(
                                     ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VFIT_WORD)))};
                                 const Id dyn_vtx_off{LoadWord(
                                     ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VTX_OFF_WORD)))};
                                 const Id grp_stride{ctx.OpShiftLeftLogical(ctx.U32[1], dyn_v_fit, ctx.Const(2U))};
                                 return ctx.OpIAdd(
                                     ctx.U32[1], dyn_vtx_off,
                                     ctx.OpIAdd(ctx.U32[1], ctx.OpIMul(ctx.U32[1], group, grp_stride),
                                                ctx.OpShiftLeftLogical(ctx.U32[1], dst_v, ctx.Const(2U))));
                             }()
                           : ctx.OpIAdd(
                                 ctx.U32[1], ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET),
                                 ctx.OpIAdd(ctx.U32[1], ctx.OpIMul(ctx.U32[1], group, ctx.Const(4U * v_fit)),
                                            ctx.OpShiftLeftLogical(ctx.U32[1], dst_v, ctx.Const(2U))));
            }
            StoreVec(ctx, BufferVecAt(ctx, records, word), values);
        });
        ctx.OpReturn();
        ctx.OpFunctionEnd();
    }

    {
        const Id fn_type{tiered
                               ? ctx.TypeFunction(ctx.void_id, ctx.U64, ctx.U32[1], ctx.U32[1], ctx.U32[1],
                                                  ctx.U32[1], ctx.U32[1], ctx.U32[1], ctx.U32[1])
                               : ctx.TypeFunction(ctx.void_id, ctx.U64, ctx.U32[1], ctx.U32[1], ctx.U32[1],
                                                  ctx.U32[1], ctx.U32[1], ctx.U32[1])};
        ctx.mesh_direct_store_word_func =
            ctx.OpFunction(ctx.void_id, spv::FunctionControlMask::MaskNone, fn_type);
        ctx.Name(ctx.mesh_direct_store_word_func, "mesh_direct_store_word");
        const Id records{ctx.OpFunctionParameter(ctx.U64)};
        const Id local_v{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id line_or_base{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id lane_add{tiered ? ctx.OpFunctionParameter(ctx.U32[1]) : Id{}};
        const Id dst_shift{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id value{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id v_base{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id v_count{ctx.OpFunctionParameter(ctx.U32[1])};
        ctx.AddLabel();
        If(ctx, ctx.OpULessThan(ctx.U1, local_v, v_count), [&] {
            const Id dst_v{ctx.OpIAdd(ctx.U32[1], v_base, local_v)};
            Id word{};
            if (aos_vtx) {
                const Id sec_off{tiered ? LoadWord(ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VTX_OFF_WORD)))
                                        : ctx.Const(MESH_FALLBACK_INDEXED_VERTEX_OFFSET)};
                const Id rec_line{tiered ? ctx.OpIAdd(ctx.U32[1], line_or_base, lane_add) : line_or_base};
                word = ctx.OpIAdd(ctx.U32[1], sec_off,
                                  ctx.OpIAdd(ctx.U32[1], ctx.OpIMul(ctx.U32[1], dst_v, ctx.Const(aos_stride_words)),
                                             rec_line));
            } else {
                const Id base_word{tiered
                                       ? [&] {
                                             const Id dyn_v_fit{LoadWord(
                                                 ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VFIT_WORD)))};
                                             const Id dyn_vtx_off{LoadWord(
                                                 ctx, BufferWordAtRO(ctx, records, ctx.Const(MESH_FALLBACK_VTX_OFF_WORD)))};
                                             return ctx.OpIAdd(
                                                 ctx.U32[1],
                                                 ctx.OpIAdd(ctx.U32[1], dyn_vtx_off,
                                                            ctx.OpIMul(ctx.U32[1], line_or_base, dyn_v_fit)),
                                                 lane_add);
                                         }()
                                       : line_or_base};
                word = ctx.OpIAdd(ctx.U32[1], base_word, ctx.OpShiftLeftLogical(ctx.U32[1], dst_v, dst_shift));
            }
            StoreWord(ctx, BufferWordAt(ctx, records, word), value);
        });
        ctx.OpReturn();
        ctx.OpFunctionEnd();
    }

    if (!Shader::W82MeshInlineIdxEnabled()) {
        const Id fn_type{ctx.TypeFunction(ctx.void_id, ctx.U64, ctx.U32[1], ctx.U32[1], ctx.U32[1],
                                          ctx.U32[1], ctx.U32[1], ctx.U32[1])};
        ctx.mesh_direct_store_idx_func =
            ctx.OpFunction(ctx.void_id, spv::FunctionControlMask::MaskNone, fn_type);
        ctx.Name(ctx.mesh_direct_store_idx_func, "mesh_direct_store_idx");
        const Id records{ctx.OpFunctionParameter(ctx.U64)};
        const Id idx_off{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id raw_idx{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id v_base{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id i_base{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id v_count{ctx.OpFunctionParameter(ctx.U32[1])};
        const Id taken{ctx.OpFunctionParameter(ctx.U32[1])};
        ctx.AddLabel();
        If(ctx, ctx.OpULessThan(ctx.U1, idx_off, taken), [&] {
            const Id clamped_v{ctx.OpUMin(ctx.U32[1], ctx.OpBitwiseAnd(ctx.U32[1], raw_idx, ctx.Const(0xffU)),
                                          ctx.OpISub(ctx.U32[1], v_count, ctx.Const(1U)))};
            const Id global_idx{ctx.OpIAdd(ctx.U32[1], v_base, clamped_v)};
            const Id word{ctx.OpIAdd(ctx.U32[1],
                                     ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words), i_base),
                                     idx_off)};
            StoreWord(ctx, BufferWordAt(ctx, records, word), global_idx);
        });
        ctx.OpReturn();
        ctx.OpFunctionEnd();
    }
}

void EmitDirectOutReconvergeAlloc(EmitContext& ctx) {
    if (!ctx.mesh_direct_out || ctx.mesh_direct_alloc_emitted) {
        return;
    }
    ctx.mesh_direct_alloc_emitted = true;
    const Id pcount{ctx.OpLoad(ctx.U32[1], ctx.mesh_direct_pcount_var)};
    Id in_range{ctx.OpULessThan(ctx.U1, FallbackSlot(ctx), ctx.Const(MESH_FALLBACK_CAPACITY))};
    if (ctx.mesh_pack2) {
        in_range = ctx.OpLogicalAnd(ctx.U1, in_range, ctx.mesh_pack2_in_range);
    }
    if (Shader::W79MeshZeroPrimExitEnabled() &&
        (!ctx.mesh_pack2 || Shader::W86MeshDirectPack2Enabled()) &&
        !HasExternalMeshWrites(ctx.info) &&
        ctx.profile.SupportsSubgroupStage(Stage::Compute) && ctx.profile.support_subgroup_arithmetic) {
        const Id subgroup{ctx.Const(static_cast<u32>(spv::Scope::Subgroup))};
        const Id clamped_pc{ctx.OpUMin(ctx.U32[1], pcount, ctx.Const(ctx.mesh_info.max_primitives))};
        Id zero_prims{};
        if (ctx.mesh_pack2) {
            const Id eff_pc{ctx.OpSelect(ctx.U32[1], in_range, clamped_pc, ctx.u32_zero_value)};
            const Id sg64_pc{ctx.OpGroupNonUniformReduce(spv::Op::OpGroupNonUniformUMax, ctx.U32[1],
                                                         subgroup, spv::GroupOperation::Reduce,
                                                         eff_pc)};
            zero_prims = ctx.OpIEqual(ctx.U1, sg64_pc, ctx.u32_zero_value);
        } else {
            const Id sg_pc{ctx.OpGroupNonUniformReduce(spv::Op::OpGroupNonUniformUMax, ctx.U32[1],
                                                       subgroup, spv::GroupOperation::Reduce,
                                                       clamped_pc)};
            const Id has_prims{ctx.OpLogicalAnd(ctx.U1, in_range,
                                                ctx.OpINotEqual(ctx.U1, sg_pc, ctx.u32_zero_value))};
            zero_prims = ctx.OpLogicalNot(ctx.U1, has_prims);
        }
        const Id early_ret_lbl{ctx.OpLabel()};
        const Id cont_lbl{ctx.OpLabel()};
        ctx.OpSelectionMerge(cont_lbl, spv::SelectionControlMask::MaskNone);
        ctx.OpBranchConditional(zero_prims, early_ret_lbl, cont_lbl);
        ctx.AddLabel(early_ret_lbl);
        ctx.OpReturn();
        ctx.AddLabel(cont_lbl);
        ctx.SetCurrentSpirvBlock(cont_lbl);
    }
    std::unordered_map<const IR::Inst*, Id> pure_memo;
    const auto eval = [&](const IR::Value& val) { return EvalPureAtReconverge(ctx, val, pure_memo); };
    Id local_max_v{ctx.u32_zero_value};
    const Id max_v_c{ctx.Const(ctx.mesh_info.max_vertices - 1U)};
    if (ctx.mesh_direct_has_loop_sites || ctx.mesh_direct_conservative_max_v) {
        local_max_v = max_v_c;
    } else {
        for (const auto& site : ctx.mesh_direct_vertex_sites) {
            Id v{ctx.OpUMin(ctx.U32[1], EvalDirectVertex(ctx, site.vertex, eval), max_v_c)};
            if (!site.guards.empty()) {
                Id guard{eval(site.guards.front())};
                for (size_t i = 1; i < site.guards.size(); ++i) {
                    guard = ctx.OpLogicalAnd(ctx.U1, guard, eval(site.guards[i]));
                }
                v = ctx.OpSelect(ctx.U32[1], guard, v, ctx.u32_zero_value);
            }
            local_max_v = ctx.OpUMax(ctx.U32[1], local_max_v, v);
        }
    }
    const Id alloc_res{ctx.mesh_pack2
                           ? ctx.OpFunctionCall(ctx.U32[4], ctx.mesh_direct_alloc_func,
                                                ctx.mesh_direct_records, pcount, local_max_v,
                                                in_range, ctx.subgroup_local_invocation_id_val)
                           : ctx.OpFunctionCall(ctx.U32[4], ctx.mesh_direct_alloc_func,
                                                ctx.mesh_direct_records, pcount, local_max_v,
                                                in_range)};
    ctx.mesh_direct_v_base = ctx.OpCompositeExtract(ctx.U32[1], alloc_res, 0U);
    ctx.mesh_direct_i_base = ctx.OpCompositeExtract(ctx.U32[1], alloc_res, 1U);
    ctx.mesh_direct_v_count = ctx.OpCompositeExtract(ctx.U32[1], alloc_res, 2U);
    ctx.mesh_direct_taken = ctx.OpCompositeExtract(ctx.U32[1], alloc_res, 3U);
}

void FlushDirectIdxWrites(EmitContext& ctx) {
    auto& pending{ctx.bb_direct_idx_pending};
    if (!ctx.mesh_direct_out || !pending.active || pending.count == 0U) {
        pending = {};
        return;
    }
    Id local_off{};
    if (pending.key.num_terms == 0U) {
        local_off = pending.key.sub4 ? ctx.OpISub(ctx.U32[1], ctx.Const(pending.start_const),
                                                  ctx.Const(4U))
                                     : ctx.Const(pending.start_const);
    } else {
        Id base_id{pending.key.base_terms[0]->Definition<Id>()};
        for (u8 i = 1; i < pending.key.num_terms; ++i) {
            base_id = ctx.OpIAdd(ctx.U32[1], base_id, pending.key.base_terms[i]->Definition<Id>());
        }
        local_off = pending.start_const != 0U
                        ? ctx.OpIAdd(ctx.U32[1], base_id, ctx.Const(pending.start_const))
                        : base_id;
        if (pending.key.sub4) {
            local_off = ctx.OpISub(ctx.U32[1], local_off, ctx.Const(4U));
        }
    }
    const u32 n{pending.count};
    const u32 hdr_words{ctx.profile.fb_tiered_arena ? MESH_FALLBACK_TIERED_HEADER_WORDS
                                                    : MESH_FALLBACK_HEADER_WORDS};
    const auto emit_inline_idx = [&](Id off_id, Id raw_val) {
        st_w82_mesh_inline_idx_sites.fetch_add(1, std::memory_order_relaxed);
        If(ctx, ctx.OpULessThan(ctx.U1, off_id, ctx.mesh_direct_taken), [&] {
            const Id clamped_v{ctx.OpUMin(ctx.U32[1], ctx.OpBitwiseAnd(ctx.U32[1], raw_val, ctx.Const(0xffU)),
                                          ctx.OpISub(ctx.U32[1], ctx.mesh_direct_v_count, ctx.Const(1U)))};
            const Id global_idx{ctx.OpIAdd(ctx.U32[1], ctx.mesh_direct_v_base, clamped_v)};
            const Id word{ctx.OpIAdd(ctx.U32[1],
                                     ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words), ctx.mesh_direct_i_base),
                                     off_id)};
            StoreWord(ctx, BufferWordAt(ctx, ctx.mesh_direct_records, word), global_idx);
        });
    };
    if (n == 1U) {
        if (Shader::W82MeshInlineIdxEnabled()) {
            emit_inline_idx(local_off, pending.raw_vals[0]);
        } else {
            ctx.OpFunctionCall(ctx.void_id, ctx.mesh_direct_store_idx_func, ctx.mesh_direct_records,
                               local_off, pending.raw_vals[0], ctx.mesh_direct_v_base,
                               ctx.mesh_direct_i_base, ctx.mesh_direct_v_count, ctx.mesh_direct_taken);
        }
        pending = {};
        return;
    }

    const Id in_start{ctx.OpULessThan(ctx.U1, local_off, ctx.mesh_direct_taken)};
    const Id count_ok{ctx.OpULessThanEqual(ctx.U1, ctx.Const(n), ctx.mesh_direct_taken)};
    const Id end_ok{ctx.OpULessThanEqual(
        ctx.U1, local_off, ctx.OpISub(ctx.U32[1], ctx.mesh_direct_taken, ctx.Const(n)))};
    const Id vcount_ok{
        ctx.OpUGreaterThan(ctx.U1, ctx.mesh_direct_v_count, ctx.u32_zero_value)};
    const Id fast_cond{ctx.OpLogicalAnd(
        ctx.U1, ctx.OpLogicalAnd(ctx.U1, in_start, ctx.OpLogicalAnd(ctx.U1, count_ok, end_ok)),
        vcount_ok)};

    const Id fast_lbl{ctx.OpLabel()};
    const Id else_lbl{ctx.OpLabel()};
    const Id merge_lbl{ctx.OpLabel()};
    ctx.OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
    ctx.OpBranchConditional(fast_cond, fast_lbl, else_lbl);

    ctx.AddLabel(fast_lbl);
    const Id max_v{ctx.OpISub(ctx.U32[1], ctx.mesh_direct_v_count, ctx.Const(1U))};
    std::array<Id, 8> global_vals{};
    for (u32 k = 0; k < n; ++k) {
        const Id masked{
            ctx.OpBitwiseAnd(ctx.U32[1], pending.raw_vals[k], ctx.Const(0xffU))};
        const Id clamped_v{ctx.OpUMin(ctx.U32[1], masked, max_v)};
        global_vals[k] = ctx.OpIAdd(ctx.U32[1], ctx.mesh_direct_v_base, clamped_v);
    }
    const Id word_base{ctx.OpIAdd(
        ctx.U32[1],
        ctx.OpIAdd(ctx.U32[1], ctx.Const(hdr_words), ctx.mesh_direct_i_base),
        local_off)};
    u32 k{0U};
    while (k < n) {
        const Id word_k{k == 0U ? word_base : ctx.OpIAdd(ctx.U32[1], word_base, ctx.Const(k))};
        if (n - k >= 4U) {
            const Id vec4{ctx.OpCompositeConstruct(ctx.U32[4], global_vals[k], global_vals[k + 1U],
                                                   global_vals[k + 2U], global_vals[k + 3U])};
            ctx.OpStore(BufferVecAt(ctx, ctx.mesh_direct_records, word_k), vec4,
                        spv::MemoryAccessMask::Aligned, 4U);
            k += 4U;
        } else if (n - k >= 2U) {
            const Id vec2{
                ctx.OpCompositeConstruct(ctx.U32[2], global_vals[k], global_vals[k + 1U])};
            const Id vec2_addr{ctx.OpIAdd(
                ctx.U64, ctx.mesh_direct_records,
                ctx.OpUConvert(ctx.U64, ctx.OpIMul(ctx.U32[1], word_k, ctx.Const(4U))))};
            ctx.OpStore(ctx.MeshFallbackVec2(vec2_addr), vec2, spv::MemoryAccessMask::Aligned, 4U);
            k += 2U;
        } else {
            StoreWord(ctx, BufferWordAt(ctx, ctx.mesh_direct_records, word_k), global_vals[k]);
            k += 1U;
        }
    }
    ctx.OpBranch(merge_lbl);

    ctx.AddLabel(else_lbl);
    for (u32 j = 0; j < n; ++j) {
        const Id off_j{j == 0U ? local_off : ctx.OpIAdd(ctx.U32[1], local_off, ctx.Const(j))};
        if (Shader::W82MeshInlineIdxEnabled()) {
            emit_inline_idx(off_j, pending.raw_vals[j]);
        } else {
            ctx.OpFunctionCall(ctx.void_id, ctx.mesh_direct_store_idx_func, ctx.mesh_direct_records,
                               off_j, pending.raw_vals[j], ctx.mesh_direct_v_base,
                               ctx.mesh_direct_i_base, ctx.mesh_direct_v_count, ctx.mesh_direct_taken);
        }
    }
    ctx.OpBranch(merge_lbl);

    ctx.AddLabel(merge_lbl);
    ctx.SetCurrentSpirvBlock(merge_lbl);
    pending = {};
}

void PreScanDirectVertexCounts(EmitContext& ctx, const IR::Block& block) {
    ctx.bb_vertex_remaining_writes.clear();
    if (!ctx.mesh_direct_out || !MeshVertGroupActive() ||
        !Shader::W82VgprMeshSpillEnabled()) {
        return;
    }
    for (const IR::Inst& inst : block.Instructions()) {
        if (inst.GetOpcode() != IR::Opcode::IsbeWriteAttribute) {
            continue;
        }
        const auto it{ctx.mesh_direct_resolved_attrs.find(&inst)};
        if (it == ctx.mesh_direct_resolved_attrs.end()) {
            continue;
        }
        if (ctx.mesh_line_remap[it->second.line] == ~0U) {
            continue;
        }
        const EmitContext::DirectVertexKey vkey{MakeDirectVertexKey(it->second, 0U)};
        bool found{false};
        for (auto& entry : ctx.bb_vertex_remaining_writes) {
            if (SameVertexPart(entry.key, vkey)) {
                ++entry.remaining;
                found = true;
                break;
            }
        }
        if (!found) {
            ctx.bb_vertex_remaining_writes.push_back({vkey, 1U});
        }
    }
}

namespace {
void FlushSingleDirectVertexGroup(EmitContext& ctx, Id local_v,
                                  std::span<const size_t> entry_indices, Id records_v_sec,
                                  u32 groups, bool aos_vtx, u64 aos_stride_bytes, u32 v_fit,
                                  bool tiered) {
    If(ctx, ctx.OpULessThan(ctx.U1, local_v, ctx.mesh_direct_v_count), [&] {
        const Id global_v{ctx.OpIAdd(ctx.U32[1], ctx.mesh_direct_v_base, local_v)};
        const Id global_v64{ctx.OpUConvert(ctx.U64, global_v)};
        if (aos_vtx) {
            const Id v_base_addr{
                ctx.OpIAdd(ctx.U64, records_v_sec,
                           ctx.OpIMul(ctx.U64, global_v64, ctx.Constant(ctx.U64, aos_stride_bytes)))};
            for (const size_t idx : entry_indices) {
                const auto& entry{ctx.bb_direct_pending[idx]};
                const u32 g{entry.key.group};
                if (g < groups) {
                    const Id grp_addr{
                        g == 0U ? v_base_addr
                                : ctx.OpIAdd(ctx.U64, v_base_addr, ctx.Constant(ctx.U64, u64{g} * 16ULL))};
                    if (entry.lane_mask == 0xFU) {
                        const Id packed{ctx.OpCompositeConstruct(
                            ctx.U32[4], entry.vals[0], entry.vals[1], entry.vals[2],
                            entry.vals[3])};
                        StoreVec(ctx, ctx.MeshFallbackVec4(grp_addr), packed);
                        continue;
                    }
                    for (u32 c = 0; c < 4U; ++c) {
                        if ((entry.lane_mask & (1U << c)) == 0U) continue;
                        const Id word_addr{
                            c == 0U ? grp_addr
                                    : ctx.OpIAdd(ctx.U64, grp_addr, ctx.Constant(ctx.U64, u64{c} * 4ULL))};
                        StoreWord(ctx, ctx.MeshFallbackWord(word_addr), entry.vals[c]);
                    }
                } else {
                    for (u32 c = 0; c < 4U; ++c) {
                        if ((entry.lane_mask & (1U << c)) == 0U) continue;
                        const u32 rec_line{g * 4U + c};
                        const Id word_addr{
                            ctx.OpIAdd(ctx.U64, v_base_addr, ctx.Constant(ctx.U64, u64{rec_line} * 4ULL))};
                        StoreWord(ctx, ctx.MeshFallbackWord(word_addr), entry.vals[c]);
                    }
                }
            }
            return;
        }
        bool has_vec4_or_partial{false};
        bool has_tail{false};
        for (const size_t idx : entry_indices) {
            if (ctx.bb_direct_pending[idx].key.group < groups) {
                has_vec4_or_partial = true;
            } else {
                has_tail = true;
            }
        }
        const Id v_base_addr{
            has_vec4_or_partial
                ? ctx.OpIAdd(ctx.U64, records_v_sec,
                             ctx.OpShiftLeftLogical(ctx.U64, global_v64, ctx.Const(4U)))
                : Id{}};
        const Id tail_base_addr{
            has_tail
                ? ctx.OpIAdd(ctx.U64, records_v_sec,
                             ctx.OpShiftLeftLogical(ctx.U64, global_v64, ctx.Const(2U)))
                : Id{}};
        const Id local_vfit4{(tiered && has_tail && Shader::W94TieredZeroOhEnabled())
                                 ? ctx.OpShiftLeftLogical(ctx.U64, ctx.OpUConvert(ctx.U64, ctx.mesh_tiered_v_fit), ctx.Const(2U))
                                 : ctx.mesh_tiered_vfit4};
        const Id local_vfit16{(tiered && has_vec4_or_partial && Shader::W94TieredZeroOhEnabled())
                                  ? ctx.OpShiftLeftLogical(ctx.U64, ctx.OpUConvert(ctx.U64, ctx.mesh_tiered_v_fit), ctx.Const(4U))
                                  : ctx.mesh_tiered_vfit16};
        for (const size_t idx : entry_indices) {
            const auto& entry{ctx.bb_direct_pending[idx]};
            const u32 g{entry.key.group};
            if (g < groups) {
                const Id grp_off{
                    tiered ? (g == 1U ? local_vfit16
                                      : ctx.OpIMul(ctx.U64, local_vfit16,
                                                   ctx.Constant(ctx.U64, u64{g})))
                           : ctx.Constant(ctx.U64, u64{g} * u64{v_fit} * 16ULL)};
                const Id grp_addr{
                    g == 0U ? v_base_addr : ctx.OpIAdd(ctx.U64, v_base_addr, grp_off)};
                if (entry.lane_mask == 0xFU) {
                    const Id packed{ctx.OpCompositeConstruct(
                        ctx.U32[4], entry.vals[0], entry.vals[1], entry.vals[2],
                        entry.vals[3])};
                    StoreVec(ctx, ctx.MeshFallbackVec4(grp_addr), packed);
                    continue;
                }
                for (u32 c = 0; c < 4U; ++c) {
                    if ((entry.lane_mask & (1U << c)) == 0U) {
                        continue;
                    }
                    const Id word_addr{
                        c == 0U
                            ? grp_addr
                            : ctx.OpIAdd(ctx.U64, grp_addr,
                                         ctx.Constant(ctx.U64, u64{c} * 4ULL))};
                    StoreWord(ctx, ctx.MeshFallbackWord(word_addr), entry.vals[c]);
                }
            } else {
                for (u32 c = 0; c < 4U; ++c) {
                    if ((entry.lane_mask & (1U << c)) == 0U) {
                        continue;
                    }
                    const u32 rec_line{g * 4U + c};
                    const Id tail_off{
                        tiered ? (rec_line == 1U
                                      ? local_vfit4
                                      : ctx.OpIMul(ctx.U64, local_vfit4,
                                                   ctx.Constant(ctx.U64, u64{rec_line})))
                               : ctx.Constant(ctx.U64, u64{rec_line} * u64{v_fit} * 4ULL)};
                    const Id word_addr{ctx.OpIAdd(ctx.U64, tail_base_addr, tail_off)};
                    StoreWord(ctx, ctx.MeshFallbackWord(word_addr), entry.vals[c]);
                }
            }
        }
    });
}
} // namespace

void FlushDirectAttrWrites(EmitContext& ctx) {
    if (!ctx.mesh_direct_out) {
        return;
    }
    FlushDirectIdxWrites(ctx);
    if (ctx.bb_direct_pending.empty()) {
        return;
    }
    const u32 record_lines{PackedRecordVertexLines(ctx.mesh_info)};
    const u32 groups{record_lines / 4U};
    const bool aos_vtx{MeshFallbackAosVtxActive(true, record_lines)};
    const u64 aos_stride_bytes{MeshFallbackAosStrideBytes(record_lines)};
    const u32 v_fit{MeshFallbackFitIndexed(record_lines)};
    const bool tiered{ctx.profile.fb_tiered_arena};
    if (MeshVertGroupActive()) {
        struct VertexGroup {
            Id vertex{};
            std::vector<size_t> entry_indices;
        };
        std::vector<VertexGroup> v_groups;
        std::unordered_map<u32, size_t> v_group_map;
        v_groups.reserve(ctx.bb_direct_pending.size());
        for (size_t idx = 0; idx < ctx.bb_direct_pending.size(); ++idx) {
            const Id v{ctx.bb_direct_pending[idx].vertex};
            auto [it, inserted] = v_group_map.emplace(v.value, v_groups.size());
            if (inserted) {
                v_groups.push_back(VertexGroup{v, {}});
            }
            v_groups[it->second].entry_indices.push_back(idx);
        }
        const Id records_v_sec{
            tiered
                ? (Shader::W94TieredZeroOhEnabled()
                       ? ctx.OpIAdd(ctx.U64, ctx.mesh_direct_records,
                                    ctx.OpShiftLeftLogical(ctx.U64, ctx.OpUConvert(ctx.U64, ctx.mesh_tiered_vtx_off),
                                                           ctx.Const(2U)))
                       : ctx.mesh_tiered_vtx_sec)
                : ctx.OpIAdd(ctx.U64, ctx.mesh_direct_records,
                             ctx.Constant(ctx.U64, u64{MESH_FALLBACK_INDEXED_VERTEX_OFFSET} * 4ULL))};
        for (const VertexGroup& vg : v_groups) {
            FlushSingleDirectVertexGroup(ctx, vg.vertex, vg.entry_indices, records_v_sec, groups,
                                         aos_vtx, aos_stride_bytes, v_fit, tiered);
        }
        ctx.bb_direct_pending.clear();
        return;
    }
    for (const auto& entry : ctx.bb_direct_pending) {
        const u32 g{entry.key.group};
        if (entry.lane_mask == 0xFU && g < groups) {
            const Id packed{ctx.OpCompositeConstruct(ctx.U32[4], entry.vals[0], entry.vals[1],
                                                     entry.vals[2], entry.vals[3])};
            ctx.OpFunctionCall(ctx.void_id, ctx.mesh_direct_store_vec4_func,
                               ctx.mesh_direct_records, entry.vertex, ctx.Const(g), packed,
                               ctx.mesh_direct_v_base, ctx.mesh_direct_v_count);
            continue;
        }
        for (u32 c = 0; c < 4U; ++c) {
            if ((entry.lane_mask & (1U << c)) == 0U) {
                continue;
            }
            const u32 rec_line{g * 4U + c};
            const u32 dst_shift{g < groups ? 2U : 0U};
            if (tiered) {
                const u32 line_mul{g < groups ? 4U * g : rec_line};
                const u32 lane_add{g < groups ? c : 0U};
                ctx.OpFunctionCall(ctx.void_id, ctx.mesh_direct_store_word_func,
                                   ctx.mesh_direct_records, entry.vertex, ctx.Const(line_mul),
                                   ctx.Const(lane_add), ctx.Const(dst_shift), entry.vals[c],
                                   ctx.mesh_direct_v_base, ctx.mesh_direct_v_count);
            } else {
                const u32 base_word{aos_vtx
                                    ? rec_line
                                    : (g < groups
                                           ? MESH_FALLBACK_INDEXED_VERTEX_OFFSET + g * 4U * v_fit + c
                                           : MESH_FALLBACK_INDEXED_VERTEX_OFFSET + rec_line * v_fit)};
                ctx.OpFunctionCall(ctx.void_id, ctx.mesh_direct_store_word_func,
                                   ctx.mesh_direct_records, entry.vertex, ctx.Const(base_word),
                                   ctx.Const(dst_shift), entry.vals[c], ctx.mesh_direct_v_base,
                                   ctx.mesh_direct_v_count);
            }
        }
    }
    ctx.bb_direct_pending.clear();
}

void EmitMeshPrologue(EmitContext& ctx) {
    // (claysong, mma_layout.h mesh_fallback_shared_warp) the shared warp's lane and its words at zero, before the barriers below
    WarpPrologue(ctx);
    if (ctx.stage == Stage::Task) {
        // (claysong) the count starts at nothing: task payload memory holds whatever the last task left, and a task that keeps no meshlet
        // never writes it. The barrier: every thread has done this before any of them goes on to write the real count
        StoreWord(ctx, PayloadWord(ctx, ctx.Const(1U)), ctx.u32_zero_value);
        Barrier(ctx);
    }
    if (ctx.stage != Stage::Mesh) {
        return;
    }
    if (ctx.mesh_pack2) {
        ctx.mesh_direct_records = PushU64(ctx, ctx.mesh_fallback_records_member_index);
        const Id host_wg{
            ctx.OpCompositeExtract(ctx.U32[1], ctx.OpLoad(ctx.U32[3], ctx.workgroup_id), 0U)};
        const Id half_u32{ctx.OpSelect(ctx.U32[1], ctx.subgroup_hi_half, ctx.Const(1U),
                                       ctx.u32_zero_value)};
        const Id raw_wg_id{ctx.OpIAdd(
            ctx.U32[1], ctx.OpShiftLeftLogical(ctx.U32[1], host_wg, ctx.Const(1U)), half_u32)};
        const Id raw_x{LoadWord(ctx, BufferWordAtRO(ctx, ctx.mesh_direct_records,
                                                    ctx.Const(MESH_FALLBACK_RAW_DISPATCH_WORD)))};
        ctx.mesh_pack2_in_range = ctx.OpULessThan(ctx.U1, raw_wg_id, raw_x);
        ctx.mesh_pack2_wg_id =
            ctx.OpSelect(ctx.U32[1], ctx.mesh_pack2_in_range, raw_wg_id, ctx.u32_zero_value);
    }
    if (ctx.mesh_fallback && ctx.runtime_info.mesh_fallback_task) {
        // (claysong) the slot its task gave this workgroup, from the map at its index of the dispatch (TaskEpilogue). Read here,
        // in the entry block, it serves every use; a load, no branch (see below)
        const Id payload_addr{PushU64(ctx, ctx.mesh_fallback_payload_member_index)};
        ctx.mesh_fallback_slot =
            LoadWord(ctx, BufferWordAtRO(ctx, payload_addr,
                                         Clamped(ctx, WorkgroupId(ctx), MESH_FALLBACK_CAPACITY)));
        const u32 tthreads{ctx.runtime_info.mesh_fallback_task_threads};
        const Id task{(tthreads && (tthreads & (tthreads - 1)) == 0)
                          ? ctx.OpShiftRightLogical(ctx.U32[1], ctx.mesh_fallback_slot,
                                                    ctx.Const(static_cast<u32>(std::countr_zero(tthreads))))
                          : ctx.OpUDiv(ctx.U32[1], ctx.mesh_fallback_slot, ctx.Const(tthreads))};
        const Id first{ctx.OpIAdd(ctx.U32[1], ctx.Const(MESH_FALLBACK_CAPACITY),
                                  ctx.OpIMul(ctx.U32[1], task, ctx.Const(ctx.mesh_info.payload_words)))};
        ctx.mesh_fallback_payload_base =
            ctx.OpIAdd(ctx.U64, payload_addr,
                       ctx.OpUConvert(ctx.U64, ctx.OpShiftLeftLogical(ctx.U32[1], first, ctx.Const(2U))));
    }
    if (ctx.mesh_direct_out) {
        if (!ctx.mesh_pack2) {
            ctx.mesh_direct_records = PushU64(ctx, ctx.mesh_fallback_records_member_index);
        }
        if (ctx.profile.fb_tiered_arena) {
            const u32 record_lines{PackedRecordVertexLines(ctx.mesh_info)};
            const bool aos_vtx{MeshFallbackAosVtxActive(true, record_lines)};
            if (Shader::W94TieredZeroOhEnabled()) {
                const Id hdr12_15{LoadVec(
                    ctx, BufferVecAtRO(ctx, ctx.mesh_direct_records, ctx.Const(MESH_FALLBACK_INDEX_CAP_WORD)))};
                ctx.mesh_tiered_v_fit = ctx.OpCompositeExtract(ctx.U32[1], hdr12_15, 1U);
                ctx.mesh_tiered_vtx_off = ctx.OpCompositeExtract(ctx.U32[1], hdr12_15, 2U);
            } else {
                ctx.mesh_tiered_v_fit = LoadWord(
                    ctx, BufferWordAtRO(ctx, ctx.mesh_direct_records, ctx.Const(MESH_FALLBACK_VFIT_WORD)));
                ctx.mesh_tiered_vtx_off = LoadWord(
                    ctx, BufferWordAtRO(ctx, ctx.mesh_direct_records, ctx.Const(MESH_FALLBACK_VTX_OFF_WORD)));
                const Id vtx_off64{ctx.OpUConvert(ctx.U64, ctx.mesh_tiered_vtx_off)};
                ctx.mesh_tiered_vtx_sec =
                    ctx.OpIAdd(ctx.U64, ctx.mesh_direct_records,
                               ctx.OpShiftLeftLogical(ctx.U64, vtx_off64, ctx.Const(2U)));
                if (!aos_vtx) {
                    const Id vfit64{ctx.OpUConvert(ctx.U64, ctx.mesh_tiered_v_fit)};
                    ctx.mesh_tiered_vfit4 = ctx.OpShiftLeftLogical(ctx.U64, vfit64, ctx.Const(2U));
                    ctx.mesh_tiered_vfit16 = ctx.OpShiftLeftLogical(ctx.U64, vfit64, ctx.Const(4U));
                }
            }
        }
        ctx.OpStore(ctx.mesh_direct_pcount_var, ctx.u32_zero_value);
        if (ctx.mesh_fallback && !ctx.runtime_info.mesh_fallback_task && ctx.mesh_threads &&
            Sirit::ValidId(ctx.mesh_payload)) {
            const Id invocation{LocalInvocation(ctx)};
            for (u32 first = 0; first < ctx.mesh_info.payload_words; first += ctx.mesh_threads) {
                const Id at{Clamped(ctx, ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first)),
                                    ctx.mesh_info.payload_words)};
                ctx.OpStore(ctx.OpAccessChain(ctx.mesh_payload_u32, ctx.mesh_payload, at),
                            ctx.u32_zero_value);
            }
            if (ctx.mesh_info.payload_words) {
                ctx.OpStore(ctx.OpAccessChain(ctx.mesh_payload_u32, ctx.mesh_payload, ctx.u32_zero_value),
                            WorkgroupId(ctx));
            }
            Barrier(ctx);
        }
        return;
    }
    if (ctx.mesh_attributes_global) {
        // (claysong, mma_layout.h mesh_fallback_global_attributes) the workgroup's pool slot, before anything writes the region:
        // thread 0 takes a ticket (a call: no branch here), every thread gets it via subgroup broadcast or shared mem after barrier
        if (ctx.MeshSingleSubgroupBroadcast()) {
            ctx.mesh_attribute_ticket = ctx.OpFunctionCall(ctx.U32[1], ctx.mesh_attribute_claim);
        } else {
            ctx.OpFunctionCall(ctx.void_id, ctx.mesh_attribute_claim, std::array{LocalInvocation(ctx)});
            Barrier(ctx);
            ctx.mesh_attribute_ticket = ctx.OpLoad(ctx.U32[1], ctx.mesh_attribute_ticket_shared);
        }
        const Id slot{ctx.OpBitwiseAnd(ctx.U32[1], ctx.mesh_attribute_ticket, ctx.Const(MESH_FALLBACK_POOL_SLOTS - 1))};
        const Id offset{ctx.OpIMul(ctx.U32[1], slot, ctx.Const(ctx.mesh_attribute_slot_bytes))};
        const Id pool_base{ctx.MeshFallbackAttrPoolBase(PushU64(ctx, ctx.mesh_fallback_records_member_index))};
        ctx.mesh_attribute_base =
            ctx.OpIAdd(ctx.U64,
                       ctx.OpIAdd(ctx.U64, pool_base,
                                  ctx.Constant(ctx.U64, u64{MESH_FALLBACK_POOL_HEADER_BYTES})),
                       ctx.OpUConvert(ctx.U64, offset));
    }
    // (local) The stage buffer's map and attribute regions start at zero, as they come out on NVIDIA: workgroup memory holds
    // whatever the last workgroup on that unit left, and a vertex or an index byte the program left unwritten was that. On an
    // RX 7700S the foliage drawn into the 2400 x 2400 shadow map around Hero came out with hundreds of long thin triangles
    // across the whole map (vertices from other meshlets' leftovers), dark lines on the ground, the water and Hero that
    // changed every frame. Zeroed, such a primitive is (0,0,0): no area. Straight-line stores, each clamped into its array
    // (no branch: see below)
    if (ctx.mesh_threads) {
        const Id invocation{LocalInvocation(ctx)};
        const Id zero_vec4{ctx.ConstantNull(ctx.U32[4])};
        const auto zero_all_vec4 = [&](Id array, u32 count) {
            if (!Sirit::ValidId(array) || count == 0) {
                return;
            }
            const u32 vec_count{count / 4};
            for (u32 first = 0; first < vec_count; first += ctx.mesh_threads) {
                const Id at{Clamped(ctx, ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first)), vec_count)};
                ctx.OpStore(ctx.OpAccessChain(ctx.mesh_shared_u32x4, array, at), zero_vec4);
            }
        };
        if (ctx.mesh_map_packed) {
            for (u32 first = 0; first < ctx.mesh_map_words; first += ctx.mesh_threads) {
                const Id at{Clamped(ctx, ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first)),
                                    ctx.mesh_map_words)};
                ctx.OpStore(ctx.OpAccessChain(ctx.mesh_shared_u32, ctx.mesh_map, at),
                            ctx.u32_zero_value);
            }
        } else {
            zero_all_vec4(ctx.mesh_map, ctx.mesh_map_bytes);
        }
        const bool skip_dead_attr_lines{ctx.mesh_fb_opt && ctx.mesh_fallback &&
                                        !ctx.mesh_attributes_compacted &&
                                        ctx.mesh_info.fallback_lines_filtered &&
                                        ctx.mesh_info.primitive_lines.empty() &&
                                        !ctx.mesh_has_isbe_read_output};
        if (skip_dead_attr_lines) {
            const u32 vertex_lines{static_cast<u32>(ctx.mesh_info.vertex_lines.size())};
            const u32 vertex_groups{Common::DivCeil(ctx.mesh_info.max_vertices, 32U)};
            std::vector<u32> live_vec_bases;
            live_vec_bases.reserve(vertex_groups * ctx.mesh_info.fallback_vertex_lines.size());
            for (u32 g = 0; g < vertex_groups; ++g) {
                for (const u32 src_line : ctx.mesh_info.fallback_vertex_lines) {
                    live_vec_bases.push_back((g * vertex_lines + src_line) * 8U);
                }
            }
            const auto emit_zero_attr_vec = [&](Id vec_idx) {
                if (ctx.mesh_attributes_global) {
                    StoreVec(ctx,
                             BufferVecAt(ctx, ctx.mesh_attribute_base,
                                         ctx.OpShiftLeftLogical(ctx.U32[1], vec_idx, ctx.Const(2U))),
                             zero_vec4);
                } else if (Sirit::ValidId(ctx.mesh_attributes)) {
                    ctx.OpStore(ctx.OpAccessChain(ctx.mesh_shared_u32x4, ctx.mesh_attributes, vec_idx),
                                zero_vec4);
                }
            };
            if (!live_vec_bases.empty()) {
                if (ctx.mesh_threads == 32U) {
                    const Id sub{ctx.OpShiftRightLogical(ctx.U32[1], invocation, ctx.Const(3U))};
                    const Id lane_mod_8{ctx.OpBitwiseAnd(ctx.U32[1], invocation, ctx.Const(7U))};
                    const Id bit0{ctx.OpIEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], sub, ctx.Const(1U)),
                                               ctx.u32_zero_value)};
                    const Id bit1{ctx.OpIEqual(ctx.U1, ctx.OpBitwiseAnd(ctx.U32[1], sub, ctx.Const(2U)),
                                               ctx.u32_zero_value)};
                    for (size_t i = 0; i < live_vec_bases.size(); i += 4) {
                        const u32 b0{live_vec_bases[i]};
                        const u32 b1{i + 1 < live_vec_bases.size() ? live_vec_bases[i + 1] : b0};
                        const u32 b2{i + 2 < live_vec_bases.size() ? live_vec_bases[i + 2] : b0};
                        const u32 b3{i + 3 < live_vec_bases.size() ? live_vec_bases[i + 3] : b0};
                        Id at{};
                        if (b1 == b0 + 8U && b2 == b0 + 16U && b3 == b0 + 24U) {
                            at = b0 ? ctx.OpIAdd(ctx.U32[1], ctx.Const(b0), invocation) : invocation;
                        } else {
                            const Id lo{ctx.OpSelect(ctx.U32[1], bit0, ctx.Const(b0), ctx.Const(b1))};
                            const Id hi{ctx.OpSelect(ctx.U32[1], bit0, ctx.Const(b2), ctx.Const(b3))};
                            const Id base{ctx.OpSelect(ctx.U32[1], bit1, lo, hi)};
                            at = ctx.OpIAdd(ctx.U32[1], base, lane_mod_8);
                        }
                        emit_zero_attr_vec(at);
                    }
                } else {
                    size_t i = 0;
                    while (i < live_vec_bases.size()) {
                        const u32 start_vec{live_vec_bases[i]};
                        u32 count_vecs{8U};
                        while (i + 1 < live_vec_bases.size() &&
                               live_vec_bases[i + 1] == live_vec_bases[i] + 8U) {
                            ++i;
                            count_vecs += 8U;
                        }
                        ++i;
                        for (u32 first = 0; first < count_vecs; first += ctx.mesh_threads) {
                            const Id off{Clamped(
                                ctx, ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first)), count_vecs)};
                            const Id at{start_vec ? ctx.OpIAdd(ctx.U32[1], ctx.Const(start_vec), off) : off};
                            emit_zero_attr_vec(at);
                        }
                    }
                }
            }
        } else {
            zero_all_vec4(ctx.mesh_attributes, ctx.mesh_attribute_words);
            if (ctx.mesh_attributes_global) {   // (claysong: the region in its pool slot, zeroed the same way)
                const u32 vec_count{ctx.mesh_attribute_words / 4};
                for (u32 first = 0; first < vec_count; first += ctx.mesh_threads) {
                    const Id at{Clamped(ctx, ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first)), vec_count)};
                    StoreVec(ctx,
                             BufferVecAt(ctx, ctx.mesh_attribute_base,
                                         ctx.OpShiftLeftLogical(ctx.U32[1], at, ctx.Const(2U))),
                             zero_vec4);
                }
            }
        }
    }
    if (ctx.mesh_fallback && !ctx.runtime_info.mesh_fallback_task && ctx.mesh_threads &&
        Sirit::ValidId(ctx.mesh_payload)) {
        // (a mesh program with no task reads its workgroup index from the payload: NVN's hardware puts it at byte 0)
        const Id invocation{LocalInvocation(ctx)};
        for (u32 first = 0; first < ctx.mesh_info.payload_words; first += ctx.mesh_threads) {
            const Id at{Clamped(ctx, ctx.OpIAdd(ctx.U32[1], invocation, ctx.Const(first)),
                               ctx.mesh_info.payload_words)};
            ctx.OpStore(ctx.OpAccessChain(ctx.mesh_payload_u32, ctx.mesh_payload, at), ctx.u32_zero_value);
        }
        if (ctx.mesh_info.payload_words) {
            ctx.OpStore(ctx.OpAccessChain(ctx.mesh_payload_u32, ctx.mesh_payload, ctx.u32_zero_value),
                        WorkgroupId(ctx));
        }
    }
    // Every invocation stores the zero: no branch here, the entry block's label is a phi
    // predecessor for later blocks.
    ctx.OpStore(ctx.mesh_primitive_count, ctx.u32_zero_value);
    if (ctx.mesh_fallback && Sirit::ValidId(ctx.mesh_fallback_max_v)) {
        ctx.OpStore(ctx.mesh_fallback_max_v, ctx.u32_zero_value);
    }
    Barrier(ctx);
}

void EmitMeshEpilogue(EmitContext& ctx) {
    if (ctx.stage == Stage::Task) {
        TaskEpilogue(ctx);
    } else if (ctx.stage == Stage::Mesh) {
        MeshEpilogue(ctx);
    }
}

std::vector<u32> EmitMeshPack2FixupSPIRV() {
    Sirit::Module m{0x00010500U};
    m.AddCapability(spv::Capability::Shader);
    m.AddCapability(spv::Capability::Int64);
    m.AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
    m.AddExtension("SPV_KHR_physical_storage_buffer");
    m.SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);

    const Id void_t{m.TypeVoid()};
    const Id u1_t{m.TypeBool()};
    const Id u32_t{m.TypeInt(32, false)};
    const Id u64_t{m.TypeInt(64, false)};

    const Id u32_0{m.Constant(u32_t, u32{0})};
    const Id u32_1{m.Constant(u32_t, u32{1})};
    const Id u64_0{m.Constant(u64_t, u64{0})};
    const Id u64_disp_off{m.Constant(u64_t, u64{MESH_FALLBACK_DISPATCH_WORD} * 4ULL)};
    const Id u64_raw_off{m.Constant(u64_t, u64{MESH_FALLBACK_RAW_DISPATCH_WORD} * 4ULL)};

    const Id pc_struct{m.TypeStruct(u64_t, u64_t)};
    m.Decorate(pc_struct, spv::Decoration::Block);
    m.MemberDecorate(pc_struct, 0U, spv::Decoration::Offset, 0U);
    m.MemberDecorate(pc_struct, 1U, spv::Decoration::Offset, 8U);
    const Id pc_ptr_struct{m.TypePointer(spv::StorageClass::PushConstant, pc_struct)};
    const Id pc_ptr_u64{m.TypePointer(spv::StorageClass::PushConstant, u64_t)};
    const Id pc_var{m.AddGlobalVariable(pc_ptr_struct, spv::StorageClass::PushConstant)};

    const Id psb_block{m.TypeStruct(u32_t)};
    m.Decorate(psb_block, spv::Decoration::Block);
    m.MemberDecorate(psb_block, 0U, spv::Decoration::Offset, 0U);
    const Id psb_ptr_block{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, psb_block)};
    const Id psb_ptr_u32{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, u32_t)};

    const Id main_fn_t{m.TypeFunction(void_t)};
    const Id main_fn{m.OpFunction(void_t, spv::FunctionControlMask::MaskNone, main_fn_t)};
    m.AddLabel();
    const Id dst{m.OpLoad(u64_t, m.OpAccessChain(pc_ptr_u64, pc_var, u32_0))};
    const Id src{m.OpLoad(u64_t, m.OpAccessChain(pc_ptr_u64, pc_var, u32_1))};
    const Id has_src{m.OpINotEqual(u1_t, src, u64_0)};
    const Id disp_addr{m.OpIAdd(u64_t, dst, u64_disp_off)};
    const Id raw_src_addr{m.OpSelect(u64_t, has_src, src, disp_addr)};
    const Id raw_src_ptr{
        m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_block, raw_src_addr), u32_0)};
    const Id raw_x{m.OpLoad(u32_t, raw_src_ptr, spv::MemoryAccessMask::Aligned, 4U)};
    const Id raw_dst_addr{m.OpIAdd(u64_t, dst, u64_raw_off)};
    const Id raw_dst_ptr{
        m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_block, raw_dst_addr), u32_0)};
    m.OpStore(raw_dst_ptr, raw_x, spv::MemoryAccessMask::Aligned, 4U);
    const Id half_x{m.OpIAdd(u32_t, m.OpShiftRightLogical(u32_t, raw_x, u32_1),
                             m.OpBitwiseAnd(u32_t, raw_x, u32_1))};
    const Id disp_ptr{m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_block, disp_addr), u32_0)};
    m.OpStore(disp_ptr, half_x, spv::MemoryAccessMask::Aligned, 4U);
    m.OpReturn();
    m.OpFunctionEnd();

    m.AddExecutionMode(main_fn, spv::ExecutionMode::LocalSize, 1U, 1U, 1U);
    m.AddEntryPoint(spv::ExecutionModel::GLCompute, main_fn, "main", pc_var);
    return m.Assemble();
}

std::vector<u32> EmitCsPack2FixupSPIRV() {
    Sirit::Module m{0x00010500U};
    m.AddCapability(spv::Capability::Shader);
    m.AddCapability(spv::Capability::Int64);
    m.AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
    m.AddExtension("SPV_KHR_physical_storage_buffer");
    m.SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);

    const Id void_t{m.TypeVoid()};
    const Id u32_t{m.TypeInt(32, false)};
    const Id u64_t{m.TypeInt(64, false)};

    const Id u32_0{m.Constant(u32_t, u32{0})};
    const Id u32_1{m.Constant(u32_t, u32{1})};
    const Id u64_4{m.Constant(u64_t, u64{4})};
    const Id u64_8{m.Constant(u64_t, u64{8})};
    const Id u64_12{m.Constant(u64_t, u64{12})};

    const Id pc_struct{m.TypeStruct(u64_t, u64_t)};
    m.Decorate(pc_struct, spv::Decoration::Block);
    m.MemberDecorate(pc_struct, 0U, spv::Decoration::Offset, 0U);
    m.MemberDecorate(pc_struct, 1U, spv::Decoration::Offset, 8U);
    const Id pc_ptr_struct{m.TypePointer(spv::StorageClass::PushConstant, pc_struct)};
    const Id pc_ptr_u64{m.TypePointer(spv::StorageClass::PushConstant, u64_t)};
    const Id pc_var{m.AddGlobalVariable(pc_ptr_struct, spv::StorageClass::PushConstant)};

    const Id psb_block{m.TypeStruct(u32_t)};
    m.Decorate(psb_block, spv::Decoration::Block);
    m.MemberDecorate(psb_block, 0U, spv::Decoration::Offset, 0U);
    const Id psb_ptr_block{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, psb_block)};
    const Id psb_ptr_u32{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, u32_t)};

    const auto load_word = [&](Id addr) {
        const Id ptr{m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_block, addr), u32_0)};
        return m.OpLoad(u32_t, ptr, spv::MemoryAccessMask::Aligned, 4U);
    };
    const auto store_word = [&](Id addr, Id val) {
        const Id ptr{m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_block, addr), u32_0)};
        m.OpStore(ptr, val, spv::MemoryAccessMask::Aligned, 4U);
    };

    const Id main_fn_t{m.TypeFunction(void_t)};
    const Id main_fn{m.OpFunction(void_t, spv::FunctionControlMask::MaskNone, main_fn_t)};
    m.AddLabel();
    const Id dst{m.OpLoad(u64_t, m.OpAccessChain(pc_ptr_u64, pc_var, u32_0))};
    const Id src{m.OpLoad(u64_t, m.OpAccessChain(pc_ptr_u64, pc_var, u32_1))};
    const Id raw_x{load_word(src)};
    const Id raw_y{load_word(m.OpIAdd(u64_t, src, u64_4))};
    const Id raw_z{load_word(m.OpIAdd(u64_t, src, u64_8))};
    const Id half_x{m.OpIAdd(u32_t, m.OpShiftRightLogical(u32_t, raw_x, u32_1),
                             m.OpBitwiseAnd(u32_t, raw_x, u32_1))};
    store_word(dst, half_x);
    store_word(m.OpIAdd(u64_t, dst, u64_4), raw_y);
    store_word(m.OpIAdd(u64_t, dst, u64_8), raw_z);
    store_word(m.OpIAdd(u64_t, dst, u64_12), raw_x);
    m.OpReturn();
    m.OpFunctionEnd();

    m.AddExecutionMode(main_fn, spv::ExecutionMode::LocalSize, 1U, 1U, 1U);
    m.AddEntryPoint(spv::ExecutionModel::GLCompute, main_fn, "main", pc_var);
    return m.Assemble();
}

std::vector<u32> EmitMeshPack2BatchFixupSPIRV() {
    Sirit::Module m{0x00010500U};
    m.AddCapability(spv::Capability::Shader);
    m.AddCapability(spv::Capability::Int64);
    m.AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
    m.AddExtension("SPV_KHR_physical_storage_buffer");
    m.SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);

    const Id void_t{m.TypeVoid()};
    const Id u1_t{m.TypeBool()};
    const Id u32_t{m.TypeInt(32, false)};
    const Id u32x3_t{m.TypeVector(u32_t, 3)};
    const Id u64_t{m.TypeInt(64, false)};

    const Id u32_0{m.Constant(u32_t, u32{0})};
    const Id u32_1{m.Constant(u32_t, u32{1})};
    const Id u64_0{m.Constant(u64_t, u64{0})};
    const Id u64_8{m.Constant(u64_t, u64{8})};
    const Id u64_16{m.Constant(u64_t, u64{16})};
    const Id u64_disp_off{m.Constant(u64_t, u64{MESH_FALLBACK_DISPATCH_WORD} * 4ULL)};
    const Id u64_raw_off{m.Constant(u64_t, u64{MESH_FALLBACK_RAW_DISPATCH_WORD} * 4ULL)};

    const Id gid_ptr_t{m.TypePointer(spv::StorageClass::Input, u32x3_t)};
    const Id gid_var{m.AddGlobalVariable(gid_ptr_t, spv::StorageClass::Input)};
    m.Decorate(gid_var, spv::Decoration::BuiltIn, spv::BuiltIn::GlobalInvocationId);

    const Id pc_struct{m.TypeStruct(u64_t, u32_t)};
    m.Decorate(pc_struct, spv::Decoration::Block);
    m.MemberDecorate(pc_struct, 0U, spv::Decoration::Offset, 0U);
    m.MemberDecorate(pc_struct, 1U, spv::Decoration::Offset, 8U);
    const Id pc_ptr_struct{m.TypePointer(spv::StorageClass::PushConstant, pc_struct)};
    const Id pc_ptr_u64{m.TypePointer(spv::StorageClass::PushConstant, u64_t)};
    const Id pc_ptr_u32{m.TypePointer(spv::StorageClass::PushConstant, u32_t)};
    const Id pc_var{m.AddGlobalVariable(pc_ptr_struct, spv::StorageClass::PushConstant)};

    const Id psb_u32_block{m.TypeStruct(u32_t)};
    m.Decorate(psb_u32_block, spv::Decoration::Block);
    m.MemberDecorate(psb_u32_block, 0U, spv::Decoration::Offset, 0U);
    const Id psb_ptr_u32_block{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, psb_u32_block)};
    const Id psb_ptr_u32{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, u32_t)};

    const Id psb_u64_block{m.TypeStruct(u64_t)};
    m.Decorate(psb_u64_block, spv::Decoration::Block);
    m.MemberDecorate(psb_u64_block, 0U, spv::Decoration::Offset, 0U);
    const Id psb_ptr_u64_block{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, psb_u64_block)};
    const Id psb_ptr_u64{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, u64_t)};

    const Id main_fn_t{m.TypeFunction(void_t)};
    const Id main_fn{m.OpFunction(void_t, spv::FunctionControlMask::MaskNone, main_fn_t)};
    m.AddLabel();
    const Id gid{m.OpCompositeExtract(u32_t, m.OpLoad(u32x3_t, gid_var), 0U)};
    const Id count{m.OpLoad(u32_t, m.OpAccessChain(pc_ptr_u32, pc_var, u32_1))};
    const Id in_bounds{m.OpULessThan(u1_t, gid, count)};
    const Id body_lbl{m.OpLabel()};
    const Id merge_lbl{m.OpLabel()};
    m.OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
    m.OpBranchConditional(in_bounds, body_lbl, merge_lbl);
    m.AddLabel(body_lbl);
    const Id tbl{m.OpLoad(u64_t, m.OpAccessChain(pc_ptr_u64, pc_var, u32_0))};
    const Id entry_addr{m.OpIAdd(u64_t, tbl, m.OpIMul(u64_t, m.OpUConvert(u64_t, gid), u64_16))};
    const Id dst{m.OpLoad(u64_t, m.OpAccessChain(psb_ptr_u64, m.OpConvertUToPtr(psb_ptr_u64_block, entry_addr), u32_0),
                          spv::MemoryAccessMask::Aligned, 8U)};
    const Id src{m.OpLoad(u64_t, m.OpAccessChain(psb_ptr_u64, m.OpConvertUToPtr(psb_ptr_u64_block, m.OpIAdd(u64_t, entry_addr, u64_8)), u32_0),
                          spv::MemoryAccessMask::Aligned, 8U)};
    const Id has_src{m.OpINotEqual(u1_t, src, u64_0)};
    const Id disp_addr{m.OpIAdd(u64_t, dst, u64_disp_off)};
    const Id raw_src_addr{m.OpSelect(u64_t, has_src, src, disp_addr)};
    const Id raw_x{m.OpLoad(u32_t, m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_u32_block, raw_src_addr), u32_0),
                            spv::MemoryAccessMask::Aligned, 4U)};
    const Id raw_dst_addr{m.OpIAdd(u64_t, dst, u64_raw_off)};
    m.OpStore(m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_u32_block, raw_dst_addr), u32_0),
              raw_x, spv::MemoryAccessMask::Aligned, 4U);
    const Id half_x{m.OpIAdd(u32_t, m.OpShiftRightLogical(u32_t, raw_x, u32_1),
                             m.OpBitwiseAnd(u32_t, raw_x, u32_1))};
    m.OpStore(m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_u32_block, disp_addr), u32_0),
              half_x, spv::MemoryAccessMask::Aligned, 4U);
    m.OpBranch(merge_lbl);
    m.AddLabel(merge_lbl);
    m.OpReturn();
    m.OpFunctionEnd();

    m.AddExecutionMode(main_fn, spv::ExecutionMode::LocalSize, 64U, 1U, 1U);
    m.AddEntryPoint(spv::ExecutionModel::GLCompute, main_fn, "main", gid_var, pc_var);
    return m.Assemble();
}

std::vector<u32> EmitCsPack2BatchFixupSPIRV() {
    Sirit::Module m{0x00010500U};
    m.AddCapability(spv::Capability::Shader);
    m.AddCapability(spv::Capability::Int64);
    m.AddCapability(spv::Capability::PhysicalStorageBufferAddresses);
    m.AddExtension("SPV_KHR_physical_storage_buffer");
    m.SetMemoryModel(spv::AddressingModel::PhysicalStorageBuffer64, spv::MemoryModel::GLSL450);

    const Id void_t{m.TypeVoid()};
    const Id u1_t{m.TypeBool()};
    const Id u32_t{m.TypeInt(32, false)};
    const Id u32x3_t{m.TypeVector(u32_t, 3)};
    const Id u64_t{m.TypeInt(64, false)};

    const Id u32_0{m.Constant(u32_t, u32{0})};
    const Id u32_1{m.Constant(u32_t, u32{1})};
    const Id u64_4{m.Constant(u64_t, u64{4})};
    const Id u64_8{m.Constant(u64_t, u64{8})};
    const Id u64_12{m.Constant(u64_t, u64{12})};
    const Id u64_16{m.Constant(u64_t, u64{16})};

    const Id gid_ptr_t{m.TypePointer(spv::StorageClass::Input, u32x3_t)};
    const Id gid_var{m.AddGlobalVariable(gid_ptr_t, spv::StorageClass::Input)};
    m.Decorate(gid_var, spv::Decoration::BuiltIn, spv::BuiltIn::GlobalInvocationId);

    const Id pc_struct{m.TypeStruct(u64_t, u32_t)};
    m.Decorate(pc_struct, spv::Decoration::Block);
    m.MemberDecorate(pc_struct, 0U, spv::Decoration::Offset, 0U);
    m.MemberDecorate(pc_struct, 1U, spv::Decoration::Offset, 8U);
    const Id pc_ptr_struct{m.TypePointer(spv::StorageClass::PushConstant, pc_struct)};
    const Id pc_ptr_u64{m.TypePointer(spv::StorageClass::PushConstant, u64_t)};
    const Id pc_ptr_u32{m.TypePointer(spv::StorageClass::PushConstant, u32_t)};
    const Id pc_var{m.AddGlobalVariable(pc_ptr_struct, spv::StorageClass::PushConstant)};

    const Id psb_u32_block{m.TypeStruct(u32_t)};
    m.Decorate(psb_u32_block, spv::Decoration::Block);
    m.MemberDecorate(psb_u32_block, 0U, spv::Decoration::Offset, 0U);
    const Id psb_ptr_u32_block{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, psb_u32_block)};
    const Id psb_ptr_u32{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, u32_t)};

    const Id psb_u64_block{m.TypeStruct(u64_t)};
    m.Decorate(psb_u64_block, spv::Decoration::Block);
    m.MemberDecorate(psb_u64_block, 0U, spv::Decoration::Offset, 0U);
    const Id psb_ptr_u64_block{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, psb_u64_block)};
    const Id psb_ptr_u64{m.TypePointer(spv::StorageClass::PhysicalStorageBuffer, u64_t)};

    const auto load_word = [&](Id addr) {
        const Id ptr{m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_u32_block, addr), u32_0)};
        return m.OpLoad(u32_t, ptr, spv::MemoryAccessMask::Aligned, 4U);
    };
    const auto store_word = [&](Id addr, Id val) {
        const Id ptr{m.OpAccessChain(psb_ptr_u32, m.OpConvertUToPtr(psb_ptr_u32_block, addr), u32_0)};
        m.OpStore(ptr, val, spv::MemoryAccessMask::Aligned, 4U);
    };

    const Id main_fn_t{m.TypeFunction(void_t)};
    const Id main_fn{m.OpFunction(void_t, spv::FunctionControlMask::MaskNone, main_fn_t)};
    m.AddLabel();
    const Id gid{m.OpCompositeExtract(u32_t, m.OpLoad(u32x3_t, gid_var), 0U)};
    const Id count{m.OpLoad(u32_t, m.OpAccessChain(pc_ptr_u32, pc_var, u32_1))};
    const Id in_bounds{m.OpULessThan(u1_t, gid, count)};
    const Id body_lbl{m.OpLabel()};
    const Id merge_lbl{m.OpLabel()};
    m.OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
    m.OpBranchConditional(in_bounds, body_lbl, merge_lbl);
    m.AddLabel(body_lbl);
    const Id tbl{m.OpLoad(u64_t, m.OpAccessChain(pc_ptr_u64, pc_var, u32_0))};
    const Id entry_addr{m.OpIAdd(u64_t, tbl, m.OpIMul(u64_t, m.OpUConvert(u64_t, gid), u64_16))};
    const Id dst{m.OpLoad(u64_t, m.OpAccessChain(psb_ptr_u64, m.OpConvertUToPtr(psb_ptr_u64_block, entry_addr), u32_0),
                          spv::MemoryAccessMask::Aligned, 8U)};
    const Id src{m.OpLoad(u64_t, m.OpAccessChain(psb_ptr_u64, m.OpConvertUToPtr(psb_ptr_u64_block, m.OpIAdd(u64_t, entry_addr, u64_8)), u32_0),
                          spv::MemoryAccessMask::Aligned, 8U)};
    const Id raw_x{load_word(src)};
    const Id raw_y{load_word(m.OpIAdd(u64_t, src, u64_4))};
    const Id raw_z{load_word(m.OpIAdd(u64_t, src, u64_8))};
    const Id half_x{m.OpIAdd(u32_t, m.OpShiftRightLogical(u32_t, raw_x, u32_1),
                             m.OpBitwiseAnd(u32_t, raw_x, u32_1))};
    store_word(dst, half_x);
    store_word(m.OpIAdd(u64_t, dst, u64_4), raw_y);
    store_word(m.OpIAdd(u64_t, dst, u64_8), raw_z);
    store_word(m.OpIAdd(u64_t, dst, u64_12), raw_x);
    m.OpBranch(merge_lbl);
    m.AddLabel(merge_lbl);
    m.OpReturn();
    m.OpFunctionEnd();

    m.AddExecutionMode(main_fn, spv::ExecutionMode::LocalSize, 64U, 1U, 1U);
    m.AddEntryPoint(spv::ExecutionModel::GLCompute, main_fn, "main", gid_var, pc_var);
    return m.Assemble();
}

} // namespace Shader::Backend::SPIRV
