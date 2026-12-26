// SPDX-FileCopyrightText: Copyright 2026 Eden Emulator Project
// SPDX-License-Identifier: GPL-3.0-or-later

// SPDX-FileCopyrightText: Copyright 2021 yuzu Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <cmath>
#include <span>
#include <tuple>
#include <type_traits>
#include <utility>
#include <vector>

#include "common/settings.h"
#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/emit_spirv_instructions.h"
#include "shader_recompiler/backend/spirv/mesh_isbe_line.h"
#include "shader_recompiler/backend/spirv/spirv_emit_context.h"
#include "shader_recompiler/backend/spirv/spirv_fuse.h"
#include "shader_recompiler/frontend/ir/basic_block.h"
#include "shader_recompiler/frontend/ir/modifiers.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/backend/spirv/mma_layout.h"   // (claysong)
#include "shader_recompiler/backend/spirv/mma_software.h"   // (claysong: the Dot2 form's capability)

namespace Shader::Backend::SPIRV {
namespace {
template <class Func>
struct FuncTraits {};

template <class ReturnType_, class... Args>
struct FuncTraits<ReturnType_ (*)(Args...)> {
    using ReturnType = ReturnType_;

    static constexpr size_t NUM_ARGS = sizeof...(Args);

    template <size_t I>
    using ArgType = std::tuple_element_t<I, std::tuple<Args...>>;
};

#ifdef _MSC_VER
#pragma warning(push)
#pragma warning(disable : 4702) // Ignore unreachable code warning
#endif

template <auto func, typename... Args>
void SetDefinition(EmitContext& ctx, IR::Inst* inst, Args... args) {
    inst->SetDefinition<Id>(func(ctx, std::forward<Args>(args)...));
}

#ifdef _MSC_VER
#pragma warning(pop)
#endif

template <typename ArgType>
ArgType Arg(EmitContext& ctx, const IR::Value& arg) {
    if constexpr (std::is_same_v<ArgType, Id>) {
        return ctx.Def(arg);
    } else if constexpr (std::is_same_v<ArgType, const IR::Value&>) {
        return arg;
    } else if constexpr (std::is_same_v<ArgType, u32>) {
        return arg.U32();
    } else if constexpr (std::is_same_v<ArgType, IR::Attribute>) {
        return arg.Attribute();
    } else if constexpr (std::is_same_v<ArgType, IR::Patch>) {
        return arg.Patch();
    } else if constexpr (std::is_same_v<ArgType, IR::Reg>) {
        return arg.Reg();
    }
}

template <auto func, bool is_first_arg_inst, size_t... I>
void Invoke(EmitContext& ctx, IR::Inst* inst, std::index_sequence<I...>) {
    using Traits = FuncTraits<decltype(func)>;
    if constexpr (std::is_same_v<typename Traits::ReturnType, Id>) {
        if constexpr (is_first_arg_inst) {
            SetDefinition<func>(
                ctx, inst, inst,
                Arg<typename Traits::template ArgType<I + 2>>(ctx, inst->Arg(I))...);
        } else {
            SetDefinition<func>(
                ctx, inst, Arg<typename Traits::template ArgType<I + 1>>(ctx, inst->Arg(I))...);
        }
    } else {
        if constexpr (is_first_arg_inst) {
            func(ctx, inst, Arg<typename Traits::template ArgType<I + 2>>(ctx, inst->Arg(I))...);
        } else {
            func(ctx, Arg<typename Traits::template ArgType<I + 1>>(ctx, inst->Arg(I))...);
        }
    }
}

template <auto func>
void Invoke(EmitContext& ctx, IR::Inst* inst) {
    using Traits = FuncTraits<decltype(func)>;
    static_assert(Traits::NUM_ARGS >= 1, "Insufficient arguments");
    if constexpr (Traits::NUM_ARGS == 1) {
        Invoke<func, false>(ctx, inst, std::make_index_sequence<0>{});
    } else {
        using FirstArgType = typename Traits::template ArgType<1>;
        static constexpr bool is_first_arg_inst = std::is_same_v<FirstArgType, IR::Inst*>;
        using Indices = std::make_index_sequence<Traits::NUM_ARGS - (is_first_arg_inst ? 2 : 1)>;
        Invoke<func, is_first_arg_inst>(ctx, inst, Indices{});
    }
}

void EmitInstOf(EmitContext& ctx, IR::Inst* inst) {
    switch (inst->GetOpcode()) {
#define OPCODE(name, result_type, ...)                                                             \
    case IR::Opcode::name:                                                                         \
        return Invoke<&Emit##name>(ctx, inst);
#include "shader_recompiler/frontend/ir/opcodes.inc"
#undef OPCODE
    }
    throw LogicError("Invalid opcode {}", inst->GetOpcode());
}

void EmitInst(EmitContext& ctx, IR::Inst* inst) {
    // (claysong) the emitters that are left unimplemented say only "SPIR-V Instruction": name the IR op
    try {
        EmitInstOf(ctx, inst);
    } catch (const NotImplementedException& e) {
        throw NotImplementedException("{} ({})", e.what(), IR::NameOf(inst->GetOpcode()));
    } catch (const std::runtime_error& e) {   // (super build: sirit's null Id, named by the IR op that asked for it)
        std::string args;
        for (size_t i = 0; i < inst->NumArgs(); ++i) {
            const IR::Value a{inst->Arg(i)};
            args += a.IsImmediate() ? " imm" : a.IsEmpty() ? " empty" : a.IsIdentity() ? " identity"
                  : (" " + std::string(IR::NameOf(a.InstRecursive()->GetOpcode())) +
                     (a.InstRecursive()->Definition<Id>().value == 0 ? "(undefined)" : ""));
        }
        throw LogicError("{} ({}; args:{})", e.what(), IR::NameOf(inst->GetOpcode()), args);
    }
}

Id TypeId(const EmitContext& ctx, IR::Type type) {
    switch (type) {
    case IR::Type::U1:
        return ctx.U1;
    case IR::Type::U32:
        return ctx.U32[1];
    case IR::Type::F32:
        return ctx.F32[1];
    default:
        throw NotImplementedException("Phi node type {}", type);
    }
}

bool IsFragFp16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_FP16_FRAG")};
        return e != nullptr && std::atoi(e) != 0;
    }()};
    return enabled;
}

bool IsComputeFp16Enabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_FP16_COMPUTE")};
        return e != nullptr && std::atoi(e) != 0;
    }()};
    return enabled;
}

bool IsVsContractionEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_VS_CONTRACTION")};
        return !e || e[0] != '0';
    }()};
    return enabled;
}

bool IsMeshContractionEnabled() noexcept {
    static const bool enabled{[] {
        const char* const e{std::getenv("RX_VK_MESH_CONTRACTION")};
#ifdef __ANDROID__
        return !e || e[0] != '0';
#else
        return e && e[0] != '0';
#endif
    }()};
    return enabled;
}

bool IsPositionStrictAttribute(IR::Attribute attr) noexcept {
    switch (attr) {
    case IR::Attribute::PositionX:
    case IR::Attribute::PositionY:
    case IR::Attribute::PositionZ:
    case IR::Attribute::PositionW:
    case IR::Attribute::ClipDistance0:
    case IR::Attribute::ClipDistance1:
    case IR::Attribute::ClipDistance2:
    case IR::Attribute::ClipDistance3:
    case IR::Attribute::ClipDistance4:
    case IR::Attribute::ClipDistance5:
    case IR::Attribute::ClipDistance6:
    case IR::Attribute::ClipDistance7:
    case IR::Attribute::PointSize:
    case IR::Attribute::Layer:
    case IR::Attribute::ViewportIndex:
        return true;
    default:
        return false;
    }
}

void ComputeVertexPositionStrictSlice(EmitContext& ctx, const IR::Program& program) {
    const bool is_vs{(program.stage == Stage::VertexB ||
                      (Shader::W94VsFmaRelaxEnabled() && program.stage == Stage::VertexA)) &&
                     (IsVsContractionEnabled() || Shader::W94VsFmaRelaxEnabled())};
    const bool is_mesh_fb{program.stage == Stage::Mesh && ctx.mesh_fallback &&
                          IsMeshContractionEnabled()};
    if (!is_vs && !is_mesh_fb) {
        return;
    }
    std::vector<const IR::Inst*> worklist;
    const auto mark = [&](const IR::Inst* inst) {
        if (inst && ctx.position_strict_insts.insert(inst).second) {
            worklist.push_back(inst);
        }
    };
    const auto mark_val = [&](const IR::Value& v) {
        mark(v.TryInstRecursive());
    };
    if (is_mesh_fb) {
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                if (inst.GetOpcode() == IR::Opcode::IsbeReadOutput) {
                    ctx.mesh_contraction_blocked = true;
                    return;
                }
            }
        }
        const u32 wg_x{program.workgroup_size[0]};
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                const IR::Opcode op{inst.GetOpcode()};
                if (op == IR::Opcode::IsbeWriteAttribute) {
                    const auto line{TryResolveMeshVertexLine(inst.Arg(0), program.mesh, wg_x)};
                    if (!line.has_value()) {
                        mark_val(inst.Arg(1));
                    } else if (IsPositionStrictAttribute(
                                   static_cast<IR::Attribute>(program.mesh.vertex_lines[*line]))) {
                        mark_val(inst.Arg(1));
                    }
                } else if (op == IR::Opcode::SetAttribute) {
                    if (IsPositionStrictAttribute(inst.Arg(0).Attribute())) {
                        mark_val(inst.Arg(1));
                    }
                } else if (op == IR::Opcode::SetAttributeIndexed) {
                    const size_t n{inst.NumArgs()};
                    for (size_t i = 0; i < n; ++i) {
                        mark_val(inst.Arg(i));
                    }
                }
            }
        }
    } else {
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                const IR::Opcode op{inst.GetOpcode()};
                if (op == IR::Opcode::SetAttribute) {
                    const IR::Attribute attr{inst.Arg(0).Attribute()};
                    const bool strict_attr = Shader::W94VsFmaRelaxEnabled()
                        ? (attr == IR::Attribute::PositionX || attr == IR::Attribute::PositionY ||
                           attr == IR::Attribute::PositionZ || attr == IR::Attribute::PositionW ||
                           (attr >= IR::Attribute::ClipDistance0 && attr <= IR::Attribute::ClipDistance7))
                        : IsPositionStrictAttribute(attr);
                    if (strict_attr) {
                        mark_val(inst.Arg(1));
                    }
                } else if (op == IR::Opcode::SetAttributeIndexed) {
                    const bool skip_generic = Shader::W94VsFmaRelaxEnabled() &&
                        inst.Arg(0).IsImmediate() &&
                        inst.Arg(0).Attribute() >= IR::Attribute::Generic0X;
                    if (!skip_generic) {
                        const size_t n{inst.NumArgs()};
                        for (size_t i = 0; i < n; ++i) {
                            mark_val(inst.Arg(i));
                        }
                    }
                }
            }
        }
    }
    while (!worklist.empty()) {
        const IR::Inst* const cur{worklist.back()};
        worklist.pop_back();
        const size_t n{cur->NumArgs()};
        for (size_t i = 0; i < n; ++i) {
            mark_val(cur->Arg(i));
        }
    }
}

bool IsFloatStorageImage(const EmitContext& ctx, const IR::Inst& inst) noexcept {
    const auto info{inst.Flags<IR::TextureInstInfo>()};
    return info.type != TextureType::Buffer &&
           info.descriptor_index < ctx.images.size() &&
           !ctx.images[info.descriptor_index].is_integer;
}

bool IsFloatSampledTexture(const EmitContext& ctx, const IR::Inst& inst) noexcept {
    const auto info{inst.Flags<IR::TextureInstInfo>()};
    if (info.is_depth != 0 || info.is_integer != 0 || inst.HasAssociatedPseudoOperation()) {
        return false;
    }
    if (info.type == TextureType::Buffer) {
        return false;
    }
    return info.descriptor_index < ctx.textures.size() &&
           !ctx.textures[info.descriptor_index].is_integer;
}

bool IsRelaxableColorOp(const EmitContext& ctx, const IR::Inst& inst,
                        const std::unordered_set<const IR::Inst*>& float_img_read_bitcasts) noexcept {
    switch (inst.GetOpcode()) {
    case IR::Opcode::FPAdd32:
    case IR::Opcode::FPMul32:
    case IR::Opcode::FPFma32:
    case IR::Opcode::FPMax32:
    case IR::Opcode::FPMin32:
    case IR::Opcode::FPSaturate32:
    case IR::Opcode::FPClamp32:
    case IR::Opcode::FPAbs32:
    case IR::Opcode::FPNeg32:
    case IR::Opcode::GetCbufF32:
    case IR::Opcode::CompositeConstructF32x2:
    case IR::Opcode::CompositeConstructF32x3:
    case IR::Opcode::CompositeConstructF32x4:
    case IR::Opcode::CompositeExtractF32x2:
    case IR::Opcode::CompositeExtractF32x3:
    case IR::Opcode::CompositeExtractF32x4:
    case IR::Opcode::CompositeInsertF32x2:
    case IR::Opcode::CompositeInsertF32x3:
    case IR::Opcode::CompositeInsertF32x4:
    case IR::Opcode::ConvertF32S8:
    case IR::Opcode::ConvertF32S16:
    case IR::Opcode::ConvertF32S32:
    case IR::Opcode::ConvertF32U8:
    case IR::Opcode::ConvertF32U16:
    case IR::Opcode::ConvertF32U32:
        return true;
    case IR::Opcode::SelectF32:
        return ctx.stage != Stage::Fragment || Shader::W88SafeFp16RelaxedEnabled();
    case IR::Opcode::FPRecip32:
        return false;
    case IR::Opcode::FPRecipSqrt32:
    case IR::Opcode::FPSqrt:
    case IR::Opcode::FPExp2:
    case IR::Opcode::FPLog2: {
        if (ctx.stage == Stage::Fragment) {
            static const bool allow_fp16_sfu_frag = [] {
                const char* e = std::getenv("RX_VK_FP16_SFU_FRAG");
                return e && e[0] == '1';
            }();
            return allow_fp16_sfu_frag;
        }
        static const bool allow_fp16_sfu = [] {
            const char* e = std::getenv("RX_VK_FP16_SFU");
            return e && e[0] == '1';
        }();
        return allow_fp16_sfu;
    }
    case IR::Opcode::Phi: {
        static const bool allow_fp16_phi = [] {
            const char* e = std::getenv("RX_VK_FP16_PHI");
            return !e || e[0] != '0';
        }();
        return allow_fp16_phi && inst.Type() == IR::Type::F32;
    }
    case IR::Opcode::UnpackHalf2x16:
    case IR::Opcode::ConvertF32F16:
    case IR::Opcode::FPOrdEqual32:
    case IR::Opcode::FPUnordEqual32:
    case IR::Opcode::FPOrdNotEqual32:
    case IR::Opcode::FPUnordNotEqual32:
    case IR::Opcode::FPOrdLessThan32:
    case IR::Opcode::FPUnordLessThan32:
    case IR::Opcode::FPOrdGreaterThan32:
    case IR::Opcode::FPUnordGreaterThan32:
    case IR::Opcode::FPOrdLessThanEqual32:
    case IR::Opcode::FPUnordLessThanEqual32:
    case IR::Opcode::FPOrdGreaterThanEqual32:
    case IR::Opcode::FPUnordGreaterThanEqual32: {
        static const bool allow_fp16_phi = [] {
            const char* e = std::getenv("RX_VK_FP16_PHI");
            return !e || e[0] != '0';
        }();
        return allow_fp16_phi;
    }
    case IR::Opcode::GetAttribute: {
        if (ctx.stage != Stage::Fragment) {
            return false;
        }
        const IR::Attribute attr{inst.Arg(0).Attribute()};
        if (!IR::IsGeneric(attr)) {
            return false;
        }
        const u32 index{IR::GenericAttributeIndex(attr)};
        if (ctx.runtime_info.generic_input_types[index] != AttributeType::Float ||
            ctx.runtime_info.point_coord_generics.test(index) ||
            ctx.runtime_info.per_primitive_generics.test(index)) {
            return false;
        }
        if (ctx.runtime_info.pack_varyings) {
            const u32 elem{IR::GenericAttributeElement(attr)};
            const VaryingSlot& slot = ctx.runtime_info.packed_varyings[index * 4 + elem];
            if (slot.location >= 32 || ctx.packed_noperspective_as_smooth.test(slot.location)) {
                return false;
            }
            const auto& generic{ctx.packed_input_vars[slot.location]};
            return Sirit::ValidId(generic.id) && generic.load_op == InputGenericLoadOp::None;
        }
        if (ctx.noperspective_as_smooth_inputs[index]) {
            return false;
        }
        const auto& generic{ctx.input_generics.at(index)};
        return Sirit::ValidId(generic.id) && generic.load_op == InputGenericLoadOp::None;
    }
    case IR::Opcode::BitCastF32U32:
        return float_img_read_bitcasts.contains(&inst);
    case IR::Opcode::ImageRead:
        return IsFloatStorageImage(ctx, inst) && !inst.HasAssociatedPseudoOperation();
    case IR::Opcode::ImageSampleImplicitLod:
    case IR::Opcode::ImageSampleExplicitLod:
    case IR::Opcode::ImageGradient:
    case IR::Opcode::ImageFetch:
    case IR::Opcode::ImageGather:
    case IR::Opcode::BindlessImageSampleImplicitLod:
    case IR::Opcode::BindlessImageSampleExplicitLod:
    case IR::Opcode::BindlessImageGradient:
    case IR::Opcode::BindlessImageFetch:
    case IR::Opcode::BindlessImageGather:
    case IR::Opcode::BoundImageSampleImplicitLod:
    case IR::Opcode::BoundImageSampleExplicitLod:
    case IR::Opcode::BoundImageGradient:
    case IR::Opcode::BoundImageFetch:
    case IR::Opcode::BoundImageGather:
        return IsFloatSampledTexture(ctx, inst);
    case IR::Opcode::ImageSampleDrefImplicitLod:
    case IR::Opcode::ImageSampleDrefExplicitLod:
    case IR::Opcode::ImageGatherDref:
    case IR::Opcode::BindlessImageSampleDrefImplicitLod:
    case IR::Opcode::BindlessImageSampleDrefExplicitLod:
    case IR::Opcode::BindlessImageGatherDref:
    case IR::Opcode::BoundImageSampleDrefImplicitLod:
    case IR::Opcode::BoundImageSampleDrefExplicitLod:
    case IR::Opcode::BoundImageGatherDref:
        return !inst.HasAssociatedPseudoOperation();
    default:
        return false;
    }
}

