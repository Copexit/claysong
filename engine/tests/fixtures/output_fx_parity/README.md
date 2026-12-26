# The renderer's old CRT and colour-vision passes

Copies of the renderer's own passes as they were before the CRT filter and Colour vision became output effects of
their system mods (`game/mods/crt`, `game/mods/colour-vision`): `gpu/vk/shaders/crt_*.comp`, `colour_vision.frag`,
`colour_vision.glsl` and `hdr_encode.comp` at the change before it, the includes renamed `old_*`. They are test
fixtures only, never built into the game: `tests/test_output_fx_parity.py` runs them and the mods' shaders on a
Vulkan device over the same synthetic pictures and compares the pixels. The CRT adapters keep their upstream notices
(third_party/crt_shaders/PROVENANCE.md).
