// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <atomic>
#include <cstdlib>

#include "common/common_types.h"

namespace Shader {

enum class Stage : u32;

struct Profile {
    u32 supported_spirv{0x00010000};
    bool unified_descriptor_binding{};
    bool support_descriptor_aliasing{};
    bool support_int8{};
    bool support_uniform_and_storage_buffer_8bit{};
    bool support_storage_buffer_8bit{};
    bool support_int16{};
    bool support_uniform_and_storage_buffer_16bit{};
    bool support_storage_buffer_16bit{};
    bool support_int64{};
    bool support_vertex_instance_id{};
    bool support_float_controls{};
    bool support_separate_denorm_behavior{};
    bool support_separate_rounding_mode{};
    bool support_fp16_denorm_preserve{};
    bool support_fp32_denorm_preserve{};
    bool support_fp16_denorm_flush{};
    bool support_fp32_denorm_flush{};
    bool support_fp16_signed_zero_nan_preserve{};
    bool support_fp32_signed_zero_nan_preserve{};
    bool support_fp64_signed_zero_nan_preserve{};
    bool support_explicit_workgroup_layout{};
    bool support_workgroup_layout_8bit_access{};
    bool support_workgroup_layout_16bit_access{};
    bool support_shader_quad_control{};
    bool support_quad_shuffles{};
    bool has_quad_broadcast{};
    bool support_vote{};
    bool support_shuffle_relative{};
    bool support_subgroup_arithmetic{};
    bool support_subgroup_clustered{};
    bool support_subgroup_ballot{};
    bool support_subgroup_uniform_control_flow{};
    u32 supported_subgroup_stages{0x7F};
    u32 min_subgroup_size{32};
    bool support_viewport_index_layer_non_geometry{};
    bool support_viewport_mask{};
    bool support_typeless_image_loads{};
    bool support_demote_to_helper_invocation{};
    bool support_int64_atomics{};
    /// (claysong) float adds to storage buffers as one OpAtomicFAddEXT (VK_EXT_shader_atomic_float's
    /// shaderBufferFloat32AtomicAdd), not a compare-exchange loop; with support_descriptor_aliasing only (an f32 view)
    bool support_float32_atomic_add{};
    bool support_shared_int64_atomics{};
    bool support_derivative_control{};
    bool support_geometry_shader_passthrough{};
    bool support_native_ndc{};
    bool support_gl_nv_gpu_shader_5{};
    bool support_gl_amd_gpu_shader_half_float{};
    bool support_gl_texture_shadow_lod{};
    bool support_gl_warp_intrinsics{};
    bool support_gl_variable_aoffi{};
    bool support_gl_sparse_textures{};
    bool support_gl_derivative_control{};
    bool support_scaled_attributes{};
    bool support_multi_viewport{};
    bool support_geometry_streams{};
    bool support_sampled_image_array_nonuniform_indexing{};
    bool support_storage_image_array_nonuniform_indexing{};
    bool support_uniform_texel_buffer_array_nonuniform_indexing{};
    bool support_storage_texel_buffer_array_nonuniform_indexing{};

    bool warp_size_potentially_larger_than_guest{};

    bool lower_left_origin_mode{};
    /// Fragment outputs have to be declared even if they are not written to avoid undefined values.
    /// See Ori and the Blind Forest's main menu for reference.
    bool need_declared_frag_colors{};
    /// Prevents fast math optimizations that may cause inaccuracies
    bool need_fastmath_off{};
    /// Some GPU vendors use a different rounding precision when calculating texture pixel
    /// coordinates with the 16.8 format in the ImageGather instruction than the Maxwell
    /// architecture. Applying an offset does fix this mismatching rounding behaviour.
    bool need_gather_subpixel_offset{};