void ComputeFragmentRelaxedPrecision(EmitContext& ctx, const IR::Program& program) {
    const bool w88_safe{Shader::W88SafeFp16RelaxedEnabled()};
    const bool enable_frag{program.stage == Stage::Fragment && (w88_safe || IsFragFp16Enabled())};
    const bool enable_compute{program.stage == Stage::Compute &&
                              (w88_safe || IsComputeFp16Enabled())};
    if (!enable_frag && !enable_compute) {
        return;
    }
    const bool w93_pbr_fp16{w88_safe && enable_frag && Shader::W93PbrFp16ExpandEnabled()};
    bool w93_cs_fp16{false};
    if (w88_safe && enable_compute && (Shader::W93CsPack2Fp16Enabled() || Shader::W96CsFp16AtomOptEnabled())) {
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                if (inst.GetOpcode() == IR::Opcode::ImageWrite && IsFloatStorageImage(ctx, inst)) {
                    w93_cs_fp16 = true;
                    break;
                }
            }
            if (w93_cs_fp16) {
                break;
            }
        }
    }
    bool w98_cs_fp16{false};
    if (w88_safe && enable_compute && Shader::W98CsSsboBoundedFp16Enabled()) {
        u32 clamp_cnt{0U};
        bool has_write_storage{false};
        bool has_float_global_atomic{false};
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                const IR::Opcode op{inst.GetOpcode()};
                if (op == IR::Opcode::FPSaturate32 ||
                    (op == IR::Opcode::FPClamp32 && inst.NumArgs() >= 3U &&
                     inst.Arg(1).IsImmediate() && inst.Arg(2).IsImmediate() &&
                     std::isfinite(inst.Arg(1).F32()) && std::isfinite(inst.Arg(2).F32()) &&
                     std::fabs(inst.Arg(1).F32()) <= 64.0f &&
                     std::fabs(inst.Arg(2).F32()) <= 64.0f)) {
                    ++clamp_cnt;
                } else if (op == IR::Opcode::WriteStorage32 || op == IR::Opcode::WriteStorage64 ||
                           op == IR::Opcode::WriteStorage128 ||
                           (Shader::W106CsFp16ExpandEnabled() &&
                            (op == IR::Opcode::WriteGlobal32 || op == IR::Opcode::WriteGlobal64 ||
                             op == IR::Opcode::WriteGlobal128))) {
                    has_write_storage = true;
                } else if (op == IR::Opcode::GlobalAtomicAddF32 ||
                           op == IR::Opcode::GlobalAtomicAddF16x2 ||
                           op == IR::Opcode::GlobalAtomicAddF32x2 ||
                           op == IR::Opcode::GlobalAtomicMinF16x2 ||
                           op == IR::Opcode::GlobalAtomicMaxF16x2) {
                    has_float_global_atomic = true;
                }
            }
        }
        if (has_write_storage && clamp_cnt >= 4U && !has_float_global_atomic) {
            w98_cs_fp16 = true;
        }
    }
    std::unordered_set<const IR::Inst*> strict;
    std::unordered_set<const IR::Inst*> strict_coord_or_depth;
    std::unordered_set<const IR::Inst*> strict_forward;
    std::unordered_set<const IR::Inst*> cbuf_only;
    std::unordered_set<const IR::Inst*> float_img_write_bitcasts;
    std::unordered_set<const IR::Inst*> float_img_read_bitcasts;
    std::unordered_set<const IR::Inst*> loop_header_phis;
    std::unordered_map<const IR::Inst*, std::vector<const IR::Inst*>> uses;
    std::vector<const IR::Inst*> worklist;
    std::vector<const IR::Inst*> worklist_cd;
    std::vector<const IR::Inst*> worklist_fwd;
    if (w88_safe) {
        std::unordered_map<const IR::Block*, size_t> blk_rpo;
        blk_rpo.reserve(program.blocks.size());
        for (size_t i = 0; i < program.blocks.size(); ++i) {
            blk_rpo.emplace(program.blocks[i], i);
        }
        for (size_t b = 0; b < program.blocks.size(); ++b) {
            const IR::Block* const blk{program.blocks[b]};
            bool is_loop_hdr{false};
            for (const IR::Block* const pred : blk->ImmPredecessors()) {
                const auto pit = blk_rpo.find(pred);
                if (pit != blk_rpo.end() && pit->second >= b) {
                    is_loop_hdr = true;
                    break;
                }
            }
            for (const IR::Inst& inst : blk->Instructions()) {
                if (is_loop_hdr && inst.GetOpcode() == IR::Opcode::Phi) {
                    loop_header_phis.insert(&inst);
                }
                const size_t n{inst.NumArgs()};
                for (size_t i = 0; i < n; ++i) {
                    if (const IR::Inst* const src = inst.Arg(i).TryInstRecursive()) {
                        uses[src].push_back(&inst);
                    }
                }
                if (w93_pbr_fp16 || w93_cs_fp16 || w98_cs_fp16) {
                    const IR::Opcode iop{inst.GetOpcode()};
                    if (iop == IR::Opcode::GetCbufF32 || iop == IR::Opcode::GetCbufU32 ||
                        iop == IR::Opcode::GetCbufU32x2 || iop == IR::Opcode::GetCbufU32x4) {
                        cbuf_only.insert(&inst);
                    } else if (iop != IR::Opcode::Phi && !inst.MayHaveSideEffects() && n > 0U &&
                               iop != IR::Opcode::FPSaturate32 &&
                               iop != IR::Opcode::FPRecipSqrt32 &&
                               !(iop == IR::Opcode::FPClamp32 && n >= 3U &&
                                 inst.Arg(1).IsImmediate() && inst.Arg(2).IsImmediate() &&
                                 std::isfinite(inst.Arg(1).F32()) &&
                                 std::isfinite(inst.Arg(2).F32()) &&
                                 std::fabs(inst.Arg(1).F32()) <= 64.0f &&
                                 std::fabs(inst.Arg(2).F32()) <= 64.0f) &&
                               iop != IR::Opcode::GetAttribute &&
                               iop != IR::Opcode::GetAttributeU32 &&
                               iop != IR::Opcode::LoadStorage32 &&
                               iop != IR::Opcode::LoadStorage64 &&
                               iop != IR::Opcode::LoadStorage128 &&
                               iop != IR::Opcode::LoadGlobal32 &&
                               iop != IR::Opcode::LoadGlobal64 &&
                               iop != IR::Opcode::LoadGlobal128) {
                        bool all_cbuf_or_imm{true};
                        bool has_cbuf{false};
                        for (size_t i = 0; i < n; ++i) {
                            if (const IR::Inst* const src = inst.Arg(i).TryInstRecursive()) {
                                if (cbuf_only.contains(src)) {
                                    has_cbuf = true;
                                } else {
                                    all_cbuf_or_imm = false;
                                    break;
                                }
                            }
                        }
                        if (all_cbuf_or_imm && has_cbuf) {
                            cbuf_only.insert(&inst);
                        }
                    }
                }
            }
        }
    }
    const auto mark_strict = [&](const IR::Inst* inst) {
        if (inst && strict.insert(inst).second) {
            worklist.push_back(inst);
        }
    };
    const auto mark_strict_fwd = [&](const IR::Inst* inst) {
        if (w88_safe && inst && strict_forward.insert(inst).second) {
            worklist_fwd.push_back(inst);
        }
    };
    const auto is_signbit_bitop = [](const IR::Inst* u) noexcept -> bool {
        if (!u) {
            return false;
        }
        const IR::Opcode uop{u->GetOpcode()};
        if (uop == IR::Opcode::BitwiseAnd32 && u->NumArgs() >= 2U) {
            return (u->Arg(1).IsImmediate() && u->Arg(1).U32() == 0x7FFFFFFFU) ||
                   (u->Arg(0).IsImmediate() && u->Arg(0).U32() == 0x7FFFFFFFU);
        }
        if (uop == IR::Opcode::BitwiseXor32 && u->NumArgs() >= 2U) {
            return (u->Arg(1).IsImmediate() && u->Arg(1).U32() == 0x80000000U) ||
                   (u->Arg(0).IsImmediate() && u->Arg(0).U32() == 0x80000000U);
        }
        return false;
    };
    const auto is_safe_u32f32_bitcast = [&](const IR::Inst& bc) -> bool {
        if (!w88_safe) {
            return false;
        }
        const auto uit = uses.find(&bc);
        if (uit == uses.end() || uit->second.empty()) {
            return false;
        }
        for (const IR::Inst* const u : uit->second) {
            const IR::Opcode uop{u->GetOpcode()};
            if (uop == IR::Opcode::Phi) {
                if (loop_header_phis.contains(u)) {
                    return false;
                }
                continue;
            }
            if (uop == IR::Opcode::SelectU32) {
                if (u->Arg(0).TryInstRecursive() == &bc) {
                    return false;
                }
                continue;
            }
            if (uop == IR::Opcode::PackHalf2x16) {
                continue;
            }
            if (uop == IR::Opcode::WriteStorage32) {
                if (u->Arg(0).TryInstRecursive() == &bc || u->Arg(1).TryInstRecursive() == &bc) {
                    return false;
                }
                continue;
            }
            if (uop == IR::Opcode::WriteGlobal32) {
                if (u->Arg(0).TryInstRecursive() == &bc) {
                    return false;
                }
                continue;
            }
            if (uop == IR::Opcode::CompositeConstructU32x2 ||
                uop == IR::Opcode::CompositeConstructU32x3 ||
                uop == IR::Opcode::CompositeConstructU32x4) {
                const auto cuit = uses.find(u);
                if (cuit == uses.end() || cuit->second.empty()) {
                    return false;
                }
                for (const IR::Inst* const cu : cuit->second) {
                    const IR::Opcode cuop{cu->GetOpcode()};
                    if (cuop != IR::Opcode::ImageWrite && cuop != IR::Opcode::WriteStorage64 &&
                        cuop != IR::Opcode::WriteStorage128 && cuop != IR::Opcode::WriteGlobal64 &&
                        cuop != IR::Opcode::WriteGlobal128) {
                        return false;
                    }
                }
                continue;
            }
            if (is_signbit_bitop(u)) {
                const auto buit = uses.find(u);
                if (buit == uses.end() || buit->second.empty()) {
                    return false;
                }
                for (const IR::Inst* const bu : buit->second) {
                    if (bu->GetOpcode() != IR::Opcode::BitCastF32U32) {
                        return false;
                    }
                }
                continue;
            }
            return false;
        }
        return true;
    };
    const auto is_safe_f32u32_bitcast = [&](const IR::Inst& bc) -> bool {
        if (!w88_safe) {
            return false;
        }
        const IR::Inst* const src{bc.Arg(0).TryInstRecursive()};
        if (!src) {
            return false;
        }
        const IR::Opcode sop{src->GetOpcode()};
        if (sop == IR::Opcode::Phi) {
            return !loop_header_phis.contains(src);
        }
        if (sop == IR::Opcode::SelectU32 || is_signbit_bitop(src)) {
            return true;
        }
        if (sop == IR::Opcode::LoadStorage32 || sop == IR::Opcode::LoadGlobal32 ||
            sop == IR::Opcode::CompositeExtractU32x2 || sop == IR::Opcode::CompositeExtractU32x4) {
            return true;
        }
        return false;
    };
    const auto mark_val_strict = [&](const IR::Value& v) {
        mark_strict(v.TryInstRecursive());
    };
    const auto mark_all_args_strict = [&](const IR::Inst& inst) {
        const size_t n{inst.NumArgs()};
        for (size_t i = 0; i < n; ++i) {
            mark_val_strict(inst.Arg(i));
        }
    };
    const auto mark_strict_cd = [&](const IR::Inst* inst) {
        if (inst && strict_coord_or_depth.insert(inst).second) {
            worklist_cd.push_back(inst);
        }
    };
    const auto mark_val_strict_cd = [&](const IR::Value& v) {
        mark_strict_cd(v.TryInstRecursive());
    };
    const auto mark_all_args_strict_cd = [&](const IR::Inst& inst) {
        const size_t n{inst.NumArgs()};
        for (size_t i = 0; i < n; ++i) {
            mark_val_strict_cd(inst.Arg(i));
        }
    };

    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::If:
            mark_val_strict(node.data.if_node.cond);
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            mark_val_strict(node.data.break_node.cond);
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            mark_val_strict(node.data.repeat.cond);
            break;
        default:
            break;
        }
    }

    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::ImageWrite && IsFloatStorageImage(ctx, inst)) {
                if (const IR::Inst* const ctor = inst.Arg(2).TryInstRecursive();
                    ctor && ctor->GetOpcode() == IR::Opcode::CompositeConstructU32x4) {
                    for (size_t i = 0; i < 4; ++i) {
                        if (const IR::Inst* const bc = ctor->Arg(i).TryInstRecursive();
                            bc && bc->GetOpcode() == IR::Opcode::BitCastU32F32) {
                            float_img_write_bitcasts.insert(bc);
                        }
                    }
                }
            } else if (inst.GetOpcode() == IR::Opcode::BitCastF32U32) {
                if (const IR::Inst* const ext = inst.Arg(0).TryInstRecursive();
                    ext && ext->GetOpcode() == IR::Opcode::CompositeExtractU32x4 &&
                    ext->Arg(1).IsImmediate()) {
                    if (const IR::Inst* const src = ext->Arg(0).TryInstRecursive();
                        src && src->GetOpcode() == IR::Opcode::ImageRead &&
                        IsFloatStorageImage(ctx, *src) && !src->HasAssociatedPseudoOperation()) {
                        float_img_read_bitcasts.insert(&inst);
                    }
                } else if (const IR::Inst* const src = inst.Arg(0).TryInstRecursive()) {
                    const IR::Opcode sop{src->GetOpcode()};
                    const bool is_cbuf_vec_extract =
                        (sop == IR::Opcode::CompositeExtractU32x2 ||
                         sop == IR::Opcode::CompositeExtractU32x4) &&
                        src->Arg(1).IsImmediate() && src->Arg(0).TryInstRecursive() &&
                        src->Arg(0).TryInstRecursive()->GetOpcode() ==
                            (sop == IR::Opcode::CompositeExtractU32x2
                                 ? IR::Opcode::GetCbufU32x2
                                 : IR::Opcode::GetCbufU32x4);
                    if (sop == IR::Opcode::GetCbufU32 || is_cbuf_vec_extract) {
                        float_img_read_bitcasts.insert(&inst);
                    }
                }
            }
        }
    }

    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            const IR::Opcode op{inst.GetOpcode()};
            switch (op) {
            case IR::Opcode::SetFragColor: {
                const bool is_float_rt =
                    inst.Arg(0).IsImmediate() && inst.Arg(0).U32() < 8 &&
                    ctx.runtime_info.color_output_types[inst.Arg(0).U32()] == AttributeType::Float;
                if (!is_float_rt) {
                    mark_all_args_strict(inst);
                }
                break;
            }
            case IR::Opcode::GetAttribute:
            case IR::Opcode::GetAttributeU32: {
                const IR::Attribute attr{inst.Arg(0).Attribute()};
                if (attr == IR::Attribute::PositionX || attr == IR::Attribute::PositionY ||
                    attr == IR::Attribute::PositionZ || attr == IR::Attribute::PositionW) {
                    mark_strict(&inst);
                    mark_strict_fwd(&inst);
                } else {
                    // (w90) World/view/specular interpolated attributes can exceed FP16 range when
                    // squared/dotted in water/HDR shaders; keep FP32 until bounded by saturate/clamp.
                    mark_strict_fwd(&inst);
                }
                break;
            }
            case IR::Opcode::GetCbufF32:
            case IR::Opcode::GetCbufU32:
            case IR::Opcode::GetCbufU32x2:
            case IR::Opcode::GetCbufU32x4:
                if (!w93_pbr_fp16 && !w93_cs_fp16 && !w98_cs_fp16) {
                    mark_strict_fwd(&inst);
                }
                break;
            case IR::Opcode::ImageSampleImplicitLod:
            case IR::Opcode::ImageSampleExplicitLod:
            case IR::Opcode::ImageSampleDrefImplicitLod:
            case IR::Opcode::ImageSampleDrefExplicitLod:
            case IR::Opcode::ImageGather:
            case IR::Opcode::ImageGatherDref:
            case IR::Opcode::ImageFetch:
            case IR::Opcode::ImageQueryDimensions:
            case IR::Opcode::ImageQueryLod:
            case IR::Opcode::ImageGradient:
            case IR::Opcode::ImageRead:
            case IR::Opcode::BindlessImageSampleImplicitLod:
            case IR::Opcode::BindlessImageSampleExplicitLod:
            case IR::Opcode::BindlessImageSampleDrefImplicitLod:
            case IR::Opcode::BindlessImageSampleDrefExplicitLod:
            case IR::Opcode::BindlessImageGather:
            case IR::Opcode::BindlessImageGatherDref:
            case IR::Opcode::BindlessImageFetch:
            case IR::Opcode::BindlessImageQueryDimensions:
            case IR::Opcode::BindlessImageQueryLod:
            case IR::Opcode::BindlessImageGradient:
            case IR::Opcode::BindlessImageRead:
            case IR::Opcode::BoundImageSampleImplicitLod:
            case IR::Opcode::BoundImageSampleExplicitLod:
            case IR::Opcode::BoundImageSampleDrefImplicitLod:
            case IR::Opcode::BoundImageSampleDrefExplicitLod:
            case IR::Opcode::BoundImageGather:
            case IR::Opcode::BoundImageGatherDref:
            case IR::Opcode::BoundImageFetch:
            case IR::Opcode::BoundImageQueryDimensions:
            case IR::Opcode::BoundImageQueryLod:
            case IR::Opcode::BoundImageGradient:
            case IR::Opcode::BoundImageRead: {
                mark_all_args_strict(inst);
                mark_all_args_strict_cd(inst);
                // (w90) HDR reflection/skybox/cubemap/ExplicitLod/Fetch/ImageRead samples can
                // hold HDR radiance (>65504 in intermediate specular products); keep their
                // consumers FP32 until bounded by FPSaturate32 / FPClamp32(<=64).
                const IR::Opcode iop{inst.GetOpcode()};
                const auto tex_info{inst.Flags<IR::TextureInstInfo>()};
                const TextureType tex_type{tex_info.type};
                const bool w108_sam_expand{Shader::W108FragSamFp16ExpandEnabled()};
                const bool is_2d_implicit{
                    (iop == IR::Opcode::ImageSampleImplicitLod ||
                     iop == IR::Opcode::BindlessImageSampleImplicitLod ||
                     iop == IR::Opcode::BoundImageSampleImplicitLod) &&
                    (tex_type == TextureType::Color2D ||
                     (w108_sam_expand && enable_frag && tex_type == TextureType::ColorArray2D &&
                      IsFloatSampledTexture(ctx, inst)))};
                const bool w115_float_rt0{!ctx.runtime_info.color_output_masks_valid ||
                                          (ctx.runtime_info.color_output_float_mask & 1u) != 0u};
                const bool is_frag_explicit_2d{
                    enable_frag &&
                    ((Shader::W107FragExplicitSamFp16Enabled() && w115_float_rt0) || w108_sam_expand) &&
                    (iop == IR::Opcode::ImageSampleExplicitLod ||
                     iop == IR::Opcode::BindlessImageSampleExplicitLod ||
                     iop == IR::Opcode::BoundImageSampleExplicitLod) &&
                    (tex_type == TextureType::Color2D || tex_type == TextureType::ColorArray2D) &&
                    IsFloatSampledTexture(ctx, inst)};
                const bool is_frag_dref{
                    enable_frag && w108_sam_expand &&
                    (iop == IR::Opcode::ImageSampleDrefImplicitLod ||
                     iop == IR::Opcode::ImageSampleDrefExplicitLod ||
                     iop == IR::Opcode::BindlessImageSampleDrefImplicitLod ||
                     iop == IR::Opcode::BindlessImageSampleDrefExplicitLod ||
                     iop == IR::Opcode::BoundImageSampleDrefImplicitLod ||
                     iop == IR::Opcode::BoundImageSampleDrefExplicitLod)};
                const bool is_w93_cs_float_img{
                    (w93_cs_fp16 || (Shader::W106CsFp16ExpandEnabled() && w98_cs_fp16)) &&
                    (((iop == IR::Opcode::ImageRead || iop == IR::Opcode::BindlessImageRead ||
                       iop == IR::Opcode::BoundImageRead) &&
                      IsFloatStorageImage(ctx, inst)) ||
                     ((iop == IR::Opcode::ImageSampleExplicitLod ||
                       iop == IR::Opcode::BindlessImageSampleExplicitLod ||
                       iop == IR::Opcode::BoundImageSampleExplicitLod) &&
                      IsFloatSampledTexture(ctx, inst)))};
                const bool is_w155_frag_gather_grad{
                    enable_frag && Shader::W155FsFp16CloseEnabled() &&
                    ((iop == IR::Opcode::ImageGatherDref ||
                      iop == IR::Opcode::BindlessImageGatherDref ||
                      iop == IR::Opcode::BoundImageGatherDref) ||
                     ((iop == IR::Opcode::ImageGather ||
                       iop == IR::Opcode::BindlessImageGather ||
                       iop == IR::Opcode::BoundImageGather ||
                       iop == IR::Opcode::ImageGradient ||
                       iop == IR::Opcode::BindlessImageGradient ||
                       iop == IR::Opcode::BoundImageGradient) &&
                      tex_info.descriptor_index < 64U &&
                      ((ctx.runtime_info.bounded_unorm_tex_mask >> tex_info.descriptor_index) & 1ULL) != 0ULL &&
                      IsFloatSampledTexture(ctx, inst)))};
                if (!is_2d_implicit && !is_frag_explicit_2d && !is_frag_dref && !is_w93_cs_float_img &&
                    !is_w155_frag_gather_grad) {
                    mark_strict_fwd(&inst);
                }
                break;
            }
            case IR::Opcode::ImageWrite: {
                mark_val_strict(inst.Arg(0));
                mark_val_strict(inst.Arg(1));
                mark_val_strict_cd(inst.Arg(0));
                mark_val_strict_cd(inst.Arg(1));
                if (!IsFloatStorageImage(ctx, inst)) {
                    mark_val_strict(inst.Arg(2));
                }
                break;
            }
            case IR::Opcode::WriteGlobal32:
            case IR::Opcode::WriteGlobal64:
            case IR::Opcode::WriteGlobal128:
                if (w88_safe && (!w93_cs_fp16 || w98_cs_fp16)) {
                    mark_val_strict(inst.Arg(0));
                    mark_val_strict_cd(inst.Arg(0));
                } else {
                    mark_strict(&inst);
                }
                break;
            case IR::Opcode::WriteStorage32:
            case IR::Opcode::WriteStorage64:
            case IR::Opcode::WriteStorage128:
                if (w88_safe && (!w93_cs_fp16 || w98_cs_fp16)) {
                    mark_val_strict(inst.Arg(0));
                    mark_val_strict(inst.Arg(1));
                    mark_val_strict_cd(inst.Arg(0));
                    mark_val_strict_cd(inst.Arg(1));
                } else {
                    mark_strict(&inst);
                }
                break;
            case IR::Opcode::BitCastU32F32:
                if (!float_img_write_bitcasts.contains(&inst) && !is_safe_u32f32_bitcast(inst)) {
                    mark_strict(&inst);
                }
                break;
            case IR::Opcode::BitCastF32U32:
                if (!float_img_read_bitcasts.contains(&inst) && !is_safe_f32u32_bitcast(inst)) {
                    mark_strict(&inst);
                }
                break;
            case IR::Opcode::SetFragDepth:
            case IR::Opcode::ConvertS16F32:
            case IR::Opcode::ConvertS32F32:
            case IR::Opcode::ConvertS64F32:
            case IR::Opcode::ConvertU16F32:
            case IR::Opcode::ConvertU32F32:
            case IR::Opcode::ConvertU64F32:
                mark_strict(&inst);
                mark_strict_cd(&inst);
                break;
            case IR::Opcode::SetSampleMask:
            case IR::Opcode::SetAttribute:
            case IR::Opcode::SetAttributeIndexed:
            case IR::Opcode::SetPatch:
            case IR::Opcode::DemoteToHelperInvocation:
            case IR::Opcode::PhiMove:
            case IR::Opcode::BitCastU16F16:
            case IR::Opcode::BitCastU64F64:
            case IR::Opcode::BitCastF16U16:
            case IR::Opcode::BitCastF64U64:
            case IR::Opcode::FPIsNan32:
                mark_strict(&inst);
                mark_strict_fwd(&inst);
                break;
            case IR::Opcode::FPRecip32:
                mark_strict(&inst);
                if (!w93_pbr_fp16) {
                    mark_strict_fwd(&inst);
                }
                break;
            case IR::Opcode::SelectF32:
                if (ctx.stage == Stage::Fragment && !w88_safe) {
                    mark_strict(&inst);
                }
                break;
            case IR::Opcode::FPRecipSqrt32:
            case IR::Opcode::FPSqrt:
            case IR::Opcode::FPExp2:
            case IR::Opcode::FPLog2: {
                bool skip_fwd = (w93_pbr_fp16 || w98_cs_fp16 ||
                                 (Shader::W106CsFp16ExpandEnabled() && w93_cs_fp16)) &&
                                op == IR::Opcode::FPRecipSqrt32;
                if (!skip_fwd && Shader::W107SfuBoundedFwdFp16Enabled() &&
                    (w93_pbr_fp16 || w98_cs_fp16 || w93_cs_fp16)) {
                    if (op == IR::Opcode::FPSqrt) {
                        skip_fwd = true;
                    } else if (op == IR::Opcode::FPExp2 && inst.NumArgs() >= 1U) {
                        const IR::Inst* const arg0{inst.Arg(0).TryInstRecursive()};
                        if (arg0) {
                            const IR::Opcode aop{arg0->GetOpcode()};
                            if (aop == IR::Opcode::FPNeg32) {
                                skip_fwd = true;
                            } else if (aop == IR::Opcode::FPMul32 && arg0->NumArgs() >= 2U) {
                                const bool has_neg_imm =
                                    (arg0->Arg(0).IsImmediate() && arg0->Arg(0).F32() <= 0.0f) ||
                                    (arg0->Arg(1).IsImmediate() && arg0->Arg(1).F32() <= 0.0f);
                                if (has_neg_imm) {
                                    skip_fwd = true;
                                }
                            }
                        }
                    }
                }
                if (!skip_fwd) {
                    mark_strict_fwd(&inst);
                }
                bool allow_sfu = false;
                if (ctx.stage == Stage::Fragment) {
                    static const bool allow_fp16_sfu_frag = [] {
                        const char* e = std::getenv("RX_VK_FP16_SFU_FRAG");
                        return e && e[0] == '1';
                    }();
                    allow_sfu = allow_fp16_sfu_frag;
                } else {
                    static const bool allow_fp16_sfu = [] {
                        const char* e = std::getenv("RX_VK_FP16_SFU");
                        return e && e[0] == '1';
                    }();
                    allow_sfu = allow_fp16_sfu;
                }
                if (!allow_sfu) {
                    mark_strict(&inst);
                }
                break;
            }
            case IR::Opcode::FPSin:
            case IR::Opcode::FPCos:
            case IR::Opcode::FPFloor32:
            case IR::Opcode::FPCeil32:
            case IR::Opcode::FPTrunc32:
            case IR::Opcode::FPRoundEven32:
            case IR::Opcode::DPdxFine:
            case IR::Opcode::DPdyFine:
            case IR::Opcode::DPdxCoarse:
            case IR::Opcode::DPdyCoarse:
                mark_strict(&inst);
                mark_strict_cd(&inst);
                mark_strict_fwd(&inst);
                break;
            case IR::Opcode::FSwizzleAdd:
            case IR::Opcode::ShuffleIndex:
            case IR::Opcode::ShuffleUp:
            case IR::Opcode::ShuffleDown:
            case IR::Opcode::ShuffleButterfly:
            case IR::Opcode::QuadBroadcast:
            case IR::Opcode::QuadSwap:
            case IR::Opcode::LoadGlobalU8:
            case IR::Opcode::LoadGlobalS8:
            case IR::Opcode::LoadGlobalU16:
            case IR::Opcode::LoadGlobalS16:
            case IR::Opcode::LoadGlobal32:
            case IR::Opcode::LoadGlobal64:
            case IR::Opcode::LoadGlobal128:
            case IR::Opcode::LoadStorageU8:
            case IR::Opcode::LoadStorageS8:
            case IR::Opcode::LoadStorageU16:
            case IR::Opcode::LoadStorageS16:
            case IR::Opcode::LoadStorage32:
            case IR::Opcode::LoadStorage64:
            case IR::Opcode::LoadStorage128:
                mark_strict(&inst);
                if (!w93_pbr_fp16) {
                    mark_strict_fwd(&inst);
                }
                break;
            case IR::Opcode::LoadLocal:
            case IR::Opcode::LoadSharedU8:
            case IR::Opcode::LoadSharedS8:
            case IR::Opcode::LoadSharedU16:
            case IR::Opcode::LoadSharedS16:
            case IR::Opcode::LoadSharedU32:
            case IR::Opcode::LoadSharedU64:
            case IR::Opcode::LoadSharedU128:
                mark_strict(&inst);
                mark_strict_fwd(&inst);
                break;
            case IR::Opcode::Phi: {
                static const bool allow_fp16_phi = [] {
                    const char* e = std::getenv("RX_VK_FP16_PHI");
                    return !e || e[0] != '0';
                }();
                if (w88_safe) {
                    if (loop_header_phis.contains(&inst)) {
                        mark_strict(&inst);
                    }
                } else if (!allow_fp16_phi || inst.Type() != IR::Type::F32) {
                    mark_strict(&inst);
                }
                break;
            }
            case IR::Opcode::PackHalf2x16:
            case IR::Opcode::UnpackHalf2x16:
            case IR::Opcode::PackFloat2x16:
            case IR::Opcode::UnpackFloat2x16:
            case IR::Opcode::FPOrdEqual32:
            case IR::Opcode::FPUnordEqual32:
            case IR::Opcode::FPOrdNotEqual32:
            case IR::Opcode::FPUnordNotEqual32:
            case IR::Opcode::FPOrdLessThan32:
            case IR::Opcode::FPUnordLessThan32:
            case IR::Opcode::FPOrdGreaterThan32:
            case IR::Opcode::FPUnordGreaterThan32:
            case IR::Opcode::FPOrdLessThanEqual32:
            case IR::Opcode::FPUnordLessThanEqual32:
            case IR::Opcode::FPOrdGreaterThanEqual32:
            case IR::Opcode::FPUnordGreaterThanEqual32: {
                static const bool allow_fp16_phi = [] {
                    const char* e = std::getenv("RX_VK_FP16_PHI");
                    return !e || e[0] != '0';
                }();
                if (!allow_fp16_phi) {
                    mark_strict(&inst);
                }
                break;
            }
            default:
                if (inst.MayHaveSideEffects()) {
                    mark_strict(&inst);
                }
                break;
            }
        }
    }

    while (!worklist_cd.empty()) {
        const IR::Inst* const cur{worklist_cd.back()};
        worklist_cd.pop_back();
        const size_t n{cur->NumArgs()};
        for (size_t i = 0; i < n; ++i) {
            mark_val_strict_cd(cur->Arg(i));
        }
    }
    if (w88_safe) {
        const auto is_bounded_clamp_barrier =
            [allow_rsqrt = (w93_pbr_fp16 || w98_cs_fp16 ||
                            (Shader::W106CsFp16ExpandEnabled() && w93_cs_fp16)),
             allow_w107_sfu = (Shader::W107SfuBoundedFwdFp16Enabled() &&
                               (w93_pbr_fp16 || w98_cs_fp16 || w93_cs_fp16))](const IR::Inst* inst) noexcept -> bool {
            const IR::Opcode op{inst->GetOpcode()};
            if (op == IR::Opcode::FPSaturate32) {
                return true;
            }
            if (allow_w107_sfu) {
                if (op == IR::Opcode::FPSqrt) {
                    return true;
                }
                if (op == IR::Opcode::FPExp2 && inst->NumArgs() >= 1U) {
                    const IR::Inst* const arg0{inst->Arg(0).TryInstRecursive()};
                    if (arg0) {
                        const IR::Opcode aop{arg0->GetOpcode()};
                        if (aop == IR::Opcode::FPNeg32) {
                            return true;
                        }
                        if (aop == IR::Opcode::FPMul32 && arg0->NumArgs() >= 2U) {
                            const bool has_neg_imm =
                                (arg0->Arg(0).IsImmediate() && arg0->Arg(0).F32() <= 0.0f) ||
                                (arg0->Arg(1).IsImmediate() && arg0->Arg(1).F32() <= 0.0f);
                            if (has_neg_imm) {
                                return true;
                            }
                        }
                    }
                }
            }
            if (allow_rsqrt) {
                if (op == IR::Opcode::FPRecipSqrt32) {
                    return true;
                }
                if (op == IR::Opcode::FPMul32 && inst->NumArgs() >= 2U) {
                    const IR::Inst* const a0{inst->Arg(0).TryInstRecursive()};
                    const IR::Inst* const a1{inst->Arg(1).TryInstRecursive()};
                    if ((a0 && a0->GetOpcode() == IR::Opcode::FPRecipSqrt32) ||
                        (a1 && a1->GetOpcode() == IR::Opcode::FPRecipSqrt32)) {
                        return true;
                    }
                }
            }
            if (op == IR::Opcode::FPOrdEqual32 || op == IR::Opcode::FPUnordEqual32 ||
                op == IR::Opcode::FPOrdNotEqual32 || op == IR::Opcode::FPUnordNotEqual32 ||
                op == IR::Opcode::FPOrdLessThan32 || op == IR::Opcode::FPUnordLessThan32 ||
                op == IR::Opcode::FPOrdGreaterThan32 || op == IR::Opcode::FPUnordGreaterThan32 ||
                op == IR::Opcode::FPOrdLessThanEqual32 || op == IR::Opcode::FPUnordLessThanEqual32 ||
                op == IR::Opcode::FPOrdGreaterThanEqual32 ||
                op == IR::Opcode::FPUnordGreaterThanEqual32) {
                return true;
            }
            if (op == IR::Opcode::FPClamp32 && inst->NumArgs() >= 3U &&
                inst->Arg(1).IsImmediate() && inst->Arg(2).IsImmediate()) {
                const f32 lo{inst->Arg(1).F32()};
                const f32 hi{inst->Arg(2).F32()};
                return std::isfinite(lo) && std::isfinite(hi) && std::fabs(lo) <= 64.0f &&
                       std::fabs(hi) <= 64.0f;
            }
            const auto imm_f32_in_range = [](const IR::Value& v) noexcept -> bool {
                if (!v.IsImmediate()) {
                    return false;
                }
                const f32 f{v.F32()};
                return std::isfinite(f) && std::fabs(f) <= 64.0f;
            };
            if (op == IR::Opcode::FPMin32 && inst->NumArgs() >= 2U) {
                const IR::Inst* inner{nullptr};
                if (imm_f32_in_range(inst->Arg(1))) {
                    inner = inst->Arg(0).TryInstRecursive();
                } else if (imm_f32_in_range(inst->Arg(0))) {
                    inner = inst->Arg(1).TryInstRecursive();
                }
                if (inner && inner->GetOpcode() == IR::Opcode::FPMax32 && inner->NumArgs() >= 2U &&
                    (imm_f32_in_range(inner->Arg(0)) || imm_f32_in_range(inner->Arg(1)))) {
                    return true;
                }
            }
            if (op == IR::Opcode::FPMax32 && inst->NumArgs() >= 2U) {
                const IR::Inst* inner{nullptr};
                if (imm_f32_in_range(inst->Arg(1))) {
                    inner = inst->Arg(0).TryInstRecursive();
                } else if (imm_f32_in_range(inst->Arg(0))) {
                    inner = inst->Arg(1).TryInstRecursive();
                }
                if (inner && inner->GetOpcode() == IR::Opcode::FPMin32 && inner->NumArgs() >= 2U &&
                    (imm_f32_in_range(inner->Arg(0)) || imm_f32_in_range(inner->Arg(1)))) {
                    return true;
                }
            }
            return false;
        };
        while (!worklist_fwd.empty()) {
            const IR::Inst* const cur{worklist_fwd.back()};
            worklist_fwd.pop_back();
            if (is_bounded_clamp_barrier(cur)) {
                continue;
            }
            if (const auto uit = uses.find(cur); uit != uses.end()) {
                for (const IR::Inst* const u : uit->second) {
                    mark_strict_fwd(u);
                }
            }
        }
    }
    while (!worklist.empty()) {
        const IR::Inst* const cur{worklist.back()};
        worklist.pop_back();
        const bool is_loop_accum_add =
            w88_safe && cur->GetOpcode() == IR::Opcode::FPAdd32 && cur->NumArgs() >= 2U &&
            !strict_coord_or_depth.contains(cur);
        const bool is_loop_accum_fma =
            w88_safe && Shader::W107FmaLoopFp16Enabled() &&
            cur->GetOpcode() == IR::Opcode::FPFma32 && cur->NumArgs() >= 3U &&
            !strict_coord_or_depth.contains(cur);
        const IR::Inst* const a0{is_loop_accum_add ? cur->Arg(0).TryInstRecursive() : nullptr};
        const IR::Inst* const a1{is_loop_accum_add ? cur->Arg(1).TryInstRecursive() : nullptr};
        const IR::Inst* const a2{is_loop_accum_fma ? cur->Arg(2).TryInstRecursive() : nullptr};
        const bool a0_is_lphi{a0 && loop_header_phis.contains(a0)};
        const bool a1_is_lphi{a1 && loop_header_phis.contains(a1)};
        const bool a2_is_lphi{a2 && loop_header_phis.contains(a2)};
        const size_t n{cur->NumArgs()};
        for (size_t i = 0; i < n; ++i) {
            const IR::Inst* const src{cur->Arg(i).TryInstRecursive()};
            if (is_loop_accum_add && src) {
                if (i == 1U && a0_is_lphi && !a1_is_lphi && !strict_forward.contains(src)) {
                    continue;
                }
                if (i == 0U && a1_is_lphi && !a0_is_lphi && !strict_forward.contains(src)) {
                    continue;
                }
            }
            if (is_loop_accum_fma && src && a2_is_lphi && (i == 0U || i == 1U) &&
                !loop_header_phis.contains(src) && !strict_forward.contains(src)) {
                continue;
            }
            mark_strict(src);
        }
    }

    static const bool allow_fp16_epilogue{[] {
        const char* const e{std::getenv("RX_VK_FP16_EPILOGUE")};
        return (e && e[0] == '1') || Shader::W108FragFp16EpilogueEnabled() ||
               Shader::W155FsFp16CloseEnabled();
    }()};
    static const bool allow_fp16_color_sam{[] {
        const char* const e{std::getenv("RX_VK_FP16_COLOR_SAM")};
        return !e || e[0] != '0';
    }()};
    const bool w115_float_rt0{!ctx.runtime_info.color_output_masks_valid ||
                              (ctx.runtime_info.color_output_float_mask & 1u) != 0u};
    const auto is_implicit_color_sam = [&](const IR::Inst& inst) -> bool {
        const IR::Opcode op{inst.GetOpcode()};
        const bool is_impl = op == IR::Opcode::ImageSampleImplicitLod ||
                             op == IR::Opcode::BindlessImageSampleImplicitLod ||
                             op == IR::Opcode::BoundImageSampleImplicitLod;
        const bool is_expl = ((Shader::W107FragExplicitSamFp16Enabled() && w115_float_rt0) ||
                              Shader::W108FragSamFp16ExpandEnabled()) &&
                             (op == IR::Opcode::ImageSampleExplicitLod ||
                              op == IR::Opcode::BindlessImageSampleExplicitLod ||
                              op == IR::Opcode::BoundImageSampleExplicitLod);
        return (is_impl || is_expl) && IsFloatSampledTexture(ctx, inst);
    };
    std::array<bool, IR::NUM_GENERICS> attr_has_relaxed{};
    std::array<bool, IR::NUM_GENERICS> attr_has_strict{};
    std::array<bool, 8> rt_has_relaxed{};
    std::array<bool, 8> rt_has_strict{};
    u64 w88_relaxed_cnt{0U};
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            bool relaxed{!strict.contains(&inst) && !strict_forward.contains(&inst) &&
                         !((w93_pbr_fp16 || w93_cs_fp16 || w98_cs_fp16) && cbuf_only.contains(&inst)) &&
                         IsRelaxableColorOp(ctx, inst, float_img_read_bitcasts)};
            if (!relaxed && enable_frag && allow_fp16_color_sam &&
                !strict_coord_or_depth.contains(&inst) && !strict_forward.contains(&inst)) {
                if (is_implicit_color_sam(inst)) {
                    relaxed = true;
                } else if (inst.GetOpcode() == IR::Opcode::CompositeExtractF32x4) {
                    if (const IR::Inst* const src = inst.Arg(0).TryInstRecursive();
                        src && is_implicit_color_sam(*src) &&
                        !strict_coord_or_depth.contains(src) && !strict_forward.contains(src)) {
                        relaxed = true;
                    }
                }
            }
            if (!relaxed && Shader::W106CsSamFp16Enabled() &&
                (w93_cs_fp16 || (Shader::W108FragSamFp16ExpandEnabled() && Shader::W106CsFp16ExpandEnabled() && w98_cs_fp16)) &&
                !strict_coord_or_depth.contains(&inst) && !strict_forward.contains(&inst)) {
                const auto is_cs_explicit_float_sam = [&](const IR::Inst& si) -> bool {
                    const IR::Opcode sop{si.GetOpcode()};
                    return (sop == IR::Opcode::ImageSampleExplicitLod ||
                            sop == IR::Opcode::BindlessImageSampleExplicitLod ||
                            sop == IR::Opcode::BoundImageSampleExplicitLod) &&
                           IsFloatSampledTexture(ctx, si);
                };
                if (is_cs_explicit_float_sam(inst)) {
                    relaxed = true;
                } else if (inst.GetOpcode() == IR::Opcode::CompositeExtractF32x4) {
                    if (const IR::Inst* const src = inst.Arg(0).TryInstRecursive();
                        src && is_cs_explicit_float_sam(*src) &&
                        !strict_coord_or_depth.contains(src) && !strict_forward.contains(src)) {
                        relaxed = true;
                    }
                }
            }
            if (relaxed) {
                ctx.relaxed_fp32_insts.insert(&inst);
                ++w88_relaxed_cnt;
            }
            if (enable_frag && inst.GetOpcode() == IR::Opcode::GetAttribute) {
                const IR::Attribute attr{inst.Arg(0).Attribute()};
                if (IR::IsGeneric(attr)) {
                    if (ctx.runtime_info.pack_varyings) {
                        const u32 idx{IR::GenericAttributeIndex(attr)};
                        const u32 elem{IR::GenericAttributeElement(attr)};
                        const VaryingSlot& slot = ctx.runtime_info.packed_varyings[idx * 4 + elem];
                        if (slot.location < 32) {
                            (relaxed ? attr_has_relaxed[slot.location]
                                     : attr_has_strict[slot.location]) = true;
                        }
                    } else {
                        const u32 idx{IR::GenericAttributeIndex(attr)};
                        (relaxed ? attr_has_relaxed[idx] : attr_has_strict[idx]) = true;
                    }
                }
            }
            if (enable_frag && allow_fp16_epilogue &&
                inst.GetOpcode() == IR::Opcode::SetFragColor &&
                inst.Arg(0).IsImmediate() && inst.Arg(0).U32() < 8 &&
                ctx.runtime_info.color_output_types[inst.Arg(0).U32()] == AttributeType::Float) {
                const u32 rt{inst.Arg(0).U32()};
                if (const IR::Inst* const val_inst = inst.Arg(2).TryInstRecursive()) {
                    (ctx.relaxed_fp32_insts.contains(val_inst) ? rt_has_relaxed[rt]
                                                               : rt_has_strict[rt]) = true;
                }
            }
        }
    }
    if (enable_frag) {
        for (u32 idx = 0; idx < IR::NUM_GENERICS; ++idx) {
            const Id var_id = ctx.runtime_info.pack_varyings ? ctx.packed_input_vars[idx].id
                                                             : ctx.input_generics[idx].id;
            if (attr_has_relaxed[idx] && !attr_has_strict[idx] && Sirit::ValidId(var_id)) {
                ctx.MarkRelaxedPrecision(var_id);
            }
        }
        if (allow_fp16_epilogue) {
            for (u32 rt = 0; rt < 8; ++rt) {
                if (rt_has_relaxed[rt] && !rt_has_strict[rt] && Sirit::ValidId(ctx.frag_color[rt])) {
                    ctx.MarkRelaxedPrecision(ctx.frag_color[rt]);
                }
            }
        }
    }
    ctx.frag_fp16_active = !ctx.relaxed_fp32_insts.empty();
    if (w88_safe && w88_relaxed_cnt > 0U) {
        if (enable_frag) {
            Shader::GetW88Stats().fp16_fs_relaxed.fetch_add(w88_relaxed_cnt,
                                                            std::memory_order_relaxed);
        } else if (enable_compute) {
            Shader::GetW88Stats().fp16_cs_relaxed.fetch_add(w88_relaxed_cnt,
                                                            std::memory_order_relaxed);
        }
    }
}

