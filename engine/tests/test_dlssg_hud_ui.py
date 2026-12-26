"""The HUD alone for NVIDIA DLSS Frame Generation's UI recomposition (shaders/fg_hud_ui.comp, #1075, RX_VK_DLSS_FG_UIR=1).

With UI recomposition asked at its feature's creation, NGX makes its frames from the HUD-less picture alone and lays the
UI it is given back over each of them, as backbuffer = ui + (1 - ui.a) * hudless (nvsdk_ngx_defs_dlssg.h: the UI's colour
premultiplied by its alpha). fg_hud_ui.comp makes that UI from this frame's mask and HUD-less copy (shaders/fg_hud.comp)
and the HUD layer (shaders/fg_hud_layer.comp: the game blends its HUD as B + T * scene). hud_ui is compiled here as C++
and checked:
  - no HUD: nothing (0 colour, 0 alpha), so NGX's made frame is its own there;
  - the HUD where its see-through amount T is not known yet: alpha 1, the frame as presented (halo and all, as FSR 3.1's
    composite has it there);
  - T known: alpha 1 - T, and ui + T * hudless is the frame as presented, so the HUD's glows, shadows and the minimap
    let each made frame's own scene through;
  - the packed SDR layer read back (unpack_layer, the same as fg_hud_composite.comp's) gives T to within its step.
And its recipe: gen-shaders compiles it (gpu/vk/shaders/recipes.toml) into fg_hud_ui_comp_spv.h.

python -I -B tests/test_dlssg_hud_ui.py [--cxx g++]
"""
import argparse
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}"]

ROOT = Path(__file__).resolve().parents[1]
SHADERS = ROOT / "gpu" / "vk" / "shaders"
COMP = SHADERS / "fg_hud_ui.comp"


# (just enough of GLSL for hud_ui, unpack_layer and pack_layer: a vec4's .rgb and .a as fields)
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
struct vec4 {
    vec3 rgb;
    float a;
    vec4() : rgb(), a(0) {}
    explicit vec4(float v) : rgb(v), a(v) {}
    vec4(float x, float y, float z, float w) : rgb(x, y, z), a(w) {}
    vec4(vec3 v, float w) : rgb(v), a(w) {}
};
static vec3 operator+(vec3 a, vec3 b) { return {a.r + b.r, a.g + b.g, a.b + b.b}; }
static vec3 operator-(vec3 a, vec3 b) { return {a.r - b.r, a.g - b.g, a.b - b.b}; }
static vec3 operator*(float s, vec3 a) { return {s * a.r, s * a.g, s * a.b}; }
static vec3 operator*(vec3 a, vec3 b) { return {a.r * b.r, a.g * b.g, a.b * b.b}; }
static float clamp(float v, float lo, float hi) { return v < lo ? lo : v > hi ? hi : v; }
static vec3 clamp(vec3 v, float lo, float hi) { return {clamp(v.r, lo, hi), clamp(v.g, lo, hi), clamp(v.b, lo, hi)}; }
static vec3 sqrt(vec3 v) { return {std::sqrt(v.r), std::sqrt(v.g), std::sqrt(v.b)}; }
'''

FIXTURE = r'''
static int bad = 0;
static void need(bool ok, const char* what, double a, double b) {
    if (!ok) bad++, std::printf("FAIL: %s (%.6g against %.6g)\n", what, a, b);
}
static float far(vec3 a, vec3 b) { return std::fmax(std::fabs(a.r - b.r), std::fmax(std::fabs(a.g - b.g), std::fabs(a.b - b.b))); }