    /// OpFClamp is broken and OpFMax + OpFMin should be used instead
    bool has_broken_spirv_clamp{};
    /// The Position builtin needs to be wrapped in a struct when used as an input
    bool has_broken_spirv_position_input{};
    /// Offset image operands with an unsigned type do not work
    bool has_broken_unsigned_image_offsets{};
    /// Signed instructions with unsigned data types are misinterpreted
    bool has_broken_signed_operations{};
    /// Float controls break when fp16 is enabled
    bool has_broken_fp16_float_controls{};
    /// Declaring fp32 denorm flush to zero miscompiles on some drivers
    bool has_broken_fp32_denorm_flush{};
    /// Dynamic vec4 indexing is broken on some OpenGL drivers
    bool has_gl_component_indexing_bug{};
    /// The precise type qualifier is broken in the fragment stage of some drivers
    bool has_gl_precise_bug{};
    /// Some drivers do not properly support floatBitsToUint when used on cbufs
    bool has_gl_cbuf_ftou_bug{};
    /// Some drivers poorly optimize boolean variable references
    bool has_gl_bool_ref_bug{};
    /// Ignores SPIR-V ordered vs unordered using GLSL semantics
    bool ignore_nan_fp_comparisons{};
    /// Some drivers have broken support for OpVectorExtractDynamic on subgroup mask inputs
    bool has_broken_spirv_subgroup_mask_vector_extract_dynamic{};
    bool has_broken_spirv_subgroup_shuffle{};
    bool has_broken_spirv_fragment_shuffle{};   // (Lichii #273: AMD's proprietary driver, fragment stages only)
    bool need_mesh_num_workgroups{};   // (RADV before Mesa 26.2.5: reserve mesh grid-size registers)
    u32 max_subgroup_size{};

    u32 gl_max_compute_smem_size{};

    /// Maxwell and earlier nVidia architectures have broken robust support
    bool has_broken_robust{};

    /// Hardware sparse BDA arenas replace guest_pages DRAM lookups in global memory translation (Wave 64)
    bool support_sparse_bda{};

    /// Enable sparse BDA arenas on non-fallback Stage::Compute shaders (Wave 67-A)
    bool support_sparse_bda_compute{};

    /// Direct-to-records stream-out for Indexed mesh fallback compute shaders (Wave 65)
    bool support_mesh_direct_out{};

    /// Pack 2x <=32-thread guest meshlets per Wave64 compute workgroup (Wave 67-B)
    bool support_mesh_pack2{};

    /// Two-tier runtime-sized mesh fallback arena with 64B header (HW-2)
    bool fb_tiered_arena{};

    u64 min_ssbo_alignment{};
    u32 max_user_clip_distances{};

