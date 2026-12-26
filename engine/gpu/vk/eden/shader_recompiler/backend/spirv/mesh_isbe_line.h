// SPDX-FileCopyrightText: Copyright 2026 Claysong Contributors
// SPDX-License-Identifier: GPL-3.0-or-later

#pragma once

#include <algorithm>
#include <array>
#include <optional>
#include <tuple>

#include <boost/container/small_vector.hpp>

#include "common/common_types.h"
#include "common/div_ceil.h"
#include "shader_recompiler/frontend/ir/value.h"
#include "shader_recompiler/shader_info.h"

namespace Shader::Backend::SPIRV {

struct ResolvedMeshVertex {
    u32 line{};
    u32 const_group{};
    u32 const_slot{};
    bool has_dyn_slot{};
    bool dyn_slot_needs_shr2{};
    u32 dyn_slot_mask{};
    IR::Value dyn_slot{};
    IR::Value whole_vertex_v{};
    struct GroupTerm {
        IR::Value value;
        bool is_mul{};
        u32 factor{};
    };
    boost::container::small_vector<GroupTerm, 4> group_terms;
};

namespace detail {

inline bool IsIn0To31(const IR::Value& x, u32 wg_size_x, int depth = 0) noexcept {
    if (depth > 8) {
        return false;
    }
    if (x.IsImmediate()) {
        return x.U32() < 32U;
    }
    const IR::Inst* const xi{x.TryInstRecursive()};
    if (!xi) {
        return false;
    }
    switch (xi->GetOpcode()) {
    case IR::Opcode::LaneId:
        return true;
    case IR::Opcode::BitwiseAnd32: {
        const IR::Value a{xi->Arg(0)};
        const IR::Value b{xi->Arg(1)};
        return (a.IsImmediate() && (a.U32() & ~31U) == 0U) ||
               (b.IsImmediate() && (b.U32() & ~31U) == 0U);
    }
    case IR::Opcode::BitFieldUExtract: {
        const IR::Value cnt{xi->Arg(2)};
        return cnt.IsImmediate() && cnt.U32() <= 5U;
    }
    case IR::Opcode::CompositeExtractU32x3: {
        const IR::Inst* const src{xi->Arg(0).TryInstRecursive()};
        const IR::Value elem{xi->Arg(1)};
        return src && src->GetOpcode() == IR::Opcode::LocalInvocationId && elem.IsImmediate() &&
               elem.U32() == 0U && wg_size_x <= 32U;
    }
    case IR::Opcode::ShiftRightLogical32: {
        const IR::Value sh{xi->Arg(1)};
        return sh.IsImmediate() && sh.U32() >= 27U;
    }
    case IR::Opcode::SelectU32:
        return IsIn0To31(xi->Arg(1), wg_size_x, depth + 1) &&
               IsIn0To31(xi->Arg(2), wg_size_x, depth + 1);
    default:
        return false;
    }
}

inline bool MatchSlotTerm(const IR::Value& v, u32 byte_scale, u32 wg_size_x,
                          ResolvedMeshVertex& out) noexcept {
    if (out.has_dyn_slot) {
        return false;
    }
    if (byte_scale == 4U) {
        if (const IR::Inst* const vi = v.TryInstRecursive();
            vi && vi->GetOpcode() == IR::Opcode::BitwiseAnd32) {
            const IR::Value a{vi->Arg(0).Resolve()};
            const IR::Value b{vi->Arg(1).Resolve()};
            if (b.IsImmediate() && (b.U32() & ~31U) == 0U) {
                out.has_dyn_slot = true;
                out.dyn_slot = a;
                out.dyn_slot_mask = b.U32();
                out.dyn_slot_needs_shr2 = false;
                return true;
            }
            if (a.IsImmediate() && (a.U32() & ~31U) == 0U) {
                out.has_dyn_slot = true;
                out.dyn_slot = b;
                out.dyn_slot_mask = a.U32();
                out.dyn_slot_needs_shr2 = false;
                return true;
            }
        }
        if (IsIn0To31(v, wg_size_x)) {
            out.has_dyn_slot = true;
            out.dyn_slot = v.Resolve();
            out.dyn_slot_mask = 31U;
            out.dyn_slot_needs_shr2 = false;
            return true;
        }
        return false;
    }
    if (byte_scale != 1U) {
        return false;
    }
    const IR::Inst* const xi{v.TryInstRecursive()};
    if (!xi) {
        return false;
    }
    const auto match_shifted_v = [&](const IR::Value& cand, u32 mask) -> bool {
        IR::Value cur{cand.Resolve()};
        if (const IR::Inst* const oi = cur.TryInstRecursive();
            oi && oi->GetOpcode() == IR::Opcode::BitwiseOr32) {
            const IR::Value oa{oi->Arg(0).Resolve()};
            const IR::Value ob{oi->Arg(1).Resolve()};
            if (ob.IsImmediate() && (ob.U32() & mask) == 0U) {
                cur = oa;
            } else if (oa.IsImmediate() && (oa.U32() & mask) == 0U) {
                cur = ob;
            }
        }
        if (const IR::Inst* const si = cur.TryInstRecursive()) {
            if (si->GetOpcode() == IR::Opcode::ShiftLeftLogical32 &&
                si->Arg(1).IsImmediate() && si->Arg(1).U32() == 2U) {
                out.dyn_slot = si->Arg(0).Resolve();
                out.dyn_slot_needs_shr2 = false;
                out.dyn_slot_mask = mask >> 2U;
                return true;
            }
            if (si->GetOpcode() == IR::Opcode::IMul32) {
                const IR::Value ma{si->Arg(0).Resolve()};
                const IR::Value mb{si->Arg(1).Resolve()};
                if (mb.IsImmediate() && mb.U32() == 4U) {
                    out.dyn_slot = ma;
                    out.dyn_slot_needs_shr2 = false;
                    out.dyn_slot_mask = mask >> 2U;
                    return true;
                }
                if (ma.IsImmediate() && ma.U32() == 4U) {
                    out.dyn_slot = mb;
                    out.dyn_slot_needs_shr2 = false;
                    out.dyn_slot_mask = mask >> 2U;
                    return true;
                }
            }
        }
        out.dyn_slot = cand.Resolve();
        out.dyn_slot_needs_shr2 = true;
        out.dyn_slot_mask = mask >> 2U;
        return true;
    };
    switch (xi->GetOpcode()) {
    case IR::Opcode::ShiftLeftLogical32: {
        const IR::Value sh{xi->Arg(1)};
        if (sh.IsImmediate() && sh.U32() == 2U && IsIn0To31(xi->Arg(0), wg_size_x)) {
            out.has_dyn_slot = true;
            out.dyn_slot = xi->Arg(0).Resolve();
            out.dyn_slot_needs_shr2 = false;
            out.dyn_slot_mask = 31U;
            return true;
        }
        return false;
    }
    case IR::Opcode::IMul32: {
        const IR::Value a{xi->Arg(0).Resolve()};
        const IR::Value b{xi->Arg(1).Resolve()};
        if (a.IsImmediate() && a.U32() == 4U && IsIn0To31(b, wg_size_x)) {
            out.has_dyn_slot = true;
            out.dyn_slot = b;
            out.dyn_slot_needs_shr2 = false;
            out.dyn_slot_mask = 31U;
            return true;
        }
        if (b.IsImmediate() && b.U32() == 4U && IsIn0To31(a, wg_size_x)) {
            out.has_dyn_slot = true;
            out.dyn_slot = a;
            out.dyn_slot_needs_shr2 = false;
            out.dyn_slot_mask = 31U;
            return true;
        }
        return false;
    }
    case IR::Opcode::BitwiseAnd32: {
        const IR::Value a{xi->Arg(0).Resolve()};
        const IR::Value b{xi->Arg(1).Resolve()};
        if (a.IsImmediate() && (a.U32() & ~124U) == 0U) {
            out.has_dyn_slot = true;
            return match_shifted_v(b, a.U32());
        }
        if (b.IsImmediate() && (b.U32() & ~124U) == 0U) {
            out.has_dyn_slot = true;
            return match_shifted_v(a, b.U32());
        }
        return false;
    }
    default:
        return false;
    }
}

inline bool TryMatchGroupMultiple(const IR::Value& v, u32 byte_scale, u32 stride,
                                  u32& const_sum, ResolvedMeshVertex& out, int depth = 0) noexcept {
    if (depth > 8 || stride == 0U) {
        return false;
    }
    if (v.IsImmediate()) {
        const u64 bytes{u64{v.U32()} * byte_scale};
        if ((bytes % stride) != 0U) {
            return false;
        }
        const_sum += static_cast<u32>(bytes);
        return true;
    }
    const IR::Inst* const xi{v.TryInstRecursive()};
    if (!xi) {
        return false;
    }
    switch (xi->GetOpcode()) {
    case IR::Opcode::IMul32: {
        const IR::Value a{xi->Arg(0).Resolve()};
        const IR::Value b{xi->Arg(1).Resolve()};
        const auto add_mul = [&](const IR::Value& dyn, u32 imm) -> bool {
            const u64 bytes_factor{u64{imm} * byte_scale};
            if (bytes_factor == 0U || (bytes_factor % stride) != 0U) {
                return false;
            }
            if (out.group_terms.size() >= out.group_terms.max_size()) {
                return false;
            }
            out.group_terms.push_back({dyn, true, static_cast<u32>(bytes_factor / stride)});
            return true;
        };
        if (b.IsImmediate() && !a.IsImmediate()) {
            return add_mul(a, b.U32());
        }
        if (a.IsImmediate() && !b.IsImmediate()) {
            return add_mul(b, a.U32());
        }
        return false;
    }
    case IR::Opcode::ShiftLeftLogical32: {
        const IR::Value sh{xi->Arg(1)};
        if (!sh.IsImmediate() || sh.U32() >= 32U) {
            return false;
        }
        const u64 bytes_factor{(u64{1} << sh.U32()) * byte_scale};
        if ((bytes_factor % stride) != 0U || out.group_terms.size() >= out.group_terms.max_size()) {
            return false;
        }
        out.group_terms.push_back(
            {xi->Arg(0).Resolve(), true, static_cast<u32>(bytes_factor / stride)});
        return true;
    }
    case IR::Opcode::IAdd32: {
        const size_t saved_terms{out.group_terms.size()};
        const u32 saved_const{const_sum};
        if (TryMatchGroupMultiple(xi->Arg(0), byte_scale, stride, const_sum, out, depth + 1) &&
            TryMatchGroupMultiple(xi->Arg(1), byte_scale, stride, const_sum, out, depth + 1)) {
            return true;
        }
        out.group_terms.resize(saved_terms);
        const_sum = saved_const;
        return false;
    }
    default:
        return false;
    }
}

inline bool HasZeroLowBits(const IR::Value& v, u32 align_units, int depth = 0) noexcept {
    if (depth > 8 || align_units == 0U || (align_units & (align_units - 1U)) != 0U) {
        return false;
    }
    const u32 mask{align_units - 1U};
    if (v.IsImmediate()) {
        return (v.U32() & mask) == 0U;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::IMul32: {
        const IR::Value a{inst->Arg(0)};
        const IR::Value b{inst->Arg(1)};
        return (a.IsImmediate() && (a.U32() & mask) == 0U) ||
               (b.IsImmediate() && (b.U32() & mask) == 0U) ||
               HasZeroLowBits(a, align_units, depth + 1) ||
               HasZeroLowBits(b, align_units, depth + 1);
    }
    case IR::Opcode::ShiftLeftLogical32: {
        const IR::Value sh{inst->Arg(1)};
        return sh.IsImmediate() && sh.U32() < 32U && ((u64{1} << sh.U32()) & mask) == 0U;
    }
    case IR::Opcode::IAdd32:
        return HasZeroLowBits(inst->Arg(0), align_units, depth + 1) &&
               HasZeroLowBits(inst->Arg(1), align_units, depth + 1);
    case IR::Opcode::BitwiseAnd32:
        return HasZeroLowBits(inst->Arg(0), align_units, depth + 1) ||
               HasZeroLowBits(inst->Arg(1), align_units, depth + 1);
    default:
        return false;
    }
}

inline bool DecomposeVertexAddr(const IR::Value& v, u32 byte_scale, u32 stride, u32 wg_size_x,
                                u32& const_sum, ResolvedMeshVertex& out, int depth = 0) noexcept {
    if (depth > 16) {
        return false;
    }
    if (v.IsImmediate()) {
        const_sum += v.U32() * byte_scale;
        return true;
    }
    if (TryMatchGroupMultiple(v, byte_scale, stride, const_sum, out)) {
        return true;
    }
    if (MatchSlotTerm(v, byte_scale, wg_size_x, out)) {
        return true;
    }
    const IR::Inst* const inst{v.TryInstRecursive()};
    if (!inst) {
        return false;
    }
    switch (inst->GetOpcode()) {
    case IR::Opcode::IAdd32:
        return DecomposeVertexAddr(inst->Arg(0), byte_scale, stride, wg_size_x, const_sum, out,
                                   depth + 1) &&
               DecomposeVertexAddr(inst->Arg(1), byte_scale, stride, wg_size_x, const_sum, out,
                                   depth + 1);
    case IR::Opcode::IMul32:
        if (byte_scale == 1U) {
            const IR::Value a{inst->Arg(0)};
            const IR::Value b{inst->Arg(1)};
            if (b.IsImmediate() && b.U32() == 4U) {
                return DecomposeVertexAddr(a, 4U, stride, wg_size_x, const_sum, out, depth + 1);
            }
            if (a.IsImmediate() && a.U32() == 4U) {
                return DecomposeVertexAddr(b, 4U, stride, wg_size_x, const_sum, out, depth + 1);
            }
        }
        return false;
    case IR::Opcode::ShiftLeftLogical32:
        if (byte_scale == 1U && inst->Arg(1).IsImmediate() && inst->Arg(1).U32() == 2U) {
            return DecomposeVertexAddr(inst->Arg(0), 4U, stride, wg_size_x, const_sum, out,
                                       depth + 1);
        }
        return false;
    case IR::Opcode::BitwiseOr32: {
        // Only treat OR as exact addition when one side fits strictly in bits < 128 bytes
        // (slot_bytes) and the other side has bits < 128 bytes == 0.
        const IR::Value a{inst->Arg(0)};
        const IR::Value b{inst->Arg(1)};
        const u32 align_units{128U / byte_scale};
        const auto check_or = [&](const IR::Value& lo, const IR::Value& hi) -> bool {
            if (out.has_dyn_slot || !HasZeroLowBits(hi, align_units)) {
                return false;
            }
            const size_t saved_terms{out.group_terms.size()};
            const u32 saved_const{const_sum};
            if (!MatchSlotTerm(lo, byte_scale, wg_size_x, out)) {
                return false;
            }
            if (DecomposeVertexAddr(hi, byte_scale, stride, wg_size_x, const_sum, out, depth + 1)) {
                return true;
            }
            out.has_dyn_slot = false;
            out.dyn_slot = {};
            out.group_terms.resize(saved_terms);
            const_sum = saved_const;
            return false;
        };
        return check_or(a, b) || check_or(b, a);
    }
    default:
        return false;
    }
}

} // namespace detail

/// Provably decomposes an IsbeWriteAttribute byte address into a single per-vertex ISBE line and
/// local vertex index components, or returns std::nullopt if not statically vertex-attributable.
inline std::optional<ResolvedMeshVertex> TryResolveMeshVertex(const IR::Value& addr,
                                                              const MeshInfo& mesh,
                                                              u32 wg_size_x) noexcept {
    const u32 num_vertex_lines{static_cast<u32>(mesh.vertex_lines.size())};
    if (num_vertex_lines == 0U) {
        return std::nullopt;
    }
    const u32 stride{num_vertex_lines * 128U};
    const u32 vertex_region_bytes{Common::DivCeil(mesh.max_vertices, 32U) * stride};
    ResolvedMeshVertex out{};
    u32 const_sum{0U};
    if (!detail::DecomposeVertexAddr(addr, 1U, stride, wg_size_x, const_sum, out)) {
        return std::nullopt;
    }
    if ((const_sum & 3U) != 0U) {
        return std::nullopt;
    }
    if ((out.has_dyn_slot || !out.group_terms.empty()) && (const_sum & 127U) != 0U) {
        return std::nullopt;
    }
    if (const_sum >= vertex_region_bytes) {
        return std::nullopt;
    }
    const u32 line_index{const_sum >> 7U};
    out.line = line_index % num_vertex_lines;
    out.const_group = line_index / num_vertex_lines;
    out.const_slot = out.has_dyn_slot ? 0U : ((const_sum & 127U) >> 2U);

    if (!out.group_terms.empty() && out.group_terms.size() == 1U && out.const_group == 0U &&
        out.has_dyn_slot && !out.dyn_slot_needs_shr2 && out.dyn_slot_mask == 31U &&
        out.group_terms[0].factor == 1U) {
        const IR::Value gv{out.group_terms[0].value.Resolve()};
        if (const IR::Inst* const g_inst = gv.TryInstRecursive();
            g_inst && g_inst->GetOpcode() == IR::Opcode::ShiftRightLogical32 &&
            g_inst->Arg(1).IsImmediate() && g_inst->Arg(1).U32() == 5U) {
            const IR::Value src_v{g_inst->Arg(0).Resolve()};
            const IR::Value slot_v{out.dyn_slot.Resolve()};
            if (src_v.TryInstRecursive() && src_v.TryInstRecursive() == slot_v.TryInstRecursive()) {
                out.whole_vertex_v = src_v;
            }
        }
    } else if (out.group_terms.empty() && out.const_group == 0U && out.has_dyn_slot &&
               !out.dyn_slot_needs_shr2 && out.dyn_slot_mask == 31U &&
               detail::IsIn0To31(out.dyn_slot, wg_size_x)) {
        out.whole_vertex_v = out.dyn_slot.Resolve();
    }
    return out;
}

/// Provably resolves the per-vertex ISBE line index in [0, mesh.vertex_lines.size()) written by
/// an IsbeWriteAttribute byte address, or returns std::nullopt if the address cannot be proven to
/// target a single constant vertex attribute line.
inline std::optional<u32> TryResolveMeshVertexLine(const IR::Value& addr, const MeshInfo& mesh,
                                                   u32 wg_size_x) noexcept {
    const auto resolved{TryResolveMeshVertex(addr, mesh, wg_size_x)};
    return resolved ? std::optional<u32>{resolved->line} : std::nullopt;
}

/// Provably resolves a per-primitive ISBE write address in
/// [vertex_region_bytes, vertex_region_bytes + prim_region_bytes)
/// to a primitive line index in [0, mesh.primitive_lines.size()), or returns std::nullopt.
inline std::optional<u32> TryResolveMeshPrimitiveLine(const IR::Value& addr, const MeshInfo& mesh,
                                                      u32 wg_size_x) noexcept {
    const u32 num_prim_lines{static_cast<u32>(mesh.primitive_lines.size())};
    if (num_prim_lines == 0U) {
        return std::nullopt;
    }
    const u32 vertex_region_bytes{Common::DivCeil(mesh.max_vertices, 32U) *
                                  static_cast<u32>(mesh.vertex_lines.size()) * 128U};
    const u32 prim_stride{num_prim_lines * 128U};
    const u32 prim_region_bytes{Common::DivCeil(mesh.max_primitives, 32U) * prim_stride};
    ResolvedMeshVertex out{};
    u32 const_sum{0U};
    if (!detail::DecomposeVertexAddr(addr, 1U, prim_stride, wg_size_x, const_sum, out)) {
        return std::nullopt;
    }
    if ((const_sum & 3U) != 0U || const_sum < vertex_region_bytes) {
        return std::nullopt;
    }
    if ((out.has_dyn_slot || !out.group_terms.empty()) && (const_sum & 127U) != 0U) {
        return std::nullopt;
    }
    const u32 rel_bytes{const_sum - vertex_region_bytes};
    if (rel_bytes >= prim_region_bytes) {
        return std::nullopt;
    }
    return (rel_bytes >> 7U) % num_prim_lines;
}

struct CanonicalMeshVertexSiteKey {
    bool is_set_attr{};
    u32 const_group{};
    u32 const_slot{};
    bool has_dyn_slot{};
    bool dyn_slot_needs_shr2{};
    u32 dyn_slot_mask{};
    const IR::Inst* dyn_slot_inst{};
    u32 dyn_slot_imm{};
    u8 num_group_terms{};
    std::array<const IR::Inst*, 4> group_insts{};
    std::array<u32, 4> group_factors{};
    std::array<bool, 4> group_is_mul{};

