// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <unordered_map>
#include <unordered_set>
#include <array>
#include <tuple>

#include <sirit/sirit.h>
#include "common/container/unordered_set.h"

#include "shader_recompiler/backend/bindings.h"
#include "shader_recompiler/backend/spirv/mesh_isbe_line.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/profile.h"
#include "shader_recompiler/runtime_info.h"
#include "shader_recompiler/shader_info.h"

namespace Shader::Backend::SPIRV {

using Sirit::Id;

class VectorTypes {
public:
    void Define(Sirit::Module& sirit_ctx, Id base_type, std::string_view name);

    [[nodiscard]] Id operator[](size_t size) const noexcept {
        return defs[size - 1];
    }

private:
    std::array<Id, 4> defs{};
};

struct TextureDefinition {
    Id id;
    Id sampled_type;
    Id pointer_type;
    Id image_type;
    u32 count;
    bool is_multisample;
    bool is_integer;
    bool is_mat_table{};
};

struct TextureBufferDefinition {
    Id id;
    Id pointer_type;
    u32 count;
};

struct ImageBufferDefinition {
    Id id;
    Id image_type;
    Id pointer_type;
    u32 count;
    bool is_integer;
};

struct ImageDefinition {
    Id id;
    Id image_type;
    Id pointer_type;
    u32 count;
    bool is_integer;
};

struct UniformDefinitions {
    Id U8{};
    Id S8{};
    Id U16{};
    Id S16{};
    Id U32{};
    Id F32{};
    Id U32x2{};
    Id U32x4{};

    constexpr static size_t NumElements(Id UniformDefinitions::*member_ptr) {
        if (member_ptr == &UniformDefinitions::U8) {
            return 1;
        }
        if (member_ptr == &UniformDefinitions::S8) {
            return 1;
        }
        if (member_ptr == &UniformDefinitions::U16) {
            return 1;
        }
        if (member_ptr == &UniformDefinitions::S16) {
            return 1;
        }
        if (member_ptr == &UniformDefinitions::U32) {
            return 1;
        }
        if (member_ptr == &UniformDefinitions::F32) {
            return 1;
        }
        if (member_ptr == &UniformDefinitions::U32x2) {
            return 2;
        }
        if (member_ptr == &UniformDefinitions::U32x4) {
            return 4;
        }
        ASSERT(false);
        return 1;
    }

    constexpr static bool IsFloat(Id UniformDefinitions::*member_ptr) {
        if (member_ptr == &UniformDefinitions::F32) {
            return true;
        }
        return false;
    }
};

struct StorageTypeDefinition {
    Id array{};
    Id element{};
};

struct StorageTypeDefinitions {
    StorageTypeDefinition U8{};
    StorageTypeDefinition S8{};
    StorageTypeDefinition U16{};
    StorageTypeDefinition S16{};
    StorageTypeDefinition U32{};
    StorageTypeDefinition U64{};
    StorageTypeDefinition F32{};
    StorageTypeDefinition U32x2{};
    StorageTypeDefinition U32x4{};
};

struct StorageDefinitions {
    Id U8{};
    Id S8{};
    Id U16{};
    Id S16{};
    Id U32{};
    Id F32{};
    Id U64{};
    Id U32x2{};
    Id U32x4{};
};

enum class InputGenericLoadOp {
    None,
    Bitcast,
    SToF,
    UToF,
};

struct InputGenericInfo {
    Id id;
    Id pointer_type;
    Id component_type;
    InputGenericLoadOp load_op;
};

struct GenericElementInfo {
    Id id{};
    u32 first_element{};
    u32 num_components{};
};

class EmitContext final : public Sirit::Module {
public:
    explicit EmitContext(const Profile& profile, const RuntimeInfo& runtime_info,
                         IR::Program& program, Bindings& binding);
    ~EmitContext();

    [[nodiscard]] Id Def(const IR::Value& value);

    [[nodiscard]] Id BitOffset8(const IR::Value& offset);
    [[nodiscard]] Id BitOffset16(const IR::Value& offset);

    Id Const(u32 value) {
        return Constant(U32[1], value);
    }

    Id Const(u32 element_1, u32 element_2) {
        return ConstantComposite(U32[2], Const(element_1), Const(element_2));
    }

    Id Const(u32 element_1, u32 element_2, u32 element_3) {
        return ConstantComposite(U32[3], Const(element_1), Const(element_2), Const(element_3));
    }

    Id Const(u32 element_1, u32 element_2, u32 element_3, u32 element_4) {
        return ConstantComposite(U32[4], Const(element_1), Const(element_2), Const(element_3),
                                 Const(element_4));
    }

    Id SConst(s32 value) {
        return Constant(S32[1], value);
    }

    Id SConst(s32 element_1, s32 element_2) {
        return ConstantComposite(S32[2], SConst(element_1), SConst(element_2));
    }

    Id SConst(s32 element_1, s32 element_2, s32 element_3) {
        return ConstantComposite(S32[3], SConst(element_1), SConst(element_2), SConst(element_3));
    }

    Id SConst(s32 element_1, s32 element_2, s32 element_3, s32 element_4) {
        return ConstantComposite(S32[4], SConst(element_1), SConst(element_2), SConst(element_3),
                                 SConst(element_4));
    }