    bool SupportsSubgroupStage(Stage stage) const {
        return (supported_subgroup_stages & (1u << static_cast<u32>(stage))) != 0;
    }
};

[[nodiscard]] inline bool W66IrOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W66_IR_OPT")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W69IrOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W69_IR_OPT")};
        return e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W69BbMergeEnabled() noexcept {
    if (!W69IrOptEnabled()) {
        return false;
    }
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W69_BB_MERGE")};
        return !e || e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W69PostCpCseEnabled() noexcept {
    if (!W69IrOptEnabled()) {
        return false;
    }
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W69_POST_CP")};
        return !e || e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W69CbufCoalesceEnabled() noexcept {
    if (!W69IrOptEnabled()) {
        return false;
    }
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W69_CBUF4")};
        return !e || e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W69Wave64ShuffleEnabled() noexcept {
    if (!W69IrOptEnabled()) {
        return false;
    }
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W69_W64_SHFL")};
        return e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W72PbrOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W72_PBR_OPT")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W72PhiCycleEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W72_PHI_CYCLE")};
        return e ? (e[0] != '0') : W72PbrOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W72LicmGuardEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W72_LICM_GUARD")};
        return e ? (e[0] != '0') : W72PbrOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W72PbrSfuEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W72_PBR_SFU")};
        return e ? (e[0] != '0') : W72PbrOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W72SparseOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W72_SPARSE_OPT")};
        return e ? (e[0] != '0') : W72PbrOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W72FragCbuf4Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W72_FRAG_CBUF4")};
        return e ? (e[0] != '0') : W72PbrOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W72TexCacheEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W72_TEX_CACHE")};
        return e ? (e[0] != '0') : W72PbrOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W72SelectF32Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W72_SELECT_F32")};
        return e ? (e[0] != '0') : W72PbrOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W73ComputeOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W73_COMPUTE_OPT")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W73C3SpecEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W73_C3_SPEC")};
        return e ? (e[0] != '0') : W73ComputeOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W73PruneConstIfEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W73_PRUNE_CONST_IF")};
        return e ? (e[0] != '0') : W73ComputeOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W73CoalesceMemEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W73_COALESCE_MEM")};
        return e ? (e[0] != '0') : W73ComputeOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W73W64ShflLdsEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W73_W64_SHFL_LDS")};
        return e ? (e[0] != '0') : W73ComputeOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W73MeshSparseOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W73_MESH_SPARSE_OPT")};
        return e ? (e[0] != '0') : W73ComputeOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W73MeshDirectIdxVecEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W73_MESH_DIRECT_IDX_VEC")};
        return e ? (e[0] != '0') : W73ComputeOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W75VsSchedEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W75_VS_SCHED")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W75PowFoldEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W75_POW_FOLD")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W76ComputeMeshOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W76_COMPUTE_MESH_OPT")};
        return e && *e && e[0] != '0';  // default off: VS OpFunctionCall regression
    }()};
    return enabled;
}

[[nodiscard]] inline bool W76C3SpecV2Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W76_C3_SPEC_V2")};
        return (e && *e) ? (e[0] != '0') : W76ComputeMeshOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W76CsCbufSpanEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W76_CS_CBUF_SPAN")};
        return (e && *e) ? (e[0] != '0') : W76ComputeMeshOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W76CsSfuOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W76_CS_SFU_OPT")};
        return (e && *e) ? (e[0] != '0') : W76ComputeMeshOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W76CsScanAtomicEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W76_CS_SCAN_ATOMIC")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W76CsPack2DirectEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W76_CS_PACK2_DIRECT")};
        return (e && *e) ? (e[0] != '0') : W76ComputeMeshOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W76MeshVertGroupEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W76_MESH_VERT_GROUP")};
        return (e && *e) ? (e[0] != '0') : W76ComputeMeshOptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W78ComputeMeshOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W78_COMPUTE_MESH")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W78PbrPhiLicmEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W78_PBR_PHI_LICM")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline int W78SgWaterfallMode() noexcept {
    static const int mode{[] {
        const char* const e{std::getenv("RX_VK_W78_SG_WATERFALL")};
#ifdef __ANDROID__
        if (!e || !*e) return 1;
#else
        if (!e || !*e) return 0;
#endif
        return std::atoi(e);
    }()};
    return mode;
}

[[nodiscard]] inline bool W78VsXmadSparseEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W78_VS_XMAD_SPARSE")};
        return e && *e && e[0] != '0';  // default off (Wave 79 VS regression)
    }()};
    return enabled;
}

[[nodiscard]] inline bool W78BoundedSamF16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W78_BOUNDED_SAM_F16")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79ComputeMeshEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_COMPUTE_MESH")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79MeshZeroPrimExitEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_MESH_ZERO_PRIM_EXIT")};
        return (e && *e) ? (e[0] != '0') : W79ComputeMeshEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79CsShflQuadEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_CS_SHFL_QUAD")};
        return (e && *e) ? (e[0] != '0') : W79ComputeMeshEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79CsPack2IndirectEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_CS_PACK2_INDIRECT")};
        return (e && *e) ? (e[0] != '0') : W79ComputeMeshEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79CsPrivSmemEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_CS_PRIV_SMEM")};
        return (e && *e) ? (e[0] != '0') : W79ComputeMeshEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82MeshAosVtxEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_MESH_AOS_VTX")};
        if (e && *e) {
            return e[0] != '0';
        }
        return false;
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82MeshInlineIdxEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_MESH_INLINE_IDX")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W83PanBurstMeshconvEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W83_PAN_BURST_MESHCONV")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79PredFuseEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_PRED_FUSE")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79ExactMemoEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_EXACT_MEMO")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79RoSsboNwEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_RO_SSBO_NW")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79MainAluEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W79_MAIN_ALU")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W79GgxSfuEnabled() noexcept {
    static const bool sub{[] {
        const char* const e{std::getenv("RX_VK_W79_GGX_SFU")};
        return !e || !*e || e[0] != '0';
    }()};
    return W79MainAluEnabled() && sub;
}

