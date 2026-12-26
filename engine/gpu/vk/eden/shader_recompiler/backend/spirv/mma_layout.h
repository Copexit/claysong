// (claysong) The device's element order of the 16x8x16 f16 cooperative matrices HMMA_nx2 runs on.
//
// A lane's HMMA fragment registers hold its matrix elements in the console's order (PTX mma.m16n8k16's: two f16
// a register, low half first). The host's cooperative matrices hold each lane's share in an order of the
// implementation's own; vk_coopmat.cpp measures it at start, and only when every lane holds the same positions in
// both does the back end turn HMMA_nx2 on. Element e of the console's fragment is then the device's element
// mma_order_x[e].
#pragma once

#include <array>
#include <cstdint>

namespace Shader::Backend::SPIRV {

inline std::array<uint32_t, 8> mma_order_a{0, 1, 2, 3, 4, 5, 6, 7};
inline std::array<uint32_t, 4> mma_order_b{0, 1, 2, 3};
inline std::array<uint32_t, 4> mma_order_c{0, 1, 2, 3};
inline bool mma_software = false;   // (HMMA_nx2 in software: emit_spirv_warp.cpp, RX_VK_MMA_SOFTWARE=1)
// (claysong) and in which form (mma_software.h SoftwareMmaForm: 0 the loop, 1 unrolled, 2 unrolled with the GPU's f16 rounding,
// 3 that with f16 pair dot products), chosen by vk_coopmat.cpp's self-test; and whether its quad broadcasts may be used (the device
// has quad operations in every stage)
inline uint32_t mma_software_form = 0;
inline bool mma_software_quad = false;
// (claysong, AMD RDNA 3/4) HMMA_nx2 on 16x16x16 f16 cooperative matrices: the console's fragments are staged through a
// per-subgroup tile of shared memory at their PTX m16n8k16 positions, so the device's own lane layout does not matter
// (emit_spirv_warp.cpp DefineWmma16MatrixFunction, vk_coopmat.cpp). B and C are padded to 16 columns with zeros.
inline bool mma_wmma16 = false;
// (with mma_wmma16) one 16x16x16 multiply instead of two K=8 halves rounded to f16 between them as HMMA.F16 does
inline bool mma_wmma16_fast = false;
// (with mma_wmma16) fuse N-pairs (two HMMA_nx2 sharing A into one 16x16 [B0|B1] DontInline call)
inline bool mma_wmma16_fused = true;
// shared memory the WMMA16 tiles add per subgroup, in u32 words: A (16x16 row major), B's two K halves (each 16x16 column
// major, the other half's rows zero) and C/D (16x16 row major), 16x16 f16 = 128 words each
inline constexpr uint32_t mma_wmma16_tile_words = 4 * 128;
inline constexpr uint32_t mma_wmma16_tile_bytes = mma_wmma16_tile_words * 4;
// the device's maxComputeSharedMemorySize (vk_coopmat.cpp): a program whose tiles would pass it multiplies in software
inline uint32_t mma_wmma16_shared_limit = 0;
// the device's computeFullSubgroups (vk_coopmat.cpp): with it a workgroup X width that is a multiple of 32 is created with
// REQUIRE_FULL_SUBGROUPS (vk_draw.cpp pin_subgroup), so no subgroup has lanes missing; without it no program uses the tiles
inline bool mma_wmma16_full_subgroups = false;
inline uint32_t mma_wmma16_max_subgroups = 0;
// (claysong) B through a workgroup memory tile per subgroup instead of shuffles (mma_software.h SoftwareMmaStagedB), in compute
// programs whose 32-lane subgroups are full: 0 never, else the device's maxComputeSharedMemorySize, which the program's own
// workgroup memory and the tiles must fit (vk_coopmat.cpp's self-test, RX_VK_MMA_STAGE_B)
inline uint32_t mma_software_staged_b = 0;
// (with it) the device's computeFullSubgroups (vk_coopmat.cpp choose_staged_b, as mma_wmma16_full_subgroups): a workgroup X width
// that is a multiple of 32 then has REQUIRE_FULL_SUBGROUPS (vk_draw.cpp pin_subgroup), so SubgroupId * 16 stays within the tiles
// and no lane of a subgroup is missing at its barriers; without it no program stages B
inline bool mma_software_full_subgroups = false;
// (amd-fix) float colour outputs carry no NaN or infinity to their target (EmitSetFragColor): one NaN texel spreads
// through bloom/blur/downsample averages into glowing blocks (the game's flowers on AMD, Claysong issue 606). On for every
// card since v2.0.6 (vk_coopmat.cpp coopmat_init); RX_VK_NAN_GUARD=0 turns it off. Idea from NX2navi patch 0027.
inline bool frag_nan_guard = false;
// (amd-fix) gl_Position decorated Invariant (vertex and mesh outputs): the game draws a depth pre-pass, then the colour
// pass again with depth EQUAL; Maxwell computes the same position in both, AMD's compiler may not without Invariant, and
// the colour pass is then rejected in spots: holes showing the bright sky, blown up by bloom (the glowing flowers).
// On for every card but NVIDIA (vk_coopmat.cpp); position_invariant=Off turns it off. From NX2navi patch 0007.
inline bool position_invariant = false;
// (claysong) An out-of-bounds texel fetch answers zero, as NVIDIA's GPUs answer it (measured on an RTX 3090), rather than
// whatever the host's does (EmitImageFetch). Vulkan leaves it undefined without robustImageAccess; on AMD the ground fog's
// off-screen depth reads drew a pale box at the screen's edges. Every card but NVIDIA (gpu/vk/device_policy.h); fetch_bounds
inline bool fetch_bounds = false;
// (claysong) and texel buffers' fetches too: only when robustBufferAccess2 is off (the Debug tab's Robust buffers Off, RX_VK_ROBUST=0,
// or a driver without it), which otherwise answers their out-of-bounds reads with zero already (vk_coopmat.cpp)
inline bool fetch_bounds_buffers = false;
// (claysong) isnan tested on the value's bits (IsNan in emit_spirv_floating_point.cpp), not OpIsNan, for AMD's older Windows
// shader compiler (RX 5000 and RX 6000: gpu/vk/device_policy.h); nan_bits=Off or On
inline bool nan_bits = false;
// (claysong) In compute-fallback mesh stages, emit NoContraction f32 multiplies as OpFma(a, b, -0.0f) (EmitFPMul32):
// AMD's older Windows proprietary shader compiler (RDNA 1 and 2: gpu/vk/device_policy.h) ignores NoContraction and
// reassociates fma(t, v * rsq, add) into fma(rsq * t, v, add) in depth-only mesh fallback shaders where gl_Position
// cannot be decorated Invariant, causing grass tips to fail the colour pass's EQUAL depth test and flash white.
// OpFma(a, b, -0.0f) is IEEE-754 bit-exact with a * b and blocks the reassociation; mesh_strict_fmul=Off or On
inline bool mesh_fallback_strict_fmul = false;
// (claysong) a storage buffer table's entries searched in a loop the driver is asked not to unroll (DefineGlobalMemoryFunctions),
// not one test an entry written out sixteen times. Mesa inlines every function, DontInline or not: the game's foliage culling
// (53caac5f) has 46 global accesses, each with its ~70 table entries written out, over 100k instructions that Intel's
// compiler did not finish in minutes, and every compute pipeline queued behind it on Intel's one build thread waited:
// mesh-drawn rocks and doors white, the forest grey. In a loop: 12 s. On for Intel's Mesa driver (vk_coopmat.cpp); RX_VK_GM_LOOP=0 or 1
inline bool global_table_loop = false;
// (claysong) The mesh fallback's task and mesh stages read global memory through the guest page table alone, the way the console's
// GPU reads it, not by searching the program's storage buffers (DefineGlobalMemoryFunctions). The search is the cost there: on an
// Iris Xe the fallback's colour mesh stages are held to 32 lanes at the register file's limit, and each of their global loads,
// inlined with its four buffers and three table entries, filled the program with spill code: 739acd67 (Overworld Castle's) took
// 12.3 ms a frame, 5.7 ms with its loads through the table, its 243 million loads the same words both ways. A storage buffer in a
// virtual pool (from 1 TB) is not in the table and reads 0. On for Intel's Mesa driver (vk_coopmat.cpp); the mesh_fallback_pages
// setting (RX_VK_MESH_PAGES) Off or On
inline bool mesh_fallback_pages = false;
// (claysong) The most mesh workgroups a task program may start (emit_spirv_mesh.cpp task_cap): the task_mesh_cap setting
// (RX_VK_TASK_CAP), set by vk_coopmat.cpp coopmat_init; 0, one a task thread
inline uint32_t task_mesh_cap = 0;
// (claysong) Vertex, fragment, compute, task and mesh stages' global loads (native task and mesh stages and the mesh fallback's)
// through the guest page table alone, as mesh_fallback_pages does. The search
// over every bound storage buffer, inlined at each load, made a vertex stage with 61 loads 585 ms of RADV's compile (44 ms through
// the table); a native task or mesh stage inlines it at every load (#994). 1: the table alone; 2: the search kept, a load where the
// two disagree recorded in the miss log's buffer (vk_draw.cpp gp_table_check_log; not the fallback's task and mesh stages). On by
// default where the table holds the pools (vk_coopmat.cpp); RX_VK_GP_TABLE=0, 1 or 2
inline int graphics_table_loads = 0;
// (claysong) The mesh fallback's mesh workgroups keep their attribute region (the stage buffer's vertex and primitive lines, up to
// 32 KB) in a slot of a pool in the records buffer instead of in workgroup memory (emit_spirv.h MESH_FALLBACK_POOL_*). Intel
// gives workgroup memory in powers of two, so Overworld Castle's colour mesh stages, 9 to 18 KB of it, took 16 or 32 KB each: few
// workgroups fit on a subslice at once, and nothing hid the stages' spill traffic. On an Iris Xe 739acd67 took 5.3-6.9 ms a
// dispatch with its region in workgroup memory, 7.4 ms given 8 KB more of it, and 2.6-2.8 ms with the region in a slot.
// On for Intel's Mesa driver (vk_coopmat.cpp); RX_VK_MESH_GLOBAL_ATTRS=0 or 1
inline bool mesh_fallback_global_attributes = false;
// (claysong) The mesh fallback's task and mesh stages keep their warp in workgroup memory, not in the host's subgroup: a lane is the
// invocation's place in its 32-thread workgroup, and ballots, votes and shuffles go through words of workgroup memory that every
// lane of the block's region writes and waits for (emit_spirv_warp.cpp, the shared warp). Such a stage has no subgroup
// instruction left, so it gives the same result at any lane count, and the renderer runs it at 8 lanes (vk_draw.cpp): on an
// Iris Xe the colour mesh stages, held to 32 lanes for their subgroup instructions, spent most of their time spilling
// (d8e59341: 843k cycles a workgroup at 32 lanes by Mesa's count, 4 x 70k at 8). Only stages it can be done for: 32-thread
// workgroups, no warp operation in a loop, no read of the stage buffer's outputs (EmitContext::PlanSharedWarp). On for Intel's
// Mesa driver (vk_coopmat.cpp); RX_VK_MESH_SHARED_WARP=0 or 1
inline bool mesh_fallback_shared_warp = false;
// (RX_VK_MESH_SHARED_WARP_CHECK=1, for a developer: each shared ballot, vote and shuffle beside the subgroup's own, those
// compared and those that differ counted past the fallback's records (emit_spirv.h WARP_COUNTER_*) and logged; the stage
// keeps its subgroup instructions, so it stays at 32 lanes)
inline bool mesh_fallback_shared_warp_check = false;

} // namespace Shader::Backend::SPIRV