void ComputeBoundedFp16(EmitContext& ctx, const IR::Program& program) {
    if (!Shader::W82Bounded16BitEnabled() ||
        (program.stage != Stage::Fragment && program.stage != Stage::Compute)) {
        return;
    }
    constexpr f32 kInf{std::numeric_limits<f32>::infinity()};
    struct FpInterval {
        f32 lo{-kInf};
        f32 hi{kInf};
        [[nodiscard]] bool known() const noexcept {
            return std::isfinite(lo) && std::isfinite(hi) && lo <= hi;
        }
        [[nodiscard]] bool bounded64() const noexcept {
            return known() && std::fabs(lo) <= 64.0f && std::fabs(hi) <= 64.0f;
        }
    };
    const size_t n_blocks{program.blocks.size()};
    std::unordered_map<const IR::Block*, u32> blk_idx;
    blk_idx.reserve(n_blocks);
    for (size_t i = 0; i < n_blocks; ++i) {
        blk_idx.emplace(program.blocks[i], static_cast<u32>(i));
    }
    std::unordered_map<const IR::Inst*, FpInterval> intervals;
    std::unordered_set<const IR::Inst*> bounded_sam_sources;
    const auto get_iv = [&](const IR::Value& v) -> FpInterval {
        const IR::Value r{v.Resolve()};
        if (r.IsImmediate() && r.Type() == IR::Type::F32) {
            const f32 c{r.F32()};
            if (std::isfinite(c)) {
                return {c, c};
            }
            return {};
        }
        if (const IR::Inst* const inst = r.TryInstRecursive()) {
            if (const auto it = intervals.find(inst); it != intervals.end()) {
                return it->second;
            }
        }
        return {};
    };
    const auto is_non_cyclic_f32_phi = [&](const IR::Inst& inst, u32 cur_blk_idx) -> bool {
        if (inst.GetOpcode() != IR::Opcode::Phi || inst.Type() != IR::Type::F32) {
            return false;
        }
        const size_t n{inst.NumArgs()};
        if (n == 0U) {
            return false;
        }
        for (size_t i = 0; i < n; ++i) {
            const IR::Block* const src_blk{inst.PhiBlock(i)};
            const auto it{blk_idx.find(src_blk)};
            if (it == blk_idx.end() || it->second >= cur_blk_idx) {
                return false;
            }
        }
        return true;
    };
    const auto contains_sq_of = [](const IR::Value& sum_val, const IR::Value& v) -> bool {
        const IR::Value vr{v.Resolve()};
        const auto is_v_sq = [&](const IR::Value& x) -> bool {
            const IR::Inst* const m{x.Resolve().TryInstRecursive()};
            return m && m->GetOpcode() == IR::Opcode::FPMul32 &&
                   m->Arg(0).Resolve() == vr && m->Arg(1).Resolve() == vr;
        };
        const auto check_node = [&](const auto& self, const IR::Value& cur, int depth) -> bool {
            if (depth > 4) {
                return false;
            }
            if (is_v_sq(cur)) {
                return true;
            }
            const IR::Inst* const ci{cur.Resolve().TryInstRecursive()};
            if (!ci) {
                return false;
            }
            if (ci->GetOpcode() == IR::Opcode::FPFma32) {
                if (ci->Arg(0).Resolve() == vr && ci->Arg(1).Resolve() == vr) {
                    return true;
                }
                return self(self, ci->Arg(2), depth + 1);
            }
            if (ci->GetOpcode() == IR::Opcode::FPAdd32) {
                return self(self, ci->Arg(0), depth + 1) || self(self, ci->Arg(1), depth + 1);
            }
            if (ci->GetOpcode() == IR::Opcode::FPMax32) {
                return self(self, ci->Arg(0), depth + 1) || self(self, ci->Arg(1), depth + 1);
            }
            return false;
        };
        return check_node(check_node, sum_val, 0);
    };
    const auto mul_iv = [](const FpInterval& a, const FpInterval& b) -> FpInterval {
        if (!a.known() || !b.known()) {
            return {};
        }
        const f32 p0{a.lo * b.lo};
        const f32 p1{a.lo * b.hi};
        const f32 p2{a.hi * b.lo};
        const f32 p3{a.hi * b.hi};
        const f32 lo{(std::min)({p0, p1, p2, p3})};
        const f32 hi{(std::max)({p0, p1, p2, p3})};
        if (!std::isfinite(lo) || !std::isfinite(hi)) {
            return {};
        }
        return {lo, hi};
    };
    // 4 RPO forward passes
    for (int pass = 0; pass < 4; ++pass) {
        for (size_t bi = 0; bi < n_blocks; ++bi) {
            const IR::Block* const block{program.blocks[bi]};
            for (const IR::Inst& inst : block->Instructions()) {
                const IR::Opcode op{inst.GetOpcode()};
                FpInterval out{};
                switch (op) {
                case IR::Opcode::FPSaturate32:
                    out = {0.0f, 1.0f};
                    break;
                case IR::Opcode::FPClamp32: {
                    const FpInterval c0{get_iv(inst.Arg(1))};
                    const FpInterval c1{get_iv(inst.Arg(2))};
                    if (c0.known() && c1.known() && c0.lo <= c1.hi) {
                        out = {c0.lo, c1.hi};
                        const FpInterval x{get_iv(inst.Arg(0))};
                        if (x.known()) {
                            out.lo = (std::max)(out.lo, (std::min)(x.lo, c1.hi));
                            out.hi = (std::min)(out.hi, (std::max)(x.hi, c0.lo));
                        }
                    }
                    break;
                }
                case IR::Opcode::FPSin:
                case IR::Opcode::FPCos:
                    out = {-1.0f, 1.0f};
                    break;
                case IR::Opcode::FPExp2: {
                    const FpInterval x{get_iv(inst.Arg(0))};
                    if (x.known() && x.lo >= -12.0f && x.hi <= 0.0f) {
                        out = {std::exp2(x.lo), std::exp2(x.hi)};
                    }
                    break;
                }
                case IR::Opcode::ConvertF32U32: {
                    const IR::Inst* const u{inst.Arg(0).Resolve().TryInstRecursive()};
                    if (u) {
                        if (u->GetOpcode() == IR::Opcode::BitFieldUExtract) {
                            const IR::Value w{u->Arg(2).Resolve()};
                            if (w.IsImmediate() && w.Type() == IR::Type::U32 && w.U32() >= 1U &&
                                w.U32() <= 16U) {
                                out = {0.0f, static_cast<f32>((1U << w.U32()) - 1U)};
                            }
                        } else if (u->GetOpcode() == IR::Opcode::BitwiseAnd32) {
                            for (size_t k = 0; k < 2; ++k) {
                                const IR::Value m{u->Arg(k).Resolve()};
                                if (m.IsImmediate() && m.Type() == IR::Type::U32 &&
                                    m.U32() <= 65535U) {
                                    out = {0.0f, static_cast<f32>(m.U32())};
                                    break;
                                }
                            }
                        }
                    }
                    break;
                }
                case IR::Opcode::ImageSampleImplicitLod:
                case IR::Opcode::ImageSampleExplicitLod:
                case IR::Opcode::ImageSampleDrefImplicitLod:
                case IR::Opcode::ImageSampleDrefExplicitLod:
                case IR::Opcode::BindlessImageSampleImplicitLod:
                case IR::Opcode::BindlessImageSampleExplicitLod:
                case IR::Opcode::BindlessImageSampleDrefImplicitLod:
                case IR::Opcode::BindlessImageSampleDrefExplicitLod:
                case IR::Opcode::BoundImageSampleImplicitLod:
                case IR::Opcode::BoundImageSampleExplicitLod:
                case IR::Opcode::BoundImageSampleDrefImplicitLod:
                case IR::Opcode::BoundImageSampleDrefExplicitLod:
                case IR::Opcode::ImageFetch:
                case IR::Opcode::BindlessImageFetch:
                case IR::Opcode::BoundImageFetch:
                    if (inst.Flags<IR::TextureInstInfo>().relaxed_precision != 0) {
                        out = {-1.0f, 1.0f};
                        bounded_sam_sources.insert(&inst);
                    }
                    break;
                case IR::Opcode::CompositeExtractF32x2:
                case IR::Opcode::CompositeExtractF32x3:
                case IR::Opcode::CompositeExtractF32x4:
                    out = get_iv(inst.Arg(0));
                    if (const IR::Inst* const src = inst.Arg(0).Resolve().TryInstRecursive();
                        src && bounded_sam_sources.contains(src)) {
                        bounded_sam_sources.insert(&inst);
                    }
                    break;
                case IR::Opcode::FPAdd32: {
                    const FpInterval a{get_iv(inst.Arg(0))};
                    const FpInterval b{get_iv(inst.Arg(1))};
                    if (a.known() && b.known()) {
                        out = {a.lo + b.lo, a.hi + b.hi};
                    }
                    break;
                }
                case IR::Opcode::FPMul32: {
                    const FpInterval a{get_iv(inst.Arg(0))};
                    const FpInterval b{get_iv(inst.Arg(1))};
                    out = mul_iv(a, b);
                    if (!out.bounded64()) {
                        // Normalized vector: v * rsq(sum_sq containing v*v) -> [-1, 1]
                        for (size_t k = 0; k < 2; ++k) {
                            const IR::Inst* const rsq{
                                inst.Arg(k).Resolve().TryInstRecursive()};
                            if (rsq && rsq->GetOpcode() == IR::Opcode::FPRecipSqrt32 &&
                                contains_sq_of(rsq->Arg(0), inst.Arg(1U - k))) {
                                out = {-1.0f, 1.0f};
                                break;
                            }
                        }
                    }
                    break;
                }
                case IR::Opcode::FPFma32: {
                    const FpInterval ab{mul_iv(get_iv(inst.Arg(0)), get_iv(inst.Arg(1)))};
                    const FpInterval c{get_iv(inst.Arg(2))};
                    if (ab.known() && c.known()) {
                        out = {ab.lo + c.lo, ab.hi + c.hi};
                    }
                    break;
                }
                case IR::Opcode::FPNeg32: {
                    const FpInterval a{get_iv(inst.Arg(0))};
                    if (a.known()) {
                        out = {-a.hi, -a.lo};
                    }
                    break;
                }
                case IR::Opcode::FPAbs32: {
                    const FpInterval a{get_iv(inst.Arg(0))};
                    if (a.known()) {
                        const f32 lo{(a.lo <= 0.0f && a.hi >= 0.0f)
                                         ? 0.0f
                                         : (std::min)(std::fabs(a.lo), std::fabs(a.hi))};
                        const f32 hi{(std::max)(std::fabs(a.lo), std::fabs(a.hi))};
                        out = {lo, hi};
                    }
                    break;
                }
                case IR::Opcode::FPMin32: {
                    const FpInterval a{get_iv(inst.Arg(0))};
                    const FpInterval b{get_iv(inst.Arg(1))};
                    if (a.known() && b.known()) {
                        out = {(std::min)(a.lo, b.lo), (std::min)(a.hi, b.hi)};
                    }
                    break;
                }
                case IR::Opcode::FPMax32: {
                    const FpInterval a{get_iv(inst.Arg(0))};
                    const FpInterval b{get_iv(inst.Arg(1))};
                    if (a.known() && b.known()) {
                        out = {(std::max)(a.lo, b.lo), (std::max)(a.hi, b.hi)};
                    }
                    break;
                }
                case IR::Opcode::SelectF32: {
                    const FpInterval a{get_iv(inst.Arg(1))};
                    const FpInterval b{get_iv(inst.Arg(2))};
                    if (a.known() && b.known()) {
                        out = {(std::min)(a.lo, b.lo), (std::max)(a.hi, b.hi)};
                    }
                    break;
                }
                case IR::Opcode::Phi: {
                    if (is_non_cyclic_f32_phi(inst, static_cast<u32>(bi))) {
                        f32 lo{kInf};
                        f32 hi{-kInf};
                        bool all_known{true};
                        for (size_t k = 0; k < inst.NumArgs(); ++k) {
                            const FpInterval iv{get_iv(inst.Arg(k))};
                            if (!iv.known()) {
                                all_known = false;
                                break;
                            }
                            lo = (std::min)(lo, iv.lo);
                            hi = (std::max)(hi, iv.hi);
                        }
                        if (all_known && lo <= hi) {
                            out = {lo, hi};
                        }
                    }
                    break;
                }
                default:
                    break;
                }
                if (out.known()) {
                    intervals[&inst] = out;
                }
            }
        }
    }
    // Collect strict candidate set
    std::unordered_set<const IR::Inst*> cand;
    for (size_t bi = 0; bi < n_blocks; ++bi) {
        for (const IR::Inst& inst : program.blocks[bi]->Instructions()) {
            if (inst.HasAssociatedPseudoOperation()) {
                continue;
            }
            const IR::Opcode op{inst.GetOpcode()};
            bool allowed{false};
            bool has_fp_control{false};
            bool inputs_must_be_bounded{true};
            switch (op) {
            case IR::Opcode::FPAdd32:
            case IR::Opcode::FPMul32:
            case IR::Opcode::FPFma32:
            case IR::Opcode::FPNeg32:
            case IR::Opcode::FPAbs32:
            case IR::Opcode::FPMin32:
            case IR::Opcode::FPMax32:
                allowed = true;
                has_fp_control = true;
                break;
            case IR::Opcode::FPSaturate32:
            case IR::Opcode::FPClamp32:
                allowed = true;
                has_fp_control = true;
                inputs_must_be_bounded = false;
                break;
            case IR::Opcode::SelectF32:
            case IR::Opcode::CompositeExtractF32x2:
            case IR::Opcode::CompositeExtractF32x3:
            case IR::Opcode::CompositeExtractF32x4:
                allowed = true;
                break;
            case IR::Opcode::Phi:
                allowed = is_non_cyclic_f32_phi(inst, static_cast<u32>(bi));
                break;
            default:
                break;
            }
            if (!allowed) {
                continue;
            }
            if (has_fp_control && inst.Flags<IR::FpControl>().no_contraction) {
                continue;
            }
            const auto it = intervals.find(&inst);
            if (it == intervals.end() || !it->second.bounded64()) {
                continue;
            }
            if ((std::max)(std::fabs(it->second.lo), std::fabs(it->second.hi)) < 1e-3f) {
                continue;
            }
            if (inputs_must_be_bounded) {
                bool args_ok{true};
                const size_t start_arg{(op == IR::Opcode::SelectF32) ? 1U : 0U};
                const size_t end_arg{
                    (op == IR::Opcode::CompositeExtractF32x2 ||
                     op == IR::Opcode::CompositeExtractF32x3 ||
                     op == IR::Opcode::CompositeExtractF32x4)
                        ? 1U
                        : inst.NumArgs()};
                for (size_t k = start_arg; k < end_arg; ++k) {
                    if (!get_iv(inst.Arg(k)).bounded64()) {
                        args_ok = false;
                        break;
                    }
                }
                if (!args_ok) {
                    continue;
                }
            }
            cand.insert(&inst);
        }
    }
    if (cand.empty()) {
        return;
    }
    // Zero-conversion-churn filter: require at least one relaxed operand/source or relaxed consumer
    std::unordered_set<const IR::Inst*> has_relaxed_neighbor;
    for (const IR::Inst* const inst : cand) {
        const size_t n{inst->NumArgs()};
        for (size_t k = 0; k < n; ++k) {
            const IR::Inst* const src{inst->Arg(k).Resolve().TryInstRecursive()};
            if (!src) {
                continue;
            }
            if (cand.contains(src) || ctx.relaxed_fp32_insts.contains(src) ||
                bounded_sam_sources.contains(src)) {
                has_relaxed_neighbor.insert(inst);
                if (cand.contains(src)) {
                    has_relaxed_neighbor.insert(src);
                }
            }
        }
    }
    u64 added{0U};
    for (const IR::Inst* const inst : has_relaxed_neighbor) {
        if (ctx.relaxed_fp32_insts.insert(inst).second) {
            ++added;
        }
    }
    if (added > 0U) {
        ctx.frag_fp16_active = true;
        Shader::GetW82Ir3Stats().fp16_ops.fetch_add(added, std::memory_order_relaxed);
    }
}

