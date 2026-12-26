// SPDX-License-Identifier: GPL-3.0-or-later
// Included inside sim_turf_detail.

inline bool TurfWord(IR::Value value, u32 offset) {
    value = value.Resolve();
    if (value.IsImmediate()) return false;
    const auto* inst = value.InstRecursive();
    return inst->GetOpcode() == IR::Opcode::GetCbufF32 &&
           inst->Arg(0).IsImmediate() && inst->Arg(0).U32() == 3 &&
           inst->Arg(1).IsImmediate() && inst->Arg(1).U32() == offset;
}

struct TurfRangeTerm {
    IR::Value value;
    u32 axes;
};

inline TurfRangeTerm CopyTurfRangeAtActor(IR::Block& block, IR::Block::iterator at, IR::Value value, u32 blades,
                                         std::vector<std::pair<const IR::Inst*, TurfRangeTerm>>& copies, int depth) {
    value = value.Resolve();
    if (value.IsImmediate() || depth == 0) return {value, 0};
    const auto* inst = value.InstRecursive();
    const auto found = std::find_if(copies.begin(), copies.end(), [inst](const auto& copy) { return copy.first == inst; });
    if (found != copies.end()) return found->second;
    using O = IR::Opcode;
    switch (inst->GetOpcode()) {
    case O::GetCbufF32:
        for (u32 axis = 0; axis < 3; ++axis) {
            if (!TurfWord(value, 64 + 4 * axis)) continue;
            const auto load = block.PrependNewInst(at, O::LoadStorage32, {IR::Value{blades}, IR::Value{4 * axis}});
            const auto actor = block.PrependNewInst(at, O::BitCastF32U32, {IR::Value{&*load}});
            const TurfRangeTerm term{IR::Value{&*actor}, 1u << axis};
            copies.emplace_back(inst, term);
            return term;
        }
        return {value, 0};
    case O::FPAdd32:
    case O::FPMul32:
    case O::FPFma32:
    case O::FPRecip32:
    case O::BitCastF32U32:
    case O::BitCastU32F32:
    case O::BitwiseXor32: break;
    default: return {value, 0};
    }

    IR::Value args[3];
    u32 axes = 0;
    for (size_t i = 0; i < inst->NumArgs(); ++i) {
        const auto arg = CopyTurfRangeAtActor(block, at, inst->Arg(i), blades, copies, depth - 1);
        args[i] = arg.value;
        axes |= arg.axes;
    }
    if (!axes) return {value, 0};
    const auto copy = block.PrependNewInst(at, *inst);
    for (size_t i = 0; i < inst->NumArgs(); ++i) copy->SetArg(i, args[i]);
    const TurfRangeTerm term{IR::Value{&*copy}, axes};
    copies.emplace_back(inst, term);
    return term;
}

// The native pool program normalizes its range term with c3[392] and c3[396].
// Some variants share the coordinate differences with their frustum tests.
// Copy the range expression for Hero. The original tests keep the camera's
// coordinates and the current projection's planes, including its aspect and FOV.
inline void SetTurfRangeOrigin(IR::Program& program, u32 blades) {
    for (IR::Block* block : program.blocks)
        for (IR::Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() != IR::Opcode::FPFma32 || !TurfWord(inst.Arg(1), 392) ||
                !TurfWord(inst.Arg(2), 396)) continue;
            const auto at = block->Instructions().iterator_to(inst);
            std::vector<std::pair<const IR::Inst*, TurfRangeTerm>> copies;
            const auto range = CopyTurfRangeAtActor(*block, at, inst.Arg(0), blades, copies, 16);
            if (range.axes == 0b111) inst.SetArg(0, range.value);
        }
}
