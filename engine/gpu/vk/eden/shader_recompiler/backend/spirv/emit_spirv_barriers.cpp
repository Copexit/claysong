// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"

namespace Shader::Backend::SPIRV {
namespace {
void MemoryBarrier(EmitContext& ctx, spv::Scope scope) {
    auto semantics{spv::MemorySemanticsMask::AcquireRelease};
    if (ctx.has_writable_storage_memory) {
        semantics = semantics | spv::MemorySemanticsMask::UniformMemory;
    }
    if (ctx.has_shared_memory &&
        (ctx.stage == Stage::Compute || ctx.stage == Stage::Task || ctx.stage == Stage::Mesh)) {
        semantics = semantics | spv::MemorySemanticsMask::WorkgroupMemory;
    }
    if (ctx.has_writable_image_memory) {
        semantics = semantics | spv::MemorySemanticsMask::ImageMemory;
    }
    if (semantics == spv::MemorySemanticsMask::AcquireRelease) {
        return;
    }
    ctx.OpMemoryBarrier(ctx.Const(static_cast<u32>(scope)), ctx.Const(static_cast<u32>(semantics)));
}
} // Anonymous namespace

void EmitBarrier(EmitContext& ctx) {
    FlushDirectAttrWrites(ctx);
    FlushDirectIdxWrites(ctx);
    const auto memory{spv::Scope::Workgroup};
    const auto memory_semantics{spv::MemorySemanticsMask::AcquireRelease |
                                spv::MemorySemanticsMask::WorkgroupMemory};
    if (ctx.cs_pack2_wave_barrier_only || (Shader::W166MeshPack2SafeEnabled() && ctx.mesh_pack2)) {
        // WG=32 packed into single Wave64: all 64 lanes execute in one wave;
        // OpMemoryBarrier avoids non-uniform OpControlBarrier UB when odd-grid tail returns early.
        ctx.OpMemoryBarrier(ctx.Const(static_cast<u32>(memory)),
                            ctx.Const(static_cast<u32>(memory_semantics)));
        return;
    }
    const auto execution{spv::Scope::Workgroup};
    ctx.OpControlBarrier(ctx.Const(static_cast<u32>(execution)),
                         ctx.Const(static_cast<u32>(memory)),
                         ctx.Const(static_cast<u32>(memory_semantics)));
}

// (claysong) The subgroup's invocations meet, and their workgroup (shared) memory accesses before it are visible to the ones after:
// what the Switch's in-order warp gives a warp's stores and LDSM's reads of them without a BAR
void EmitSubgroupBarrier(EmitContext& ctx) {
    FlushDirectAttrWrites(ctx);
    FlushDirectIdxWrites(ctx);
    if (ctx.cs_pack2_wave_barrier_only || (Shader::W166MeshPack2SafeEnabled() && ctx.mesh_pack2)) {
        const auto memory_semantics{spv::MemorySemanticsMask::AcquireRelease |
                                    spv::MemorySemanticsMask::WorkgroupMemory};
        ctx.OpMemoryBarrier(ctx.Const(static_cast<u32>(spv::Scope::Workgroup)),
                            ctx.Const(static_cast<u32>(memory_semantics)));
        return;
    }
    const auto scope{spv::Scope::Subgroup};
    const auto memory_semantics{spv::MemorySemanticsMask::AcquireRelease | spv::MemorySemanticsMask::WorkgroupMemory};
    ctx.OpControlBarrier(ctx.Const(static_cast<u32>(scope)), ctx.Const(static_cast<u32>(scope)),
                         ctx.Const(static_cast<u32>(memory_semantics)));
}

void EmitWorkgroupMemoryBarrier(EmitContext& ctx) {
    FlushDirectAttrWrites(ctx);
    FlushDirectIdxWrites(ctx);
    MemoryBarrier(ctx, spv::Scope::Workgroup);
}

void EmitDeviceMemoryBarrier(EmitContext& ctx) {
    FlushDirectAttrWrites(ctx);
    FlushDirectIdxWrites(ctx);
    MemoryBarrier(ctx, spv::Scope::Device);
}

} // namespace Shader::Backend::SPIRV
