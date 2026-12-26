"""The start-up screen's end: a fade to black of about 0.4 s before the game's first frame, none after a screen of under
1.5 s or when the window is not shown. gpu/vk/vk_main.cpp's painter draws the fade itself, so prepare_with_screen must let it
finish (paint_stop only after the wait has run out) before it hides the screen; vk_menu.cpp hands the fade to the game side
(menu_startup_view), which draws it over the whole screen (longshot-game screens/startup.rs), and puts it back to 0 when the
screen goes.

    python -I -B tests/test_startup_fade.py
"""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def need(text, pattern, what):
    if not re.search(pattern, text, re.S):
        raise SystemExit("FAIL: " + what)


def main():
    main_cpp = (ROOT / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8")
    menu = (ROOT / "gpu/vk/vk_menu.cpp").read_text(encoding="utf-8")
    prep = main_cpp[main_cpp.index("void prepare_with_screen() {"):main_cpp.index("bool started_up() {")]
    need(prep, r"if \(shown >= 1\.5 && !paint_stop\.load\(\)\)", "the fade is not skipped after a short screen")
    need(prep, r"/ 0\.4;.*?startup_fade_to\(\(float\)std::min\(f, 1\.0\)\).*?present_image", "the fade does not run 0.4 s and present")
    join = prep[prep.index("worker.join();"):]
    if join.index("paint_stop.store(true)") < join.index("WaitForSingleObject(painted"):
        raise SystemExit("FAIL: the painter is stopped before its fade can run")
    need(join, r"WaitForSingleObject\(painted, (\d+)\)", "no wait for the painter")
    wait = int(re.search(r"WaitForSingleObject\(painted, (\d+)\)", join).group(1))
    if wait < 1000 + 400:
        raise SystemExit("FAIL: the wait for the painter (%d ms) is shorter than a present and the fade" % wait)
    if join.index("WaitForSingleObject(painted") > join.index("startup_screen(nullptr)"):
        raise SystemExit("FAIL: the screen is hidden before the painter ends")
    view = menu[menu.index("int menu_startup_view(LsStartupView* out) {"):menu.index("void startup_screen(const StartupView* view)")]
    need(view, r"out->fade = std::clamp\(startup_fade\.load", "the fade is not handed to the game side")
    screen = (ROOT / "game/crates/longshot-game/src/screens/startup.rs").read_text(encoding="utf-8")
    need(screen, r'FADE,\s*format!\(\s*r##"\{\{"position":"absolute","inset":\{\{"left":0,"right":0,"top":0,"bottom":0\}\},'
         r'"background":"#000000\{:02x\}"\}\}"##,\s*s\.fade', "the fade is not drawn over the whole screen")
    need(menu, r"startup_on\.store\(false, std::memory_order_release\);\s*startup_fade\.store\(0", "the fade is not reset when the screen goes")
    print("PASS: the start-up screen fades to black at its end, and only after a screen worth fading")


if __name__ == "__main__":
    main()
