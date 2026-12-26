"""The colour vision correction: the Insert menu palette's (gpu/vk/colour_vision.h, the renderer's CPU copy) by reference
colours, luminance and gamut, and the Colour vision mod's output effect (game/mods/colour-vision/effects/correct.glsl): the
same coefficients and axis as the CPU copy, its SDR branch decoding, correcting in Rec. 709 and encoding again, its nits
branch correcting in Rec. 2020 up to 10,000 nits, and the .glsl.spv the build compiles (gen/shaders,
gen-shaders) made from it as it is (glslang's -g source).
tests/test_output_fx_parity.py runs it on a GPU against the renderer's old passes."""
import argparse
from pathlib import Path
import subprocess
import tempfile

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
SHADERS = ROOT / "gpu" / "vk" / "shaders"
MOD = ROOT / "game" / "mods" / "colour-vision"

PROGRAM = r"""
#include "gpu/vk/colour_vision.h"
#include <cassert>

using mkwvk::colour_vision::correct_srgb;
using Pixel = std::array<float, 3>;

float luminance(Pixel rgb) {
    for (auto& c : rgb) c = c <= 0.04045f ? c / 12.92f : std::pow((c + 0.055f) / 1.055f, 2.4f);
    return 0.2126f * rgb[0] + 0.7152f * rgb[1] + 0.0722f * rgb[2];
}

int main() {
    const Pixel input{0.76f, 0.39f, 0.57f};
    // Independent reference: apply the full simulation error row to linear Rec.709 and redistribute
    // the lost signal along the respective luminance-neutral opponent axis, at strength 0.75.
    const Pixel expected[] = {{0.745760f, 0.355311f, 0.780403f},
                              {0.748959f, 0.363379f, 0.740211f},
                              {0.809244f, 0.352167f, 0.570000f}};
    for (int mode : {-1, 0, 4, 999}) assert(correct_srgb(input, mode) == input);
    for (int mode = 1; mode <= 3; ++mode) {
        const auto output = correct_srgb(input, mode);
        for (int channel = 0; channel < 3; ++channel)
            assert(std::abs(output[channel] - expected[mode - 1][channel]) < 2e-6f);
        for (float gray : {0.0f, 0.04f, 0.5f, 1.0f})
            for (float c : correct_srgb({gray, gray, gray}, mode)) assert(std::abs(c - gray) < 2e-6f);
        for (int r = 0; r <= 4; ++r) {
            for (int g = 0; g <= 4; ++g) {
                for (int b = 0; b <= 4; ++b) {
                    const Pixel sample{r / 4.0f, g / 4.0f, b / 4.0f};
                    const auto corrected = correct_srgb(sample, mode);
                    for (float c : corrected) assert(c >= 0.0f && c <= 1.0f);
                    assert(std::abs(luminance(sample) - luminance(corrected)) < 2e-6f);
                }
            }
        }
    }
}
"""


def spirv_source(data):
    """The GLSL a SPIR-V module keeps (glslang's -g: OpSource's string, then OpSourceContinued's)"""
    words = [int.from_bytes(data[i:i + 4], "little") for i in range(0, len(data) - len(data) % 4, 4)]
    assert len(words) > 5 and words[0] == 0x07230203, "not SPIR-V"

    def text(ws):
        raw = b"".join(w.to_bytes(4, "little") for w in ws)
        return raw.split(b"\0", 1)[0].decode("utf-8")
    out, at = None, 5
    while at < len(words):
        n, op = words[at] >> 16, words[at] & 0xFFFF
        assert n > 0, "damaged SPIR-V"
        if op == 3 and n > 4:
            out = text(words[at + 4:at + n])
        elif op == 2 and out is not None:
            out += text(words[at + 1:at + n])
        at += n
    # (glslang's own lines before the source, up to "#line 1", as api::spirv::source drops them)
    if out is not None and "#line 1\n" in out:
        out = out[out.index("#line 1\n") + 8:]
    return out


def check_shader():
    glsl = MOD / "effects" / "correct.glsl"
    text = glsl.read_text(encoding="utf-8")
    cpu = (ROOT / "gpu/vk/colour_vision.h").read_text(encoding="utf-8")
    for row in ("0.847714", "0.204868", "0.632678", "0.227968", "-0.004733", "0.696100"):
        assert row in text and row in cpu, f"the error rows differ: {row}"
    for line in ("const float error = dot(c - c.g, error_row);",
                 "const vec3 corrected = rgb + 0.75 * error * (shift - dot(shift, luma));",
                 "const float scale = min(1.0, min(y / max(-low, 1e-9), (limit - y) / max(high, 1e-9)));",
                 "colour = vec4(cv_correct(max(nits, vec3(0.0)), mode, true, 10000.0), 1.0);",
                 "const vec3 corrected = cv_correct(cv_decode_srgb(encoded), mode, false, 1.0);",
                 "colour = vec4(cv_encode_srgb(corrected), pixel.a);"):
        assert line in text, f"correct.glsl: {line}"
    # (compiled by gen-shaders into gen/shaders: nothing compiled is checked in)
    compiled = ROOT / "gen/shaders/mods/colour-vision/effects/correct.glsl.spv"
    assert not (MOD / "effects" / "correct.glsl.spv").exists(), "correct.glsl.spv is checked in: the build compiles it"
    assert compiled.is_file(), "gen/shaders has no correct.glsl.spv: mise run shaders (cargo run -q --locked -p gen-shaders -- all --pinned)"
    kept = spirv_source(compiled.read_bytes())
    assert kept is not None and kept.replace("\r\n", "\n") == text.replace("\r\n", "\n"), \
        "gen/shaders' correct.glsl.spv was not compiled from correct.glsl as it is: mise run shaders"
    assert not (SHADERS / "colour_vision.frag").exists() and not (SHADERS / "colour_vision.glsl").exists(), \
        "the renderer's own colour vision pass is back"
    assert "colour_vision" not in (SHADERS / "hdr_encode.comp").read_text(encoding="utf-8"), "the HDR pass corrects again"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cxx", default="c++")
    args = parser.parse_args()
    check_shader()
    with tempfile.TemporaryDirectory() as folder:
        temp = Path(folder)
        source = temp / "fixture.cpp"
        source.write_text(PROGRAM, encoding="utf-8")
        binary = temp / "fixture.exe"
        subprocess.run([args.cxx, "-std=c++17", "-I", str(ROOT), str(source), "-o", str(binary)], check=True)
        subprocess.run([str(binary)], check=True)
    print("PASS: colour vision identities, reference colours, luminance, gamut, and the mod's shader and its SPIR-V")


if __name__ == "__main__":
    main()
