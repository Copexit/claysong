/* host/code_warm.h: which /proc/self/maps lines are the code host/code_warm.c keeps in memory. Run by
   tests/test_code_warm.py. */
#include "../host/code_warm.h"
#include <stdio.h>

static int failures;
#define CHECK(c) do { if (!(c)) { fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #c); failures++; } } while (0)

static int game_line(const char *line, uint64_t *lo, uint64_t *hi) {
    return hos_maps_exec_line(line, 0, 0x24, 77991326, lo, hi);
}
#define hos_maps_exec_line game_line

int main(void) {
    uint64_t lo = 0, hi = 0;
    /* the game's text (a lab PC's map: the 735 MB the fix keeps) */
    CHECK(hos_maps_exec_line("558d34c28000-558d62a3b000 r-xp 01eb8000 00:24 77991326                   /home/u/Games/x/claysong\n", &lo, &hi));
    CHECK(lo == 0x558d34c28000ull && hi == 0x558d62a3b000ull);
    /* a library's text */
    CHECK(!hos_maps_exec_line("7f3a1c028000-7f3a1c1a6000 r-xp 00028000 103:02 1316 /usr/lib/libc.so.6\n", &lo, &hi));
    /* a path with spaces */
    CHECK(hos_maps_exec_line("7f0000000000-7f0000002000 r-xp 00000000 00:24 77991326 /home/u/My Games/claysong (deleted)\n", &lo, &hi));
    CHECK(!hos_maps_exec_line("7f0000000000-7f0000002000 r-xp 00000000 00:25 77991326 /home/u/My Games/claysong\n", &lo, &hi));
    /* not code, or no file */
    CHECK(!hos_maps_exec_line("558d32d6f000-558d34c28000 r--p 00000000 00:24 77991326                   /home/u/Games/x/claysong\n", &lo, &hi));
    CHECK(!hos_maps_exec_line("558d62a3b000-558d62f4c000 rw-p 2fcca000 00:24 77991326                   /home/u/Games/x/claysong\n", &lo, &hi));
    CHECK(!hos_maps_exec_line("7ffc348fe000-7ffc34900000 r-xp 00000000 00:00 0                          [vdso]\n", &lo, &hi));
    CHECK(!hos_maps_exec_line("7f0000000000-7f0000001000 r-xp 00000000 00:00 0 \n", &lo, &hi));
    CHECK(!hos_maps_exec_line("ffffffffff600000-ffffffffff601000 --xp 00000000 00:00 0                  [vsyscall]\n", &lo, &hi));
    /* lines it cannot read */
    CHECK(!hos_maps_exec_line("7f3a1c028000-7f3a1c028000 r-xp 00028000 103:02 1316 /usr/lib/libc.so.6\n", &lo, &hi));
    CHECK(!hos_maps_exec_line("7f3a1c1a6000-7f3a1c028000 r-xp 00028000 103:02 1316 /usr/lib/libc.so.6\n", &lo, &hi));
    CHECK(!hos_maps_exec_line("garbage\n", &lo, &hi));
    CHECK(!hos_maps_exec_line("", &lo, &hi));
    CHECK(!hos_maps_exec_line("12345678901234567-2 r-xp 0 0:0 1 /x\n", &lo, &hi));
    if (failures) fprintf(stderr, "%d failures\n", failures);
    else puts("code_warm: ok");
    return failures != 0;
}
