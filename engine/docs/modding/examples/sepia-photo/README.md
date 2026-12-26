# Sepia Photo

A screen effect: F7 turns the picture into an old brown print with a soft dark edge, and back. Its strength and vignette
are settings in its page of the Mods tab.

- `effects/sepia.glsl` is the shader, in the effect template ([docs/modding/gfx.md](../../gfx.md)). The game
  compiles it when the mod asks for the effect, and keeps what it compiled until the `.glsl` changes; the mod ships
  no `.spv`. `Longshot.exe mod shaders` compiles it here too, to see that it compiles and that the template takes it.
- [src/main.ts](src/main.ts) makes the effect with `gfx.effect()` when the key is pressed, sets its params when a setting changes, and
  releases it on the second press.
- `test/sepia.test.ts` runs it in the fake game (`Longshot.exe mod test`): `game.gfx.effects` is what the renderer would draw.

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
