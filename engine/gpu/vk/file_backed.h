// (claysong) Guest pages kept in a file of the app's instead of anonymous memory (HOS_FILE_BACKED_PAGES=1, play-memory-kill.md
// section 9). The renderer's uploaded textures stay in guest memory (an evicted texture is uploaded again from there), and the
// async MADV_PAGEOUT sent them to zram, where ASTC/BC data compresses poorly: RAM still pays most of their size. Here they are
// written to a file at their guest offset and mapped from it, private, in place of their anonymous pages (spill): clean page cache
// the kernel drops for nothing and reads back from flash on the next access; a guest write makes that page anonymous again (COW).
// What that changes for the rest: /proc/self/pagemap shows a dropped file page as neither present nor swapped (Spans: the renderer
// copies those pages whole), and MADV_DONTNEED on it brings the file's bytes back, not zeros (host/hos_main.c
// hos_posix_guest_discard). Pure parts tested by tests/file_backed_test.cpp; the renderer's use: vk_memory.cpp memory_spill_range.
#pragma once
#include <dirent.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <string>
#include <map>
#include <utility>
#include <vector>

namespace file_backed {

/// Ranges [lo, hi), joined where they touch: lo -> hi
struct Spans {
    std::map<uint64_t, uint64_t> m;
    uint64_t bytes = 0;   // (what they cover)

    /// [lo, hi) added: the bytes it covers that none did before
    uint64_t add(uint64_t lo, uint64_t hi) {
        if (hi <= lo) return 0;
        auto it = m.upper_bound(lo);
        if (it != m.begin() && std::prev(it)->second >= lo) --it;
        uint64_t had = 0;
        while (it != m.end() && it->first <= hi) {
            had += it->second - it->first;
            lo = std::min(lo, it->first), hi = std::max(hi, it->second);
            it = m.erase(it);
        }
        m.emplace(lo, hi);
        const uint64_t added = (hi - lo) - had;
        bytes += added;
        return added;
    }
    /// any of them meets [lo, hi)
    bool overlaps(uint64_t lo, uint64_t hi) const {
        if (hi <= lo) return false;
        auto it = m.lower_bound(hi);
        return it != m.begin() && std::prev(it)->second > lo;
    }
    /// their parts within [lo, hi), in order
    std::vector<std::pair<uint64_t, uint64_t>> clip(uint64_t lo, uint64_t hi) const {
        std::vector<std::pair<uint64_t, uint64_t>> out;
        if (hi <= lo) return out;
        auto it = m.upper_bound(lo);
        if (it != m.begin()) --it;
        for (; it != m.end() && it->first < hi; ++it)
            if (it->second > lo) out.emplace_back(std::max(lo, it->first), std::min(hi, it->second));
        return out;
    }
};

/// [at, at + n) (page aligned) written to fd at off, then fd mapped there from off, private, in place of the old pages in one
/// step (mremap: no access sees a hole). The caller holds the range (no write may land between the copy and the swap).
/// False: the range is as it was, errno says why
inline bool spill(uint8_t* at, uint64_t n, int fd, uint64_t off) {
    for (uint64_t done = 0; done < n;) {
        const ssize_t w = pwrite(fd, at + done, (size_t)(n - done), (off_t)(off + done));
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return false;
        done += (uint64_t)w;
    }
    void* tmp = mmap(nullptr, (size_t)n, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, (off_t)off);
    if (tmp == MAP_FAILED) return false;
    if (mremap(tmp, (size_t)n, (size_t)n, MREMAP_MAYMOVE | MREMAP_FIXED, at) != (void*)at) {
        const int e = errno;
        munmap(tmp, (size_t)n);
        errno = e;
        return false;
    }
    return true;
}

/// fd's [off, off + n) written to flash and dropped from the page cache (nothing maps those pages yet): the RAM is free now, and
/// the pages are read back from the file on their next access
inline void drop(int fd, uint64_t off, uint64_t n) {
#ifdef SYNC_FILE_RANGE_WRITE
    sync_file_range(fd, (off_t)off, (off_t)n, SYNC_FILE_RANGE_WAIT_BEFORE | SYNC_FILE_RANGE_WRITE | SYNC_FILE_RANGE_WAIT_AFTER);
#else
    fdatasync(fd);
#endif
    posix_fadvise(fd, (off_t)off, (off_t)n, POSIX_FADV_DONTNEED);
}

/// What the spill file may hold in all, by the storage it is on: what it holds now (held) plus the free space above the reserve
/// (max(1 GB, 10% of the file system), so the phone keeps room for everything else), and no more than the player's cap (user, 0:
/// none). Equal to held: no more spills (the free space is at or under the reserve)
inline uint64_t reserve_bytes(uint64_t total) { (void)total; return 3ull << 29; }   // (1.5 GB kept free for the phone, 2026-12-11: 10% of a 256 GB phone was 25.6 GB, a cap of 0 on the test phone)
inline uint64_t cap_bytes(uint64_t free_b, uint64_t total, uint64_t held, uint64_t user) {
    const uint64_t r = reserve_bytes(total), room = free_b > r ? free_b - r : 0;
    const uint64_t c = held + room;
    return user ? std::min(user, c) : c;
}

/// fd's file system: free bytes (for this user), its size, and what fd's file holds on it (its blocks, holes left out). False: unknown
inline bool storage(int fd, uint64_t* free_b, uint64_t* total, uint64_t* held) {
    struct statvfs v{};
    struct stat st{};
    if (fstatvfs(fd, &v) || fstat(fd, &st)) return false;
    *free_b = (uint64_t)v.f_bavail * v.f_frsize, *total = (uint64_t)v.f_blocks * v.f_frsize, *held = (uint64_t)st.st_blocks * 512;
    return true;
}

constexpr const char* kName = "claysong-guest-pages.";

/// The spill file in dir, with no name left behind: O_TMPFILE (never named, its blocks freed when the last fd and mapping go: at
/// exit or at any kill), else a named one unlinked at once (a kill between the two leaves it named: sweep takes it at the next
/// start). named: refuse O_TMPFILE (tests). -1 on failure, errno set
inline int open_spill(const std::string& dir, bool named = false) {
#ifdef O_TMPFILE
    if (!named) {
        const int f = open(dir.c_str(), O_TMPFILE | O_RDWR | O_CLOEXEC, 0600);
        if (f >= 0) return f;
    }
#endif
    const std::string where = dir + "/" + kName + std::to_string((long)getpid());
    const int f = open(where.c_str(), O_RDWR | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (f >= 0) unlink(where.c_str());
    return f;
}

/// Named spill files in dir left by processes that are gone (a kill between open and unlink): removed. How many
inline int sweep(const std::string& dir) {
    DIR* d = opendir(dir.c_str());
    if (!d) return 0;
    int n = 0;
    const size_t k = std::strlen(kName);
    while (const dirent* e = readdir(d)) {
        if (std::strncmp(e->d_name, kName, k)) continue;
        char* end = nullptr;
        const long pid = std::strtol(e->d_name + k, &end, 10);
        if (pid <= 0 || *end || (kill((pid_t)pid, 0) == 0 || errno == EPERM)) continue;   // (alive, or not ours to judge)
        if (unlinkat(dirfd(d), e->d_name, 0) == 0) n++;
    }
    closedir(d);
    return n;
}

}   // namespace file_backed
