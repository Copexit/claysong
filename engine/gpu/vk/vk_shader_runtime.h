// (claysong) What vk_shader.cpp shares with vk_shader_runtime.cpp. The translator's stamp (CLAYSONG_SHADER_STAMP: builder
// shader_stamp.rs FILES, the Android build's SHADER_STAMP) hashes vk_shader.cpp whole, and a stamp that moves drops every
// translated program on every player (40-80 min of preparing again on a phone). What changes no translated program, no SPIR-V
// and no program cache record lives in vk_shader_runtime.cpp, outside the stamp: the seed file's reading, the variant matching
// in play (still_valid, RX_VK_VARIANT_SUBSET), and diagnostics (miss_note, RX_VK_MISS_ANSWERS, RX_VK_IR, RX_VK_DUMP_SPV_*).
// Whatever decides a translation or a record stays in vk_shader.cpp, and is only declared here.
#pragma once

#include <cstdint>
#include <unordered_map>
#include <vector>
#ifndef _WIN32
#include <sys/mman.h>   // (claysong: the seed mapped, seed_map)
#endif

#include "shader_recompiler/program_header.h"
#include "vk_shader.h"

namespace Shader::IR {
struct Program;
}

namespace mkwvk {

// ---- vk_shader.cpp (stamped): what the translation and the records are made of ----
extern const uint32_t kControlSize;   // (an NVN2 control section's bytes)
bool control_end(const uint8_t* ctl, uint32_t* end_out);
uint64_t code_key(const uint8_t* ctl, const uint8_t* area, uint32_t end);
uint32_t answer_handle(const NvnState& s, const Program& p, const Program::Answer& a);
uint8_t answer_of(const Program& p, const Program::Answer& a, uint32_t handle);
uint8_t canonical_answer(const Program& p, const Program::Answer& a, uint8_t type);
bool is_depth_table_single_mip_cand(const Stage& st, size_t i);
bool handle_table_is_single_mip_exact(const NvnState& s, const Stage& st, const Shader::TextureDescriptor& d, uint64_t prog_key,
                                      bool* any_nonzero = nullptr);

// ---- vk_shader_runtime.cpp (not stamped) ----
struct SeedStage {
    uint64_t key = 0;
    uint32_t stage = 0, end = 0;
    size_t control = 0, code = 0;
    uint8_t sph[sizeof(Shader::ProgramHeader)]{};
};
/// (claysong) The seed's bytes: the file mapped read-only where it can be (Linux, Android), else read into the heap (Windows, or a
/// mapping refused). Read whole into one vector it was 514-539 MB of anonymous memory in one block, held through the state list;
/// mapped, its pages are the file's, which the kernel can drop and read again, and nothing is copied
struct SeedBlob {
    std::vector<uint8_t> heap;
    const uint8_t* mapped = nullptr;
    size_t mapped_size = 0;
    SeedBlob() = default;
    SeedBlob(const SeedBlob&) = delete;
    SeedBlob& operator=(SeedBlob&& o) noexcept {
        clear();
        heap = std::move(o.heap);
        std::swap(mapped, o.mapped), std::swap(mapped_size, o.mapped_size);
        return *this;
    }
    ~SeedBlob() { clear(); }
    const uint8_t* data() const { return mapped ? mapped : heap.data(); }
    size_t size() const { return mapped ? mapped_size : heap.size(); }
    bool empty() const { return !size(); }
    void clear() {
#ifndef _WIN32
        if (mapped) munmap(const_cast<uint8_t*>(mapped), mapped_size);
#endif
        mapped = nullptr, mapped_size = 0;
        heap = {};
    }
};
struct Seed {
    SeedBlob blob;
    std::vector<SeedStage> stages;
    std::vector<std::vector<uint32_t>> programs;
    std::unordered_map<uint64_t, uint32_t> index;   // (a stage by its code key: the pipeline state list's programs)
};
extern Seed seed;   // (seed_open fills it, seed_close empties it)

bool variant_subset_on();
bool still_valid(const NvnState& s, const Program& p, bool subset = false);
void miss_note(uint64_t key, const char* what, uint64_t a, uint64_t b, const NvnState& s, const uint8_t color_types[8], size_t others);
namespace miss_diag {
void miss(const NvnState& s, uint64_t key, const uint64_t codes[2], Program* made, const std::vector<std::unique_ptr<Program>>& variants);
void made(const Program& p);
}  // namespace miss_diag
void dump_ir(const Program& p, const char* stage, const Shader::IR::Program& prog, uint64_t code_key = 0);

}  // namespace mkwvk
