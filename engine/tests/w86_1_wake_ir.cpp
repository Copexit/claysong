// SPDX-License-Identifier: GPL-3.0-or-later
// Wave 86.1 host unit test & SPIR-V emission fixture for woken B6/B7/B2 passes.
#include <array>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <vector>

#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/mma_layout.h"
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
    std::array<u32, 3> wg{16, 4, 1};
    explicit TestEnv(Stage st, std::array<u32, 3> workgroup = {16, 4, 1}) : wg(workgroup) {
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

Profile MakeProfile() {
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
    p.min_subgroup_size = 32U;
    p.max_subgroup_size = 64U;
    p.has_quad_broadcast = true;
    p.support_vote = true;
    p.support_subgroup_ballot = true;
    p.support_subgroup_arithmetic = true;
    p.support_subgroup_clustered = true;
    p.warp_size_potentially_larger_than_guest = false;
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

// 1. B6: Compute shader with MixesLoadedPointer WriteGlobal32 -> sparse_sink_stores > 0
void TestB6SparseSinkStores(const std::filesystem::path& out_dir) {
    Shader::Backend::SPIRV::graphics_table_loads = 1;
    ObjectPool<IR::Inst> inst_pool;
    IR::Block entry{inst_pool};
    IR::Program program{};
    program.stage = Stage::Compute;
    program.workgroup_size = {64U, 1U, 1U};
    program.blocks = {&entry};
    program.post_order_blocks = {&entry};
    AddBlockNode(program, &entry);
    AddReturnNode(program);

    IR::IREmitter ir(entry);
    const IR::U32 base_lo = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x110U));
    const IR::U32 base_hi = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x114U));
    const IR::U64 ptr_addr = ir.PackUint2x32(ir.CompositeConstruct(base_lo, base_hi));
    // Load pointer from global memory, then add offset so MixesLoadedPointer() is true.
    const IR::Value loaded_vec = ir.LoadGlobal64(ptr_addr);
    const IR::U32 loaded_lo{ir.CompositeExtract(loaded_vec, 0)};
    const IR::U32 loaded_hi{ir.CompositeExtract(loaded_vec, 1)};
    const IR::U32 tid{ir.CompositeExtract(ir.LocalInvocationId(), 0)};
    const IR::U32 off = ir.ShiftLeftLogical(tid, ir.Imm32(2U));
    const IR::U32 dst_lo = ir.IAdd(loaded_lo, off);
    const IR::U64 dst_addr = ir.PackUint2x32(ir.CompositeConstruct(dst_lo, loaded_hi));
    ir.WriteGlobal32(dst_addr, tid);
    ir.Epilogue();

    TestEnv env(Stage::Compute, {64, 1, 1});
    HostTranslateInfo hti{};
    hti.ApplyDescriptorLimitPolicy();
    hti.support_sparse_bda = true;
    hti.support_sparse_bda_compute = true;
    hti.min_ssbo_alignment = 16U;

    const u64 before = Shader::GetW86S3Stats().sparse_sink_stores.load(std::memory_order_relaxed);
    Optimization::GlobalMemoryToStorageBufferPass(env, program, hti);
    Optimization::CollectShaderInfoPass(env, program);
    RuntimeInfo rti{};
    Backend::Bindings bindings{};
    const auto spv = Backend::SPIRV::EmitSPIRV(MakeProfile(), rti, program, bindings);
    const u64 after = Shader::GetW86S3Stats().sparse_sink_stores.load(std::memory_order_relaxed);
    WriteSpv(out_dir / "b6_sparse_sink.spv", spv);
    std::printf("B6 sparse_sink_stores delta=%llu\n", (unsigned long long)(after - before));
    if (after <= before) {
        throw std::runtime_error("B6 FAIL: sparse_sink_stores did not increment");
    }
}

