#version 450
// (claysong) The world layer's models (gpu/vk/vk_world_layer.cpp draw_models): a mod's glTF mesh, its vertices pulled from
// the mesh's buffer by the index buffer's indices, placed by its draw's transform, projected with the scene's camera (its
// jitter taken out, as shaders/world.vert does). The depth it writes is its own (1 - kNear / distance: the models hide each
// other); the scene's depth is tested in model.frag, as world.frag tests it.
struct V {
    vec4 a;   // position xyz, normal x
    vec4 b;   // normal yz, uv
};
struct D {
    vec4 r0, r1, r2;   // the world from the model's space: 3 rows of 4, rotation and scale, then the position
    vec4 base;         // the part's base colour factor (linear)
    vec4 d;            // far, fade, the mask's cutoff
    uvec4 e;           // tint 0xRRGGBBAA (sRGB), flags (occlude 0-1, alpha mode 2-3, textured 4)
};
layout(std430, set = 0, binding = 0) readonly buffer Verts { V verts[]; };
layout(std430, set = 0, binding = 3) readonly buffer Draws { D draws[]; };
layout(push_constant) uniform P {
    layout(row_major) mat4 vp;   // the scene's view-projection
    vec4 js;                     // its jitter (clip space), the picture's size (px)
    vec4 proj;                   // p00, p11, the depth model's a and b (world_depth.h)
    vec4 scene;                  // the scene's depth size (texels), the picture's lines / 1080
    uint draw;                   // this draw's index in draws
} pc;
layout(location = 0) out vec4 v_color;   // tint times base colour (linear), the tint's alpha times the fade
layout(location = 1) out vec2 v_uv;
layout(location = 2) out float v_dist;
layout(location = 3) out vec3 v_normal;
layout(location = 4) flat out uint v_flags;
layout(location = 5) flat out vec2 v_alpha;   // the base colour's alpha, the mask's cutoff

const float kNear = 0.05;

float srgb_linear(float c) { return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4); }

void main() {
    const D d = draws[pc.draw];
    const V v = verts[gl_VertexIndex];
    const vec4 p = vec4(v.a.xyz, 1.0);
    const vec3 w = vec3(dot(d.r0, p), dot(d.r1, p), dot(d.r2, p));
    const vec3 n = vec3(v.a.w, v.b.xy);
    v_normal = vec3(dot(d.r0.xyz, n), dot(d.r1.xyz, n), dot(d.r2.xyz, n));   // (a scale the same on every axis)
    vec4 c = pc.vp * vec4(w, 1.0);
    c.xy -= pc.js.xy * c.w;
    const float dist = c.w;
    gl_Position = vec4(c.xy, c.w - kNear, c.w);   // (depth 1 - kNear / dist; nearer than kNear clipped)
    const float fade = dist < d.d.x ? (d.d.y > 0.0 ? min(1.0, (d.d.x - dist) / d.d.y) : 1.0) : 0.0;
    const uint rgba = d.e.x;
    const vec3 tint = vec3(srgb_linear(float(rgba >> 24) / 255.0), srgb_linear(float((rgba >> 16) & 255u) / 255.0),
                           srgb_linear(float((rgba >> 8) & 255u) / 255.0));
    v_color = vec4(tint * d.base.rgb, float(rgba & 255u) / 255.0 * fade);
    v_uv = v.b.zw;
    v_dist = dist;
    v_flags = d.e.y;
    v_alpha = vec2(d.base.a, d.d.z);
}
