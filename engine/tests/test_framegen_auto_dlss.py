"""Frame generation's Auto by NVIDIA DLSS Frame Generation: the multiplier it runs at, and when it is taken.

Where DLSS-G makes the frames through NGX (dlss_fg_most > 0: an RTX 40 or 50, Frame generation by DLSS FG, a temporal
Upscaler), Auto runs DLSS-G at a fixed multiplier: the highest from 2 to its most + 1 whose frames the display shows at the
game's frame rate cap, cap x M at most the refresh x 1.005 (framegen_rows.h auto_dlss_multiplier; the slack takes a
/1.001 mode, 119.88 Hz, as 120). Where its 2x does not fit (60 fps on a display under 119.88 Hz), the rule gives 1 and
Auto stays the renderer's own. Uncapped: 2x from 120 Hz.

The rule's value is taken once it has held for 2 s (framegen_rows.h auto_settle): a refresh that comes and goes does not
make the sets and the swapchain again each time. At once on choosing Auto, at NGX's first answer, and when DLSS-G stops
making frames. vk_framegen.cpp framegen_auto_dlss_update, the real one, is compiled here with the refresh, the cap,
DLSS-G's most and the clock in the test's hands: it writes auto_dlss_settled, logs each change, gives 0 under NVIDIA
Streamline, and RX_VK_FG_AUTO_DLSS=0 keeps Auto the renderer's own
(framegen_auto_dlss_why: 2, the Frame generation by row's reason; 1 where 2x does not fit). No game or GPU is needed.

Where Auto stays the renderer's own because 2x does not fit (the rule's 1), DLSS-G's feature is kept, not let go: making
it again took 139 to 246 ms on the replay's thread, and letting it go 39 to 69 ms (an RTX 4090, Tracy), a long frame at
each change of the cap (BeanBot's L2 on #2795). do_present's own line that lets it go (vk_replay.cpp, dlss_fg_idle) is
compiled here with vk_framegen.cpp's framegen_auto_dlss_keeps: kept at Auto's 1, let go at Off, at a fixed multiplier
not DLSS-G's, and where DLSS FG makes no frames (the rule's 0). Kept only for Auto's own way back: once Auto has run DLSS-G
(2x and up) since it was chosen, not for a feature a Fixed multiplier made before Auto came at 1 (a 60 Hz display, where
the way back is cap 30 alone). Frame generation Off (the default) and Fixed ask Windows nothing for Auto: the display's
refresh is read only at Auto (display_refresh_mhz asks Windows once a second).

    python -I -B tests/test_framegen_auto_dlss.py [--cxx g++]
"""
import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the test's folder off the path)
from srccut import between, block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]


