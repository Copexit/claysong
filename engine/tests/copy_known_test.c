/* HOS_COPY_RELEASE_KNOWN (host/copy_known.h, nvn_native.c copy_done): a simulated replay that retires at random while
   release_copies calls add dead copies. Checks: never frees a copy the replay has not passed (done <= retired); a copy the
   replay passed is freed within EVERY pending calls (the backlog of retired-but-kept copies stays bounded); fewer queries.
   cc -O1 -I host tests/copy_known_test.c -o /tmp/ckt && /tmp/ckt */
#include "copy_known.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#define EVERY 8u
#define MAXD 100000
static uint64_t dead[MAXD];
static int seen[MAXD];   /* (the call that first found it retired, -1: not yet) */
static size_t ndead;
static uint64_t first_of(void) {
    uint64_t f = UINT64_MAX;
    for (size_t i = 0; i < ndead; i++) if (dead[i] < f) f = dead[i];
    return f;
}
static long run(int on, int *worst_lag) {
    uint64_t pushed = 0, retired = 0, known = 0;
    unsigned calls = 0;
    long queries = 0;
    ndead = 0, *worst_lag = 0;
    srand(1);
    for (int c = 0; c < 200000; c++) {
        if (rand() % 3 == 0) pushed++;                            /* a submit */
        if (retired < pushed && rand() % 4 == 0) retired++;       /* the GPU passes one */
        uint64_t done;
        if (!on || !copy_known_skip(first_of(), known, &calls, EVERY)) {
            done = retired, queries++;
            if (done > known) known = done;
        } else {
            done = known;
        }
        assert(done <= retired);
        for (size_t i = 0; i < ndead; i++)
            if (seen[i] < 0 && dead[i] <= retired) seen[i] = c;
        for (size_t i = 0; i < ndead;) {
            if (dead[i] > done) { i++; continue; }
            if (c - seen[i] > *worst_lag) *worst_lag = c - seen[i];
            --ndead, dead[i] = dead[ndead], seen[i] = seen[ndead];
        }
        if (rand() % 2) dead[ndead] = pushed + 1, seen[ndead++] = -1;   /* this call's released copy (after = pushed + held) */
        assert(ndead < MAXD);
    }
    return queries;
}
int main(void) {
    int l_off, l_on;
    const long q_off = run(0, &l_off), q_on = run(1, &l_on);
    printf("queries off %ld on %ld; most calls a retired copy was kept: off %d on %d\n", q_off, q_on, l_off, l_on);
    fflush(stdout);
    assert(l_off == 0 && l_on <= (int)EVERY && q_on * 4 < q_off);
    puts("copy_known_test: ok");
    return 0;
}
