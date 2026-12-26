#version 450
// (claysong) The world layer's fragments (gpu/vk/vk_world_layer.cpp): its colour, its texture (none, the font's coverage, a
// mod's image, a World root's label), and the scene's depth under it, as gpu/vk/world_layer.h's bias, behind_scene,
// occluded_alpha and label_texel, which tests/world_layer_test.cpp checks: keep the two the same.
layout(set = 0, binding = 1) uniform sampler2D tex;     // (the group's: the font, an image, the labels' atlas, or a white texel)
layout(set = 0, binding = 2) uniform sampler2D depth;   // (the scene's depth, its depth aspect; texelFetch only)
layout(push_constant) uniform P {
    layout(row_major) mat4 vp;
    vec4 js;      // jitter, the picture's size (px)
    vec4 proj;    // p00, p11, the depth model's a and b: device depth = a + b / distance
    vec4 scene;   // the scene's depth size (texels), the picture's lines / 1080
} pc;
layout(location = 0) in vec4 v_color;
layout(location = 1) in vec2 v_uv;
layout(location = 2) in float v_dist;
layout(location = 3) flat in uint v_flags;
layout(location = 0) out vec4 color;

float bias(float dist) { return 0.05 + 0.004 * dist; }
float srgb_linear(float c) { return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4); }

void main() {
    vec4 c = v_color;
    const uint t = (v_flags >> 2) & 3u;
    if (t == 1u) c.a *= texture(tex, v_uv).r;
    else if (t == 2u) c *= texture(tex, v_uv);
    else if (t == 3u) {   // (a label: premultiplied in the atlas; its sRGB codes made linear unless sampled through an sRGB view)
        const vec4 s = texture(tex, v_uv);
        vec3 rgb = s.a > 0.0 ? min(s.rgb / s.a, vec3(1.0)) : vec3(0.0);
        if ((v_flags & 128u) == 0u) rgb = vec3(srgb_linear(rgb.r), srgb_linear(rgb.g), srgb_linear(rgb.b));
        c = vec4(c.rgb * rgb, c.a * s.a);
    }
    const uint mode = (v_flags >> 4) & 3u;
    if (mode != 2u) {
        const ivec2 at = clamp(ivec2(floor(gl_FragCoord.xy / pc.js.zw * pc.scene.xy)), ivec2(0), ivec2(pc.scene.xy) - 1);
        const float d = texelFetch(depth, at, 0).r;
        const float den = d - pc.proj.z;
        const float v = abs(den) < 1e-12 ? 1e30 : pc.proj.w / den;
        const float scene = v > 0.0 ? v : 1e30;
        if (scene < v_dist - bias(v_dist)) c.a *= mode == 1u ? 1.0 / 3.0 : 0.0;
    }
    if (c.a < 0.002) discard;
    color = c;
}
