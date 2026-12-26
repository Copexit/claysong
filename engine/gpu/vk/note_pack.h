// SPDX-License-Identifier: GPL-3.0-or-later
// (claysong) The pipeline notes' records without their zeros (longshot_pipelines.bin, vk_draw.cpp). A note is the draw state as
// it lies in memory, ~27 KB of which ~105 bytes are not zero: 38,774 notes were 1.05 GB, 99.7% of it zeros (Claysong #1649).
//
// The file's head is [stamp u64][word u64]. word == the note's size: records of that size, as before. word == the size | kPacked:
// records of [length u32][length bytes], the bytes a run of [zeros u16][literals u16][the literals], which give back exactly the
// size's bytes. A new file is packed; a file of whole records is made packed once (convert), and read and added to as it is when
// that fails (a full disk). A build from before this takes a packed head for another layout's and starts its notes again.
//
// Nothing of Vulkan or of the note's layout here: bytes of one size.
#pragma once
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <random>
#include <string>
#include <system_error>
#include <vector>

namespace note_pack {

constexpr uint64_t kPacked = 1ull << 63;   // (the head's second word)
constexpr int64_t kInPacked = 1ll << 62;   // (on a record's place: it is a packed one)
constexpr size_t kMostSize = 0xFFFF;       // (a run's counts are 16 bits)

/// Whether the head's second word is one of notes of size bytes; packed: which of the two
inline bool head_ok(uint64_t word, size_t size, bool& packed) {
    packed = word == ((uint64_t)size | kPacked);
    return packed || word == (uint64_t)size;
}

inline int seek(FILE* f, int64_t at) {
#ifdef _WIN32
    return _fseeki64(f, at, SEEK_SET);
#else
    return fseeko(f, (off_t)at, SEEK_SET);
#endif
}

/// n bytes (kMostSize at most) as runs, into out
inline void pack(const uint8_t* in, size_t n, std::vector<uint8_t>& out) {
    out.clear();
    for (size_t i = 0; i < n;) {
        size_t zeros = 0;
        while (i + zeros < n && !in[i + zeros]) zeros++;
        i += zeros;
        // (literals up to four zeros in a row, which are worth a run of their own, or the end)
        size_t literals = 0, trailing = 0;
        while (i + literals < n && trailing < 4) trailing = in[i + literals] ? 0 : trailing + 1, literals++;
        literals -= trailing;
        const uint16_t head[2] = {(uint16_t)zeros, (uint16_t)literals};
        out.insert(out.end(), (const uint8_t*)head, (const uint8_t*)head + 4);
        out.insert(out.end(), in + i, in + i + literals);
        i += literals;
    }
}

/// The runs in back to exactly n bytes. false: they are not n bytes' runs (damaged); out is then of no use
inline bool unpack(const uint8_t* in, size_t len, uint8_t* out, size_t n) {
    std::memset(out, 0, n);
    size_t at = 0, i = 0;
    while (i < len) {
        uint16_t head[2];
        if (len - i < 4) return false;
        std::memcpy(head, in + i, 4);
        i += 4;
        if (head[0] > n - at) return false;
        at += head[0];
        if (head[1] > n - at || head[1] > len - i) return false;
        std::memcpy(out + at, in + i, head[1]);
        at += head[1], i += head[1];
    }
    return at == n;
}

/// The packed record at f's place into out (n bytes). 1: read; 0: no whole record there (the end, or one cut short);
/// -1: a whole record that does not unpack (f is past it)
inline int read_record(FILE* f, uint8_t* out, size_t n, std::vector<uint8_t>& scratch) {
    uint32_t len = 0;
    if (std::fread(&len, 4, 1, f) != 1 || len > 2 * n + 4) return 0;
    scratch.resize(len);
    if (len && std::fread(scratch.data(), 1, len, f) != len) return 0;
    return unpack(scratch.data(), len, out, n) ? 1 : -1;
}

/// A record added at f's place, in one write
inline bool write_record(FILE* f, const uint8_t* rec, size_t n) {
    std::vector<uint8_t> body;
    pack(rec, n, body);
    const uint32_t len = (uint32_t)body.size();
    body.insert(body.begin(), (const uint8_t*)&len, (const uint8_t*)&len + 4);
    return std::fwrite(body.data(), 1, body.size(), f) == body.size();
}

/// How a walk of a packed file ended: after its last record; in part of one; at a length no record has (nothing after it can
/// be found); or at a read or a seek that failed, which says nothing about what the file holds
enum class Walk { whole, part, damaged, failed };

/// The whole records of a packed file after its head: how many, and where the last one ends
inline Walk walk(FILE* f, size_t n, size_t& count, int64_t& end) {
    count = 0, end = 16;
    if (std::fseek(f, 0, SEEK_END)) return Walk::failed;
#ifdef _WIN32
    const int64_t size = _ftelli64(f);
#else
    const int64_t size = (int64_t)ftello(f);
#endif
    if (size < end) return Walk::failed;
    while (end < size) {
        uint32_t len = 0;
        if (end + 4 > size) return Walk::part;
        if (seek(f, end) || std::fread(&len, 4, 1, f) != 1) return Walk::failed;
        if (len > 2 * n + 4) return Walk::damaged;
        if (end + 4 + (int64_t)len > size) return Walk::part;
        end += 4 + (int64_t)len, count++;
    }
    return Walk::whole;
}

/// A packed file ending in what no read takes (part of a record, or from a length no record has), cut back to its last whole
/// one. cut: it was. false: the file could not be walked or cut, and is left as it is: not to be added to
inline bool cut_tail(const std::string& path, size_t n, bool& cut) {
    cut = false;
    FILE* f = std::fopen(path.c_str(), "rb");
    if (!f) return false;
    size_t count = 0;
    int64_t end = 0;
    const Walk how = walk(f, n, count, end);
    std::fclose(f);
    if (how == Walk::failed) return false;
    if (how == Walk::whole) return true;
    std::error_code ec;
    std::filesystem::resize_file(path, (uint64_t)end, ec);
    cut = !ec;
    return cut;
}

/// A record added at the end of f (path's file, open to append), packed or as it is, and flushed. false: it was not written
/// whole (a full disk): f is closed and set null and the file cut back to what it held, so that nothing follows part of a record
inline bool append(FILE*& f, const std::string& path, const uint8_t* rec, size_t n, bool packed) {
    std::error_code ec;
    const uint64_t before = std::fflush(f) == 0 ? (uint64_t)std::filesystem::file_size(path, ec) : 0;
    const bool known = before && !ec;
    const bool ok = (packed ? write_record(f, rec, n) : std::fwrite(rec, 1, n, f) == n) && std::fflush(f) == 0;
    if (ok) return true;
    std::fclose(f);
    f = nullptr;
    if (known) std::filesystem::resize_file(path, before, ec);
    return false;
}

/// A file of whole n-byte records made packed: written beside it, then put in its place, its stamp kept. A part record at its
/// end is left out. The file beside it has a name of this conversion's own (two games sharing a cache folder may convert at
/// once), and is put in place only if the file is still the one that was read. false: not such a file, not written whole, or
/// changed meanwhile (the file stays as it is)
inline bool convert(const std::string& path, size_t n) {
    if (!n || n > kMostSize) return false;
    FILE* in = std::fopen(path.c_str(), "rb");
    if (!in) return false;
    uint64_t head[2] = {0, 0};
    if (std::fread(head, 8, 2, in) != 2 || head[1] != (uint64_t)n) {
        std::fclose(in);
        return false;
    }
    std::error_code before_size, before_time;
    const auto size = std::filesystem::file_size(path, before_size);
    const auto written = std::filesystem::last_write_time(path, before_time);
    std::random_device random;
    const std::string fresh = path + ".packing-" + std::to_string(((uint64_t)random() << 32) ^ random());
    FILE* out = before_size || before_time ? nullptr : std::fopen(fresh.c_str(), "wb");
    if (!out) {
        std::fclose(in);
        return false;
    }
    head[1] |= kPacked;
    bool ok = std::fwrite(head, 8, 2, out) == 2;
    std::vector<uint8_t> rec(n);
    while (ok && std::fread(rec.data(), 1, n, in) == n) ok = write_record(out, rec.data(), n);
    ok = ok && !std::ferror(in) && std::fflush(out) == 0;
    std::fclose(in);
    if (std::fclose(out) != 0) ok = false;
    std::error_code ec;
    if (ok) {   // (another game added a note, or converted it, while this one read: its file stays)
        std::error_code t;
        ok = std::filesystem::file_size(path, ec) == size && !ec && std::filesystem::last_write_time(path, t) == written && !t;
    }
    if (ok) std::filesystem::rename(fresh, path, ec);
    if (!ok || ec) {
        std::error_code ignored;
        std::filesystem::remove(fresh, ignored);
        return false;
    }
    return true;
}

}   // namespace note_pack
