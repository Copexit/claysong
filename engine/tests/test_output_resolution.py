"""Exercise the host and menu's docked output sizes without a game dump: output_res as a size, the numbers saved before, a size
of the player's own, the Aspect ratio row's shapes and what the menu saves. (#2434 f: the choices' texts, "(native)",
"(reduced)", "(monitor's)", are settings-host's, settings_host::tests::a_choices_list_and_its_texts_are_this_pcs; the sizes
and the choices behind them are the renderer's output engine, run here.) The screen's display modes are none here, so the
menu offers the sizes it offered before them (vk_menu.cpp outputs): 0 the game's own, 1 1920x1080, 2 2560x1440, 3 3840x2160,
4 5120x1440, 5 5120x2880, 6 the player's own."""
import argparse
import os
import subprocess
import tempfile
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from menu_model_fixture import output_engine  # noqa: E402


RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]

# (env_on, the switches' rule, before the code cut out of the sources: gpu/vk/compat/claysong_env.h)
ENV_ON_H = str(Path(__file__).resolve().parents[1] / "gpu" / "vk" / "compat" / "claysong_env.h")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()

    host = (ROOT / "host/nn_applet.c").read_text(encoding="utf-8")
    menu = (ROOT / "gpu" / "vk" / "vk_menu.cpp").read_text(encoding="utf-8")
    fixture = r'''
#define _CRT_SECURE_NO_WARNINGS
#include <algorithm>
#include <cassert>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iterator>

using DWORD = unsigned long;
constexpr int MAX_PATH = 260;
DWORD hos_game_path_a(char *path, int size) { return snprintf(path, size, "./claysong.exe"); }
const char *hos_options_file() { return "./longshot_options.ini"; }   // (host/options_path.c: the user folder's)
// (the game's lines, host/options_path.h hos_options_line: the run's value, TEST_RUN_OUTPUT_RES here as LONGSHOT_SET's in the
// game, over the file's)
static int hos_options_line(const char *key, char *out, size_t cap) {
    const size_t len = strlen(key);
    if (!strcmp(key, "output_res") && getenv("TEST_RUN_OUTPUT_RES")) return snprintf(out, cap, "%s", getenv("TEST_RUN_OUTPUT_RES")), 1;
    FILE *f = fopen(hos_options_file(), "r");
    if (!f) return 0;
    char line[80];
    int found = 0;
    while (fgets(line, sizeof line, f))
        if (!strncmp(line, key, len) && line[len] == '=') {
            snprintf(out, cap, "%s", line + len + 1);
            out[strcspn(out, "\r\n")] = 0;
            found = 1;
        }
    fclose(f);
    return found;
}
// (the start's snapshot, host/game_settings.h HOS_SETTING_START: here the options file's line, as the game read it)
static int start_int(const char *key, int otherwise) {
    char t[80];
    return hos_options_line(key, t, sizeof t) ? atoi(t) : otherwise;
}
#define HOS_SETTING_START(field, otherwise) start_int(#field, otherwise)
void hos_log(const char *, ...) {}
// (the main screen at boot, for an options file with no output_res=: none known here, so the game's 2560x1440)
constexpr int SM_CXSCREEN = 0, SM_CYSCREEN = 1;
int GetSystemMetrics(int) { return 0; }
volatile uint64_t hos_wide_out = 0;   // (host/hos_main.c: the widescreen picture, 0 = none; nn_applet.c reads it)
struct { int output_res, ultrawide; } opts;
struct LsSettings { int handheld_profile; } start_settings;   // (the start's snapshot: the handheld profile, a restart's)
const LsSettings& settings_start() { return start_settings; }
#include "host/hos_wide_size.h"
#include "host/shadow_res.h"
#include <stdlib.h>
#include <string.h>
extern "C" {
/* (the Shadows mod's answers, game/crates/longshot-game's game_shadow_res_*, whose own test checks these sizes) */
int game_shadow_res_switch(const char *t) { return !t || !*t ? 0 : !strcmp(t, "0") ? -1 : atoi(t); }
uint32_t game_shadow_res_wide(uint32_t w, uint32_t h) {
    static const uint32_t k[][3] = {{3440, 1440, 4512}, {5120, 1440, 5120}, {7680, 2160, 5120}, {5120, 2160, 4496},
                                    {7680, 1440, 5120}, {3840, 1080, 5120}};
    for (unsigned i = 0; i < sizeof k / sizeof *k; i++) if (k[i][0] == w && k[i][1] == h) return k[i][2];
    return 4096;   /* (16:9 and narrower) */
}
}
// (the main screen tx_output_res shapes its sizes for: none unless a check sets one)
static uint32_t screen_w = 0, screen_h = 0;
bool screen_size(uint32_t* w, uint32_t* h) { return screen_w ? (*w = screen_w, *h = screen_h, true) : false; }
// (the host's screen, whose shape ultrawide=1 gives a 16:9 size: the same one unless a check sets another)
static uint32_t host_w = 0, host_h = 0;
bool host_screen_size(uint32_t* w, uint32_t* h) {
    return host_w ? (*w = host_w, *h = host_h, true) : screen_size(w, h);
}
namespace mkwvk {
int up_now = 0;   // (the Upscaler shown: 0 the game's own, 1 DLSS, 2 DLAA)
int upscaler() { return up_now; }
}
#include "gpu/vk/upscaler_rows.h"
#include "gpu/vk/display_modes.h"
using namespace mkwvk;
namespace ur = upscaler_rows;
// (the screen's display modes: none, so the sizes offered before them)
std::vector<display_modes::Size> screen_modes() { return {}; }
''' + host[host.index("/* (claysong) The Output resolution's line as the run has it"):host.index("HLE(_ZN2nn2oe16GetOperationModeEv)")] + \
        output_engine(ROOT, "\n/// The Aspect ratio's values for the capabilities") + r'''
int main(int argc, char **argv) {
    assert(argc == 7);
    const int mode = atoi(argv[1]), pool = atoi(argv[5]);   // (mode: the menu's choice, 6 the player's own size)
    const unsigned w = atoi(argv[2]), h = atoi(argv[3]);
    assert(output_mode() == (mode != 0));
    assert(hos_output_size(0) == w && hos_output_size(1) == h);
    // (512 MB at least, 900 MB at most above 4K: nn_applet.c; and room for Highest's 4096 sun shadows, 84 MB, within 900 MB:
    // issue 2274, host/shadow_res.h)
    const bool sixteen = !getenv("HOS_SHADOW_RES") && !getenv("HOS_RT_POOL_MB") && pool + 84 <= 900;
    assert(hos_rt_pool_size(305ull << 20) == ((uint64_t)(sixteen ? pool + 84 : pool) << 20));
    if (w == 5120 && h == 1440 && !getenv("HOS_SHADOW_RES") && !getenv("HOS_RT_POOL_MB")) {   // (issue 2274: room for the sun's larger map, host/shadow_res.h; pictures of no more pixels than the output's, the same pool under them)
        assert(hos_shadow_res_granted == (sixteen ? 4096u : 0u));   // (a 16:9 picture: 4096)
        hos_wide_out = (uint64_t)1440 << 32 | 5120;   // (a 32:9 picture: 5120, 192 MB more, where the pool stays within 900 MB)
        const bool room = pool + 192 <= 900;
        assert(hos_rt_pool_size(305ull << 20) == ((uint64_t)(room ? pool + 192 : pool) << 20) && hos_shadow_res_granted == (room ? 5120u : 0u));
        hos_wide_out = (uint64_t)1440 << 32 | 3440;   // (21:9: 4512, 125 MB more)
        assert(hos_rt_pool_size(305ull << 20) == ((uint64_t)(pool + 125 <= 900 ? pool + 125 : pool) << 20));
        hos_wide_out = 0;
        assert(hos_rt_pool_size(305ull << 20) == ((uint64_t)(sixteen ? pool + 84 : pool) << 20));
    }
    // (the menu reads the same text: the game's, the run's over the player's)
    char text[80] = "";
    if (!ini_text("output_res", text, sizeof text)) {   // (none chosen: the default, as vk_menu.cpp menu_init takes it)
        uint32_t dw = 0, dh = 0;
        hos_output_default(0, 0, &dw, &dh);
        snprintf(text, sizeof text, "%ux%u", dw, dh);
    }
    start_settings.handheld_profile = handheld();
    opts.output_res = start_settings.handheld_profile ? 0 : parse_output(text);
    if (!start_settings.handheld_profile) assert(opts.output_res == mode);
    assert(custom_index() == 6);
    assert(output_choice(-1) == 0 && output_choice(5) == 5 && output_choice(7) == 0);
    assert(output_choice(6) == (custom_output.w ? 6 : 0));
    if (!custom_output.w) {
        // (the Aspect ratio row: 16:9 and 32:9)
        const std::vector<display_modes::Shape> shapes = output_shapes();
        assert(shapes.size() == 2 && shapes[0].name == "16:9" && shapes[1].name == "32:9");
        // (the Aspect ratio row: the shapes of the sizes offered, narrowest first, 16:9 and 32:9 here; the screen not known, so
        // none is the monitor's and Monitor's shape is a value of its own after them, as on main: 16:9 sizes, ultrawide=1)
        assert(aspect_shape(0) == "16:9" && aspect_shape(1) == "32:9" && aspect_index("32:9") == 1 && aspect_index("21:9") == 0);
        assert(monitor_shape().empty() && aspect_monitor_value() == 2 && aspect_last() == 2 && aspect_shape(2) == "16:9");
        assert(aspect_is_monitors(2) && !aspect_is_monitors(0) && !aspect_is_monitors(1));
        // (a size of its own shape is that shape; a 16:9 one is 16:9, or the monitor's shape where ultrawide= follows it)
        assert(aspect_of_choice(4, 0) == 1 && aspect_of_choice(4, 1) == 1 && aspect_of_choice(1, 0) == 0 &&
               aspect_of_choice(1, 1) == 2 && aspect_of_choice(0, 1) == 2);
        const int was = opts.output_res, was_aspect = opts.ultrawide;
        opts.output_res = 4;
        screen_w = 2560, screen_h = 1440;   // (a 16:9 screen: 16:9 is the monitor's, at the screen's own size; no value of its own)
        assert(monitor_shape() == "16:9" && aspect_monitor_value() == -1 && aspect_last() == 1);
        assert(aspect_is_monitors(0) && !aspect_is_monitors(1));
        assert(aspect_of_choice(1, 1) == 0);
        screen_w = 5120, screen_h = 1440;   // (a 32:9 screen: 32:9 is the monitor's, and a 16:9 size following it is 32:9)
        assert(aspect_of_choice(1, 1) == 1 && aspect_of_choice(1, 0) == 0);
        screen_w = 3440, screen_h = 1440;   // (a 21:9 screen whose shape is not offered here: Monitor's shape as a value)
        assert(monitor_shape().empty() && aspect_monitor_value() == 2 && aspect_of_choice(1, 1) == 2);
        // (the window on a 16:9 monitor, the host's (primary) screen 32:9: the mark is the window's monitor's, the saved
        // ultrawide= the host's shape, so the next start draws the shape picked)
        screen_w = 2560, screen_h = 1440, host_w = 5120, host_h = 1440;
        assert(host_shape() == "32:9" && !aspect_follows_host(0) && aspect_follows_host(1));
        assert(aspect_of_choice(1, 1) == 1 && aspect_of_choice(1, 0) == 0);   // (a 16:9 size with ultrawide=1: the host's 32:9)
        opts.ultrawide = 1;   // (a 16:9 size at the host's 32:9: widened to it; not the window's screen's own size)
        opts.ultrawide = 0;
        host_w = host_h = 0;
        // (a screen's sizes found while running come after the player's own: the numbers before keep their sizes)
        output_extras.push_back({3440, 1440});
        assert(last_choice() == custom_index() + 1 && output_choice(custom_index() + 1) == custom_index() + 1);
        assert(output_at(custom_index() + 1).w == 3440 && output_at(2).w == 2560 && output_choice_of(3440, 1440) == custom_index() + 1);
        assert(output_ids().back() == custom_index() + 1 && aspect_index("21:9") == 1 && aspect_shape(2) == "32:9");
        screen_w = 3440, screen_h = 1440;   // (the window moved to that 21:9 screen: marked, and picked at its own size)
        output_extras.clear();
        screen_w = screen_h = host_w = host_h = 0;
        opts.output_res = was, opts.ultrawide = was_aspect;
    } else {   // (the player's own: its shape listed, and chosen with it)
        bool listed = false;
        for (const auto& shape : output_shapes()) listed |= shape.name == display_modes::ratio_name(size_of(custom_output));
        assert(listed);
    }
    // (what the menu saves: the size, which both sides read back as the same choice)
    const Out o = output_at(opts.output_res);
    char saved[32];
    snprintf(saved, sizeof saved, "%ux%u", o.w, o.h);
    assert(strcmp(saved, argv[6]) == 0);
    uint32_t sw = 0, sh = 0;
    assert(hos_output_parse(saved, &sw, &sh) == (opts.output_res != 0));
    if (opts.output_res) assert(sw == o.w && sh == o.h);
    assert(parse_output(saved) == opts.output_res);
    unsigned scene_w, scene_h;
    game_size(1.0f, scene_w, scene_h);
    assert(scene_w == (start_settings.handheld_profile ? 1536 : mode ? w : 2048));   // (7680x1440 too: 5120x2160's pixels, the most a wide picture takes)
    assert(scene_h == (start_settings.handheld_profile ? 864 : mode ? h : 1152));
    if (mode == 1) {   // (DLSS at 1080p: its modes' render sizes, each a twelfth of the output, exact; DLAA the full size)
        up_now = ur::DLSS;
        // (each stop with its render size)
        const unsigned want[][3] = {{3, 1280, 720}, {5, 1120, 630}, {4, 960, 540}, {6, 640, 360}};
        for (const auto& m : want) {
            game_size(ur::percent(m[0]) / 100.0f, scene_w, scene_h);
            assert(scene_w == m[1] && scene_h == m[2] && scene_w * 1080 == scene_h * 1920);
        }
        up_now = ur::DLAA;
        up_now = ur::GAME;
    }
    if (mode == 3 && !start_settings.handheld_profile) {   // (a 16:9 size at the monitor's own shape: that shape at its height, the screen's own size named)
        screen_w = 5120, screen_h = 1440, opts.ultrawide = aspect_index("32:9");   // (a 32:9 monitor, 32:9 chosen)
        assert(aspect_is_monitors(opts.ultrawide));
        opts.ultrawide = aspect_index("16:9");   // (16:9 on that monitor: the outputs as they are)
        screen_w = 3840, screen_h = 2160;   // (a 16:9 monitor: 16:9 is its own, native named)
        assert(aspect_is_monitors(opts.ultrawide));
        screen_w = 2560, screen_h = 1440;
        screen_w = screen_h = 0, opts.ultrawide = 0;
    }
    if (custom_output.w == 1360 && custom_output.h == 768) {   // (a 1366x768 screen: 1360x768, each side down to 8, is its own)
        screen_w = 1366, screen_h = 768;
        screen_w = screen_h = 0;
    }
}
'''
    # (saved, handheld, the run's output_res (LONGSHOT_SET), the menu's choice, the size, its label, the pool for 305 MB, what the menu saves)
    cases = (
        ("0", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (the numbers saved before)
        ("1", 0, None, 2, 2560, 1440, "2560x1440", 512, "2560x1440"),
        ("2", 0, None, 3, 3840, 2160, "3840x2160", 687, "3840x2160"),
        ("3", 0, None, 1, 1920, 1080, "1920x1080", 512, "1920x1080"),
        ("4", 0, None, 4, 5120, 1440, "5120x1440", 610, "5120x1440"),
        ("5", 0, None, 5, 5120, 2880, "5120x2880", 900, "5120x2880"),   # (#1670's 5K)
        ("6", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),
        ("1", 0, "3", 1, 1920, 1080, "1920x1080", 512, "1920x1080"),
        ("3", 1, "3", 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (handheld: the game's own)
        ("4", 1, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),
        ("2048x1152", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (sizes)
        ("1920x1080", 0, None, 1, 1920, 1080, "1920x1080", 512, "1920x1080"),
        ("3840x2160", 0, None, 3, 3840, 2160, "3840x2160", 687, "3840x2160"),
        ("5120X1440", 0, None, 4, 5120, 1440, "5120x1440", 610, "5120x1440"),
        ("5120x2880", 0, None, 5, 5120, 2880, "5120x2880", 900, "5120x2880"),
        ("3440x1440", 0, None, 6, 3440, 1440, "3440x1440", 512, "3440x1440"),   # (the player's own)
        ("1366x768", 0, None, 6, 1360, 768, "1360x768", 512, "1360x768"),   # (a multiple of 8, rounded down)
        ("5120x2160", 0, None, 6, 5120, 2160, "5120x2160", 900, "5120x2160"),   # (between the two 5120s)
        ("0", 0, "5120x2880", 5, 5120, 2880, "5120x2880", 900, "5120x2880"),
        ("2560x1080", 0, None, 6, 2560, 1080, "2560x1080", 512, "2560x1080"),   # (2560 wide, not 1440 high)
        ("2560x1600", 0, None, 6, 2560, 1600, "2560x1600", 512, "2560x1600"),
        ("320x200", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (out of range: the game's own)
        ("9999x9999", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),
        ("7680x4320", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (more than 7680x2160's pixels)
        ("6144x2560", 0, None, 6, 6144, 2560, "6144x2560", 900, "6144x2560"),   # (under 7680x2160's pixels)
        ("7680x2160", 0, None, 6, 7680, 2160, "7680x2160", 900, "7680x2160"),   # (32:9 native: kept, pool at 900 MB)
        ("640x4320", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (narrower than 5:4)
        ("5760x1080", 0, None, 6, 5760, 1080, "5760x1080", 515, "5760x1080"),
        ("7680x1440", 0, None, 6, 7680, 1440, "7680x1440", 900, "7680x1440"),   # (5120x2160's pixels: full size)
        ("7688x1440", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (wider than 48:9)
        ("3840 x 2160", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (not a size)
        ("abc", 0, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),
        ("5120x2880", 1, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),
        (None, 0, None, 2, 2560, 1440, "2560x1440", 512, "2560x1440"),   # (none chosen, a new install: the game's 2560x1440)
        (None, 1, None, 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (handheld: its own, as before)
        (None, 0, "2048x1152", 0, 2560, 1440, "2048x1152 (reduced)", 512, "2048x1152"),   # (the reduced size, asked for)
    )
    # (none chosen, a new install: the game's 2560x1440, or the screen's own size where that has fewer pixels, host and menu alike)
    # (the renderer reports the size hos_output_default gives as a fact, menu_capabilities' boot_output_w/h, and the game
    # keeps it as output_res= when none chose one: settings_now.rs output_fact)
    for need, where, text in (("hos_output_default(", "host/nn_applet.c output_mode", host[host.index("static int output_mode(void)"):]),
                              ("hos_output_default(sw, sh, &out->boot_output_w, &out->boot_output_h)", "vk_menu.cpp menu_capabilities",
                               menu[menu.index("int menu_capabilities(LsCapabilities* out) {"):])):
        if need not in text[:text.index("\n}\n")]:
            raise SystemExit(where + ": an Output resolution none chose does not follow hos_output_default")
    rules = (ROOT / "game/crates/longshot-game/src/settings_now.rs").read_text(encoding="utf-8")
    fact = rules[rules.index("fn output_fact("):]
    fact = fact[:fact.index("\n    }\n")]
    if "caps.boot_output_w" not in fact or 'self.put("output_res"' not in fact or "!chosen" not in fact:
        raise SystemExit("settings_now.rs output_fact: an Output resolution none chose is not the renderer's boot size")
    rule = r'''
#include <cassert>
#include <cstdio>
#include "host/hos_wide_size.h"
#include "host/shadow_res.h"
int main() {
    uint32_t w = 1, h = 1;
    const auto is = [&](uint32_t sw, uint32_t sh, uint32_t ew, uint32_t eh) {
        hos_output_default(sw, sh, &w, &h);
        return w == ew && h == eh;
    };
    assert(is(1280, 800, 1280, 800));     // (a Steam Deck)
    assert(is(1920, 1080, 1920, 1080));   // (1080p: fewer pixels than 2560x1440)
    assert(is(1366, 768, 1360, 768));     // (a multiple of 8)
    assert(is(1920, 1200, 1920, 1200));   // (16:10 at 1200)
    assert(is(2560, 1080, 2560, 1080));   // (21:9 at 1080: fewer pixels still)
    assert(is(2048, 1152, 2048, 1152));   // (which both sides read as the game's own reduced size: output_mode, output_choice_of)
    assert(is(2560, 1440, 2560, 1440));   // (the game's picture)
    assert(is(3840, 2160, 2560, 1440));   // (larger: the game's picture, not the screen's)
    assert(is(3440, 1440, 2560, 1440));   // (21:9 at 1440: more pixels; the Aspect ratio widens the game's)
    assert(is(0, 0, 2560, 1440));         // (not known)
    assert(is(800, 1280, 2560, 1440));    // (portrait: no size the game takes)
    std::printf("the Output resolution none chose: the game's 2560x1440, the screen's below it\n");
}
'''
    with tempfile.TemporaryDirectory(prefix="output-default-") as tmp:
        source, exe = Path(tmp) / "rule.cpp", Path(tmp) / "rule.exe"
        source.write_text(rule, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++17", "-include", ENV_ON_H, "-I", str(ROOT), str(source), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)
    with tempfile.TemporaryDirectory(prefix="output-resolution-") as tmp:
        work = Path(tmp)
        source, exe = work / "fixture.cpp", work / "fixture.exe"
        source.write_text(fixture, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++17", "-include", ENV_ON_H, "-I", str(ROOT), str(source), "-o", str(exe)], check=True)
        for saved, handheld, override, mode, w, h, label, pool, writes in cases:
            (work / "longshot_options.ini").write_text(   # (saved None: no output_res= line, a new install)
                ("" if saved is None else f"output_res={saved}\n") + f"handheld_profile={handheld}\n", encoding="ascii")
            env = os.environ.copy()
            for key in ("TEST_RUN_OUTPUT_RES", "HOS_HANDHELD", "HOS_RT_POOL_MB", "HOS_SHADOW_RES"):
                env.pop(key, None)
            if override is not None:
                env["TEST_RUN_OUTPUT_RES"] = override
            subprocess.run([str(exe), str(mode), str(w), str(h), label, str(pool), writes], cwd=work, env=env, check=True)
    print("PASS: output sizes and the numbers saved before, sizes of the player's own, menu order, what the menu saves, 1080p "
          "override, handheld, render-target budgets and DLSS sizes at 1080p")


if __name__ == "__main__":
    main()