    bool operator==(const CanonicalMeshVertexSiteKey&) const noexcept = default;
    bool operator<(const CanonicalMeshVertexSiteKey& o) const noexcept {
        return std::tie(is_set_attr, const_group, const_slot, has_dyn_slot, dyn_slot_needs_shr2,
                        dyn_slot_mask, dyn_slot_inst, dyn_slot_imm, num_group_terms, group_insts,
                        group_factors, group_is_mul) <
               std::tie(o.is_set_attr, o.const_group, o.const_slot, o.has_dyn_slot,
                        o.dyn_slot_needs_shr2, o.dyn_slot_mask, o.dyn_slot_inst, o.dyn_slot_imm,
                        o.num_group_terms, o.group_insts, o.group_factors, o.group_is_mul);
    }
};

inline std::optional<CanonicalMeshVertexSiteKey> MakeCanonicalMeshVertexSiteKey(
    const ResolvedMeshVertex& rv) noexcept {
    CanonicalMeshVertexSiteKey k{};
    k.const_group = rv.const_group;
    k.const_slot = rv.const_slot;
    k.has_dyn_slot = rv.has_dyn_slot;
    k.dyn_slot_needs_shr2 = rv.dyn_slot_needs_shr2;
    k.dyn_slot_mask = rv.has_dyn_slot ? rv.dyn_slot_mask : 0U;
    if (rv.has_dyn_slot) {
        const IR::Value ds{rv.dyn_slot.Resolve()};
        if (ds.IsImmediate()) {
            k.dyn_slot_imm = ds.U32();
        } else if (const IR::Inst* di = ds.TryInstRecursive()) {
            k.dyn_slot_inst = di;
        } else {
            return std::nullopt;
        }
    }
    if (rv.group_terms.size() > 4U) {
        return std::nullopt;
    }
    std::array<std::tuple<const IR::Inst*, u32, bool>, 4> gpairs{};
    for (size_t i = 0; i < rv.group_terms.size(); ++i) {
        const IR::Inst* gi = rv.group_terms[i].value.Resolve().TryInstRecursive();
        if (!gi) {
            return std::nullopt;
        }
        gpairs[i] = {gi, rv.group_terms[i].factor, rv.group_terms[i].is_mul};
    }
    std::sort(gpairs.begin(), gpairs.begin() + rv.group_terms.size());
    k.num_group_terms = static_cast<u8>(rv.group_terms.size());
    for (size_t i = 0; i < rv.group_terms.size(); ++i) {
        k.group_insts[i] = std::get<0>(gpairs[i]);
        k.group_factors[i] = std::get<1>(gpairs[i]);
        k.group_is_mul[i] = std::get<2>(gpairs[i]);
    }
    return k;
}

} // namespace Shader::Backend::SPIRV
