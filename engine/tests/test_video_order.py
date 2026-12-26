"""The SDL video driver order a run asks for (host/hos_video_order.h).

Wayland first, for its mailbox present. X11 first when Steam started the process on a Steam Deck's desktop session,
because Steam follows the focus of an X11 window and not of a native Wayland one, and only a followed window gets the
game's controller layout instead of the desktop's keys. Only the Deck: on other desktops the cost of leaving Wayland's
mailbox present is unmeasured, so they keep Wayland. Under gamescope SDL keeps its own order.

python -I -B tests/test_video_order.py [--cc clang]
"""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RUN_ALL_ARGS = ["--cc", "{cc}"]

FIXTURE = r'''#include <stdio.h>
#include <string.h>
#include "hos_video_order.h"
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); return 1; } } while (0)
int main(void) {
    /* the two models the Deck reports, and nothing else */
    CHECK(hos_sdl_deck_name("Jupiter"));
    CHECK(hos_sdl_deck_name("Galileo"));
    CHECK(hos_sdl_deck_name("Jupiter\n"));
    CHECK(!hos_sdl_deck_name("ROG Ally RC71L"));
    CHECK(!hos_sdl_deck_name("B850M DS3H"));
    CHECK(!hos_sdl_deck_name("") && !hos_sdl_deck_name(NULL));
    /* a Deck started without Steam keeps Wayland first, for its mailbox present */
    CHECK(!strcmp(hos_sdl_video_order(0, 0, 1), "wayland,x11"));
    /* started by Steam on a Deck's desktop: X11 first, so Steam follows the window's focus */
    CHECK(!strcmp(hos_sdl_video_order(1, 0, 1), "x11,wayland"));
    /* another machine keeps Wayland: the presentation cost there is not measured */
    CHECK(!strcmp(hos_sdl_video_order(1, 0, 0), "wayland,x11"));
    /* Game Mode: SDL's own order, whatever Steam set */
    CHECK(hos_sdl_video_order(1, 1, 1) == NULL && hos_sdl_video_order(0, 1, 0) == NULL);
    printf("PASS: X11 first only for a Steam start on a Deck's desktop; Wayland elsewhere; gamescope untouched\n");
    return 0;
}
'''


def source_checks():
    display = (ROOT / "host" / "posix" / "display_sdl.c").read_text(encoding="utf-8")
    header = (ROOT / "host" / "hos_video_order.h").read_text(encoding="utf-8")
    defects = []
    if '#include "../hos_video_order.h"' not in display:
        defects.append("display_sdl.c does not include host/hos_video_order.h")
    if "hos_sdl_video_order(" not in display:
        defects.append("display_sdl.c does not ask hos_sdl_video_order for the order")
    if "hos_sdl_is_deck()" not in display:
        defects.append("display_sdl.c does not confine the rule to the Deck")
    # the choice lives in one place: the call site must not carry the literal orders again
    for literal in ('"wayland,x11"', '"x11,wayland"'):
        if literal in display:
            defects.append("display_sdl.c still hard-codes %s beside the call" % literal)
    if "SteamGameId" not in display or "SteamAppId" not in display:
        defects.append("display_sdl.c: the Steam start is not detected from SteamGameId/SteamAppId")
    # a variable exported empty is a placeholder, not a Steam launch
    if "hos_env_set(\"SteamGameId\")" not in display:
        defects.append("display_sdl.c: an empty SteamGameId would count as a Steam launch")
    if "gamescope" not in display:
        defects.append("display_sdl.c: gamescope is not detected")
    if '"wayland,x11"' not in header or '"x11,wayland"' not in header:
        defects.append("hos_video_order.h: the two orders are not both there")
    for model in ("Jupiter", "Galileo"):
        if model not in header:
            defects.append("hos_video_order.h: the Deck model %s is not recognised" % model)
    return defects


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cc", default=os.environ.get("CC", "gcc"))
    a = p.parse_args()
    defects = source_checks()
    if defects:
        for d in defects:
            print(f"FAIL: {d}")
        raise SystemExit(1)
    with tempfile.TemporaryDirectory() as d:
        c, exe = Path(d) / "video_order.c", Path(d) / "video_order"
        c.write_text(FIXTURE, encoding="utf-8")
        subprocess.run([a.cc, "-std=c11", "-Wall", "-Werror", "-I", str(ROOT / "host"), "-o", str(exe), str(c)],
                       check=True)
        r = subprocess.run([str(exe)], capture_output=True, text=True)
        print(r.stdout, end="")
        if r.returncode:
            print(r.stderr, end="")
            raise SystemExit(1)


if __name__ == "__main__":
    main()
