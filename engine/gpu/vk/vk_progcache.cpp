// (claysong) The program cache: longshot_programs.bin (and its .idx) beside the game, what translation made, kept between runs; its
// reads for play, the precompile, the prediction and the prepare; and the sizes of the prepare's worker pools.
//
// Not part of the translator stamp (builder/crates/build-compile/src/generated/shader_stamp.rs: vk_shader.cpp, vk_bank.cpp, vk_state.h and the recompiler's
// folders): a change here keeps every player's translated programs. What the cache is good for is program_cache_stamp: the
// translator's stamp (translator_stamp, vk_shader.cpp) and kProgramCacheFormat below. A change to what a record holds or how it is
// laid out (put_head/get_head, put_info/get_info, program_cache_save/program_cache_read, the file and index heads) must raise
// kProgramCacheFormat: a cache of the old format is then not read, and the next start prepares again. That includes the types
// written as they lie in memory: Program::Answer, the questions, Stage::c1 and the head's words (vk_shader.h, which the translator
// stamp does not cover); the static_asserts beside kProgramCacheFormat stop a build whose layout of those changed, so that it is
// raised. (Shader::Info, also written as it lies, is the recompiler's: its folders are in the translator stamp.) longshot_prepared.bin
// is stamped with program_cache_stamp too, so it goes with it. The pipeline side is judged apart: the driver's pipeline cache, the
// .built record, the module identifiers and the prediction's keys and sample by pipelines_stamp_ok (this translator under any
// format up to this one: a format change leaves the SPIR-V, the program keys and their variants as they were), and the driver's
// pipeline cache, across a translator change too, within its bound (pcache_stamp.h). The pipeline notes have a stamp of their own
// (vk_draw.cpp notes_stamp): they hold what the game asked, and a note whose key this translator makes otherwise is passed over
// (note_key_holds). So no format bump drops the pipeline side
#ifndef _WIN32
#include <fcntl.h>
#include <sys/file.h>
#include <unistd.h>
#include <dlfcn.h>
#ifdef __ANDROID__
#include <malloc.h>
#endif
#else
#include <fcntl.h>   // (_O_RDONLY: open_shared)
#endif
#include <io.h>
#include <algorithm>
#include <array>
#include <atomic>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <functional>
#include <future>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <type_traits>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "zstd.h"

#include "shader_recompiler/shader_info.h"
#include "claysong_env.h"
#include "fallback_loaded.h"
#include "start_steps.h"
#include "fallback_size_policy.h"
#include "fallback_lanes.h"
#include "vk_paths.h"
#include "spirv_pack.h"
#include "vk_internal.h"
#include "vk_progcache.h"
#include "prepare_workers.h"
#include "threaded_rendering.h"   // (claysong: usable_cores counts by threaded::cores_of)
#include "vk_programs.h"

namespace mkwvk {

/// (claysong) The cache's own format: raise it with any change to what a record holds or how the file or its index is laid out.
/// 2: a stage's SPIR-V may be a reference into the shader store (spirv_pack.h), and the file's head names the store
/// 3: the reference keeps the words' hash too, which a read of them checks
/// 4: the references name places in the compressed store (spirv.zpack): a cache naming a spirv.pack starts over
constexpr uint32_t kProgramCacheFormat = 4;
// (what a record holds as it lies in memory, as format 1 has it: a build that changes one stops here. Raise kProgramCacheFormat, then
// change these to the new layout)
static_assert(sizeof(Program::Answer) == 6 && offsetof(Program::Answer, stage) == 0 && offsetof(Program::Answer, desc) == 2 &&
              offsetof(Program::Answer, type) == 4 && offsetof(Program::Answer, image) == 5 &&
              std::is_trivially_copyable_v<Program::Answer>, "Program::Answer's layout is in the program cache's records");
static_assert(std::is_same_v<decltype(Program::answers), std::vector<Program::Answer>>, "the answers are written whole");
static_assert(std::is_same_v<decltype(Program::questions), std::vector<uint8_t>>, "the questions are written as bytes");
static_assert(std::is_same_v<decltype(Stage::c1), std::vector<uint8_t>>, "Stage::c1 is written as bytes");
static_assert(std::is_same_v<decltype(Stage::nvn_stage), int> && sizeof(Stage::vk_stage) == 4, "a stage's two words");
static_assert(std::is_same_v<decltype(Program::workgroup), std::array<uint32_t, 3>> &&
              std::is_same_v<decltype(Program::shared_memory), uint32_t> &&
              std::is_same_v<decltype(Program::fallback_vertices_per_workgroup), uint32_t> &&
              std::is_same_v<decltype(Program::fallback_record_words), uint32_t> &&
              std::is_same_v<decltype(Program::fallback_payload_words), uint32_t> &&
              std::is_same_v<decltype(Program::fallback_task_threads), uint32_t>, "the record head's words (put_head)");

/// The program cache's stamp for this translator had its format been `format`
uint64_t program_cache_stamp_of(uint32_t format) {
    uint64_t h = translator_stamp();
    for (size_t i = 0; i < sizeof format; i++) h = (h ^ ((const uint8_t*)&format)[i]) * 1099511628211ull;
    return h;
}

uint64_t program_cache_stamp_live() {
    return program_cache_stamp_of(kProgramCacheFormat);
}

uint64_t program_cache_stamp() {
    static const uint64_t stamp = program_cache_stamp_of(kProgramCacheFormat);
    return stamp;
}

/// Whether a file of the pipeline side stamped `stamp` was made for this translator, by this program cache format or an earlier
/// one. A format change is about how longshot_programs.bin lays out its records, not about the SPIR-V: the pipelines the driver
/// keeps, the notes of which ones play made, the module identifiers and the prediction's keys are all as good as before.
/// (#1809 raised the format from 1 to 3 and nightly-622's first start dropped them all with the program file: the preparation
/// built every pipeline again with nothing in the driver's cache, hours on AMD, though every one of them was still there)
bool pipelines_stamp_ok(uint64_t stamp) {
    if (stamp == program_cache_stamp()) return true;
    static const std::array<uint64_t, kProgramCacheFormat> earlier = [] {   // (made once, as program_cache_stamp is)
        std::array<uint64_t, kProgramCacheFormat> s{};
        for (uint32_t format = 1; format < kProgramCacheFormat; format++) s[format] = program_cache_stamp_of(format);
        return s;
    }();
    for (uint32_t format = 1; format < kProgramCacheFormat; format++)
        if (stamp == earlier[format]) return true;
    return false;
}

// ---- (claysong) The program cache, longshot_programs.bin beside the executable: what translation made, by the key of the
// stages' code and inputs. A program met for the first time stopped the frame for its translation, 9 s of it each run,
// the long stutters when walking somewhere (replay workers in jobs_wait for up to 150 ms). The pipelines themselves were
// already kept (longshot_vk_pipelines.bin). Written as made; good for this translator (CLAYSONG_SHADER_STAMP) and these switches only
// (a file made by another starts again). RX_VK_NO_PROGRAM_CACHE=1: off ----
std::mutex disk_mu;
// (read as wanted: with every program of the game in it the file is gigabytes, and it was read into memory whole)
FILE* disk_in = nullptr;
std::string disk_path;   // (longshot_programs.bin: the precompile opens it once a thread)
std::unordered_map<uint64_t, std::vector<DiskRecord>> disk_records;
// (claysong) the records program_cache_load and program_cache_load_some took out of disk_records as they read them in: still in the
// file, and still kept programs to the prediction (program_cache_each). Without them a first start's prediction saw none of the
// programs the state list's notes name, which its own preparation had just read in: "predicted 0 pipelines" on every new build
std::unordered_map<uint64_t, std::vector<DiskRecord>> disk_taken;
FILE* disk_out = nullptr;
// (the records' heads, in the file's order, in longshot_programs.idx beside it: see disk_init)
FILE* disk_idx = nullptr;
bool disk_listing = false;
bool disk_on = false;
bool disk_zstd = false;   // (claysong) RX_VK_PROGRAM_CACHE_ZSTD=1: records compressed with zstd, longshot_programs.zst.bin

static void g2_pan_smooth_warm_progcache(FILE* f) {
#ifndef _WIN32
    if (live_flag(LF_G2_PAN_SMOOTH) == 0 || disk_path.empty()) return;
    static std::atomic<bool> started{false};
    if (started.exchange(true, std::memory_order_acq_rel)) return;
    const int rc = f ? posix_fadvise(fileno(f), 0, 0, POSIX_FADV_WILLNEED) : -1;
    std::string warm_path = disk_path;
    std::thread([warm_path = std::move(warm_path), rc]() {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        const int fd = open(warm_path.c_str(), O_RDONLY | O_CLOEXEC);
        int64_t total = 0;
        if (fd >= 0) {
            std::vector<uint8_t> buf(256u << 10);
            for (;;) {
                const ssize_t n = read(fd, buf.data(), buf.size());
                if (n <= 0) break;
                total += n;
            }
            close(fd);
        }
        logf("vk: g2_pan_smooth: fadvise=%d progcache_warm_mb=%lld", rc, (long long)(total >> 20));
    }).detach();
#else
    (void)f;
#endif
}
// (claysong) The shader store (spirv_pack.h): each stage's SPIR-V kept once for all the player's game folders, the record naming
// its place. A stage's code in a record is [u64 words][the words], as format 1 had it, or [u64 words | kStoreWords][i64 place]
// [u64 hash a][u64 hash b] for words in the store (spirv_pack::hash_words: the store gives only those words for it). The file's head names the store its records name (its second word, 0: none), and a file of another
// store starts over (a store made again, the variable naming another, or no record of where the file's store is), except a
// file whose record (claysong_shader_store_ref.txt) names its store and that store is out of reach this run: kept as it is, this
// run uses a separate writable cache (disk_init). Not with RX_VK_PROGRAM_CACHE_ZSTD, whose records are compressed whole
// (never destroyed, as the other globals here: its files closed at a DLL's detach after ExitProcess could wait on a stream lock
// a compile thread ended holding)
spirv_pack::Store* store = new spirv_pack::Store;
bool store_on = false;
constexpr uint64_t kStoreWords = 1ull << 63;
/// (on a stage's or a program's code_at: the words are at this place in the store, not in longshot_programs.bin)
constexpr int64_t kInStore = 1ll << 62;
std::atomic<int64_t> st_cache_hits{0};
constexpr uint32_t kDiskMagic = 0x31505348;
constexpr uint32_t kDiskMagicZstd = 0x32505348;   // ("HSP2": a 20-byte record head, key, stored size, kind)
constexpr uint32_t kIdxMagic = 0x58495048;   // ("HPIX", then a version and the cache's stamp; 20 bytes a record: key, size, kind)
constexpr uint32_t kIdxVersion = 1;
constexpr size_t kIdxEntry = 20;
// (the index's kind word is the record's first flags word: bits 0-3 are compute/mesh/fallback/fallback_task)
constexpr uint32_t kCompressedKind = 16;   // (a zstd record: 8-byte unpacked size, then the frame)
constexpr size_t kZstdHead = 20;           // (the zstd cache's record head: key, stored size, kind; the old cache's is 16)

void idx_put(std::vector<uint8_t>& o, uint64_t key, uint64_t size, uint32_t kind) {
    uint8_t e[kIdxEntry];
    std::memcpy(e, &key, 8), std::memcpy(e + 8, &size, 8), std::memcpy(e + 16, &kind, 4);
    o.insert(o.end(), e, e + kIdxEntry);
}
/// (disk_mu held, or at the start) the index made again whole, for these records in the file's order, and left open to add to
void idx_write(const std::string& path, uint64_t stamp, const std::vector<std::pair<uint64_t, DiskRecord>>& order) {
    if (disk_idx) fclose(disk_idx), disk_idx = nullptr;
    std::vector<uint8_t> o;
    o.reserve(16 + order.size() * kIdxEntry);
    const uint32_t h[2] = {kIdxMagic, kIdxVersion};
    o.insert(o.end(), (const uint8_t*)h, (const uint8_t*)h + 8);
    o.insert(o.end(), (const uint8_t*)&stamp, (const uint8_t*)&stamp + 8);
    for (const auto& [key, d] : order) idx_put(o, key, d.size, d.kind);
    FILE* f = fopen(path.c_str(), "wb");
    if (!f) return;
    const bool ok = fwrite(o.data(), 1, o.size(), f) == o.size() && fflush(f) == 0;
    fclose(f);
    if (ok) disk_idx = fopen(path.c_str(), "ab");
    else remove(path.c_str());   // (a short one would only be read as far as it goes, but the next start makes it again anyway)
}


// (claysong) The per-user copy of a prepared program cache, beside the shader store whose SPIR-V its records name: what the
// last preparation of this translator made (program_cache_publish), the start of a game folder that has none of its own
// (disk_init), so that a new folder, or a new build of an unchanged translator, translates nothing again. Named under the
// store's names of format 1 (spirv.pack.*, spirv.idx.*; not yet the launcher's names for the files of now) so that the launcher's Free up space and its count of the store take them
// with it (ClaysongLauncher ShaderCaches.StoreFiles), and a store made again leaves no copy naming its old blobs: a copy of
// another store is dropped by disk_init's own check of the file's head anyway. A copy is written beside its place and put
// there whole (rename): a Claysong reading the old one keeps it, and the folder's own file is never shared between two
// Claysongs (its lock below)
std::string seed_path(bool idx, uint64_t stamp) {
    char name[64];
    snprintf(name, sizeof name, "%s.programs-%016llx", idx ? "spirv.idx" : "spirv.pack", (unsigned long long)stamp);
    return (std::filesystem::path(store->folder()) / name).string();
}
/// path opened to read, another program free to rename a file over it meanwhile (Windows: FILE_SHARE_DELETE, so a Claysong
/// publishing a new copy under the store's lock is not refused while this one copies the old one out): nullptr when it can't be
FILE* open_shared(const std::string& path) {
#ifdef _WIN32
    const HANDLE h = CreateFileA(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                                 OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (h == INVALID_HANDLE_VALUE) return nullptr;
    const int fd = _open_osfhandle((intptr_t)h, _O_RDONLY | _O_BINARY);
    if (fd < 0) {
        CloseHandle(h);
        return nullptr;
    }
    FILE* f = _fdopen(fd, "rb");
    if (!f) _close(fd);
    return f;
#else
    return fopen(path.c_str(), "rb");
#endif
}
/// The name a copy is written under before it is renamed to its place: this process's own, so two Claysongs copying at once
/// never write one file; the store's prune takes such a name only once it is an hour old (spirv_pack::prune_program_copies)
std::string fresh_name(const std::string& to) { return to + ".new-" + std::to_string((unsigned long)GetCurrentProcessId()); }
/// Everything `from` holds, from its start, written to fresh: true when all of it was
bool copy_out(FILE* from, const std::string& fresh) {
    FILE* to = fopen(fresh.c_str(), "wb");
    if (!to) return false;
    std::vector<char> buf(1 << 20);
    bool ok = _fseeki64(from, 0, SEEK_SET) == 0;
    size_t copied_mb = 0;
    for (size_t n; ok && (n = fread(buf.data(), 1, buf.size(), from)) > 0;) {
        ok = fwrite(buf.data(), 1, n, to) == n;
        copied_mb++;
        prepare_progress_tick(nullptr, copied_mb, 0, "items", false);
    }
    ok = ok && !ferror(from);
    ok = fclose(to) == 0 && ok;
    if (!ok) remove(fresh.c_str());
    return ok;
}
/// fresh renamed to `to` (over it): true when it was; else fresh removed
bool put_in_place(const std::string& fresh, const std::string& to) {
    std::error_code ec, ignored;
    std::filesystem::rename(fresh, to, ec);
    if (ec) std::filesystem::remove(fresh, ignored);
    return !ec;
}
/// Whether the file at path is a program cache of this stamp, by its head
bool cache_of_stamp(const std::string& path, uint32_t magic, uint64_t stamp) {
    FILE* f = fopen(path.c_str(), "rb");
    if (!f) return false;
    uint32_t head[2]{};
    uint64_t kept = 0;
    const bool same = fread(head, 4, 2, f) == 2 && fread(&kept, 8, 1, f) == 1 && head[0] == magic && kept == stamp;
    fclose(f);
    return same;
}
/// (claysong) A folder with no program cache of this translator and no store copy (Android writes none, program_cache_publish):
/// another setup's cache beside it (programs-<key>.bin), of this stamp, copied in with its index as the start, as the store's
/// copy would be. True when one was
bool begin_from_sibling(const std::string& path, const std::string& idx_path, uint32_t magic, uint64_t stamp) {
    namespace fs = std::filesystem;
    std::error_code ec;
    const fs::path me(path);
    for (fs::directory_iterator it(me.parent_path(), ec), end; !ec && it != end; it.increment(ec)) {
        const fs::path p = it->path();
        const std::string name = p.filename().string();   // (programs-<16 hex>.bin, never a .zst/.fallback one or a temporary)
        if (p == me || name.size() != 29 || name.rfind("programs-", 0) != 0 || p.extension() != ".bin") continue;
        if (!cache_of_stamp(p.string(), magic, stamp)) continue;
        FILE* from = fopen(p.string().c_str(), "rb");
        if (!from) continue;
        const std::string fresh = fresh_name(path), fresh_idx = fresh_name(idx_path);
        const bool ok = copy_out(from, fresh) && put_in_place(fresh, path);
        fclose(from);
        if (!ok) continue;
        FILE* idx = fopen(fs::path(p).replace_extension(".idx").string().c_str(), "rb");
        if (!idx || !copy_out(idx, fresh_idx) || !put_in_place(fresh_idx, idx_path)) remove(idx_path.c_str());   // (then read without one)
        if (idx) fclose(idx);
        logf("vk: program cache %s: begun from %s (another setup's cache of this translator)", path.c_str(), name.c_str());
        return true;
    }
    return false;
}
/// The store the cache at path names in its head (its second word) when the head is of this stamp: 0 for none, or another stamp
uint32_t cache_store_of(const std::string& path, uint32_t magic, uint64_t stamp) {
    FILE* f = fopen(path.c_str(), "rb");
    if (!f) return 0;
    uint32_t head[2]{};
    uint64_t kept = 0;
    const bool same = fread(head, 4, 2, f) == 2 && fread(&kept, 8, 1, f) == 1 && head[0] == magic && kept == stamp;
    fclose(f);
    return same ? head[1] : 0;
}

// (claysong) The shader store a folder's cache was written with: <cache folder>/claysong_shader_store_ref.txt, one line, the
// store's id (8 hex digits), a space and its folder (absolute). Since #2629 / #2632 longshot-builder prepares in a store of
// its own (<its cache>/shader-store) and names it to the games it starts (LONGSHOT_SHADER_STORE). A game started by itself
// (from its folder, a developer's tools, a test harness) has no variable and opens the player's default store
// (spirv_pack::default_dir), where the cache's programs are not: the cache started over, every prepared program of the build
// lost. So every start that opens a store writes it here, and a start with no variable opens the folder written here first
// (disk_init). The id says which store the record is of: one of another store than the cache's head names (a write of it
// that failed after the cache moved to another store) says nothing about where the cache's is. Written through a file of
// this process's own and a rename, and only when it changes
std::string store_record_path() { return cache_path("claysong_shader_store_ref.txt"); }
/// The record's line, without its line end; "" for none (no record, an empty one, or more than one line)
std::string store_record_line() {
    std::string s;
    std::error_code ec;
    if (!std::filesystem::is_regular_file(std::filesystem::path(store_record_path()), ec)) return s;   // (a pipe: never read)
    if (FILE* f = fopen(store_record_path().c_str(), "rb")) {
        char buf[4096];
        const size_t n = fread(buf, 1, sizeof buf, f);
        fclose(f);
        if (n < sizeof buf) s.assign(buf, n);
    }
    if (!s.empty() && s.back() == '\n') s.pop_back();   // (one line end, as write_store_record writes it; a CR before it too)
    if (!s.empty() && s.back() == '\r') s.pop_back();
    return s.find_first_of("\r\n") == std::string::npos ? s : std::string();
}
struct StoreRecord {
    uint32_t id = 0;
    std::string folder;   // ("": no record, or not one of this form)
};
StoreRecord store_record() {
    StoreRecord r;
    const std::string s = store_record_line();
    if (s.size() < 10 || s[8] != ' ') return r;
#ifndef _WIN32
    if (s.back() == '\\') return r;   // (Store::open would take that backslash for its separator: never written so)
#endif
    for (const char ch : s)   // (a control character, a NUL or a DEL among them, is no part of a folder this writes)
        if ((unsigned char)ch < 0x20 || (unsigned char)ch == 0x7f) return r;
    uint32_t id = 0;
    for (int i = 0; i < 8; i++) {
        const char c = s[i];
        const int v = c >= '0' && c <= '9'   ? c - '0'
                      : c >= 'a' && c <= 'f' ? c - 'a' + 10
                      : c >= 'A' && c <= 'F' ? c - 'A' + 10
                                             : -1;
        if (v < 0) return r;
        id = id << 4 | (uint32_t)v;
    }
    if (!id) return r;
    try {   // (only an absolute folder, as write_store_record writes it: a relative one would be read against any folder)
        if (!std::filesystem::path(s.substr(9)).is_absolute()) return r;
    } catch (const std::exception&) {
        return r;
    }
    r.id = id, r.folder = s.substr(9);
    return r;
}
/// A store's folder without the separator Store::open puts at its end (a drive's root keeps it: "D:" alone is relative)
std::string record_form(std::string folder) {
#ifdef _WIN32
    if (folder.rfind("\\\\?\\", 0) == 0) return folder;   // (an extended path \\?\...: kept as it is, its separator too)
    while (folder.size() > 1 && (folder.back() == '/' || folder.back() == '\\') && !(folder.size() == 3 && folder[1] == ':'))
        folder.pop_back();
#else
    while (folder.size() > 1 && folder.back() == '/') folder.pop_back();   // (a backslash is a letter of the name here)
#endif
    return folder;
}
/// A store's folder as the record keeps it: absolute, and on Linux weakly canonical (the links of the part that is there
/// followed, its . and .. gone: a spelling through a folder removed later would not resolve at the next start, and a folder
/// deleted since keeps the form it was written in; not on Windows, where the system's answer is an extended \\?\ path).
/// "" when it has none: a folder the file system's names can't hold, a drive-relative D:x,
/// or (Linux) a name ending in a backslash, which Store::open takes for its separator, so its files are not in the folder
/// the name says (looked at before any linking is followed)
std::string recorded_form(const std::string& folder) {
    try {
        const std::string given = record_form(folder);
#ifndef _WIN32
        if (!given.empty() && given.back() == '\\') return std::string();
#endif
        std::error_code ec;
        std::filesystem::path p = std::filesystem::absolute(std::filesystem::path(given), ec);
        if (ec || !p.is_absolute()) return std::string();
#ifndef _WIN32
        std::error_code real;
        if (const std::filesystem::path c = std::filesystem::weakly_canonical(p, real); !real) p = c;
        else p = p.lexically_normal();
#endif
        const std::string where = record_form(p.string());
#ifndef _WIN32
        if (!where.empty() && where.back() == '\\') return std::string();
#endif
        return where;
    } catch (const std::exception&) {
        return std::string();
    }
}
/// Whether two folders in the record's form are one name: on Windows as its file systems mostly compare names, without
/// case (a LOCALAPPDATA spelled in another case is the same folder), elsewhere byte for byte
bool same_recorded_name(const std::string& a, const std::string& b) {
#ifdef _WIN32
    if (a.empty() || b.empty() || a.size() > 32767 || b.size() > 32767) return a == b;
    std::wstring wa(a.size(), L'\0'), wb(b.size(), L'\0');   // (one wide character a byte at most)
    // (the game's strings are UTF-8; one that is not, a name of another code page, is compared byte for byte: two invalid
    // names would both turn into U+FFFD and look alike)
    const int na =
        MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, a.data(), (int)a.size(), wa.data(), (int)wa.size());
    const int nb =
        MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, b.data(), (int)b.size(), wb.data(), (int)wb.size());
    if (na <= 0 || nb <= 0) return a == b;
    return CompareStringOrdinal(wa.data(), na, wb.data(), nb, TRUE) == CSTR_EQUAL;
#else
    return a == b;
#endif
}
void write_store_record(uint32_t id, const std::string& where) {
    char head[16];
    snprintf(head, sizeof head, "%08x ", (unsigned)id);
    const std::string line = head + where;
    // (no longer than store_record_line reads: a record cut there would be taken as none)
    if (!id || where.empty() || line.size() + 1 >= 4096 || store_record_line() == line) return;
    for (const char ch : line)   // (what store_record refuses: a control character, a tab or a DEL among them; no record)
        if ((unsigned char)ch < 0x20 || (unsigned char)ch == 0x7f) return;
    const std::string to = store_record_path(), fresh = fresh_name(to);
    FILE* f = fopen(fresh.c_str(), "wb");
    if (!f) return;
    const bool ok = fwrite(line.data(), 1, line.size(), f) == line.size() && fputc('\n', f) != EOF;
    if (fclose(f) != 0 || !ok) {
        remove(fresh.c_str());
        return;
    }
    put_in_place(fresh, to);
}
/// Where the store the record names is, this start: open (in `store`), gone (another store is there now: it was made
/// again), or not known (its pack not there or not readable: a drive not mounted, a folder moved or deleted, a file held)
enum class RecordedStore { opened, gone, default_store, unknown };
RecordedStore open_recorded(const StoreRecord& rec, spirv_pack::Store& candidate) {
    try {
        namespace fs = std::filesystem;
        const fs::path dir(rec.folder);
        // (what is at p: 1 there, 0 not there, -1 not known (no access, a drive not ready). A path not found is no error,
        // though some libraries set the code for it)
        const auto at = [](const fs::path& p, fs::file_type want) {
            std::error_code ec;
            const fs::file_status st = fs::status(p, ec);
            if (st.type() == fs::file_type::not_found) return 0;
            return ec ? -1 : st.type() == want ? 1 : 0;
        };
        const int pack = at(dir / "spirv.zpack", fs::file_type::regular);
        if (pack < 0) return RecordedStore::unknown;
        // (no pack there: not known, whatever else is there. A folder deleted, a volume not mounted over its mount point
        // (which may hold an older store's lock), a store moved: the cache is kept for the start that reaches it again, or
        // one that names a store. Not made again there either: a store made there would only be another one)
        if (!pack) return RecordedStore::unknown;
        // (nor without its index: Store::open would make the store again over its pack, which main, not looking there,
        // leaves as it is)
        if (at(dir / "spirv.zidx", fs::file_type::regular) <= 0) return RecordedStore::unknown;
        // (the two heads read first, as the store keeps them (its magic, its version, its id): another store's pack there is
        // one made again, so the cache's is gone; a head that is not whole, of another version, or an index of another id
        // than its pack, is a store Store::open would make again over the pack: not opened, not known)
        const auto head_id = [](const fs::path& p, uint32_t magic) -> int64_t {
            FILE* f = open_shared(p.string());   // (Windows: a Claysong replacing the file meanwhile is not refused)
            if (!f) return -1;
            uint32_t h[4]{};
            const bool whole = fread(h, 4, 4, f) == 4;
            fclose(f);
            return whole && h[0] == magic && h[1] == spirv_pack::kVersion && h[2] ? (int64_t)h[2] : -1;   // (id 0: none)
        };
        const int64_t pack_id = head_id(dir / "spirv.zpack", spirv_pack::kPackMagic);
        const int64_t idx_id = head_id(dir / "spirv.zidx", spirv_pack::kIdxMagic);
        if (pack_id < 0 || idx_id < 0 || pack_id != idx_id) return RecordedStore::unknown;
        if (pack_id != rec.id) return RecordedStore::gone;   // (made again since: the cache's SPIR-V is not in it)
        return candidate.open_existing(rec.folder, rec.id) ? RecordedStore::opened : RecordedStore::unknown;
    } catch (const std::exception&) {
        return RecordedStore::unknown;
    }
}

