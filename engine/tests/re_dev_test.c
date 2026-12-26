/* The development build's trace and write-watch, as the control bridge drives them (docs/dev/reference/
   reverse-engineering.md): host/guest_profile.c's hos_re_trace and host/re_watch.c's hos_re_watch, with stand-ins for
   the units a lift registers. Includes both files as they are; tests/test_re_dev.py builds and runs it.

       re_dev_test <folder>     exit 0: each check passed; 1: one failed (named) */
#include "../host/guest_profile.c"
#include "../host/re_watch.c"

/* (host/posix's: the profile's timer thread is never started here, HOS_GUEST_PROFILE unset) */
void Sleep(DWORD ms) { (void)ms; }
HANDLE CreateThread(void *attr, SIZE_T stack, LPTHREAD_START_ROUTINE fn, void *arg, DWORD flags, DWORD *id) {
    (void)attr, (void)stack, (void)fn, (void)arg, (void)flags, (void)id;
    return NULL;
}
volatile int64_t hos_present_count;

static int failed;
#define CHECK(c, what) \
    do { \
        if (!(c)) printf("FAIL: %s\n", what), failed = 1; \
    } while (0)

static int lines_of(const char *path, char lines[][160], int cap) {
    FILE *f = fopen(path, "rb");
    if (!f) return -1;
    int n = 0;
    while (n < cap && fgets(lines[n], 160, f)) n++;
    fclose(f);
    return n;
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    char path[1024], out[600];
    static char lines[64][160];

    /* ---- trace */
    CHECK(!hos_re_trace(NULL, out, sizeof out) && strstr(out, "--guest-profile generate"),
          "a build that counts nothing says so");
    static uint64_t counts[4] = {5, 6, 7, 8};
    lsp_register(counts, 4, "unit_a");
    CHECK(hos_re_trace(NULL, out, sizeof out) && !strcmp(out, "\"units\":1"), "a window starts");
    CHECK(!counts[0] && !counts[3], "the start clears the counters");
    counts[1] = 3;
    snprintf(path, sizeof path, "%s/re-a.trace", argv[1]);
    CHECK(hos_re_trace(path, out, sizeof out) && !strcmp(out, "\"counters\":1,\"units\":1"), "a window ends");
    int n = lines_of(path, lines, 64);
    CHECK(n == 2 && !strcmp(lines[0], "unit unit_a\n") && !strcmp(lines[1], "1 3\n"), "the trace's file");
    counts[1] = 0;
    snprintf(path, sizeof path, "%s/re-none.trace", argv[1]);
    CHECK(hos_re_trace(path, out, sizeof out) && lines_of(path, lines, 64) == 1, "a window where nothing ran is written");
    CHECK(!hos_re_trace("/nonexistent-folder/x/re.trace", out, sizeof out) && strstr(out, "cannot be written"),
          "a file that cannot be written is said");

    /* ---- watch */
    CHECK(!hos_re_watch(0x1000, 8, NULL, out, sizeof out) && strstr(out, "CLAYSONG_WATCH_STORES=1"),
          "a build with no watch says so");
    static uint64_t r1[2], r2[2];
    hos_watch_register(r1);
    CHECK(!hos_re_watch(0x1000, 0, NULL, out, sizeof out), "a watch of no bytes is refused");
    CHECK(hos_re_watch(0x1000, 8, NULL, out, sizeof out) && strstr(out, "\"addr\":4096,\"size\":8,\"units\":1"),
          "a watch starts");
    CHECK(r1[0] == 0x1000 && r1[1] == 0x1008, "the unit's range is set");
    hos_watch_register(r2);   /* (a unit registered while a watch runs takes its range) */
    CHECK(r2[0] == 0x1000 && r2[1] == 0x1008, "a later unit takes the range");
    hos_present_count = 42;
    hos_watch_hit(0x80001000, 0x80001010, 2, 0x1004, 4, 0x3f800000);
    hos_present_count = 43;
    hos_watch_hit(0x80002000, 0x80002000, 0, 0x1000, 8, 7);
    snprintf(path, sizeof path, "%s/re-w.watch", argv[1]);
    CHECK(hos_re_watch(0, 0, path, out, sizeof out) && !strcmp(out, "\"hits\":2,\"kept\":2"), "a watch ends");
    CHECK(!r1[0] && !r1[1] && !r2[1], "the end empties every range");
    CHECK(!hos_re_watch(0, 0, path, out, sizeof out) && strstr(out, "no watch"), "a stop with no watch running");
    n = lines_of(path, lines, 64);
    CHECK(n == 3, "the watch's file: a head and a line a hit");
    if (n == 3) {
        CHECK(!strcmp(lines[0], "claysong-watch 1 1000 8 2 2\n"), "the watch's head");
        CHECK(!strcmp(lines[1], "42 80001000 80001010 2 1004 4 3f800000\n"), "the first hit");
        CHECK(!strcmp(lines[2], "43 80002000 80002000 0 1000 8 7\n"), "the second hit");
    }
    CHECK(hos_re_watch(0x2000, 4, NULL, out, sizeof out), "a second watch starts");
    snprintf(path, sizeof path, "%s/re-w2.watch", argv[1]);
    CHECK(hos_re_watch(0, 0, path, out, sizeof out) && !strcmp(out, "\"hits\":0,\"kept\":0"),
          "a second watch keeps none of the first's hits");
    if (!failed) printf("ok\n");
    return failed;
}
