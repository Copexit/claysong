// SPDX-License-Identifier: GPL-3.0-or-later
// Game-free tests for HOS_FILE_BACKED_READS / HOS_FILE_BACKED_PAGES (play-memory-kill.md section 9): host/file_backed.h's range
// math, gpu/vk/file_backed.h's Spans, and its spill on a real file (Linux). Run by tests/test_file_backed.py.
#include "../host/file_backed.h"
#include "../gpu/vk/file_backed.h"

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <sys/wait.h>

#define CHECK(c) do { if (!(c)) { std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #c); std::exit(1); } } while (0)

static void read_math() {
    CHECK(fb_whole_pages(0, 4096, 4096) == 4096);
    CHECK(fb_whole_pages(1, 4096, 4096) == 0);             // (two part pages)
    CHECK(fb_whole_pages(100, 3 * 4096, 4096) == 2 * 4096);
    CHECK(fb_whole_pages(4096, 4095, 4096) == 0);
    CHECK(fb_whole_pages(0x10000, 0x10000, 16384) == 0x10000);
    CHECK(fb_whole_pages(0x10010, 0x10000, 16384) == 0xC000);
    CHECK(fb_whole_pages(123, 0, 4096) == 0);
    CHECK(fb_congruent(0x1000, 0x5000, 4096));
    CHECK(fb_congruent(0x1010, 0x77010, 4096));
    CHECK(!fb_congruent(0x1010, 0x77020, 4096));
    CHECK(fb_congruent(0x80001230, 0x1230, 4096) && !fb_congruent(0x80001230, 0x1230 + 0x1000, 16384));
    CHECK(fb_congruent(0x5000, 0x1000, 4096));            // (file before buffer: the difference wraps, still congruent)
}

static void spans() {
    file_backed::Spans s;
    CHECK(s.add(10, 20) == 10 && s.bytes == 10);
    CHECK(s.add(30, 40) == 10 && s.m.size() == 2);
    CHECK(s.add(20, 30) == 10 && s.m.size() == 1 && s.m.at(10) == 40);   // (touching: joined)
    CHECK(s.add(15, 35) == 0 && s.bytes == 30);
    CHECK(s.add(5, 50) == 15 && s.m.size() == 1 && s.m.at(5) == 50 && s.bytes == 45);
    CHECK(s.add(60, 60) == 0);
    CHECK(s.add(60, 70) == 10 && s.m.size() == 2);
    CHECK(s.overlaps(49, 51) && !s.overlaps(50, 60) && s.overlaps(0, 6) && !s.overlaps(0, 5) && s.overlaps(65, 66));
    CHECK(!s.overlaps(70, 100) && !s.overlaps(7, 7));
    const auto c = s.clip(40, 65);
    CHECK(c.size() == 2 && c[0].first == 40 && c[0].second == 50 && c[1].first == 60 && c[1].second == 65);
    CHECK(s.clip(0, 5).empty() && s.clip(50, 60).empty());
    CHECK(s.clip(0, 1000).size() == 2);
    CHECK(s.add(0, 100) == 100 - 55 && s.m.size() == 1 && s.bytes == 100);
}