struct RecordedProbe {
    RecordedStore status = RecordedStore::unknown;
    std::unique_ptr<spirv_pack::Store> opened;
    std::string path;
};

RecordedProbe probe_recorded(const StoreRecord& rec, const std::string& def) {
    RecordedProbe result;
    try {
        const std::string def_form = recorded_form(def);
        const std::string rec_form = recorded_form(rec.folder);
        std::error_code ec, ec2;
        const bool same_name =
            !def_form.empty() &&
            (def_form == rec.folder || def_form == rec_form ||
             ((same_recorded_name(def_form, rec.folder) || same_recorded_name(def_form, rec_form)) &&
              !std::filesystem::exists(std::filesystem::path(rec.folder), ec2) && !ec2));
        if (!def.empty() && (same_name || (std::filesystem::equivalent(std::filesystem::path(rec.folder),
                                                                      std::filesystem::path(def), ec) && !ec))) {
            result.status = RecordedStore::default_store;
        } else {
            auto candidate = std::make_unique<spirv_pack::Store>();
            result.status = open_recorded(rec, *candidate);
            if (result.status == RecordedStore::opened) {
                result.opened = std::move(candidate);
                result.path = rec_form;
            }
        }
    } catch (const std::exception&) {
    }
    return result;
}

// All filesystem operations on a path read from the cache run away from startup. A hard-mounted
// filesystem may never reply. The worker owns its result and cannot publish it after we time out.
RecordedProbe probe_recorded_with_deadline(const StoreRecord& rec, const std::string& def) {
    try {
#ifdef _WIN32
        HMODULE module = nullptr;
        if (!GetModuleHandleExA(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                                reinterpret_cast<LPCSTR>(&probe_recorded), &module))
            return {};
#else
        // Keep the renderer's code mapped even if a host unloads it while the worker still waits.
        Dl_info info{};
        if (dladdr(reinterpret_cast<const void*>(&probe_recorded), &info) && info.dli_fname) {
            if (void* module = dlopen(info.dli_fname, RTLD_NOLOAD | RTLD_NODELETE | RTLD_LAZY))
                dlclose(module);
        }
#endif
        std::promise<RecordedProbe> result;
        auto ready = result.get_future();
        std::thread([rec, def, result = std::move(result)]() mutable {
            result.set_value(probe_recorded(rec, def));
        }).detach();
        if (ready.wait_for(std::chrono::milliseconds(750)) == std::future_status::ready) return ready.get();
    } catch (const std::exception&) {
    }
    return {};
}

