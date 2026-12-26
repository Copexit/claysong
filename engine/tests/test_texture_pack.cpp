// Texture packs replaced at upload (gpu/vk/texture_pack.h): the two-stage lookup, the override's lifetime rules and the
// cache of the pack's images. tests/test_texture_pack.py builds and runs it; `hashes <file>` prints the numbers for a file's
// bytes four ways (texture_pack's full hash and signature, texture_ahead's signature, reuse_upload's blocks hash), which the
// Python side compares over a file past one 64 MB piece.
#include "../gpu/vk/texture_pack.h"
#include "../gpu/vk/texture_ahead.h"

#include <cinttypes>
#include <cstdio>
#include <cstring>
#include <memory>
#include <vector>

using namespace mkwvk;

static int failures = 0;
static void expect(bool ok, const char* what) {
    if (!ok) {
        std::printf("FAIL: %s\n", what);
        failures++;
    }
}

// A texture's storage, as the upload reads it: 64-byte runs for the signature, and pieces for the full hash; each read counted
struct Storage {
    std::vector<uint8_t> b;
    int runs = 0;
    uint64_t hashed = 0;
    auto reader() {
        return [this](uint64_t off, uint8_t* out) {
            if (off + 64 > b.size()) return false;
            runs++;
            std::memcpy(out, b.data() + off, 64);
            return true;
        };
    }
    auto bytes() {
        return [this](uint64_t off, uint64_t n) -> const uint8_t* {
            if (off + n > b.size()) return nullptr;
            hashed += n;
            return b.data() + off;
        };
    }
};

static std::vector<uint8_t> pattern(size_t n, uint32_t seed) {
    std::vector<uint8_t> v(n);
    uint32_t x = seed * 2654435761u + 1;
    for (auto& c : v) x = x * 1664525u + 1013904223u, c = (uint8_t)(x >> 24);
    return v;
}

struct Img {
    int users = 0;
    uint64_t bytes = 0, last_frame = 0;
    bool decoding = false;
    bool busy() const { return decoding; }
};

static int hashes(const char* path) {
    FILE* f = std::fopen(path, "rb");
    if (!f) return 2;
    std::vector<uint8_t> b;
    uint8_t buf[65536];
    size_t n;
    while ((n = std::fread(buf, 1, sizeof buf, f)) > 0) b.insert(b.end(), buf, buf + n);
    std::fclose(f);
    Storage s{b};
    const uint64_t full = texture_pack::full_hash(b.size(), s.bytes());
    const uint64_t sig = texture_pack::sample_signature(b.size(), s.reader());
    static const uint8_t none[1] = {0};   // (an empty file's data() may be null: texture_ahead's "cannot be read")
    const uint64_t ahead = texture_ahead::signature(0, 0, 0, 0, 0, b.size(), b.empty() ? none : b.data());
    astc_reuse::Hasher h;   // (as reuse_upload adds a texture's storage)
    for (uint64_t at = 0; at < b.size(); at += 64ull << 20) {
        const uint64_t k = std::min<uint64_t>(64ull << 20, b.size() - at);
        h.add(b.data() + at, k);
    }
    std::printf("%016" PRIx64 " %016" PRIx64 " %016" PRIx64 " %016" PRIx64 "\n", full, sig, ahead, h.h | 1);
    return 0;
}

