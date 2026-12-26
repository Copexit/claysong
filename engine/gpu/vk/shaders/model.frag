#version 450
// (claysong) The world layer's models' fragments (gpu/vk/vk_world_layer.cpp draw_models): the part's base colour (its factor,
// its texture sampled as linear colour), its alpha as the part's mode takes it (opaque, masked at its cutoff, blended), lit
// by one light from above (not the game's lights: an overlay object, the spec's 10.1), then tested against the scene's
// depth at its pixel as world.frag tests the shapes (the same bias; hidden, or a third of its alpha, by its occlude mode).
layout(set = 0, binding = 1) uniform sampler2D tex;     // (the part's base colour texture, or a white texel)
layout(set = 0, binding = 2) uniform sampler2D depth;   // (the scene's depth, its depth aspect; texelFetch only)
layout(push_constant) uniform P {
    layout(row_major) mat4 vp;
    vec4 js;      // jitter, the picture's size (px)
    vec4 proj;    // p00, p11, the depth model's a and b: device depth = a + b / distance
    vec4 scene;   // the scene's depth size (texels), the picture's lines / 1080
    uint draw;
} pc;
layout(location = 0) in vec4 v_color;
layout(location = 1) in vec2 v_uv;
layout(location = 2) in float v_dist;
layout(location = 3) in vec3 v_normal;
layout(location = 4) flat in uint v_flags;
layout(location = 5) flat in vec2 v_alpha;
layout(location = 0) out vec4 color;

const vec3 kLight = vec3(0.3119, 0.8733, 0.3743);   // (normalize(0.35, 0.98, 0.42): from above, a little to the side)

float bias(float dist) { return 0.05 + 0.004 * dist; }

void main() {
    vec3 rgb = v_color.rgb;
    float a = v_alpha.x;
    if ((v_flags & 16u) != 0u) {
        const vec4 t = texture(tex, v_uv);
        rgb *= t.rgb;
        a *= t.a;
    }
    const uint mode = (v_flags >> 2) & 3u;
    if (mode == 1u && a < v_alpha.y) discard;
    if (mode != 2u) a = 1.0;
    // (two-sided: a face seen from behind is lit as its other side)
    vec3 n = normalize(v_normal);
    if (!gl_FrontFacing) n = -n;
    rgb *= 0.45 + 0.55 * max(dot(n, kLight), 0.0);
    a *= v_color.a;
    const uint occlude = v_flags & 3u;
    if (occlude != 2u) {
        const ivec2 at = clamp(ivec2(floor(gl_FragCoord.xy / pc.js.zw * pc.scene.xy)), ivec2(0), ivec2(pc.scene.xy) - 1);
        const float d = texelFetch(depth, at, 0).r;
        const float den = d - pc.proj.z;
        const float v = abs(den) < 1e-12 ? 1e30 : pc.proj.w / den;
        const float scene = v > 0.0 ? v : 1e30;
        if (scene < v_dist - bias(v_dist)) a *= occlude == 1u ? 1.0 / 3.0 : 0.0;
    }
    if (a < 0.002) discard;
    color = vec4(rgb, a);
}
