"""Why the Insert menu says DLSS does not run (gpu/vk/vk_dlss.cpp ngx_init_locked, vk_menu.cpp dlss_why_text), game-free.

A player's RTX 3080 was told "DLSS and DLAA: need an NVIDIA RTX GPU.": every failure of NGX's start was said as the GPU's
fault, whatever NGX answered and whether DLSS's runtime was there. Checked here: the line
the player reads for each way NGX's start goes, with DLSS's runtime there and not. NGX saying itself that the system does
not support it is still the GPU's line.

ngx_init_locked, vk_dlss.h's DlssWhy and the menu's text are cut from the source and compiled with a stand-in NGX.

    python -I -B tests/test_dlss_why.py [--cxx g++]
"""
import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import between, block   # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"

HEAD = r"""
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <vector>
#include "dlss_checks.h"
using namespace mkwvk;
namespace fs = std::filesystem;
@ENUM@
std::atomic<int> g_why{-1};
// ---- a stand-in NGX (the results' values are nvsdk_ngx_defs.h's)
enum NVSDK_NGX_Result : unsigned {
    NVSDK_NGX_Result_Success = 1, NVSDK_NGX_Result_FAIL_FeatureNotSupported = 0xBAD00001u,
    NVSDK_NGX_Result_FAIL_PlatformError = 0xBAD00002u, NVSDK_NGX_Result_FAIL_FeatureNotFound = 0xBAD00004u,
    NVSDK_NGX_Result_FAIL_OutOfDate = 0xBAD0000Cu
};
bool NVSDK_NGX_FAILED(NVSDK_NGX_Result r) { return ((unsigned)r & 0xFFF00000u) == 0xBAD00000u; }
struct NVSDK_NGX_Parameter {};
struct NVSDK_NGX_FeatureCommonInfo {
    struct { const wchar_t** Path; unsigned Length; } PathListInfo;
    struct { void (*LoggingCallback)(); int MinimumLoggingLevel; bool DisableOtherLoggingSinks; } LoggingInfo;
};
enum { NVSDK_NGX_LOGGING_LEVEL_OFF, NVSDK_NGX_LOGGING_LEVEL_ON, NVSDK_NGX_ENGINE_TYPE_CUSTOM };
#define NVSDK_NGX_Parameter_SuperSampling_Available "available"
#define NVSDK_NGX_Parameter_SuperSampling_NeedsUpdatedDriver "needs_driver"
#define NVSDK_NGX_Parameter_SuperSampling_MinDriverVersionMajor "major"
#define NVSDK_NGX_Parameter_SuperSampling_MinDriverVersionMinor "minor"
#define NVSDK_NGX_Parameter_SuperSampling_FeatureInitResult "init"
NVSDK_NGX_Result start_answer, caps_answer;
int available, needs_driver_now;
unsigned init_answer;
NVSDK_NGX_Parameter block_of_ngx;
NVSDK_NGX_Result NVSDK_NGX_VULKAN_Init_with_ProjectID(const char*, int, const char*, const wchar_t*, void*, void*, void*,
                                                      void*, void*, NVSDK_NGX_FeatureCommonInfo*) { return start_answer; }
NVSDK_NGX_Result NVSDK_NGX_VULKAN_GetCapabilityParameters(NVSDK_NGX_Parameter** p) { return *p = &block_of_ngx, caps_answer; }
NVSDK_NGX_Result NVSDK_NGX_VULKAN_AllocateParameters(NVSDK_NGX_Parameter** p) {
    return *p = &block_of_ngx, NVSDK_NGX_Result_Success;
}
void NVSDK_NGX_Parameter_GetI(NVSDK_NGX_Parameter*, const char* key, int* v) {
    *v = !strcmp(key, "available") ? available : !strcmp(key, "needs_driver") ? needs_driver_now : (int)init_answer;
}
void NVSDK_NGX_Parameter_GetUI(NVSDK_NGX_Parameter*, const char*, unsigned* v) { *v = 0; }
// ---- the renderer's
struct State { bool ngx_tried = false, ngx_ok = false; NVSDK_NGX_Parameter *caps = nullptr, *params = nullptr; };
State the_state;
State& st() { return the_state; }
struct { void *instance = nullptr, *physical = nullptr, *device = nullptr; } dev;
void* instance_proc() { return nullptr; }
void* vkGetDeviceProcAddr = nullptr;
void ngx_log() {}
bool streamline = false;
bool dlssg_loaded() { return streamline; }
int env_switch(const char*) { return -1; }
fs::path game_folder;
fs::path game_dir() { return game_folder; }
std::string shown(const fs::path& p) { return p.string(); }
std::wstring wide(const fs::path& p) { return p.wstring(); }
std::vector<fs::path> runtime_dirs(const fs::path& game) { return {game / "ngx"}; }
std::string said;
template <class... A> void logf(const char* f, A... a) {
    char b[2048];
    snprintf(b, sizeof b, f, a...);
    said = b;
}
#ifdef _WIN32
constexpr const char* kRuntime = "nvngx_dlss.dll";
constexpr const fs::path::value_type* kRuntimeName = L"nvngx_dlss.dll";
#else
constexpr const char* kRuntime = "libnvidia-ngx-dlss.so";
constexpr const fs::path::value_type* kRuntimeName = "libnvidia-ngx-dlss.so";
#endif
constexpr const char* kProjectId = "test";
@INIT@
@TEXT@
"""

