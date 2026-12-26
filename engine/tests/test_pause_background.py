"""Pause in background (the Gameplay tab's row, host/background_pause.c): the game held while its window is behind another one
or minimised, and only then.

host/background_pause.c's decisions are compiled from the source and run: the row off never holds; a start never holds
before the game's window has been in front once (the launcher's window is hidden until the first frame); a window
minimised or behind another holds; an overlay over the game (a toast, Steam's) is the game's only while the game was the
last normal window in front; and a hold starts only once the window has been out of front for 200 ms (Windows' foreground
is nobody's for a moment while it hands it over).

Pause in background wins over Controller in background and Mute in background: the decision does not ask for the
controllers; while it is on the host reads Controller in background as off and keeps the sound off behind other windows as
Mute in background does (host/nn_hid.c, host/nn_audio.c), and the two rows' help says so (#2434: the rows are the system
mods' settings, game/mods/*/mod.toml; the host reads them from the game's settings, host/game_settings.h).

The wiring is read from the sources: the game's main thread holds first thing at its frame's acquire (host/nn_vi.c, before
the frame's phase and its pacing) and waits there on an event, with a timeout, never spinning; no run without a window to
come back to holds; the renderer is told before the game goes on, and drops the frame across the hold from its frame times
and performance summary (gpu/vk/vk_menu.cpp, vk_fps.cpp); the audio mixer fades out and then mixes and signals nothing
while held (host/nn_audio.c); the window's focus changes wake a held game (host/display.c, host/posix/display_sdl.c); and
the row is system/gameplay's pause_in_background, on the Gameplay tab right after Game speed, a toggle, off out of the box,
with an option id no other option has.

A close ends a hold: host/background_pause.c from its state on and host/rx_backend.c's rx_close_asked (which every exit goes
through) are compiled with stand-ins for Windows' window and event calls, and the game minimised and held is closed. The
game goes on, woken before the renderer's close (which waits for frames presented: DLSS 5 is let go once its frames are
done on the GPU, gpu/vk/vk_dlss.cpp dlss_nr_close), and is never held again while it closes. Held, the process would end
with DLSS 5 made, and the exit could fault the GPU.

    python -I -B tests/test_pause_background.py [--cc gcc]
"""
import argparse
import os
import re
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cc", "{cc}"]

ROOT = Path(__file__).resolve().parents[1]


def read(*parts):
    return ROOT.joinpath(*parts).read_text(encoding="utf-8")


def block(text, at):
    """text from at to the end of the first {...} after it"""
    start = text.index("{", at)
    depth = 0
    for i in range(start, len(text)):
        depth += text[i] == "{"
        depth -= text[i] == "}"
        if depth == 0:
            return text[at:i + 1]
    raise SystemExit("no end for the block at %d" % at)