    Id Const(f32 value) {
        return Constant(F32[1], value);
    }

    const Profile& profile;
    const RuntimeInfo& runtime_info;
    const Info& info;
    Stage stage{};
    std::array<u32, 3> workgroup_size{};
    bool uses_quad_broadcast{};
    bool uses_clustered_reduce{};

    Id void_id{};
    Id U1{};
    Id U8{};
    Id S8{};
    Id U16{};
    Id S16{};
    Id U64{};
    VectorTypes F32;
    VectorTypes U32;
    VectorTypes S32;
    VectorTypes F16;
    VectorTypes F64;

    Id true_value{};
    Id false_value{};
    Id u32_zero_value{};
    Id f32_zero_value{};

    UniformDefinitions uniform_types;
    StorageTypeDefinitions storage_types;

    Id private_u32{};

    Id shared_u8{};
    Id shared_u16{};
    Id shared_u32{};
    Id shared_u64{};
    Id shared_u32x2{};
    Id shared_u32x4{};

    Id input_f32{};
    Id input_u32{};
    Id input_s32{};

    Id output_f32{};
    Id output_u32{};

    Id image_buffer_type{};
    Id image_u32{};

    std::array<UniformDefinitions, Info::MAX_CBUFS> cbufs{};
    Id batch_ssbo{};
    Id batch_ssbo_u32x4{};
    Id batch_id_var{};       // VS Output or FS Input Flat uint at runtime_info.batch_id_location
    Id batch_row_id{};       // FS: cached batch_id (in_batch_id & 0xFFFFu when mat_table, else in_batch_id)
    Id batch_mat_id{};       // FS: cached mat_id (in_batch_id >> 16) when batch_mat_table_enabled
    Id batch_output_layer{}; // VS: Output BuiltIn Layer (S32) when batch_layer_slot != 0xFF
    Id batch_psb_f32_block_ptr{};
    Id batch_psb_f32_elem_ptr{};
    Id batch_psb_u32_block_ptr{};
    Id batch_psb_u32_elem_ptr{};
    Id batch_psb_u16_block_ptr{};
    Id batch_psb_u16_elem_ptr{};
    std::array<StorageDefinitions, Info::MAX_SSBOS> ssbos{};
    std::vector<TextureBufferDefinition> texture_buffers;
    std::vector<ImageBufferDefinition> image_buffers;
    std::vector<TextureDefinition> textures;
    std::vector<ImageDefinition> images;

    Id workgroup_id{};
    Id num_workgroups{};
    Id local_invocation_id{};
    Id local_invocation_index{};
    Id invocation_id{};
    Id patch_vertices_in{};
    Id sample_id{};
    Id is_helper_invocation{};
    Id subgroup_local_invocation_id{};
    Id subgroup_local_invocation_id_val{};
    Id subgroup_partition_base{};
    Id subgroup_hi_half{};
    Id subgroup_guest_lane{};
    Id software_matrix_function{};   // (claysong: emit_spirv_warp.cpp)
    Id wmma16_function{};   // (claysong: emit_spirv_warp.cpp DefineWmma16MatrixFunction)
    Id subgroup_mask_eq{};
    Id subgroup_mask_lt{};
    Id subgroup_mask_le{};
    Id subgroup_mask_gt{};
    Id subgroup_mask_ge{};
    Id instance_id{};
    Id instance_index{};
    Id base_instance{};
    Id vertex_id{};
    Id vertex_index{};
    Id draw_index{};
    Id base_vertex{};
    Id front_face{};
    Id point_coord{};
    Id tess_coord{};
    Id clip_distances{};
    Id layer{};
    Id viewport_index{};
    Id viewport_mask{};
    Id primitive_id{};

    Id fswzadd_lut_a{};
    Id fswzadd_lut_b{};

    Id indexed_load_func{};
    Id indexed_store_func{};

    Id rescaling_uniform_constant{};
    Id rescaling_push_constants{};
    Id rescaling_textures_type{};
    Id rescaling_images_type{};
    u32 rescaling_textures_member_index{};
    u32 rescaling_images_member_index{};
    u32 rescaling_downfactor_member_index{};
    u32 guest_pages_member_index{};   // (claysong: GUEST_PAGES_PUSH_OFFSET's member, compute only)
    std::array<u32, 7> sparse_arena_delta_member_indices{};   // (Wave 64: SPARSE_ARENA_DELTAS_PUSH_OFFSET + k * 8)
    u32 sparse_zero_page_member_index{};                      // (Wave 64: SPARSE_ZERO_PAGE_PUSH_OFFSET)
    u32 sparse_sink_page_member_index{};                      // (Wave 86 B6: SPARSE_SINK_PAGE_PUSH_OFFSET)
    bool wants_guest_pages{};
    bool wants_sparse_bda{};
    bool uses_sparse_sink_stores{};
    Id probe_log{};   // (EvilOOT, RX_VK_BLOCK_PROBE: the miss log's U32 storage buffer, per-block entry counters at word 128+)
    u32 mesh_first_member_index{};    // (claysong: MESH_FIRST_PUSH_OFFSET's member, task programs)
    bool wants_mesh_first{};
    Id mesh_first_block_pointer{};    // (a PhysicalStorageBuffer pointer to a block of one u32, and to its member)
    Id mesh_first_member_pointer{};
    bool cs_pack2_direct{};
    bool cs_pack2_wave_barrier_only{};
    bool wants_cs_pack2_raw_addr{};
    u32 cs_pack2_wg_x{};
    u32 cs_pack2_wg_y{1U};
    u32 cs_pack2_shared_stride_bytes{};
    u32 cs_pack2_grid_x_member_index{};
    u32 cs_pack2_raw_addr_member_index{};
    Id cs_pack2_raw_wg_x{};
    Id cs_pack2_local_x{};
    Id cs_pack2_local_y{};
    Id cs_pack2_shared_byte_offset{};
    bool cs_scan_atomic_emitted{};
    Id cs_atomic_base_var{};
    u32 texture_rescaling_index{};
    u32 image_rescaling_index{};

