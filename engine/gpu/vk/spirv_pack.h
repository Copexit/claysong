// (claysong) The shader store: every program's SPIR-V kept once, by its content, for every game folder of the player.
//
// A game folder's longshot_programs.bin held each stage's SPIR-V itself: 7.5 GB a build, half of it the same SPIR-V again
// (programs sharing a vertex or a fragment stage), and the same again in every other build. Two builds a player kept, stable
// v3.0.0 and nightly-486, with different translator stamps: 47,592 of their 47,798 programs translated to byte-identical
// SPIR-V, 14.7 GB stored for 3.5 GB distinct (Claysong #1649, #1759). So the SPIR-V goes here, once, and a record says where.
//
// Where: %LOCALAPPDATA%\Claysong\shaders\ (Windows), $XDG_CACHE_HOME/claysong/shaders/ else ~/.cache/claysong/shaders/
// (Linux); LONGSHOT_SHADER_STORE names another folder, or 0 for none (each record keeps its SPIR-V, as before the store).
//
//   spirv.zpack  a 16-byte head ('LSPK', version, store id, compaction revision), then blobs: [hash a u64][hash b u64][sizes u64][bytes]
//   spirv.zidx   a 16-byte head ('LSPI', version, the same id and revision), then 32 bytes a blob: [hash a][hash b][at i64][sizes u64]
//
// sizes: the stage's word count in the low 32 bits, the bytes stored in the high 32. A blob is one zstd frame (level 1) of the
// words, or the words as they are where that would not be smaller (stored == 4 x words). SPIR-V compresses about 3.7x: 5.5 GB of
// it is 1.5 GB here, at about 70 us a stage to read back (Claysong #1649). The hashes are of the words, not of the frame.
// Format 1 kept the words in spirv.pack and spirv.idx. Those files are left as they are for the builds that read them: such a
// build takes a head of another version for damage and makes the store again, so this format has names of its own.
//
// Appended to during play. Several Claysongs may write at once (a build preparing while another plays): an append takes the
// store's lock (a lock on spirv.lock, which the system lets go when a Claysong ends), first reads what the others added to the
// index since, and writes the blob, then its index entry. A blob is read by its place (its bytes' offset in spirv.zpack) and
// the hash the record naming it keeps: only when its head has that hash and the words as read hash to it. So whatever lies
// at a place now (a blob cut short, zeros where a crash left the disk's blocks unwritten, another blob where a pack cut short
// by hand, or made again, had one) is never SPIR-V given to the driver in its stead: the program is translated again and its
// words written again (the bad place no longer given out). Index entries keep their 32-byte grid when a write of one was cut
// short, so one damaged write spoils no other blob.
//
// Shader preparation can compact a large store while no current renderer holds it open.
// Retained blobs move, so old records can find them by hash. An evicted blob is a regular
// cache miss. The store id stays the same, and the revision matches the index to the pack.
// The id: a store made again (deleted, by the player or the launcher's Free up space; or one of its files damaged) has
// another, and a game folder's cache written for the old one starts over (vk_progcache.cpp disk_init) rather than name blobs
// that are gone (a cache whose claysong_shader_store_ref.txt names its store, and that store is out of reach this run, is kept
// instead). It is made as new files put in the old ones' place, never the old ones cut short: a Claysong reading them
// keeps them (Linux), and while one has them open they are not replaced (Windows: this run goes without the store). A store
// that cannot be read this run (a file held by another program) is not made again either.
#pragma once
#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <io.h>
#else
#include <fcntl.h>
#include <sys/file.h>
#include <unistd.h>
#endif
#include <algorithm>
#include <atomic>
#include <cerrno>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <mutex>
#include <random>
#include <string>
#include <system_error>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>
// (SPIRV_PACK_NO_ZSTD: for tests that stand in for zstd themselves. Blobs are then stored as they are and a frame is not read)
#ifndef SPIRV_PACK_NO_ZSTD
#include "zstd.h"
#endif

