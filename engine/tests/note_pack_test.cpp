// gpu/vk/note_pack.h on its own: tests/test_note_pack.py builds and runs this. Synthetic records only.
#include "note_pack.h"

#include <cstdio>

static int failures = 0;
#define CHECK(c)                                                                 \
    do {                                                                         \
        if (!(c)) std::printf("FAIL line %d: %s\n", __LINE__, #c), failures++;   \
    } while (0)

constexpr size_t N = 27144;

static std::vector<uint8_t> record(unsigned seed) {   // (mostly zeros, runs of every kind at the ends and between)
    std::vector<uint8_t> r(N, 0);
    for (unsigned i = 0; i < 100; i++) r[(seed * 7919u + i * 271u) % N] = (uint8_t)(i + 1);
    r[0] = (uint8_t)seed, r[N - 1] = (uint8_t)(seed + 1);
    for (unsigned i = 500; i < 520; i++) r[i] = 9;
    r[600] = r[604] = r[609] = 1;
    return r;
}

int main(int, char** argv) {
    const std::string path = std::string(argv[1]) + "/notes.bin";
    std::vector<uint8_t> body, out(N);
    for (const auto& r : {record(1), record(2), std::vector<uint8_t>(N, 0), std::vector<uint8_t>(N, 7)}) {
        note_pack::pack(r.data(), N, body);
        CHECK(note_pack::unpack(body.data(), body.size(), out.data(), N) && out == r);
        CHECK(!note_pack::unpack(body.data(), body.size() - 1, out.data(), N));
        CHECK(!note_pack::unpack(body.data(), body.size(), out.data(), N - 1));
    }
    bool packed = true;
    CHECK(note_pack::head_ok(N, N, packed) && !packed);
    CHECK(note_pack::head_ok(N | note_pack::kPacked, N, packed) && packed);
    CHECK(!note_pack::head_ok(N + 8, N, packed));
    {   // (whole records, the last cut short: converted without it)
        FILE* f = std::fopen(path.c_str(), "wb");
        const uint64_t head[2] = {0x1234, N};
        std::fwrite(head, 8, 2, f);
        for (unsigned k = 1; k <= 3; k++) std::fwrite(record(k).data(), 1, N, f);
        std::fwrite(record(4).data(), 1, 100, f);
        std::fclose(f);
    }
    CHECK(note_pack::convert(path, N));
    CHECK(!note_pack::convert(path, N));   // (packed already)
    CHECK(std::filesystem::file_size(path) < 3000);
    const auto whole = std::filesystem::file_size(path);
    {
        FILE* f = std::fopen(path.c_str(), "rb");
        uint64_t head[2];
        std::vector<uint8_t> scratch;
        CHECK(std::fread(head, 8, 2, f) == 2 && head[0] == 0x1234 && head[1] == (N | note_pack::kPacked));
        for (unsigned k = 1; k <= 3; k++) CHECK(note_pack::read_record(f, out.data(), N, scratch) == 1 && out == record(k));
        CHECK(note_pack::read_record(f, out.data(), N, scratch) == 0);
        size_t count = 0;
        int64_t end = 0;
        CHECK(note_pack::walk(f, N, count, end) == note_pack::Walk::whole && count == 3 && end == (int64_t)whole);
        std::fclose(f);
    }
    {
        FILE* f = std::fopen(path.c_str(), "ab");
        const uint8_t part[6] = {200, 0, 0, 0, 1, 2};
        std::fwrite(part, 1, 6, f);
        std::fclose(f);
    }
    bool cut = false;
    CHECK(note_pack::cut_tail(path, N, cut) && cut && std::filesystem::file_size(path) == whole);
    CHECK(note_pack::cut_tail(path, N, cut) && !cut && std::filesystem::file_size(path) == whole);
    {   // (a length no record has: from there on nothing can be found, and it is cut)
        FILE* f = std::fopen(path.c_str(), "ab");
        const uint32_t huge[2] = {0xFFFFFFFFu, 0};
        std::fwrite(huge, 4, 2, f);
        std::fclose(f);
    }
    CHECK(note_pack::cut_tail(path, N, cut) && cut && std::filesystem::file_size(path) == whole);
    // (a file that cannot be walked is left as it is)
    CHECK(!note_pack::cut_tail(path + ".none", N, cut) && !cut);
    {   // (a record added is read back; one that cannot be written leaves the file as it was, closed)
        FILE* f = std::fopen(path.c_str(), "ab");
        CHECK(note_pack::append(f, path, record(5).data(), N, true) && f);
        std::fclose(f);
        const auto grown = std::filesystem::file_size(path);
        CHECK(grown > whole);
        f = std::fopen(path.c_str(), "rb");   // (a stream no write goes through, as a full disk's)
        CHECK(!note_pack::append(f, path, record(6).data(), N, true) && !f);
        CHECK(std::filesystem::file_size(path) == grown);
    }
    for (const auto& e : std::filesystem::directory_iterator(argv[1]))   // (no staging file left)
        CHECK(e.path().filename().string().find(".packing") == std::string::npos);
    if (!failures) std::printf("ok\n");
    return failures ? 1 : 0;
}
