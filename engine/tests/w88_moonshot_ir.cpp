// SPDX-License-Identifier: GPL-3.0-or-later
// Wave 88 host unit test & SPIR-V emission fixture for all shader-IR pillars.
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

// 1. Pillar 1a: Guarded loop `if (count > 0) { loop { ... >=200 insts ... } } join_blk`
void TestGuardedLoopOpt(const std::filesystem::path& out_dir) {
    ObjectPool<IR::Inst> inst_pool;
    IR::Block guard_blk{inst_pool};
    IR::Block loop_pre{inst_pool};
    IR::Block loop_body{inst_pool};
    IR::Block loop_merge{inst_pool};
    IR::Block join_blk{inst_pool};

    guard_blk.AddBranch(&loop_pre);
    guard_blk.AddBranch(&join_blk);
    loop_pre.AddBranch(&loop_body);
    loop_body.AddBranch(&loop_pre);
    loop_body.AddBranch(&loop_merge);
    loop_merge.AddBranch(&join_blk);

    IR::Program program{};
    program.stage = Stage::Fragment;
    program.blocks = {&guard_blk, &loop_pre, &loop_body, &loop_merge, &join_blk};
    program.post_order_blocks = {&join_blk, &loop_merge, &loop_body, &loop_pre, &guard_blk};

    IR::IREmitter gir(guard_blk);
    const IR::U32 count = gir.GetCbuf(gir.Imm32(0U), gir.Imm32(0x10U));
    const IR::U1 cond = gir.IGreaterThan(count, gir.Imm32(0U), false);
    const IR::F32 u = gir.GetAttribute(IR::Attribute::Generic0X);
    const IR::F32 v = gir.GetAttribute(IR::Attribute::Generic0Y);
    // Pre-loop cbuf + pure ALU used ONLY in join_blk (should be sunk into join_blk!)
    const IR::F32 post_c0 = gir.BitCast<IR::F32>(gir.GetCbuf(gir.Imm32(0U), gir.Imm32(0x40U)));
    const IR::F32 post_c1 = gir.BitCast<IR::F32>(gir.GetCbuf(gir.Imm32(0U), gir.Imm32(0x44U)));
    const IR::F32 post_sum = gir.FPAdd(post_c0, post_c1);

    auto phi_i = loop_pre.PrependNewInst(loop_pre.begin(), IR::Opcode::Phi);
    phi_i->SetFlags(IR::Type::U32);
    auto phi_acc = loop_pre.PrependNewInst(loop_pre.begin(), IR::Opcode::Phi);
    phi_acc->SetFlags(IR::Type::F32);
    IR::IREmitter lir(loop_body);
    IR::F32 acc{IR::Value{&*phi_acc}};
    // Pad >= 200 insts so PostLoopSinkPass activates
    for (u32 k = 0; k < 210U; ++k) {
        acc = lir.FPAdd(acc, lir.Imm32(0.01f));
    }
    const IR::U32 next_i = lir.IAdd(IR::U32{IR::Value{&*phi_i}}, lir.Imm32(1U));
    const IR::U1 keep_going = lir.ILessThan(next_i, count, false);
    phi_i->AddPhiOperand(&guard_blk, lir.Imm32(0U));
    phi_i->AddPhiOperand(&loop_body, next_i);
    phi_acc->AddPhiOperand(&guard_blk, lir.Imm32(0.0f));
    phi_acc->AddPhiOperand(&loop_body, acc);

    // loop_merge is empty trampoline -> join_blk
    auto jphi = join_blk.PrependNewInst(join_blk.begin(), IR::Opcode::Phi);
    jphi->SetFlags(IR::Type::F32);
    jphi->AddPhiOperand(&guard_blk, IR::Value{0.0f});
    jphi->AddPhiOperand(&loop_merge, acc);
    IR::IREmitter jir(join_blk);
    IR::TextureInstInfo tinfo{};
    tinfo.type.Assign(TextureType::Color2D);
    const IR::Value coords = jir.CompositeConstruct(u, v);
    const IR::Value tex =
        jir.ImageSampleImplicitLod(jir.Imm32(0U), coords, IR::F32{}, IR::Value{}, IR::F32{}, tinfo);
    const IR::F32 tex_r{jir.CompositeExtract(tex, 0U)};
    const IR::F32 out_r = jir.FPAdd(jir.FPAdd(IR::F32{IR::Value{&*jphi}}, tex_r), post_sum);
    jir.SetFragColor(0U, 0U, out_r);
    jir.SetFragColor(0U, 1U, out_r);
    jir.SetFragColor(0U, 2U, out_r);
    jir.SetFragColor(0U, 3U, jir.Imm32(1.0f));
    jir.Epilogue();

    AddBlockNode(program, &guard_blk);
    {
        IR::AbstractSyntaxNode n{};
        n.type = IR::AbstractSyntaxNode::Type::If;
        n.data.if_node.cond = cond;
        n.data.if_node.body = &loop_pre;
        n.data.if_node.merge = &join_blk;
        program.syntax_list.push_back(n);
    }
    AddBlockNode(program, &loop_pre);
    {
        IR::AbstractSyntaxNode n{};
        n.type = IR::AbstractSyntaxNode::Type::Loop;
        n.data.loop.body = &loop_body;
        n.data.loop.continue_block = &loop_body;
        n.data.loop.merge = &loop_merge;
        program.syntax_list.push_back(n);
    }
    AddBlockNode(program, &loop_body);
    {
        IR::AbstractSyntaxNode n{};
        n.type = IR::AbstractSyntaxNode::Type::Repeat;
        n.data.repeat.cond = keep_going;
        n.data.repeat.loop_header = &loop_pre;
        n.data.repeat.merge = &loop_merge;
        program.syntax_list.push_back(n);
    }
    AddBlockNode(program, &loop_merge);
    {
        IR::AbstractSyntaxNode n{};
        n.type = IR::AbstractSyntaxNode::Type::EndIf;
        n.data.end_if.merge = &join_blk;
        program.syntax_list.push_back(n);
    }
    AddBlockNode(program, &join_blk);
    AddReturnNode(program);

    TestEnv env(Stage::Fragment, {1, 1, 1});
    HostTranslateInfo hti{};
    hti.ApplyDescriptorLimitPolicy();
    Optimization::TexturePass(env, program, hti);

    const u64 before_hoist = Shader::GetW88Stats().guarded_hoist.load();
    const u64 before_sunk = Shader::GetW88Stats().guarded_sunk.load();
    Optimization::HoistPostLoopInvariantImplicitSamplesPass(program);
    Optimization::PostLoopSinkPass(program);
    const u64 after_hoist = Shader::GetW88Stats().guarded_hoist.load();
    const u64 after_sunk = Shader::GetW88Stats().guarded_sunk.load();
    if (after_hoist <= before_hoist || after_sunk <= before_sunk) {
        throw std::runtime_error("Expected guarded_hoist > 0 and guarded_sunk > 0");
    }

    Optimization::CollectShaderInfoPass(env, program);
    RuntimeInfo rt{};
    rt.color_output_types.fill(AttributeType::Float);
    rt.generic_input_types.fill(AttributeType::Float);
    Backend::Bindings bindings{};
    const auto spv = Backend::SPIRV::EmitSPIRV(MakeWave64Profile(), rt, program, bindings);
    WriteSpv(out_dir / "w88_guarded_loop.spv", spv);
    std::cout << "TEST1_GUARDED_LOOP_OK hoist=" << (after_hoist - before_hoist)
              << " sunk=" << (after_sunk - before_sunk) << "\n";
}

