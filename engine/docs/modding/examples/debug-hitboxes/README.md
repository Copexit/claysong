# Debug Hitboxes

An outline around each enemy within 20 m of Hero, drawn inside the 3D scene and seen dimmed through walls; a ring on the
ground around Hero at about his sword's reach; and a marker floating over his head with his life.

What it shows:

- the world layer, `gfx.world` of `claysong/gfx` ([World drawing](../../world.md)): shapes the renderer
  draws in the scene after the upscaler and under the game's HUD, tested against the scene's own depth;
- `gfx.world.box(min, max, style)` with `box.follow(enemy.actor)`: the box's points are offsets from the actor, and the
  game moves the box every frame with no script running; `occlude: "fade"` draws it dimmed where a wall is in front;
- `gfx.world.circle(center, radius, style)` and `gfx.world.billboard(at, { text, size, background })`, moved each frame
  with `moveTo` (Hero's position from `player.state()`), the text changed only when his life does (`setText`);
- one `list({ typePrefix: "Enemy_", near: { position, within: 20 }, nearest: true, limit: 32 })` of `claysong/actors` a
  frame; a box made when an enemy comes near and released when it leaves or is defeated.

Its permissions: `actors.read` for the actors, `state.read` for Hero (and the `update` event), `gfx.world` for the
shapes.

Its tests ([test/hitboxes.test.ts](test/hitboxes.test.ts)) place Hero and enemies with the fake game's `setPlayer` and
`setActor`, and read `game.gfx.world.shapes` (the shapes as the mod set them) and `game.gfx.world.items()` (what the
host hands the renderer: a box as its 12 edges at its enemy's place). Run them from the root of a Claysong checkout (no
game needed: they run headless on the game's own engine over a fake game; or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/debug-hitboxes
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