    Id render_area_push_constant{};
    u32 render_are_member_index{};

    Id local_memory{};
    std::unordered_map<u32, Id> local_memory_scalars{};

    bool uses_explicit_workgroup_layout{};
    bool has_shared_memory{};
    bool has_writable_storage_memory{};
    bool has_writable_image_memory{};
    Id shared_memory_u8{};
    Id shared_memory_u16{};
    Id shared_memory_u32{};
    Id shared_memory_u64{};
    Id shared_memory_u32x2{};
    Id shared_memory_u32x4{};

    Id shared_memory_u32_type{};

    // Wave 73 Pillar 3A / Wave 82 IR3-W82-2: Subgroup-fenced Workgroup uvec4 32-lane broadcast transpose
    bool uses_shfl_transpose_lds{};
    bool uses_dom_shfl_transpose_lds{};
    bool shfl_transpose_lds_is_block{};
    bool shfl_lds_written_in_func{};
    u32 shfl_transpose_lds_base_vec4{};
    u32 in_loop{};
    Id shfl_transpose_lds{};
    Id shfl_transpose_lds_elem_ptr{};
    // W79-CM-5: Thread-private shared-memory promotion for >16 KB compute shaders
    bool uses_priv_shared_mem{};
    u32 priv_shared_k{};
    u32 priv_shared_p{};
    u32 priv_shared_remaining_elems{};
    Id local_invocation_index_val{};
    std::vector<Id> priv_shared_vars;
    std::vector<s32> priv_shared_slot_map;
    std::unordered_map<const IR::Inst*, u32> priv_shared_inst_slot;
    struct ShflTransposeRef {
        u32 group_id{};
        u8 comp{};
    };
    struct ShflTransposeGroup {
        const IR::Inst* trigger_shfl{};
        const IR::Inst* store_after_inst{};
        std::array<const IR::Inst*, 4> src_insts{};
        u8 num_srcs{};
        bool is_dom_group{};
        bool emitted{};
        Id warp_base{};
        std::array<Id, 32> rows{};
    };
    std::unordered_map<const IR::Inst*, ShflTransposeRef> shfl_transpose_map;
    std::vector<ShflTransposeGroup> shfl_transpose_groups;
    std::unordered_map<const IR::Inst*, std::vector<u32>> shfl_transpose_store_after;
    std::unordered_map<u64, Id> bb_shfl_transpose_rows;
    std::unordered_map<u64, Id> bb_shfl_dyn_rows;
    struct QuadClusteredReduceRoot {
        IR::Value val;
        spv::Op spv_op{};
    };
    std::unordered_map<const IR::Inst*, QuadClusteredReduceRoot> quad_reduce_roots;
    std::unordered_set<const IR::Inst*> quad_reduce_elide;

    Id shared_store_u8_func{};
    Id shared_store_u16_func{};
    Id increment_cas_shared{};
    Id increment_cas_ssbo{};
    Id decrement_cas_shared{};
    Id decrement_cas_ssbo{};
    Id f32_add_cas{};
    bool native_f32_add{};   // (claysong) the float adds are OpAtomicFAddEXT, not f32_add_cas (DefineStorageBuffers)
    bool cbuf_uvec4_only{};  // (w82) W82-RAD-2B: non-aliased uvec4 UBOs sized to constant_buffer_used_sizes
    bool can_gfx_uvec4_only{}; // (w84m) W84-PBR-1: pre-764 verified graphics cbuf_uvec4_only unlock
    bool needs_linear_cbuf0_search{}; // (w84c) pre-DefineConstantBuffers check for DefineGlobalMemoryFunctions define_body use
    std::array<bool, Info::MAX_SSBOS> ssbo_is_ro_ubo{};   // (w82) W82-RAD-2A: SSBO promoted to Uniform Block
    std::array<bool, Info::MAX_SSBOS> ssbo_has_uniform_load{}; // (w86s2) B5: per-binding subgroup-uniform LoadStorage*
    bool ssbo_has_dyn_binding_uniform_load{};                  // (w86s2) B5: dynamic-binding LoadStorage* uniformity fallback
    StorageDefinitions ro_ubo_elem_types{};               // (w82) StorageClass::Uniform element pointer types
    Id f16x2_add_cas{};
    Id f16x2_min_cas{};
    Id f16x2_max_cas{};
    Id f32x2_add_cas{};
    Id f32x2_min_cas{};
    Id f32x2_max_cas{};

