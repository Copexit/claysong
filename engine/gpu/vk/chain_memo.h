#pragma once
// RX_VK_CHAIN_CENSUS / RX_VK_CHAIN_MEMO: a chain dispatch's entry and the exact skip decision (vk_draw.cpp chain_probe),
// kept free of the renderer so tests/chain_memo_test.cpp runs it on the laptop.
//
// A dispatch occurrence (its program, its n-th dispatch of that program in the frame) keeps one entry: its key and the
// generations around its last recorded run. Its key holds every value it reads (program, grid, the constant spans it
// reads with the stream's inline updates, sampled textures' and read storage images' content generations, the views
// and samplers, the storage buffer ranges and output identities); storage buffers it reads are too big to hash, so
// their ranges are checked against the memory generation the key was taken at (any page written since: a miss).
// Its outputs (storage images by the generation of the subresource written, storage buffer ranges by the memory
// generation after the run) must not have been written by anything since that run.
// Then: same inputs (same bytes, same texels), and the outputs still hold, untouched, what the same program wrote from
// those inputs: running it again writes the same values to the same places. A skip leaves memory bit for bit as the run.
// A dispatch reading what it writes (read-modify-write) never hits: its input generation moves with its own write.

#include <cstdint>

namespace mkwvk::chain_memo {

constexpr int kMaxRanges = 16, kMaxOutTex = 8;

struct Range {
    uint64_t lo = 0, hi = 0;   // ([lo, hi) in guest memory)
    bool operator==(const Range&) const = default;
};

/// What a probe found now (the inputs' generations are in the key; the outputs' current generations beside it)
struct Probe {
    uint64_t h0 = 0, h1 = 0;
    uint64_t gen = 0;   // (the memory generation when the key was taken)
    uint8_t n_in = 0, n_ob = 0, n_ot = 0;
    Range in[kMaxRanges], ob[kMaxRanges];
    uint64_t ot_sig[kMaxOutTex]{};   // (each output subresource's generation signature now)
};

struct Entry {
    bool valid = false;   // (only once a run was recorded whole: stamp_after)
    uint64_t h0 = 0, h1 = 0;
    uint64_t in_gen = 0, out_gen = 0;
    uint8_t n_in = 0, n_ob = 0, n_ot = 0;
    Range in[kMaxRanges], ob[kMaxRanges];
    uint64_t ot_sig[kMaxOutTex]{};
};

enum class Look { Hit, New, Key, InWritten, OutWritten };

/// The decision. written_since(lo, hi, gen): any page of [lo, hi) written after memory generation gen
template <class WrittenSince>
inline Look look(const Entry& e, const Probe& p, WrittenSince written_since) {
    if (!e.valid) return Look::New;
    if (e.h0 != p.h0 || e.h1 != p.h1 || e.n_in != p.n_in || e.n_ob != p.n_ob || e.n_ot != p.n_ot) return Look::Key;
    for (int i = 0; i < p.n_in; i++)
        if (!(e.in[i] == p.in[i])) return Look::Key;
    for (int i = 0; i < p.n_ob; i++)
        if (!(e.ob[i] == p.ob[i])) return Look::Key;
    for (int i = 0; i < p.n_in; i++)
        if (written_since(p.in[i].lo, p.in[i].hi, e.in_gen)) return Look::InWritten;
    for (int i = 0; i < p.n_ot; i++)
        if (p.ot_sig[i] != e.ot_sig[i]) return Look::OutWritten;
    for (int i = 0; i < p.n_ob; i++)
        if (written_since(p.ob[i].lo, p.ob[i].hi, e.out_gen)) return Look::OutWritten;
    return Look::Hit;
}

/// A run is being recorded: its key and inputs; not valid until stamp_after
inline void stamp_before(Entry& e, const Probe& p) {
    e.valid = false;
    e.h0 = p.h0, e.h1 = p.h1, e.in_gen = p.gen;
    e.n_in = p.n_in, e.n_ob = p.n_ob, e.n_ot = 0;
    for (int i = 0; i < p.n_in; i++) e.in[i] = p.in[i];
    for (int i = 0; i < p.n_ob; i++) e.ob[i] = p.ob[i];
}
/// ... and recorded: the outputs' generations after its own writes
inline void stamp_after(Entry& e, uint64_t out_gen, const uint64_t* ot_sig, int n_ot) {
    e.out_gen = out_gen;
    e.n_ot = (uint8_t)n_ot;
    for (int i = 0; i < n_ot; i++) e.ot_sig[i] = ot_sig[i];
    e.valid = true;
}

inline uint64_t mix(uint64_t h, uint64_t v) {
    uint64_t x = h ^ (v + 0x9E3779B97F4A7C15ull + (h << 6) + (h >> 2));
    x = (x ^ (x >> 30)) * 0xBF58476D1CE4E5B9ull;
    x = (x ^ (x >> 27)) * 0x94D049BB133111EBull;
    return x ^ (x >> 31);
}
/// The generation signature of the subresource a write went to, from the texture's generations (vk_texture.cpp
/// texture_bump_slice / texture_bump_whole): level 0 one layer < n_slices moves only with whole_gen and its slice_gen;
/// a level >= 1 with whole_gen and mip_gen (every write to any level >= 1 bumps it); anything else with all of them
inline uint64_t tex_sig(uint32_t id, uint64_t whole_gen, uint64_t mip_gen, const uint64_t* slice_gen, uint32_t n_slices,
                        uint32_t level, uint32_t layer, uint32_t layers) {
    uint64_t h = mix(mix(0x5167, id), whole_gen);
    if (level == 0 && layers == 1 && layer < n_slices) return mix(h, slice_gen[layer]);
    h = mix(h, mip_gen);
    if (level >= 1) return h;
    for (uint32_t i = 0; i < n_slices; i++) h = mix(h, slice_gen[i]);
    return h;
}

}  // namespace mkwvk::chain_memo
