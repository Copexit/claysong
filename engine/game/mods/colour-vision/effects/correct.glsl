#version 450
// Colour vision's correction, an output effect's one pass (game/mods/colour-vision, docs/modding/gfx.md#output-effects):
// the finished picture recoloured for a red-green or blue-yellow colour vision deficiency, at present, after the CRT
// filter and before Claysong's overlays. Ported from the renderer's present pass (gpu/vk/shaders/colour_vision.frag and
// colour_vision.glsl, and hdr_encode.comp's correction in nits, until the mod's): the same functions, word for word.
//  - On the SDR picture (hdr 0): its colours as the display shows them, sRGB-encoded, are decoded to light, corrected in
//    Rec. 709 and encoded again.
//  - While the game presents HDR (hdr 1, the effect asks for nits): the light in nits, Rec. 2020, corrected in place up
//    to 10,000 nits, as the HDR pass corrected it before PQ.
// mode is the mod's: 1 Protan, 2 Deutan, 3 Tritan. OutputSize and hdr are the renderer's.
layout(set = 0, binding = 0) uniform sampler2D scene;
layout(location = 0) out vec4 colour;
layout(push_constant) uniform Params {
    vec4 OutputSize;
    float hdr;
    float mode;
} pc;

// Luminance-preserving, pixel-local error redistribution in linear display light.
// The error coefficients are rows of I-S from Machado et al.'s severity-1 Rec.709 simulation.
// The colour returned is corrected: move the error into a visible opponent axis and compress
// chroma toward neutral if it would leave the display gamut. Luminance and neutral greys stay fixed.
const vec3 cv_y709 = vec3(0.2126, 0.7152, 0.0722);
const vec3 cv_y2020 = vec3(0.2627, 0.6780, 0.0593);
const mat3 cv_to2020 = mat3(0.627404, 0.069097, 0.016392,
                           0.329283, 0.919540, 0.088013,
                           0.043313, 0.011362, 0.895595);
const mat3 cv_to709 = mat3(1.660491, -0.124550, -0.018151,
                          -0.587641, 1.132900, -0.100579,
                          -0.072850, -0.008349, 1.118730);
bool cv_enabled(int mode) { return mode >= 1 && mode <= 3; }

vec3 cv_decode_srgb(vec3 c) {
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), greaterThan(c, vec3(0.04045)));
}
vec3 cv_encode_srgb(vec3 c) {
    return mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, greaterThan(c, vec3(0.0031308)));
}
vec3 cv_correct(vec3 rgb, int mode, bool wide, float limit) {
    if (!cv_enabled(mode)) return rgb;
    const vec3 luma = wide ? cv_y2020 : cv_y709;
    const vec3 c = wide ? cv_to709 * rgb : rgb;
    const vec3 error_row = mode == 1 ? vec3(0.847714, 0.0, 0.204868)
                                    : mode == 2 ? vec3(0.632678, 0.0, 0.227968)
                                                : vec3(-0.004733, 0.0, 0.696100);
    // Subtract green explicitly so the rounded matrix coefficients preserve neutral colours.
    const float error = dot(c - c.g, error_row);
    const vec3 axis = mode == 3 ? vec3(1.0, -cv_y709.r / cv_y709.g, 0.0)
                               : vec3(-cv_y709.b / (1.0 - cv_y709.b), -cv_y709.b / (1.0 - cv_y709.b), 1.0);
    const vec3 shift = wide ? cv_to2020 * axis : axis;
    const vec3 corrected = rgb + 0.75 * error * (shift - dot(shift, luma));
    const float y = dot(rgb, luma);
    const vec3 chroma = corrected - y;
    const float low = min(chroma.r, min(chroma.g, chroma.b));
    const float high = max(chroma.r, max(chroma.g, chroma.b));
    const float scale = min(1.0, min(y / max(-low, 1e-9), (limit - y) / max(high, 1e-9)));
    return clamp(y + max(scale, 0.0) * chroma, 0.0, limit);
}

void main() {
    const int mode = int(pc.mode);
    if (pc.hdr > 0.5) {
        // (the nits image is the output's size: each pixel its own)
        const vec3 nits = texelFetch(scene, ivec2(gl_FragCoord.xy), 0).rgb;
        colour = vec4(cv_correct(max(nits, vec3(0.0)), mode, true, 10000.0), 1.0);
        return;
    }
    const vec2 t = gl_FragCoord.xy * pc.OutputSize.zw;
    const vec4 pixel = textureLod(scene, t, 0.0);
    const vec3 encoded = clamp(pixel.rgb, 0.0, 1.0);
    const vec3 corrected = cv_correct(cv_decode_srgb(encoded), mode, false, 1.0);
    colour = vec4(cv_encode_srgb(corrected), pixel.a);
}
