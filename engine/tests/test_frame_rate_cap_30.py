"""Run the production cap selection and native interval with fake options; no game or OS sleeps."""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile
sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/area_settings.py: python -I leaves this folder off the path)
from area_settings import HOS_SETTING_C, setting   # noqa: E402

RUN_ALL_ARGS = ["--cc", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]

def block(text, marker):
    start = text.index(marker)
    at = text.index("{", start) + 1
    depth = 1
    while depth:
        depth += (text[at] == "{") - (text[at] == "}")
        at += 1
    return text[start:at]

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cc", default="clang")
    args = parser.parse_args()
    vi = (ROOT / "host/nn_vi.c").read_text(encoding="utf-8")
    selection = vi[vi.index("enum { FPS_UNCAPPED"):]
    selection = selection[:selection.index(block(vi, "static int fps_max(void) {")) + len(block(vi, "static int fps_max(void) {"))]
    interval = block(vi, "int hos_vi_native_interval(")
    fixture = r'''
#include <assert.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
typedef void Ctx;
static int chosen, env_reads, movie_reads, ini_reads, per_frame = 1;
static int64_t now = 1000000000LL;
int64_t hos_now_ns(void) { return now; }
static const char *override, *movie_override;
static char *fake_getenv(const char *name) {
    if (!strcmp(name, "HOS_FPS_MAX")) { ++env_reads; return (char *)override; }
    if (!strcmp(name, "HOS_MOVIE_PACE")) { ++movie_reads; return (char *)movie_override; }
    return NULL;
}
#define getenv fake_getenv
#include "ENV_ON_H"   /* (env_on_or, the switches' rule, reading through the fake) */
#define hos_log(...) ((void)0)
int setting_value(const char *field, int other) {
    return !strcmp(field, "frame_rate_cap") ? chosen : !strcmp(field, "game_speed") ? !per_frame : other;
}
HOS_SETTING_H
#undef HOS_SETTING_START   /* (the start's Game frame rate cap: the chosen one, each read counted) */
static int start_read(const char *key, int other) { ++ini_reads; return !strcmp(key, "frame_rate_cap") ? chosen : other; }
#define HOS_SETTING_START(field, otherwise) start_read(#field, otherwise)
static int64_t movie_seen;   /* (game/game.h game_movie_seen_ns: a movie player's last update, the game side's) */
int64_t game_movie_seen_ns(void) { return movie_seen; }
SELECTION
static int present_interval;
INTERVAL
int main(int argc, char **argv) {
    assert(argc == 5);
    movie_override = strcmp(argv[4], "unset") ? argv[4] : NULL;
    chosen = atoi(argv[1]);
    override = strcmp(argv[2], "unset") ? argv[2] : NULL;
    const int expected = atoi(argv[3]);
    for (int i = 0; i < 10000; ++i) fps_refresh();
    assert(fps_max() == expected && env_reads == 1 && ini_reads == 2);
    assert(hos_vi_native_interval(NULL, 2) == 2);
    assert(present_interval == (expected < 60 ? 1 : 2));   /* (30 and 45: their own display period, #1585) */
    if (expected == 30) assert(1000000000LL / fps_max() * present_interval == 33333333LL);
    if (!override) {
        chosen = 0; fps_refresh(); assert(fps_max() == 60);
        chosen = -1; fps_refresh(); assert(fps_max() == 30);
    } else {
        chosen = 6; fps_refresh(); assert(fps_max() == expected);
    }
    /* Movies must not defeat an explicit 30 cap. The upstream 60-only assist
       still boosts to 240 and expires, with no extra environment/ini reads. */
    movie_seen = now;
    if (!override) chosen = -1;
    fps_refresh();
    const int row = override ? expected : 30;
    assert(fps_max() == (row == 60 && !movie_override ? FPS_MOVIE : row));
    if (!override) {
        chosen = 0; fps_refresh(); assert(fps_max() == (!movie_override ? FPS_MOVIE : 60));
        chosen = -1; fps_refresh(); assert(fps_max() == 30);
        assert(hos_vi_native_interval(NULL, 2) == 2 && present_interval == 1);
        chosen = 0; now += MOVIE_STALE_NS + 1; fps_refresh(); assert(fps_max() == 60);
        chosen = -1; fps_refresh(); assert(fps_max() == 30);
    }
    assert(env_reads == 1 && ini_reads == 2 && movie_reads == 1);
}
'''.replace("ENV_ON_H", (ROOT / "gpu/vk/compat/claysong_env.h").as_posix()).replace("SELECTION", selection).replace("INTERVAL", interval).replace("HOS_SETTING_H", HOS_SETTING_C)
    with tempfile.TemporaryDirectory(prefix="cap-30-") as tmp:
        source = Path(tmp) / "fixture.c"
        exe = Path(tmp) / "fixture.exe"
        source.write_text(fixture, encoding="utf-8")
        subprocess.run([args.cc, "-x", "c", "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", str(source), "-o", str(exe)],
                       check=True)
        for cap, env, expected in [(-1,"unset",30), (0,"30",30), (6,"30",30), (-1,"60",60),
                                    (-1,"120",120), (-1,"1000",1000), (-1,"0",60), (-1,"invalid",60),
                                    (7,"unset",45), (8,"unset",40), (9,"unset",48), (10,"unset",50),
                                    (11,"unset",72), (12,"unset",80), (13,"unset",100), (14,"unset",180),
                                    (15,"unset",60), (-3,"unset",60), (-2,"unset",45), (-2,"45",45), (0,"45",45)]:
            for movie in ("unset", "0"):
                subprocess.run([str(exe), str(cap), env, str(expected), movie], check=True)
    # (#2434: the game owns the row; its file's values are the C's: -2 is 45 (#1585), -1 is 30, 0 is 60 (the default),
    # 6 is Uncapped, 7 is Custom, 8..14 are divisor presets 40/48/50/72/80/100/180 (#1079))
    cap = setting("frame_rate_cap")
    assert cap and cap.get("first") == -2 and cap.get("default") == 2 and cap["options"][:2] == ["45", "30"], cap
    assert cap["options"][2].startswith("60") and cap["options"][8] == "Uncapped" and cap["options"][9] == "Custom", cap
    assert cap["options"][10:] == ["40", "48", "50", "72", "80", "100", "180"] and len(cap["options"]) == 17, cap
    assert "host" in cap.get("abi", []), "the host cannot read frame_rate_cap from the game's snapshot"
    custom = setting("frame_rate_cap_custom")
    assert custom and custom.get("shownIf") == "frame_rate_cap" and custom.get("shownIn") == [cap["options"].index("Custom")], custom
    assert custom.get("step") == 1, custom
    assert "host" in custom.get("abi", []), "the host cannot read frame_rate_cap_custom from the game's snapshot"
    replay = (ROOT / "gpu/vk/vk_replay.cpp").read_text(encoding="utf-8")
    assert "next30" not in replay, "the 30 cap must not add a renderer limiter"
    assert 'opts.fps_cap == -1 && !std::getenv("HOS_FPS_MAX")' not in replay
    print("PASS: single host 30 FPS period, live changes, env precedence/read-once, Per frame interval, 60-only movie boost/expiry, explicit 30 during movies and no renderer limiter")

if __name__ == "__main__":
    main()
