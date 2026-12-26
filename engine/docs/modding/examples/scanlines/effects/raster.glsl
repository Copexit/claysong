#version 450
// Scanlines' first pass: the finished picture down to a low raster of lines (the effect's own image, at a size the mod
// chose), each line the picture's mean over its height. An output effect's pass (docs/modding/gfx.md#output-effects):
// `scene` is its input 0, the picture; SourceSize and OutputSize are filled by the renderer.
layout(set = 0, binding = 0) uniform sampler2D scene;
layout(location = 0) out vec4 color;
layout(push_constant) uniform Params {
    vec4 SourceSize;   // the picture: width, height, 1/width, 1/height
    vec4 OutputSize;   // this pass's image
} params;

void main() {
    const vec2 uv = gl_FragCoord.xy * params.OutputSize.zw;
    const float rows = params.SourceSize.y * params.OutputSize.w;   // (picture rows a line covers)
    vec3 sum = vec3(0.0);
    for (int i = 0; i < 8; i++) sum += texture(scene, vec2(uv.x, uv.y + ((float(i) + 0.5) / 8.0 - 0.5) * rows * params.SourceSize.w)).rgb;
    color = vec4(sum / 8.0, 1.0);
}
