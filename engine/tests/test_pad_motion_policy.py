"""Exercise the actual motion policy when a partial enable cannot be rolled back."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cc", default=os.environ.get("CC") or shutil.which("clang") or "cc")
    args = parser.parse_args()
    src = (ROOT / "host/pad_sdl.c").read_text(encoding="utf-8")
    start = src.index("    for (int i = 0; i < MAX_PADS; i++) {", src.index("static void motion_poll"))
    # (the loop over the pads alone: what follows it, the Deck's own reader and the row's status, is not the policy)
    end = src.index("\n    }\n", start) + len("\n    }\n")
    policy = src[start:end]
    fixture = r'''#include <stdint.h>
#include <stdio.h>
#define MAX_PADS 1
static struct { void *gc; int motion, motion_on, motion_enabled; int64_t motion_retry_ns, used_ns; } pads[1];
static int enabled, fail_gyro, fail_accel_off;
static int hos_sdl_pad_sensor_enable(void *gc, int t, int on) {
    (void)gc;
    if ((t == 2 && on && fail_gyro) || (t == 1 && !on && fail_accel_off)) return 0;
    if (on) enabled |= 1 << (t - 1); else enabled &= ~(1 << (t - 1));
    return 1;
}
static const char *hos_sdl_pad_name(void *gc) { (void)gc; return "pad"; }
static void hos_log(const char *fmt, ...) { (void)fmt; }
static void policy(int64_t now, int want) {
    int pick = -1, any = 0;
''' + policy + r'''
    (void)pick; (void)any;
}
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL: %d\n", __LINE__); return 1; } } while (0)
int main(void) {
    int pad;
    pads[0].gc = &pad; pads[0].motion = 1;
    fail_gyro = fail_accel_off = 1;
    policy(100, 1);
    CHECK(enabled == 1 && pads[0].motion_enabled == 1 && !pads[0].motion_on);
    policy(2000000200LL, 0);
    CHECK(enabled == 1 && pads[0].motion_enabled == 1);
    fail_accel_off = 0;
    policy(4000000300LL, 0);
    CHECK(!enabled && !pads[0].motion_enabled && !pads[0].motion_on);
    fail_gyro = 0;
    policy(4000000400LL, 1);
    CHECK(enabled == 3 && pads[0].motion_enabled == 3 && pads[0].motion_on);
    return 0;
}
'''
    with tempfile.TemporaryDirectory() as directory:
        source = Path(directory) / "motion.c"
        exe = Path(directory) / "motion"
        source.write_text(fixture, encoding="utf-8")
        subprocess.run([args.cc, "-std=c11", "-Wall", "-Werror", "-o", str(exe), str(source)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
