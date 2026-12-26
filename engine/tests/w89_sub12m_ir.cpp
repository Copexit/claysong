// SPDX-License-Identifier: GPL-3.0-or-later
// Wave 89 host unit test & SPIR-V emission fixture for VS scalar cbuf vec4 coalescing,
// dead PointSize omission, and unlowered global memory classification.
#include <array>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <vector>

#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/environment.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/ir_emitter.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/host_translate_info.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/object_pool.h"
#include "shader_recompiler/profile.h"
#include "shader_recompiler/runtime_info.h"

using namespace Shader;

namespace {

struct TestEnv : Environment {
    std::array<u32, 3> wg{64, 1, 1};
    explicit TestEnv(Stage st, std::array<u32, 3> workgroup = {64, 1, 1}) : wg(workgroup) {
        stage = st;
    }
    u64 ReadInstruction(u32) override { return 0; }
    u32 ReadCbufValue(u32, u32) override { return 1; }
    TextureType ReadTextureType(u32) override { return TextureType::Color2D; }
    TexturePixelFormat ReadTexturePixelFormat(u32) override { return {}; }
    bool IsTexturePixelFormatInteger(u32) override { return false; }
    u32 ReadViewportTransformState() override { return 1; }
    u32 TextureBoundBuffer() const override { return 0; }
    u32 LocalMemorySize() const override { return 0; }
    u32 SharedMemorySize() const override { return 0; }
    std::array<u32, 3> WorkgroupSize() const override { return wg; }
    bool HasHLEMacroState() const override { return false; }
    std::optional<ReplaceConstant> GetReplaceConstBuffer(u32, u32) override { return {}; }
    void Dump(u64, u64) override {}
};

Profile MakeWave64Profile() {
    Profile p{};
    p.supported_spirv = 0x00010600U;
    p.unified_descriptor_binding = true;
    p.support_int64 = true;
    p.support_int16 = true;
    p.support_int8 = true;
    p.support_storage_buffer_8bit = true;
    p.support_storage_buffer_16bit = true;
    p.support_descriptor_aliasing = true;
    p.support_sparse_bda = true;
    p.support_sparse_bda_compute = true;
    p.supported_subgroup_stages = 0xFFU;
    p.min_subgroup_size = 64U;
    p.max_subgroup_size = 64U;
    p.has_quad_broadcast = true;
    p.support_vote = true;
    p.support_subgroup_ballot = true;
    p.support_subgroup_arithmetic = true;
    p.support_subgroup_clustered = true;
    p.warp_size_potentially_larger_than_guest = true;
    p.min_ssbo_alignment = 16U;
    return p;
}

void AddBlockNode(IR::Program& p, IR::Block* b) {
    IR::AbstractSyntaxNode n{};
    n.type = IR::AbstractSyntaxNode::Type::Block;
    n.data.block = b;
    p.syntax_list.push_back(n);
}

void AddReturnNode(IR::Program& p) {
    IR::AbstractSyntaxNode n{};
    n.type = IR::AbstractSyntaxNode::Type::Return;
    p.syntax_list.push_back(n);
}

void WriteSpv(const std::filesystem::path& path, const std::vector<u32>& words) {
    if (words.empty()) {
        throw std::runtime_error("Empty SPIR-V emitted for " + path.string());
    }
    std::ofstream out(path, std::ios::binary);
    out.write(reinterpret_cast<const char*>(words.data()),
              static_cast<std::streamsize>(words.size() * sizeof(u32)));
}

bool HasBuiltInPointSizeDecoration(const std::vector<u32>& words) {
    // SPIR-V OpDecorate = 71, Decoration::BuiltIn = 11, BuiltIn::PointSize = 1
    size_t i = 5;
    while (i < words.size()) {
        const u32 wc = words[i] >> 16;
        const u32 op = words[i] & 0xFFFFu;
        if (wc == 0 || i + wc > words.size()) break;
        if (op == 71u && wc >= 4u && words[i + 2] == 11u && words[i + 3] == 1u) {
            return true;
        }
        i += wc;
    }
    return false;
}

// 1. Pillar 1: CoalesceScalarCbufVec4Pass (ffb53ed1-shaped rigid VS) + dead PointSize strip
void TestVsCbufVec4AndPointSize(const std::filesystem::path& out_dir) {
    ObjectPool<IR::Inst> inst_pool;
    IR::Block entry{inst_pool};
    IR::IREmitter ir{entry};

    const IR::F32 px = ir.GetAttribute(IR::Attribute::Generic0X);
    const IR::F32 py = ir.GetAttribute(IR::Attribute::Generic0Y);
    const IR::F32 pz = ir.GetAttribute(IR::Attribute::Generic0Z);

    auto cbuf_f32 = [&](u32 bank, u32 byte_off) -> IR::F32 {
        auto it = entry.PrependNewInst(entry.end(), IR::Opcode::GetCbufF32,
                                       {IR::Value{bank}, IR::Value{byte_off}});
        return IR::F32{&*it};
    };

    // c4[0..11] (3x4 world) + c4[16..18] (3-lane pivot)
    std::array<IR::F32, 12> w{};
    for (u32 i = 0; i < 12; ++i) {
        w[i] = cbuf_f32(4u, i * 4u);
    }
    const IR::F32 piv_x = cbuf_f32(4u, 16u * 4u);
    const IR::F32 piv_y = cbuf_f32(4u, 17u * 4u);
    const IR::F32 piv_z = cbuf_f32(4u, 18u * 4u);

    const IR::F32 wx = ir.FPAdd(ir.FPFma(px, w[0], ir.FPFma(py, w[1], ir.FPFma(pz, w[2], w[3]))), piv_x);
    const IR::F32 wy = ir.FPAdd(ir.FPFma(px, w[4], ir.FPFma(py, w[5], ir.FPFma(pz, w[6], w[7]))), piv_y);
    const IR::F32 wz = ir.FPAdd(ir.FPFma(px, w[8], ir.FPFma(py, w[9], ir.FPFma(pz, w[10], w[11]))), piv_z);

    // c3[0..11] (3x4 view) + c3[28..43] (4x4 proj)
    std::array<IR::F32, 12> v{};
    for (u32 i = 0; i < 12; ++i) {
        v[i] = cbuf_f32(3u, i * 4u);
    }
    const IR::F32 vx = ir.FPFma(wx, v[0], ir.FPFma(wy, v[1], ir.FPFma(wz, v[2], v[3])));
    const IR::F32 vy = ir.FPFma(wx, v[4], ir.FPFma(wy, v[5], ir.FPFma(wz, v[6], v[7])));
    const IR::F32 vz = ir.FPFma(wx, v[8], ir.FPFma(wy, v[9], ir.FPFma(wz, v[10], v[11])));

    std::array<IR::F32, 16> p{};
    for (u32 i = 0; i < 16; ++i) {
        p[i] = cbuf_f32(3u, (28u + i) * 4u);
    }
    const IR::F32 cx = ir.FPFma(vx, p[0], ir.FPFma(vy, p[1], ir.FPFma(vz, p[2], p[3])));
    const IR::F32 cy = ir.FPFma(vx, p[4], ir.FPFma(vy, p[5], ir.FPFma(vz, p[6], p[7])));
    const IR::F32 cz = ir.FPFma(vx, p[8], ir.FPFma(vy, p[9], ir.FPFma(vz, p[10], p[11])));
    const IR::F32 cw = ir.FPFma(vx, p[12], ir.FPFma(vy, p[13], ir.FPFma(vz, p[14], p[15])));

    ir.SetAttribute(IR::Attribute::PositionX, cx, ir.Imm32(0));
    ir.SetAttribute(IR::Attribute::PositionY, cy, ir.Imm32(0));
    ir.SetAttribute(IR::Attribute::PositionZ, cz, ir.Imm32(0));
    ir.SetAttribute(IR::Attribute::PositionW, cw, ir.Imm32(0));
    ir.Epilogue();

    IR::Program program{};
    program.stage = Stage::VertexB;
    AddBlockNode(program, &entry);
    AddReturnNode(program);
    program.blocks = {&entry};
    program.post_order_blocks = {&entry};

    const u64 before_vec4 = Shader::GetW89ShaderStats().vs_ubo_vec4.load(std::memory_order_relaxed);
    const bool mutated = Optimization::CoalesceScalarCbufVec4Pass(program);
    Optimization::IdentityRemovalPass(program);
    Optimization::DeadCodeEliminationPass(program);

    u32 n_vec4 = 0, n_scalar = 0;
    for (const IR::Inst& inst : entry.Instructions()) {
        if (inst.GetOpcode() == IR::Opcode::GetCbufU32x4) ++n_vec4;
        if (inst.GetOpcode() == IR::Opcode::GetCbufF32 || inst.GetOpcode() == IR::Opcode::GetCbufU32) ++n_scalar;
    }
    const u64 after_vec4 = Shader::GetW89ShaderStats().vs_ubo_vec4.load(std::memory_order_relaxed);
    if (!mutated || n_vec4 != 11u || n_scalar != 0u || (after_vec4 - before_vec4) < 11u) {
        throw std::runtime_error("CoalesceScalarCbufVec4Pass failed: vec4=" + std::to_string(n_vec4) +
                                 " scalar=" + std::to_string(n_scalar));
    }

    TestEnv env{Stage::VertexB};
    Optimization::CollectShaderInfoPass(env, program);
    const Profile profile = MakeWave64Profile();
    RuntimeInfo rt{};
    rt.generic_input_types[0] = AttributeType::Float;
    rt.previous_stage_stores.mask.set();
    // W89: fixed_state_point_size left unset when !info.stores[PointSize]
    Backend::Bindings bindings{};
    const auto spv = Backend::SPIRV::EmitSPIRV(profile, rt, program, bindings);
    if (HasBuiltInPointSizeDecoration(spv)) {
        throw std::runtime_error("Unexpected BuiltIn PointSize emitted when fixed_state_point_size is unset");
    }
    WriteSpv(out_dir / "w89_vs_cbuf_vec4.spv", spv);
    std::printf("TEST_1_VS_CBUF_VEC4_OK vec4=%u scalar=%u pointsize_stripped=1\n", n_vec4, n_scalar);
}

// 2. Pillar 2/3: unlowered global memory classification vs lowered RO-SSBO
void TestUnloweredGlobalMemoryClassification(const std::filesystem::path& out_dir) {
    // 2a: Lowered RO-SSBO fragment shader (no surviving LoadGlobal*/WriteGlobal*)
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block entry{inst_pool};
        IR::IREmitter ir{entry};

        auto ls_it = entry.PrependNewInst(entry.end(), IR::Opcode::LoadStorage32,
                                          {IR::Value{0u}, IR::Value{0u}});
        const IR::U32 v{&*ls_it};
        const IR::F32 f = ir.BitCast<IR::F32>(v);
        ir.SetFragColor(0u, 0u, f);
        ir.SetFragColor(0u, 1u, f);
        ir.SetFragColor(0u, 2u, f);
        ir.SetFragColor(0u, 3u, ir.Imm32(1.0f));
        ir.Epilogue();

        IR::Program program{};
        program.stage = Stage::Fragment;
        AddBlockNode(program, &entry);
        AddReturnNode(program);
        program.blocks = {&entry};
        program.post_order_blocks = {&entry};
        program.info.storage_buffers_descriptors.push_back(StorageBufferDescriptor{
            .cbuf_index = 0u,
            .cbuf_offset = 0x510u,
            .count = 1u,
            .is_written = false,
        });
        // Simulate stale uses_global_memory/stores_global_memory flag surviving from earlier pass
        program.info.uses_global_memory = true;
        program.info.stores_global_memory = true;

        TestEnv env{Stage::Fragment};
        Optimization::CollectShaderInfoPass(env, program);
        if (program.info.uses_unlowered_global_memory || program.info.stores_unlowered_global_memory) {
            throw std::runtime_error("Lowered RO-SSBO shader falsely flagged as unlowered global memory");
        }
        if (!program.info.cbuf_read_footprint_exact) {
            throw std::runtime_error("Lowered RO-SSBO shader failed cbuf_read_footprint_exact under W89");
        }
        const Profile profile = MakeWave64Profile();
        RuntimeInfo rt{};
        Backend::Bindings bindings{};
        const auto spv = Backend::SPIRV::EmitSPIRV(profile, rt, program, bindings);
        WriteSpv(out_dir / "w89_lowered_ssbo_memo.spv", spv);
    }