FIXTURE = r"""
#include <atomic>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include "claysong_env.h"
#include "gpu/vk/framegen_auto.h"
#include "gpu/vk/framegen_rows.h"
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL %d: %s\n", __LINE__, #x); return 1; } } while (0)
namespace mkwvk {
int64_t clock_ns = 1000000000;   // (the test's clock)
int64_t now_ns() { return clock_ns; }
int refresh_mhz = 240000, cap = 60, most = 1, running = 1;
bool streamline = false;
int refresh_reads = 0;   // (display_refresh_mhz asks Windows once a second: only Auto needs it)
int display_refresh_mhz() { refresh_reads++; return refresh_mhz; }
int menu_fps_cap() { return cap; }
int target = 0;   // (the Visual FPS target's choice: framegen_auto.h kTargetStops)
int menu_framegen_target() { return target; }
int dlss_fg_most() { return most; }
int framegen_running() { return running; }
bool dlssg_active() { return streamline; }
std::string logged;   // (the last line logged, cleared by the test)
int lines = 0;
void logf(const char* fmt, ...) {
    char b[256];
    va_list a;
    va_start(a, fmt);
    std::vsnprintf(b, sizeof b, fmt, a);
    va_end(a);
    logged = b, lines++;
}
std::atomic<int> auto_dlss_settled{-1};
/* BACK */
/* OFF */
/* UPDATE */
/* WHY */
/* KEEPS */
}  // namespace mkwvk
using namespace mkwvk;
namespace fgr = mkwvk::framegen_rows;
static int at(long long ms) { clock_ns += ms * 1000000; framegen_auto_dlss_update(); return auto_dlss_settled.load(); }
static bool said(const char* text) { const bool yes = logged.find(text) != std::string::npos; logged.clear(); return yes; }
int main(int argc, char** argv) {
    const bool off = argc > 1 && !std::strcmp(argv[1], "off");   // (RX_VK_FG_AUTO_DLSS=0 for this process)
    // (the rule: refresh mHz, cap, DLSS-G's most -> the multiplier; 0 not DLSS FG's, 1 its 2x does not fit)
    struct Rule { int mhz, cap, most, want; } rules[] = {
        {60000, 30, 1, 2}, {60000, 30, 5, 2}, {59940, 30, 1, 2},          // (30 fps on 60 Hz: 2x)
        {144000, 30, 1, 2}, {144000, 30, 5, 4},
        {60000, 60, 1, 1}, {75000, 60, 5, 1}, {90000, 60, 5, 1}, {100000, 60, 5, 1},   // (2x does not fit)
        {118000, 60, 5, 1}, {119400, 60, 5, 1},                           // (not a /1.001 mode: 1; the slack no wider)
        {119880, 60, 1, 2}, {119880, 60, 5, 2}, {120000, 60, 5, 2},      // (2x from 119.88 Hz)
        {143856, 60, 5, 2}, {144000, 60, 1, 2}, {165000, 60, 5, 2},
        {179820, 60, 1, 2}, {179820, 60, 5, 3}, {180000, 60, 5, 3},      // (3x from 179.82 Hz on an RTX 50)
        {239760, 60, 1, 2}, {239760, 60, 5, 4}, {240000, 60, 5, 4},      // (4x from 239.76 Hz)
        {360000, 60, 1, 2}, {360000, 60, 5, 6}, {480000, 60, 5, 6},      // (no more than its most + 1)
        {240000, 60, 3, 4}, {360000, 60, 3, 4},
        {144000, 90, 5, 1}, {240000, 120, 5, 2}, {240000, 144, 5, 1}, {240000, 240, 5, 1},
        {60000, 0, 1, 1}, {119880, 0, 1, 2}, {144000, 0, 5, 2}, {240000, 0, 5, 2},   // (Uncapped: 2x from 120 Hz)
        {0, 60, 1, 1}, {0, 30, 1, 2}, {-1, 60, 5, 1},                      // (refresh not known: 60 Hz)
        {240000, 60, 0, 0}, {240000, 60, -1, 0}, {0, 0, 0, 0},            // (DLSS FG does not make the frames)
    };
    for (const Rule& r : rules)
        if (fgr::auto_dlss_multiplier(r.mhz, r.cap, r.most) != r.want)
            return std::fprintf(stderr, "FAIL: %d mHz, cap %d, DLSS-G's most %d gave %dx, wanted %d\n", r.mhz, r.cap,
                                r.most, fgr::auto_dlss_multiplier(r.mhz, r.cap, r.most), r.want), 1;
    // (the hold, alone: at once from none and from 0, and to 0; 2 s between two values, again from each new one)
    fgr::AutoSettle s;
    CHECK(fgr::auto_settle(s, 2, 0) == 2);          // (Auto chosen: at once)
    CHECK(fgr::auto_settle(s, 1, 100) == 2);        // (a new value waits)
    CHECK(fgr::auto_settle(s, 1, 2099) == 2);
    CHECK(fgr::auto_settle(s, 1, 2100) == 1);       // (held 2 s: taken)
    CHECK(fgr::auto_settle(s, 2, 3000) == 1);
    CHECK(fgr::auto_settle(s, 1, 4000) == 1);       // (back before it held: nothing waits)
    CHECK(fgr::auto_settle(s, 2, 4500) == 1);       // (its hold starts again)
    CHECK(fgr::auto_settle(s, 3, 6000) == 1);       // (another value: from it)
    CHECK(fgr::auto_settle(s, 3, 7999) == 1);
    CHECK(fgr::auto_settle(s, 3, 8000) == 3);
    CHECK(fgr::auto_settle(s, 0, 8001) == 0);       // (DLSS-G gave up: at once)
    CHECK(fgr::auto_settle(s, 2, 8002) == 2);       // (its first answer again: at once)
    CHECK(fgr::auto_settle(s, -1, 8003) == -1);     // (Auto left: none)
    CHECK(fgr::auto_settle(s, 1, 8004) == 1);       // (and chosen again: at once)
    CHECK(fgr::auto_settle(s, 1, 9000) == 1 && s.pending == -1);

    // (framegen_auto_dlss_update, the real one: once a present, on the replay's thread)
    running = 0;
    CHECK(at(16) == -1 && lines == 0);   // (not Auto: none)
    CHECK(at(1000) == -1 && at(1000) == -1 && refresh_reads == 0);   // (Off asks Windows nothing for Auto)
    running = 1;
    if (off) {   // (RX_VK_FG_AUTO_DLSS=0: Auto is the renderer's own, whatever fits)
        CHECK(at(16) == 0 && at(3000) == 0 && framegen_auto_dlss_why() == 2 && lines == 0);   // (the row says why)
        cap = 144;
        CHECK(at(3000) == 0 && framegen_auto_dlss_why() == 2 && lines == 0);
        running = 2;
        CHECK(at(16) == -1 && framegen_auto_dlss_why() == 0);   // (a fixed multiplier: nothing to say)
        std::puts("PASS: RX_VK_FG_AUTO_DLSS=0 keeps Frame generation's Auto the renderer's own");
        return 0;
    }
    CHECK(at(16) == 2 && said("vk: frame generation: Auto by DLSS FG at 2x (240.00 Hz, cap 60)"));   // (at once)
    CHECK(framegen_auto_dlss_why() == 0 && !framegen_auto_dlss_keeps());
    cap = 144;   // (the cap raised: 2x does not fit 240 Hz at 144)
    CHECK(at(16) == 2 && at(1900) == 2 && lines == 1);
    CHECK(at(100) == 1 && said("Auto by the renderer's own (DLSS FG's 2x does not fit 240.00 Hz at cap 144)"));
    CHECK(framegen_auto_dlss_why() == 1 && framegen_auto_dlss_keeps());   // (DLSS-G's feature kept for the way back)
    cap = 120;
    CHECK(at(1000) == 1);
    refresh_mhz = 144000;   // (the window on another display before it held: its own hold, from now)
    CHECK(at(1500) == 1);
    refresh_mhz = 240000;
    CHECK(at(1500) == 1 && at(1999) == 1 && at(1) == 2 && said("Auto by DLSS FG at 2x (240.00 Hz, cap 120)"));
    cap = 0;   // (Uncapped: 2x from 120 Hz, the same: nothing logged)
    lines = 0;
    CHECK(at(3000) == 2 && lines == 0);
    cap = 60, most = 5;   // (an RTX 50's runtime: 4x at 240 Hz, once it held)
    CHECK(at(16) == 2 && at(2000) == 4 && said("Auto by DLSS FG at 4x (240.00 Hz, cap 60)"));
    most = 0;   // (NGX gave up: the renderer's own at once)
    CHECK(at(16) == 0 && said("Auto by the renderer's own (DLSS FG does not make frames now)"));
    CHECK(framegen_auto_dlss_why() == 0);
    most = 1;   // (its answer: at once)
    CHECK(at(16) == 2 && said("at 2x"));
    streamline = true;   // (NVIDIA Streamline makes the frames: none of the renderer's)
    CHECK(at(16) == 0 && framegen_auto_dlss_why() == 0);
    streamline = false;
    CHECK(at(16) == 2);
    running = 2;   // (a fixed multiplier: none, nothing logged, the display not asked)
    lines = 0;
    const int reads = refresh_reads;
    CHECK(at(16) == -1 && lines == 0 && framegen_auto_dlss_why() == 0 && !framegen_auto_dlss_keeps());
    CHECK(refresh_reads == reads);
    running = 1, refresh_mhz = 60000;   // (Auto again, on 60 Hz: the renderer's own at once, and the log says why)
    CHECK(at(16) == 1 && framegen_auto_dlss_why() == 1 && said("does not fit 60.00 Hz at cap 60"));
    CHECK(!framegen_auto_dlss_keeps());   // (Auto has run no DLSS-G since it came: the Fixed one's feature let go)
    cap = 30;   // (30 fps: 2x fits 60 Hz, once it held)
    CHECK(at(16) == 1 && at(2000) == 2 && said("at 2x (60.00 Hz, cap 30)"));
    refresh_mhz = 0, cap = 60;   // (the display's rate unknown: counted as 60 Hz, and the log says so, not "0.00 Hz")
    CHECK(at(16) == 2 && at(2000) == 1 && said("does not fit 60 Hz, the display's rate unknown at cap 60"));
    CHECK(framegen_auto_dlss_keeps());   // (Auto's own 2x before: kept)
    most = 0;   // (DLSS FG makes no frames: let go, and not kept once it answers again at 1)
    CHECK(at(16) == 0 && !framegen_auto_dlss_keeps());
    most = 1;
    CHECK(at(16) == 1 && !framegen_auto_dlss_keeps());
    running = 0;   // (Off, then Auto at 1: nothing of Auto's to keep)
    CHECK(at(16) == -1 && !framegen_auto_dlss_keeps());
    running = 1;
    CHECK(at(16) == 1 && !framegen_auto_dlss_keeps());
    // (the Visual FPS target, where it is below the display's refresh: Auto aims for no more frames than it)
    running = 0;
    CHECK(at(16) == -1);
    running = 1, refresh_mhz = 240000, cap = 30, most = 5, target = 3;   // (90)
    CHECK(at(16) == 3 && said("Auto by DLSS FG at 3x (90.00 Hz, cap 30)"));
    refresh_mhz = 60000;   // (never above the display's own)
    CHECK(at(16) == 3 && at(2000) == 2 && said("at 2x (60.00 Hz, cap 30)"));
    target = 0, refresh_mhz = 240000;   // (Display Hz)
    CHECK(at(16) == 2 && at(2000) == 6 && said("at 6x (240.00 Hz, cap 30)"));
    std::puts("PASS: Frame generation's Auto by DLSS FG: the rule, its hold, the log, Streamline");
}
"""


