// (gpu/vk/cm2_memo.h: RX_VK_CM_MEMO2's per-face decision, over a stub face whose generations move like the renderer's:
// every recorded pass on the face takes a new generation). Run: g++ -std=c++20 tests/test_cm2_memo.cpp -o /tmp/t && /tmp/t
#include "../gpu/vk/cm2_memo.h"

#include <cstdio>

#define CHECK(name, condition) do { if (!(condition)) { std::fprintf(stderr, "FAIL %s at line %d\n", name, __LINE__); failed = 1; } } while (0)

using namespace mkwvk;

namespace {
struct Face {
    uint32_t id = 7, layer = 4;
    uint64_t whole = 1, slice = 1, next = 2;
    Cm2Entry e;
    // (one run on the face: a hit leaves the face alone; a miss records the run (new generation) and stamps the entry)
    Cm2Look run(uint64_t key) {
        const Cm2Look l = cm2_look(e, id, layer, key, ~key, whole, slice);
        if (l != Cm2Look::Hit) {
            slice = next++;
            e = Cm2Entry{id, layer, key, ~key, whole, slice, true};
        }
        return l;
    }
};
}  // namespace

int main() {
    int failed = 0;
    {   // one run a frame, same inputs: first sight, then hits
        Face f;
        CHECK("first sight", f.run(10) == Cm2Look::New);
        CHECK("same inputs hit", f.run(10) == Cm2Look::Hit);
        CHECK("still hit", f.run(10) == Cm2Look::Hit);
        CHECK("inputs changed", f.run(11) == Cm2Look::Key);
        CHECK("new inputs hit next frame", f.run(11) == Cm2Look::Hit);
    }
    {   // two runs a frame on one face (W199's 342 + 86 draws, apart in the stream): never a hit, never a wrong one
        Face f;
        for (int frame = 0; frame < 4; frame++) {
            const Cm2Look a = f.run(20), b = f.run(21);
            CHECK("first of two misses", a != Cm2Look::Hit);
            CHECK("second of two misses", b != Cm2Look::Hit);
        }
    }
    {   // the same two passes as ONE run (back to back on the face, one key): hits from the second frame
        Face f;
        CHECK("pair first sight", f.run(30) == Cm2Look::New);
        CHECK("pair hit", f.run(30) == Cm2Look::Hit);
    }
    {   // something else wrote the face between two identical runs: a miss
        Face f;
        f.run(40);
        f.slice = f.next++;   // (a copy into the face)
        CHECK("written outside", f.run(40) == Cm2Look::Written);
        f.whole = f.next++;   // (the texture re-created)
        CHECK("re-created", f.run(40) == Cm2Look::Written);
        CHECK("then hit", f.run(40) == Cm2Look::Hit);
    }
    {   // another face in the same slot evicts: a miss, not a hit on the wrong face
        Face a, b;
        b.id = 8;
        a.run(50);
        b.e = a.e;   // (the shared table slot)
        CHECK("other face", b.run(50) == Cm2Look::New);
    }
    if (!failed) std::puts("test_cm2_memo: ok");
    return failed;
}