// 2. B7: 2D Compute (16x4x1) + Fragment quad-aligned dynamic ShuffleIndex -> shfl_quad_bcast >= 2
void TestB7QuadBroadcast(const std::filesystem::path& out_dir) {
    const u64 before = Shader::GetW86S3Stats().shfl_quad_bcast.load(std::memory_order_relaxed);

    // 2a. 2D Compute shader (workgroup_size = {16, 4, 1})
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block entry{inst_pool};
        IR::Program program{};
        program.stage = Stage::Compute;
        program.workgroup_size = {16U, 4U, 1U};
        program.blocks = {&entry};
        program.post_order_blocks = {&entry};
        AddBlockNode(program, &entry);
        AddReturnNode(program);

        IR::IREmitter ir(entry);
        const IR::U32 val = ir.IAdd(ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x20U)), ir.LaneId());
        const IR::U32 lane = ir.LaneId();
        const IR::U32 qbase = ir.BitwiseAnd(lane, ir.Imm32(28U));
        const IR::U32 dyn = ir.BitwiseAnd(val, ir.Imm32(3U));
        const IR::U32 idx = ir.BitwiseOr(qbase, dyn);
        const IR::U32 shfl = ir.ShuffleIndex(val, idx, ir.Imm32(31U), ir.Imm32(0U));
        const IR::U32 base_lo = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x110U));
        const IR::U32 base_hi = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x114U));
        const IR::U64 addr = ir.PackUint2x32(ir.CompositeConstruct(base_lo, base_hi));
        ir.WriteGlobal32(addr, shfl);
        ir.Epilogue();

        TestEnv env(Stage::Compute, {16, 4, 1});
        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rti{};
        Backend::Bindings bindings{};
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeProfile(), rti, program, bindings);
        WriteSpv(out_dir / "b7_quad_cs2d.spv", spv);
    }

    // 2b. Fragment shader
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block entry{inst_pool};
        IR::Program program{};
        program.stage = Stage::Fragment;
        program.blocks = {&entry};
        program.post_order_blocks = {&entry};
        AddBlockNode(program, &entry);
        AddReturnNode(program);

        IR::IREmitter ir(entry);
        const IR::U32 val = ir.IAdd(ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x20U)), ir.LaneId());
        const IR::U32 lane = ir.LaneId();
        const IR::U32 qbase = ir.BitwiseAnd(lane, ir.Imm32(28U));
        const IR::U32 dyn = ir.BitwiseAnd(val, ir.Imm32(3U));
        const IR::U32 idx = ir.BitwiseOr(qbase, dyn);
        const IR::U32 shfl = ir.ShuffleIndex(val, idx, ir.Imm32(31U), ir.Imm32(0U));
        ir.SetFragColor(0, 0, ir.BitCast<IR::F32>(shfl));
        ir.Epilogue();

        TestEnv env(Stage::Fragment, {1, 1, 1});
        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rti{};
        Backend::Bindings bindings{};
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeProfile(), rti, program, bindings);
        WriteSpv(out_dir / "b7_quad_fs.spv", spv);
    }

    const u64 after = Shader::GetW86S3Stats().shfl_quad_bcast.load(std::memory_order_relaxed);
    std::printf("B7 shfl_quad_bcast delta=%llu\n", (unsigned long long)(after - before));
    if (after - before < 2U) {
        throw std::runtime_error("B7 FAIL: shfl_quad_bcast did not fire for both 2D CS and FS");
    }
}