FIXTURE = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL %%d %%s\n", __LINE__, #x); exit(1); } } while (0)
%s
int main(void) {
    /* the row off: never, whatever the window */
    CHECK(!pause_wanted(0, 1, 0, 1));
    CHECK(!pause_wanted(0, 1, 0, 0));
    /* a start: not before the window was in front once */
    CHECK(!pause_wanted(1, 0, 0, 0));
    CHECK(!pause_wanted(1, 0, 0, 1));
    /* in front: no; behind another window or minimised: yes */
    CHECK(!pause_wanted(1, 1, 1, 0));
    CHECK(pause_wanted(1, 1, 0, 0));
    CHECK(pause_wanted(1, 1, 0, 1));

    /* the overlay rule */
    int last = 1;
    CHECK(pause_front_decide(1, 0, &last) == 1);
    CHECK(pause_front_decide(0, 1, &last) == 1);   /* a toast over the game: still the game's */
    CHECK(pause_front_decide(0, 0, &last) == 0);   /* another normal window */
    CHECK(pause_front_decide(0, 1, &last) == 0);   /* a toast over that one: not the game's */
    CHECK(pause_front_decide(1, 0, &last) == 1);
    CHECK(last == 1);

    /* a hold only once wanted for 200 ms on end; a moment in front starts the count again */
    int64_t since = 0;
    const int64_t ms = 1000000;
    CHECK(!pause_due(1, 1000 * ms, &since));
    CHECK(!pause_due(1, 1199 * ms, &since));
    CHECK(pause_due(1, 1200 * ms, &since));
    CHECK(!pause_due(0, 1201 * ms, &since) && since == 0);
    CHECK(!pause_due(1, 1300 * ms, &since));
    CHECK(!pause_due(0, 1400 * ms, &since));
    CHECK(!pause_due(1, 1450 * ms, &since));
    CHECK(!pause_due(1, 1600 * ms, &since));
    CHECK(pause_due(1, 1650 * ms, &since));

    /* A movie across a hold (host/nn_video.c dec_acquire): its clock is movie_now, which leaves the holds out, so the
       picture due after the hold is the one it stopped at, as its sound's sample is; on the wall's clock the decoder
       would skip the hold's worth of pictures to catch up */
    const int64_t s = 1000000000;
    wall = 1 * s;
    const int64_t clock_ns = movie_now();           /* (the movie starts: its first picture due now) */
    wall = 3 * s;
    CHECK(movie_now() - clock_ns == 2 * s);         /* (2 s of the movie played) */
    pause_clock(wall, 0);                           /* (held at 3 s) */
    wall = 8 * s;
    CHECK(movie_now() - clock_ns == 2 * s);         /* (held: the movie's clock stands, the hold going on counted) */
    wall = 13 * s;
    pause_clock(0, wall);                           /* (goes on at 13 s, after 10 s held) */
    CHECK(movie_now() - clock_ns == 2 * s);
    wall = 13 * s + s / 2;
    CHECK(movie_now() - clock_ns == 2 * s + s / 2); /* (then it runs with the wall again) */
    pause_clock(wall, 0);                           /* (a second hold, 4 s) */
    wall += 4 * s;
    pause_clock(0, wall);
    CHECK(movie_now() - clock_ns == 2 * s + s / 2);
    CHECK(hos_background_held_ns() == 14 * s);
    return 0;
}
"""
CLOCK_STUBS = r"""
static int64_t wall;
static int64_t hos_now_ns(void) { return wall; }
typedef int SRWLOCK;
#define SRWLOCK_INIT 0
static void AcquireSRWLockExclusive(SRWLOCK *l) { (void)l; }
static void ReleaseSRWLockExclusive(SRWLOCK *l) { (void)l; }
static SRWLOCK pause_time_lock = SRWLOCK_INIT;
static int64_t pause_total_ns, pause_from_ns;
"""

# (a close while held: background_pause.c from its state on, and rx_close_asked, on one thread. The window thread's acts
# (the window restored, a close asked) are run at a chosen look of the held game's wait, as they come while it waits)
CLOSE_FIXTURE = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL %%d %%s\n", __LINE__, #x); exit(1); } } while (0)
typedef void *HANDLE;
typedef void *HWND;
typedef void *HMODULE;
typedef long LONG;
typedef intptr_t LONG_PTR;
typedef unsigned long DWORD;
typedef int SRWLOCK;
#define SRWLOCK_INIT 0
#define TRUE 1
#define FALSE 0
#define GWL_EXSTYLE (-20)
#define WS_EX_TOOLWINDOW 0x00000080L
#define WS_EX_NOACTIVATE 0x08000000L
enum { HOS_OPT_BACKGROUND_PAUSED = 2 };
#define HOS_SETTING(setting, otherwise) 1   /* (Pause in background on) */
static void AcquireSRWLockExclusive(SRWLOCK *l) { (void)l; }
static void ReleaseSRWLockExclusive(SRWLOCK *l) { (void)l; }
static int64_t wall;
static int64_t hos_now_ns(void) { return wall += 50000000; }   /* (50 ms on at each look at the clock) */
static void hos_log(const char *fmt, ...) { (void)fmt; }
static void hos_log_flush(void) {}
static int env_on(const char *name) { (void)name; return 0; }
static int minimised, holds_ended;
static void rx_option_set(int id, int value) { if (id == HOS_OPT_BACKGROUND_PAUSED && value) holds_ended++; }
int hos_window_minimized(void) { return minimised; }
static int game_window;
static HWND GetForegroundWindow(void) { return &game_window; }
static DWORD GetWindowThreadProcessId(HWND w, DWORD *pid) { (void)w; *pid = 7; return 1; }
static DWORD GetCurrentProcessId(void) { return 7; }
static LONG_PTR GetWindowLongPtrA(HWND w, int i) { (void)w; (void)i; return 0; }
static int event_slots[8], events, wake_signalled;
static HANDLE CreateEventA(void *a, int manual, int initial, const char *name) {
    (void)a; (void)manual; (void)initial; (void)name;
    return events < 8 ? &event_slots[events++] : NULL;
}
static int CloseHandle(HANDLE h) { (void)h; return 1; }
static DWORD GetLastError(void) { return 0; }
static int is_wake(HANDLE h) { return h == &event_slots[1]; }   /* (made second: pause_wake) */
static int SetEvent(HANDLE h) { if (is_wake(h)) wake_signalled = 1; return 1; }
static int ResetEvent(HANDLE h) { (void)h; return 1; }
static void Sleep(DWORD ms) { (void)ms; }
static int looks, act_at;
static void (*act)(void);
static const char *stage = "";
static DWORD WaitForSingleObject(HANDLE h, DWORD ms) {
    (void)ms;
    looks++;
    if (looks == act_at) act();
    if (is_wake(h)) wake_signalled = 0;   /* (auto-reset: taken by the wait) */
    if (looks > act_at + 100) {
        fprintf(stderr, "FAIL: the game is still held 100 looks after %%s\n", stage);
        exit(1);
    }
    return 0;
}
static int renderer_closes, renderer_saw_wake;
static void mkwvk_close_asked(void) { renderer_closes++; renderer_saw_wake = wake_signalled; }
static void *GetProcAddress(HMODULE m, const char *name) { (void)m; (void)name; return (void *)mkwvk_close_asked; }
static HMODULE vk_module = &game_window;
#ifndef _WIN32
static int rx_end_claim;   /* (as rx_backend.c: the close's claim, off Windows only) */
#endif
void hos_crash_quit_asked(void) {}
%s
static void restored(void) { minimised = 0; hos_background_focus_changed(); }
static void closed(void) { rx_close_asked(); }   /* (the window's close: still minimised) */
int main(void) {
    for (int i = 0; i < 3; i++) hos_background_pause_point();   /* (in front once: a start never holds) */
    CHECK(looks == 0 && holds_ended == 0);

    /* minimised: held; the window restored at the third look ends the hold (the fixture's own check) */
    minimised = 1, act = restored, act_at = 3, stage = "the window was restored";
    for (int i = 0; i < 20 && holds_ended < 1; i++) hos_background_pause_point();
    CHECK(holds_ended == 1 && looks == 3 && !hos_background_paused());

    /* minimised again and held; closed (from the taskbar) at the third look: the game goes on, woken before the
       renderer's close waits for its frames */
    minimised = 1, act = closed, act_at = looks + 3, stage = "a close was asked";
    for (int i = 0; i < 20 && holds_ended < 2; i++) hos_background_pause_point();
    CHECK(holds_ended == 2 && !hos_background_paused());
    CHECK(renderer_closes == 1);
    CHECK(renderer_saw_wake);

    /* still minimised while it closes: never held again */
    const int at = looks;
    for (int i = 0; i < 20; i++) hos_background_pause_point();
    CHECK(looks == at && holds_ended == 2 && !hos_background_paused());
    return 0;
}
"""


