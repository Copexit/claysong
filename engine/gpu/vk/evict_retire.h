// A texture the GPU drew, evicted with a write-back: what each later pass does with it while its copies are on the GPU
// (vk_texture.cpp's retiring list). tests/test_evict_retire.py
//
// The write-back before an eviction submitted its copies and waited for them in the present job: the queue drained
// behind it, and an RX 580's frame took 320 ms (tex_frame_ms 318.7, main_blocked_ms 317.8) for one texture. Now its copies
// go into the present's uploads, as the small drawn textures' do (drawn_writeback.h), and the texture stays in the cache,
// retiring, until a later pass finds the GPU past them: then its texels go into its memory and it goes.
#pragma once
#include <cstdint>

namespace evict_retire {

enum class Step {
    Wait,     // the GPU is not past the copies yet
    Gone,     // destroyed another way meanwhile: only the staging buffer to free
    Remapped, // its guest pages unmapped or remapped since (vmap_changing): live again, its copy dropped (its texels would land
              // in the new mapping); texture_flush_to_guest wrote it into the old one
    Cancel,   // used, drawn into or finalized since it was chosen: live again, not written back (its image still has the texels)
    Stale,    // another image drawn into its storage since (evict_reason.h's write_back_stale): it goes, not written back
    Write,    // its texels into its memory, then it goes
};

struct Then { uint64_t last_frame, last_written; bool released; };   // (the texture as it was when chosen)

// (remapped: vmap_changing touched its storage since it was chosen; alive: still in the cache under the id it had;
// other_written: drawn_others's newest drawing over its storage, 0 for none)
inline Step step(uint64_t value, uint64_t completed, bool remapped, bool alive, const Then& then, uint64_t last_frame,
                 uint64_t last_written, bool released, uint64_t other_written) {
    if (value > completed) return Step::Wait;   // (its staging buffer too: the copies still write it)
    if (remapped) return Step::Remapped;
    if (!alive) return Step::Gone;
    if (last_frame != then.last_frame || last_written != then.last_written || released != then.released) return Step::Cancel;
    if (other_written > last_written) return Step::Stale;
    return Step::Write;
}

// The bytes the budget counts as going already: a retiring texture's are still in total_bytes until it goes, and a pass that
// did not count them chose more textures again for the same excess (on an 8 GB card at its limit, a second batch of copies)
inline uint64_t pending(uint64_t retiring_bytes, uint64_t total_bytes) { return retiring_bytes < total_bytes ? retiring_bytes : total_bytes; }

} // namespace evict_retire
