# First Mod

The mod that [your first mod](../../getting-started.md) builds, step by step: it writes Hero's hearts to
the log when they change, and shows them on the HUD, in red at the number of hearts the player chooses in the mod's
settings ("Warn at", 1 heart at first).

What it shows:

- a manifest with two permissions (`state.read`, `ui.hud`), the two features it requires, and one declared setting (a
  slider);
- an `update` listener that reads `player.state()` (null when there is no Hero) and logs with `claysong/log`;
- a HUD in TSX: `mount()` of a `Hud`, `useGame` (it renders again only when the hearts change) and `useSetting` (the
  player's choice, read and heard);
- the TypeScript layout: [src/main.tsx](src/main.tsx) is the file the game runs (mod.toml's `entry`), compiled by the
  game as it loads it: there is no build step. `Longshot.exe mod check --types` checks its types with TypeScript 7's
  tsgo ([tsconfig.json](tsconfig.json): `"jsx": "react-jsx"`, `"jsxImportSource": "claysong/ui"`), which is recommended
  and not needed to run it.

Its tests ([test/first-mod.test.ts](test/first-mod.test.ts)) check the log lines, read the HUD from the fake game's tree,
change the setting as the player would (`game.setSetting`), and check that the mod does not start without `state.read`.

Run them with `Longshot.exe mod test` in this folder, or from the root of a Claysong checkout (they run headless on the
game's own engine over a fake game, no game needed):

```sh
Longshot.exe mod test docs/modding/examples/first-mod
```