KEEP_FIXTURE = r"""
#include <atomic>
#include <cstdio>
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL %d: %s\n", __LINE__, #x); return 1; } } while (0)
namespace mkwvk {
std::atomic<int> auto_dlss_settled{-1};   // (framegen_auto_dlss_update's: -1 not Auto, 0 not DLSS FG's, 1, else DLSS-G's M)
/* BACK */
bool made = false;   // (DLSS-G's feature, as vk_dlss.cpp holds it)
int let_go = 0;
void dlss_fg_idle() { if (made) made = false, let_go++; }
// (the swapchain's multiplier: DLSS-G's at Auto's 2x and up; 0 at Off and at Auto the renderer's own)
int swapchain_framegen() { const int s = auto_dlss_settled.load(); return s >= 2 ? s : 0; }
/* KEEPS */
void present_idle() {
/* IDLE */
}
}  // namespace mkwvk
using namespace mkwvk;
static void at(int settled) {   // (as framegen_auto_dlss_update leaves it: Auto ran DLSS-G at 2x before this 1)
    auto_dlss_settled.store(settled);
    /* BACK_SET */
    present_idle();
}
int main() {
    made = true;   // (Auto by DLSS FG at 2x: dlss_fg_frames made it)
    at(2);
    CHECK(made && let_go == 0);
    at(1);   // (the cap raised past 2x, held 2 s: Auto the renderer's own, DLSS-G's feature kept for the way back)
    CHECK(made && let_go == 0);
    at(1);
    CHECK(made && let_go == 0);
    at(2);   // (the cap lowered: DLSS-G again, with the feature it had)
    CHECK(made && let_go == 0);
    at(0);   // (DLSS FG makes no frames now: no temporal Upscaler, NGX gave up, NVIDIA Streamline: let go)
    CHECK(!made && let_go == 1);
    made = true;
    at(1);
    at(-1);   // (Frame generation Off: let go)
    CHECK(!made && let_go == 2);
    std::puts("PASS: Auto the renderer's own keeps DLSS-G's feature, Off and DLSS FG making none let it go");
}
"""


