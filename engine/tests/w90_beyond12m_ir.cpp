// SPDX-License-Identifier: GPL-3.0-or-later
// Wave 90 host IR/SPIR-V unit test:
// 1. Pillar 1: Mesh Pack2 LDS-free guard + dead mesh-out vertex-line pruning with primitive_lines
// 2. Pillar 2: HoistFragmentDirectUvSamplesPass ExplicitLod(0) + ImageFetch(FragCoord) + pure 1-tap blit
// 3. Pillar 4: Adreno 750 (min=64, max=128) 128-thread CS cs_unif_shfl + 32-bit-only cs_uvec4
#include <array>
#include <cassert>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <stdexcept>
#include <string>
#include <vector>

#include <spirv/unified1/spirv.hpp11>

#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"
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

Profile MakeAdreno750Profile() {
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
    p.support_mesh_direct_out = true;
    p.support_mesh_pack2 = true;
    p.fb_tiered_arena = true;
    p.supported_subgroup_stages = 0xFFU;
    p.min_subgroup_size = 64U;
    p.max_subgroup_size = 128U; // Adreno 750!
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

void WriteSpv(const std::filesystem::path& dir, const std::string& name, const std::vector<u32>& spv) {
    assert(!spv.empty());
    std::ofstream out(dir / (name + ".spv"), std::ios::binary);
    out.write(reinterpret_cast<const char*>(spv.data()),
              static_cast<std::streamsize>(spv.size() * sizeof(u32)));
}

u32 CountOpcode(const std::vector<u32>& spv, spv::Op target) {
    u32 count = 0;
    size_t i = 5;
    while (i < spv.size()) {
        const u32 word = spv[i];
        const u32 len = word >> 16;
        const auto op = static_cast<spv::Op>(word & 0xFFFFu);
        assert(len > 0 && i + len <= spv.size());
        if (op == target) {
            ++count;
        }
        i += len;
    }
    return count;
}

void TestPillar1MeshPack2LdsGuardAndDeadAttr(const std::filesystem::path& out_dir) {
    const Profile profile = MakeAdreno750Profile();
    RuntimeInfo rt{};
    rt.mesh_fallback = true;
    rt.mesh_fallback_task = false;
    rt.mesh_fallback_layout = static_cast<u32>(Backend::SPIRV::MeshFallbackLayout::Indexed);

    // 1a: Mesh shader with shared_memory_size > 0 MUST NOT use MeshPack2!
    {
        ObjectPool<IR::Inst> inst_pool;
        ObjectPool<IR::Block> block_pool;
        IR::Program prog{};
        prog.stage = Stage::Mesh;
        prog.workgroup_size = {32, 1, 1};
        prog.shared_memory_size = 256U;
        prog.mesh.max_vertices = 32;
        prog.mesh.max_primitives = 32;
        prog.mesh.topology = 3; // triangles
        prog.mesh.vertex_lines = {
            static_cast<u32>(IR::Attribute::PositionX),
            static_cast<u32>(IR::Attribute::PositionY),
            static_cast<u32>(IR::Attribute::PositionZ),
            static_cast<u32>(IR::Attribute::PositionW),
        };
        IR::Block* blk = block_pool.Create(inst_pool);
        IR::IREmitter ir(*blk);
        ir.Prologue();
        ir.Epilogue();
        prog.blocks.push_back(blk);
        prog.post_order_blocks.push_back(blk);
        assert(!Backend::SPIRV::CanUseMeshPack2(profile, rt, prog));
        std::printf("[PASS] Pillar 1a: CanUseMeshPack2 rejects shared_memory_size=%u\n",
                    prog.shared_memory_size);
    }

    // 1b: Mesh fallback with non-empty primitive_lines AND filtered vertex_lines emits valid CS & VS SPIR-V
    {
        ObjectPool<IR::Inst> inst_pool;
        ObjectPool<IR::Block> block_pool;
        IR::Program prog{};
        prog.stage = Stage::Mesh;
        prog.workgroup_size = {32, 1, 1};
        prog.mesh.max_vertices = 32;
        prog.mesh.max_primitives = 16;
        prog.mesh.payload_words = 4;
        prog.mesh.topology = 3; // triangles
        prog.mesh.vertex_lines = {
            static_cast<u32>(IR::Attribute::PositionX),
            static_cast<u32>(IR::Attribute::PositionY),
            static_cast<u32>(IR::Attribute::PositionZ),
            static_cast<u32>(IR::Attribute::PositionW),
            static_cast<u32>(IR::Attribute::Generic0X),
            static_cast<u32>(IR::Attribute::Generic1X), // dead attr pruned!
        };
        prog.mesh.fallback_vertex_lines = {0, 1, 2, 3, 4}; // pruned index 5
        prog.mesh.fallback_lines_filtered = true;
        prog.mesh.primitive_lines = {
            static_cast<u32>(IR::Attribute::Layer),
        };
        prog.info.stores.Set(IR::Attribute::PositionX, true);
        prog.info.stores.Set(IR::Attribute::PositionY, true);
        prog.info.stores.Set(IR::Attribute::PositionZ, true);
        prog.info.stores.Set(IR::Attribute::PositionW, true);
        prog.info.stores.Set(IR::Attribute::Generic0X, true);
        prog.info.stores.Set(IR::Attribute::Layer, true);
        prog.info.uses_local_invocation_id = true;
        prog.info.uses_workgroup_id = true;

        IR::Block* blk = block_pool.Create(inst_pool);
        IR::IREmitter ir(*blk);
        ir.Prologue();
        ir.Epilogue();
        prog.blocks.push_back(blk);
        prog.post_order_blocks.push_back(blk);
        AddBlockNode(prog, blk);
        AddReturnNode(prog);

        Backend::Bindings bindings{};
        const auto cs_spv = Backend::SPIRV::EmitSPIRV(profile, rt, prog, bindings);
        WriteSpv(out_dir, "w90_mesh_prim_pruned_cs", cs_spv);

        prog.stage = Stage::VertexB;
        Backend::Bindings vs_bindings{};
        const auto vs_spv = Backend::SPIRV::EmitSPIRV(profile, rt, prog, vs_bindings);
        WriteSpv(out_dir, "w90_mesh_prim_pruned_vs", vs_spv);
        std::printf("[PASS] Pillar 1b: Mesh CS + Fallback VS with primitive_lines + pruned vertex_lines emitted\n");
    }
}

void TestPillar2FullscreenHoistAndBlit(const std::filesystem::path& out_dir) {
    const Profile profile = MakeAdreno750Profile();

    // 2a: HoistFragmentDirectUvSamplesPass hoists ImageSampleExplicitLod(lod=0) + ImageFetch(FragCoord)
    {
        ObjectPool<IR::Inst> inst_pool;
        ObjectPool<IR::Block> block_pool;
        IR::Program prog{};
        prog.stage = Stage::Fragment;
        IR::Block* blk = block_pool.Create(inst_pool);
        IR::IREmitter ir(*blk);
        ir.Prologue();
        IR::F32 c0 = ir.BitCast<IR::F32>(ir.GetCbuf(ir.Imm32(3U), ir.Imm32(0U)));
        IR::F32 alu = ir.FPAdd(c0, ir.Imm32(1.0f));
        IR::F32 sfu = ir.FPExp2(alu);

        // ExplicitLod(lod=0.0f) sample
        IR::F32 u = ir.GetAttribute(IR::Attribute::Generic0X);
        IR::F32 v = ir.GetAttribute(IR::Attribute::Generic0Y);
        IR::Value uv = ir.CompositeConstruct(u, v);
        IR::TextureInstInfo tinfo{};
        tinfo.type.Assign(TextureType::Color2D);
        IR::Value s1 = ir.ImageSampleExplicitLod(ir.Imm32(0U), uv, ir.Imm32(0.0f), {}, tinfo);

        // ImageFetch from FragCoord.xy
        IR::F32 px = ir.GetAttribute(IR::Attribute::PositionX);
        IR::F32 py = ir.GetAttribute(IR::Attribute::PositionY);
        IR::U32 ix = ir.ConvertFToS(32, px);
        IR::U32 iy = ir.ConvertFToS(32, py);
        IR::Value icoord = ir.CompositeConstruct(ix, iy);
        IR::Value s2 = ir.ImageFetch(ir.Imm32(1U), icoord, {}, ir.Imm32(0U), {}, tinfo);

        IR::F32 r = ir.FPAdd(ir.FPAdd(IR::F32{ir.CompositeExtract(s1, 0U)},
                                      IR::F32{ir.CompositeExtract(s2, 0U)}), sfu);
        ir.SetFragColor(0U, 0U, r);
        ir.SetFragColor(0U, 1U, r);
        ir.SetFragColor(0U, 2U, r);
        ir.SetFragColor(0U, 3U, ir.Imm32(1.0f));
        ir.Epilogue();
        prog.blocks.push_back(blk);
        prog.post_order_blocks.push_back(blk);
        AddBlockNode(prog, blk);
        AddReturnNode(prog);

        TestEnv env(Stage::Fragment);
        HostTranslateInfo hti{};
        hti.ApplyDescriptorLimitPolicy();
        Optimization::TexturePass(env, prog, hti);
        const u64 before_lod0 = GetW90ShaderStats().fs_lod0_pref.load();
        Optimization::HoistFragmentDirectUvSamplesPass(prog);
        const u64 after_lod0 = GetW90ShaderStats().fs_lod0_pref.load();
        assert(after_lod0 >= before_lod0 + 2U);
        Optimization::CollectShaderInfoPass(env, prog);

        RuntimeInfo rt{};
        rt.color_output_types.fill(AttributeType::Float);
        rt.generic_input_types.fill(AttributeType::Float);
        Backend::Bindings bindings{};
        const auto spv = Backend::SPIRV::EmitSPIRV(profile, rt, prog, bindings);
        WriteSpv(out_dir, "w90_fs_lod0_fetch_hoist", spv);
        std::printf("[PASS] Pillar 2a: HoistFragmentDirectUvSamplesPass hoisted ExplicitLod(0)+ImageFetch (+%llu)\n",
                    static_cast<unsigned long long>(after_lod0 - before_lod0));
    }

    // 2b: ClassifyPure1TapBlit accepts 1-tap blit when extra cbuf bit is set under W90
    {
        ObjectPool<IR::Inst> inst_pool;
        ObjectPool<IR::Block> block_pool;
        IR::Program prog{};
        prog.stage = Stage::Fragment;
        IR::Block* blk = block_pool.Create(inst_pool);
        IR::IREmitter ir(*blk);
        ir.Prologue();
        IR::F32 u = ir.GetAttribute(IR::Attribute::Generic0X);
        IR::F32 v = ir.GetAttribute(IR::Attribute::Generic0Y);
        IR::Value uv = ir.CompositeConstruct(u, v);
        IR::TextureInstInfo tinfo{};
        tinfo.type.Assign(TextureType::Color2D);
        IR::Value s1 = ir.ImageSampleExplicitLod(ir.Imm32(0U), uv, ir.Imm32(0.0f), {}, tinfo);
        for (u32 c = 0; c < 4; ++c) {
            ir.SetFragColor(0U, c, IR::F32{ir.CompositeExtract(s1, c)});
        }
        ir.Epilogue();
        prog.blocks.push_back(blk);
        prog.post_order_blocks.push_back(blk);
        AddBlockNode(prog, blk);
        AddReturnNode(prog);

        TestEnv env(Stage::Fragment);
        HostTranslateInfo hti{};
        hti.ApplyDescriptorLimitPolicy();
        Optimization::TexturePass(env, prog, hti);
        prog.info.constant_buffer_mask |= (1u << 3); // extra cbuf bit
        Optimization::CollectShaderInfoPass(env, prog);
        assert(prog.info.is_pure_1tap_blit);
        std::printf("[PASS] Pillar 2b: ClassifyPure1TapBlit accepted 1-tap blit under W90\n");
    }
}

void TestPillar4ComputeShflAndUvec4(const std::filesystem::path& out_dir) {
    Shader::Backend::SPIRV::graphics_table_loads = 1;
    const Profile profile = MakeAdreno750Profile();

    // 4a: 64-thread CS on Adreno 750 (min_subgroup_size=64, max_subgroup_size=128) safely wakes cs_unif_shfl_w90
    // while strictly staying wg_threads <= 64 (never aliasing lanes 64..127).
    {
        ObjectPool<IR::Inst> inst_pool;
        ObjectPool<IR::Block> block_pool;
        IR::Program prog{};
        prog.stage = Stage::Compute;
        prog.workgroup_size = {64, 1, 1};
        IR::Block* blk = block_pool.Create(inst_pool);
        IR::IREmitter ir(*blk);
        ir.Prologue();
        IR::U32 lane = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x40U)); // subgroup-uniform dynamic lane!
        IR::U32 lid = ir.LaneId();
        IR::U64 addr = ir.PackUint2x32(ir.CompositeConstruct(ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x10U)),
                                                             ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x14U))));
        IR::U32 gval = ir.LoadGlobal32(addr);
        IR::U32 shfl = ir.ShuffleIndex(ir.IAdd(lid, gval), lane, ir.Imm32(31U), ir.Imm32(0U));
        blk->PrependNewInst(blk->end(), IR::Opcode::WriteStorage32,
                            {ir.Imm32(0U), ir.Imm32(0U), shfl});
        ir.Epilogue();
        prog.blocks.push_back(blk);
        prog.post_order_blocks.push_back(blk);
        AddBlockNode(prog, blk);
        AddReturnNode(prog);
        prog.info.storage_buffers_descriptors.push_back(StorageBufferDescriptor{
            .cbuf_index = 0U,
            .cbuf_offset = 0x50U,
            .count = 1U,
            .is_written = true,
        });

        TestEnv env(Stage::Compute, {64, 1, 1});
        Optimization::CollectShaderInfoPass(env, prog);
        const u64 before_shfl = GetW90ShaderStats().cs_unif_shfl_w90.load();
        const u64 before_uvec4 = GetW90ShaderStats().cs_uvec4_w90.load();
        RuntimeInfo rt{};
        Backend::Bindings bindings{};
        const auto spv = Backend::SPIRV::EmitSPIRV(profile, rt, prog, bindings);
        const u64 after_shfl = GetW90ShaderStats().cs_unif_shfl_w90.load();
        const u64 after_uvec4 = GetW90ShaderStats().cs_uvec4_w90.load();
        assert(after_shfl > before_shfl);
        assert(after_uvec4 > before_uvec4);
        assert(CountOpcode(spv, spv::Op::OpGroupNonUniformShuffle) >= 2U);
        WriteSpv(out_dir, "w90_cs128_unif_shfl", spv);
        std::printf("[PASS] Pillar 4a: 64-thread CS Adreno750 woke cs_unif_shfl_w90 (+%llu) & cs_uvec4_w90 (+%llu)\n",
                    static_cast<unsigned long long>(after_shfl - before_shfl),
                    static_cast<unsigned long long>(after_uvec4 - before_uvec4));
    }
}

} // namespace

int main(int argc, char** argv) {
    assert(argc >= 2);
    const std::filesystem::path out_dir(argv[1]);
    assert(W90MeshPack2FixedEnabled());
    assert(W90FullscreenFuseEnabled());
    assert(W90CsUnifWakeEnabled());

    TestPillar1MeshPack2LdsGuardAndDeadAttr(out_dir);
    TestPillar2FullscreenHoistAndBlit(out_dir);
    TestPillar4ComputeShflAndUvec4(out_dir);

    std::printf("ALL_W90_BEYOND12M_TESTS_OK\n");
    return 0;
}
