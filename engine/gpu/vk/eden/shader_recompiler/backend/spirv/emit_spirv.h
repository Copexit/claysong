// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <atomic>
#include <cstdlib>
#include <vector>

#include "common/common_types.h"
#include "shader_recompiler/backend/bindings.h"
#include "shader_recompiler/backend/spirv/mma_layout.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/profile.h"
#include "shader_recompiler/runtime_info.h"

namespace Shader::Backend::SPIRV {

constexpr u32 NUM_TEXTURE_SCALING_WORDS = 4;
constexpr u32 NUM_IMAGE_SCALING_WORDS = 2;
constexpr u32 NUM_TEXTURE_AND_IMAGE_SCALING_WORDS =
    NUM_TEXTURE_SCALING_WORDS + NUM_IMAGE_SCALING_WORDS;

struct RescalingLayout {
    alignas(16) std::array<u32, NUM_TEXTURE_SCALING_WORDS> rescaling_textures;
    alignas(16) std::array<u32, NUM_IMAGE_SCALING_WORDS> rescaling_images;
    u32 down_factor;
};
struct RenderAreaLayout {
    std::array<f32, 4> render_area;
};
constexpr u32 RESCALING_LAYOUT_WORDS_OFFSET = offsetof(RescalingLayout, rescaling_textures);
constexpr u32 RESCALING_LAYOUT_DOWN_FACTOR_OFFSET = offsetof(RescalingLayout, down_factor);
constexpr u32 RENDERAREA_LAYOUT_OFFSET = offsetof(RenderAreaLayout, render_area);
// (claysong) guest memory's page table, a u64 device address pushed to every compute program that reads global memory, after the blocks
// above. It was a constant in the SPIR-V, and the address changes from run to run: the drivers' pipeline caches never hit
constexpr u32 GUEST_PAGES_PUSH_OFFSET = sizeof(RescalingLayout) + sizeof(RenderAreaLayout);
// (claysong) a task program's first workgroup: NVN draws tasks [first, first + count), Vulkan from 0. The address of the draw's first
// (a u32, 16 bytes per draw of an indirect draw, read at + DrawIndex * 16) is pushed here
constexpr u32 MESH_FIRST_PUSH_OFFSET = GUEST_PAGES_PUSH_OFFSET + 8;
// (claysong) the mesh shader fallback's buffers, after it: the task payloads and the vertex records (u64 device addresses).
// Paths without the fallback never push them.
constexpr u32 MESH_FALLBACK_PUSH_OFFSET = MESH_FIRST_PUSH_OFFSET + 8;
constexpr u32 MESH_FALLBACK_PAYLOAD_PUSH_OFFSET = MESH_FALLBACK_PUSH_OFFSET;
constexpr u32 MESH_FALLBACK_RECORDS_PUSH_OFFSET = MESH_FALLBACK_PUSH_OFFSET + 8;
constexpr u32 MESH_FALLBACK_INDIRECT_INPUT_PUSH_OFFSET = MESH_FALLBACK_PUSH_OFFSET + 16;
constexpr u32 MESH_FALLBACK_PUSH_END = MESH_FALLBACK_PUSH_OFFSET + 24;
// (Wave 64) Hardware sparse BDA arenas: 7x 4 GiB sub-arena deltas (arena_bda[k] - subwindow_base[k], 0 if uncreated)
// plus 1x 4 KiB read-only zero sink buffer BDA for out-of-window accesses. Placed after 88B so non-sparse paths stay <= 88B.
constexpr u32 SPARSE_ARENA_COUNT = 7;
constexpr u32 SPARSE_ARENA_DELTAS_PUSH_OFFSET = MESH_FALLBACK_PUSH_END;
constexpr u32 SPARSE_ZERO_PAGE_PUSH_OFFSET = SPARSE_ARENA_DELTAS_PUSH_OFFSET + SPARSE_ARENA_COUNT * 8;
constexpr u32 SPARSE_BDA_PUSH_END = SPARSE_ZERO_PAGE_PUSH_OFFSET + 8;
static_assert(SPARSE_ARENA_DELTAS_PUSH_OFFSET == 88 && SPARSE_ZERO_PAGE_PUSH_OFFSET == 144 &&
              SPARSE_BDA_PUSH_END == 152);
// (Wave 83 PAN-W83-5) Shared 16.01 MB global attribute scratch pool BDA for fallback_uses_global_pool draws (0 -> records + MESH_FALLBACK_POOL_OFFSET)
constexpr u32 MESH_FALLBACK_ATTR_POOL_PUSH_OFFSET = SPARSE_BDA_PUSH_END;
constexpr u32 MESH_FALLBACK_ATTR_POOL_PUSH_END = MESH_FALLBACK_ATTR_POOL_PUSH_OFFSET + 8;
static_assert(MESH_FALLBACK_ATTR_POOL_PUSH_OFFSET == 152 && MESH_FALLBACK_ATTR_POOL_PUSH_END == 160);
// (Wave 86 B6) 4 KiB write-only device-local sink buffer BDA for branchless unmapped Sparse-BDA stores.
constexpr u32 SPARSE_SINK_PAGE_PUSH_OFFSET = MESH_FALLBACK_ATTR_POOL_PUSH_END;
constexpr u32 SPARSE_SINK_PAGE_PUSH_END = SPARSE_SINK_PAGE_PUSH_OFFSET + 8;
static_assert(SPARSE_SINK_PAGE_PUSH_OFFSET == 160 && SPARSE_SINK_PAGE_PUSH_END == 168);
// (claysong) the fallback's mesh workgroups a draw can run: each a slot, a word of the payload buffer saying whether its task
// started it; then each task workgroup's payload. It was 1024, a record block each, and ClayFlute's floor grass (433 tasks of
// 32 slots) lost 13 of 14 meshlets. At 16384, Overworld Field's far trees (3cb76827/4f0c0b40: 721 tasks of 32) lost the tasks
// past 512, a different set each frame as the culling's list order changes: they flickered. 65535: Vulkan's least
// maxComputeWorkGroupCount, which the mesh dispatch can reach; the payload buffer is ~6.5 MB a recording thread at 800 words.
constexpr u32 MESH_FALLBACK_CAPACITY = 65535;
// (claysong) the records buffer: a VkDrawIndirectCommand the vertex stage's draw reads (its vertex count the records written),
// the allocator's word, then the records. A mesh workgroup takes records for its primitives' corners only, so a draw covers
// what was drawn, not every slot's maximum
constexpr u32 MESH_FALLBACK_DRAW_WORD = 0;        // (vertexCount; instanceCount at word 1, set to 1 by the host)
// (a VkDispatchIndirectCommand for the mesh workgroups a task program started (y and z 1, set by the host): each started task
// thread takes an index of it and writes its slot there in the payload buffer's map, so the mesh dispatch runs only those. With
// a count from the GPU (DrawMeshTasksIndirect, the floor grass) the host knew none, and dispatched no mesh workgroup)
constexpr u32 MESH_FALLBACK_DISPATCH_WORD = 5;
// (word 4 is VkDrawIndexedIndirectCommand::firstInstance, kept 0; allocators sit at words 8 and 9; 12 words = 48 bytes, 16-byte aligned)
constexpr u32 MESH_FALLBACK_ALLOC_WORD = 8;        // (records taken, or indices taken in Indexed layout)
constexpr u32 MESH_FALLBACK_VERTEX_ALLOC_WORD = 9; // (unique vertices taken in Indexed layout)
constexpr u32 MESH_FALLBACK_RAW_DISPATCH_WORD = 10; // (Wave 67-B PACK2: raw total guest meshlets for bounds guard)
// (RX_VK_W112_MESH_CLIP_CULL programs: the host's live RX_VK_MESH_CLIP_CULL value, 0 off, 1 the exact clip cull,
// 2 every triangle (an engagement check, not a picture). vk_draw.cpp fallback_hdr_clip_cull writes it with the header)
constexpr u32 MESH_FALLBACK_CLIP_CULL_WORD = 11;
constexpr u32 MESH_FALLBACK_HEADER_WORDS = 12;
constexpr u32 MESH_FALLBACK_TIERED_HEADER_WORDS = 16;
constexpr u32 MESH_FALLBACK_INDEX_CAP_WORD = 12;
constexpr u32 MESH_FALLBACK_VFIT_WORD = 13;
constexpr u32 MESH_FALLBACK_VTX_OFF_WORD = 14;
constexpr u32 MESH_FALLBACK_OVERFLOW_WORD = 15;
#ifdef __ANDROID__
constexpr u32 MESH_FALLBACK_COMPACT_SLOTS = 16u;
#else
constexpr u32 MESH_FALLBACK_COMPACT_SLOTS = 48u;
#endif
constexpr u32 MESH_FALLBACK_COMPACT_SLOT_BYTES = 2u << 20;
constexpr u32 MESH_FALLBACK_COMPACT_SLOT_WORDS = MESH_FALLBACK_COMPACT_SLOT_BYTES / 4u; // 524,288 words = 2 MB
constexpr u32 MESH_FALLBACK_COMPACT_INDEX_WORDS = 131056u; // 512 KB - 64 B -> vtx_off = 16 + 131056 = 131072 (64B aligned)
constexpr u32 MESH_FALLBACK_BIG_SLOTS = 3u;
// (128 MB. Every program takes records from it, so a program with longer records fits fewer: MeshFallbackFit. At 16M words
// the floor grass at the Grass distance's 4x (#1877) lost its blades: their program's records are 22 words and fit 762600,
// its partner's 7 words, and each drew ~1.02M records a frame, so the blades past the fit were left out and drawn white.
// 32M words fit 1.52M of 22 words)
#ifdef __ANDROID__
// Indexed fallback uses ~3x less vertex RAM: 32 MB/slot (8 MB = 2.09M indices + 24 MB = 6.29M vertex words)
// lets 4 concurrent burst slots fit in 128 MB (same RAM as 1 old desktop slot), recovering ~27-35 pass merges/frame.
constexpr u32 MESH_FALLBACK_RECORD_WORDS = 8u << 20;
constexpr u32 MESH_FALLBACK_INDEX_WORDS = 2u << 20;
#else
constexpr u32 MESH_FALLBACK_RECORD_WORDS = 32u << 20;
constexpr u32 MESH_FALLBACK_INDEX_WORDS = 4u << 20; // (16 MB = 4,194,304 uint32 indices; multiple of 4 words for 16-byte alignment)
#endif
constexpr u32 MESH_FALLBACK_INDEXED_VERTEX_OFFSET = MESH_FALLBACK_HEADER_WORDS + MESH_FALLBACK_INDEX_WORDS;
constexpr u32 MESH_FALLBACK_INDEXED_VERTEX_WORDS = MESH_FALLBACK_RECORD_WORDS - MESH_FALLBACK_INDEX_WORDS;
static_assert((MESH_FALLBACK_INDEXED_VERTEX_OFFSET % 4) == 0);
// (emit_spirv_mesh.cpp BufferWordAt makes a word's byte offset in 32 bits)
static_assert((u64{MESH_FALLBACK_HEADER_WORDS} + MESH_FALLBACK_RECORD_WORDS) * 4 < (u64{1} << 32));
// (claysong, mma_layout.h mesh_fallback_global_attributes) the mesh workgroups' attribute regions out of workgroup memory: a pool
// after the records, in the same buffer. Its header is a ticket counter and a word a slot, the ticket generation that may take
// that slot next (both zeroed before each draw, with the records' header); then the slots, each one workgroup's region
constexpr u64 MESH_FALLBACK_POOL_OFFSET = u64{MESH_FALLBACK_RECORD_WORDS} * 4 + 4096;   // (past the header and the records)
#ifdef __ANDROID__
// 512 concurrent workgroup attribute slots: 16 MB/slot instead of 32 MB/slot (-16 MB/slot) with 2x concurrency vs 256 (zero spinlock timeouts).
constexpr u32 MESH_FALLBACK_POOL_SLOTS = 512;             // (a power of two: a ticket's slot is its low bits)
constexpr u32 MESH_FALLBACK_POOL_SLOT_SHIFT = 9;
#else
constexpr u32 MESH_FALLBACK_POOL_SLOTS = 1024;            // (a power of two: a ticket's slot is its low bits)
constexpr u32 MESH_FALLBACK_POOL_SLOT_SHIFT = 10;
#endif
constexpr u32 MESH_FALLBACK_POOL_HEADER_BYTES = 8192;     // (the counter and a word a slot: 4100 bytes)
constexpr u32 MESH_FALLBACK_POOL_SLOT_BYTES = 32768;      // (the largest region a slot holds; a larger one stays in workgroup memory)
constexpr u64 MESH_FALLBACK_POOL_BYTES = MESH_FALLBACK_POOL_HEADER_BYTES + u64{MESH_FALLBACK_POOL_SLOTS} * MESH_FALLBACK_POOL_SLOT_BYTES;
constexpr u32 MESH_FALLBACK_POOL_WAIT = 1u << 20;         // (a wait for a slot's last holder gives up after this many reads)
static_assert((MESH_FALLBACK_POOL_SLOTS >> MESH_FALLBACK_POOL_SLOT_SHIFT) == 1 && MESH_FALLBACK_POOL_HEADER_BYTES >= 4 + MESH_FALLBACK_POOL_SLOTS * 4);
static_assert(MESH_FALLBACK_POOL_OFFSET >= (u64{MESH_FALLBACK_HEADER_WORDS} + MESH_FALLBACK_RECORD_WORDS) * 4);
// (claysong, mma_layout.h mesh_fallback_shared_warp) the shared warp's words in workgroup memory: an if with a warp operation
// inside has the lanes that entered it and those that reached it; a ballot or a vote its lanes and those that arrived; a shuffle
// a value a lane and those that arrived, or one value where the source lane is a constant
constexpr u32 WARP_REGION_WORDS = 2;
constexpr u32 WARP_BALLOT_WORDS = 2;
constexpr u32 WARP_SHUFFLE_WORDS = 33;
constexpr u32 WARP_BROADCAST_WORDS = 2;
constexpr u32 WARP_WAIT = 1u << 16;   // (a wait for other lanes gives up after this many reads: a wrong word, not a hung GPU)
// (its counters, four words right past the records buffer's regular end, which vk_draw.cpp fallback_buffers_of adds and
// clears when the shared warp or the attribute pool is on: the waits that gave up, with RX_VK_MESH_SHARED_WARP_CHECK the
// answers compared with the subgroup's and those that differed, and the attribute pool's waits for a slot that gave up
// (mma_layout.h mesh_fallback_global_attributes). They only grow and wrap; fallback_warp_counters logs them)
constexpr u32 WARP_COUNTER_BYTES = 16;
constexpr u32 WARP_COUNTER_WAITS = 0;
constexpr u32 WARP_COUNTER_COMPARED = 4;
constexpr u32 WARP_COUNTER_DIFFERENT = 8;
constexpr u32 WARP_COUNTER_POOL_WAITS = 12;
// (the largest records buffer vk_draw.cpp fallback_buffers_of makes, a recording thread's: past it, every program is left
// without the fallback. The largest layout, the records with the attribute pool and the counters, ~160 MB, fits)
constexpr u64 MESH_FALLBACK_RECORDS_LIMIT = 192ull << 20;
static_assert(MESH_FALLBACK_POOL_OFFSET + MESH_FALLBACK_POOL_BYTES + WARP_COUNTER_BYTES <= MESH_FALLBACK_RECORDS_LIMIT);
/// W83-FB-1: Sound compact slot unlock -- gate +48 MB warp wait counters in SPIR-V so shared-warp draws safely use 2 MB compact slots.
[[nodiscard]] inline bool W83CompactUnlockEnabled() {
    static const bool on = [] {
        const char* const e = std::getenv("RX_VK_W83_COMPACT_UNLOCK");
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }();
    return on;
}
/// W84-PBR-1: Omit NonWritable on unpromoted RO-SSBOs in zero-write FS/VS to unlock EarlyPreamble=1 + safe pre-764 graphics cbuf_uvec4_only.
[[nodiscard]] inline bool W84EarlyPreambleShieldEnabled() noexcept {
    static const bool on = [] {
        const char* const e = std::getenv("RX_VK_W84M_EARLY_PREAMBLE_SHIELD");
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }();
    return on;
}
/// W84-PBR-2: Demote-safe Wave64 half-warp first-active-lane shuffle CSE in Fragment shaders.
[[nodiscard]] inline bool W84BallotFirstCseEnabled() noexcept {
    static const bool on = [] {
        const char* const e = std::getenv("RX_VK_W84M_BALLOT_FIRST_CSE");
#ifdef __ANDROID__
        return !e || !*e || e[0] != '0';
#else
        return e && *e && e[0] != '0';
#endif
    }();
    return on;
}
/// Whether the records buffer carries those counters past its regular end: the shared warp's and the pool's waits count there
[[nodiscard]] inline bool MeshFallbackCounters() {
    if (W83CompactUnlockEnabled()) return mesh_fallback_shared_warp_check;
    return mesh_fallback_shared_warp || mesh_fallback_global_attributes;
}
/// The fallback's records buffer without those counters: the header and the records, and the attribute regions' pool where
/// mma_layout.h mesh_fallback_global_attributes is on
[[nodiscard]] inline u64 MeshFallbackRecordsBytes() {
    return mesh_fallback_global_attributes ? MESH_FALLBACK_POOL_OFFSET + MESH_FALLBACK_POOL_BYTES
                                           : (u64{MESH_FALLBACK_HEADER_WORDS} + MESH_FALLBACK_RECORD_WORDS) * 4;
}

// (claysong) how the records lie in their area (RuntimeInfo::mesh_fallback_layout, RX_VK_MESH_FB_LAYOUT):
// - Aos: record after record, a record's words together (word H + record * W + line). Neighbouring threads write words a
//   record apart, so each store of a mesh workgroup touches as many cache lines as it has threads.
// - Soa: line after line, the area cut into W lines of `fit` words (word H + line * fit + record), and the threads take the
//   records in turn, so neighbouring threads write neighbouring words. The same records, the same count, the same draw.
// - Packed4 (#1477 BC-1a): only for programs whose records are only their vertex lines (no per-primitive lines): a record
//   of V words, the validity word gone (every record the draw reaches was written, as the allocator's count already says).
//   The area is cut V columns deep like Soa's, but a record's four lines of a group of four sit together, so a mesh
//   workgroup stores and the vertex stage loads four lines at a time, 16 bytes wide. Group g (of V / 4), record r,
//   component c: word H + g * 4 * fit + r * 4 + c. The tail of V % 4 lines keeps Soa's line columns: line 4 * (V / 4) + t
//   of record r at word H + (4 * (V / 4) + t) * fit + r. With fit = the area / V, the words of the records are the same
//   count as ever, V a record: no padding, a slightly bigger fit than Soa's (no validity word to hold room for). The
//   allocator, the draw's count and the header are unchanged. A program with per-primitive lines is laid out Soa instead
//   (asked Packed4, emitted Soa).
enum class MeshFallbackLayout : u32 { Aos = 0, Soa = 1, Packed4 = 2, Indexed = 3 };
/// A line's words: the records of `record_words` words the area holds
[[nodiscard]] constexpr u32 MeshFallbackFit(u32 record_words) {
    return MESH_FALLBACK_RECORD_WORDS / (record_words ? record_words : 1);
}
/// The records a Packed4 area holds: V words a record, no validity word (which is why it is a few more than Soa's)
[[nodiscard]] constexpr u32 MeshFallbackFitPacked4(u32 vertex_lines) {
    return vertex_lines ? MESH_FALLBACK_RECORD_WORDS / vertex_lines : MESH_FALLBACK_RECORD_WORDS;
}
/// Interleaved AoS-of-Vec4 stride in bytes for indexed compute-mesh vertex records (NM-1).
[[nodiscard]] constexpr u32 MeshFallbackAosStrideWords(u32 record_lines) {
    return (record_lines + 3u) & ~3u;
}
[[nodiscard]] constexpr u32 MeshFallbackAosStrideBytes(u32 record_lines) {
    return MeshFallbackAosStrideWords(record_lines) * 4u;
}
[[nodiscard]] inline bool MeshFallbackAosVtxActive(bool indexed, u32 record_lines) {
    return indexed && Shader::W82MeshAosVtxEnabled() && record_lines > 0 &&
           MeshFallbackAosStrideBytes(record_lines) <= 512u;
}
/// Unique vertices an Indexed area holds (28M words after the 4M-word index region)
[[nodiscard]] inline u32 MeshFallbackFitIndexed(u32 vertex_lines) {
    const u32 eff = MeshFallbackAosVtxActive(true, vertex_lines)
                        ? MeshFallbackAosStrideWords(vertex_lines)
                        : vertex_lines;
    return eff ? MESH_FALLBACK_INDEXED_VERTEX_WORDS / eff : MESH_FALLBACK_INDEXED_VERTEX_WORDS;
}
/// Runtime-sized slot vertex capacity / SOA column stride rounded down to a multiple of 4 words (16B aligned columns).
[[nodiscard]] inline u32 MeshFallbackFitForWords(u32 total_slot_words, u32 vtx_off_words, u32 lines,
                                                 bool indexed = false) {
    if (total_slot_words <= vtx_off_words) {
        return 0u;
    }
    const u32 eff = (indexed && MeshFallbackAosVtxActive(true, lines))
                        ? MeshFallbackAosStrideWords(lines)
                        : lines;
    const u32 avail = total_slot_words - vtx_off_words;
    const u32 raw = eff ? (avail / eff) : avail;
    return raw & ~3u;
}
/// Wave 82 NM-2 inline mesh_direct_store_idx hit counter.
inline std::atomic<int64_t> st_w82_mesh_inline_idx_sites{0};
[[nodiscard]] inline bool MeshFallbackVfdOn() {
    static const bool on = [] {
        const char* const e = std::getenv("RX_VK_MESH_VFD");
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }();
    return on;
}
[[nodiscard]] inline bool W62MeshOptEnabled() {
    static const bool on = [] {
        const char* const e = std::getenv("RX_VK_W62_MESH_OPT");
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }();
    return on;
}
[[nodiscard]] inline bool MeshDirectOutEnabled() {
    static const bool on = [] {
        const char* const e = std::getenv("RX_VK_MESH_DIRECT_OUT");
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }();
    return on;
}
[[nodiscard]] inline bool MeshPack2Enabled() {
    static const bool on = [] {
        const char* const e = std::getenv("RX_VK_MESH_PACK2");
        return e && e[0] != '0';
    }();
    return on;
}
[[nodiscard]] inline u32 FsFuseMode() {
    static const u32 mode = []() -> u32 {
        const char* const e = std::getenv("RX_VK_FS_FUSE");
        if (!e || !*e) {
#ifdef __ANDROID__
            u32 m = 511u;
#else
            u32 m = 0u;
#endif
            if (W78PbrPhiLicmEnabled()) {
                m |= 1024u | 2048u;
            }
            if (W78SgWaterfallMode() > 0) {
                m |= 4096u;
            }
            if (W79PredFuseEnabled()) {
                m |= 8192u;
            }
            if (W79MainAluEnabled()) {
                m |= 16384u;
            }
            return m;
        }
        u32 m = static_cast<u32>(std::strtoul(e, nullptr, 0));
        if (Shader::W83EarlyPreambleUnlockEnabled() && m == 7679u) {
            if (W79PredFuseEnabled()) {
                m |= 8192u;
            }
            if (W79MainAluEnabled()) {
                m |= 16384u;
            }
        }
        return m;
    }();
    return mode;
}
[[nodiscard]] inline u32 CsFuseMode() {
    static const u32 mode = []() -> u32 {
        u32 base = 0u;
        if (W76ComputeMeshOptEnabled()) {
            const char* const e = std::getenv("RX_VK_W76_CS_FUSE");
            if (e && *e) {
                base = static_cast<u32>(std::strtoul(e, nullptr, 0));
            } else {
#ifdef __ANDROID__
                base = 641u; // 1U | 128U | 512U
#else
                base = 0u;
#endif
            }
        }
        if (W79PredFuseEnabled()) {
            base |= 8192u;
        }
        return base;
    }();
    return mode;
}
[[nodiscard]] bool CanUseMeshPack2(const Profile& profile, const RuntimeInfo& runtime_info,
                                   const IR::Program& program);
[[nodiscard]] bool CanUseCsPack2Direct(const Profile& profile, const IR::Program& program);
[[nodiscard]] std::vector<u32> EmitMeshPack2FixupSPIRV();
[[nodiscard]] std::vector<u32> EmitCsPack2FixupSPIRV();
[[nodiscard]] std::vector<u32> EmitMeshPack2BatchFixupSPIRV();
[[nodiscard]] std::vector<u32> EmitCsPack2BatchFixupSPIRV();
[[nodiscard]] inline bool MeshFallbackUsesVfd(bool indexed, u32 record_lines) {
    if (!indexed || !MeshFallbackVfdOn() || record_lines == 0) {
        return false;
    }
    const u32 groups = record_lines / 4;
    const u32 tail = record_lines % 4;
    return (groups + tail) <= 16;
}

[[nodiscard]] std::vector<u32> EmitSPIRV(const Profile& profile, const RuntimeInfo& runtime_info, IR::Program& program, Bindings& bindings);
[[nodiscard]] inline std::vector<u32> EmitSPIRV(const Profile& profile, IR::Program& program) {
    Bindings binding;
    return EmitSPIRV(profile, {}, program, binding);
}
// (claysong, AMD RDNA 3/4) whether HMMA_nx2 in the program runs on the WMMA 16x16x16 tiles (mma_layout.h mma_wmma16):
// every subgroup full and the tiles fit the shared memory of the device. Otherwise EmitSPIRV gives it the software multiply
[[nodiscard]] bool Wmma16Fits(const Profile& profile, const IR::Program& program);

} // namespace Shader::Backend::SPIRV