// 2. Pillar 1b: Perspective-UV slice hoist + Same-cond If diamond merge
void TestPerspUvAndSameCond(const std::filesystem::path& out_dir) {
    ObjectPool<IR::Inst> inst_pool;
    IR::Block entry{inst_pool};
    IR::Block body1{inst_pool};
    IR::Block merge1{inst_pool};
    IR::Block body2{inst_pool};
    IR::Block merge2{inst_pool};

    entry.AddBranch(&body1);
    entry.AddBranch(&merge1);
    body1.AddBranch(&merge1);
    merge1.AddBranch(&body2);
    merge1.AddBranch(&merge2);
    body2.AddBranch(&merge2);

    IR::Program program{};
    program.stage = Stage::Fragment;
    program.blocks = {&entry, &body1, &merge1, &body2, &merge2};
    program.post_order_blocks = {&merge2, &body2, &merge1, &body1, &entry};

    IR::IREmitter eir(entry);
    const IR::F32 pos_w = eir.GetAttribute(IR::Attribute::PositionW);
    const IR::F32 inv_w = eir.FPRecip(pos_w);
    const IR::F32 u_raw = eir.GetAttribute(IR::Attribute::Generic0X);
    const IR::F32 v_raw = eir.GetAttribute(IR::Attribute::Generic0Y);
    const IR::F32 pad = eir.BitCast<IR::F32>(eir.GetCbuf(eir.Imm32(0U), eir.Imm32(0x10U)));
    const IR::F32 u = eir.FPMul(u_raw, inv_w);
    const IR::F32 v = eir.FPMul(v_raw, inv_w);
    IR::TextureInstInfo tinfo{};
    tinfo.type.Assign(TextureType::Color2D);
    const IR::Value tex = eir.ImageSampleImplicitLod(
        eir.Imm32(0U), eir.CompositeConstruct(u, v), IR::F32{}, IR::Value{}, IR::F32{}, tinfo);
    const IR::F32 r{eir.CompositeExtract(tex, 0U)};
    const IR::U1 cond = eir.FPGreaterThan(r, eir.Imm32(0.01f));

    IR::IREmitter b1(body1);
    const IR::F32 rcp_r = b1.FPRecip(r);

    auto p1 = merge1.PrependNewInst(merge1.begin(), IR::Opcode::Phi);
    p1->SetFlags(IR::Type::F32);
    p1->AddPhiOperand(&body1, rcp_r);
    p1->AddPhiOperand(&entry, IR::Value{1.0f});

    IR::IREmitter b2(body2);
    const IR::F32 log_r = b2.FPLog2(IR::F32{IR::Value{&*p1}});

    auto p2 = merge2.PrependNewInst(merge2.begin(), IR::Opcode::Phi);
    p2->SetFlags(IR::Type::F32);
    p2->AddPhiOperand(&body2, log_r);
    p2->AddPhiOperand(&merge1, IR::Value{0.0f});
    IR::IREmitter m2(merge2);
    const IR::F32 res = m2.FPAdd(IR::F32{IR::Value{&*p2}}, pad);
    m2.SetFragColor(0U, 0U, res);
    m2.SetFragColor(0U, 1U, res);
    m2.SetFragColor(0U, 2U, res);
    m2.SetFragColor(0U, 3U, m2.Imm32(1.0f));
    m2.Epilogue();

    AddBlockNode(program, &entry);
    {
        IR::AbstractSyntaxNode n{};
        n.type = IR::AbstractSyntaxNode::Type::If;
        n.data.if_node.cond = cond;
        n.data.if_node.body = &body1;
        n.data.if_node.merge = &merge1;
        program.syntax_list.push_back(n);
    }
    AddBlockNode(program, &body1);
    {
        IR::AbstractSyntaxNode n{};
        n.type = IR::AbstractSyntaxNode::Type::EndIf;
        n.data.end_if.merge = &merge1;
        program.syntax_list.push_back(n);
    }
    AddBlockNode(program, &merge1);
    {
        IR::AbstractSyntaxNode n{};
        n.type = IR::AbstractSyntaxNode::Type::If;
        n.data.if_node.cond = cond;
        n.data.if_node.body = &body2;
        n.data.if_node.merge = &merge2;
        program.syntax_list.push_back(n);
    }
    AddBlockNode(program, &body2);
    {
        IR::AbstractSyntaxNode n{};
        n.type = IR::AbstractSyntaxNode::Type::EndIf;
        n.data.end_if.merge = &merge2;
        program.syntax_list.push_back(n);
    }
    AddBlockNode(program, &merge2);
    AddReturnNode(program);

    TestEnv env(Stage::Fragment, {1, 1, 1});
    HostTranslateInfo hti{};
    hti.ApplyDescriptorLimitPolicy();
    Optimization::TexturePass(env, program, hti);

    const u64 before_persp = Shader::GetW88Stats().persp_pref.load();
    const u64 before_merged = Shader::GetW88Stats().same_cond_merged.load();
    Optimization::HoistFragmentDirectUvSamplesPass(program);
    Optimization::MergeSameCondIfPass(program);
    const u64 after_persp = Shader::GetW88Stats().persp_pref.load();
    const u64 after_merged = Shader::GetW88Stats().same_cond_merged.load();
    if (after_persp <= before_persp || after_merged <= before_merged) {
        throw std::runtime_error("Expected persp_pref > 0 and same_cond_merged > 0");
    }

    Optimization::CollectShaderInfoPass(env, program);
    RuntimeInfo rt{};
    rt.color_output_types.fill(AttributeType::Float);
    rt.generic_input_types.fill(AttributeType::Float);
    Backend::Bindings bindings{};
    const auto spv = Backend::SPIRV::EmitSPIRV(MakeWave64Profile(), rt, program, bindings);
    WriteSpv(out_dir / "w88_persp_same_cond.spv", spv);
    std::cout << "TEST2_PERSP_SAME_COND_OK persp=" << (after_persp - before_persp)
              << " merged=" << (after_merged - before_merged) << "\n";
}