    Id write_storage_cas_loop_func{};

    // (claysong) storage buffer tables (Info::global_tables): one array variable a type, which only the global
    // memory fallbacks use; and those fallbacks for the 32-bit atomics (IAdd SMin UMin SMax UMax And Or Xor Exchange)
    struct GlobalTableVars {
        u32 cbuf_index{};
        u32 cbuf_offset{};
        u32 count{};
        StorageDefinitions vars{};
    };
    std::vector<GlobalTableVars> ssbo_tables;
    std::array<Id, 9> atomic_global_func_u32{};
    Id atomic_global_cas_func_u32{};   // (claysong) (address, comparator, value) -> the old value

    Id load_global_func_u32{};
    Id load_global_func_u32x2{};
    Id load_global_func_u32x4{};
    Id write_global_func_u8{};
    Id write_global_func_u16{};
    Id write_global_func_u32{};
    Id write_global_func_u32x2{};
    Id write_global_func_u32x4{};
    Id write_global_cas_loop_func{};
    Id atomic_global_add_f32_func{};   // (claysong) (address, value) -> the old value

    // (Wave 16) Hoisted page-table base + per-BB same-4KB-page coalescing for table_alone / fallback_pages
    bool uses_page_load_only{};
    bool uses_page_write_only{};
    bool slim_resolve_page{};
    bool slim_resolve_returns_addr{};
    Id resolve_page_func{};          // (U64 addr, U64 table) or slim (U32 lo, U32 hi, U64 table, U1 table_valid) -> U64 page/addr
    Id resolve_page_cached_func{};   // cached wrapper -> U64 page
    Id sparse_resolve_load_func{};       // (Wave 67-A) (U64 addr) -> U64 target (mapped ? addr+delta : zero_page_bda)
    Id sparse_resolve_store_func{};      // (Wave 67-A) (U64 addr) -> U64 host_addr (mapped ? addr+delta : 0)
    Id sparse_resolve_sink_store_func{}; // (Wave 86 B6) (U64 addr) -> U64 target (mapped ? addr+delta : sink_page_bda + (lo & 0xFF0))
    Id write_page_u8_func{};         // (U64 page, U32 lo, U8 val) -> void
    Id write_page_u16_func{};        // (U64 page, U32 lo, U16 val) -> void
    Id write_page_u32_func{};        // (U64 page, U32 lo, U32 val) -> void
    Id write_page_u32x2_func{};      // (U64 page, U32 lo, U32x2 val) -> void
    Id write_page_u32x4_func{};      // (U64 page, U32 lo, U32x4 val) -> void
    Id guest_pages_table_addr{};     // Hoisted in entry block of main()
    Id guest_pages_table_valid{};    // Hoisted (guest_pages_table_addr != 0) in entry block of main()

    [[nodiscard]] bool HasPageResolvePushConstants() const noexcept {
        return wants_sparse_bda ? Sirit::ValidId(rescaling_push_constants)
                                : Sirit::ValidId(guest_pages_table_addr);
    }
    std::unordered_set<const IR::Inst*> carry_needs_bool; // GetCarryFromOp insts requiring OpINotEqual
    std::unordered_map<const IR::Inst*, Id> carry_inst_to_u32; // GetCarryFromOp inst -> raw u32 carry (0 or 1)
    std::unordered_map<u32, Id> carry_bool_to_u32; // OpIAddCarry bool Id -> raw u32 carry (0 or 1)
    Id psb_load_u8_ptr_block{};
    Id psb_load_u8_ptr_elem{};
    Id psb_load_u16_ptr_block{};
    Id psb_load_u16_ptr_elem{};
    Id psb_load_u32_ptr_block{};
    Id psb_load_u32_ptr_elem{};
    Id psb_load_u32x2_ptr_block{};
    Id psb_load_u32x2_ptr_elem{};
    Id psb_load_u32x4_ptr_block{};
    Id psb_load_u32x4_ptr_elem{};
    Id psb_write_u8_ptr_block{};
    Id psb_write_u8_ptr_elem{};
    Id psb_write_u16_ptr_block{};
    Id psb_write_u16_ptr_elem{};
    Id psb_write_u32_ptr_block{};
    Id psb_write_u32_ptr_elem{};
    Id psb_write_u32x2_ptr_block{};
    Id psb_write_u32x2_ptr_elem{};
    Id psb_write_u32x4_ptr_block{};
    Id psb_write_u32x4_ptr_elem{};
    std::array<u32, Info::MAX_SSBOS> ssbo_cbuf_align{};

    struct BbPageCacheKey {
        const IR::Inst* lo{};
        const IR::Inst* hi{};
        bool operator==(const BbPageCacheKey& other) const noexcept = default;
    };
    struct BbPageCacheEntry {
        BbPageCacheKey key{};
        Id addr_id{};
        Id lo{};
        Id hi{};
        Id page{};
        s64 const_offset{};
        bool has_dynamic_offset{};
    };
    std::vector<BbPageCacheEntry> bb_page_cache;
    std::unordered_map<u32, Id> bb_exact_page_cache;
    std::unordered_map<u32, std::pair<Id, Id>> bb_sparse_load_cache;
    std::unordered_map<u32, Id> bb_sparse_store_cache;
    std::unordered_map<u32, Id> bb_sparse_hi_cache;
    struct SparseBaseEntry {
        Id base_hi{};
        Id delta_0{};
        Id delta_1{};
        Id delta_2{};
        Id delta_3{};
        Id active_0{};
        Id zero_bda{};
    };
    struct SparseCornerEntry {
        const IR::Inst* base{};
        Id corner_hi{};
        Id c_delta_0{};
        Id c_delta_1{};
    };
    const IR::Block* current_ir_block{nullptr};
    Id current_spirv_label{};
    std::unordered_map<const IR::Block*, Id> block_exit_labels;