void disk_init() {
    static std::once_flag once;
    std::call_once(once, [] {
        if (env_on("RX_VK_NO_PROGRAM_CACHE")) return;
        // (claysong) RX_VK_PROGRAM_CACHE_ZSTD=1: each record compressed with zstd, in a file of its own so that a build
        // without this switch never reads it. SPIR-V compresses about 7.7x at zstd's level 3.
        disk_zstd = env_on("RX_VK_PROGRAM_CACHE_ZSTD");
        const uint64_t stamp = program_cache_stamp();
        const uint32_t magic = disk_zstd ? kDiskMagicZstd : kDiskMagic;
        char key_hex[17];
        snprintf(key_hex, sizeof key_hex, "%016llx", (unsigned long long)stamp);
        // E3: Key program cache filenames by cache_key so a play run with a different config NEVER truncates
        // another key's prepared programs-<key>.bin!
        const std::string keyed_name = disk_zstd ? ("programs-" + std::string(key_hex) + ".zst.bin")
                                                 : ("programs-" + std::string(key_hex) + ".bin");
        std::string path = cache_path(keyed_name.c_str());
        // One-time read migration from legacy claysong_programs.bin / longshot_programs.bin ONLY when its header
        // matches our exact stamp (never touch or truncate a mismatched legacy file).
        if (!cache_of_stamp(path, magic, stamp)) {
            const char* legacy_bins[2] = {
                disk_zstd ? "claysong_programs.zst.bin" : "claysong_programs.bin",
                disk_zstd ? "longshot_programs.zst.bin" : "longshot_programs.bin"
            };
            const char* legacy_idxs[2] = {
                disk_zstd ? "claysong_programs.zst.idx" : "claysong_programs.idx",
                disk_zstd ? "longshot_programs.zst.idx" : "longshot_programs.idx"
            };
            const std::string keyed_idx = path.substr(0, path.size() - 4) + ".idx";
            for (int li = 0; li < 2; li++) {
                const std::string lpath = cache_path(legacy_bins[li]);
                if (cache_of_stamp(lpath, magic, stamp)) {
                    if (rename(lpath.c_str(), path.c_str()) == 0) {
                        const std::string lidx = cache_path(legacy_idxs[li]);
                        rename(lidx.c_str(), keyed_idx.c_str());
                        logf("vk: program cache: migrated matching legacy %s -> %s", lpath.c_str(), path.c_str());
                    }
                    break;
                }
            }
        }
        // (one Claysong at a time on a cache: a second one, started while the first wrote, took the record being written for one
        // cut short and cut the file there, under the first, whose list of records then named bytes written over since. A lock on
        // a file beside the cache, cache/longshot_programs.bin.lock, held until the process ends, when the system lets it go.
        // On Windows too: a named mutex there was the session's (Local\), so a Claysong of another user or session, or a
        // second spelling of one folder (a share, a junction), took the same cache under the first)
#ifdef _WIN32
        HANDLE held = INVALID_HANDLE_VALUE;
#else
        int held = -1;
#endif
        const auto take_lock = [&] {
#ifdef _WIN32
            // (no FILE_SHARE_DELETE: the lock's file can't be deleted or renamed away while held, which would let a second
            // Claysong make a new one and lock that. A lock file that can't be opened at all counts as free, as on Linux)
            held = CreateFileA((path + ".lock").c_str(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                               nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
            OVERLAPPED ov{};
            const bool taken = held != INVALID_HANDLE_VALUE &&
                               !LockFileEx(held, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &ov);
            if (taken) CloseHandle(held);
#else
            held = open((path + ".lock").c_str(), O_CREAT | O_RDWR | O_CLOEXEC, 0644);
            const bool taken = held >= 0 && flock(held, LOCK_EX | LOCK_NB) != 0;
#endif
            if (taken) {
                logf("vk: program cache %s: another Claysong is using it: this one runs without it", path.c_str());
                return false;
            }
            return true;
        };
        if (!take_lock()) return;
        // Return the primary cache's lock before switching to a separate fallback.
        // (unlocked first: the system lets a closed handle's lock go when it gets to it, so a start right after could still
        // find it held)
        const auto let_lock_go = [&] {
#ifdef _WIN32
            if (held != INVALID_HANDLE_VALUE) {
                OVERLAPPED ov{};
                UnlockFileEx(held, 0, 1, 0, &ov);
                CloseHandle(held), held = INVALID_HANDLE_VALUE;
            }
#else
            if (held >= 0) flock(held, LOCK_UN), close(held), held = -1;
#endif
        };
        const size_t head_size = disk_zstd ? kZstdHead : 16;   // (the zstd cache's head has the record's kind too)
        // (the shader store: one for every game folder of the player; none for the compressed cache. LONGSHOT_SHADER_STORE
        // names it (0: none). Without it: the store the cache's record names (claysong_shader_store_ref.txt), when the record is
        // of the store the cache's head names (or the head names none) and that store is there; else the player's default.
        // A recorded folder with no store in it now is not made again there)
        const char* named = claysong_getenv("CLAYSONG_SHADER_STORE", "LONGSHOT_SHADER_STORE");
        const bool store_named = named && *named;
        const StoreRecord rec = store_named || disk_zstd ? StoreRecord{} : store_record();
        const uint32_t wanted = cache_store_of(path, magic, stamp);
        // (taken only for a cache of this translator whose head names the record's store: a record of another store (one
        // whose write failed after the cache moved on) is taken as none; and with no such cache there is nothing to keep,
        // so the store is chosen as before the record existed: the default, with its copy of a prepared cache)
        const bool rec_ok = !rec.folder.empty() && wanted && rec.id == wanted;
        const std::string default_store = spirv_pack::default_dir();
        RecordedProbe probe;
        if (rec_ok) probe = probe_recorded_with_deadline(rec, default_store);
        const bool fallback = rec_ok && probe.status == RecordedStore::unknown;
        if (fallback) {
            logf("vk: program cache %s: the recorded shader store (%08x, %s) is out of reach; using a separate cache",
                 path.c_str(), rec.id, rec.folder.c_str());
            let_lock_go();
            path = cache_path(("programs-" + std::string(key_hex) + ".fallback.bin").c_str());
            if (!take_lock()) return;
        }
        // Do the disk work during shader preparation, outside ordinary Play startup.
        constexpr uint64_t gib = 1ull << 30;
        if (probe.opened) {
            delete store;
            store = probe.opened.release();
            store_on = true;
        } else if (!disk_zstd) {
            store_on = claysong_env_on("CLAYSONG_PREPARE_ONLY", "LONGSHOT_PREPARE_ONLY") ? store->open(default_store, 8 * gib, 6 * gib)
                                                     : store->open(default_store);
        }
        const uint32_t store_id = store_on ? store->id() : 0;
        uint32_t file_store = 0;   // (the store the file's records name: 0 none)
        // (longshot_programs.idx: the records' heads, 20 bytes each, in the file's order. The records follow one another in the
        // file, so finding them was a read of each one's head, 22000 of them over the 4 GB: seconds at every start, each a read
        // somewhere else on the disk (and on a compressed file system a block of 128 KB unpacked for those 20 bytes). The index
        // is taken when its stamp is the cache's, its sizes fit in the file and the last record's head in the file is the one
        // it names; the records past it (written by a build without the index, or after a run that ended between the two
        // writes) are read as before. Anything else: all of them read as before, and the index written again)
        const std::string idx_path = path.substr(0, path.size() - 4) + ".idx";
        // (a folder with no program cache of this translator: the store's copy, when a preparation left one. Under the store's
        // lock, as program_cache_publish writes it: the copy and its index both of one preparation, never one of another
        // Claysong's that replaced them between the two)
        // (only the opens under the lock: the copy, hundreds of MB, is made from the files opened there, outside it, so
        // another Claysong's start or publish does not wait for it; what it reads is still the pair that was there together)
        if (store_on && !cache_of_stamp(path, magic, stamp)) {
            FILE *seed = nullptr, *seed_idx = nullptr;
            store->with_lock([&] {
                if (!cache_of_stamp(seed_path(false, stamp), magic, stamp)) return;
                seed = open_shared(seed_path(false, stamp));
                if (seed) seed_idx = open_shared(seed_path(true, stamp));
            });
            if (seed) {
                _fseeki64(seed, 0, SEEK_END);
                const long long size = _ftelli64(seed);
                const std::string fresh = fresh_name(path), fresh_idx = fresh_name(idx_path);
                if (copy_out(seed, fresh) && put_in_place(fresh, path)) {
                    // (then read without one)
                    if (!seed_idx || !copy_out(seed_idx, fresh_idx) || !put_in_place(fresh_idx, idx_path)) remove(idx_path.c_str());
                    logf("vk: program cache %s: begun from the shader store's copy, %lld KB (what a preparation of this "
                         "translator made, in another game folder or before)", path.c_str(), size > 0 ? size >> 10 : 0);
                }
                fclose(seed);
            }
            if (seed_idx) fclose(seed_idx);
        }
        if (store_on && !cache_of_stamp(path, magic, stamp)) begin_from_sibling(path, idx_path, magic, stamp);
        std::vector<std::pair<uint64_t, DiskRecord>> order;   // (every record, in the file's order: for the index)
        bool idx_whole = false;   // (the index named every record, and nothing more)
        int64_t good = 0, whole = 0;
        if (FILE* f = fopen(path.c_str(), "rb")) {
            _fseeki64(f, 0, SEEK_END);
            whole = _ftelli64(f);
            _fseeki64(f, 0, SEEK_SET);
            uint32_t head[2]{};
            uint64_t kept = 0;
            const bool read_head = whole >= 16 && fread(head, 4, 2, f) == 2 && fread(&kept, 8, 1, f) == 1 && head[0] == magic && kept == stamp;
            // Keep records whose store could not be opened; an explicit "=0" still selects the inline format.
            if (read_head && head[1] && !store_on && !disk_zstd && !default_store.empty() && !fallback) {
                fclose(f);
                logf("vk: program cache %s: the shader store it names (%08x) did not open: this run without the cache, kept for "
                     "the next", path.c_str(), head[1]);
                return;
            }
            // (records naming a store that is gone, or another: their SPIR-V is not there to read. The whole file starts over,
            // as for another stamp, rather than leave out each program it names)
            if (read_head && head[1] && head[1] != store_id)
                logf("vk: program cache %s: its programs are in another shader store (%08x, this one %08x): prepared again", path.c_str(),
                     head[1], store_id);
            if (read_head && (!head[1] || head[1] == store_id)) {
                good = 16;
                file_store = head[1];
                size_t idx_n = 0;
                bool idx_short = false;   // (it named records the file does not have whole)
                if (FILE* x = fopen(idx_path.c_str(), "rb")) {
                    std::vector<uint8_t> idx;
                    _fseeki64(x, 0, SEEK_END);
                    const int64_t n = _ftelli64(x);
                    _fseeki64(x, 0, SEEK_SET);
                    if (n >= 16) {
                        idx.resize((size_t)n);
                        if (fread(idx.data(), 1, idx.size(), x) != idx.size()) idx.clear();
                    }
                    fclose(x);
                    uint32_t ih[2]{};
                    uint64_t is = 0;
                    if (idx.size() >= 16) std::memcpy(ih, idx.data(), 8), std::memcpy(&is, idx.data() + 8, 8);
                    if (ih[0] == kIdxMagic && ih[1] == kIdxVersion && is == stamp) {
                        const size_t entries = (idx.size() - 16) / kIdxEntry;
                        int64_t at = 16;
                        for (size_t i = 0; i < entries; i++) {
                            const uint8_t* e = idx.data() + 16 + i * kIdxEntry;
                            uint64_t key, size;
                            uint32_t kind;
                            std::memcpy(&key, e, 8), std::memcpy(&size, e + 8, 8), std::memcpy(&kind, e + 16, 4);
                            if (size > (uint64_t)whole || at + (int64_t)head_size + (int64_t)size > whole) {
                                idx_short = true;
                                break;
                            }
                            order.push_back({key, {at + (int64_t)head_size, (size_t)size, kind}});
                            at += (int64_t)head_size + (int64_t)size;
                            if ((i & 255) == 0) prepare_progress_tick("scanning", i, entries, "programs", false);
                        }
                        // (the last one's head as the file has it: an index of another file, or of this one before it was cut
                        // or made again, is not taken)
                        bool same = !order.empty();
                        if (same) {
                            const auto& [key, d] = order.back();
                            uint64_t rec[2]{};
                            uint32_t kind = 0;
                            _fseeki64(f, d.at - (int64_t)head_size, SEEK_SET);
                            same = fread(rec, 8, 2, f) == 2 && fread(&kind, 4, 1, f) == 1 && rec[0] == key && rec[1] == d.size &&
                                   kind == d.kind;
                        }
                        if (same) {
                            idx_n = order.size();
                            good = at;
                            idx_whole = !idx_short && idx.size() == 16 + entries * kIdxEntry;
                        } else {
                            order.clear();
                        }
                    }
                }
                size_t scanned = 0;
                while (good + 20 <= whole) {
                    uint64_t rec[2];
                    uint32_t kind = 0;
                    _fseeki64(f, good, SEEK_SET);
                    if (fread(rec, 8, 2, f) != 2 || fread(&kind, 4, 1, f) != 1) break;
                    if (rec[1] > (uint64_t)(whole - (size_t)good - head_size)) break;   // (the run stopped while writing it; unsigned: no size wraps)
                    order.push_back({rec[0], {good + (int64_t)head_size, (size_t)rec[1], kind}});
                    good += (int64_t)head_size + (int64_t)rec[1];
                    scanned++;
                    if ((scanned & 63) == 0) prepare_progress_tick("scanning", order.size(), 0, "programs", false);
                }
                if (scanned) idx_whole = false;
                for (const auto& [key, d] : order) disk_records[key].push_back(d);
                if (idx_n && !idx_whole)
                    logf("vk: program cache index: %zu records from it, %zu more read from the cache", idx_n, scanned);
            }
            fclose(f);
        }
        if (good) {
            if (good != whole) {   // (a record cut short: without it)
                if (FILE* f = fopen(path.c_str(), "r+b")) _chsize_s(_fileno(f), good), fclose(f);
            }
            // (a file of no store, which this run's records may now name: the head says so before the first of them)
            if (!file_store && store_id) {
                FILE* f = fopen(path.c_str(), "r+b");
                // (not written: this run keeps each record's SPIR-V in it)
                if (!f || _fseeki64(f, 4, SEEK_SET) || fwrite(&store_id, 4, 1, f) != 1 || fflush(f)) store_on = false;
                if (f) fclose(f);
            }
            disk_out = fopen(path.c_str(), "ab");
        } else {
            disk_out = fopen(path.c_str(), "wb");
            if (disk_out) {
                const uint32_t h[2] = {magic, store_id};
                fwrite(h, 4, 2, disk_out);
                fwrite(&stamp, 8, 1, disk_out);
                fflush(disk_out);
            }
            order.clear();
        }
        if (disk_out) {
            if (idx_whole) disk_idx = fopen(idx_path.c_str(), "ab");
            else idx_write(idx_path, stamp, order);
        }
        disk_in = disk_out ? fopen(path.c_str(), "rb") : nullptr;
        disk_path = path;
        disk_on = disk_out != nullptr && disk_in != nullptr;
        if (disk_on) g2_pan_smooth_warm_progcache(disk_in);
        // (the store this cache's records name from now on, for a later start with no variable)
        if (disk_on && store_on && !fallback)
            write_store_record(store->id(), probe.path.empty() ? recorded_form(store->folder()) : probe.path);
        logf("vk: program cache %s: %zu program keys kept, %lld KB (stamp=%016llx)", path.c_str(), disk_records.size(), (long long)(good >> 10), (unsigned long long)stamp);
        if (probe.status == RecordedStore::opened || (probe.status == RecordedStore::default_store && store_on))
            logf("vk: shader store: the one the cache's claysong_shader_store_ref.txt names");
        if (store_on) logf("vk: shader store %s: %zu SPIR-V blobs, for every game folder", store->folder().c_str(), store->blob_count());
        else if (!disk_zstd) logf("vk: shader store: none (%s): each record keeps its SPIR-V", spirv_pack::default_dir().empty() ? "LONGSHOT_SHADER_STORE=0" : "not opened");
    });
}

void put_bytes(std::vector<uint8_t>& o, const void* d, size_t n) {
    o.insert(o.end(), (const uint8_t*)d, (const uint8_t*)d + n);
}
template <class T> void put(std::vector<uint8_t>& o, const T& v) { put_bytes(o, &v, sizeof v); }
template <class V> void put_list(std::vector<uint8_t>& o, const V& v) {
    put(o, (uint64_t)v.size());
    for (const auto& e : v) put(o, e);
}

/// (claysong) A program record's head, what comes before its stages: written and read only here, so that program_cache_read and
/// program_cache_each read the same fields. program_cache_each read only the first ones and took the mesh fallback's five words
/// for the stage count: no kept program reached the prediction (vk_predict.cpp, "predicted 0 pipelines")
void put_head(std::vector<uint8_t>& o, const Program& p) {
    put(o, (uint32_t)((p.compute ? 1 : 0) | (p.mesh ? 2 : 0) | (p.fallback ? 4 : 0) | (p.fallback_task ? 8 : 0) |
                      (p.fallback_indexed ? 16 : 0) | (p.fallback_uses_global_pool ? 32 : 0) |
                      (p.fallback_pack2 ? 64 : 0) | (p.cs_pack2_direct ? 128 : 0) |
                      (p.fallback_loop_direct_out ? 256 : 0)));
    put_list(o, p.answers);
    put_list(o, p.questions);
    put(o, p.workgroup);
    put(o, p.shared_memory);
    put(o, (uint32_t)p.fallback_topology);
    put(o, p.fallback_vertices_per_workgroup);
    put(o, p.fallback_record_words);
    put(o, p.fallback_payload_words);
    put(o, p.fallback_task_threads);
}
void get_head(Reader& r, Program& p) {
    const uint32_t kind = r.get<uint32_t>();
    p.compute = (kind & 1) != 0, p.mesh = (kind & 2) != 0, p.fallback = (kind & 4) != 0, p.fallback_task = (kind & 8) != 0,
    p.fallback_indexed = (kind & 16) != 0, p.fallback_uses_global_pool = (kind & 32) != 0, p.fallback_pack2 = (kind & 64) != 0,
    p.cs_pack2_direct = (kind & 128) != 0, p.fallback_loop_direct_out = (kind & 256) != 0;
    if (p.cs_pack2_direct) {
        p.uses_push = true;
        p.push_stages |= VK_SHADER_STAGE_COMPUTE_BIT;
    }
    r.list(p.answers);
    r.list(p.questions);
    p.workgroup = r.get<std::array<uint32_t, 3>>();
    p.shared_memory = r.get<uint32_t>();
    p.fallback_topology = (VkPrimitiveTopology)r.get<uint32_t>();
    p.fallback_vertices_per_workgroup = r.get<uint32_t>();
    p.fallback_record_words = r.get<uint32_t>();
    p.fallback_payload_words = r.get<uint32_t>();
    p.fallback_task_threads = r.get<uint32_t>();
}

/// Shader::Info is plain data but for these members (the boost containers are heap vectors here, static_vector too);
/// they go on their own, the rest as it lies
void put_info(std::vector<uint8_t>& o, const Shader::Info& i) {
    put_bytes(o, &i, sizeof i);
    put_list(o, i.constant_buffer_descriptors);
    put_list(o, i.storage_buffers_descriptors);
    put_list(o, i.texture_buffer_descriptors);
    put_list(o, i.image_buffer_descriptors);
    put_list(o, i.texture_descriptors);
    put_list(o, i.image_descriptors);
    put(o, (uint64_t)i.legacy_stores_mapping.size());
    for (const auto& kv : i.legacy_stores_mapping) put(o, kv.first), put(o, kv.second);
    put(o, (uint64_t)i.handle_programs.size());
    for (const auto& h : i.handle_programs) put_list(o, h);
}
/// (claysong) every descriptor array within kMaxDescriptorCount: the counts come from longshot_programs.bin, and two of 2^31
/// wrapped the layout's sum to 0 (a push layout with billions of descriptors), and one made the binds loop that often
constexpr uint32_t kMaxDescriptorCount = 4096;
template <class Info> bool descriptor_counts_fit(const Info& i) {
    auto fit = [](const auto& list) {
        for (const auto& d : list)
            if (d.count > kMaxDescriptorCount) return false;
        return true;
    };
    return fit(i.constant_buffer_descriptors) && fit(i.storage_buffers_descriptors) && fit(i.texture_buffer_descriptors) &&
           fit(i.image_buffer_descriptors) && fit(i.texture_descriptors) && fit(i.image_descriptors);
}
void get_info(Reader& r, Shader::Info& i) {
    if (!r.has(sizeof i)) return;   // (left as constructed: the record is bad, and left out)
    alignas(Shader::Info) static thread_local uint8_t fresh[sizeof(Shader::Info)];
    std::memcpy(fresh, (const void*)&i, sizeof i);   // (those members as constructed, here)
    std::memcpy((void*)&i, r.p, sizeof i);
    r.p += sizeof i;
#define KEEP(m) std::memcpy((void*)&i.m, fresh + ((const uint8_t*)&i.m - (const uint8_t*)&i), sizeof i.m)
    KEEP(constant_buffer_descriptors);
    KEEP(storage_buffers_descriptors);
    KEEP(texture_buffer_descriptors);
    KEEP(image_buffer_descriptors);
    KEEP(texture_descriptors);
    KEEP(image_descriptors);
    KEEP(legacy_stores_mapping);
    KEEP(handle_programs);
#undef KEEP
    r.list(i.constant_buffer_descriptors);
    r.list(i.storage_buffers_descriptors);
    r.list(i.texture_buffer_descriptors);
    r.list(i.image_buffer_descriptors);
    r.list(i.texture_descriptors);
    r.list(i.image_descriptors);
    for (uint64_t n = r.count(2 * sizeof(Shader::IR::Attribute)); n && !r.bad; n--) {
        const auto k = r.get<Shader::IR::Attribute>();
        i.legacy_stores_mapping[k] = r.get<Shader::IR::Attribute>();
    }
    i.handle_programs.resize((size_t)r.count(sizeof(uint64_t)));   // (each at least its own count)
    for (auto& h : i.handle_programs) r.list(h);
    if (!descriptor_counts_fit(i)) r.bad = true;   // (left out, and translated again)
}

/// A stage's code at r: its words into spirv, from the record or from the store. *store_at: the words' place in the store
/// with kInStore, or 0 when they are in the record; *hash, given, their hash there. false: not read (a record not whole sets
/// r.bad; a store that has not the words leaves r as it is, the record whole but its program left out and translated again)
bool get_code(Reader& r, std::vector<uint32_t>& spirv, int64_t* store_at, spirv_pack::Hash* hash = nullptr) {
    *store_at = 0;
    if (!r.has(8)) return false;
    uint64_t n;
    std::memcpy(&n, r.p, 8);
    if (!(n & kStoreWords)) {
        r.list(spirv);
        return !r.bad;
    }
    r.p += 8;
    n &= ~kStoreWords;
    const int64_t at = r.get<int64_t>();
    spirv_pack::Hash h;
    h.a = r.get<uint64_t>(), h.b = r.get<uint64_t>();
    if (r.bad || !n || n >= spirv_pack::kMostWords || at <= 0) {
        r.bad = true;
        return false;
    }
    spirv.resize((size_t)n);
    if (!store->read(at, n, h, spirv.data())) {
        static std::atomic<int> logged{0};
        if (logged++ < 20) logf("vk: program cache: the shader store has no SPIR-V at %lld (%llu words)", (long long)at, (unsigned long long)n);
        spirv.clear();
        return false;
    }
    *store_at = at | kInStore;
    if (hash) *hash = h;
    return true;
}
/// code_at's words (a place in longshot_programs.bin, read with in, under mu when given; or one in the store, kInStore, with
/// st's hash of them) into spirv, sized already
bool read_code(FILE* in, std::mutex* mu, int64_t code_at, const Stage& st, std::vector<uint32_t>& spirv) {
    if (code_at & kInStore) return store->read(code_at & ~kInStore, spirv.size(), {st.code_hash_a, st.code_hash_b}, spirv.data());
    if (!in) return false;
    std::unique_lock<std::mutex> lk;
    if (mu) lk = std::unique_lock<std::mutex>(*mu);
    return _fseeki64(in, code_at, SEEK_SET) == 0 && fread(spirv.data(), 4, spirv.size(), in) == spirv.size();
}
/// The bytes of a stage's code the record itself holds: none when they are in the store
uint64_t program_cache_code_in_record(int64_t code_at, uint64_t words) { return (code_at & kInStore) ? 0 : words * 4; }

uint8_t spirv_reads_c0_grid_flag(const uint32_t* words, size_t count) {
    return fallback_lanes::spirv_reads_c0_grid(words, count) ? 1 : 0;
}

void spirv_words_hash128(const uint32_t* words, size_t count, uint64_t& a, uint64_t& b) {
    const spirv_pack::Hash h = spirv_pack::hash_words(words, count);
    a = h.a;
    b = h.b;
}

std::vector<uint32_t> strip_fixed_point_size_spirv(const std::vector<uint32_t>& spirv) {
    constexpr uint32_t kOpSource = 3u, kOpSourceCont = 2u, kOpSourceExt = 4u, kOpName = 5u, kOpMemberName = 6u;
    constexpr uint32_t kOpString = 7u, kOpLine = 8u, kOpExt = 10u, kOpExtImport = 11u, kOpMemModel = 14u;
    constexpr uint32_t kOpEntryPoint = 15u, kOpExecMode = 16u, kOpCap = 17u, kOpConst = 43u, kOpSpecConst = 50u;
    constexpr uint32_t kOpVar = 59u, kOpStore = 62u, kOpDecorate = 71u, kOpMemberDec = 72u;
    constexpr uint32_t kOpExecModeId = 331u, kOpDecStr = 5632u, kOpMemDecStr = 5633u;
    constexpr uint32_t kExecVertex = 0u, kStorageOutput = 3u, kDecBuiltIn = 11u, kBuiltInPointSize = 1u;

    const size_t n = spirv.size();
    if (n < 5 || spirv[0] != 0x07230203u) return {};

    auto ep_iface_start = [&](size_t off, uint32_t wc) -> size_t {
        for (size_t i = off + 3; i < off + wc; ++i) {
            const uint32_t w = spirv[i];
            if ((w & 0xffu) == 0u || (w & 0xff00u) == 0u || (w & 0xff0000u) == 0u || (w & 0xff000000u) == 0u) {
                return i + 1;
            }
        }
        return off + wc;
    };

    uint32_t vertex_eps = 0;
    uint32_t ps_id = 0;
    for (size_t off = 5; off < n;) {
        const uint32_t wc = spirv[off] >> 16;
        const uint32_t op = spirv[off] & 0xffffu;
        if (wc == 0 || off + wc > n) return {};
        if (op == kOpEntryPoint && wc >= 4) {
            if (spirv[off + 1] != kExecVertex) return {};
            ++vertex_eps;
        } else if (op == kOpDecorate && wc == 4 && spirv[off + 2] == kDecBuiltIn && spirv[off + 3] == kBuiltInPointSize) {
            const uint32_t id = spirv[off + 1];
            if (!id || (ps_id && ps_id != id)) return {};
            ps_id = id;
        }
        off += wc;
    }
    if (vertex_eps != 1 || !ps_id) return {};

    bool saw_var = false, saw_store = false;
    for (size_t off = 5; off < n;) {
        const uint32_t wc = spirv[off] >> 16;
        const uint32_t op = spirv[off] & 0xffffu;
        const uint32_t* w = spirv.data() + off;
        switch (op) {
        case kOpEntryPoint: {
            if (wc < 3 || w[2] == ps_id) return {};
            break;
        }
        case kOpName:
            if (wc < 2) return {};
            break;
        case kOpMemberName:
        case kOpString:
        case kOpLine:
        case kOpExtImport:
        case kOpExecMode:
        case kOpDecorate:
        case kOpMemberDec:
        case kOpDecStr:
        case kOpMemDecStr:
            if (op != kOpDecorate && wc >= 2 && w[1] == ps_id) return {};
            break;
        case kOpSource:
            if (wc >= 4 && w[3] == ps_id) return {};
            break;
        case kOpSourceCont:
        case kOpSourceExt:
        case kOpExt:
        case kOpMemModel:
        case kOpCap:
            break;
        case kOpConst:
        case kOpSpecConst:
            if ((wc >= 2 && w[1] == ps_id) || (wc >= 3 && w[2] == ps_id)) return {};
            break;
        case kOpExecModeId:
            if (wc >= 2 && w[1] == ps_id) return {};
            for (uint32_t i = 3; i < wc; ++i)
                if (w[i] == ps_id) return {};
            break;
        case 54u: // OpFunction (w[3] is function control bitmask)
            if ((wc >= 2 && w[1] == ps_id) || (wc >= 3 && w[2] == ps_id) || (wc >= 5 && w[4] == ps_id)) return {};
            break;
        case 61u: // OpLoad (w[4..] is MemoryAccess literal + alignment)
            for (uint32_t i = 1; i < wc && i < 4; ++i)
                if (w[i] == ps_id) return {};
            break;
        case 79u: // OpVectorShuffle (w[5..] are literal component indices)
        case 82u: // OpCompositeInsert (w[5..] are literal member indices)
            for (uint32_t i = 1; i < wc && i < 5; ++i)
                if (w[i] == ps_id) return {};
            break;
        case 81u: // OpCompositeExtract (w[4..] are literal member indices)
            for (uint32_t i = 1; i < wc && i < 4; ++i)
                if (w[i] == ps_id) return {};
            break;
        case 246u: // OpLoopMerge (w[3..] is loop control literal)
            if ((wc >= 2 && w[1] == ps_id) || (wc >= 3 && w[2] == ps_id)) return {};
            break;
        case 247u: // OpSelectionMerge (w[2] is selection control literal)
            if (wc >= 2 && w[1] == ps_id) return {};
            break;
        case kOpVar:
            if (wc >= 4 && w[2] == ps_id) {
                if (wc != 4 || w[3] != kStorageOutput || w[1] == ps_id) return {};
                saw_var = true;
            } else {
                for (uint32_t i = 1; i < wc; ++i)
                    if (w[i] == ps_id) return {};
            }
            break;
        case kOpStore:
            if (wc >= 3 && w[1] == ps_id) {
                if (w[2] == ps_id) return {};
                saw_store = true;
            } else {
                for (uint32_t i = 1; i < wc && i < 3; ++i)
                    if (w[i] == ps_id) return {};
            }
            break;
        default:
            // Type declarations (19..39) and scalar/composite constants (43..52) never reference OpVariable IDs.
            if (op >= 19u && op <= 52u) break;
            for (uint32_t i = 1; i < wc; ++i)
                if (w[i] == ps_id) return {};
            break;
        }
        off += wc;
    }
    if (!saw_var || !saw_store) return {};

    std::vector<uint32_t> out;
    out.reserve(n);
    out.insert(out.end(), spirv.begin(), spirv.begin() + 5);
    for (size_t off = 5; off < n;) {
        const uint32_t wc = spirv[off] >> 16;
        const uint32_t op = spirv[off] & 0xffffu;
        const uint32_t* w = spirv.data() + off;
        if (op == kOpEntryPoint) {
            const size_t iface = ep_iface_start(off, wc);
            uint32_t removed = 0;
            for (size_t i = iface; i < off + wc; ++i) {
                if (spirv[i] == ps_id) ++removed;
            }
            out.push_back(((wc - removed) << 16) | op);
            for (size_t i = off + 1; i < iface; ++i) out.push_back(spirv[i]);
            for (size_t i = iface; i < off + wc; ++i) {
                if (spirv[i] != ps_id) out.push_back(spirv[i]);
            }
        } else if ((op == kOpName && w[1] == ps_id) ||
                   (op == kOpDecorate && w[1] == ps_id) ||
                   (op == kOpVar && wc >= 3 && w[2] == ps_id) ||
                   (op == kOpStore && wc >= 2 && w[1] == ps_id)) {
            // Strip unused gl_PointSize artifact.
        } else {
            out.insert(out.end(), w, w + wc);
        }
        off += wc;
    }
    return out;
}

std::vector<uint32_t> inject_early_fragment_tests_spirv(const std::vector<uint32_t>& spirv) {
    constexpr uint32_t kOpEntryPoint = 15u, kOpExecMode = 16u, kOpExecModeId = 331u;
    constexpr uint32_t kExecFragment = 4u, kModeEarlyFragmentTests = 9u, kModeDepthReplacing = 12u;
    const size_t n = spirv.size();
    if (n < 5 || spirv[0] != 0x07230203u) return {};

    size_t insert_at = 0;
    uint32_t frag_eps = 0;
    uint32_t main_id = 0;
    for (size_t off = 5; off < n;) {
        const uint32_t wc = spirv[off] >> 16;
        const uint32_t op = spirv[off] & 0xffffu;
        if (wc == 0 || off + wc > n) return {};
        if (op == kOpEntryPoint && wc >= 4) {
            if (spirv[off + 1] != kExecFragment) return {};
            ++frag_eps;
            main_id = spirv[off + 2];
            insert_at = off + wc;
        } else if ((op == kOpExecMode || op == kOpExecModeId) && wc >= 3 && spirv[off + 1] == main_id) {
            if (spirv[off + 2] == kModeEarlyFragmentTests || spirv[off + 2] == kModeDepthReplacing) return {};
        }
        off += wc;
    }
    if (frag_eps != 1 || !main_id || !insert_at) return {};

    std::vector<uint32_t> out;
    out.reserve(n + 3);
    out.insert(out.end(), spirv.begin(), spirv.begin() + (ptrdiff_t)insert_at);
    out.push_back((3u << 16) | kOpExecMode);
    out.push_back(main_id);
    out.push_back(kModeEarlyFragmentTests);
    out.insert(out.end(), spirv.begin() + (ptrdiff_t)insert_at, spirv.end());
    return out;
}

void program_cache_save(const Program& p, const std::vector<std::vector<uint32_t>>& spirv) {
    // (each stage's phis, for fallback_compute_pipelines: the SPIR-V is not kept after this. Before the program is published)
    if (spirv.size() == p.stages.size())
        for (size_t k = 0; k < p.stages.size(); k++) {
            p.stages[k].code_words = spirv[k].size();
            p.stages[k].phis = fallback_size::spirv_phis(spirv[k].data(), spirv[k].size());
            p.stages[k].calls = fallback_size::spirv_calls(spirv[k].data(), spirv[k].size());
            p.stages[k].lane_free = fallback_lanes::spirv_lane_free(spirv[k].data(), spirv[k].size());
            if (p.stages[k].vk_stage == VK_SHADER_STAGE_COMPUTE_BIT)
                p.stages[k].reads_grid_c0 = spirv_reads_c0_grid_flag(spirv[k].data(), spirv[k].size());
        }
    descriptor_arrays_note(p);   // (its indexed descriptor arrays counted: every translated program passes here, vk_programs.cpp)
    disk_init();
    if (disk_on && spirv.size() == p.stages.size()) {
        std::vector<uint8_t> o;
        o.reserve(256 << 10);
        put_head(o, p);
        put(o, (uint64_t)p.stages.size());
        struct StageCodePos {
            int64_t store_at = -1;
            spirv_pack::Hash hash{};
            size_t o_offset = 0;
            uint64_t words = 0;
        };
        std::vector<StageCodePos> stage_pos(p.stages.size());
        for (size_t k = 0; k < p.stages.size(); k++) {
            const Stage& st = p.stages[k];
            put(o, st.nvn_stage);
            put(o, st.vk_stage);
            // (in the store, once for every game folder; where it can't be written, in the record as before)
            const spirv_pack::Hash h = store_on && !spirv[k].empty() ? spirv_pack::hash_words(spirv[k].data(), spirv[k].size()) : spirv_pack::Hash{};
            const int64_t at = store_on && !spirv[k].empty() ? store->put(spirv[k].data(), spirv[k].size(), h) : -1;
            const size_t code_off = o.size();
            if (at > 0) put(o, (uint64_t)spirv[k].size() | kStoreWords), put(o, at), put(o, h.a), put(o, h.b);
            else put_list(o, spirv[k]);
            stage_pos[k] = {at, h, code_off, (uint64_t)spirv[k].size()};
            put_list(o, st.c1);
            put_info(o, st.info);
        }
        const uint32_t flags = *(const uint32_t*)o.data();
        std::vector<uint8_t> compressed;
        bool compressed_ok = false;
        if (disk_zstd && o.size() >= 256) {
            compressed.resize(ZSTD_compressBound(o.size()));
            const size_t n = ZSTD_compress(compressed.data(), compressed.size(), o.data(), o.size(), 3);
            if (!ZSTD_isError(n) && n + 8 < o.size()) {
                compressed.resize(n);
                compressed_ok = true;
            }
        }
        const uint64_t stored = compressed_ok ? 8 + (uint64_t)compressed.size() : (uint64_t)o.size();
        const uint32_t kind = flags | (compressed_ok ? kCompressedKind : 0);
        const size_t head_size = disk_zstd ? kZstdHead : 16;
        const uint64_t head[2] = {p.key, stored};
        std::lock_guard lk(disk_mu);
        _fseeki64(disk_out, 0, SEEK_END);
        const int64_t at = _ftelli64(disk_out);
        bool wrote_ok = at >= 0 && fwrite(head, 8, 2, disk_out) == 2;
        if (disk_zstd) wrote_ok = wrote_ok && fwrite(&kind, 4, 1, disk_out) == 1;
        if (compressed_ok) {
            const uint64_t usize = o.size();
            wrote_ok = wrote_ok && fwrite(&usize, 8, 1, disk_out) == 1 &&
                       fwrite(compressed.data(), 1, compressed.size(), disk_out) == compressed.size();
        } else {
            wrote_ok = wrote_ok && fwrite(o.data(), 1, o.size(), disk_out) == o.size();
        }
        fflush(disk_out);
        if (wrote_ok) {
            const int64_t rec_at = at + (int64_t)head_size;
            Program& mp = const_cast<Program&>(p);
            for (size_t k = 0; k < mp.stages.size(); k++) {
                const StageCodePos& sp = stage_pos[k];
                if (!sp.words || (sp.store_at <= 0 && compressed_ok)) continue;
                Stage& st = mp.stages[k];
                st.code_at = sp.store_at > 0 ? (sp.store_at | kInStore) : rec_at + (int64_t)(sp.o_offset + 8);
                st.code_hash_a = sp.hash.a;
                st.code_hash_b = sp.hash.b;
                st.code_words = sp.words;
                st.record_at = rec_at;
                st.record_size = stored;
            }
        }
        if (disk_idx) {   // (after the record: an index ahead of the file would name a record it does not have)
            std::vector<uint8_t> e;
            idx_put(e, p.key, stored, kind);
            fwrite(e.data(), 1, e.size(), disk_idx);
            fflush(disk_idx);
        }
        // (the precompile's: nothing holds them but the file, and the game starts on them at once)
        if (disk_listing) disk_records[p.key].push_back({at + (int64_t)head_size, (size_t)stored, kind});
    }
#ifdef __ANDROID__
    // Return Eden shader-recompiler temporary allocations to the OS during cold-cache bursts
    // so Samsung lmkd does not OOM-kill the process.
    static std::atomic<uint32_t> android_saved_progs{0};
    if ((android_saved_progs.fetch_add(1, std::memory_order_relaxed) % 8u) == 7u) {
#ifdef M_PURGE_ALL
        mallopt(M_PURGE_ALL, 0);
#elif defined(M_PURGE)
        mallopt(M_PURGE, 0);
#endif
    }
#endif
}

bool program_cache_payload(const uint8_t* stored, size_t stored_size, uint32_t kind, std::vector<uint8_t>& plain,
                           const uint8_t** payload, size_t* payload_size) {
    *payload = stored;
    *payload_size = stored_size;
    // Only the zstd cache has compressed records. In longshot_programs.bin bit 16 of kind
    // is the record's flags word (fallback_indexed / RX_VK_MESH_INDEXED): without the
    // disk_zstd guard every such record fails to unpack and is retranslated at every start.
    if (!disk_zstd || !(kind & kCompressedKind)) return true;
    if (stored_size < 8) return false;
    uint64_t usize;
    std::memcpy(&usize, stored, 8);
    if (usize < 4 || usize > (1ull << 31)) return false;
    plain.resize((size_t)usize);
    const size_t n = ZSTD_decompress(plain.data(), plain.size(), stored + 8, stored_size - 8);
    if (ZSTD_isError(n) || n != plain.size()) return false;
    *payload = plain.data();
    *payload_size = plain.size();
    return true;
}

/// The kept variants of key read from the file (in: a handle on it, used under mu when given) and made ready, to variants
void program_cache_read(FILE* in, std::mutex* mu, uint64_t key, const std::vector<DiskRecord>& recs,
                        std::vector<std::unique_ptr<Program>>& variants) {
    g2_pan_smooth_warm_progcache(in);
    for (const DiskRecord& d : recs) {
        // (the census: the records each thread reads, and those read in play, vk_programs.h)
        struct Counted {
            const std::chrono::steady_clock::time_point t0 = std::chrono::steady_clock::now();
            ~Counted() {
                const int64_t ns = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - t0).count();
                use_counters.loads++, use_counters.load_ns += ns;
                if (programs_in_play.load(std::memory_order_relaxed) && !use_counters.background) census.play_loads++, census.play_load_ns += ns;
            }
        } counted;
        const size_t head_size = disk_zstd ? kZstdHead : 16;
        std::vector<uint8_t> data(head_size + d.size);   // (with its head: the key, size and kind are checked against the file's)
        {
            std::unique_lock<std::mutex> lk;
            if (mu) lk = std::unique_lock<std::mutex>(*mu);
            _fseeki64(in, d.at - (int64_t)head_size, SEEK_SET);
            if (fread(data.data(), 1, data.size(), in) != data.size()) continue;
        }
        uint64_t head[2];
        std::memcpy(head, data.data(), 16);
        uint32_t kind = 0;
        if (disk_zstd) std::memcpy(&kind, data.data() + 16, 4);
        if (head[0] != key || head[1] != d.size || (disk_zstd && kind != d.kind)) {
            static std::atomic<int> logged{0};
            if (logged++ < 20)
                logf("vk: program cache: no record of program %016llx at %lld as the index said: translated again", (unsigned long long)key,
                     (long long)d.at);
            continue;
        }
        std::vector<uint8_t> plain;
        const uint8_t* payload = nullptr;
        size_t payload_size = 0;
        if (!program_cache_payload(data.data() + head_size, d.size, d.kind, plain, &payload, &payload_size)) {
            static std::atomic<int> logged{0};
            if (logged++ < 20)
                logf("vk: program cache: the compressed record of program %016llx at %lld did not unpack: translated again",
                     (unsigned long long)key, (long long)d.at);
            continue;
        }
        Reader r{payload, payload + payload_size};
        auto p = std::make_unique<Program>();
        p->key = key;
        get_head(r, *p);
        static const bool reclaim_q_on = [] {
#ifdef __ANDROID__
            return env_on_or("RX_VK_MEM_SHADER_RECLAIM", 1);
#else
            return env_on_or("RX_VK_MEM_SHADER_RECLAIM", 0);
#endif
        }();
        static const bool no_state_list = env_on("RX_VK_NO_STATE_LIST");
        if (reclaim_q_on && no_state_list) {
            p->questions.clear();
            p->questions.shrink_to_fit();
        }
        p->variant = answers_hash(*p);
        const uint64_t n = r.count(1);
        bool ok = !r.bad && n <= 8;   // (a program has at most a few stages)
        for (uint64_t k = 0; ok && k < n; k++) {
            p->stages.emplace_back();
            Stage& st = p->stages.back();
            st.nvn_stage = r.get<int>();
            st.vk_stage = r.get<VkShaderStageFlagBits>();
            const uint8_t* const code_p = r.p;
            std::vector<uint32_t> spirv;
            int64_t store_at = 0;
            spirv_pack::Hash hash;
            const bool code_ok = get_code(r, spirv, &store_at, &hash);
            if (code_ok && !spirv.empty() && (store_at || !disk_zstd || !(d.kind & kCompressedKind))) {
                st.code_at = store_at ? store_at : d.at + (int64_t)(code_p + 8 - payload);
                st.code_hash_a = hash.a, st.code_hash_b = hash.b;
                st.code_words = spirv.size();
                st.record_at = d.at, st.record_size = d.size;
            }
            r.list(st.c1);
            get_info(r, st.info);
            stage_init_effective_cbuf_used(st);
            if (r.bad || !code_ok || spirv.empty()) {
                ok = false;
                break;
            }
            st.module = make_module(spirv, key, nullptr);
            static const bool lazy_mod_variants = [] {
#ifdef __ANDROID__
                return env_on_or("RX_VK_W79_LAZY_MOD_VARIANTS", 1);
#else
                return env_on_or("RX_VK_W79_LAZY_MOD_VARIANTS", 0);
#endif
            }();
            const bool eager_variants = !lazy_mod_variants || !st.code_words || !st.code_at;
            if (eager_variants && st.vk_stage == VK_SHADER_STAGE_VERTEX_BIT && st.module && nonpoint_strip_ps_on() &&
                !st.info.stores[Shader::IR::Attribute::PointSize]) {
                const std::vector<uint32_t> no_ps = strip_fixed_point_size_spirv(spirv);
                if (!no_ps.empty()) st.module_no_ps = make_module(no_ps, key, nullptr);
            }
            if (eager_variants && st.vk_stage == VK_SHADER_STAGE_FRAGMENT_BIT && st.module && w75_early_z_ro_on() &&
                early_fragment_tests_on() && auto_early_z_on() && fs_can_early_z_ro(st.info)) {
                const std::vector<uint32_t> ez = inject_early_fragment_tests_spirv(spirv);
                if (!ez.empty()) st.module_early_z_ro = make_module(ez, key, nullptr);
            }
            st.phis = fallback_size::spirv_phis(spirv.data(), spirv.size());
            st.calls = fallback_size::spirv_calls(spirv.data(), spirv.size());
            st.lane_free = fallback_lanes::spirv_lane_free(spirv.data(), spirv.size());
            if (st.vk_stage == VK_SHADER_STAGE_COMPUTE_BIT)
                st.reads_grid_c0 = spirv_reads_c0_grid_flag(spirv.data(), spirv.size());
            if (p->fallback && p->fallback_task && k == 0 && st.vk_stage == VK_SHADER_STAGE_COMPUTE_BIT) {
                spirv_words_hash128(spirv.data(), spirv.size(), p->task_spirv_hash, p->task_spirv_hash_b);
                p->task_spirv_words = (uint32_t)spirv.size();
            }
            ok = ok && st.module;
        }
        ok = ok && answers_fit(*p, p->answers);   // (claysong: an answer past the stages or their slots: not this record)
        if (!ok) {
            static std::atomic<int> logged{0};
            // Program owns the stage containers, but their Vulkan handles are not RAII-managed.
            for (Stage& st : p->stages) {
                if (st.module) {
                    vkDestroyShaderModule(dev.device, st.module, nullptr);
                    st.module = VK_NULL_HANDLE;
                }
                if (st.module_no_ps) {
                    vkDestroyShaderModule(dev.device, st.module_no_ps, nullptr);
                    st.module_no_ps = VK_NULL_HANDLE;
                }
                if (st.module_early_z_ro) {
                    vkDestroyShaderModule(dev.device, st.module_early_z_ro, nullptr);
                    st.module_early_z_ro = VK_NULL_HANDLE;
                }
            }
            if (r.bad && logged++ < 20)
                logf("vk: program cache: the record of program %016llx at %lld (%zu bytes) is not whole: left out, translated again",
                     (unsigned long long)key, (long long)d.at, d.size);
            continue;
        }
        descriptor_arrays_note(*p);   // (and every program read: vk_programs.cpp)
        p->last_used_frame.store(g_draw_present_frame.load(std::memory_order_relaxed), std::memory_order_relaxed);
        p->ready.store(true, std::memory_order_release);
        variants.push_back(std::move(p));
        st_cache_hits++;
    }
}

// ---- (claysong) A compute program's kept variants, read at its first dispatch without their code. A key has up to 64 kept
// variants (the texture answers the prepare tried), and the dispatch runs one: which one is decided from each variant's answers
// and its stage's descriptors (vk_shader.cpp still_valid), not from its SPIR-V. Reading every variant whole and making a module
// of each was half of what a first dispatch cost on the thread replaying (RTX 3090, a tour with no compute program kept ready:
// 148 first dispatches read 865 variants, 111 MB, 541 ms of their 1,048 ms; a 64-variant program 48 to 72 ms). Now each
// variant's head and descriptors are read by position around its SPIR-V, the program is given to the pick as it is, and the
// one the dispatch takes gets its code read and its module made (program_cache_complete). RX_VK_LOAD_ALL_VARIANTS=1: every
// variant whole, as before ----
// (where the code of a program read without it is: kept in the program itself, Program::code_at and code_words, not in a table
// by the program's address, which a program let go and another made at the same address would find a stale entry in)
namespace {
std::mutex light_mu;
}   // namespace
/// A kept record's program without its code. nullptr: not a record to read this way (more than one stage, a head longer than
/// kFront or a tail longer than kTailMost, one that does not read): it is read whole, as before
std::unique_ptr<Program> program_cache_read_light(FILE* in, std::mutex* mu, uint64_t key, const DiskRecord& d) {
    // (the compressed cache, RX_VK_PROGRAM_CACHE_ZSTD: a record is one zstd frame behind a 20-byte head, and nothing in it has
    // a place of its own in the file. Not a record to read this way: the caller reads it whole, program_cache_read unpacks it)
    if (disk_zstd) return nullptr;
    constexpr size_t kFront = 4096, kTailMost = 8u << 20;
    struct Counted {   // (the census, as program_cache_read counts)
        const std::chrono::steady_clock::time_point t0 = std::chrono::steady_clock::now();
        ~Counted() {
            const int64_t ns = std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - t0).count();
            use_counters.loads++, use_counters.load_ns += ns;
            if (programs_in_play.load(std::memory_order_relaxed) && !use_counters.background) census.play_loads++, census.play_load_ns += ns;
        }
    } counted;
    std::vector<uint8_t> front(16 + std::min(d.size, kFront));
    {
        std::unique_lock<std::mutex> lk;
        if (mu) lk = std::unique_lock<std::mutex>(*mu);
        _fseeki64(in, d.at - 16, SEEK_SET);
        if (fread(front.data(), 1, front.size(), in) != front.size()) return nullptr;
    }
    uint64_t head[2];
    std::memcpy(head, front.data(), 16);
    if (head[0] != key || head[1] != d.size) return nullptr;
    Reader r{front.data() + 16, front.data() + front.size()};
    auto p = std::make_unique<Program>();
    p->key = key;
    get_head(r, *p);
    p->variant = answers_hash(*p);
    if (r.get<uint64_t>() != 1 || r.bad || !p->compute) return nullptr;   // (one stage: a compute program's)
    p->stages.emplace_back();
    Stage& st = p->stages.back();
    st.nvn_stage = r.get<int>();
    st.vk_stage = r.get<VkShaderStageFlagBits>();
    uint64_t words = r.get<uint64_t>();
    // (its SPIR-V in the store: the record has only its place and hash, and the tail follows them)
    const bool in_store = (words & kStoreWords) != 0;
    words &= ~kStoreWords;
    const int64_t store_at = in_store ? r.get<int64_t>() : 0;
    if (in_store) st.code_hash_a = r.get<uint64_t>(), st.code_hash_b = r.get<uint64_t>();
    if (r.bad || (in_store && (store_at <= 0 || words >= spirv_pack::kMostWords))) return nullptr;
    const size_t code_at = (size_t)(r.p - (front.data() + 16));
    if (!words || (!in_store && words > (d.size - code_at) / 4)) return nullptr;
    const size_t tail_at = in_store ? code_at : code_at + (size_t)words * 4;
    if (d.size - tail_at > kTailMost) return nullptr;
    std::vector<uint8_t> tail(d.size - tail_at);
    if (!tail.empty()) {
        std::unique_lock<std::mutex> lk;
        if (mu) lk = std::unique_lock<std::mutex>(*mu);
        _fseeki64(in, d.at + (int64_t)tail_at, SEEK_SET);
        if (fread(tail.data(), 1, tail.size(), in) != tail.size()) return nullptr;
    }
    Reader t{tail.data(), tail.data() + tail.size()};
    t.list(st.c1);
    get_info(t, st.info);
    stage_init_effective_cbuf_used(st);
    if (t.bad || !answers_fit(*p, p->answers)) return nullptr;
    p->code_at = in_store ? (store_at | kInStore) : d.at + (int64_t)code_at, p->code_words = words;
    descriptor_arrays_note(*p);
    p->ready.store(true, std::memory_order_release);
    return p;
}
namespace {
/// (in: a handle on the cache's file, used under mu when given) the code read and the module made. busy: Intel's compiler
/// gate only tried (make_module); while another thread holds it, *busy is set, false comes back and the program is as it was
bool complete_from(Program& p, FILE* in, std::mutex* mu, bool* busy = nullptr) {
    if (!p.code_words) return !p.failed;
    const int64_t code_at = p.code_at;
    const uint64_t words = p.code_words;
    std::vector<uint32_t> spirv((size_t)words);
    p.code_words = 0;
    Stage& st = p.stages[0];
    const bool ok = read_code(in, mu, code_at, st, spirv);   // (from the file, or the shader store)
    if (ok) st.module = make_module(spirv, p.key, busy);
    if (ok && !st.module && busy && *busy) {   // (not made yet, not failed: a worker completes it, behind the gate)
        p.code_at = code_at, p.code_words = words;
        return false;
    }
    if (!ok || !st.module) {
        static std::atomic<int> logged{0};
        if (logged++ < 20)
            logf("vk: program cache: the code of compute program %016llx at %lld did not read or made no module: left out",
                 (unsigned long long)p.key, (long long)code_at);
        p.failed = true;
        return false;
    }
    st.phis = fallback_size::spirv_phis(spirv.data(), spirv.size());
    st.calls = fallback_size::spirv_calls(spirv.data(), spirv.size());
    st.lane_free = fallback_lanes::spirv_lane_free(spirv.data(), spirv.size());
    if (st.vk_stage == VK_SHADER_STAGE_COMPUTE_BIT)
        st.reads_grid_c0 = fallback_lanes::spirv_reads_c0_grid(spirv.data(), spirv.size()) ? 1 : 0;
    module_id_learned(p.key, p.variant, st.module);   // (the next run's load makes its pipeline without this read: vk_programs.h)
    return true;
}
}   // namespace
bool program_cache_complete(Program& p) {
    std::lock_guard lk(light_mu);
    return complete_from(p, disk_in, &disk_mu);
}
/// (the dispatch's, on the replay thread) program_cache_complete with Intel's compiler gate only tried: while a worker holds
/// it, *busy is set, false comes back and the program is left as it was, for a worker to complete (vk_draw.cpp dispatch)
bool program_cache_complete_ask(Program& p, bool* busy) {
    *busy = false;
    std::lock_guard lk(light_mu);
    return complete_from(p, disk_in, &disk_mu, busy);
}
/// (the load at a program's create call, vk_programs.cpp) the same for a program no other thread has yet, with the worker's
/// own handle on the file: neither light_mu nor disk_mu is held through its read, which a dispatch on the replay's thread
/// would wait behind
bool program_cache_complete_unshared(Program& p, FILE* in) {
    return complete_from(p, in, nullptr);
}

