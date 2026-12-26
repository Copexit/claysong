// SPDX-License-Identifier: GPL-3.0-or-later
// (claysong) A mod's curve in place of a fragment program's per-channel tone map fit (the CURVE program hooks,
// gpu/vk/program_hooks.h; vk_shader.cpp). The renderer knows no curve and no program: the hook brings the fit's two FMA
// constants, the luminance weights that tell its channels apart and the curve, a list of float operations; this pass
// finds the shape in the IR and emits the curve there.
//
// The shape, per channel: the scene (whatever it is made of) times an exposure, a constant buffer word, optionally times
// a shared exp2 adjustment; that through a fit whose first FMA is x * fit_a + fit_b; each channel's fit meeting its
// luminance weight first; the colour written to target 0 under a peak, a word of the exposure's bank. Only target 0's
// colour is replaced: the curve of the scene before the exposure, the exposure and the peak (at least 1).

#pragma once

#include <array>
#include <bit>
#include <cstdint>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "shader_recompiler/frontend/ir/ir_emitter.h"
#include "shader_recompiler/frontend/ir/program.h"

namespace Shader::Optimization {

/// The curve as a pass takes it (game/game.h's GAME_CURVE_* operations, 4 words each, checked by program_hooks.h
/// curve_ops_refuse before they come here)
struct CurveSpec {
    float fit_a = 0, fit_b = 0;
    float weights[3]{};
    const uint32_t* ops = nullptr;
    uint32_t count = 0;
};
/// GAME_CURVE_* (vk_shader.cpp asserts they are game.h's)
enum CurveOp : uint32_t {
    kCurveImm = 1, kCurveAdd, kCurveSub, kCurveMul, kCurveFma, kCurveDiv, kCurveNeg, kCurveAbs, kCurveMin, kCurveMax,
    kCurveSqrt, kCurveLog2, kCurveExp2, kCurveSelect, kCurveGt, kCurveLt, kCurveEq, kCurveAnd
};
constexpr uint32_t kCurveInputs = 5;

namespace curve_detail {

inline bool ImmBits(const IR::Value& v, u32& bits) {
    if (!v.IsImmediate()) return false;
    const IR::Value r{v.Resolve()};
    if (r.Type() == IR::Type::F32) return bits = std::bit_cast<u32>(r.F32()), true;
    if (r.Type() == IR::Type::U32) return bits = r.U32(), true;
    return false;
}
inline bool IsImm(const IR::Value& v, float f) {
    u32 bits;
    return ImmBits(v, bits) && bits == std::bit_cast<u32>(f);
}
/// A constant buffer word read as a float (GetCbufF32, or GetCbufU32 cast): its bank and offset
inline bool Cbuf(const IR::Value& v, u32& bank, u32& offset) {
    if (v.IsImmediate()) return false;
    const IR::Inst* inst{v.InstRecursive()};
    if (inst->GetOpcode() == IR::Opcode::BitCastF32U32) {
        if (inst->Arg(0).IsImmediate()) return false;
        inst = inst->Arg(0).InstRecursive();
        if (inst->GetOpcode() != IR::Opcode::GetCbufU32) return false;
    } else if (inst->GetOpcode() != IR::Opcode::GetCbufF32) {
        return false;
    }
    if (!inst->Arg(0).IsImmediate() || !inst->Arg(1).IsImmediate()) return false;
    bank = inst->Arg(0).U32(), offset = inst->Arg(1).U32();
    return true;
}
/// Whether to is among what value is made of, through no phi (so to's block dominates where value is used)
inline bool MadeOf(const IR::Value& value, const IR::Inst* to) {
    std::vector<const IR::Inst*> stack;
    std::unordered_set<const IR::Inst*> seen;
    if (!value.IsImmediate()) stack.push_back(value.InstRecursive());
    while (!stack.empty() && seen.size() < 4096) {
        const IR::Inst* inst{stack.back()};
        stack.pop_back();
        if (inst == to) return true;
        if (!seen.insert(inst).second || inst->GetOpcode() == IR::Opcode::Phi) continue;
        for (size_t i = 0; i < inst->NumArgs(); i++)
            if (!inst->Arg(i).IsImmediate()) stack.push_back(inst->Arg(i).InstRecursive());
    }
    return false;
}

/// The curve's operations emitted at ir over inputs (the scene's three channels, the exposure, the peak): the colour
inline std::array<IR::F32, 3> EmitCurve(IR::IREmitter& ir, const CurveSpec& c, const std::array<IR::F32, 5>& in) {
    std::vector<IR::Value> v(in.begin(), in.end());
    v.reserve(kCurveInputs + c.count);
    const auto f = [&](uint32_t i) { return IR::F32{v[i]}; };
    const auto b = [&](uint32_t i) { return IR::U1{v[i]}; };
    for (uint32_t i = 0; i < c.count; i++) {
        const uint32_t* o = c.ops + 4 * i;
        IR::Value r;
        switch (o[0]) {
        case kCurveImm: r = ir.Imm32(std::bit_cast<float>(o[1])); break;
        case kCurveAdd: r = ir.FPAdd(f(o[1]), f(o[2])); break;
        case kCurveSub: r = ir.FPAdd(f(o[1]), ir.FPNeg(f(o[2]))); break;
        case kCurveMul: r = ir.FPMul(f(o[1]), f(o[2])); break;
        case kCurveFma: r = ir.FPFma(f(o[1]), f(o[2]), f(o[3])); break;
        case kCurveDiv: r = ir.FPMul(f(o[1]), IR::F32{ir.FPRecip(f(o[2]))}); break;
        case kCurveNeg: r = ir.FPNeg(f(o[1])); break;
        case kCurveAbs: r = ir.FPAbs(f(o[1])); break;
        case kCurveMin: r = ir.FPMin(f(o[1]), f(o[2])); break;
        case kCurveMax: r = ir.FPMax(f(o[1]), f(o[2])); break;
        case kCurveSqrt: r = ir.FPSqrt(f(o[1])); break;
        case kCurveLog2: r = ir.FPLog2(f(o[1])); break;
        case kCurveExp2: r = ir.FPExp2(f(o[1])); break;
        case kCurveSelect: r = ir.Select(b(o[1]), f(o[2]), f(o[3])); break;
        case kCurveGt: r = ir.FPGreaterThan(f(o[1]), f(o[2])); break;
        case kCurveLt: r = ir.FPLessThan(f(o[1]), f(o[2])); break;
        case kCurveEq: r = ir.FPEqual(f(o[1]), f(o[2])); break;
        case kCurveAnd: r = ir.LogicalAnd(b(o[1]), b(o[2])); break;
        default: r = ir.Imm32(0.0f); break;   // (refused before: never)
        }
        v.push_back(r);
    }
    const size_t n = v.size();
    return {f(uint32_t(n - 3)), f(uint32_t(n - 2)), f(uint32_t(n - 1))};
}

} // namespace curve_detail

/// The curve c for target 0's colour of a program of the fit's shape; nullptr when made, else why this program is not one
inline const char* CurvePass(IR::Program& program, const CurveSpec& spec) {
    using namespace curve_detail;
    if (!spec.ops || spec.count < 3) return "no curve";
    if (program.stage != Stage::Fragment) return "not a fragment program";
    std::unordered_map<const IR::Inst*, std::vector<IR::Inst*>> users;
    std::vector<IR::Inst*> fits;
    std::array<IR::Inst*, 3> writes{};
    std::array<IR::Block*, 3> write_blocks{};
    for (IR::Block* block : program.blocks) {
        for (IR::Inst& inst : block->Instructions()) {
            for (size_t i = 0; i < inst.NumArgs(); i++)
                if (!inst.Arg(i).IsImmediate()) users[inst.Arg(i).InstRecursive()].push_back(&inst);
            if (inst.GetOpcode() == IR::Opcode::FPFma32 && IsImm(inst.Arg(1), spec.fit_a) && IsImm(inst.Arg(2), spec.fit_b) &&
                !inst.Arg(0).IsImmediate()) {
                fits.push_back(&inst);
            }
            if (inst.GetOpcode() == IR::Opcode::SetFragColor && inst.Arg(0).IsImmediate() && inst.Arg(0).U32() == 0 &&
                inst.Arg(1).IsImmediate() && inst.Arg(1).U32() < 3) {
                IR::Inst*& w{writes[inst.Arg(1).U32()]};
                if (w) return "target 0 written more than once";
                w = &inst;
                write_blocks[inst.Arg(1).U32()] = block;
            }
        }
    }
    if (fits.size() != 3) return "not three channels of the fit";
    for (IR::Inst* w : writes)
        if (!w || w->Arg(2).IsImmediate()) return "target 0's colour not written";
    IR::Block* const block{write_blocks[0]};
    if (write_blocks[1] != block || write_blocks[2] != block) return "target 0's colour written apart";

    // each fit's channel: the luminance weight it meets first after it
    const float* const kWeights = spec.weights;
    std::array<IR::Inst*, 3> by_channel{};
    for (IR::Inst* fit : fits) {
        int channel = -1;
        std::vector<const IR::Inst*> level{fit};
        std::unordered_set<const IR::Inst*> seen{fit};
        for (int depth = 0; depth < 16 && channel < 0 && !level.empty(); depth++) {
            std::vector<const IR::Inst*> next;
            for (const IR::Inst* inst : level) {
                for (IR::Inst* user : users[inst]) {
                    for (size_t i = 0; i < user->NumArgs() && channel < 0; i++)
                        for (int c = 0; c < 3; c++)
                            if (IsImm(user->Arg(i), kWeights[c])) channel = c;
                    if (channel >= 0) break;
                    if (seen.insert(user).second) next.push_back(user);
                }
                if (channel >= 0) break;
            }
            level.swap(next);
        }
        if (channel < 0) return "a fit's channel not found by the luminance";
        if (by_channel[channel]) return "two fits of one channel";
        by_channel[channel] = fit;
    }

    // the fit's input, the scene times the exposure; the colour under the peak
    std::array<IR::F32, 3> scene;
    IR::F32 gain, peak;
    IR::Value adaptation;
    bool adapted = false;
    u32 bank = ~0u, gain_offset = ~0u;
    for (int c = 0; c < 3; c++) {
        const IR::Value x{by_channel[c]->Arg(0)};
        const IR::Inst* mul{x.InstRecursive()};
        if (mul->GetOpcode() != IR::Opcode::FPMul32) return "the fit's input is not a product";
        u32 b, o;
        int at = Cbuf(mul->Arg(1), b, o) ? 1 : Cbuf(mul->Arg(0), b, o) ? 0 : -1;
        IR::Value scale;
        bool scaled = false;
        if (at < 0) {
            // The adapted scene permutation multiplies (scene * base exposure) by exp2(adjustment).
            // Keep that common multiplier in the exposure, rather than leaving this permutation on Vanilla.
            for (size_t side = 0; side < 2; side++) {
                const IR::Value extra{mul->Arg(1 - side)}, inner{mul->Arg(side)};
                if (extra.IsImmediate() || inner.IsImmediate() ||
                    extra.InstRecursive()->GetOpcode() != IR::Opcode::FPExp2 ||
                    inner.InstRecursive()->GetOpcode() != IR::Opcode::FPMul32)
                    continue;
                const IR::Inst* product{inner.InstRecursive()};
                const int base = Cbuf(product->Arg(1), b, o) ? 1 : Cbuf(product->Arg(0), b, o) ? 0 : -1;
                if (base < 0) continue;
                mul = product;
                at = base;
                scale = extra.Resolve();
                scaled = true;
                break;
            }
        }
        if (at < 0) return "the fit's input is not times a constant";
        if (c > 0 && (b != bank || o != gain_offset || scaled != adapted || (scaled && scale != adaptation)))
            return "the channels' exposures differ";
        if (c == 0) adaptation = scale, adapted = scaled;
        bank = b, gain_offset = o;
        gain = IR::F32{mul->Arg(at)};
        scene[c] = IR::F32{mul->Arg(1 - at)};
        if (!MadeOf(writes[c]->Arg(2), by_channel[c])) return "target 0's colour not made of its channel's fit";
    }
    {
        const IR::Inst* clamp{writes[0]->Arg(2).InstRecursive()};
        u32 b, o;
        if (clamp->GetOpcode() == IR::Opcode::FPMin32 && Cbuf(clamp->Arg(1), b, o) && b == bank)
            peak = IR::F32{clamp->Arg(1)};
        else if (clamp->GetOpcode() == IR::Opcode::FPMin32 && Cbuf(clamp->Arg(0), b, o) && b == bank)
            peak = IR::F32{clamp->Arg(0)};
        else if (clamp->GetOpcode() == IR::Opcode::FPClamp32 && Cbuf(clamp->Arg(2), b, o) && b == bank)
            peak = IR::F32{clamp->Arg(2)};
        else
            return "target 0's colour not under a peak of the exposure's bank";
    }

    // (before the last of the three writes: each channel's fit, the exposure and the peak are made by then, in any order;
    // the other two writes move down to it, after what they now write)
    IR::Inst* last{writes[0]};
    for (IR::Inst& inst : block->Instructions())
        if (&inst == writes[0] || &inst == writes[1] || &inst == writes[2]) last = &inst;
    auto& list{block->Instructions()};
    IR::IREmitter ir{*block, list.iterator_to(*last)};
    if (adapted) gain = ir.FPMul(gain, IR::F32{adaptation});
    // (a peak under the paper white, or none: the SDR range)
    const IR::F32 safe_peak{ir.FPMax(peak, ir.Imm32(1.0f))};
    const auto out = EmitCurve(ir, spec, {scene[0], scene[1], scene[2], gain, safe_peak});
    for (int c = 0; c < 3; c++) {
        if (writes[c] != last) {
            list.erase(list.iterator_to(*writes[c]));
            list.insert(list.iterator_to(*last), *writes[c]);
        }
        writes[c]->SetArg(2, out[c]);
    }
    return nullptr;
}

} // namespace Shader::Optimization