// 3. Pillar 2: Safe Fragment + Compute FP16 RelaxedPrecision
void TestSafeFp16Relaxed(const std::filesystem::path& out_dir) {
    // 3a: Fragment shader with FPRecip32 (forward-strict) + FPSaturate32 + BitCast/SelectU32 (relaxed)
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
        const IR::F32 c = ir.BitCast<IR::F32>(ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x10U)));
        const IR::F32 inv = ir.FPRecip(c);
        const IR::F32 ggx = ir.FPMul(inv, inv); // must stay FP32 (strict_forward)
        const IR::F32 sat = ir.FPSaturate(ggx); // clamp barrier -> consumers can relax!
        const IR::F32 one_minus = ir.FPAdd(ir.Imm32(1.0f), ir.FPNeg(sat));
        const IR::F32 fresnel = ir.FPMul(one_minus, one_minus);
        const IR::U32 bits = ir.BitCast<IR::U32>(fresnel);
        const IR::U1 flag = ir.FPGreaterThan(c, ir.Imm32(0.5f));
        const IR::U32 sel{ir.Select(flag, bits, ir.BitCast<IR::U32>(sat))};
        const IR::F32 out_f = ir.FPAdd(ir.BitCast<IR::F32>(sel), ir.Imm32(0.25f));
        ir.SetFragColor(0U, 0U, out_f);
        ir.SetFragColor(0U, 1U, out_f);
        ir.SetFragColor(0U, 2U, out_f);
        ir.SetFragColor(0U, 3U, ir.Imm32(1.0f));
        ir.Epilogue();

        TestEnv env(Stage::Fragment, {1, 1, 1});
        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rt{};
        rt.color_output_types.fill(AttributeType::Float);
        Backend::Bindings bindings{};
        const u64 before = Shader::GetW88Stats().fp16_fs_relaxed.load();
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeWave64Profile(), rt, program, bindings);
        const u64 after = Shader::GetW88Stats().fp16_fs_relaxed.load();
        if (after <= before) {
            throw std::runtime_error("Expected fp16_fs_relaxed > 0");
        }
        WriteSpv(out_dir / "w88_safe_fp16_fs.spv", spv);
        std::cout << "TEST3A_FP16_FS_OK relaxed=" << (after - before) << "\n";
    }
    // 3b: Compute shader with LoadGlobal32 -> FPSaturate32 -> FPMul/FPAdd -> BitCastU32 -> WriteGlobal32
    {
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
        const IR::U32 tid{ir.CompositeExtract(ir.LocalInvocationId(), 0U)};
        const IR::U32 off = ir.ShiftLeftLogical(tid, ir.Imm32(2U));
        const IR::U64 addr = ir.PackUint2x32(ir.CompositeConstruct(ir.IAdd(base_lo, off), base_hi));
        const IR::U32 raw = ir.LoadGlobal32(addr);
        const IR::F32 sat = ir.FPSaturate(ir.BitCast<IR::F32>(raw));
        const IR::F32 sq = ir.FPMul(sat, sat);
        const IR::F32 out = ir.FPAdd(sq, ir.Imm32(0.1f));
        ir.WriteGlobal32(addr, ir.BitCast<IR::U32>(out));

        TestEnv env(Stage::Compute, {64U, 1U, 1U});
        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rt{};
        Backend::Bindings bindings{};
        const u64 before = Shader::GetW88Stats().fp16_cs_relaxed.load();
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeWave64Profile(), rt, program, bindings);
        const u64 after = Shader::GetW88Stats().fp16_cs_relaxed.load();
        if (after <= before) {
            throw std::runtime_error("Expected fp16_cs_relaxed > 0");
        }
        WriteSpv(out_dir / "w88_safe_fp16_cs.spv", spv);
        std::cout << "TEST3B_FP16_CS_OK relaxed=" << (after - before) << "\n";
    }
}

