// (claysong) The parts of the NVN2 program translator (vk_shader.cpp) that change no translated program: none of this is in the
// translator's stamp (CLAYSONG_SHADER_STAMP), so an edit here keeps every player's program cache. What goes here reads the
// translator's output or the game's state and decides nothing the SPIR-V or a program cache record is made of:
//   - the seed file (longshot_shaders.bin) mapped and read in: seed_path, seed_open, seed_close (its stages are hashed by
//     vk_shader.cpp's code_key, so a stage read otherwise is another program, never a stale one);
//   - which kept variant a draw takes (still_valid, RX_VK_VARIANT_SUBSET): the variants and their answers are vk_shader.cpp's;
//   - diagnostics: miss_note, RX_VK_MISS_ANSWERS (miss_diag), RX_VK_IR (dump_ir), RX_VK_DUMP_SPV_* (spv_dump_wants_key).
// Shared declarations: vk_shader_runtime.h. Anything that could change a translation stays in vk_shader.cpp.
#ifndef _WIN32
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#endif
#include <io.h>
#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "shader_recompiler/frontend/ir/program.h"
#include "shader_recompiler/profile.h"   // (W78BoundedSamF16Enabled: answer_now's shape)
#include "vk_paths.h"
#include "vk_internal.h"
#include "vk_progcache.h"
#include "vk_shader.h"
#include "vk_shader_runtime.h"
#ifndef CLAYSONG_ENV_H   // (env_on: the switches' one rule)
#include "claysong_env.h"
#endif