    void SetCurrentSpirvBlock(Id label) {
        current_spirv_label = label;
        if (current_ir_block) {
            block_exit_labels[current_ir_block] = label;
        }
    }
    std::unordered_map<const IR::Inst*, u32> bb_sparse_base_counts;
    std::unordered_map<const IR::Inst*, SparseBaseEntry> bb_sparse_base_cache;
    std::unordered_map<const IR::Inst*, SparseCornerEntry> bb_sparse_corner_cache;
    Id bb_sparse_zero_bda{};
    Id bb_sparse_sink_bda{};
    std::array<Id, 7> entry_sparse_deltas{};
    Id entry_sparse_zero_bda{};
    Id entry_sparse_sink_bda{};
    std::unordered_map<u64, Id> bb_storage_base_idx_cache;
    std::unordered_map<u32, Id> bb_guest_lane_cache;
    // W79 MAIN-V4-6: per-BB HostThreadId(dynamic lane) cache, cleared with bb_guest_lane_cache.
    // Both W79 caches are additionally keyed to the SPIR-V label they were filled in.
    std::unordered_map<u32, Id> bb_host_lane_cache;
    std::unordered_map<u32, Id> bb_ballot_cache;
    Id bb_first_active_host_lane{}; // (w84m) W84-PBR-2: per-BB/demote-safe Wave64 half-warp first active host lane
    Id bb_first_lo_lane{};          // (w86 B7) per-BB/demote-safe 64-lane uniform first active lane in lo half
    Id bb_first_hi_lane{};          // (w86 B7) per-BB/demote-safe 64-lane uniform first active lane in hi half
    Id bb_lane_cache_label{};
    // W79 MAIN-V4-6: the program has no memory write or atomic of any kind (set in EmitSPIRV only
    // when W79WarpUniformEnabled()).
    bool w79_ro_memory{};
    struct TexHandleKey {
        u8 kind{};
        u32 desc_idx{};
        u32 idx_id{};
        bool operator==(const TexHandleKey&) const noexcept = default;
    };
    struct TexHandleKeyHash {
        size_t operator()(const TexHandleKey& k) const noexcept {
            u64 h{0x9e3779b97f4a7c15ULL};
            h ^= (static_cast<u64>(k.kind) << 32) | k.desc_idx;
            h *= 0xbf58476d1ce4e5b9ULL;
            h ^= k.idx_id;
            return static_cast<size_t>(h ^ (h >> 32));
        }
    };
    std::unordered_map<TexHandleKey, Id, TexHandleKeyHash> bb_tex_handle_cache;

    bool need_input_position_indirect{};
    Id input_position{};
    std::array<InputGenericInfo, 32> input_generics{};
    /// Screen-linear fragment inputs read through perspective interpolation, times FragCoord.w.
    std::array<bool, 32> noperspective_as_smooth_inputs{};
    std::array<InputGenericInfo, 32> packed_input_vars{};
    std::bitset<32> packed_noperspective_as_smooth{};

    Id output_point_size{};
    Id output_position{};
    std::array<std::array<GenericElementInfo, 4>, 32> output_generics{};
    std::array<Id, 32> packed_output_vars{};
    std::array<u8, 32> packed_output_alpha_mask{};
    std::bitset<32> packed_noperspective_slots{};
    std::bitset<32> packed_flat_outputs{};

    Id output_tess_level_outer{};
    Id output_tess_level_inner{};
    std::array<Id, 30> patches{};

    std::array<Id, 8> frag_color{};
    Id sample_mask{};
    Id frag_depth{};

    std::vector<Id> interfaces;
    std::vector<std::pair<u32, spv::Op>> opcode_rewrites;

