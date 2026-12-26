#version 450
// Scanlines' second pass, at the output's size: the raster's lines (input 0, nearest, black outside) drawn with a dark
// gap between them, mixed with the picture itself (input 1) by the strength. On the SDR picture the colours are as the
// display shows them, sRGB-encoded; while the game presents HDR (the effect asks for nits) they are linear light in
// nits, so the line's shape is taken in light, and the picture's white is paperWhite.
layout(set = 0, binding = 0) uniform sampler2D raster;
layout(set = 0, binding = 1) uniform sampler2D picture;
layout(location = 0) out vec4 color;
layout(push_constant) uniform Params {
    vec4 SourceSize;   // the raster
    vec4 OutputSize;   // the output
    float hdr;         // 1: nits
    float paperWhite;  // SDR white's nits in HDR
    float strength;    // the mod's: 0 the picture as it is, 1 all lines
} params;

vec3 to_light(vec3 c) { return params.hdr > 0.5 ? c / params.paperWhite : pow(max(c, vec3(0.0)), vec3(2.2)); }
vec3 from_light(vec3 c) { return params.hdr > 0.5 ? c * params.paperWhite : pow(max(c, vec3(0.0)), vec3(1.0 / 2.2)); }

void main() {
    const vec2 uv = gl_FragCoord.xy * params.OutputSize.zw;
    const float f = fract(uv.y * params.SourceSize.y) - 0.5;   // (-0.5 to 0.5 across a line)
    const float beam = exp2(-8.0 * f * f * 4.0);
    const vec3 line = to_light(texture(raster, uv).rgb) * beam * 1.6;
    const vec3 pic = to_light(texture(picture, uv).rgb);
    color = vec4(from_light(mix(pic, line, params.strength)), 1.0);
}