void ComputeBoundedU16(EmitContext& ctx, const IR::Program& program) {
    if (!(Shader::W83BoundedU16Enabled() || Shader::W82Bounded16BitEnabled()) ||
        !ctx.profile.support_int16 ||
        (program.stage != Stage::Compute && program.stage != Stage::Mesh &&
         program.stage != Stage::Fragment)) {
        return;
    }
    std::unordered_map<const IR::Inst*, u32> max_val;
    const auto get_max = [&](const IR::Value& v) -> u32 {
        const IR::Value r{v.Resolve()};
        if (r.IsImmediate() && r.Type() == IR::Type::U32) {
            return r.U32();
        }
        if (const IR::Inst* const inst = r.TryInstRecursive()) {
            if (const auto it = max_val.find(inst); it != max_val.end()) {
                return it->second;
            }
        }
        return UINT32_MAX;
    };
    for (int pass = 0; pass < 2; ++pass) {
        for (const IR::Block* const block : program.blocks) {
            for (const IR::Inst& inst : block->Instructions()) {
                if (inst.HasAssociatedPseudoOperation()) {
                    continue;
                }
                const IR::Opcode op{inst.GetOpcode()};
                u32 mv{UINT32_MAX};
                switch (op) {
                case IR::Opcode::BitFieldUExtract: {
                    const IR::Value w{inst.Arg(2).Resolve()};
                    if (w.IsImmediate() && w.Type() == IR::Type::U32 && w.U32() >= 1U &&
                        w.U32() <= 16U) {
                        mv = (1U << w.U32()) - 1U;
                    }
                    break;
                }
                case IR::Opcode::BitwiseAnd32: {
                    mv = (std::min)(get_max(inst.Arg(0)), get_max(inst.Arg(1)));
                    break;
                }
                case IR::Opcode::ShiftRightLogical32: {
                    const IR::Value s{inst.Arg(1).Resolve()};
                    if (s.IsImmediate() && s.Type() == IR::Type::U32 && s.U32() < 32U) {
                        const u32 a{get_max(inst.Arg(0))};
                        if (a != UINT32_MAX) {
                            mv = a >> s.U32();
                        }
                    }
                    break;
                }
                case IR::Opcode::UMin32:
                    mv = (std::min)(get_max(inst.Arg(0)), get_max(inst.Arg(1)));
                    break;
                case IR::Opcode::UMax32: {
                    const u32 a{get_max(inst.Arg(0))};
                    const u32 b{get_max(inst.Arg(1))};
                    if (a <= 65535U && b <= 65535U) {
                        mv = (std::max)(a, b);
                    }
                    break;
                }
                case IR::Opcode::LoadStorageU8:
                case IR::Opcode::LoadGlobalU8:
                case IR::Opcode::LoadSharedU8:
                case IR::Opcode::GetCbufU8:
                    mv = 255U;
                    break;
                case IR::Opcode::LoadStorageU16:
                case IR::Opcode::LoadGlobalU16:
                case IR::Opcode::LoadSharedU16:
                case IR::Opcode::GetCbufU16:
                    mv = 65535U;
                    break;
                case IR::Opcode::LaneId:
                    mv = 63U;
                    break;
                case IR::Opcode::LocalInvocationId: {
                    const u32 max_wg{(std::max)({program.workgroup_size[0],
                                                 program.workgroup_size[1],
                                                 program.workgroup_size[2]})};
                    if (max_wg > 0U && max_wg <= 65536U) {
                        mv = max_wg - 1U;
                    }
                    break;
                }
                case IR::Opcode::CompositeExtractU32x3: {
                    const IR::Inst* const src{inst.Arg(0).Resolve().TryInstRecursive()};
                    const IR::Value idx{inst.Arg(1).Resolve()};
                    if (src && src->GetOpcode() == IR::Opcode::LocalInvocationId &&
                        idx.IsImmediate() && idx.Type() == IR::Type::U32 && idx.U32() < 3U) {
                        const u32 dim{program.workgroup_size[idx.U32()]};
                        if (dim > 0U && dim <= 65536U) {
                            mv = dim - 1U;
                        }
                    }
                    break;
                }
                case IR::Opcode::IAdd32: {
                    const u32 a{get_max(inst.Arg(0))};
                    const u32 b{get_max(inst.Arg(1))};
                    if (a <= 65535U && b <= 65535U &&
                        static_cast<u64>(a) + static_cast<u64>(b) <= 65535ULL) {
                        mv = a + b;
                    }
                    break;
                }
                case IR::Opcode::IMul32: {
                    const u32 a{get_max(inst.Arg(0))};
                    const u32 b{get_max(inst.Arg(1))};
                    if (a <= 65535U && b <= 65535U &&
                        static_cast<u64>(a) * static_cast<u64>(b) <= 65535ULL) {
                        mv = a * b;
                    }
                    break;
                }
                case IR::Opcode::BitwiseOr32:
                case IR::Opcode::BitwiseXor32: {
                    const u32 a{get_max(inst.Arg(0))};
                    const u32 b{get_max(inst.Arg(1))};
                    if (a <= 65535U && b <= 65535U) {
                        mv = 65535U;
                    }
                    break;
                }
                case IR::Opcode::ShiftLeftLogical32: {
                    // Soundness exclusion (b): strict overflow guard!
                    const u32 a{get_max(inst.Arg(0))};
                    const u32 b{get_max(inst.Arg(1))};
                    if (a <= 65535U && b < 16U && (static_cast<u64>(a) << b) <= 65535ULL) {
                        mv = static_cast<u32>(static_cast<u64>(a) << b);
                    }
                    break;
                }
                case IR::Opcode::SelectU32: {
                    const u32 a{get_max(inst.Arg(1))};
                    const u32 b{get_max(inst.Arg(2))};
                    if (a <= 65535U && b <= 65535U) {
                        mv = (std::max)(a, b);
                    }
                    break;
                }
                default:
                    break;
                }
                if (mv <= 65535U) {
                    max_val[&inst] = mv;
                }
            }
        }
    }
    // Collect narrowable ops (strictly excluding Phi, signed ops, .CC pseudo-ops, overflowing Shl32)
    std::unordered_set<const IR::Inst*> cand;
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            if (inst.HasAssociatedPseudoOperation()) {
                continue;
            }
            const IR::Opcode op{inst.GetOpcode()};
            switch (op) {
            case IR::Opcode::IAdd32:
            case IR::Opcode::IMul32:
            case IR::Opcode::BitwiseAnd32:
            case IR::Opcode::BitwiseOr32:
            case IR::Opcode::BitwiseXor32:
            case IR::Opcode::ShiftLeftLogical32:
            case IR::Opcode::UMin32:
            case IR::Opcode::UMax32: {
                if (const auto it = max_val.find(&inst);
                    it != max_val.end() && it->second <= 65535U &&
                    get_max(inst.Arg(0)) <= 65535U && get_max(inst.Arg(1)) <= 65535U) {
                    cand.insert(&inst);
                }
                break;
            }
            case IR::Opcode::ShiftRightLogical32: {
                if (const auto it = max_val.find(&inst);
                    it != max_val.end() && it->second <= 65535U &&
                    get_max(inst.Arg(0)) <= 65535U && get_max(inst.Arg(1)) < 16U) {
                    cand.insert(&inst);
                }
                break;
            }
            case IR::Opcode::ULessThan:
            case IR::Opcode::ULessThanEqual:
            case IR::Opcode::UGreaterThan:
            case IR::Opcode::UGreaterThanEqual:
            case IR::Opcode::IEqual:
            case IR::Opcode::INotEqual: {
                if (inst.Arg(0).Type() == IR::Type::U32 && inst.Arg(1).Type() == IR::Type::U32 &&
                    get_max(inst.Arg(0)) <= 65535U && get_max(inst.Arg(1)) <= 65535U) {
                    cand.insert(&inst);
                }
                break;
            }
            default:
                break;
            }
        }
    }
    if (cand.size() < 2U) {
        return;
    }
    // Keep only connected components with >= 2 consecutive narrowable ops
    std::unordered_set<const IR::Inst*> has_cand_neighbor;
    for (const IR::Inst* const inst : cand) {
        for (size_t k = 0; k < inst->NumArgs(); ++k) {
            const IR::Inst* const src{inst->Arg(k).Resolve().TryInstRecursive()};
            if (src && cand.contains(src)) {
                has_cand_neighbor.insert(inst);
                has_cand_neighbor.insert(src);
            }
        }
    }
    if (has_cand_neighbor.empty()) {
        return;
    }
    ctx.narrow_u16_insts = std::move(has_cand_neighbor);
    if (!Sirit::ValidId(ctx.U16)) {
        ctx.AddCapability(spv::Capability::Int16);
        ctx.U16 = ctx.Name(ctx.TypeInt(16, false), "u16");
    }
    Shader::GetW82Ir3Stats().u16_ops.fetch_add(ctx.narrow_u16_insts.size(),
                                               std::memory_order_relaxed);
    Shader::GetW83GpuStats().bounded_u16.fetch_add(ctx.narrow_u16_insts.size(),
                                                   std::memory_order_relaxed);
}

// VGPR-W82-4A: Provably-bounded monotonic loop-induction OpTypeInt 16 OpPhi narrowing.
void ComputeLoopU16Phis(EmitContext& ctx, const IR::Program& program) {
    if (!Shader::W82VgprLoopU16SamEnabled() || !ctx.profile.support_int16) {
        return;
    }
    struct LoopInfo {
        const IR::Block* header{};
        std::unordered_set<const IR::Block*> blocks;
        std::vector<IR::Value> break_conds;
        std::vector<IR::Value> repeat_conds;
    };
    std::vector<LoopInfo> loops;
    std::vector<size_t> loop_stack;
    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::Loop: {
            const size_t idx{loops.size()};
            LoopInfo li;
            li.header = node.data.loop.body;
            loops.push_back(std::move(li));
            loop_stack.push_back(idx);
            break;
        }
        case IR::AbstractSyntaxNode::Type::Block:
            if (node.data.block) {
                for (const size_t idx : loop_stack) {
                    loops[idx].blocks.insert(node.data.block);
                }
            }
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            if (!loop_stack.empty() && !node.data.break_node.cond.IsEmpty()) {
                loops[loop_stack.back()].break_conds.push_back(node.data.break_node.cond);
            }
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            if (!loop_stack.empty()) {
                if (!node.data.repeat.cond.IsEmpty()) {
                    loops[loop_stack.back()].repeat_conds.push_back(node.data.repeat.cond);
                }
                loop_stack.pop_back();
            }
            break;
        default:
            break;
        }
    }
    if (loops.empty()) {
        return;
    }

    const auto provable_max_u32 = [](const IR::Value& raw) -> u32 {
        const IR::Value v{raw.Resolve()};
        if (v.IsImmediate() && v.Type() == IR::Type::U32) {
            return v.U32();
        }
        const IR::Inst* const inst{v.TryInstRecursive()};
        if (!inst) {
            return UINT32_MAX;
        }
        switch (inst->GetOpcode()) {
        case IR::Opcode::BitFieldUExtract: {
            const IR::Value w{inst->Arg(2).Resolve()};
            if (w.IsImmediate() && w.Type() == IR::Type::U32 && w.U32() >= 1U && w.U32() <= 15U) {
                return (1U << w.U32()) - 1U;
            }
            return UINT32_MAX;
        }
        case IR::Opcode::BitwiseAnd32: {
            u32 best{UINT32_MAX};
            for (size_t k = 0; k < 2; ++k) {
                const IR::Value a{inst->Arg(k).Resolve()};
                if (a.IsImmediate() && a.Type() == IR::Type::U32 && a.U32() <= 0x7FFFU) {
                    best = (std::min)(best, a.U32());
                }
            }
            return best;
        }
        case IR::Opcode::UMin32: {
            u32 best{UINT32_MAX};
            for (size_t k = 0; k < 2; ++k) {
                const IR::Value a{inst->Arg(k).Resolve()};
                if (a.IsImmediate() && a.Type() == IR::Type::U32 && a.U32() <= 65279U) {
                    best = (std::min)(best, a.U32());
                }
            }
            return best;
        }
        case IR::Opcode::LoadStorageU8:
        case IR::Opcode::LoadGlobalU8:
        case IR::Opcode::LoadSharedU8:
        case IR::Opcode::GetCbufU8:
            return 255U;
        default:
            return UINT32_MAX;
        }
    };

    const auto is_signed_consumer_op = [](IR::Opcode op) noexcept -> bool {
        switch (op) {
        case IR::Opcode::SLessThan:
        case IR::Opcode::SLessThanEqual:
        case IR::Opcode::SGreaterThan:
        case IR::Opcode::SGreaterThanEqual:
        case IR::Opcode::SMax32:
        case IR::Opcode::SMin32:
        case IR::Opcode::SClamp32:
        case IR::Opcode::SDiv32:
        case IR::Opcode::ShiftRightArithmetic32:
        case IR::Opcode::BitFieldSExtract:
        case IR::Opcode::ConvertF16S32:
        case IR::Opcode::ConvertF32S32:
        case IR::Opcode::ConvertF64S32:
        case IR::Opcode::ConvertS32S8:
        case IR::Opcode::ConvertS32S16:
        case IR::Opcode::INeg32:
        case IR::Opcode::IAbs32:
            return true;
        default:
            return false;
        }
    };

    // Index all consumers per instruction for signedness & u32-need checks.
    std::unordered_map<const IR::Inst*, std::vector<const IR::Inst*>> users;
    for (const IR::Block* const blk : program.blocks) {
        for (const IR::Inst& inst : blk->Instructions()) {
            const size_t nargs{inst.NumArgs()};
            for (size_t k = 0; k < nargs; ++k) {
                if (const IR::Inst* const src = inst.Arg(k).Resolve().TryInstRecursive()) {
                    users[src].push_back(&inst);
                }
            }
        }
    }

    for (const LoopInfo& li : loops) {
        if (!li.header) {
            continue;
        }
        for (const IR::Inst& inst : li.header->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::Phi) {
                break;
            }
            if (inst.Flags<IR::Type>() != IR::Type::U32 || inst.NumArgs() != 2 ||
                ctx.u16_loop_phis.contains(&inst) || ctx.narrow_u16_insts.contains(&inst)) {
                continue;
            }
            // Invariant 1: 2-pred Phi(init_imm, step_inst) with init_imm in [0, 65279], step in [1, 256]
            size_t init_idx{2};
            u32 init_imm{0};
            const IR::Inst* step_inst{nullptr};
            u32 step_imm{0};
            for (size_t k = 0; k < 2; ++k) {
                const IR::Value a{inst.Arg(k).Resolve()};
                const IR::Value b{inst.Arg(1U - k).Resolve()};
                if (!a.IsImmediate() || a.Type() != IR::Type::U32 || a.U32() > 65279U) {
                    continue;
                }
                if (li.blocks.contains(inst.PhiBlock(k)) ||
                    !li.blocks.contains(inst.PhiBlock(1U - k))) {
                    continue;
                }
                const IR::Inst* const st{b.TryInstRecursive()};
                if (!st || st->GetOpcode() != IR::Opcode::IAdd32 ||
                    st->HasAssociatedPseudoOperation() || ctx.narrow_u16_insts.contains(st)) {
                    continue;
                }
                const IR::Value s0{st->Arg(0).Resolve()};
                const IR::Value s1{st->Arg(1).Resolve()};
                if (s0.TryInstRecursive() == &inst && s1.IsImmediate() &&
                    s1.Type() == IR::Type::U32 && s1.U32() >= 1U && s1.U32() <= 256U) {
                    init_idx = k;
                    init_imm = a.U32();
                    step_inst = st;
                    step_imm = s1.U32();
                    break;
                }
                if (s1.TryInstRecursive() == &inst && s0.IsImmediate() &&
                    s0.Type() == IR::Type::U32 && s0.U32() >= 1U && s0.U32() <= 256U) {
                    init_idx = k;
                    init_imm = a.U32();
                    step_inst = st;
                    step_imm = s0.U32();
                    break;
                }
            }
            if (init_idx == 2 || !step_inst) {
                continue;
            }
            const u32 max_bound{65535U - step_imm};

            // Invariant 2: unsigned exit condition on phi or step_inst against bound <= 65535 - step_imm
            const IR::Inst* matched_cmp{nullptr};
            const auto check_exit_cond = [&](const IR::Value& cond_val, bool is_break) -> bool {
                const IR::Inst* cur{cond_val.Resolve().TryInstRecursive()};
                bool negated{false};
                if (cur && cur->GetOpcode() == IR::Opcode::LogicalNot) {
                    negated = true;
                    cur = cur->Arg(0).Resolve().TryInstRecursive();
                }
                if (!cur || cur->HasAssociatedPseudoOperation()) {
                    return false;
                }
                // For break (exit when true): want iv >= bound or iv > bound (or !(iv < bound)).
                // For repeat (continue when true): want iv < bound or iv <= bound (or !(iv >= bound)).
                const bool want_less{(is_break && negated) || (!is_break && !negated)};
                const IR::Opcode cop{cur->GetOpcode()};
                const IR::Value lhs{cur->Arg(0).Resolve()};
                const IR::Value rhs{cur->Arg(1).Resolve()};
                const bool lhs_is_iv{lhs.TryInstRecursive() == &inst ||
                                     lhs.TryInstRecursive() == step_inst};
                const bool rhs_is_iv{rhs.TryInstRecursive() == &inst ||
                                     rhs.TryInstRecursive() == step_inst};
                if (lhs_is_iv == rhs_is_iv) {
                    return false;
                }
                const IR::Value bound_val{lhs_is_iv ? rhs : lhs};
                const u32 bmax{provable_max_u32(bound_val)};
                if (bmax > max_bound) {
                    return false;
                }
                bool ok{false};
                if (lhs_is_iv) {
                    ok = want_less ? (cop == IR::Opcode::ULessThan ||
                                      cop == IR::Opcode::ULessThanEqual)
                                   : (cop == IR::Opcode::UGreaterThanEqual ||
                                      cop == IR::Opcode::UGreaterThan);
                } else {
                    ok = want_less ? (cop == IR::Opcode::UGreaterThan ||
                                      cop == IR::Opcode::UGreaterThanEqual)
                                   : (cop == IR::Opcode::ULessThanEqual ||
                                      cop == IR::Opcode::ULessThan);
                }
                if (ok) {
                    matched_cmp = cur;
                    return true;
                }
                return false;
            };
            bool has_bounded_exit{false};
            for (const IR::Value& bc : li.break_conds) {
                if (check_exit_cond(bc, true)) {
                    has_bounded_exit = true;
                    break;
                }
            }
            if (!has_bounded_exit) {
                for (const IR::Value& rc : li.repeat_conds) {
                    if (check_exit_cond(rc, false)) {
                        has_bounded_exit = true;
                        break;
                    }
                }
            }
            if (!has_bounded_exit) {
                continue;
            }

            // Invariant 3: zero signed consumers of phi or step_inst
            bool has_signed{false};
            for (const IR::Inst* const u : users[&inst]) {
                if (is_signed_consumer_op(u->GetOpcode())) {
                    has_signed = true;
                    break;
                }
            }
            if (!has_signed) {
                for (const IR::Inst* const u : users[step_inst]) {
                    if (is_signed_consumer_op(u->GetOpcode())) {
                        has_signed = true;
                        break;
                    }
                }
            }
            if (has_signed) {
                continue;
            }

            ctx.u16_loop_phis.emplace(&inst, EmitContext::U16LoopPhiInfo{
                                                 .init_idx = init_idx,
                                                 .init_imm = init_imm,
                                                 .step_idx = 1U - init_idx,
                                                 .step_inst = step_inst,
                                                 .step_imm = step_imm,
                                             });
            ctx.narrow_u16_insts.insert(step_inst);
            if (matched_cmp) {
                ctx.narrow_u16_insts.insert(matched_cmp);
            }
            // Mark u32 materialization if any consumer outside narrow_u16_insts (and not this Phi) uses it.
            for (const IR::Inst* const u : users[&inst]) {
                if (u != &inst && !ctx.narrow_u16_insts.contains(u)) {
                    ctx.narrow_u16_needs_u32.insert(&inst);
                    break;
                }
            }
            for (const IR::Inst* const u : users[step_inst]) {
                if (u != &inst && !ctx.narrow_u16_insts.contains(u)) {
                    ctx.narrow_u16_needs_u32.insert(step_inst);
                    break;
                }
            }
        }
    }

    if (!ctx.u16_loop_phis.empty()) {
        if (!Sirit::ValidId(ctx.U16)) {
            ctx.AddCapability(spv::Capability::Int16);
            ctx.U16 = ctx.Name(ctx.TypeInt(16, false), "u16");
        }
        Shader::GetW82VgprStats().u16_loop_phis.fetch_add(ctx.u16_loop_phis.size(),
                                                          std::memory_order_relaxed);
    }
}