int main() {
    const vec3 shown{0.62f, 0.48f, 0.31f}, hudless{0.20f, 0.35f, 0.50f};
    // (no HUD: nothing, whatever the layer says)
    for (const float t : {-1.0f, 0.0f, 0.5f, 1.0f}) {
        const vec4 u = hud_ui(shown, shown, false, t);
        need(u.a == 0 && u.rgb.r == 0 && u.rgb.g == 0 && u.rgb.b == 0, "no HUD: the UI is not empty", u.a, 0);
    }
    // (the HUD, T not known yet: the frame as presented, opaque)
    {
        const vec4 u = hud_ui(shown, hudless, true, -1.0f);
        need(u.a == 1 && far(u.rgb, shown) == 0, "T unknown: the UI is not the presented pixel, opaque", u.a, 1);
    }
    // (T known: alpha 1 - T, and NGX's recomposition of this frame's HUD-less colour gives the frame back)
    for (const float t : {0.0f, 0.25f, 0.6f, 0.9f, 1.0f}) {
        const vec3 b{0.30f * (1 - t), 0.10f * (1 - t), 0.05f * (1 - t)};   // (the HUD's own colour, B: dimmer as it fades)
        const vec3 presented = b + t * hudless;
        const vec4 u = hud_ui(presented, hudless, true, t);
        need(std::fabs(u.a - (1 - t)) < 1e-6f, "T known: the UI's alpha is not 1 - T", u.a, 1 - t);
        need(far(u.rgb + (1 - u.a) * hudless, presented) < 1e-6f, "ui + (1 - a) * hudless is not the presented frame",
             far(u.rgb + (1 - u.a) * hudless, presented), 0);
        need(far(u.rgb, b) < 1e-6f, "the UI's colour is not the HUD's own (B, premultiplied)", far(u.rgb, b), 0);
    }
    // (out of range: T past 1 is 1 (alpha 0), a colour below 0 is 0)
    {
        const vec4 u = hud_ui(vec3(0.1f), vec3(0.5f), true, 1.5f);
        need(u.a == 0 && u.rgb.r == 0, "T past 1, or a colour below 0, is not clamped", u.a, 0);
    }
    // (the packed SDR layer, read back: T to within a step of its 254, and an unknown one unknown)
    for (int i = 0; i <= 20; i++) {
        const float t = i / 20.0f;
        const vec4 p = pack_layer(vec4(vec3(0.3f), t));
        const vec4 q(std::round(p.rgb.r * 255) / 255, std::round(p.rgb.g * 255) / 255, std::round(p.rgb.b * 255) / 255,
                     std::round(p.a * 255) / 255);   // (as the RGBA8 image keeps it)
        const vec4 l = unpack_layer(q);
        need(std::fabs(l.a - t) <= 0.5f / 254 + 1e-6f, "the packed layer's T read back", l.a, t);
    }
    need(unpack_layer(pack_layer(vec4(vec3(0.3f), -1.0f))).a < 0, "an unknown T packed is read back as known", 0, 0);
    need(unpack_layer(vec4(0, 0, 0, 1)).a == 1, "no HUD in the packed layer is not T = 1", 0, 1);
    if (bad) return 1;
    std::puts("fg_hud_ui: ok");
    return 0;
}
'''


def cut(text, sig):
    return "\nstatic " + block(text, sig)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    a = p.parse_args()
    # (its SPIR-V header is made by gen-shaders from gpu/vk/shaders/recipes.toml, not checked in)
    recipe = '{ name = "fg_hud_ui_comp", source = "fg_hud_ui.comp", target = "vulkan1.3" }'
    if not COMP.exists() or recipe not in (SHADERS / "recipes.toml").read_text(encoding="utf-8"):
        raise SystemExit("%s or its recipe is missing: DLSS-G's UI recomposition has no HUD to lay back (#1075)" % COMP.name)
    ui = COMP.read_text(encoding="utf-8")
    layer = (SHADERS / "fg_hud_layer.comp").read_text(encoding="utf-8")
    composite = (SHADERS / "fg_hud_composite.comp").read_text(encoding="utf-8")
    body = block(ui, "void main()")
    for need, why in (("const bool hud = texelFetch(mask, g, 0).a < 0.5;", "the HUD is not where the mask's alpha is 0"),
                      ("if (pc.kind == 2) l = unpack_layer(l);", "the packed SDR layer is not unpacked"),
                      ("imageStore(ui, g, hud_ui(texelFetch(shown, g, 0).rgb, texelFetch(hudless, g, 0).rgb, hud, t));",
                       "main does not write hud_ui of the frame and its HUD-less copy")):
        if need not in body:
            raise SystemExit("fg_hud_ui.comp: " + why)
    # (the packed layer is read as the composite reads it: one packing, fg_hud_layer.comp's pack_layer)
    if block(ui, "vec4 unpack_layer(") != block(composite, "vec4 unpack_layer("):
        raise SystemExit("fg_hud_ui.comp: unpack_layer is not fg_hud_composite.comp's")
    fixture = SHIM + cut(ui, "vec4 unpack_layer(") + cut(ui, "vec4 hud_ui(") + cut(layer, "vec4 pack_layer(") + FIXTURE
    with tempfile.TemporaryDirectory(prefix="fg-hud-ui-") as tmp:
        cpp, exe = Path(tmp) / "fixture.cpp", Path(tmp) / "fixture"
        cpp.write_text(fixture, encoding="utf-8")
        subprocess.run([a.cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function", str(cpp), "-o",
                        str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
