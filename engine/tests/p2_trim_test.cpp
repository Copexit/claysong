// gpu/vk/p2_trim.h: a prepass draw is left out only once a frame had both it and a convertible EQUAL draw of its key, the
// EQUAL draw is converted from then on, a key with an unconvertible EQUAL draw never is, and keys go only after kKeep
// frames unseen. tests/test_p2_trim.py builds and runs it.
#include "../gpu/vk/p2_trim.h"

#include <cstdio>

static int failed = 0;
static void check(bool ok, const char* what) {
    if (!ok) failed++, printf("FAIL: %s\n", what);
}

int main() {
    using namespace p2_trim;
    Table t;
    const Key a{0x1000, 0x2000, 36, 0, 0, 1}, b{0x1000, 0x3000, 36, 0, 0, 1}, big{0x1000, 0x4000, 9000, 0, 0, 1};

    check(!t.prepass(a, kLequal, 512), "frame 1: not learnt, drawn");
    check(t.material(a, true, 512) == 0, "frame 1: not learnt, EQUAL kept");
    check(t.material(b, true, 512) == 0, "a material with no prepass key: kept, not learnt");
    t.frame_end();
    check(t.eligible(a) && !t.eligible(b), "learnt after a frame with both");
    check(t.prepass(a, kLequal, 512), "frame 2: left out");
    check(t.material(a, true, 512) == kLequal, "frame 2: LEQUAL + write");
    check(!t.prepass(a, kLequal, 0), "trim 0: drawn");
    check(t.material(a, true, 0) == 0, "trim off: EQUAL kept");
    check(!t.prepass(a, kLequal, 16), "over the threshold: drawn");

    t.prepass(big, kGreater, 512);
    t.material(big, true, 512);
    t.frame_end();
    check(!t.prepass(big, kGreater, 512) && t.material(big, true, 512) == 0, "a big key learnt: never left out, never converted");
    check(t.material(big, true, 9000) == kGequal, "under a higher threshold: GEQUAL");

    // an unconvertible EQUAL draw (blending, discard) poisons its key
    t.material(a, false, 512);
    check(!t.prepass(a, kLequal, 512) && t.material(a, true, 512) == 0 && !t.eligible(a), "poisoned: drawn as the game asks");

    // a key unseen for kKeep frames goes; a key seen every frame stays
    const Key c{0x1000, 0x5000, 12, 0, 0, 1}, d{0x1000, 0x6000, 12, 0, 0, 1};
    for (const Key& k : {c, d}) t.prepass(k, kLess, 512), t.material(k, true, 512);
    t.frame_end();
    for (uint64_t f = 0; f <= Table::kKeep + 1; f++) {
        t.prepass(d, kLess, 512), t.material(d, true, 512);
        if (f < Table::kKeep) check(t.eligible(c), "an unseen key kept up to kKeep frames");
        t.frame_end();
    }
    check(!t.eligible(c) && t.eligible(d), "an unseen key gone, a seen one kept");

    // an unknown depth function is never learnt
    const Key e{0x1000, 0x7000, 12, 0, 0, 1};
    t.prepass(e, kEqual, 512), t.material(e, true, 512);
    t.frame_end();
    check(!t.eligible(e), "a prepass that does not test LESS or GREATER: not learnt");

    size_t keys = 0, learnt = 0, poisoned = 0;
    t.note_zpre(36, true, 0), t.note_zpre(36, true, 512), t.note_zpre(0, false, false), t.note_square(0x99, 512);
    t.frame_end();
    const Census cs = t.take(&keys, &learnt, &poisoned);
    char line[1024];
    format(line, sizeof line, cs, keys, learnt, poisoned, 512);
    check(cs.zpre[0][0] == 1 && cs.zpre[0][1] == 1 && cs.zpre_other == 1 && cs.sq_small == 1 && cs.sq_small_targets == 1,
          "census counts");
    check(keys == 2 && learnt == 1 && poisoned == 0, "census keys: the poisoned and big keys aged out, d learnt, e not");
    printf("%s\n", line);
    printf(failed ? "p2_trim_test: %d failed\n" : "p2_trim_test: ok\n", failed);
    return failed ? 1 : 0;
}