def option_values():
    """every HOS_OPT_* enum value, by name, from gpu/vk/vk_api.h"""
    api = read("gpu", "vk", "vk_api.h")
    value = {}
    for first, start, rest in re.findall(r"enum \{ (HOS_OPT_\w+) = (\d+)([^}]*)\}", api):
        at = int(start) - 1
        for n in [first + " = " + start] + [n.strip() for n in rest.split(",") if n.strip()]:
            name, _, given = n.partition("=")
            at = int(given) if given.strip() else at + 1
            value[name.strip()] = at
    return value


def source_checks():
    pause = read("host", "background_pause.c")
    vi = read("host", "nn_vi.c")
    acquire = block(vi, vi.index("void hos_vi_native_acquire(int active)"))
    body = acquire[acquire.index("{") + 1:].lstrip()
    if not body.startswith("hos_background_pause_point();"):
        raise SystemExit("nn_vi.c: hos_vi_native_acquire does not hold the game first, before the frame's phase and pacing")

    point = block(pause, pause.index("void hos_background_pause_point(void) {"))
    for env in ("HOS_HEADLESS", "HOS_WINDOW_NOACTIVATE", "HOS_INPUT_PLAY"):
        if env not in point:
            raise SystemExit("background_pause.c: a run with %s could be held with no window to come back to" % env)
    loop = re.search(r"while \(pause_now_wanted\(&minimized\)\) (.*?);", point)
    if not loop or not loop.group(1).startswith("WaitForSingleObject(pause_wake, PAUSE_LOOK_MS)"):
        raise SystemExit("background_pause.c: the held game does not wait on the focus event with a timeout")
    if re.search(r"\bSleep\(|hos_sleep_ns\(", point):
        raise SystemExit("background_pause.c: the held game sleeps in a loop rather than waiting for the window")
    told, held_off, woken = (point.find(s) for s in ("rx_option_set(HOS_OPT_BACKGROUND_PAUSED, 1)",
                                                     "__atomic_store_n(&pause_held, 0", "SetEvent(pause_resumed)"))
    if not (0 <= told < held_off < woken):
        raise SystemExit("background_pause.c: the renderer is not told of the hold before the game and its sound go on")
    if "!HOS_SETTING(pause_in_background, 0)" not in point:
        raise SystemExit("background_pause.c: the row off does not leave the frame alone")

    menu = read("gpu", "vk", "vk_menu.cpp")
    option_set = block(menu, menu.index("void menu_option_set(int id, int value) {"))
    if not re.search(r"if \(id == HOS_OPT_BACKGROUND_PAUSED\) \{\s*(?://[^\n]*)?\s*fps_hold_gap\(\);\s*return;", option_set):
        raise SystemExit("vk_menu.cpp: the host's HOS_OPT_BACKGROUND_PAUSED does not reach fps_hold_gap")
    fps = read("gpu", "vk", "vk_fps.cpp")
    presented = block(fps, fps.index("void fps_presented() {"))
    gap, frame = presented.find("if (hold_gap.exchange(false"), presented.find("if (last_at) {")
    if gap < 0 or frame < 0 or gap > frame or "last_at = 0" not in presented[gap:gap + 120]:
        raise SystemExit("vk_fps.cpp: the frame across a hold is measured (a minutes-long hitch in the performance summary)")

    audio = read("host", "nn_audio.c")
    mixer = audio[audio.index("static DWORD WINAPI renderer_main"):audio.index("/* ---- renderer lifecycle")]
    held_at, wait_at = mixer.find("hos_background_paused()"), mixer.find("hos_background_pause_wait(")
    render_at, signal_at = mixer.find("render_frame(pcm"), mixer.find("hos_system_event_signal(renderer_event)")
    if not (0 <= held_at < wait_at < render_at < signal_at):
        raise SystemExit("nn_audio.c: the mixer mixes or signals the game's sound thread while the game is held")
    if "if (held) gain_want = 0.0f" not in mixer or "if (held && gain == 0.0f)" not in mixer:
        raise SystemExit("nn_audio.c: the sound is cut off at the hold, not faded out over the last frame")

    win, sdl = read("host", "display.c"), read("host", "posix", "display_sdl.c")
    if not re.search(r"case WM_ACTIVATEAPP:[^\n]*\n\s*hos_background_focus_changed\(\);", win):
        raise SystemExit("display.c: the game's activation does not wake a held game")
    if "IsIconic(w)" not in block(win, win.index("int hos_window_minimized(void) {")):
        raise SystemExit("display.c: a minimised window is not told to Pause in background")
    for event in ("HOS_SDL_EV_FOCUS_GAINED", "HOS_SDL_EV_FOCUS_LOST"):
        case = sdl[sdl.index("case %s:" % event):]
        if "hos_background_focus_changed();" not in case[:case.index("break;")]:
            raise SystemExit("display_sdl.c: %s does not wake a held game" % event)

    code = re.sub(r"/\*.*?\*/", "", pause, flags=re.S)
    if "pause_pads_behind" in code or "controller_in_background" in code or "HOS_INPUT_BACKGROUND" in code:
        raise SystemExit("background_pause.c: Controller in background decides whether the game holds (Pause in background wins)")
    gameplay = read("game", "mods", "gameplay", "mod.toml")
    row = re.search(r'\[\[settings\]\]\nid = "pause_in_background"\n(.*?)(?:\n\[\[|\Z)', gameplay, re.S)
    if not row:
        raise SystemExit("game/mods/gameplay/mod.toml: no Pause in background setting")
    row = row.group(1)
    for want in ('type = "toggle"', 'label = "Pause in background"', 'store = "options"', "presetExempt = true",
                 'abi = ["renderer", "host"]', 'place = { tab = "gameplay", before = "bug_report", order = 305 }',
                 "Turns Mute in background on, and Controller in background off"):
        if want not in row:
            raise SystemExit("system/gameplay: the Pause in background setting lacks %s" % want)
    if re.search(r"^default = 1", row, re.M):
        raise SystemExit("system/gameplay: Pause in background is not off out of the box")
    # (the two rows locked, greyed out and showing the value it gives them, saying why, while it is on: "lockedBy")
    for mod, key, value, why in (("audio", "mute_in_background", "true", "On while Pause in background (Gameplay tab) is on."),
                                 ("controls", "controller_in_background", "false",
                                  "Off while Pause in background (Gameplay tab) is on")):
        decl = read("game", "mods", mod, "mod.toml")
        decl = decl[decl.index('id = "%s"' % key):]
        decl = decl[:decl.find("[[settings]]") if "[[settings]]" in decl else len(decl)]
        if not re.search(r'lockedBy = \{ setting = "system/gameplay:pause_in_background", value = %s, why = "%s'
                         % (value, re.escape(why)), decl):
            raise SystemExit("system/%s: %s is not locked to %s, saying why, while Pause in background is on"
                             % (mod, key, value))
    audio = read("host", "nn_audio.c")
    gain = block(audio, audio.index("static float audio_player_gain(void) {"))
    if "HOS_SETTING(pause_in_background, 0)" not in gain:
        raise SystemExit("nn_audio.c: the sound is not off behind other windows while Pause in background is on")
    hid = read("host", "nn_hid.c")
    if not re.search(r"#define PADS_IN_BACKGROUND_SETTING \\\n\s*\(HOS_SETTING\(controller_in_background, 0\) && "
                     r"!HOS_SETTING\(pause_in_background, 0\)\)", hid) or \
            "HOS_SETTING(controller_in_background, 0)" in hid.replace("#define PADS_IN_BACKGROUND_SETTING", "", 1).split(
                "PADS_IN_BACKGROUND_SETTING", 1)[1]:
        raise SystemExit("nn_hid.c: Controller in background is read on while Pause in background is on")
    video = read("host", "nn_video.c")
    acquire = block(video, video.index("static void dec_acquire(Ctx *c) {"))
    for line in acquire.split("\n"):
        if "hos_now_ns()" in line and "wait_until" not in line:
            raise SystemExit("nn_video.c: dec_acquire reads the wall's clock for the movie's (a hold would be skipped through): "
                             + line.strip())
    if "movie_now()" not in acquire:
        raise SystemExit("nn_video.c: dec_acquire's movie clock does not leave the holds out (movie_now)")
    pause_body = block(pause, pause.index("void hos_background_pause_point(void) {"))
    begin, end = pause_body.find("pause_clock(from, 0);"), pause_body.find("pause_clock(0, hos_now_ns());")
    held_on, waits = pause_body.find("__atomic_store_n(&pause_held, 1"), pause_body.find("while (pause_now_wanted(")
    if not (0 <= begin < held_on < waits < end):
        raise SystemExit("background_pause.c: a hold's time is not counted from its start to its end (hos_background_held_ns)")
    value = option_values()
    ids = {}
    for name, v in value.items():
        ids.setdefault(v, []).append(name)
    for name in ("HOS_OPT_BACKGROUND_PAUSED",):
        if name not in value or len(ids[value[name]]) != 1:
            raise SystemExit("%s: no option id of its own (%s)" % (name, ids.get(value.get(name))))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cc", default=os.environ.get("CC", "gcc"))
    args = parser.parse_args()
    source_checks()
    pause = read("host", "background_pause.c")
    fn = "static const int64_t PAUSE_SETTLE_NS = 200000000LL;\n" + "\n".join(block(pause, pause.index(head)) for head in (
        "static int pause_front_decide(", "static int pause_wanted(",
        "static int pause_due("))
    # (the held time, compiled with a clock of the test's and SRW locks as no-ops: one thread here)
    fn += CLOCK_STUBS + "\n".join(block(pause, pause.index(head)) for head in (
        "int64_t hos_background_held_ns(void) {", "static void pause_clock("))
    video = read("host", "nn_video.c")
    fn += "\n" + video[video.index("static int64_t movie_now(void) {"):].split("\n", 1)[0] + "\n"
    with tempfile.TemporaryDirectory(prefix="pause-background-") as tmp:
        src, exe = Path(tmp) / "pause_background.c", Path(tmp) / "pause_background.exe"
        src.write_text(FIXTURE % fn, encoding="utf-8")
        subprocess.run([args.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", str(src), "-o", str(exe)],
                       check=True)
        subprocess.run([str(exe)], check=True)
    rx = read("host", "rx_backend.c")
    held = pause[pause.index("enum { PAUSE_LOOK_MS = 250 };"):] + "\n" + block(rx, rx.index("void rx_close_asked(void) {"))
    with tempfile.TemporaryDirectory(prefix="pause-background-close-") as tmp:
        src, exe = Path(tmp) / "pause_close.c", Path(tmp) / "pause_close.exe"
        src.write_text(CLOSE_FIXTURE % held, encoding="utf-8")
        subprocess.run([args.cc, "-std=c11", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", str(src), "-o", str(exe)],
                       check=True)
        if subprocess.run([str(exe)]).returncode:
            raise SystemExit("background_pause.c, rx_backend.c: a close does not end the hold (the game held, DLSS 5 is "
                             "left made as the process ends)")
    print("PASS: Pause in background holds the game behind another window or minimised, only with its row on and after the "
          "window was in front once, Controller in background read off and the sound kept off while it is on, "
          "an overlay over the "
          "game not counted; the game holds first at its acquire on an event, its sound fades and stops, the renderer drops "
          "the frame across the hold, a close ends a hold before the renderer's close and none follows, and the row is the Gameplay "
          "tab's, off by default")


if __name__ == "__main__":
    main()
