#version 450
// Colour Filter's one pass, at the output's size: a grade with no LUT (exposure, contrast, saturation, a tint), then a
// look (sepia or black and white) and a vignette, over the finished picture. An output effect's pass
// (docs/modding/gfx.md#output-effects): `picture` is its input 0. On the SDR picture the colours are as the display
// shows them, sRGB-encoded; while the game presents HDR (the effect asks for nits) they are linear light in nits. The
// grade is taken in light either way, with the picture's white at 1.
layout(set = 0, binding = 0) uniform sampler2D picture;
layout(location = 0) out vec4 color;
layout(push_constant) uniform Params {
    vec4 OutputSize;    // the output: width, height, 1/width, 1/height
    float hdr;          // 1: nits
    float paperWhite;   // SDR white's nits in HDR
    float exposure;     // stops: 0 as it is, 1 twice as bright
    float contrast;     // 1 as it is, around mid grey
    float saturation;   // 1 as it is, 0 grey
    float look;         // 0 none, 1 sepia, 2 black and white
    float lookAmount;   // 0 the graded picture, 1 all the look
    float vignette;     // how dark the corners go, 0 to 1
    vec3 tint;          // multiplies the colour: white is none
} params;

// (the SDR picture's sRGB curve, exact: linear near black, a 2.4 power above)
vec3 srgb_decode(vec3 c) {
    c = max(c, vec3(0.0));
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(vec3(0.04045), c));
}
vec3 srgb_encode(vec3 c) {
    c = clamp(c, 0.0, 1.0);
    return mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), c));
}
vec3 to_light(vec3 c) { return params.hdr > 0.5 ? c / params.paperWhite : srgb_decode(c); }
vec3 from_light(vec3 c) { return params.hdr > 0.5 ? c * params.paperWhite : srgb_encode(c); }

// (luma: Rec.2020's weights for the HDR picture's primaries, Rec.709's (sRGB's) for SDR)
float luma(vec3 c) {
    return dot(c, params.hdr > 0.5 ? vec3(0.2627, 0.6780, 0.0593) : vec3(0.2126, 0.7152, 0.0722));
}

void main() {
    const vec2 uv = gl_FragCoord.xy * params.OutputSize.zw;
    vec3 c = to_light(texture(picture, uv).rgb) * exp2(params.exposure);
    // (contrast in log light, around mid grey: no clipping of the HDR highlights)
    const float grey = 0.18;
    c = grey * pow(max(c, vec3(1e-5)) / grey, vec3(params.contrast));
    const float y = luma(c);
    c = max(mix(vec3(y), c, params.saturation), vec3(0.0)) * params.tint;
    const float y2 = luma(c);
    vec3 looked = c;
    if (params.look > 1.5) looked = vec3(y2);
    else if (params.look > 0.5) looked = y2 * vec3(1.07, 0.74, 0.43);   // (an old print's brown)
    c = mix(c, looked, params.lookAmount);
    // (round on any screen: the distance across scaled by the output's width over its height)
    const vec2 d = (uv - 0.5) * vec2(params.OutputSize.x * params.OutputSize.w, 1.0);
    c *= 1.0 - params.vignette * smoothstep(0.2, 0.75, dot(d, d) * 2.0);
    color = vec4(from_light(c), 1.0);
}
