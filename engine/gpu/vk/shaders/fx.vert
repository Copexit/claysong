#version 450
// (claysong) A screen effect's full-screen pass (gpu/vk/vk_effects.cpp): one triangle over the picture, and the effect
// template's uv (docs/modding/gfx.md): 0 to 1 across the picture, 0 at its top left.
layout(location = 0) out vec2 uv;
void main() {
    const vec2 p = vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2);
    uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
