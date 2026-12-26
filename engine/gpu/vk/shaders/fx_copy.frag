#version 450
// (claysong) An output effect's split (Effect.setSplit, gpu/vk/vk_effects.cpp): the picture it was given, as it is, drawn
// into its last image left of the divider, the effect's last pass right of it: a live before/after on the frame itself.
layout(set = 0, binding = 0) uniform sampler2D picture;
layout(location = 0) out vec4 color;
layout(push_constant) uniform P { vec4 size; } pc;   // (the image's: width, height, 1/width, 1/height)
void main() { color = vec4(textureLod(picture, gl_FragCoord.xy * pc.size.zw, 0.0).rgb, 1.0); }
