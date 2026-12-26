# Save Tally

Remembers, for each save, the frame at which each of a few goals (made-up flag names) was first done, and across every
save on this PC how many times each goal has been first done. It is the example of [storage](../../storage.md):

- `save` (of `claysong/storage`) keeps `firstDone` with the save slot: committed when the game saves, back to the last
  save when the game loads it again, copied and deleted with the slot;
- `global` keeps `times` for all play on this PC (it does not go back with a reload: a goal done, reloaded away and
  done again counts twice);
- `profile` holds `announce` (`false` keeps the log quiet), for the mod list it was set in;
- a migration: version 0.1.0 kept `done`, a list of names (data version 1); 0.2.0 keeps `firstDone` (data version 2),
  and moves a 0.1.0 save to it when it starts and each time `save.loaded` fires (before that frame's `update`). A save
  written by a newer version is refused (`NewerDataError`) and left as it is.

All three are a `Store`: `get`, `has`, `set`, `remove`, `keys`, `usedBytes`, `dataVersion`, `setDataVersion`.

Its tests ([test/tally.test.ts](test/tally.test.ts)) drive the fake game's save moments: `saveGame`, `loadSlot`,
`reload`, `copySlot`, `deleteSlot`, `toTitle`, `seedStorage` (data as an earlier version left it) and a restart
(`new FakeGame({ storage: game.storageSnapshot() })`).

```sh
Longshot.exe mod test docs/modding/examples/save-tally
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
