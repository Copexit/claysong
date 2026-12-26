// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <bitset>
#include <cstdint>
#include <map>
#include <optional>
#include <vector>

#include "common/common_types.h"
#include "shader_recompiler/varying_state.h"

namespace Shader {

enum class AttributeType : u8 {
    Float,
    SignedInt,
    UnsignedInt,
    SignedScaled,
    UnsignedScaled,
    Disabled,
};

enum class InputTopology {
    Points,
    Lines,
    LinesAdjacency,
    Triangles,
    TrianglesAdjacency,
};

struct InputTopologyVertices {
    static u32 vertices(InputTopology input_topology) {
        switch (input_topology) {
        case InputTopology::Lines:
            return 2;
        case InputTopology::LinesAdjacency:
            return 4;
        case InputTopology::Triangles:
            return 3;
        case InputTopology::TrianglesAdjacency:
            return 6;
        case InputTopology::Points:
        default:
            return 1;
        }
    }
};

enum class CompareFunction {
    Never,
    Less,
    Equal,
    LessThanEqual,
    Greater,
    NotEqual,
    GreaterThanEqual,
    Always,
};

enum class TessPrimitive {
    Isolines,
    Triangles,
    Quads,
};

enum class TessSpacing {
    Equal,
    FractionalOdd,
    FractionalEven,
};

struct TransformFeedbackVarying {
    u32 buffer{};
    u32 stream{};
    u32 stride{};
    u32 offset{};
    u32 components{};
};

struct VaryingSlot {
    u8 location{0xFF};
    u8 component{0};
};

struct RuntimeInfo {
    std::array<AttributeType, 32> generic_input_types{};
    VaryingState previous_stage_stores;
    /// Fragment stage after a mesh program: generic inputs it writes per primitive.
    std::bitset<32> per_primitive_generics{};
    /// Last pre-rasterization stage: generic outputs the fragment stage reads screen-linear.
    /// They are written times Position.w and the fragment stage reads them perspective-correct
    /// times FragCoord.w, so clipping a primitive close to the camera interpolates them right.
    std::bitset<32> noperspective_outputs{};
    /// Fragment stage: the previous stage writes noperspective_outputs (not a mesh program).
    bool scaled_noperspective_inputs{};
    /// Fragment stage after a mesh program that draws points: generic inputs the hardware's point sprite
    /// replaces with the coordinate within the point (s, t, 0, 1), as NVN's do with the generics the mesh
    /// program leaves unwritten.
    std::bitset<32> point_coord_generics{};
    std::map<IR::Attribute, IR::Attribute> previous_stage_legacy_stores_mapping;

    bool convert_depth_mode{};
    bool force_early_z{};
    /// Work around drivers that mix up results across calls to the 128-bit global-load helper.
    bool inline_global_128_loads{};
    /// Bit i set iff runtime verified texture descriptor i has eff_levels==1, minFilter==magFilter,
    /// and maxAnisotropy<=1.0 (safe to lower Fragment ImplicitLod -> ExplicitLod(0.0)).
    u64 single_mip_exact_tex_mask{0};
    /// Bit i set iff runtime verified texture descriptor i uses an UNORM/SRGB/SNORM format whose sampled value
    /// is bounded in [-1.0, +1.0] (safe for zero-overflow sam.f16 RelaxedPrecision returns).
    u64 bounded_unorm_tex_mask{0};
    /// Bit i set iff color target i is a floating-point format (SFLOAT or UFLOAT) that can hold NaN/Inf.
    u8 color_output_float_mask{0xFF};
    /// Bit i set iff color target i is an unsigned floating-point format (e.g. B10G11R11_UFLOAT_PACK32).
    u8 color_output_ufloat_mask{0};
    /// True when color_output_float_mask / color_output_ufloat_mask were populated by the caller.
    bool color_output_masks_valid{false};
    /// (claysong) a mesh stage with no task stage before it: its workgroups start at the draw's first, as a task stage's do
    bool mesh_without_task{};
    /// (claysong) a GPU without VK_EXT_mesh_shader: task and mesh programs are compute shaders that write their stage
    /// buffer outputs to storage buffers, and a generated vertex stage reads those records back.
    bool mesh_fallback{};
    /// (claysong) the generated vertex stage of that fallback: it reads a record per position and writes the stage's outputs
    bool mesh_fallback_vertex{};
    /// (claysong) a mesh program with a task program before it: the task's count in its payload bounds the mesh workgroups
    bool mesh_fallback_task{};
    /// (claysong) that task program's threads: task workgroup w starts its meshlets at slots w * threads + i
    u32 mesh_fallback_task_threads{};
    /// (claysong) the fallback's record slots: mesh workgroups past this one write nothing
    u32 mesh_fallback_capacity{};
    /// (claysong) how the fallback's mesh stage lays out its records and its vertex stage reads them
    /// (Backend::SPIRV::MeshFallbackLayout, RX_VK_MESH_FB_LAYOUT); 0: record after record
    u32 mesh_fallback_layout{};

