"""The Insert menu's rows that take a restart (their declarations; what is pending and when closing the menu asks is the
game's, api settings_host.rs and menu_flow.rs, run by their own tests), the renderer holding the close while the game
asks, and the path from Restart now to a new instance: the
window closes as the player closes it (host/display.c, host/posix/display_sdl.c), then host/hos_close.c asks the builder
to start the game again (game_restart_via_builder: the channel's restart, build_driver::channel's tests) and exits: the
game never starts itself. No game or GPU required.

python -I -B tests/test_menu_restart.py
"""
import argparse
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from menu_model_fixture import menu_sources  # noqa: E402
from area_settings import setting  # noqa: E402


def function(source, start):
    at = source.find(start)
    if at < 0:
        raise SystemExit("%s is missing" % start)
    body = source[at:]
    return body[:body.index("\n}\n")]


def sources():
    menu = menu_sources(ROOT)
    # (#2434 f: the rows are their area mods' declarations: a restart row says "restart")
    for key in ("gpu_device", "output_res", "handheld_profile", "ultrawide", "robust_buffers"):
        decl = setting(key)
        if not decl or decl.get("restart") is not True:
            raise SystemExit("%s is not declared as taking a restart" % key)
    # (the Profile row was "Handheld profile": its key stays the one host/nn_applet.c reads, and its values say Docked and Handheld)
    if setting("handheld_profile").get("options") != ["Docked", "Handheld"]:
        raise SystemExit("the Profile row does not show Docked and Handheld")
    # (what is pending and when the close asks: the game's, api settings_host.rs restart_pending and menu_flow.rs, whose
    # test the_restart_is_asked_at_the_close_and_later_until_it_changes runs it; a changed value is tagged in its help)
    host = (ROOT / "game/crates/api/src/services/settings_host.rs").read_text(encoding="utf-8")
    if 'text_json("Takes effect after a restart")' not in host or "fn restart_pending(&self)" not in host:
        raise SystemExit("settings_host.rs: a changed value that takes a restart is not tagged in its help")
    # (#2434 f: the question is the game's, api::services::menu_flow; the renderer holds the close while the game asks,
    # and Restart now is its Restart row's press: menu_restart_game, WM_APP + 9)
    tick = function(menu, "void menu_tick() {")
    for need in ("close_held.load(", "close_asked.store(true", "close_wanted.exchange("):
        if need not in tick:
            raise SystemExit("menu_tick: the game's restart question lacks " + need)
    if "restart_ask()" in tick or "page = 5" in tick:
        raise SystemExit("menu_tick: the renderer still asks its own restart question")
    if "PostMessageA(app_window(), WM_APP + 9" not in function(menu, "void menu_restart_game() {"):
        raise SystemExit("menu_restart_game: Restart now does not close the window to start again")
    win = (ROOT / "host" / "display.c").read_text(encoding="utf-8")
    sdl = (ROOT / "host" / "posix" / "display_sdl.c").read_text(encoding="utf-8")
    close = win[win.index("case WM_APP + 9:"):]
    close = close[:close.index("return 0;")]
    if "hos_restart_ask();" not in close or "case WM_CLOSE:" not in close or "hos_window_closed_exit();" not in close:
        raise SystemExit("display.c: WM_APP + 9 does not close the window as WM_CLOSE does, with the restart asked")
    quit_ = sdl[sdl.index("case HOS_SDL_EV_QUIT:"):]
    if "hos_window_closed_exit();" not in quit_[:quit_.index("case HOS_SDL_EV_RESIZED:")]:
        raise SystemExit("display_sdl.c: closing the window does not go through hos_window_closed_exit")
    if "WM_APP + 9" not in sdl or "hos_restart_ask();" not in sdl:
        raise SystemExit("display_sdl.c: no WM_APP + 9")
    close_c = (ROOT / "host" / "hos_close.c").read_text(encoding="utf-8")
    end = function(close_c, "void hos_window_closed_exit(void) {")
    finish = function(close_c, "void hos_close_finish(void) {")
    if "hos_log_flush();" not in finish or not (end.index("game_restart_via_builder()") < end.index("hos_close_finish();")
                                                < end.index("ExitProcess(0);")):
        raise SystemExit("hos_close.c: the restart is not asked of the builder before the close's flush and the exit")
    # (only the builder starts the game: the close starts no process, Windows' nor Linux's)
    for gone in ("CreateProcessW(", "execve(", "execvp(", "/proc/self/cmdline", "GetCommandLineW()"):
        if gone in close_c:
            raise SystemExit("hos_close.c: the game starts itself again (" + gone + "): only the builder starts it")
    hos_main = (ROOT / "host" / "hos_main.c").read_text(encoding="utf-8")
    if 'freopen(path, "w", stderr)' in hos_main:
        raise SystemExit("hos_main.c: the game opens a log of its own (the builder makes it: build_core::game_log)")

def main():
    argparse.ArgumentParser(description=__doc__).parse_args()
    sources()
    print("PASS: the restart rows and Restart now")


if __name__ == "__main__":
    main()
