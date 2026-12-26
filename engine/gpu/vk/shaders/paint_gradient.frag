#version 450
// (claysong) The painter's per-pixel fills (gpu/vk/vk_paint.cpp): a radial gradient (List::AddGradient, target.w 0) or a
// rounded rect's shadow (List::AddShadow, target.w 1).
//
// The shadow: the rect's fill blurred by a Gaussian of sigma, in closed form (Evan Wallace's: the erf across x, four
// samples of the Gaussian down y), the same cost whatever the blur, no pass of its own; its alpha dithered as the
// gradient's colour is, so a wide, faint shadow shows no bands; each quadrant its own corner's radius (as
// game/crates/ui/src/reference.rs `shadow`, the CPU reference). The vertex's uv is the pixel's place from the rect's
// middle, px; `centre` its colour, already the target's (vk_paint.cpp); `outside` (half width, half height, sigma, top
// left radius); `target` (top right, bottom right radii, the step, 1 + the bottom left radius).
//
// The gradient: its two colours
// mixed in sRGB encoding by (1 - t^2)^2, t the pixel's distance from the centre in radii (the vertex's uv), made what the
// target wants and dithered by half of its step either way (interleaved gradient noise), so a faint, wide gradient shows
// no bands. Worked out in full precision here: the painter's 8-bit vertex colours are for flat shapes. The CPU reference
// is game/crates/ui/src/reference.rs `gradient`.
layout(push_constant) uniform P {
    layout(offset = 16) vec4 centre;   // (sRGB-encoded, straight alpha)
    vec4 outside;                      // (likewise)
    vec4 target;   // x: 0 an sRGB-encoded image, 1 an sRGB view (linear written), 2 HDR10; y: its paper white, nits; z: its
                   // step; w: 0 a gradient (a shadow's: see above, w past 0.5)
} pc;
layout(location = 0) in vec4 v_col;   // (the alpha alone: the list's fades and the quad's fringe)
layout(location = 1) in vec2 v_uv;
layout(location = 0) out vec4 o_col;

vec3 linear_of(vec3 c) { return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), greaterThan(c, vec3(0.04045))); }
// (as vk_paint.cpp hdr10_of: Rec. 709 to Rec. 2020, 1 the paper white, ST 2084)
vec3 hdr10_of(vec3 c, float white) {
    const mat3 to2020 = mat3(0.6274, 0.0691, 0.0164, 0.3293, 0.9195, 0.0880, 0.0433, 0.0114, 0.8956);
    const vec3 y = pow(clamp(to2020 * linear_of(c) * white / 10000.0, 0.0, 1.0), vec3(0.1593017578125));
    return pow((0.8359375 + 18.8515625 * y) / (1.0 + 18.6875 * y), vec3(78.84375));
}

// (an erf good to 5e-4, both lanes at once)
vec2 erf2(vec2 x) {
    const vec2 s = sign(x), a = abs(x);
    vec2 t = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    t *= t;
    return s - s / (t * t);
}
// (the blurred rect's cover across x at height y: its row's span, rounded at the corners, through the erf)
float shadow_x(float x, float y, float sigma, float corner, vec2 half_size) {
    const float delta = min(half_size.y - corner - abs(y), 0.0);
    const float curved = half_size.x - corner + sqrt(max(0.0, corner * corner - delta * delta));
    const vec2 integral = 0.5 + 0.5 * erf2((x + vec2(-curved, curved)) * (sqrt(0.5) / sigma));
    return integral.y - integral.x;
}
float shadow(vec2 p, vec2 half_size, float corner, float sigma) {
    const float low = p.y - half_size.y, high = p.y + half_size.y;
    const float start = clamp(-3.0 * sigma, low, high), end = clamp(3.0 * sigma, low, high);
    const float step = (end - start) / 4.0;
    float y = start + step * 0.5, value = 0.0;
    for (int i = 0; i < 4; i++) {
        value += shadow_x(p.x, p.y - y, sigma, corner, half_size) * exp(-(y * y) / (2.0 * sigma * sigma)) * step;
        y += step;
    }
    return value / (sqrt(6.2831853) * sigma);
}

void main() {
    const float noise = fract(52.982918 * fract(dot(floor(gl_FragCoord.xy), vec2(0.06711056, 0.00583715)))) - 0.5;
    if (pc.target.w > 0.5) {
        const vec2 half_size = pc.outside.xy;
        const float sigma = max(pc.outside.z, 0.25);
        const float r = v_uv.x < 0.0 ? (v_uv.y < 0.0 ? pc.outside.w : pc.target.w - 1.0)
                                     : (v_uv.y < 0.0 ? pc.target.x : pc.target.y);
        const float corner = min(r, min(half_size.x, half_size.y));
        // (the cover in full precision, its alpha dithered by half the target's step either way)
        const float a = clamp(pc.centre.a * shadow(v_uv, half_size, corner, sigma) + noise * pc.target.z, 0.0, 1.0);
        o_col = vec4(pc.centre.rgb, a * v_col.a);
        return;
    }
    const float u = max(1.0 - dot(v_uv, v_uv), 0.0);
    const vec4 m = mix(vec4(pc.outside.rgb * pc.outside.a, pc.outside.a), vec4(pc.centre.rgb * pc.centre.a, pc.centre.a), u * u);
    vec3 c = m.a > 0.0 ? m.rgb / m.a : vec3(0.0);
    if (pc.target.x > 1.5) c = hdr10_of(c, pc.target.y);
    c = clamp(c + noise * pc.target.z, 0.0, 1.0);
    if (pc.target.x > 0.5 && pc.target.x < 1.5) c = linear_of(c);   // (the view encodes it again, the dither with it)
    o_col = vec4(c, m.a * v_col.a);
}
