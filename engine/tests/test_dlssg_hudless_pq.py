"""NVIDIA DLSS Frame Generation's HUD-less colour in Native HDR (shaders/fg_hudless_pq.comp, vk_framegen.cpp hudless_pq,
#1075).

In Native HDR the HUD copies are the game's linear picture and the frame presented is HDR10, so under the HUD the
HUD-less copy is encoded as HDR10: as the standards have it and as Claysong's own HDR10 output encodes a linear picture
(hdr_encode.comp's Expanded mode with no highlight gain, vk_paint.cpp hdr10_of), Rec. 709's primaries to Rec. 2020's
(ITU-R BT.2087), 1 at the paper white, then per channel ST 2084's PQ (ITU-R BT.2100) of the light over 10000 nits.
Checked:
  - rec2020 is BT.2087's matrix, worked out here from the two primaries' chromaticities and D65, to 4 digits; and it is
    hdr_encode.comp's to2020 and vk_paint.cpp hdr10_of's, digit for digit;
  - pq1's constants are hdr_encode.comp's; compiled as C++, pq1 is ST 2084 written out from its rational constants (0 to
    10000 nits), increasing, clamped;
  - pq_encode, compiled as C++, is that encode in doubles (PQ of max(0, the paper white times rec2020 of the colour) over
    10000) to a tenth of a code of 1023, on colours in and past the picture's range and below 0, at 80 to 500 nits;
And main: only the HUD's pixels written, the scene encoded at the paper white. And its recipe: gen-shaders compiles it
(gpu/vk/shaders/recipes.toml) into fg_hudless_pq_comp_spv.h.

python -I -B tests/test_dlssg_hudless_pq.py [--cxx g++]
"""
import argparse
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
SHADERS = ROOT / "gpu" / "vk" / "shaders"
COMP = SHADERS / "fg_hudless_pq.comp"
HDR_ENCODE = SHADERS / "hdr_encode.comp"



def rgb_to_xyz(primaries, white=(0.3127, 0.3290)):
    """an RGB space's matrix to CIE XYZ from its primaries' and its white's xy chromaticities (white at Y 1)"""
    cols = [(x / y, 1.0, (1 - x - y) / y) for x, y in primaries]
    p = [[cols[j][i] for j in range(3)] for i in range(3)]
    w = (white[0] / white[1], 1.0, (1 - white[0] - white[1]) / white[1])
    s = [sum(row[k] * w[k] for k in range(3)) for row in inverse(p)]   # (each primary's share of the white)
    return [[p[i][j] * s[j] for j in range(3)] for i in range(3)]