// 3. B2: fs_phi_peeled, fs_postloop_hoisted, fs_diamond_tex_pref
void TestB2FragmentPasses(const std::filesystem::path& out_dir) {
    // 3a. PeelLoopInvariantPhisPass on 2-node loop-invariant Phi SCC
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block b0{inst_pool}, b1{inst_pool}, b2{inst_pool};
        b0.AddBranch(&b1);
        b1.AddBranch(&b2);
        b2.AddBranch(&b1);
        IR::Program program{};
        program.stage = Stage::Fragment;
        program.blocks = {&b0, &b1, &b2};

        IR::IREmitter ir0(b0);
        const IR::F32 v_init = ir0.GetAttribute(IR::Attribute::Generic0X);
        auto phi1 = b1.PrependNewInst(b1.begin(), IR::Opcode::Phi);
        phi1->SetFlags(IR::Type::F32);
        auto phi2 = b2.PrependNewInst(b2.begin(), IR::Opcode::Phi);
        phi2->SetFlags(IR::Type::F32);
        phi1->AddPhiOperand(&b0, v_init);
        phi1->AddPhiOperand(&b2, IR::Value{&*phi2});
        phi2->AddPhiOperand(&b1, IR::Value{&*phi1});
        IR::IREmitter ir2(b2);
        ir2.SetFragColor(0, 0, IR::F32{IR::Value{&*phi2}});

        const u64 before = Shader::GetW86S2Stats().fs_phi_peeled.load(std::memory_order_relaxed);
        Optimization::PeelLoopInvariantPhisPass(program);
        const u64 after = Shader::GetW86S2Stats().fs_phi_peeled.load(std::memory_order_relaxed);
        std::printf("B2 fs_phi_peeled delta=%llu\n", (unsigned long long)(after - before));
        if (after - before < 2U) {
            throw std::runtime_error("B2 FAIL: fs_phi_peeled did not peel 2-node Phi SCC");
        }
    }

    // 3b. HoistPostLoopInvariantImplicitSamplesPass with >=32-inst loop + post-loop CompositeConstructF32x2
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block pre{inst_pool}, hdr{inst_pool}, body{inst_pool}, cont{inst_pool}, merge{inst_pool};
        pre.AddBranch(&hdr);
        hdr.AddBranch(&body);
        body.AddBranch(&cont);
        cont.AddBranch(&hdr);
        cont.AddBranch(&merge);
        IR::Program program{};
        program.stage = Stage::Fragment;
        program.blocks = {&pre, &hdr, &body, &cont, &merge};
        program.post_order_blocks = {&merge, &cont, &body, &hdr, &pre};

        IR::IREmitter ir_pre(pre);
        const IR::F32 u = ir_pre.GetAttribute(IR::Attribute::Generic0X);
        const IR::F32 v = ir_pre.GetAttribute(IR::Attribute::Generic0Y);
        const IR::U32 cnt = ir_pre.GetCbuf(ir_pre.Imm32(0U), ir_pre.Imm32(0x10U));

        IR::IREmitter ir_body(body);
        IR::F32 acc = u;
        for (int i = 0; i < 34; ++i) {
            acc = ir_body.FPAdd(acc, v);
        }
        IR::IREmitter ir_cont(cont);
        const IR::U1 keep_loop = ir_cont.ConditionRef(ir_cont.INotEqual(cnt, ir_cont.Imm32(0U)));

        IR::IREmitter ir_merge(merge);
        const IR::Value uv = ir_merge.CompositeConstruct(u, v);
        IR::TextureInstInfo tinfo{};
        tinfo.type.Assign(TextureType::Color2D);
        const IR::Value samp = ir_merge.ImageSampleImplicitLod(
            ir_merge.Imm32(0U), uv, IR::F32{}, IR::Value{}, IR::F32{}, tinfo);
        ir_merge.SetFragColor(0, 0, ir_merge.FPAdd(IR::F32{ir_merge.CompositeExtract(samp, 0)}, acc));
        ir_merge.Epilogue();

        AddBlockNode(program, &pre);
        AddBlockNode(program, &hdr);
        {
            IR::AbstractSyntaxNode n{};
            n.type = IR::AbstractSyntaxNode::Type::Loop;
            n.data.loop = {&body, &cont, &merge};
            program.syntax_list.push_back(n);
        }
        AddBlockNode(program, &body);
        AddBlockNode(program, &cont);
        {
            IR::AbstractSyntaxNode n{};
            n.type = IR::AbstractSyntaxNode::Type::Repeat;
            n.data.repeat = {keep_loop, &hdr, &merge};
            program.syntax_list.push_back(n);
        }
        AddBlockNode(program, &merge);
        AddReturnNode(program);

        TestEnv env(Stage::Fragment, {1, 1, 1});
        HostTranslateInfo hti{};
        hti.ApplyDescriptorLimitPolicy();
        Optimization::TexturePass(env, program, hti);

        const u64 before = Shader::GetW86S2Stats().fs_postloop_hoisted.load(std::memory_order_relaxed);
        Optimization::HoistPostLoopInvariantImplicitSamplesPass(program);
        const u64 after = Shader::GetW86S2Stats().fs_postloop_hoisted.load(std::memory_order_relaxed);
        std::printf("B2 fs_postloop_hoisted delta=%llu\n", (unsigned long long)(after - before));
        if (after <= before) {
            throw std::runtime_error("B2 FAIL: fs_postloop_hoisted did not hoist post-loop sample");
        }

        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rti{};
        Backend::Bindings bindings{};
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeProfile(), rti, program, bindings);
        WriteSpv(out_dir / "b2_postloop_hoist.spv", spv);
    }

    // 3c. HoistFragmentDirectUvSamplesPass across non-cbuf If-diamond with GetCbufU32 handle
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block entry{inst_pool}, then_b{inst_pool}, merge{inst_pool};
        entry.AddBranch(&then_b);
        entry.AddBranch(&merge);
        then_b.AddBranch(&merge);
        IR::Program program{};
        program.stage = Stage::Fragment;
        program.blocks = {&entry, &then_b, &merge};
        program.post_order_blocks = {&merge, &then_b, &entry};

        IR::IREmitter ir_e(entry);
        const IR::F32 attr_c = ir_e.GetAttribute(IR::Attribute::Generic1X);
        const IR::U1 cond = ir_e.ConditionRef(ir_e.FPGreaterThan(attr_c, ir_e.Imm32(0.0f)));

        IR::IREmitter ir_t(then_b);
        const IR::F32 extra = ir_t.FPMul(attr_c, ir_t.Imm32(2.0f));
        (void)extra;

        IR::IREmitter ir_m(merge);
        const IR::U32 handle = ir_m.GetCbuf(ir_m.Imm32(2U), ir_m.Imm32(0x10U));
        const IR::F32 u = ir_m.GetAttribute(IR::Attribute::Generic0X);
        const IR::F32 v = ir_m.GetAttribute(IR::Attribute::Generic0Y);
        const IR::Value uv = ir_m.CompositeConstruct(u, v);
        IR::TextureInstInfo tinfo{};
        tinfo.type.Assign(TextureType::Color2D);
        const IR::Value samp = ir_m.ImageSampleImplicitLod(
            handle, uv, IR::F32{}, IR::Value{}, IR::F32{}, tinfo);
        ir_m.SetFragColor(0, 0, IR::F32{ir_m.CompositeExtract(samp, 0)});
        ir_m.Epilogue();

        AddBlockNode(program, &entry);
        {
            IR::AbstractSyntaxNode n{};
            n.type = IR::AbstractSyntaxNode::Type::If;
            n.data.if_node = {cond, &then_b, &merge};
            program.syntax_list.push_back(n);
        }
        AddBlockNode(program, &then_b);
        {
            IR::AbstractSyntaxNode n{};
            n.type = IR::AbstractSyntaxNode::Type::EndIf;
            n.data.end_if.merge = &merge;
            program.syntax_list.push_back(n);
        }
        AddBlockNode(program, &merge);
        AddReturnNode(program);

        TestEnv env(Stage::Fragment, {1, 1, 1});
        HostTranslateInfo hti{};
        hti.ApplyDescriptorLimitPolicy();
        Optimization::TexturePass(env, program, hti);

        const u64 before = Shader::GetW86S2Stats().fs_diamond_tex_pref.load(std::memory_order_relaxed);
        Optimization::HoistFragmentDirectUvSamplesPass(program);
        const u64 after = Shader::GetW86S2Stats().fs_diamond_tex_pref.load(std::memory_order_relaxed);
        std::printf("B2 fs_diamond_tex_pref delta=%llu\n", (unsigned long long)(after - before));
        if (after <= before) {
            throw std::runtime_error("B2 FAIL: fs_diamond_tex_pref did not hoist post-diamond sample");
        }

        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rti{};
        Backend::Bindings bindings{};
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeProfile(), rti, program, bindings);
        WriteSpv(out_dir / "b2_diamond_tex_pref.spv", spv);
    }
}

