/* host/code_warm.c's read_ranges with the game on a btrfs subvolume, without the game: /proc/self/maps, stat() and
   readlink() of /proc/self/exe as such a PC gives them. There stat() gives the executable the subvolume's anonymous device
   (0:60) and /proc/self/maps the file system's (00:1f), with the same inode; the game's text must still be found (on main
   it was not: "0 MB of the game's code kept in memory, of 0 MB in 0 mappings"). Run by tests/test_code_warm.py (Linux). */
#define _GNU_SOURCE
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <unistd.h>

static const char kExe[] = "/home/u/Games/x/claysong";
static const char kMaps[] =
    "558d32d6f000-558d34c28000 r--p 00000000 00:1f 77991326                   /home/u/Games/x/claysong\n"
    "558d34c28000-558d62a3b000 r-xp 01eb8000 00:1f 77991326                   /home/u/Games/x/claysong\n"
    "558d62a3b000-558d62f4c000 rw-p 2fcca000 00:1f 77991326                   /home/u/Games/x/claysong\n"
    "7f3a1c028000-7f3a1c1a6000 r-xp 00028000 103:02 77991326 /usr/lib/libc.so.6\n"
    "7f3b00000000-7f3b00002000 r-xp 00000000 00:25 77991326 /tmp/other\n"
    "7ffc348fe000-7ffc34900000 r-xp 00000000 00:00 0                          [vdso]\n";

static FILE *test_fopen(const char *path, const char *mode) {
    if (!strcmp(path, "/proc/self/maps")) return fmemopen((void *)kMaps, sizeof kMaps - 1, "r");
    return fopen(path, mode);
}
static int test_stat(const char *path, struct stat *st) {
    if (strcmp(path, "/proc/self/exe")) return stat(path, st);
    memset(st, 0, sizeof *st);
    st->st_dev = makedev(0, 60);   /* (the subvolume's anonymous device) */
    st->st_ino = 77991326;
    return 0;
}
__attribute__((unused)) static ssize_t test_readlink(const char *path, char *buf, size_t n) {
    if (strcmp(path, "/proc/self/exe")) return readlink(path, buf, n);
    const size_t len = strlen(kExe) < n ? strlen(kExe) : n;
    memcpy(buf, kExe, len);
    return (ssize_t)len;
}
#define fopen(p, m) test_fopen(p, m)
#define stat(p, s) test_stat(p, s)
#define readlink(p, b, n) test_readlink(p, b, n)
#include "../host/code_warm.c"
#undef fopen
#undef stat
#undef readlink

void hos_log(const char *fmt, ...) { (void)fmt; }

int main(void) {
    Range r[kMaxRanges];
    const int n = read_ranges(r, kMaxRanges);
    if (n != 1 || r[0].lo != 0x558d34c28000ull || r[0].hi != 0x558d62a3b000ull) {
        fprintf(stderr, "code_warm btrfs: %d ranges found, want the game's text alone (558d34c28000-558d62a3b000)\n", n);
        return 1;
    }
    puts("code_warm btrfs: ok");
    return 0;
}
