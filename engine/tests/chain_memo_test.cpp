// (gpu/vk/chain_memo.h: RX_VK_CHAIN_MEMO's exact skip decision, over stub memory and textures whose generations move as
// the renderer's do: a page write takes the next memory generation, a texture write bumps its slice or mip generation.
// A skipped dispatch must leave every value as a run would. Run: g++ -std=c++20 tests/chain_memo_test.cpp -o /tmp/cmt && /tmp/cmt
#include "../gpu/vk/chain_memo.h"

#include <cstdio>
#include <map>
#include <vector>

#define CHECK(name, condition) do { if (!(condition)) { std::fprintf(stderr, "FAIL %s at line %d\n", name, __LINE__); failed = 1; } } while (0)

using namespace mkwvk::chain_memo;

namespace {
int failed = 0;
uint64_t mem_gen = 1, tex_gen = 2;
std::map<uint64_t, uint64_t> page_gen;   // (page -> generation of its last write)
std::map<uint64_t, uint64_t> mem_val;    // (page -> value)
void write_mem(uint64_t page, uint64_t v) { page_gen[page] = ++mem_gen, mem_val[page] = v; }
bool written_since(uint64_t lo, uint64_t hi, uint64_t gen) {
    for (uint64_t p = lo; p < hi; p++)
        if (page_gen.count(p) && page_gen[p] > gen) return true;
    return false;
}
struct Tex {
    uint32_t id;
    uint64_t whole = 1, mip = 1, slice[4]{1, 1, 1, 1};
    uint64_t val[2][4]{};   // (level, layer)
    void write(uint32_t level, uint32_t layer, uint64_t v) {
        val[level][layer] = v;
        if (level == 0) slice[layer] = tex_gen++;
        else mip = tex_gen++;
    }
    uint64_t sig(uint32_t level, uint32_t layer) const { return tex_sig(id, whole, mip, slice, 4, level, layer, 1); }
};
Tex A{1}, B{2};
// (a dispatch: reads input page `in` and texture A level 0 layer 0, writes B level `out_level` layer 0 with f(inputs);
// `rmw`: also reads B's own subresource)
struct Disp {
    uint64_t prog, in;
    uint32_t out_level;
    bool rmw = false;
    Entry e;
    int runs = 0, hits = 0;
    uint64_t f() const { return prog * 1000003 + mem_val[in] * 31 + A.val[0][0] * 7 + (rmw ? B.val[out_level][0] : 0); }
    Look go() {
        Probe p;
        p.h0 = mix(mix(prog, A.slice[0]), A.whole), p.h1 = mix(p.h0, rmw ? B.sig(out_level, 0) : 0);
        p.gen = mem_gen;
        p.n_in = 1, p.in[0] = {in, in + 1};
        p.n_ot = 1, p.ot_sig[0] = B.sig(out_level, 0);
        const Look l = look(e, p, written_since);
        // (the check of exactness: a hit's output already holds what the run would write)
        if (l == Look::Hit) {
            hits++;
            CHECK("hit output equals a run's", B.val[out_level][0] == f());
            return l;
        }
        runs++;
        stamp_before(e, p);
        B.write(out_level, 0, f());
        const uint64_t s = B.sig(out_level, 0);
        stamp_after(e, mem_gen, &s, 1);
        return l;
    }
};
}  // namespace

int main() {
    write_mem(10, 5);
    A.write(0, 0, 9);
    Disp d1{11, 10, 0}, d2{12, 10, 1};
    CHECK("first sight", d1.go() == Look::New && d2.go() == Look::New);
    CHECK("same inputs: hit", d1.go() == Look::Hit && d2.go() == Look::Hit);
    CHECK("two writers of one texture's levels keep their own subresources", d1.go() == Look::Hit && d2.go() == Look::Hit);
    write_mem(10, 6);   // (the CPU writes the input buffer)
    CHECK("input buffer written", d1.go() == Look::InWritten && d2.go() == Look::InWritten);
    CHECK("then hits again", d1.go() == Look::Hit && d2.go() == Look::Hit);
    write_mem(10, 6);   // (same bytes, written again: still a miss, a generation is no hash)
    CHECK("rewrite is a miss", d1.go() == Look::InWritten && d2.go() == Look::InWritten);
    B.write(0, 0, 777);   // (another writer on d1's output)
    CHECK("output written by another", d1.go() == Look::OutWritten && d2.go() == Look::Hit);
    CHECK("d1 rewrote it: hit after", d1.go() == Look::Hit);
    A.write(0, 0, 10);   // (a texture input changes: its generation is in the key)
    CHECK("texture input changed", d1.go() == Look::Key && d2.go() == Look::Key);
    B.write(0, 1, 3);   // (another layer of the output texture: not d1's subresource)
    CHECK("other layer written: still a hit", d1.go() == Look::Hit);
    {   // read-modify-write: never a hit, its own write moves its input
        Disp acc{13, 10, 1, true};
        acc.go();
        for (int i = 0; i < 4; i++) CHECK("rmw never hits", acc.go() != Look::Hit);
    }
    {   // a probe whose ranges differ is a key miss
        Entry e;
        Probe p;
        p.n_in = 1, p.in[0] = {1, 2};
        stamp_before(e, p);
        stamp_after(e, 0, nullptr, 0);
        Probe q = p;
        q.in[0] = {1, 3};
        CHECK("range differs", look(e, q, written_since) == Look::Key);
        CHECK("same", look(e, p, written_since) == Look::Hit);
        stamp_before(e, p);
        CHECK("a run begun and not recorded is no entry", look(e, p, written_since) == Look::New);
    }
    {   // the subresource signatures
        uint64_t sl[4] = {1, 2, 3, 4};
        const uint64_t s0 = tex_sig(1, 5, 6, sl, 4, 0, 1, 1), m = tex_sig(1, 5, 6, sl, 4, 2, 0, 1);
        sl[2] = 9;
        CHECK("another slice", tex_sig(1, 5, 6, sl, 4, 0, 1, 1) == s0);
        CHECK("mip write leaves level 0", tex_sig(1, 5, 7, sl, 4, 0, 1, 1) == s0);
        CHECK("mip write moves the mips", tex_sig(1, 5, 7, sl, 4, 2, 0, 1) != m);
        CHECK("whole write moves all", tex_sig(1, 8, 6, sl, 4, 0, 1, 1) != s0 && tex_sig(1, 8, 6, sl, 4, 2, 0, 1) != m);
        CHECK("several layers: any slice", tex_sig(1, 5, 6, sl, 4, 0, 0, 2) != (sl[2] = 10, tex_sig(1, 5, 6, sl, 4, 0, 0, 2)));
        CHECK("another texture", tex_sig(2, 5, 6, sl, 4, 0, 1, 1) != tex_sig(1, 5, 6, sl, 4, 0, 1, 1));
    }
    std::printf("%s (d1 %d runs %d hits, d2 %d runs %d hits)\n", failed ? "FAILED" : "ok", d1.runs, d1.hits, d2.runs,
                d2.hits);
    return failed;
}