[[nodiscard]] inline bool W79LoopGgxLicmEnabled() noexcept {
    static const bool sub{[] {
        const char* const e{std::getenv("RX_VK_W79_LOOP_GGX_LICM")};
        return !e || !*e || e[0] != '0';
    }()};
    return W79MainAluEnabled() && sub;
}

[[nodiscard]] inline bool W79CseSfuOrderEnabled() noexcept {
    static const bool sub{[] {
        const char* const e{std::getenv("RX_VK_W79_CSE_SFU_ORDER")};
        return !e || !*e || e[0] != '0';
    }()};
    return W79MainAluEnabled() && sub;
}

[[nodiscard]] inline bool W79FswzImmEnabled() noexcept {
    static const bool sub{[] {
        const char* const e{std::getenv("RX_VK_W79_FSWZ_IMM")};
        return !e || !*e || e[0] != '0';
    }()};
    return W79MainAluEnabled() && sub;
}

[[nodiscard]] inline bool W79GradSingleMipEnabled() noexcept {
    static const bool sub{[] {
        const char* const e{std::getenv("RX_VK_W79_GRAD_SINGLE_MIP")};
        return !e || !*e || e[0] != '0';
    }()};
    return W79MainAluEnabled() && sub;
}

[[nodiscard]] inline bool W79WarpUniformEnabled() noexcept {
    static const bool sub{[] {
        const char* const e{std::getenv("RX_VK_W79_WARP_UNIFORM")};
        return !e || !*e || e[0] != '0';
    }()};
    return W79MainAluEnabled() && sub;
}

[[nodiscard]] inline bool W82Ir3OptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_IR3_OPT")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82VsXmadZeroBranchEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_VS_XMAD_NOBRANCH")};
        return (e && *e) ? (e[0] != '0') : W82Ir3OptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82DomShflLdsEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_DOM_SHFL_LDS")};
        return (e && *e) ? (e[0] != '0') : W82Ir3OptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82Bounded16BitEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_BOUNDED_16BIT")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82FragVgprOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_FRAG_VGPR_OPT")};
        return (e && *e) ? (e[0] != '0') : W82Ir3OptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82TexPrefetchOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_TEX_PREFETCH_OPT")};
        return (e && *e) ? (e[0] != '0') : W82Ir3OptEnabled();
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82SfuBarrierOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_SFU_BARRIER_OPT")};
        return (e && *e) ? (e[0] != '0') : W82Ir3OptEnabled();
    }()};
    return enabled;
}

struct W82Ir3Stats {
    std::atomic<u64> xmad_vs{0};
    std::atomic<u64> sparse4{0};
    std::atomic<u64> dom_shfl{0};
    std::atomic<u64> fp16_ops{0};
    std::atomic<u64> u16_ops{0};
    std::atomic<u64> fs_sunk{0};
    std::atomic<u64> fs_sched{0};
    std::atomic<u64> tex_pref{0};
    std::atomic<u64> sfu_folds{0};
    std::atomic<u64> bar_elided{0};
    std::atomic<u64> mod_mask{0};
};

[[nodiscard]] inline W82Ir3Stats& GetW82Ir3Stats() noexcept {
    static W82Ir3Stats stats{};
    return stats;
}

