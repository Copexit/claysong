"""The Controls page's Vibration, Vibration strength and Test vibration rows, and how the host hears them.

The rows are system/controls' declarations (game/mods/controls/mod.toml, #2434): Vibration's three choices (Auto, Basic,
Off), saved as vibration=; Test vibration a button labelled Test, whose cell and help say, for each of host/vibration.h's
VIB_SAY_* the host can report, what plays the controller used last: its textWhen and hintWhen, one rule for each (a
list one short would show the wrong line for the last ones), over the renderer's status. Only host/pad_sdl.c reads the
rows and sets the status, option 64, that it reports; the Test vibration
press (gpu/vk/menu/controller.cpp's MENU_PRESS) is checked to ask the host's rumble_test, as a strength change does;
host/pad_sdl.c is checked to read the rows, choose each pad's backend with host/vibration.h and report what plays the pad
used last. tests/test_rumble_menu.py checks the Vibration strength row; tests/test_vibration_pick.py host/vibration.h
itself.

    python -I -B tests/test_vibration_menu.py
"""
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (tests/srccut.py: python -I leaves this folder off the path)
from srccut import block   # noqa: E402
from menu_model_fixture import menu_sources  # noqa: E402
from area_settings import setting  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / "gpu" / "vk" / "menu" / "controller.cpp"


def read(*parts):
    return ROOT.joinpath(*parts).read_text(encoding="utf-8")


def check(cond, what):
    if not cond:
        raise SystemExit("FAIL: " + what)


def definition(text, head):
    found = re.search(re.escape(head) + r"\([^;{]*\)\s*\{", text)
    check(found is not None, "no definition of " + head)
    return block(text, head + text[found.start() + len(head):found.end()])



def rows():
    """Vibration, then Vibration strength, then Test vibration, on the Controls tab; none of the rows they replaced"""
    decls = [setting(k) for k in ("vibration", "rumble_strength", "test_vibration")]
    check(all(decls), "system/controls does not declare vibration, rumble_strength and test_vibration")
    places = [d.get("place", {}) for d in decls]
    check(all(p.get("tab") == "controls" for p in places) and
          [p.get("order", 0) for p in places] == sorted(p.get("order", 0) for p in places),
          "the Controls page does not show Vibration, Vibration strength, Test vibration in that order")
    vib = decls[0]
    check(vib.get("type") == "choice" and vib.get("options") == ["Auto", "Basic", "Off"] and vib.get("store") == "options",
          "Vibration is not a choice of Auto, Basic and Off kept in the options file as vibration=")
    test = decls[2]
    check(test.get("type") == "button" and test.get("verb") == "Test" and "store" not in test,
          "Test vibration is not a button with no value, labelled Test")
    for gone in ("haptic_feedback", "haptic_strength", "haptic_status", "test_haptics"):
        check(setting(gone) is None, "a mod still declares %s" % gone)


def texts():
    """the game's cell and line for Test vibration: one for each VIB_SAY_* the host reports"""
    says = re.findall(r"^\s*(VIB_SAY_\w+)", read("host", "vibration.h"), re.M)
    check(says[:1] == ["VIB_SAY_NO_PAD"] and len(says) >= 12, "host/vibration.h: VIB_SAY_* not as this check reads them")
    test = setting("test_vibration")
    for field in ("textWhen", "hintWhen"):
        rules = test.get(field, [])
        said = [r.get("when") for r in rules]
        check(all("status.vibration %% 16 == %d" % i in said for i in range(len(says))),
              "system/controls: Test vibration's %s has not one rule for each of host/vibration.h's %d VIB_SAY_*"
              % (field, len(says)))
        check(rules and "when" not in rules[-1], "Test vibration's %s has no last rule for a VIB_SAY_* it does not know"
              % field)


def presses(menu):
    """Test vibration's Confirm asks the host's rumble_test (a strength change does too)"""
    module = MODULE.read_text(encoding="utf-8")
    check('MENU_PRESS(test_vibration, "test_vibration", false) { menu_rumble_test(); }' in module,
          "Test vibration's Confirm does not ask menu_rumble_test")
    branch = definition(menu, "void menu_rumble_test")
    check("host->rumble_test()" in branch and "host && host->rumble_test)" in branch,
          "Test vibration's Confirm does not ask the host's rumble_test")
    check("host->rumble_test()" in definition(menu, "void menu_rumble_tick"),
          "a Vibration strength change no longer gives a short buzz")


