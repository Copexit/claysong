"""The CRT filter's raster as the output effects make it, compiled without a game or GPU; the output stage's wiring.

The CRT filter is an output effect of its system mod (game/mods/crt): its first pass's image is `{ lines, maxScale: 0.5 }`,
which gpu/vk/fx_list.h's step_size turns into the raster the renderer's own CRT pass made (its crt_policy.h, gone with
it: the cases below are that file's, value for value). And the stage's place: after the scaling and frame generation,
before the HDR pass and Claysong's overlays, in headless frames and bridge shots too, never on Native HDR's PQ codes.

python -I -B tests/test_crt_policy.py [--cxx clang++] [--source checkout]
"""
import argparse
from pathlib import Path
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]
ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="c++")
    parser.add_argument("--source", type=Path, default=ROOT)
    args = parser.parse_args()
    vk = args.source / "gpu/vk"
    fixture = r'''
#include "fx_list.h"
#include <cstdio>
#define CHECK(x) do { if (!(x)) { std::printf("FAIL: %s\n", #x); return 1; } } while (0)
// (the mod's raster: crt_lines 0, 1, 2 as 240, 480, 720 lines, capped at half the output's height)
static fx_list::StepSize raster(uint32_t w, uint32_t h, int choice) {
    GameOutStep o{};
    o.size = GAME_OUT_SIZE_LINES;
    o.lines = choice <= 0 ? 240u : choice == 1 ? 480u : 720u;
    o.max_scale = 0.5f;
    return fx_list::step_size(o, false, w, h);
}
int main() {
    CHECK(raster(1920, 1080, 0).h == 240 && raster(1920, 1080, 0).w == 427);
    CHECK(raster(3840, 2160, 0).h == 240 && raster(3840, 2160, 0).w == 427);
    CHECK(raster(3840, 2160, 1).h == 480 && raster(3840, 2160, 1).w == 853);
    CHECK(raster(3840, 2160, 2).h == 720 && raster(3840, 2160, 2).w == 1280);
    CHECK(raster(1280, 720, 2).h == 360 && raster(1280, 720, 2).w == 640);
    CHECK(raster(3440, 1440, 0).h == 240 && raster(3440, 1440, 0).w == 573);
    CHECK(raster(5120, 1440, 1).w == 1707);
    CHECK(raster(1, 1, 2).w == 1 && raster(1, 1, 2).h == 1);
    CHECK(raster(1081, 1081, 2).h == 540);
    // (every output size the old policy took, its raster to the pixel: min(lines, max(1, h / 2)), width rounded)
    for (uint32_t h = 1; h <= 2400; h += 7)
        for (uint32_t w : {h, h * 4 / 3 + 1, h * 16 / 9, h * 21 / 9 + 3}) {
            if (!w) continue;
            for (int c = 0; c < 3; c++) {
                const uint32_t lines[] = {240, 480, 720};
                const uint32_t eh = std::min(lines[c], std::max(1u, h / 2));
                const uint32_t ew = std::max(1u, (uint32_t)(((uint64_t)w * eh + h / 2) / h));
                const fx_list::StepSize r = raster(w, h, c);
                CHECK(r.w == ew && r.h == eh);
            }
        }
    // (the last pass and an output-sized one: the output's; a scale: rounded, at least 1)
    GameOutStep o{};
    CHECK(fx_list::step_size(o, false, 1920, 1080).w == 1920);
    o.size = GAME_OUT_SIZE_LINES, o.lines = 240;
    CHECK(fx_list::step_size(o, true, 1920, 1080).h == 1080 && fx_list::step_size(o, false, 1920, 1080).h == 240);
    o.size = GAME_OUT_SIZE_SCALE, o.scale = 0.5f;
    CHECK(fx_list::step_size(o, false, 1921, 1081).w == 961 && fx_list::step_size(o, false, 1, 1).h == 1);
    std::puts("PASS: the CRT mod's raster is the renderer's CRT raster, for every output size; output and scale sizes");
    return 0;
}
'''
    with tempfile.TemporaryDirectory(prefix="crt-policy-") as tmp:
        src, exe = Path(tmp) / "fixture.cpp", Path(tmp) / "fixture.exe"
        src.write_text(fixture, encoding="utf-8")
        subprocess.run([args.cxx, "-std=c++20", "-Wall", "-Wextra", "-Werror", "-I" + str(vk), "-I" + str(args.source),
                        str(src), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)
    replay = (vk / "vk_replay.cpp").read_text(encoding="utf-8")
    scale = (vk / "vk_framegen.cpp").read_text(encoding="utf-8")
    present = replay[replay.index("void present_image("):replay.index("static bool present_out(", replay.index("void present_image(") + 1)]
    assert present.index("framegen_scale(") < present.index("framegen_hdr(") < present.index("menu_record("), "output effects before HDR encode and Claysong overlays"
    present_fg = ("present_image(j.set->frame[f].image, fg.w, fg.h, nullptr, j.set->frame[f].view, "
                  "false, true, fg.color_format);")
    assert scale.count(present_fg) == 2, "both generated-frame schedules pass the colour format to the output stage"
    assert "headless_fx = framegen_scale(" in replay and "headless_fx ? headless_fx : src" in replay, "headless frames and bridge shots carry output effects"
    assert "fx_output_any(MKWVK_FX_STAGE_SDR, fx_present(pq))" in scale, "the SDR picture's output effects asked by how the game presents"
    assert "pq ? MKWVK_FX_PRESENT_NATIVE" in scale, "Native PQ never enters an SDR output effect"
    print("PASS: output-stage ordering and headless capture wiring (source checks, not GPU pixels)")


if __name__ == "__main__":
    main()