/// (shader_mu held) the kept variants of key go to its list, ready, once
void program_cache_load(uint64_t key, std::vector<std::unique_ptr<Program>>& variants, bool keep) {
    disk_init();
    if (!disk_on) return;
    // (a load the game's create call queued for this key (vk_programs.cpp) is run or waited for here, and what it read is in the
    // list before the rest is looked for: its records are not read twice, and its program is not translated a second time)
    if (!keep) programs_load_wait(key);
    std::vector<DiskRecord> recs;
    {
        std::lock_guard lk(disk_mu);
        auto it = disk_records.find(key);
        if (keep) {   // (borrowed: still on disk for play)
            // (and the records read in already: a program the state list loaded for its notes still has variants no note names,
            // which the prediction lists (program_cache_each walks disk_taken) and borrows. Their pipelines were never built: of
            // 67,106 predicted, 65,449 made, and nothing said why)
            if (it != disk_records.end()) recs = it->second;
            if (const auto t = disk_taken.find(key); t != disk_taken.end()) recs.insert(recs.end(), t->second.begin(), t->second.end());
            if (recs.empty()) return;
        } else {
            if (it == disk_records.end()) return;
            recs = std::move(it->second);
            disk_records.erase(it);
            static const bool skip_disk_taken = mem_shader_reclaim_on() && !claysong_env_on("CLAYSONG_PREPARE_ONLY", "LONGSHOT_PREPARE_ONLY");
            if (!skip_disk_taken) disk_taken[key].insert(disk_taken[key].end(), recs.begin(), recs.end());
        }
    }
    PROF_EXACT();   // (from disk: a mesh program's too)
    static const bool whole = env_on("RX_VK_LOAD_ALL_VARIANTS");
    if (keep || whole || recs.empty() || !(recs[0].kind & 1)) {
        program_cache_read(disk_in, &disk_mu, key, recs, variants);
        return;
    }
    // (a compute program at its first pick: each variant without its code, in the file's order as before; one that does not
    // read that way, whole)
#ifndef _WIN32
    // (two small reads a variant, anywhere in a file of gigabytes that is seldom in memory: all asked of the disk first, so
    // that it serves them together and not one after the other. A record's head is its first bytes, its descriptors its last)
    if (disk_in)
        for (const DiskRecord& d : recs) {
            posix_fadvise(fileno(disk_in), d.at - 16, 4096, POSIX_FADV_WILLNEED);
            if (d.size > 8192) posix_fadvise(fileno(disk_in), d.at + (int64_t)d.size - 8192, 8192, POSIX_FADV_WILLNEED);
        }
#endif
    for (const DiskRecord& d : recs) {
        if (std::unique_ptr<Program> p = program_cache_read_light(disk_in, &disk_mu, key, d)) {
            variants.push_back(std::move(p));
            st_cache_hits++;
        } else {
            program_cache_read(disk_in, &disk_mu, key, {d}, variants);
        }
    }
}

