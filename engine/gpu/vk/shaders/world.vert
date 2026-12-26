#version 450
// (claysong) The world layer's quads (gpu/vk/vk_world_layer.cpp): six vertices a quad, read from the frame's array. Its math is
// gpu/vk/world_layer.h's (project, clip_near, line_vertex, quad_vertex, distance_fade, srgb_linear), which
// tests/world_layer_test.cpp checks: keep the two the same.
struct Quad {
    vec4 a;    // xyz: a line's from, a billboard's point; w: a line's width (px at 1080 lines), a billboard's scale
    vec4 b;    // a line: xyz its to. A billboard: its corners in local units, x0 y0 x1 y1 (y up)
    vec4 uv;   // u0 v0 u1 v1
    vec4 d;    // far, fade
    uvec4 e;   // colour 0xRRGGBBAA (sRGB), flags
};
layout(std430, set = 0, binding = 0) readonly buffer Quads { Quad quads[]; };
layout(push_constant) uniform P {
    layout(row_major) mat4 vp;   // the scene's view-projection (vk_temporal.cpp's Camera::current)
    vec4 js;                     // its jitter (clip space), the picture's size (px)
    vec4 proj;                   // its projection's p00 and p11; the depth model's a and b (world_depth.h)
    vec4 scene;                  // the scene's depth size (texels), the picture's lines / 1080, unused
} pc;
layout(location = 0) out vec4 v_color;
layout(location = 1) out vec2 v_uv;
layout(location = 2) out float v_dist;
layout(location = 3) flat out uint v_flags;

const float kNear = 0.05;

vec4 project(vec3 p) {
    vec4 c = pc.vp * vec4(p, 1.0);
    c.xy -= pc.js.xy * c.w;
    return c;
}

float srgb_linear(float c) { return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4); }

void main() {
    const vec2 corners[6] = vec2[6](vec2(0, 0), vec2(1, 0), vec2(1, 1), vec2(0, 0), vec2(1, 1), vec2(0, 1));
    const uint i = uint(gl_VertexIndex) / 6u;
    const vec2 q = corners[uint(gl_VertexIndex) % 6u];
    const Quad it = quads[i];
    const vec2 size = pc.js.zw;
    const float px_scale = pc.scene.z;
    vec4 pos = vec4(2.0, 2.0, 0.0, 1.0);   // (degenerate: off the picture)
    float dist = 0.0;
    v_uv = vec2(0.0);
    if ((it.e.y & 3u) == 0u) {   // a line
        vec4 a = project(it.a.xyz), b = project(it.b.xyz);
        if (a.w >= kNear || b.w >= kNear) {
            if (a.w < kNear) a = mix(a, b, (kNear - a.w) / (b.w - a.w));
            else if (b.w < kNear) b = mix(b, a, (kNear - b.w) / (a.w - b.w));
            vec2 d = (b.xy / b.w - a.xy / a.w) * size * 0.5;   // (px)
            const float len = length(d);
            d = len > 1e-4 ? d / len : vec2(1.0, 0.0);
            const float half_w = it.a.w * px_scale * 0.5;
            const float side = q.y < 0.5 ? -1.0 : 1.0, along = q.x < 0.5 ? -1.0 : 1.0;
            const vec2 o = (vec2(-d.y, d.x) * side + d * along) * half_w;
            const vec4 c = q.x < 0.5 ? a : b;
            dist = c.w;
            pos = vec4(c.xy + o / (size * 0.5) * c.w, 0.0, c.w);
        }
    } else {   // a billboard, a letter, a text's background
        const vec4 c = project(it.a.xyz);
        v_uv = mix(it.uv.xy, it.uv.zw, q);
        if (c.w >= kNear) {
            const vec2 l = vec2(mix(it.b.x, it.b.z, q.x), mix(it.b.w, it.b.y, q.y));
            const vec2 o = (it.e.y & 64u) != 0u ? l * it.a.w * px_scale / (size * 0.5) * c.w : l * it.a.w * pc.proj.xy;
            dist = c.w;
            pos = vec4(c.xy + o, 0.0, c.w);
        }
    }
    float fade = dist < it.d.x ? (it.d.y > 0.0 ? min(1.0, (it.d.x - dist) / it.d.y) : 1.0) : 0.0;
    const uint rgba = it.e.x;
    v_color = vec4(srgb_linear(float(rgba >> 24) / 255.0), srgb_linear(float((rgba >> 16) & 255u) / 255.0),
                   srgb_linear(float((rgba >> 8) & 255u) / 255.0), float(rgba & 255u) / 255.0 * fade);
    v_dist = dist;
    v_flags = it.e.y;
    gl_Position = pos;
}