namespace spirv_pack {

constexpr uint32_t kPackMagic = 0x4B50534C;   // ("LSPK")
constexpr uint32_t kIdxMagic = 0x4950534C;    // ("LSPI")
constexpr uint32_t kVersion = 2;
constexpr int kZstdLevel = 1;   // (level 3 is no smaller on SPIR-V, level 9 a few percent for 6x the time)
constexpr size_t kHead = 16;
constexpr size_t kBlobHead = 24;
constexpr size_t kEntry = 32;
constexpr uint64_t kMostWords = 1ull << 24;   // (64 MB of SPIR-V: no stage comes near it; a larger count is a damaged entry)
constexpr int64_t kMostAt = 1ll << 48;         // (a place past 256 TB: a damaged entry)

struct Hash {
    uint64_t a = 0, b = 0;
    bool operator==(const Hash& o) const { return a == o.a && b == o.b; }
};
/// A blob's sizes word: its words in the low half, the bytes stored in the high half
inline uint64_t pack_sizes(uint64_t words, uint64_t stored) { return words | stored << 32; }
inline uint64_t words_of(uint64_t sizes) { return sizes & 0xFFFFFFFFu; }
inline uint64_t stored_of(uint64_t sizes) { return sizes >> 32; }
/// Whether a sizes word is one put writes
inline bool sizes_ok(uint64_t sizes) {
    const uint64_t n = words_of(sizes), s = stored_of(sizes);
    return n && n < kMostWords && s && s <= n * 4;
}

struct HashHash {
    size_t operator()(const Hash& h) const { return (size_t)(h.a ^ (h.b * 0x9E3779B97F4A7C15ull)); }
};

/// 128 bits of a stage's words: two independent 64-bit hashes (FNV-1a over the words, and a multiply-rotate mix with
/// murmur's finaliser). The words are the key: two stages with one hash are one blob, so the hash is wide
inline Hash hash_words(const uint32_t* w, size_t n) {
    uint64_t a = 0xCBF29CE484222325ull, b = 0x9E3779B97F4A7C15ull ^ ((uint64_t)n * 0xC2B2AE3D27D4EB4Full);
    for (size_t i = 0; i < n; i++) {
        a = (a ^ w[i]) * 0x100000001B3ull;
        b ^= (uint64_t)w[i] * 0xFF51AFD7ED558CCDull;
        b = ((b << 31) | (b >> 33)) * 0xC4CEB9FE1A85EC53ull;
    }
    b ^= b >> 33, b *= 0xFF51AFD7ED558CCDull, b ^= b >> 33, b *= 0xC4CEB9FE1A85EC53ull, b ^= b >> 33;
    return {a, b};
}

/// The store's folder: LONGSHOT_SHADER_STORE (0: none), else the player's local cache folder. "" for none
inline std::string default_dir() {
    if (const char* s = std::getenv("LONGSHOT_SHADER_STORE"); s && *s) return std::strcmp(s, "0") == 0 ? std::string() : std::string(s);
#ifdef _WIN32
    if (const char* l = std::getenv("LOCALAPPDATA"); l && *l) return std::string(l) + "\\Claysong\\shaders";
    return {};
#else
    if (const char* x = std::getenv("XDG_CACHE_HOME"); x && *x == '/') return std::string(x) + "/claysong/shaders";
    if (const char* h = std::getenv("HOME"); h && *h) return std::string(h) + "/.cache/claysong/shaders";
    return {};
#endif
}

/// The copies of prepared program caches beside the store (vk_progcache.cpp seed_path: spirv.pack.programs-<stamp> and
/// spirv.idx.programs-<stamp>, one pair per translator, several hundred MB each): `stamp`'s pair kept, and the `others` newest
/// pairs of other stamps by when their pack was written; every older pair removed, and every copy's temporary
/// (`*.programs-*.new*`, vk_progcache.cpp fresh_name) an hour old, which a Claysong stopped while copying left. Run under the
/// store's lock (Store::with_lock), so no Claysong is opening one meanwhile. How many pairs were removed.
inline int prune_program_copies(const std::string& folder, uint64_t stamp, size_t others) {
    namespace fs = std::filesystem;
    static const std::string pack = "spirv.pack.programs-", idx = "spirv.idx.programs-";
    char mine[17];
    std::snprintf(mine, sizeof mine, "%016llx", (unsigned long long)stamp);
    std::vector<std::pair<fs::file_time_type, std::string>> found;   // (when each other stamp's pack was written, its stamp)
    std::unordered_set<std::string> stamps;
    std::error_code ec;
    const auto hour_ago = fs::file_time_type::clock::now() - std::chrono::hours(1);
    for (fs::directory_iterator it(fs::path(folder), ec), end; !ec && it != end; it.increment(ec)) {
        const std::string name = it->path().filename().string();
        // (a copy's temporary: one being written now is younger than an hour, one a stopped Claysong left is not)
        if ((!name.compare(0, pack.size(), pack) || !name.compare(0, idx.size(), idx)) && name.find(".new") != std::string::npos) {
            std::error_code t, gone;
            const auto when = fs::last_write_time(it->path(), t);
            if (!t && when < hour_ago) fs::remove(it->path(), gone);
            continue;
        }
        for (const std::string* kind : {&pack, &idx}) {
            if (name.size() != kind->size() + 16 || name.compare(0, kind->size(), *kind)) continue;
            const std::string st = name.substr(kind->size());
            if (st == mine || !stamps.insert(st).second) continue;
            std::error_code t;
            const auto when = fs::last_write_time(fs::path(folder) / (pack + st), t);
            found.emplace_back(t ? fs::file_time_type::min() : when, st);   // (an index without its pack: oldest)
        }
    }
    std::sort(found.begin(), found.end(), [](const auto& a, const auto& b) { return a.first > b.first; });
    int removed = 0;
    for (size_t i = others; i < found.size(); i++) {
        std::error_code r1, r2;
        const bool a = fs::remove(fs::path(folder) / (pack + found[i].second), r1),
                   b = fs::remove(fs::path(folder) / (idx + found[i].second), r2);
        removed += a || b;
    }
    return removed;
}

class Store {
public:
    Store() = default;
    Store(const Store&) = delete;
    Store& operator=(const Store&) = delete;
    ~Store() { close(); }

