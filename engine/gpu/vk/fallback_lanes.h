// The lane count a mesh fallback compute stage runs at (vk_draw.cpp fallback_compute_pipelines). tests/test_fallback_lanes.py
//
// (claysong) NVN's programs are written for warps of 32 lanes, so a stage with a subgroup instruction is held to 32 lanes. On
// Intel's GPUs that is the widest a thread runs, with the fewest registers a lane: Overworld Castle's colour mesh stages have about
// 280 values live at once against the 32 a lane has at 32 lanes, and spent most of their time moving them to and from scratch
// memory. By Mesa's count (Iris Xe, Mesa 26.2.4) a workgroup of d8e59341cf4f629c takes 843,112 cycles at 32 lanes, 2 x 285,094
// at 16 and 4 x 70,492 at 8; 739acd678ae08655 591,068, 2 x 232,487 and 4 x 75,760.
//
// The translator can keep such a stage's warp in workgroup memory (mma_layout.h mesh_fallback_shared_warp): its SPIR-V then has
// no subgroup instruction and reads no subgroup input, and gives the same result on any number of lanes. spirv_lane_free tells
// that from the SPIR-V itself, where it is written to or read from the program cache; a stage that is not, or whose code was
// never read, stays at 32.
#pragma once
#include <cstddef>
#include <cstdint>
#include <vector>

