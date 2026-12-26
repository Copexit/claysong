"""Run the actual menu keyboard poll against the host's actual keyboard policy.
Regression: Deck B arrives as a native confirm plus Steam's injected Escape.
The menu must not accept Escape when Keyboard Auto suppresses gameplay keys.
The press is judged where it happens (host/display.c at the window event, the SDL poll on Linux):
a controller hot-plugged or unplugged between the press and the menu's next frame must not lose a
press the player was allowed, nor replay one that was refused. No game, controller or desktop.
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))   # (python -I leaves the check's own folder off the path)
from vk_host_members import host_table  # noqa: E402


def block(text, marker):
    start = text.index(marker)
    end = text.index('{', start) + 1
    depth = 1
    while depth:
        depth += (text[end] == '{') - (text[end] == '}')
        end += 1
    return text[start:end]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    menu = (ROOT / 'gpu/vk/vk_menu.cpp').read_text()
    tick = menu[menu.index('void menu_tick() {'):]
    repeat = tick[tick.index('    {   // holding an arrow or the D-pad repeats it'):tick.index('    if (open_now.load()) {\n        press[1] |= pad(')]
    poll = tick[tick.index('    enum { K_N ='):tick.index('    // (claysong) the gamepads')]
    disp = (ROOT / 'host/display.c').read_text()
    hid = (ROOT / 'host/nn_hid.c').read_text()
    policy = block(hid, 'static int keyboard_counts(')
    api = (ROOT / 'gpu/vk/vk_api.h').read_text()
    backend = (ROOT / 'host/rx_backend.c').read_text()
    assert 'int (*keyboard_counts)(int key);' in api
    assert 'int hos_keyboard_counts(int vk) { return keyboard_counts(vk); }' in hid
    assert host_table(backend).get('keyboard_counts') == 'hos_keyboard_counts', 'the host table must wire the policy'
    assert '(keyboard_enabled[i] && held[i] && held_ok[i])' in tick, 'suppressed arrows must not repeat'
    # the window records a press only when the row allowed it at that moment (the race fix this test runs)
    win = disp[disp.index('case WM_KEYDOWN: {'):disp.index('case WM_SYSKEYDOWN:')]
    assert 'if (first && (counts || way_out)) hos_vk_note_key_press((unsigned)wp);' in win, \
        'the window must record presses under the policy of their own moment'
    source = r'''
#include <cstdio>
#include <cstdint>
#include <atomic>
#include <cstdlib>
#include <initializer_list>
using LONG = int;
using HWND = int;
using DWORD = unsigned;
enum { VK_INSERT=45, VK_UP=38, VK_DOWN=40, VK_LEFT=37, VK_RIGHT=39,
       VK_ESCAPE=27, VK_F1=112, VK_RETURN=13, VK_DELETE=46, VK_BACK=8,
       VK_TAB=9, VK_PRIOR=33, VK_NEXT=34, VK_HOME=36, VK_END=35, VK_F10=121 };
static LONG pad_count_now;
enum { HOS_PAD_UP=11, HOS_PAD_DOWN=12, HOS_PAD_LEFT=13, HOS_PAD_RIGHT=14 };

static int mode, current_key, pending_key, want_key;
static bool focused=true;
[[maybe_unused]] static bool pad_last;
static bool repeated[5];
static std::atomic<bool> open_now{true};
static uint64_t raw=0;
static int64_t fake_t=1000000000LL; static int64_t prof_now() { return fake_t; }   // (never 0: held_since's sentinel)
// (host/game_settings.h: the game's snapshot's keyboard row; the menu holds the input while it is open)
static int row_mode() { return mode; }
#define HOS_SETTING(field, otherwise) ((void)sizeof #field, (void)(otherwise), row_mode())
static int hos_input_held() { return 0; }   // (as main's fixture: the policy sees no menu holding the input)
// (gpu/vk/vk_api.h: a queued press counts while the window has the focus, the control bridge's always)
static int mkw_vk_key_press_counts(int taken, int focused) { return taken == 2 || (taken != 0 && focused); }
// POLICY
static void mic_test_tick(bool) {}   // (menu_tick's MicTick guard)
static int GetForegroundWindow() { return 1; }
static DWORD GetCurrentProcessId() { return 1; }
static void GetWindowThreadProcessId(HWND, DWORD *pid) { *pid=focused ? 1 : 2; }
static DWORD GetAsyncKeyState(int key) { return current_key==key ? 0x8000 : 0; }
static int take_key_press(int key) {
    if (pending_key!=key) return 0;
    pending_key=0;
    return 1;
}
struct LsSettings { int menu_shortcut=2; } now_settings;   // (the game's snapshot)
static const LsSettings& settings_now() { return now_settings; }
static struct Host { uint32_t version=81; int (*take_key_press)(int); int (*keyboard_counts)(int); } h, *host=&h;
// the pressed-key slot of want_key in the poll's press[], as the poll's key order has it
#define ACCEPTED() (want_key==VK_ESCAPE ? press[5] : want_key==VK_RETURN ? press[7] \
    : want_key==VK_TAB ? press[12] : want_key==VK_UP ? press[1] : want_key==VK_F1 ? press[6] : press[0])
// host/display.c WM_KEYDOWN's recording rule, as the window applies it: judged at the event, and
// only a press the row allowed there enters the queue at all. F1 and Insert are the ways out.
static void win_keydown(int key) {
    if (keyboard_counts(key) || key==VK_F1 || key==VK_INSERT) pending_key=key;
}
// The SDL path: no queue, so the poll is the event and reads the row itself.
static bool polled(int key) {
    current_key=key; pending_key=0;
    h.take_key_press=nullptr; h.keyboard_counts=keyboard_counts;
    // POLL
    // REPEAT
    return ACCEPTED();
}
// The Windows path: the press was recorded at its own moment; this is the menu's next frame,
// whatever the row and the controllers say by then. A press it declines must still be consumed.
static bool drained(int key=0) {
    current_key=key;
    h.take_key_press=take_key_press; h.keyboard_counts=keyboard_counts;
    // POLL
    // REPEAT
    if (pending_key) { std::fputs("FAIL: a queued press the menu declined was not consumed\n",stderr); std::exit(1); }
    return ACCEPTED();
}
static void fail(const char*msg,int key){ std::fprintf(stderr,"FAIL: %s (%d)\n",msg,key); std::exit(1); }
int main() {
    for (int key : {VK_ESCAPE,VK_RETURN,VK_TAB,VK_UP}) {
        want_key=key;
        mode=0; pad_count_now=1;
        if (polled(key)) fail("Auto with controller accepted menu key",key);
        polled(0); mode=1;
        if (!polled(key)) fail("On did not restore menu keyboard input",key);
        polled(0); mode=2; pad_count_now=0;
        if (polled(key)) fail("Off accepted menu keyboard input",key);
        polled(0); mode=0;
        if (!polled(key)) fail("Auto without controller rejected keyboard",key);
        polled(0);
    }
    mode=2; pad_count_now=1;
    for (int key : {VK_F1,VK_INSERT}) { want_key=key; if (!polled(key)) fail("emergency menu shortcut blocked",key); polled(0); }
    want_key=VK_F1; focused=false;
    if (polled(VK_F1)) fail("unfocused window accepted shortcut",VK_F1);
    focused=true;
    for (int key : {VK_ESCAPE,VK_RETURN,VK_TAB,VK_UP}) {
        want_key=key;
        // the Deck's symptom: Steam injects this key while Auto and a pad: refused at the event, never queued
        mode=0; pad_count_now=1; win_keydown(key);
        if (drained()) fail("Auto with controller delivered menu key",key);
        // allowed at the event (On); a pad connects before the menu's frame: the press the player was allowed lands
        mode=1; win_keydown(key); mode=0; pad_count_now=1;
        if (!drained()) fail("pad hot-plugged before the drain lost an allowed press",key);
        // refused at the event (Off); the pad goes away before the drain: nothing is replayed
        mode=2; pad_count_now=1; win_keydown(key); mode=0; pad_count_now=0;
        if (drained()) fail("a refused press was replayed after the pad went away",key);
        // refused at the event (Auto with the pad); Auto without one by the drain: still nothing
        mode=0; pad_count_now=1; win_keydown(key); pad_count_now=0;
        if (drained()) fail("Auto replayed a suppressed press after the pad went away",key);
    }
    // the ways out: recorded whatever the row says, and the menu takes them
    mode=2; pad_count_now=1;
    for (int key : {VK_F1,VK_INSERT}) {
        want_key=key; win_keydown(key);
        if (!drained()) fail("emergency menu shortcut blocked (queued)",key);
    }
    // Insert with its shortcut row off: the window records it, the menu declines it, consumed either way
    now_settings.menu_shortcut=1; want_key=VK_INSERT; mode=2; pad_count_now=1; win_keydown(VK_INSERT);
    if (drained()) fail("Insert accepted with its shortcut row off",VK_INSERT);
    now_settings.menu_shortcut=2;
    // (issue #1563) an arrow held while Auto refused it must not start repeating when the controller goes away
    want_key=VK_UP; fake_t=1000000000LL; mode=0; pad_count_now=1; current_key=VK_UP;
    polled(VK_UP);                                  // refused: the pad is there
    fake_t += 400000000LL; pad_count_now=0;          // 0.4 s on, the pad goes away, the key is still held
    if (polled(VK_UP)) fail("a refused hold repeated after the controller left",VK_UP);
    fake_t += 800000000LL;                           // and 0.8 s after the flip
    if (polled(VK_UP)) fail("a refused hold repeated once the repeat delay passed",VK_UP);
    // ...and an accepted hold still repeats
    current_key=0; polled(0);                        // released
    fake_t=1000000000LL; mode=1; pad_count_now=1; current_key=VK_UP;
    if (!polled(VK_UP)) fail("On refused the arrow",VK_UP);
    fake_t += 400000000LL;
    if (!polled(VK_UP)) fail("an accepted hold did not repeat",VK_UP);
    // Windows: the first menu frame sees the arrow still down after the refused event and unplug.
    want_key=VK_UP; fake_t=1000000000LL; mode=0; pad_count_now=1;
    win_keydown(VK_UP); pad_count_now=0;
    if (drained(VK_UP)) fail("queued refused hold was accepted after unplug",VK_UP);
    fake_t += 400000000LL;
    if (drained(VK_UP)) fail("queued refused hold repeated after unplug",VK_UP);
    fake_t += 800000000LL;
    if (drained(VK_UP)) fail("queued refused hold repeated after its delay",VK_UP);
    drained();                                       // released
    fake_t=1000000000LL; mode=1; pad_count_now=1; win_keydown(VK_UP);
    if (!drained(VK_UP)) fail("queued accepted hold was refused",VK_UP);
    fake_t += 400000000LL;
    if (!drained(VK_UP)) fail("queued accepted hold did not repeat",VK_UP);
    drained();
    // Windows may observe the down state one frame before WM_KEYDOWN records its accepted press.
    fake_t=1000000000LL; mode=1; pad_count_now=1;
    if (drained(VK_UP)) fail("down state without a queued press was accepted",VK_UP);
    win_keydown(VK_UP);
    if (!drained(VK_UP)) fail("late queued press was refused",VK_UP);
    fake_t += 400000000LL;
    if (!drained(VK_UP)) fail("late queued press did not permit repeat",VK_UP);
    drained();
    want_key=VK_F1; focused=false; win_keydown(VK_F1);
    if (drained()) fail("unfocused window accepted shortcut (queued)",VK_F1);
    focused=true;
    std::puts("PASS: the keyboard policy is judged at the event; a hot-plug or unplug before the menu's frame "
              "neither loses an allowed press nor replays a refused one; queued declines are consumed; "
              "emergency shortcuts remain");
}
'''.replace('// POLICY', policy).replace('    // POLL', poll).replace('    // REPEAT', repeat)
    with tempfile.TemporaryDirectory(prefix='keyboard-menu-', dir=os.environ.get('TMPDIR')) as folder:
        src = Path(folder) / 'fixture.cpp'
        exe = Path(folder) / 'fixture'
        src.write_text(source)
        subprocess.run([a.cxx, '-std=c++20', '-Wall', '-Wextra', '-Werror', str(src), '-o', str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == '__main__':
    main()
