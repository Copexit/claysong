# Heart Log

The smallest useful script mod, and the one [the author's guide](../../scripting.md) walks through:
it writes Hero's hearts to the log whenever they change.

What it shows:

- a manifest with one permission (`state.read`) and the two features it cannot do without (`player.state.life`,
  `player.state.maxLife`), so the fields it reads are never null (its
  `types/claysong-env.d.ts`, which `Longshot.exe mod types` writes from `requires`, tells TypeScript so);
- imports of the API's modules, by name (`update` from `claysong/game`) and whole (`player`, `log`); the module's
  top level runs once and subscribes, then the mod lives in an `update` listener;
- `player.state()` is `null` when there is no Hero (the title screen, loading), and quarter hearts turned into hearts;
- the TypeScript layout: `mod.toml`'s `entry` naming the source, `src/main.ts`, which the game compiles as it loads it.

Its tests ([test/hearts.test.ts](test/hearts.test.ts)) check that it loads quietly, silence on the title screen, one
line per change, starting again after the title screen, and that the mod cannot subscribe without `state.read`.

It is written in TypeScript: [src/main.ts](src/main.ts), tests in `test/*.test.ts`, the
[recommended tsconfig.json](../../scripting.md#typescript-settings), for
`Longshot.exe mod check --types`. There is nothing to build: the game compiles `src/` as it loads
it, and the tests run on the game's own engine, so they run what the game runs.

In this folder:

```sh
Longshot.exe mod test            # the tests, headless on the game's own engine over a fake game
Longshot.exe mod check --types   # mod.toml, lint, sites, assets, and the types with tsgo
Longshot.exe mod pack            # mod.toml, src/ and assets into local.heart-log_0.1.0.lsmod
```

Or from the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/heart-log
```