def cap_read(menu):
    """framegen_auto_dlss_update reads the cap once a present on the replay's thread (menu_fps_cap), with no lock the
    menu's side holds (BeanBot's L1 on #2795): from the game's snapshot (settings_now, any thread), never a row's value"""
    now = block(menu, "int fps_cap_now() {")
    read = "fps_stats::cap_rate(settings_now().frame_rate_cap, env_max, settings_now().frame_rate_cap_custom)"
    if read not in now or "opts." in now:
        raise SystemExit("FAIL: fps_cap_now does not read the Game frame rate cap from the game's snapshot")
    if block(menu, "int menu_fps_cap() {").split("{")[1].strip().rstrip("}").strip() != "return fps_cap_now();":
        raise SystemExit("FAIL: menu_fps_cap is not fps_cap_now")


def kept_feature(framegen, replay, cxx, tmp):
    """do_present's line that lets DLSS-G's feature go, with framegen_auto_dlss_keeps (a stand-in giving false where
    vk_framegen.cpp has none: the feature let go as before), compiled and run: the feature kept at Auto's 1"""
    present = block(replay, "void do_present(")
    idle = [line for line in present.splitlines() if "dlss_fg_idle();" in line and not line.strip().startswith("//")]
    if len(idle) != 1:
        raise SystemExit("FAIL: do_present has %d lines that let DLSS-G's feature go (dlss_fg_idle), not one" % len(idle))
    have = "bool framegen_auto_dlss_keeps() {" in framegen
    keeps = block(framegen, "bool framegen_auto_dlss_keeps() {") if have else "bool framegen_auto_dlss_keeps() { return false; }"
    src = Path(tmp) / "auto_dlss_keep.cpp"
    exe = Path(tmp) / ("auto_dlss_keep.exe" if os.name == "nt" else "auto_dlss_keep")
    back, back_set = back_flag(framegen)
    src.write_text(KEEP_FIXTURE.replace("/* KEEPS */", keeps).replace("/* IDLE */", idle[0]).replace("/* BACK */", back)
                   .replace("/* BACK_SET */", back_set), encoding="utf-8")
    compile_run(cxx, src, exe, tmp)
    r = subprocess.run([str(exe)], capture_output=True, text=True)
    sys.stdout.write(r.stdout)
    if r.returncode:
        raise SystemExit(r.stderr.strip() + "\nFAIL: Auto the renderer's own lets DLSS-G's feature go (do_present, "
                         "dlss_fg_idle): each change of the cap makes it again on the replay's thread, a long frame")