    // Task and mesh programs. Their stage buffer: the task's output region is the task payload
    // (the mesh stage's input region); the mesh output regions live in workgroup memory until
    // the epilogue copies them to the outputs. The two mesh instructions Sirit lacks are emitted
    // as OpStore markers with these operands and replaced after assembly (PatchMeshInstructions).
    struct MeshLineTarget {
        Id variable;    ///< arrayed output
        u32 element;    ///< vector element, or ~0 for a scalar output
        bool is_float;  ///< bitcast the stage buffer word to F32
    };
    Id mesh_payload{};
    Id mesh_payload_u32{};  ///< pointer type to one payload word
    Id mesh_attributes{};
    Id mesh_map{};
    Id mesh_primitive_count{};
    Id mesh_fallback_base{};
    Id mesh_fallback_index_base{};
    Id mesh_fallback_max_v{};
    /// (claysong) a fallback mesh workgroup's slot (task workgroup * threads + its index), read from the task's map in the
    /// entry block (EmitMeshPrologue); invalid without a task program, where the slot is the workgroup id
    Id mesh_fallback_slot{};
    Id mesh_fallback_epilogue_word{};   ///< (claysong) the fallback epilogue's loop index, a function variable of the entry block
    Id mesh_fallback_epilogue_line{};   ///< (claysong) the Soa records' line, WriteFallbackLines' inner loop index, as above
    Id mesh_fallback_epilogue_hdr{};    ///< (w161) function uvec4 variable for subgroup-elected tiered header load+broadcast
    /// (claysong, mma_layout.h mesh_fallback_global_attributes) the attribute region in a pool slot, not in workgroup memory: the
    /// slot's bytes, the function that takes a ticket for it (thread 0, into the workgroup word), and in the entry block the
    /// ticket and the region's device address (EmitMeshPrologue)
    bool mesh_attributes_global{};
    u32 mesh_attribute_slot_bytes{};
    Id mesh_attribute_ticket_shared{};
    Id mesh_attribute_claim{};
    Id mesh_attribute_ticket{};
    Id mesh_attribute_base{};
    Id mesh_shared_u32{};   ///< pointer type to one workgroup word
    Id mesh_shared_u32x4{}; ///< pointer type to one workgroup uvec4
    /// (claysong, mma_layout.h mesh_fallback_shared_warp) the warp in workgroup memory: the words (a region's entered and
    /// reached lanes, a ballot's lanes and arrivals, a shuffle's values and arrivals), the function that waits for lanes'
    /// bits in a word, this invocation's lane and bit (entry block), the lanes that run the block being emitted and those of
    /// the ifs around it, and the ifs (by their body) with a ballot, vote or shuffle inside (PlanSharedWarp)
    bool warp_shared{};
    bool warp_shared_check{};
    Id warp_words{};
    Id warp_word_pointer{};
    Id warp_wait{};
    Id warp_lane{};
    Id warp_bit{};
    Id warp_region{};
    std::vector<Id> warp_regions;
    std::vector<bool> warp_region_opened;   ///< each open if: whether it opened a region
    u32 warp_word_count{};
    u32 warp_word_next{};
    std::unordered_set<const IR::Block*> warp_region_ifs;
    Id mesh_primitive_indices{};
    MeshInfo mesh_info{};
    u32 mesh_threads{};
    u32 mesh_attribute_words{};
    u32 mesh_map_bytes{};
    u32 mesh_primitive_base{}; ///< first word of the per-primitive groups
    std::vector<MeshLineTarget> mesh_vertex_targets;
    // (claysong) a vertex generic output and the components no vertex line writes: they get (0,0,0,1) as in the vertex stage
    struct MeshDefault {
        Id variable;
        u32 missing;
        u32 alpha_mask{0x8u};
    };
    std::vector<MeshDefault> mesh_vertex_defaults;
    std::vector<MeshLineTarget> mesh_primitive_targets;
    std::array<Id, 2> mesh_outputs_marker{};
    bool mesh_zero_outputs_marker{};   ///< (claysong) OpStore(zero, zero): OpSetMeshOutputsEXT 0 0 where a branch has no target
    std::array<Id, 4> mesh_tasks_marker{};

    // (claysong) a GPU without VK_EXT_mesh_shader: Task and Mesh are compute shaders. Their stage buffer outputs go to
    // the payload, map and record buffers, pushed as device addresses; a generated vertex stage reads the records.
    bool mesh_fallback{};
    bool wants_mesh_fallback{};
    bool mesh_fb_opt{};               ///< RX_VK_MESH_FB_OPT: fallback mesh prologue/broadcast/LM compaction opts
    bool mesh_has_isbe_read_output{}; ///< program contains IR::Opcode::IsbeReadOutput
    bool mesh_attributes_compacted{}; ///< mesh_attributes holds only live fallback_vertex_lines
    bool mesh_map_packed{};           ///< mesh_map packs 4 index bytes per u32 word
    u32 mesh_map_words{};             ///< u32 word count for packed mesh_map
    std::vector<u32> mesh_line_remap; ///< original vertex line -> compacted line (or ~0U if dead)