[[nodiscard]] inline bool W82VgprMeshSpillEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_VGPR_MESH_SPILL")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82VgprSchedV2Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_VGPR_SCHED_V2")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82VgprCsGmRematEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_VGPR_CS_GM_REMAT")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82VgprLoopU16SamEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_VGPR_LOOP_U16_SAM")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W82VgprStats {
    std::atomic<u64> mesh_vgrp_stream{0};
    std::atomic<u64> mesh_map16k{0};
    std::atomic<u64> sched_v2_regs_saved{0};
    std::atomic<u64> sched_v2_regions{0};
    std::atomic<u64> gm_cond_writes{0};
    std::atomic<u64> gm_ro_restored{0};
    std::atomic<u64> remat_clones{0};
    std::atomic<u64> loop_hoist_capped{0};
    std::atomic<u64> u16_loop_phis{0};
    std::atomic<u64> sam_gather_grad_f16{0};
    std::atomic<u64> vtx_pack_f16{0};
};

[[nodiscard]] inline W82VgprStats& GetW82VgprStats() noexcept {
    static W82VgprStats stats{};
    return stats;
}

[[nodiscard]] inline bool W82EarlyPreambleC1Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_EARLY_PREAMBLE_C1")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W82RadStats {
    std::atomic<u64> ro_ubo_promoted{0};
    std::atomic<u64> c1_brx_folded{0};
};

[[nodiscard]] inline W82RadStats& GetW82RadStats() noexcept {
    static W82RadStats stats{};
    return stats;
}

[[nodiscard]] inline bool W82DynUboWinEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_DYN_UBO_WIN")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82SplitTableSet1Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_SPLIT_TABLE_SET1")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W82MemoCubemapRoEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W82_MEMO_CUBEMAP_RO")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

struct W82WildStats {
    std::atomic<u64> dyn_ubo_progs{0};
    std::atomic<u64> set1_progs{0};
};

[[nodiscard]] inline W82WildStats& GetW82WildStats() noexcept {
    static W82WildStats stats{};
    return stats;
}

[[nodiscard]] inline bool W83SparseBdaStoresEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W83_SPARSE_BDA_STORES")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W83EarlyPreambleUnlockEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W83_EARLY_PREAMBLE_UNLOCK")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W83SparseBdaFastHiEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W83_SPARSE_BDA_FAST_HI")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W83CsSubgroupCseEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W83_CS_SUBGROUP_CSE")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W83BoundedU16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W83_BOUNDED_U16")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

struct W83GpuStats {
    std::atomic<u64> bda_store_fns{0};
    std::atomic<u64> ep_mixed_ubo{0};
    std::atomic<u64> fast_hi{0};
    std::atomic<u64> sg_cse{0};
    std::atomic<u64> bounded_u16{0};
};

[[nodiscard]] inline W83GpuStats& GetW83GpuStats() noexcept {
    static W83GpuStats stats{};
    return stats;
}

[[nodiscard]] inline bool W84cCsEpUvec4Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W84C_CS_EP_UVEC4")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W84cCsLoadPrefetchEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W84C_CS_LOAD_PREFETCH")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W84cCsWaveOverlapEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W84C_CS_WAVE_OVERLAP")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W84cMeshLoopStreamEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W84C_MESH_LOOP_STREAM")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W84cShaderStats {
    std::atomic<u64> cs_uvec4{0};
    std::atomic<u64> cs_ep_ubo{0};
    std::atomic<u64> cs_inline_atom{0};
    std::atomic<u64> cs_ld_hoisted{0};
    std::atomic<u64> cs_pack2_96{0};
    std::atomic<u64> mesh_loop_direct{0};
    std::atomic<u64> mesh_vgrp_flushes{0};
};

[[nodiscard]] inline W84cShaderStats& GetW84cShaderStats() noexcept {
    static W84cShaderStats stats{};
    return stats;
}