def back_flag(framegen):
    """vk_framegen.cpp's flag that Auto has run DLSS-G since it was chosen (auto_dlss_back), when it has one: its
    declaration, and the line that sets it as Auto's 2x does"""
    if "std::atomic<bool> auto_dlss_back" not in framegen:
        return "", ""
    return (between(framegen, "std::atomic<bool> auto_dlss_back", ";") + ";",
            "if (settled >= 2) auto_dlss_back.store(true); else if (settled <= 0) auto_dlss_back.store(false);")


def compile_run(cxx, src, exe, tmp):
    compat = ROOT / "gpu" / "vk" / "compat"
    if Path(cxx).name.lower() in ("cl", "cl.exe", "clang-cl", "clang-cl.exe"):
        command = [cxx, "/nologo", "/std:c++20", "/EHsc", "/D_CRT_SECURE_NO_WARNINGS", "/I" + str(ROOT),
                   "/I" + str(compat), str(src), "/Fo" + str(Path(tmp) / (src.stem + ".obj")), "/Fe" + str(exe)]
    else:
        command = [cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-D_CRT_SECURE_NO_WARNINGS", "-I", str(ROOT),
                   "-I", str(compat), str(src), "-o", str(exe)]
    subprocess.run(command, cwd=tmp, check=True)


