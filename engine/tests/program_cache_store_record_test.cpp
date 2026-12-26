// The program cache's start (gpu/vk/vk_progcache.cpp disk_init) with the shader store it opens, built from the real source:
// tests/test_program_cache_store_record.py cuts vk_progcache.cpp from its globals to the end of disk_init into
// progcache_cut.inc in its temporary folder, and this file gives it what it calls from elsewhere (the cache folder, the log,
// the stamp, the switches' rule).
// One disk_init a process (it runs once), so the test runs this once a case:
//   program_cache_store_record_test make-store <folder>         a store there with one blob; prints "store <id hex>"
//   program_cache_store_record_test start <cache folder>        disk_init with the environment as given; prints what it chose
// Synthetic data only.
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <future>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>
#ifdef _WIN32
#include <windows.h>
#include <fcntl.h>
#include <io.h>
#else
#include <fcntl.h>
#include <sys/file.h>
#include <dlfcn.h>
#include "windows.h"   // (host/posix: the Windows names the renderer's Linux build gets, as vk_progcache.cpp does there)
#endif

#define SPIRV_PACK_NO_ZSTD   // (the store keeps its blobs as they are here: tests/spirv_pack_test.cpp has zstd's)
#include "spirv_pack.h"

namespace mkwvk {
struct DiskRecord { int64_t at; size_t size; uint32_t kind; };
std::string test_cache_dir;
std::string test_log;
bool env_on(const char* name) {
    const char* v = std::getenv(name);
    return v && *v && std::strcmp(v, "0") != 0;
}
std::string cache_path(const char* name) { return test_cache_dir + name; }
void logf(const char* fmt, ...) {
    char buf[4096];
    va_list ap;
    va_start(ap, fmt);
    std::vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    test_log += buf;
    test_log += "\n";
}
uint64_t program_cache_stamp() { return 0x5354414d50303031ull; }   // (the test's own: test_program_cache_store_record.py STAMP)
#include "progcache_cut.inc"   // (the cut, in the test's folder: -I there)
}   // namespace mkwvk

int main(int argc, char** argv) {
    if (argc == 3 && std::strcmp(argv[1], "make-store") == 0) {
        spirv_pack::Store s;
        if (!s.open(argv[2])) return std::puts("FAIL: the store did not open"), 1;
        const uint32_t w[4] = {0x07230203, 0x00010000, 1, 2};
        if (s.put(w, 4) < 0) return std::puts("FAIL: no blob put"), 1;
        std::printf("store %08x\n", s.id());
        return 0;
    }
    if (argc == 3 && std::strcmp(argv[1], "start") == 0) {
        mkwvk::test_cache_dir = argv[2];
        if (mkwvk::test_cache_dir.back() != '/' && mkwvk::test_cache_dir.back() != '\\') mkwvk::test_cache_dir += '/';
        mkwvk::disk_init();
        std::printf("disk_on %d\nstore_on %d\nstore_id %08x\nstore_folder %s\nkeys %zu\n", mkwvk::disk_on ? 1 : 0,
                    mkwvk::store_on ? 1 : 0, mkwvk::store_on ? mkwvk::store->id() : 0u,
                    mkwvk::store_on ? mkwvk::store->folder().c_str() : "", mkwvk::disk_records.size());
        std::printf("log-begin\n%slog-end\n", mkwvk::test_log.c_str());
        // (whether another Claysong could take the cache's lock now: a start that goes without the cache gives it back)
        const std::string lock = mkwvk::test_cache_dir + "longshot_programs.bin.lock";
#ifdef _WIN32
        const HANDLE h = CreateFileA(lock.c_str(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr,
                                     OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        OVERLAPPED ov{};
        const bool free =
            h != INVALID_HANDLE_VALUE && LockFileEx(h, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &ov);
        if (h != INVALID_HANDLE_VALUE) CloseHandle(h);
#else
        const int fd = open(lock.c_str(), O_CREAT | O_RDWR | O_CLOEXEC, 0644);
        const bool free = fd >= 0 && flock(fd, LOCK_EX | LOCK_NB) == 0;
        if (fd >= 0) close(fd);
#endif
        std::printf("lock_free %d\n", free ? 1 : 0);
        // (the files closed before the test reads them: Windows holds them otherwise)
        for (FILE** f : {&mkwvk::disk_out, &mkwvk::disk_in, &mkwvk::disk_idx})
            if (*f) std::fclose(*f), *f = nullptr;
        mkwvk::store->close();
        return 0;
    }
    std::puts("usage: make-store <folder> | start <cache folder>");
    return 2;
}