// VGPR-W82-4C: Strict closed [-2.0f, +2.0f] UnpackHalf2x16 -> PackHalf2x16 hr retention in VertexB/Mesh.
void ComputeVertexPackF16(EmitContext& ctx, const IR::Program& program) {
    if (!(Shader::W82VgprLoopU16SamEnabled() || Shader::W96VsVaryingF16AndMeshEnabled()) ||
        (program.stage != Stage::VertexB && program.stage != Stage::Mesh)) {
        return;
    }
    struct FpIv {
        f32 lo{std::numeric_limits<f32>::infinity()};
        f32 hi{-std::numeric_limits<f32>::infinity()};
        [[nodiscard]] bool known() const noexcept {
            return std::isfinite(lo) && std::isfinite(hi) && lo <= hi;
        }
        [[nodiscard]] bool bounded2() const noexcept {
            return known() && lo >= -2.0f && hi <= 2.0f;
        }
    };
    const auto mul_iv = [](FpIv a, FpIv b) noexcept -> FpIv {
        if (!a.known() || !b.known()) return {};
        const f32 p0{a.lo * b.lo}, p1{a.lo * b.hi}, p2{a.hi * b.lo}, p3{a.hi * b.hi};
        return {(std::min)({p0, p1, p2, p3}), (std::max)({p0, p1, p2, p3})};
    };

    std::unordered_map<const IR::Inst*, FpIv> ivs;
    std::unordered_set<const IR::Inst*> from_unpack;
    const auto get_iv = [&](const IR::Value& raw) -> FpIv {
        const IR::Value v{raw.Resolve()};
        if (v.IsImmediate() && v.Type() == IR::Type::F32) {
            const f32 f{v.F32()};
            if (std::isfinite(f) && f >= -2.0f && f <= 2.0f) {
                return {f, f};
            }
            return {};
        }
        if (const IR::Inst* const src = v.TryInstRecursive()) {
            if (const auto it = ivs.find(src); it != ivs.end()) {
                return it->second;
            }
        }
        return {};
    };
    const auto has_unpack_src = [&](const IR::Inst& inst) -> bool {
        for (size_t k = 0; k < inst.NumArgs(); ++k) {
            if (const IR::Inst* const src = inst.Arg(k).Resolve().TryInstRecursive()) {
                if (from_unpack.contains(src)) {
                    return true;
                }
            }
        }
        return false;
    };

    for (int pass = 0; pass < 2; ++pass) {
        for (const IR::Block* const blk : program.blocks) {
            for (const IR::Inst& inst : blk->Instructions()) {
                if (inst.HasAssociatedPseudoOperation()) {
                    continue;
                }
                const IR::Opcode op{inst.GetOpcode()};
                FpIv out{};
                switch (op) {
                case IR::Opcode::UnpackHalf2x16:
                    out = {-1.0f, 1.0f};
                    from_unpack.insert(&inst);
                    break;
                case IR::Opcode::CompositeExtractF32x2:
                case IR::Opcode::CompositeExtractF32x3:
                case IR::Opcode::CompositeExtractF32x4:
                    if (has_unpack_src(inst)) {
                        out = get_iv(inst.Arg(0));
                    }
                    break;
                case IR::Opcode::CompositeConstructF32x2:
                case IR::Opcode::CompositeConstructF32x4:
                    if (has_unpack_src(inst)) {
                        f32 lo{std::numeric_limits<f32>::infinity()};
                        f32 hi{-std::numeric_limits<f32>::infinity()};
                        bool ok{true};
                        for (size_t k = 0; k < inst.NumArgs(); ++k) {
                            const FpIv a{get_iv(inst.Arg(k))};
                            if (!a.bounded2()) {
                                ok = false;
                                break;
                            }
                            lo = (std::min)(lo, a.lo);
                            hi = (std::max)(hi, a.hi);
                        }
                        if (ok && lo <= hi) {
                            out = {lo, hi};
                        }
                    }
                    break;
                case IR::Opcode::FPSaturate32:
                    if (has_unpack_src(inst)) {
                        out = {0.0f, 1.0f};
                    }
                    break;
                case IR::Opcode::FPClamp32:
                    if (has_unpack_src(inst)) {
                        const FpIv lo{get_iv(inst.Arg(1))};
                        const FpIv hi{get_iv(inst.Arg(2))};
                        if (lo.bounded2() && hi.bounded2() && lo.lo <= hi.hi) {
                            out = {lo.lo, hi.hi};
                        }
                    }
                    break;
                case IR::Opcode::FPAdd32:
                    if (has_unpack_src(inst)) {
                        const FpIv a{get_iv(inst.Arg(0))}, b{get_iv(inst.Arg(1))};
                        if (a.bounded2() && b.bounded2()) {
                            out = {a.lo + b.lo, a.hi + b.hi};
                        }
                    }
                    break;
                case IR::Opcode::FPMul32:
                    if (has_unpack_src(inst)) {
                        const FpIv a{get_iv(inst.Arg(0))}, b{get_iv(inst.Arg(1))};
                        if (a.bounded2() && b.bounded2()) {
                            out = mul_iv(a, b);
                        }
                    }
                    break;
                case IR::Opcode::FPFma32:
                    if (has_unpack_src(inst)) {
                        const FpIv a{get_iv(inst.Arg(0))}, b{get_iv(inst.Arg(1))},
                            c{get_iv(inst.Arg(2))};
                        if (a.bounded2() && b.bounded2() && c.bounded2()) {
                            const FpIv ab{mul_iv(a, b)};
                            if (ab.known()) {
                                out = {ab.lo + c.lo, ab.hi + c.hi};
                            }
                        }
                    }
                    break;
                case IR::Opcode::FPNeg32:
                    if (has_unpack_src(inst)) {
                        const FpIv a{get_iv(inst.Arg(0))};
                        if (a.bounded2()) out = {-a.hi, -a.lo};
                    }
                    break;
                case IR::Opcode::FPAbs32:
                    if (has_unpack_src(inst)) {
                        const FpIv a{get_iv(inst.Arg(0))};
                        if (a.bounded2()) {
                            out = {(a.lo <= 0.0f && a.hi >= 0.0f)
                                       ? 0.0f
                                       : (std::min)(std::fabs(a.lo), std::fabs(a.hi)),
                                   (std::max)(std::fabs(a.lo), std::fabs(a.hi))};
                        }
                    }
                    break;
                case IR::Opcode::FPMin32:
                    if (has_unpack_src(inst)) {
                        const FpIv a{get_iv(inst.Arg(0))}, b{get_iv(inst.Arg(1))};
                        if (a.bounded2() && b.bounded2()) {
                            out = {(std::min)(a.lo, b.lo), (std::min)(a.hi, b.hi)};
                        }
                    }
                    break;
                case IR::Opcode::FPMax32:
                    if (has_unpack_src(inst)) {
                        const FpIv a{get_iv(inst.Arg(0))}, b{get_iv(inst.Arg(1))};
                        if (a.bounded2() && b.bounded2()) {
                            out = {(std::max)(a.lo, b.lo), (std::max)(a.hi, b.hi)};
                        }
                    }
                    break;
                case IR::Opcode::SelectF32:
                    if (has_unpack_src(inst)) {
                        const FpIv a{get_iv(inst.Arg(1))}, b{get_iv(inst.Arg(2))};
                        if (a.bounded2() && b.bounded2()) {
                            out = {(std::min)(a.lo, b.lo), (std::max)(a.hi, b.hi)};
                        }
                    }
                    break;
                default:
                    break;
                }
                if (out.bounded2()) {
                    ivs[&inst] = out;
                    from_unpack.insert(&inst);
                }
            }
        }
    }

    if (ivs.empty()) {
        return;
    }

    // Build candidate set & prune iteratively until every transitive sink is PackHalf2x16.
    std::unordered_set<const IR::Inst*> cand;
    for (const auto& [inst, iv] : ivs) {
        const IR::Opcode op{inst->GetOpcode()};
        const bool is_fp_ctrl{op == IR::Opcode::FPAdd32 || op == IR::Opcode::FPMul32 ||
                              op == IR::Opcode::FPFma32 || op == IR::Opcode::FPNeg32 ||
                              op == IR::Opcode::FPAbs32 || op == IR::Opcode::FPMin32 ||
                              op == IR::Opcode::FPMax32 || op == IR::Opcode::FPSaturate32 ||
                              op == IR::Opcode::FPClamp32};
        if (is_fp_ctrl && inst->Flags<IR::FpControl>().no_contraction) {
            continue;
        }
        cand.insert(inst);
    }

    std::unordered_map<const IR::Inst*, std::vector<const IR::Inst*>> users;
    for (const IR::Block* const blk : program.blocks) {
        for (const IR::Inst& inst : blk->Instructions()) {
            const size_t nargs{inst.NumArgs()};
            for (size_t k = 0; k < nargs; ++k) {
                if (const IR::Inst* const src = inst.Arg(k).Resolve().TryInstRecursive()) {
                    if (cand.contains(src)) {
                        users[src].push_back(&inst);
                    }
                }
            }
        }
    }

    bool pruned{true};
    while (pruned) {
        pruned = false;
        for (auto it = cand.begin(); it != cand.end();) {
            const IR::Inst* const inst{*it};
            const auto uit{users.find(inst)};
            bool all_closed{uit != users.end() && !uit->second.empty()};
            if (all_closed) {
                for (const IR::Inst* const u : uit->second) {
                    if (u->GetOpcode() != IR::Opcode::PackHalf2x16 && !cand.contains(u)) {
                        all_closed = false;
                        break;
                    }
                }
            }
            if (!all_closed) {
                it = cand.erase(it);
                pruned = true;
            } else {
                ++it;
            }
        }
    }

    if (!cand.empty()) {
        for (const IR::Inst* const inst : cand) {
            ctx.relaxed_fp32_insts.insert(inst);
        }
        ctx.frag_fp16_active = true;
        Shader::GetW82VgprStats().vtx_pack_f16.fetch_add(cand.size(), std::memory_order_relaxed);
    }
}

// Wave 96 P4-B: Safe RelaxedPrecision on bounded/normalized non-Position VS generic varyings.
// Strictly preserves gl_Position, PointSize, ClipDistance, integer/bitcast varyings, position_strict_insts,
// and unbounded world-space positions / large UVs.
void ComputeVertexVaryingF16(EmitContext& ctx, const IR::Program& program) {
    if (!Shader::W96VsVaryingF16AndMeshEnabled() || program.stage != Stage::VertexB ||
        ctx.runtime_info.xfb_count > 0) {
        return;
    }
    for (const IR::Block* const blk : program.blocks) {
        for (const IR::Inst& inst : blk->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::SetAttributeIndexed) {
                return;
            }
        }
    }
    auto is_bounded_seed = [](IR::Opcode op) noexcept -> bool {
        switch (op) {
        case IR::Opcode::FPRecipSqrt32:
        case IR::Opcode::FPSaturate32:
        case IR::Opcode::FPClamp32:
        case IR::Opcode::UnpackHalf2x16:
        case IR::Opcode::UnpackFloat2x16:
        case IR::Opcode::ConvertF32F16:
            return true;
        default:
            return false;
        }
    };
    auto is_pure_fp_alu = [](IR::Opcode op) noexcept -> bool {
        switch (op) {
        case IR::Opcode::FPAdd32:
        case IR::Opcode::FPMul32:
        case IR::Opcode::FPFma32:
        case IR::Opcode::FPNeg32:
        case IR::Opcode::FPAbs32:
        case IR::Opcode::FPMin32:
        case IR::Opcode::FPMax32:
        case IR::Opcode::FPSaturate32:
        case IR::Opcode::FPClamp32:
        case IR::Opcode::FPRecipSqrt32:
        case IR::Opcode::CompositeExtractF32x2:
        case IR::Opcode::CompositeExtractF32x3:
        case IR::Opcode::CompositeExtractF32x4:
            return true;
        default:
            return false;
        }
    };
    auto is_unsafe_src = [](IR::Opcode op) noexcept -> bool {
        switch (op) {
        case IR::Opcode::BitCastF32U32:
        case IR::Opcode::BitCastU32F32:
        case IR::Opcode::PackHalf2x16:
        case IR::Opcode::PackFloat2x16:
        case IR::Opcode::ConvertS32F32:
        case IR::Opcode::ConvertU32F32:
        case IR::Opcode::GetAttributeU32:
        case IR::Opcode::LoadStorage32:
        case IR::Opcode::LoadGlobal32:
        case IR::Opcode::GetCbufU32:
            return true;
        default:
            return false;
        }
    };

    // Forward pass: track pure-FP32 values derived from bounded/normalized seeds (never crossing unsafe ops).
    std::unordered_set<const IR::Inst*> bounded;
    for (int pass = 0; pass < 2; ++pass) {
        for (const IR::Block* const blk : program.blocks) {
            for (const IR::Inst& inst : blk->Instructions()) {
                if (inst.HasAssociatedPseudoOperation() || ctx.position_strict_insts.contains(&inst)) {
                    continue;
                }
                const IR::Opcode op{inst.GetOpcode()};
                if (is_unsafe_src(op)) {
                    continue;
                }
                if (is_bounded_seed(op)) {
                    bounded.insert(&inst);
                    continue;
                }
                if (!is_pure_fp_alu(op)) {
                    continue;
                }
                bool any_bounded{false};
                bool any_unsafe{false};
                for (size_t k = 0; k < inst.NumArgs(); ++k) {
                    const IR::Value arg{inst.Arg(k).Resolve()};
                    if (arg.IsImmediate()) {
                        continue;
                    }
                    const IR::Inst* const src{arg.TryInstRecursive()};
                    if (!src) {
                        any_unsafe = true;
                        break;
                    }
                    if (is_unsafe_src(src->GetOpcode())) {
                        any_unsafe = true;
                        break;
                    }
                    if (bounded.contains(src)) {
                        any_bounded = true;
                    }
                }
                if (any_bounded && !any_unsafe) {
                    bounded.insert(&inst);
                }
            }
        }
    }
    if (bounded.empty()) {
        return;
    }

    // Track which output variable Ids receive ONLY bounded pure-FP32 non-position stores.
    std::unordered_map<u32, bool> var_safe;
    std::unordered_set<const IR::Inst*> safe_producers;
    for (const IR::Block* const blk : program.blocks) {
        for (const IR::Inst& inst : blk->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::SetAttribute) {
                continue;
            }
            const IR::Attribute attr{inst.Arg(0).Attribute()};
            if (!IR::IsGeneric(attr)) {
                continue;
            }
            const u32 index{IR::GenericAttributeIndex(attr)};
            const u32 element{IR::GenericAttributeElement(attr)};
            if (index >= 32U || element >= 4U) {
                continue;
            }
            if (ctx.runtime_info.batch_id_location != 0xFFU && index == ctx.runtime_info.batch_id_location) {
                continue;
            }
            Id var_id{};
            if (ctx.runtime_info.pack_varyings) {
                const VaryingSlot& slot = ctx.runtime_info.packed_varyings[index * 4 + element];
                if (slot.location < 32U) {
                    var_id = ctx.packed_output_vars[slot.location];
                }
            } else {
                var_id = ctx.output_generics[index][element].id;
            }
            if (!Sirit::ValidId(var_id)) {
                continue;
            }
            const IR::Value val{inst.Arg(1).Resolve()};
            const IR::Inst* const src{val.TryInstRecursive()};
            const bool ok{src && bounded.contains(src) && !ctx.position_strict_insts.contains(src)};
            auto it = var_safe.find(var_id.value);
            if (it == var_safe.end()) {
                var_safe.emplace(var_id.value, ok);
            } else if (!ok) {
                it->second = false;
            }
            if (ok) {
                safe_producers.insert(src);
            }
        }
    }

    u64 relaxed_vars{0};
    for (const auto& [vid, safe] : var_safe) {
        if (safe) {
            ctx.Decorate(Id{vid}, spv::Decoration::RelaxedPrecision);
            ++relaxed_vars;
        }
    }
    u64 relaxed_ops{0};
    if (relaxed_vars > 0) {
        for (const IR::Inst* const src : safe_producers) {
            if (is_pure_fp_alu(src->GetOpcode()) && !src->HasAssociatedPseudoOperation() &&
                !ctx.position_strict_insts.contains(src)) {
                ctx.relaxed_fp32_insts.insert(src);
                ++relaxed_ops;
            }
        }
        ctx.frag_fp16_active = true;
        Shader::GetW82VgprStats().vtx_pack_f16.fetch_add(relaxed_vars + relaxed_ops,
                                                         std::memory_order_relaxed);
    }
}

void ComputePureReadLoopBarrierElision(EmitContext& ctx, const IR::Program& program) {
    if (!Shader::W82SfuBarrierOptEnabled()) {
        return;
    }
    const auto is_impure_loop_op = [](const IR::Inst& inst) noexcept -> bool {
        const IR::Opcode op{inst.GetOpcode()};
        if (op == IR::Opcode::SubgroupBarrier) {
            return false;
        }
        if (inst.MayHaveSideEffects()) {
            return true;
        }
        switch (op) {
        case IR::Opcode::ShuffleIndex:
        case IR::Opcode::ShuffleUp:
        case IR::Opcode::ShuffleDown:
        case IR::Opcode::ShuffleButterfly:
        case IR::Opcode::FSwizzleAdd:
        case IR::Opcode::VoteAll:
        case IR::Opcode::VoteAny:
        case IR::Opcode::VoteEqual:
        case IR::Opcode::SubgroupBallot:
            return true;
        default:
            return false;
        }
    };
    struct LoopFrame {
        bool impure{false};
        std::vector<const IR::Inst*> sg_barriers;
    };
    std::vector<LoopFrame> stack;
    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::Loop:
            stack.push_back({});
            break;
        case IR::AbstractSyntaxNode::Type::Block:
            if (!stack.empty() && node.data.block) {
                bool blk_impure{false};
                std::vector<const IR::Inst*> blk_bars;
                for (const IR::Inst& inst : node.data.block->Instructions()) {
                    if (inst.GetOpcode() == IR::Opcode::SubgroupBarrier) {
                        blk_bars.push_back(&inst);
                    } else if (is_impure_loop_op(inst)) {
                        blk_impure = true;
                    }
                }
                if (blk_impure) {
                    for (auto& frame : stack) {
                        frame.impure = true;
                    }
                }
                if (!blk_bars.empty()) {
                    stack.back().sg_barriers.insert(stack.back().sg_barriers.end(),
                                                    blk_bars.begin(), blk_bars.end());
                }
            }
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            if (!stack.empty()) {
                LoopFrame top{std::move(stack.back())};
                stack.pop_back();
                if (!top.impure) {
                    for (const IR::Inst* const b : top.sg_barriers) {
                        ctx.elided_subgroup_barriers.insert(b);
                    }
                }
            }
            break;
        default:
            break;
        }
    }
}

void EmitNarrowU16Inst(EmitContext& ctx, IR::Inst* inst) {
    const auto get_u16 = [&](const IR::Value& v) -> Id {
        const IR::Value r{v.Resolve()};
        if (r.IsImmediate() && r.Type() == IR::Type::U32) {
            return ctx.Constant(ctx.U16, static_cast<u16>(r.U32()));
        }
        if (const IR::Inst* const src = r.TryInstRecursive()) {
            if (const auto it = ctx.u16_defs.find(src); it != ctx.u16_defs.end()) {
                return it->second;
            }
        }
        return ctx.OpUConvert(ctx.U16, ctx.Def(v));
    };
    const Id a16{get_u16(inst->Arg(0))};
    const Id b16{get_u16(inst->Arg(1))};
    Id u16_res{};
    Id bool_res{};
    switch (inst->GetOpcode()) {
    case IR::Opcode::IAdd32:
        u16_res = ctx.OpIAdd(ctx.U16, a16, b16);
        break;
    case IR::Opcode::IMul32:
        u16_res = ctx.OpIMul(ctx.U16, a16, b16);
        break;
    case IR::Opcode::BitwiseAnd32:
        u16_res = ctx.OpBitwiseAnd(ctx.U16, a16, b16);
        break;
    case IR::Opcode::BitwiseOr32:
        u16_res = ctx.OpBitwiseOr(ctx.U16, a16, b16);
        break;
    case IR::Opcode::BitwiseXor32:
        u16_res = ctx.OpBitwiseXor(ctx.U16, a16, b16);
        break;
    case IR::Opcode::ShiftLeftLogical32:
        u16_res = ctx.OpShiftLeftLogical(ctx.U16, a16, b16);
        break;
    case IR::Opcode::ShiftRightLogical32:
        u16_res = ctx.OpShiftRightLogical(ctx.U16, a16, b16);
        break;
    case IR::Opcode::UMin32:
        u16_res = ctx.OpUMin(ctx.U16, a16, b16);
        break;
    case IR::Opcode::UMax32:
        u16_res = ctx.OpUMax(ctx.U16, a16, b16);
        break;
    case IR::Opcode::ULessThan:
        bool_res = ctx.OpULessThan(ctx.U1, a16, b16);
        break;
    case IR::Opcode::ULessThanEqual:
        bool_res = ctx.OpULessThanEqual(ctx.U1, a16, b16);
        break;
    case IR::Opcode::UGreaterThan:
        bool_res = ctx.OpUGreaterThan(ctx.U1, a16, b16);
        break;
    case IR::Opcode::UGreaterThanEqual:
        bool_res = ctx.OpUGreaterThanEqual(ctx.U1, a16, b16);
        break;
    case IR::Opcode::IEqual:
        bool_res = ctx.OpIEqual(ctx.U1, a16, b16);
        break;
    case IR::Opcode::INotEqual:
        bool_res = ctx.OpINotEqual(ctx.U1, a16, b16);
        break;
    default:
        EmitInst(ctx, inst);
        return;
    }
    if (Sirit::ValidId(bool_res)) {
        inst->SetDefinition(bool_res);
        return;
    }
    ctx.u16_defs.emplace(inst, u16_res);
    // (w83g) Unconditional OpUConvert(U32, u16) so backend tree-peelers (StorageIndex, EvalDirectVertex,
    // warp peelers) never read poisoned u32_zero_value; Turnip nir_opt_dce strips unused converts.
    inst->SetDefinition(ctx.OpUConvert(ctx.U32[1], u16_res));
}