    /// Opens (or makes) the store in dir. false: none this run (the records keep their SPIR-V)
    bool open(const std::string& folder, uint64_t compact_at = 0, uint64_t compact_to = 0) {
        return open_store(folder, 0, compact_at, compact_to);
    }

    // A concurrent clear or repair could replace the files after the probe. Check the generation under the lock.
    bool open_existing(const std::string& folder, uint32_t id) { return id && open_store(folder, id, 0, 0); }

private:
    bool open_store(const std::string& folder, uint32_t expected, uint64_t compact_at, uint64_t compact_to) {
        close();
        if (folder.empty()) return false;
        std::error_code ec;
        if (!expected) std::filesystem::create_directories(std::filesystem::path(folder), ec);
        dir = folder;
        if (dir.back() != '/' && dir.back() != '\\') dir += '/';
        pack_path = dir + "spirv.zpack", idx_path = dir + "spirv.zidx";
        if (!lock_init() || !usage.init(dir + "spirv.compact.lock")) return fail();
        bool good = false;
        {
            Held held(*this);
            if (held.ok) {
                const int64_t bytes = compact_at ? file_size(pack_path) : -1;
                if (bytes > 0 && (uint64_t)bytes > compact_at && compact_to >= kHead && compact_to < compact_at
                    && usage.acquire(true)) {
                    compact_held(compact_to);
                    usage.release();
                }
                good = usage.acquire(false) && open_held(expected);
            }   // (not held a minute after another Claysong took it: none this run)
        }
        if (!good) return fail();
        return true;
    }
public:
    /// f() run under the store's lock (this process's threads and the other Claysongs'), for files kept beside the store's
    /// own that two of them must not write and read at once (vk_progcache.cpp's copy of a prepared program cache). false,
    /// f not run: the lock not had within a minute
    template <class F>
    bool with_lock(F&& f) {
        Held held(*this);
        if (!held.ok) return false;
        f();
        return true;
    }
    void close() {
        for (FILE** f : {&pack_out, &pack_in, &idx_out, &idx_in})
            if (*f) std::fclose(*f), *f = nullptr;
        blobs.clear();
        {
            std::lock_guard lk(bad_mu);
            bad.clear();
        }
        store_id = revision = 0;
        // (this thread's read handle let go: the files can then be deleted. Another thread's goes at its next read, or its end)
        if (Handle& h = thread_handle(); h.f && h.gen == my_gen) std::fclose(h.f), h.f = nullptr;
        my_gen = 0;
        usage.close();
        lock_close();
    }
    bool on() const { return store_id != 0; }
    uint32_t id() const { return store_id; }
    const std::string& folder() const { return dir; }

