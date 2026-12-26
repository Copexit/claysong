# Map Journal

Keeps a journal in the log of the game's moments ([The game's moments](../../game-events.md)), each heard
when it happens rather than found by reading the state every frame:

- each map entered, with the map left and how long the load took (`mapLoading`, `mapLoaded`);
- each save, with the maps entered since the last one (`saveWriting`);
- a heart or more lost at once, and 50 rupees or more gained (`flagChanged` on `PlayerStatus.Life` and
  `PlayerStatus.CurrentRupee`, one listener each: the game reads only the flags a listener names). The flags, how much
  each must change and the line it gives are [data/watch.json](data/watch.json)'s, which the script imports as a JSON
  module: change the numbers or add a flag there, and the mod reloads with them;
- each time the game's pause menu (or a mod's pause) holds the game, and for how long (`paused`);
- where the build has it (none does yet: `has("game.textShown")` is false) and the player granted the optional
  `state.write`, the texts the game shows with their runs of spaces made one (the `textShown` filter).

What it shows:

- `requires` for the features it cannot do without (`game.mapLoaded`, `game.flagChanged`), and `has()` for those it
  can (`game.saveWriting`, `game.textShown`);
- a watched event's filter, given for each flag, and a name the build lacks refused at `on()` (`UnknownNameError`),
  said once and the others still watched;
- an optional permission checked with `permissions.has` before a filter that changes the game;
- a table of values in a JSON file of the mod's own, imported with `with { type: "json" }` and typed from the file by
  TypeScript (`resolveJsonModule` in its `tsconfig.json`; [JSON modules](../../scripting.md#the-script)).

Its tests ([test/journal.test.ts](test/journal.test.ts)) script a load with `setState({ mode: "loading" })` and
`enterMap`, a map change with no load, the title screen, saves with `saveGame`, flags with `setFlag`, the pause menu with `setGamePaused`, and texts with
`showText` (after `allowTextShown()`, as the game cannot run `textShown` yet).

Run them with `Longshot.exe mod test` in this folder, or from the root of a Claysong checkout (they run headless on the
game's own engine over a fake game, no game needed):

```sh
Longshot.exe mod test docs/modding/examples/map-journal
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