void ComputeCarryBoolUses(EmitContext& ctx, const IR::Program& program) {
    if (!W66IrOptEnabled()) {
        return;
    }
    const auto mark_val = [&](const IR::Value& v) {
        if (const IR::Inst* const inst = v.TryInstRecursive();
            inst && inst->GetOpcode() == IR::Opcode::GetCarryFromOp) {
            ctx.carry_needs_bool.insert(inst);
        }
    };
    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::If:
            mark_val(node.data.if_node.cond);
            break;
        case IR::AbstractSyntaxNode::Type::Break:
            mark_val(node.data.break_node.cond);
            break;
        case IR::AbstractSyntaxNode::Type::Repeat:
            mark_val(node.data.repeat.cond);
            break;
        default:
            break;
        }
    }
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() == IR::Opcode::SelectU32) {
                const IR::Value t_val{inst.Arg(1).Resolve()};
                const IR::Value f_val{inst.Arg(2).Resolve()};
                if (t_val.IsImmediate() && t_val.U32() == 1U &&
                    f_val.IsImmediate() && f_val.U32() == 0U) {
                    continue;
                }
            }
            const size_t n{inst.NumArgs()};
            for (size_t i = 0; i < n; ++i) {
                mark_val(inst.Arg(i));
            }
        }
    }
}

void Traverse(EmitContext& ctx, IR::Program& program) {
    IR::Block* current_block{};
    ctx.block_exit_labels.clear();
    ctx.current_ir_block = nullptr;
    // (EvilOOT, RX_VK_BLOCK_PROBE=1 with RX_VK_MISS_LOG=1 and RX_VK_MISS_LOG_PROG=<key>: each block's entries counted, by
    // invocation, in the miss log's words 128 + the block's index in program.blocks: IR::DumpProgram's "Block $n")
    static const bool probe_env{std::getenv("RX_VK_BLOCK_PROBE") != nullptr};
    const bool probe{probe_env && Sirit::ValidId(ctx.probe_log)};
    const auto block_index{[&](const IR::Block* b) -> u32 {
        const auto it{std::find(program.blocks.begin(), program.blocks.end(), b)};
        return static_cast<u32>(it - program.blocks.begin());
    }};
    bool entry_vars_declared{false};
    bool is_first_block{true};
    const auto declare_entry_variables = [&] {
        DeclareMeshEntryVariables(ctx);
        if (ctx.uses_priv_shared_mem) {
            const Id priv_ptr_type{
                ctx.TypePointer(spv::StorageClass::Function, ctx.U32[1])};
            ctx.priv_shared_vars.resize(ctx.priv_shared_p);
            for (u32 i = 0; i < ctx.priv_shared_p; ++i) {
                ctx.priv_shared_vars[i] = ctx.AddLocalVariable(
                    priv_ptr_type, spv::StorageClass::Function);
            }
        }
        if (ctx.stage == Stage::Compute && Shader::W76CsScanAtomicEnabled() &&
            ctx.profile.SupportsSubgroupStage(Stage::Compute) &&
            ctx.profile.support_subgroup_arithmetic && ctx.profile.support_vote &&
            ctx.profile.supported_spirv >= 0x00010300 && !ctx.warp_shared) {
            bool has_storage_atomic_iadd{false};
            for (const IR::Block* const b : program.blocks) {
                for (const IR::Inst& inst : b->Instructions()) {
                    if (inst.GetOpcode() == IR::Opcode::StorageAtomicIAdd32) {
                        has_storage_atomic_iadd = true;
                        break;
                    }
                }
                if (has_storage_atomic_iadd) {
                    break;
                }
            }
            if (has_storage_atomic_iadd) {
                ctx.cs_atomic_base_var = ctx.AddLocalVariable(
                    ctx.TypePointer(spv::StorageClass::Function, ctx.U32[1]),
                    spv::StorageClass::Function);
            }
        }
    };
    const auto emit_subgroup_lane_ids = [&] {
        if (Sirit::ValidId(ctx.subgroup_local_invocation_id)) {
            ctx.subgroup_local_invocation_id_val =
                ctx.OpLoad(ctx.U32[1], ctx.subgroup_local_invocation_id);
            if (ctx.profile.warp_size_potentially_larger_than_guest) {
                ctx.subgroup_partition_base = ctx.OpBitwiseAnd(
                    ctx.U32[1], ctx.subgroup_local_invocation_id_val, ctx.Const(~31u));
                ctx.subgroup_hi_half = ctx.OpINotEqual(
                    ctx.U1,
                    ctx.OpBitwiseAnd(ctx.U32[1], ctx.subgroup_local_invocation_id_val,
                                     ctx.Const(32u)),
                    ctx.u32_zero_value);
                ctx.subgroup_guest_lane = ctx.OpBitwiseAnd(
                    ctx.U32[1], ctx.subgroup_local_invocation_id_val, ctx.Const(31u));
            }
        }
    };
    const auto init_entry_state = [&] {
        emit_subgroup_lane_ids();
        if (Sirit::ValidId(ctx.cs_atomic_base_var)) {
            ctx.OpStore(ctx.cs_atomic_base_var, ctx.u32_zero_value);
        }
        if (ctx.uses_priv_shared_mem) {
            ctx.local_invocation_index_val =
                ctx.OpLoad(ctx.U32[1], ctx.local_invocation_index);
            for (const Id var : ctx.priv_shared_vars) {
                ctx.OpStore(var, ctx.u32_zero_value);
            }
        }
        if (Shader::W83SparseBdaFastHiEnabled() && ctx.wants_sparse_bda &&
            Sirit::ValidId(ctx.rescaling_push_constants)) {
            const Id pc_u64_ptr{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U64)};
            for (size_t k = 0; k < ctx.entry_sparse_deltas.size(); ++k) {
                ctx.entry_sparse_deltas[k] = ctx.OpLoad(
                    ctx.U64,
                    ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                      ctx.Const(ctx.sparse_arena_delta_member_indices[k])));
            }
            ctx.entry_sparse_zero_bda = ctx.OpLoad(
                ctx.U64,
                ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                  ctx.Const(ctx.sparse_zero_page_member_index)));
            if (ctx.uses_sparse_sink_stores) {
                ctx.entry_sparse_sink_bda = ctx.OpLoad(
                    ctx.U64,
                    ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                      ctx.Const(ctx.sparse_sink_page_member_index)));
            }
        }
    };
    if (ctx.cs_pack2_direct) {
        entry_vars_declared = true;
        ctx.AddLabel();
        declare_entry_variables();
        init_entry_state();
        const Id pc_u32_ptr{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U32[1])};
        Id raw_grid_x{};
        if (ctx.wants_cs_pack2_raw_addr) {
            const Id pc_u64_ptr{ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U64)};
            const Id raw_addr{ctx.OpLoad(
                ctx.U64, ctx.OpAccessChain(pc_u64_ptr, ctx.rescaling_push_constants,
                                           ctx.Const(ctx.cs_pack2_raw_addr_member_index)))};
            const Id use_indirect{
                ctx.OpINotEqual(ctx.U1, raw_addr, ctx.Constant(ctx.U64, u64{0}))};
            const Id ind_lbl{ctx.OpLabel()};
            const Id dir_lbl{ctx.OpLabel()};
            const Id merge_lbl{ctx.OpLabel()};
            ctx.OpSelectionMerge(merge_lbl, spv::SelectionControlMask::MaskNone);
            ctx.OpBranchConditional(use_indirect, ind_lbl, dir_lbl);
            ctx.AddLabel(ind_lbl);
            const Id ind_val{ctx.OpLoad(ctx.U32[1], ctx.MeshFallbackWordRO(raw_addr),
                                        spv::MemoryAccessMask::Aligned, 4U)};
            ctx.OpBranch(merge_lbl);
            ctx.AddLabel(dir_lbl);
            const Id dir_val{ctx.OpLoad(
                ctx.U32[1], ctx.OpAccessChain(pc_u32_ptr, ctx.rescaling_push_constants,
                                              ctx.Const(ctx.cs_pack2_grid_x_member_index)))};
            ctx.OpBranch(merge_lbl);
            ctx.AddLabel(merge_lbl);
            raw_grid_x = ctx.OpPhi(ctx.U32[1], ind_val, ind_lbl, dir_val, dir_lbl);
        } else {
            raw_grid_x = ctx.OpLoad(
                ctx.U32[1], ctx.OpAccessChain(pc_u32_ptr, ctx.rescaling_push_constants,
                                              ctx.Const(ctx.cs_pack2_grid_x_member_index)));
        }
        const Id wg3{ctx.OpLoad(ctx.U32[3], ctx.workgroup_id)};
        const Id lid3{ctx.OpLoad(ctx.U32[3], ctx.local_invocation_id)};
        const Id host_wg_x{ctx.OpCompositeExtract(ctx.U32[1], wg3, 0U)};
        const Id host_lid_x{ctx.OpCompositeExtract(ctx.U32[1], lid3, 0U)};
        Id hi{};
        if (ctx.cs_pack2_wg_y > 1U) {
            const Id host_lid_y{ctx.OpCompositeExtract(ctx.U32[1], lid3, 1U)};
            const Id wg_y_c{ctx.Const(ctx.cs_pack2_wg_y)};
            hi = ctx.OpUGreaterThanEqual(ctx.U1, host_lid_y, wg_y_c);
            ctx.cs_pack2_local_x = host_lid_x;
            ctx.cs_pack2_local_y = ctx.OpSelect(
                ctx.U32[1], hi, ctx.OpISub(ctx.U32[1], host_lid_y, wg_y_c), host_lid_y);
        } else {
            const Id wg_x_c{ctx.Const(ctx.cs_pack2_wg_x)};
            hi = ctx.OpUGreaterThanEqual(ctx.U1, host_lid_x, wg_x_c);
            ctx.cs_pack2_local_x = ctx.OpSelect(
                ctx.U32[1], hi, ctx.OpISub(ctx.U32[1], host_lid_x, wg_x_c), host_lid_x);
            ctx.cs_pack2_local_y = ctx.u32_zero_value;
        }
        ctx.cs_pack2_raw_wg_x = ctx.OpIAdd(
            ctx.U32[1], ctx.OpShiftLeftLogical(ctx.U32[1], host_wg_x, ctx.Const(1U)),
            ctx.OpSelect(ctx.U32[1], hi, ctx.Const(1U), ctx.u32_zero_value));
        if (ctx.cs_pack2_shared_stride_bytes != 0U) {
            ctx.cs_pack2_shared_byte_offset = ctx.OpSelect(
                ctx.U32[1], hi, ctx.Const(ctx.cs_pack2_shared_stride_bytes), ctx.u32_zero_value);
        }
        const Id oob{ctx.OpUGreaterThanEqual(ctx.U1, ctx.cs_pack2_raw_wg_x, raw_grid_x)};
        const Id early_ret{ctx.OpLabel()};
        const Id cont{ctx.OpLabel()};
        ctx.OpSelectionMerge(cont, spv::SelectionControlMask::MaskNone);
        ctx.OpBranchConditional(oob, early_ret, cont);
        ctx.AddLabel(early_ret);
        ctx.OpReturn();
        ctx.AddLabel(cont);
        ctx.OpBranch(program.syntax_list.front().data.block->Definition<Id>());
    }
    for (const IR::AbstractSyntaxNode& node : program.syntax_list) {
        switch (node.type) {
        case IR::AbstractSyntaxNode::Type::Block: {
            const Id label{node.data.block->Definition<Id>()};
            if (current_block) {
                ctx.OpBranch(label);
            }
            current_block = node.data.block;
            ctx.bb_page_cache.clear();
            ctx.bb_exact_page_cache.clear();
            ctx.bb_sparse_load_cache.clear();
            ctx.bb_sparse_store_cache.clear();
            ctx.bb_sparse_hi_cache.clear();
            ctx.bb_sparse_base_counts.clear();
            ctx.bb_sparse_base_cache.clear();
            ctx.bb_sparse_corner_cache.clear();
            ctx.bb_sparse_zero_bda = {};
            ctx.bb_sparse_sink_bda = {};
            ctx.bb_storage_base_idx_cache.clear();
            ctx.bb_guest_lane_cache.clear();
            ctx.bb_host_lane_cache.clear();
            ctx.bb_ballot_cache.clear();
            ctx.bb_first_active_host_lane = Id{};
            ctx.bb_first_lo_lane = Id{};
            ctx.bb_first_hi_lane = Id{};
            ctx.bb_tex_handle_cache.clear();
            ctx.bb_direct_pending.clear();
            ctx.bb_vertex_remaining_writes.clear();
            ctx.bb_direct_idx_pending = {};
            PreScanDirectVertexCounts(ctx, *current_block);
            ctx.bb_shfl_transpose_rows.clear();
            ctx.bb_shfl_dyn_rows.clear();
            if (ctx.wants_sparse_bda &&
                (ctx.uses_sparse_sink_stores ||
                 Shader::W83SparseBdaFastHiEnabled() ||
                 (Shader::W73MeshSparseOptEnabled() &&
                  (ctx.stage == Stage::Mesh || ctx.stage == Stage::Task ||
                   ctx.stage == Stage::Compute)) ||
                 (Shader::W78VsXmadSparseEnabled() &&
                  (ctx.stage == Stage::VertexA || ctx.stage == Stage::VertexB)) ||
                 (Shader::W82VsXmadZeroBranchEnabled() &&
                  (ctx.stage == Stage::VertexA || ctx.stage == Stage::VertexB ||
                   ctx.stage == Stage::Mesh || ctx.stage == Stage::Task ||
                   ctx.stage == Stage::Compute)) ||
                 (Shader::W72SparseOptEnabled() && !Sirit::ValidId(ctx.sparse_resolve_load_func)))) {
                PreScanSparseBaseCounts(ctx, *current_block);
            }
            ctx.AddLabel(label);
            ctx.current_ir_block = current_block;
            ctx.SetCurrentSpirvBlock(label);
            const bool in_entry{is_first_block};
            is_first_block = false;
            if (!entry_vars_declared) {
                entry_vars_declared = true;
                declare_entry_variables();
                init_entry_state();
            }
            bool pending_direct_alloc{ctx.mesh_direct_out && !ctx.mesh_direct_alloc_emitted &&
                                      ctx.mesh_direct_reconverge_at_block_entry &&
                                      node.data.block == ctx.mesh_direct_reconverge_block};
            std::vector<u32> pending_dom_shfl_stores;
            std::vector<std::pair<IR::Inst*, Id>> pending_u16_phi_converts;
            const auto flush_pending_u16_phis = [&] {
                if (pending_u16_phi_converts.empty()) {
                    return;
                }
                for (const auto& [phi_inst, phi_u16] : pending_u16_phi_converts) {
                    phi_inst->SetDefinition(ctx.OpUConvert(ctx.U32[1], phi_u16));
                }
                pending_u16_phi_converts.clear();
            };
            bool probed{!probe};
            bool hoisted_table{!ctx.uses_page_load_only || ctx.wants_sparse_bda ||
                               ctx.HasPageResolvePushConstants()};
            const auto hoist_push_constants = [&] {
                hoisted_table = true;
                ctx.guest_pages_table_addr = ctx.OpLoad(
                    ctx.U64,
                    ctx.OpAccessChain(ctx.TypePointer(spv::StorageClass::PushConstant, ctx.U64),
                                      ctx.rescaling_push_constants,
                                      ctx.Const(ctx.guest_pages_member_index)));
                if (ctx.slim_resolve_page) {
                    ctx.guest_pages_table_valid = ctx.OpINotEqual(
                        ctx.U1, ctx.guest_pages_table_addr, ctx.Constant(ctx.U64, u64{0}));
                }
            };
            for (IR::Inst& inst : node.data.block->Instructions()) {
                if (inst.GetOpcode() != IR::Opcode::Phi) {
                    flush_pending_u16_phis();
                }
                if (!hoisted_table && inst.GetOpcode() != IR::Opcode::Phi) {
                    hoist_push_constants();
                }
                if (!probed && inst.GetOpcode() != IR::Opcode::Phi) {   // (after the phis: they must lead the block)
                    probed = true;
                    const u32 at{128U + std::min<u32>(block_index(node.data.block), 4000U)};
                    const Id counter{ctx.OpAccessChain(ctx.storage_types.U32.element, ctx.probe_log, ctx.u32_zero_value,
                                                       ctx.Const(at))};
                    ctx.OpAtomicIAdd(ctx.U32[1], counter, ctx.Const(static_cast<u32>(spv::Scope::Device)), ctx.u32_zero_value,
                                     ctx.Const(1U));
                }
                if (pending_direct_alloc && inst.GetOpcode() != IR::Opcode::Phi) {
                    pending_direct_alloc = false;
                    EmitDirectOutReconvergeAlloc(ctx);
                }
                if (!pending_dom_shfl_stores.empty() && inst.GetOpcode() != IR::Opcode::Phi) {
                    for (const u32 gid : pending_dom_shfl_stores) {
                        EmitShuffleTransposeStore(ctx, gid);
                    }
                    pending_dom_shfl_stores.clear();
                }
                if (ctx.wmma16_fused.active) {
                    if (ctx.wmma16_fused.skip_insts.contains(&inst)) continue;
                    if (inst.GetOpcode() == IR::Opcode::MatrixMulAddF16) {
                        EmitMatrixMulAddF16Fused(ctx, &inst);
                        continue;
                    }
                }
                if (inst.GetOpcode() == IR::Opcode::SubgroupBarrier &&
                    !ctx.elided_subgroup_barriers.empty() &&
                    ctx.elided_subgroup_barriers.contains(&inst)) {
                    Shader::GetW82Ir3Stats().bar_elided.fetch_add(1, std::memory_order_relaxed);
                    continue;
                }
                ctx.current_inst_relaxed = ctx.frag_fp16_active && ctx.relaxed_fp32_insts.contains(&inst);
                if (!ctx.narrow_u16_insts.empty() && ctx.narrow_u16_insts.contains(&inst)) {
                    EmitNarrowU16Inst(ctx, &inst);
                } else {
                    EmitInst(ctx, &inst);
                    if (inst.GetOpcode() == IR::Opcode::Phi &&
                        !ctx.u16_loop_phis.empty() && ctx.u16_loop_phis.contains(&inst)) {
                        pending_u16_phi_converts.emplace_back(&inst, inst.Definition<Id>());
                    }
                }
                if (ctx.current_inst_relaxed) {
                    const Id def{inst.Definition<Id>()};
                    if (Sirit::ValidId(def) && inst.GetOpcode() != IR::Opcode::ImageRead) {
                        const bool already_decorated =
                            (inst.GetOpcode() >= IR::Opcode::BindlessImageSampleImplicitLod &&
                             inst.GetOpcode() <= IR::Opcode::ImageRead &&
                             inst.Flags<IR::TextureInstInfo>().relaxed_precision != 0);
                        if (!already_decorated) {
                            ctx.MarkRelaxedPrecision(def);
                        }
                    }
                }
                if (((ctx.stage == Stage::Fragment &&
                      (Shader::W78BoundedSamF16Enabled() || Shader::W82VgprLoopU16SamEnabled())) ||
                     (ctx.stage == Stage::Compute && Shader::W82VgprLoopU16SamEnabled())) &&
                    !inst.HasAssociatedPseudoOperation()) {
                    const Id def{inst.Definition<Id>()};
                    if (Sirit::ValidId(def)) {
                        const auto is_bounded_sam_inst = [&](const IR::Value& v) -> bool {
                            const IR::Inst* const src{v.Resolve().TryInstRecursive()};
                            return src && ctx.bounded_sam_f16_insts.contains(src);
                        };
                        const auto is_bounded_imm = [](const IR::Value& v) -> bool {
                            const IR::Value r{v.Resolve()};
                            if (!r.IsImmediate() || r.Type() != IR::Type::F32) {
                                return false;
                            }
                            const f32 f{r.F32()};
                            return std::isfinite(f) && std::fabs(f) <= 4.0f;
                        };
                        const IR::Opcode op{inst.GetOpcode()};
                        if (op == IR::Opcode::CompositeExtractF32x2 ||
                            op == IR::Opcode::CompositeExtractF32x3 ||
                            op == IR::Opcode::CompositeExtractF32x4) {
                            if (is_bounded_sam_inst(inst.Arg(0))) {
                                ctx.MarkRelaxedPrecision(def);
                                ctx.bounded_sam_f16_insts.insert(&inst);
                            }
                        } else if (op == IR::Opcode::FPSaturate32) {
                            if (is_bounded_sam_inst(inst.Arg(0))) {
                                ctx.MarkRelaxedPrecision(def);
                                if (Shader::W82VgprLoopU16SamEnabled()) {
                                    ctx.bounded_sam_f16_insts.insert(&inst);
                                }
                            }
                        } else if (op == IR::Opcode::FPClamp32) {
                            if (is_bounded_sam_inst(inst.Arg(0)) &&
                                is_bounded_imm(inst.Arg(1)) && is_bounded_imm(inst.Arg(2))) {
                                ctx.MarkRelaxedPrecision(def);
                                if (Shader::W82VgprLoopU16SamEnabled()) {
                                    ctx.bounded_sam_f16_insts.insert(&inst);
                                }
                            }
                        } else if (op == IR::Opcode::FPFma32) {
                            bool has_sam{false};
                            bool all_safe{true};
                            for (size_t i = 0; i < 3; ++i) {
                                const IR::Value a{inst.Arg(i)};
                                if (is_bounded_sam_inst(a)) {
                                    has_sam = true;
                                } else if (!is_bounded_imm(a)) {
                                    all_safe = false;
                                    break;
                                }
                            }
                            if (has_sam && all_safe) {
                                ctx.MarkRelaxedPrecision(def);
                            }
                        }
                    }
                }
                ctx.current_inst_relaxed = false;
                if (ctx.uses_dom_shfl_transpose_lds) {
                    if (const auto sit = ctx.shfl_transpose_store_after.find(&inst);
                        sit != ctx.shfl_transpose_store_after.end()) {
                        if (inst.GetOpcode() == IR::Opcode::Phi) {
                            for (const u32 gid : sit->second) {
                                pending_dom_shfl_stores.push_back(gid);
                            }
                        } else {
                            for (const u32 gid : sit->second) {
                                EmitShuffleTransposeStore(ctx, gid);
                            }
                        }
                    }
                }
            }
            flush_pending_u16_phis();
            if (!pending_dom_shfl_stores.empty()) {
                for (const u32 gid : pending_dom_shfl_stores) {
                    EmitShuffleTransposeStore(ctx, gid);
                }
                pending_dom_shfl_stores.clear();
            }
            if (in_entry && !hoisted_table) {
                hoist_push_constants();
            }
            if (pending_direct_alloc) {
                pending_direct_alloc = false;
                EmitDirectOutReconvergeAlloc(ctx);
            }
            FlushDirectAttrWrites(ctx);
            break;
        }
        case IR::AbstractSyntaxNode::Type::If: {
            const Id if_label{node.data.if_node.body->Definition<Id>()};
            const Id endif_label{node.data.if_node.merge->Definition<Id>()};
            // (claysong: the shared warp's region, said before the merge instruction, which must stand right before its branch)
            WarpOpenRegion(ctx, node.data.if_node.body, ctx.Def(node.data.if_node.cond));
            ctx.OpSelectionMerge(endif_label, spv::SelectionControlMask::MaskNone);
            ctx.OpBranchConditional(ctx.Def(node.data.if_node.cond), if_label, endif_label);
            break;
        }
        case IR::AbstractSyntaxNode::Type::Loop: {
            ++ctx.in_loop;
            const Id body_label{node.data.loop.body->Definition<Id>()};
            const Id continue_label{node.data.loop.continue_block->Definition<Id>()};
            const Id endloop_label{node.data.loop.merge->Definition<Id>()};

            ctx.OpLoopMerge(endloop_label, continue_label, spv::LoopControlMask::MaskNone);
            ctx.OpBranch(body_label);
            break;
        }
        case IR::AbstractSyntaxNode::Type::Break: {
            const Id break_label{node.data.break_node.merge->Definition<Id>()};
            const Id skip_label{node.data.break_node.skip->Definition<Id>()};
            ctx.OpBranchConditional(ctx.Def(node.data.break_node.cond), break_label, skip_label);
            break;
        }
        case IR::AbstractSyntaxNode::Type::EndIf:
            WarpCloseRegion(ctx);
            if (current_block) {
                ctx.OpBranch(node.data.end_if.merge->Definition<Id>());
            }
            break;
        case IR::AbstractSyntaxNode::Type::Repeat: {
            if (ctx.in_loop > 0U) {
                --ctx.in_loop;
            }
            Id cond{ctx.Def(node.data.repeat.cond)};
            if (!Settings::values.disable_shader_loop_safety_checks) {
                const Id pointer_type{ctx.TypePointer(spv::StorageClass::Private, ctx.U32[1])};
                const Id safety_counter{ctx.AddGlobalVariable(
                    pointer_type, spv::StorageClass::Private, ctx.Const(0x2000u))};
                if (ctx.profile.supported_spirv >= 0x00010400) {
                    ctx.interfaces.push_back(safety_counter);
                }
                const Id old_counter{ctx.OpLoad(ctx.U32[1], safety_counter)};
                const Id new_counter{ctx.OpISub(ctx.U32[1], old_counter, ctx.Const(1u))};
                ctx.OpStore(safety_counter, new_counter);

                const Id safety_cond{
                    ctx.OpSGreaterThanEqual(ctx.U1, new_counter, ctx.u32_zero_value)};
                cond = ctx.OpLogicalAnd(ctx.U1, cond, safety_cond);
            }
            const Id loop_header_label{node.data.repeat.loop_header->Definition<Id>()};
            const Id merge_label{node.data.repeat.merge->Definition<Id>()};
            ctx.OpBranchConditional(cond, loop_header_label, merge_label);
            break;
        }
        case IR::AbstractSyntaxNode::Type::Return:
            ctx.OpReturn();
            break;
        case IR::AbstractSyntaxNode::Type::Unreachable:
            if (ctx.stage == Stage::Mesh && !ctx.mesh_fallback) {
                // (claysong) an indirect branch to none of its table's targets: the mesh shader leaves with no outputs.
                // RADV makes OpUnreachable a return that leaves its output counts undefined, and GS_ALLOC_REQ then asked
                // for a garbage count and hung the GPU (issue 1000). Marker for OpSetMeshOutputsEXT 0 0
                // (PatchMeshInstructions); the epilogue writes the outputs, so none were written yet
                ctx.OpStore(ctx.u32_zero_value, ctx.u32_zero_value);
                ctx.mesh_zero_outputs_marker = true;
                ctx.OpReturn();
            } else {
                ctx.OpUnreachable();
            }
            break;
        }
        if (node.type != IR::AbstractSyntaxNode::Type::Block) {
            current_block = nullptr;
            ctx.current_ir_block = nullptr;
        }
    }
    ctx.entry_sparse_deltas = {};
    ctx.entry_sparse_zero_bda = {};
    ctx.entry_sparse_sink_bda = {};
}