    /// The place of these words in the store (the offset of their blob's bytes in spirv.zpack), put there unless they are
    /// already; -1 when they could not be written (a full disk): the caller keeps them in its record. h: hash_words(w, n),
    /// which the caller keeps with the place, for read
    int64_t put(const uint32_t* w, size_t n, const Hash& h) {
        if (!on() || !n || n >= kMostWords) return -1;
        {
            Held held(*this);
            if (!held.ok) return -1;
            catch_up();
            if (const int64_t at = kept(h, n); at >= 0) return at;
        }
        // (compressed with the lock let go: the preparation's threads and the other Claysongs do not wait for it)
        const void* bytes = w;
        size_t stored = n * 4;
#ifndef SPIRV_PACK_NO_ZSTD
        std::vector<uint8_t> frame(ZSTD_compressBound(n * 4));
        const size_t made = ZSTD_compress(frame.data(), frame.size(), w, n * 4, kZstdLevel);
        if (!ZSTD_isError(made) && made < stored) bytes = frame.data(), stored = made;
#endif
        Held held(*this);
        if (!held.ok) return -1;
        catch_up();
        if (const int64_t at = kept(h, n); at >= 0) return at;   // (put meanwhile)
        if (std::fseek(pack_out, 0, SEEK_END) != 0) return -1;
        const int64_t end = tell(pack_out);
        if (end < (int64_t)kHead) return -1;
        const uint64_t sizes = pack_sizes(n, stored);
        const uint64_t head[3] = {h.a, h.b, sizes};
        bool ok = std::fwrite(head, 8, 3, pack_out) == 3 && std::fwrite(bytes, 1, stored, pack_out) == stored &&
                  std::fflush(pack_out) == 0;
        if (!ok) return -1;
        const int64_t at = end + (int64_t)kBlobHead;
        // (the entry on the index's 32-byte grid: a write of one cut short, by a full disk, is made a whole entry of zeros
        // first, which nothing reads as a blob, rather than shift every entry after it)
        if (std::fseek(idx_out, 0, SEEK_END) != 0) return -1;
        const int64_t idx_end = tell(idx_out);
        if (idx_end < (int64_t)kHead) return -1;
        if (const int64_t off = (idx_end - (int64_t)kHead) % (int64_t)kEntry; off && !zeros(idx_out, (int64_t)kEntry - off)) return -1;
        const uint64_t e[4] = {h.a, h.b, (uint64_t)at, sizes};
        ok = std::fwrite(e, 8, 4, idx_out) == 4 && std::fflush(idx_out) == 0;
        if (!ok) return -1;   // (the blob is there, named by nothing: written again by the next put of these words)
        // (catch_up read every whole entry before this one: the index is read up to its end now)
        idx_read = tell(idx_out);
        blobs[h] = {at, n, stored};
        written_bytes += stored;
        return at;
    }

    int64_t put(const uint32_t* w, size_t n) { return put(w, n, hash_words(w, n)); }

    /// The words of the blob at at (put's answer), n of them, into out: false when the store does not have them there, whole, with the
    /// hash want (put's). Whatever else is there now is not read; a blob there whose words are not its head's hash is not
    /// given out again (the next put of those words writes them again)
    bool read(int64_t at, uint64_t n, const Hash& want, uint32_t* out) const {
        if (!on() || at < (int64_t)(kHead + kBlobHead) || at >= kMostAt || !n || n >= kMostWords) return false;
        Handle& h = thread_handle();
        if (h.gen != my_gen || !h.f) {   // (a handle of each thread on spirv.zpack, of the store opened last)
            if (h.f) std::fclose(h.f);
            h.f = std::fopen(pack_path.c_str(), "rb"), h.gen = my_gen;
            if (!h.f) return false;
        }
        static thread_local std::vector<uint8_t> packed;
        if (read_words(h.f, at, n, want, out, packed)) return true;
        if (!revision) return false;
        // Older cache records still name the previous offset. The hash and length select the
        // same SPIR-V in the compacted index, and we still check the bytes before using it.
        int64_t current;
        {
            std::lock_guard lk(mu);
            const auto entry = blobs.find(want);
            if (entry == blobs.end() || entry->second.words != n || entry->second.at == at) return false;
            current = entry->second.at;
        }
        return read_words(h.f, current, n, want, out, packed);
    }

    size_t blob_count() const {
        std::lock_guard lk(mu);
        return blobs.size();
    }
    /// The bytes of the blobs this Store wrote, as stored
    uint64_t written() const { return written_bytes; }

private:
    struct Blob {
        int64_t at;
        uint64_t words, stored;
    };
    /// (held) the place these words are already given out at: its head is these words' and no read found its bytes other
    /// than their hash. -1: not there
    int64_t kept(const Hash& h, size_t n) {
        const auto it = blobs.find(h);
        if (it == blobs.end() || it->second.words != n || is_bad(it->second.at) ||
            !head_is(it->second.at, h, pack_sizes(n, it->second.stored)))
            return -1;
        return it->second.at;
    }
    enum class Head { missing, bad, ok, unreadable };
    std::string dir, pack_path, idx_path;
    FILE* pack_out = nullptr;
    FILE* pack_in = nullptr;   // (the heads of blobs already there, read under the lock before one is given out again)
    FILE* idx_out = nullptr;
    FILE* idx_in = nullptr;
    int64_t idx_read = kHead;   // (how far into spirv.zidx this process has read: entries past it are other processes')
    uint32_t store_id = 0, revision = 0;
    std::atomic<uint64_t> written_bytes{0};
    uint64_t my_gen = 0;   // (this opening's number among every Store's: a thread's read handle is of one opening)
    struct Handle {
        FILE* f = nullptr;
        uint64_t gen = 0;
        ~Handle() {
            if (f) std::fclose(f);
        }
    };
    static Handle& thread_handle() {
        thread_local Handle h;
        return h;
    }
    static std::atomic<uint64_t>& generations() {
        static std::atomic<uint64_t> g{0};
        return g;
    }
    std::unordered_map<Hash, Blob, HashHash> blobs;
    mutable std::mutex mu;   // (this process's threads; the lock on spirv.lock is for the other processes)
    mutable std::mutex bad_mu;
    mutable std::unordered_set<int64_t> bad;   // (places whose words did not hash to their head's: not given out again)
#ifdef _WIN32
    HANDLE os_lock = INVALID_HANDLE_VALUE;
#else
    int os_lock = -1;
#endif

