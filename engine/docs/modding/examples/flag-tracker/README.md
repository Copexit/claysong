# Flag Tracker

Follows a short list of the game's flags and logs the progress ("2 / 3") each time one of them is done or undone. The
flag names are made up for the example (`example.first-goal` and so on): a real tracker takes them from Claysong's flag
name list.

What it shows:

- reading `flags` of `claysong/game` safely: `has` before `get`, since `get` throws `UnknownNameError` for a name the
  build's list does not have;
- reporting changes, not every frame, so the log stays far below its limit of 100 lines a second;
- `has()` of `claysong` for a fallback: on a build that cannot read flags it says so once and stays quiet, instead of
  putting `game.flags` in `requires` (which would keep it off).

Its tests ([test/flags.test.ts](test/flags.test.ts)) set flags with `game.setFlag` and check the first report, one
report per change (two in one frame, a counter above 0, a flag set back to 0), a name the build lacks, reading on the
title screen, the fallback with `removeFeature("game.flags")` and `removeFeature("game.flags.get")`, and the refusal
without `state.read`.

It is written in TypeScript: [src/main.ts](src/main.ts), tests in `test/*.test.ts`, the
[recommended tsconfig.json](../../scripting.md#typescript-settings), for
`Longshot.exe mod check --types`. There is nothing to build: the game loads `src/` from this folder
and compiles it as it loads it.

In this folder:

```sh
Longshot.exe mod test            # the tests, headless on the game's own engine over a fake game
Longshot.exe mod check --types   # mod.toml, lint, sites, assets, and the types with tsgo
Longshot.exe mod pack            # mod.toml, src/ and assets into local.flag-tracker_0.1.0.lsmod
```

Or from the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/flag-tracker
```