    // Wave 65: Direct-to-Records stream-out for Indexed mesh fallback compute shaders (RX_VK_MESH_DIRECT_OUT)
    struct DirectOutVertexSite {
        ResolvedMeshVertex vertex{};
        boost::container::small_vector<IR::Value, 4> guards;
    };
    struct DirectVertexKey {
        const IR::Inst* whole_vertex_inst{};
        u32 whole_vertex_imm{};
        bool has_whole_vertex{};
        u32 const_group{};
        u32 const_slot{};
        const IR::Inst* dyn_slot_inst{};
        u32 dyn_slot_imm{};
        u32 dyn_slot_mask{};
        bool has_dyn_slot{};
        bool dyn_slot_needs_shr2{};
        u32 num_group_terms{};
        std::array<const IR::Inst*, 4> group_insts{};
        std::array<u32, 4> group_imms{};
        std::array<u32, 4> group_factors{};
        std::array<bool, 4> group_is_mul{};
        u32 group{};
        bool operator==(const DirectVertexKey& other) const noexcept = default;
    };
    struct PendingDirectVec4 {
        DirectVertexKey key{};
        Id vertex{};
        std::array<Id, 4> vals{};
        u8 lane_mask{};
    };
    bool mesh_direct_out{};
    bool mesh_pack2{};
    Id mesh_pack2_wg_id{};
    Id mesh_pack2_in_range{};
    const IR::Block* mesh_direct_reconverge_block{};
    bool mesh_direct_reconverge_at_block_entry{};
    bool mesh_direct_alloc_emitted{};
    Id mesh_direct_records{};
    Id mesh_direct_pcount_var{};
    Id mesh_direct_v_base{};
    Id mesh_direct_i_base{};
    Id mesh_direct_v_count{};
    Id mesh_direct_taken{};
    Id mesh_direct_alloc_func{};
    Id mesh_direct_store_word_func{};
    Id mesh_direct_store_vec4_func{};
    Id mesh_direct_store_idx_func{};
    Id mesh_tiered_v_fit{};
    Id mesh_tiered_vtx_off{};
    Id mesh_tiered_vtx_sec{};
    Id mesh_tiered_vfit4{};
    Id mesh_tiered_vfit16{};
    std::vector<DirectOutVertexSite> mesh_direct_vertex_sites;
    bool mesh_direct_has_loop_sites{false};
    bool mesh_direct_conservative_max_v{false};
    std::unordered_set<const IR::Inst*> mesh_direct_pre_reconverge_insts;
    std::unordered_map<const IR::Inst*, ResolvedMeshVertex> mesh_direct_resolved_attrs;
    std::vector<PendingDirectVec4> bb_direct_pending;
    struct PendingVertexCount {
        DirectVertexKey key{};
        u32 remaining{};
    };
    std::vector<PendingVertexCount> bb_vertex_remaining_writes;
    struct DirectIdxKey {
        std::array<const IR::Inst*, 4> base_terms{};
        u8 num_terms{};
        bool sub4{};
        bool operator==(const DirectIdxKey& other) const noexcept = default;
    };
    struct PendingDirectIdx {
        bool active{};
        DirectIdxKey key{};
        u32 start_const{};
        u32 count{};
        std::array<Id, 8> raw_vals{};
    };
    PendingDirectIdx bb_direct_idx_pending;
    Id mesh_fallback_vec2_ptr{};
    Id MeshFallbackVec2(Id address);

    [[nodiscard]] bool MeshSingleSubgroupBroadcast() const noexcept {
        const bool subgroup_free{warp_shared && !warp_shared_check};
        return mesh_fb_opt && mesh_fallback && mesh_threads > 0 &&
               mesh_threads <= profile.min_subgroup_size &&
               profile.SupportsSubgroupStage(Stage::Compute) && profile.support_vote &&
               !subgroup_free;
    }
    [[nodiscard]] bool MeshSingleSubgroupMaxV() const noexcept {
        static const bool mesh_sg_epilogue_on = [] {
            const char* e = std::getenv("RX_VK_MESH_SG_EPILOGUE");
            return !(e && e[0] == '0');
        }();
        const u32 max_direct_threads{
            (Shader::W96VsVaryingF16AndMeshEnabled() && profile.min_subgroup_size >= 64U) ? 64U : 32U};
        return mesh_sg_epilogue_on && mesh_threads > 0 && mesh_threads <= max_direct_threads &&
               mesh_threads <= profile.min_subgroup_size &&
               profile.SupportsSubgroupStage(Stage::Compute) &&
               profile.support_subgroup_arithmetic;
    }
    Id mesh_fallback_word_ptr{};   ///< PhysicalStorageBuffer pointer to a block of one u32
    Id mesh_fallback_word_ro_ptr{};   ///< Read-only PhysicalStorageBuffer pointer to a block of one u32
    Id mesh_fallback_vec4_ptr{};   ///< (BC-1a) the same for a block of four u32
    Id mesh_fallback_vec4_ro_ptr{};   ///< Read-only PhysicalStorageBuffer pointer to a block of four u32
    Id mesh_fallback_payload_base{};   ///< Hoisted payload base address for fallback mesh workgroup
    u32 mesh_fallback_payload_member_index{};
    u32 mesh_fallback_records_member_index{};
    u32 mesh_fallback_indirect_input_member_index{};
    u32 mesh_fallback_attr_pool_member_index{};
    bool wants_mesh_fallback_attr_pool{false};
    /// (PAN-W83-5) Shared global attribute scratch pool BDA (selects pushed attr_pool_bda when non-zero, else records + MESH_FALLBACK_POOL_OFFSET)
    Id MeshFallbackAttrPoolBase(Id records);
    /// A pointer to the u32 at a PhysicalStorageBuffer device address
    Id MeshFallbackWord(Id address);
    Id MeshFallbackWordRO(Id address);
    /// (claysong, mma_layout.h mesh_fallback_shared_warp) a pointer to one of the shared warp's counters past the records
    Id MeshFallbackWarpCounter(u32 counter);
    /// (claysong #1477 BC-1a) the four words at a device address (the mesh fallback's Packed4 runs of four lines)
    Id MeshFallbackVec4(Id address);
    Id MeshFallbackVec4RO(Id address);

