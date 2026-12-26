#pragma once
// RX_VK_CM_MEMO2: the exact memo's per-face entry and its decision (vk_replay.cpp cm2_try), kept free of the renderer so
// tests/test_cm2_memo.cpp can run it on the laptop.
//
// An entry is written only after a run that was recorded whole (cm2_track): its key and the face's content generations
// right after it, once its pass ended with no other draw on the face. A later run of the same face hits only when its key
// is the same AND the face's generations are still those: nothing (another run on the face, a copy, an upload, a
// re-creation) wrote the face since. The face then holds, bit for bit, what the run would draw again (the run starts
// from a full clear, so the earlier texels are no input).

#include <cstdint>

namespace mkwvk {

struct Cm2Entry {
    uint32_t tex_id = 0, layer = 0;
    uint64_t h0 = 0, h1 = 0;   // (the run's key)
    uint64_t whole_gen = 0, slice_gen = 0;   // (the face's generations right after the run was recorded)
    bool valid = false;
};

enum class Cm2Look { Hit, New, Key, Written };

inline Cm2Look cm2_look(const Cm2Entry& e, uint32_t tex_id, uint32_t layer, uint64_t h0, uint64_t h1, uint64_t whole_gen,
                        uint64_t slice_gen) {
    if (!e.valid || e.tex_id != tex_id || e.layer != layer) return Cm2Look::New;
    if (e.h0 != h0 || e.h1 != h1) return Cm2Look::Key;
    if (e.whole_gen != whole_gen || e.slice_gen != slice_gen) return Cm2Look::Written;
    return Cm2Look::Hit;
}

inline uint32_t cm2_slot_index(uint32_t tex_id, uint32_t layer) {
    return ((tex_id * 2654435761u) ^ (layer * 40503u)) & 63u;
}

}  // namespace mkwvk