int main(int argc, char** argv) {
    if (argc == 3 && !std::strcmp(argv[1], "hashes")) return hashes(argv[2]);

    // ---- the numbers: the same as texture_ahead's signature and reuse_upload's blocks_hash ----
    for (size_t n : {0, 1, 63, 64, 65, 1000, 4096, 177152, 1 << 20}) {
        Storage s{pattern(n, (uint32_t)n)};
        const uint64_t sig = texture_pack::sample_signature(n, s.reader());
        // (an empty vector's data() may be null, which texture_ahead takes for storage it cannot read: 0, no signature)
        static const uint8_t none[1] = {0};
        expect(sig == texture_ahead::signature(0, 0, 0, 0, 0, n, n ? s.b.data() : none),
               "sample_signature is texture_ahead::signature without the shape");
        astc_reuse::Hasher h;
        if (n) h.add(s.b.data(), n);
        expect(texture_pack::full_hash(n, s.bytes()) == (h.h | 1), "full_hash is reuse_upload's blocks_hash under 64 MB");
        expect(s.runs == (n >= 64 ? 8 : 0), "the signature reads eight runs of 64 bytes, none under 64 bytes");
    }

    // ---- the table and the two stages ----
    Storage a{pattern(177152, 1)}, b{pattern(177152, 2)}, c{pattern(486400, 3)};
    texture_pack::Table t;
    expect(t.empty(), "a new table is empty");
    auto wanted = [](Storage& s, int index, uint64_t size) {
        Storage view{std::vector<uint8_t>(s.b.begin(), s.b.begin() + (ptrdiff_t)size)};
        return texture_pack::Wanted{texture_pack::full_hash(size, view.bytes()), texture_pack::sample_signature(size, view.reader()),
                                    size, index};
    };
    t.add(wanted(a, 0, a.b.size()));
    t.add(wanted(c, 1, c.b.size()));
    t.add({0, 5, 100, 9});   // (no hash: not added)
    expect(t.size() == 2, "two textures replaced");
    {
        Storage s{a.b};
        texture_pack::Counts n;
        const texture_pack::Wanted* w = texture_pack::lookup(t, s.b.size(), 0, s.reader(), s.bytes(), &n);
        expect(w && w->index == 0, "a texture with the replaced bytes is found");
        expect(n.signatures == 1 && n.candidates == 1 && n.hashed == 1 && s.hashed == s.b.size(), "...by its signature, then its full hash");
    }
    {   // (another texture of the same size: the signature turns it away, nothing is hashed)
        Storage s{b.b};
        texture_pack::Counts n;
        expect(!texture_pack::lookup(t, s.b.size(), 0, s.reader(), s.bytes(), &n), "other bytes of the same size are not replaced");
        expect(n.signatures == 1 && n.candidates == 0 && s.hashed == 0, "...and are never hashed in full");
    }
    {   // (a size nothing replaces: not even a signature)
        Storage s{pattern(4096, 9)};
        texture_pack::Counts n;
        expect(!texture_pack::lookup(t, s.b.size(), 0, s.reader(), s.bytes(), &n), "a size nothing replaces");
        expect(n.signatures == 0 && s.runs == 0, "...costs no read");
    }
    {   // (ASTC: the upload's own hash over the whole storage is the full one: not hashed again)
        Storage s{a.b};
        texture_pack::Counts n;
        const uint64_t known = texture_pack::full_hash(s.b.size(), Storage{a.b}.bytes());
        expect(texture_pack::lookup(t, s.b.size(), known, s.reader(), s.bytes(), &n) != nullptr, "an ASTC upload's hash is used");
        expect(n.hashed == 0 && s.hashed == 0, "...without hashing the storage again");
    }
    {   // (a candidate by signature whose bytes differ elsewhere: the full hash turns it away)
        Storage s{a.b};
        s.b[1000] ^= 0x40;   // (between the signature's runs)
        texture_pack::Counts n;
        expect(!texture_pack::lookup(t, s.b.size(), 0, s.reader(), s.bytes(), &n), "the same runs, other bytes: not replaced");
        expect(n.candidates == 1 && n.hashed == 1 && n.hits == 0, "...the full hash said so");
    }
    {   // (S5's slack: a storage longer than the file's data, padding after it, is looked at over the data's size)
        Storage s{a.b};
        s.b.resize(a.b.size() + 65536, 0xCD);
        texture_pack::Counts n;
        const texture_pack::Wanted* w = texture_pack::lookup(t, s.b.size(), 0, s.reader(), s.bytes(), &n);
        expect(w && w->index == 0, "a storage with padding past the data is found");
        expect(s.hashed == a.b.size(), "...hashed over the data's size");
        Storage far{a.b};
        far.b.resize(a.b.size() + texture_pack::kSlack + 1, 0);
        expect(!texture_pack::lookup(t, far.b.size(), 0, far.reader(), far.bytes()), "more than kSlack longer: not looked at");
        Storage shorter{std::vector<uint8_t>(a.b.begin(), a.b.end() - 512)};
        expect(!texture_pack::lookup(t, shorter.b.size(), 0, shorter.reader(), shorter.bytes()), "a shorter storage never is");
    }
    {   // (the later pack wins the same texture)
        texture_pack::Table u;
        u.add(wanted(a, 3, a.b.size()));
        u.add(wanted(a, 7, a.b.size()));
        Storage s{a.b};
        const texture_pack::Wanted* w = texture_pack::lookup(u, s.b.size(), 0, s.reader(), s.bytes());
        expect(u.size() == 1 && w && w->index == 7, "a later replacement of the same texture wins");
    }
    {   // (sizes: nearest first, at most kMaxSizes)
        texture_pack::Table u;
        for (int i = 0; i < 10; i++) u.add({(uint64_t)i + 10, 1, 100000 - (uint64_t)i * 1000, i});
        uint64_t out[texture_pack::kMaxSizes];
        const int k = u.sizes_for(100000, out);
        expect(k == texture_pack::kMaxSizes && out[0] == 100000 && out[1] == 99000, "the nearest sizes first, at most kMaxSizes");
        expect(u.sizes_for(50, out) == 0, "nothing under the smallest");
    }

    // ---- the override's lifetime ----
    expect(texture_pack::keeps(false, false), "a texture uploaded once keeps its override");
    expect(!texture_pack::keeps(true, false), "the GPU wrote it: the override goes");
    expect(!texture_pack::keeps(false, true), "its storage uploaded again: the override goes");
    expect(texture_pack::replaceable(true, 1, 1, false, false, true), "a plain 2D texture can be replaced");
    expect(!texture_pack::replaceable(true, 6, 1, true, false, true), "a cube map cannot");
    expect(!texture_pack::replaceable(true, 3, 1, false, false, true), "an array cannot");
    expect(!texture_pack::replaceable(false, 1, 1, false, false, true), "a 3D texture cannot");
    expect(!texture_pack::replaceable(true, 1, 4, false, false, true), "a multisampled one cannot");
    expect(!texture_pack::replaceable(true, 1, 1, false, false, false), "nor one sampled as float, integer or depth");
    expect(texture_pack::view_takes(true, true, 0, 10, 10), "a sampled view of the whole texture takes the override");
    expect(!texture_pack::view_takes(false, true, 0, 10, 10), "a render target's or storage view never");
    expect(!texture_pack::view_takes(true, true, 2, 8, 10), "a view from another level keeps the game's image");
    expect(!texture_pack::view_takes(true, true, 0, 1, 10), "a view of some levels keeps it too");
    expect(!texture_pack::view_takes(true, false, 0, 10, 10), "a view that is not one 2D layer keeps it");
    expect(texture_pack::chain_levels(1, 1) == 1 && texture_pack::chain_levels(1024, 256) == 11 &&
               texture_pack::chain_levels(1000, 3) == 10, "the image's whole chain of levels");

    // ---- the pack's images: one per hash, shared, kept while used, the unused let go oldest first past the budget ----
    texture_pack::Images<Img> imgs;
    Img* x = imgs.add(1, std::make_unique<Img>());
    Img* y = imgs.add(2, std::make_unique<Img>());
    Img* z = imgs.add(3, std::make_unique<Img>());
    x->bytes = y->bytes = z->bytes = 100;
    expect(imgs.find(2) == y && !imgs.find(4), "found by hash");
    texture_pack::Images<Img>::attach(x);
    texture_pack::Images<Img>::attach(x);   // (two textures with those bytes)
    texture_pack::Images<Img>::attach(y);
    texture_pack::Images<Img>::detach(y, 50);
    texture_pack::Images<Img>::detach(x, 60);
    expect(x->users == 1 && y->users == 0 && y->last_frame == 50, "detach counts down and stamps the frame");
    z->last_frame = 40;
    expect(imgs.trim(300).empty(), "within the budget nothing goes");
    auto gone = imgs.trim(150);
    expect(gone.size() == 2 && gone[0].get() == z && gone[1].get() == y, "past it, the unused ones go, oldest first");
    expect(imgs.find(1) == x && imgs.count() == 1, "one a texture uses stays");
    Img* d = imgs.add(5, std::make_unique<Img>());
    d->bytes = 1000, d->decoding = true;
    expect(imgs.trim(0).empty() && imgs.find(5) == d, "nor one being decoded");
    texture_pack::Images<Img>::detach(d, 1);
    texture_pack::Images<Img>::detach(d, 2);
    expect(d->users == 0, "a detach too many leaves it at 0");

    if (failures) return 1;
    std::printf("texture_pack: ok\n");
    return 0;
}
