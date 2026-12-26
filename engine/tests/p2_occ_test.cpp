// gpu/vk/p2_occ.h: a run is left out only after a count that was not 0 and until n frames after its last test, a
// count of 0 brings its queries back at once, n 0 or 1 is off, and the runs of one geometry in a frame are told apart.
// tests/test_p2_occ.py builds and runs it.
#include "../gpu/vk/p2_occ.h"

#include <cstdio>

static int failed = 0;
static void check(bool ok, const char* what) {
    if (!ok) failed++, printf("FAIL: %s\n", what);
}

int main() {
    using namespace p2_occ;
    Table t;
    bool skip = true;
    const uint64_t geo = 0x1234;

    const uint64_t k1 = t.run(kDepth, geo, 4, skip);   // frame 1: never seen: tested
    check(k1 && !skip, "new run: tested");
    const uint64_t k2 = t.run(kDepth, geo, 4, skip);   // the same geometry again in the frame: another run
    check(k2 && k2 != k1 && !skip, "second run of one geometry: its own key");
    t.learn(k1, 37);
    t.learn(k2, 0);
    t.frame_end();

    uint64_t last = 0;
    check(!t.run(kDepth, geo, 4, skip, &last) && skip && last == 37, "frame 2: visible at its test: left out, its last count");
    check(t.run(kDepth, geo, 4, skip) && !skip, "frame 2: the hidden one: tested again");
    t.frame_end();
    t.run(kDepth, geo, 4, skip);
    check(skip, "frame 3: still left out");
    t.run(kDepth, geo, 4, skip);
    t.frame_end();
    t.run(kDepth, geo, 4, skip);
    check(skip, "frame 4: still left out");
    t.run(kDepth, geo, 4, skip);
    t.frame_end();
    const uint64_t k5 = t.run(kDepth, geo, 4, skip);
    check(k5 == k1 && !skip, "frame 5: n frames after its test: tested again");
    t.learn(k5, 0);
    t.run(kDepth, geo, 4, skip);
    t.frame_end();
    check(t.run(kDepth, geo, 4, skip) && !skip, "a count of 0: tested every frame");
    t.run(kDepth, geo, 4, skip);
    t.frame_end();

    check(!t.run(kDepth, geo, 0, skip) && !skip, "n 0: off");
    check(!t.run(kDepth, geo, 1, skip) && !skip, "n 1: off");
    check(!t.run(kDepth, 0, 4, skip) && !skip, "no geometry: never left out");
    t.frame_end();

    const uint64_t b = t.run(kBox, geo, 4, skip);
    check(b && !skip && b != k1, "a query-only run is its own key");
    t.learn(b, 5);
    t.learn(0, 5);   // (no key: nothing)
    t.frame_end();
    t.run(kDepth, geo, 4, skip);
    t.run(kBox, geo, 4, skip);
    check(skip, "query-only run left out after a count");

    const Stats s = t.take();
    char line[640];
    format(line, sizeof line, s, 4, 4, 8);
    check(s.frames == 8 && s.skipped[kDepth] == 3 && s.skipped[kBox] == 1, "stats");
    printf("%s\n", line);

    // RX_VK_P2_OCC_GROUP: "hidden" only after a learnt 0, tracked with SKIP off, never for a run left out
    Table g;
    bool hidden = true;
    const uint64_t h1 = g.run(kDepth, geo, 0, skip, nullptr, &hidden);
    check(h1 && !skip && !hidden, "group: never seen: not known hidden");
    const uint64_t v1 = g.run(kDepth, geo, 0, skip, nullptr, &hidden);
    g.learn(h1, 0);
    g.learn(v1, 9);
    g.frame_end();
    g.run(kDepth, geo, 0, skip, nullptr, &hidden);
    check(hidden && !skip, "group: a learnt 0: known hidden, SKIP off");
    g.run(kDepth, geo, 0, skip, nullptr, &hidden);
    check(!hidden && !skip, "group: a learnt count: not hidden, not left out with SKIP off");
    check(!g.run(kDepth, geo, 0, skip) && !skip, "group off and SKIP off: no key");
    g.frame_end();
    g.run(kDepth, geo, 4, skip, nullptr, &hidden);
    g.run(kDepth, geo, 4, skip, nullptr, &hidden);
    check(skip && !hidden, "group with SKIP: the visible one left out, not hidden");
    g.joined();
    check(g.take().hidden == 2, "group stats: frames 2 and 3 known hidden");

    // occ_collect's batch: runs follow on, or share the batch's last query (a group); anything else ends the batch
    check(batch_next(10, 10, 10, 1), "batch: first report");
    check(batch_next(10, 11, 11, 2), "batch: the next run");
    check(batch_next(10, 11, 10, 1), "batch: a group's second run shares query 10");
    check(batch_next(10, 13, 12, 1), "batch: a group on the batch's last query");
    check(!batch_next(10, 13, 11, 1), "batch: an older query that is not the last: ends");
    check(!batch_next(10, 13, 9, 4), "batch: from before the batch: ends");
    check(!batch_next(10, 13, 14, 1), "batch: a gap: ends");

    // RX_VK_P2_OCC_PRE_MDI: a run is counted whole in one place
    check(pre_offer(0, 0, false, true, false) == kPreOk, "pre: a fresh run in an open pass: offered");
    check(pre_offer(1, 0, false, true, false) == kPreQueryOpen, "pre: a run with a draw on its query: refused");
    check(pre_offer(0, 1, false, true, false) == kPreQueryOpen, "pre: a run with a query taken: refused");
    check(pre_offer(0, 0, true, true, false) == kPreQueryOpen, "pre: a held group query: refused");
    check(pre_offer(0, 0, false, false, false) == kPrePassClosed, "pre: no pass open: refused (pass scan first)");
    check(pre_offer(0, 0, false, true, true) == kPrePassClosed, "pre: a pass to reopen: refused");
    PreScan took{9, 20, 3};
    check(pre_cut(took, {6, 14, 3}) && took.items == 6 && took.ops == 14 && took.reports == 3,
          "pre: the batch ends at its last report (a cut run's 3 draws go to the query path)");
    took = {4, 6, 0};
    check(!pre_cut(took, {}), "pre: no report in the batch: no batch");
    took = {5, 9, 2};
    check(pre_cut(took, {5, 9, 2}) && took.items == 5, "pre: a batch ending on a report: whole");

    // occ_mdi_collect: inside bench_replay a reached value is no proof; only the batch's copy is (else a false 0 culls)
    check(!mdi_count_ready(false, true, 7, 9), "mdi: bench_replay, copy not landed: the count waits (no false 0)");
    check(mdi_count_ready(true, true, 7, 9), "mdi: bench_replay, copy landed: read");
    check(mdi_count_ready(false, false, 7, 9), "mdi: live, submission done: read");
    check(!mdi_count_ready(false, false, 7, 6), "mdi: live, submission not done: waits");
    check(!mdi_count_ready(false, false, 0, 9), "mdi: live, no value: waits");
    check(!mdi_slots_free(false, true, 7, 9), "mdi: bench_replay, copy not landed: slots kept");
    check(mdi_slots_free(true, true, 7, 9), "mdi: bench_replay, copy landed: slots freed");
    check(mdi_slots_free(false, false, 7, 9) && !mdi_slots_free(true, false, 7, 6), "mdi: live: freed by submission, as before");
    if (!failed) printf("p2_occ_test: all passed\n");
    return failed ? 1 : 0;
}