Id DefineMain(EmitContext& ctx, IR::Program& program) {
    const Id void_function{ctx.TypeFunction(ctx.void_id)};
    const Id main{ctx.OpFunction(ctx.void_id, spv::FunctionControlMask::MaskNone, void_function)};
    for (IR::Block* const block : program.blocks) {
        block->SetDefinition(ctx.OpLabel());
    }
    Traverse(ctx, program);
    ctx.OpFunctionEnd();
    return main;
}

spv::ExecutionMode ExecutionMode(TessPrimitive primitive) {
    switch (primitive) {
    case TessPrimitive::Isolines:
        return spv::ExecutionMode::Isolines;
    case TessPrimitive::Triangles:
        return spv::ExecutionMode::Triangles;
    case TessPrimitive::Quads:
        return spv::ExecutionMode::Quads;
    }
    throw InvalidArgument("Tessellation primitive {}", primitive);
}

spv::ExecutionMode ExecutionMode(TessSpacing spacing) {
    switch (spacing) {
    case TessSpacing::Equal:
        return spv::ExecutionMode::SpacingEqual;
    case TessSpacing::FractionalOdd:
        return spv::ExecutionMode::SpacingFractionalOdd;
    case TessSpacing::FractionalEven:
        return spv::ExecutionMode::SpacingFractionalEven;
    }
    throw InvalidArgument("Tessellation spacing {}", spacing);
}

void DefineEntryPoint(const IR::Program& program, EmitContext& ctx, Id main) {
    const std::span interfaces(ctx.interfaces.data(), ctx.interfaces.size());
    if (ctx.mesh_fallback && (program.stage == Stage::Task || program.stage == Stage::Mesh)) {
        // (claysong, issue 640: on a GPU without mesh shaders, a task or mesh program is a compute shader)
        const u32 local_x{ctx.mesh_pack2 ? 64U : program.workgroup_size[0]};
        ctx.AddExecutionMode(main, spv::ExecutionMode::LocalSize, local_x, 1U, 1U);
        ctx.AddEntryPoint(spv::ExecutionModel::GLCompute, main, "main", interfaces);
        return;
    }
    spv::ExecutionModel execution_model{};
    switch (program.stage) {
    case Stage::Compute: {
        const std::array<u32, 3> workgroup_size{program.workgroup_size};
        const u32 local_x{ctx.cs_pack2_direct && ctx.cs_pack2_wg_y == 1U
                              ? workgroup_size[0] * 2U
                              : workgroup_size[0]};
        const u32 local_y{ctx.cs_pack2_direct && ctx.cs_pack2_wg_y > 1U
                              ? workgroup_size[1] * 2U
                              : workgroup_size[1]};
        execution_model = spv::ExecutionModel::GLCompute;
        ctx.AddExecutionMode(main, spv::ExecutionMode::LocalSize, local_x,
                             local_y, workgroup_size[2]);
        break;
    }
    case Stage::VertexB:
        execution_model = spv::ExecutionModel::Vertex;
        break;
    case Stage::Task:
        execution_model = spv::ExecutionModel::TaskEXT;
        ctx.AddExecutionMode(main, spv::ExecutionMode::LocalSize, program.workgroup_size[0], 1U,
                             1U);
        break;
    case Stage::Mesh:
        execution_model = spv::ExecutionModel::MeshEXT;
        ctx.AddExecutionMode(main, spv::ExecutionMode::LocalSize, program.workgroup_size[0], 1U,
                             1U);
        ctx.AddExecutionMode(main, spv::ExecutionMode::OutputVertices, program.mesh.max_vertices);
        ctx.AddExecutionMode(main, spv::ExecutionMode::OutputPrimitivesEXT,
                             program.mesh.max_primitives);
        ctx.AddExecutionMode(main, program.mesh.Corners() == 1   ? spv::ExecutionMode::OutputPoints
                                   : program.mesh.Corners() == 2 ? spv::ExecutionMode::OutputLinesEXT
                                                                 : spv::ExecutionMode::OutputTrianglesEXT);
        break;
    case Stage::TessellationControl:
        execution_model = spv::ExecutionModel::TessellationControl;
        ctx.AddCapability(spv::Capability::Tessellation);
        ctx.AddExecutionMode(main, spv::ExecutionMode::OutputVertices, program.invocations);
        break;
    case Stage::TessellationEval:
        execution_model = spv::ExecutionModel::TessellationEvaluation;
        ctx.AddCapability(spv::Capability::Tessellation);
        ctx.AddExecutionMode(main, ExecutionMode(ctx.runtime_info.tess_primitive));
        ctx.AddExecutionMode(main, ExecutionMode(ctx.runtime_info.tess_spacing));
        ctx.AddExecutionMode(main, ctx.runtime_info.tess_clockwise
                                       ? spv::ExecutionMode::VertexOrderCw
                                       : spv::ExecutionMode::VertexOrderCcw);
        break;
    case Stage::Geometry:
        execution_model = spv::ExecutionModel::Geometry;
        ctx.AddCapability(spv::Capability::Geometry);
        if (ctx.profile.support_geometry_streams) {
            ctx.AddCapability(spv::Capability::GeometryStreams);
        }
        switch (ctx.runtime_info.input_topology) {
        case InputTopology::Points:
            ctx.AddExecutionMode(main, spv::ExecutionMode::InputPoints);
            break;
        case InputTopology::Lines:
            ctx.AddExecutionMode(main, spv::ExecutionMode::InputLines);
            break;
        case InputTopology::LinesAdjacency:
            ctx.AddExecutionMode(main, spv::ExecutionMode::InputLinesAdjacency);
            break;
        case InputTopology::Triangles:
            ctx.AddExecutionMode(main, spv::ExecutionMode::Triangles);
            break;
        case InputTopology::TrianglesAdjacency:
            ctx.AddExecutionMode(main, spv::ExecutionMode::InputTrianglesAdjacency);
            break;
        }
        switch (program.output_topology) {
        case OutputTopology::PointList:
            ctx.AddExecutionMode(main, spv::ExecutionMode::OutputPoints);
            break;
        case OutputTopology::LineStrip:
            ctx.AddExecutionMode(main, spv::ExecutionMode::OutputLineStrip);
            break;
        case OutputTopology::TriangleStrip:
            ctx.AddExecutionMode(main, spv::ExecutionMode::OutputTriangleStrip);
            break;
        }
        if (program.info.stores[IR::Attribute::PointSize]) {
            ctx.AddCapability(spv::Capability::GeometryPointSize);
        }
        ctx.AddExecutionMode(main, spv::ExecutionMode::OutputVertices, program.output_vertices);
        ctx.AddExecutionMode(main, spv::ExecutionMode::Invocations, program.invocations);
        if (program.is_geometry_passthrough) {
            if (ctx.profile.support_geometry_shader_passthrough) {
                ctx.AddExtension("SPV_NV_geometry_shader_passthrough");
                ctx.AddCapability(spv::Capability::GeometryShaderPassthroughNV);
            } else {
                LOG_WARNING(Shader_SPIRV, "Geometry shader passthrough used with no support");
            }
        }
        break;
    case Stage::Fragment:
        execution_model = spv::ExecutionModel::Fragment;
        if (ctx.profile.lower_left_origin_mode) {
            ctx.AddExecutionMode(main, spv::ExecutionMode::OriginLowerLeft);
        } else {
            ctx.AddExecutionMode(main, spv::ExecutionMode::OriginUpperLeft);
        }
        if (program.info.stores_frag_depth) {
            ctx.AddExecutionMode(main, spv::ExecutionMode::DepthReplacing);
        }
        {
            bool emit_early_z = ctx.runtime_info.force_early_z && !program.info.stores_frag_depth;
            if (!emit_early_z && !program.info.stores_frag_depth &&
                Shader::W100RoEarlyZEnabled() &&
                !program.info.uses_demote_to_helper_invocation &&
                !program.info.stores_global_memory &&
                !program.info.stores_sample_mask &&
                !program.info.uses_atomic_image_u32 &&
                !program.info.uses_typeless_image_writes &&
                !program.info.uses_global_increment &&
                !program.info.uses_global_decrement &&
                !program.info.uses_atomic_f32_add &&
                !program.info.uses_atomic_f16x2_add &&
                !program.info.uses_atomic_f16x2_min &&
                !program.info.uses_atomic_f16x2_max &&
                !program.info.uses_atomic_f32x2_add &&
                !program.info.uses_atomic_f32x2_min &&
                !program.info.uses_atomic_f32x2_max &&
                !program.info.uses_atomic_s32_min &&
                !program.info.uses_atomic_s32_max &&
                !program.info.uses_int64_bit_atomics) {
                bool any_write = false;
                for (const auto& d : program.info.storage_buffers_descriptors) {
                    if (d.is_written) {
                        any_write = true;
                        break;
                    }
                }
                if (!any_write) {
                    for (const auto& d : program.info.image_descriptors) {
                        if (d.is_written) {
                            any_write = true;
                            break;
                        }
                    }
                }
                if (!any_write) {
                    for (const auto& d : program.info.image_buffer_descriptors) {
                        if (d.is_written) {
                            any_write = true;
                            break;
                        }
                    }
                }
                if (!any_write) {
                    for (const IR::Block* const block : program.blocks) {
                        for (const IR::Inst& inst : *block) {
                            if (!inst.MayHaveSideEffects()) {
                                continue;
                            }
                            switch (inst.GetOpcode()) {
                            case IR::Opcode::ConditionRef:
                            case IR::Opcode::Reference:
                            case IR::Opcode::PhiMove:
                            case IR::Opcode::Prologue:
                            case IR::Opcode::Epilogue:
                            case IR::Opcode::Join:
                            case IR::Opcode::SetFragColor:
                            case IR::Opcode::WriteLocal:
                            case IR::Opcode::Barrier:
                            case IR::Opcode::SubgroupBarrier:
                            case IR::Opcode::WorkgroupMemoryBarrier:
                            case IR::Opcode::DeviceMemoryBarrier:
                                break;
                            default:
                                any_write = true;
                                break;
                            }
                            if (any_write) {
                                break;
                            }
                        }
                        if (any_write) {
                            break;
                        }
                    }
                }
                if (!any_write) {
                    emit_early_z = true;
                }
            }
            if (emit_early_z) {
                ctx.AddExecutionMode(main, spv::ExecutionMode::EarlyFragmentTests);
            }
        }
        if (ctx.profile.support_shader_quad_control && program.info.uses_quad_shuffles) {
            ctx.AddExtension("SPV_KHR_quad_control");
            ctx.AddCapability(spv::Capability::QuadControlKHR);
            ctx.AddExecutionMode(main, spv::ExecutionMode::RequireFullQuadsKHR);
        }
        break;
    default:
        throw NotImplementedException("Stage {}", program.stage);
    }
    ctx.AddEntryPoint(execution_model, main, "main", interfaces);
}

void SetupDenormControl(const Profile& profile, const IR::Program& program, EmitContext& ctx,
                        Id main_func) {
    const Info& info{program.info};
    if (info.uses_fp32_denorms_flush && info.uses_fp32_denorms_preserve) {
        LOG_DEBUG(Shader_SPIRV, "Fp32 denorm flush and preserve on the same shader");
    } else if (info.uses_fp32_denorms_flush) {
        if (profile.support_fp32_denorm_flush && !profile.has_broken_fp32_denorm_flush) {
            ctx.AddCapability(spv::Capability::DenormFlushToZero);
            ctx.AddExecutionMode(main_func, spv::ExecutionMode::DenormFlushToZero, 32U);
        } else {
            // Drivers will most likely flush denorms by default, no need to warn
        }
    } else if (info.uses_fp32_denorms_preserve) {
        const bool fs_fast_math{Shader::W155FsFastMathEnabled() && program.stage == Stage::Fragment};
        if (profile.support_fp32_denorm_preserve && !fs_fast_math) {
            ctx.AddCapability(spv::Capability::DenormPreserve);
            ctx.AddExecutionMode(main_func, spv::ExecutionMode::DenormPreserve, 32U);
        } else {
            LOG_DEBUG(Shader_SPIRV, "Fp32 denorm preserve used in shader without host support");
        }
    }
    if (!profile.support_separate_denorm_behavior || profile.has_broken_fp16_float_controls) {
        // No separate denorm behavior
        return;
    }
    if (info.uses_fp16_denorms_flush && info.uses_fp16_denorms_preserve) {
        LOG_DEBUG(Shader_SPIRV, "Fp16 denorm flush and preserve on the same shader");
    } else if (info.uses_fp16_denorms_flush) {
        if (profile.support_fp16_denorm_flush) {
            ctx.AddCapability(spv::Capability::DenormFlushToZero);
            ctx.AddExecutionMode(main_func, spv::ExecutionMode::DenormFlushToZero, 16U);
        } else {
            // Same as fp32, no need to warn as most drivers will flush by default
        }
    } else if (info.uses_fp16_denorms_preserve) {
        if (profile.support_fp16_denorm_preserve) {
            ctx.AddCapability(spv::Capability::DenormPreserve);
            ctx.AddExecutionMode(main_func, spv::ExecutionMode::DenormPreserve, 16U);
        } else {
            LOG_DEBUG(Shader_SPIRV, "Fp16 denorm preserve used in shader without host support");
        }
    }
}

void SetupSignedNanCapabilities(const Profile& profile, const IR::Program& program,
                                EmitContext& ctx, Id main_func) {
    if (profile.has_broken_fp16_float_controls && program.info.uses_fp16) {
        return;
    }
    const bool fs_fast_math{Shader::W155FsFastMathEnabled() && program.stage == Stage::Fragment};
    if (!fs_fast_math && program.info.uses_fp16 && profile.support_fp16_signed_zero_nan_preserve) {
        ctx.AddCapability(spv::Capability::SignedZeroInfNanPreserve);
        ctx.AddExecutionMode(main_func, spv::ExecutionMode::SignedZeroInfNanPreserve, 16U);
    }
    if (!fs_fast_math && profile.support_fp32_signed_zero_nan_preserve) {
        ctx.AddCapability(spv::Capability::SignedZeroInfNanPreserve);
        ctx.AddExecutionMode(main_func, spv::ExecutionMode::SignedZeroInfNanPreserve, 32U);
    }
    if (program.info.uses_fp64 && profile.support_fp64_signed_zero_nan_preserve) {
        ctx.AddCapability(spv::Capability::SignedZeroInfNanPreserve);
        ctx.AddExecutionMode(main_func, spv::ExecutionMode::SignedZeroInfNanPreserve, 64U);
    }
}

void SetupTransformFeedbackCapabilities(EmitContext& ctx, Id main_func) {
    if (ctx.runtime_info.xfb_count == 0) {
        return;
    }
    ctx.AddCapability(spv::Capability::TransformFeedback);
    ctx.AddExecutionMode(main_func, spv::ExecutionMode::Xfb);
}

void SetupCapabilities(const Profile& profile, const Info& info, EmitContext& ctx) {
    if (!ctx.u16_loop_phis.empty()) {
        ctx.AddCapability(spv::Capability::Int16);
    }
    if (info.uses_sampled_1d) {
        ctx.AddCapability(spv::Capability::Sampled1D);
    }
    if (info.uses_image_1d) {
        ctx.AddCapability(spv::Capability::Image1D);
    }
    if (info.uses_sparse_residency) {
        ctx.AddCapability(spv::Capability::SparseResidency);
    }
    if (info.uses_demote_to_helper_invocation && profile.support_demote_to_helper_invocation &&
        !ctx.can_terminate_on_demote) {
        if (profile.supported_spirv < 0x00010600) {
            ctx.AddExtension("SPV_EXT_demote_to_helper_invocation");
        }
        ctx.AddCapability(spv::Capability::DemoteToHelperInvocation);
    }
    if (info.stores[IR::Attribute::ViewportIndex] && profile.support_multi_viewport) {
        ctx.AddCapability(spv::Capability::MultiViewport);
    }
    if (info.stores[IR::Attribute::ViewportMask] && profile.support_viewport_mask) {
        ctx.AddExtension("SPV_NV_viewport_array2");
        ctx.AddCapability(spv::Capability::ShaderViewportMaskNV);
    }
    if (info.stores[IR::Attribute::Layer] || info.stores[IR::Attribute::ViewportIndex]) {
        if (profile.support_viewport_index_layer_non_geometry && ctx.stage != Stage::Geometry) {
            ctx.AddExtension("SPV_EXT_shader_viewport_index_layer");
            ctx.AddCapability(spv::Capability::ShaderViewportIndexLayerEXT);
        }
    }
    if ((!profile.support_vertex_instance_id &&
         (info.loads[IR::Attribute::InstanceId] || info.loads[IR::Attribute::VertexId])) ||
        info.loads[IR::Attribute::BaseInstance] || info.loads[IR::Attribute::BaseVertex] ||
        info.loads[IR::Attribute::DrawID] || (ctx.wants_mesh_first && !ctx.mesh_fallback) ||
        (ctx.stage == Stage::VertexB &&
         (ctx.runtime_info.batch_cbuf_index >= 0 || ctx.runtime_info.batch_cbuf2_index >= 0 ||
          ctx.runtime_info.batch_id_location >= 0 || ctx.runtime_info.batch_layer_slot != 0xFFu))) {
        ctx.AddExtension("SPV_KHR_shader_draw_parameters");
        ctx.AddCapability(spv::Capability::DrawParameters);
    }
    if (ctx.stage == Stage::VertexB && ctx.runtime_info.batch_layer_slot != 0xFFu) {
        ctx.AddCapability(spv::Capability::ShaderLayer);
    }
    if (ctx.stage == Stage::Fragment && ctx.runtime_info.batch_mat_table_enabled) {
        ctx.AddCapability(spv::Capability::GroupNonUniform);
        ctx.AddCapability(spv::Capability::GroupNonUniformVote);
        ctx.AddCapability(spv::Capability::GroupNonUniformBallot);
    }
    // (claysong: not for a stage on the shared warp, which has no subgroup instruction; its check keeps them)
    const bool subgroup_free{ctx.warp_shared && !ctx.warp_shared_check};
    if ((info.uses_subgroup_vote || info.uses_subgroup_invocation_id ||
         info.uses_subgroup_shuffles || info.uses_subgroup_mask) &&
        profile.support_vote && profile.SupportsSubgroupStage(ctx.stage) && !subgroup_free) {
        ctx.AddCapability(spv::Capability::GroupNonUniformBallot);
        ctx.AddCapability(spv::Capability::GroupNonUniformShuffle);
        if (info.uses_subgroup_shuffles && profile.support_shuffle_relative) {
            ctx.AddCapability(spv::Capability::GroupNonUniformShuffleRelative);
        }
        if (!profile.warp_size_potentially_larger_than_guest) {
            // vote ops are only used when not taking the long path
            ctx.AddCapability(spv::Capability::GroupNonUniformVote);
        }
    }
    if (info.uses_subgroup_reduce && profile.SupportsSubgroupStage(ctx.stage) && !subgroup_free) {
        ctx.AddCapability(spv::Capability::GroupNonUniform);
        if (!profile.warp_size_potentially_larger_than_guest && profile.max_subgroup_size == 32 &&
            profile.support_subgroup_arithmetic) {
            ctx.AddCapability(spv::Capability::GroupNonUniformArithmetic);
        } else if (profile.support_subgroup_clustered) {
            ctx.AddCapability(spv::Capability::GroupNonUniformClustered);
        }
    }
    if (ctx.uses_clustered_reduce) {
        ctx.AddCapability(spv::Capability::GroupNonUniform);
        ctx.AddCapability(spv::Capability::GroupNonUniformClustered);
    }
    if (ctx.stage == Stage::Mesh && ctx.mesh_fallback &&
        profile.SupportsSubgroupStage(Stage::Compute) && profile.support_subgroup_arithmetic) {
        ctx.AddCapability(spv::Capability::GroupNonUniform);
        ctx.AddCapability(spv::Capability::GroupNonUniformArithmetic);
    }
    if ((ctx.stage == Stage::Task || ctx.stage == Stage::Mesh) &&
        ctx.MeshSingleSubgroupBroadcast()) {
        ctx.AddCapability(spv::Capability::GroupNonUniform);
        ctx.AddCapability(spv::Capability::GroupNonUniformBallot);
    }
    if (ctx.mesh_pack2) {
        ctx.AddCapability(spv::Capability::GroupNonUniform);
        ctx.AddCapability(spv::Capability::GroupNonUniformBallot);
        if (!Shader::W166MeshPack2SafeEnabled() && profile.support_subgroup_clustered &&
            !profile.has_broken_spirv_subgroup_shuffle) {
            ctx.AddCapability(spv::Capability::GroupNonUniformClustered);
        } else {
            ctx.AddCapability(spv::Capability::GroupNonUniformShuffle);
        }
    }
    if (ctx.cs_scan_atomic_emitted) {
        ctx.AddCapability(spv::Capability::GroupNonUniform);
        ctx.AddCapability(spv::Capability::GroupNonUniformArithmetic);
        ctx.AddCapability(spv::Capability::GroupNonUniformVote);
        ctx.AddCapability(spv::Capability::GroupNonUniformBallot);
    }
    if (info.uses_cooperative_matrix && !mma_software) {
        ctx.AddExtension("SPV_KHR_cooperative_matrix");
        ctx.AddCapability(spv::Capability::CooperativeMatrixKHR);
        ctx.AddExtension("SPV_KHR_vulkan_memory_model");
        ctx.AddCapability(spv::Capability::VulkanMemoryModel);
        ctx.AddCapability(spv::Capability::VulkanMemoryModelDeviceScope);
        ctx.SetMemoryModel(spv::MemoryModel::VulkanKHR);
    }
    if (info.uses_cooperative_matrix && mma_software) {   // (claysong: DefineSoftwareMatrixFunction's)
        ctx.AddCapability(spv::Capability::GroupNonUniform);
        ctx.AddCapability(spv::Capability::GroupNonUniformShuffle);
        if (mma_software_form == static_cast<uint32_t>(SoftwareMmaForm::Dot2)) {   // (its OpFDot2MixAcc32VALVE)
            ctx.AddExtension(kMixedFloatDotProductExtension);
            ctx.AddCapability(kDotProductFloat16AccFloat32VALVE);
        }
    }
    if (info.uses_quad_shuffles) {
        if (profile.support_quad_shuffles) {
            ctx.AddCapability(spv::Capability::GroupNonUniformQuad);
        }
        ctx.AddCapability(spv::Capability::GroupNonUniformShuffle);
    }
    if (ctx.uses_quad_broadcast) {
        ctx.AddCapability(spv::Capability::GroupNonUniformQuad);
    }
    if (info.uses_int64_bit_atomics && profile.support_int64_atomics) {
        ctx.AddCapability(spv::Capability::Int64Atomics);
    }
    if (info.uses_typeless_image_reads && profile.support_typeless_image_loads) {
        ctx.AddCapability(spv::Capability::StorageImageReadWithoutFormat);
    }
    if (info.uses_typeless_image_writes) {
        ctx.AddCapability(spv::Capability::StorageImageWriteWithoutFormat);
    }
    if (info.uses_image_buffers) {
        ctx.AddCapability(spv::Capability::ImageBuffer);
    }
    if (info.uses_sample_id) {
        ctx.AddCapability(spv::Capability::SampleRateShading);
    }
    if (info.uses_derivatives) {
        ctx.AddCapability(spv::Capability::DerivativeControl);
    }
    // TODO: Track this usage
    ctx.AddCapability(spv::Capability::ImageGatherExtended);
    ctx.AddCapability(spv::Capability::ImageQuery);
    ctx.AddCapability(spv::Capability::SampledBuffer);
    if (!ctx.non_uniform_ids.empty()) {
        if (ctx.profile.supported_spirv < 0x00010500)
            ctx.AddExtension("SPV_EXT_descriptor_indexing");
        ctx.AddCapability(spv::Capability::ShaderNonUniform);
        if (ctx.uses_nonuniform_sampled_image) {
            ctx.AddCapability(spv::Capability::SampledImageArrayNonUniformIndexing);
        }
        if (ctx.uses_nonuniform_storage_image) {
            ctx.AddCapability(spv::Capability::StorageImageArrayNonUniformIndexing);
        }
        if (ctx.uses_nonuniform_uniform_texel_buffer) {
            ctx.AddCapability(spv::Capability::UniformTexelBufferArrayNonUniformIndexing);
        }
        if (ctx.uses_nonuniform_storage_texel_buffer) {
            ctx.AddCapability(spv::Capability::StorageTexelBufferArrayNonUniformIndexing);
        }
    }
}