    TessPrimitive tess_primitive{};
    TessSpacing tess_spacing{};
    bool tess_clockwise{};

    InputTopology input_topology{};

    std::optional<float> fixed_state_point_size;
    std::optional<CompareFunction> alpha_test_func;
    float alpha_test_reference{};

    /// Static Y negate value
    bool y_negate{};
    /// Use storage buffers instead of global pointers on GLASM
    bool glasm_use_storage_buffers{};

    /// Transform feedback state for each varying
    std::array<TransformFeedbackVarying, 256> xfb_varyings{};
    u32 xfb_count{0};

    /// Output types for each color attachment
    std::array<AttributeType, 8> color_output_types{};

    /// Dual source blending
    bool dual_source_blend{};

    /// (Wave 70-B) Cross-stage packed varyings
    bool pack_varyings{};
    std::array<VaryingSlot, 128> packed_varyings{};

    /// (Wave 70-C + Wave 74 R2-3 + Wave 82D) Depth/Color/Occ/Layered MDI batching:
    /// constant buffer(s) replaced by shared SSBO indexed by batch_id * stride + slot
    int8_t batch_cbuf_index{-1};
    int8_t batch_cbuf2_index{-1};     // optional 2nd lowered cbuf (c5 in Color-MDI, c3 in LayeredShadow-MDI)
    uint8_t batch_cbuf_stride_words{16};   // 16, 32, or 64
    int8_t batch_id_location{-1};     // spare Flat uint location (< 32) passed VS->FS for FS batch_ssbo / occ_slot / mat_id
    uint8_t batch_occ_slot{0xFFu};    // VS: slot in batch_cbuf holding per-draw occ_slot_idx to output at batch_id_location
    uint8_t batch_mat_slot{0xFFu};    // VS: slot in batch_cbuf holding per-draw mat_id (packed into high 16 bits of batch_id_location)
    uint8_t batch_layer_slot{0xFFu};  // VS: slot in batch_cbuf holding target_layer for BuiltIn Layer (shaderOutputLayer)
    bool batch_mat_table_enabled{};   // FS: promote scalar texture_descriptors to COMBINED_IMAGE_SAMPLER[16] indexed by mat_id
    bool invariant_position{};        // VS: OpDecorate Position Invariant (W82-RAD-1 Synthetic Depth-MDI Prepass)
    uint32_t fs_batch_ssbo_binding{UINT32_MAX}; // FS: explicit descriptor binding matching VS's shared batch_ssbo
    std::array<uint8_t, 64> batch_cbuf_word_map{};
    std::array<uint8_t, 16> batch_cbuf_u32x4_slot{0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu,
                                                  0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu};
    std::array<uint8_t, 64> batch_cbuf2_word_map{};
    std::array<uint8_t, 16> batch_cbuf2_u32x4_slot{0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu,
                                                   0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu, 0xFFu};

    /// (Wave 82) Direct-BDA vertex pulling in DepthBatchProgram (zero OpFunctionCall)
    struct BatchVbAttr {
        uint8_t bda_slot{0xFFu};   // u32 slot in batch_cbuf holding low 32 bits of stream BDA (high at bda_slot+1)
        uint8_t fmt_kind{0};       // 1=R32F, 2=R32G32F, 3=R32G32B32F, 4=R32G32B32A32F, 5=R16G16F, 6=R16G16B16A16F
        uint8_t psb_align{4};      // exact gcd alignment (2 or 4)
        uint8_t _pad{0};
        uint16_t attr_offset{0};   // byte offset within vertex
        uint16_t vb_stride{0};     // stream stride in bytes
    };
    uint16_t batch_vb_bda_mask{0};
    std::array<BatchVbAttr, 16> batch_vb_attrs{};

    /// (Wave 76) Direct-dispatch 2x compute workgroup packing (32->64 / 96->192 with push-constant grid guard)
    bool cs_pack2_direct{};
};

} // namespace Shader