namespace fallback_lanes {

// (the lanes a lane-free stage runs at on Mesa's Intel driver: where the spilling is nearly gone)
constexpr uint32_t kIntelLanes = 8;

// Whether a SPIR-V module's result cannot depend on the subgroup it runs in: no OpGroupNonUniform* instruction, no cooperative
// matrix, no load of a subgroup built-in input (through an access chain or not), no barrier of Subgroup scope. false for a
// module that is not SPIR-V or is cut short.
inline bool spirv_lane_free(const uint32_t* words, size_t count) {
    if (count < 5 || words[0] != 0x07230203u) return false;
    std::vector<uint32_t> inputs;      // (ids of subgroup built-in variables, and of access chains into them)
    std::vector<uint32_t> subgroups;   // (ids of 32-bit constants of value 3, Scope Subgroup)
    const auto has = [](const std::vector<uint32_t>& ids, uint32_t id) {
        for (const uint32_t i : ids)
            if (i == id) return true;
        return false;
    };
    for (size_t at = 5; at < count;) {
        const uint32_t op = words[at] & 0xFFFFu, length = words[at] >> 16;
        if (length == 0 || length > count - at) return false;
        const uint32_t* a = words + at + 1;
        if (op >= 333u && op <= 366u) return false;     // (OpGroupNonUniformElect .. OpGroupNonUniformQuadSwap)
        if (op >= 4456u && op <= 4460u) return false;   // (OpTypeCooperativeMatrixKHR .. OpCooperativeMatrixLengthKHR)
        if (op == 71u && length >= 4 && a[1] == 11u) {  // (OpDecorate id BuiltIn which)
            const uint32_t which = a[2];
            if ((which >= 36u && which <= 41u) || (which >= 4416u && which <= 4420u)) inputs.push_back(a[0]);
        } else if (op == 43u && length == 4 && a[2] == 3u) {   // (OpConstant type id 3)
            subgroups.push_back(a[1]);
        } else if ((op == 65u || op == 66u) && length >= 4 && has(inputs, a[2])) {   // (Op[InBounds]AccessChain type id base)
            inputs.push_back(a[1]);
        } else if (op == 61u && length >= 4 && has(inputs, a[2])) {   // (OpLoad type id pointer)
            return false;
        } else if (op == 224u && length >= 4 && has(subgroups, a[0])) {   // (OpControlBarrier execution memory semantics)
            return false;
        }
        at += length;
    }
    return true;
}

// RX_VK_MESH_LANES's value: 8, 16 or 32 (32: every stage as before). 0 for anything else, which the caller ignores.
inline uint32_t parse_lanes(const char* text) {
    if (!text) return 0;
    uint32_t v = 0;
    for (const char* c = text; *c; c++) {   // (digits only: no sign, no space, nothing after)
        if (*c < '0' || *c > '9' || v > 32) return 0;
        v = v * 10 + (uint32_t)(*c - '0');
    }
    return (v == 8 || v == 16 || v == 32) ? v : 0;
}

// The lanes lane-free fallback stages are asked to run at on this device: RX_VK_MESH_LANES where it is a size the device can
// be held to, else 8 on Mesa's Intel driver where it can, else 32 (as every other stage).
inline uint32_t wanted(bool mesa_intel, uint32_t env_lanes, uint32_t device_min, uint32_t device_max) {
    const auto fits = [&](uint32_t lanes) { return lanes >= device_min && lanes <= device_max; };
    if (env_lanes) return fits(env_lanes) ? env_lanes : 32;
    return mesa_intel && fits(kIntelLanes) ? kIntelLanes : 32;
}

// The lanes one fallback compute stage runs at
inline uint32_t lanes_of(bool lane_free, uint32_t wanted_lanes) { return lane_free ? wanted_lanes : 32; }

// Returns true conservatively if a compute SPIR-V module may read c0[0..11] (s.grid[0..2]) or uses any
// un-analyzable reference to a DescriptorSet 0 Binding 0 Uniform variable; false only when proven every access
// to Binding 0 Uniform variables is a constant-offset Op[InBounds]AccessChain at byte offset >= 12.
inline bool spirv_reads_c0_grid(const uint32_t* words, size_t count) {
    if (!words || count < 5 || words[0] != 0x07230203u) return true;
    struct Pair { uint32_t k, v; };
    struct VarInfo { uint32_t id, stride; };
    const auto find_val = [](const std::vector<Pair>& tbl, uint32_t k, uint32_t& out) -> bool {
        for (const Pair& p : tbl) {
            if (p.k == k) { out = p.v; return true; }
        }
        return false;
    };
    const auto has_id = [](const std::vector<uint32_t>& ids, uint32_t id) -> bool {
        for (const uint32_t x : ids)
            if (x == id) return true;
        return false;
    };

    std::vector<uint32_t> b0_dec;
    std::vector<uint32_t> nonzero_set;
    std::vector<Pair> array_strides;
    std::vector<uint32_t> int32_types;
    std::vector<Pair> int_consts;
    std::vector<Pair> arr_elem;
    std::vector<Pair> struct_m0;
    std::vector<Pair> ptr_pointee;
    std::vector<VarInfo> b0_vars;
    std::vector<uint32_t> b0_derived;
    bool in_fn = false;

    for (size_t at = 5; at < count;) {
        const uint32_t op = words[at] & 0xFFFFu, len = words[at] >> 16;
        if (len == 0 || len > count - at) return true;
        const uint32_t* a = words + at + 1;
        if (op == 54u) in_fn = true;   // OpFunction

        if (!in_fn) {
            if (op == 71u && len >= 3) {   // OpDecorate id decoration [literals...]
                if (a[1] == 33u && len >= 4 && a[2] == 0u) b0_dec.push_back(a[0]);         // Binding 0
                else if (a[1] == 34u && len >= 4 && a[2] != 0u) nonzero_set.push_back(a[0]); // DescriptorSet != 0
                else if (a[1] == 6u && len >= 4) array_strides.push_back({a[0], a[2]});    // ArrayStride
            } else if (op == 21u && len >= 4 && a[1] == 32u) {   // OpTypeInt id width=32 signedness
                int32_types.push_back(a[0]);
            } else if ((op == 28u || op == 29u) && len >= 3) {   // OpTypeArray / OpTypeRuntimeArray
                arr_elem.push_back({a[0], a[1]});
            } else if (op == 30u && len >= 3) {   // OpTypeStruct id member0 ...
                struct_m0.push_back({a[0], a[1]});
            } else if (op == 32u && len >= 4 && a[1] == 2u) {   // OpTypePointer StorageClassUniform
                ptr_pointee.push_back({a[0], a[2]});
            } else if (op == 43u && len == 4 && has_id(int32_types, a[0])) {   // OpConstant 32-bit int
                int_consts.push_back({a[1], a[2]});
            } else if (op == 46u && len >= 3 && has_id(int32_types, a[0])) {   // OpConstantNull 32-bit int
                int_consts.push_back({a[1], 0u});
            } else if (op == 59u && len >= 4 && a[2] == 2u) {   // OpVariable ptr_ty id StorageClassUniform
                if (has_id(b0_dec, a[1]) && !has_id(nonzero_set, a[1])) {
                    uint32_t s_ty = 0, a_ty = 0, stride = 0;
                    if (!find_val(ptr_pointee, a[0], s_ty)) return true;
                    if (!find_val(struct_m0, s_ty, a_ty)) a_ty = s_ty;
                    if (!find_val(array_strides, a_ty, stride) || stride == 0) return true;
                    b0_vars.push_back({a[1], stride});
                }
            }
        } else {
            if (b0_vars.empty()) return false;
            if ((op == 65u || op == 66u) && len >= 4) {   // OpAccessChain / OpInBoundsAccessChain
                uint32_t var_stride = 0;
                for (const VarInfo& v : b0_vars) {
                    if (v.id == a[2]) { var_stride = v.stride; break; }
                }
                if (var_stride != 0) {
                    if (len < 6) return true;   // Must index struct field 0 AND array element (or deeper)
                    uint32_t m0 = 0, arr_idx = 0;
                    if (!find_val(int_consts, a[3], m0) || m0 != 0u) return true;
                    if (!find_val(int_consts, a[4], arr_idx)) return true;
                    uint64_t byte_off = (uint64_t)arr_idx * (uint64_t)var_stride;
                    if (len >= 7 && byte_off < 12u) {
                        uint32_t comp_idx = 0;
                        if (!find_val(int_consts, a[5], comp_idx)) return true;
                        byte_off += (uint64_t)comp_idx * 4u;
                    }
                    if (byte_off < 12u) return true;
                    b0_derived.push_back(a[1]);
                } else if (has_id(b0_derived, a[2])) {
                    for (uint32_t i = 3; i < len - 1; i++) {
                        uint32_t cidx = 0;
                        if (!find_val(int_consts, a[i], cidx) || cidx >= 0x10000000u) return true;
                    }
                    b0_derived.push_back(a[1]);
                }
            } else if (op == 61u && len >= 4) {   // OpLoad: valid only if loading from safe b0_derived pointer
                for (const VarInfo& v : b0_vars)
                    if (v.id == a[2]) return true;
            } else {
                // Any unexpected operand reference to a b0_var or a derived pointer (e.g. OpFunctionCall, OpCopyObject,
                // OpPtrAccessChain, OpCopyMemory, OpStore): non-result memory ops carry operands in a[0], a[1].
                const uint32_t start = (op == 62u || op == 63u || op == 64u) ? 0u : 2u;
                for (uint32_t k = start; k < len - 1; k++) {
                    const uint32_t oid = a[k];
                    for (const VarInfo& v : b0_vars)
                        if (v.id == oid) return true;
                    if (has_id(b0_derived, oid)) return true;
                }
            }
        }
        at += len;
    }
    return false;
}

}   // namespace fallback_lanes
