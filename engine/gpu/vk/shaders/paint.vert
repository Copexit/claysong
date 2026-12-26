#version 450
// (claysong) The painter's triangles (gpu/vk/vk_paint.cpp): the overlays over the window's image, in its pixels.
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_col;   // (R8G8B8A8_UNORM: the colour as the painter wrote it for the target)
layout(push_constant) uniform P {
    vec2 scale;       // 2 / the target's size
    vec2 translate;   // -1, -1
} pc;
layout(location = 0) out vec4 v_col;
layout(location = 1) out vec2 v_uv;

void main() {
    v_col = a_col;
    v_uv = a_uv;
    gl_Position = vec4(a_pos * pc.scale + pc.translate, 0.0, 1.0);
}