// ---- (claysong) The records by position, for the load when the game makes a program (vk_programs.cpp) ----
bool program_cache_has(uint64_t key) {
    disk_init();
    if (!disk_on) return false;
    std::lock_guard lk(disk_mu);
    const auto it = disk_records.find(key);
    return it != disk_records.end() && !it->second.empty();
}
std::vector<DiskRecord> program_cache_records(uint64_t key) {
    disk_init();
    if (!disk_on) return {};
    std::lock_guard lk(disk_mu);
    const auto it = disk_records.find(key);
    return it == disk_records.end() ? std::vector<DiskRecord>{} : it->second;
}
bool program_cache_variant(FILE* in, uint64_t key, const DiskRecord& d, uint64_t* variant) {
    if (disk_zstd) return false;   // (a compressed record's head is not read by its place: the caller takes the record whole)
    // (a record's head: its key and size, the kind word, then the answers, which are what its variant is the hash of)
    constexpr size_t kFront = 1024;
    std::vector<uint8_t> front(16 + std::min(d.size, kFront));
    if (!in || _fseeki64(in, d.at - 16, SEEK_SET) || fread(front.data(), 1, front.size(), in) != front.size()) return false;
    uint64_t head[2];
    std::memcpy(head, front.data(), 16);
    if (head[0] != key || head[1] != d.size) return false;
    Reader r{front.data() + 16, front.data() + front.size()};
    Program p;
    r.get<uint32_t>();
    r.list(p.answers);
    if (r.bad) return false;   // (more answers than the front holds: the caller reads the record whole)
    *variant = answers_hash(p);
    return true;
}
std::vector<DiskRecord> program_cache_take(uint64_t key, const std::vector<DiskRecord>& want) {
    std::vector<DiskRecord> taken;
    std::lock_guard lk(disk_mu);
    const auto it = disk_records.find(key);
    if (it == disk_records.end()) return taken;
    auto& have = it->second;
    for (const DiskRecord& w : want) {
        const auto at = std::find_if(have.begin(), have.end(), [&](const DiskRecord& d) { return d.at == w.at; });
        if (at == have.end()) continue;
        taken.push_back(*at);
        have.erase(at);
    }
    static const bool skip_disk_taken = mem_shader_reclaim_on() && !claysong_env_on("CLAYSONG_PREPARE_ONLY", "LONGSHOT_PREPARE_ONLY");
    if (!skip_disk_taken) {
        auto& gone = disk_taken[key];
        gone.insert(gone.end(), taken.begin(), taken.end());
    }
    if (have.empty()) disk_records.erase(it);
    return taken;
}
std::unordered_set<uint64_t> program_cache_kept_keys() {
    disk_init();
    std::unordered_set<uint64_t> keys;
    if (!disk_on) return keys;
    std::lock_guard lk(disk_mu);
    for (const auto& kv : disk_records)
        if (!kv.second.empty()) keys.insert(kv.first);
    return keys;
}
std::vector<uint64_t> program_cache_compute_keys() {
    disk_init();
    std::vector<uint64_t> keys;
    if (!disk_on) return keys;
    std::lock_guard lk(disk_mu);
    for (const auto& kv : disk_records)
        if (!kv.second.empty() && (kv.second[0].kind & 1)) keys.push_back(kv.first);
    return keys;
}
size_t program_cache_fallback_steps() {
    disk_init();
    // (the records program_cache_load_some(..., fallbacks) would take now, then what is in memory: start_steps::create_steps)
    std::unordered_map<uint64_t, std::vector<DiskRecord>> taken;
    if (disk_on) {
        std::lock_guard lk(disk_mu);
        for (const auto& kv : disk_records)
            if (!kv.second.empty() && (kv.second[0].kind & 4)) taken.emplace(kv.first, kv.second);
    }
    std::lock_guard lk(shader_mu);
    return start_steps::create_steps(taken, programs);
}
void program_cache_publish() {
    disk_init();
    if (!disk_on || !store_on || disk_zstd) return;
#ifdef __ANDROID__
    // (claysong) No copy on the phone: one game folder, and a second setup there begins from the first one's cache beside it
    // (begin_from_sibling). The copy was the cache again (0.2 GB) at the prepare's end, its lowest free storage; the copies
    // earlier builds left are removed
    {
        const uint64_t stamp = program_cache_stamp();
        store->with_lock([&] {
            remove(seed_path(false, stamp).c_str()), remove(seed_path(true, stamp).c_str());
            spirv_pack::prune_program_copies(store->folder(), stamp, 0);
        });
        return;
    }
#endif
    std::lock_guard lk(disk_mu);
    fflush(disk_out);
    if (disk_idx) fflush(disk_idx);
    const uint64_t stamp = program_cache_stamp();
    const std::string idx_path = disk_path.substr(0, disk_path.size() - 4) + ".idx";
    // (copied beside their places outside the store's lock (this folder's files are this Claysong's alone: their lock); under
    // it only the two renames, so disk_init opens the copy and its index as one pair, and the prune)
    const std::string fresh = fresh_name(seed_path(false, stamp)), fresh_idx = fresh_name(seed_path(true, stamp));
    bool ok = false;
    FILE *cache = open_shared(disk_path), *index = open_shared(idx_path);
    const bool copied = cache && index && copy_out(cache, fresh) && copy_out(index, fresh_idx);
    if (cache) fclose(cache);
    if (index) fclose(index);
    int pruned = 0;   // (the copies of translators before the last two: removed, as each is hundreds of MB)
    store->with_lock([&] {
        ok = copied && put_in_place(fresh, seed_path(false, stamp)) && put_in_place(fresh_idx, seed_path(true, stamp));
        pruned = spirv_pack::prune_program_copies(store->folder(), stamp, 2);
    });
    if (!ok) remove(fresh.c_str()), remove(fresh_idx.c_str());
    logf("vk: program cache: %s the shader store, for the next game folder (%s)%s", ok ? "copied into" : "not copied into",
         seed_path(false, stamp).c_str(), pruned ? "; older translators' copies removed" : "");
}
std::string program_cache_path() {
    disk_init();
    return disk_on ? disk_path : std::string();
}

