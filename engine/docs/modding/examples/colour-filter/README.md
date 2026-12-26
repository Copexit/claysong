# Colour Filter

An output effect: a colour filter for the whole screen, the game's HUD included, at present. A grade with no LUT
(exposure, contrast, saturation, a tint), a look (none, sepia, black and white) with its strength, and a vignette, each
a setting in its page of the Mods tab, with a before/after split.

- `effects/grade.glsl` is its one pass ([docs/modding/gfx.md](../../gfx.md#output-effects)): it samples the picture,
  takes it to light (sRGB decoded, or nits over the paper white in HDR), grades it and encodes it back. The game
  compiles it when the effect is made (the mod ships no `.spv`).
- [src/main.ts](src/main.ts) makes it with `gfx.outputEffect()` and sets its params by name with `set()` when a setting
  changes; the tint, a `color` setting, goes in as a `vec3`.
- `test/filter.test.ts` runs it in the fake game (`Longshot.exe mod test`): `game.gfx.effects` is what the renderer
  would draw, the pass with its params.

A LUT would be one more input; this one has none, so each knob is a number a player can move.