    // 2b: Surviving WriteGlobal32 compute shader must stay flagged as unlowered global memory
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block entry{inst_pool};
        IR::IREmitter ir{entry};

        const IR::U64 addr = ir.PackUint2x32(ir.CompositeConstruct(ir.Imm32(0x1000u), ir.Imm32(0u)));
        ir.WriteGlobal32(addr, ir.Imm32(42u));
        ir.Epilogue();

        IR::Program program{};
        program.stage = Stage::Compute;
        program.workgroup_size = {64u, 1u, 1u};
        AddBlockNode(program, &entry);
        AddReturnNode(program);
        program.blocks = {&entry};
        program.post_order_blocks = {&entry};

        TestEnv env{Stage::Compute};
        Optimization::CollectShaderInfoPass(env, program);
        if (!program.info.uses_unlowered_global_memory || !program.info.stores_unlowered_global_memory) {
            throw std::runtime_error("Surviving WriteGlobal32 compute shader missed unlowered global memory flag");
        }
        if (program.info.cbuf_read_footprint_exact) {
            throw std::runtime_error("Surviving WriteGlobal32 compute shader falsely marked cbuf_read_footprint_exact");
        }
    }
    std::printf("TEST_2_UNLOWERED_GLOBAL_MEM_OK\n");
}

} // namespace

int main(int argc, char** argv) {
    if (argc < 2) {
        std::fprintf(stderr, "usage: %s <out_dir>\n", argv[0]);
        return 2;
    }
    const std::filesystem::path out_dir{argv[1]};
    TestVsCbufVec4AndPointSize(out_dir);
    TestUnloweredGlobalMemoryClassification(out_dir);
    std::printf("ALL_W89_SUB12M_TESTS_OK\n");
    return 0;
}