def option_ids():
    """64 is what the host reports plays the pad; the Vibration row read and the report set by host/pad_sdl.c alone"""
    replay, api = read("gpu", "vk", "vk_replay.cpp"), read("gpu", "vk", "vk_api.h")
    value = {}
    for first, start, rest in re.findall(r"enum \{ (HOS_OPT_\w+) = (\d+)([^}]*)\}", api):
        at = int(start) - 1
        for n in [first + " = " + start] + [n.strip() for n in rest.split(",") if n.strip()]:
            name, _, given = n.partition("=")   # (a later name's own value: HOS_OPT_VIBRATION_STATUS = 64 after 171)
            at = int(given) if given.strip() else at + 1
            value[name.strip()] = at
    check(value.get("HOS_OPT_VIBRATION_STATUS") == 64, "gpu/vk/vk_api.h: the Vibration status is not option 64")
    check(not any(n.startswith("HOS_OPT_HAPTIC") for n in value), "gpu/vk/vk_api.h still has the haptics options")
    check("t.option = " not in replay, "vk_replay.cpp: the renderer still answers settings by number (t.option, #2434 f)")
    menu_cpp = read("gpu", "vk", "vk_menu.cpp")
    check("out->vibration = (uint8_t)std::clamp(menu_vibration_status_option(), 0, 255);" in
          block(menu_cpp, "int menu_renderer_status(LsRendererStatus* out) {"),
          "vk_menu.cpp: the renderer's status does not give back what the host reported")
    users = []
    for folder in ("host", "gpu", "game"):
        for path in (ROOT / folder).rglob("*.c*"):
            text = path.read_text(encoding="utf-8", errors="replace")
            if re.search(r"\brx_option(?:_set)?\(\s*HOS_OPT_VIBRATION|\bHOS_SETTING\(\s*(?:vibration|dualsense_hd_haptics)\s*,",
                         text):
                users.append(path.relative_to(ROOT).as_posix())
    check(users == ["host/pad_sdl.c"], "the Vibration settings are read, or its status set, outside host/pad_sdl.c: %s" % users)


def host():
    """host/pad_sdl.c reads the rows, chooses with host/vibration.h, plays each backend and reports the pad used last;
    host/nn_hid.c hands RenHDrum the game's own values, and the game's end lets it go"""
    pads = read("host", "pad_sdl.c")
    poll = definition(pads, "static void pads_poll")
    for need, why in (("HOS_SETTING(vibration, VIB_MODE_AUTO)", "the Vibration row does not reach the pads"),
                      ("if (strength <= 0) mode = VIB_MODE_OFF", "an options file's Rumble strength Off is not Off"),
                      ("rh_tick(now, testing, strength, strength * hos_pad_speaker_pad_rumble_percent(rh_usb_owner()) / 100,\n"
                       "                HOS_SETTING(dualsense_hd_haptics, 1) != 0);",
                       "RenHDrum's backends do not get the test, the strength and DualSense HD Haptics"),
                      ("vib_choose(i, mode, now);", "the pads' backends are not chosen each poll"),
                      ("if (pads[i].vib == VIB_NONE) continue;", "Off still plays"),
                      ("rx_option_set(HOS_OPT_VIBRATION_STATUS, st);", "what plays the pad is not reported")):
        check(need in poll, why)
    choose = definition(pads, "static void vib_choose")
    check("vibration_pick(" in choose, "vib_choose does not ask host/vibration.h")
    # (a backend that would not open is not opened again at every poll)
    check("vib_failed" in choose and "vib_retry_ns" in choose, "a backend that failed is tried again every poll")
    check("vib_leave(i, now);" in definition(pads, "static void pads_poll"),
          "a pad that goes away is not let go by what played it")
    hid = read("host", "nn_hid.c")
    check("rh_push(dev, v);" in definition(hid, "static void vibration_send"),
          "the game's own vibration values no longer reach RenHDrum")
    check("hos_sdl_vibration_shutdown();" in read("host", "hos_main.c"), "the game's end no longer lets RenHDrum go")


def main():
    menu = menu_sources(ROOT)
    rows()
    texts()
    presses(menu)
    option_ids()
    host()
    print("PASS: Vibration's three choices, its key, and Test vibration's line for each thing the host reports")


if __name__ == "__main__":
    main()