namespace mkwvk {

Seed seed;

bool spv_dump_wants_key(uint64_t key) {
    static const char* dump_dir = getenv("RX_VK_DUMP_SPV_DIR");
    if (!dump_dir || !*dump_dir || !key) return false;
    static const std::vector<std::string> dump_keys = [] {
        std::vector<std::string> out;
        if (const char* e = getenv("RX_VK_DUMP_SPV_KEYS")) {
            for (const char* q = e; *q;) {
                while (*q == ',' || *q == ' ') q++;
                const char* s = q;
                while (*q && *q != ',' && *q != ' ') q++;
                if (q > s) out.emplace_back(s, (size_t)(q - s));
            }
        }
        return out;
    }();
    if (dump_keys.empty()) return false;
    char hex[24];
    snprintf(hex, sizeof hex, "%016llx", (unsigned long long)key);
    for (const std::string& k : dump_keys) {
        if (k == "all") return true;
        if (k.size() <= 16) {
            bool eq = true;
            for (size_t i = 0; i < k.size(); i++) {
                char c = k[i];
                if (c >= 'A' && c <= 'Z') c = (char)(c - 'A' + 'a');
                if (hex[i] != c) { eq = false; break; }
            }
            if (eq) return true;
        }
    }
    return false;
}

/// (RX_VK_VARIANT_SUBSET=1) A variant also stands for the textures bound now when its answers lack only W75's single-mip bit (0x40)
/// or W78's bounded-unorm bit (0x20) that the bound textures have: a clear bit is the plain sample (an implicit LOD, full precision,
/// emit_spirv_image.cpp), right for any texture; only a set bit needs the texture it was made for. Both bits are where a program's
/// variants differ most (721 of 3411 programs in the test phone's list hold variants that differ in nothing else)
bool variant_subset_on() {
    static const bool on = env_on("RX_VK_VARIANT_SUBSET");
    return on;
}
inline bool answer_stands(uint8_t want, uint8_t cur, bool subset) {
    return want == cur || (subset && (want & ~0x60u) == (cur & ~0x60u) && !(want & 0x60u & ~(unsigned)cur));
}
/// (RX_VK_ANSWER_FMT_MEMO, live, off = answer_of as before) answer_of's result kept per thread, so a variant check stops calling
/// handle_is_unorm_or_snorm, whose texture_of takes the registry's mutex, for every single-texture fragment answer (W78 on): 0.41
/// ms a heavy frame (see the profiling notes). answer_of (vk_shader.cpp, stamped: not edited) reads
///   - of the program and answer only their shape: image or not; a fragment stage with desc < 64 or not; there, the implicit-LOD
///     bit and the W78 condition (switch on, not integer, not depth, one texture), as computed below from the same fields;
///   - of the handle: texture_answer (type, integer format: the texture slot's registration), handle_is_single_mip_exact (the
///     slot's levels and view, the sampler slot's filters and anisotropy, the menu's anisotropy row; W75 and RX_VK_FORCE_LINEAR are
///     read once), handle_is_unorm_or_snorm (the slot's format and view format).
/// A registration's every change bumps its slot version (vk_bank.cpp register_texture_copy, texture_released,
/// register_sampler_copy: the same rule texture_answer's and single-mip's own memos rely on), and the versions are read before
/// answer_of: a registration racing the fill keys the entry with the older version, so it misses next time, never hits stale.
/// Key: the whole handle (texture and sampler ids), both versions, the anisotropy row; a slot per shape
std::atomic<uint64_t> st_answer_memo_hits{0}, st_answer_memo_locks{0}, st_answer_memo_fills{0};
uint8_t answer_now(const Program& p, const Program::Answer& a, uint32_t h) {
    if (!h || !live_flag(LF_ANSWER_FMT_MEMO)) return answer_of(p, a, h);
    unsigned shape = 0;
    bool locks = false;   // (answer_of would call handle_is_unorm_or_snorm: a registry lock)
    if (!a.image) {
        shape = 1;
        if (a.stage < p.stages.size()) {
            const Stage& st = p.stages[a.stage];
            if (st.vk_stage == VK_SHADER_STAGE_FRAGMENT_BIT && a.desc < 64u) {
                const auto& d = st.info.texture_descriptors[a.desc];
                locks = Shader::W78BoundedSamF16Enabled() && !d.is_integer && !d.is_depth && d.count == 1;
                shape = 2u + (unsigned)((st.info.implicit_lod_tex_mask >> a.desc) & 1ull) + (locks ? 2u : 0u);
            }
        }
    }
    struct Entry { uint32_t h = 0, tver = 0, sver = 0, aniso = 0; uint8_t have = 0, ans[6]{}; };
    static thread_local std::vector<Entry> memo;   // (ponytail: direct-mapped 4096; a collision is a miss, never a wrong hit)
    if (memo.empty()) memo.resize(4096);
    const uint32_t tver = texture_slot_version((int)(h & 0xFFFFFu)), sver = sampler_slot_version((int)(h >> 20 & 0xFFFu));
    const uint32_t aniso = sampler_aniso_override();
    Entry& e = memo[(h * 0x9E3779B1u) >> 20];
    if (e.h == h && e.tver == tver && e.sver == sver && e.aniso == aniso) {
        if (e.have >> shape & 1u) {
            st_answer_memo_hits.fetch_add(1, std::memory_order_relaxed);
            if (locks) st_answer_memo_locks.fetch_add(1, std::memory_order_relaxed);
            return e.ans[shape];
        }
    } else {
        e = {h, tver, sver, aniso, 0, {}};
    }
    const uint8_t ans = answer_of(p, a, h);
    e.ans[shape] = ans, e.have |= (uint8_t)(1u << shape);
    st_answer_memo_fills.fetch_add(1, std::memory_order_relaxed);
    return ans;
}
/// Whether the textures bound now answer what the variant's translation was told (a variant whose translation
/// asked nothing stands for any, and an unbound slot takes any)
bool still_valid(const NvnState& s, const Program& p, bool subset) {
    for (const Program::Answer& a : p.answers) {
        if (!a.image && a.stage < p.stages.size()) {
            const Stage& st = p.stages[a.stage];
            if (a.desc < st.info.texture_descriptors.size()) {
                const auto& d = st.info.texture_descriptors[a.desc];
                if (d.count > 1) {
                    bool any_nonzero = false;
                    const bool sm = is_depth_table_single_mip_cand(st, a.desc) &&
                                    handle_table_is_single_mip_exact(s, st, d, p.key, &any_nonzero);
                    if (!any_nonzero) continue;
                    const uint8_t cur = canonical_answer(p, a, (uint8_t)((uint8_t)d.type | (sm ? 0x40u : 0u)));
                    if (!answer_stands(a.type, cur, subset)) return false;
                    continue;
                }
            }
        }
        const uint32_t h = answer_handle(s, p, a);
        if (h && !answer_stands(a.type, canonical_answer(p, a, answer_now(p, a, h)), subset)) return false;
    }
    return true;
}

bool program_still_valid(const NvnState& s, const Program& p) { return still_valid(s, p); }
// ---- (RX_VK_MISS_ANSWERS=<n>, diagnostics only, default off) For the first n misses in play: what the bound textures answer now
// beside each variant of the program in memory or read from the program cache (program_cache_load ran before), the slots that differ
// and their bits (0x20 W78 unorm, 0x40 W75 single mip, 0x80 integer, 0x1f the type), each differing slot's texture as the game
// registered it (levels, format, view, slot version, sampler) and whether its upload was put off lately (a placeholder bound).
// With no variant: the same stages under other program keys. When the miss's translation ends: its answers, and whether a variant
// with the same answers was there already (still_valid refused its own answers) or was made in play before (dropped and made
// again) ----
int64_t texture_deferred_ago(uint64_t gpu);   // (vk_texture.cpp: frames since the texture at gpu was put off, -1 never)
namespace miss_diag {
int limit() {
    static const int n = [] { const char* e = getenv("RX_VK_MISS_ANSWERS"); return e ? atoi(e) : 0; }();
    return n;
}
std::atomic<int> told{0};
std::mutex mu;
struct Watch { uint64_t key; int id; std::vector<uint64_t> had; };
std::unordered_map<const Program*, Watch> watch;
std::unordered_set<uint64_t> made_in_play;   // (key ^ variant mixed: what play's misses made)
void texture_note(char* out, size_t n, uint32_t h) {
    nvn_tex t{};
    nvn_view v{};
    bool hv = false;
    const int id = (int)(h & 0xFFFFFu), sid = (int)(h >> 20 & 0xFFFu);
    if (!texture_of(id, &t, &v, &hv)) { snprintf(out, n, "slot %d not registered", id); return; }
    nvn_samp_par sp{};
    const bool hs = sampler_of(sid, &sp);
    snprintf(out, n, "slot %d v%u: fmt %#x levels %u %ux%u%s view %s(fmt %#x base %u n %u); sampler %d %s(min %u mag %u aniso %.0f); "
             "put off %lld frames ago", id, texture_slot_version(id), t.d.format, t.d.levels, t.d.width, t.d.height,
             hv ? "" : " no", hv ? "" : "-", hv && v.set_format ? v.format : 0, hv && v.set_levels ? v.base_level : 0,
             hv && v.set_levels ? v.nlevels : 0, sid, hs ? "" : "unregistered ", hs ? sp.minf : 0, hs ? sp.magf : 0, hs ? sp.aniso : 0.f,
             (long long)texture_deferred_ago(t.gpu));
}
void answers_note(std::string& out, const std::vector<Program::Answer>& answers) {
    char b[32];
    for (const Program::Answer& a : answers) {
        snprintf(b, sizeof b, " %u.%s%u=%02x", a.stage, a.image ? "i" : "", a.desc, a.type);
        out += b;
    }
}
/// (under shader_mu, before miss_note)
void miss(const NvnState& s, uint64_t key, const uint64_t codes[2], Program* made, const std::vector<std::unique_ptr<Program>>& variants) {
    const int lim = limit();
    if (lim <= 0 || told.load(std::memory_order_relaxed) >= lim) return;
    const int id = told++;
    if (id >= lim) return;
    std::vector<uint64_t> had;
    size_t i = 0;
    for (const auto& vp : variants) {
        const Program& v = *vp;
        if (&v == made) continue;
        had.push_back(v.variant);
        if (++i > 8 || !v.ready.load(std::memory_order_acquire) || v.failed) continue;
        std::string all;
        answers_note(all, v.answers);
        int diff = 0;
        std::string slots;
        for (const Program::Answer& a : v.answers) {
            if (!answers_fit(v, {a})) continue;
            const Stage& st = v.stages[a.stage];
            if (!a.image && st.info.texture_descriptors[a.desc].count > 1) continue;   // (a handle table: still_valid's own rule)
            const uint32_t h = answer_handle(s, v, a);
            if (!h) continue;
            const uint8_t cur = canonical_answer(v, a, answer_of(v, a, h));
            if (cur == a.type) continue;
            if (diff++ >= 6) continue;
            char b[400];
            texture_note(b, sizeof b, h);
            char head[96];
            snprintf(head, sizeof head, "\n    %u.%s%u: play %02x, variant %02x, bits %02x; ", a.stage, a.image ? "i" : "", a.desc, cur, a.type,
                     cur ^ a.type);
            slots += head, slots += b;
        }
        logf("vk: miss answers #%d: %016llx variant %zu of %zu %016llx%s: %zu answers, %d differ:%s%s", id, (unsigned long long)key, i,
             variants.size() - (made ? 1 : 0), (unsigned long long)v.variant, program_modules_dropped(v) ? " (modules dropped)" : "",
             v.answers.size(), diff, all.c_str(), slots.c_str());
    }
    if (had.empty()) {   // (the same stages under other keys: the inputs, colour types or a curve differ)
        std::string other;
        int n = 0;
        for (const auto& kv : programs)
            for (const auto& p : kv.second)
                if (p && p->codes[0] == codes[0] && p->codes[1] == codes[1] && kv.first != key) {
                    char b[64];
                    if (n++ < 6) snprintf(b, sizeof b, " %016llx/%016llx", (unsigned long long)kv.first, (unsigned long long)p->variant), other += b;
                    break;
                }
        logf("vk: miss answers #%d: %016llx: no variant under this key; the same stages under %d other keys:%s", id, (unsigned long long)key, n,
             other.c_str());
    }
    if (made) {
        std::lock_guard lk(mu);
        watch[made] = {key, id, std::move(had)};
    }
}
/// (when a translation ends: the miss's variant, made)
void made(const Program& p) {
    if (limit() <= 0) return;
    Watch w;
    bool again;
    {
        std::lock_guard lk(mu);
        const auto it = watch.find(&p);
        if (it == watch.end()) return;
        w = std::move(it->second);
        watch.erase(it);
        again = !made_in_play.insert(p.key ^ (p.variant * 0x9E3779B97F4A7C15ull)).second;
    }
    const bool same = std::find(w.had.begin(), w.had.end(), p.variant) != w.had.end();
    std::string all;
    answers_note(all, p.answers);
    logf("vk: miss answers #%d: %016llx made variant %016llx%s%s (%zu answers, %zu questions):%s", w.id, (unsigned long long)w.key,
         (unsigned long long)p.variant, p.failed ? " (failed)" : "",
         same ? ": a variant with the same answers was there (refused by still_valid)" : again ? ": made in play before (dropped since)" : "",
         p.answers.size(), p.questions.size(), all.c_str());
}
}  // namespace miss_diag

/// RX_VK_IR=<program key>[,...] (hex, a prefix is enough): the stages' Eden IR written to ir_<key>_<stage>.txt in the
/// working folder when the program is translated (diagnostics)
void dump_ir(const Program& p, const char* stage, const Shader::IR::Program& prog, uint64_t code_key) {
    static const char* want = getenv("RX_VK_IR");
    if (!want) return;
    char key[24], alt[24];
    snprintf(key, sizeof key, "%016llx", (unsigned long long)p.key);
    snprintf(alt, sizeof alt, "%016llx", (unsigned long long)code_key);   // (claysong: or the stage code's own key)
    bool match = false;
    for (const char* q = want; *q;) {
        const char* e = q;
        while (*e && *e != ',') e++;
        if (e > q && (!strncmp(key, q, (size_t)(e - q)) || (code_key && !strncmp(alt, q, (size_t)(e - q))))) match = true;
        q = *e ? e + 1 : e;
    }
    if (!match) return;
    char path[96];
    snprintf(path, sizeof path, "ir_%s_%s.txt", key, stage);
    if (FILE* f = fopen(path, "w")) {
        const std::string text = Shader::IR::DumpProgram(prog);
        fwrite(text.data(), 1, text.size(), f);
        fclose(f);
        logf("vk: IR of program %s, %s stage, written to %s", key, stage, path);
    }
}

/// A program translated in play: what it was (the shader precompile leaves none of these to be met)
static std::unordered_set<uint64_t> seed_keys;   // (RX_VK_SEED_CHECK=1: the seed's stages, for miss_note)
void miss_note(uint64_t key, const char* what, uint64_t a, uint64_t b, const NvnState& s, const uint8_t color_types[8], size_t others) {
    static std::atomic<int> told{0};
    if (told++ >= 1500) return;
    char attrs[20]{};
    for (int i = 0; i < 16; i++) attrs[i] = (char)('0' + (int)attribute_type_of(s.vattr[i]));
    logf("vk: in play: %s %016llx (%016llx%s %016llx%s), inputs %s, outputs %02x %02x %02x %02x %02x %02x %02x %02x, %zu other variants", what,
         (unsigned long long)key, (unsigned long long)a, seed_keys.count(a) ? "+" : "", (unsigned long long)b, seed_keys.count(b) ? "+" : "", attrs,
         color_types[0], color_types[1], color_types[2],
         color_types[3], color_types[4], color_types[5], color_types[6], color_types[7], others);
}

std::string seed_path() { return data_file_migrated("claysong_shaders.bin", "longshot_shaders.bin"); }

#ifndef _WIN32
/// (claysong) The seed mapped read-only into blob, its pages asked ahead 4 MB at a time under the scanning progress, as the read
/// went. False: not mapped (no file, or the mapping refused), and blob left empty
static bool seed_map(SeedBlob& blob) {
    const int fd = open(seed_path().c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    struct stat st{};
    void* at = MAP_FAILED;
    if (fstat(fd, &st) == 0 && st.st_size >= 16) at = mmap(nullptr, (size_t)st.st_size, PROT_READ, MAP_PRIVATE, fd, 0);
    close(fd);   // (the mapping keeps the file)
    if (at == MAP_FAILED) return false;
    blob.mapped = (const uint8_t*)at, blob.mapped_size = (size_t)st.st_size;
    const size_t total_mb = (blob.mapped_size + (1 << 20) - 1) >> 20;
    constexpr size_t kChunk = 4 << 20;
    for (size_t done = 0; done < blob.mapped_size; done += kChunk) {
        prepare_poll_pause();
        if (prepare_stopped()) return blob.clear(), true;   // (stopped: no seed, as a read stopped part way)
        madvise((void*)(blob.mapped + done), std::min(kChunk, blob.mapped_size - done), MADV_WILLNEED);
        prepare_progress_tick("scanning", std::min(done + kChunk, blob.mapped_size) >> 20, total_mb, "items", false);
    }
    return true;
}
#endif
size_t seed_open() {
    seed.blob.clear();   // (claysong: an open after an open lets the first mapping go)
#ifndef _WIN32
    if (seed_map(seed.blob)) {
        if (!seed.blob.empty() && memcmp(seed.blob.data(), "HKSEED01", 8)) seed.blob.clear();
        if (!seed.blob.empty()) prepare_progress_tick("scanning", (seed.blob.size() + (1 << 20) - 1) >> 20,
                                                      (seed.blob.size() + (1 << 20) - 1) >> 20, "items", true);
    } else
#endif
    if (FILE* f = fopen(seed_path().c_str(), "rb")) {
        _fseeki64(f, 0, SEEK_END);
        const int64_t fbytes = _ftelli64(f);
        _fseeki64(f, 0, SEEK_SET);
        if (fbytes >= 16) {
            seed.blob.heap.resize((size_t)fbytes);
            const size_t total_mb = (size_t)((fbytes + (1 << 20) - 1) >> 20);
            constexpr size_t kChunk = 4 << 20;
            size_t got_total = 0;
            bool ok = true;
            while (got_total < seed.blob.heap.size()) {
                prepare_poll_pause();
                if (prepare_stopped()) { ok = false; break; }
                const size_t want = std::min(kChunk, seed.blob.heap.size() - got_total);
                const size_t n = fread(seed.blob.heap.data() + got_total, 1, want, f);
                if (n == 0) { ok = false; break; }
                got_total += n;
                prepare_progress_tick("scanning", got_total >> 20, total_mb, "items", false);
            }
            if (!ok || got_total != seed.blob.heap.size() || memcmp(seed.blob.data(), "HKSEED01", 8))
                seed.blob.clear();
            else
                prepare_progress_tick("scanning", total_mb, total_mb, "items", true);
        }
        fclose(f);
    }
    if (seed.blob.empty()) return 0;
    static const bool seed_check = env_on("RX_VK_SEED_CHECK");
    disk_init();
    disk_listing = true;
    size_t at = 16;
    // (claysong) every count, size and index is checked against the file before it is used: a file cut short or made
    // wrong is no seed, never a read past it
    const size_t size = seed.blob.size();
    const auto u32 = [](size_t pos) { uint32_t v; std::memcpy(&v, seed.blob.data() + pos, 4); return v; };
    const auto bad = [] {
        seed.blob.clear(), seed.stages.clear(), seed.programs.clear(), seed.index.clear();
        disk_listing = false;
        return (size_t)0;
    };
    const uint32_t nprograms = u32(8), nstages = u32(12);
    if (nstages > (size - 16) / 20 || nprograms > (size - 16) / 4) return bad();
    seed.stages.resize(nstages);
    const size_t scan_total = (size_t)nstages + (size_t)nprograms;
    size_t scan_idx = 0;
    for (SeedStage& st : seed.stages) {
        if ((scan_idx & 255) == 0) {
            prepare_poll_pause();
            if (prepare_stopped()) return bad();
            prepare_progress_tick("scanning", scan_idx, scan_total, "shaders", false);
        }
        scan_idx++;
        if (size - at < 20) return bad();
        const uint32_t csize = u32(at + 12), bytes = u32(at + 16);
        if (csize > size - at - 20 || bytes > size - at - 20 - csize) return bad();
        st.stage = u32(at + 8);
        st.control = at + 20;
        st.code = st.control + csize;
        at = st.code + bytes;
        if (csize < kControlSize || !control_end(seed.blob.data() + st.control, &st.end) || st.end > bytes) {
            st.end = 0;   // (not one this game's programs can be)
            continue;
        }
        st.key = code_key(seed.blob.data() + st.control, seed.blob.data() + st.code, st.end);
        // (only for RX_VK_SEED_CHECK, whose miss_note reads it: a seed opened in play (prepare_background) filled it while the
        // replay's misses read it, an unordered_set rehashed under a reader)
        if (seed_check) seed_keys.insert(st.key);
        seed.index.emplace(st.key, (uint32_t)(&st - seed.stages.data()));
        std::memcpy(st.sph, seed.blob.data() + st.code, std::min<size_t>(sizeof st.sph, st.end));
    }
    seed.programs.resize(nprograms);
    for (auto& list : seed.programs) {
        if ((scan_idx & 255) == 0) {
            prepare_poll_pause();
            if (prepare_stopped()) return bad();
            prepare_progress_tick("scanning", scan_idx, scan_total, "shaders", false);
        }
        scan_idx++;
        if (size - at < 4) return bad();
        const uint32_t n = u32(at);
        if (n > (size - at - 4) / 4) return bad();
        list.resize(n);
        if (n) std::memcpy(list.data(), seed.blob.data() + at + 4, (size_t)n * 4);
        for (const uint32_t k : list)
            if (k >= nstages) return bad();
        at += 4 + (size_t)n * 4;
    }
    prepare_progress_tick("scanning", scan_total, scan_total, "shaders", true);
    return seed.programs.size();
}

void seed_close() {
    seed = Seed{};
    disk_listing = false;
}

} // namespace mkwvk