[[nodiscard]] inline bool W84dBdaVpullQuantEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W84D_BDA_VPULL_QUANT")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W84dSparseShift6Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W84D_SPARSE_SHIFT6")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W84dStats {
    std::atomic<u64> sparse_shift6{0};
};

[[nodiscard]] inline W84dStats& GetW84dStats() noexcept {
    static W84dStats stats{};
    return stats;
}

[[nodiscard]] inline bool W84SinkAffinitySchedEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W84M_SINK_AFFINITY_SCHED")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W84CubemapMemoTransientEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W84M_CUBEMAP_MEMO_TRANSIENT")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W84mStats {
    std::atomic<u64> early_pre_shielded_fs{0};
    std::atomic<u64> gfx_uvec4_unlocked{0};
    std::atomic<u64> sink_sched_blocks{0};
    std::atomic<u64> sam_v2_moved{0};
    std::atomic<u64> ballot_first_cse{0};
};

[[nodiscard]] inline W84mStats& GetW84mStats() noexcept {
    static W84mStats stats{};
    return stats;
}

[[nodiscard]] inline bool W86FsPhiSinkHoistEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W86_FS_PHI_SINK_HOIST")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W86PbrIsamUboEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W86_PBR_ISAM_UBO")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W86S2Stats {
    std::atomic<u64> pbr_isam_restored{0};
    std::atomic<u64> pbr_uvec4_unlocked{0};
    std::atomic<u64> pbr_ro_ubo_dyn{0};
    std::atomic<u64> fs_phi_peeled{0};
    std::atomic<u64> fs_postloop_hoisted{0};
    std::atomic<u64> fs_diamond_tex_pref{0};
};

[[nodiscard]] inline W86S2Stats& GetW86S2Stats() noexcept {
    static W86S2Stats stats{};
    return stats;
}

[[nodiscard]] inline bool W86SparseSinkStoresEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W86_SPARSE_SINK_STORES")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W86WarpShflNoLoopEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W86_WARP_SHFL_NO_LOOP")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W86MeshDirectPack2Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W86_MESH_DIRECT_PACK2")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W86S3Stats {
    std::atomic<u64> sparse_sink_stores{0};
    std::atomic<u64> shfl_split_bcast{0};
    std::atomic<u64> shfl_quad_bcast{0};
    std::atomic<u64> shfl_lds_dyn{0};
    std::atomic<u64> mesh_cons_direct{0};
    std::atomic<u64> mesh_sched_isbe{0};
};

[[nodiscard]] inline W86S3Stats& GetW86S3Stats() noexcept {
    static W86S3Stats stats{};
    return stats;
}

[[nodiscard]] inline bool W88GuardedLoopOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W88_GUARDED_LOOP_OPT")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W88SafeFp16RelaxedEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W88_SAFE_FP16_RELAXED")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W88MeshPack2BurstEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W88_MESH_PACK2_BURST")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W88CsUniformShflEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W88_CS_UNIFORM_SHFL")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W88Stats {
    std::atomic<u64> guarded_sunk{0};
    std::atomic<u64> guarded_hoist{0};
    std::atomic<u64> persp_pref{0};
    std::atomic<u64> same_cond_merged{0};
    std::atomic<u64> fp16_fs_relaxed{0};
    std::atomic<u64> fp16_cs_relaxed{0};
    std::atomic<u64> mesh_pack2_progs{0};
    std::atomic<u64> cs_unif_shfl{0};
    std::atomic<u64> cs_pack2_2d{0};
};

[[nodiscard]] inline W88Stats& GetW88Stats() noexcept {
    static W88Stats stats{};
    return stats;
}

[[nodiscard]] inline bool W89DepthMdiUnblockEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W89_DEPTH_MDI_UNBLOCK")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W89CubemapMemoWakeEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W89_CUBEMAP_MEMO_WAKE")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

struct W89ShaderStats {
    std::atomic<u64> vs_ubo_vec4{0};
    std::atomic<u64> vs_pointsize_stripped{0};
};

