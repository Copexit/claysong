# Keese KO

A Keese that comes within 2 m of Hero has the game's question "is it dead?" answered true for it. That answer is all
the mod changes: it is the query's output in the Keese's own behaviour trees, and what a tree does with it is its own.
It does not knock the Keese out by itself (an Octorok answered the same way fights on).

What it shows:

- **answering a behaviour query** ([Actors](../../actors.md#answers)): `answer("isDead", { type },
  fn)` answers the game's own question `QueryDeathIsDead` for the actors the filter names, under `actors.write`.
  `fn` is called once a frame for each Keese in the list, with its snapshot, and returns `true` or `null` (the game's
  own answer); it must return at once (1 ms a call);
- the filter: a hook is only ever asked about the actors it names, so a mod pays nothing for the rest;
- `removed` with a filter, telling the mod when a Keese is gone (for whatever reason);
- the mod's log, where the game says while it answers how often the Keese's trees asked the question and took an answer
  not the game's (`answers: isDead: ...`): how to see that the answer reached the game.

What a Keese's tree does with the answer has not been seen in a game run yet: [docs/dev/reference/actors.md](../../../../docs/dev/reference/actors.md#what-a-game-run-has-to-confirm).

Its tests ([test/ko.test.ts](test/ko.test.ts)) read the query's answers from the fake game's `answers("isDead")`. Run
them from the root of a Claysong checkout:

```sh
Longshot.exe mod test docs/modding/examples/keese-ko
```

Nothing is built: the game compiles `src/` as it loads the mod (`entry = "src/main.ts"`), as the fake game does.