    Id load_const_func_u8{};
    Id load_const_func_u16{};
    Id load_const_func_u32{};
    Id load_const_func_f32{};
    Id load_const_func_u32x2{};
    Id load_const_func_u32x4{};

    // Sirit::Id doesn't play nice with *::set<>
    ::Common::unordered_set<u32> non_uniform_ids;

    bool uses_nonuniform_sampled_image{};
    bool uses_nonuniform_storage_image{};
    bool uses_nonuniform_uniform_texel_buffer{};
    bool uses_nonuniform_storage_texel_buffer{};
    bool can_terminate_on_demote{};

    // (claysong, AMD RDNA 3/3.5/4) Fused WMMA 16x16x16 N-pair, zero-C, quad-A, and K-chain state.
    struct Wmma16Step {
        enum class Kind : u8 { Skip, Single, Pair, PairZeroC, QuadZeroC, PairK2ZeroC };
        Kind kind{Kind::Single};
        IR::Inst* m0{};
        IR::Inst* m1{};
        IR::Inst* m2{};
        IR::Inst* m3{};
        std::vector<IR::Inst*> deferred_extracts;
    };
    struct Wmma16FusedState {
        bool active{};
        Id pair_fn{};
        Id pair_zero_c_fn{};
        Id quad_zero_c_fn{};
        Id quad_ret_type{};
        Id pair_k2_zero_c_fn{};
        std::unordered_map<const IR::Inst*, Wmma16Step> steps;
        std::unordered_set<const IR::Inst*> skip_insts;
    };
    Wmma16FusedState wmma16_fused{};

    // (Wave 16/19) Safe Fragment & Compute RelaxedPrecision (FP16 half-registers, RX_VK_FP16_FRAG=1 / RX_VK_FP16_COMPUTE=1)
    bool frag_fp16_active{};
    bool current_inst_relaxed{};
    std::unordered_set<const IR::Inst*> relaxed_fp32_insts;
    std::unordered_set<u32> relaxed_ids;
    std::unordered_set<const IR::Inst*> bounded_sam_f16_insts;
    std::unordered_set<const IR::Inst*> narrow_u16_insts;
    std::unordered_set<const IR::Inst*> narrow_u16_needs_u32;
    std::unordered_map<const IR::Inst*, Id> u16_defs;
    struct U16LoopPhiInfo {
        size_t init_idx{};
        u32 init_imm{};
        size_t step_idx{};
        const IR::Inst* step_inst{};
        u32 step_imm{};
    };
    std::unordered_map<const IR::Inst*, U16LoopPhiInfo> u16_loop_phis;
    std::unordered_set<const IR::Inst*> elided_subgroup_barriers;
    std::unordered_map<const IR::Inst*, Id> float_image_read_f32;
    // (Wave 45-A) VertexB backward dataflow slice feeding Position/ClipDistance/PointSize/Layer/ViewportIndex
    std::unordered_set<const IR::Inst*> position_strict_insts;
    bool mesh_contraction_blocked{false};

    void MarkRelaxedPrecision(Id id) {
        if (Sirit::ValidId(id) && relaxed_ids.insert(id.value).second) {
            Decorate(id, spv::Decoration::RelaxedPrecision);
        }
    }

private:
    void DefineCommonTypes(const Info& info);
    void DefineCommonConstants();
    void DefineInterfaces(const IR::Program& program);
    void DefineLocalMemory(const IR::Program& program);
    void DefineSharedMemory(const IR::Program& program);
    void DefineSharedMemoryFunctions(const IR::Program& program);
    void DefineConstantBuffers(const Info& info, u32& binding);
    void DefineConstantBufferIndirectFunctions(const Info& info);
    void DefineStorageBuffers(const Info& info, u32& binding, u32& table_binding);
    void DefineTextureBuffers(const Info& info, u32& binding, u32& table_binding);
    void DefineImageBuffers(const Info& info, u32& binding, u32& table_binding);
    void DefineTextures(const Info& info, u32& binding, u32& table_binding, u32& scaling_index);
    void DefineImages(const Info& info, u32& binding, u32& table_binding, u32& scaling_index);
    void DefineAttributeMemAccess(const Info& info);
    void DefineWriteStorageCasLoopFunction(const Info& info);
    void DefineGlobalMemoryFunctions(const IR::Program& program);
    [[nodiscard]] bool ComputeNeedsLinearCbuf0Search(const IR::Program& program) const;
    void DefineRescalingInput(const Info& info);
    void DefineRescalingInputPushConstant();
    void DefineRescalingInputUniformConstant();
    void DefineRenderArea(const Info& info);

    void DefineInputs(const IR::Program& program);
    void DefineOutputs(const IR::Program& program);
    void DefineMesh(const IR::Program& program);
    bool TryInitMeshDirectOut(const IR::Program& program, u32 record_lines);
    void PlanSharedWarp(const IR::Program& program);
    void PlanShuffleTransposeLds(const IR::Program& program);
    void PlanPrivateSharedMemory(const IR::Program& program);
    void PlanActiveQuadClusteredReduce(const IR::Program& program);
    void DefineSharedWarp();
};

[[nodiscard]] bool HasExternalMeshWrites(const Info& info) noexcept;

} // namespace Shader::Backend::SPIRV
