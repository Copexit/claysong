# Speedrun Timer

Keeps a split for each stretch of a run spent in one area, and logs it when the area changes; back on the title
screen it logs the run's total and the time spent in each area. Time counts only in play: not while loading, paused or
in a movie.

What it shows:

- both events of a frame, each for its job: `frame` (first, with the real seconds since the last frame; it needs no
  permission) to count time, `update` (where the game's state is consistent) to read `state()` and give that time to
  an area;
- `mode` and `map` from `state()` of `claysong/game`, and `null` maps on the title screen;
- `requires` in `mod.toml` for the features the mod cannot work without, so a game build that lacks one keeps it off
  rather than letting `frame.on()` throw `NotAvailableError`.

Its tests ([test/splits.test.ts](test/splits.test.ts)) drive area changes, pauses, loading and movies with
`enterMap`, `setState` and `toTitle`, step frames with a chosen frame time, and check each split, the run's summary, a
second run starting from split 1, that 1/60 s frames add up, and the refusals without `state.read` or without the
`frame` event.

It is written in TypeScript: [src/main.ts](src/main.ts), tests in `test/*.test.ts`, the
[recommended tsconfig.json](../../scripting.md#typescript-settings), for
`Longshot.exe mod check --types`. There is nothing to build: the game loads `src/` from this folder
and compiles it as it loads it.

In this folder:

```sh
Longshot.exe mod test            # the tests, headless on the game's own engine over a fake game
Longshot.exe mod check --types   # mod.toml, lint, sites, assets, and the types with tsgo
Longshot.exe mod pack            # mod.toml, src/ and assets into local.speedrun-timer_0.1.0.lsmod
```

Or from the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/speedrun-timer
```
