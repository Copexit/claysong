// The Insert menu's Bug report: the picture asked for and the report sent to the builder, which writes it (vk_bug_report.h);
// this PC's CPU and system. No Vulkan and no menu here: tests/test_bug_report.py compiles this file alone.
#include "vk_bug_report.h"

#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>
#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <intrin.h>
#include <process.h>
#undef min
#undef max
#else
#if defined(__x86_64__) || defined(__i386__)
#include <cpuid.h>
#endif
#include <sys/utsname.h>
#include <unistd.h>
#endif
#include <atomic>

namespace mkwvk::bug_report {
namespace {

constexpr size_t kPictureMax = 32u << 20;

std::string trimmed(std::string s) {
    while (!s.empty() && (s.back() == '\n' || s.back() == '\r' || s.back() == ' ')) s.pop_back();
    size_t i = 0;
    while (i < s.size() && s[i] == ' ') i++;
    return s.substr(i);
}

// ---- the picture (Inputs::ask_picture: the renderer answers with picture_written once the PNG is written)
std::mutex pic_mu;
std::condition_variable pic_cv;
uint64_t pic_next = 0, pic_done = 0, pic_late = 0;   // (pic_late: the ticket of a picture the report stopped waiting for)
bool pic_ok = false;
std::string pic_late_path;

uint64_t picture_ticket() {
    std::lock_guard lk(pic_mu);
    return ++pic_next;
}
/// Whether the picture was written; one that has not come when the time is up is given up (picture_written removes it then)
bool wait_picture(uint64_t ticket, const std::string& path, int ms) {
    std::unique_lock lk(pic_mu);
    if (pic_cv.wait_for(lk, std::chrono::milliseconds(ms), [&] { return pic_done == ticket; })) return pic_ok;
    pic_late = ticket, pic_late_path = path;
    return false;
}

// ---- the report's state, for the menu
std::atomic<int> report_state{kIdle};
std::mutex report_mu;
std::string report_shown, report_why;

/// Where the picture is written before it goes to the builder: the game's own temp folder (its TMPDIR, the AppContainer's
/// TEMP), a name of this process's
std::string picture_path(uint64_t ticket) {
    std::string dir;
#ifdef _WIN32
    char t[MAX_PATH + 1] = "";
    const DWORD n = GetTempPathA(sizeof t, t);
    if (n && n < sizeof t) dir = t;
    const unsigned long pid = (unsigned long)_getpid();
#else
    const char* t = getenv("TMPDIR");
    dir = t && *t ? std::string(t) + "/" : std::string("/tmp/");
    const unsigned long pid = (unsigned long)getpid();
#endif
    return dir + "claysong-bug-report-" + std::to_string(pid) + "-" + std::to_string(ticket) + ".png";
}
/// A file's bytes (at most kPictureMax), removed after
std::vector<char> take_file(const std::string& path) {
    std::vector<char> b;
    if (FILE* f = std::fopen(path.c_str(), "rb")) {
        char chunk[1 << 16];
        for (size_t n; (n = std::fread(chunk, 1, sizeof chunk, f)) > 0 && b.size() + n <= kPictureMax;) b.insert(b.end(), chunk, chunk + n);
        std::fclose(f);
    }
    std::remove(path.c_str());
    return b;
}

}  // namespace

std::string cpu_name() {
    std::string cpu;
#if defined(__x86_64__) || defined(__i386__) || defined(_M_X64) || defined(_M_IX86)
    {   // (the processor's own name, the same on every system)
        unsigned r[12] = {};
#ifdef _WIN32
        int v[4];
        __cpuid(v, (int)0x80000000);
        const unsigned top = (unsigned)v[0];
        for (unsigned k = 0; k < 3 && top >= 0x80000004u; k++) {
            __cpuid(v, (int)(0x80000002u + k));
            for (int j = 0; j < 4; j++) r[k * 4 + j] = (unsigned)v[j];
        }
#else
        unsigned a, b, c, d;
        if (__get_cpuid(0x80000000u, &a, &b, &c, &d) && a >= 0x80000004u)
            for (unsigned k = 0; k < 3; k++) __get_cpuid(0x80000002u + k, &r[k * 4], &r[k * 4 + 1], &r[k * 4 + 2], &r[k * 4 + 3]);
#endif
        char name[49] = {};
        memcpy(name, r, 48);
        cpu = trimmed(name);
    }
#endif
    return cpu;
}

std::string cpu_text() {
    std::string cpu = cpu_name();
    if (cpu.empty()) cpu = "an unknown CPU";
    if (const unsigned n = std::thread::hardware_concurrency()) cpu += " (" + std::to_string(n) + " threads)";
    uint64_t ram = 0;
#ifdef _WIN32
    MEMORYSTATUSEX m{};
    m.dwLength = sizeof m;
    if (GlobalMemoryStatusEx(&m)) ram = m.ullTotalPhys;
#else
    {
        const long pages = sysconf(_SC_PHYS_PAGES), page = sysconf(_SC_PAGE_SIZE);
        if (pages > 0 && page > 0) ram = (uint64_t)pages * (uint64_t)page;
    }
#endif
    char gb[32] = "";
    if (ram) snprintf(gb, sizeof gb, ", %llu GB", (unsigned long long)((ram + (1ull << 29)) >> 30));
    return cpu + gb;
}

std::string os_text() {
    std::string os;
#ifdef _WIN32
    {   // (RtlGetVersion: GetVersionEx answers as the program's manifest allows)
        typedef LONG(WINAPI * GetVersionFn)(OSVERSIONINFOW*);
        typedef const char*(__cdecl * WineFn)(void);
        const HMODULE nt = GetModuleHandleA("ntdll.dll");
        const GetVersionFn get = nt ? (GetVersionFn)(void*)GetProcAddress(nt, "RtlGetVersion") : nullptr;
        OSVERSIONINFOW v{};
        v.dwOSVersionInfoSize = sizeof v;
        if (get && get(&v) == 0) {
            const bool eleven = v.dwMajorVersion == 10 && v.dwBuildNumber >= 22000;
            os = v.dwMajorVersion == 10 ? (eleven ? "Windows 11" : "Windows 10")
                                        : "Windows " + std::to_string(v.dwMajorVersion) + "." + std::to_string(v.dwMinorVersion);
            os += " (build " + std::to_string(v.dwBuildNumber) + ")";
        } else {
            os = "Windows";
        }
        if (const WineFn wine = nt ? (WineFn)(void*)GetProcAddress(nt, "wine_get_version") : nullptr) os += ", Wine " + std::string(wine());
    }
#else
    for (const char* file : {"/etc/os-release", "/usr/lib/os-release"}) {
        FILE* f = fopen(file, "r");
        if (!f) continue;
        char line[256];
        while (fgets(line, sizeof line, f))
            if (!strncmp(line, "PRETTY_NAME=", 12)) {
                std::string v = trimmed(line + 12);
                if (v.size() >= 2 && (v[0] == '"' || v[0] == '\'')) v = v.substr(1, v.size() - 2);
                os = v;
            }
        fclose(f);
        if (!os.empty()) break;
    }
    if (os.empty()) os = "Linux";
    struct utsname u;
    if (!uname(&u)) os += std::string(" (") + u.sysname + " " + u.release + ")";
    {   // (the desktop and its display protocol: what a window problem depends on; gamescope is a Steam Deck's Game Mode)
        const char* desktop = getenv("XDG_CURRENT_DESKTOP");
        const char* session = getenv("XDG_SESSION_TYPE");
        if (desktop && *desktop) os += std::string(", ") + desktop + (session && *session ? std::string(" (") + session + ")" : "");
    }
    if (getenv("APPIMAGE")) os += ", the AppImage";
#endif
    return os;
}

std::string system_text() { return cpu_text() + ", " + os_text(); }

std::string write(const Inputs& in) {
    // (first: the frame on screen when the report was asked for, into the game's temp folder)
    const uint64_t ticket = picture_ticket();
    const std::string path = picture_path(ticket);
    const bool asked = in.ask_picture && in.ask_picture(path.c_str(), ticket);
    const bool picture = asked && wait_picture(ticket, path, in.picture_wait_ms);
    const std::vector<char> png = picture ? take_file(path) : std::vector<char>();
    char dir[1024] = "";
    const int r = in.send ? in.send(in.version.c_str(), in.gpu.c_str(), in.options.c_str(), png.empty() ? nullptr : png.data(),
                                    png.size(), dir, sizeof dir)
                          : -1;
    if (r != 1) {
        std::lock_guard lk(report_mu);
        report_why = r < 0 ? std::string("the game was not started by Claysong, which writes the report") : std::string(dir);
        if (report_why.empty()) report_why = "the builder did not write it";
        if (in.log) in.log(("menu: bug report not written: " + report_why).c_str());
        return "";
    }
    if (in.log) in.log((std::string("menu: bug report written to ") + dir + (png.empty() ? ", no picture" : ", with its picture")).c_str());
    return dir;
}

bool start(Inputs in) {
    int was = report_state.load();
    if (was == kSaving || !report_state.compare_exchange_strong(was, kSaving)) return false;
    std::thread([in = std::move(in)] {
        const std::string rel = write(in);
        {
            std::lock_guard lk(report_mu);
            report_shown = rel.empty() ? report_why : rel;
        }
        report_state.store(rel.empty() ? kFailed : kSaved);
    }).detach();
    return true;
}

State state() { return (State)report_state.load(); }

std::string shown() {
    std::lock_guard lk(report_mu);
    return report_shown;
}

void picture_written(uint64_t ticket, bool ok) {
    std::string late;
    {
        std::lock_guard lk(pic_mu);
        if (ticket == pic_late) late = std::move(pic_late_path), pic_late = 0;   // (the report went without it, and says so)
        else pic_done = ticket, pic_ok = ok;
    }
    if (!late.empty()) std::remove(late.c_str());
    pic_cv.notify_all();
}

}  // namespace mkwvk::bug_report
