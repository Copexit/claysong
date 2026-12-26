"""The Aspect ratio's default for options saved before it, game-free: the move is the game's alone (longshot-game
options_store.rs migrate, whose test an_older_files_16_9_moves_on_a_screen_narrower_than_16_9_alone runs its cases), and the
host starts with the setting as the game read it.

An options file from before options_version 6 wrote ultrawide=0, the 16:9 that was the default then, whether chosen or not.
On a screen narrower than 16:9 (16:10, the Steam Deck's 1280x800, 4:3) that moves to the monitor's shape, where 16:9 only adds
bars; an ultrawide keeps its 16:9, and a file from version 6 on keeps whichever it says. No ultrawide= line is the monitor's
shape (the setting's default). host/hos_main.c gives the game the main screen's shape (hos_screen_ratio) before it reads
the start's settings (HOS_SETTING_START: the file read at that first ask), so the move sees the screen. With HOS_ASPECT set (a
debugging switch host/hos_main.c takes instead of the file) the row does not move.

    python -I -B tests/test_aspect_default.py
"""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def need(text, pattern, why):
    if not re.search(pattern, text, re.S):
        raise SystemExit("FAIL: " + why)


def main():
    host = (ROOT / "host" / "hos_main.c").read_text(encoding="utf-8")
    need(host, r"hos_screen_ratio = sh > 0 \? \(float\)sw / \(float\)sh : 0\.0f;\s*.*?"
               r"const int on = HOS_SETTING_START\(ultrawide, 1\) != 0;",
         "host/hos_main.c does not give the game the screen's shape before it reads the start's Aspect ratio")
    if "hos_options_int(\"ultrawide\"" in host or "options_version" in host:
        raise SystemExit("FAIL: host/hos_main.c reads the Aspect ratio's lines and the file's version itself again")
    store = (ROOT / "game" / "crates" / "longshot-game" / "src" / "options_store.rs").read_text(encoding="utf-8")
    need(store, r'if version < 6\s*&& matches!\(values\.get\("ultrawide"\), Some\(Saved::Int\(0\)\)\)\s*'
                r'&& aspect\.is_some_and\(\|a\| a > 1\.0 && a < 16\.0 / 9\.0 \* 0\.99\)\s*\{\s*set\(values, "ultrawide", 1\);',
         "options_store.rs migrate does not move an older file's 16:9 on a screen narrower than 16:9 alone")
    need(store, r"fn an_older_files_16_9_moves_on_a_screen_narrower_than_16_9_alone\(\)", "options_store.rs: its test is gone")
    version = re.search(r"pub const OPTIONS_VERSION: i64 = (\d+);", store)
    if not version or int(version.group(1)) < 6:
        raise SystemExit("FAIL: the game writes an options_version below 6: a 16:9 chosen now would move at the next start")
    host_sys = (ROOT / "game" / "crates" / "host-sys" / "src" / "paths.rs").read_text(encoding="utf-8")
    need(host_sys, r'pub fn screen_aspect\(\) -> Option<f32> \{\s*if switch\("HOS_ASPECT"\)\.is_some\(\) \{\s*return None;'
                   r'.*?hos_screen_ratio',
         "host-sys screen_aspect gives a shape under HOS_ASPECT, or not the screen's: the game would move the row wrongly")
    settings_now = (ROOT / "game" / "crates" / "longshot-game" / "src" / "settings_now.rs").read_text(encoding="utf-8")
    need(settings_now, r"screen_aspect\(\)", "settings_now.rs does not hand migrate the screen's shape")
    print("aspect default: all checks passed")


if __name__ == "__main__":
    main()
