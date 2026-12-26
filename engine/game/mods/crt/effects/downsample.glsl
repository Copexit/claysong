#version 450
// Claysong's virtual CRT raster: an area-weighted box over the finished SDR picture.
// Unlike a few bilinear taps, every covered source texel contributes its actual overlap.
// This also handles magnification on either axis: a footprint may be smaller than one source texel.
// The CRT filter mod's first pass (game/mods/crt, docs/modding/gfx.md#output-effects): the picture into the raster's own
// image, RGBA8 at a size the mod chose (OutputSize, the renderer's). Ported from the renderer's compute shader
// (gpu/vk/shaders/crt_downsample.comp until the mod's): the same footprint, weights, order of sums and normalization;
// the loops counted, as the effect template asks, over at most 32 texels each way (31 source texels a raster pixel:
// a 7,440-line output at 240 lines), each stopping at the footprint's end as the compute loop's bound did.
layout(set = 0, binding = 0) uniform sampler2D src;
layout(location = 0) out vec4 color;
layout(push_constant) uniform P { vec4 OutputSize; } pc;

void main() {
    const ivec2 pixel = ivec2(gl_FragCoord.xy);
    const ivec2 targetSize = ivec2(pc.OutputSize.xy);

    const ivec2 sourceSize = textureSize(src, 0);
    const vec2 scale = vec2(sourceSize) / vec2(targetSize);
    const vec2 firstEdge = vec2(pixel) * scale;
    // Keep the final footprint inside the source despite floating-point rounding.
    const vec2 lastEdge = min(vec2(pixel + ivec2(1)) * scale, vec2(sourceSize));
    const ivec2 first = ivec2(floor(firstEdge));
    const ivec2 end = min(ivec2(ceil(lastEdge)), sourceSize);
    vec3 sum = vec3(0.0);
    for (int dy = 0; dy < 32; ++dy) {
        const int y = first.y + dy;
        if (y >= end.y) break;
        const float wy = max(0.0, min(lastEdge.y, float(y + 1)) - max(firstEdge.y, float(y)));
        for (int dx = 0; dx < 32; ++dx) {
            const int x = first.x + dx;
            if (x >= end.x) break;
            const float wx = max(0.0, min(lastEdge.x, float(x + 1)) - max(firstEdge.x, float(x)));
            sum += texelFetch(src, ivec2(x, y), 0).rgb * (wx * wy);
        }
    }
    const vec2 extent = lastEdge - firstEdge;
    color = vec4(sum / (extent.x * extent.y), 1.0);
}