void PatchPhiNodes(IR::Program& program, EmitContext& ctx) {
            // Flatten all leading PHIs from each block into a vector
            std::vector<IR::Inst*> phi_instructions;
            for (IR::Block* block : program.blocks) {
                for (auto it = block->begin(); it != block->end(); ++it) {
                    if (it->GetOpcode() != IR::Opcode::Phi)
                        break;
                    phi_instructions.push_back(&*it);
                }
            }

            if (phi_instructions.empty()) {
                return; // nothing to patch
            }

            // Start "before" first PHI; advance on phi_arg == 0
            size_t phi_index = static_cast<size_t>(-1);

            ctx.PatchDeferredPhi([&](size_t phi_arg, Id parent) -> std::pair<Id, Id> {
                if (phi_arg == 0) {
                    ++phi_index;
                }
                IR::Inst* phi = phi_instructions[phi_index];
                const auto it{ctx.block_exit_labels.find(phi->PhiBlock(phi_arg))};
                const Id exit_label{it != ctx.block_exit_labels.end() ? it->second : parent};
                if (!ctx.u16_loop_phis.empty()) {
                    if (const auto u16_it = ctx.u16_loop_phis.find(phi);
                        u16_it != ctx.u16_loop_phis.end()) {
                        const auto& uinfo{u16_it->second};
                        if (phi_arg == uinfo.init_idx) {
                            return {ctx.Constant(ctx.U16, static_cast<u16>(uinfo.init_imm)),
                                    exit_label};
                        }
                        if (const auto def_it = ctx.u16_defs.find(uinfo.step_inst);
                            def_it != ctx.u16_defs.end()) {
                            return {def_it->second, exit_label};
                        }
                    }
                }
                return { ctx.Def(phi->Arg(phi_arg)), exit_label };
            });
        }

void RewriteOpcodes(std::vector<u32>& code, std::span<const std::pair<u32, spv::Op>> rewrites) {
    if (rewrites.empty()) {
        return;
    }
    size_t offset = 5;
    while (offset + 2 < code.size()) {
        const u32 word_count{code[offset] >> 16};
        const auto opcode{static_cast<spv::Op>(code[offset] & 0xFFFFu)};
        if (word_count == 0) {
            return;
        }
        if (opcode == spv::Op::OpGroupNonUniformShuffleXor ||
            opcode == spv::Op::OpGroupNonUniformQuadBroadcast) {
            const auto it{std::ranges::find(rewrites, code[offset + 2],
                                            &std::pair<u32, spv::Op>::first)};
            if (it != rewrites.end()) {
                code[offset] = (code[offset] & 0xFFFF0000u) | static_cast<u32>(it->second);
            }
        }
        offset += word_count;
    }
}

// Replaces the OpStore markers of the mesh instructions Sirit cannot emit: OpStore(vertices,
// primitives) becomes OpSetMeshOutputsEXT, and OpStore(x, y), OpStore(z, payload), OpReturn
// becomes the OpEmitMeshTasksEXT terminator.
void PatchMeshInstructions(std::vector<u32>& code, const EmitContext& ctx) {
    const bool set_outputs{Sirit::ValidId(ctx.mesh_outputs_marker[0])};
    const bool emit_tasks{Sirit::ValidId(ctx.mesh_tasks_marker[0])};
    const bool zero_outputs{ctx.mesh_zero_outputs_marker};
    if (!set_outputs && !emit_tasks && !zero_outputs) {
        return;
    }
    const auto store_at = [&](size_t offset, Id pointer, Id object) {
        return offset + 2 < code.size() &&
               code[offset] == ((3U << 16) | static_cast<u32>(spv::Op::OpStore)) &&
               code[offset + 1] == pointer.value && code[offset + 2] == object.value;
    };
    const auto& tasks{ctx.mesh_tasks_marker};
    size_t offset = 5;
    bool patched{};
    while (offset < code.size()) {
        const u32 word_count{code[offset] >> 16};
        if (word_count == 0) {
            break;
        }
        if (set_outputs &&
            store_at(offset, ctx.mesh_outputs_marker[0], ctx.mesh_outputs_marker[1])) {
            code[offset] = (3U << 16) | static_cast<u32>(spv::Op::OpSetMeshOutputsEXT);
            patched = true;
        } else if (zero_outputs && store_at(offset, ctx.u32_zero_value, ctx.u32_zero_value)) {
            code[offset] = (3U << 16) | static_cast<u32>(spv::Op::OpSetMeshOutputsEXT);
            patched = true;
        } else if (emit_tasks && store_at(offset, tasks[0], tasks[1]) &&
                   store_at(offset + 3, tasks[2], tasks[3]) && offset + 6 < code.size() &&
                   code[offset + 6] == ((1U << 16) | static_cast<u32>(spv::Op::OpReturn))) {
            const std::array<u32, 5> emit{(5U << 16) | static_cast<u32>(spv::Op::OpEmitMeshTasksEXT),
                                          tasks[0].value, tasks[1].value, tasks[2].value,
                                          tasks[3].value};
            code.erase(code.begin() + offset, code.begin() + offset + 7);
            code.insert(code.begin() + offset, emit.begin(), emit.end());
            patched = true;
            offset += emit.size();
            continue;
        }
        offset += word_count;
    }
    if (!patched) {
        throw LogicError("Mesh instruction markers not found");
    }
}

// W79 MAIN-V4-6: true when the program can not modify any memory: no global/storage/shared/local
// write, no image write, no atomic of any kind (opcode names containing "Write" or "Atomic"
// cover WriteGlobal*, WriteStorage*, WriteShared*, WriteLocal, *ImageWrite, IsbeWrite*, and all
// Global/Storage/Shared/Image atomics), and no descriptor or info flag that says otherwise.
bool ProgramIsMemoryReadOnly(const IR::Program& program) {
    const Info& info{program.info};
    if (info.stores_global_memory || info.uses_global_increment || info.uses_global_decrement ||
        info.uses_shared_increment || info.uses_shared_decrement || info.uses_atomic_f32_add ||
        info.uses_atomic_f16x2_add || info.uses_atomic_f16x2_min || info.uses_atomic_f16x2_max ||
        info.uses_atomic_f32x2_add || info.uses_atomic_f32x2_min || info.uses_atomic_f32x2_max ||
        info.uses_atomic_s32_min || info.uses_atomic_s32_max || info.uses_int64_bit_atomics ||
        info.uses_atomic_image_u32 || info.uses_typeless_image_writes) {
        return false;
    }
    for (const auto& desc : info.storage_buffers_descriptors) {
        if (desc.is_written) {
            return false;
        }
    }
    for (const auto& desc : info.image_descriptors) {
        if (desc.is_written) {
            return false;
        }
    }
    for (const auto& desc : info.image_buffer_descriptors) {
        if (desc.is_written) {
            return false;
        }
    }
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            const std::string_view name{IR::NameOf(inst.GetOpcode())};
            if (name.find("Write") != std::string_view::npos ||
                name.find("Atomic") != std::string_view::npos) {
                return false;
            }
        }
    }
    return true;
}
} // Anonymous namespace

bool CanUseCsPack2Direct(const Profile& profile, const IR::Program& program) {
    if (!(Shader::W76CsPack2DirectEnabled() || Shader::W84cCsWaveOverlapEnabled() ||
          Shader::W88CsUniformShflEnabled() || Shader::W97CsPack2AndPageCseEnabled()) ||
        program.stage != Stage::Compute || !profile.unified_descriptor_binding) {
        return false;
    }
    const u32 wg_total{program.workgroup_size[0] * program.workgroup_size[1] *
                       program.workgroup_size[2]};
    const bool is_1d_pack2{program.workgroup_size[1] == 1U && program.workgroup_size[2] == 1U &&
                           (program.workgroup_size[0] == 32U || program.workgroup_size[0] == 96U)};
    const bool is_2d_32_pack2{(Shader::W88CsUniformShflEnabled() ||
                               Shader::W97CsPack2AndPageCseEnabled()) &&
                              program.workgroup_size[2] == 1U &&
                              program.workgroup_size[1] > 1U && wg_total == 32U};
    if (!is_1d_pack2 && !is_2d_32_pack2) {
        return false;
    }
    const bool w79_subgroup_ok{
        (Shader::W79CsPack2IndirectEnabled() || Shader::W84cCsWaveOverlapEnabled() ||
         Shader::W97CsPack2AndPageCseEnabled() || is_2d_32_pack2) &&
        (wg_total == 32U ||
         (Shader::W84cCsWaveOverlapEnabled() && is_1d_pack2 && program.workgroup_size[0] == 96U)) &&
        profile.SupportsSubgroupStage(Stage::Compute) &&
        profile.warp_size_potentially_larger_than_guest && profile.min_subgroup_size >= 64U &&
        ((Shader::W93CsPack2Fp16Enabled() || Shader::W94CsFbOptEnabled() ||
          Shader::W97CsPack2AndPageCseEnabled())
             ? (profile.max_subgroup_size >= 64U)
             : (profile.max_subgroup_size == 64U)) &&
        (!program.info.uses_subgroup_reduce || profile.support_subgroup_clustered)};
    const bool w97_allow_shared{
        Shader::W97CsPack2AndPageCseEnabled() && wg_total == 32U &&
        profile.min_subgroup_size >= 64U && program.shared_memory_size <= 16384U &&
        (((program.shared_memory_size + 15U) & ~15U) * 2U + 1024U) <= 32768U};
    if ((!w97_allow_shared && program.shared_memory_size != 0U) ||
        program.info.uses_cooperative_matrix ||
        program.info.uses_render_area || program.info.uses_fswzadd ||
        program.info.uses_quad_shuffles || program.info.uses_shared_increment ||
        program.info.uses_shared_decrement) {
        return false;
    }
    if (!w79_subgroup_ok &&
        (program.info.uses_subgroup_vote || program.info.uses_subgroup_mask ||
         program.info.uses_subgroup_invocation_id || program.info.uses_subgroup_shuffles ||
         program.info.uses_subgroup_reduce)) {
        return false;
    }
    for (const IR::Block* const block : program.blocks) {
        for (const IR::Inst& inst : block->Instructions()) {
            switch (inst.GetOpcode()) {
            case IR::Opcode::DeviceMemoryBarrier:
            case IR::Opcode::SharedAtomicInc32:
            case IR::Opcode::SharedAtomicDec32:
                return false;
            case IR::Opcode::Barrier:
            case IR::Opcode::WorkgroupMemoryBarrier:
            case IR::Opcode::SubgroupBarrier:
            case IR::Opcode::LoadSharedU8:
            case IR::Opcode::LoadSharedS8:
            case IR::Opcode::LoadSharedU16:
            case IR::Opcode::LoadSharedS16:
            case IR::Opcode::LoadSharedU32:
            case IR::Opcode::LoadSharedU64:
            case IR::Opcode::LoadSharedU128:
            case IR::Opcode::WriteSharedU8:
            case IR::Opcode::WriteSharedU16:
            case IR::Opcode::WriteSharedU32:
            case IR::Opcode::WriteSharedU64:
            case IR::Opcode::WriteSharedU128:
            case IR::Opcode::SharedAtomicIAdd32:
            case IR::Opcode::SharedAtomicSMin32:
            case IR::Opcode::SharedAtomicUMin32:
            case IR::Opcode::SharedAtomicSMax32:
            case IR::Opcode::SharedAtomicUMax32:
            case IR::Opcode::SharedAtomicAnd32:
            case IR::Opcode::SharedAtomicOr32:
            case IR::Opcode::SharedAtomicXor32:
            case IR::Opcode::SharedAtomicExchange32:
            case IR::Opcode::SharedAtomicExchange64:
            case IR::Opcode::SharedAtomicExchange32x2:
                if (!w97_allow_shared) {
                    return false;
                }
                break;
            default:
                break;
            }
        }
    }
    if (program.workgroup_size[0] == 96U && Shader::W84cCsWaveOverlapEnabled()) {
        Shader::GetW84cShaderStats().cs_pack2_96.fetch_add(1, std::memory_order_relaxed);
    }
    return true;
}

std::vector<u32> EmitSPIRV(const Profile& profile, const RuntimeInfo& runtime_info, IR::Program& program, Bindings& bindings) {
    EmitContext ctx{profile, runtime_info, program, bindings};
    if (Shader::W79WarpUniformEnabled()) {
        ctx.w79_ro_memory = ProgramIsMemoryReadOnly(program);
    }
    program.mesh.fallback_uses_global_pool = ctx.mesh_attributes_global;
    program.mesh.fallback_pack2 = ctx.mesh_pack2;
    program.mesh.fallback_loop_direct_out = ctx.mesh_direct_has_loop_sites;
    if (program.info.uses_cooperative_matrix && mma_software) DefineSoftwareMatrixFunction(ctx, program);
    if (program.info.uses_cooperative_matrix && !mma_software && mma_wmma16) {
        if (!DefineWmma16MatrixFunction(ctx, program))
            DefineSoftwareMatrixFunction(ctx, program);   // (the tiles do not fit the shared memory)
        else if (mma_wmma16_fused)
            DefineWmma16PairFunction(ctx, program);
    }
    Id main{};
    if (runtime_info.mesh_fallback_vertex) {   // (claysong: the fallback's generated vertex stage, which reads the records)
        const Id void_function{ctx.TypeFunction(ctx.void_id)};
        main = ctx.OpFunction(ctx.void_id, spv::FunctionControlMask::MaskNone, void_function);
        ctx.AddLabel();
        EmitMeshFallbackVertexBody(ctx);
        ctx.OpReturn();
        ctx.OpFunctionEnd();
    } else {
        static const bool term_demote = [] {
            const char* const e = std::getenv("RX_VK_TERM_DEMOTE");
            return !e || e[0] != '0';
        }();
        if (term_demote && program.stage == Stage::Fragment &&
            program.info.uses_demote_to_helper_invocation &&
            !program.info.uses_derivatives && !program.info.uses_quad_shuffles &&
            !program.info.uses_subgroup_vote && !program.info.uses_subgroup_shuffles &&
            !program.info.uses_subgroup_reduce && !program.info.uses_subgroup_mask) {
            bool needs_helpers = false;
            for (const IR::Block* const block : program.blocks) {
                for (const IR::Inst& inst : block->Instructions()) {
                    switch (inst.GetOpcode()) {
                    case IR::Opcode::ImageSampleImplicitLod:
                    case IR::Opcode::BindlessImageSampleImplicitLod:
                    case IR::Opcode::BoundImageSampleImplicitLod:
                    case IR::Opcode::ImageSampleDrefImplicitLod:
                    case IR::Opcode::BindlessImageSampleDrefImplicitLod:
                    case IR::Opcode::BoundImageSampleDrefImplicitLod:
                    case IR::Opcode::ImageQueryLod:
                    case IR::Opcode::BindlessImageQueryLod:
                    case IR::Opcode::BoundImageQueryLod:
                    case IR::Opcode::DPdxFine:
                    case IR::Opcode::DPdxCoarse:
                    case IR::Opcode::DPdyFine:
                    case IR::Opcode::DPdyCoarse:
                    case IR::Opcode::IsHelperInvocation:
                        needs_helpers = true;
                        break;
                    default:
                        break;
                    }
                    if (needs_helpers) {
                        break;
                    }
                }
                if (needs_helpers) {
                    break;
                }
            }
            ctx.can_terminate_on_demote = !needs_helpers;
        }
        ComputeFragmentRelaxedPrecision(ctx, program);
        ComputeBoundedFp16(ctx, program);
        ComputeVertexPackF16(ctx, program);
        ComputeBoundedU16(ctx, program);
        ComputeLoopU16Phis(ctx, program);
        ComputePureReadLoopBarrierElision(ctx, program);
        ComputeVertexPositionStrictSlice(ctx, program);
        ComputeVertexVaryingF16(ctx, program);
        ComputeCarryBoolUses(ctx, program);
        main = DefineMain(ctx, program);
    }
    DefineEntryPoint(program, ctx, main);
    if (profile.support_float_controls) {
        ctx.AddExtension("SPV_KHR_float_controls");
        SetupDenormControl(profile, program, ctx, main);
        SetupSignedNanCapabilities(profile, program, ctx, main);
    }
    SetupCapabilities(profile, program.info, ctx);
    SetupTransformFeedbackCapabilities(ctx, main);
    PatchPhiNodes(program, ctx);
    std::vector<u32> code{ctx.Assemble()};
    RewriteOpcodes(code, ctx.opcode_rewrites);
    PatchMeshInstructions(code, ctx);
    if (program.stage == Stage::Fragment) {
        if (const u32 fs_fuse = FsFuseMode()) {
            const bool sg_ballot{profile.SupportsSubgroupStage(Stage::Fragment) &&
                                 profile.support_subgroup_ballot};
            const u32 eff_fuse{sg_ballot ? fs_fuse : (fs_fuse & ~4096u)};
            if (eff_fuse != 0u) {
                const bool allow_sg_ucf{profile.support_subgroup_uniform_control_flow};
                const bool allow_light_loop_wf{sg_ballot && Shader::W78SgWaterfallMode() >= 2};
                const auto fuse_res{Fuse::Run(code, eff_fuse, allow_sg_ucf, allow_light_loop_wf,
                                              Shader::W82VgprCsGmRematEnabled())};
                if (fuse_res.hoist_capped > 0) {
                    Shader::GetW82VgprStats().loop_hoist_capped.fetch_add(
                        static_cast<u64>(fuse_res.hoist_capped), std::memory_order_relaxed);
                }
            }
        }
    } else if (program.stage == Stage::Compute || program.stage == Stage::Mesh ||
               program.stage == Stage::Task) {
        if (const u32 cs_fuse = CsFuseMode()) {
            const auto fuse_res{
                Fuse::Run(code, cs_fuse, false, false, Shader::W82VgprCsGmRematEnabled())};
            if (fuse_res.hoist_capped > 0) {
                Shader::GetW82VgprStats().loop_hoist_capped.fetch_add(
                    static_cast<u64>(fuse_res.hoist_capped), std::memory_order_relaxed);
            }
        }
    }
    return code;
}

Id EmitPhi(EmitContext& ctx, IR::Inst* inst) {
    const size_t num_args{inst->NumArgs()};
    boost::container::small_vector<Id, 32> blocks;
    blocks.reserve(num_args);
    for (size_t index = 0; index < num_args; ++index) {
        blocks.push_back(inst->PhiBlock(index)->Definition<Id>());
    }
    if (!ctx.u16_loop_phis.empty() && ctx.u16_loop_phis.contains(inst)) {
        const Id phi_u16{ctx.DeferredOpPhi(ctx.U16, std::span(blocks.data(), blocks.size()))};
        ctx.u16_defs.emplace(inst, phi_u16);
        return phi_u16;
    }
    // The type of a phi instruction is stored in its flags
    const Id result_type{TypeId(ctx, inst->Flags<IR::Type>())};
    return ctx.DeferredOpPhi(result_type, std::span(blocks.data(), blocks.size()));
}

void EmitVoid(EmitContext&) {}

Id EmitIdentity(EmitContext& ctx, const IR::Value& value) {
    const Id id{ctx.Def(value)};
    if (!Sirit::ValidId(id)) {
        throw NotImplementedException("Forward identity declaration");
    }
    return id;
}

Id EmitConditionRef(EmitContext& ctx, const IR::Value& value) {
    const Id id{ctx.Def(value)};
    if (!Sirit::ValidId(id)) {
        throw NotImplementedException("Forward identity declaration");
    }
    return id;
}

void EmitReference(EmitContext&) {}

void EmitPhiMove(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetZeroFromOp(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetSignFromOp(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetCarryFromOp(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetOverflowFromOp(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetSparseFromOp(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

void EmitGetInBoundsFromOp(EmitContext&) {
    throw LogicError("Unreachable instruction");
}

} // namespace Shader::Backend::SPIRV
