"""Game-free checks for continuous base FPS cap (30..240) in host/nn_vi.c and gpu/vk/fps_stats.h."""
import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cc", "{cc}", "--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tests"))
from srccut import block  # noqa: E402

C_FIXTURE = r'''
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

enum { FPS_UNCAPPED = 1000 };
static int present_interval = 1;
static int mock_fps_cap = 60;
static int mock_game_speed = 1;
static int env_on(const char *k) { (void)k; return 0; }
#define HOS_SETTING(field, def) (mock_game_speed)
typedef struct Ctx Ctx;
static void fps_refresh(void) {}
static int fps_max(void) { return mock_fps_cap; }

__FPS_OF__
__NATIVE_INTERVAL__

int main(void) {
    int caps[] = {30, 40, 45, 48, 50, 55, 60, 72, 90, 120, 144, 165, 240, 1000};
    for (int i = 0; i < (int)(sizeof caps / sizeof caps[0]); i++) {
        int got = fps_of(caps[i]);
        if (got != caps[i]) {
            fprintf(stderr, "FAIL: fps_of(%d) = %d, want %d\n", caps[i], got, caps[i]);
            return 1;
        }
    }
    if (fps_of(0) != 60 || fps_of(29) != 60 || fps_of(1500) != FPS_UNCAPPED) {
        fprintf(stderr, "FAIL: fps_of boundary clamp\n");
        return 1;
    }
    mock_game_speed = 0; /* Per frame */
    for (int i = 0; i < 4; i++) {
        int sub60[] = {30, 40, 45, 48};
        mock_fps_cap = sub60[i];
        present_interval = 0;
        hos_vi_native_interval(NULL, 2);
        if (present_interval != 1) {
            fprintf(stderr, "FAIL: sub-60 cap %d gave present_interval=%d (want 1)\n", sub60[i], present_interval);
            return 1;
        }
    }
    mock_fps_cap = 60;
    hos_vi_native_interval(NULL, 2);
    if (present_interval != 2) {
        fprintf(stderr, "FAIL: 60 cap Per-frame gave present_interval=%d (want 2)\n", present_interval);
        return 1;
    }
    printf("PASS: host/nn_vi.c continuous fps_of + sub-60 present_interval\n");
    return 0;
}
'''

CPP_FIXTURE = r'''
#include <algorithm>
#include <cstdio>

__CAP_RATE__

int main() {
    if (cap_rate(-2) != 45 || cap_rate(-1) != 30 || cap_rate(0) != 60 || cap_rate(6) != 0) {
        std::fprintf(stderr, "FAIL: preset cap_rate\n");
        return 1;
    }
    if (cap_rate(8) != 40 || cap_rate(9) != 48 || cap_rate(10) != 50 || cap_rate(11) != 72 ||
        cap_rate(12) != 80 || cap_rate(13) != 100 || cap_rate(14) != 180 || cap_rate(15) != 60) {
        std::fprintf(stderr, "FAIL: divisor preset cap_rate(8..14)\n");
        return 1;
    }
    if (cap_rate(7, 0, 40) != 40 || cap_rate(7, 0, 48) != 48 || cap_rate(7, 0, 72) != 72 || cap_rate(7, 0, 73) != 73) {
        std::fprintf(stderr, "FAIL: custom cap_rate(7, 0, N)\n");
        return 1;
    }
    if (cap_rate(0, 45) != 45 || cap_rate(0, 48) != 48 || cap_rate(0, 1000) != 0) {
        std::fprintf(stderr, "FAIL: HOS_FPS_MAX env_max in cap_rate\n");
        return 1;
    }
    std::printf("PASS: gpu/vk/fps_stats.h cap_rate custom + env_max\n");
    return 0;
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default="cc")
    p.add_argument("--cxx", default="c++")
    a = p.parse_args()

    nn_vi = (ROOT / "host" / "nn_vi.c").read_text(encoding="utf-8")
    fps_of_src = block(nn_vi, "static int fps_of(")
    native_int_src = block(nn_vi, "int hos_vi_native_interval(")
    c_src = C_FIXTURE.replace("__FPS_OF__", fps_of_src).replace("__NATIVE_INTERVAL__", native_int_src)

    fps_stats = (ROOT / "gpu" / "vk" / "fps_stats.h").read_text(encoding="utf-8")
    cap_rate_src = block(fps_stats, "inline int cap_rate(")
    cpp_src = CPP_FIXTURE.replace("__CAP_RATE__", cap_rate_src)

    with tempfile.TemporaryDirectory() as td:
        td_path = Path(td)
        c_file = td_path / "nn_vi_test.c"
        c_exe = td_path / "nn_vi_test.exe"
        c_file.write_text(c_src, encoding="utf-8")
        subprocess.run([a.cc, "-x", "c", "-O2", "-Wall", "-Wextra", str(c_file), "-o", str(c_exe)], check=True)
        subprocess.run([str(c_exe)], check=True)

        cpp_file = td_path / "fps_stats_test.cpp"
        cpp_exe = td_path / "fps_stats_test.exe"
        cpp_file.write_text(cpp_src, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-O2", "-Wall", "-Wextra", str(cpp_file), "-o", str(cpp_exe)], check=True)
        subprocess.run([str(cpp_exe)], check=True)


if __name__ == "__main__":
    main()