def inverse(m):
    a, b, c = m[0]
    d, e, f = m[1]
    g, h, i = m[2]
    det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    return [[(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det],
            [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det],
            [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det]]


def bt2087():
    """Rec. 709's primaries to Rec. 2020's (ITU-R BT.2087): BT.709's and BT.2020's chromaticities, D65 for both"""
    rec709 = rgb_to_xyz([(0.640, 0.330), (0.300, 0.600), (0.150, 0.060)])
    rec2020 = rgb_to_xyz([(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)])
    to = inverse(rec2020)
    return [[sum(to[i][k] * rec709[k][j] for k in range(3)) for j in range(3)] for i in range(3)]


def numbers(text):
    return [float(v) for v in re.findall(r"-?[0-9]+\.[0-9]+", text)]


# (just enough of GLSL for pq1, rec2020 and pq_encode)
SHIM = r'''
#include <cmath>
#include <cstdio>
#include <initializer_list>
struct vec3 {
    float r, g, b;
    vec3() : r(0), g(0), b(0) {}
    explicit vec3(float v) : r(v), g(v), b(v) {}
    vec3(float x, float y, float z) : r(x), g(y), b(z) {}
};
static vec3 operator*(vec3 a, float s) { return {a.r * s, a.g * s, a.b * s}; }
static float dot(vec3 a, vec3 b) { return a.r * b.r + a.g * b.g + a.b * b.b; }
static float clamp(float v, float lo, float hi) { return v < lo ? lo : v > hi ? hi : v; }
static vec3 max(vec3 a, vec3 b) { return {std::fmax(a.r, b.r), std::fmax(a.g, b.g), std::fmax(a.b, b.b)}; }
using std::pow;   // (GLSL's pow of floats; a double literal makes it the double one, as the shader's constants are)
'''

FIXTURE = r'''
static int bad = 0;
static void need(bool ok, const char* what, double a, double b) {
    if (!ok) bad++, std::printf("FAIL: %s (%.7g against %.7g)\n", what, a, b);
}
// (ST 2084's encode in doubles, its constants as the standard writes them)
static double st2084(double nits) {
    const double m1 = 2610.0 / 16384, m2 = 2523.0 / 4096 * 128, c1 = 3424.0 / 4096, c2 = 2413.0 / 4096 * 32,
                 c3 = 2392.0 / 4096 * 32, y = std::pow(std::fmin(nits, 10000.0) / 10000.0, m1);
    return std::pow((c1 + c2 * y) / (1 + c3 * y), m2);
}
// (the HDR10 encode in doubles, with hdr_encode.comp's to2020 (M, written in by the check): PQ of max(0, white * M c))
static double hdr10(const double c[3], double white, int row) {
    return st2084(std::fmax(0.0, white * (M[row][0] * c[0] + M[row][1] * c[1] + M[row][2] * c[2])));
}

int main() {
    for (const double nits : {0.0, 0.5, 100.0, 203.0, 1000.0, 10000.0})
        need(std::fabs(pq1((float)(nits / 10000.0)) - st2084(nits)) < 2e-5, "pq1 is not ST 2084", pq1((float)(nits / 10000)), st2084(nits));
    need(std::fabs(pq1(0.01f) - 0.50808) < 1e-4, "PQ of 100 nits is not 0.508", pq1(0.01f), 0.50808);
    for (int i = 1; i < 1000; i++) need(pq1(i / 1000.0f) > pq1((i - 1) / 1000.0f), "pq1 does not increase", i, 0);
    need(pq1(2.0f) == pq1(1.0f) && pq1(-1.0f) == pq1(0.0f), "pq1 is not clamped to 0..10000 nits", pq1(2.0f), pq1(1.0f));
    // (rec2020: M's rows, white stays white)
    const vec3 unit[3] = {vec3(1, 0, 0), vec3(0, 1, 0), vec3(0, 0, 1)};
    for (int col = 0; col < 3; col++) {
        const vec3 m = rec2020(unit[col]);
        need(std::fabs(m.r - M[0][col]) < 1e-7 && std::fabs(m.g - M[1][col]) < 1e-7 && std::fabs(m.b - M[2][col]) < 1e-7,
             "rec2020 is not hdr_encode.comp's to2020", m.r, M[0][col]);
    }
    const vec3 w = rec2020(vec3(1.0f));
    need(std::fabs(w.r - 1) < 1e-6f && std::fabs(w.g - 1) < 1e-6f && std::fabs(w.b - 1) < 1e-6f, "rec2020 of white is not white", w.r, 1);
    // (pq_encode: the HDR10 encode, to a tenth of a code of 1023, on colours in and past the picture's range, below 0 too)
    const double colours[][3] = {{1, 1, 1}, {0.05, 0.9, 0.1}, {0.8, 0.02, 0.01}, {0.1, 0.2, 0.95}, {3.0, 2.5, 0.4},
                                 {0.001, 0.0005, 0.002}, {-0.02, 0.3, 0.6}, {-0.5, 0.0, 0.0}, {12.0, 9.0, 7.0}};
    for (const float white : {80.0f, 203.0f, 400.0f, 500.0f})
        for (const auto& c : colours) {
            const vec3 e = pq_encode(vec3((float)c[0], (float)c[1], (float)c[2]), white);
            const float got[3] = {e.r, e.g, e.b};
            for (int row = 0; row < 3; row++)
                need(std::fabs(got[row] - hdr10(c, white, row)) < 0.1 / 1023, "pq_encode is not the HDR10 encode",
                     got[row], hdr10(c, white, row));
        }
    for (const float white : {80.0f, 400.0f}) {
        const vec3 e = pq_encode(vec3(1.0f), white);
        need(std::fabs(e.g - st2084(white)) < 2e-5, "the paper white is not PQ(white / 10000)", e.g, st2084(white));
    }
    if (bad) return 1;
    std::puts("fg_hudless_pq: ok");
    return 0;
}
'''


def cut(text, sig):
    return "\nstatic " + block(text, sig)


def shader_rows(pq):
    rows = re.findall(r"vec3\(([0-9.]+), ([0-9.]+), ([0-9.]+)\), c\)", block(pq, "vec3 rec2020("))
    return [[float(v) for v in r] for r in rows]


def hdr_encode_parts():
    """hdr_encode.comp's PQ constants (m1, m2, c1, c2, c3) and its to2020 as rows (GLSL's mat3 is by columns)"""
    text = HDR_ENCODE.read_text(encoding="utf-8")
    consts = dict(re.findall(r"\b(m1|m2|c1|c2|c3) = ([0-9.]+)", text))
    cols = numbers(re.search(r"to2020 = mat3\(([^)]*)\)", text).group(1))
    if len(consts) != 5 or len(cols) != 9:
        raise SystemExit("hdr_encode.comp: its PQ constants or its to2020 not found (%s, %s)" % (consts, cols))
    return {k: float(v) for k, v in consts.items()}, [[cols[3 * j + i] for j in range(3)] for i in range(3)]


def check_encode_text(pq):
    consts, to2020 = hdr_encode_parts()
    mine = shader_rows(pq)
    if mine != to2020:
        raise SystemExit("fg_hudless_pq.comp: rec2020 is not hdr_encode.comp's to2020 (%s against %s)" % (mine, to2020))
    std = bt2087()
    if any(abs(mine[i][j] - std[i][j]) > 5e-5 for i in range(3) for j in range(3)):
        raise SystemExit("fg_hudless_pq.comp: rec2020 is not BT.2087's matrix to 4 digits (%s against %s)" % (mine, std))
    body = [v for v in numbers(block(pq, "float pq1(")) if v not in (0.0, 1.0)]   # (but the clamp's and the 1 + c3 y)
    if sorted(body) != sorted(consts[k] for k in ("m1", "m2", "c1", "c2", "c3")):
        raise SystemExit("fg_hudless_pq.comp: pq1's constants are not hdr_encode.comp's (%s against %s)" % (body, consts))
    if "max(rec2020(c), vec3(0.0)) * white" not in block(pq, "vec3 pq_encode("):
        raise SystemExit("fg_hudless_pq.comp: pq_encode does not take light below 0 as none, as hdr_encode.comp does")
    # (the same primaries as Claysong's own HDR10 overlays, digit for digit)
    paint = (ROOT / "gpu/vk/vk_paint.cpp").read_text(encoding="utf-8")
    rows = re.findall(r"code\(([0-9.]+)f \* r \+ ([0-9.]+)f \* g \+ ([0-9.]+)f \* b\)", block(paint, "Col hdr10_of("))
    if [[float(v) for v in r] for r in rows] != mine:
        raise SystemExit("fg_hudless_pq.comp: rec2020 is not vk_paint.cpp hdr10_of's matrix (%s against %s)" % (mine, rows))
    return to2020


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    # (its SPIR-V header is made by gen-shaders from gpu/vk/shaders/recipes.toml, not checked in)
    recipe = '{ name = "fg_hudless_pq_comp", source = "fg_hudless_pq.comp", target = "vulkan1.3" }'
    if not COMP.exists() or recipe not in (SHADERS / "recipes.toml").read_text(encoding="utf-8"):
        raise SystemExit("%s or its recipe is missing: DLSS-G gets no HUD-less picture in Native HDR (#1075)" % COMP.name)
    pq = COMP.read_text(encoding="utf-8")
    body = block(pq, "void main()")
    if "if (scene != drawn) imageStore(hudless, g, vec4(pq_encode(scene, pc.white), 1.0));" not in body:
        raise SystemExit("fg_hudless_pq.comp: main does not write the HUD's pixels alone, the scene encoded at the paper white")
    to2020 = check_encode_text(pq)
    m = "static const double M[3][3] = {%s};\n" % ", ".join("{%s}" % ", ".join(repr(v) for v in r) for r in to2020)
    fixture = SHIM + "".join(cut(pq, f) for f in ("float pq1(", "vec3 rec2020(", "vec3 pq_encode(")) + m + FIXTURE
    with tempfile.TemporaryDirectory(prefix="fg-hudless-pq-") as tmp:
        cpp, exe = Path(tmp) / "fixture.cpp", Path(tmp) / "fixture"
        cpp.write_text(fixture, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", str(cpp), "-o",
                        str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