static void spill_file() {
    const uint64_t pg = (uint64_t)sysconf(_SC_PAGESIZE), n = 64 * pg;
    char path[] = "/tmp/claysong-file-backed-XXXXXX";
    const int fd = mkstemp(path);
    CHECK(fd >= 0);
    unlink(path);
    CHECK(ftruncate(fd, (off_t)(1ull << 32)) == 0);   // (sparse, as the window's size)
    uint8_t* win = (uint8_t*)mmap(nullptr, 3 * n, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    CHECK(win != MAP_FAILED);
    uint8_t* at = win + n;   // (a "guest" range at offset n, neighbours both sides)
    for (uint64_t i = 0; i < 3 * n; i++) win[i] = (uint8_t)(i * 7 + 3);
    CHECK(file_backed::spill(at, n, fd, n));
    file_backed::drop(fd, n, n);
    // the pages read back from the file, the neighbours untouched
    for (uint64_t i = 0; i < 3 * n; i++) CHECK(win[i] == (uint8_t)(i * 7 + 3));
    // a write makes its page private (copy on write): the file keeps the old byte
    at[5] = 0xEE;
    uint8_t b = 0;
    CHECK(pread(fd, &b, 1, (off_t)(n + 5)) == 1 && b == (uint8_t)((n + 5) * 7 + 3) && at[5] == 0xEE);
    // why host/hos_main.c's discard must not be madvise: MADV_DONTNEED brings the FILE's bytes back, not zeros
    CHECK(madvise(at, pg, MADV_DONTNEED) == 0 && at[5] == (uint8_t)((n + 5) * 7 + 3));
    // its way: fresh anonymous pages in the range's place, zeros; the rest still the file's
    void* fresh = mmap(nullptr, pg, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    CHECK(fresh != MAP_FAILED && mremap(fresh, pg, pg, MREMAP_MAYMOVE | MREMAP_FIXED, at) == (void*)at);
    CHECK(at[0] == 0 && at[pg - 1] == 0 && at[pg] == (uint8_t)((n + pg) * 7 + 3));
    // spilled again over a range part file, part anonymous (the same offsets): still its bytes
    at[pg + 1] = 0x11;
    CHECK(file_backed::spill(at, n, fd, n));
    file_backed::drop(fd, n, n);
    CHECK(at[0] == 0 && at[pg + 1] == 0x11 && at[n - 1] == (uint8_t)((2 * n - 1) * 7 + 3));
    // a range that cannot be written (a read-only fd): refused, the range as it was
    char p2[] = "/tmp/claysong-file-backed-XXXXXX";
    const int w = mkstemp(p2);
    const int ro = open(p2, O_RDONLY);
    unlink(p2);
    close(w);
    CHECK(ro >= 0 && !file_backed::spill(at, pg, ro, 0) && at[0] == 0 && at[pg + 1] == 0x11);
    close(ro);
    munmap(win, 3 * n);
    close(fd);
}

static void cap_math() {
    const uint64_t G = 1ull << 30, M = 1ull << 20;
    CHECK(file_backed::reserve_bytes(8 * G) == 3 * G / 2);      // (a fixed 1.5 GB kept free, any size)
    CHECK(file_backed::reserve_bytes(256 * G) == 3 * G / 2);
    // the test phone: 3.3 GB free of 256 GB: reserve 25.6 GB, so no room at all
    CHECK(file_backed::cap_bytes(3300 * M, 256 * G, 0, 0) == 3300 * M - 3 * G / 2);   // (the test phone: 3.3 GB free, 1.8 GB to spill)
    CHECK(file_backed::cap_bytes(1200 * M, 256 * G, 500 * M, 0) == 500 * M);   // (under the reserve: what it holds stays, nothing more)
    // 40 GB free of 256: room 40 - 25.6 GB, on top of what it holds; the player's cap below that wins
    CHECK(file_backed::cap_bytes(40 * G, 256 * G, 0, 0) == 40 * G - 3 * G / 2);
    CHECK(file_backed::cap_bytes(40 * G, 256 * G, 2 * G, 4 * G) == 4 * G);
    CHECK(file_backed::cap_bytes(40 * G, 256 * G, 2 * G, 0) == 2 * G + 40 * G - 3 * G / 2);
    // a small file system: 1 GB reserve; free exactly at it, and one byte over
    CHECK(file_backed::cap_bytes(3 * G / 2, 8 * G, 0, 0) == 0 && file_backed::cap_bytes(3 * G / 2 + 1, 8 * G, 0, 0) == 1);
    // the player's cap under what the file already holds: the cap (the caller then has no room, never a wrap)
    CHECK(file_backed::cap_bytes(40 * G, 64 * G, 3 * G, G) == G);
    // the file's blocks: a hole is not counted
    char path[] = "/tmp/claysong-file-backed-XXXXXX";
    const int fd = mkstemp(path);
    CHECK(fd >= 0);
    unlink(path);
    CHECK(ftruncate(fd, (off_t)G) == 0);
    uint64_t f = 0, t = 0, h = 0;
    CHECK(file_backed::storage(fd, &f, &t, &h) && t > 0 && f <= t && h < M);
    static char buf[1 << 20];
    std::memset(buf, 1, sizeof buf);
    CHECK(pwrite(fd, buf, sizeof buf, 0) == (ssize_t)sizeof buf && fsync(fd) == 0);
    CHECK(file_backed::storage(fd, &f, &t, &h) && h >= M && h < 2 * M);
    close(fd);
}

// the spill file leaves nothing behind when its process is killed: no name in the folder (O_TMPFILE, or the fallback's unlink),
// and a named one a kill left (an ended pid) is swept, a living process's kept
static void no_leftovers() {
    char dir[] = "/tmp/claysong-spill-dir-XXXXXX";
    CHECK(mkdtemp(dir));
    for (int named = 0; named < 2; named++) {
        const pid_t c = fork();
        CHECK(c >= 0);
        if (c == 0) {
            const int f = file_backed::open_spill(dir, named);
            static char buf[1 << 20];
            std::memset(buf, 7, sizeof buf);
            for (int i = 0; f >= 0 && i < 8; i++) (void)!pwrite(f, buf, sizeof buf, (off_t)i << 20);
            if (f < 0) _exit(3);
            raise(SIGKILL);
            _exit(4);
        }
        int st = 0;
        CHECK(waitpid(c, &st, 0) == c && WIFSIGNALED(st) && WTERMSIG(st) == SIGKILL);
        DIR* d = opendir(dir);
        int names = 0;
        while (const dirent* e = readdir(d)) names += e->d_name[0] != '.';
        closedir(d);
        CHECK(names == 0);
        if (named) {   // (a stale name of that ended child's pid, and one of ours)
            const std::string stale = std::string(dir) + "/" + file_backed::kName + std::to_string((long)c);
            const std::string live = std::string(dir) + "/" + file_backed::kName + std::to_string((long)getpid());
            close(open(stale.c_str(), O_CREAT | O_WRONLY, 0600));
            close(open(live.c_str(), O_CREAT | O_WRONLY, 0600));
            CHECK(file_backed::sweep(dir) == 1 && access(stale.c_str(), F_OK) != 0 && access(live.c_str(), F_OK) == 0);
            unlink(live.c_str());
        }
    }
    CHECK(rmdir(dir) == 0);
}

int main() {
    read_math();
    spans();
    spill_file();
    cap_math();
    no_leftovers();
    std::puts("file_backed_test: all passed");
    return 0;
}