[[nodiscard]] inline W89ShaderStats& GetW89ShaderStats() noexcept {
    static W89ShaderStats stats{};
    return stats;
}

[[nodiscard]] inline bool W90MeshPack2FixedEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W90_MESH_PACK2_FIXED")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W90FullscreenFuseEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W90_FULLSCREEN_FUSE")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W90CsUnifWakeEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W90_CS_UNIF_WAKE")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W91MeshDeadAttrEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W91_MESH_DEAD_ATTR")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W91VsUboWakeEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W91_VS_UBO_WAKE")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W92CsUboSafeEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W92_CS_UBO_SAFE")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W93PbrFp16ExpandEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W93_PBR_FP16_EXPAND")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W93CsPack2Fp16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W93_CS_PACK2_FP16")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W94VsFmaRelaxEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W94_VS_FMA_RELAX")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W94TieredZeroOhEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W94_TIERED_ZERO_OH")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W94CsFbOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W94_CS_FB_OPT")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W95CubemapMemoExactEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W95_CUBEMAP_MEMO_EXACT")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W96DepthBdaMdiEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W96_DEPTH_BDA_MDI")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W96CsFp16AtomOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W96_CS_FP16_ATOM_OPT")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W96CsBdaStoresEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W96_CS_BDA_STORES")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W96VsVaryingF16AndMeshEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W96_VS_VARYING_F16_AND_MESH")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W97FallbackMegaBurstEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W97_FALLBACK_MEGA_BURST")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W97CsPack2AndPageCseEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W97_CS_PACK2_AND_PAGE_CSE")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W98CubemapF122FixEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W98_CUBEMAP_F122_FIX")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W98FpSignSelectUnwrapEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W98_FP_SIGN_SELECT_UNWRAP")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W98CsSsboBoundedFp16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W98_CS_SSBO_BOUNDED_FP16")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W99SmartNanGuardEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W99_SMART_NAN_GUARD")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W99MeshFallbackOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W99_MESH_FALLBACK_OPT")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W99PageCseExtEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W99_PAGE_CSE_EXT")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W100RoEarlyZEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W100_RO_EARLY_Z")};
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }()};
    return enabled;
}

[[nodiscard]] inline bool W106CsFp16ExpandEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W106_CS_FP16_EXPAND")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W106CsSamFp16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W106_CS_SAM_FP16")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W106FbPack2AtomCoalesceEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W106_FB_PACK2_ATOM_COALESCE")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W107FmaLoopFp16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W107_FMA_LOOP_FP16")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W107FragExplicitSamFp16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W107_FRAG_EXPLICIT_SAM_FP16")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W107SfuBoundedFwdFp16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W107_SFU_BOUNDED_FWD_FP16")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W108FragSamFp16ExpandEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W108_FRAG_SAM_FP16_EXPAND")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W108FragFp16EpilogueEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W108_FRAG_FP16_EPILOGUE")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W112MeshClipCullEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W112_MESH_CLIP_CULL")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W155FsFp16CloseEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W155_FS_FP16_CLOSE")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W155FsFastMathEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W155_FS_FAST_MATH")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W161MeshEpilogueOptEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W161_MESH_EPILOGUE_OPT")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

[[nodiscard]] inline bool W166MeshPack2SafeEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_W166_MESH_PACK2_SAFE")};
        return e && *e && e[0] != '0';
    }()};
    return enabled;
}

struct W90ShaderStats {
    std::atomic<u64> mesh_pack2_w90{0};
    std::atomic<u64> fs_lod0_pref{0};
    std::atomic<u64> cs_unif_shfl_w90{0};
    std::atomic<u64> cs_uvec4_w90{0};
    std::atomic<u64> cs_ep_ubo_w90{0};
};

[[nodiscard]] inline W90ShaderStats& GetW90ShaderStats() noexcept {
    static W90ShaderStats stats{};
    return stats;
}

} // namespace Shader
