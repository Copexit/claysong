/* host/texpool_census.h: cc -O1 -o /tmp/t tests/texpool_census_test.c && /tmp/t */
#include "../host/texpool_census.h"
#include <stdio.h>
#include <string.h>

#define CHECK(c) do { if (!(c)) { fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #c); return 1; } } while (0)
#define P (1ull << 63)   /* present */
#define S (1ull << 62)   /* swapped */

int main(void) {
    tp_range r[] = {{0x10000 + 0x3000, 0x10000 + 0x3800}, {0x10000, 0x10000 + 0x1000}, {0x10000 + 0x3400, 0x10000 + 0x5001}};
    const size_t nr = tp_merge(r, 3);
    CHECK(nr == 2 && r[0].lo == 0x10000 && r[1].lo == 0x13000 && r[1].hi == 0x15001);
    /* pages 0..7 at 0x10000: covered 0, 3, 4, 5 (0x15000 partly) */
    const uint64_t pm[8] = {P, P, S, P, S, P, 0, S};
    uint8_t a[1] = {0}, b[1] = {0};
    tp_count c = tp_census(0x10000, 8, r, nr, pm, NULL, a);
    CHECK(c.covered == 4 && c.touched == 7 && c.swapped == 3);
    CHECK(c.out == 3 && c.out_swapped == 2 && c.out_stable == 0);   /* pages 1, 2, 7 */
    CHECK(a[0] == (1 << 1 | 1 << 2 | 1 << 7));
    const uint64_t pm2[8] = {P, 0, P, P, P, P, P, S};   /* page 1 gone, 6 now held */
    c = tp_census(0x10000, 8, r, nr, pm2, a, b);
    CHECK(c.out == 3 && c.out_stable == 2);   /* 2, 6, 7; stable 2, 7 */
    CHECK(tp_merge(r, 0) == 0);
    puts("texpool_census_test: ok");
    return 0;
}
