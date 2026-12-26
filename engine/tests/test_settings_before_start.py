"""The renderer has the game's settings before anything in mkwvk_init reads them, game-free: load_global's
dlssg_load (DLSS FG through Streamline) and create_device read settings_start() once. With the settings handed over after
mkwvk_init, as host/rx_backend.c once did, they read every setting as 0 and Streamline never started.

  - vk_main.cpp's init_body, up to its load_global, is cut out and run with the real vk_api.h on a host that has settings:
    load_global finds them applied; and on a host that has none yet, it still runs;
  - host/rx_backend.c's table gives the renderer game_settings and game_settings_at_start, on both systems.

    python -I -B tests/test_settings_before_start.py
"""
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import between  # noqa: E402
from vk_host_members import api_version, host_sets, host_table  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
WANTED = [("game_settings", "game_settings"), ("game_settings_at_start", "game_settings_at_start")]

STAND_INS = r'''
#include "vk_api.h"
#include <cstdio>
#include <new>
static const LsSettings* taken_now = nullptr;
static const LsSettings* taken_start = nullptr;
static int seen = -1;   // (what load_global found: 1 the settings, 0 none)
namespace mkwvk {
const MkwVkHost* host;
static MkwVkHost host_storage;
namespace i18n { const char* (*played_language)(void); }
namespace cxx_escape {
struct Hooks { void (*log)(const char*); void (*out_of_memory)(const char*); void (*fatal)(const char*); };
Hooks g_hooks;
}
void new_refused() {}
void fatal_end(const char*) {}
void logf(const char*, ...) {}
int menu_settings_apply(const LsSettings* now, const LsSettings* at_start) {
    if (!now || !at_start) return 0;
    taken_now = now, taken_start = at_start;
    return 1;
}
}
static bool load_global() {
    seen = taken_now && taken_start ? 1 : 0;
    return true;
}
static const char* hos_load_error() { return ""; }
'''

MAIN = r'''
    return nullptr;
}
static LsSettings now_is, start_is;
static const LsSettings* give_now() { return &now_is; }
static const LsSettings* give_start() { return &start_is; }
static const LsSettings* give_none() { return nullptr; }
int main() {
    MkwVkHost h{};
    h.version = MKWVK_API_VERSION;
    h.out_of_memory = nullptr;
#if MKWVK_API_VERSION >= 89
    h.game_settings = give_now, h.game_settings_at_start = give_start;
#endif
    init_body(&h);
    if (seen != 1) return std::puts("load_global ran before the renderer had the game's settings"), 1;
    if (taken_now != &now_is || taken_start != &start_is) return std::puts("not the host's settings"), 1;
    taken_now = taken_start = nullptr, seen = -1;
#if MKWVK_API_VERSION >= 89
    h.game_settings = give_none, h.game_settings_at_start = give_none;
    init_body(&h);
    if (seen != 0) return std::puts("no settings yet: load_global did not run, or had some"), 1;
    h.game_settings = nullptr, h.game_settings_at_start = nullptr, seen = -1;
    init_body(&h);
    if (seen != 0) return std::puts("a host with no settings: load_global did not run, or had some"), 1;
#endif
    return 0;
}
'''


def main():
    failures = []
    main_cpp = (ROOT / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8")
    head = between(main_cpp, "static const MkwVkRenderer* init_body(const MkwVkHost* h) {", "    if (!create_instance()) {")
    cxx = os.environ.get("CXX") or shutil.which("clang++") or shutil.which("g++")
    if not cxx:
        print("SKIP: no C++ compiler")
        return int(os.environ.get("RUN_ALL_SKIP", "0"))
    with tempfile.TemporaryDirectory() as tmp:
        src, exe = Path(tmp) / "t.cpp", Path(tmp) / "t.exe"
        src.write_text(STAND_INS + head + MAIN, encoding="utf-8")
        made = subprocess.run([cxx, "-std=c++20", "-I", str(ROOT / "gpu/vk"), str(src), "-o", str(exe)],
                              capture_output=True, text=True)
        if made.returncode:
            raise SystemExit("init_body's start does not build:\n" + made.stderr[:3000])
        ran = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60)
        if ran.returncode:
            failures.append(ran.stdout.strip() or "the start ended with %d" % ran.returncode)
    api = (ROOT / "gpu/vk/vk_api.h").read_text(encoding="utf-8")
    backend = (ROOT / "host/rx_backend.c").read_text(encoding="utf-8")
    if api_version(api) < 89:
        failures.append("vk_api.h: the host's settings come with version 89")
    for windows in (True, False):
        missing = host_sets(host_table(backend, windows), WANTED)
        if missing:
            failures.append("host/rx_backend.c: vk_host does not give the settings (%s): %s" % ("Windows" if windows else "Linux", missing))
    if failures:
        raise SystemExit("\n".join("FAIL: " + f for f in failures))
    print("PASS: the renderer has the game's settings before load_global and create_device read them")


if __name__ == "__main__":
    sys.exit(main())