MAIN = r"""
int bad = 0;
/// The line the menu shows ("" when DLSS runs)
std::string line() {
    the_state = State{}, g_why = -1;
    said.clear();
    ngx_init_locked();
    const char* t = dlss_why_text(g_why.load());
    return t ? t : "";
}
void need(const char* what, const std::string& got, const char* want) {
    if (got.find(want) == std::string::npos || (!*want && !got.empty()))
        printf("FAIL: %s: the menu says \"%s\", not \"%s\"\n", what, got.c_str(), want), bad++;
}
int main(int, char** argv) {
    game_folder = fs::absolute(argv[1]);
    const char *rtx = "need an NVIDIA RTX GPU", *files = "runtime was not found", *driver = "need a newer NVIDIA driver",
               *start = "NGX could not start DLSS";
    const NVSDK_NGX_Result ok = NVSDK_NGX_Result_Success, platform = NVSDK_NGX_Result_FAIL_PlatformError;
    for (const bool there : {false, true}) {
        // (with no runtime there is no ngx folder at all, as in the sandbox, where the game cannot make it)
        fs::remove_all(game_folder / "ngx");
        std::error_code ec;
        if (there) {
            fs::create_directories(game_folder / "ngx", ec);
            std::ofstream(game_folder / "ngx" / kRuntime) << "x";
        }
        caps_answer = ok, available = 1, needs_driver_now = 0, init_answer = 1, streamline = false;
        start_answer = platform;
        need(there ? "NGX's start failed, the runtime there" : "NGX's start failed, no runtime", line(), there ? start : files);
        if (said.find("0xbad00002") == std::string::npos) printf("FAIL: the log does not hold NGX's answer\n"), bad++;
        start_answer = NVSDK_NGX_Result_FAIL_FeatureNotSupported;
        need("NGX: not supported here", line(), rtx);
        start_answer = NVSDK_NGX_Result_FAIL_OutOfDate;
        need("NGX: the driver is older than it needs", line(), driver);
        start_answer = ok, caps_answer = platform;
        need(there ? "no capabilities, the runtime there" : "no capabilities, no runtime", line(), there ? start : files);
        caps_answer = ok, available = 0, init_answer = (unsigned)NVSDK_NGX_Result_FAIL_FeatureNotSupported;
        need(there ? "not available: not supported" : "not available, no runtime", line(), there ? rtx : files);
        init_answer = (unsigned)NVSDK_NGX_Result_FAIL_FeatureNotFound;
        // (0xbad00004: the runtime is there and NGX did not load it, as with the sandbox before #3061)
        need(there ? "not available: NGX did not load the runtime" : "not found, no runtime", line(), there ? start : files);
        streamline = true;
        need("not found, under Streamline", line(), files);
        streamline = false, needs_driver_now = 1;
        need("not available: an older driver", line(), driver);
        needs_driver_now = 0, available = 1;
        need("DLSS runs", line(), "");
    }
    // (a name that only starts as the runtime's, or a folder of its name, is not the runtime; a version after it is, on Linux)
    const auto only = [&](const std::string& name, bool folder) {
        fs::remove_all(game_folder / "ngx");
        fs::create_directories(folder ? game_folder / "ngx" / name : game_folder / "ngx");
        if (!folder) std::ofstream(game_folder / "ngx" / name) << "x";
        available = 0, init_answer = (unsigned)NVSDK_NGX_Result_FAIL_FeatureNotFound;
        return line();
    };
    const std::string runtime = kRuntime;
    for (const char* more : {".bak", ".old", ".310.bak", "x"}) need(more, only(runtime + more, false), files);
    need("a folder", only(runtime, true), files);
    need("the runtime's own name", only(runtime, false), start);
#ifdef _WIN32
    need("the name in capitals", only("NVNGX_DLSS.DLL", false), start);
    need("Windows: a version after it", only(runtime + ".310", false), files);
#else
    need("a version", only(runtime + ".310.9.16", false), start);
    need("one number", only(runtime + ".1", false), start);
    for (const char* more : {".", ".310.", "..1"}) need(more, only(runtime + more, false), files);
#endif
    if (!bad) puts("why DLSS does not run: each answer of NGX's has its own line");
    return bad != 0;
}
"""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cxx", default="g++")
    a = ap.parse_args()
    dlss = (VK / "vk_dlss.cpp").read_text(encoding="utf-8")
    enum = between((VK / "vk_dlss.h").read_text(encoding="utf-8"), "enum DlssWhy {", "DlssWhy dlss_why();")
    text = block((VK / "vk_menu.cpp").read_text(encoding="utf-8"), "const char* dlss_why_text(int why) {")
    init = block(dlss, "bool ngx_init_locked() {")
    # (what ngx_init_locked calls of its own file, when it has it)
    helper = "bool runtime_there(const std::vector<fs::path>& dirs"
    if helper in dlss:
        init = block(dlss, helper) + "\n" + init
    with tempfile.TemporaryDirectory(prefix="dlss-why-") as tmp:
        src, exe = Path(tmp) / "why.cpp", Path(tmp) / "why.exe"
        src.write_text(HEAD.replace("@ENUM@", enum).replace("@INIT@", init).replace("@TEXT@", text) + MAIN, encoding="utf-8")
        # (one image, -static on Windows: the compiler's own runtime is not beside the test)
        cmd = [a.cxx, "-std=c++20", "-O0", "-w", "-I", str(VK), str(src), "-o", str(exe)]
        subprocess.run(cmd + (["-static"] if sys.platform == "win32" else []), check=True)
        game = Path(tmp) / "game"
        game.mkdir()
        return subprocess.run([str(exe), str(game)]).returncode


if __name__ == "__main__":
    sys.exit(main())
