// NVN2 programs to SPIR-V with Eden's shader recompiler (gpu/vk/eden). A stage's package is its control section
// (guest memory, 0xd8 bytes: magic 0x98761234, code length +0x38, c1 constants +0x40..+0x44, stage +0x56, workgroup
// size +0x58) and its code area (GPU memory: a graphics stage's 128-byte header, then the Ampere instructions, then
// the c1 constants). The instructions are lowered to Maxwell (frontend/ampere) and translated like any Maxwell
// program, its questions answered from the NVN state: c0 / c2 from the driver banks, c1 from the code area, user
// uniform buffers (c3-c18: slots 0-15) from guest memory, texture types from the registered textures. As the WebGPU
// renderer's gpu/render/rx_shader.cpp does for suyu's recompiler, whose comments say more.
//
// A program's stages are emitted with one Backend::Bindings, so their descriptors share one set in Eden's order
// (per stage: uniform buffers, storage buffers, texture buffers, image buffers, textures, images), which
// vk_pipeline.cpp lays out from the stages' Info the same way.
#ifndef _WIN32
#include <fcntl.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>
#else
#include <direct.h>
#endif
#include <io.h>
#include <algorithm>
#include <array>
#include <bit>
#include <cctype>
#include <chrono>
#include <stdexcept>
#include <cstdio>
#include <functional>
#include <cstring>
#include <map>
#include <memory>
#include <mutex>
#include <numeric>
#include <string>
#include <thread>
#include <unordered_set>
#include <unordered_map>
#include <vector>
#include <sirit/sirit.h>

#include "vk_new.h"   // (NewNothrow)
#include "menu/sim_turf.h"
#include "shader_recompiler/backend/spirv/mma_layout.h"
#include "shader_recompiler/ir_opt/passes.h"
#include "shader_recompiler/ir_opt/fragment_output_guard.h"
#include "shader_recompiler/ir_opt/sim_turf_pool_pass.h"
#include "shader_recompiler/ir_opt/curve_pass.h"
#include "shader_recompiler/ir_opt/lens_eye_pass.h"
#include "vk_program_hooks.h"   // (claysong: the mods' CURVE hooks, program_hooks_now)
#include "shader_recompiler/backend/bindings.h"
#include "shader_recompiler/backend/spirv/emit_spirv.h"
#include "shader_recompiler/backend/spirv/mesh_isbe_line.h"
#include "shader_recompiler/environment.h"
#include "shader_recompiler/exception.h"
#include "shader_recompiler/frontend/ampere/lower_to_maxwell.h"
#include "shader_recompiler/frontend/ampere/program_address_map.h"
#include "shader_recompiler/frontend/ampere/program_capture.h"
#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/frontend/maxwell/control_flow.h"
#include "shader_recompiler/frontend/maxwell/translate_program.h"
#include "shader_recompiler/host_translate_info.h"
#include "shader_recompiler/object_pool.h"
#include "shader_recompiler/profile.h"
#include "shader_recompiler/program_header.h"
#include "shader_recompiler/runtime_info.h"

#include "vk_paths.h"
#include "vk_internal.h"
#include "flat_map.h"
#include "vk_jobs.h"
#include "vk_draw.h"
#include "vk_progcache.h"
#include "vk_menu.h"
#include "switches.h"   // (find_gone: a removed switch is none of the stamp's)
#include "cache_key_canon.h"   // (E2: canonical sorted resolved switch hash)

// (EvilOOT, RX_VK_PTR_DIAG) the pointer pass's counts for this thread's translations
// (global_memory_to_storage_buffer_pass.cpp, declared by hand so no Eden header changes)
namespace Shader::Optimization {
struct PointerDiag {
    uint32_t tracked, fallback, fallback_table, mixed, split, fallback_split;
};
extern thread_local PointerDiag g_pointer_diag;
// (collect_shader_info_pass.cpp: NVN2 compute's storage buffer table for the program translated on this thread, and
// where its c0 layout ends: a pointer table at 0x880 when it ends before)
extern thread_local uint32_t g_nvn2_compute_ssbo_base;
extern thread_local uint32_t g_nvn2_compute_ssbo_count;
extern thread_local uint32_t g_nvn2_compute_layout_end;
extern thread_local bool g_nvn2_miss_log_this;
extern thread_local bool g_all_global_this;
extern thread_local bool g_gm_port_this;
}
namespace mkwvk {
struct NvnState;
uint32_t compute_ssbo_table(const NvnState& s, uint32_t* count, uint32_t* layout_end);   // (vk_bank.cpp)
bool seed_cs_buffer_word(uint32_t offset);   // (vk_bank.cpp)
bool key_listed(const char* hex, const char* var);   // (below)
// (claysong) Why a movie upscaler's network is not translated on a card that cannot run it as the console does: a trace line, not a failure
constexpr char network_left_out[] = "a network left out on this card";

// (claysong) A network program that this card leaves out is remembered by key in the game's
// cache: the first run pays its translation once, later runs do not translate it to throw it
// away again. The preparation can fill this too. No key is hardcoded; any program that fails
// with network_left_out is recorded.
static std::mutex left_out_mu;
static std::unordered_set<uint64_t> left_out_keys;
static bool left_out_loaded = false;
static std::string left_out_path();
static FILE* left_out_open(const std::string& path, bool append) {
#ifdef _WIN32
    const int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path.c_str(), -1, nullptr, 0);
    if (!n) return nullptr;
    std::wstring wide(n, L'\0');
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path.c_str(), -1, wide.data(), n)) return nullptr;
    return _wfopen(wide.c_str(), append ? L"ab" : L"rb");
#else
    return fopen(path.c_str(), append ? "ab" : "rb");
#endif
}
static void left_out_load() {
    if (left_out_loaded) return;
    left_out_loaded = true;
    if (FILE* f = left_out_open(left_out_path(), false)) {
        uint64_t k = 0;
        while (fread(&k, sizeof k, 1, f) == 1) left_out_keys.insert(k);
        fclose(f);
    }
}
static bool left_out_known(uint64_t key) {
    std::lock_guard<std::mutex> lk(left_out_mu);
    left_out_load();
    return left_out_keys.count(key) != 0;
}
static void left_out_remember(uint64_t key) {
    std::lock_guard<std::mutex> lk(left_out_mu);
    left_out_load();
    if (!left_out_keys.insert(key).second) return;
    if (FILE* f = left_out_open(left_out_path(), true)) {
        fwrite(&key, sizeof key, 1, f);
        fclose(f);
    }
}
}
namespace {
bool ptr_diag_on() {
    static const bool on = getenv("RX_VK_PTR_DIAG") && atoi(getenv("RX_VK_PTR_DIAG")) != 0;
    return on;
}
void ptr_diag_reset() { Shader::Optimization::g_pointer_diag = {}; }
/// One line a program whose global memory accesses are not all plain constant buffer pointers
void ptr_diag_log(uint64_t key, const char* kind) {
    if (!ptr_diag_on()) return;
    const auto& d = Shader::Optimization::g_pointer_diag;
    if (!d.fallback && !d.mixed && !d.split) return;
    mkwvk::logf("vk: pointers %s %016llx: %u bound (%u with memory in the address, %u SPLIT), %u run-time search (%u through a table, "
         "%u split)",
         kind, (unsigned long long)key, d.tracked, d.mixed, d.split, d.fallback, d.fallback_table, d.fallback_split);
}
} // namespace
#include "vk_shader.h"
#include "vk_shader_runtime.h"   // (what this file shares with vk_shader_runtime.cpp, outside the translator stamp)
#include "mesh_mode.h"
#ifndef CLAYSONG_ENV_H   // (env_on: the switches' one rule)
#include "claysong_env.h"
#endif

namespace mkwvk {
extern constexpr uint32_t kControlSize = 0xd8;   // (vk_shader_runtime.h: the seed's reader checks control sections by it)
namespace {

constexpr uint32_t kControlMagic = 0x98761234;
constexpr uint32_t kAmpereHeader = 128;

uint64_t hash_bytes(const void* p, size_t n, uint64_t h = 0xcbf29ce484222325ull) {
    const uint8_t* b = (const uint8_t*)p;
    for (size_t i = 0; i < n; i++) h = (h ^ b[i]) * 0x100000001b3ull;
    return h;
}

/// A stage's package, read from guest memory and lowered to Maxwell
struct Code {
    int stage = -1;   // NVN stage: 0 vertex, 1 fragment, 5 compute
    uint64_t key = 0;
    std::vector<uint64_t> code;   // header (0x50 bytes, zeros for compute), Maxwell instructions, native address map
    std::vector<uint8_t> c1;
    uint32_t local[3]{};
    uint32_t shared_memory = 0;   // compute: bytes from the NVN2 control section (+0x64; klimovich008's PR 91)
    // (claysong) compute: local memory, bytes a thread, from the control section (+0x68; +0x50 is the same times 32, a warp's).
    // It was never read: a compute program that spills (LDL/STL) had no local array, and the SPIR-V back end aborted the game
    // at its first local access. The game's two largest compute programs have 0xd80
    uint32_t local_memory = 0;
    uint32_t texture_bound = ~0u;   // the bank native TEX instructions name (~0: none; TEXS take the stage's own)
    bool isbe = false;              // an NVN2 task (stage 6) or mesh (stage 7) program: it writes the internal stage buffer
    // (task / mesh: control section +0x58 threads 15:0, payload bytes 31:16; +0x60 max primitives 15:0, max vertices
    // 31:16; +0x5f the output topology, 1 points, 3 triangles)
    uint32_t mesh_threads = 0, payload_bytes = 0, max_vertices = 0, max_primitives = 0, topology = 0;
    bool header_only = false;       // a graphics header and no code (NVN2's per-primitive output map of a mesh program)
    // (claysong) a fragment stage: the words its code holds, for the mods' CURVE hooks' constants (curve_for)
    bool has_words = false;
    program_hooks::Words words;
    // (claysong) fragment: the program asks to run after its depth and stencil tests (GLSL's layout(early_fragment_tests)):
    // control section +0x5b. Set only in programs that write no depth (+0x58, +0x59 and +0x5f are set in those that do)
    bool early_fragment_tests = false;
    uint8_t sph[sizeof(Shader::ProgramHeader)]{};
    bool ok = false;
    bool code_trimmed = false;
    nvn_stage_data source_sd{};
    std::string why;   // (claysong) not ok: why, for the log ("1 failed" alone said nothing of which program, or why)
};

} // namespace
/// Whether this is a control section, and how much code it says there is
bool control_end(const uint8_t* ctl, uint32_t* end_out) {
    uint32_t magic, len, c1o, end;
    uint16_t st;
    std::memcpy(&magic, ctl, 4);
    std::memcpy(&len, ctl + 0x38, 4);
    std::memcpy(&c1o, ctl + 0x40, 4);
    std::memcpy(&end, ctl + 0x44, 4);
    std::memcpy(&st, ctl + 0x56, 2);
    if (magic != kControlMagic || !len || end > (16u << 20) || c1o > end || len > end || st > 7) return false;
    return *end_out = end, true;
}
uint64_t code_key(const uint8_t* ctl, const uint8_t* area, uint32_t end) {
    return hash_bytes(area, end, hash_bytes(ctl, kControlSize));
}
namespace {
Code parse_code(const uint8_t* ctl, const std::vector<uint8_t>& area, uint64_t key);

struct StageBytes {
    std::array<uint8_t, kControlSize> control;
    std::vector<uint8_t> area;
    uint64_t key = 0;
};

bool read_stage_bytes(const nvn_stage_data& sd, StageBytes& bytes) {
    uint32_t end = 0;
    if (!sd.control || !sd.data || !host->gpu_read(sd.control, bytes.control.data(), kControlSize) ||
        !control_end(bytes.control.data(), &end)) return false;
    bytes.area.resize(end);
    if (!host->gpu_read(sd.data, bytes.area.data(), end)) return false;
    bytes.key = code_key(bytes.control.data(), bytes.area.data(), end);
    if (const char* dir = getenv("RX_VK_DUMP_STAGES")) {
        char path[512];
        snprintf(path, sizeof path, "%s/%016llx.bin", dir, (unsigned long long)bytes.key);
        if (FILE* f = fopen(path, "wb")) {
            fwrite(bytes.control.data(), 1, kControlSize, f);
            fwrite(bytes.area.data(), 1, end, f);
            fclose(f);
        }
    }
    return true;
}

Code read_code(const nvn_stage_data& sd) {
    StageBytes bytes;
    if (!read_stage_bytes(sd, bytes)) return {};
    return parse_code(bytes.control.data(), bytes.area, bytes.key);
}

using SharedCode = std::shared_ptr<const Code>;

// The serial owns its lowered stages. This lookup keeps up to 2 MiB of code bytes to
// recognize recent duplicates, and a weak reference so it cannot retain the lowered code.
SharedCode read_live_code(const nvn_stage_data& sd) {
    StageBytes bytes;
    if (!read_stage_bytes(sd, bytes)) return {};
    struct Slot {
        StageBytes bytes;
        bool native_mma = false;
        std::weak_ptr<const Code> lowered;
    };
    static std::array<Slot, 32> recent;
    auto& slot = recent[bytes.key % recent.size()];
    static const bool dump_native = getenv("RX_VK_DUMP_NATIVE") != nullptr;
    const bool reuse = !dump_native && bytes.area.size() <= (64u << 10);
    if (reuse && slot.bytes.key == bytes.key && slot.native_mma == dev.native_mma) {
        if (auto lowered = slot.lowered.lock(); lowered && slot.bytes.control == bytes.control && slot.bytes.area == bytes.area)
            return lowered;
    }
    Code code = parse_code(bytes.control.data(), bytes.area, bytes.key);
    if (!code.ok) return {};
    code.source_sd = sd;
    auto lowered = std::make_shared<const Code>(std::move(code));
    if (reuse) slot = {std::move(bytes), dev.native_mma, lowered};
    return lowered;
}

/// A control section and its code, from the game's memory or the archives (the seed)
Code parse_code(const uint8_t* ctl, const std::vector<uint8_t>& area, uint64_t key) {
    Code c;
    uint32_t len, c1o;
    uint16_t st;
    std::memcpy(&len, ctl + 0x38, 4);
    std::memcpy(&c1o, ctl + 0x40, 4);
    std::memcpy(&st, ctl + 0x56, 2);
    c.key = key;
    c.stage = st;
    if (st == 1) c.words = program_hooks::Words::of(area.data(), area.size()), c.has_words = true;
    c.early_fragment_tests = st == 1 && ctl[0x5b] != 0;
    if (st == 6 || st == 7) {
        uint32_t w58, w60;
        std::memcpy(&w58, ctl + 0x58, 4), std::memcpy(&w60, ctl + 0x60, 4);
        c.isbe = true;
        c.mesh_threads = w58 & 0xFFFF, c.payload_bytes = w58 >> 16;
        c.max_primitives = w60 & 0xFFFF, c.max_vertices = w60 >> 16;
        c.topology = ctl[0x5f];
    }
    const bool graphics = st != 5;
    const uint32_t hdr = graphics ? kAmpereHeader : 0;
    if (graphics) std::memcpy(c.sph, area.data(), std::min<size_t>(sizeof c.sph, area.size()));
    if (graphics && len <= hdr + 16) {   // (a header alone)
        c.header_only = true;
        c.ok = true;
        return c;
    }
    using Shader::Ampere::Instruction;
    std::vector<Instruction> native;
    Shader::Ampere::ProgramCaptureState capture;
    // (claysong) A word the capture reads as a branch that would leave every program (to before its start, between two
    // instructions, or past the largest program, 16 MiB: program_address_map.h) is no instruction of this one. The
    // capture's end rules are narrower than the lowering's (a loop left only by predicated EXITs, a library function that
    // ends the shader), so it can read on past the program's end into what follows it there. The program ends before
    // that word: the lowering, which takes a program only to its own end with every branch inside it (an indirect one's
    // targets when it translates), says whether it does, and only if it does not is the program refused, naming the word
    // as before.
    uint32_t outside = ~0u;   // (that word's instruction number)
    for (uint32_t i = 0; hdr + (i + 1) * sizeof(Instruction) <= len; i++) {
        Instruction& insn = native.emplace_back();
        std::memcpy(&insn, area.data() + hdr + i * sizeof(Instruction), sizeof insn);
        const auto r = capture.Observe(insn, i);
        if (r == Shader::Ampere::ProgramCaptureState::Result::InvalidTarget) {
            native.pop_back();
            outside = i;
            break;
        }
        if (r == Shader::Ampere::ProgramCaptureState::Result::Complete) break;
    }
    {   // (claysong, for bisecting a bad translation) RX_VK_REJECT_STAGES=<n,...> (NVN stages) and RX_VK_REJECT_KEYS=
        // <hex prefix,...>: those programs are taken as untranslatable, as a lowering failure leaves them
        static const std::string stages = getenv("RX_VK_REJECT_STAGES") ? getenv("RX_VK_REJECT_STAGES") : "";
        // (none by default: the game's mesh program 32423793502c71e7 stayed out while it lost the device; it no longer does)
        static const std::string keys = getenv("RX_VK_REJECT_KEYS") && strcmp(getenv("RX_VK_REJECT_KEYS"), "-") ? getenv("RX_VK_REJECT_KEYS") : "";
        bool reject = false;
        for (size_t at = 0; !reject && at < stages.size();) {
            const size_t e = stages.find(',', at);
            const std::string t = stages.substr(at, e == std::string::npos ? std::string::npos : e - at);
            reject = !t.empty() && (unsigned)atoi(t.c_str()) == st;
            at = e == std::string::npos ? stages.size() : e + 1;
        }
        char hex[24];
        snprintf(hex, sizeof hex, "%016llx", (unsigned long long)c.key);
        for (size_t at = 0; !reject && at < keys.size();) {
            const size_t e = keys.find(',', at);
            const std::string t = keys.substr(at, e == std::string::npos ? std::string::npos : e - at);
            reject = !t.empty() && !strncmp(hex, t.c_str(), t.size());
            at = e == std::string::npos ? keys.size() : e + 1;
        }
        if (reject) return c.why = "left out by RX_VK_REJECT_STAGES or RX_VK_REJECT_KEYS", c;
    }
    // (compute only: the host's cooperative matrices are, vk_coopmat.cpp)
    // (claysong) and for every compute program: one left without them is expanded only with EDEN_NX2_TENSOR set, and is
    // otherwise not lowered at all (a list of programs by key dropped the game's other gameplay networks, e409733c and others)
    Shader::Ampere::native_matrix_multiply = dev.native_mma && !graphics;
    {   // (super build) RX_VK_LOWER_SKIP=<key prefix,...>: those programs left unlowered, as if they did not lower (a bisection)
        static const std::string skip = getenv("RX_VK_LOWER_SKIP") ? getenv("RX_VK_LOWER_SKIP") : "";
        if (!skip.empty()) {
            char hex[24];
            snprintf(hex, sizeof hex, "%016llx", (unsigned long long)c.key);
            for (size_t at = 0; at < skip.size();) {
                const size_t e = skip.find(',', at);
                const std::string t = skip.substr(at, e == std::string::npos ? std::string::npos : e - at);
                if (!t.empty() && !strncmp(hex, t.c_str(), t.size())) return c;
                at = e == std::string::npos ? skip.size() : e + 1;
            }
        }
    }
    const auto lowered = Shader::Ampere::LowerToMaxwell(native);
    if (lowered && lowered.register_map_words) {   // (claysong) which programs run with extended registers
        static std::atomic<int> logged{0};
        if (logged++ < 64)
            logf("vk: NVN2 program %016llx (stage %u) lowered with extended registers (%u REGMAP words)",
                 (unsigned long long)c.key, st, lowered.register_map_words);
    }
    if (const char* want = getenv("RX_VK_DUMP_NATIVE")) {   // (claysong) <key prefix,...>: native code of those programs
        char hex[24];
        snprintf(hex, sizeof hex, "%016llx", (unsigned long long)c.key);
        for (const char* q = want; *q;) {
            const char* e = q;
            while (*e && *e != ',') e++;
            if (e > q && !strncmp(hex, q, (size_t)(e - q))) {
                char path[64];
                snprintf(path, sizeof path, "native_%u_%s.bin", st, hex);
                if (FILE* f = fopen(path, "wb")) {
                    fwrite(native.data(), sizeof(Instruction), native.size(), f);
                    fclose(f);
                }
            }
            q = *e ? e + 1 : e;
        }
    }
    if (!lowered) {   // (claysong: each program once, up to 400, with the native opcode it stopped at)
        static std::mutex mu;
        static std::unordered_set<uint64_t> seen;
        std::lock_guard lk(mu);
        if (seen.size() < 400 && seen.insert(c.key).second) {
            const uint32_t at = lowered.error_offset / (uint32_t)sizeof(Instruction);
            const uint32_t op = at < native.size() ? (uint32_t)native[at].Bits(0, 12) : 0xFFFFFFFFu;
            logf("vk: NVN2 program %016llx (stage %u) does not lower at +%#x: %s (native op %#x, %08x %08x %08x %08x)", (unsigned long long)c.key,
                 st, lowered.error_offset, std::string(lowered.error).c_str(), op, at < native.size() ? native[at].words[0] : 0,
                 at < native.size() ? native[at].words[1] : 0, at < native.size() ? native[at].words[2] : 0, at < native.size() ? native[at].words[3] : 0);
            // (RX_VK_DUMP_FAILED=<folder>: the native code, for scripts/lower_test.py: <stage>_<key>.bin, 16-byte words)
            if (const char* dir = getenv("RX_VK_DUMP_FAILED")) {
                char path[512];
                snprintf(path, sizeof path, "%s/%u_%016llx.bin", dir, st, (unsigned long long)c.key);
                if (FILE* f = fopen(path, "wb")) {
                    fwrite(native.data(), sizeof(Instruction), native.size(), f);
                    fclose(f);
                }
            }
        }
        char why[256];
        if (outside != ~0u)   // (the code before the word the capture stopped at does not lower: refused for that word, as before)
            snprintf(why, sizeof why, "the branch at instruction %u (+%#x) goes outside the program (%#x code bytes), and the "
                     "code before it does not lower at +%#x: %s", outside, (unsigned)(outside * sizeof(Instruction)),
                     len - hdr, lowered.error_offset, std::string(lowered.error).c_str());
        else
            snprintf(why, sizeof why, "does not lower at +%#x: %s", lowered.error_offset, std::string(lowered.error).c_str());
        c.why = why;
        return c;
    }
    if (outside != ~0u) {   // (claysong: each program once, up to 64: it ended before the word the capture stopped at)
        static std::mutex mu;
        static std::unordered_set<uint64_t> seen;
        std::lock_guard lk(mu);
        if (seen.size() < 64 && seen.insert(c.key).second)
            logf("vk: NVN2 program %016llx (stage %u) ends at +%#x, before the word at +%#x that would branch outside it "
                 "(%#x code bytes)", (unsigned long long)c.key, st, lowered.source_size,
                 (unsigned)(outside * sizeof(Instruction)), len - hdr);
    }
    c.texture_bound = lowered.required_texture_buffer;
    c.code.assign(sizeof(Shader::ProgramHeader) / 8, 0);
    if (graphics) std::memcpy(c.code.data(), area.data(), sizeof(Shader::ProgramHeader));
    for (const uint64_t instruction : lowered.instructions) {
        if (c.code.size() * 8 % 32 == 0) c.code.push_back(0);   // (the Maxwell scheduling word)
        c.code.push_back(instruction);
    }
    c.code.push_back(0);
    Shader::Ampere::AppendNativeAddressMap(c.code, lowered.source_instruction_offsets);
    c.c1.assign(area.begin() + c1o, area.end());
    if (!graphics) {
        std::memcpy(c.local, ctl + 0x58, 12);
        std::memcpy(&c.shared_memory, ctl + 0x64, 4);
        std::memcpy(&c.local_memory, ctl + 0x68, 4);
        uint32_t warp_local = 0;   // (+0x50: the same times 32, a warp's; a size that does not match it is not trusted)
        std::memcpy(&warp_local, ctl + 0x50, 4);
        if (c.local_memory && (uint64_t{c.local_memory} * 32 != warp_local || c.local_memory > (64u << 10))) {
            static std::atomic<int> told{0};
            if (told++ < 8)
                logf("vk: compute program %016llx: local memory %#x a thread, %#x a warp: not used", (unsigned long long)c.key,
                     c.local_memory, warp_local);
            c.local_memory = 0;
        }
    }
    c.ok = true;
    return c;
}

Code parse_code(const uint8_t* ctl, const std::vector<uint8_t>& area) {
    return parse_code(ctl, area, code_key(ctl, area.data(), (uint32_t)area.size()));
}

Shader::TextureType texture_type(int target) {
    switch (target) {
    case NVN_TEXTURE_TARGET_1D: return Shader::TextureType::Color1D;
    case NVN_TEXTURE_TARGET_3D: return Shader::TextureType::Color3D;
    case NVN_TEXTURE_TARGET_1D_ARRAY: return Shader::TextureType::ColorArray1D;
    case NVN_TEXTURE_TARGET_2D_ARRAY: case NVN_TEXTURE_TARGET_2D_MULTISAMPLE_ARRAY: return Shader::TextureType::ColorArray2D;
    case NVN_TEXTURE_TARGET_RECTANGLE: return Shader::TextureType::Color2DRect;
    case NVN_TEXTURE_TARGET_CUBEMAP: return Shader::TextureType::ColorCube;
    case NVN_TEXTURE_TARGET_CUBEMAP_ARRAY: return Shader::TextureType::ColorArrayCube;
    case NVN_TEXTURE_TARGET_BUFFER: return Shader::TextureType::Buffer;
    default: return Shader::TextureType::Color2D;
    }
}

} // namespace

Shader::TextureType handle_texture_type(uint32_t handle) {
    nvn_tex t;
    nvn_view v;
    bool has_view = false;
    if (!handle || !texture_of((int)(handle & 0xFFFFF), &t, &v, &has_view)) return Shader::TextureType::Color2D;
    return texture_type(has_view && v.set_target ? v.target : t.d.target);
}

namespace {

bool handle_is_integer(uint32_t handle) {
    nvn_tex t;
    nvn_view v;
    bool has_view = false;
    if (!handle || !texture_of((int)(handle & 0xFFFFF), &t, &v, &has_view)) return false;
    const VkFormat f = vk_format(has_view && v.set_format ? v.format : t.d.format).format;
    switch (f) {
    case VK_FORMAT_R8_UINT: case VK_FORMAT_R8_SINT: case VK_FORMAT_R8G8_UINT: case VK_FORMAT_R8G8_SINT:
    case VK_FORMAT_R8G8B8A8_UINT: case VK_FORMAT_R8G8B8A8_SINT: case VK_FORMAT_R16_UINT: case VK_FORMAT_R16_SINT:
    case VK_FORMAT_R16G16_UINT: case VK_FORMAT_R16G16_SINT: case VK_FORMAT_R16G16B16A16_UINT:
    case VK_FORMAT_R16G16B16A16_SINT: case VK_FORMAT_R32_UINT: case VK_FORMAT_R32_SINT: case VK_FORMAT_R32G32_UINT:
    case VK_FORMAT_R32G32_SINT: case VK_FORMAT_R32G32B32A32_UINT: case VK_FORMAT_R32G32B32A32_SINT:
    case VK_FORMAT_A2B10G10R10_UINT_PACK32: case VK_FORMAT_S8_UINT: return true;
    default: return false;
    }
}

bool handle_is_unorm_or_snorm(uint32_t handle) {
    nvn_tex t;
    nvn_view v;
    bool has_view = false;
    if (!handle || !texture_of((int)(handle & 0xFFFFFu), &t, &v, &has_view)) return false;
    const VkFormat f = vk_format(has_view && v.set_format ? v.format : t.d.format).format;
    switch (f) {
    case VK_FORMAT_R8_UNORM: case VK_FORMAT_R8_SNORM: case VK_FORMAT_R8_SRGB:
    case VK_FORMAT_R8G8_UNORM: case VK_FORMAT_R8G8_SNORM: case VK_FORMAT_R8G8_SRGB:
    case VK_FORMAT_R8G8B8_UNORM: case VK_FORMAT_R8G8B8_SNORM: case VK_FORMAT_R8G8B8_SRGB:
    case VK_FORMAT_R8G8B8A8_UNORM: case VK_FORMAT_R8G8B8A8_SNORM: case VK_FORMAT_R8G8B8A8_SRGB:
    case VK_FORMAT_B8G8R8A8_UNORM: case VK_FORMAT_B8G8R8A8_SNORM: case VK_FORMAT_B8G8R8A8_SRGB:
    case VK_FORMAT_A8B8G8R8_UNORM_PACK32: case VK_FORMAT_A8B8G8R8_SNORM_PACK32: case VK_FORMAT_A8B8G8R8_SRGB_PACK32:
    case VK_FORMAT_A2B10G10R10_UNORM_PACK32: case VK_FORMAT_A2R10G10B10_UNORM_PACK32:
    case VK_FORMAT_R16_UNORM: case VK_FORMAT_R16_SNORM:
    case VK_FORMAT_R16G16_UNORM: case VK_FORMAT_R16G16_SNORM:
    case VK_FORMAT_R16G16B16A16_UNORM: case VK_FORMAT_R16G16B16A16_SNORM:
    case VK_FORMAT_R5G6B5_UNORM_PACK16: case VK_FORMAT_B5G6R5_UNORM_PACK16:
    case VK_FORMAT_A1R5G5B5_UNORM_PACK16: case VK_FORMAT_R5G5B5A1_UNORM_PACK16:
    case VK_FORMAT_A4B4G4R4_UNORM_PACK16: case VK_FORMAT_R4G4B4A4_UNORM_PACK16:
    case VK_FORMAT_A1B5G5R5_UNORM_PACK16_KHR:
    case VK_FORMAT_BC1_RGB_UNORM_BLOCK: case VK_FORMAT_BC1_RGB_SRGB_BLOCK:
    case VK_FORMAT_BC1_RGBA_UNORM_BLOCK: case VK_FORMAT_BC1_RGBA_SRGB_BLOCK:
    case VK_FORMAT_BC2_UNORM_BLOCK: case VK_FORMAT_BC2_SRGB_BLOCK:
    case VK_FORMAT_BC3_UNORM_BLOCK: case VK_FORMAT_BC3_SRGB_BLOCK:
    case VK_FORMAT_BC4_UNORM_BLOCK: case VK_FORMAT_BC4_SNORM_BLOCK:
    case VK_FORMAT_BC5_UNORM_BLOCK: case VK_FORMAT_BC5_SNORM_BLOCK:
    case VK_FORMAT_BC7_UNORM_BLOCK: case VK_FORMAT_BC7_SRGB_BLOCK:
    case VK_FORMAT_ETC2_R8G8B8_UNORM_BLOCK: case VK_FORMAT_ETC2_R8G8B8_SRGB_BLOCK:
    case VK_FORMAT_ETC2_R8G8B8A1_UNORM_BLOCK: case VK_FORMAT_ETC2_R8G8B8A1_SRGB_BLOCK:
    case VK_FORMAT_ETC2_R8G8B8A8_UNORM_BLOCK: case VK_FORMAT_ETC2_R8G8B8A8_SRGB_BLOCK:
    case VK_FORMAT_EAC_R11_UNORM_BLOCK: case VK_FORMAT_EAC_R11_SNORM_BLOCK:
    case VK_FORMAT_EAC_R11G11_UNORM_BLOCK: case VK_FORMAT_EAC_R11G11_SNORM_BLOCK:
    case VK_FORMAT_ASTC_4x4_UNORM_BLOCK: case VK_FORMAT_ASTC_4x4_SRGB_BLOCK:
    case VK_FORMAT_ASTC_5x4_UNORM_BLOCK: case VK_FORMAT_ASTC_5x4_SRGB_BLOCK:
    case VK_FORMAT_ASTC_5x5_UNORM_BLOCK: case VK_FORMAT_ASTC_5x5_SRGB_BLOCK:
    case VK_FORMAT_ASTC_6x5_UNORM_BLOCK: case VK_FORMAT_ASTC_6x5_SRGB_BLOCK:
    case VK_FORMAT_ASTC_6x6_UNORM_BLOCK: case VK_FORMAT_ASTC_6x6_SRGB_BLOCK:
    case VK_FORMAT_ASTC_8x5_UNORM_BLOCK: case VK_FORMAT_ASTC_8x5_SRGB_BLOCK:
    case VK_FORMAT_ASTC_8x6_UNORM_BLOCK: case VK_FORMAT_ASTC_8x6_SRGB_BLOCK:
    case VK_FORMAT_ASTC_8x8_UNORM_BLOCK: case VK_FORMAT_ASTC_8x8_SRGB_BLOCK:
    case VK_FORMAT_ASTC_10x5_UNORM_BLOCK: case VK_FORMAT_ASTC_10x5_SRGB_BLOCK:
    case VK_FORMAT_ASTC_10x6_UNORM_BLOCK: case VK_FORMAT_ASTC_10x6_SRGB_BLOCK:
    case VK_FORMAT_ASTC_10x8_UNORM_BLOCK: case VK_FORMAT_ASTC_10x8_SRGB_BLOCK:
    case VK_FORMAT_ASTC_10x10_UNORM_BLOCK: case VK_FORMAT_ASTC_10x10_SRGB_BLOCK:
    case VK_FORMAT_ASTC_12x10_UNORM_BLOCK: case VK_FORMAT_ASTC_12x10_SRGB_BLOCK:
    case VK_FORMAT_ASTC_12x12_UNORM_BLOCK: case VK_FORMAT_ASTC_12x12_SRGB_BLOCK:
        return true;
    default:
        return false;
    }
}

bool handle_is_single_mip_exact(uint32_t handle) {
    if (!handle || !w75_single_mip_lod_on()) return false;
    static const bool force_linear = env_on("RX_VK_FORCE_LINEAR");
    const uint32_t tex_id = handle & 0xFFFFFu;
    const uint32_t samp_id = (handle >> 20) & 0xFFFu;
    struct TexMipCache { uint32_t ver = 0; uint8_t eff_one = 0, base_one = 0, set = 0; };
    struct SampFiltCache { uint32_t ver = 0; uint8_t same_no_aniso = 0, set = 0; };
    static thread_local std::vector<TexMipCache> tcache;
    static thread_local std::array<SampFiltCache, 4096> scache{};
    const uint32_t tver = texture_slot_version((int)tex_id);
    if (tex_id >= tcache.size())
        tcache.resize(std::min<size_t>(std::max<size_t>(tex_id + 1, tcache.size() * 2), 1u << 20));
    TexMipCache& tc = tcache[tex_id];
    if (!tc.set || tc.ver != tver) {
        nvn_tex t{};
        nvn_view v{};
        bool has_view = false;
        uint8_t eff_one = 0, base_one = 0;
        if (texture_of((int)tex_id, &t, &v, &has_view)) {
            const uint32_t tex_lvls = std::max(1u, (uint32_t)t.d.levels);
            const uint32_t base_lvl = (has_view && v.set_levels) ? (uint32_t)v.base_level : 0u;
            const uint32_t rem = tex_lvls > base_lvl ? (tex_lvls - base_lvl) : 1u;
            const uint32_t eff_lvls = (has_view && v.set_levels && v.nlevels > 0)
                                          ? std::min<uint32_t>((uint32_t)v.nlevels, rem)
                                          : rem;
            eff_one = (eff_lvls == 1u) ? 1u : 0u;
            base_one = (tex_lvls <= 1u) ? 1u : 0u;
        }
        tc = {tver, eff_one, base_one, 1};
    }
    if (!tc.eff_one || (!tc.base_one && sampler_aniso_override() > 1u)) return false;
    const uint32_t sver = sampler_slot_version((int)samp_id);
    SampFiltCache& sc = scache[samp_id];
    if (!sc.set || sc.ver != sver) {
        nvn_samp_par sp{};
        uint8_t ok = 0;
        if (sampler_of((int)samp_id, &sp)) {
            const bool min_n = (sp.minf == NVN_MIN_FILTER_NEAREST ||
                                sp.minf == NVN_MIN_FILTER_NEAREST_MIPMAP_NEAREST ||
                                sp.minf == NVN_MIN_FILTER_NEAREST_MIPMAP_LINEAR);
            const bool mag_n = (sp.magf == NVN_MAG_FILTER_NEAREST);
            const bool same_filt = force_linear || (min_n == mag_n);
            ok = (same_filt && sp.aniso <= 1.0f) ? 1u : 0u;
        } else {
            ok = 1u;
        }
        sc = {sver, ok, 1};
    }
    return sc.same_no_aniso != 0;
}

// (claysong) A compute program's texture variants (seed_compute): translated with nothing bound, every texture question of a compute program
// is asked of handle 0, and which slot asks is not known. Under `forced`, c0's texture and image handles read as tokens of their
// slots, each question is noted once by its handle, and the answer wanted for it is given in place of an unbound slot's
struct Forced {
    uint32_t lo = 0, hi = 0;   // c0's texture and image handles (the program's layout)
    std::vector<std::pair<uint32_t, uint8_t>> asked;   // (handle, 0: its type / 1: whether its format is integer), in order
    std::map<std::pair<uint32_t, uint8_t>, uint8_t> want;
    uint8_t answer(uint32_t handle, uint8_t kind, uint8_t plain) {
        const std::pair<uint32_t, uint8_t> q{handle, kind};
        if (std::find(asked.begin(), asked.end(), q) == asked.end()) asked.push_back(q);
        const auto it = want.find(q);
        return it != want.end() ? it->second : plain;
    }
};
thread_local Forced* forced = nullptr;
thread_local std::vector<std::vector<uint32_t>>* seed_capture = nullptr;   // (the translation's SPIR-V, kept here and not on disk)

// (claysong) The texture questions of a translation, in the order asked: noted in play (Program::questions), given back in that order
// when the pipeline state list makes the same variant before the game, with nothing bound to ask about
thread_local std::vector<uint8_t>* questions_out = nullptr;
thread_local const std::vector<uint8_t>* questions_in = nullptr;
thread_local size_t questions_at = 0;
uint8_t question_answer(uint8_t live) {
    if (questions_in) return questions_at < questions_in->size() ? (*questions_in)[questions_at++] : live;
    if (questions_out) questions_out->push_back(live);
    return live;
}
struct QuestionsNoted {
    explicit QuestionsNoted(Program& p) {
        p.questions.clear();
        if (questions_in) p.questions = *questions_in;
        else questions_out = &p.questions;
    }
    ~QuestionsNoted() { questions_out = nullptr; }
};
thread_local const std::vector<Program::Answer>* answers_in = nullptr;   // (and the variant's answers then)

class Env final : public Shader::Environment {
public:
    Env(const NvnState& state, const Code& c, Shader::Stage st) : s{state}, nvn{c} {
        stage = st;
        start_address = st == Shader::Stage::Compute ? static_cast<u32>(sizeof(Shader::ProgramHeader)) : 0;
        if (st != Shader::Stage::Compute) {
            std::memcpy(&sph, reinterpret_cast<const uint8_t*>(nvn.code.data()), sizeof sph);
            local_memory = static_cast<uint32_t>(sph.LocalMemorySize()) + sph.common3.shader_local_memory_crs_size;
        } else {
            local_memory = nvn.local_memory;   // (its control section's: a compute program has no header)
        }
        is_proprietary_driver = true;
    }
    u64 ReadInstruction(u32 address) override {
        return address / 8 < nvn.code.size() ? nvn.code[address / 8] : 0;
    }
    u32 TranslateProgramAddress(u32 address) const override {
        if (const auto t = Shader::Ampere::NativeProgramAddress(nvn.code, address)) return *t;
        throw Shader::RuntimeError("indirect branch to native address {:#x}, not in the program", address);
    }
    u32 ReadCbufValue(u32 index, u32 offset) override {
        if (index == 1) {
            uint32_t v = 0;
            if ((size_t)offset + 4 <= nvn.c1.size()) std::memcpy(&v, nvn.c1.data() + offset, 4);
            return v;
        }
        if (forced && index == 0 && nvn.stage == 5 && offset >= forced->lo && offset < forced->hi && !(offset & 7))
            return 0x8000 | offset;   // (a slot's token: nothing is bound in the seed)
        if (index == 0 || index == 2) return driver_bank_word(s, (int)index, nvn.stage, offset);
        if (index >= 3 && index < 3 + 16) {
            const nvn_p_bind_buf& u = s.ubo[nvn.stage][index - 3];
            uint32_t v = 0;
            if (u.addr && (uint64_t)offset + 4 <= (uint64_t)u.size) host->gpu_read(u.addr + offset, &v, 4);
            return v;
        }
        return 0;
    }
    Shader::TextureType ReadTextureType(u32 handle) override {
        texture_questions++;
        if (forced && handle) return (Shader::TextureType)forced->answer(handle, 0, (uint8_t)Shader::TextureType::Color2D);
        return static_cast<Shader::TextureType>(question_answer(static_cast<uint8_t>(handle_texture_type(handle))));
    }
    Shader::TexturePixelFormat ReadTexturePixelFormat(u32) override {
        return Shader::TexturePixelFormat{};   // (only for formatless image loads, which the device has)
    }
    bool IsTexturePixelFormatInteger(u32 handle) override {
        texture_questions++;
        if (forced && handle) return forced->answer(handle, 1, 0) != 0;
        return question_answer(handle_is_integer(handle) ? 1 : 0) != 0;
    }
    int texture_questions = 0;   // (the variant then depends on the bound textures: Program::answers)
    u32 ReadViewportTransformState() override {
        return 1;
    }
    u32 TextureBoundBuffer() const override {
        if (nvn.texture_bound != ~0u) return nvn.texture_bound;   // (as Eden's GraphicsEnvironment: TEX names it)
        return stage == Shader::Stage::Compute ? 0 : 2;   // (NVN2 compute: handles in c0)
    }
    u32 LocalMemorySize() const override {
        return local_memory;
    }
    u32 SharedMemorySize() const override {
        // (what the program declares, from the control section: 48 KB for every one was past an RX 9070 XT's 32 KB, and its
        // pipelines were invalid. klimovich008, Claysong PR 91)
        return nvn.shared_memory;
    }
    std::array<u32, 3> WorkgroupSize() const override {
        return {std::max(1u, nvn.local[0]), std::max(1u, nvn.local[1]), std::max(1u, nvn.local[2])};
    }
    // NVN's draw macros put the draw's base vertex, base instance and draw index in the vertex stage's driver bank, at
    // 0x640, 0x644 and 0x648 (Eden's macro.cpp HLE: DrawIndexedInstanced and the indirect forms); a program reads
    // them there for gl_BaseVertex / gl_BaseInstance / gl_DrawID. They are Vulkan's BaseVertex, BaseInstance and
    // DrawIndex, right for indirect draws too. The bank had zeros there: MKW's terrain patches, which pass log2 of
    // their template grid as the base instance (4: 16 x 16, 3: 8 x 8), took a 1 x 1 grid, every vertex on a corner:
    // each patch two triangles, one of them often degenerate (the triangular holes in the far terrain).
    bool HasHLEMacroState() const override {
        return stage == Shader::Stage::VertexA || stage == Shader::Stage::VertexB;
    }
    bool HasNativeInstructions() const override { return true; }   // (lowered NVN2 programs: Lichii's passes ask)
    bool IsNativeProgram() const override { return true; }   // (Fritchii's storage buffer pass asks: EDEN_NX2_GM_NATIVE=0 off)
    /// (Fritchii's storage buffer pass) whether the 8 bytes at c<index>+offset are a buffer's address now: in a memory pool
    /// the game made. A texture handle and a float next to it (0x10001c00a, c5+0x60 of the game's mesh programs) are not; nor is
    /// anything in c1, the program's own constants. Answered once per word (the pass asks per access).
    bool IsCbufStorageBufferPointer(u32 index, u32 offset) override {
        if (index == 1) return false;
        // (the seed's compute programs, before anything is bound: c0's buffer tables, as play has them)
        if (seed_cs_control && stage == Shader::Stage::Compute) return index == 0 && seed_cs_buffer_word(offset);
        const uint64_t key = (uint64_t)index << 32 | offset;
        if (const auto it = pointer_answers.find(key); it != pointer_answers.end()) return it->second;
        const uint64_t v = ReadCbufValue(index, offset) | (uint64_t)ReadCbufValue(index, offset + 4) << 32;
        // (4-byte aligned: a pointer the program reads words through. vk_bank.cpp's pointer table asks the same)
        const bool pointer = v && !(v & 3) && host->gpu_guest(v) && gpu_pool_end(v) > v;
        pointer_answers.emplace(key, pointer);
        return pointer;
    }
    std::optional<Shader::ReplaceConstant> GetReplaceConstBuffer(u32 bank, u32 offset) override {
        if (bank != 0 || !HasHLEMacroState()) return std::nullopt;
        switch (offset) {
        case 0x640: return Shader::ReplaceConstant::BaseVertex;
        case 0x644: return Shader::ReplaceConstant::BaseInstance;
        case 0x648: return Shader::ReplaceConstant::DrawID;
        default: return std::nullopt;
        }
    }
    void Dump(u64, u64) override {}
    /// A task or mesh program's SET_MESH_SHADER_A / B and SET_MESH_INIT_SHADER, and (mesh) the header-only stage whose
    /// output map lists its per-primitive outputs (Eden's GraphicsEnvironment reads the pass-through geometry
    /// program's header for that)
    void set_mesh(const std::array<u32, 3>& registers, const uint8_t* primitive_sph) {
        mesh_registers = registers;
        if (primitive_sph) std::memcpy(&mesh_primitive_header, primitive_sph, sizeof mesh_primitive_header);
    }

private:
    const NvnState& s;
    const Code& nvn;
    uint32_t local_memory = 0;
    std::unordered_map<uint64_t, bool> pointer_answers;   // (IsCbufStorageBufferPointer's)
};

/// (Lichii bd0171f7) Handle tables as descriptor arrays: a texture handle the shader reads from a table at an index of its
/// own (the game's clustered lights: each light's shadow map, read per pixel from the light table) becomes an array of the
/// table's first entries, which the shader indexes per pixel. Without them those samples took a constant word on their
/// path for the handle (the light table's address), bound no texture, and the lights' shadow tests read nothing: dark
/// and green blocks on RiverClan's Domain's ice and snow (https://git.upstream.invalid/ClaysongDev/Claysong/issues/52,
/// https://upstream.invalid/NotRexed/Upstream/issues/2509). Needs nonuniform sampled image array indexing (Vulkan 1.2's descriptor
/// indexing) and room for the arrays in the descriptor limits. RX_VK_HANDLE_TABLES=0: off, the translation as without them
/// (a test; in the cache's stamp). The log line names the check that turned them off
static bool compute_handle_tables_on(bool log_result) {
    const VkPhysicalDeviceLimits& l = dev.props.limits;
    // (the first check that fails, with the device's value, so a tester's log says which; empty when all pass)
    char why[160] = "";
    const auto need = [&why](const char* what, uint64_t have, uint64_t least) {
        if (!why[0] && have < least)
            snprintf(why, sizeof why, "%s is %llu, under %llu", what, (unsigned long long)have, (unsigned long long)least);
    };
    if (!dev.vk12.shaderSampledImageArrayNonUniformIndexing)
        snprintf(why, sizeof why, "no shaderSampledImageArrayNonUniformIndexing");
    need("maxPerStageDescriptorSampledImages", l.maxPerStageDescriptorSampledImages, 256);
    need("maxPerStageDescriptorSamplers", l.maxPerStageDescriptorSamplers, 256);
    need("maxPerStageResources", l.maxPerStageResources, 256);
    need("maxDescriptorSetSampledImages", l.maxDescriptorSetSampledImages, 512);
    need("maxDescriptorSetSamplers", l.maxDescriptorSetSamplers, 512);
    const bool can = !why[0];
    const char* e = getenv("RX_VK_HANDLE_TABLES");
    const bool want = !e || atoi(e) != 0;
    if (log_result) {
        if (!want) logf("vk: handle tables as descriptor arrays: off (RX_VK_HANDLE_TABLES=0)");
        else if (can) logf("vk: handle tables as descriptor arrays: on");
        else logf("vk: handle tables as descriptor arrays: off (%s)", why);
    }
    return want && can;
}
bool handle_tables_on() {
    if (!dev.device) return compute_handle_tables_on(false);
    static const bool on = compute_handle_tables_on(true);
    return on;
}

Shader::Profile make_profile() {
    Shader::Profile p{};
    p.supported_spirv = 0x00010600;
    p.unified_descriptor_binding = true;
    p.support_descriptor_aliasing = true;
    p.support_int8 = p.support_int16 = p.support_int64 = true;
    p.support_uniform_and_storage_buffer_8bit = p.support_storage_buffer_8bit = true;
    p.support_uniform_and_storage_buffer_16bit = p.support_storage_buffer_16bit = true;
    p.support_explicit_workgroup_layout = dev.workgroup_explicit_layout;
    p.support_workgroup_layout_8bit_access = dev.workgroup_8bit;
    p.support_workgroup_layout_16bit_access = dev.workgroup_16bit;
    p.support_vertex_instance_id = false;
    p.support_float_controls = true;
    // (the float execution modes the GPU takes, VkPhysicalDeviceFloatControlsProperties: each one declared without it is invalid
    // SPIR-V, VUID-RuntimeSpirv-shaderSignedZeroInfNanPreserveFloat32-06294 and the denorm ones. With no independence, every float
    // type must have the same denorm mode (06290): none is declared then)
    const auto& fc = dev.float_controls;
    p.support_separate_denorm_behavior = fc.denormBehaviorIndependence == VK_SHADER_FLOAT_CONTROLS_INDEPENDENCE_ALL;
    p.support_separate_rounding_mode = fc.roundingModeIndependence == VK_SHADER_FLOAT_CONTROLS_INDEPENDENCE_ALL;
    const bool denorm_modes = fc.denormBehaviorIndependence != VK_SHADER_FLOAT_CONTROLS_INDEPENDENCE_NONE;
    const bool fast_math = env_on("RX_VK_FAST_MATH");
    p.support_fp32_denorm_preserve = !fast_math && denorm_modes && fc.shaderDenormPreserveFloat32 != VK_FALSE;
    p.support_fp32_denorm_flush = denorm_modes && fc.shaderDenormFlushToZeroFloat32 != VK_FALSE;
    p.support_fp16_signed_zero_nan_preserve = !fast_math && fc.shaderSignedZeroInfNanPreserveFloat16 != VK_FALSE;
    p.support_fp32_signed_zero_nan_preserve = !fast_math && fc.shaderSignedZeroInfNanPreserveFloat32 != VK_FALSE;
    p.support_vote = true;
    // (subgroup operations only in the stages of subgroupSupportedStages, VUID-RuntimeSpirv-None-06343; the translator's stages
    // are bits by Shader::Stage)
    p.supported_subgroup_stages = 0;
    {
        using Shader::Stage;
        const struct { Stage stage; VkShaderStageFlags vk; } stages[] = {
            {Stage::VertexA, VK_SHADER_STAGE_VERTEX_BIT}, {Stage::VertexB, VK_SHADER_STAGE_VERTEX_BIT},
            {Stage::TessellationControl, VK_SHADER_STAGE_TESSELLATION_CONTROL_BIT},
            {Stage::TessellationEval, VK_SHADER_STAGE_TESSELLATION_EVALUATION_BIT}, {Stage::Geometry, VK_SHADER_STAGE_GEOMETRY_BIT},
            {Stage::Fragment, VK_SHADER_STAGE_FRAGMENT_BIT}, {Stage::Compute, VK_SHADER_STAGE_COMPUTE_BIT},
            {Stage::Task, VK_SHADER_STAGE_TASK_BIT_EXT}, {Stage::Mesh, VK_SHADER_STAGE_MESH_BIT_EXT}};
        for (const auto& s : stages)
            if (dev.subgroup_stages & s.vk) p.supported_subgroup_stages |= 1u << static_cast<uint32_t>(s.stage);
    }
    {
        const char* redux_env = getenv("RX_VK_REDUX_CLUSTER");
        const bool redux_on = redux_env ? (redux_env[0] != '0') : true;
        p.support_subgroup_arithmetic = redux_on && (dev.subgroup_ops & VK_SUBGROUP_FEATURE_ARITHMETIC_BIT) != 0;
        p.support_subgroup_clustered = redux_on && (dev.subgroup_ops & VK_SUBGROUP_FEATURE_CLUSTERED_BIT) != 0;
        p.support_subgroup_ballot = (dev.subgroup_ops & VK_SUBGROUP_FEATURE_BALLOT_BIT) != 0;
        p.support_subgroup_uniform_control_flow = dev.subgroup_uniform_control_flow;
        p.has_quad_broadcast = (dev.subgroup_ops & VK_SUBGROUP_FEATURE_QUAD_BIT) != 0;
        p.min_subgroup_size = dev.subgroup_min ? dev.subgroup_min : dev.subgroup_size;
    }
    p.support_viewport_index_layer_non_geometry = true;
    p.support_typeless_image_loads = true;
    p.support_demote_to_helper_invocation = true;
    p.support_int64_atomics = dev.vk12.shaderBufferInt64Atomics != VK_FALSE;   // (VUID-RuntimeSpirv-None-06278)
    p.support_float32_atomic_add = dev.float_atomic_add;   // (one OpAtomicFAddEXT for a float add, not a compare-exchange loop: vk_main.cpp)
    p.support_derivative_control = true;
    p.support_native_ndc = false;   // (the vertex stage converts NVN's -1..1 depth: RuntimeInfo::convert_depth_mode)
    p.support_scaled_attributes = false;   // (*_UI2F / *_I2F read as integers, converted in the shader: R32 has no scaled format)
    p.support_multi_viewport = true;
    p.support_sampled_image_array_nonuniform_indexing = true;
    // (storage images, image buffers and texture buffers picked by an index that can differ between invocations: NonUniform on the
    // index and what it reaches, as for sampled images, where the GPU indexes that kind of array nonuniformly (Vulkan 1.2's
    // descriptor indexing; vk_main.cpp creates the device with every feature it reports). Without the feature the index is taken
    // as the same in every invocation, as before: there an index that differs is undefined. In the cache's stamp)
    p.support_storage_image_array_nonuniform_indexing = dev.vk12.shaderStorageImageArrayNonUniformIndexing;
    p.support_uniform_texel_buffer_array_nonuniform_indexing = dev.vk12.shaderUniformTexelBufferArrayNonUniformIndexing;
    p.support_storage_texel_buffer_array_nonuniform_indexing = dev.vk12.shaderStorageTexelBufferArrayNonUniformIndexing;
    // Unpinned SPIR-V 1.6 stages can use any supported subgroup size, even when the default is 32.
    // The stage-specific profiles below keep the short path only where pin_subgroup actually pins 32 lanes.
    // (device_policy.h warp64: a subgroup can have more than 32 lanes)
    p.warp_size_potentially_larger_than_guest = dev.policy.warp64;
    // (RX_VK_WARP64=0 or 1, a test: the graphics stages' long warp path off or on, whatever the GPU; in the cache's stamp)
    if (const char* e = getenv("RX_VK_WARP64")) p.warp_size_potentially_larger_than_guest = e[0] == '1';
    p.lower_left_origin_mode = false;
    p.need_declared_frag_colors = false;
    // (the lanes the broadcast fallbacks walk: all of the host's when a warp may be larger than the guest's)
    p.max_subgroup_size = p.warp_size_potentially_larger_than_guest ? dev.subgroup_max : 32;
    // (device_policy.h frag_shuffle_fallback: AMD's Windows driver) fragment-stage subgroup shuffles through
    // broadcasts and selects
    p.has_broken_spirv_fragment_shuffle = dev.policy.frag_shuffle_fallback;
    // (the frag_shuffle_fallback setting's Off or On, RX_VK_FRAG_SHUFFLE_FALLBACK=0 or 1, a test: the fragment stages' shuffles
    // native or through broadcasts, whatever the driver; in the cache's stamp)
    if (const int set = settings_start().frag_shuffle_fallback; set == 1 || set == 2) p.has_broken_spirv_fragment_shuffle = set == 2;
    // Mesa encodes driverVersion with VK_MAKE_VERSION; an unknown version keeps the workaround on for RADV.
    p.need_mesh_num_workgroups = dev.driver_id == VK_DRIVER_ID_MESA_RADV &&
                                dev.props.driverVersion < VK_MAKE_VERSION(26, 2, 5);
    // (claysong) gathers nudged by 1/512 of a texel on AMD's and Intel's drivers, as Eden and Lichii have it (device_policy.h
    // gather_offset, the gather_offset setting over it; in the cache's stamp)
    p.need_gather_subpixel_offset = dev.policy.gather_offset;
    p.support_sparse_bda = sparse_bda_stamp_on();
    p.support_sparse_bda_compute = sparse_bda_compute_stamp_on();
    p.support_mesh_direct_out = Shader::Backend::SPIRV::MeshDirectOutEnabled();
    p.support_mesh_pack2 = p.support_mesh_direct_out &&
                           (Shader::Backend::SPIRV::MeshPack2Enabled() ||
                            Shader::W88MeshPack2BurstEnabled() ||
                            Shader::W90MeshPack2FixedEnabled() ||
                            Shader::W166MeshPack2SafeEnabled());
    p.fb_tiered_arena = fb_tiered_arena_on();
    p.min_ssbo_alignment = storage_binding_align();   // (at least 16: vk_internal.h)
    return p;
}

Shader::HostTranslateInfo host_info() {
    Shader::HostTranslateInfo h{};
    h.support_handle_table_arrays = handle_tables_on();
    h.support_float64 = true;
    // (RX_VK_NO_F16, a test: the game's f16 math lowered to f32, as a card without f16 shaders would need (GTX 10xx, issue 98). Eden's
    // lowering made a picture of noise of ForestFolk on an RTX card, so it is not used by itself)
    // (k10) and only where the GPU runs f16 shaders: RADV gives Polaris (RX 400/500) none (shaderFloat16 false), and f16 SPIR-V
    // there drew Forest Village as coloured noise on an RX 580. Eden's lowering to f32 is what Pascal takes as well
    h.support_float16 = !env_on("RX_VK_NO_F16") && dev.vk12.shaderFloat16;
    h.support_int64 = true;
    h.needs_demote_reorder = false;
    h.support_snorm_render_buffer = true;
    h.support_viewport_index_layer = true;
    h.min_ssbo_alignment = storage_binding_align();
    h.support_geometry_shader_passthrough = false;
    h.support_conditional_barrier = true;   // (barriers in loops kept: see the WebGPU renderer's 4f5e3e6)
    h.support_sparse_bda = sparse_bda_active();
    h.support_sparse_bda_compute = sparse_bda_compute_on();
    return h;
}

/// The pools a translation's IR lives in, with small block chunks (the default chunk of 8192 IR::Blocks of 8 KB each
/// committed 68 MB a stage)
struct Pools {
    Shader::ObjectPool<Shader::IR::Inst> insts{8192};
    Shader::ObjectPool<Shader::IR::Block> blocks{32};
    Shader::ObjectPool<Shader::Maxwell::Flow::Block> flow_blocks{32};
};
/// (each thread's pools of its finished translations, emptied, for its next ones: fresh pages were 20-30% of a stage's
/// translation time. Room for three, the most alive at once: task, mesh and fragment)
std::vector<std::unique_ptr<Pools>>& spare_pools() {
    static thread_local std::vector<std::unique_ptr<Pools>> spare = [] {
        std::vector<std::unique_ptr<Pools>> v;
        v.reserve(3);
        return v;
    }();
    return spare;
}
/// (a released pool keeps the size of the largest stage it held for the thread's life: one bigger than this is freed)
constexpr size_t kSparePoolBytes = 8u << 20;

/// A translated stage: its IR program (kept for the next stage's inputs) and the pools its IR lives in
struct Translation {
    std::unique_ptr<Pools> pools;
    Shader::IR::Program program;
    bool lens_eye = false;   // (claysong: the Lens of Truth's eye, lens_eye_pass.h: its vertex program's ring follows)
    Translation() {
        auto& spare = spare_pools();
        if (spare.empty()) {
            pools = std::make_unique<Pools>();
        } else {
            pools = std::move(spare.back());
            spare.pop_back();
        }
    }
    ~Translation() {
        size_t bytes = program.blocks.size() * (sizeof(Shader::IR::Block) + sizeof(Shader::Maxwell::Flow::Block));
        for (const auto* block : program.blocks) bytes += block->Instructions().size() * sizeof(Shader::IR::Inst);
        program = {};
        const bool compact = mem_shader_reclaim_on();
        const size_t limit = compact ? (2u << 20) : kSparePoolBytes;
        if (bytes > limit) return;
        auto& spare = spare_pools();
        if (compact && !spare.empty()) return;
        pools->flow_blocks.ReleaseContents();
        pools->blocks.ReleaseContents();
        pools->insts.ReleaseContents();
        spare.push_back(std::move(pools));
    }
};

std::unique_ptr<Translation> translate(Env& env, bool graphics, bool one_exit = false) {
    auto t = std::make_unique<Translation>();
    // (NVN2 task / mesh programs get one exit: their counts are set there, as Eden's pipeline cache does)
    Shader::Maxwell::Flow::CFG cfg{env, t->pools->flow_blocks,
                                   env.StartAddress() + (graphics ? static_cast<u32>(sizeof(Shader::ProgramHeader)) : 0u),
                                   one_exit};
    t->program = Shader::Maxwell::TranslateProgram(t->pools->insts, t->pools->blocks, env, cfg, host_info());
    // (claysong) the Lens of Truth's eye at the picture's shape (lens_eye_pass.h): its fragment program, whichever pipeline draws it
    if (graphics && t->program.stage == Shader::Stage::Fragment && !Shader::Optimization::LensEyePass(t->program)) t->lens_eye = true;
    return t;
}

} // namespace

thread_local uint64_t module_program = 0;   // (translate_into's program, for make_module's callers that do not name it)
VkShaderModule make_module(const std::vector<uint32_t>& spirv, uint64_t program, bool* busy) {
    if (!program) program = module_program;
    if (driver_faulted_program(program)) return VK_NULL_HANDLE;
    if (!spirv.empty() && spv_dump_wants_key(program)) {
        static const char* dump_dir = getenv("RX_VK_DUMP_SPV_DIR");
        static std::mutex dump_mu;
        static std::unordered_set<uint64_t> dumped;
        const uint64_t tag = program ^ ((uint64_t)spirv.size() * 0x9e3779b97f4a7c15ull);
        bool do_dump = false;
        {
            std::lock_guard lk(dump_mu);
            do_dump = dumped.insert(tag).second;
        }
        if (do_dump) {
#ifdef _WIN32
            (void)_mkdir(dump_dir);
#else
            (void)mkdir(dump_dir, 0777);
#endif
            char path[512];
            snprintf(path, sizeof path, "%s/%016llx_%zu.spv", dump_dir, (unsigned long long)program, spirv.size());
            if (FILE* f = fopen(path, "wb")) {
                fwrite(spirv.data(), 4, spirv.size(), f);
                fclose(f);
                logf("vk: dumped SPIR-V %s (%zu words)", path, spirv.size());
            }
        }
    }
    VkShaderModuleCreateInfo ci{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    ci.codeSize = spirv.size() * 4;
    ci.pCode = spirv.data();
    VkShaderModule m = VK_NULL_HANDLE;
    // (busy given: Intel's gate only tried, the dispatch's program_cache_complete_ask. A preparation thread's: side by side
    // where intel_prepare_open, a module being no compute pipeline)
    IntelDriverGate gate(busy != nullptr, true);
    if (gate.busy) {
        *busy = true;
        return VK_NULL_HANDLE;
    }
    if (const VkResult r = extern_guarded_shader_module(&ci, &m); r != VK_SUCCESS) {
        if (r == (VkResult)-77) driver_faulted_module(program);
        return VK_NULL_HANDLE;
    }
    return m;
}

/// A word of a stage's constant bank: c0 / c2 the driver's banks, c1 its own constants, c3.. its uniform buffers
uint32_t stage_cbuf_word(const NvnState& s, const Stage& st, uint32_t index, uint32_t offset) {
    if (index == 1) {
        uint32_t v = 0;
        if ((size_t)offset + 4 <= st.c1.size()) std::memcpy(&v, st.c1.data() + offset, 4);
        return v;
    }
    if (index == 0 || index == 2) return driver_bank_word(s, (int)index, st.nvn_stage, offset);
    if (index >= 3 && index < 3 + 16 && st.nvn_stage >= 0 && st.nvn_stage < kNvnStages) {
        const nvn_p_bind_buf& u = s.ubo[st.nvn_stage][index - 3];
        uint32_t v = 0;
        // (as the stream's place sees it, not the game's memory now: that may be its next frames' already, and a
        // handle read from it sampled their textures, for one frame: MKW's shadows in bands)
        // (EvilOOT: and a binding of no recorded size read as far as asked, as the storage buffer descriptors had it before)
        if (u.addr && (!u.size || (uint64_t)offset + 4 <= (uint64_t)u.size)) ub_read(u.addr + offset, &v, 4);
        return v;
    }
    return 0;
}

namespace {
/// Storage buffer `binding` of a stage: its address, as the stage's constant bank has it (0: none)
uint64_t stage_storage_base(const NvnState& s, const Stage& st, uint32_t binding) {
    if (binding >= st.info.storage_buffers_descriptors.size()) return 0;
    const auto& d = st.info.storage_buffers_descriptors[binding];
    const uint32_t off = Shader::SimTurfStorageOrig(d);   // (a private one: the address it stands for, sim_turf_pool_pass.h)
    return stage_cbuf_word(s, st, d.cbuf_index, off) | (uint64_t)stage_cbuf_word(s, st, d.cbuf_index, off + 4) << 32;
}
uint32_t stage_storage_word(uint64_t base, uint32_t offset) {
    uint32_t v = 0;
    if (base) ub_read(base + offset, &v, 4);   // (as the stream's place sees it: stage_cbuf_word)
    return v;
}
} // namespace

uint32_t stage_handle(const NvnState& s, const Stage& st, uint32_t program, uint32_t element) {
    if (program >= st.info.handle_programs.size()) return 0;
    return Shader::EvaluateHandleProgram(
               st.info.handle_programs[program],
               [&](u32 index, u32 offset) -> u32 { return stage_cbuf_word(s, st, index, offset); },
               [&](u32 binding, u32 offset) -> u32 { return stage_storage_word(stage_storage_base(s, st, binding), offset); },
               element)
        .value_or(0U);
}

/// (claysong) A handle table's array has HANDLE_TABLE_SIZE elements, the game's table as many records as the frame needs
/// (the game's light table: 3 in Forest Village, about 20 in Castle Town by day, 40 by night). The records behind them are
/// leftovers of earlier frames, whose handles name slots the game has released and given to other textures since: a 3840x2160
/// frame target, a 4096x4096 depth. No pixel asks for them (the lists a pixel's light index comes from hold only numbers
/// under the count), but the draw fetched every element's texture, and a fetch uploads it from guest memory when a GPU
/// buffer write has marked it: one such picture on every present or every second one, 4 to 8 GB in the 15 seconds after the
/// pause menu closes. The elements at and behind the table's own count name nothing now.
/// The count is taken only from a table that says it is one: records of one size from byte 16, element k's handle inside
/// record k, word 0 the number of records and word 2 the capacity, which must be the storage buffer's size in whole records
/// past the header, rounded down (the game's 1024-light buffer has 48 bytes over). Anything else: every element, as before.
/// RX_VK_HANDLE_TABLE_COUNT=0: every element.
/// off0, off1: the storage offsets elements 0 and 1 read their handles at; size: the storage buffer's; n, cap: its words 0 and 2
uint32_t handle_table_live(uint32_t count, uint32_t off0, uint32_t off1, uint64_t size, uint32_t n, uint32_t cap) {
    if (off1 <= off0) return count;
    const uint64_t record = off1 - off0;
    if (record < 4 || off0 < 16 || off0 - 16 >= record) return count;   // (the handle is not a word of record 0)
    if (!cap || size < 16 || (size - 16) / record != cap || n > cap) return count;   // (not that header, or not that buffer)
    return std::min(count, n);
}
bool handle_table_count_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_HANDLE_TABLE_COUNT");
        return !e || atoi(e) != 0;
    }();
    return on;
}

namespace {
struct AffineCacheSlot {
    uint64_t prog_key = 0;
    uint64_t code_hash = 0;
    int nvn_stage = -1;
    uint32_t handle_prog = 0;
    uint32_t count = 0;
    uint8_t state = 0; // 0=empty, 1=non-linear, 2=linear
    bool pure_storage = false;
    bool eval_checked = false;
    u32 table = ~0U;
    u32 off0 = 0;
    u32 stride = 0;
};
thread_local AffineCacheSlot g_affine_cache[64]{};

AffineCacheSlot* affine_slot_for(uint64_t prog_key, int nvn_stage, uint32_t handle_prog) {
    const uint32_t h = (uint32_t)((((prog_key ^ ((uint64_t)handle_prog * 0x9E3779B97F4A7C15ull) ^ (uint32_t)nvn_stage) *
                                    0xBF58476D1CE4E5B9ull) >>
                                   58) &
                                  63u);
    return &g_affine_cache[h];
}

uint64_t hash_handle_code(std::span<const u32> code) {
    uint64_t h = 0xCBF29CE484222325ull ^ ((uint64_t)code.size() * 0x9E3779B97F4A7C15ull);
    for (u32 w : code) h = (h ^ w) * 1099511628211ull;
    return h ^ (h >> 33);
}
} // namespace

bool stage_handles_key(const NvnState& s, const Stage& st, uint32_t program, uint32_t count, uint64_t key, StageHandlesKey* out) {
    if (!out) return false;
    *out = {};
    if (!cpu_desc_memo_on() || !key || count < 2 || !handle_table_count_on() || program >= st.info.handle_programs.size())
        return false;
    const AffineCacheSlot* cslot = affine_slot_for(key, st.nvn_stage, program);
    if (cslot->state != 2 || !cslot->pure_storage || !cslot->eval_checked || cslot->prog_key != key ||
        cslot->nvn_stage != st.nvn_stage || cslot->handle_prog != program || cslot->count != count)
        return false;
    if (cslot->table >= st.info.storage_buffers_descriptors.size() || cslot->table >= Shader::Info::MAX_SSBOS)
        return false;
    if (cslot->off0 < 16 || cslot->off0 - 16 >= cslot->stride)
        return false;
    const uint64_t base = stage_storage_base(s, st, cslot->table);
    if (!base || (base & 15))
        return false;
    const auto& sd = st.info.storage_buffers_descriptors[cslot->table];
    const uint64_t sz = stage_cbuf_word(s, st, sd.cbuf_index, Shader::SimTurfStorageOrig(sd) + 8);
    out->code_hash = cslot->code_hash;
    out->bulk_base = base;
    out->bulk_size = sz;
    out->off0 = cslot->off0;
    out->stride = cslot->stride;
    out->valid = true;
    return true;
}

void stage_handles(const NvnState& s, const Stage& st, uint32_t program, uint32_t count, uint32_t* out, uint64_t key) {
    if (program >= st.info.handle_programs.size()) {
        std::fill(out, out + count, 0u);
        return;
    }
    // (the constant words and storage buffer addresses the program reads are the same for every element: read once)
    struct Word { u32 index, offset, value; };
    std::array<Word, 16> words;
    size_t num_words = 0;
    uint32_t cbuf_reads = 0;
    const auto read_cbuf = [&](u32 index, u32 offset) -> u32 {
        ++cbuf_reads;
        for (size_t w = 0; w < num_words; w++)
            if (words[w].index == index && words[w].offset == offset) return words[w].value;
        const u32 value = stage_cbuf_word(s, st, index, offset);
        if (num_words < words.size()) words[num_words++] = {index, offset, value};
        return value;
    };
    static_assert(Shader::Info::MAX_SSBOS <= 64, "one bit a binding");
    std::array<uint64_t, Shader::Info::MAX_SSBOS> bases;
    uint64_t known = 0;
    const auto storage_base = [&](u32 binding) -> uint64_t {
        if (!(known >> binding & 1)) bases[binding] = stage_storage_base(s, st, binding), known |= uint64_t{1} << binding;
        return bases[binding];
    };
    const auto read_storage = [&](u32 binding, u32 offset) -> u32 {
        return binding < bases.size() ? stage_storage_word(storage_base(binding), offset) : 0U;
    };
    const auto& code = st.info.handle_programs[program];
    // (claysong) the elements behind the game's own count of its table name nothing: handle_table_live. The count first, so
    // that only the game's elements are computed
    uint32_t capacity = 0;
    u32 bulk_table = ~0U, bulk_off0 = 0, bulk_stride = 0;
    uint64_t bulk_base = 0;
    const uint32_t live = [&]() -> uint32_t {
        if (count < 2 || !handle_table_count_on()) return count;
        AffineCacheSlot* cslot = (cpu_desc_memo_on() && key != 0) ? affine_slot_for(key, st.nvn_stage, program) : nullptr;
        if (cslot && cslot->state != 0 && cslot->prog_key == key && cslot->nvn_stage == st.nvn_stage &&
            cslot->handle_prog == program && cslot->count == count) {
            if (cslot->state == 1) return count;
            u32 table = cslot->table, off0 = cslot->off0, stride = cslot->stride;
            if (table >= st.info.storage_buffers_descriptors.size() || table >= bases.size()) return count;
            if (off0 < 16 || off0 - 16 >= stride) return count;
            const uint64_t base = storage_base(table);
            if (!base || (base & 15)) return count;
            bulk_table = table, bulk_off0 = off0, bulk_stride = stride, bulk_base = base;
            const auto& d = st.info.storage_buffers_descriptors[table];
            const uint64_t size = read_cbuf(d.cbuf_index, Shader::SimTurfStorageOrig(d) + 8);
            uint32_t header[3]{};
            if (!ub_read(base, header, sizeof header)) return count;
            capacity = header[2];
            return handle_table_live(count, off0, off0 + stride, size, header[0], capacity);
        }
        // (the layout: the program run with each storage read's offset for its word, so no memory is read. One storage read
        // in each run (the program has no branches: a nested read shows as two); elements 0 and 1 give the record's size,
        // element 2 and the last must lie on the same line, so a masked or clamped index ((k & 7) * 96 + 16, min(k, 39) * 96
        // + 16), which would name live records from elements behind the count, is bound whole)
        u32 table = ~0U, reads = 0;
        const auto read_offset = [&](u32 binding, u32 offset) -> u32 {
            table = binding, ++reads;
            return offset;
        };
        const auto offset_of = [&](u32 k) -> std::optional<u32> {
            reads = 0;
            const auto off = Shader::EvaluateHandleProgram(code, read_cbuf, read_offset, k);
            return reads == 1 ? off : std::nullopt;
        };
        const uint32_t cbuf_before = cbuf_reads;
        const auto first = offset_of(0), second = offset_of(1);
        if (!first || !second || *second <= *first) {
            if (cslot && cbuf_reads == cbuf_before) *cslot = {key, 0, st.nvn_stage, program, count, 1, false, false, ~0U, 0, 0};
            return count;
        }
        const u32 off0 = *first, off1 = *second;
        for (const u32 k : {2U, count - 1}) {
            if (k < 2 || k >= count) continue;
            const auto off = offset_of(k);
            if (!off || *off != off0 + k * (off1 - off0)) {
                if (cslot && cbuf_reads == cbuf_before) *cslot = {key, 0, st.nvn_stage, program, count, 1, false, false, ~0U, 0, 0};
                return count;
            }
        }
        if (table >= st.info.storage_buffers_descriptors.size() || table >= bases.size()) return count;
        // (the layout first, as handle_table_live asks it: for a table of another shape nothing more is read)
        if (off0 < 16 || off0 - 16 >= off1 - off0) return count;
        const bool no_probe_cbuf = (cbuf_reads == cbuf_before);
        const uint64_t code_h = no_probe_cbuf ? hash_handle_code(code) : 0;
        if (cslot && no_probe_cbuf) *cslot = {key, code_h, st.nvn_stage, program, count, 2, no_probe_cbuf, false, table, off0, off1 - off0};
        const uint64_t base = storage_base(table);
        if (!base || (base & 15)) return count;   // (the offsets are from the address rounded down to 16)
        bulk_table = table, bulk_off0 = off0, bulk_stride = off1 - off0, bulk_base = base;
        const auto& d = st.info.storage_buffers_descriptors[table];
        const uint64_t size = read_cbuf(d.cbuf_index, Shader::SimTurfStorageOrig(d) + 8);
        // (words 0 to 2 in one read, and only from a read that succeeded: a failed one gives zeros, which would pass for an
        // empty table and leave every element unbound)
        uint32_t header[3]{};
        if (!ub_read(base, header, sizeof header)) return count;
        capacity = header[2];
        return handle_table_live(count, off0, off1, size, header[0], capacity);
    }();
    static thread_local std::vector<uint8_t> bulk_buf;
    bool bulk_ok = false;
    uint64_t bulk_end = 0;
    if (live > 0 && bulk_base && bulk_stride) {
        const uint64_t total_bytes = (uint64_t)(live - 1) * bulk_stride + 4;
        if (total_bytes <= (256u << 10)) {
            bulk_buf.resize((size_t)total_bytes);
            if (ub_read(bulk_base + bulk_off0, bulk_buf.data(), total_bytes)) {
                bulk_ok = true;
                bulk_end = (uint64_t)bulk_off0 + total_bytes;
            }
        }
    }
    const auto read_storage_fast = [&](u32 binding, u32 offset) -> u32 {
        if (bulk_ok && binding == bulk_table && offset >= bulk_off0 && (uint64_t)offset + 4 <= bulk_end) {
            uint32_t v = 0;
            std::memcpy(&v, bulk_buf.data() + (offset - bulk_off0), 4);
            return v;
        }
        return read_storage(binding, offset);
    };
    const uint32_t cbuf_before_eval = cbuf_reads;
    for (uint32_t k = 0; k < live; k++) out[k] = Shader::EvaluateHandleProgram(code, read_cbuf, read_storage_fast, k).value_or(0U);
    if (live > 0 && cpu_desc_memo_on() && key != 0) {
        AffineCacheSlot* cs = affine_slot_for(key, st.nvn_stage, program);
        if (cs->state == 2 && cs->prog_key == key && cs->nvn_stage == st.nvn_stage && cs->handle_prog == program &&
            cs->count == count) {
            if (cbuf_reads == cbuf_before_eval) cs->eval_checked = true;
            else cs->pure_storage = false;
        }
    }
    if (live >= count) return;
    std::fill(out + live, out + count, 0u);
    // (once a program: which programs the count cuts, for a tester's log)
    static thread_local uint64_t last_told = ~0ULL;
    if (key == last_told) return;
    last_told = key;
    static std::mutex told_mu;
    static std::vector<uint64_t> told;
    std::lock_guard lk(told_mu);
    if (told.size() >= 64 || std::find(told.begin(), told.end(), key) != told.end()) return;
    told.push_back(key);
    logf("vk: handle table: program %016llx: %u of its %u elements are the game's (its table's count; capacity %u): the others "
         "name nothing (RX_VK_HANDLE_TABLE_COUNT=0: every element)", (unsigned long long)key, live, count, capacity);
}

bool is_depth_table_single_mip_cand(const Stage& st, size_t i) {
    if (st.vk_stage != VK_SHADER_STAGE_FRAGMENT_BIT || i >= 64u || !w75_single_mip_lod_on() ||
        Shader::W78SgWaterfallMode() < 1)
        return false;
    if (!((st.info.implicit_lod_tex_mask >> i) & 1ull)) return false;
    const auto& d = st.info.texture_descriptors[i];
    return d.count > 1 && d.is_depth && d.handle_program != ~0U;
}

bool handle_table_is_single_mip_exact(const NvnState& s, const Stage& st,
                                      const Shader::TextureDescriptor& d, uint64_t prog_key,
                                      bool* any_nonzero) {
    if (any_nonzero) *any_nonzero = false;
    if (d.handle_program == ~0U || d.count == 0 || !w75_single_mip_lod_on() ||
        Shader::W78SgWaterfallMode() < 1) {
        return false;
    }
    std::array<uint32_t, 64> stack_buf{};
    std::vector<uint32_t> heap_buf;
    uint32_t* table = stack_buf.data();
    if (d.count > stack_buf.size()) {
        heap_buf.resize(d.count);
        table = heap_buf.data();
    }
    stage_handles(s, st, d.handle_program, d.count, table, prog_key);
    bool seen_nz = false;
    for (uint32_t k = 0; k < d.count; k++) {
        const uint32_t h = table[k];
        if (!h) continue;
        seen_nz = true;
        if (!handle_is_single_mip_exact(h)) {
            if (any_nonzero) *any_nonzero = true;
            return false;
        }
    }
    if (any_nonzero) *any_nonzero = seen_nz;
    return seen_nz;
}

namespace {

/// Whether the textures a variant was translated for still have its types (each texture descriptor's handle word)
/// The handle a texture descriptor reads (its primary word, ORed with the secondary one as Eden's TexturePair does;
/// a handle the shader reads from a storage buffer, its handle program's)
[[gnu::always_inline]] inline uint32_t c2_word_fast(const NvnState& s, int stage, uint32_t offset) {
    if ((unsigned)stage >= (unsigned)kNvnStages || offset + 4 > 0xA00u || (offset & 7u)) return 0;
    if (offset >= 0x568u && offset < 0x568u + 8u * 128u) return (uint32_t)s.samp[stage][(offset - 0x568u) >> 3];
    if (offset >= 0x168u && offset < 0x168u + 8u * 128u) return (uint32_t)s.tex[stage][(offset - 0x168u) >> 3];
    if (offset >= 0x120u && offset < 0x120u + 8u * 9u) return (uint32_t)s.img[stage][(offset - 0x120u) >> 3];
    if (offset >= 0x20u && offset < 0x20u + 8u * 32u) return (uint32_t)s.tex[stage][(offset - 0x20u) >> 3];
    return 0;
}
uint32_t descriptor_handle(const NvnState& s, const Stage& st, const Shader::TextureDescriptor& d) {
    if (d.handle_program != ~0U) return stage_handle(s, st, d.handle_program);
    uint32_t h = d.cbuf_index == 2 ? c2_word_fast(s, st.nvn_stage, d.cbuf_offset)
                                   : stage_cbuf_word(s, st, d.cbuf_index, d.cbuf_offset);
    if (d.has_secondary) {
        const uint32_t sec = d.secondary_cbuf_index == 2 ? c2_word_fast(s, st.nvn_stage, d.secondary_cbuf_offset)
                                                         : stage_cbuf_word(s, st, d.secondary_cbuf_index, d.secondary_cbuf_offset);
        h = (h << d.shift_left) | (sec << d.secondary_shift_left);
    } else if (d.shift_single_word)
        h <<= d.shift_left;
    return h;
}
/// (claysong) a storage image descriptor's handle word (its handle program's, read from a storage buffer)
uint32_t descriptor_handle(const NvnState& s, const Stage& st, const Shader::ImageDescriptor& d) {
    if (d.handle_program != ~0U) return stage_handle(s, st, d.handle_program);
    return d.cbuf_index == 2 ? c2_word_fast(s, st.nvn_stage, d.cbuf_offset)
                             : stage_cbuf_word(s, st, d.cbuf_index, d.cbuf_offset);
}
uint8_t texture_answer(uint32_t handle) {
    if (!handle) return 0xFF;
    // (by the texture slot, until a slot is registered anew: variant checks ask on every draw)
    // (claysong, fps: a flat table by slot, not a hash map: every draw's variant check asks this for each texture it samples,
    // and the map's lookups were ~16% of the back end's time on the replay thread. Slots are the texture pool's indices, ~33k in the game)
    struct Known { uint32_t version; uint8_t answer, set; };
    static thread_local std::vector<Known> known;
    const uint32_t id = handle & 0xFFFFF;
    const uint32_t version = texture_slot_version((int)id);
    if (id >= known.size()) known.resize(std::min<size_t>(std::max<size_t>(id + 1, known.size() * 2), 1u << 20));
    Known& k = known[id];
    if (k.set && k.version == version) return k.answer;
    const uint8_t a = (uint8_t)((uint8_t)handle_texture_type(handle) | (handle_is_integer(handle) ? 0x80 : 0));
    k = {version, a, 1};
    return a;
}
/// What the bound textures answer now, for a program whose translation asked about them
// (claysong) storage images too: whether the bound image's format is integer is baked into the translation (Eden's
// is_integer, the SPIR-V image's sampled type). The game writes R11G11B10 and RGBA8 targets through R32UI views of them,
// packing the bits itself; a variant translated while that slot held a float texture wrote the packed words as
// floats, which the R32UI view converted: the scene went NaN and yellow before the TAAU
/// (claysong) whether every answer names a stage of the program and a slot of that stage: answers come from the program
/// cache and the pipeline state list, files that are passed around, and index the stages' descriptor lists
} // namespace
bool answers_fit(const Program& p, const std::vector<Program::Answer>& answers) {
    for (const Program::Answer& a : answers) {
        if (a.stage >= p.stages.size()) return false;
        const auto& info = p.stages[a.stage].info;
        if (a.desc >= (a.image ? info.image_descriptors.size() : info.texture_descriptors.size())) return false;
    }
    return true;
}
uint32_t answer_handle(const NvnState& s, const Program& p, const Program::Answer& a) {
    const Stage& st = p.stages[a.stage];
    return a.image ? descriptor_handle(s, st, st.info.image_descriptors[a.desc])
                   : descriptor_handle(s, st, st.info.texture_descriptors[a.desc]);
}
uint8_t answer_of(const Program& p, const Program::Answer& a, uint32_t handle) {
    if (a.image) return (uint8_t)(handle ? texture_answer(handle) & 0x80 : 0xFF);
    uint8_t ans = texture_answer(handle);
    if (handle && a.stage < p.stages.size()) {
        const Stage& st = p.stages[a.stage];
        if (st.vk_stage == VK_SHADER_STAGE_FRAGMENT_BIT && a.desc < 64u) {
            if (((st.info.implicit_lod_tex_mask >> a.desc) & 1ull) &&
                handle_is_single_mip_exact(handle)) {
                ans |= 0x40u;
            }
            const auto& d = st.info.texture_descriptors[a.desc];
            if (Shader::W78BoundedSamF16Enabled() && !d.is_integer && !d.is_depth &&
                d.count == 1 && handle_is_unorm_or_snorm(handle)) {
                ans |= 0x20u;
            }
        }
    }
    return ans;
}
// Only ignore an answer bit when the translated module already has the corresponding type.
// Keep the entries themselves: handle/version tracking and binding-stage masks still use them.
uint8_t canonical_answer(const Program& p, const Program::Answer& a, uint8_t type) {
    static const bool strict = [] {
        const char* capture = getenv("RX_VK_CAPTURE");
        return capture && atoi(capture) == 0;
    }();
    if (strict) return type;
    const auto& info = p.stages[a.stage].info;
    if (a.image) {
        const auto& d = info.image_descriptors[a.desc];
        if (d.is_integer) {
            switch (d.format) {
            case Shader::ImageFormat::R8_UINT:
            case Shader::ImageFormat::R16_UINT:
            case Shader::ImageFormat::R32_UINT:
            case Shader::ImageFormat::R32G32_UINT:
            case Shader::ImageFormat::R32G32B32A32_UINT:
                return 0x80;
            default:
                break;
            }
        }
    } else {
        const auto& d = info.texture_descriptors[a.desc];
        // (the type is the instruction's own, texture_pass.cpp: whatever is bound there runs the same module through the same
        // view (vk_draw.cpp's view_type(d.type)), so its dimension is no answer. A rectangle and a buffer still are: the pass
        // rewrites an implicit 2D sample and a 1D fetch for them)
        const uint8_t dim = type & 0x1fu;
        if (d.type_fixed && dim != (uint8_t)Shader::TextureType::Color2DRect && dim != (uint8_t)Shader::TextureType::Buffer)
            type = (uint8_t)((type & 0xE0u) | (uint8_t)d.type);
        if (p.stages[a.stage].vk_stage != VK_SHADER_STAGE_FRAGMENT_BIT || a.desc >= 64u ||
            d.is_depth || d.is_integer || d.count != 1 || !Shader::W78BoundedSamF16Enabled()) {
            type &= static_cast<uint8_t>(~0x20u);
        }
        if (d.is_depth && !d.is_integer) return type & 0x7f;
    }
    return type;
}

uint64_t answers_hash(const Program& p) {
    uint64_t h = 0;
    for (const Program::Answer& a : p.answers)
        h = (h ^ ((uint64_t)a.stage << 32 | (uint64_t)a.desc << 16 | (uint64_t)a.type << 1 | (uint64_t)a.image)) * 1099511628211ull;
    return h;
}
uint64_t answers_hash_of(const std::vector<Program::Answer>& answers) {   // (claysong: answers no program holds)
    Program q;
    q.answers = answers;
    return answers_hash(q);
}
// (claysong) An answer's stage as every GPU numbers it: the mesh fallback's program has a generated vertex stage after its mesh stage
// ((task,) mesh, vertex, fragment), which asks nothing; a native mesh program has none ((task,) mesh, fragment). Counted without it,
// the fragment stage's answers are the same on both, and so is the variant's hash (the pipeline state list, vk_draw.cpp)
namespace {
size_t generated_stage(const Program& p) {
    if (p.fallback)
        for (size_t k = 0; k < p.stages.size(); k++)
            if (p.stages[k].vk_stage == VK_SHADER_STAGE_VERTEX_BIT) return k;
    return SIZE_MAX;
}
}  // namespace
std::vector<Program::Answer> answers_portable(const Program& p) {
    const size_t g = generated_stage(p);
    std::vector<Program::Answer> out = p.answers;
    for (Program::Answer& a : out)
        if (a.stage > g) a.stage--;
    return out;
}
std::vector<Program::Answer> answers_here(const Program& p, std::vector<Program::Answer> portable) {
    const size_t g = generated_stage(p);
    for (Program::Answer& a : portable)
        if (a.stage >= g) a.stage++;
    return portable;
}
uint64_t portable_variant(const Program& p) {
    return generated_stage(p) == SIZE_MAX ? p.variant : answers_hash_of(answers_portable(p));
}
namespace {
/// What an unbound slot answers: the type its instruction declares (record_answers; program_find_plain looks for a variant whose
/// slots all answer it)
uint8_t declared_answer(const Program& p, size_t stage, size_t desc, bool image) {
    const auto& info = p.stages[stage].info;
    if (image) return (uint8_t)(info.image_descriptors[desc].is_integer ? 0x80 : 0);
    const auto& d = info.texture_descriptors[desc];
    return (uint8_t)((uint8_t)d.type | (d.is_integer ? 0x80 : 0));
}
thread_local bool tls_baked_frag_masks_set = false;
thread_local uint64_t tls_baked_single_mip_mask = 0;
thread_local uint64_t tls_baked_bounded_unorm_mask = 0;
struct BakedFragTexMasksGuard {
    bool prev_set;
    uint64_t prev_single_mip_mask;
    uint64_t prev_bounded_unorm_mask;
    BakedFragTexMasksGuard(uint64_t single_mip_mask, uint64_t bounded_unorm_mask)
        : prev_set(tls_baked_frag_masks_set),
          prev_single_mip_mask(tls_baked_single_mip_mask),
          prev_bounded_unorm_mask(tls_baked_bounded_unorm_mask) {
        tls_baked_frag_masks_set = true;
        tls_baked_single_mip_mask = single_mip_mask;
        tls_baked_bounded_unorm_mask = bounded_unorm_mask;
    }
    ~BakedFragTexMasksGuard() {
        tls_baked_frag_masks_set = prev_set;
        tls_baked_single_mip_mask = prev_single_mip_mask;
        tls_baked_bounded_unorm_mask = prev_bounded_unorm_mask;
    }
};
// (an unbound slot answers what the instruction itself says: nothing to tell the variants apart by, and a program prepared before
// the game, with nothing bound at all, comes out as the plain variant of each of its slots)
void record_answers(Program& p, const NvnState& s) {
    p.answers.clear();
    // (the pipeline state list's variant: the answers it was made with, numbered as every GPU numbers its stages: answers_portable)
    std::vector<Program::Answer> here;
    if (answers_in) here = answers_here(p, *answers_in);
    if (answers_in && answers_fit(p, here)) {
        p.answers = std::move(here);
        p.variant = answers_hash(p);
        return;
    }
    for (size_t k = 0; k < p.stages.size(); k++) {
        const auto& list = p.stages[k].info.texture_descriptors;
        for (size_t i = 0; i < list.size(); i++)
            if (list[i].count == 1 || is_depth_table_single_mip_cand(p.stages[k], i)) {
                const bool is_table = list[i].count > 1;
                const uint32_t h = is_table ? 0u : descriptor_handle(s, p.stages[k], list[i]);
                uint8_t ty = (!is_table && h) ? texture_answer(h) : declared_answer(p, k, i, false);
                if (p.stages[k].vk_stage == VK_SHADER_STAGE_FRAGMENT_BIT && i < 64u) {
                    if ((p.stages[k].info.implicit_lod_tex_mask >> i) & 1ull) {
                        const bool single_mip = tls_baked_frag_masks_set
                                                    ? (((tls_baked_single_mip_mask >> i) & 1ull) != 0)
                                                    : (is_table ? handle_table_is_single_mip_exact(s, p.stages[k], list[i], p.key)
                                                                : (h && handle_is_single_mip_exact(h)));
                        if (single_mip) ty |= 0x40u;
                    }
                    if (!is_table && Shader::W78BoundedSamF16Enabled() && !list[i].is_depth &&
                        !list[i].is_integer) {
                        const bool unorm = tls_baked_frag_masks_set
                                               ? (((tls_baked_bounded_unorm_mask >> i) & 1ull) != 0)
                                               : (h && handle_is_unorm_or_snorm(h));
                        if (unorm) ty |= 0x20u;
                    }
                }
                p.answers.push_back({(uint16_t)k, (uint16_t)i, ty});
            }
        const auto& images = p.stages[k].info.image_descriptors;
        for (size_t i = 0; i < images.size(); i++)
            if (images[i].count == 1) {
                const uint32_t h = descriptor_handle(s, p.stages[k], images[i]);
                p.answers.push_back({(uint16_t)k, (uint16_t)i,
                                     h ? answer_of(p, {(uint16_t)k, (uint16_t)i, 0, true}, h) : declared_answer(p, k, i, true), true});
            }
    }
    for (Program::Answer& a : p.answers) a.type = canonical_answer(p, a, a.type);
    p.variant = answers_hash(p);
}
} // namespace
std::mutex shader_mu;
std::unordered_map<uint64_t, std::vector<std::unique_ptr<Program>>> programs;   // by the stages' code keys
namespace {
std::unordered_map<uint64_t, std::vector<SharedCode>> codes;                          // by program serial
std::unordered_map<uint64_t, int64_t> codes_last_used_ms;                             // under shader_mu
std::atomic<uint64_t> g_cs_peek_gen{1};
inline int64_t shader_steady_ms() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}
const Shader::Profile& profile() {
    static const Shader::Profile p = make_profile();
    return p;
}

/// The profile of a stage pinned to 32 lanes (compute, and the mesh fallback's compute stages, pin_subgroup): the guest's warp
/// is the host's there, so the short path for warp ops, as before. The long one in every compute program made their SPIR-V new
/// and longer: the driver's cache had none of it, and AMD compiled the shaders for hours
const Shader::Profile& profile_pinned(uint64_t invocations = 64) {
    // (the mesh fallback's task and mesh programs run as compute shaders: the compute stage's subgroups are theirs)
    static const auto as_compute = [](Shader::Profile q) {
        for (const Shader::Stage s : {Shader::Stage::Task, Shader::Stage::Mesh}) {
            const uint32_t bit = 1u << static_cast<uint32_t>(s);
            q.supported_subgroup_stages = (dev.subgroup_stages & VK_SHADER_STAGE_COMPUTE_BIT) ? q.supported_subgroup_stages | bit
                                                                                             : q.supported_subgroup_stages & ~bit;
        }
        return q;
    };
    static const Shader::Profile p = [] {
        Shader::Profile q = profile();
        q.warp_size_potentially_larger_than_guest = false, q.max_subgroup_size = 32;
        if (q.min_subgroup_size < 32) q.min_subgroup_size = 32;
        return as_compute(q);
    }();
    static const Shader::Profile u = as_compute(profile());
    static const Shader::Profile u64 = [] {
        Shader::Profile q = as_compute(profile());
        if (q.max_subgroup_size > 64) q.max_subgroup_size = 64;
        return q;
    }();
    // (a workgroup 32-lane subgroups cannot cover is not pinned, pins_32: its program takes the long path)
    if (pins_32(VK_SHADER_STAGE_COMPUTE_BIT, invocations)) return p;
    // (Wave 36: when a compute workgroup has <= 32 invocations and runs on Wave64, lanes 32..63 are never active,
    // so SubgroupLocalInvocationId is guaranteed < 32 and the short Warp32 path is exact)
    static const bool wg32_warp32 = !getenv("RX_VK_WG32_WARP32") || atoi(getenv("RX_VK_WG32_WARP32")) != 0;
    if (wg32_warp32 && dev.sg64_compute && invocations > 0 && invocations <= 32) return p;
    static const bool pin_sg64_all = !getenv("RX_VK_PIN_SG64_ALL") || atoi(getenv("RX_VK_PIN_SG64_ALL")) != 0;
    const uint64_t sg64_cap = pin_sg64_all ? 64ull * dev.max_workgroup_subgroups : 64ull;
    if (dev.sg64_compute && dev.driver_id == VK_DRIVER_ID_MESA_TURNIP && invocations > 0 && invocations <= sg64_cap) return u64;
    return u;
}

/// The profile of a graphics stage: one the GPU pins to 32 lanes as well (pin_subgroup: RDNA2's and RDNA3's fragment, task
/// and mesh stages, requiredSubgroupSizeStages 0xf0) keeps main's short path; only the ones it cannot pin (the vertex stage
/// there, every graphics stage on RDNA1's 0x20) take the long one. The fragment shuffle fallback stays in both: it is AMD's
/// compiler, not the lanes. RX_VK_WARP64 still sets every graphics stage
const Shader::Profile& profile_graphics(VkShaderStageFlags stage) {
    static const Shader::Profile pinned = [] {
        Shader::Profile q = profile();
        q.warp_size_potentially_larger_than_guest = false, q.max_subgroup_size = 32;
        return q;
    }();
    static const bool forced = getenv("RX_VK_WARP64") != nullptr;
    return !forced && pins_32(stage) ? pinned : profile();
}

const std::vector<SharedCode>& codes_of(const NvnState& s) {
    auto& v = codes[s.prog.serial];
    codes_last_used_ms[s.prog.serial] = shader_steady_ms();
    if (v.empty()) {
        for (uint32_t i = 0; i < s.prog.nstage && i < 6; i++) {
            if (auto code = read_live_code(s.prog.sd[i])) v.push_back(std::move(code));
        }
    } else {
        for (SharedCode& c : v) {
            if (c && c->code_trimmed && c->source_sd.control && c->source_sd.data) {
                Code fresh = read_code(c->source_sd);
                if (fresh.ok && fresh.key == c->key) {
                    fresh.source_sd = c->source_sd;
                    c = std::make_shared<const Code>(std::move(fresh));
                }
            }
        }
    }
    return v;
}

#ifdef __ANDROID__
#include <malloc.h>
static inline void shader_android_purge_heap() {
#ifdef M_PURGE_ALL
    mallopt(M_PURGE_ALL, 0);
#elif defined(M_PURGE)
    mallopt(M_PURGE, 0);
#endif
}
#endif
std::atomic<int64_t> st_translated, st_failed, st_translate_ns;
// (claysong) The "not translated" lines name 30 programs each, so that a log is not flooded; these count every program each
// line stands for, the ones past its 30 too, and shader_fail_lines logs them after the preparation's "N failed". Each failure
// st_failed counts is in exactly one of them: a Mac start's "70 failed" named 31 programs, and the other 39 networks left out
// were counted nowhere
constexpr int64_t kFailNamed = 30;
std::atomic<int64_t> st_left_out, st_not_translated, st_mesh_not_translated, st_stage_failed;
std::atomic<int64_t> st_translate_wait_ns;   // (the translations a draw waited for, program_pick: the performance summary's hitches)

} // namespace

Shader::AttributeType attribute_type_of(uint32_t vattr) {
    // (NVN vertex formats: the integer ones read as integers, everything else as float)
    const nvn_va_st a = *reinterpret_cast<const nvn_va_st*>(&vattr);
    switch (a.fmt) {
    case NVN_FORMAT_R8UI: case NVN_FORMAT_RG8UI: case NVN_FORMAT_RGB8UI: case NVN_FORMAT_RGBA8UI:
    case NVN_FORMAT_R16UI: case NVN_FORMAT_RG16UI: case NVN_FORMAT_RGB16UI: case NVN_FORMAT_RGBA16UI:
    case NVN_FORMAT_R32UI: case NVN_FORMAT_RG32UI: case NVN_FORMAT_RGB32UI: case NVN_FORMAT_RGBA32UI:
    case NVN_FORMAT_RGB10A2UI:
        return Shader::AttributeType::UnsignedInt;
    case NVN_FORMAT_R8I: case NVN_FORMAT_RG8I: case NVN_FORMAT_RGB8I: case NVN_FORMAT_RGBA8I: case NVN_FORMAT_R16I:
    case NVN_FORMAT_RG16I: case NVN_FORMAT_RGB16I: case NVN_FORMAT_RGBA16I: case NVN_FORMAT_R32I: case NVN_FORMAT_RG32I:
    case NVN_FORMAT_RGB32I: case NVN_FORMAT_RGBA32I: case NVN_FORMAT_RGB10A2I:
        return Shader::AttributeType::SignedInt;
    case NVN_FORMAT_RGB10A2_UI2F: return Shader::AttributeType::UnsignedScaled;
    case NVN_FORMAT_RGB10A2_I2F: return Shader::AttributeType::SignedScaled;
    default:
        if (a.fmt >= NVN_FORMAT_R8_UI2F && a.fmt <= NVN_FORMAT_RGBA32_I2F)
            return (a.fmt - NVN_FORMAT_R8_UI2F) & 1 ? Shader::AttributeType::SignedScaled : Shader::AttributeType::UnsignedScaled;
        return Shader::AttributeType::Float;
    }
}

namespace {
const Shader::ProgramHeader& header_of(const Code& c) {
    return *reinterpret_cast<const Shader::ProgramHeader*>(c.sph);
}
/// The colour output types a fragment program can tell apart: those of the targets it writes. They were all in the program's key,
/// and the same program drawn with another integer target it never writes was another program
void written_types(const Code* fs, const uint8_t color_types[8], uint8_t out[8]) {
    for (int i = 0; i < 8; i++) out[i] = fs && header_of(*fs).ps.HasOutputComponents(i) ? color_types[i] : 0;
}
/// A vertex and fragment program's key: their code, and the vertex input and colour output types that change what they translate to
/// (claysong) The mods' CURVE hook this fragment stage's program may take (program_hooks.h, ir_opt/curve_pass.h), or null:
/// its code holds the hook's constants. In its key, so a hook's change translates only the programs it may take, and
/// every other program keeps its key and its cache
static_assert(Shader::Optimization::kCurveImm == GAME_CURVE_IMM && Shader::Optimization::kCurveSelect == GAME_CURVE_SELECT &&
                  Shader::Optimization::kCurveAnd == GAME_CURVE_AND && Shader::Optimization::kCurveInputs == GAME_CURVE_INPUTS,
              "ir_opt/curve_pass.h's operations are game/game.h's");
std::shared_ptr<const program_hooks::Curve> curve_for(const Code* fs) {
    if (!fs || !fs->has_words) return nullptr;
    const program_hooks::Table* t = program_hooks_now();
    return t && !t->curves.empty() ? t->curve_for(fs->words) : nullptr;
}
bool is_depth_only_color_types(const uint8_t color_types[8]) {
    return color_types[0] == static_cast<uint8_t>(Shader::AttributeType::Disabled);
}
uint64_t graphics_key(const Code& vs, const Code* fs, const uint32_t vattr[16], const uint8_t color_types[8],
                      const program_hooks::Curve* curve = nullptr) {
    uint64_t key = vs.key ^ (fs ? fs->key * 31 : 0);
    if (curve) key = hash_bytes(&curve->hash, sizeof curve->hash, hash_bytes("curve", 5, key));
    for (int i = 0; i < 16; i++) {
        const auto used = header_of(vs).vtg.InputGeneric((size_t)i);
        const bool read = used[0] || used[1] || used[2] || used[3];
        key = key * 1099511628211ull ^ (uint64_t)(read ? attribute_type_of(vattr[i]) : Shader::AttributeType::Float) << i;
    }
    uint8_t written[8];
    written_types(fs, color_types, written);
    if (is_depth_only_color_types(color_types)) key = hash_bytes("depth-only", 10, key);
    return hash_bytes(written, 8, key);
}
uint64_t mesh_key(const Code* task, const Code& mesh, const Code* fs, const Code* prim, const uint8_t color_types[8]) {
    uint64_t key = hash_bytes("mesh", 4, mesh.key);
    if (task) key = key * 1099511628211ull ^ task->key;
    if (fs) key = key * 1099511628211ull ^ fs->key;
    if (prim) key = hash_bytes(prim->sph, sizeof prim->sph, key);
    uint8_t written[8];
    written_types(fs, color_types, written);
    if (is_depth_only_color_types(color_types)) key = hash_bytes("depth-only", 10, key);
    return hash_bytes(written, 8, key);
}
} // namespace

void log_program_stages(const NvnState& s, const char* why) {
    char line[1024];
    int n = snprintf(line, sizeof line, "vk: %s: program %llx, %u stages:", why, (unsigned long long)s.prog.serial,
                     s.prog.nstage);
    for (uint32_t i = 0; i < s.prog.nstage && i < 6 && n < (int)sizeof line - 32; i++) {
        uint8_t ctl[0x60]{};
        host->gpu_read(s.prog.sd[i].control, ctl, sizeof ctl);
        uint16_t st = 0;
        uint32_t magic = 0;
        std::memcpy(&magic, ctl, 4);
        std::memcpy(&st, ctl + 0x56, 2);
        const Code c = read_code(s.prog.sd[i]);
        uint32_t sph0 = 0;
        if (c.ok && !c.code.empty()) std::memcpy(&sph0, c.code.data(), 4);
        n += snprintf(line + n, sizeof line - n, " [%u: stage %u%s, code %#llx, sph type %u bits24-25 %u, isbe %d payload %u]",
                      i, st, magic == kControlMagic ? "" : " ?", (unsigned long long)s.prog.sd[i].data,
                      (sph0 >> 10) & 0xf, (sph0 >> 24) & 3, (int)c.isbe, c.payload_bytes);
    }
    logf("%s", line);
}

namespace {

/// Translates a program variant's stages into p (on a worker for graphics programs: s and the codes are copies)

// (claysong) RX_VK_MESH_NOCULL=<task shader code key prefixes,...>, off unless set. The game's meshlet
// culling task shader walks every cell of a coarse depth grid its meshlet covers, reading four words a cell from c3 by a
// dynamic index: on RDNA 2 one draw runs past the kernel's 10 s and the GPU is reset. Its answer is
// visible = (result & 1) | (c3[2320] & 4), bit 4 being the game's own "draw everything". That comparison becomes true,
// and dead code elimination takes the grid walk with it: every meshlet is drawn (the rasterizer clips what is off
// screen), none is left out; RX_VK_SKIP_CODE left these programs out instead, and their models with them. The Steam
// Deck plays with RX_VK_MESH_NOCULL=2c56dc1006942f74. A name under RX_VK_MESH, so the program cache starts
// again when it changes.
bool mesh_nocull_wanted(uint64_t code_key) {
    static const std::string list = getenv("RX_VK_MESH_NOCULL") ? getenv("RX_VK_MESH_NOCULL") : "";
    if (list.empty() || list == "0") return false;
    char hex[24];
    snprintf(hex, sizeof hex, "%016llx", (unsigned long long)code_key);
    for (size_t at = 0; at < list.size();) {
        const size_t e = list.find(',', at);
        const std::string k = list.substr(at, e == std::string::npos ? std::string::npos : e - at);
        if (!k.empty() && !strncmp(hex, k.c_str(), k.size())) return true;
        at = e == std::string::npos ? list.size() : e + 1;
    }
    return false;
}

} // namespace
uint32_t mesh_fallback_layout() {
    static const uint32_t layout = [] {
        const mesh_rule::Choice c = mesh_rule::fb_layout(getenv("RX_VK_MESH_FB_LAYOUT"));
        // (once, on a GPU that translates a fallback program: which layout its records take, set or not)
        logf("vk: mesh fallback records: %s (%s)",
             c.mode == 3 ? "indexed packed four lines (programs with per-primitive lines take line after line)"
             : c.mode == 2 ? "packed four lines (#1477 BC-1a; programs with per-primitive lines take line after line)"
                         : c.mode == 1 ? "line after line (soa)" : "record after record (aos)",
             c.why);
        return (uint32_t)c.mode;
    }();
    return layout;
}
bool depth_only_strip_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_DEPTH_ONLY_STRIP");
#ifdef __ANDROID__
        return !e || atoi(e) != 0;
#else
        return e && atoi(e) != 0;
#endif
    }();
    return on;
}
bool const1_fold_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_MESH_CONST1_FOLD");
#ifdef __ANDROID__
        return !e || atoi(e) != 0;
#else
        return e && atoi(e) != 0;
#endif
    }();
    return on;
}
bool vpc_pack_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_VPC_PACK");
#ifdef __ANDROID__
        return !e || atoi(e) != 0;
#else
        return e && atoi(e) != 0;
#endif
    }();
    return on;
}
bool fb_split_layout_on() {
    static const bool on = env_android_default_on("RX_VK_FB_SPLIT_LAYOUT");
    return on;
}
namespace {

bool reads_c3_2320_bit4(const Shader::IR::Value& v) {   // (BitwiseAnd32 of #4 and GetCbufU32 #3, #2320, through Identity)
    using namespace Shader::IR;
    const Value r = v.Resolve();
    if (r.IsImmediate()) return false;
    const Inst* and_ = r.InstRecursive();
    if (and_->GetOpcode() != Opcode::BitwiseAnd32) return false;
    bool four = false, cbuf = false;
    for (size_t i = 0; i < 2; i++) {
        const Value a = and_->Arg(i).Resolve();
        if (a.IsImmediate()) {
            four = four || a.U32() == 4;
            continue;
        }
        const Inst* c = a.InstRecursive();
        if (c->GetOpcode() != Opcode::GetCbufU32) continue;
        const Value bank = c->Arg(0).Resolve(), off = c->Arg(1).Resolve();
        cbuf = cbuf || (bank.IsImmediate() && off.IsImmediate() && bank.U32() == 3 && off.U32() == 2320);
    }
    return four && cbuf;
}

void mesh_nocull(Shader::IR::Program& program, uint64_t code_key) {
    using namespace Shader::IR;
    if (!mesh_nocull_wanted(code_key)) return;
    int made = 0;
    for (Block* block : program.blocks)
        for (Inst& inst : block->Instructions()) {
            if (inst.GetOpcode() != Opcode::INotEqual) continue;
            const Value zero = inst.Arg(1).Resolve();
            if (!zero.IsImmediate() || zero.U32() != 0) continue;
            const Value orv = inst.Arg(0).Resolve();
            if (orv.IsImmediate()) continue;
            const Inst* o = orv.InstRecursive();
            if (o->GetOpcode() != Opcode::BitwiseOr32) continue;
            if (!reads_c3_2320_bit4(o->Arg(0)) && !reads_c3_2320_bit4(o->Arg(1))) continue;
            inst.ReplaceUsesWith(Value{true});
            made++;
        }
    if (made) Shader::Optimization::DeadCodeEliminationPass(program);
    static std::atomic<int> told{0};
    if (told++ < 8)
        logf("vk: task code %016llx: culling %s (RX_VK_MESH_NOCULL)", (unsigned long long)code_key,
             made ? "off, every meshlet drawn" : "pattern not found, left as it is");
}

// Simulated turf's renderer-owned lists and runtime caps (ir_opt/sim_turf_pool_pass.h; vk_draw.cpp sim_turf_private_binding).
void sim_turf_pools(Shader::IR::Program& program, uint64_t code_key, bool actor_turf) {
    if (!actor_turf) return;
    const std::string what = Shader::Optimization::SimTurfPools(program, code_key);
    if (what.empty()) return;
    if (what.find("made larger") != std::string::npos) Shader::Optimization::DeadCodeEliminationPass(program);
    static std::atomic<int> told{0};
    if (told++ < 32) logf("vk: simulated turf: program %016llx: %s", (unsigned long long)code_key, what.c_str());
}

// (claysong) A fragment program runs after its depth and stencil tests (EarlyFragmentTests) when the game asks for it
// (Code::early_fragment_tests), as the hardware does: the fragments the tests reject make no stores. Vulkan otherwise runs a
// program that stores before its tests, and every fragment's stores counted. The camera fade's occluder test (80x44, one draw
// an object, its fragments in front of Hero counted with atomics) then counted the fence behind Hero as in front of him, and
// the game drew that fence after the fog, crisp against the warp's light (issue 1463). Not for a program that writes depth,
// which cannot be tested first. RX_VK_EARLY_FRAGMENT_TESTS=0: never, as before
bool no_writable_ssbo_or_image(const Shader::Info& info) {
    return fs_no_writable_storage(info);
}
bool fragment_tests_early(const Code& fs, const Shader::Info& info) {
    if (!early_fragment_tests_on() || info.stores_frag_depth) return false;
    if (fs.early_fragment_tests) return true;
    return auto_early_z_on() && !info.uses_demote_to_helper_invocation &&
           !info.stores_global_memory && !info.stores_sample_mask &&
           no_writable_ssbo_or_image(info);
}

// (claysong) What the program cache's records are good for, as far as the translation goes: this translator (CLAYSONG_SHADER_STAMP,
// builder/crates/build-compile) and what it is told of the GPU and the environment. The cache's own format and I/O are vk_progcache.cpp's, outside
// the stamp, with a version of their own (kProgramCacheFormat): a change to how the cache is read or scheduled no longer throws
// every player's translated programs away
} // namespace
bool early_fragment_tests_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_EARLY_FRAGMENT_TESTS");
        return !(e && e[0] == '0');
    }();
    return on;
}
bool auto_early_z_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_AUTO_EARLY_Z");
        return !(e && e[0] == '0');
    }();
    return on;
}
bool sim_turf_pools_available() {
    static const bool enabled = env_on_or("RX_VK_SIM_TURF_POOLS", 1);
    return enabled && dev.push_descriptor && vkCmdPushDescriptorSetKHR && dev.max_push_descriptors >= 4;
}

bool sim_turf_pools_on() {
    return sim_turf_actor_selected() && sim_turf_pools_available();
}

uint64_t translator_stamp() {
    uint64_t h = 0xCBF29CE484222325ull;
    const auto add = [&h](const void* d, size_t n) {
        for (size_t i = 0; i < n; i++) h = (h ^ ((const uint8_t*)d)[i]) * 1099511628211ull;
    };
    // Always fold the real translator source/version hash into cache_key() on Android and desktop.
    const uint64_t translator = CLAYSONG_SHADER_STAMP ^ 0x20ULL;
    add(&translator, sizeof translator);
    const uint32_t depth = (host && host->depth_minus_w) ? (host->depth_minus_w() != 0 ? 1u : 0u) : 1u;   // (d3zessete's PR 54: programs made in either depth mode are kept apart)
    add(&depth, sizeof depth);
    const Shader::Profile prof = make_profile();
    // (and a GPU's mesh shaders: a file of native task and mesh programs is no use to the compute fallback, nor its to one)
    const uint32_t mesh = (dev.mesh_shader ? 1u : 0u) | (dev.mesh_fallback ? 2u : 0u) |
                          (dev.task_mesh_fallback ? 4u : 0u) | (dev.mesh_only_fallback ? 8u : 0u) |
                          (prof.need_mesh_num_workgroups ? 16u : 0u);
    add(&mesh, sizeof mesh);
    // (and what of the GPU the translator is told (make_profile): its warps' lanes and the driver's shuffle workaround, and
    // which stages it pins to 32 lanes, which keep the short path: profile_graphics. An explicit warp override bypasses
    // the pinned graphics profile even if the base profile already has the requested width. The first three are the device
    // policy's (device_policy.h warp64, frag_shuffle_fallback) with their switches over them, as the profile has them)
    const char* const w64_env = getenv("RX_VK_WARP64");
    const uint32_t w64_override = (w64_env && *w64_env) ? (w64_env[0] == '1' ? 2u : 1u) : 0u;
    const uint32_t lanes[] = {prof.warp_size_potentially_larger_than_guest ? 1u : 0u, prof.max_subgroup_size,
                              prof.has_broken_spirv_fragment_shuffle ? 1u : 0u, (uint32_t)dev.sg32_stages,
                              w64_override,
                              // (and where the translation starts a storage binding: offsets are counted from there, so a cache
                              // made on a 16-aligned GPU is no use on a 64-aligned one in the same folder, a laptop's two GPUs)
                              (uint32_t)storage_binding_align(),
                              (prof.support_subgroup_arithmetic ? 1u : 0u) |
                                  (prof.support_subgroup_clustered ? 2u : 0u) |
                                  (prof.has_quad_broadcast ? 4u : 0u) |
                                  (prof.support_subgroup_ballot ? 8u : 0u) |
                                  (prof.support_subgroup_uniform_control_flow ? 16u : 0u)};
    add(lanes, sizeof lanes);
    if (dev.sg64_compute && dev.driver_id == VK_DRIVER_ID_MESA_TURNIP) {
        const uint32_t sg64 = 0x73673634u;
        add(&sg64, sizeof sg64);
    }
    // (and a GPU whose 32-lane subgroups cannot cover the largest guest workgroup, 1024 invocations: its larger compute programs
    // are not pinned, pins_32, and take the long path. Only then, so other GPUs keep their caches)
    if (dev.sg32_stages && 32ull * dev.max_workgroup_subgroups < 1024) add(&dev.max_workgroup_subgroups, sizeof dev.max_workgroup_subgroups);
    // (k10) f16 lowered to f32 on a GPU without f16 shaders (host_info): only then, so other GPUs keep their caches
    if (!dev.vk12.shaderFloat16) {
        const uint32_t no_f16 = 0x6e663136u;   // ("nf16")
        add(&no_f16, sizeof no_f16);
    }
    // (the records keep Shader::Info as it lies in memory: a cache written by another C++ library (the MSVC build's, then the
    // llvm-mingw one's libc++) has other layouts, and reading it crashed at start. The library and the sizes, so it starts again.
    // Only what a record holds as it lies: not Program's size, whose records are written field by field (vk_progcache.cpp
    // put_head, under kProgramCacheFormat and its static_asserts), so a member for the running game keeps every cache)
    const uint32_t abi[] = {(uint32_t)sizeof(Shader::Info), (uint32_t)sizeof(std::vector<uint32_t>),
#if defined(_LIBCPP_VERSION)
                            1u, (uint32_t)_LIBCPP_VERSION
#elif defined(_MSVC_STL_VERSION)
                            2u, (uint32_t)_MSVC_STL_VERSION
#elif defined(_GLIBCXX_RELEASE)
                            3u, (uint32_t)_GLIBCXX_RELEASE
#else
                            3u, 0u
#endif
    };
    add(abi, sizeof abi);
    // (the compute mesh path's record layout, as resolved: its default is mesh_mode.h's, which CLAYSONG_SHADER_STAMP does not
    // hold, so another default read the programs of the one before. Only where task and mesh programs take that path)
    if (dev.mesh_fallback || dev.task_mesh_fallback) {
        const uint32_t fb_cfg[3] = {mesh_fallback_layout(),
                                    Shader::Backend::SPIRV::MESH_FALLBACK_RECORD_WORDS,
                                    Shader::Backend::SPIRV::MESH_FALLBACK_INDEX_WORDS};
        add(fb_cfg, sizeof fb_cfg);
    }
    // (and early fragment tests left out, RX_VK_EARLY_FRAGMENT_TESTS=0: only then, so the default keeps one cache)
    if (!early_fragment_tests_on()) {
        const uint32_t no_early = 0x6e656674u;   // ("neft")
        add(&no_early, sizeof no_early);
    }
    // (and handle tables off, host_info: only then, so the GPUs that have them keep one cache)
    if (!handle_tables_on()) {
        const uint32_t no_tables = 0x6e687462u;   // ("nhtb")
        add(&no_tables, sizeof no_tables);
    }
    {   // (the translation's per-GPU settings, set by coopmat_init at device creation: AMD/Intel's invariant positions, the colour
        // NaN guard, the matrix layout measured on this device. Without them a cache made on one GPU was used on another (a laptop's
        // integrated and dedicated GPUs), and position_invariant / RX_VK_NAN_GUARD did nothing for programs already cached)
        using namespace Shader::Backend::SPIRV;
        const bool staged_b = mma_software && mma_software_staged_b && mma_software_full_subgroups;   // (vk_coopmat.cpp choose_staged_b)
        // (and the vendor fixes of the translation, device_policy.h: out-of-bounds fetches, NaN tests, the gather offset)
        const u32 fs_fuse_mode = FsFuseMode();
        const u32 cs_fuse_mode = CsFuseMode();
        const uint64_t flags = (position_invariant ? 1ull : 0ull) | (frag_nan_guard ? 2ull : 0ull) | (mma_software ? 4ull : 0ull) |
                               (global_table_loop ? 8ull : 0ull) | (fetch_bounds ? 16ull : 0ull) | (nan_bits ? 32ull : 0ull) |
                               (prof.need_gather_subpixel_offset ? 64ull : 0ull) | (fetch_bounds_buffers ? 128ull : 0ull) |
                               // (and the software multiplies' form, vk_coopmat.cpp choose_software_form: 0 for the loop, as before)
                               (mma_software ? (uint64_t)mma_software_form << 8 | (mma_software_form && mma_software_quad ? 1024ull : 0ull) : 0ull) |
                               (mesh_fallback_pages ? 2048ull : 0ull) | (mesh_fallback_global_attributes ? 4096ull : 0ull) |
                               (mesh_fallback_shared_warp ? 8192ull : 0ull) | (mesh_fallback_shared_warp_check ? 16384ull : 0ull) |
                               (mesh_fallback_strict_fmul ? 32768ull : 0ull) |
                               (mma_wmma16 ? 65536ull : 0ull) | (mma_wmma16_fast ? 131072ull : 0ull) |
                               // (graphics_table_loads is 0, 1 or 2: bits 19 and 20)
                               (mma_wmma16 && mma_wmma16_fused ? 262144ull : 0ull) | (uint64_t)graphics_table_loads << 19 |
                               // (and B through workgroup memory, bit 21, past graphics_table_loads' two; its limit below)
                               (staged_b ? 2097152ull : 0ull) |
#ifdef __ANDROID__
                               (([] { const char* e = getenv("RX_VK_STRIP_VFD_MESH"); return !e || atoi(e) != 0; }()) ? (1ull << 22) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_MESH_SMART_LM"); return !e || atoi(e) != 0; }()) ? (1ull << 23) : 0ull) |
                               (depth_only_strip_on() ? (1ull << 24) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_MESH_CONTRACTION"); return !e || e[0] != '0'; }()) ? (1ull << 25) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_STRIP_VFD_MESH"); return !e || atoi(e) != 0; }()) ? (1ull << 26) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_FOLD_CARRY_ADD"); return !e || e[0] != '0'; }()) ? (1ull << 27) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_SLIM_RESOLVE_PAGE"); return !e || e[0] != '0'; }()) ? (1ull << 28) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_CSE_CBUF_CROSS"); return !e || e[0] != '0'; }()) ? (1ull << 29) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_MESH_FB_OPT"); return !e || e[0] != '0'; }()) ? (1ull << 30) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_GM_ORIGINS_SCALE_FIX"); return !e || e[0] != '0'; }()) ? (1ull << 31) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_VS_CONTRACTION"); return !e || e[0] != '0'; }()) ? (1ull << 32) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_W59_IR_OPT"); return !e || e[0] != '0'; }()) ? (1ull << 33) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_W60_IR_OPT"); return !e || e[0] != '0'; }()) ? (1ull << 34) : 0ull) |
                               (MeshFallbackVfdOn() ? (1ull << 35) : 0ull) |
                               (W62MeshOptEnabled() ? (1ull << 36) : 0ull) |
                               (prof.support_sparse_bda ? (1ull << 37) : 0ull) |
                               (prof.support_mesh_direct_out ? (1ull << 38) : 0ull) |
                               (Shader::W66IrOptEnabled() ? (1ull << 39) : 0ull) |
                               (prof.support_sparse_bda_compute ? (1ull << 40) : 0ull) |
                               (prof.support_mesh_pack2 ? (1ull << 41) : 0ull) |
                               (const1_fold_on() ? (1ull << 42) : 0ull) |
                               (fs_fuse_mode != 0 ? (1ull << 43) : 0ull) |
                               (Shader::W69IrOptEnabled() ? (1ull << 44) : 0ull) |
                               (vpc_pack_on() ? (1ull << 45) : 0ull) |
                               (fb_split_layout_on() ? (1ull << 46) : 0ull) |
                               (Shader::W72PbrOptEnabled() ? (1ull << 47) : 0ull) |
                               (Shader::W73ComputeOptEnabled() ? (1ull << 48) : 0ull) |
                               (w75_single_mip_lod_on() ? (1ull << 49) : 0ull) |
                               (Shader::W75VsSchedEnabled() ? (1ull << 50) : 0ull) |
                               (w75_early_z_ro_on() ? (1ull << 51) : 0ull) |
                               (Shader::W75PowFoldEnabled() ? (1ull << 52) : 0ull) |
                               (Shader::W76ComputeMeshOptEnabled() ? (1ull << 53) : 0ull) |
                               (fb_tiered_arena_on() ? (1ull << 54) : 0ull) |
                               (Shader::W78ComputeMeshOptEnabled() ? (1ull << 55) : 0ull) |
                               (Shader::W78PbrPhiLicmEnabled() ? (1ull << 56) : 0ull) |
                               (Shader::W78SgWaterfallMode() > 0 ? (1ull << 57) : 0ull) |
                               (Shader::W78VsXmadSparseEnabled() ? (1ull << 58) : 0ull) |
                               (Shader::W78BoundedSamF16Enabled() ? (1ull << 59) : 0ull) |
                               (Shader::W79PredFuseEnabled() ? (1ull << 60) : 0ull) |
                               (Shader::W79ExactMemoEnabled() ? (1ull << 61) : 0ull) |
                               (Shader::W79RoSsboNwEnabled() ? (1ull << 62) : 0ull) |
                               (Shader::W79MainAluEnabled() ? (1ull << 63) : 0ull);
#else
                               (([] { const char* e = getenv("RX_VK_STRIP_VFD_MESH"); return e && atoi(e) != 0; }()) ? (1ull << 22) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_MESH_SMART_LM"); return e && atoi(e) != 0; }()) ? (1ull << 23) : 0ull) |
                               (depth_only_strip_on() ? (1ull << 24) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_MESH_CONTRACTION"); return e && e[0] != '0'; }()) ? (1ull << 25) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_STRIP_VFD_MESH"); return e && atoi(e) != 0; }()) ? (1ull << 26) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_FOLD_CARRY_ADD"); return e && e[0] != '0'; }()) ? (1ull << 27) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_SLIM_RESOLVE_PAGE"); return e && e[0] != '0'; }()) ? (1ull << 28) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_CSE_CBUF_CROSS"); return e && e[0] != '0'; }()) ? (1ull << 29) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_MESH_FB_OPT"); return e && e[0] != '0'; }()) ? (1ull << 30) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_GM_ORIGINS_SCALE_FIX"); return e && e[0] != '0'; }()) ? (1ull << 31) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_VS_CONTRACTION"); return !e || e[0] != '0'; }()) ? (1ull << 32) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_W59_IR_OPT"); return e && e[0] != '0'; }()) ? (1ull << 33) : 0ull) |
                               (([] { const char* e = getenv("RX_VK_W60_IR_OPT"); return e && e[0] != '0'; }()) ? (1ull << 34) : 0ull) |
                               (MeshFallbackVfdOn() ? (1ull << 35) : 0ull) |
                               (W62MeshOptEnabled() ? (1ull << 36) : 0ull) |
                               (prof.support_sparse_bda ? (1ull << 37) : 0ull) |
                               (prof.support_mesh_direct_out ? (1ull << 38) : 0ull) |
                               (Shader::W66IrOptEnabled() ? (1ull << 39) : 0ull) |
                               (prof.support_sparse_bda_compute ? (1ull << 40) : 0ull) |
                               (prof.support_mesh_pack2 ? (1ull << 41) : 0ull) |
                               (const1_fold_on() ? (1ull << 42) : 0ull) |
                               (fs_fuse_mode != 0 ? (1ull << 43) : 0ull) |
                               (Shader::W69IrOptEnabled() ? (1ull << 44) : 0ull) |
                               (vpc_pack_on() ? (1ull << 45) : 0ull) |
                               (fb_split_layout_on() ? (1ull << 46) : 0ull) |
                               (Shader::W72PbrOptEnabled() ? (1ull << 47) : 0ull) |
                               (Shader::W73ComputeOptEnabled() ? (1ull << 48) : 0ull) |
                               (w75_single_mip_lod_on() ? (1ull << 49) : 0ull) |
                               (Shader::W75VsSchedEnabled() ? (1ull << 50) : 0ull) |
                               (w75_early_z_ro_on() ? (1ull << 51) : 0ull) |
                               (Shader::W75PowFoldEnabled() ? (1ull << 52) : 0ull) |
                               (Shader::W76ComputeMeshOptEnabled() ? (1ull << 53) : 0ull) |
                               (fb_tiered_arena_on() ? (1ull << 54) : 0ull) |
                               (Shader::W78ComputeMeshOptEnabled() ? (1ull << 55) : 0ull) |
                               (Shader::W78PbrPhiLicmEnabled() ? (1ull << 56) : 0ull) |
                               (Shader::W78SgWaterfallMode() > 0 ? (1ull << 57) : 0ull) |
                               (Shader::W78VsXmadSparseEnabled() ? (1ull << 58) : 0ull) |
                               (Shader::W78BoundedSamF16Enabled() ? (1ull << 59) : 0ull) |
                               (Shader::W79PredFuseEnabled() ? (1ull << 60) : 0ull) |
                               (Shader::W79ExactMemoEnabled() ? (1ull << 61) : 0ull) |
                               (Shader::W79RoSsboNwEnabled() ? (1ull << 62) : 0ull) |
                               (Shader::W79MainAluEnabled() ? (1ull << 63) : 0ull);
#endif
        add(&flags, sizeof flags);
        if (fs_fuse_mode != 0) {
            const uint32_t fuse[] = {0x66757365u, fs_fuse_mode};   // ("fuse")
            add(fuse, sizeof fuse);
        }
        if (cs_fuse_mode != 0) {
            const uint32_t cfus[] = {0x63667573u, cs_fuse_mode};   // ("cfus")
            add(cfus, sizeof cfus);
        }
        if (Shader::W78SgWaterfallMode() > 1) {
            const uint32_t sgwf[] = {0x73677766u, static_cast<uint32_t>(Shader::W78SgWaterfallMode())};   // ("sgwf")
            add(sgwf, sizeof sgwf);
        }
        const uint32_t w79_cm_mask = (Shader::W79ComputeMeshEnabled() ? 1u : 0u) |
                                     (Shader::W79MeshZeroPrimExitEnabled() ? 2u : 0u) |
                                     (Shader::W79CsShflQuadEnabled() ? 4u : 0u) |
                                     (Shader::W79CsPack2IndirectEnabled() ? 8u : 0u) |
                                     (Shader::W79CsPrivSmemEnabled() ? 16u : 0u);
        if (w79_cm_mask != 0u) {
            const uint32_t w79c[] = {0x77373963u, w79_cm_mask};   // ("w79c")
            add(w79c, sizeof w79c);
        }
        const uint32_t w82_m_mask = (Shader::W82MeshAosVtxEnabled() ? 1u : 0u) |
                                    (Shader::W82MeshInlineIdxEnabled() ? 2u : 0u) |
                                    (w82_shadow_strip_info_on() ? 4u : 0u);
        if (w82_m_mask != 0u) {
            const uint32_t w82m[] = {0x7738326du, w82_m_mask};   // ("w82m")
            add(w82m, sizeof w82m);
        }
        const uint32_t w82_ir3_mask =
            (Shader::W82Ir3OptEnabled() ? 1u : 0u) |
            (Shader::W82VsXmadZeroBranchEnabled() ? 2u : 0u) |
            (Shader::W82DomShflLdsEnabled() ? 4u : 0u) |
            (Shader::W82Bounded16BitEnabled() ? 8u : 0u) |
            (Shader::W82FragVgprOptEnabled() ? 16u : 0u) |
            (Shader::W82TexPrefetchOptEnabled() ? 32u : 0u) |
            (Shader::W82SfuBarrierOptEnabled() ? 64u : 0u);
        if (w82_ir3_mask != 0u) {
            const uint32_t w82x[] = {0x77383278u, w82_ir3_mask};   // ("w82x")
            add(w82x, sizeof w82x);
        }
        const uint32_t w82_vgpr_mask = (Shader::W82VgprMeshSpillEnabled() ? 1u : 0u) |
                                       (Shader::W82VgprSchedV2Enabled() ? 2u : 0u) |
                                       (Shader::W82VgprCsGmRematEnabled() ? 4u : 0u) |
                                       (Shader::W82VgprLoopU16SamEnabled() ? 8u : 0u);
        if (w82_vgpr_mask != 0u) {
            const uint32_t w82v[] = {0x77383276u, w82_vgpr_mask};   // ("w82v")
            add(w82v, sizeof w82v);
        }
        const uint32_t w82_gpu_mask = (Shader::W82EarlyPreambleC1Enabled() ? 1u : 0u) |
                                      (w82_occ_mdi_on() ? 2u : 0u) |
                                      (w82_color_mdi_fs_c4_on() ? 4u : 0u) |
                                      (w82_synth_zprepass_on() ? 8u : 0u) |
                                      (w82_layered_shadow_mdi_on() ? 16u : 0u);
        if (w82_gpu_mask != 0u) {
            const uint32_t w82g[] = {0x77383267u, w82_gpu_mask};   // ("w82g")
            add(w82g, sizeof w82g);
        }
        const uint32_t w82_wild_mask = (Shader::W82DynUboWinEnabled() ? 1u : 0u) |
                                       (Shader::W82SplitTableSet1Enabled() ? 2u : 0u) |
                                       (Shader::W82MemoCubemapRoEnabled() ? 4u : 0u);
        if (w82_wild_mask != 0u) {
            const uint32_t w82w[] = {0x77383277u, w82_wild_mask};   // ("w82w")
            add(w82w, sizeof w82w);
        }
        const uint32_t w83_pan_mask = (w83_pan_burst_meshconv_on() ? 1u : 0u);
        if (w83_pan_mask != 0u) {
            const uint32_t w83p[] = {0x77383370u, w83_pan_mask};   // ("w83p")
            add(w83p, sizeof w83p);
        }
        const uint32_t w83_gpu_mask = (Shader::W83SparseBdaStoresEnabled() ? 1u : 0u) |
                                      (Shader::W83EarlyPreambleUnlockEnabled() ? 2u : 0u) |
                                      (Shader::W83SparseBdaFastHiEnabled() ? 4u : 0u) |
                                      (Shader::W83CsSubgroupCseEnabled() ? 8u : 0u) |
                                      (Shader::W83BoundedU16Enabled() ? 16u : 0u);
        if (w83_gpu_mask != 0u) {
            const uint32_t w83g[] = {0x77383367u, w83_gpu_mask};   // ("w83g")
            add(w83g, sizeof w83g);
        }
        const uint32_t w84c_mask = (Shader::W84cCsEpUvec4Enabled() ? 1u : 0u) |
                                   (Shader::W84cCsLoadPrefetchEnabled() ? 2u : 0u) |
                                   (Shader::W84cCsWaveOverlapEnabled() ? 4u : 0u) |
                                   (w84c_hud_quad_batch_on() ? 8u : 0u) |
                                   (Shader::W84cMeshLoopStreamEnabled() ? 16u : 0u);
        if (w84c_mask != 0u) {
            const uint32_t w84c[] = {0x77383463u, w84c_mask};   // ("w84c")
            add(w84c, sizeof w84c);
        }
        const uint32_t w84d_mask = (Shader::W84dBdaVpullQuantEnabled() ? 1u : 0u) |
                                   (Shader::W84dSparseShift6Enabled() ? 2u : 0u);
        if (w84d_mask != 0u) {
            const uint32_t w84d[] = {0x77383464u, w84d_mask};   // ("w84d")
            add(w84d, sizeof w84d);
        }
        if (staged_b) add(&mma_software_staged_b, sizeof mma_software_staged_b);
        // (and the task programs' mesh workgroup cap, the task_mesh_cap setting (RX_VK_TASK_CAP): only when set, so the default keeps one cache)
        if (task_mesh_cap) {
            const uint32_t cap[] = {0x74636170u, task_mesh_cap};   // ("tcap")
            add(cap, sizeof cap);
        }
        add(mma_order_a.data(), sizeof(uint32_t) * mma_order_a.size());
        add(mma_order_b.data(), sizeof(uint32_t) * mma_order_b.size());
        add(mma_order_c.data(), sizeof(uint32_t) * mma_order_c.size());
    }
    {   // (and the two rules translate_into reads from the device policy by themselves: the Great Tree web's inlined loads and
        // the networks left out. Their rule was this file's text, so CLAYSONG_SHADER_STAMP held it; device_policy.h is no
        // file of that stamp, so the values are held here, or a rule changed there would leave the programs made by the old one)
        const uint32_t policy[] = {dev.policy.inline_greattree_web_loads ? 1u : 0u, dev.policy.networks_left_out ? 1u : 0u};
        add(policy, sizeof policy);
    }
    // (and whether a float add is the GPU's own atomic (make_profile): a program made with OpAtomicFAddEXT is no use to a GPU
    // without it, nor one made with RX_VK_NATIVE_FADD=0's loop wanted back once it is native again)
    const uint32_t float_add = prof.support_float32_atomic_add ? 1u : 0u;
    add(&float_add, sizeof float_add);
    // (and which descriptor arrays the GPU indexes nonuniformly (make_profile): a program made with NonUniform on a storage image,
    // image buffer or texture buffer array and that kind's capability is no use to a GPU without the feature, nor one made
    // without them to a GPU that has it. Only when one is missing, so the GPUs that have all three keep one cache)
    if (const uint32_t missing = (prof.support_storage_image_array_nonuniform_indexing ? 0u : 1u) |
                                 (prof.support_uniform_texel_buffer_array_nonuniform_indexing ? 0u : 2u) |
                                 (prof.support_storage_texel_buffer_array_nonuniform_indexing ? 0u : 4u)) {
        const uint32_t no_nonuniform[] = {0x6e6e7561u, missing};   // ("nnua", and which)
        add(no_nonuniform, sizeof no_nonuniform);
    }
    // (and the float modes, 64-bit atomics and subgroup stages the GPU lacks (make_profile): only when one is missing, so the GPUs
    // that have them all keep their caches)
    {
        const Shader::Profile& p = prof;
        // (separate denorm behaviour gates only fp16 denorm modes, which the profile never turns on: not counted. Without native
        // mesh shaders, the fallback translates task and mesh programs with profile_pinned, the compute stage's: not counted)
        const uint32_t task_mesh = (1u << static_cast<uint32_t>(Shader::Stage::Task)) | (1u << static_cast<uint32_t>(Shader::Stage::Mesh));
        const uint32_t all_stages = ((1u << static_cast<uint32_t>(Shader::Stage::Mesh) << 1) - 1) & (dev.mesh_shader ? ~0u : ~task_mesh);
        if (const uint32_t missing = (p.support_fp32_signed_zero_nan_preserve ? 0u : 1u) |
                                     (p.support_fp16_signed_zero_nan_preserve ? 0u : 2u) | (p.support_fp32_denorm_preserve ? 0u : 4u) |
                                     (p.support_fp32_denorm_flush ? 0u : 8u) |
                                     (p.support_int64_atomics ? 0u : 32u) |
                                     ((p.supported_subgroup_stages & all_stages) == all_stages ? 0u : 64u) |
                                     (p.support_explicit_workgroup_layout ? 128u : 0u) |
                                     (p.support_workgroup_layout_8bit_access ? 256u : 0u) |
                                     (p.support_workgroup_layout_16bit_access ? 512u : 0u) |
                                     1024u | 2048u | 4096u) {
            const uint32_t no_caps[] = {0x6e636170u, missing, p.supported_subgroup_stages};   // ("ncap", and which)
            add(no_caps, sizeof no_caps);
        }
    }
    if (Shader::Backend::SPIRV::W83CompactUnlockEnabled()) {
        const uint32_t w83f[] = {0x77383366u, 1u};   // ("w83f": W83-FB-1 compact unlock / SPIR-V counter gate)
        add(w83f, sizeof w83f);
    }
    const uint32_t w84_main_mask =
        (Shader::Backend::SPIRV::W84EarlyPreambleShieldEnabled() ? 1u : 0u) |
        (Shader::W84SinkAffinitySchedEnabled() ? 2u : 0u) |
        (Shader::Backend::SPIRV::W84BallotFirstCseEnabled() ? 4u : 0u) |
        (Shader::W84CubemapMemoTransientEnabled() ? 8u : 0u);
    if (w84_main_mask != 0u) {
        const uint32_t w84m[] = {0x7738346du, w84_main_mask};   // ("w84m": Wave 84 main/PBR shader knobs)
        add(w84m, sizeof w84m);
    }
    const uint32_t w86_s2_mask =
        (Shader::W86FsPhiSinkHoistEnabled() ? 1u : 0u) |
        (Shader::W86PbrIsamUboEnabled() ? 2u : 0u);
    if (w86_s2_mask != 0u) {
        const uint32_t w86s[] = {0x77383673u, w86_s2_mask};   // ("w86s": Wave 86 Slice 2 PBR/FS shader knobs)
        add(w86s, sizeof w86s);
    }
    const uint32_t w86_s3_mask =
        (Shader::W86SparseSinkStoresEnabled() ? 1u : 0u) |
        (Shader::W86WarpShflNoLoopEnabled() ? 2u : 0u) |
        (Shader::W86MeshDirectPack2Enabled() ? 4u : 0u);
    if (w86_s3_mask != 0u) {
        const uint32_t w86c[] = {0x77383663u, w86_s3_mask};   // ("w86c": Wave 86 Slice 3 CS/Mesh shader knobs)
        add(w86c, sizeof w86c);
    }
    const uint32_t w88_mask =
        (Shader::W88GuardedLoopOptEnabled() ? 1u : 0u) |
        (Shader::W88SafeFp16RelaxedEnabled() ? 2u : 0u) |
        (Shader::W88MeshPack2BurstEnabled() ? 4u : 0u) |
        (Shader::W88CsUniformShflEnabled() ? 8u : 0u);
    if (w88_mask != 0u) {
        const uint32_t w88m[] = {0x7738386du, w88_mask};   // ("w88m": Wave 88 12M Moonshot shader knobs)
        add(w88m, sizeof w88m);
    }
    const uint32_t w89_mask =
        (Shader::W89DepthMdiUnblockEnabled() ? 1u : 0u) |
        (Shader::W89CubemapMemoWakeEnabled() ? 2u : 0u);
    if (w89_mask != 0u) {
        const uint32_t w89s[] = {0x77383973u, w89_mask};   // ("w89s": Wave 89 Sub-12M Finisher shader knobs)
        add(w89s, sizeof w89s);
    }
    const uint32_t w90_mask =
        (Shader::W90MeshPack2FixedEnabled() ? 1u : 0u) |
        (Shader::W90FullscreenFuseEnabled() ? 2u : 0u) |
        (Shader::W90CsUnifWakeEnabled() ? 4u : 0u);
    if (w90_mask != 0u) {
        const uint32_t w90s[] = {0x77393073u, w90_mask};   // ("w90s": Wave 90 Beyond-12M shader knobs)
        add(w90s, sizeof w90s);
    }
    const uint32_t w91_mask =
        (Shader::W91MeshDeadAttrEnabled() ? 1u : 0u) |
        (Shader::W91VsUboWakeEnabled() ? 2u : 0u) |
        (w91_cubemap_memo_on() ? 4u : 0u) |
        (Shader::W91MeshDeadAttrEnabled() ? 8u : 0u);
    if (w91_mask != 0u) {
        const uint32_t w91s[] = {0x77393173u, w91_mask};   // ("w91s": Wave 91/92 wake shader knobs)
        add(w91s, sizeof w91s);
    }
    const uint32_t w92_mask =
        (Shader::W92CsUboSafeEnabled() ? 1u : 0u);
    if (w92_mask != 0u) {
        const uint32_t w92s[] = {0x77393273u, w92_mask};   // ("w92s": Wave 92 safe CS UBO/uvec4/shfl wake)
        add(w92s, sizeof w92s);
    }
    const uint32_t w93_mask =
        (Shader::W93PbrFp16ExpandEnabled() ? 1u : 0u) |
        (Shader::W93CsPack2Fp16Enabled() ? 2u : 0u);
    if (w93_mask != 0u) {
        const uint32_t w93s[] = {0x77393373u, w93_mask};   // ("w93s": Wave 93 PBR FP16 & CS Pack2/FP16 wakes)
        add(w93s, sizeof w93s);
    }
    const uint32_t w94_mask =
        (Shader::W94VsFmaRelaxEnabled() ? 1u : 0u) |
        (Shader::W94TieredZeroOhEnabled() ? 2u : 0u) |
        (Shader::W94CsFbOptEnabled() ? 4u : 0u);
    if (w94_mask != 0u) {
        const uint32_t w94s[] = {0x77393473u, w94_mask};   // ("w94s": Wave 94 VS FMA relax, tiered zero-OH, CS/FB opt)
        add(w94s, sizeof w94s);
    }
    const uint32_t w95_mask =
        (Shader::W95CubemapMemoExactEnabled() ? 1u : 0u);
    if (w95_mask != 0u) {
        const uint32_t w95s[] = {0x77393573u, w95_mask};   // ("w95s": Wave 95 cubemap memo exact whole_cbuf_mask & dynamic RO SSBO)
        add(w95s, sizeof w95s);
    }
    const uint32_t w96_mask =
        (Shader::W96DepthBdaMdiEnabled() ? 1u : 0u) |
        (Shader::W96CsFp16AtomOptEnabled() ? 2u : 0u) |
        (Shader::W96CsBdaStoresEnabled() ? 4u : 0u) |
        (Shader::W96VsVaryingF16AndMeshEnabled() ? 8u : 0u);
    if (w96_mask != 0u) {
        const uint32_t w96s[] = {0x77393673u, w96_mask};   // ("w96s": Wave 96 Depth BDA-MDI, CS FP16/atom, CS BDA stores, VS varying F16 + Wave64 mesh)
        add(w96s, sizeof w96s);
    }
    const uint32_t w97_mask =
        (Shader::W97FallbackMegaBurstEnabled() ? 1u : 0u) |
        (Shader::W97CsPack2AndPageCseEnabled() ? 2u : 0u) |
        (w97_zpre_tinyfs_mdi_on() ? 4u : 0u);
    if (w97_mask != 0u) {
        const uint32_t w97s[] = {0x77393773u, w97_mask};   // ("w97s": Wave 97 Fallback Mega-Burst Pack2, CS Shared-Mem Pack2 & Page CSE, Z-Prepass Tiny-FS MDI)
        add(w97s, sizeof w97s);
    }
    const uint32_t w98_mask =
        (Shader::W98CubemapF122FixEnabled() ? 1u : 0u) |
        (Shader::W98FpSignSelectUnwrapEnabled() ? 2u : 0u) |
        (Shader::W98CsSsboBoundedFp16Enabled() ? 4u : 0u);
    if (w98_mask != 0u) {
        const uint32_t w98s[] = {0x77393873u, w98_mask};   // ("w98s": Wave 98 Cubemap f122 exact memo, FP sign/select unwrap, CS SSBO bounded FP16)
        add(w98s, sizeof w98s);
    }
    const uint32_t w99_mask =
        (Shader::W99SmartNanGuardEnabled() ? 1u : 0u) |
        (Shader::W99MeshFallbackOptEnabled() ? 2u : 0u) |
        (Shader::W99PageCseExtEnabled() ? 4u : 0u);
    if (w99_mask != 0u) {
        const uint32_t w99s[] = {0x77393973u, w99_mask};   // ("w99s": Wave 99 Smart NaN guard, Mesh fallback opt, Page CSE ext)
        add(w99s, sizeof w99s);
    }
    const uint32_t w100_mask =
        (Shader::W100RoEarlyZEnabled() ? 1u : 0u) |
        (Shader::W82MeshAosVtxEnabled() ? 2u : 0u);
    {
        const uint32_t w100s[] = {0x77313030u, w100_mask};   // ("w100s": Wave 100 RO Early-Z + W82MeshAosVtx decoupling)
        add(w100s, sizeof w100s);
    }
    // (RX_VK_GP_, not RX_VK_GP: that took RX_VK_GPL with it, which changes no translation, and switching the stage libraries on
    // threw the whole program cache away. What the libraries are good for is the prepare's second stamp, vk_draw.cpp warmed_stamp)
    // (and every other switch the translation reads: the storage buffer pass's (RX_VK_ALL_GLOBAL_PROGS) and the miss log's
    // buffer and block counters (RX_VK_MISS_LOG, RX_VK_BLOCK_PROBE): without them a switch did nothing for the programs
    // already cached. tests/test_program_stamp_knobs.py checks the translator's switches against this list)
    // (not a name that is no longer a switch (switches.def's GONE rows: nothing reads it), though it begins as a family
    // here does: a run that still sets one keeps the cache of a run that does not)
    // E2: Canonical sorted hash of resolved boolean/integer/string values for every translator-affecting switch.
    // Replaces raw _environ text hashing so cache_key() is independent of env variable order, =0/default vs unset,
    // and unrelated or GONE env vars.
    cache_key_canon::hash_resolved_switches(add);
    return h;
}
uint32_t w83_fs_fuse_mode() {
    return Shader::Backend::SPIRV::FsFuseMode();
}
// A rejection depends on the translator, switches and the device's matrix limits.
// Use a new filename so unscoped records from older builds are never read.
static std::string left_out_path() {
    using namespace Shader::Backend::SPIRV;
    uint64_t h = translator_stamp();
    const auto add = [&h](uint64_t v) {
        for (int i = 0; i < 8; i++, v >>= 8) h = (h ^ (v & 255)) * 1099511628211ull;
    };
    add(dev.props.vendorID), add(dev.props.deviceID), add(dev.props.driverVersion);
    add(mma_wmma16_full_subgroups), add(mma_wmma16_max_subgroups), add(mma_wmma16_shared_limit);
    const auto& p = profile();
    add(p.support_explicit_workgroup_layout), add(p.support_workgroup_layout_8bit_access), add(p.support_workgroup_layout_16bit_access);
    char name[64];
    snprintf(name, sizeof name, "claysong_left_out_%016llx.bin", (unsigned long long)h);
    return cache_path(name);
}

namespace {

std::atomic<int64_t> st_depth_only_fs_dropped{0};
std::atomic<int64_t> st_depth_only_fs_color_stripped{0};
std::atomic<int64_t> st_w82_shadow_dead_tex_pruned{0};

void prune_dead_descriptors_post_dce(Shader::IR::Program& prog) {
    if (!w82_shadow_strip_info_on()) return;
    auto& info = prog.info;
    const size_t n_tex = info.texture_descriptors.size();
    std::vector<bool> live_tex(n_tex, false);
    bool can_prune_cbuf = !info.uses_cbuf_indirect;
    uint32_t live_cbuf_mask = 0;

    auto is_tex_op = [](Shader::IR::Opcode op) -> bool {
        switch (op) {
        case Shader::IR::Opcode::ImageSampleImplicitLod:
        case Shader::IR::Opcode::ImageSampleExplicitLod:
        case Shader::IR::Opcode::ImageSampleDrefImplicitLod:
        case Shader::IR::Opcode::ImageSampleDrefExplicitLod:
        case Shader::IR::Opcode::ImageGather:
        case Shader::IR::Opcode::ImageGatherDref:
        case Shader::IR::Opcode::ImageFetch:
        case Shader::IR::Opcode::ImageQueryDimensions:
        case Shader::IR::Opcode::ImageQueryLod:
        case Shader::IR::Opcode::ImageGradient:
            return true;
        default:
            return false;
        }
    };

    for (const Shader::IR::Block* block : prog.blocks) {
        for (const Shader::IR::Inst& inst : *block) {
            const auto op = inst.GetOpcode();
            if (is_tex_op(op)) {
                const auto ti = inst.Flags<Shader::IR::TextureInstInfo>();
                if (ti.type != Shader::TextureType::Buffer && ti.descriptor_index < n_tex) {
                    live_tex[ti.descriptor_index] = true;
                }
                continue;
            }
            if (can_prune_cbuf) {
                switch (op) {
                case Shader::IR::Opcode::GetCbufU8:
                case Shader::IR::Opcode::GetCbufS8:
                case Shader::IR::Opcode::GetCbufU16:
                case Shader::IR::Opcode::GetCbufS16:
                case Shader::IR::Opcode::GetCbufU32:
                case Shader::IR::Opcode::GetCbufF32:
                case Shader::IR::Opcode::GetCbufU32x2:
                case Shader::IR::Opcode::GetCbufU32x4: {
                    const auto vidx = inst.Arg(0).Resolve();
                    if (!vidx.IsImmediate() || vidx.U32() >= Shader::Info::MAX_CBUFS) {
                        can_prune_cbuf = false;
                    } else {
                        live_cbuf_mask |= (1u << vidx.U32());
                    }
                    break;
                }
                default:
                    break;
                }
            }
        }
    }

    if (n_tex > 0) {
        std::vector<uint32_t> old_to_new(n_tex, UINT32_MAX);
        Shader::TextureDescriptors kept;
        uint64_t new_implicit_lod_mask = 0;
        for (size_t i = 0; i < n_tex; ++i) {
            if (!live_tex[i]) continue;
            const uint32_t ni = static_cast<uint32_t>(kept.size());
            old_to_new[i] = ni;
            kept.push_back(info.texture_descriptors[i]);
            if (i < 64u && ni < 64u && ((info.implicit_lod_tex_mask >> i) & 1ull)) {
                new_implicit_lod_mask |= (1ull << ni);
            }
        }
        if (kept.size() < n_tex) {
            const int64_t pruned = static_cast<int64_t>(n_tex - kept.size());
            info.texture_descriptors = std::move(kept);
            info.implicit_lod_tex_mask = new_implicit_lod_mask;
            for (Shader::IR::Block* block : prog.blocks) {
                for (Shader::IR::Inst& inst : *block) {
                    if (!is_tex_op(inst.GetOpcode())) continue;
                    auto ti = inst.Flags<Shader::IR::TextureInstInfo>();
                    if (ti.type != Shader::TextureType::Buffer && ti.descriptor_index < n_tex &&
                        old_to_new[ti.descriptor_index] != UINT32_MAX) {
                        ti.descriptor_index.Assign(old_to_new[ti.descriptor_index]);
                        inst.SetFlags(ti);
                    }
                }
            }
            st_w82_shadow_dead_tex_pruned.fetch_add(pruned, std::memory_order_relaxed);
        }
    }

    if (can_prune_cbuf) {
        auto keep_cbuf = [&](uint32_t idx) {
            if (idx < Shader::Info::MAX_CBUFS) live_cbuf_mask |= (1u << idx);
        };
        for (const auto& d : info.storage_buffers_descriptors) keep_cbuf(d.cbuf_index);
        for (const auto& d : info.texture_descriptors) {
            keep_cbuf(d.cbuf_index);
            if (d.has_secondary) keep_cbuf(d.secondary_cbuf_index);
        }
        for (const auto& d : info.texture_buffer_descriptors) {
            keep_cbuf(d.cbuf_index);
            if (d.has_secondary) keep_cbuf(d.secondary_cbuf_index);
        }
        for (const auto& d : info.image_descriptors) keep_cbuf(d.cbuf_index);
        for (const auto& d : info.image_buffer_descriptors) keep_cbuf(d.cbuf_index);

        info.constant_buffer_mask &= live_cbuf_mask;
        for (auto it = info.constant_buffer_descriptors.begin(); it != info.constant_buffer_descriptors.end();) {
            if (it->count == 1 && it->index < Shader::Info::MAX_CBUFS && !(live_cbuf_mask & (1u << it->index))) {
                info.constant_buffer_used_sizes[it->index] = 0;
                it = info.constant_buffer_descriptors.erase(it);
            } else {
                ++it;
            }
        }
    }
}

bool fs_has_depth_only_side_effects(const Shader::Info& info) {
    if (info.uses_demote_to_helper_invocation || info.stores_frag_depth ||
        info.stores_sample_mask || info.stores_global_memory) {
        return true;
    }
    for (const auto& d : info.storage_buffers_descriptors)
        if (d.is_written) return true;
    for (const auto& d : info.image_descriptors)
        if (d.is_written) return true;
    for (const auto& d : info.image_buffer_descriptors)
        if (d.is_written) return true;
    return false;
}

bool strip_fs_color_outputs(Shader::IR::Program& prog) {
    bool erased = false;
    for (Shader::IR::Block* block : prog.blocks) {
        for (auto it = block->begin(); it != block->end();) {
            if (it->GetOpcode() == Shader::IR::Opcode::SetFragColor) {
                it->Invalidate();
                it = block->Instructions().erase(it);
                erased = true;
                continue;
            }
            ++it;
        }
    }
    if (!erased) return false;
    prog.info.stores_frag_color.fill(false);
    prog.info.frag_color_components.fill(0);
    Shader::Optimization::IdentityRemovalPass(prog);
    Shader::Optimization::DeadCodeEliminationPass(prog);
    if (!prog.info.loads_indexed_attributes) {
        bool has_indexed_load = false;
        bool live_generics[Shader::IR::NUM_GENERICS * 4]{};
        for (const Shader::IR::Block* block : prog.blocks) {
            for (const Shader::IR::Inst& inst : *block) {
                const auto op = inst.GetOpcode();
                if (op == Shader::IR::Opcode::GetAttributeIndexed) {
                    has_indexed_load = true;
                    break;
                }
                if (op == Shader::IR::Opcode::GetAttribute || op == Shader::IR::Opcode::GetAttributeU32) {
                    const auto attr = inst.Arg(0).Attribute();
                    if (Shader::IR::IsGeneric(attr)) {
                        const size_t idx = static_cast<size_t>(attr) -
                                           static_cast<size_t>(Shader::IR::Attribute::Generic0X);
                        if (idx < Shader::IR::NUM_GENERICS * 4) live_generics[idx] = true;
                    }
                }
            }
            if (has_indexed_load) break;
        }
        if (!has_indexed_load) {
            for (size_t g = 0; g < Shader::IR::NUM_GENERICS; ++g) {
                for (size_t c = 0; c < 4; ++c) {
                    if (!live_generics[g * 4 + c]) {
                        const auto attr = Shader::IR::Attribute::Generic0X + g * 4 + c;
                        prog.info.loads.Set(attr, false);
                    }
                }
            }
        }
    }
    prune_dead_descriptors_post_dce(prog);
    return true;
}

void note_depth_only_strip(bool dropped) {
    const int64_t d = dropped ? (st_depth_only_fs_dropped.fetch_add(1, std::memory_order_relaxed) + 1)
                              : st_depth_only_fs_dropped.load(std::memory_order_relaxed);
    const int64_t s = dropped ? st_depth_only_fs_color_stripped.load(std::memory_order_relaxed)
                              : (st_depth_only_fs_color_stripped.fetch_add(1, std::memory_order_relaxed) + 1);
    const int64_t total = d + s;
    if (total <= 5 || (total % 32) == 0) {
        logf("vk: depth-only strip: fs_dropped=%lld fs_color_stripped=%lld", (long long)d, (long long)s);
    }
}

void ComputePackedVaryings(const Shader::Info& producer_info, const Shader::Info* fs_info,
                           Shader::RuntimeInfo& producer_rt, Shader::RuntimeInfo& frt) {
    if (!vpc_pack_on() || !fs_info) return;
    if (producer_info.stores_indexed_attributes || fs_info->loads_indexed_attributes ||
        producer_rt.xfb_count > 0 || producer_info.passthrough.mask.any() ||
        fs_info->passthrough.mask.any()) {
        return;
    }
    struct ClassGroup {
        uint8_t base_type = 0;
        uint8_t eff_interp = 0;
        bool is_per_prim = false;
        struct Item {
            uint8_t g = 0;
            uint8_t comp_mask = 0;
            uint8_t count = 0;
        };
        std::vector<Item> items;
    };
    uint32_t orig_locs = 0;
    std::vector<ClassGroup> groups;
    for (uint32_t g = 0; g < Shader::IR::NUM_GENERICS; ++g) {
        if (frt.point_coord_generics.test(g)) continue;
        const auto in_type = frt.generic_input_types[g];
        if (in_type == Shader::AttributeType::Disabled) continue;
        uint8_t active_mask = 0;
        for (uint32_t c = 0; c < 4; ++c) {
            const auto attr = Shader::IR::Attribute::Generic0X + g * 4 + c;
            if (producer_info.stores[attr] && fs_info->loads[attr]) {
                active_mask |= (uint8_t)(1u << c);
            }
        }
        if (!active_mask) continue;
        ++orig_locs;
        const bool is_per_prim = frt.per_primitive_generics.test(g);
        const bool is_int = in_type == Shader::AttributeType::SignedInt ||
                            in_type == Shader::AttributeType::UnsignedInt;
        const uint8_t eff_interp = (is_per_prim || is_int)
                                       ? (uint8_t)Shader::Interpolation::Flat
                                       : (uint8_t)fs_info->interpolation[g];
        const uint8_t base_type = (uint8_t)in_type;
        ClassGroup* target = nullptr;
        for (auto& cg : groups) {
            if (cg.base_type == base_type && cg.eff_interp == eff_interp && cg.is_per_prim == is_per_prim) {
                target = &cg;
                break;
            }
        }
        if (!target) {
            groups.push_back({base_type, eff_interp, is_per_prim, {}});
            target = &groups.back();
        }
        target->items.push_back({(uint8_t)g, active_mask, (uint8_t)std::popcount(active_mask)});
    }
    if (orig_locs <= 1) return;

    std::array<Shader::VaryingSlot, 128> slots{};
    uint32_t next_loc = 0;
    for (auto& cg : groups) {
        std::stable_sort(cg.items.begin(), cg.items.end(), [](const auto& a, const auto& b) {
            if (a.count != b.count) return a.count > b.count;
            return a.g < b.g;
        });
        struct Bin {
            uint8_t loc = 0;
            uint8_t used = 0;
        };
        std::vector<Bin> bins;
        for (const auto& it : cg.items) {
            int chosen = -1;
            uint32_t free_total = 0;
            for (size_t b = 0; b < bins.size(); ++b) {
                const uint8_t avail = 4u - bins[b].used;
                free_total += avail;
                if (chosen < 0 && avail >= it.count) {
                    chosen = (int)b;
                    break;
                }
            }
            const bool keep_pair_contiguous =
                Shader::W82TexPrefetchOptEnabled() &&
                cg.base_type == (uint8_t)Shader::AttributeType::Float &&
                cg.eff_interp == (uint8_t)Shader::Interpolation::Smooth &&
                !cg.is_per_prim &&
                (it.comp_mask == 0x3u || it.comp_mask == 0xCu || it.comp_mask == 0x6u);
            if (chosen >= 0) {
                auto& bin = bins[chosen];
                for (uint32_t c = 0; c < 4; ++c) {
                    if (it.comp_mask & (1u << c)) {
                        slots[it.g * 4u + c] = {bin.loc, bin.used++};
                    }
                }
            } else if (free_total >= it.count && !keep_pair_contiguous) {
                size_t b = 0;
                for (uint32_t c = 0; c < 4; ++c) {
                    if (!(it.comp_mask & (1u << c))) continue;
                    while (b < bins.size() && bins[b].used >= 4) ++b;
                    slots[it.g * 4u + c] = {bins[b].loc, bins[b].used++};
                }
            } else {
                if (next_loc >= 32) return;
                bins.push_back({(uint8_t)next_loc++, 0});
                auto& bin = bins.back();
                for (uint32_t c = 0; c < 4; ++c) {
                    if (it.comp_mask & (1u << c)) {
                        slots[it.g * 4u + c] = {bin.loc, bin.used++};
                    }
                }
            }
        }
    }
    if (next_loc == 0 || next_loc >= orig_locs || next_loc > 32) return;
    producer_rt.pack_varyings = true;
    producer_rt.packed_varyings = slots;
    frt.pack_varyings = true;
    frt.packed_varyings = slots;
}

bool strip_vfd_mesh_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_STRIP_VFD_MESH");
        return !e || atoi(e) != 0;
    }();
    return on;
}

void strip_dead_vs_outputs(Shader::IR::Program& prog, const Shader::Info* fs_info) {
    if (prog.info.stores_indexed_attributes || (fs_info && fs_info->loads_indexed_attributes)) return;
    bool stripped = false;
    for (Shader::IR::Block* block : prog.blocks) {
        for (auto it = block->begin(); it != block->end();) {
            if (it->GetOpcode() == Shader::IR::Opcode::SetAttribute) {
                const auto attr = it->Arg(0).Attribute();
                if (Shader::IR::IsGeneric(attr) && (!fs_info || !fs_info->loads[attr])) {
                    it->Invalidate();
                    it = block->Instructions().erase(it);
                    stripped = true;
                    continue;
                }
            }
            ++it;
        }
    }
    if (!stripped) return;
    for (size_t g = 0; g < Shader::IR::NUM_GENERICS; ++g) {
        for (size_t c = 0; c < 4; ++c) {
            const auto attr = Shader::IR::Attribute::Generic0X + g * 4 + c;
            if (!fs_info || !fs_info->loads[attr]) {
                prog.info.stores.Set(attr, false);
            }
        }
    }
    Shader::Optimization::IdentityRemovalPass(prog);
    Shader::Optimization::DeadCodeEliminationPass(prog);
    if (strip_vfd_mesh_on() && !prog.info.loads_indexed_attributes) {
        bool has_indexed_load = false;
        bool live_generics[Shader::IR::NUM_GENERICS * 4]{};
        for (const Shader::IR::Block* block : prog.blocks) {
            for (const Shader::IR::Inst& inst : *block) {
                const auto op = inst.GetOpcode();
                if (op == Shader::IR::Opcode::GetAttributeIndexed) {
                    has_indexed_load = true;
                    break;
                }
                if (op == Shader::IR::Opcode::GetAttribute || op == Shader::IR::Opcode::GetAttributeU32) {
                    const auto attr = inst.Arg(0).Attribute();
                    if (Shader::IR::IsGeneric(attr)) {
                        const size_t idx = static_cast<size_t>(attr) -
                                           static_cast<size_t>(Shader::IR::Attribute::Generic0X);
                        if (idx < Shader::IR::NUM_GENERICS * 4) live_generics[idx] = true;
                    }
                }
            }
            if (has_indexed_load) break;
        }
        if (!has_indexed_load) {
            for (size_t g = 0; g < Shader::IR::NUM_GENERICS; ++g) {
                for (size_t c = 0; c < 4; ++c) {
                    if (!live_generics[g * 4 + c]) {
                        const auto attr = Shader::IR::Attribute::Generic0X + g * 4 + c;
                        prog.info.loads.Set(attr, false);
                    }
                }
            }
        }
    }
    prune_dead_descriptors_post_dce(prog);
}

void populate_frag_tex_masks(const NvnState& s, const Stage& fs_stage, const Shader::Info& fs_info,
                             uint16_t fs_portable_stage, uint64_t prog_key, int& questions,
                             Shader::RuntimeInfo& frt) {
    const bool want_mip = w75_single_mip_lod_on() && fs_info.implicit_lod_tex_mask != 0;
    const bool want_unorm = Shader::W78BoundedSamF16Enabled();
    if (forced || (!want_mip && !want_unorm)) return;
    if (answers_in) {
        for (const Program::Answer& a : *answers_in) {
            if (!a.image && a.stage == fs_portable_stage && a.desc < 64u) {
                if (want_mip && ((fs_info.implicit_lod_tex_mask >> a.desc) & 1ull) &&
                    (a.type & 0x40u)) {
                    frt.single_mip_exact_tex_mask |= (1ull << a.desc);
                }
                if (want_unorm && (a.type & 0x20u) && a.desc < fs_info.texture_descriptors.size()) {
                    const auto& td = fs_info.texture_descriptors[a.desc];
                    if (!td.is_depth && !td.is_integer && td.count == 1) {
                        frt.bounded_unorm_tex_mask |= (1ull << a.desc);
                    }
                }
            }
        }
        return;
    }
    if (questions_in) return;
    Stage tmp_fs;
    tmp_fs.vk_stage = VK_SHADER_STAGE_FRAGMENT_BIT;
    tmp_fs.nvn_stage = 1;
    tmp_fs.info = fs_info;
    tmp_fs.c1 = fs_stage.c1;
    const auto& tds = fs_info.texture_descriptors;
    for (size_t i = 0; i < tds.size() && i < 64u; ++i) {
        if (tds[i].count != 1) {
            if (want_mip && is_depth_table_single_mip_cand(tmp_fs, i) &&
                handle_table_is_single_mip_exact(s, tmp_fs, tds[i], prog_key)) {
                frt.single_mip_exact_tex_mask |= (1ull << i);
            }
            continue;
        }
        const bool need_mip = want_mip && (((fs_info.implicit_lod_tex_mask >> i) & 1ull) != 0);
        const bool need_unorm = want_unorm && !tds[i].is_depth && !tds[i].is_integer;
        if (!need_mip && !need_unorm) continue;
        const uint32_t h = descriptor_handle(s, tmp_fs, tds[i]);
        if (!h) continue;
        if (need_mip && handle_is_single_mip_exact(h)) {
            frt.single_mip_exact_tex_mask |= (1ull << i);
        }
        if (need_unorm && handle_is_unorm_or_snorm(h)) {
            frt.bounded_unorm_tex_mask |= (1ull << i);
        }
    }
    if ((frt.single_mip_exact_tex_mask || frt.bounded_unorm_tex_mask) && !questions) questions = 1;
}

namespace {

struct ModuleProgram {
    explicit ModuleProgram(uint64_t key) { module_program = key; }
    ~ModuleProgram() { module_program = 0; }
};

// Wave 79 (WILD-3A): statically prove fullscreen-triangle VS blit polarity under Claysong's -vh viewport flip.
// Returns 0 = unknown/ineligible, 1 = identity (+Y -> v=0, y_flip=false), 2 = y-flip (+Y -> v=1, y_flip=true).
uint8_t classify_spd_vs_blit_mode(const Shader::IR::Program& vs, uint8_t uv_attr) {
    if (uv_attr >= 32 || vs.blocks.size() != 1) return 0;
    const auto& info = vs.info;
    if (info.constant_buffer_mask != 0 || info.uses_global_memory || info.stores_global_memory ||
        !info.storage_buffers_descriptors.empty() || !info.texture_descriptors.empty() ||
        !info.image_descriptors.empty() || info.loads_indexed_attributes || info.stores_indexed_attributes)
        return 0;
    const Shader::IR::Attribute uv_x_attr = static_cast<Shader::IR::Attribute>(
        static_cast<uint32_t>(Shader::IR::Attribute::Generic0X) + uv_attr * 4u);
    const Shader::IR::Attribute uv_y_attr = static_cast<Shader::IR::Attribute>(
        static_cast<uint32_t>(Shader::IR::Attribute::Generic0X) + uv_attr * 4u + 1u);

    float nx[3]{}, ny[3]{}, uu[3]{}, vv[3]{};
    for (uint32_t vid = 0; vid < 3; ++vid) {
        std::unordered_map<const Shader::IR::Inst*, uint32_t> vals;
        auto get_u32 = [&](const Shader::IR::Value& v, uint32_t& out) -> bool {
            if (v.IsImmediate()) {
                switch (v.Type()) {
                case Shader::IR::Type::U1: out = v.U1() ? 1u : 0u; return true;
                case Shader::IR::Type::U8: out = v.U8(); return true;
                case Shader::IR::Type::U16: out = v.U16(); return true;
                case Shader::IR::Type::U32: out = v.U32(); return true;
                case Shader::IR::Type::F32: {
                    const float f = v.F32();
                    std::memcpy(&out, &f, 4);
                    return true;
                }
                default: return false;
                }
            }
            const Shader::IR::Inst* i = v.InstRecursive();
            auto it = vals.find(i);
            if (it == vals.end()) return false;
            out = it->second;
            return true;
        };
        auto get_f32 = [&](const Shader::IR::Value& v, float& out) -> bool {
            uint32_t bits = 0;
            if (!get_u32(v, bits)) return false;
            std::memcpy(&out, &bits, 4);
            return true;
        };
        auto put_f32 = [&](const Shader::IR::Inst* inst, float f) {
            uint32_t bits = 0;
            std::memcpy(&bits, &f, 4);
            vals[inst] = bits;
        };
        float pos[4]{0.0f, 0.0f, 0.0f, 1.0f};
        bool pos_w_set[4]{false, false, false, false};
        float uv[2]{0.0f, 0.0f};
        bool uv_set[2]{false, false};
        for (const Shader::IR::Inst& inst : vs.blocks.front()->Instructions()) {
            using Op = Shader::IR::Opcode;
            switch (inst.GetOpcode()) {
            case Op::Identity:
            case Op::Void:
            case Op::Reference:
            case Op::Prologue:
            case Op::Epilogue:
                break;
            case Op::GetAttributeU32: {
                if (!inst.Arg(0).IsImmediate() || inst.Arg(0).Attribute() != Shader::IR::Attribute::VertexId) return 0;
                vals[&inst] = vid;
                break;
            }
            case Op::GetAttribute: {
                if (!inst.Arg(0).IsImmediate() || inst.Arg(0).Attribute() != Shader::IR::Attribute::VertexId) return 0;
                vals[&inst] = vid;
                break;
            }
            case Op::IAdd32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a + b; break;
            }
            case Op::ISub32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a - b; break;
            }
            case Op::IMul32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a * b; break;
            }
            case Op::ShiftLeftLogical32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = b < 32 ? (a << b) : 0u; break;
            }
            case Op::ShiftRightLogical32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = b < 32 ? (a >> b) : 0u; break;
            }
            case Op::ShiftRightArithmetic32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = b < 32 ? (uint32_t)((int32_t)a >> b) : ((int32_t)a < 0 ? ~0u : 0u); break;
            }
            case Op::BitwiseAnd32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a & b; break;
            }
            case Op::BitwiseOr32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a | b; break;
            }
            case Op::BitwiseXor32: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a ^ b; break;
            }
            case Op::BitFieldUExtract: {
                uint32_t base, off, cnt;
                if (!get_u32(inst.Arg(0), base) || !get_u32(inst.Arg(1), off) || !get_u32(inst.Arg(2), cnt)) return 0;
                if (cnt == 0 || off >= 32) vals[&inst] = 0u;
                else if (cnt >= 32) vals[&inst] = base >> off;
                else vals[&inst] = (base >> off) & ((1u << cnt) - 1u);
                break;
            }
            case Op::BitFieldSExtract: {
                uint32_t base, off, cnt;
                if (!get_u32(inst.Arg(0), base) || !get_u32(inst.Arg(1), off) || !get_u32(inst.Arg(2), cnt)) return 0;
                if (cnt == 0 || off >= 32) vals[&inst] = 0u;
                else if (cnt >= 32) vals[&inst] = (uint32_t)((int32_t)base >> off);
                else vals[&inst] = (uint32_t)((int32_t)(base << (32u - off - cnt)) >> (32u - cnt));
                break;
            }
            case Op::IEqual: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a == b ? 1u : 0u; break;
            }
            case Op::INotEqual: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a != b ? 1u : 0u; break;
            }
            case Op::SLessThan: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = (int32_t)a < (int32_t)b ? 1u : 0u; break;
            }
            case Op::ULessThan: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a < b ? 1u : 0u; break;
            }
            case Op::SGreaterThan: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = (int32_t)a > (int32_t)b ? 1u : 0u; break;
            }
            case Op::UGreaterThan: {
                uint32_t a, b; if (!get_u32(inst.Arg(0), a) || !get_u32(inst.Arg(1), b)) return 0;
                vals[&inst] = a > b ? 1u : 0u; break;
            }
            case Op::SelectU32:
            case Op::SelectF32: {
                uint32_t c, a, b;
                if (!get_u32(inst.Arg(0), c) || !get_u32(inst.Arg(1), a) || !get_u32(inst.Arg(2), b)) return 0;
                vals[&inst] = c ? a : b; break;
            }
            case Op::ConvertF32U32: {
                uint32_t a; if (!get_u32(inst.Arg(0), a)) return 0;
                put_f32(&inst, static_cast<float>(a)); break;
            }
            case Op::ConvertF32S32: {
                uint32_t a; if (!get_u32(inst.Arg(0), a)) return 0;
                put_f32(&inst, static_cast<float>(static_cast<int32_t>(a))); break;
            }
            case Op::FPAdd32: {
                float a, b; if (!get_f32(inst.Arg(0), a) || !get_f32(inst.Arg(1), b)) return 0;
                put_f32(&inst, a + b); break;
            }
            case Op::FPMul32: {
                float a, b; if (!get_f32(inst.Arg(0), a) || !get_f32(inst.Arg(1), b)) return 0;
                put_f32(&inst, a * b); break;
            }
            case Op::FPFma32: {
                float a, b, c;
                if (!get_f32(inst.Arg(0), a) || !get_f32(inst.Arg(1), b) || !get_f32(inst.Arg(2), c)) return 0;
                put_f32(&inst, a * b + c); break;
            }
            case Op::FPNeg32: {
                float a; if (!get_f32(inst.Arg(0), a)) return 0;
                put_f32(&inst, -a); break;
            }
            case Op::FPAbs32: {
                float a; if (!get_f32(inst.Arg(0), a)) return 0;
                put_f32(&inst, std::fabs(a)); break;
            }
            case Op::BitCastU32F32:
            case Op::BitCastF32U32: {
                uint32_t a; if (!get_u32(inst.Arg(0), a)) return 0;
                vals[&inst] = a; break;
            }
            case Op::SetAttribute: {
                if (!inst.Arg(0).IsImmediate()) return 0;
                float val = 0.0f;
                if (!get_f32(inst.Arg(1), val)) return 0;
                const auto attr = inst.Arg(0).Attribute();
                if (attr == Shader::IR::Attribute::PositionX) pos[0] = val, pos_w_set[0] = true;
                else if (attr == Shader::IR::Attribute::PositionY) pos[1] = val, pos_w_set[1] = true;
                else if (attr == Shader::IR::Attribute::PositionZ) pos[2] = val, pos_w_set[2] = true;
                else if (attr == Shader::IR::Attribute::PositionW) pos[3] = val, pos_w_set[3] = true;
                else if (attr == uv_x_attr) uv[0] = val, uv_set[0] = true;
                else if (attr == uv_y_attr) uv[1] = val, uv_set[1] = true;
                break;
            }
            default:
                return 0;
            }
        }
        if (!pos_w_set[0] || !pos_w_set[1] || !uv_set[0] || !uv_set[1] || pos[3] <= 0.0f) return 0;
        nx[vid] = pos[0] / pos[3];
        ny[vid] = pos[1] / pos[3];
        uu[vid] = uv[0];
        vv[vid] = uv[1];
    }
    // Check that triangle (nx, ny) covers all 4 corners of [-1, 1]^2.
    const float area = (nx[1] - nx[0]) * (ny[2] - ny[0]) - (ny[1] - ny[0]) * (nx[2] - nx[0]);
    if (std::fabs(area) < 1e-3f) return 0;
    const float sgn = area > 0.0f ? 1.0f : -1.0f;
    const float corners[4][2] = {{-1.0f, -1.0f}, {1.0f, -1.0f}, {1.0f, 1.0f}, {-1.0f, 1.0f}};
    for (int c = 0; c < 4; ++c) {
        const float cx = corners[c][0], cy = corners[c][1];
        for (int e = 0; e < 3; ++e) {
            const int e2 = (e + 1) % 3;
            const float cr = (nx[e2] - nx[e]) * (cy - ny[e]) - (ny[e2] - ny[e]) * (cx - nx[e]);
            if (cr * sgn < -1e-4f) return 0;
        }
    }
    // Verify u == 0.5 * nx + 0.5 at all 3 vertices, and check v polarity.
    bool ok_id = true, ok_flip = true;
    for (int i = 0; i < 3; ++i) {
        if (std::fabs(uu[i] - (0.5f * nx[i] + 0.5f)) > 1e-4f) return 0;
        if (std::fabs(vv[i] - (-0.5f * ny[i] + 0.5f)) > 1e-4f) ok_id = false;
        if (std::fabs(vv[i] - (0.5f * ny[i] + 0.5f)) > 1e-4f) ok_flip = false;
    }
    if (ok_id) return 1;
    if (ok_flip) return 2;
    return 0;
}

struct ComputeOptScope {
    explicit ComputeOptScope(const NvnState& s, uint64_t prog_key, bool log_flags = false) {
        uint32_t count = 0, end = 0;
        const uint32_t base = compute_ssbo_table(s, &count, &end);
        Shader::Optimization::g_nvn2_compute_ssbo_base = count ? base : 0;   // (no table found: Maxwell's, as before)
        Shader::Optimization::g_nvn2_compute_ssbo_count = count ? count : 16;
        Shader::Optimization::g_nvn2_compute_layout_end = count ? end : 0;
        // (RX_VK_MISS_LOG_PROG=<key prefix>: the miss log for that program only)
        static const char* only = getenv("RX_VK_MISS_LOG_PROG");
        char hex[24];
        snprintf(hex, sizeof hex, "%016llx", (unsigned long long)prog_key);
        Shader::Optimization::g_nvn2_miss_log_this = !only || !strncmp(hex, only, strlen(only));
        // (RX_VK_ALL_GLOBAL_PROGS=<key prefix>[,...], a test: no access of those programs bound to a descriptor)
        bool all_global = false;
        if (const char* ag = getenv("RX_VK_ALL_GLOBAL_PROGS"))
            for (const char* q = ag; *q;) {
                const char* e = strchr(q, ',');
                const size_t len = e ? (size_t)(e - q) : strlen(q);
                if (len && !strncmp(hex, q, len)) all_global = true;
                q = e ? e + 1 : q + len;
            }
        Shader::Optimization::g_all_global_this = all_global;
        if (log_flags && all_global) logf("vk: program %s: every memory access left global (RX_VK_ALL_GLOBAL_PROGS)", hex);
        Shader::Optimization::g_gm_port_this = key_listed(hex, "EDEN_NX2_GM_PORT_PROGS");
        if (log_flags && Shader::Optimization::g_gm_port_this) logf("vk: program %s: the Fritchii tracking (EDEN_NX2_GM_PORT_PROGS)", hex);
    }
    ~ComputeOptScope() {
        Shader::Optimization::g_nvn2_compute_ssbo_base = 0;
        Shader::Optimization::g_nvn2_compute_ssbo_count = 16;
        Shader::Optimization::g_nvn2_compute_layout_end = 0;
        Shader::Optimization::g_all_global_this = false;
        Shader::Optimization::g_gm_port_this = false;
    }
};

std::vector<uint32_t> emit_compute_spirv(Shader::RuntimeInfo& rt, Shader::IR::Program& ir,
                                         Shader::Backend::Bindings& bindings, const std::array<u32, 3>& wg) {
    const Shader::Profile& prof = profile_pinned(uint64_t(wg[0]) * wg[1] * wg[2]);
    const Shader::Profile& pack2_prof = profile_pinned(uint64_t(wg[0]) * 2u * wg[1] * wg[2]);
    rt.cs_pack2_direct = Shader::Backend::SPIRV::CanUseCsPack2Direct(pack2_prof, ir);
    if (rt.cs_pack2_direct && dev.sg64_compute && w93_cs_pack2_fp16_on() &&
        pack2_prof.max_subgroup_size > 64u) {
        Shader::Profile sg64_prof = pack2_prof;
        sg64_prof.max_subgroup_size = 64u;
        return Shader::Backend::SPIRV::EmitSPIRV(sg64_prof, rt, ir, bindings);
    }
    const Shader::Profile& emit_prof = rt.cs_pack2_direct ? pack2_prof : prof;
    return Shader::Backend::SPIRV::EmitSPIRV(emit_prof, rt, ir, bindings);
}

void apply_compute_pack2(Program& p, const Shader::RuntimeInfo& rt, const std::array<u32, 3>& wg) {
    p.cs_pack2_direct = rt.cs_pack2_direct;
    if (p.cs_pack2_direct) {
        p.uses_push = true;
        p.push_stages |= VK_SHADER_STAGE_COMPUTE_BIT;
    }
    p.workgroup = rt.cs_pack2_direct
                      ? (wg[1] > 1u ? std::array<uint32_t, 3>{wg[0], wg[1] * 2u, wg[2]}
                                    : std::array<uint32_t, 3>{wg[0] * 2u, wg[1], wg[2]})
                      : wg;
}

void destroy_program_handles(Program& p) {
    for (Stage& st : p.stages) {
        if (st.module) vkDestroyShaderModule(dev.device, st.module, nullptr), st.module = VK_NULL_HANDLE;
        if (st.module_no_ps) vkDestroyShaderModule(dev.device, st.module_no_ps, nullptr), st.module_no_ps = VK_NULL_HANDLE;
        if (st.module_early_z_ro) vkDestroyShaderModule(dev.device, st.module_early_z_ro, nullptr), st.module_early_z_ro = VK_NULL_HANDLE;
    }
    if (p.mod_unpacked) {
        vkDestroyShaderModule(dev.device, p.mod_unpacked, nullptr);
        p.mod_unpacked = VK_NULL_HANDLE;
    }
    if (const VkPipeline up = p.cp_unpacked.exchange(VK_NULL_HANDLE, std::memory_order_acq_rel)) {
        vkDestroyPipeline(dev.device, up, nullptr);
    }
}

std::mutex cs_unpacked_mu;

} // namespace

void translate_into(Program& p, const NvnState& s, const Code* vsc, const Code* fsc, const Code* csc,
                    const uint8_t color_types[8], bool actor_turf = false) {
    const auto t0 = std::chrono::steady_clock::now();
    QuestionsNoted noted{p};
    ptr_diag_reset();
    ModuleProgram module_for{p.key};
    try {
        // (an allocation refused in the translation fails this program (NewNothrow), rather than wait 5 s in the renderer's
        // new_handler and stop the game: a bad shader can ask for a size no PC has)
        const NewNothrow nothrow;
        if (!forced && left_out_known(p.key)) throw std::runtime_error(network_left_out);
        if (driver_faulted_program(p.key)) throw std::runtime_error("the driver faulted on this program before: not asked of it again");
        Shader::Backend::Bindings bindings{};
        int questions = 0;
        uint64_t baked_single_mip_mask = 0;
        uint64_t baked_bounded_unorm_mask = 0;
        std::vector<std::vector<uint32_t>> kept;   // (each stage's SPIR-V, for the program cache)
        if (csc) {
            Env env{s, *csc, Shader::Stage::Compute};
            ComputeOptScope reset_table{s, p.key, true};
            auto t = translate(env, false);
            questions += env.texture_questions;
            sim_turf_pools(t->program, csc->key, actor_turf);
            Shader::RuntimeInfo rt{};
            dump_ir(p, "compute", t->program);   // (before the SPIR-V: the programs it fails on are the ones to read)
            if (getenv("RX_VK_IR"))
                logf("vk: compute %016llx: workgroup %ux%ux%u, shared memory %u bytes, local memory %u", (unsigned long long)p.key,
                     t->program.workgroup_size[0], t->program.workgroup_size[1], t->program.workgroup_size[2],
                     t->program.shared_memory_size, t->program.local_memory_size);
            // (claysong) The movie upscaler's dozen networks, on a card that cannot run them as the console does: their software matrix multiplies
            // took minutes each for AMD's compiler (the black screen with sound, Claysong issue 26: JaredEzz's analysis) and the movies ran at 10 fps
            // (issues 38, 43). Left out, the last pass becomes a linear upscale of the movie (upscale_stub in vk_draw.cpp): the same picture at 60
            // fps, a little softer. The gameplay TAAU network stays. RX_VK_NETWORK_KEEP=<key prefixes>, "all": every one runs
            if (t->program.info.uses_cooperative_matrix) {
                static const std::string keep = getenv("RX_VK_NETWORK_KEEP") ? getenv("RX_VK_NETWORK_KEEP") : "fd029a317a9a4b94,9dc98871eb7fc101";   // (amd-fix: 9dc98871 resolves the dynamic-resolution scene to 2048x1152; left out, the 3D picture is black under the HUD)
                char hex[24];
                snprintf(hex, sizeof hex, "%016llx", (unsigned long long)p.key);
                bool kept_one = keep == "all";
                for (size_t at = 0; !kept_one && at < keep.size();) {
                    const size_t e = keep.find(',', at);
                    const std::string k = keep.substr(at, e == std::string::npos ? std::string::npos : e - at);
                    kept_one = !k.empty() && !strncmp(hex, k.c_str(), k.size());
                    at = e == std::string::npos ? keep.size() : e + 1;
                }
                // (device_policy.h networks_left_out: every vendor but NVIDIA; and where the multiplies run in software, whoever made the GPU;
                // kept where the WMMA 16x16x16 tiles run them: Wmma16Fits, or EmitSPIRV would compile the software multiply)
                const auto& wg = t->program.workgroup_size;
                if ((!kept_one && (Shader::Backend::SPIRV::mma_software || (dev.policy.networks_left_out && !(Shader::Backend::SPIRV::mma_wmma16 && Shader::Backend::SPIRV::Wmma16Fits(profile_pinned(uint64_t(wg[0]) * wg[1] * wg[2]), t->program))))) || env_on("RX_VK_NO_F16") || !dev.vk12.shaderFloat16)
                    throw std::runtime_error(network_left_out);
            }
            // (pinned to 32 lanes only where 32-lane subgroups cover its workgroup, as its pipeline is: pin_subgroup, pins_32)
            const std::array<u32, 3> wg = t->program.workgroup_size;
            const std::vector<uint32_t> spirv = emit_compute_spirv(rt, t->program, bindings, wg);
            // (EvilOOT) RX_VK_DUMP_SPV=<folder>: the SPIR-V of the programs RX_VK_MISS_LOG_PROG names (all: unset), for spirv-val
            if (const char* dir = getenv("RX_VK_DUMP_SPV"); dir && Shader::Optimization::g_nvn2_miss_log_this) {
                char path[512];
                snprintf(path, sizeof path, "%s/%016llx.spv", dir, (unsigned long long)p.key);
                if (FILE* f = fopen(path, "wb")) fwrite(spirv.data(), 4, spirv.size(), f), fclose(f);
            }
            if (const char* d = getenv("RX_VK_IR")) {   // (the SPIR-V too, for spirv-val)
                char name[64];
                snprintf(name, sizeof name, "spv_%016llx.spv", (unsigned long long)p.key);
                if (strstr(d, name + 4 > name ? name + 4 : name) || true)
                    if (std::string(d).find(std::string(name + 4, 16)) != std::string::npos)
                        if (FILE* f = fopen(name, "wb")) fwrite(spirv.data(), 4, spirv.size(), f), fclose(f);
            }
            Stage st;
            st.nvn_stage = 5;
            st.info = t->program.info;
            st.module = make_module(spirv, p.key);
            kept.push_back(spirv);
            st.reads_grid_c0 = spirv_reads_c0_grid_flag(spirv.data(), spirv.size());
            st.vk_stage = VK_SHADER_STAGE_COMPUTE_BIT;
            st.c1 = csc->c1;
            apply_compute_pack2(p, rt, wg);
            p.shared_memory = t->program.shared_memory_size;
            p.stages.push_back(std::move(st));
        } else {
            Env vs_env{s, *vsc, Shader::Stage::VertexB};
            auto vs = translate(vs_env, true);
            questions += vs_env.texture_questions;
            std::unique_ptr<Translation> fs;
            if (fsc) {
                Env fs_env{s, *fsc, Shader::Stage::Fragment};
                fs = translate(fs_env, true);
                questions += fs_env.texture_questions;
            }
            const bool depth_only = depth_only_strip_on() && is_depth_only_color_types(color_types);
            if (depth_only && fs) {
                if (!fs_has_depth_only_side_effects(fs->program.info)) {
                    fs.reset();
                    note_depth_only_strip(true);
                } else if (strip_fs_color_outputs(fs->program)) {
                    note_depth_only_strip(false);
                }
            }
            if (fs && fs->lens_eye) {   // (the eye's ring narrowed with it: lens_eye_pass.h)
                const char* swirl = nullptr;
                const char* why = Shader::Optimization::LensEyeVertexPass(vs->program, &swirl);
                static std::atomic<int> told{0};
                if (told++ < 4)
                    logf("vk: program %016llx: the Lens of Truth's eye at the picture's shape%s%s%s%s", (unsigned long long)p.key,
                         why ? ", its ring left as the game's: " : ", its ring with it", why ? why : "",
                         why ? "" : swirl ? ", its swirl left as the game's: " : ", its swirl too", why || !swirl ? "" : swirl);
            }
            Shader::RuntimeInfo vrt{};
            Shader::RuntimeInfo frt{};
            if (!vs->program.info.stores[Shader::IR::Attribute::PointSize]) {
                if (!w89_depth_mdi_unblock_on()) {
                    vrt.fixed_state_point_size = 1.0f;
                } else {
                    Shader::GetW89ShaderStats().vs_pointsize_stripped.fetch_add(1, std::memory_order_relaxed);
                }
            }
            // (an attribute the draw leaves unset: build_graphics gives it a stream of (0, 0, 0, 1). It took Disabled here, under the
            // same key)
            for (int i = 0; i < 16; i++) vrt.generic_input_types[i] = attribute_type_of(s.vattr[i]);
            vrt.previous_stage_stores.mask.set();
            vrt.convert_depth_mode = host->depth_minus_w() != 0;
            // Great Tree web: with DontInline, NVIDIA's compiled vertex shader substitutes the grid-origin
            // load result for the grid dimensions in the coordinate clamps. The SPIR-V names the right result.
            // (device_policy.h inline_greattree_web_loads: NVIDIA)
            constexpr uint64_t kDekuWebVertexCode = 0xb449bcdb69b36a8aull;
            vrt.inline_global_128_loads = dev.policy.inline_greattree_web_loads && vsc->key == kDekuWebVertexCode;
            // (the game's Royal Family Tomb water writes clip.xy/clip.w as a noperspective varying. Clipping a
            // vertex with w close to zero then makes AMD interpolate the wrong depth, whose exp2 overflows
            // into the red dotted line. Write it times Position.w and interpolate perspective-correct in
            // the fragment stage, where multiplying by FragCoord.w restores the screen-linear value.)
            // Indexed fragment reads cannot undo that multiply, transform feedback would capture the
            // scaled value, and mesh pipelines keep their existing per-primitive interpolation.
            if (fs && !fs->program.info.loads_indexed_attributes && vrt.xfb_count == 0) {
                for (size_t i = 0; i < fs->program.info.interpolation.size(); ++i) {
                    if (fs->program.info.interpolation[i] == Shader::Interpolation::NoPerspective) {
                        vrt.noperspective_outputs.set(i);
                    }
                }
                frt.scaled_noperspective_inputs = vrt.noperspective_outputs.any();
            }
#ifdef __ANDROID__
            // Strip dead VS generic outputs not read by FS (or all generics in depth-only/shadow passes where fs == nullptr)
            if (vrt.xfb_count == 0) {
                strip_dead_vs_outputs(vs->program, fs ? &fs->program.info : nullptr);
            }
#endif
            if (fs) {
                if (Shader::W79ExactMemoEnabled() && fs->program.info.is_pure_1tap_blit &&
                    fs->program.info.pure_1tap_blit_uv_attr < 32) {
                    vs->program.info.spd_vs_blit_mode =
                        classify_spd_vs_blit_mode(vs->program, fs->program.info.pure_1tap_blit_uv_attr);
                }
                ComputePackedVaryings(vs->program.info, &fs->program.info, vrt, frt);
            }
            Stage v;
            v.nvn_stage = 0;
            const std::vector<uint32_t> vspirv = Shader::Backend::SPIRV::EmitSPIRV(profile_graphics(VK_SHADER_STAGE_VERTEX_BIT), vrt, vs->program, bindings);
            dump_ir(p, "vertex", vs->program);
            {   // (the programs that read the draw's parameters from the driver bank, each once)
                const auto& ld = vs->program.info.loads;
                const bool bi = ld[Shader::IR::Attribute::BaseInstance], bv = ld[Shader::IR::Attribute::BaseVertex],
                           di = ld[Shader::IR::Attribute::DrawID];
                static std::atomic<int> logged{0};
                if ((bi || bv || di) && logged++ < 64)
                    logf("vk: program %016llx reads the draw's%s%s%s", (unsigned long long)p.key, bv ? " base vertex" : "",
                         bi ? " base instance" : "", di ? " draw index" : "");
            }
            v.info = vs->program.info;
            v.module = make_module(vspirv);
            if (nonpoint_strip_ps_on() && !v.info.stores[Shader::IR::Attribute::PointSize]) {
                const std::vector<uint32_t> no_ps = strip_fixed_point_size_spirv(vspirv);
                if (!no_ps.empty()) v.module_no_ps = make_module(no_ps);
            }
            kept.push_back(vspirv);
            v.vk_stage = VK_SHADER_STAGE_VERTEX_BIT;
            v.c1 = vsc->c1;
            p.stages.push_back(std::move(v));
            if (fs) {
                frt.previous_stage_stores = vs->program.info.stores;
                frt.force_early_z = fragment_tests_early(*fsc, fs->program.info);
                const bool w99_nan = Shader::W99SmartNanGuardEnabled();
                frt.color_output_float_mask = 0;
                frt.color_output_ufloat_mask = 0;
                frt.color_output_masks_valid = w99_nan;
                for (int i = 0; i < 8; i++) {
                    const uint8_t raw_ct = color_types[i];
                    const auto ct = static_cast<Shader::AttributeType>(raw_ct & kColorTypeAttrMask);
                    frt.color_output_types[i] = ct == Shader::AttributeType::Disabled ? Shader::AttributeType::Float : ct;
                    if (w99_nan) {
                        if (!(raw_ct & kColorTypeW99Valid) || (raw_ct & kColorTypeW99Float))
                            frt.color_output_float_mask |= (uint8_t)(1u << i);
                        if ((raw_ct & kColorTypeW99Valid) && (raw_ct & kColorTypeW99UFloat))
                            frt.color_output_ufloat_mask |= (uint8_t)(1u << i);
                    }
                }
                if (!depth_only && p.curve && p.curve->find.size() >= 2) {   // (a mod's CURVE hook; before the NaN guard, which then guards it)
                    const program_hooks::Curve& c = *p.curve;
                    Shader::Optimization::CurveSpec spec;
                    spec.fit_a = c.find[0], spec.fit_b = c.find[1];
                    std::memcpy(spec.weights, c.weights, sizeof spec.weights);
                    spec.ops = c.ops.data(), spec.count = (uint32_t)(c.ops.size() / 4);
                    const char* why = Shader::Optimization::CurvePass(fs->program, spec);
                    static std::atomic<int> told{0};
                    if (told++ < 64)
                        logf("vk: program %016llx: curve hook %016llx %s%s", (unsigned long long)p.key, (unsigned long long)c.id,
                             why ? "not applied: " : "applied", why ? why : "");
                }
                // (EmitSetFragColor already applies frag_nan_guard; avoid double NaN guard on non-mesh FS)
                Stage fs_tmp_stage;
                fs_tmp_stage.c1 = fsc->c1;
                populate_frag_tex_masks(s, fs_tmp_stage, fs->program.info, 1u, p.key, questions, frt);
                baked_single_mip_mask = frt.single_mip_exact_tex_mask;
                baked_bounded_unorm_mask = frt.bounded_unorm_tex_mask;
                if (baked_single_mip_mask) {
                    static std::atomic<int> mip_logged{0};
                    if (mip_logged.fetch_add(1, std::memory_order_relaxed) < 8)
                        logf("vk: W75 MAIN-1: prog=%016llx single_mip_exact_tex_mask=0x%llx",
                             (unsigned long long)p.key, (unsigned long long)baked_single_mip_mask);
                }
                const std::vector<uint32_t> fspirv = Shader::Backend::SPIRV::EmitSPIRV(profile_graphics(VK_SHADER_STAGE_FRAGMENT_BIT), frt, fs->program, bindings);
                dump_ir(p, "fragment", fs->program);
                Stage f;
                f.nvn_stage = 1;
                f.info = fs->program.info;
                f.module = make_module(fspirv);
                if (f.module && w75_early_z_ro_on() && !frt.force_early_z && early_fragment_tests_on() &&
                    auto_early_z_on() && fs_can_early_z_ro(f.info)) {
                    const std::vector<uint32_t> ez = inject_early_fragment_tests_spirv(fspirv);
                    if (!ez.empty()) f.module_early_z_ro = make_module(ez);
                }
                kept.push_back(fspirv);
                f.vk_stage = VK_SHADER_STAGE_FRAGMENT_BIT;
                f.c1 = fsc->c1;
                p.stages.push_back(std::move(f));
            }
        }
        for (Stage& st : p.stages) {
            if (!st.module) throw Shader::LogicError("vkCreateShaderModule failed");
            stage_init_effective_cbuf_used(st);
        }
        if (questions || answers_in) {
            BakedFragTexMasksGuard masks_guard(baked_single_mip_mask, baked_bounded_unorm_mask);
            record_answers(p, s);
        }
        const int64_t n_tr = st_translated.fetch_add(1, std::memory_order_relaxed) + 1;
#ifdef __ANDROID__
        if ((n_tr & 7) == 0) shader_android_purge_heap();
#else
        (void)n_tr;
#endif
        ptr_diag_log(p.key, csc ? "compute" : fsc ? "graphics" : "vertex");
        if (seed_capture) *seed_capture = std::move(kept);
        else program_cache_save(p, kept);
    } catch (const std::exception& e) {
        p.failed = true;
        const bool trial = forced && !forced->want.empty();   // (an answer seed_compute tries: it may well not translate)
        if (!trial) st_failed++;
        // (a network left out on purpose is a trace line, counted apart: the dozen of them on every AMD card took the 30 lines a failure gets)
        if (!strcmp(e.what(), network_left_out)) {
            if (!forced) left_out_remember(p.key);
            if (!trial && st_left_out++ < kFailNamed) logf_at(log_trace, "vk: program %016llx not translated: %s", (unsigned long long)p.key, e.what());
        } else if (!trial && st_not_translated++ < kFailNamed) logf("vk: program %016llx not translated: %s", (unsigned long long)p.key, e.what());
    }
    st_translate_ns += std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - t0).count();
    miss_diag::made(p);   // (RX_VK_MISS_ANSWERS)
    p.ready.store(true, std::memory_order_release);
    if (csc) g_cs_peek_gen.fetch_add(1, std::memory_order_release);
}

bool c3_actor_turf_enabled(uint64_t base_key, uint64_t code0) {
    return code0 != 0 && base_key != code0;
}

} // namespace

bool compute_code_snapshot(const NvnState& s, const Program& base, NvnState* s_out,
                           std::shared_ptr<const void>* code_out) {
    if (!s.has_prog || !s_out || !code_out) return false;
    std::lock_guard lk(shader_mu);
    for (const auto& c : codes_of(s)) {
        if (c && !c->header_only && c->stage == 5 && c->ok && (!base.codes[0] || c->key == base.codes[0])) {
            *s_out = s;
            *code_out = c;
            return true;
        }
    }
    return false;
}

bool c3_spec_translate(Program& spec_prog, const NvnState& s_snap,
                       const std::shared_ptr<const void>& code_opaque, const Program& base,
                       const std::pair<uint16_t, uint32_t>* spec_words, size_t spec_count) {
    const SharedCode csc = std::static_pointer_cast<const Code>(code_opaque);
    if (!csc || !csc->ok || !spec_words || !spec_count) return false;
    ModuleProgram module_for{base.key};
    try {
        const NewNothrow nothrow;
        Env env{s_snap, *csc, Shader::Stage::Compute};
        ComputeOptScope reset_table{s_snap, base.key};
        auto t = std::make_unique<Translation>();
        Shader::Maxwell::Flow::CFG cfg{env, t->pools->flow_blocks, env.StartAddress(), false};
        t->program = Shader::Maxwell::TranslateProgram(
            t->pools->insts, t->pools->blocks, env, cfg, host_info(),
            std::span<const std::pair<u16, u32>>(spec_words, spec_count));
        if (c3_actor_turf_enabled(base.key, csc->key)) {
            sim_turf_pools(t->program, csc->key, true);
        }
        if (t->program.info.uses_cooperative_matrix) return false;
        const std::array<u32, 3> wg = t->program.workgroup_size;
        Shader::RuntimeInfo rt{};
        Shader::Backend::Bindings bindings{};
        const std::vector<uint32_t> spirv = emit_compute_spirv(rt, t->program, bindings, wg);
        Stage st;
        st.nvn_stage = 5;
        st.info = t->program.info;
        st.module = make_module(spirv, base.key);
        if (!st.module) return false;
        st.reads_grid_c0 = spirv_reads_c0_grid_flag(spirv.data(), spirv.size());
        st.vk_stage = VK_SHADER_STAGE_COMPUTE_BIT;
        st.c1 = csc->c1;
        stage_init_effective_cbuf_used(st);
        apply_compute_pack2(spec_prog, rt, wg);
        spec_prog.shared_memory = t->program.shared_memory_size;
        spec_prog.stages.clear();
        spec_prog.stages.push_back(std::move(st));
        record_answers(spec_prog, s_snap);
        return true;
    } catch (...) {
        return false;
    }
}

bool cs_pack2_unpacked_prepare(const NvnState& s, const Program& p, VkShaderModule* out_mod) {
    if (out_mod) *out_mod = VK_NULL_HANDLE;
    {
        std::lock_guard lk(cs_unpacked_mu);
        if (p.mod_unpacked != VK_NULL_HANDLE) {
            if (out_mod) *out_mod = p.mod_unpacked;
            return true;
        }
    }
    if (!p.compute || p.failed || !s.has_prog) return false;
    SharedCode csc;
    {
        std::lock_guard lk(shader_mu);
        for (const auto& c : codes_of(s)) {
            if (c && !c->header_only && c->stage == 5 && c->ok && (!p.codes[0] || c->key == p.codes[0])) {
                csc = c;
                break;
            }
        }
    }
    if (!csc || !csc->ok) return false;
    try {
        const NewNothrow nothrow;
        ModuleProgram module_for{p.key};
        ComputeOptScope opt_scope{s, p.key};
        Env env{s, *csc, Shader::Stage::Compute};
        auto t = translate(env, false);
        if (c3_actor_turf_enabled(p.key, csc->key)) {
            sim_turf_pools(t->program, csc->key, true);
        }
        const std::array<u32, 3> wg = t->program.workgroup_size;
        Shader::RuntimeInfo rt{};
        rt.cs_pack2_direct = false;
        Shader::Backend::Bindings bindings{};
        const std::vector<uint32_t> spirv =
            Shader::Backend::SPIRV::EmitSPIRV(profile_pinned(uint64_t(wg[0]) * wg[1] * wg[2]), rt, t->program, bindings);
        const VkShaderModule m = make_module(spirv, p.key);
        if (!m) return false;
        std::lock_guard lk(cs_unpacked_mu);
        if (p.mod_unpacked == VK_NULL_HANDLE) {
            p.mod_unpacked = m;
        } else {
            vkDestroyShaderModule(dev.device, m, nullptr);
        }
        if (out_mod) *out_mod = p.mod_unpacked;
        return p.mod_unpacked != VK_NULL_HANDLE;
    } catch (...) {
        return false;
    }
}

void cs_pack2_unpacked_drop_module(const Program& p) {
    if (!mem_shader_reclaim_on()) return;
    VkShaderModule m = VK_NULL_HANDLE;
    {
        std::lock_guard lk(cs_unpacked_mu);
        m = p.mod_unpacked;
        p.mod_unpacked = VK_NULL_HANDLE;
    }
    if (m != VK_NULL_HANDLE && dev.device && !dev.closing.load(std::memory_order_acquire)) {
        vkDestroyShaderModule(dev.device, m, nullptr);
    }
}

void shader_release_thread_spare_pools() {
    auto& spare = spare_pools();
    if (!spare.empty()) {
        spare.clear();
        spare.shrink_to_fit();
    }
}

void codes_trim_android() {
    if (!mem_shader_reclaim_on()) return;
    const int64_t now_ms = shader_steady_ms();
    std::lock_guard lk(shader_mu);
    for (auto& kv : codes) {
        const auto uit = codes_last_used_ms.find(kv.first);
        if (uit != codes_last_used_ms.end() && now_ms - uit->second < 30000) continue;
        for (SharedCode& c : kv.second) {
            if (!c || c->code.empty() || c->code_trimmed || c.use_count() != 1) continue;
            if (!c->source_sd.control || !c->source_sd.data) continue;
            auto slim = std::make_shared<Code>();
            slim->stage = c->stage;
            slim->key = c->key;
            slim->c1 = c->c1;
            std::memcpy(slim->local, c->local, sizeof slim->local);
            slim->shared_memory = c->shared_memory;
            slim->local_memory = c->local_memory;
            slim->texture_bound = c->texture_bound;
            slim->isbe = c->isbe;
            slim->mesh_threads = c->mesh_threads;
            slim->payload_bytes = c->payload_bytes;
            slim->max_vertices = c->max_vertices;
            slim->max_primitives = c->max_primitives;
            slim->topology = c->topology;
            slim->header_only = c->header_only;
            slim->has_words = c->has_words;
            slim->words = c->words;
            slim->early_fragment_tests = c->early_fragment_tests;
            std::memcpy(slim->sph, c->sph, sizeof slim->sph);
            slim->ok = c->ok;
            slim->why = c->why;
            slim->source_sd = c->source_sd;
            slim->code_trimmed = true;
            c = std::move(slim);
        }
    }
}

int64_t w82_shadow_dead_tex_pruned_count() {
    return st_w82_shadow_dead_tex_pruned.load(std::memory_order_relaxed);
}

std::vector<uint32_t> build_occ_mdi_fs_spirv(uint32_t occ_ssbo_binding) {
    Sirit::Module m(0x00010500U);
    m.AddCapability(spv::Capability::Shader);
    m.AddCapability(spv::Capability::GroupNonUniform);
    m.AddCapability(spv::Capability::GroupNonUniformBallot);
    m.SetMemoryModel(spv::AddressingModel::Logical, spv::MemoryModel::GLSL450);

    const Sirit::Id t_void = m.TypeVoid();
    const Sirit::Id t_bool = m.TypeBool();
    const Sirit::Id t_u32 = m.TypeUInt(32);
    const Sirit::Id t_uvec4 = m.TypeVector(t_u32, 4);
    const Sirit::Id t_bvec4 = m.TypeVector(t_bool, 4);
    const Sirit::Id t_fn = m.TypeFunction(t_void);

    const Sirit::Id p_in_u32 = m.TypePointer(spv::StorageClass::Input, t_u32);
    const Sirit::Id p_in_bool = m.TypePointer(spv::StorageClass::Input, t_bool);
    const Sirit::Id v_in_slot = m.AddGlobalVariable(p_in_u32, spv::StorageClass::Input);
    m.Decorate(v_in_slot, spv::Decoration::Location, 0U);
    m.Decorate(v_in_slot, spv::Decoration::Flat);
    m.Name(v_in_slot, "in_slot");

    const Sirit::Id v_helper = m.AddGlobalVariable(p_in_bool, spv::StorageClass::Input);
    m.Decorate(v_helper, spv::Decoration::BuiltIn, spv::BuiltIn::HelperInvocation);
    m.Name(v_helper, "gl_HelperInvocation");

    const Sirit::Id t_rt_u32 = m.TypeRuntimeArray(t_u32);
    m.Decorate(t_rt_u32, spv::Decoration::ArrayStride, 4U);
    const Sirit::Id t_ssbo_struct = m.TypeStruct(t_rt_u32);
    m.Decorate(t_ssbo_struct, spv::Decoration::Block);
    m.MemberDecorate(t_ssbo_struct, 0U, spv::Decoration::Offset, 0U);
    const Sirit::Id p_ssbo = m.TypePointer(spv::StorageClass::StorageBuffer, t_ssbo_struct);
    const Sirit::Id p_ssbo_u32 = m.TypePointer(spv::StorageClass::StorageBuffer, t_u32);
    const Sirit::Id v_occ = m.AddGlobalVariable(p_ssbo, spv::StorageClass::StorageBuffer);
    m.Decorate(v_occ, spv::Decoration::DescriptorSet, 0U);
    m.Decorate(v_occ, spv::Decoration::Binding, occ_ssbo_binding);
    m.Decorate(v_occ, spv::Decoration::Coherent);
    m.Name(v_occ, "occ_counts_buf");

    const Sirit::Id c_u0 = m.Constant(t_u32, 0U);
    const Sirit::Id c_u1 = m.Constant(t_u32, 1U);
    const Sirit::Id c_sg = m.Constant(t_u32, static_cast<uint32_t>(spv::Scope::Subgroup));
    const Sirit::Id c_dev = m.Constant(t_u32, static_cast<uint32_t>(spv::Scope::Device));
    const Sirit::Id c_sem = m.Constant(t_u32, static_cast<uint32_t>(spv::MemorySemanticsMask::MaskNone));

    const Sirit::Id main_fn = m.OpFunction(t_void, spv::FunctionControlMask::MaskNone, t_fn);
    m.AddEntryPoint(spv::ExecutionModel::Fragment, main_fn, "main", v_in_slot, v_helper, v_occ);
    m.AddExecutionMode(main_fn, spv::ExecutionMode::OriginUpperLeft);
    m.AddExecutionMode(main_fn, spv::ExecutionMode::EarlyFragmentTests);

    const Sirit::Id entry_lbl = m.OpLabel();
    m.AddLabel(entry_lbl);
    const Sirit::Id is_helper = m.OpLoad(t_bool, v_helper);
    const Sirit::Id live = m.OpLogicalNot(t_bool, is_helper);
    const Sirit::Id live_mask = m.OpGroupNonUniformBallot(t_uvec4, c_sg, live);
    const Sirit::Id in_slot = m.OpLoad(t_u32, v_in_slot);
    const Sirit::Id first_slot = m.OpGroupNonUniformBroadcastFirst(t_u32, c_sg, in_slot);
    const Sirit::Id slot_eq = m.OpIEqual(t_bool, in_slot, first_slot);
    const Sirit::Id match_pred = m.OpLogicalAnd(t_bool, live, slot_eq);
    const Sirit::Id match_mask = m.OpGroupNonUniformBallot(t_uvec4, c_sg, match_pred);
    const Sirit::Id eq_v4 = m.OpIEqual(t_bvec4, match_mask, live_mask);
    const Sirit::Id all_match = m.OpAll(t_bool, eq_v4);

    const Sirit::Id uniform_lbl = m.OpLabel();
    const Sirit::Id div_lbl = m.OpLabel();
    const Sirit::Id end_lbl = m.OpLabel();
    m.OpSelectionMerge(end_lbl, spv::SelectionControlMask::MaskNone);
    m.OpBranchConditional(all_match, uniform_lbl, div_lbl);

    m.AddLabel(uniform_lbl);
    const Sirit::Id bc = m.OpBitCount(t_uvec4, live_mask);
    const Sirit::Id bc0 = m.OpCompositeExtract(t_u32, bc, 0U);
    const Sirit::Id bc1 = m.OpCompositeExtract(t_u32, bc, 1U);
    const Sirit::Id bc2 = m.OpCompositeExtract(t_u32, bc, 2U);
    const Sirit::Id bc3 = m.OpCompositeExtract(t_u32, bc, 3U);
    const Sirit::Id cnt = m.OpIAdd(t_u32, m.OpIAdd(t_u32, bc0, bc1), m.OpIAdd(t_u32, bc2, bc3));
    const Sirit::Id nz = m.OpINotEqual(t_bool, cnt, c_u0);
    const Sirit::Id elect = m.OpGroupNonUniformElect(t_bool, c_sg);
    const Sirit::Id do_add = m.OpLogicalAnd(t_bool, nz, elect);
    const Sirit::Id add_lbl = m.OpLabel();
    const Sirit::Id uni_done_lbl = m.OpLabel();
    m.OpSelectionMerge(uni_done_lbl, spv::SelectionControlMask::MaskNone);
    m.OpBranchConditional(do_add, add_lbl, uni_done_lbl);
    m.AddLabel(add_lbl);
    const Sirit::Id ptr_first = m.OpAccessChain(p_ssbo_u32, v_occ, c_u0, first_slot);
    (void)m.OpAtomicIAdd(t_u32, ptr_first, c_dev, c_sem, cnt);
    m.OpBranch(uni_done_lbl);
    m.AddLabel(uni_done_lbl);
    m.OpBranch(end_lbl);

    m.AddLabel(div_lbl);
    const Sirit::Id live_add_lbl = m.OpLabel();
    const Sirit::Id div_done_lbl = m.OpLabel();
    m.OpSelectionMerge(div_done_lbl, spv::SelectionControlMask::MaskNone);
    m.OpBranchConditional(live, live_add_lbl, div_done_lbl);
    m.AddLabel(live_add_lbl);
    const Sirit::Id ptr_in = m.OpAccessChain(p_ssbo_u32, v_occ, c_u0, in_slot);
    (void)m.OpAtomicIAdd(t_u32, ptr_in, c_dev, c_sem, c_u1);
    m.OpBranch(div_done_lbl);
    m.AddLabel(div_done_lbl);
    m.OpBranch(end_lbl);

    m.AddLabel(end_lbl);
    m.OpReturn();
    m.OpFunctionEnd();
    return m.Assemble();
}

std::vector<uint32_t> build_cs_mesh_mdi_pack_spirv() {
    Sirit::Module m(0x00010500U);
    m.AddCapability(spv::Capability::Shader);
    m.SetMemoryModel(spv::AddressingModel::Logical, spv::MemoryModel::GLSL450);

    const Sirit::Id t_void = m.TypeVoid();
    const Sirit::Id t_bool = m.TypeBool();
    const Sirit::Id t_u32 = m.TypeUInt(32);
    const Sirit::Id t_uvec3 = m.TypeVector(t_u32, 3);
    const Sirit::Id t_fn = m.TypeFunction(t_void);

    const Sirit::Id p_in_uvec3 = m.TypePointer(spv::StorageClass::Input, t_uvec3);
    const Sirit::Id v_gid = m.AddGlobalVariable(p_in_uvec3, spv::StorageClass::Input);
    m.Decorate(v_gid, spv::Decoration::BuiltIn, spv::BuiltIn::GlobalInvocationId);

    const Sirit::Id t_rt_u32 = m.TypeRuntimeArray(t_u32);
    m.Decorate(t_rt_u32, spv::Decoration::ArrayStride, 4U);
    const Sirit::Id t_ssbo = m.TypeStruct(t_rt_u32);
    m.Decorate(t_ssbo, spv::Decoration::Block);
    m.MemberDecorate(t_ssbo, 0U, spv::Decoration::Offset, 0U);
    const Sirit::Id p_ssbo = m.TypePointer(spv::StorageClass::StorageBuffer, t_ssbo);
    const Sirit::Id p_ssbo_u32 = m.TypePointer(spv::StorageClass::StorageBuffer, t_u32);

    const Sirit::Id v_arena = m.AddGlobalVariable(p_ssbo, spv::StorageClass::StorageBuffer);
    m.Decorate(v_arena, spv::Decoration::DescriptorSet, 0U);
    m.Decorate(v_arena, spv::Decoration::Binding, 0U);
    m.Decorate(v_arena, spv::Decoration::NonWritable);

    const Sirit::Id v_desc = m.AddGlobalVariable(p_ssbo, spv::StorageClass::StorageBuffer);
    m.Decorate(v_desc, spv::Decoration::DescriptorSet, 0U);
    m.Decorate(v_desc, spv::Decoration::Binding, 1U);
    m.Decorate(v_desc, spv::Decoration::NonWritable);

    const Sirit::Id v_out = m.AddGlobalVariable(p_ssbo, spv::StorageClass::StorageBuffer);
    m.Decorate(v_out, spv::Decoration::DescriptorSet, 0U);
    m.Decorate(v_out, spv::Decoration::Binding, 2U);

    const Sirit::Id t_pc = m.TypeStruct(t_u32, t_u32);
    m.Decorate(t_pc, spv::Decoration::Block);
    m.MemberDecorate(t_pc, 0U, spv::Decoration::Offset, 0U);
    m.MemberDecorate(t_pc, 1U, spv::Decoration::Offset, 4U);
    const Sirit::Id p_pc = m.TypePointer(spv::StorageClass::PushConstant, t_pc);
    const Sirit::Id p_pc_u32 = m.TypePointer(spv::StorageClass::PushConstant, t_u32);
    const Sirit::Id v_pc = m.AddGlobalVariable(p_pc, spv::StorageClass::PushConstant);

    const Sirit::Id c0 = m.Constant(t_u32, 0U);
    const Sirit::Id c1 = m.Constant(t_u32, 1U);
    const Sirit::Id c2 = m.Constant(t_u32, 2U);
    const Sirit::Id c3 = m.Constant(t_u32, 3U);
    const Sirit::Id c4 = m.Constant(t_u32, 4U);
    const Sirit::Id c5 = m.Constant(t_u32, 5U);

    const Sirit::Id main_fn = m.OpFunction(t_void, spv::FunctionControlMask::MaskNone, t_fn);
    m.AddEntryPoint(spv::ExecutionModel::GLCompute, main_fn, "main", v_gid, v_arena, v_desc, v_out, v_pc);
    m.AddExecutionMode(main_fn, spv::ExecutionMode::LocalSize, 64U, 1U, 1U);

    const Sirit::Id entry_lbl = m.OpLabel();
    m.AddLabel(entry_lbl);
    const Sirit::Id gid = m.OpCompositeExtract(t_u32, m.OpLoad(t_uvec3, v_gid), 0U);
    const Sirit::Id count = m.OpLoad(t_u32, m.OpAccessChain(p_pc_u32, v_pc, c0));
    const Sirit::Id in_bounds = m.OpULessThan(t_bool, gid, count);

    const Sirit::Id body_lbl = m.OpLabel();
    const Sirit::Id done_lbl = m.OpLabel();
    m.OpSelectionMerge(done_lbl, spv::SelectionControlMask::MaskNone);
    m.OpBranchConditional(in_bounds, body_lbl, done_lbl);

    m.AddLabel(body_lbl);
    const Sirit::Id out_base_cmd = m.OpLoad(t_u32, m.OpAccessChain(p_pc_u32, v_pc, c1));
    const Sirit::Id d_base = m.OpIMul(t_u32, gid, c4);
    const Sirit::Id slot_w = m.OpLoad(t_u32, m.OpAccessChain(p_ssbo_u32, v_desc, c0, d_base));
    const Sirit::Id idx_add = m.OpLoad(t_u32, m.OpAccessChain(p_ssbo_u32, v_desc, c0, m.OpIAdd(t_u32, d_base, c1)));
    const Sirit::Id vtx_add = m.OpLoad(t_u32, m.OpAccessChain(p_ssbo_u32, v_desc, c0, m.OpIAdd(t_u32, d_base, c2)));
    const Sirit::Id first_inst = m.OpLoad(t_u32, m.OpAccessChain(p_ssbo_u32, v_desc, c0, m.OpIAdd(t_u32, d_base, c3)));

    const Sirit::Id w_ic = m.OpLoad(t_u32, m.OpAccessChain(p_ssbo_u32, v_arena, c0, slot_w));
    const Sirit::Id w_inc = m.OpLoad(t_u32, m.OpAccessChain(p_ssbo_u32, v_arena, c0, m.OpIAdd(t_u32, slot_w, c1)));
    const Sirit::Id w_fi = m.OpIAdd(t_u32, m.OpLoad(t_u32, m.OpAccessChain(p_ssbo_u32, v_arena, c0, m.OpIAdd(t_u32, slot_w, c2))), idx_add);
    const Sirit::Id w_vo = m.OpIAdd(t_u32, m.OpLoad(t_u32, m.OpAccessChain(p_ssbo_u32, v_arena, c0, m.OpIAdd(t_u32, slot_w, c3))), vtx_add);

    const Sirit::Id o_base = m.OpIMul(t_u32, m.OpIAdd(t_u32, out_base_cmd, gid), c5);
    m.OpStore(m.OpAccessChain(p_ssbo_u32, v_out, c0, o_base), w_ic);
    m.OpStore(m.OpAccessChain(p_ssbo_u32, v_out, c0, m.OpIAdd(t_u32, o_base, c1)), w_inc);
    m.OpStore(m.OpAccessChain(p_ssbo_u32, v_out, c0, m.OpIAdd(t_u32, o_base, c2)), w_fi);
    m.OpStore(m.OpAccessChain(p_ssbo_u32, v_out, c0, m.OpIAdd(t_u32, o_base, c3)), w_vo);
    m.OpStore(m.OpAccessChain(p_ssbo_u32, v_out, c0, m.OpIAdd(t_u32, o_base, c4)), first_inst);
    m.OpBranch(done_lbl);

    m.AddLabel(done_lbl);
    m.OpReturn();
    m.OpFunctionEnd();
    return m.Assemble();
}

bool depth_batch_prepare_shader(const NvnState& s, const Program& p, DepthBatchProgram& out, DepthBatchMode mode) {
    const bool color_mode = (mode == DepthBatchMode::Color);
    const bool occ_mode = (mode == DepthBatchMode::OccMdi);
    const bool layered_mode = (mode == DepthBatchMode::LayeredShadow);
    const bool w159_strict_no_fs_recompile = color_mode && s.rt.n == 0 && w159_zpre_alpha_mdi_mode() == 1 && !color_batch_on();
    const bool fs_c4_opt = color_mode && w82_color_mdi_fs_c4_on() && !w159_strict_no_fs_recompile;
    if (p.compute || p.mesh || p.fallback || p.failed || !p.ready.load(std::memory_order_acquire)) return false;
    if (p.stages.empty() || p.stages.size() > 2) return false;
    const Stage& vs0 = p.stages[0];
    if (vs0.vk_stage != VK_SHADER_STAGE_VERTEX_BIT || vs0.nvn_stage != 0) return false;
    if (color_mode) {
        if (p.stages.size() != 2) return false;
        const Stage& fs0 = p.stages[1];
        if (fs0.vk_stage != VK_SHADER_STAGE_FRAGMENT_BIT || fs0.nvn_stage != 1) return false;
        if (fs0.info.stores_global_memory || !fs_no_writable_storage(fs0.info) ||
            fs0.info.loads[Shader::IR::Attribute::BaseInstance] ||
            fs0.info.loads[Shader::IR::Attribute::DrawID]) {
            return false;
        }
    } else if (p.stages.size() == 2) {
        const Stage& fs0 = p.stages[1];
        if (fs0.vk_stage != VK_SHADER_STAGE_FRAGMENT_BIT || fs_has_depth_only_side_effects(fs0.info)) return false;
    }
    const auto& vinfo0 = vs0.info;
    bool vs_has_c4 = false;
    bool vs_has_c5 = false;
    bool vs_has_c6 = false;
    bool vs_has_c3 = false;
    bool fs_has_c4 = false;
    bool fs_has_hud_cbuf = false;
    const bool hud_batch = color_mode && w84c_hud_quad_batch_on() && !w159_strict_no_fs_recompile;
    const bool w89_mdi = w89_depth_mdi_unblock_on() || w91_vs_ubo_wake_on();
    uint32_t orig_vs_binding_count = 0;
    for (const auto& d : vinfo0.constant_buffer_descriptors) {
        if (d.index == 4 && d.count == 1) vs_has_c4 = true;
        if (d.index == 5 && d.count == 1) vs_has_c5 = true;
        if (w89_mdi && d.index == 6 && d.count == 1) vs_has_c6 = true;
        if (hud_batch && d.index == 3 && d.count == 1) vs_has_c3 = true;
        if (color_mode && d.count != 1) return false;
        orig_vs_binding_count += d.count;
    }
    if (color_mode && (fs_c4_opt || hud_batch)) {
        for (const auto& d : p.stages[1].info.constant_buffer_descriptors) {
            if (fs_c4_opt && d.index == 4 && d.count == 1) fs_has_c4 = true;
            if (hud_batch && (d.index == 3 || d.index == 5 || d.index == 6 || d.index == 7) && d.count == 1)
                fs_has_hud_cbuf = true;
        }
    }
    if (!vs_has_c4 && !(w89_mdi && (vs_has_c5 || vs_has_c6)) &&
        !(fs_c4_opt && fs_has_c4) && !(hud_batch && (vs_has_c3 || fs_has_hud_cbuf))) return false;
    if (vinfo0.uses_cbuf_indirect || vinfo0.stores_global_memory ||
        (!color_mode && vinfo0.stores_indexed_attributes) ||
        vinfo0.loads[Shader::IR::Attribute::BaseInstance] || vinfo0.loads[Shader::IR::Attribute::DrawID]) {
        return false;
    }
    if (!vinfo0.texture_descriptors.empty() || !vinfo0.image_descriptors.empty() ||
        !vinfo0.texture_buffer_descriptors.empty() || !vinfo0.image_buffer_descriptors.empty()) {
        return false;
    }
    const bool w82_mdi = w82_mdi_unblock_on();
    const bool split_set1_layout = w84d_color_mdi_set1_on() && Shader::W82SplitTableSet1Enabled() &&
                                   dev.props.limits.maxBoundDescriptorSets >= 2 && p.set1_layout != VK_NULL_HANDLE;
    for (const auto& d : vinfo0.storage_buffers_descriptors) {
        if (d.is_written || d.cbuf_index == 4 || (!w82_mdi && d.count > 1)) return false;
        if (!(split_set1_layout && d.count > 1)) {
            orig_vs_binding_count += (d.count > 1 ? 1u : d.count);
        }
    }
    SharedCode vsc, fsc;
    {
        std::lock_guard lk(shader_mu);
        for (const auto& c : codes_of(s)) {
            if (!c || c->header_only) continue;
            if (c->stage == 0 && (!p.codes[0] || c->key == p.codes[0]) && !vsc) vsc = c;
            if (color_mode && c->stage == 1 && (!p.codes[1] || c->key == p.codes[1]) && !fsc) fsc = c;
        }
    }
    if (!vsc || !vsc->ok) return false;

    struct FsModuleGuard {
        Stage stage{};
        bool owns = false;
        ~FsModuleGuard() {
            if (owns && dev.device && !dev.closing.load(std::memory_order_acquire)) {
                if (stage.module) vkDestroyShaderModule(dev.device, stage.module, nullptr);
                if (stage.module_early_z_ro) vkDestroyShaderModule(dev.device, stage.module_early_z_ro, nullptr);
            }
        }
    } fs_guard;

    try {
        const NewNothrow nothrow;
        Env vs_env{s, *vsc, Shader::Stage::VertexB};
        auto vs = translate(vs_env, true);
        if (!vs || vs_env.texture_questions != 0) return false;

        Shader::RuntimeInfo vrt{};
        if (!vs->program.info.stores[Shader::IR::Attribute::PointSize]) {
            if (!w89_mdi) {
                vrt.fixed_state_point_size = 1.0f;
            } else {
                Shader::GetW89ShaderStats().vs_pointsize_stripped.fetch_add(1, std::memory_order_relaxed);
            }
        }
        for (int i = 0; i < 16; i++) vrt.generic_input_types[i] = attribute_type_of(s.vattr[i]);
        vrt.previous_stage_stores.mask.set();
        vrt.convert_depth_mode = host->depth_minus_w() != 0;
        constexpr uint64_t kDekuWebVertexCode = 0xb449bcdb69b36a8aull;
        vrt.inline_global_128_loads = dev.policy.inline_greattree_web_loads && vsc->key == kDekuWebVertexCode;
        if (vrt.xfb_count != 0) return false;

        if (!color_mode) {
            if (vs->program.info.stores_indexed_attributes) return false;
            bool stripped = false;
            for (Shader::IR::Block* block : vs->program.blocks) {
                for (auto it = block->begin(); it != block->end();) {
                    if (it->GetOpcode() == Shader::IR::Opcode::SetAttributeIndexed) return false;
                    if (it->GetOpcode() == Shader::IR::Opcode::SetAttribute) {
                        const auto attr = it->Arg(0).Attribute();
                        if (Shader::IR::IsGeneric(attr)) {
                            it->Invalidate();
                            it = block->Instructions().erase(it);
                            stripped = true;
                            continue;
                        }
                    }
                    ++it;
                }
            }
            if (stripped) {
                for (size_t g = 0; g < Shader::IR::NUM_GENERICS; ++g) {
                    for (size_t c = 0; c < 4; ++c) {
                        vs->program.info.stores.Set(Shader::IR::Attribute::Generic0X + g * 4 + c, false);
                    }
                }
                Shader::Optimization::IdentityRemovalPass(vs->program);
                Shader::Optimization::DeadCodeEliminationPass(vs->program);
            }
            if (!vs->program.info.loads_indexed_attributes) {
                bool has_indexed_load = false;
                bool live_generics[Shader::IR::NUM_GENERICS * 4]{};
                for (const Shader::IR::Block* block : vs->program.blocks) {
                    for (const Shader::IR::Inst& inst : *block) {
                        const auto op = inst.GetOpcode();
                        if (op == Shader::IR::Opcode::GetAttributeIndexed) {
                            has_indexed_load = true;
                            break;
                        }
                        if (op == Shader::IR::Opcode::GetAttribute || op == Shader::IR::Opcode::GetAttributeU32) {
                            const auto attr = inst.Arg(0).Attribute();
                            if (Shader::IR::IsGeneric(attr)) {
                                const size_t idx = static_cast<size_t>(attr) -
                                                   static_cast<size_t>(Shader::IR::Attribute::Generic0X);
                                if (idx < Shader::IR::NUM_GENERICS * 4) live_generics[idx] = true;
                            }
                        }
                    }
                    if (has_indexed_load) break;
                }
                if (!has_indexed_load) {
                    for (size_t g = 0; g < Shader::IR::NUM_GENERICS; ++g) {
                        for (size_t c = 0; c < 4; ++c) {
                            if (!live_generics[g * 4 + c]) {
                                vs->program.info.loads.Set(Shader::IR::Attribute::Generic0X + g * 4 + c, false);
                            }
                        }
                    }
                }
            }
        } else {
            const Shader::Info& fs_info = p.stages[1].info;
            if (!fs_info.loads_indexed_attributes && vrt.xfb_count == 0) {
                for (size_t i = 0; i < fs_info.interpolation.size(); ++i) {
                    if (fs_info.interpolation[i] == Shader::Interpolation::NoPerspective) {
                        vrt.noperspective_outputs.set(i);
                    }
                }
            }
#ifdef __ANDROID__
            strip_dead_vs_outputs(vs->program, &fs_info);
#endif
            Shader::RuntimeInfo frt_dummy{};
            ComputePackedVaryings(vs->program.info, &fs_info, vrt, frt_dummy);
        }

        std::array<bool, 64> word_used{};
        std::array<bool, 16> vec4_used{};
        std::array<bool, 64> word2_used{};
        std::array<bool, 16> vec4_2_used{};
        bool has_global_or_storage = false;
        std::array<uint32_t, Shader::Info::MAX_CBUFS> live_cbuf_sizes{};
        uint32_t live_cbuf_mask = 0;
        Shader::IR::Type live_cbuf_types{};

        const bool vs_allow_c5 = (fs_c4_opt || w89_mdi) && vs_has_c5 &&
            std::none_of(vs->program.info.storage_buffers_descriptors.begin(),
                         vs->program.info.storage_buffers_descriptors.end(),
                         [](const auto& d) { return d.cbuf_index == 5; }) &&
            std::none_of(vs->program.info.texture_descriptors.begin(),
                         vs->program.info.texture_descriptors.end(),
                         [](const auto& d) { return d.cbuf_index == 5; });
        const bool vs_allow_c6 = w89_mdi && vs_has_c6 &&
            std::none_of(vs->program.info.storage_buffers_descriptors.begin(),
                         vs->program.info.storage_buffers_descriptors.end(),
                         [](const auto& d) { return d.cbuf_index == 6; }) &&
            std::none_of(vs->program.info.texture_descriptors.begin(),
                         vs->program.info.texture_descriptors.end(),
                         [](const auto& d) { return d.cbuf_index == 6; });
        const bool vs_allow_c3 = hud_batch && vs_has_c3 &&
            std::none_of(vs->program.info.storage_buffers_descriptors.begin(),
                         vs->program.info.storage_buffers_descriptors.end(),
                         [](const auto& d) { return d.cbuf_index == 3; }) &&
            std::none_of(vs->program.info.texture_descriptors.begin(),
                         vs->program.info.texture_descriptors.end(),
                         [](const auto& d) { return d.cbuf_index == 3; });
        const int vs_second_cbuf = w159_strict_no_fs_recompile ? -1
                                 : (layered_mode ? 3 : (vs_allow_c5 ? 5 : (vs_allow_c6 ? 6 : (vs_allow_c3 ? 3 : -1))));
        bool vs_c2_non_imm = false;

        for (const Shader::IR::Block* block : vs->program.blocks) {
            for (const Shader::IR::Inst& inst : *block) {
                const auto op = inst.GetOpcode();
                if ((op >= Shader::IR::Opcode::BindlessImageSampleImplicitLod && op <= Shader::IR::Opcode::ImageWrite) ||
                    (op >= Shader::IR::Opcode::BindlessImageAtomicIAdd32 && op <= Shader::IR::Opcode::ImageAtomicExchange32)) {
                    return false;
                }
                if ((op >= Shader::IR::Opcode::WriteGlobalU8 && op <= Shader::IR::Opcode::WriteGlobal128) ||
                    (op >= Shader::IR::Opcode::WriteStorageU8 && op <= Shader::IR::Opcode::WriteStorage128) ||
                    (op >= Shader::IR::Opcode::GlobalAtomicIAdd32 && op <= Shader::IR::Opcode::StorageAtomicMaxF32x2)) {
                    return false;
                }
                if ((op >= Shader::IR::Opcode::LoadGlobalU8 && op <= Shader::IR::Opcode::LoadGlobal128) ||
                    (op >= Shader::IR::Opcode::LoadStorageU8 && op <= Shader::IR::Opcode::LoadStorage128) ||
                    op == Shader::IR::Opcode::StorageBufferLength) {
                    has_global_or_storage = true;
                    continue;
                }
                switch (op) {
                case Shader::IR::Opcode::GetCbufU8:
                case Shader::IR::Opcode::GetCbufS8:
                case Shader::IR::Opcode::GetCbufU16:
                case Shader::IR::Opcode::GetCbufS16:
                case Shader::IR::Opcode::GetCbufU32:
                case Shader::IR::Opcode::GetCbufF32:
                case Shader::IR::Opcode::GetCbufU32x2:
                case Shader::IR::Opcode::GetCbufU32x4: {
                    const auto vidx = inst.Arg(0).Resolve();
                    const auto voff = inst.Arg(1).Resolve();
                    if (!vidx.IsImmediate()) return false;
                    const u32 cbuf_idx = vidx.U32();
                    if (cbuf_idx >= Shader::Info::MAX_CBUFS) return false;
                    u32 elem_bytes = 4;
                    Shader::IR::Type cbuf_t = Shader::IR::Type::U32;
                    switch (op) {
                    case Shader::IR::Opcode::GetCbufU8:
                    case Shader::IR::Opcode::GetCbufS8: elem_bytes = 1; cbuf_t = Shader::IR::Type::U8; break;
                    case Shader::IR::Opcode::GetCbufU16:
                    case Shader::IR::Opcode::GetCbufS16: elem_bytes = 2; cbuf_t = Shader::IR::Type::U16; break;
                    case Shader::IR::Opcode::GetCbufU32: elem_bytes = 4; cbuf_t = Shader::IR::Type::U32; break;
                    case Shader::IR::Opcode::GetCbufF32: elem_bytes = 4; cbuf_t = Shader::IR::Type::F32; break;
                    case Shader::IR::Opcode::GetCbufU32x2: elem_bytes = 8; cbuf_t = Shader::IR::Type::U32x2; break;
                    case Shader::IR::Opcode::GetCbufU32x4: elem_bytes = 16; cbuf_t = Shader::IR::Type::U32x4; break;
                    default: break;
                    }
                    if (cbuf_idx == 4) {
                        if (!voff.IsImmediate()) return false;
                        const u32 byte_off = voff.U32();
                        if (op == Shader::IR::Opcode::GetCbufU32x2) {
                            const u32 w = (byte_off / 8u) * 2u;
                            if (w + 1 >= 64) return false;
                            word_used[w] = word_used[w + 1] = true;
                        } else if (op == Shader::IR::Opcode::GetCbufU32x4) {
                            const u32 w = (byte_off / 16u) * 4u;
                            if (w + 3 >= 64) return false;
                            for (u32 k = 0; k < 4; ++k) word_used[w + k] = true;
                            if ((byte_off & 15u) == 0 && (w / 4u) < 16u) vec4_used[w / 4u] = true;
                        } else {
                            const u32 w = byte_off / 4u;
                            if (w >= 64) return false;
                            word_used[w] = true;
                        }
                    } else if (vs_second_cbuf >= 0 && static_cast<int>(cbuf_idx) == vs_second_cbuf) {
                        if (!voff.IsImmediate()) {
                            vs_c2_non_imm = true;
                        } else {
                            const u32 byte_off = voff.U32();
                            if (op == Shader::IR::Opcode::GetCbufU32x2) {
                                const u32 w = (byte_off / 8u) * 2u;
                                if (w + 1 >= 64) vs_c2_non_imm = true;
                                else word2_used[w] = word2_used[w + 1] = true;
                            } else if (op == Shader::IR::Opcode::GetCbufU32x4) {
                                const u32 w = (byte_off / 16u) * 4u;
                                if (w + 3 >= 64) vs_c2_non_imm = true;
                                else {
                                    for (u32 k = 0; k < 4; ++k) word2_used[w + k] = true;
                                    if ((byte_off & 15u) == 0 && (w / 4u) < 16u) vec4_2_used[w / 4u] = true;
                                }
                            } else {
                                const u32 w = byte_off / 4u;
                                if (w >= 64) vs_c2_non_imm = true;
                                else word2_used[w] = true;
                            }
                        }
                        if (vs_c2_non_imm) {
                            if (layered_mode) return false;
                            live_cbuf_mask |= (1u << cbuf_idx);
                            live_cbuf_types |= cbuf_t;
                            const u32 end_sz = voff.IsImmediate()
                                                   ? ((voff.U32() + elem_bytes + 15u) & ~15u)
                                                   : 0x10'000u;
                            live_cbuf_sizes[cbuf_idx] = std::max(live_cbuf_sizes[cbuf_idx], end_sz);
                        }
                    } else {
                        live_cbuf_mask |= (1u << cbuf_idx);
                        live_cbuf_types |= cbuf_t;
                        const u32 end_sz = voff.IsImmediate()
                                               ? ((voff.U32() + elem_bytes + 15u) & ~15u)
                                               : 0x10'000u;
                        live_cbuf_sizes[cbuf_idx] = std::max(live_cbuf_sizes[cbuf_idx], end_sz);
                    }
                    break;
                }
                default:
                    break;
                }
            }
        }
        const bool vs_any_c2 = !vs_c2_non_imm &&
                               std::any_of(word2_used.begin(), word2_used.end(), [](bool b) { return b; });

        auto& pinfo = vs->program.info;
        if (pinfo.uses_cbuf_indirect || pinfo.stores_global_memory ||
            (!color_mode && pinfo.stores_indexed_attributes) ||
            pinfo.loads[Shader::IR::Attribute::BaseInstance] || pinfo.loads[Shader::IR::Attribute::DrawID]) {
            return false;
        }
        if (!pinfo.texture_descriptors.empty() || !pinfo.image_descriptors.empty() ||
            !pinfo.texture_buffer_descriptors.empty() || !pinfo.image_buffer_descriptors.empty()) {
            return false;
        }
        if (!color_mode && !has_global_or_storage) {
            pinfo.uses_global_memory = false;
            pinfo.stores_global_memory = false;
            pinfo.nvn_buffer_used.reset();
            pinfo.storage_buffers_descriptors.clear();
            pinfo.used_storage_buffer_types = {};
            pinfo.num_global_tables = 0;
            pinfo.global_tables = {};
            pinfo.constant_buffer_descriptors.clear();
            pinfo.constant_buffer_used_sizes.fill(0);
            pinfo.constant_buffer_mask = live_cbuf_mask;
            pinfo.used_constant_buffer_types = live_cbuf_types;
            for (u32 idx = 0; idx < Shader::Info::MAX_CBUFS; ++idx) {
                if (live_cbuf_mask & (1u << idx)) {
                    pinfo.constant_buffer_descriptors.push_back({.index = idx, .count = 1});
                    pinfo.constant_buffer_used_sizes[idx] = live_cbuf_sizes[idx];
                }
            }
        } else {
            const bool allow_pure_sparse_bda =
                w82_mdi && pinfo.uses_global_memory && !pinfo.stores_global_memory;
            if (has_global_or_storage && pinfo.storage_buffers_descriptors.empty() && !allow_pure_sparse_bda) {
                return false;
            }
            for (const auto& d : pinfo.storage_buffers_descriptors) {
                if (d.cbuf_index == 4 || d.is_written || (!w82_mdi && d.count > 1)) return false;
                if (Shader::IsDynRoUboWin(d)) {
                    const uint32_t hp = Shader::DynRoUboWinHandleProg(d);
                    if (hp >= pinfo.handle_programs.size() || pinfo.handle_programs[hp].empty() ||
                        (pinfo.handle_programs[hp][0] & (1u << 4)) != 0u)
                        return false;
                }
            }
        }

        // (W82-MDI-2) When color_mode && fs_c4_opt, inspect/translate FS to see if FS c4/c5 or mat_table should be lowered.
        std::unique_ptr<Translation> fs_tr;
        Shader::RuntimeInfo frt{};
        std::array<bool, 64> fs_c4_used{}, fs_c5_used{}, fs_alt_used_saved{};
        std::array<bool, 16> fs_c4_v4{}, fs_c5_v4{}, fs_alt_v4_saved{};
        bool fs_lower_c4 = false, fs_lower_c5 = false, fs_lower_alt = false, fs_use_mat_table = false;
        int fs_alt_cbuf = -1;
        int8_t spare_loc = -1;
        if (color_mode && (fs_c4_opt || w84c_hud_quad_batch_on()) && fsc && fsc->ok) {
            Env fs_env{s, *fsc, Shader::Stage::Fragment};
            auto fs_cand = translate(fs_env, true);
            if (fs_cand && fs_env.texture_questions == 0 && !fs_cand->program.info.uses_cbuf_indirect &&
                !fs_cand->program.info.stores_global_memory && fs_no_writable_storage(fs_cand->program.info)) {
                // W85-WAKE-4: Generalize HUD 2nd-cbuf lowering to any single dynamic FS bank in {3, 5, 6, 7}.
                std::array<std::array<bool, 64>, 3> fs_hud_used{}; // [0]=c3, [1]=c6, [2]=c7
                std::array<std::array<bool, 16>, 3> fs_hud_v4{};
                constexpr u32 kHudCidx[3] = {3u, 6u, 7u};
                bool c4_ok = true, c5_ok = true;
                bool hud_ok[3] = {hud_batch, hud_batch, hud_batch};
                auto cbuf_bank_safe = [&](u32 b) {
                    return std::none_of(fs_cand->program.info.storage_buffers_descriptors.begin(),
                                        fs_cand->program.info.storage_buffers_descriptors.end(),
                                        [b](const auto& d) { return d.cbuf_index == b; }) &&
                           std::none_of(fs_cand->program.info.texture_descriptors.begin(),
                                        fs_cand->program.info.texture_descriptors.end(),
                                        [b](const auto& d) { return d.cbuf_index == b; });
                };
                if (!cbuf_bank_safe(5u)) c5_ok = false;
                for (int hi = 0; hi < 3; ++hi) {
                    if (hud_ok[hi] && !cbuf_bank_safe(kHudCidx[hi])) hud_ok[hi] = false;
                }
                for (const Shader::IR::Block* block : fs_cand->program.blocks) {
                    for (const Shader::IR::Inst& inst : *block) {
                        const auto op = inst.GetOpcode();
                        switch (op) {
                        case Shader::IR::Opcode::GetCbufU8:
                        case Shader::IR::Opcode::GetCbufS8:
                        case Shader::IR::Opcode::GetCbufU16:
                        case Shader::IR::Opcode::GetCbufS16:
                        case Shader::IR::Opcode::GetCbufU32:
                        case Shader::IR::Opcode::GetCbufF32:
                        case Shader::IR::Opcode::GetCbufU32x2:
                        case Shader::IR::Opcode::GetCbufU32x4: {
                            const auto vidx = inst.Arg(0).Resolve();
                            const auto voff = inst.Arg(1).Resolve();
                            if (!vidx.IsImmediate()) {
                                c4_ok = c5_ok = hud_ok[0] = hud_ok[1] = hud_ok[2] = false;
                                break;
                            }
                            const u32 cidx = vidx.U32();
                            std::array<bool, 64>* w_arr = nullptr;
                            std::array<bool, 16>* v_arr = nullptr;
                            bool* ok_flag = nullptr;
                            if (cidx == 4u) {
                                w_arr = &fs_c4_used; v_arr = &fs_c4_v4; ok_flag = &c4_ok;
                            } else if (cidx == 5u) {
                                w_arr = &fs_c5_used; v_arr = &fs_c5_v4; ok_flag = &c5_ok;
                            } else if (cidx == 3u && hud_ok[0]) {
                                w_arr = &fs_hud_used[0]; v_arr = &fs_hud_v4[0]; ok_flag = &hud_ok[0];
                            } else if (cidx == 6u && hud_ok[1]) {
                                w_arr = &fs_hud_used[1]; v_arr = &fs_hud_v4[1]; ok_flag = &hud_ok[1];
                            } else if (cidx == 7u && hud_ok[2]) {
                                w_arr = &fs_hud_used[2]; v_arr = &fs_hud_v4[2]; ok_flag = &hud_ok[2];
                            } else {
                                break;
                            }
                            if (!voff.IsImmediate()) { *ok_flag = false; break; }
                            const u32 bo = voff.U32();
                            if (op == Shader::IR::Opcode::GetCbufU32x2) {
                                const u32 w = (bo / 8u) * 2u;
                                if (w + 1 >= 64) *ok_flag = false;
                                else (*w_arr)[w] = (*w_arr)[w + 1] = true;
                            } else if (op == Shader::IR::Opcode::GetCbufU32x4) {
                                const u32 w = (bo / 16u) * 4u;
                                if (w + 3 >= 64) *ok_flag = false;
                                else {
                                    for (u32 k = 0; k < 4; ++k) (*w_arr)[w + k] = true;
                                    if ((bo & 15u) == 0 && (w / 4u) < 16u) (*v_arr)[w / 4u] = true;
                                }
                            } else {
                                const u32 w = bo / 4u;
                                if (w >= 64) *ok_flag = false;
                                else (*w_arr)[w] = true;
                            }
                            break;
                        }
                        default:
                            break;
                        }
                    }
                }
                const bool any_fs_c4 = c4_ok && std::any_of(fs_c4_used.begin(), fs_c4_used.end(), [](bool b) { return b; });
                const bool any_fs_c5 = c5_ok && std::any_of(fs_c5_used.begin(), fs_c5_used.end(), [](bool b) { return b; });
                int picked_hud_hi = -1;
                if (!any_fs_c5) {
                    for (int hi = 0; hi < 3; ++hi) {
                        if (hud_ok[hi] && std::any_of(fs_hud_used[hi].begin(), fs_hud_used[hi].end(), [](bool b) { return b; })) {
                            picked_hud_hi = hi;
                            break;
                        }
                    }
                }
                const bool any_fs_alt = (picked_hud_hi >= 0);
                const size_t n_fs_tex = fs_cand->program.info.texture_descriptors.size();
                const bool allow_set1 = w84d_color_mdi_set1_on() && Shader::W82SplitTableSet1Enabled() &&
                                        dev.props.limits.maxBoundDescriptorSets >= 2 && p.set1_layout != VK_NULL_HANDLE;
                const bool all_scalar_tex =
                    !allow_set1 &&
                    n_fs_tex >= 1 && n_fs_tex <= DepthBatchProgram::kMaxMatSlots &&
                    dev.vk12.shaderSampledImageArrayNonUniformIndexing &&
                    std::all_of(fs_cand->program.info.texture_descriptors.begin(),
                                fs_cand->program.info.texture_descriptors.end(),
                                [](const auto& d) { return d.count == 1; }) &&
                    fs_cand->program.info.image_descriptors.empty();
                const bool need_fs_batch_id = any_fs_c4 || any_fs_c5 || any_fs_alt || all_scalar_tex;
                if (need_fs_batch_id || vs_any_c2) {
                    // Find a spare post-vpc_pack Flat uint location < 32
                    frt.previous_stage_stores = vs->program.info.stores;
                    frt.force_early_z = fragment_tests_early(*fsc, fs_cand->program.info);
                    frt.convert_depth_mode = host->depth_minus_w() != 0;
                    for (int i = 0; i < 8; i++) frt.color_output_types[i] = Shader::AttributeType::Float;
                    if (!fs_cand->program.info.loads_indexed_attributes) {
                        for (size_t i = 0; i < fs_cand->program.info.interpolation.size(); ++i) {
                            if (fs_cand->program.info.interpolation[i] == Shader::Interpolation::NoPerspective) {
                                vrt.noperspective_outputs.set(i);
                            }
                        }
                        frt.scaled_noperspective_inputs = vrt.noperspective_outputs.any();
                    }
                    ComputePackedVaryings(vs->program.info, &fs_cand->program.info, vrt, frt);
                    if (need_fs_batch_id) {
                        uint32_t used_locs = 0;
                        if (vrt.pack_varyings) {
                            for (const auto& sl : vrt.packed_varyings) {
                                if (sl.location < 32) used_locs |= (1u << sl.location);
                            }
                        } else {
                            for (uint32_t g = 0; g < 32; ++g) {
                                if (vs->program.info.stores.Generic(g) || fs_cand->program.info.loads.Generic(g)) {
                                    used_locs |= (1u << g);
                                }
                            }
                        }
                        for (int loc = 31; loc >= 0; --loc) {
                            if ((used_locs & (1u << loc)) == 0) {
                                spare_loc = static_cast<int8_t>(loc);
                                break;
                            }
                        }
                        if (spare_loc >= 0) {
                            fs_lower_c4 = any_fs_c4;
                            fs_lower_c5 = any_fs_c5;
                            fs_lower_alt = any_fs_alt;
                            if (fs_lower_alt) {
                                fs_alt_cbuf = (int)kHudCidx[picked_hud_hi];
                                fs_alt_used_saved = fs_hud_used[picked_hud_hi];
                                fs_alt_v4_saved = fs_hud_v4[picked_hud_hi];
                            }
                            fs_use_mat_table = all_scalar_tex;
                            fs_tr = std::move(fs_cand);
                        } else if (vs_any_c2) {
                            fs_tr = std::move(fs_cand);
                        }
                    } else {
                        fs_tr = std::move(fs_cand);
                    }
                }
            }
        }
        if (!vs_has_c4 && !vs_any_c2 && !fs_lower_c4 && !fs_lower_c5 && !fs_lower_alt) return false;

        const bool mdi_opt = w74_mdi_opt_on();
        const uint32_t max_words = (mdi_opt || fs_c4_opt || layered_mode || fs_lower_alt) ? kDepthBatchMaxWords : 16u;
        uint8_t nslots = 0;
        vrt.batch_cbuf_index = vs_has_c4 ? 4 : -1;
        vrt.batch_cbuf2_index = (vs_any_c2 && vs_second_cbuf >= 0) ? static_cast<int8_t>(vs_second_cbuf) : -1;
        vrt.batch_cbuf_word_map.fill(0xFFu);
        vrt.batch_cbuf_u32x4_slot.fill(0xFFu);
        vrt.batch_cbuf2_word_map.fill(0xFFu);
        vrt.batch_cbuf2_u32x4_slot.fill(0xFFu);
        const int fs_second_cbuf = fs_lower_c5 ? 5 : (fs_lower_alt ? fs_alt_cbuf : -1);
        frt.batch_cbuf_index = fs_lower_c4 ? 4 : -1;
        frt.batch_cbuf2_index = (fs_second_cbuf >= 0) ? static_cast<int8_t>(fs_second_cbuf) : -1;
        out.fs_second_cbuf = static_cast<int8_t>(fs_second_cbuf);
        frt.batch_cbuf_word_map.fill(0xFFu);
        frt.batch_cbuf_u32x4_slot.fill(0xFFu);
        frt.batch_cbuf2_word_map.fill(0xFFu);
        frt.batch_cbuf2_u32x4_slot.fill(0xFFu);

        auto assign_cbuf_slots = [&](const std::array<bool, 64>& w_used,
                                     const std::array<bool, 16>& v4_used,
                                     std::array<uint8_t, 64>& w_map,
                                     std::array<uint8_t, 16>& v4_map,
                                     uint8_t src_tag) -> bool {
            if (mdi_opt) {
                for (u32 q = 0; q < 16; ++q) {
                    if (!v4_used[q]) continue;
                    // Align nslots up to next 4-word boundary if needed
                    const uint8_t aligned = static_cast<uint8_t>((nslots + 3u) & ~3u);
                    if (aligned + 4u > max_words) return false;
                    while (nslots < aligned) {
                        out.slot_byte_offsets[nslots] = 0xFFFFu;
                        out.slot_src[nslots] = 0xFFu;
                        ++nslots;
                    }
                    v4_map[q] = static_cast<uint8_t>(nslots >> 2);
                    for (u32 k = 0; k < 4; ++k) {
                        const u32 w = q * 4u + k;
                        w_map[w] = nslots;
                        out.slot_byte_offsets[nslots] = static_cast<uint16_t>(w * 4u);
                        out.slot_src[nslots] = src_tag;
                        ++nslots;
                    }
                }
            }
            for (u32 w = 0; w < 64; ++w) {
                if (!w_used[w] || w_map[w] != 0xFFu) continue;
                if (nslots >= max_words) return false;
                w_map[w] = nslots;
                out.slot_byte_offsets[nslots] = static_cast<uint16_t>(w * 4u);
                out.slot_src[nslots] = src_tag;
                ++nslots;
            }
            return true;
        };

        if (vs_has_c4 && !assign_cbuf_slots(word_used, vec4_used, vrt.batch_cbuf_word_map, vrt.batch_cbuf_u32x4_slot, 0u))
            return false;
        if (vs_any_c2) {
            const uint8_t tag = (vs_second_cbuf == 3) ? 4u : ((vs_second_cbuf == 6) ? 6u : 1u);
            if (!assign_cbuf_slots(word2_used, vec4_2_used, vrt.batch_cbuf2_word_map, vrt.batch_cbuf2_u32x4_slot, tag))
                return false;
            if (vs_second_cbuf == 5) {
                out.uses_c5_vs = true;
                if (w89_mdi && (!color_mode || w91_vs_ubo_wake_on()))
                    w89_stats().vsubo_c5c6_mdi.fetch_add(1, std::memory_order_relaxed);
            }
            if (vs_second_cbuf == 6) {
                out.uses_c6_vs = true;
                if (w89_mdi) w89_stats().vsubo_c5c6_mdi.fetch_add(1, std::memory_order_relaxed);
            }
            if (vs_second_cbuf == 3) out.uses_c3_vs = true;
        }
        if (fs_lower_c4 && !assign_cbuf_slots(fs_c4_used, fs_c4_v4, frt.batch_cbuf_word_map, frt.batch_cbuf_u32x4_slot, 2u))
            return false;
        if (fs_lower_c5) {
            if (!assign_cbuf_slots(fs_c5_used, fs_c5_v4, frt.batch_cbuf2_word_map, frt.batch_cbuf2_u32x4_slot, 3u))
                return false;
            out.uses_c5_fs = true;
        } else if (fs_lower_alt) {
            if (!assign_cbuf_slots(fs_alt_used_saved, fs_alt_v4_saved, frt.batch_cbuf2_word_map, frt.batch_cbuf2_u32x4_slot, 5u))
                return false;
            out.uses_c3_fs = true;
        }
        if (nslots == 0) return false;

        // Reserve auxiliary per-draw slots (occ_slot / mat_id / layer_id) and BDA slots.
        uint8_t total_slots = nslots;
        if (occ_mode) {
            if (total_slots >= max_words) return false;
            out.occ_slot_word = total_slots++;
            vrt.batch_occ_slot = out.occ_slot_word;
            vrt.batch_id_location = 0;
        }
        if (layered_mode) {
            if (total_slots >= max_words) return false;
            out.layer_slot_word = total_slots++;
            vrt.batch_layer_slot = out.layer_slot_word;
        }
        if (fs_use_mat_table) {
            if (total_slots >= max_words) {
                fs_use_mat_table = false;
            } else {
                out.mat_slot_word = total_slots++;
                vrt.batch_mat_slot = out.mat_slot_word;
                frt.batch_mat_table_enabled = true;
            }
        }
        if (color_mode && (fs_lower_c4 || fs_lower_c5 || fs_lower_alt || fs_use_mat_table)) {
            vrt.batch_id_location = spare_loc;
            frt.batch_id_location = spare_loc;
        }
        if (w82_synth_zprepass_on() && (mode == DepthBatchMode::DepthOnly || mode == DepthBatchMode::Color)) {
            vrt.invariant_position = true;
            out.invariant_position = true;
        }

        // (Wave 82 Pillar 3 / W84D-1A/B / Wave 96 P1 / Wave 97 Tiny-FS Z-Prepass MDI) Direct-BDA vertex pulling in DepthBatchProgram (zero OpFunctionCall).
        const bool w97_tinyfs_bda = w97_zpre_tinyfs_mdi_on() && mode == DepthBatchMode::Color &&
                                    p.stages.size() == 2 &&
                                    p.stages[1].info.texture_descriptors.empty() &&
                                    p.stages[1].info.texture_buffer_descriptors.empty() &&
                                    p.stages[1].info.image_descriptors.empty() &&
                                    p.stages[1].info.image_buffer_descriptors.empty() &&
                                    p.stages[1].info.storage_buffers_descriptors.empty() &&
                                    !p.stages[1].info.uses_global_memory;
        const bool w159_alpha_bda = w159_zpre_alpha_mdi_mode() >= 2 && mode == DepthBatchMode::Color &&
                                    s.rt.n == 0 && p.stages.size() == 2 &&
                                    p.stages[1].info.uses_demote_to_helper_invocation &&
                                    p.stages[1].info.texture_descriptors.size() <= 1;
        const bool w96_depth_bda = (w96_depth_bda_mdi_on() &&
                                    (mode == DepthBatchMode::DepthOnly || mode == DepthBatchMode::OccMdi)) ||
                                   w97_tinyfs_bda || w159_alpha_bda;
        if (((w82_mdi && w84d_bda_vpull_fix_on()) || w96_depth_bda) &&
            dev.vk12.bufferDeviceAddress && !pinfo.loads_indexed_attributes) {
            const bool allow_quant = Shader::W84dBdaVpullQuantEnabled() || w96_depth_bda;
            bool used_quant = false;
            uint16_t bda_attr_mask = 0;
            uint16_t bda_stream_mask = 0;
            uint8_t stream_count = 0;
            int8_t stream_to_slot[16];
            std::memset(stream_to_slot, -1, sizeof stream_to_slot);
            std::array<uint8_t, DepthBatchProgram::kMaxBdaStreams> stream_indices{};
            std::array<uint8_t, DepthBatchProgram::kMaxBdaStreams> stream_slots{};
            std::array<uint8_t, 16> req_align{};
            std::array<Shader::RuntimeInfo::BatchVbAttr, 16> bda_attrs{};
            bool bda_ok = true;
            const auto& vs_prof = profile_graphics(VK_SHADER_STAGE_VERTEX_BIT);

            for (uint32_t i = 0; i < 16; ++i) {
                if (!pinfo.loads.Generic(i)) continue;
                if ((int)i >= s.nvattr) { bda_ok = false; break; }
                const nvn_va_st a = *reinterpret_cast<const nvn_va_st*>(&s.vattr[i]);
                if (a.stream >= 15 || s.vstream[a.stream].divisor != 0) { bda_ok = false; break; }
                uint8_t fmt_kind = 0;
                uint32_t elem_bytes = 4u;
                switch (a.fmt) {
                case 0x0A: fmt_kind = 1; elem_bytes = 4u; break; // R32_SFLOAT
                case 0x16: fmt_kind = 2; elem_bytes = 4u; break; // R32G32_SFLOAT
                case 0x22: fmt_kind = 3; elem_bytes = 4u; break; // R32G32B32_SFLOAT
                case 0x2E: fmt_kind = 4; elem_bytes = 4u; break; // R32G32B32A32_SFLOAT
                case 0x11: // R16G16_SFLOAT
                    if (!vs_prof.support_int16 || !vs_prof.support_storage_buffer_16bit) { bda_ok = false; break; }
                    fmt_kind = 5; elem_bytes = 2u; break;
                case 0x29: // R16G16B16A16_SFLOAT
                    if (!vs_prof.support_int16 || !vs_prof.support_storage_buffer_16bit) { bda_ok = false; break; }
                    fmt_kind = 6; elem_bytes = 2u; break;
                // (W84D-1B) Float-producing 4B-aligned quantized formats only; pure UINT/SINT stay on VFD (bda_ok=false).
                case 0x25: case NVN_FORMAT_RGBX8:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 7; elem_bytes = 4u; used_quant = true; break; // R8G8B8A8_UNORM
                case 0x26:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 8; elem_bytes = 4u; used_quant = true; break; // R8G8B8A8_SNORM
                case 0x12:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 9; elem_bytes = 4u; used_quant = true; break; // R16G16_UNORM
                case 0x13:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 10; elem_bytes = 4u; used_quant = true; break; // R16G16_SNORM
                case 0x2A:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 11; elem_bytes = 4u; used_quant = true; break; // R16G16B16A16_UNORM
                case 0x2B:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 12; elem_bytes = 4u; used_quant = true; break; // R16G16B16A16_SNORM
                case NVN_FORMAT_RGB10A2:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 13; elem_bytes = 4u; used_quant = true; break; // A2B10G10R10_UNORM_PACK32
                case NVN_FORMAT_RGB10A2SN:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 14; elem_bytes = 4u; used_quant = true; break; // A2B10G10R10_SNORM_PACK32
                case 0x63:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 15; elem_bytes = 4u; used_quant = true; break; // R8G8B8A8_USCALED
                case 0x64:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 16; elem_bytes = 4u; used_quant = true; break; // R8G8B8A8_SSCALED
                case 0x59:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 17; elem_bytes = 4u; used_quant = true; break; // R16G16_USCALED
                case 0x5A:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 18; elem_bytes = 4u; used_quant = true; break; // R16G16_SSCALED
                case 0x65:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 19; elem_bytes = 4u; used_quant = true; break; // R16G16B16A16_USCALED
                case 0x66:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 20; elem_bytes = 4u; used_quant = true; break; // R16G16B16A16_SSCALED
                case 0x55:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 21; elem_bytes = 4u; used_quant = true; break; // R32_USCALED
                case 0x5B:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 22; elem_bytes = 4u; used_quant = true; break; // R32G32_USCALED
                case 0x61:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 23; elem_bytes = 4u; used_quant = true; break; // R32G32B32_USCALED
                case 0x67:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 24; elem_bytes = 4u; used_quant = true; break; // R32G32B32A32_USCALED
                case 0x56:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 25; elem_bytes = 4u; used_quant = true; break; // R32_SSCALED
                case 0x5C:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 26; elem_bytes = 4u; used_quant = true; break; // R32G32_SSCALED
                case 0x62:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 27; elem_bytes = 4u; used_quant = true; break; // R32G32B32_SSCALED
                case 0x68:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 28; elem_bytes = 4u; used_quant = true; break; // R32G32B32A32_SSCALED
                case NVN_FORMAT_RGB10A2_UI2F:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 29; elem_bytes = 4u; used_quant = true; break; // A2B10G10R10_USCALED_PACK32
                case NVN_FORMAT_RGB10A2_I2F:
                    if (!allow_quant) { bda_ok = false; break; }
                    fmt_kind = 30; elem_bytes = 4u; used_quant = true; break; // A2B10G10R10_SSCALED_PACK32
                default: bda_ok = false; break;
                }
                if (!bda_ok) break;
                const uint32_t attr_off = static_cast<uint32_t>(a.offset & 0x3FFFu);
                const uint32_t stride = s.vstream[a.stream].stride;
                const uint32_t psb_align = std::gcd(elem_bytes, std::gcd(stride, attr_off));
                const uint32_t min_align = (fmt_kind >= 7) ? 4u : 2u;
                if (psb_align < min_align || stride > 0xFFFFu) { bda_ok = false; break; }
                if (stream_to_slot[a.stream] < 0) {
                    if (stream_count >= DepthBatchProgram::kMaxBdaStreams) { bda_ok = false; break; }
                    const uint8_t bda_slot = static_cast<uint8_t>(total_slots + stream_count * 2u);
                    if (static_cast<uint32_t>(bda_slot) + 2u > max_words) { bda_ok = false; break; }
                    stream_to_slot[a.stream] = static_cast<int8_t>(bda_slot);
                    stream_indices[stream_count] = static_cast<uint8_t>(a.stream);
                    stream_slots[stream_count] = bda_slot;
                    ++stream_count;
                    bda_stream_mask |= static_cast<uint16_t>(1u << a.stream);
                }
                req_align[a.stream] = std::max<uint8_t>(req_align[a.stream], static_cast<uint8_t>(psb_align));
                bda_attrs[i].bda_slot = static_cast<uint8_t>(stream_to_slot[a.stream]);
                bda_attrs[i].fmt_kind = fmt_kind;
                bda_attrs[i].psb_align = static_cast<uint8_t>(psb_align);
                bda_attrs[i].attr_offset = static_cast<uint16_t>(attr_off);
                bda_attrs[i].vb_stride = static_cast<uint16_t>(stride);
                bda_attr_mask |= static_cast<uint16_t>(1u << i);
            }
            if (bda_ok && stream_count > 0 && bda_attr_mask != 0) {
                total_slots = static_cast<uint8_t>(total_slots + stream_count * 2u);
                vrt.batch_vb_bda_mask = bda_attr_mask;
                vrt.batch_vb_attrs = bda_attrs;
                out.uses_bda_vpull = true;
                out.bda_attr_mask = bda_attr_mask;
                out.bda_stream_mask = bda_stream_mask;
                out.bda_stream_count = stream_count;
                out.bda_stream_indices = stream_indices;
                out.bda_stream_slots = stream_slots;
                out.bda_req_align = req_align;
                out.bda_nvattr = s.nvattr;
                for (uint32_t i = 0; i < 16; ++i) {
                    out.bda_vattr[i] = s.vattr[i];
                    out.bda_vstream_stride[i] = s.vstream[i].stride;
                }
                if (used_quant) w84d_note_bda_quant_prog();
            }
        }
        const uint32_t stride_words = (total_slots > 32u) ? 64u : ((mdi_opt && total_slots > 16u) ? 32u : 16u);
        vrt.batch_cbuf_stride_words = static_cast<uint8_t>(stride_words);
        frt.batch_cbuf_stride_words = static_cast<uint8_t>(stride_words);
        out.mode = mode;
        out.cbuf_index = 4;
        out.num_slots = nslots;
        out.stride_words = stride_words;
        out.stride_bytes = stride_words * 4u;
        out.uses_occ_mdi = occ_mode;
        out.uses_layered_shadow = layered_mode;
        out.uses_fs_batch_ssbo = color_mode && (fs_lower_c4 || fs_lower_c5 || fs_lower_alt);
        out.uses_mat_table = color_mode && fs_use_mat_table;

        const bool split_set1 = w84d_color_mdi_set1_on() && Shader::W82SplitTableSet1Enabled() &&
                                dev.props.limits.maxBoundDescriptorSets >= 2 && p.set1_layout != VK_NULL_HANDLE;
        Shader::Backend::Bindings bindings{};
        const std::vector<uint32_t> vspirv =
            Shader::Backend::SPIRV::EmitSPIRV(profile_graphics(VK_SHADER_STAGE_VERTEX_BIT), vrt, vs->program, bindings);
        if (Shader::W82SplitTableSet1Enabled() && !split_set1 && bindings.table_unified != 0) return false;
        const bool custom_fs = color_mode && fs_tr && (fs_lower_c4 || fs_lower_c5 || fs_lower_alt || fs_use_mat_table || vs_any_c2);
        if (color_mode && !custom_fs && bindings.unified != orig_vs_binding_count) return false;
        if (bindings.unified == 0) return false;

        const uint32_t ssbo_binding = bindings.unified - 1u;

        if (occ_mode) {
            const uint32_t occ_binding = bindings.unified;
            const std::vector<uint32_t> fspirv = build_occ_mdi_fs_spirv(occ_binding);
            fs_guard.stage = {};
            fs_guard.stage.nvn_stage = 1;
            fs_guard.stage.vk_stage = VK_SHADER_STAGE_FRAGMENT_BIT;
            fs_guard.stage.module = make_module(fspirv, p.key);
            if (!fs_guard.stage.module) return false;
            fs_guard.owns = true;
            out.occ_ssbo_binding = occ_binding;
        } else if (custom_fs) {
            frt.fs_batch_ssbo_binding = ssbo_binding;
            Shader::Backend::Bindings fbindings = bindings;
            const std::vector<uint32_t> fspirv = Shader::Backend::SPIRV::EmitSPIRV(
                profile_graphics(VK_SHADER_STAGE_FRAGMENT_BIT), frt, fs_tr->program, fbindings);
            if (Shader::W82SplitTableSet1Enabled() && (!split_set1 || fs_use_mat_table) && fbindings.table_unified != 0) return false;
            fs_guard.stage = {};
            fs_guard.stage.nvn_stage = 1;
            fs_guard.stage.vk_stage = VK_SHADER_STAGE_FRAGMENT_BIT;
            fs_guard.stage.info = fs_tr->program.info;
            fs_guard.stage.c1 = fsc->c1;
            fs_guard.stage.code_words = fspirv.size();
            for (auto it = fs_guard.stage.info.constant_buffer_descriptors.begin();
                 it != fs_guard.stage.info.constant_buffer_descriptors.end();) {
                if ((fs_lower_c4 && it->index == 4) ||
                    (fs_second_cbuf >= 0 && (int)it->index == fs_second_cbuf)) {
                    it = fs_guard.stage.info.constant_buffer_descriptors.erase(it);
                } else {
                    ++it;
                }
            }
            if (fs_lower_c4) {
                fs_guard.stage.info.constant_buffer_mask &= ~(1u << 4);
                fs_guard.stage.info.constant_buffer_used_sizes[4] = 0;
            }
            if (fs_second_cbuf >= 0 && fs_second_cbuf < 18) {
                fs_guard.stage.info.constant_buffer_mask &= ~(1u << fs_second_cbuf);
                fs_guard.stage.info.constant_buffer_used_sizes[fs_second_cbuf] = 0;
            }
            fs_guard.stage.module = make_module(fspirv, p.key);
            if (!fs_guard.stage.module) return false;
            if (early_fragment_tests_on() && auto_early_z_on() && !frt.force_early_z &&
                fs_can_early_z_ro(fs_guard.stage.info)) {
                Shader::RuntimeInfo frt_ez = frt;
                frt_ez.force_early_z = true;
                Shader::Backend::Bindings fbindings_ez = bindings;
                const std::vector<uint32_t> fspirv_ez = Shader::Backend::SPIRV::EmitSPIRV(
                    profile_graphics(VK_SHADER_STAGE_FRAGMENT_BIT), frt_ez, fs_tr->program, fbindings_ez);
                if (!fspirv_ez.empty()) {
                    fs_guard.stage.module_early_z_ro = make_module(fspirv_ez, p.key);
                }
            }
            stage_init_effective_cbuf_used(fs_guard.stage);
            fs_guard.owns = true;
        } else if (color_mode) {
            if (Shader::W82SplitTableSet1Enabled() && !split_set1 && p.set1_layout != VK_NULL_HANDLE) return false;
            fs_guard.stage = p.stages[1];
            fs_guard.stage.module = VK_NULL_HANDLE;
            fs_guard.stage.module_no_ps = VK_NULL_HANDLE;
            fs_guard.stage.module_early_z_ro = VK_NULL_HANDLE;
            if (program_modules_acquire(p)) {
                if (p.stages[1].module != VK_NULL_HANDLE) {
                    fs_guard.stage.module = p.stages[1].module;
                    fs_guard.stage.module_early_z_ro = p.stages[1].module_early_z_ro;
                }
                program_modules_release(p);
            }
            if (fs_guard.stage.module == VK_NULL_HANDLE) {
                if (!program_cache_remake_module(p, 1, &fs_guard.stage.module, &fs_guard.stage.module_early_z_ro) ||
                    !fs_guard.stage.module) {
                    bool recovered = false;
                    if (w82_mdi && fsc && fsc->ok) {
                        Env fs_env{s, *fsc, Shader::Stage::Fragment};
                        auto fs = translate(fs_env, true);
                        if (fs && fs_env.texture_questions == 0) {
                            Shader::RuntimeInfo vrt_tmp{};
                            Shader::RuntimeInfo frt_rec{};
                            frt_rec.previous_stage_stores = vs->program.info.stores;
                            frt_rec.force_early_z = fragment_tests_early(*fsc, fs->program.info);
                            frt_rec.convert_depth_mode = host->depth_minus_w() != 0;
                            for (int i = 0; i < 8; i++) frt_rec.color_output_types[i] = Shader::AttributeType::Float;
                            if (!fs->program.info.loads_indexed_attributes) {
                                for (size_t i = 0; i < fs->program.info.interpolation.size(); ++i) {
                                    if (fs->program.info.interpolation[i] == Shader::Interpolation::NoPerspective) {
                                        vrt_tmp.noperspective_outputs.set(i);
                                    }
                                }
                                frt_rec.scaled_noperspective_inputs = vrt_tmp.noperspective_outputs.any();
                            }
                            ComputePackedVaryings(vs->program.info, &fs->program.info, vrt_tmp, frt_rec);
                            Shader::Backend::Bindings fbindings = bindings;
                            const std::vector<uint32_t> fspirv = Shader::Backend::SPIRV::EmitSPIRV(
                                profile_graphics(VK_SHADER_STAGE_FRAGMENT_BIT), frt_rec, fs->program, fbindings);
                            fs_guard.stage.module = make_module(fspirv, p.key);
                            if (fs_guard.stage.module != VK_NULL_HANDLE) {
                                fs_guard.stage.info = fs->program.info;
                                fs_guard.stage.c1 = fsc->c1;
                                fs_guard.owns = true;
                                recovered = true;
                            }
                        }
                    }
                    if (!recovered) return false;
                } else {
                    fs_guard.owns = true;
                }
            }
        }

        out.vs_stage = {};
        out.vs_stage.nvn_stage = 0;
        out.vs_stage.vk_stage = VK_SHADER_STAGE_VERTEX_BIT;
        out.vs_stage.info = vs->program.info;
        for (auto it = out.vs_stage.info.constant_buffer_descriptors.begin();
             it != out.vs_stage.info.constant_buffer_descriptors.end();) {
            if ((vs_has_c4 && it->index == 4) ||
                (out.uses_c5_vs && it->index == 5) ||
                (out.uses_c6_vs && it->index == 6) ||
                (out.uses_c3_vs && it->index == 3)) {
                it = out.vs_stage.info.constant_buffer_descriptors.erase(it);
            } else {
                ++it;
            }
        }
        if (vs_has_c4) {
            out.vs_stage.info.constant_buffer_mask &= ~(1u << 4);
            out.vs_stage.info.constant_buffer_used_sizes[4] = 0;
        }
        if (out.uses_c5_vs) {
            out.vs_stage.info.constant_buffer_mask &= ~(1u << 5);
            out.vs_stage.info.constant_buffer_used_sizes[5] = 0;
        }
        if (out.uses_c6_vs) {
            out.vs_stage.info.constant_buffer_mask &= ~(1u << 6);
            out.vs_stage.info.constant_buffer_used_sizes[6] = 0;
        }
        if (out.uses_c3_vs) {
            out.vs_stage.info.constant_buffer_mask &= ~(1u << 3);
            out.vs_stage.info.constant_buffer_used_sizes[3] = 0;
        }
        out.vs_stage.c1 = vsc->c1;
        out.vs_stage.module = make_module(vspirv, p.key);
        if (!out.vs_stage.module) {
            out.vs_stage = {};
            return false;
        }
        if (nonpoint_strip_ps_on() && !out.vs_stage.info.stores[Shader::IR::Attribute::PointSize]) {
            const std::vector<uint32_t> no_ps = strip_fixed_point_size_spirv(vspirv);
            if (!no_ps.empty()) out.vs_stage.module_no_ps = make_module(no_ps, p.key);
        }
        stage_init_effective_cbuf_used(out.vs_stage);
        out.color_mode = color_mode;
        out.vs_binding_count = bindings.unified;
        out.ssbo_binding = ssbo_binding;
        out.uses_push = out.vs_stage.info.uses_render_area || out.vs_stage.info.uses_rescaling_uniform ||
                        out.vs_stage.info.uses_global_memory;
        if (color_mode || occ_mode) {
            out.fs_stage = std::move(fs_guard.stage);
            out.owns_fs_module = fs_guard.owns;
            fs_guard.owns = false;
            out.uses_push = out.uses_push || out.fs_stage.info.uses_render_area ||
                            out.fs_stage.info.uses_rescaling_uniform || out.fs_stage.info.uses_global_memory;
        }
        return true;
    } catch (const std::exception&) {
        if (dev.device && !dev.closing.load(std::memory_order_acquire)) {
            if (out.vs_stage.module) vkDestroyShaderModule(dev.device, out.vs_stage.module, nullptr);
            if (out.vs_stage.module_no_ps) vkDestroyShaderModule(dev.device, out.vs_stage.module_no_ps, nullptr);
        }
        out.vs_stage = {};
        return false;
    }
}

namespace {

/// The mesh registers of an NVN2 task / mesh pair as the Switch 2 driver sets them up (clc597.h SET_MESH_SHADER_A / B,
/// SET_MESH_INIT_SHADER), from their control sections: what Eden's recompiler sizes the stage buffer and outputs by
std::array<u32, 3> mesh_registers_of(const Code* task, const Code& mesh) {
    // (the control section's topology in GL's numbers: 3 triangles; 1 points, not lines. The game's four mesh programs with a 1 (the simulated turf
    // drawn into the 2400 x 2400 shadow map around Hero) write one index byte per primitive, the primitive count = their vertex
    // count, and a point size. Read as lines, each joined vertex 2i to 2i + 1 of its meshlet: a mesh of long thin dark stripes on
    // the ground, the water and Hero around him, on AMD)
    const uint32_t topology = mesh.topology == 3 ? 4 : mesh.topology == 1 ? 0 : mesh.topology;
    const uint32_t lines = task ? (task->payload_bytes + 127) / 128 : 0;
    // (the larger of the two for both: the control section's pair is not always vertices and primitives in that order. The door's
    // says 126 and 64, where its code writes 64 vertices and up to 128 primitives; held to 64, a meshlet's other primitives were
    // never output: holes in models and through the walls of the scene)
    const uint32_t most = std::max(mesh.max_vertices, mesh.max_primitives);
    return {(topology & 0xF) | (std::min(most, 0x100u) << 4) | (std::min(most, 0x100u) << 13),
            std::min(mesh.mesh_threads, 0x3Fu) << 20,
            (task ? std::min(task->mesh_threads, 0x3Fu) : 0) | (std::min(lines, 0x1FFu) << 12) |
                (std::min(lines, 0x1FFu) << 22)};
}

/// The stage whose banks a task / mesh program reads (its control section's stage when it is one of NVN's six)
int bank_stage(const Code& c) {
    return c.stage >= 0 && c.stage < kNvnStages ? c.stage : 0;   // (NVN2: task 6, mesh 7, with their own bindings)
}

void translate_mesh_into(Program& p, const NvnState& s, const Code* task, const Code& mesh, const Code* prim,
                         const Code* fsc, const uint8_t color_types[8], bool actor_turf = false) {
    const auto t0 = std::chrono::steady_clock::now();
    QuestionsNoted noted{p};
    ptr_diag_reset();
    struct ModuleProgram {
        explicit ModuleProgram(uint64_t key) { module_program = key; }
        ~ModuleProgram() { module_program = 0; }
    } module_for{p.key};
    {   // (EvilOOT, RX_VK_MISS_LOG_PROG=<key prefix>: the miss log for that program only)
        static const char* only = getenv("RX_VK_MISS_LOG_PROG");
        char hex[24];
        snprintf(hex, sizeof hex, "%016llx", (unsigned long long)p.key);
        Shader::Optimization::g_nvn2_miss_log_this = !only || !strncmp(hex, only, strlen(only));
    }
    try {
        // (an allocation refused in the translation fails this program (NewNothrow), rather than wait 5 s in the renderer's
        // new_handler and stop the game: a bad shader can ask for a size no PC has)
        const NewNothrow nothrow;
        Shader::Backend::Bindings bindings{};
        Shader::Backend::Bindings cs_bindings{};
        Shader::Backend::Bindings gfx_bindings{};
        std::vector<std::vector<uint32_t>> kept;   // (each stage's SPIR-V, for the program cache: mesh programs were never kept,
                                                   // so each was translated and its pipeline built in the middle of play, every run)
        const bool fallback = p.fallback;
        const bool split_fb = fallback && fb_split_layout_on();
        Shader::Backend::Bindings& task_mesh_bindings = split_fb ? cs_bindings : bindings;
        Shader::Backend::Bindings& vs_fs_bindings = split_fb ? gfx_bindings : bindings;
        std::unique_ptr<Translation> task_t;
        Shader::RuntimeInfo trt{};
        const std::array<u32, 3> mesh_regs = mesh_registers_of(task, mesh);
        if (task) {
            Env env{s, *task, Shader::Stage::Task};
            env.set_mesh(mesh_regs, nullptr);
            task_t = translate(env, true, true);
            mesh_nocull(task_t->program, task->key);
            dump_ir(p, "task", task_t->program, task->key);
            trt.previous_stage_stores.mask.set();
            trt.mesh_fallback = fallback;
            trt.mesh_fallback_capacity = Shader::Backend::SPIRV::MESH_FALLBACK_CAPACITY;
        }
        Env menv{s, mesh, Shader::Stage::Mesh};
        menv.set_mesh(mesh_regs, prim ? prim->sph : nullptr);
        auto mesh_t = translate(menv, true, true);
        sim_turf_pools(mesh_t->program, mesh.key, actor_turf);
        dump_ir(p, "mesh", mesh_t->program, mesh.key);
        {
            static std::atomic<int> told{0};
            if (told++ < 400) {
                const auto& mi = mesh_t->program.mesh;
                char l[300];
                int k = snprintf(l, sizeof l, "vk: mesh %016llx: threads %u max v %u p %u payload %u, %zu vertex lines:", (unsigned long long)p.key,
                                 mesh_t->program.workgroup_size[0], mi.max_vertices, mi.max_primitives, mi.payload_words, mi.vertex_lines.size());
                for (const u32 line : mi.vertex_lines)
                    if (k < 270) k += snprintf(l + k, sizeof l - k, " %x", line);
                k += snprintf(l + k, sizeof l - k, "; %zu primitive", mi.primitive_lines.size());
                logf("%s", l);
            }
        }
        int questions = menv.texture_questions;
        std::unique_ptr<Translation> fs;
        if (fsc) {
            Env fenv{s, *fsc, Shader::Stage::Fragment};
            fs = translate(fenv, true);
            questions += fenv.texture_questions;
        }
        const bool depth_only = depth_only_strip_on() && is_depth_only_color_types(color_types);
        if (depth_only && fs) {
            if (!fs_has_depth_only_side_effects(fs->program.info)) {
                fs.reset();
                note_depth_only_strip(true);
            } else if (strip_fs_color_outputs(fs->program)) {
                note_depth_only_strip(false);
            }
        }
        Shader::RuntimeInfo mrt{};
        if (task_t) mrt.previous_stage_stores = task_t->program.info.stores;
        else mrt.previous_stage_stores.mask.set();
        mrt.convert_depth_mode = host->depth_minus_w() != 0;
        mrt.mesh_fallback = fallback;
        mrt.mesh_fallback_capacity = Shader::Backend::SPIRV::MESH_FALLBACK_CAPACITY;
        mrt.mesh_fallback_task = task_t != nullptr;
        mrt.mesh_fallback_task_threads = task_t ? task_t->program.workgroup_size[0] : 0;
        mrt.mesh_fallback_layout = fallback ? mesh_fallback_layout() : 0;
        if (fallback && Shader::W78ComputeMeshOptEnabled() &&
            (mrt.mesh_fallback_layout == static_cast<u32>(Shader::Backend::SPIRV::MeshFallbackLayout::Packed4) ||
             mrt.mesh_fallback_layout == static_cast<u32>(Shader::Backend::SPIRV::MeshFallbackLayout::Indexed)) &&
            !mesh_t->program.mesh.primitive_lines.empty() &&
            !mesh_t->program.info.stores_indexed_attributes &&
            !(fs && fs->program.info.loads_indexed_attributes)) {
            auto& mi = mesh_t->program.mesh;
            bool all_prim_dead = true;
            for (const u32 line : mi.primitive_lines) {
                const auto attr = static_cast<Shader::IR::Attribute>(line);
                if (!Shader::IR::IsGeneric(attr) || (fs && fs->program.info.loads[attr])) {
                    all_prim_dead = false;
                    break;
                }
            }
            if (all_prim_dead) {
                const u32 wg_x = mesh_t->program.workgroup_size[0];
                bool safe_prim_strip = true;
                for (const Shader::IR::Block* block : mesh_t->program.blocks) {
                    for (const Shader::IR::Inst& inst : *block) {
                        const auto op = inst.GetOpcode();
                        if (op == Shader::IR::Opcode::SetAttributeIndexed ||
                            op == Shader::IR::Opcode::IsbeReadOutput) {
                            safe_prim_strip = false;
                            break;
                        }
                        if (op == Shader::IR::Opcode::IsbeWriteAttribute) {
                            const bool is_vert = Shader::Backend::SPIRV::TryResolveMeshVertexLine(inst.Arg(0), mi, wg_x).has_value();
                            const bool is_prim = Shader::Backend::SPIRV::TryResolveMeshPrimitiveLine(inst.Arg(0), mi, wg_x).has_value();
                            if (!is_vert && !is_prim) {
                                safe_prim_strip = false;
                                break;
                            }
                        }
                    }
                    if (!safe_prim_strip) break;
                }
                if (safe_prim_strip) {
                    bool erased_any = false;
                    for (Shader::IR::Block* block : mesh_t->program.blocks) {
                        for (auto it = block->begin(); it != block->end();) {
                            const auto op = it->GetOpcode();
                            if (op == Shader::IR::Opcode::IsbeWriteAttribute &&
                                Shader::Backend::SPIRV::TryResolveMeshPrimitiveLine(it->Arg(0), mi, wg_x).has_value()) {
                                it->Invalidate();
                                it = block->Instructions().erase(it);
                                erased_any = true;
                                continue;
                            }
                            if (op == Shader::IR::Opcode::SetAttribute) {
                                const auto attr = it->Arg(0).Attribute();
                                if (Shader::IR::IsGeneric(attr) && (!fs || !fs->program.info.loads[attr]) &&
                                    std::find(mi.primitive_lines.begin(), mi.primitive_lines.end(),
                                              static_cast<u32>(attr)) != mi.primitive_lines.end()) {
                                    it->Invalidate();
                                    it = block->Instructions().erase(it);
                                    erased_any = true;
                                    continue;
                                }
                            }
                            ++it;
                        }
                    }
                    for (const u32 line : mi.primitive_lines) {
                        mesh_t->program.info.stores.Set(static_cast<Shader::IR::Attribute>(line), false);
                    }
                    mi.primitive_lines.clear();
                    if (erased_any) {
                        Shader::Optimization::IdentityRemovalPass(mesh_t->program);
                        Shader::Optimization::DeadCodeEliminationPass(mesh_t->program);
                    }
                }
            }
        }
        const bool w91_dead_attr = w91_mesh_dead_attr_on();
        if (fallback &&
            (mrt.mesh_fallback_layout == static_cast<u32>(Shader::Backend::SPIRV::MeshFallbackLayout::Packed4) ||
             mrt.mesh_fallback_layout == static_cast<u32>(Shader::Backend::SPIRV::MeshFallbackLayout::Indexed)) &&
            (mesh_t->program.mesh.primitive_lines.empty() || w90_mesh_pack2_fixed_on() || w91_dead_attr) &&
            !(fs && fs->program.info.loads_indexed_attributes)) {
            auto& mi = mesh_t->program.mesh;
            mi.fallback_vertex_lines.clear();
            for (u32 i = 0; i < static_cast<u32>(mi.vertex_lines.size()); ++i) {
                const auto attr = static_cast<Shader::IR::Attribute>(mi.vertex_lines[i]);
                if (Shader::W78ComputeMeshOptEnabled() && mi.topology != 0 &&
                    attr == Shader::IR::Attribute::PointSize) {
                    continue;
                }
                if (!Shader::IR::IsGeneric(attr) || (fs && fs->program.info.loads[attr])) {
                    mi.fallback_vertex_lines.push_back(i);
                }
            }
            mi.fallback_lines_filtered = true;
            if ((w90_mesh_pack2_fixed_on() || w91_dead_attr) &&
                mi.fallback_vertex_lines.size() < mi.vertex_lines.size()) {
                w90_stats().mesh_dead_attr_pruned.fetch_add(
                    static_cast<uint64_t>(mi.vertex_lines.size() - mi.fallback_vertex_lines.size()),
                    std::memory_order_relaxed);
            }
            if (Shader::W78ComputeMeshOptEnabled() && mi.topology != 0) {
                mesh_t->program.info.stores.Set(Shader::IR::Attribute::PointSize, false);
            }
            static const bool strip_vfd_mesh = [] {
                const char* e = getenv("RX_VK_STRIP_VFD_MESH");
#ifdef __ANDROID__
                return !e || atoi(e) != 0;
#else
                return e && atoi(e) != 0;
#endif
            }();
            bool has_indexed_store = false;
            bool has_isbe_read_output = false;
            if (!mesh_t->program.info.stores_indexed_attributes) {
                for (const Shader::IR::Block* block : mesh_t->program.blocks) {
                    for (const Shader::IR::Inst& inst : *block) {
                        const auto op = inst.GetOpcode();
                        if (op == Shader::IR::Opcode::SetAttributeIndexed) has_indexed_store = true;
                        else if (op == Shader::IR::Opcode::IsbeReadOutput) has_isbe_read_output = true;
                    }
                }
            }
            const u32 wg_x = mesh_t->program.workgroup_size[0];
            if (strip_vfd_mesh && !mesh_t->program.info.stores_indexed_attributes) {
                bool stripped = false;
                const auto is_dead_attr = [&](Shader::IR::Attribute attr) {
                    if (Shader::W78ComputeMeshOptEnabled() && mi.topology != 0 &&
                        attr == Shader::IR::Attribute::PointSize) {
                        return true;
                    }
                    return Shader::IR::IsGeneric(attr) && (!fs || !fs->program.info.loads[attr]);
                };
                for (Shader::IR::Block* block : mesh_t->program.blocks) {
                    for (auto it = block->begin(); it != block->end();) {
                        const auto op = it->GetOpcode();
                        if (!has_isbe_read_output && op == Shader::IR::Opcode::IsbeWriteAttribute) {
                            const auto line = Shader::Backend::SPIRV::TryResolveMeshVertexLine(it->Arg(0), mi, wg_x);
                            if (line.has_value()) {
                                const auto attr = static_cast<Shader::IR::Attribute>(mi.vertex_lines[*line]);
                                if (is_dead_attr(attr)) {
                                    it->Invalidate();
                                    it = block->Instructions().erase(it);
                                    stripped = true;
                                    continue;
                                }
                            }
                        } else if (!has_indexed_store && op == Shader::IR::Opcode::SetAttribute) {
                            const auto attr = it->Arg(0).Attribute();
                            if (is_dead_attr(attr)) {
                                it->Invalidate();
                                it = block->Instructions().erase(it);
                                stripped = true;
                                continue;
                            }
                        }
                        ++it;
                    }
                }
                if (stripped) {
                    for (size_t g = 0; g < Shader::IR::NUM_GENERICS; ++g) {
                        for (size_t c = 0; c < 4; ++c) {
                            const auto attr = Shader::IR::Attribute::Generic0X + g * 4 + c;
                            if (!fs || !fs->program.info.loads[attr]) {
                                mesh_t->program.info.stores.Set(attr, false);
                            }
                        }
                    }
                    if (Shader::W78ComputeMeshOptEnabled() && mi.topology != 0) {
                        mesh_t->program.info.stores.Set(Shader::IR::Attribute::PointSize, false);
                    }
                    Shader::Optimization::IdentityRemovalPass(mesh_t->program);
                    Shader::Optimization::DeadCodeEliminationPass(mesh_t->program);
                }
            }
            if ((const1_fold_on() || Shader::W78ComputeMeshOptEnabled()) &&
                mi.primitive_lines.empty() &&
                !mesh_t->program.info.stores_indexed_attributes &&
                !has_indexed_store && !has_isbe_read_output && mi.fallback_vertex_lines.size() >= 2) {
                const auto try_const_u32_bits = [](Shader::IR::Value val) -> std::optional<u32> {
                    val = val.Resolve();
                    if (val.IsImmediate()) {
                        if (val.Type() == Shader::IR::Type::U32) return val.U32();
                        if (val.Type() == Shader::IR::Type::F32) {
                            u32 bits{};
                            const f32 f = val.F32();
                            std::memcpy(&bits, &f, 4);
                            return bits;
                        }
                        return std::nullopt;
                    }
                    if (const Shader::IR::Inst* inst = val.TryInstRecursive()) {
                        if (inst->GetOpcode() == Shader::IR::Opcode::BitCastU32F32) {
                            const Shader::IR::Value inner = inst->Arg(0).Resolve();
                            if (inner.IsImmediate() && inner.Type() == Shader::IR::Type::F32) {
                                u32 bits{};
                                const f32 f = inner.F32();
                                std::memcpy(&bits, &f, 4);
                                return bits;
                            }
                        } else if (inst->GetOpcode() == Shader::IR::Opcode::BitCastF32U32) {
                            const Shader::IR::Value inner = inst->Arg(0).Resolve();
                            if (inner.IsImmediate() && inner.Type() == Shader::IR::Type::U32) {
                                return inner.U32();
                            }
                        }
                    }
                    return std::nullopt;
                };
                const size_t nlines = mi.vertex_lines.size();
                std::vector<bool> saw_write(nlines, false);
                std::vector<bool> non_const(nlines, false);
                std::vector<u32> const_val(nlines, 0U);
                std::vector<const Shader::IR::Block*> line_block(nlines, nullptr);
                std::vector<bool> multi_block(nlines, false);
                std::vector<bool> bad_site(nlines, false);
                std::vector<std::vector<Shader::Backend::SPIRV::CanonicalMeshVertexSiteKey>> line_sites(nlines);
                const Shader::IR::Block* pos_x_block = nullptr;
                bool pos_x_single_block = true;
                bool pos_x_bad_site = false;
                std::vector<Shader::Backend::SPIRV::CanonicalMeshVertexSiteKey> pos_x_sites;
                bool safe_to_fold = true;
                const auto record_site = [&](size_t li, const Shader::IR::Block* block,
                                             const Shader::IR::Value& arg1,
                                             const Shader::Backend::SPIRV::CanonicalMeshVertexSiteKey* site_key) {
                    const auto bits = try_const_u32_bits(arg1);
                    if (!saw_write[li]) {
                        saw_write[li] = true;
                        if (bits.has_value()) const_val[li] = *bits;
                        else non_const[li] = true;
                    } else if (!bits.has_value() || *bits != const_val[li]) {
                        non_const[li] = true;
                    }
                    if (!line_block[li]) line_block[li] = block;
                    else if (line_block[li] != block) multi_block[li] = true;
                    if (site_key) line_sites[li].push_back(*site_key);
                    else bad_site[li] = true;
                    if (mi.vertex_lines[li] == static_cast<u32>(Shader::IR::Attribute::PositionX)) {
                        if (!pos_x_block) pos_x_block = block;
                        else if (pos_x_block != block) pos_x_single_block = false;
                        if (site_key) pos_x_sites.push_back(*site_key);
                        else pos_x_bad_site = true;
                    }
                };
                for (const Shader::IR::Block* block : mesh_t->program.blocks) {
                    for (const Shader::IR::Inst& inst : *block) {
                        const auto op = inst.GetOpcode();
                        if (op == Shader::IR::Opcode::IsbeWriteAttribute) {
                            const auto rv = Shader::Backend::SPIRV::TryResolveMeshVertex(inst.Arg(0), mi, wg_x);
                            if (!rv.has_value() || rv->line >= nlines) {
                                safe_to_fold = false;
                                break;
                            }
                            const auto sk = Shader::Backend::SPIRV::MakeCanonicalMeshVertexSiteKey(*rv);
                            record_site(rv->line, block, inst.Arg(1), sk ? &*sk : nullptr);
                        } else if (op == Shader::IR::Opcode::SetAttribute) {
                            const u32 raw = static_cast<u32>(inst.Arg(0).Attribute());
                            Shader::Backend::SPIRV::CanonicalMeshVertexSiteKey sk{};
                            sk.is_set_attr = true;
                            for (size_t li = 0; li < nlines; ++li) {
                                if (mi.vertex_lines[li] == raw) {
                                    record_site(li, block, inst.Arg(1), &sk);
                                }
                            }
                        }
                    }
                    if (!safe_to_fold) break;
                }
                if (safe_to_fold) {
                    std::sort(pos_x_sites.begin(), pos_x_sites.end());
                    const bool pos_x_unique =
                        !pos_x_bad_site && !pos_x_sites.empty() &&
                        std::adjacent_find(pos_x_sites.begin(), pos_x_sites.end()) == pos_x_sites.end();
                    std::vector<bool> fold_line(nlines, false);
                    size_t folded_count = 0;
                    for (const u32 li : mi.fallback_vertex_lines) {
                        const auto attr = static_cast<Shader::IR::Attribute>(mi.vertex_lines[li]);
                        if (!Shader::IR::IsGeneric(attr) ||
                            mi.fallback_const_vertex_attrs.size() >= mi.fallback_const_vertex_attrs.max_size() ||
                            mi.fallback_vertex_lines.size() - folded_count <= 1) {
                            continue;
                        }
                        const bool can_fold_zero =
                            Shader::W78ComputeMeshOptEnabled() && mi.topology != 0 &&
                            (!saw_write[li] || (!non_const[li] && const_val[li] == 0U));
                        const bool can_fold_one =
                            const1_fold_on() && saw_write[li] && !non_const[li] && const_val[li] == 0x3f800000U;
                        bool can_fold_arb = false;
                        if (!can_fold_zero && !can_fold_one && Shader::W78ComputeMeshOptEnabled() &&
                            saw_write[li] && !non_const[li] && !multi_block[li] && !bad_site[li] &&
                            pos_x_single_block && pos_x_unique && line_block[li] == pos_x_block &&
                            line_sites[li].size() == pos_x_sites.size()) {
                            std::vector<Shader::Backend::SPIRV::CanonicalMeshVertexSiteKey> sorted_sites = line_sites[li];
                            std::sort(sorted_sites.begin(), sorted_sites.end());
                            can_fold_arb = (sorted_sites == pos_x_sites);
                        }
                        if (can_fold_zero || can_fold_one || can_fold_arb) {
                            const u32 bits = can_fold_zero ? 0U : const_val[li];
                            fold_line[li] = true;
                            mi.fallback_const_vertex_attrs.push_back({mi.vertex_lines[li], bits});
                            ++folded_count;
                        }
                    }
                    if (folded_count > 0) {
                        std::erase_if(mi.fallback_vertex_lines, [&](u32 li) { return fold_line[li]; });
                        for (Shader::IR::Block* block : mesh_t->program.blocks) {
                            for (auto it = block->begin(); it != block->end();) {
                                const auto op = it->GetOpcode();
                                if (op == Shader::IR::Opcode::IsbeWriteAttribute) {
                                    const auto line = Shader::Backend::SPIRV::TryResolveMeshVertexLine(it->Arg(0), mi, wg_x);
                                    if (line.has_value() && fold_line[*line]) {
                                        it->Invalidate();
                                        it = block->Instructions().erase(it);
                                        continue;
                                    }
                                } else if (op == Shader::IR::Opcode::SetAttribute) {
                                    const u32 raw = static_cast<u32>(it->Arg(0).Attribute());
                                    bool match = false;
                                    for (size_t li = 0; li < nlines; ++li) {
                                        if (fold_line[li] && mi.vertex_lines[li] == raw) { match = true; break; }
                                    }
                                    if (match) {
                                        it->Invalidate();
                                        it = block->Instructions().erase(it);
                                        continue;
                                    }
                                }
                                ++it;
                            }
                        }
                        Shader::Optimization::IdentityRemovalPass(mesh_t->program);
                        Shader::Optimization::DeadCodeEliminationPass(mesh_t->program);
                    }
                }
            }
        }
        Shader::RuntimeInfo frt{};
        if (fs) {
            frt.force_early_z = fragment_tests_early(*fsc, fs->program.info);
            for (const u32 line : mesh_t->program.mesh.primitive_lines) {
                const auto attribute = static_cast<Shader::IR::Attribute>(line);
                if (!Shader::IR::IsGeneric(attribute)) continue;
                const u32 index = Shader::IR::GenericAttributeIndex(attribute);
                if (fallback)   // (a vertex pipeline has no PerPrimitiveEXT: Flat the same values, as the generated stage writes them)
                    fs->program.info.interpolation[index] = Shader::Interpolation::Flat;
                else
                    frt.per_primitive_generics.set(index);
            }
            // (points: a generic the fragment program reads and the mesh program never writes is the point sprite's coordinate,
            // as the hardware replaces it. The game's simulated-turf shadow reads its alpha mask at generic 5's (s, t): left at (0, 0, 0, 1),
            // each point was a filled square in the shadow map instead of a tuft)
            if (mesh_t->program.mesh.topology == 0)
                for (size_t i = 0; i < Shader::IR::NUM_GENERICS; i++)
                    if (fs->program.info.loads.Generic(i) && !mesh_t->program.info.stores.Generic(i))
                        frt.point_coord_generics.set(i);
            const bool w99_nan = Shader::W99SmartNanGuardEnabled();
            frt.color_output_float_mask = 0;
            frt.color_output_ufloat_mask = 0;
            frt.color_output_masks_valid = w99_nan;
            for (int i = 0; i < 8; i++) {
                const uint8_t raw_ct = color_types[i];
                const auto ct = static_cast<Shader::AttributeType>(raw_ct & kColorTypeAttrMask);
                frt.color_output_types[i] = ct == Shader::AttributeType::Disabled ? Shader::AttributeType::Float : ct;
                if (w99_nan) {
                    if (!(raw_ct & kColorTypeW99Valid) || (raw_ct & kColorTypeW99Float))
                        frt.color_output_float_mask |= (uint8_t)(1u << i);
                    if ((raw_ct & kColorTypeW99Valid) && (raw_ct & kColorTypeW99UFloat))
                        frt.color_output_ufloat_mask |= (uint8_t)(1u << i);
                }
            }
            if (!fallback) {
                frt.previous_stage_stores = mesh_t->program.info.stores;
                ComputePackedVaryings(mesh_t->program.info, &fs->program.info, mrt, frt);
            }
        }
        if (task_t) {
            if (Shader::W78ComputeMeshOptEnabled()) {
                const u32 cur_payload_words = std::max(task_t->program.mesh.payload_words, mesh_t->program.mesh.payload_words);
                bool has_task_isbe_read_output = false;
                for (const Shader::IR::Block* b : task_t->program.blocks) {
                    for (const Shader::IR::Inst& inst : *b) {
                        if (inst.GetOpcode() == Shader::IR::Opcode::IsbeReadOutput) {
                            has_task_isbe_read_output = true;
                            break;
                        }
                    }
                    if (has_task_isbe_read_output) break;
                }
                std::vector<bool> word_live(std::max<u32>(cur_payload_words, 2U), false);
                word_live[0] = true;
                word_live[1] = true;
                u32 max_live_word = 1U;
                bool all_mesh_reads_bounded = true;
                for (const Shader::IR::Block* b : mesh_t->program.blocks) {
                    for (const Shader::IR::Inst& inst : *b) {
                        if (inst.GetOpcode() != Shader::IR::Opcode::IsbeRead) continue;
                        const Shader::IR::Value raddr = inst.Arg(0).Resolve();
                        if (!raddr.IsImmediate()) {
                            all_mesh_reads_bounded = false;
                            break;
                        }
                        const u32 w = raddr.U32() >> 2U;
                        if (w >= word_live.size()) {
                            all_mesh_reads_bounded = false;
                            break;
                        }
                        word_live[w] = true;
                        max_live_word = std::max(max_live_word, w);
                    }
                    if (!all_mesh_reads_bounded) break;
                }
                if (!has_task_isbe_read_output && all_mesh_reads_bounded) {
                    bool stripped_task = false;
                    for (Shader::IR::Block* b : task_t->program.blocks) {
                        for (auto it = b->begin(); it != b->end();) {
                            if (it->GetOpcode() == Shader::IR::Opcode::IsbeWriteAttribute) {
                                const Shader::IR::Value waddr = it->Arg(0).Resolve();
                                if (waddr.IsImmediate()) {
                                    const u32 w = waddr.U32() >> 2U;
                                    if (w >= 2U && w < word_live.size() && !word_live[w]) {
                                        it->Invalidate();
                                        it = b->Instructions().erase(it);
                                        stripped_task = true;
                                        continue;
                                    }
                                }
                            }
                            ++it;
                        }
                    }
                    if (stripped_task) {
                        Shader::Optimization::IdentityRemovalPass(task_t->program);
                        Shader::Optimization::DeadCodeEliminationPass(task_t->program);
                    }
                    bool can_shrink_payload = true;
                    u32 max_task_write_word = 1U;
                    for (const Shader::IR::Block* b : task_t->program.blocks) {
                        for (const Shader::IR::Inst& inst : *b) {
                            if (inst.GetOpcode() != Shader::IR::Opcode::IsbeWriteAttribute) continue;
                            const Shader::IR::Value waddr = inst.Arg(0).Resolve();
                            if (!waddr.IsImmediate()) {
                                can_shrink_payload = false;
                                break;
                            }
                            max_task_write_word = std::max(max_task_write_word, waddr.U32() >> 2U);
                        }
                        if (!can_shrink_payload) break;
                    }
                    const u32 compact_words = (std::max(max_live_word, max_task_write_word) + 4U) & ~3U;
                    if (can_shrink_payload && compact_words < mesh_t->program.mesh.payload_words) {
                        task_t->program.mesh.payload_words = compact_words;
                        mesh_t->program.mesh.payload_words = compact_words;
                    }
                }
            }
            const std::vector<uint32_t> spirv = Shader::Backend::SPIRV::EmitSPIRV(
                fallback ? profile_pinned(task_t->program.workgroup_size[0]) : profile_graphics(VK_SHADER_STAGE_TASK_BIT_EXT),
                trt, task_t->program, task_mesh_bindings);
            kept.push_back(spirv);
            Stage st;
            st.nvn_stage = bank_stage(*task);
            st.info = task_t->program.info;
            if (fallback) {
                spirv_words_hash128(spirv.data(), spirv.size(), p.task_spirv_hash, p.task_spirv_hash_b);
                p.task_spirv_words = static_cast<uint32_t>(spirv.size());
            }
            st.module = make_module(spirv, p.key);
            st.vk_stage = fallback ? VK_SHADER_STAGE_COMPUTE_BIT : VK_SHADER_STAGE_TASK_BIT_EXT;
            st.c1 = task->c1;
            p.stages.push_back(std::move(st));
        }
        const uint64_t mesh_inv = uint64_t(mesh_t->program.workgroup_size[0]) * mesh_t->program.workgroup_size[1] * mesh_t->program.workgroup_size[2];
        const Shader::Profile& mprof = !fallback ? profile_graphics(VK_SHADER_STAGE_MESH_BIT_EXT)
                                                 : (Shader::Backend::SPIRV::CanUseMeshPack2(profile_pinned(64), mrt, mesh_t->program)
                                                        ? profile_pinned(64)
                                                        : profile_pinned(mesh_inv));
        const std::vector<uint32_t> mspirv = Shader::Backend::SPIRV::EmitSPIRV(mprof, mrt, mesh_t->program, task_mesh_bindings);
        if (split_fb) {
            gfx_bindings.texture_scaling_index = cs_bindings.texture_scaling_index;
            gfx_bindings.image_scaling_index = cs_bindings.image_scaling_index;
        }
        kept.push_back(mspirv);
        Stage ms;
        ms.nvn_stage = bank_stage(mesh);
        ms.info = mesh_t->program.info;
        if (fallback && mesh_t->program.mesh.fallback_pack2) {
            ms.info.uses_subgroup_invocation_id = true;
            ms.info.uses_subgroup_shuffles = true;
            ms.info.uses_subgroup_vote = true;
        }
        ms.module = make_module(mspirv);
        ms.vk_stage = fallback ? VK_SHADER_STAGE_COMPUTE_BIT : VK_SHADER_STAGE_MESH_BIT_EXT;
        ms.c1 = mesh.c1;
        p.stages.push_back(std::move(ms));
        if (fallback) {   // (the ordinary vertex stage that reads the mesh epilogue's records)
            const Shader::MeshInfo& mi = mesh_t->program.mesh;
            Shader::RuntimeInfo vrt{};
            vrt.mesh_fallback = true;
            vrt.mesh_fallback_vertex = true;
            vrt.mesh_fallback_capacity = Shader::Backend::SPIRV::MESH_FALLBACK_CAPACITY;
            vrt.mesh_fallback_layout = mrt.mesh_fallback_layout;
            vrt.convert_depth_mode = host->depth_minus_w() != 0;
            const Shader::Stage saved_stage{mesh_t->program.stage};
            // (the generated vertex stage has no descriptors of its own: its inputs are the records. Only the stores
            // (the outputs) are kept from the mesh program's info.)
            Shader::Info saved_info{std::move(mesh_t->program.info)};
            mesh_t->program.info = Shader::Info{};
            mesh_t->program.info.stores = saved_info.stores;
            if (mi.fallback_lines_filtered) {
                for (size_t g = 0; g < Shader::IR::NUM_GENERICS; ++g) {
                    if (!fs || !fs->program.info.loads.Generic(g)) {
                        for (size_t c = 0; c < 4; ++c) {
                            mesh_t->program.info.stores.Set(
                                Shader::IR::Attribute::Generic0X + g * 4 + c, false);
                        }
                    }
                }
                if (Shader::W78ComputeMeshOptEnabled() && mi.topology != 0) {
                    mesh_t->program.info.stores.Set(Shader::IR::Attribute::PointSize, false);
                }
            }
            mesh_t->program.stage = Shader::Stage::VertexB;
            for (const u32 line : mi.primitive_lines) {
                const auto attribute = static_cast<Shader::IR::Attribute>(line);
                if (Shader::IR::IsGeneric(attribute))
                    vrt.per_primitive_generics.set(Shader::IR::GenericAttributeIndex(attribute));
            }
            if (fs) {
                frt.previous_stage_stores = mesh_t->program.info.stores;
                ComputePackedVaryings(mesh_t->program.info, &fs->program.info, vrt, frt);
            }
            const std::vector<uint32_t> vspirv =
                Shader::Backend::SPIRV::EmitSPIRV(profile_graphics(VK_SHADER_STAGE_VERTEX_BIT), vrt, mesh_t->program, vs_fs_bindings);
            mesh_t->program.info = std::move(saved_info);
            mesh_t->program.stage = saved_stage;
            kept.push_back(vspirv);
            Stage v;
            v.nvn_stage = 0;
            v.vk_stage = VK_SHADER_STAGE_VERTEX_BIT;
            v.module = make_module(vspirv);
            v.c1 = mesh.c1;
            p.stages.push_back(std::move(v));
            const u32 topo{mesh.topology == 3 ? 4u : mesh.topology == 1 ? 0u : mesh.topology};
            p.fallback = true;
            p.fallback_task = task_t != nullptr;
            p.fallback_indexed =
                mrt.mesh_fallback_layout == static_cast<u32>(Shader::Backend::SPIRV::MeshFallbackLayout::Indexed) &&
                mi.primitive_lines.empty();
            p.fallback_uses_global_pool = mi.fallback_uses_global_pool;
            p.fallback_pack2 = mi.fallback_pack2;
            p.fallback_loop_direct_out = mi.fallback_loop_direct_out;
            p.workgroup = p.fallback_pack2 ? std::array<uint32_t, 3>{64, 1, 1} : mesh_t->program.workgroup_size;
            p.fallback_task_threads = task_t ? task_t->program.workgroup_size[0] : 1;
            p.fallback_topology = topo == 0 ? VK_PRIMITIVE_TOPOLOGY_POINT_LIST
                                 : topo == 1 ? VK_PRIMITIVE_TOPOLOGY_LINE_LIST
                                             : VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
            p.fallback_vertices_per_workgroup = mi.max_primitives * mi.Corners();
            const u32 rec_v = mi.fallback_lines_filtered ? static_cast<u32>(mi.fallback_vertex_lines.size())
                                                         : static_cast<u32>(mi.vertex_lines.size());
            p.fallback_record_words = 1 + rec_v + static_cast<u32>(mi.primitive_lines.size());
            p.fallback_payload_words = mi.payload_words;
        }
        if (fs) {
            Stage fs_tmp_stage;
            fs_tmp_stage.c1 = fsc->c1;
            populate_frag_tex_masks(s, fs_tmp_stage, fs->program.info, task ? 2u : 1u, p.key, questions, frt);
            if (frt.single_mip_exact_tex_mask) {
                static std::atomic<int> mip_logged{0};
                if (mip_logged.fetch_add(1, std::memory_order_relaxed) < 8)
                    logf("vk: W75 MAIN-1: mesh prog=%016llx single_mip_exact_tex_mask=0x%llx",
                         (unsigned long long)p.key, (unsigned long long)frt.single_mip_exact_tex_mask);
            }
            const std::vector<uint32_t> fspirv = Shader::Backend::SPIRV::EmitSPIRV(profile_graphics(VK_SHADER_STAGE_FRAGMENT_BIT), frt, fs->program, vs_fs_bindings);
            kept.push_back(fspirv);
            Stage f;
            f.nvn_stage = 1;
            f.info = fs->program.info;
            f.module = make_module(fspirv);
            if (f.module && w75_early_z_ro_on() && !frt.force_early_z && early_fragment_tests_on() &&
                auto_early_z_on() && fs_can_early_z_ro(f.info)) {
                const std::vector<uint32_t> ez = inject_early_fragment_tests_spirv(fspirv);
                if (!ez.empty()) f.module_early_z_ro = make_module(ez);
            }
            f.vk_stage = VK_SHADER_STAGE_FRAGMENT_BIT;
            f.c1 = fsc->c1;
            p.stages.push_back(std::move(f));
        }
        // (RX_VK_DUMP_MESH_SPV=<folder>: each stage's SPIR-V of the mesh programs translated, <key>_<n>_<stage>.spv, for
        // spirv-val; the fallback's compute and generated vertex stages too. A program the cache holds is not translated)
        if (const char* dir = getenv("RX_VK_DUMP_MESH_SPV"); dir && kept.size() == p.stages.size()) {
            static std::atomic<uint32_t> dumped{0};
            const uint32_t n = dumped++;
            for (size_t k = 0; k < kept.size(); k++) {
                const VkShaderStageFlags vs = p.stages[k].vk_stage;
                const char* name = vs == VK_SHADER_STAGE_COMPUTE_BIT     ? (p.fallback_task && k == 0 ? "task_cs" : "mesh_cs")
                                   : vs == VK_SHADER_STAGE_TASK_BIT_EXT  ? "task"
                                   : vs == VK_SHADER_STAGE_MESH_BIT_EXT  ? "mesh"
                                   : vs == VK_SHADER_STAGE_VERTEX_BIT    ? "vert"
                                   : vs == VK_SHADER_STAGE_FRAGMENT_BIT ? "frag"
                                                                         : "stage";
                char path[512];
                snprintf(path, sizeof path, "%s/%016llx_%u_%s.spv", dir, (unsigned long long)p.key, n, name);
                if (FILE* f = fopen(path, "wb")) fwrite(kept[k].data(), 4, kept[k].size(), f), fclose(f);
            }
        }
        for (Stage& st : p.stages) {
            if (!st.module) throw Shader::LogicError("vkCreateShaderModule failed");
            stage_init_effective_cbuf_used(st);
        }
        {
            BakedFragTexMasksGuard masks_guard(frt.single_mip_exact_tex_mask, frt.bounded_unorm_tex_mask);
            record_answers(p, s);   // (task questions not counted: kept conservative)
        }
        (void)questions;
        ptr_diag_log(p.key, task ? "task+mesh" : "mesh");
        program_cache_save(p, kept);
        // (where its stages read their storage buffers: the driver bank layout of NVN2's stages 6 and 7)
        static std::atomic<int> logged_ssbo;
        for (const Stage& st : p.stages)
            if (!st.info.storage_buffers_descriptors.empty() && logged_ssbo++ < 12)
                logf("vk: mesh program %016llx, NVN stage %d: %zu storage buffers, first in c%u at %#x, base %#x",
                     (unsigned long long)p.key, st.nvn_stage, st.info.storage_buffers_descriptors.size(),
                     st.info.storage_buffers_descriptors[0].cbuf_index, st.info.storage_buffers_descriptors[0].cbuf_offset,
                     st.info.nvn_buffer_base);
        const int64_t n_tr = st_translated.fetch_add(1, std::memory_order_relaxed) + 1;
#ifdef __ANDROID__
        if ((n_tr & 7) == 0) shader_android_purge_heap();
#else
        (void)n_tr;
#endif
    } catch (const std::exception& e) {
        p.failed = true;
        st_failed++;
        if (st_mesh_not_translated++ < kFailNamed) logf("vk: mesh program %016llx not translated: %s", (unsigned long long)p.key, e.what());
    }
    st_translate_ns += std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - t0).count();
    miss_diag::made(p);   // (RX_VK_MISS_ANSWERS)
    p.ready.store(true, std::memory_order_release);
}

/// An NVN2 mesh program: the stages that write the internal stage buffer are its task (attribute writes only, when
/// there are two) and mesh programs; a header-only stage, its per-primitive outputs (shader_lock held)
// The two layouts can coexist in the same cache, independently of the current menu selection.
uint64_t turf_program_key(uint64_t stock_key, bool actor_turf) {
    return actor_turf ? hash_bytes("sim-turf-actor", 14, stock_key) : stock_key;
}

const Program* mesh_program_locked(const NvnState& s, const uint8_t color_types[8], bool actor_turf) {
    if (!dev.mesh_shader && !dev.mesh_fallback) return nullptr;
    const auto& cs = codes_of(s);
    SharedCode fsc, prim, task, mesh;
    for (const auto& c : cs) {
        if (c->header_only) prim = c;
        else if (c->stage == 6) task = c;
        else if (c->stage == 7) mesh = c;
        else if (c->stage == 1) fsc = c;
    }
    static int logged;   // (counted only while it logs: on every mesh draw it would overflow and log every draw again)
    if (logged < 6 && ++logged) log_program_stages(s, "mesh draw");
    if (!mesh) return nullptr;
    const bool fallback = dev.uses_mesh_fallback(task != nullptr);
    const uint64_t key = turf_program_key(mesh_key(task.get(), *mesh, fsc.get(), prim.get(), color_types), actor_turf);
    auto& variants = programs[key];
    program_cache_load(key, variants);
    const uint64_t codes[4] = {mesh->key, fsc ? fsc->key : 0, task ? task->key : 0, prim ? prim->key : 0};
    for (auto& p : variants)
        if (!p->codes[0]) std::memcpy(p->codes, codes, sizeof codes);
    for (auto& p : variants) {
        if (p->fallback != fallback || p->mesh == fallback) continue;
        if (!p->ready.load(std::memory_order_acquire)) return p.get();
        if (p->failed) return nullptr;
        if (still_valid(s, *p)) return p.get();
    }
    if (variant_subset_on())   // (no exact variant: one whose answers lack only bits the textures have, still_valid)
        for (auto& p : variants)
            if (p->fallback == fallback && p->mesh != fallback && still_valid(s, *p, true)) return p.get();
    miss_note(key, "mesh", mesh->key, fsc ? fsc->key : 0, s, color_types, variants.size());
    auto p = std::make_unique<Program>();
    p->key = key;
    p->mesh = !fallback;
    p->fallback = fallback;
    std::memcpy(p->codes, codes, sizeof codes);
    Program* raw = p.get();
    miss_diag::miss(s, key, codes, raw, variants);   // (RX_VK_MISS_ANSWERS)
    variants.push_back(std::move(p));
    struct Job {
        Program* p;
        NvnState s;
        SharedCode task, mesh, prim, fs;
        uint8_t ct[8];
    };
    auto job = std::make_shared<Job>();
    job->p = raw, job->s = s;
    job->task = std::move(task);
    job->mesh = std::move(mesh);
    job->prim = std::move(prim);
    job->fs = std::move(fsc);
    std::memcpy(job->ct, color_types, 8);
    jobs_push([job, actor_turf] {
        translate_mesh_into(*job->p, job->s, job->task.get(), *job->mesh,
                            job->prim.get(), job->fs.get(), job->ct, actor_turf);
    }, false, &raw->ready, [job]() noexcept {
        job->p->failed = true;
        job->p->ready.store(true, std::memory_order_release);
    });   // (a waiting draw can run the job; failure completes it too)
    return raw;
}

const Program* mesh_program_for(const NvnState& s, const uint8_t color_types[8], bool actor_turf) {
    std::lock_guard lk(shader_mu);
    return mesh_program_locked(s, color_types, actor_turf);
}

} // namespace

namespace {
/// Picks by program and inputs (the replay thread's): draws mostly use programs seen a moment ago with the same
/// inputs; the variant search runs again only when those changed, and a variant chosen for its textures' types is
/// kept while the handles it was checked against are the same
struct Pick {
    const Program* p = nullptr;
    std::vector<uint32_t> handles;   // (at its answers' descriptors: their slots and the slots' versions)
};
thread_local FlatMap<uint64_t, Pick> picks;   // (each recording thread's: program_pick has its own lock)
uint64_t pick_inputs(const NvnState& s, const uint8_t color_types[8]) {
    uint64_t h = 0x9E37;
    for (int i = 0; i < 16; i++) h = h * 1099511628211ull ^ (uint64_t)s.vattr[i];
    h = h * 1099511628211ull ^ (uint64_t)s.nvattr;
    uint64_t ct = 0;
    std::memcpy(&ct, color_types, 8);
    return h * 1099511628211ull ^ ct;
}
void answer_handles(const NvnState& s, const Program& p, std::vector<uint32_t>& out) {
    out.clear();
    for (const Program::Answer& a : p.answers) {
        if (!a.image && a.stage < p.stages.size()) {
            const Stage& st = p.stages[a.stage];
            if (a.desc < st.info.texture_descriptors.size()) {
                const auto& d = st.info.texture_descriptors[a.desc];
                if (d.count > 1) {
                    std::array<uint32_t, 64> stack_buf{};
                    std::vector<uint32_t> heap_buf;
                    uint32_t* table = stack_buf.data();
                    if (d.count > stack_buf.size()) {
                        heap_buf.resize(d.count);
                        table = heap_buf.data();
                    }
                    stage_handles(s, st, d.handle_program, d.count, table, p.key);
                    const bool need_samp = st.vk_stage == VK_SHADER_STAGE_FRAGMENT_BIT && a.desc < 64u &&
                                           ((st.info.implicit_lod_tex_mask >> a.desc) & 1ull);
                    for (uint32_t k = 0; k < d.count; k++) {
                        const uint32_t h = table[k];
                        if (!h) continue;
                        const uint32_t id = h & 0xFFFFFu;
                        out.push_back(id);
                        out.push_back(texture_slot_version((int)id));
                        if (need_samp) {
                            const uint32_t sid = (h >> 20) & 0xFFFu;
                            out.push_back(sid);
                            out.push_back(sampler_slot_version((int)sid));
                        }
                    }
                    out.push_back(0xA55A0000u);
                    if (need_samp) out.push_back(sampler_aniso_override());
                    continue;
                }
            }
        }
        const uint32_t h = answer_handle(s, p, a);
        const uint32_t id = h & 0xFFFFFu;
        out.push_back(id);
        out.push_back(texture_slot_version((int)id));
        if (!a.image && a.stage < p.stages.size()) {
            const Stage& st = p.stages[a.stage];
            if (st.vk_stage == VK_SHADER_STAGE_FRAGMENT_BIT && a.desc < 64u &&
                ((st.info.implicit_lod_tex_mask >> a.desc) & 1ull)) {
                const uint32_t sid = (h >> 20) & 0xFFFu;
                out.push_back(sid);
                out.push_back(sampler_slot_version((int)sid));
                out.push_back(sampler_aniso_override());
            }
        }
    }
}
} // namespace

/// (claysong) the bound program's stages and code keys, as "stage:key" words (RX_VK_SKIP_PROG's log)
/// (for logs) what the program's textures resolve to now
std::string program_textures(const NvnState& s, const Program& p) {
    std::string out;
    for (const Stage& st : p.stages)
        for (const auto& d : st.info.texture_descriptors) {
            const uint32_t h = descriptor_handle(s, st, d);
            nvn_tex t;
            nvn_view v;
            bool has_view = false;
            char b[160];
            const bool known = h && texture_of((int)(h & 0xFFFFF), &t, &v, &has_view);
            if (known)
                snprintf(b, sizeof b, " tex %#x %ux%ux%u fmt %#x target %d view %d", h, (unsigned)t.d.width, (unsigned)t.d.height, (unsigned)t.d.depth,
                         (unsigned)t.d.format, (int)t.d.target, (int)has_view);
            else
                snprintf(b, sizeof b, " tex %#x (not registered)", h);
            out += b;
        }
    return out;
}

std::string program_code_keys(const NvnState& s) {
    std::string out;
    if (!s.has_prog) return out;
    std::lock_guard lk(shader_mu);
    for (const auto& c : codes_of(s)) {
        char b[40];
        snprintf(b, sizeof b, " %u:%016llx", c->stage, (unsigned long long)c->key);
        out += b;
    }
    return out;
}

/// (claysong) the bound compute program's code key (0: none): what "does not lower" names, for a rejected dispatch
uint64_t compute_code_key(const NvnState& s) {
    if (!s.has_prog) return 0;
    std::lock_guard lk(shader_mu);
    for (const auto& c : codes_of(s))
        if (c->stage == 5 && !c->header_only) return c->key;
    return 0;
}

/// The last answer for this serial, these stages, these bindings and these vertex inputs
bool prog_same(int kind, uint64_t serial, uint64_t stages, uint64_t bind, uint64_t reg, uint64_t ub, int nvattr,
               const uint32_t* vattr, const uint8_t* ct, int ckind, uint64_t cserial, uint64_t cstages, uint64_t cbind,
               uint64_t creg, uint64_t cub, int cnvattr, const uint32_t* cvattr, const uint8_t* cct) {
    if (kind != ckind || serial != cserial || stages != cstages || bind != cbind || reg != creg || ub != cub ||
        nvattr != cnvattr)
        return false;
    for (int i = 0; i < 16; i++)
        if (vattr[i] != cvattr[i]) return false;
    for (int i = 0; i < 8; i++)
        if (ct[i] != cct[i]) return false;
    return true;
}
uint64_t prog_stage_sig(const nvn_prog& p) {
    uint64_t h = (uint64_t)p.nstage << 32 | p.magic;
    for (int i = 0; i < 6; i++) h = h * 1099511628211ull ^ p.sd[i].data ^ (p.sd[i].control << 1);
    return h ^ p.serial;
}
// (claysong) The stages whose bindings a graphics program's answers are read from, one bit a stage, when each answer is a handle in c2 of the
// stage itself (a handle program reads uniform memory, another bank other state): then the pick stands while those stages' textures,
// samplers and images do (NvnState::tex_gen), whatever else was bound. ~0: not so, the pick stands while nothing at all was bound anew
uint32_t answer_stage_mask(const Program& p) {
    uint32_t mask = 0;
    for (const Program::Answer& a : p.answers) {
        const Stage& st = p.stages[a.stage];
        if (st.nvn_stage < 0 || st.nvn_stage >= kNvnStages) return ~0u;
        bool c2;
        if (a.image) {
            const auto& d = st.info.image_descriptors[a.desc];
            c2 = d.handle_program == ~0U && d.cbuf_index == 2;
        } else {
            const auto& d = st.info.texture_descriptors[a.desc];
            c2 = d.handle_program == ~0U && d.cbuf_index == 2 && (!d.has_secondary || d.secondary_cbuf_index == 2);
        }
        if (!c2) return ~0u;
        mask |= 1u << st.nvn_stage;
    }
    return mask;
}
bool answer_dep_masks(const Program& p, uint32_t& out_stage_mask, uint16_t out_ubo_mask[kNvnStages],
                      uint64_t out_ssbo_mask[kNvnStages]) {
    out_stage_mask = 0;
    std::memset(out_ubo_mask, 0, sizeof(uint16_t) * kNvnStages);
    std::memset(out_ssbo_mask, 0, sizeof(uint64_t) * kNvnStages);
    for (const Program::Answer& a : p.answers) {
        if (a.stage >= p.stages.size()) return false;
        const Stage& st = p.stages[a.stage];
        if (st.nvn_stage < 0 || st.nvn_stage >= kNvnStages) return false;
        const int ns = st.nvn_stage;
        out_stage_mask |= 1u << ns;
        const auto add_hp = [&](uint32_t hp_idx) -> bool {
            if (hp_idx >= st.info.handle_programs.size()) return false;
            const auto& code = st.info.handle_programs[hp_idx];
            for (size_t pc = 0; pc < code.size();) {
                const auto op = static_cast<Shader::HandleOp>(code[pc++]);
                if (op == Shader::HandleOp::Cbuf) {
                    if (pc + 2 > code.size()) return false;
                    const uint32_t idx = code[pc++];
                    pc++;
                    if (idx >= 16u) return false;
                    if (idx != 2u) out_ubo_mask[ns] |= (uint16_t)(1u << idx);
                } else if (op == Shader::HandleOp::CbufDynamic) {
                    if (pc + 1 > code.size()) return false;
                    const uint32_t idx = code[pc++];
                    if (idx >= 16u) return false;
                    if (idx != 2u) out_ubo_mask[ns] |= (uint16_t)(1u << idx);
                } else if (op == Shader::HandleOp::Storage) {
                    if (pc + 1 > code.size()) return false;
                    const uint32_t b = code[pc++];
                    if (b >= st.info.storage_buffers_descriptors.size() || b >= 64u) return false;
                    const uint32_t sbd_cbuf = st.info.storage_buffers_descriptors[b].cbuf_index;
                    if (sbd_cbuf >= 16u) return false;
                    if (sbd_cbuf != 2u) out_ubo_mask[ns] |= (uint16_t)(1u << sbd_cbuf);
                    out_ssbo_mask[ns] |= (1ull << b);
                } else if (op == Shader::HandleOp::Immediate || op == Shader::HandleOp::Tee ||
                           op == Shader::HandleOp::Load) {
                    if (pc + 1 > code.size()) return false;
                    pc++;
                }
            }
            return true;
        };
        if (a.image) {
            if (a.desc >= st.info.image_descriptors.size()) return false;
            const auto& d = st.info.image_descriptors[a.desc];
            if (d.handle_program != ~0U) {
                if (!add_hp(d.handle_program)) return false;
            } else if (d.cbuf_index < 16u) {
                if (d.cbuf_index != 2u) out_ubo_mask[ns] |= (uint16_t)(1u << d.cbuf_index);
            } else {
                return false;
            }
        } else {
            if (a.desc >= st.info.texture_descriptors.size()) return false;
            const auto& d = st.info.texture_descriptors[a.desc];
            if (d.handle_program != ~0U) {
                if (!add_hp(d.handle_program)) return false;
            } else if (d.cbuf_index < 16u) {
                if (d.cbuf_index != 2u) out_ubo_mask[ns] |= (uint16_t)(1u << d.cbuf_index);
            } else {
                return false;
            }
            if (d.has_secondary) {
                if (d.secondary_cbuf_index < 16u) {
                    if (d.secondary_cbuf_index != 2u) out_ubo_mask[ns] |= (uint16_t)(1u << d.secondary_cbuf_index);
                } else {
                    return false;
                }
            }
        }
    }
    return true;
}

struct ProgFast {
    bool on = false;
    bool actor_turf = false;
    int kind = 0;
    uint64_t serial = 0, stages = 0, bind = 0, reg = 0, ub = 0;
    int nvattr = 0;
    uint32_t vattr[16]{};
    uint8_t ct[8]{};
    const Program* p = nullptr;
    uint32_t amask = ~0u;           // (answer_stage_mask of p, ~0 for a compute program)
    uint64_t tex_gen[kNvnStages]{};   // (the stages' tex_gen it was kept at)
    bool has_dep_masks = false;
    uint32_t dep_stage_mask = 0;
    uint16_t dep_ubo_mask[kNvnStages]{};
    uint64_t dep_ssbo_mask[kNvnStages]{};
    uint64_t ssbo_gen[kNvnStages]{};
    uint64_t ubo_addr[kNvnStages][16]{};
    uint64_t ubo_size[kNvnStages][16]{};
    uint64_t submit_gen = 0;
};
constexpr int kProgFastSize = 16;
thread_local ProgFast prog_fast[kProgFastSize];

const Program* program_for(const NvnState& s, ProgramKind kind, const uint8_t color_types[8], bool actor_turf) {
    if (!s.has_prog) return nullptr;
    {   // (the mods' CURVE hooks changed: the picks before it name the other variant of the programs they take)
        static thread_local uint64_t curves_seen = 0;
        const program_hooks::Table* hooks = program_hooks_now();
        const uint64_t curves_now = hooks ? hooks->curves_hash : 0;
        if (curves_now != curves_seen) {
            curves_seen = curves_now;
            picks.clear();
            for (ProgFast& pf : prog_fast) pf.on = false;
        }
    }
    const bool compute = kind == ProgramKind::Compute;
    static int64_t st_hit, st_none, st_differ, st_calls, st_by_tex;   // (logged now and then: how the cache does)
    if (++st_calls % 200000 == 0)
        logf("vk: program picks: %lld kept (%lld by the last picks' textures, a uniform buffer bound since), %lld new, %lld with other textures (of %lld)",
             (long long)st_hit, (long long)st_by_tex, (long long)st_none, (long long)st_differ, (long long)st_calls);
    const uint64_t stages = prog_stage_sig(s.prog);
    const uint64_t bind = s.bind_gen;
    const uint64_t reg = registrations_generation() ^
                         (sampler_registrations_generation() * 0x9E3779B97F4A7C15ull);
    const uint64_t ub = ub_generation();
    const uint64_t cur_submit_gen = draw_submit_generation();
    const bool w83_pf = w83_pan_progfast_hooks_on();
    // (claysong) the pair of the last picks stood only while nothing at all was bound anew, and the game binds a uniform buffer for nearly every
    // draw: a draw of the same program with the same textures found its program through the full pick (the key, the answers' handles, a
    // compare). It stands now while the textures its answers are read from do (answer_stage_mask)
    for (ProgFast& f : prog_fast) {   // (recent picks: hit directly or re-validate in place)
        if (f.actor_turf != actor_turf) continue;
        if (!(f.on && f.p && f.p->ready.load(std::memory_order_acquire) && !f.p->failed)) continue;
        if (!prog_same((int)kind, s.prog.serial, stages, bind, reg, ub, s.nvattr, s.vattr, color_types, f.kind, f.serial,
                       f.stages, bind, reg, ub, f.nvattr, f.vattr, f.ct))
            continue;
        if (f.p->answers.empty()) return st_hit++, f.p;
        if (f.reg == reg) {
            if (f.bind == bind && f.ub == ub) return st_hit++, f.p;
            if (f.amask != ~0u) {
                bool by_tex = true;
                for (int k = 0; k < kNvnStages; k++)
                    if ((f.amask >> k & 1) && f.tex_gen[k] != s.tex_gen[k]) { by_tex = false; break; }
                if (by_tex) {
                    st_by_tex += f.bind != bind;
                    return st_hit++, f.p;
                }
            }
            if (w83_pf && f.has_dep_masks && f.submit_gen == cur_submit_gen && f.ub == ub) {
                bool ok = true;
                for (int k = 0; k < kNvnStages && ok; k++) {
                    if (!(f.dep_stage_mask & (1u << k))) continue;
                    if (f.tex_gen[k] != s.tex_gen[k]) { ok = false; break; }
                    if (f.dep_ssbo_mask[k] != 0 && f.ssbo_gen[k] != s.ssbo_gen[k]) { ok = false; break; }
                    uint16_t um = f.dep_ubo_mask[k];
                    while (um) {
                        const int u = __builtin_ctz(um);
                        um &= (uint16_t)(um - 1u);
                        if (s.ubo[k][u].addr != f.ubo_addr[k][u] || s.ubo[k][u].size != f.ubo_size[k][u]) {
                            ok = false;
                            break;
                        }
                        if (s.ubo[k][u].size && memory_gpu_written(host->gpu_guest(s.ubo[k][u].addr), s.ubo[k][u].size)) {
                            ok = false;
                            break;
                        }
                    }
                }
                if (ok) {
                    st_by_tex += f.bind != bind;
                    st_w83_progfast_ubo_hits.fetch_add(1, std::memory_order_relaxed);
                    return st_hit++, f.p;
                }
            }
        }
        if (still_valid(s, *f.p, variant_subset_on())) {
            f.bind = bind, f.reg = reg, f.ub = ub, f.submit_gen = cur_submit_gen;
            std::memcpy(f.tex_gen, s.tex_gen, sizeof f.tex_gen);
            if (f.has_dep_masks) {
                std::memcpy(f.ssbo_gen, s.ssbo_gen, sizeof f.ssbo_gen);
                for (int k = 0; k < kNvnStages; k++) {
                    uint16_t um = f.dep_ubo_mask[k];
                    while (um) {
                        const int u = __builtin_ctz(um);
                        um &= (uint16_t)(um - 1u);
                        f.ubo_addr[k][u] = s.ubo[k][u].addr;
                        f.ubo_size[k][u] = s.ubo[k][u].size;
                    }
                }
            }
            return st_hit++, f.p;
        }
    }
    const uint64_t key = turf_program_key((compute ? 0x5EED : (pick_inputs(s, color_types) ^ (uint64_t)kind)) * 1099511628211ull ^ s.prog.serial,
                                          actor_turf);
    // (held across program_pick below and written through after it, though an insert into the FlatMap picks would move it
    // (flat_map.h): nothing in between inserts into this thread's picks. program_pick takes shader_mu, which is not recursive,
    // so it cannot reach program_for again; a callback from it into the draw path would have to look pk up anew)
    Pick& pk = picks[key];
    auto keep = [&](const Program* p) {
        if (!p || !p->ready.load(std::memory_order_acquire) || p->failed) return p;
        if (!(prog_fast[0].on && prog_fast[0].p == p)) {
            int dst = kProgFastSize - 1;
            for (int i = 1; i < kProgFastSize; i++)
                if (prog_fast[i].on && prog_fast[i].p == p) { dst = i; break; }
            for (int i = dst; i > 0; i--) prog_fast[i] = prog_fast[i - 1];
        }
        ProgFast& f = prog_fast[0];
        f.on = true, f.kind = (int)kind, f.serial = s.prog.serial, f.stages = stages, f.bind = bind, f.reg = reg, f.ub = ub;
        f.actor_turf = actor_turf;
        f.nvattr = s.nvattr, f.p = p;
        f.amask = answer_stage_mask(*p);
        f.submit_gen = cur_submit_gen;
        f.has_dep_masks = w83_pf && f.amask == ~0u && answer_dep_masks(*p, f.dep_stage_mask, f.dep_ubo_mask, f.dep_ssbo_mask);
        std::memcpy(f.tex_gen, s.tex_gen, sizeof f.tex_gen);
        if (f.has_dep_masks) {
            std::memcpy(f.ssbo_gen, s.ssbo_gen, sizeof f.ssbo_gen);
            for (int k = 0; k < kNvnStages; k++) {
                uint16_t um = f.dep_ubo_mask[k];
                while (um) {
                    const int u = __builtin_ctz(um);
                    um &= (uint16_t)(um - 1u);
                    f.ubo_addr[k][u] = s.ubo[k][u].addr;
                    f.ubo_size[k][u] = s.ubo[k][u].size;
                }
            }
        }
        std::memcpy(f.vattr, s.vattr, sizeof f.vattr);
        std::memcpy(f.ct, color_types, sizeof f.ct);
        return p;
    };
    if (pk.p && pk.p->ready.load(std::memory_order_acquire) && !pk.p->failed) {
        if (pk.p->answers.empty()) return st_hit++, keep(pk.p);
        static thread_local std::vector<uint32_t> now;
        answer_handles(s, *pk.p, now);
        if (now == pk.handles) return st_hit++, keep(pk.p);
        st_differ++;
        if (still_valid(s, *pk.p, variant_subset_on())) {   // (other textures of the same types: the same variant)
            pk.handles.swap(now);
            return keep(pk.p);
        }
    } else {
        st_none++;
    }
    const Program* picked = kind == ProgramKind::Mesh ? mesh_program_for(s, color_types, actor_turf)
                                                      : program_pick(s, kind, color_types, actor_turf);
    if (picked && picked->ready.load(std::memory_order_acquire) && !picked->failed) {
        pk.p = picked;
        answer_handles(s, *picked, pk.handles);
    } else {
        pk.p = nullptr;
    }
    if (picks.size() > 65536) picks.clear();
    return keep(picked);
}

const Program* program_pick(const NvnState& s, ProgramKind kind, const uint8_t color_types[8], bool actor_turf) {
    PROF_EXACT();   // (the picks' slow path: a translation, a cache read; PROF_PROGRAM samples the rest)
    const bool compute = kind == ProgramKind::Compute;
    std::lock_guard lk(shader_mu);
    const auto& cs = codes_of(s);
    SharedCode stage_code[8];
    for (const auto& c : cs)
        if (!c->header_only) stage_code[c->stage] = c;
    if (compute ? !stage_code[5] : !stage_code[0]) return nullptr;
    if (!compute && (stage_code[2] || stage_code[3] || stage_code[4])) {   // (geometry/tessellation: not translated)
        static int logged;
        if (logged++ < 40) log_program_stages(s, "dropped stages");
    }
    // the variants of these stages, for these vertex input types and colour output types
    auto curve = compute ? nullptr : curve_for(stage_code[1].get());
    actor_turf = actor_turf && compute && Shader::Optimization::IsSimTurfPoolProducer(stage_code[5]->key);
    const uint64_t key = compute ? turf_program_key(stage_code[5]->key, actor_turf) :
                                  graphics_key(*stage_code[0], stage_code[1].get(), s.vattr, color_types, curve.get());
    auto& variants = programs[key];
    program_cache_load(key, variants);
    const uint64_t codes[4] = {stage_code[compute ? 5 : 0]->key, !compute && stage_code[1] ? stage_code[1]->key : 0, 0, 0};
    for (auto& p : variants)
        if (!p->codes[0]) std::memcpy(p->codes, codes, sizeof codes);
    for (auto& p : variants) {
        if (!p->ready.load(std::memory_order_acquire)) return p.get();   // (being translated)
        if (p->failed) return nullptr;
        if (still_valid(s, *p)) return p.get();
    }
    if (variant_subset_on())   // (no exact variant: one whose answers lack only bits the textures have, still_valid)
        for (auto& p : variants)
            if (still_valid(s, *p, true)) return p.get();
    // (claysong) A network this card leaves out (left_out_keys, its file kept per translator stamp) is not a translation in play: translate_into
    // throws it out before translating anything. Said, its line came back on every launch as if it were (11 of them on the phone)
    if (!(compute && !forced && left_out_known(key)))
        miss_note(key, compute ? "compute" : "graphics", stage_code[compute ? 5 : 0]->key, stage_code[1] ? stage_code[1]->key : 0, s, color_types,
                  variants.size());
    auto p = std::make_unique<Program>();
    p->key = key;
    p->compute = compute;
    p->curve = std::move(curve);
    std::memcpy(p->codes, codes, sizeof codes);
    Program* raw = p.get();
    miss_diag::miss(s, key, codes, raw, variants);   // (RX_VK_MISS_ANSWERS)
    variants.push_back(std::move(p));
    if (compute) g_cs_peek_gen.fetch_add(1, std::memory_order_release);
    static const bool sync = env_on("RX_VK_SYNC_SHADERS");
    if (compute || sync) {   // (compute: dispatches are never left out, so they are translated where they are)
        const auto t0 = std::chrono::steady_clock::now();
        translate_into(*raw, s, stage_code[0].get(), stage_code[1].get(), compute ? stage_code[5].get() : nullptr, color_types,
                       actor_turf);
        st_translate_wait_ns += std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - t0).count();
        return raw->failed ? nullptr : raw;
    }
    struct Job {
        Program* p;
        NvnState s;
        SharedCode vs, fs;
        uint8_t ct[8];
    };
    auto job = std::make_shared<Job>();
    job->p = raw, job->s = s;
    job->vs = std::move(stage_code[0]);
    job->fs = std::move(stage_code[1]);
    std::memcpy(job->ct, color_types, 8);
    jobs_push([job] { translate_into(*job->p, job->s, job->vs.get(), job->fs.get(), nullptr, job->ct); }, false,
              &raw->ready, [job]() noexcept {
                  job->p->failed = true;
                  job->p->ready.store(true, std::memory_order_release);
              });   // (as the mesh one: a waiting draw runs it, not every job queued before it)
    return raw;
}

void program_wait(const Program* p) {
    if (p && !p->ready.load(std::memory_order_acquire)) jobs_wait(p->ready);
}

/// (claysong) Whether the environment variable var lists hex (key prefixes, comma-separated)
bool key_listed(const char* hex, const char* var) {
    const char* list = getenv(var);
    for (const char* q = list ? list : ""; *q;) {
        const char* e = strchr(q, ',');
        const size_t len = e ? (size_t)(e - q) : strlen(q);
        if (len && !strncmp(hex, q, len)) return true;
        q = e ? e + 1 : q + len;
    }
    return false;
}
// ---- (claysong) Every shader of the game before it starts, as TotK Recomp's tools/prepare_shaders.py and totk.exe --prepare-shaders: the
// builder writes longshot_shaders.bin (builder/crates/build-assets/src/census.rs) from the archives, each program's stages, and here each is translated
// for the default state (nothing bound, float inputs and outputs) and kept in longshot_programs.bin. What a draw then asks for is on
// disk, whatever part of the game it is first met in ----
namespace {
Code stage_of_seed(const SeedStage& st) {
    return parse_code(seed.blob.data() + st.control, std::vector<uint8_t>(seed.blob.data() + st.code,
                                                                          seed.blob.data() + st.code + st.end));
}
/// (claysong) A seed stage that does not parse fails its program: which one, and why (the prepare's "1 failed" named nothing)
void seed_stage_failed(const Code& c, uint64_t program) {
    if (st_stage_failed++ < kFailNamed)
        logf("vk: program %016llx not translated: its NVN stage %d (code %016llx) %s", (unsigned long long)program, c.stage,
             (unsigned long long)c.key, c.why.empty() ? "does not parse" : c.why.c_str());
}
} // namespace
// (the seed's file, mapped and read in: seed_path, seed_open, seed_close and the Seed it fills, vk_shader_runtime.cpp / .h)

std::unique_ptr<Program> seed_translate(const SeedStage* const by_stage[8], const uint32_t attributes[16], const uint8_t color_types[8],
                                        uint64_t* key_out);

/// (claysong) How many variants of key are in memory, made or read in already, their variant hashes to *variants. They are kept
/// too, though disk_records no longer lists them: program_cache_load and program_cache_load_some take a key's records out as they
/// read them. By disk_records alone the prepare in play (prepare_background) translated again every program the precompile had
/// read, every kept compute program among them, and kept each a second time
size_t loaded_variants(uint64_t key, std::unordered_set<uint64_t>* variants) {
    std::lock_guard lk(shader_mu);
    const auto it = programs.find(key);
    if (it == programs.end()) return 0;
    size_t n = 0;
    for (const auto& p : it->second)
        if (p->ready.load(std::memory_order_acquire) && !p->failed) {
            n++;
            if (variants) variants->insert(p->variant);
        }
    return n;
}

// (the game's skinned models read their bone indices as unsigned integers from generic attributes 6 and 7: each vertex program that
// reads those is also made that way)
std::unique_ptr<Program> seed_program(size_t i, int inputs) {
    static const uint8_t no_types[8]{};
    uint32_t attributes[16]{};
    if (inputs) {
        nvn_va_st a{};
        a.fmt = NVN_FORMAT_RGBA8UI;
        std::memcpy(&attributes[6], &a, 4);
        if (inputs == 2) attributes[7] = attributes[6];
    }
    const SeedStage* by_stage[8]{};
    for (const uint32_t k : seed.programs[i]) {
        if (!seed.stages[k].end) return nullptr;
        by_stage[seed.stages[k].stage & 7] = &seed.stages[k];
    }
    const SeedStage* one = by_stage[5] ? by_stage[5] : by_stage[7] ? by_stage[7] : by_stage[0];
    if (!one) return nullptr;
    if (inputs) {   // (a variant only where it changes what the program reads)
        if (by_stage[5] || by_stage[7]) return nullptr;
        const auto read = [&](size_t g) {
            const auto used = reinterpret_cast<const Shader::ProgramHeader*>(by_stage[0]->sph)->vtg.InputGeneric(g);
            return used[0] || used[1] || used[2] || used[3];
        };
        if (!read(6) || (inputs == 2 && !read(7))) return nullptr;
    }
    return seed_translate(by_stage, attributes, no_types, nullptr);
}

/// The program of these seed stages for these vertex inputs and colour outputs, translated and kept (null: kept already, or it does
/// not translate); its key to *key_out
std::unique_ptr<Program> seed_translate(const SeedStage* const by_stage[8], const uint32_t attributes[16], const uint8_t color_types[8],
                                        uint64_t* key_out) {
    // the key first, from what the stages say of themselves: a program kept already is only read back
    Code head[8];   // (the back end's Code is a large object only once parsed)
    for (int k = 0; k < 8; k++)
        if (by_stage[k]) head[k].key = by_stage[k]->key, std::memcpy(head[k].sph, by_stage[k]->sph, sizeof head[k].sph);
    const Code* fs_head = by_stage[1] ? &head[1] : nullptr;
    const uint64_t key = by_stage[5] ? by_stage[5]->key
                         : by_stage[7] ? mesh_key(by_stage[6] ? &head[6] : nullptr, head[7], fs_head, nullptr, color_types)
                                       : graphics_key(head[0], fs_head, attributes, color_types);
    if (key_out) *key_out = key;
    bool have;
    {
        std::lock_guard lk(disk_mu);
        have = disk_records.count(key) != 0;
    }
    if (have || loaded_variants(key, nullptr)) return nullptr;
    Code code[8];
    for (int k = 0; k < 8; k++)
        if (by_stage[k]) {
            code[k] = stage_of_seed(*by_stage[k]);
            if (!code[k].ok) return seed_stage_failed(code[k], key), st_failed++, nullptr;
        }
    auto blank = std::make_unique<NvnState>();
    blank->nvattr = 16;
    std::memcpy(blank->vattr, attributes, sizeof blank->vattr);
    auto p = std::make_unique<Program>();
    p->key = key;
    p->compute = by_stage[5] != nullptr;
    const bool mesh = by_stage[7] != nullptr;
    if (mesh && !dev.mesh_shader && !dev.mesh_fallback) return nullptr;
    p->fallback = mesh && dev.uses_mesh_fallback(by_stage[6] != nullptr);
    p->mesh = mesh && !p->fallback;
    if (mesh)
        translate_mesh_into(*p, *blank, by_stage[6] ? &code[6] : nullptr, code[7], nullptr, by_stage[1] ? &code[1] : nullptr, color_types);
    else if (p->compute) {
        seed_cs_control = seed.blob.data() + by_stage[5]->control;
        translate_into(*p, *blank, nullptr, nullptr, &code[5], color_types);
        seed_cs_control = nullptr;
    } else
        translate_into(*p, *blank, &code[0], by_stage[1] ? &code[1] : nullptr, nullptr, color_types);
    return p;
}

bool seed_is_compute(size_t i) {
    for (const uint32_t k : seed.programs[i])
        if ((seed.stages[k].stage & 7) == 5) return true;
    return false;
}

// (claysong) The seed's compute programs, each with its texture variants. A program's texture questions are answered in play by the
// textures bound (Program::answers), which nothing before the game knows; the questions themselves are few, so each is tried with every
// answer it can get, and an answer that changes the SPIR-V makes a variant. Variants of two answers and more are taken fewest first, up
// to cap: one of them is the variant play makes, which still_valid then finds kept. All go to longshot_programs.bin, as play keeps them,
// and each new one is given to made (its modules live until it returns)
SeedVariants seed_compute(size_t i, size_t cap, const std::function<void(Program&)>& made) {
    static const uint8_t no_types[8]{};
    SeedVariants r;
    const SeedStage* cs = nullptr;
    for (const uint32_t k : seed.programs[i])
        if ((seed.stages[k].stage & 7) == 5) cs = &seed.stages[k];
    if (!cs || !cs->end) return r;
    // (the variants kept already, by play or an earlier prepare: the others are
    // still asked for, as a kept base says nothing of them)
    std::unordered_set<uint64_t> variants;
    {
        std::lock_guard lk(disk_mu);
        if (auto it = disk_records.find(cs->key); it != disk_records.end())
            for (const DiskRecord& d : it->second) {
                std::vector<uint8_t> data(d.size), plain;
                if (_fseeki64(disk_in, d.at, SEEK_SET) || fread(data.data(), 1, d.size, disk_in) != d.size) continue;
                const uint8_t* payload = nullptr;
                size_t payload_size = 0;
                if (!program_cache_payload(data.data(), data.size(), d.kind, plain, &payload, &payload_size)) continue;
                Reader rd{payload, payload + payload_size};
                Program q;
                rd.get<uint32_t>();
                rd.list(q.answers);
                if (!rd.bad) variants.insert(answers_hash(q));
            }
    }
    loaded_variants(cs->key, &variants);
    const size_t had = variants.size();
    const Code code = stage_of_seed(*cs);
    if (!code.ok) return seed_stage_failed(code, cs->key), st_failed++, r.failed = true, r;
    auto blank = std::make_unique<NvnState>();
    blank->nvattr = 16;
    seed_cs_control = seed.blob.data() + cs->control;
    struct Reset { ~Reset() { seed_cs_control = nullptr, forced = nullptr, seed_capture = nullptr; } } reset;
    Forced f;
    uint32_t count = 0, end = 0;
    f.lo = compute_ssbo_table(*blank, &count, &end) + 16 * count;   // (the texture handles follow the storage buffers)
    f.hi = end;
    struct Try {
        std::unique_ptr<Program> p;
        std::vector<std::vector<uint32_t>> spirv;
        std::vector<std::pair<uint32_t, uint8_t>> asked;
    };
    const auto run = [&](std::map<std::pair<uint32_t, uint8_t>, uint8_t> want) {
        Try t;
        f.asked.clear();
        f.want = std::move(want);
        t.p = std::make_unique<Program>();
        t.p->key = cs->key;
        t.p->compute = true;
        forced = &f, seed_capture = &t.spirv;
        translate_into(*t.p, *blank, nullptr, nullptr, &code, no_types);
        forced = nullptr, seed_capture = nullptr;
        t.asked = f.asked;
        return t;
    };
    const auto drop = [](Try& t) {
        if (t.p) destroy_program_handles(*t.p);
    };
    std::vector<Try> kept;
    kept.push_back(run({}));
    if (kept[0].p->failed) return drop(kept[0]), r.failed = true, r;
    const auto base_asked = kept[0].asked;
    const auto base_spirv = kept[0].spirv;
    r.questions = base_asked.size();
    // each question alone: the answers that change the SPIR-V
    std::vector<std::vector<uint8_t>> options(base_asked.size());
    for (size_t q = 0; q < base_asked.size(); q++) {
        const uint8_t kind = base_asked[q].second, plain = kind ? 0 : (uint8_t)Shader::TextureType::Color2D;
        for (uint8_t a = 0; a < (kind ? 2 : 9); a++) {
            if (a == plain) continue;
            Try t = run({{base_asked[q], a}});
            if (!t.p->failed && t.asked == base_asked && t.spirv != base_spirv && kept.size() < cap) {
                options[q].push_back(a);
                kept.push_back(std::move(t));
            } else {
                drop(t);
            }
        }
    }
    // then two answers and more, fewest first
    std::vector<size_t> open;
    for (size_t q = 0; q < options.size(); q++)
        if (!options[q].empty()) open.push_back(q);
    for (size_t n = 2; n <= open.size() && kept.size() < cap; n++) {
        std::vector<size_t> pick(n), choice(n);
        for (size_t k = 0; k < n; k++) pick[k] = k;
        for (;;) {   // (each n of the open questions, each answer of each)
            std::fill(choice.begin(), choice.end(), 0);
            for (;;) {
                if (kept.size() >= cap) break;
                std::map<std::pair<uint32_t, uint8_t>, uint8_t> want;
                for (size_t k = 0; k < n; k++) want[base_asked[open[pick[k]]]] = options[open[pick[k]]][choice[k]];
                Try t = run(std::move(want));
                if (!t.p->failed && t.asked == base_asked) kept.push_back(std::move(t));
                else drop(t);
                size_t k = 0;
                while (k < n && ++choice[k] == options[open[pick[k]]].size()) choice[k++] = 0;
                if (k == n) break;
            }
            if (kept.size() >= cap) break;
            size_t k = n;
            while (k > 0 && pick[k - 1] == open.size() - n + k - 1) k--;
            if (k == 0) break;
            pick[k - 1]++;
            for (size_t j = k; j < n; j++) pick[j] = pick[j - 1] + 1;
        }
    }
    r.capped = kept.size() >= cap;
    for (Try& t : kept) {
        if (variants.insert(t.p->variant).second) {
            program_cache_save(*t.p, t.spirv), r.variants++;
            if (made) made(*t.p);
        }
        drop(t);
    }
    r.kept = had && !r.variants;
    return r;
}


/// (claysong) a program of the pipeline state list (vk_draw.cpp): by its stages' code keys (graphics: vertex, fragment; mesh: mesh,
/// fragment, task), as the seed holds them, and the vertex input and colour output types it was drawn with
std::unique_ptr<Program> seed_program_of(const uint64_t code[3], bool mesh, const uint32_t attributes[16], const uint8_t color_types[8],
                                         uint64_t* key_out) {
    *key_out = 0;
    const SeedStage* by_stage[8]{};
    const int want[3] = {mesh ? 7 : 0, 1, mesh ? 6 : -1};
    for (int k = 0; k < 3; k++) {
        if (!code[k]) continue;
        const auto it = seed.index.find(code[k]);
        if (want[k] < 0 || it == seed.index.end()) return nullptr;
        const SeedStage& st = seed.stages[it->second];
        if ((int)(st.stage & 7) != want[k]) return nullptr;
        by_stage[want[k]] = &st;
    }
    if (!by_stage[want[0]]) return nullptr;
    return seed_translate(by_stage, attributes, color_types, key_out);
}
/// (seed_variant_of, seed_plain_of) the variant translated with the questions and answers given, or with none: nothing bound, each
/// slot answers what its instruction declares (as seed_translate's program), and the questions asked are noted
static const Program* seed_variant_made(const uint64_t code[3], bool mesh, const uint32_t attributes[16], const uint8_t color_types[8],
                                        const std::vector<uint8_t>* questions, const std::vector<Program::Answer>* answers) {
    const SeedStage* by_stage[8]{};
    const int want[3] = {mesh ? 7 : 0, 1, mesh ? 6 : -1};
    for (int k = 0; k < 3; k++) {
        if (!code[k]) continue;
        const auto it = seed.index.find(code[k]);
        if (want[k] < 0 || it == seed.index.end()) return nullptr;
        const SeedStage& st = seed.stages[it->second];
        if ((int)(st.stage & 7) != want[k]) return nullptr;
        by_stage[want[k]] = &st;
    }
    if (!by_stage[want[0]]) return nullptr;
    Code code_of[8];
    for (int k = 0; k < 8; k++)
        if (by_stage[k]) {
            code_of[k] = stage_of_seed(*by_stage[k]);
            if (!code_of[k].ok) return nullptr;
        }
    const Code* fs = by_stage[1] ? &code_of[1] : nullptr;
    auto blank = std::make_unique<NvnState>();
    blank->nvattr = 16;
    std::memcpy(blank->vattr, attributes, sizeof blank->vattr);
    auto p = std::make_unique<Program>();
    if (!mesh) p->curve = curve_for(fs);
    p->key = mesh ? mesh_key(by_stage[6] ? &code_of[6] : nullptr, code_of[7], fs, nullptr, color_types)
                  : graphics_key(code_of[0], fs, attributes, color_types, p->curve.get());
    if (mesh && !dev.mesh_shader && !dev.mesh_fallback) return nullptr;
    p->fallback = mesh && dev.uses_mesh_fallback(by_stage[6] != nullptr);
    p->mesh = mesh && !p->fallback;
    p->codes[0] = code[0], p->codes[1] = code[1], p->codes[2] = code[2];
    if (questions) questions_in = questions, questions_at = 0, answers_in = answers;
    struct Reset { ~Reset() { questions_in = nullptr, answers_in = nullptr; } } reset;
    if (mesh) translate_mesh_into(*p, *blank, by_stage[6] ? &code_of[6] : nullptr, code_of[7], nullptr, fs, color_types);
    else translate_into(*p, *blank, &code_of[0], fs, nullptr, color_types);
    if (p->failed) {
        destroy_program_handles(*p);
        return nullptr;
    }
    std::lock_guard lk(shader_mu);
    auto& variants = programs[p->key];
    for (auto& v : variants)
        if (v->variant == p->variant && v->mesh == p->mesh && v->fallback == p->fallback && v->ready.load(std::memory_order_acquire) &&
            !v->failed) {
            destroy_program_handles(*p);
            return v.get();
        }
    variants.push_back(std::move(p));
    return variants.back().get();
}
const Program* seed_variant_of(const uint64_t code[3], bool mesh, const uint32_t attributes[16], const uint8_t color_types[8],
                               const std::vector<uint8_t>& questions, const std::vector<Program::Answer>& answers) {
    return seed_variant_made(code, mesh, attributes, color_types, &questions, &answers);
}
const Program* seed_plain_of(const uint64_t code[3], bool mesh, const uint32_t attributes[16], const uint8_t color_types[8]) {
    return seed_variant_made(code, mesh, attributes, color_types, nullptr, nullptr);
}

const Program* program_find_portable(uint64_t key, uint64_t variant) {
    std::lock_guard lk(shader_mu);
    auto it = programs.find(key);
    if (it == programs.end()) return nullptr;
    for (auto& p : it->second)
        if (p->ready.load(std::memory_order_acquire) && !p->failed && portable_variant(*p) == variant) return p.get();
    return nullptr;
}
bool program_is_plain(const Program& p) {
    // (an answer for each slot record_answers counts, each the type its instruction declares, as record_answers makes it with
    // nothing bound: not a variant that asked nothing, which stands for any textures)
    size_t slots = 0;
    for (const Stage& st : p.stages) {
        for (size_t i = 0; i < st.info.texture_descriptors.size(); i++)
            slots += (st.info.texture_descriptors[i].count == 1 ||
                      is_depth_table_single_mip_cand(st, i));
        for (const auto& d : st.info.image_descriptors) slots += d.count == 1;
    }
    bool plain = p.answers.size() == slots;
    for (size_t i = 0; plain && i < p.answers.size(); i++) {
        const Program::Answer& a = p.answers[i];
        plain = answers_fit(p, {a}) && a.type == canonical_answer(p, a, declared_answer(p, a.stage, a.desc, a.image));
    }
    return plain;
}
const Program* program_find_plain(uint64_t key) {
    std::lock_guard lk(shader_mu);
    auto it = programs.find(key);
    if (it == programs.end()) return nullptr;
    for (auto& p : it->second)
        if (p->ready.load(std::memory_order_acquire) && !p->failed && program_is_plain(*p)) return p.get();
    return nullptr;
}
const Program* program_find(uint64_t key, uint64_t variant) {
    std::lock_guard lk(shader_mu);
    auto it = programs.find(key);
    if (it == programs.end()) return nullptr;
    for (auto& p : it->second)
        if (p->variant == variant && p->ready.load(std::memory_order_acquire) && !p->failed) return p.get();
    return nullptr;
}

void shader_stats(int64_t* translated, int64_t* failed) {
    static int64_t hits_logged;
    if (st_cache_hits.load() >= hits_logged + 500) logf("vk: %lld programs from the program cache", (long long)(hits_logged = st_cache_hits.load()));
    *translated = st_translated, *failed = st_failed;
}
/// (claysong) After the preparation's "N failed" (vk_draw.cpp prepare_run): how many programs each "not translated" line stands
/// for, whenever it stood for any. Those lines stop at kFailNamed programs each; these add up to N, so no failure goes uncounted.
/// where: where those lines are, as a reader at the default level sees it (the networks' are trace lines, hidden there)
void shader_fail_lines() {
    const auto line = [](const char* what, int64_t n, const char* where) {
        if (n > kFailNamed)
            logf("vk: not translated%s: %lld programs (the first %lld named %s)", what, (long long)n, (long long)kFailNamed, where);
        else if (n)
            logf("vk: not translated%s: %lld program%s (named %s)", what, (long long)n, n == 1 ? "" : "s", where);
    };
    line(", a network left out on this card", st_left_out.load(), "at trace level");
    line("", st_not_translated.load(), "above");
    line(", mesh", st_mesh_not_translated.load(), "above");
    line(", a seed stage that does not parse", st_stage_failed.load(), "above");
}
double shader_translate_ms() {
    return st_translate_ns.load() / 1e6;
}
double shader_translate_wait_ms() {
    return st_translate_wait_ns.load() / 1e6;
}

void program_released(const nvn_prog* p) {
    if (!p) return;
    g_cs_peek_gen.fetch_add(1, std::memory_order_release);
    std::lock_guard lk(shader_mu);
    codes.erase(p->serial);
    codes_last_used_ms.erase(p->serial);
}

// ---- (claysong) A guest program as the game makes it (nvnProgramSetShaders), before any draw: vk_programs.cpp. Its stages are
// read from the game's memory and hashed as a draw's are (code_key), but not lowered: only what names the program (the stages'
// code keys) and what its key is made of (graphics_key, mesh_key: the headers). Kept by the program's serial, under a lock of
// their own: the game's thread calls this, and shader_mu is held through whole translations ----
namespace {
std::mutex created_mu;
std::unordered_map<uint64_t, std::vector<Code>> created_codes;
Code read_code_head(const nvn_stage_data& sd) {
    Code c;
    uint8_t ctl[kControlSize];
    uint32_t end = 0;
    if (!sd.control || !sd.data || !host->gpu_read(sd.control, ctl, sizeof ctl) || !control_end(ctl, &end)) return c;
    std::vector<uint8_t> area(end);
    if (!host->gpu_read(sd.data, area.data(), end)) return c;
    uint32_t len;
    uint16_t st;
    std::memcpy(&len, ctl + 0x38, 4);
    std::memcpy(&st, ctl + 0x56, 2);
    c.key = code_key(ctl, area.data(), end);
    c.stage = st;
    if (st == 1) c.words = program_hooks::Words::of(area.data(), area.size()), c.has_words = true;   // (as parse_code)
    const bool graphics = st != 5;
    if (graphics) std::memcpy(c.sph, area.data(), std::min<size_t>(sizeof c.sph, area.size()));
    c.header_only = graphics && len <= kAmpereHeader + 16;
    c.ok = true;
    return c;
}
struct CreatedStages {
    const Code *vs = nullptr, *fs = nullptr, *task = nullptr, *mesh = nullptr, *prim = nullptr, *compute = nullptr;
};
CreatedStages created_stages(const std::vector<Code>& cs) {
    CreatedStages o;
    for (const Code& c : cs) {
        if (c.header_only) o.prim = &c;
        else if (c.stage == 0) o.vs = &c;
        else if (c.stage == 1) o.fs = &c;
        else if (c.stage == 5) o.compute = &c;
        else if (c.stage == 6) o.task = &c;
        else if (c.stage == 7) o.mesh = &c;
    }
    return o;
}
} // namespace

CreatedProgram program_created_read(const nvn_prog& prog) {
    CreatedProgram out;
    std::vector<Code> cs;
    for (uint32_t i = 0; i < prog.nstage && i < 6; i++) {
        Code c = read_code_head(prog.sd[i]);
        if (c.ok) cs.push_back(std::move(c));
    }
    const CreatedStages st = created_stages(cs);
    out.stages = (int)cs.size();
    if (st.compute) {
        out.compute = true, out.codes[0] = st.compute->key;
    } else if (st.mesh) {
        out.mesh = true, out.codes[0] = st.mesh->key, out.codes[1] = st.fs ? st.fs->key : 0;
        out.codes[2] = st.task ? st.task->key : 0, out.codes[3] = st.prim ? st.prim->key : 0;
    } else if (st.vs) {
        out.codes[0] = st.vs->key, out.codes[1] = st.fs ? st.fs->key : 0;
    } else {
        return out;
    }
    out.ok = true;
    {
        std::lock_guard lk(created_mu);
        created_codes[prog.serial] = std::move(cs);
    }
    g_cs_peek_gen.fetch_add(1, std::memory_order_release);
    return out;
}
uint64_t program_created_key(uint64_t serial, const uint32_t vattr[16], const uint8_t color_types[8]) {
    std::lock_guard lk(created_mu);
    const auto it = created_codes.find(serial);
    if (it == created_codes.end()) return 0;
    const CreatedStages st = created_stages(it->second);
    if (st.compute) return st.compute->key;
    if (st.mesh) return mesh_key(st.task, *st.mesh, st.fs, st.prim, color_types);
    if (!st.vs) return 0;
    const auto curve = curve_for(st.fs);
    return graphics_key(*st.vs, st.fs, vattr, color_types, curve.get());
}
void program_created_forget(uint64_t serial) {
    {
        std::lock_guard lk(created_mu);
        created_codes.erase(serial);
    }
    g_cs_peek_gen.fetch_add(1, std::memory_order_release);
}
void program_peek_cache_invalidate() {
    g_cs_peek_gen.fetch_add(1, std::memory_order_release);
}
const Program* program_peek_ready_compute(const nvn_prog& prog) {
    struct CsPeekSlot {
        uint64_t serial = 0, sd0_ctrl = 0, sd0_data = 0, gen = 0;
        const Program* prog = nullptr;
    };
    thread_local CsPeekSlot tls[128]{};
    const bool fast_l1 = cpu_prog_l1_on();
    const uint64_t cur_gen = fast_l1 ? g_cs_peek_gen.load(std::memory_order_acquire) : 0;
    const uint64_t sd0_ctrl = prog.nstage ? prog.sd[0].control : 0;
    const uint64_t sd0_data = prog.nstage ? prog.sd[0].data : 0;
    CsPeekSlot* slot = nullptr;
    if (fast_l1) {
        const uint32_t idx = (uint32_t)(((prog.serial * 0x9E3779B97F4A7C15ull) >> 57) & 127u);
        slot = &tls[idx];
        if (slot->gen == cur_gen && slot->serial == prog.serial &&
            slot->sd0_ctrl == sd0_ctrl && slot->sd0_data == sd0_data) {
            return slot->prog;
        }
    }
    uint64_t key = 0;
    {
        std::lock_guard lk(shader_mu);
        if (const auto cit = codes.find(prog.serial); cit != codes.end()) {
            for (const auto& c : cit->second) {
                if (c && c->stage == 5 && !c->header_only) {
                    key = c->key;
                    break;
                }
            }
        }
    }
    if (!key) {
        std::lock_guard lk(created_mu);
        if (const auto it = created_codes.find(prog.serial); it != created_codes.end()) {
            const CreatedStages st = created_stages(it->second);
            if (st.compute) key = st.compute->key;
        }
    }
    const Program* found = nullptr;
    if (key) {
        std::lock_guard lk(shader_mu);
        const auto pit = programs.find(key);
        if (pit != programs.end()) {
            for (const auto& p : pit->second) {
                if (!p || !p->ready.load(std::memory_order_acquire) || p->failed || p->stages.empty()) {
                    found = nullptr;
                    break;
                }
                if (found) {
                    found = nullptr;
                    break;
                }
                found = p.get();
            }
        }
    }
    if (slot) *slot = {prog.serial, sd0_ctrl, sd0_data, cur_gen, found};
    return found;
}
int64_t shader_translated() {
    return st_translated.load();
}

} // namespace mkwvk
