stb_truetype 1.26 and stb_rect_pack 1.01 by Sean Barrett, as Dear ImGui v1.92.9b ships them (imstb_truetype.h,
imstb_rectpack.h: "slightly modified", the changes marked [DEAR IMGUI]), from https://github.com/ocornut/imgui (tag
v1.92.9b, archive sha256 21d8a0a565e85dce943e375db00812c2f3f0ab21f3f0f7964e364a63422d7f99), unmodified.
stb's own licence (MIT or public domain, the user's choice) is at the end of each header; ImGui's MIT licence, for its
changes to them: LICENSE.txt.

Kept from the rest of Dear ImGui when the renderer stopped using it (#2434): the renderer's painter rasterizes its glyphs
with stb_truetype (gpu/vk/vk_paint.cpp, through vk_game_font.h), vk_game_font.h reads the game's fonts with it, and the world
layer bakes its letters with it (gpu/vk/vk_world_layer.cpp). Each includes it with STBTT_STATIC: a private copy a file.

upstream: https://github.com/ocornut/imgui/archive/refs/tags/v1.92.9b.tar.gz
upstream-sha256: 21d8a0a565e85dce943e375db00812c2f3f0ab21f3f0f7964e364a63422d7f99
upstream-root: imgui-1.92.9b

tree-sha256: b42c9b8f6965be918d459f2803dfd71061bfa4ce99590d57f5887d3044085e44
