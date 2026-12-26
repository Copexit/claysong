#version 450
// (claysong) The painter's colour (gpu/vk/vk_paint.cpp): the vertex's times its texture's. Coverage textures (glyphs) are R8
// images seen through a view swizzled to (1, 1, 1, R): white, their coverage as alpha. Blended straight alpha over the target.
layout(set = 0, binding = 0) uniform sampler2D tex;
layout(location = 0) in vec4 v_col;
layout(location = 1) in vec2 v_uv;
layout(location = 0) out vec4 o_col;

void main() {
    o_col = v_col * texture(tex, v_uv);
}