/// (the precompile, before the game: vk_draw.cpp) the kept compute programs and those named, ready, each given to fn. The rest of the
/// game's programs stay on disk until a draw asks for one
size_t program_cache_load_some(const std::unordered_set<uint64_t>& wanted, const std::function<void(Program&)>& fn, bool computes,
                               bool fallbacks) {
    disk_init();
    // (read and made on several threads, each with a handle of its own on the file: one after the other, the few hundred records
    // (about 200 MB) were a second or more of the start before the first pipeline was built, a CPU or the disk at a time)
    std::vector<std::pair<uint64_t, std::vector<DiskRecord>>> work;
    if (disk_on) {
        std::lock_guard lk(disk_mu);
        for (auto it = disk_records.begin(); it != disk_records.end();) {
            // (fallbacks: and every program translated for the mesh fallback (kind 4), not only those play has drawn, whatever the
            // compute list says: their compute pipelines, made in play, took AMD up to 12 s each on first sight, the foliage and the
            // door white until then. Only a GPU without mesh shaders has such programs)
            if (wanted.count(it->first) ||
                (!it->second.empty() && ((computes && (it->second[0].kind & 1)) || (fallbacks && (it->second[0].kind & 4))))) {
                work.push_back({it->first, std::move(it->second)});
                static const bool skip_disk_taken = mem_shader_reclaim_on() && !claysong_env_on("CLAYSONG_PREPARE_ONLY", "LONGSHOT_PREPARE_ONLY");
                if (!skip_disk_taken) {
                    auto& taken = disk_taken[it->first];
                    taken.insert(taken.end(), work.back().second.begin(), work.back().second.end());
                }
                it = disk_records.erase(it);
            } else {
                ++it;
            }
        }
    }
    std::vector<std::vector<std::unique_ptr<Program>>> made(work.size());
    std::atomic<size_t> next{0}, loaded_done{0};
    const auto worker = [&] {
        FILE* in = fopen(disk_path.c_str(), "rb");
        for (;;) {
            const size_t i = next++;
            if (i >= work.size()) break;
            if (in) program_cache_read(in, nullptr, work[i].first, work[i].second, made[i]);
            else program_cache_read(disk_in, &disk_mu, work[i].first, work[i].second, made[i]);
            const size_t d = loaded_done.fetch_add(1, std::memory_order_relaxed) + 1;
            if ((d & 15) == 0 || d == work.size()) prepare_progress_tick(nullptr, d, work.size(), "programs", d == work.size());
        }
        if (in) fclose(in);
    };
    {
        const unsigned cpus = usable_cpus();
        std::vector<std::thread> threads;
        for (unsigned i = 1; i < std::min({cpus, 16u, (unsigned)work.size()}); i++) threads.emplace_back(worker);
        worker();
        for (std::thread& t : threads) t.join();
    }
    std::lock_guard lk(shader_mu);
    size_t n = 0;
    for (size_t i = 0; i < work.size(); i++) {
        auto& variants = programs[work[i].first];
        for (auto& p : made[i]) variants.push_back(std::move(p));
        for (auto& p : variants) n++, fn(*p);
    }
    // (and the mesh fallback programs in memory already, whose records an earlier read took: the state lists' programs in the
    // start that prepared the shaders. They had no compute pipelines until their first draw, which was left out: fallback_loaded.h)
    if (fallbacks) {
        std::unordered_set<uint64_t> given;
        for (const auto& w : work) given.insert(w.first);
        const size_t loaded = fallback_loaded::each(programs, given, fn);
        if (loaded) logf("vk: %zu mesh fallback programs read in earlier in this start are made ready with the rest", loaded);
        n += loaded;
    }
    if (computes) program_peek_cache_invalidate();
    return n;
}

static void destroy_borrowed_program(Program& p) {
    for (Stage& st : p.stages) {
        if (st.module) vkDestroyShaderModule(dev.device, st.module, nullptr);
        if (st.module_no_ps) vkDestroyShaderModule(dev.device, st.module_no_ps, nullptr);
        if (st.module_early_z_ro) vkDestroyShaderModule(dev.device, st.module_early_z_ro, nullptr);
    }
    if (p.mod_unpacked) {
        vkDestroyShaderModule(dev.device, p.mod_unpacked, nullptr);
        p.mod_unpacked = VK_NULL_HANDLE;
    }
    if (const VkPipeline up = p.cp_unpacked.exchange(VK_NULL_HANDLE, std::memory_order_acq_rel)) {
        vkDestroyPipeline(dev.device, up, nullptr);
    }
    if (p.layout) vkDestroyPipelineLayout(dev.device, p.layout, nullptr);
    if (p.set_layout) vkDestroyDescriptorSetLayout(dev.device, p.set_layout, nullptr);
    if (p.fb_cs_layout) vkDestroyPipelineLayout(dev.device, p.fb_cs_layout, nullptr);
    if (p.fb_cs_set_layout) vkDestroyDescriptorSetLayout(dev.device, p.fb_cs_set_layout, nullptr);
}
/// (claysong) As program_cache_borrow, every variant of key given to fn at once (alive until fn returns): the preparation's compute
/// warm hands them to several threads (vk_draw.cpp prepare_run)
void program_cache_borrow_all(uint64_t key, const std::function<void(std::vector<std::unique_ptr<Program>>&)>& fn) {
    std::vector<std::unique_ptr<Program>> variants;
    program_cache_load(key, variants, true);
    fn(variants);
    for (auto& p : variants) destroy_borrowed_program(*p);
}
/// (claysong) Program key's kept variants made for fn, then let go (modules and layouts): the records stay for play
void program_cache_borrow(uint64_t key, const std::function<void(Program&)>& fn) {
    std::vector<std::unique_ptr<Program>> variants;
    program_cache_load(key, variants, true);
    for (auto& p : variants) {
        fn(*p);
        destroy_borrowed_program(*p);
    }
}

// (claysong) Which programs' graphics modules program_cache_drop_modules let go, and which of those did not make again: kept
// here and not in Program, by key and variant, with the program let go beside them: one borrowed for the prepare
// (program_cache_borrow) has the same key and variant as the one in play, and its own modules. The programs in play live
// for the session, so an entry does not outlive its program. mu is taken last (after shader_mu and light_mu), and nothing
// is taken under it
namespace module_remake {
struct KeyVariant {
    uint64_t key = 0, variant = 0;
    bool operator==(const KeyVariant& o) const { return key == o.key && variant == o.variant; }
};
struct KeyVariantHash {
    size_t operator()(const KeyVariant& k) const { return (size_t)(k.key ^ (k.variant * 0x9E3779B97F4A7C15ull)); }
};
struct Dropped {
    const Program* program = nullptr;   // (the program whose graphics modules were let go)
    bool failed = false;                // (they did not read or make again: its new pipeline states are left out, not its built ones)
};
std::mutex mu;
std::unordered_set<KeyVariant, KeyVariantHash> built;   // (precompile_run built their noted graphics pipelines)
std::unordered_map<KeyVariant, Dropped, KeyVariantHash> dropped;
std::unordered_map<const Program*, uint32_t> in_use;   // (active build_graphics calls reading graphics st.module)
std::atomic<bool> any{false};   // (set by program_cache_drop_modules or _drop_loaded: until then nothing here is looked up)
std::atomic<int64_t> remade{0};   // (programs whose modules program_cache_complete_graphics made again)
// (claysong, RX_VK_MOD_DROP_UNBUILT) programs a build asked for (complete_graphics, build_graphics) since the last sweep: their
// rebuild or library build may be in flight or queued, so a sweep keeps their modules; touched_live: tracked since a sweep
std::unordered_set<const Program*> touched;
bool touched_live = false;
}   // namespace module_remake

void program_cache_note_built(const Program& p) {
    const module_remake::KeyVariant kv{p.key, p.variant};
    std::lock_guard rk(module_remake::mu);
    module_remake::built.insert(kv);
}

bool program_modules_dropped(const Program& p) {
    if (!module_remake::any.load(std::memory_order_acquire)) return false;
    const module_remake::KeyVariant kv{p.key, p.variant};
    std::lock_guard rk(module_remake::mu);
    const auto it = module_remake::dropped.find(kv);
    return it != module_remake::dropped.end() && it->second.program == &p;
}

bool program_modules_acquire(const Program& p) {
    const module_remake::KeyVariant kv{p.key, p.variant};
    std::lock_guard rk(module_remake::mu);
    if (module_remake::any.load(std::memory_order_relaxed)) {
        const auto it = module_remake::dropped.find(kv);
        if (it != module_remake::dropped.end() && it->second.program == &p) return false;
    }
    module_remake::in_use[&p]++;
    if (module_remake::touched_live) module_remake::touched.insert(&p);
    return true;
}

void program_modules_release(const Program& p) {
    std::lock_guard rk(module_remake::mu);
    const auto it = module_remake::in_use.find(&p);
    if (it != module_remake::in_use.end()) {
        if (--it->second == 0) module_remake::in_use.erase(it);
    }
}