// 4. Pillar 4: Compute register-only uniform shuffle (0 LDS / 0 OpMemoryBarrier) + 2D 32-thread cs_pack2_direct
void TestCsUniformShflAndPack2_2D(const std::filesystem::path& out_dir) {
    // 4a: 64-thread CS with uniform dynamic ShuffleIndex
    {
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
        const IR::U32 tid{ir.CompositeExtract(ir.LocalInvocationId(), 0U)};
        const IR::U32 off = ir.ShiftLeftLogical(tid, ir.Imm32(2U));
        const IR::U64 addr = ir.PackUint2x32(ir.CompositeConstruct(ir.IAdd(base_lo, off), base_hi));
        const IR::U32 val = ir.LoadGlobal32(addr);
        const IR::U32 dyn_lane = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x20U));
        const IR::U32 shfl = ir.ShuffleIndex(val, dyn_lane, ir.Imm32(31U), ir.Imm32(0U));
        ir.WriteGlobal32(addr, shfl);

        TestEnv env(Stage::Compute, {64U, 1U, 1U});
        Optimization::CollectShaderInfoPass(env, program);
        RuntimeInfo rt{};
        Backend::Bindings bindings{};
        const u64 before_unif = Shader::GetW88Stats().cs_unif_shfl.load();
        const u64 before_lds = Shader::GetW86S3Stats().shfl_lds_dyn.load();
        const auto spv = Backend::SPIRV::EmitSPIRV(MakeWave64Profile(), rt, program, bindings);
        const u64 after_unif = Shader::GetW88Stats().cs_unif_shfl.load();
        const u64 after_lds = Shader::GetW86S3Stats().shfl_lds_dyn.load();
        if (after_unif <= before_unif || after_lds != before_lds) {
            throw std::runtime_error("Expected cs_unif_shfl > 0 and shfl_lds_dyn == 0");
        }
        WriteSpv(out_dir / "w88_cs_unif_shfl.spv", spv);
        std::cout << "TEST4A_CS_UNIF_SHFL_OK unif=" << (after_unif - before_unif) << "\n";
    }
    // 4b: 2D 8x4x1 CS -> CanUseCsPack2Direct == true -> LocalSize 8 8 1
    {
        Shader::Backend::SPIRV::graphics_table_loads = 1;
        ObjectPool<IR::Inst> inst_pool;
        IR::Block entry{inst_pool};
        IR::Program program{};
        program.stage = Stage::Compute;
        program.workgroup_size = {8U, 4U, 1U};
        program.blocks = {&entry};
        program.post_order_blocks = {&entry};
        AddBlockNode(program, &entry);
        AddReturnNode(program);

        IR::IREmitter ir(entry);
        const IR::U32 base_lo = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x110U));
        const IR::U32 base_hi = ir.GetCbuf(ir.Imm32(0U), ir.Imm32(0x114U));
        const IR::Value lid = ir.LocalInvocationId();
        const IR::U32 lx{ir.CompositeExtract(lid, 0U)};
        const IR::U32 ly{ir.CompositeExtract(lid, 1U)};
        const IR::U32 wgx{ir.WorkgroupIdX()};
        const IR::U32 idx = ir.IAdd(ir.IAdd(lx, ir.ShiftLeftLogical(ly, ir.Imm32(3U))),
                                    ir.ShiftLeftLogical(wgx, ir.Imm32(5U)));
        const IR::U32 off = ir.ShiftLeftLogical(idx, ir.Imm32(2U));
        const IR::U64 addr = ir.PackUint2x32(ir.CompositeConstruct(ir.IAdd(base_lo, off), base_hi));
        ir.WriteGlobal32(addr, idx);

        TestEnv env(Stage::Compute, {8U, 4U, 1U});
        Optimization::CollectShaderInfoPass(env, program);
        const Profile prof = MakeWave64Profile();
        if (!Backend::SPIRV::CanUseCsPack2Direct(prof, program)) {
            throw std::runtime_error("Expected CanUseCsPack2Direct == true for 8x4x1 CS");
        }
        RuntimeInfo rt{};
        rt.cs_pack2_direct = true;
        Backend::Bindings bindings{};
        const u64 before_2d = Shader::GetW88Stats().cs_pack2_2d.load();
        const auto spv = Backend::SPIRV::EmitSPIRV(prof, rt, program, bindings);
        const u64 after_2d = Shader::GetW88Stats().cs_pack2_2d.load();
        if (after_2d <= before_2d) {
            throw std::runtime_error("Expected cs_pack2_2d > 0");
        }
        WriteSpv(out_dir / "w88_cs_pack2_2d.spv", spv);
        std::cout << "TEST4B_CS_PACK2_2D_OK cs_pack2_2d=" << (after_2d - before_2d) << "\n";
    }
}

} // namespace

int main(int argc, char** argv) {
    if (argc < 2) {
        std::cerr << "usage: w88_moonshot_ir <out_dir>\n";
        return 2;
    }
    const std::filesystem::path out_dir{argv[1]};
    try {
        TestGuardedLoopOpt(out_dir);
        TestPerspUvAndSameCond(out_dir);
        TestSafeFp16Relaxed(out_dir);
        TestCsUniformShflAndPack2_2D(out_dir);
        std::cout << "ALL_W88_MOONSHOT_TESTS_OK\n";
        return 0;
    } catch (const std::exception& e) {
        std::cerr << "FAIL: " << e.what() << "\n";
        return 1;
    }
}