void TestW87Expansions(const std::filesystem::path& out_dir) {
    // 1) W87 B7: Compute shader with LaneId^1, LaneId^8, BitFieldInsert(LaneId, sub, 0, 2),
    //    and segmented 4-lane quad SHFL.IDX(val, sub, 3, 28) -> zero shfl_lds_dyn, >=4 shfl_quad_bcast.
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block entry{inst_pool};
        IR::Program program{};
        program.stage = Stage::Compute;
        program.workgroup_size = {8, 8, 1};
        program.blocks = {&entry};
        program.post_order_blocks = {&entry};
        IR::IREmitter ir(entry);
        const IR::U32 lid = ir.LaneId();
        const IR::U32 val = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x20U));
        const IR::U32 sub = ir.BitwiseAnd(ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x24U)), ir.Imm32(3U));
        const IR::U32 s1 = ir.ShuffleIndex(val, ir.BitwiseXor(lid, ir.Imm32(1U)), ir.Imm32(31U), ir.Imm32(0U));
        const IR::U32 s2 = ir.ShuffleIndex(s1, ir.BitwiseXor(lid, ir.Imm32(8U)), ir.Imm32(31U), ir.Imm32(0U));
        const IR::U32 bfi_lane = ir.BitFieldInsert(lid, sub, ir.Imm32(0U), ir.Imm32(2U));
        const IR::U32 s3 = ir.ShuffleIndex(s2, bfi_lane, ir.Imm32(31U), ir.Imm32(0U));
        const IR::U32 s4 = ir.ShuffleIndex(s3, sub, ir.Imm32(3U), ir.Imm32(28U));
        const IR::U32 base_lo = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x110U));
        const IR::U32 base_hi = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x114U));
        const IR::U64 addr = ir.PackUint2x32(ir.CompositeConstruct(base_lo, base_hi));
        ir.WriteGlobal32(addr, s4);
        ir.Epilogue();

        AddBlockNode(program, &entry);
        AddReturnNode(program);

        TestEnv env(Stage::Compute, {8, 8, 1});
        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rti{};
        Backend::Bindings bindings{};
        const u64 qb_before = Shader::GetW86S3Stats().shfl_quad_bcast.load(std::memory_order_relaxed);
        const u64 lds_before = Shader::GetW86S3Stats().shfl_lds_dyn.load(std::memory_order_relaxed);
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeProfile(), rti, program, bindings);
        const u64 qb_after = Shader::GetW86S3Stats().shfl_quad_bcast.load(std::memory_order_relaxed);
        const u64 lds_after = Shader::GetW86S3Stats().shfl_lds_dyn.load(std::memory_order_relaxed);
        std::printf("W87 B7 xor+bfi+seg shfl_quad_bcast delta=%llu shfl_lds_dyn delta=%llu\n",
                    (unsigned long long)(qb_after - qb_before),
                    (unsigned long long)(lds_after - lds_before));
        if (qb_after - qb_before < 4U || lds_after != lds_before) {
            throw std::runtime_error("W87 B7 FAIL: expected >=4 subgroup lowers and 0 LDS fallbacks");
        }
        WriteSpv(out_dir / "w87_b7_xor_shfl.spv", spv);
    }

    // 2) W87 B2: Fragment shader with SelectF32-wrapped invariant loop Phi + post-loop FPFma32(GetAttribute) sample
    {
        ObjectPool<IR::Inst> inst_pool;
        IR::Block pre{inst_pool}, hdr{inst_pool}, body{inst_pool}, cont{inst_pool}, merge{inst_pool};
        pre.AddBranch(&hdr);
        hdr.AddBranch(&body);
        body.AddBranch(&cont);
        cont.AddBranch(&hdr);
        cont.AddBranch(&merge);
        IR::Program program{};
        program.stage = Stage::Fragment;
        program.blocks = {&pre, &hdr, &body, &cont, &merge};
        program.post_order_blocks = {&merge, &cont, &body, &hdr, &pre};

        IR::IREmitter ir_pre(pre);
        const IR::F32 v_init = ir_pre.BitCast<IR::F32>(ir_pre.GetCbuf(ir_pre.Imm32(0U), ir_pre.Imm32(0x10U)));
        const IR::U32 c_n = ir_pre.GetCbuf(ir_pre.Imm32(0U), ir_pre.Imm32(0x14U));

        auto phi_i = hdr.PrependNewInst(hdr.begin(), IR::Opcode::Phi);
        phi_i->SetFlags(IR::Type::U32);
        auto phi_v = hdr.PrependNewInst(hdr.begin(), IR::Opcode::Phi);
        phi_v->SetFlags(IR::Type::F32);
        phi_i->AddPhiOperand(&pre, IR::Value{0U});
        phi_v->AddPhiOperand(&pre, v_init);

        IR::IREmitter ir_body(body);
        const IR::U1 pick = ir_body.IEqual(IR::U32{IR::Value{&*phi_i}}, ir_body.Imm32(0U));
        const IR::F32 v_sel = IR::F32{ir_body.Select(pick, IR::F32{IR::Value{&*phi_v}}, v_init)};
        IR::U32 acc = ir_body.IAdd(IR::U32{IR::Value{&*phi_i}}, ir_body.Imm32(1U));
        for (int k = 0; k < 10; ++k) {
            acc = ir_body.IAdd(acc, ir_body.Imm32(1U));
        }
        IR::IREmitter ir_cont(cont);
        phi_i->AddPhiOperand(&cont, acc);
        phi_v->AddPhiOperand(&cont, v_sel);
        const IR::U1 cond = ir_cont.ILessThan(acc, c_n, false);

        IR::IREmitter ir_m(merge);
        const IR::F32 attr_u = ir_m.GetAttribute(IR::Attribute::Generic0X);
        const IR::F32 attr_v = ir_m.GetAttribute(IR::Attribute::Generic0Y);
        const IR::F32 scale = ir_m.BitCast<IR::F32>(ir_m.GetCbuf(ir_m.Imm32(0U), ir_m.Imm32(0x18U)));
        const IR::F32 bias = ir_m.BitCast<IR::F32>(ir_m.GetCbuf(ir_m.Imm32(0U), ir_m.Imm32(0x1CU)));
        const IR::F32 u_xform = ir_m.FPFma(attr_u, scale, bias);
        const IR::F32 v_xform = ir_m.FPFma(attr_v, scale, bias);
        const IR::Value uv = ir_m.CompositeConstruct(u_xform, v_xform);
        const IR::U32 handle = ir_m.GetCbuf(ir_m.Imm32(0U), ir_m.Imm32(0x20U));
        IR::TextureInstInfo tinfo{};
        tinfo.type.Assign(TextureType::Color2D);
        const IR::Value samp = ir_m.ImageSampleImplicitLod(
            handle, uv, IR::F32{}, IR::Value{}, IR::F32{}, tinfo);
        const IR::F32 out_r = ir_m.FPAdd(IR::F32{ir_m.CompositeExtract(samp, 0)}, IR::F32{IR::Value{&*phi_v}});
        ir_m.SetFragColor(0, 0, out_r);
        ir_m.Epilogue();

        AddBlockNode(program, &pre);
        AddBlockNode(program, &hdr);
        {
            IR::AbstractSyntaxNode n{};
            n.type = IR::AbstractSyntaxNode::Type::Loop;
            n.data.loop = {&body, &cont, &merge};
            program.syntax_list.push_back(n);
        }
        AddBlockNode(program, &body);
        AddBlockNode(program, &cont);
        {
            IR::AbstractSyntaxNode n{};
            n.type = IR::AbstractSyntaxNode::Type::Repeat;
            n.data.repeat = {cond, &hdr, &merge};
            program.syntax_list.push_back(n);
        }
        AddBlockNode(program, &merge);
        AddReturnNode(program);

        TestEnv env(Stage::Fragment, {1, 1, 1});
        HostTranslateInfo hti{};
        hti.ApplyDescriptorLimitPolicy();
        Optimization::TexturePass(env, program, hti);

        const u64 peel_before = Shader::GetW86S2Stats().fs_phi_peeled.load(std::memory_order_relaxed);
        Optimization::PeelLoopInvariantPhisPass(program);
        const u64 peel_after = Shader::GetW86S2Stats().fs_phi_peeled.load(std::memory_order_relaxed);

        const u64 hoist_before = Shader::GetW86S2Stats().fs_postloop_hoisted.load(std::memory_order_relaxed);
        Optimization::HoistPostLoopInvariantImplicitSamplesPass(program);
        const u64 hoist_after = Shader::GetW86S2Stats().fs_postloop_hoisted.load(std::memory_order_relaxed);

        std::printf("W87 B2 select_phi_peeled delta=%llu fma_postloop_hoisted delta=%llu\n",
                    (unsigned long long)(peel_after - peel_before),
                    (unsigned long long)(hoist_after - hoist_before));
        if (peel_after <= peel_before) {
            throw std::runtime_error("W87 B2 FAIL: Select-wrapped invariant Phi was not peeled");
        }
        if (hoist_after <= hoist_before) {
            throw std::runtime_error("W87 B2 FAIL: FPFma32(GetAttribute) post-loop sample was not hoisted");
        }

        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rti{};
        Backend::Bindings bindings{};
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeProfile(), rti, program, bindings);
        WriteSpv(out_dir / "w87_b2_select_fma.spv", spv);
    }
}

} // namespace

int main(int argc, char** argv) {
    try {
        if (argc < 2) {
            std::fprintf(stderr, "Usage: %s <out_dir>\n", argv[0]);
            return 2;
        }
        const std::filesystem::path out_dir(argv[1]);
        TestB6SparseSinkStores(out_dir);
        TestB7QuadBroadcast(out_dir);
        TestB2FragmentPasses(out_dir);
        TestW87Expansions(out_dir);
        std::printf("ALL_W86_1_WAKE_TESTS_OK\n");
        return 0;
    } catch (const std::exception& e) {
        std::fprintf(stderr, "ERROR: %s\n", e.what());
        return 1;
    }
}