bool program_cache_complete_graphics(const Program& prog) {
    if (prog.failed) return false;
    if (!module_remake::any.load(std::memory_order_acquire)) return true;
    const module_remake::KeyVariant kv{prog.key, prog.variant};
    {
        std::lock_guard rk(module_remake::mu);
        if (module_remake::touched_live) module_remake::touched.insert(&prog);
        const auto it = module_remake::dropped.find(kv);
        if (it == module_remake::dropped.end() || it->second.program != &prog) return true;
        if (it->second.failed) return false;
    }
    const auto skipped = [&](const Stage& st) {   // (a fallback program's compute stages: not in its graphics pipeline)
        return prog.fallback && (st.vk_stage & (VK_SHADER_STAGE_COMPUTE_BIT | VK_SHADER_STAGE_TASK_BIT_EXT | VK_SHADER_STAGE_MESH_BIT_EXT));
    };
    const size_t head_size = disk_zstd ? kZstdHead : 16;
    // (read with the worker's own handle on the file, and the modules made before taking light_mu: neither light_mu nor disk_mu is
    // held across the disk reads or vkCreateShaderModule, so a dispatch or pick on the replay thread never waits behind them)
    FILE* own_in = !disk_path.empty() ? fopen(disk_path.c_str(), "rb") : nullptr;
    auto read_at = [&](int64_t pos, void* dst, size_t bytes) -> bool {
        if (own_in) return _fseeki64(own_in, pos, SEEK_SET) == 0 && fread(dst, 1, bytes, own_in) == bytes;
        std::lock_guard dk(disk_mu);
        return disk_in && _fseeki64(disk_in, pos, SEEK_SET) == 0 && fread(dst, 1, bytes, disk_in) == bytes;
    };
    // (each stage's record head is checked before its code is read: a stale place is a failure, not another program's code)
    int64_t checked_at = -1;
    bool ok = true;
    std::vector<VkShaderModule> made(prog.stages.size(), VK_NULL_HANDLE);
    std::vector<VkShaderModule> made_no_ps(prog.stages.size(), VK_NULL_HANDLE);
    std::vector<VkShaderModule> made_early_z_ro(prog.stages.size(), VK_NULL_HANDLE);
    for (size_t i = 0; ok && i < prog.stages.size(); i++) {
        const Stage& st = prog.stages[i];
        if (skipped(st) || !st.code_words) continue;
        if (st.record_at != checked_at) {
            uint64_t head[2]{};
            ok = st.record_size && st.record_at >= (int64_t)head_size &&
                 read_at(st.record_at - (int64_t)head_size, head, 16) && head[0] == prog.key && head[1] == st.record_size;
            checked_at = st.record_at;
        }
        std::vector<uint32_t> spirv((size_t)st.code_words);
        ok = ok && ((st.code_at & kInStore) ? read_code(nullptr, nullptr, st.code_at, st, spirv)   // (the shader store's)
                                            : read_at(st.code_at, spirv.data(), spirv.size() * 4));
        if (ok) {
            made[i] = make_module(spirv, prog.key, nullptr);
            static const bool lazy_mod_variants = [] {
#ifdef __ANDROID__
                return env_on_or("RX_VK_W79_LAZY_MOD_VARIANTS", 1);
#else
                return env_on_or("RX_VK_W79_LAZY_MOD_VARIANTS", 0);
#endif
            }();
            const bool eager_variants = !lazy_mod_variants || !st.code_words || !st.code_at;
            if (eager_variants && made[i] && st.vk_stage == VK_SHADER_STAGE_VERTEX_BIT && nonpoint_strip_ps_on() &&
                !st.info.stores[Shader::IR::Attribute::PointSize]) {
                const std::vector<uint32_t> no_ps = strip_fixed_point_size_spirv(spirv);
                if (!no_ps.empty()) made_no_ps[i] = make_module(no_ps, prog.key, nullptr);
            }
            if (eager_variants && made[i] && st.vk_stage == VK_SHADER_STAGE_FRAGMENT_BIT && w75_early_z_ro_on() &&
                early_fragment_tests_on() && auto_early_z_on() && fs_can_early_z_ro(st.info)) {
                const std::vector<uint32_t> ez = inject_early_fragment_tests_spirv(spirv);
                if (!ez.empty()) made_early_z_ro[i] = make_module(ez, prog.key, nullptr);
            }
        }
        if (!made[i]) {
            ok = false;
            static std::atomic<int> logged{0};
            if (logged++ < 20)
                logf("vk: program cache: the code of program %016llx at %lld did not read or made no module: left out",
                     (unsigned long long)prog.key, (long long)st.code_at);
        }
    }
    if (own_in) fclose(own_in);
    const auto destroy_made = [&] {
        for (VkShaderModule m : made)
            if (m) vkDestroyShaderModule(dev.device, m, nullptr);
        for (VkShaderModule m : made_no_ps)
            if (m) vkDestroyShaderModule(dev.device, m, nullptr);
        for (VkShaderModule m : made_early_z_ro)
            if (m) vkDestroyShaderModule(dev.device, m, nullptr);
    };
    std::lock_guard lk(light_mu);
    std::lock_guard rk(module_remake::mu);
    const auto it = module_remake::dropped.find(kv);
    if (it == module_remake::dropped.end() || it->second.program != &prog) {   // (another worker made them first)
        destroy_made();
        return true;
    }
    if (!ok) {
        destroy_made();
        it->second.failed = true;
        return false;
    }
    Program& p = const_cast<Program&>(prog);
    for (size_t i = 0; i < p.stages.size(); i++) {
        if (made[i]) {
            if (!p.stages[i].module) p.stages[i].module = made[i];
            else vkDestroyShaderModule(dev.device, made[i], nullptr);
        }
        if (made_no_ps[i]) {
            if (!p.stages[i].module_no_ps) p.stages[i].module_no_ps = made_no_ps[i];
            else vkDestroyShaderModule(dev.device, made_no_ps[i], nullptr);
        }
        if (made_early_z_ro[i]) {
            if (!p.stages[i].module_early_z_ro) p.stages[i].module_early_z_ro = made_early_z_ro[i];
            else vkDestroyShaderModule(dev.device, made_early_z_ro[i], nullptr);
        }
    }
    module_remake::dropped.erase(it);
    module_remake::remade.fetch_add(1, std::memory_order_relaxed);
    return true;
}

bool program_cache_remake_module(const Program& prog, size_t stage_idx, VkShaderModule* out_mod,
                                 VkShaderModule* out_early_z_ro, VkShaderModule* out_no_ps,
                                 bool base_mod_needed) {
    if (prog.failed || stage_idx >= prog.stages.size()) return false;
    if (base_mod_needed && !out_mod) return false;
    if (out_mod) *out_mod = VK_NULL_HANDLE;
    if (out_early_z_ro) *out_early_z_ro = VK_NULL_HANDLE;
    if (out_no_ps) *out_no_ps = VK_NULL_HANDLE;
    const Stage& st = prog.stages[stage_idx];
    if (!st.code_words || !st.code_at || !st.record_size) return false;
    const size_t head_size = disk_zstd ? kZstdHead : 16;
    FILE* own_in = !disk_path.empty() ? fopen(disk_path.c_str(), "rb") : nullptr;
    auto read_at = [&](int64_t pos, void* dst, size_t bytes) -> bool {
        if (own_in) return _fseeki64(own_in, pos, SEEK_SET) == 0 && fread(dst, 1, bytes, own_in) == bytes;
        std::lock_guard dk(disk_mu);
        return disk_in && _fseeki64(disk_in, pos, SEEK_SET) == 0 && fread(dst, 1, bytes, disk_in) == bytes;
    };
    uint64_t head[2]{};
    bool ok = st.record_at >= (int64_t)head_size &&
              read_at(st.record_at - (int64_t)head_size, head, 16) &&
              head[0] == prog.key && head[1] == st.record_size;
    std::vector<uint32_t> spirv((size_t)st.code_words);
    ok = ok && ((st.code_at & kInStore) ? read_code(nullptr, nullptr, st.code_at, st, spirv)
                                        : read_at(st.code_at, spirv.data(), spirv.size() * 4));
    if (own_in) fclose(own_in);
    if (!ok) return false;
    VkShaderModule mod = VK_NULL_HANDLE;
    if (base_mod_needed && out_mod) {
        mod = make_module(spirv, prog.key, nullptr);
        if (!mod) return false;
        *out_mod = mod;
    }
    VkShaderModule mod_no_ps = VK_NULL_HANDLE;
    if (out_no_ps && st.vk_stage == VK_SHADER_STAGE_VERTEX_BIT && nonpoint_strip_ps_on() &&
        !st.info.stores[Shader::IR::Attribute::PointSize]) {
        const std::vector<uint32_t> no_ps = strip_fixed_point_size_spirv(spirv);
        if (!no_ps.empty()) {
            mod_no_ps = make_module(no_ps, prog.key, nullptr);
            if (!mod_no_ps) {
                if (mod) vkDestroyShaderModule(dev.device, mod, nullptr), *out_mod = VK_NULL_HANDLE;
                return false;
            }
            *out_no_ps = mod_no_ps;
        }
    }
    if (out_early_z_ro && st.vk_stage == VK_SHADER_STAGE_FRAGMENT_BIT && w75_early_z_ro_on() &&
        early_fragment_tests_on() && auto_early_z_on() && fs_can_early_z_ro(st.info)) {
        const std::vector<uint32_t> ez = inject_early_fragment_tests_spirv(spirv);
        if (!ez.empty()) {
            VkShaderModule mod_ez = make_module(ez, prog.key, nullptr);
            if (!mod_ez) {
                if (mod_no_ps) vkDestroyShaderModule(dev.device, mod_no_ps, nullptr), *out_no_ps = VK_NULL_HANDLE;
                if (mod) vkDestroyShaderModule(dev.device, mod, nullptr), *out_mod = VK_NULL_HANDLE;
                return false;
            }
            *out_early_z_ro = mod_ez;
        }
    }
    if (mod || mod_no_ps || (out_early_z_ro && *out_early_z_ro))
        module_remake::remade.fetch_add(1, std::memory_order_relaxed);
    return true;
}

bool drop_loaded_modules_on() {
    static const bool on = env_on_or("RX_VK_DROP_LOADED_MODULES", 1);   // (claysong_env.h: 0/off/false/no keeps them)
    return on;
}

int64_t program_cache_remade() { return module_remake::remade.load(std::memory_order_relaxed); }

namespace {
void destroy_shader_modules(const std::vector<VkShaderModule>& handles) {
    if (handles.empty() || dev.closing.load(std::memory_order_acquire) || !dev.device) return;
    for (const VkShaderModule m : handles) {
        if (m) vkDestroyShaderModule(dev.device, m, nullptr);
    }
}

bool is_fallback_compute_stage(const Program& p, const Stage& st) {
    return p.fallback &&
           (st.vk_stage & (VK_SHADER_STAGE_COMPUTE_BIT | VK_SHADER_STAGE_TASK_BIT_EXT | VK_SHADER_STAGE_MESH_BIT_EXT));
}

bool can_drop_gfx_modules(const Program& p, bool drop_spirv, bool* any_base_mod = nullptr, bool* any_variant_mod = nullptr) {
    for (const Stage& st : p.stages) {
        if (is_fallback_compute_stage(p, st)) continue;
        if (st.module && (!st.code_words || !st.record_size || (drop_spirv && !st.code_at))) return false;
        if (any_base_mod && st.module) *any_base_mod = true;
        if (any_variant_mod && (st.module_no_ps || st.module_early_z_ro)) *any_variant_mod = true;
    }
    return true;
}

size_t collect_gfx_stage_modules(Program& p, std::vector<VkShaderModule>& to_destroy, size_t* spirv_bytes_out) {
    size_t n = 0;
    for (Stage& st : p.stages) {
        if (is_fallback_compute_stage(p, st) || (!st.module && !st.module_no_ps && !st.module_early_z_ro)) continue;
        if (st.module) {
            to_destroy.push_back(st.module);
            st.module = VK_NULL_HANDLE;
            if (spirv_bytes_out) *spirv_bytes_out += st.code_words * 4;
            n++;
        }
        if (st.module_no_ps) {
            to_destroy.push_back(st.module_no_ps);
            st.module_no_ps = VK_NULL_HANDLE;
        }
        if (st.module_early_z_ro) {
            to_destroy.push_back(st.module_early_z_ro);
            st.module_early_z_ro = VK_NULL_HANDLE;
        }
    }
    return n;
}
}   // namespace

size_t program_cache_drop_loaded_ex(Program& p, size_t* spirv_bytes_out) {
    if (spirv_bytes_out) *spirv_bytes_out = 0;
    if (p.compute || p.failed || p.stages.empty() || dev.closing.load(std::memory_order_acquire) || !dev.device) return 0;
    if (!can_drop_gfx_modules(p, true)) return 0;   // (not remade from the file: kept)
    const module_remake::KeyVariant kv{p.key, p.variant};
    std::vector<VkShaderModule> to_destroy;
    size_t n = 0;
    size_t bytes = 0;
    {
        std::lock_guard rk(module_remake::mu);
        if (module_remake::in_use.count(&p)) return 0;   // (another thread is inside build_graphics reading st.module)
        if (p.opt0_upgrade_pending.load(std::memory_order_acquire) != 0u) return 0;
        if (p.gfx_jobs_pending.load(std::memory_order_acquire) != 0u) return 0;
        if (const auto it = module_remake::dropped.find(kv); it != module_remake::dropped.end() && it->second.program != &p)
            return 0;   // (one program let go by key and variant: another of the same ones keeps its modules)
        // (before the first module goes: a pipeline build asks the table from here on)
        module_remake::any.store(true, std::memory_order_release);
        n = collect_gfx_stage_modules(p, to_destroy, &bytes);
        if (n) module_remake::dropped[kv] = module_remake::Dropped{&p, false};
    }
    destroy_shader_modules(to_destroy);
    if (spirv_bytes_out) *spirv_bytes_out = bytes;
    return n;
}

size_t program_cache_drop_loaded(Program& p) {
    return program_cache_drop_loaded_ex(p, nullptr);
}

// (claysong, RX_VK_MOD_DROP_UNBUILT) modules of programs with no graphics pipeline built that program_cache_drop_modules let go,
// and their SPIR-V bytes, for the log (vk_draw.cpp run_mod_drop)
std::atomic<uint64_t> g_mod_drop_unbuilt_n{0}, g_mod_drop_unbuilt_bytes{0};
std::atomic<bool> g_mod_drop_unbuilt_armed{false};   // (set by the sweep's caller once play has settled)

namespace {
// unbuilt_ok: RX_VK_MOD_DROP_UNBUILT armed and every build since the last sweep tracked (program_cache_drop_modules_ex)
DropModulesResult program_cache_drop_modules_locked(bool check_reclaim_env, std::vector<VkShaderModule>& to_destroy,
                                                    bool unbuilt_ok = false) {
    DropModulesResult res{};
    if (dev.closing.load(std::memory_order_acquire) || !dev.device) return res;
    // (before the first module goes: a pipeline build from here on asks the table, and waits on mu until this walk is done)
    module_remake::any.store(true, std::memory_order_release);
    const bool drop_spirv = drop_spirv_modules_on();
    static const bool reclaim_on = [] {
#ifdef __ANDROID__
        return env_on_or("RX_VK_MEM_SHADER_RECLAIM", 1);
#else
        return env_on_or("RX_VK_MEM_SHADER_RECLAIM", 0);
#endif
    }();
    const bool allow_built_gfx = !check_reclaim_env || reclaim_on || drop_spirv;
    // (RX_VK_MOD_DROP_UNBUILT only with RX_VK_DROP_SPIRV_MODULES off: that switch has its own unbuilt sweep, never both)
    static const bool mod_drop_unbuilt_env = env_on("RX_VK_MOD_DROP_UNBUILT");
    const bool mod_drop_unbuilt = mod_drop_unbuilt_env && unbuilt_ok && !drop_spirv;
    const uint64_t cur_f = g_draw_present_frame.load(std::memory_order_relaxed);
    const int64_t wp = g_draw_world_present.load(std::memory_order_relaxed);
    const bool steady_world = (wp >= 0) && (cur_f >= (uint64_t)wp + 60u);
    constexpr uint64_t kUnbuiltCooldownFrames = 120u;
    for (auto& kv : programs) {
        for (auto& p : kv.second) {
            if (!p || !p->ready.load(std::memory_order_acquire) || p->failed) continue;
            if (p->compute) {
                if ((p->compute_pipeline != VK_NULL_HANDLE || p->compute_state.load(std::memory_order_acquire) == 2) &&
                    !p->stages.empty() && p->stages[0].module &&
                    !module_remake::in_use.count(p.get()) &&
                    p->opt0_upgrade_pending.load(std::memory_order_acquire) == 0u) {
                    to_destroy.push_back(p->stages[0].module);
                    p->stages[0].module = VK_NULL_HANDLE;
                    res.modules++;
                    res.compute_programs++;
                    res.spirv_bytes += p->stages[0].code_words * 4;
                }
                continue;
            }
            if (p->fallback && p->compute_state.load(std::memory_order_acquire) == 2 &&
                !module_remake::in_use.count(p.get()) &&
                p->opt0_upgrade_pending.load(std::memory_order_acquire) == 0u) {
                for (Stage& st : p->stages) {
                    if (st.module && st.vk_stage == VK_SHADER_STAGE_COMPUTE_BIT) {
                        to_destroy.push_back(st.module);
                        st.module = VK_NULL_HANDLE;
                        res.modules++;
                        res.spirv_bytes += st.code_words * 4;
                    }
                }
            }
            // (for an un-noted program or variant, or when no graphics pipeline was built before the title: keep its vertex and
            // fragment modules unless RX_VK_DROP_SPIRV_MODULES=1 drops unbuilt sibling variants past cooldown)
            const module_remake::KeyVariant key_variant{p->key, p->variant};
            const bool built_gfx = module_remake::built.count(key_variant) ||
                                   (allow_built_gfx && p->has_built_gfx.load(std::memory_order_acquire));
            bool drop_unbuilt = false;
            bool mod_unbuilt = false;   // (RX_VK_MOD_DROP_UNBUILT's own pick, counted for its log)
            if (!built_gfx) {
                if (!drop_spirv) {
                    // (claysong, RX_VK_MOD_DROP_UNBUILT=1) a program with no graphics pipeline built yet lets its modules go too
                    // when every stage can be remade from the file (as program_cache_drop_loaded asks): its first build remakes
                    // them (program_cache_complete_graphics), the same SPIR-V, so the same pipelines; a disk read on that build
                    if (!mod_drop_unbuilt || p->fallback || module_remake::touched.count(p.get())) continue;
                    bool remakeable = true;
                    for (const Stage& st : p->stages)
                        if (st.module && (!st.code_words || !st.record_size || !st.code_at)) { remakeable = false; break; }
                    if (!remakeable) continue;
                    mod_unbuilt = drop_unbuilt = true;
                } else {
                    const uint64_t last_f = p->last_used_frame.load(std::memory_order_relaxed);
                    if (steady_world && cur_f > last_f && (cur_f - last_f) >= kUnbuiltCooldownFrames) {
                        drop_unbuilt = true;
                    } else {
                        bool has_base = false;
                        if (can_drop_gfx_modules(*p, true, &has_base) && has_base) res.skipped_cooldown = true;
                        continue;
                    }
                }
            }
            // (one program let go by key and variant: another of the same ones in memory keeps its modules)
            if (const auto it = module_remake::dropped.find(key_variant);
                it != module_remake::dropped.end() && it->second.program != p.get())
                continue;
            if (p->gfx_jobs_pending.load(std::memory_order_acquire) != 0u ||
                p->opt0_upgrade_pending.load(std::memory_order_acquire) != 0u ||
                (p->fallback && p->compute_state.load(std::memory_order_acquire) == 1) ||
                module_remake::in_use.count(p.get())) {
                if (drop_spirv) {
                    bool has_base = false;
                    if (can_drop_gfx_modules(*p, true, &has_base) && has_base) res.skipped_cooldown = true;
                }
                continue;
            }
            bool has_base = false, has_var = false;
            if (!can_drop_gfx_modules(*p, drop_spirv, &has_base, &has_var)) continue;
            if (!has_base && !has_var) continue;
            size_t dropped_bytes = 0;
            const size_t n = collect_gfx_stage_modules(*p, to_destroy, &dropped_bytes);
            if (n > 0) {
                res.modules += n;
                res.spirv_bytes += dropped_bytes;
                module_remake::dropped[key_variant] = module_remake::Dropped{p.get(), false};
                if (drop_unbuilt) res.unbuilt_graphics_programs++;
                else res.graphics_programs++;
                if (mod_unbuilt) {
                    g_mod_drop_unbuilt_n.fetch_add(n, std::memory_order_relaxed);
                    g_mod_drop_unbuilt_bytes.fetch_add(dropped_bytes, std::memory_order_relaxed);
                }
            }
        }
    }
    return res;
}
}   // namespace

