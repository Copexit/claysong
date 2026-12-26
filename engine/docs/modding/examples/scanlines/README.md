# Scanlines

An output effect: the finished picture, the game's HUD included, shown as a low raster of lines, at present (after the
HUD and frame generation, before Claysong's own menu). Its lines (240 or 480) and its strength are settings in its page
of the Mods tab.

- `effects/raster.glsl` and `effects/lines.glsl` are its two passes ([docs/modding/gfx.md](../../gfx.md#output-effects)):
  the first draws an image of the mod's size, the second samples it (nearest, black outside) and the picture. The game
  compiles each `.glsl` when the effect is made (the mod ships no `.spv`).
- [src/main.ts](src/main.ts) makes it with `gfx.outputEffect()`, sets the strength with `set()` and makes it again when
  the lines change (they are the first pass's image's size).
- `test/scanlines.test.ts` runs it in the fake game (`Longshot.exe mod test`): `game.gfx.effects` is what the renderer
  would draw, each pass with its image, inputs and params.
