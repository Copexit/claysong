# Octorok Ambush

A few seconds after Hero enters a map, an Octorok appears 6 m away, facing him; if it is still there a minute later it
is taken away again.

What it shows:

- **spawning** ([Actors](../../actors.md#spawning)): `spawn({ type, position, rotation })` asks the game
  for an actor and settles with its key once the game made it (null when it did not), under `actors.spawn`;
- **removing what the mod spawned**: `remove(key)`, and `actors.removed` telling when it is gone (the game takes it with
  its map, or when it is defeated);
- a mod with `actors.spawn` changes the world every player in a room shares, so its manifest says `multiplayer = "all"`.

Its tests ([test/ambush.test.ts](test/ambush.test.ts)) read what was spawned from the fake game's `spawned`. Run them from
the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/octorok-ambush
```

Nothing is built: the game compiles `src/` as it loads the mod (`entry = "src/main.ts"`), as the fake game does.

Spawning has run in the game (the feature tests spawn an Octorok), but this example itself has not; what a run of it
must confirm is in
[docs/dev/reference/actors.md](../../../../docs/dev/reference/actors.md#what-a-game-run-has-to-confirm).