DropModulesResult program_cache_drop_modules_ex() {
    if (dev.closing.load(std::memory_order_acquire) || !dev.device) return {};
    std::vector<VkShaderModule> to_destroy;
    DropModulesResult res{};
    {
        std::lock_guard sk(shader_mu);
        std::lock_guard lk(light_mu);
        std::lock_guard rk(module_remake::mu);
        // (RX_VK_MOD_DROP_UNBUILT: unbuilt programs only when armed and when every build since the last sweep was tracked;
        // the tracking restarts here)
        const bool unbuilt_ok = g_mod_drop_unbuilt_armed.load(std::memory_order_acquire) && module_remake::touched_live;
        struct TouchedReset {
            ~TouchedReset() {   // (switch off: nothing tracked, as before)
                static const bool on = env_on("RX_VK_MOD_DROP_UNBUILT");
                module_remake::touched.clear(), module_remake::touched_live = on;
            }
        } touched_reset;
        res = program_cache_drop_modules_locked(true, to_destroy, unbuilt_ok);
    }
    destroy_shader_modules(to_destroy);
    return res;
}

size_t program_cache_drop_modules() { return program_cache_drop_modules_ex().modules; }

void program_cache_collect_ready_programs(std::vector<Program*>& out) {
    out.clear();
    std::lock_guard sk(shader_mu);
    for (auto& kv : programs) {
        for (auto& p : kv.second) {
            if (!p || !p->ready.load(std::memory_order_acquire) || p->failed) continue;
            if (p->compute || p->fallback) out.push_back(p.get());
        }
    }
}

size_t program_cache_drop_modules_try() {
    if ((!mem_shader_reclaim_on() && !drop_spirv_modules_on()) ||
        dev.closing.load(std::memory_order_acquire) || !dev.device)
        return 0;
    std::vector<VkShaderModule> to_destroy;
    DropModulesResult res{};
    {
        std::unique_lock<std::mutex> sk(shader_mu, std::defer_lock);
        std::unique_lock<std::mutex> lk(light_mu, std::defer_lock);
        std::unique_lock<std::mutex> rk(module_remake::mu, std::defer_lock);
        if (std::try_lock(sk, lk, rk) != -1) return 0;
        res = program_cache_drop_modules_locked(false, to_destroy);
    }
    destroy_shader_modules(to_destroy);
    return res.modules;
}

/// (claysong, the prepare's driver part: vk_draw.cpp warm_libraries) the key of every kept graphics and mesh program, whoever made
/// it (the seed, a state list, play), in the file's order, from the list of records alone: program_cache_each reads every record
/// for its list, the whole file (6.7 GB with every program of the game). *loaded: the variants read in already, whose records
/// that list no longer names (see loaded_variants)
std::vector<uint64_t> program_cache_keys(std::vector<Program*>* loaded) {
    disk_init();
    std::vector<std::pair<int64_t, uint64_t>> at;
    if (disk_on) {
        std::lock_guard lk(disk_mu);
        for (const auto& kv : disk_records)
            if (!kv.second.empty() && !(kv.second[0].kind & 1)) at.push_back({kv.second[0].at, kv.first});
    }
    std::sort(at.begin(), at.end());   // (file order: borrowed one after the other, the disk is read forwards)
    std::vector<uint64_t> keys;
    keys.reserve(at.size());
    for (const auto& a : at) keys.push_back(a.second);
    std::lock_guard lk(shader_mu);
    for (const auto& kv : programs)
        for (const auto& p : kv.second)
            if (p->ready.load(std::memory_order_acquire) && !p->failed && !p->compute) loaded->push_back(p.get());
    return keys;
}

/// (claysong, the prediction: vk_predict.cpp) every kept graphics program variant, read without making its modules. fn is called on
/// several threads at once, in no order
void program_cache_each(const std::function<void(const KeptProgram&)>& fn) {
    disk_init();
    if (!disk_on) return;
    std::vector<std::pair<uint64_t, DiskRecord>> all;
    {
        std::lock_guard lk(disk_mu);
        for (const auto* list : {&disk_records, &disk_taken})
            for (const auto& kv : *list)
                for (const DiskRecord& d : kv.second)
                    if (!(d.kind & 1)) all.push_back({kv.first, d});
    }
    std::sort(all.begin(), all.end(), [](const auto& a, const auto& b) { return a.second.at < b.second.at; });   // (file order)
    // (read on several threads, each with a handle of its own and a run of records at a time, as program_cache_load_some: on one,
    // under disk_mu, every record of the game (5.6 GB) was 7-16 s of the prediction's "deciding", the file in memory already)
    constexpr size_t kRun = 64;
    std::atomic<size_t> next{0}, done{0};
    const auto worker = [&] {
        FILE* in = fopen(disk_path.c_str(), "rb");
        KeptProgram k;
        std::vector<uint8_t> data;
        for (;;) {
            prepare_poll_pause();
            if (prepare_stopped()) break;
            const size_t first = next.fetch_add(kRun);
            if (first >= all.size()) break;
            const size_t last = std::min(first + kRun, all.size());
            for (size_t i = first; i < last; i++) {
                const auto& [key, d] = all[i];
                data.resize(d.size);
                if (in) {
                    if (_fseeki64(in, d.at, SEEK_SET) || fread(data.data(), 1, d.size, in) != d.size) continue;
                } else {
                    std::lock_guard lk(disk_mu);
                    _fseeki64(disk_in, d.at, SEEK_SET);
                    if (fread(data.data(), 1, d.size, disk_in) != d.size) continue;
                }
                std::vector<uint8_t> plain;
                const uint8_t* payload = nullptr;
                size_t payload_size = 0;
                if (!program_cache_payload(data.data(), data.size(), d.kind, plain, &payload, &payload_size)) continue;
                Reader r{payload, payload + payload_size};
                Program p;
                p.key = key;
                get_head(r, p);   // (the whole head: reading past only part of it took the fallback's fields for the stage count)
                k.key = key, k.variant = answers_hash(p), k.mesh = p.mesh, k.at = d.at;
                const uint64_t n = r.count(1);
                k.stages.resize(n <= 8 ? n : 0);
                for (auto& [stage, spirv] : k.stages) {
                    r.get<int>();
                    stage = r.get<VkShaderStageFlagBits>();
                    int64_t store_at = 0;
                    if (!get_code(r, spirv, &store_at)) r.bad = true;   // (in the record, or the shader store)
                    std::vector<uint8_t> c1;
                    r.list(c1);
                    Shader::Info info;
                    get_info(r, info);
                }
                if (!r.bad && !k.stages.empty()) fn(k);
            }
            const size_t d = done.fetch_add(last - first, std::memory_order_relaxed) + (last - first);
            prepare_progress_tick(nullptr, d, all.size(), "programs", d >= all.size());
        }
        if (in) fclose(in);
    };
    const unsigned cpus = usable_cpus();
    std::vector<std::thread> threads;
    for (unsigned i = 1; i < std::min<size_t>({cpus, 16u, (all.size() + kRun - 1) / kRun}); i++) threads.emplace_back(worker);
    worker();
    for (std::thread& t : threads) t.join();
}

unsigned usable_cpus() {
    const unsigned all = std::max(1u, std::thread::hardware_concurrency());
    DWORD_PTR proc = 0, sys = 0;
    if (!GetProcessAffinityMask(GetCurrentProcess(), &proc, &sys) || !proc) return all;
    unsigned n = 0;
    for (uint64_t m = (uint64_t)proc; m; m &= m - 1) n++;
    // (a mask covers one processor group, 64 CPUs at most: past that, Windows may run the process on every group)
    return n < 64 ? std::clamp(n, 1u, all) : all;
}
/// (claysong) The physical cores among the logical processors the process may run on: Threaded rendering's Auto count
/// (threaded_rendering.h, whose Auto was measured by cores: on 4 cores the old recorder thread made a third of the frames
/// long, 18 Nov). GetLogicalProcessorInformation's cores, one mask each of its logical processors (on Linux host/posix's,
/// from sysfs core_id and physical_package_id), each counted once when any of its logical processors is in the affinity
/// mask (threaded::cores_of), so a Steam Deck's 4 cores and 8 threads count 4. The affinity mask not read: every core. The
/// cores not read (the call fails, or no core is in the mask): usable_cpus, the logical count, as before. Never more than
/// that
unsigned usable_cores() {
    DWORD_PTR proc = 0, sys = 0;
    if (!GetProcessAffinityMask(GetCurrentProcess(), &proc, &sys) || !proc) proc = ~(DWORD_PTR)0;
    std::vector<SYSTEM_LOGICAL_PROCESSOR_INFORMATION> info;
    DWORD len = 0;
    if (!GetLogicalProcessorInformation(nullptr, &len) && len) {   // (the size it needs)
        info.resize(len / sizeof(SYSTEM_LOGICAL_PROCESSOR_INFORMATION) + 1);
        len = (DWORD)(info.size() * sizeof(SYSTEM_LOGICAL_PROCESSOR_INFORMATION));
        if (GetLogicalProcessorInformation(info.data(), &len)) info.resize(len / sizeof(SYSTEM_LOGICAL_PROCESSOR_INFORMATION));
        else info.clear();
    }
    std::vector<uint64_t> masks;
    for (const SYSTEM_LOGICAL_PROCESSOR_INFORMATION& e : info)
        if (e.Relationship == RelationProcessorCore) masks.push_back((uint64_t)e.ProcessorMask);
    const unsigned cores = threaded::cores_of(masks.data(), (unsigned)masks.size(), (uint64_t)proc), cpus = usable_cpus();
    return cores ? std::min(cores, cpus) : cpus;
}
unsigned half_cpus() {
    return std::max(1u, std::min(std::max(1u, std::thread::hardware_concurrency()) / 2, usable_cpus()));
}
bool segment_heap() {
#ifdef _WIN32
    return prepare_workers::segment_heap_signature(GetProcessHeap());
#else
    return false;
#endif
}
unsigned prepare_cpus() {
    uint64_t avail_mb = 0;
#ifdef _WIN32
    MEMORYSTATUSEX m{sizeof m};
    if (GlobalMemoryStatusEx(&m)) avail_mb = m.ullAvailPhys >> 20;
#endif
    return prepare_workers::count(half_cpus(), usable_cpus(), avail_mb, segment_heap());
}

void program_cache_flush() {
    std::lock_guard lk(disk_mu);
    if (disk_out) {
        fflush(disk_out);
#ifndef _WIN32
        fsync(fileno(disk_out));
#endif
    }
    if (disk_idx) {
        fflush(disk_idx);
#ifndef _WIN32
        fsync(fileno(disk_idx));
#endif
    }
}

size_t program_cache_count() {
    std::lock_guard lk(disk_mu);
    return disk_records.size() + disk_taken.size();
}

void program_cache_prune_stale() {
    const uint64_t stamp = program_cache_stamp();
    char keep_hex[17];
    snprintf(keep_hex, sizeof keep_hex, "%016llx", (unsigned long long)stamp);
    const std::string dir = cache_path("");
    if (dir.empty()) return;
    std::error_code ec;
    size_t pruned = 0;
    for (const auto& ent : std::filesystem::directory_iterator(dir, ec)) {
        if (!ent.is_regular_file(ec)) continue;
        const std::string name = ent.path().filename().string();
        if (name.rfind("programs-", 0) != 0) continue;
        const size_t dot = name.find('.', 9);
        if (dot == std::string::npos || dot - 9 != 16) continue;
        const std::string key = name.substr(9, 16);
        bool hex_ok = true;
        for (char c : key) {
            if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) { hex_ok = false; break; }
        }
        if (!hex_ok || key == keep_hex) continue;
        const std::string suf = name.substr(dot);
        if (suf == ".bin" || suf == ".idx" || suf == ".bin.lock" ||
            suf == ".zst.bin" || suf == ".zst.idx" || suf == ".zst.bin.lock" ||
            suf == ".fallback.bin" || suf == ".fallback.idx" || suf == ".fallback.bin.lock") {
            std::error_code rm_ec;
            if (std::filesystem::remove(ent.path(), rm_ec)) pruned++;
        }
    }
    if (pruned > 0) {
        logf("vk: program cache: pruned %zu stale programs-<other_key>.* files (kept %s)", pruned, keep_hex);
    }
}

// (RX_VK_MEM_ACCOUNT) The programs in memory: the objects with their stages' own vectors, and the modules they hold in the driver
// (SPIR-V known where the stage has its place in the file; the driver line has every module's). "built": the modules of programs
// whose graphics pipeline is made, the ones program_cache_drop_modules_try can let go. shader_mu tried, not waited for
std::string progcache_mem_account() {
    std::string out;
    {
        std::unique_lock sk(shader_mu, std::try_to_lock);
        if (!sk.owns_lock()) {
            out = " (busy)";
        } else {
            uint64_t n = 0, stages = 0, bytes = 0, mods = 0, mod_known = 0, built_mods = 0, built_known = 0, extra_mods = 0, compute = 0;
            for (const auto& [key, variants] : programs) {
                bytes += variants.capacity() * sizeof(void*);
                for (const auto& p : variants) {
                    if (!p) continue;
                    n++, compute += p->compute;
                    bytes += sizeof(Program) + p->stages.capacity() * sizeof(Stage) + p->answers.capacity() * sizeof(Program::Answer) +
                             p->questions.capacity() + p->binding_types.capacity() * sizeof(VkDescriptorType) +
                             p->fb_cs_binding_types.capacity() * sizeof(VkDescriptorType) + p->fallback_compute.capacity() * sizeof(VkPipeline);
                    const bool built = p->has_built_gfx.load(std::memory_order_relaxed);
                    for (const Stage& st : p->stages) {
                        stages++;
                        bytes += st.c1.capacity();
                        for (const auto& h : st.info.handle_programs) bytes += sizeof h + h.capacity() * sizeof(uint32_t);
                        extra_mods += (st.module_no_ps != VK_NULL_HANDLE) + (st.module_early_z_ro != VK_NULL_HANDLE);
                        if (!st.module) continue;
                        mods++, mod_known += st.code_words * 4;
                        if (built) built_mods++, built_known += st.code_words * 4;
                    }
                }
            }
            out += mem_field("programs", n, bytes + mem_of(programs));
            char b[256];
            std::snprintf(b, sizeof b, " (%llu compute, %llu stages); modules %llu (%.1f MB of SPIR-V known) and %llu early-z / no-ps; of a "
                          "program with its graphics pipeline built %llu (%.1f MB known);", (unsigned long long)compute,
                          (unsigned long long)stages, (unsigned long long)mods, mod_known / 1048576.0, (unsigned long long)extra_mods,
                          (unsigned long long)built_mods, built_known / 1048576.0);
            out += b;
        }
    }
    {
        std::unique_lock lk(disk_mu, std::try_to_lock);
        if (lk.owns_lock()) {
            uint64_t recs = 0, taken = 0;
            for (const auto& [k, v] : disk_records) recs += v.capacity() * sizeof(DiskRecord);
            for (const auto& [k, v] : disk_taken) taken += v.capacity() * sizeof(DiskRecord);
            out += mem_field("records", disk_records.size(), mem_of(disk_records) + recs);
            out += mem_field("records taken", disk_taken.size(), mem_of(disk_taken) + taken);
        }
    }
    {
        std::unique_lock rk(module_remake::mu, std::try_to_lock);
        if (rk.owns_lock()) out += mem_field("let go", module_remake::dropped) + mem_field("built", module_remake::built);
    }
    return out;
}

} // namespace mkwvk

extern "C" {
#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
uint64_t rx_vk_compute_cache_key_u64(void) {
    mkwvk::ensure_device_props_probed();
    return mkwvk::program_cache_stamp_live();
}

#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
void rx_vk_format_cache_key(char out[17]) {
    if (!out) return;
    mkwvk::ensure_device_props_probed();
    const uint64_t k = mkwvk::program_cache_stamp_live();
    snprintf(out, 17, "%016llx", (unsigned long long)k);
}
}