    // Compaction may replace the paths only when no current renderer holds them open.
    // Every process takes this lease under the existing writer lock, in the same order.
    struct UsageLock {
#ifdef _WIN32
        HANDLE file = INVALID_HANDLE_VALUE;
        bool init(const std::string& path) {
            file = CreateFileA(path.c_str(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                               nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
            return file != INVALID_HANDLE_VALUE;
        }
        bool acquire(bool exclusive) {
            OVERLAPPED ov{};
            return LockFileEx(file, LOCKFILE_FAIL_IMMEDIATELY | (exclusive ? LOCKFILE_EXCLUSIVE_LOCK : 0),
                              0, 1, 0, &ov);
        }
        void release() {
            OVERLAPPED ov{};
            UnlockFileEx(file, 0, 1, 0, &ov);
        }
        void close() {
            if (file != INVALID_HANDLE_VALUE) CloseHandle(file), file = INVALID_HANDLE_VALUE;
        }
#else
        int file = -1;
        bool init(const std::string& path) {
            file = ::open(path.c_str(), O_CREAT | O_RDWR | O_CLOEXEC, 0644);
            return file >= 0;
        }
        bool acquire(bool exclusive) { return flock(file, (exclusive ? LOCK_EX : LOCK_SH) | LOCK_NB) == 0; }
        void release() { flock(file, LOCK_UN); }
        void close() { if (file >= 0) ::close(file), file = -1; }
#endif
    } usage;

    /// The blob at at, of n words with the hash want, from f into out. packed: left holding the blob's bytes as stored when
    /// they are a frame (stored < 4 x n), which compaction copies; stored_out: how many bytes the blob has
    bool read_words(FILE* f, int64_t at, uint64_t n, const Hash& want, uint32_t* out, std::vector<uint8_t>& packed,
                    uint64_t* stored_out = nullptr) const {
        uint64_t head[3];
        if (seek(f, at - (int64_t)kBlobHead) || std::fread(head, 8, 3, f) != 3) {
            std::clearerr(f);
            return false;
        }
        if (head[0] != want.a || head[1] != want.b || words_of(head[2]) != n || !sizes_ok(head[2])) return false;
        const size_t stored = (size_t)stored_of(head[2]), plain = (size_t)n * 4;
        if (stored_out) *stored_out = stored;
        void* into = out;
        if (stored < plain) packed.resize(stored), into = packed.data();
        if (std::fread(into, 1, stored, f) != stored) {
            std::clearerr(f);
            return false;
        }
        bool whole = true;
        if (stored < plain) {
#ifndef SPIRV_PACK_NO_ZSTD
            const size_t got = ZSTD_decompress(out, plain, packed.data(), stored);
            whole = !ZSTD_isError(got) && got == plain;
#else
            whole = false;
#endif
        }
        if (!whole || !(hash_words(out, (size_t)n) == want)) {
            std::lock_guard lk(bad_mu);
            bad.insert(at);
            return false;
        }
        return true;
    }

    static int seek(FILE* f, int64_t at) {
#ifdef _WIN32
        return _fseeki64(f, at, SEEK_SET);
#else
        return fseeko(f, (off_t)at, SEEK_SET);
#endif
    }
    static int64_t tell(FILE* f) {
#ifdef _WIN32
        return _ftelli64(f);
#else
        return (int64_t)ftello(f);
#endif
    }
    static int64_t file_size(const std::string& path) {
        std::error_code ec;
        const auto n = std::filesystem::file_size(std::filesystem::path(path), ec);
        return ec ? -1 : (int64_t)n;
    }
    static bool zeros(FILE* f, int64_t n) {   // (n under one entry: an index entry's grid made whole again)
        static const char z[kEntry] = {};
        return n > 0 && n <= (int64_t)kEntry && std::fwrite(z, 1, (size_t)n, f) == (size_t)n;
    }
    static uint32_t new_id() {
        std::random_device rd;
        uint64_t x = ((uint64_t)rd() << 32) ^ rd() ^ (uint64_t)std::chrono::steady_clock::now().time_since_epoch().count();
        x ^= x >> 29, x *= 0xBF58476D1CE4E5B9ull, x ^= x >> 32;
        const uint32_t id = (uint32_t)x;
        return id ? id : 1;   // (0 is "no store")
    }
    /// missing: no such file; bad: too short, or not a head of this version; unreadable: there, but not opened or read now
    static Head read_head(const std::string& path, uint32_t magic, uint32_t& id, uint32_t* rev = nullptr) {
        std::error_code ec;
        const bool there = std::filesystem::exists(std::filesystem::path(path), ec);
        if (ec) return Head::unreadable;
        if (!there) return Head::missing;
        FILE* f = std::fopen(path.c_str(), "rb");
        if (!f) return Head::unreadable;
        uint32_t h[4]{};
        const size_t got = std::fread(h, 4, 4, f);
        const bool error = std::ferror(f) != 0;
        std::fclose(f);
        if (error) return Head::unreadable;
        if (got != 4 || h[0] != magic || h[1] != kVersion || !h[2]) return Head::bad;
        id = h[2];
        if (rev) *rev = h[3];
        return Head::ok;
    }
    /// The file made new, a head alone: written beside it, then put in its place. Never the old file cut short: a Claysong
    /// still reading it keeps it (Linux), and while one has it open it is not replaced (Windows: false)
    static bool write_head(const std::string& path, uint32_t magic, uint32_t id) {
        const std::string fresh = path + ".new";
        FILE* f = std::fopen(fresh.c_str(), "wb");
        if (!f) return false;
        const uint32_t h[4] = {magic, kVersion, id, 0};
        const bool ok = std::fwrite(h, 4, 4, f) == 4 && std::fflush(f) == 0;
        std::error_code ec;
        if (std::fclose(f) != 0 || !ok) {
            std::filesystem::remove(std::filesystem::path(fresh), ec);
            return false;
        }
        std::filesystem::rename(std::filesystem::path(fresh), std::filesystem::path(path), ec);
        if (ec) {
            std::error_code ignored;
            std::filesystem::remove(std::filesystem::path(fresh), ignored);
        }
        return !ec;
    }
    bool fail() {
        close();
        return false;
    }
    // Publish the pack first. Its revision tells a later opener which staged index
    // belongs to it if the process stops before the second rename.
    bool repair_compacted_index(uint32_t id, uint32_t rev) {
        const std::string staged = idx_path + ".compact";
        uint32_t staged_id = 0, staged_rev = 0;
        if (!rev || read_head(staged, kIdxMagic, staged_id, &staged_rev) != Head::ok ||
            staged_id != id || staged_rev != rev) return false;
        std::error_code ec;
        std::filesystem::rename(staged, idx_path, ec);
        return !ec;
    }

    static bool sync_compaction_file(FILE* file) {
        if (std::fflush(file)) return false;
#ifdef _WIN32
        return _commit(_fileno(file)) == 0;
#else
        return fsync(fileno(file)) == 0;
#endif
    }

    void compact_held(uint64_t target) {
        uint32_t id = 0, idx_id = 0, rev = 0, idx_rev = 0;
        if (read_head(pack_path, kPackMagic, id, &rev) != Head::ok ||
            read_head(idx_path, kIdxMagic, idx_id, &idx_rev) != Head::ok || id != idx_id || rev != idx_rev)
            return;
        pack_in = std::fopen(pack_path.c_str(), "rb");
        idx_in = std::fopen(idx_path.c_str(), "rb");
        const std::string new_pack = pack_path + ".compact", new_index = idx_path + ".compact";
        FILE* pack = pack_in && idx_in ? std::fopen(new_pack.c_str(), "wb") : nullptr;
        FILE* index = pack ? std::fopen(new_index.c_str(), "wb") : nullptr;
        bool ok = index;
        if (ok) {
            catch_up();
            const uint32_t next = rev == UINT32_MAX ? 1 : rev + 1;
            const uint32_t ph[4] = {kPackMagic, kVersion, id, next}, ih[4] = {kIdxMagic, kVersion, id, next};
            ok = std::fwrite(ph, sizeof ph, 1, pack) == 1 && std::fwrite(ih, sizeof ih, 1, index) == 1;
            std::vector<std::pair<Hash, Blob>> entries(blobs.begin(), blobs.end());
            std::sort(entries.begin(), entries.end(), [](const auto& a, const auto& b) { return a.second.at > b.second.at; });
            size_t kept = 0;
            uint64_t remaining = target - kHead;
            for (const auto& entry : entries) {
                const uint64_t bytes = kBlobHead + entry.second.stored;
                if (bytes > remaining) continue;
                entries[kept++] = entry;
                remaining -= bytes;
            }
            entries.resize(kept);
            // Preserve append order so the next compaction still selects the newest blobs first.
            std::reverse(entries.begin(), entries.end());
            std::vector<uint32_t> words;
            std::vector<uint8_t> packed;
            uint64_t size = kHead;
            for (const auto& [hash, blob] : entries) {
                if (!ok) break;
                words.resize((size_t)blob.words);
                // (checked by its words, copied as stored)
                uint64_t stored = 0;
                if (!read_words(pack_in, blob.at, blob.words, hash, words.data(), packed, &stored)) continue;
                const uint64_t bytes = kBlobHead + stored, sizes = pack_sizes(blob.words, stored);
                const void* data = stored < blob.words * 4 ? (const void*)packed.data() : (const void*)words.data();
                const uint64_t head[3] = {hash.a, hash.b, sizes};
                const uint64_t entry[4] = {hash.a, hash.b, size + kBlobHead, sizes};
                ok = std::fwrite(head, sizeof head, 1, pack) == 1 && std::fwrite(data, 1, (size_t)stored, pack) == stored &&
                     std::fwrite(entry, sizeof entry, 1, index) == 1;
                size += bytes;
            }
        }
        if (ok) ok = sync_compaction_file(pack) && sync_compaction_file(index);
        if (index && std::fclose(index)) ok = false;
        if (pack && std::fclose(pack)) ok = false;
        if (pack_in) std::fclose(pack_in), pack_in = nullptr;
        if (idx_in) std::fclose(idx_in), idx_in = nullptr;
        blobs.clear();
        {
            std::lock_guard lk(bad_mu);
            bad.clear();
        }
        idx_read = kHead;
        std::error_code ec;
        if (ok) {
            std::filesystem::rename(new_pack, pack_path, ec);
            if (!ec) {
                std::filesystem::rename(new_index, idx_path, ec);
                return;   // If needed, open_held finishes this rename with the staged index.
            }
        }
        std::filesystem::remove(new_pack, ec);
        std::filesystem::remove(new_index, ec);
    }

    /// (held) the heads read (the store made when there is none), the files opened, the index read
    bool open_held(uint32_t expected) {
        uint32_t pid = 0, iid = 0, rev = 0, idx_rev = 0;
        const Head ph = read_head(pack_path, kPackMagic, pid, &rev);
        if (expected && (ph != Head::ok || pid != expected)) return false;
        Head ih = read_head(idx_path, kIdxMagic, iid, &idx_rev);
        if (ph == Head::ok && rev && (ih != Head::ok || pid != iid || rev != idx_rev)) {
            if (!repair_compacted_index(pid, rev)) return false;
            ih = read_head(idx_path, kIdxMagic, iid, &idx_rev);
        }
        // (a file there that could not be read now, held by another program: none this run, the store kept as it is)
        if (ph == Head::unreadable || ih == Head::unreadable) return false;
        if (expected && (ih != Head::ok || iid != expected || rev != idx_rev)) return false;
        if (ph != Head::ok || ih != Head::ok || pid != iid || rev != idx_rev) {   // (none yet, one of the two damaged or of another store)
            pid = new_id();
            rev = 0;
            // (the index first: a crash between the two leaves a store of two ids, made again at the next start)
            if (!write_head(idx_path, kIdxMagic, pid) || !write_head(pack_path, kPackMagic, pid)) return false;
        }
        std::error_code ignored;
        std::filesystem::remove(pack_path + ".compact", ignored);
        std::filesystem::remove(idx_path + ".compact", ignored);
        pack_out = std::fopen(pack_path.c_str(), "ab");
        pack_in = std::fopen(pack_path.c_str(), "rb");
        idx_out = std::fopen(idx_path.c_str(), "ab");
        idx_in = std::fopen(idx_path.c_str(), "rb");
        if (!pack_out || !pack_in || !idx_out || !idx_in) return false;
        store_id = pid;
        revision = rev;
        my_gen = ++generations();
        idx_read = kHead;
        catch_up();
        return true;
    }
    bool is_bad(int64_t at) const {
        std::lock_guard lk(bad_mu);
        return bad.count(at) != 0;
    }
    /// (held) whether the blob at at has these words' hash and these sizes in its head
    bool head_is(int64_t at, const Hash& h, uint64_t sizes) {
        uint64_t head[3];
        if (seek(pack_in, at - (int64_t)kBlobHead) || std::fread(head, 8, 3, pack_in) != 3) {
            std::clearerr(pack_in);
            return false;
        }
        return head[0] == h.a && head[1] == h.b && head[2] == sizes;
    }
    /// (held) the entries other processes added since this one last read, into blobs (a later entry for the same words
    /// replaces an earlier one), a few thousand at a time. An entry naming bytes the pack does not have (a pack cut short by
    /// hand, a damaged entry) is not taken, and nothing is written for it: a record naming its place reads nothing there
    void catch_up() {
        const int64_t size = file_size(idx_path), pack_size = file_size(pack_path);
        if (size < idx_read + (int64_t)kEntry || seek(idx_in, idx_read)) return;
        constexpr size_t kBatch = 4096;
        std::vector<uint64_t> e(kBatch * 4);
        for (int64_t left = (size - idx_read) / (int64_t)kEntry; left > 0;) {
            const size_t want = (size_t)std::min<int64_t>(left, (int64_t)kBatch);
            const size_t got = std::fread(e.data(), kEntry, want, idx_in);
            for (size_t i = 0; i < got; i++) {
                const uint64_t* x = &e[i * 4];
                if (!sizes_ok(x[3]) || x[2] < kHead + kBlobHead || x[2] >= (uint64_t)kMostAt) continue;
                const int64_t at = (int64_t)x[2], end = at + (int64_t)stored_of(x[3]);   // (both bounded: no overflow)
                if (end <= pack_size) blobs[{x[0], x[1]}] = {at, words_of(x[3]), stored_of(x[3])};
            }
            idx_read += (int64_t)(got * kEntry);
            if (got < want) break;
            left -= (int64_t)got;
        }
        std::clearerr(idx_in);
    }

    struct Held {
        Store& s;
        std::unique_lock<std::mutex> lk;
        bool ok = false;
        explicit Held(Store& st) : s(st), lk(st.mu) { ok = s.lock(); }
        ~Held() {
            if (ok) s.unlock();
        }
    };
    // (the lock: on spirv.lock, the store's own file, so two spellings of one folder are one lock, and the system lets it go
    // when the Claysong holding it ends. Waited for a minute at most: then that put keeps its SPIR-V in its record)
    static constexpr int kLockWaitMs = 60000;
#ifdef _WIN32
    bool lock_init() {
        os_lock = CreateFileA((dir + "spirv.lock").c_str(), GENERIC_READ | GENERIC_WRITE,
                              FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        return os_lock != INVALID_HANDLE_VALUE;
    }
    void lock_close() {
        if (os_lock != INVALID_HANDLE_VALUE) CloseHandle(os_lock), os_lock = INVALID_HANDLE_VALUE;
    }
    bool lock() {
        const auto until = std::chrono::steady_clock::now() + std::chrono::milliseconds(kLockWaitMs);
        for (;;) {
            OVERLAPPED ov{};
            if (LockFileEx(os_lock, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &ov)) return true;
            if (GetLastError() != ERROR_LOCK_VIOLATION || std::chrono::steady_clock::now() >= until) return false;
            Sleep(1);
        }
    }
    void unlock() {
        OVERLAPPED ov{};
        UnlockFileEx(os_lock, 0, 1, 0, &ov);
    }
#else
    bool lock_init() {
        os_lock = ::open((dir + "spirv.lock").c_str(), O_CREAT | O_RDWR | O_CLOEXEC, 0644);
        return os_lock >= 0;
    }
    void lock_close() {
        if (os_lock >= 0) ::close(os_lock), os_lock = -1;
    }
    bool lock() {
        const auto until = std::chrono::steady_clock::now() + std::chrono::milliseconds(kLockWaitMs);
        for (;;) {
            if (flock(os_lock, LOCK_EX | LOCK_NB) == 0) return true;
            if ((errno != EWOULDBLOCK && errno != EINTR) || std::chrono::steady_clock::now() >= until) return false;
            std::this_thread::sleep_for(std::chrono::milliseconds(1));
        }
    }
    void unlock() { flock(os_lock, LOCK_UN); }
#endif
};

}   // namespace spirv_pack