def readers(framegen):
    """Auto at DLSS FG's multiplier is the fixed multiplier's everywhere Auto was told apart from it: framegen_record's
    branch (Auto's own a frame a refresh, or the fixed sets DLSS-G makes), init's log line, and the depth and motion
    vk_dlss.cpp gives DLSS-G. They read the multiplier as it runs, framegen_now, not the row's Auto"""
    record = block(framegen, "bool framegen_record(")
    rate = [line for line in record.splitlines() if "const bool auto_rate =" in line]
    if len(rate) != 1 or "framegen_now() == 1" not in rate[0]:
        raise SystemExit("FAIL: framegen_record: Auto's own frame a refresh is not told by framegen_now() == 1, so Auto at "
                         "DLSS FG's multiplier never reaches DLSS-G's fixed sets: " + (rate[0].strip() if rate else "none"))
    if "framegen_running()" in record:
        raise SystemExit("FAIL: framegen_record reads the row's value (framegen_running), not the multiplier as it runs")
    ready = block(framegen, "bool init() {")
    if "if (framegen_now() == 1)" not in ready:
        raise SystemExit("FAIL: init's log line says Auto a frame a refresh at DLSS FG's multiplier too (framegen_now)")
    dlss = (ROOT / "gpu" / "vk" / "vk_dlss.cpp").read_text(encoding="utf-8")
    inputs = block(dlss, "void dlss_fg_inputs(VkCommandBuffer cmd,")
    if "if (framegen_now() < 2) return void(g.have_last = false);" not in inputs:
        raise SystemExit("FAIL: dlss_fg_inputs gives DLSS-G no depth and motion at Auto by DLSS FG (framegen_now < 2, "
                         "not the row's)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="g++")
    args = parser.parse_args()
    framegen = (ROOT / "gpu" / "vk" / "vk_framegen.cpp").read_text(encoding="utf-8")
    if "void framegen_auto_dlss_update() {" not in framegen or "int framegen_auto_dlss_why() {" not in framegen:
        raise SystemExit("FAIL: vk_framegen.cpp has no framegen_auto_dlss_update or framegen_auto_dlss_why: Frame "
                         "generation's Auto never runs DLSS FG")
    update = block(framegen, "void framegen_auto_dlss_update() {")
    off = block(framegen, "bool auto_dlss_off() {")
    why = block(framegen, "int framegen_auto_dlss_why() {")
    switches = (ROOT / "gpu" / "vk" / "switches.def").read_text(encoding="utf-8")
    if "SW(RX_VK_FG_AUTO_DLSS, kill, bool," not in switches:
        raise SystemExit("FAIL: switches.def has no RX_VK_FG_AUTO_DLSS row")
    replay = (ROOT / "gpu" / "vk" / "vk_replay.cpp").read_text(encoding="utf-8")
    present = block(replay, "void do_present(")
    at = present.find("framegen_auto_dlss_update();")
    first_record = present.find("framegen_record(")
    if replay.count("framegen_auto_dlss_update();") != 1 or at < 0 or first_record < 0 or at > first_record:
        raise SystemExit("FAIL: vk_replay.cpp's do_present does not settle Auto's multiplier once a present, before "
                         "its first framegen_record")
    readers(framegen)
    with tempfile.TemporaryDirectory(prefix="framegen-auto-dlss-") as tmp:
        src = Path(tmp) / "auto_dlss.cpp"
        exe = Path(tmp) / ("auto_dlss.exe" if os.name == "nt" else "auto_dlss")
        keeps = block(framegen, "bool framegen_auto_dlss_keeps() {")
        back = back_flag(framegen)[0]
        src.write_text(FIXTURE.replace("/* OFF */", off).replace("/* UPDATE */", update).replace("/* WHY */", why)
                       .replace("/* KEEPS */", keeps).replace("/* BACK */", back), encoding="utf-8")
        compile_run(args.cxx, src, exe, tmp)
        env = {k: v for k, v in os.environ.items() if k != "RX_VK_FG_AUTO_DLSS"}
        subprocess.run([str(exe)], check=True, env=env)
        subprocess.run([str(exe)], check=True, env=dict(env, RX_VK_FG_AUTO_DLSS="1"))
        subprocess.run([str(exe), "off"], check=True, env=dict(env, RX_VK_FG_AUTO_DLSS="0"))
        r = subprocess.run([str(exe), "off"], env=env, capture_output=True, text=True)
        if r.returncode == 0:
            raise SystemExit("FAIL: the switch's case passes without RX_VK_FG_AUTO_DLSS=0: the fixture proves nothing")
        cap_read((ROOT / "gpu" / "vk" / "vk_menu.cpp").read_text(encoding="utf-8"))
        kept_feature(framegen, replay, args.cxx, tmp)
    print("PASS: test_framegen_auto_dlss")


if __name__ == "__main__":
    main()
