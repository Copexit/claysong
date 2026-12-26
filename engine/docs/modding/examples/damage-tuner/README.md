# Damage Tuner

How much damage Hero takes and deals, set with three declared settings: a scale for the hits he takes (half by default),
one for the hits he deals (double), and a cap that holds any hit of more than two hearts to two.

What it shows:

- **data rules** of `claysong/rules` ([Rules](../../rules.md)): `damageTaken.add(...)` and
  `damageDealt.add(...)` take a value (a scale, a cap, a `where`), never a function. The game applies them itself, on
  its own threads, at each hit, and no code of the mod runs then;
- `where`: `sourceKind: "player"` keeps a rule to the hits Hero deals, `damage: { min: 9 }` to the big ones;
- a `Rule` handle and its `remove()`, to put new rules in place of old ones when a setting changes;
- rules reaching the game at the end of the frame they are set in, and going when the mod stops;
- declared settings (`mod.toml`'s `settings`) read with `useSetting`, and their defaults on a build that has no mods'
  settings yet (`NotAvailableError`).

Its tests ([test/tuner.test.ts](test/tuner.test.ts)) deal hits with the fake game's `damage()` and read `rules`. Run
them from the root of a Claysong checkout (no game needed: they run headless on the game's own engine over a fake game;
or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/damage-tuner
```

It is TSX, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.tsx](src/main.tsx) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.

In the game, the rules apply where the game writes an actor's life; the source's kind (`sourceKind`) is read from the
game but not yet confirmed by a run ([docs/dev/reference/actors.md](../../../../docs/dev/reference/actors.md)).
