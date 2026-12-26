#version 450
// Sepia Photo's tone: the picture's brightness in an old print's brown, with a soft dark edge. The effect template
// (docs/modding/gfx.md): the picture as `scene` (linear colour), uv across it, the params block by name, one output.
layout(set = 0, binding = 0) uniform sampler2D scene;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 color;
layout(push_constant) uniform Params {
    float amount;     // 0: the picture as it is, 1: all sepia
    float vignette;   // how dark the corners go, 0 to 1
    vec3 tint;        // the print's colour at full brightness
} params;

void main() {
    vec3 c = texture(scene, uv).rgb;
    float y = dot(c, vec3(0.2126, 0.7152, 0.0722));
    vec3 toned = mix(c, y * params.tint, params.amount);
    vec2 d = uv - 0.5;
    float edge = 1.0 - params.vignette * smoothstep(0.2, 0.75, dot(d, d) * 2.0);
    color = vec4(toned * edge, 1.0);
}
