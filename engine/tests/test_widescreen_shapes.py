"""The widescreen sizes, game-free: the picture, scene, camera ratio and HUD for screens wider and narrower than 16:9
(a 4:3 CRT, 16:10, 5:4 and narrower, 21:9, 32:9, 48:9), and the game's own picture for 16:9.

The math is the widescreen system mod's Rust now (game/mods/widescreen/src/picture.rs Picture::for_screen, over
game/crates/game-core's sysmods/widescreen.rs, exported as game/game.h's game_wide_picture). Its test
the_shapes_of_every_screen runs this check's cases (cargo test, with the game side's other tests); here, from the
source: the Rust test holds every case below, unchanged and no others, game_wide_picture makes the picture with
Picture::for_screen at HOS_WIDE_MAX_PX's pixels, and host/hos_main.c hands the screen's ratio and the Output resolution
to it and copies every field it fills into the words the renderer and the size sites read.

    python -I -B tests/test_widescreen_shapes.py
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# (screen ratio, output height at 16:9) -> picture, scene, camera ratio, HUD width, movie margin
CASES = (
    ("1.3333", 1440, "1920x1440 1440x1080 1.3333 1.0000 0.0000"),   # 4:3 (2048 x 1536, 1600 x 1200 CRTs)
    ("1.6", 1440, "2304x1440 1728x1080 1.6000 1.0000 0.0000"),     # 16:10
    ("1.25", 1440, "1800x1440 1352x1080 1.2500 1.0000 0.0000"),    # 5:4
    ("1.0", 1440, "0x0 0x0 0.0000 0.0000 0.0000"),                 # square: no ratio from the screen
    ("1.1", 1440, "1800x1440 1352x1080 1.2500 1.0000 0.0000"),     # narrower than 5:4: kept at 5:4
    ("1.3333", 2160, "2880x2160 2160x1620 1.3333 1.0000 0.0000"),  # 4:3 at the 4K output
    ("1.7778", 1440, "0x0 0x0 0.0000 0.0000 0.0000"),              # 16:9: the game's own picture
    ("2.3889", 1440, "3440x1440 2584x1080 2.3889 0.7442 0.1279"),  # 21:9 (3440 x 1440)
    ("3.5556", 1440, "5120x1440 3840x1080 3.5556 0.5000 0.2500"),  # 32:9
    ("5.333333", 1080, "5760x1080 4320x810 5.3333 0.3333 0.3333"),
    ("5.333333", 1440, "7680x1440 5760x1080 5.3333 0.3333 0.3333"),   # 48:9 at 1440: 5120 x 2160's pixels, full size
    ("5.3333", 1440, "7680x1440 5760x1080 5.3333 0.3333 0.3333"),
    ("0", 1440, "0x0 0x0 0.0000 0.0000 0.0000"),                   # Ultrawide off
    # (at the 4K output: a 21:9 screen's native picture, 5120 x 2160, the most pixels; a 32:9 one kept to those pixels,
    # its shape kept)
    ("2.3704", 2160, "5120x2160 3840x1620 2.3704 0.7500 0.1250"),  # 21:9 (5120 x 2160): native
    ("3.5556", 2160, "6256x1760 4696x1320 3.5545 0.5001 0.2499"),  # 32:9 ratio at a 16:9 2160 output: still 5120 x 2160's pixels
    ("5.333333", 2160, "7680x1440 5760x1080 5.3333 0.3333 0.3333"),  # 48:9 (11520 x 2160): exactly 48:9
)
# (an output of a 48:9 shape of its own, the screen 16:9)
SURROUNDS = (
    (5760, 1080, "5760x1080 4320x810 5.3333 0.3333 0.3333"),
    (7680, 1440, "7680x1440 5760x1080 5.3333 0.3333 0.3333"),
    # (#2637: the output is already 7680x2160, a size the game accepts: kept, not scaled to 6256x1760)
    (7680, 2160, "7680x2160 5760x1620 3.5556 0.5000 0.2500"),
)
# (HOS_WIDE_MAX_PX=8294400, 3840 x 2160's pixels, the cap before: 21:9 at the 4K output below native, and 48:9 at 1440
# at its aligned 6528 x 1224)
CAPPED = (
    ("2.3704", (3840, 2160), "4416x1864 3312x1398 2.3691 0.7504 0.1248"),
    ("5.333333", (2560, 1440), "6528x1224 4896x918 5.3333 0.3333 0.3333"),
    ("5.3333", (2560, 1440), "6528x1224 4896x918 5.3333 0.3333 0.3333"),
    ("1.7778", (7680, 1440), "6528x1224 4896x918 5.3333 0.3333 0.3333"),
)


def text(*parts):
    return ROOT.joinpath(*parts).read_text(encoding="utf-8")


def rust_fn(src, name):
    """fn name, its signature to its closing brace"""
    start = src.index("fn %s(" % name)
    depth = 0
    for j in range(src.index("{", start), len(src)):
        depth += {"{": 1, "}": -1}.get(src[j], 0)
        if not depth:
            return src[start:j + 1]
    raise SystemExit("fn %s has no end" % name)


def main():
    failures = []

    def check(what, ok):
        if not ok:
            failures.append(what)

    picture = text("game", "mods", "widescreen", "src", "picture.rs")
    test = rust_fn(picture, "the_shapes_of_every_screen")
    flat = re.sub(r"\s+", " ", test)
    for want, height, expect in CASES:
        check("the Rust test has ratio %s at %d: %s" % (want, height, expect),
              '("%s", %d, "%s")' % (want, height, expect) in flat)
    for width, height, expect in SURROUNDS:
        check("the Rust test has the surround %dx%d: %s" % (width, height, expect),
              '(%d, %d, "%s")' % (width, height, expect) in flat)
    for want, (w, h), expect in CAPPED:
        check("the Rust test has HOS_WIDE_MAX_PX=8294400, ratio %s at %dx%d: %s" % (want, w, h, expect),
              '("%s", (%d, %d), "%s")' % (want, w, h, expect) in flat)
    n = len(re.findall(r'\(\s*"[0-9.]+",\s*(?:\d+|\(\d+,\s*\d+\)),\s*"[^"]*"\s*\)', test))
    n += len(re.findall(r'\(\s*\d+,\s*\d+,\s*"[^"]*"\s*\)', test))
    want_n = len(CASES) + len(SURROUNDS) + len(CAPPED)
    check("the Rust test has no case this check does not (%d there, %d here)" % (n, want_n), n == want_n)
    check("the Rust test's 16:9 outputs are height * 16 / 9, its screens floats as the host's",
          "(height * 16 / 9, height)" in flat and "f64::from(want.parse::<f32>().unwrap())" in picture)
    check("the Rust test's capped cases take HOS_WIDE_MAX_PX=8294400 as the switch is read",
          'wide_max_px(Some("8294400"))' in flat)

    export = rust_fn(text("game", "crates", "longshot-game", "src", "sysmods.rs"), "game_wide_picture")
    check("game_wide_picture makes the picture with Picture::for_screen at HOS_WIDE_MAX_PX's pixels",
          'wide_max_px(max_switch.as_deref())' in export and 'wide_max_set(max_switch.as_deref())' in export
          and 'host_sys::paths::switch("HOS_WIDE_MAX_PX")' in export
          and "Picture::for_screen(want, (output_w, output_h), max_px, max_set)" in export)
    check("game.h declares game_wide_picture",
          "int game_wide_picture(double want, uint32_t output_w, uint32_t output_h, struct GameWidePicture *out);"
          in text("game", "game.h"))

    host = text("host", "hos_main.c")
    call = "if (game_wide_picture(want, hos_output_size(0), hos_output_size(1), &picture)) {"
    check("host/hos_main.c asks game_wide_picture for the screen's ratio at the Output resolution", call in host)
    if call in host:
        body = host[host.index(call):]
        body = body[:body.index("\n        }\n")]
        for line in ("hos_wide_out = (uint64_t)picture.out_h << 32 | picture.out_w;",
                     "hos_wide_scene = (uint64_t)picture.scene_h << 32 | picture.scene_w;",
                     "hos_wide_ratio = picture.ratio;",
                     "hos_wide_squeeze = picture.squeeze;",
                     "hos_wide_margin = picture.margin;",
                     "hos_aspect_ratio = hos_wide_ratio;"):
            check("host/hos_main.c copies the picture: " + line, line in body)

    if failures:
        for failure in failures:
            print("FAIL: " + failure)
        sys.exit("the widescreen sizes are not the cases'")
    print("PASS: widescreen sizes for 4:3, 16:10, 5:4, 16:9, 21:9, 32:9 and 48:9 screens, in the widescreen mod's test; "
          "the host takes them from game_wide_picture")


if __name__ == "__main__":
    main()
