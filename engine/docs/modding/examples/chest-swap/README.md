# Chest Swap

Two places give other items than the game's: the smallest randomizer. The mod sets a reward table once, at its start,
and the game applies it itself where it sets up each placement's drop; no code of the mod runs when a chest is opened.

What it shows:

- **rewards** of `claysong/rules` ([Rules](../../rules.md#rewards)): `rewards.add({ where: { location },
  give: { item } })`, a place by its `location` as `items.checked` names it;
- the **claim** `items.rewards`: the first reward takes it, the manifest's `claims` names it so two randomizers are kept
  from loading together, and another mod's call is refused with `ClaimError`;
- rewards reaching the game at the end of the frame they are set in, and going when the mod stops;
- `multiplayer = "all"`: a mod with `state.write` changes the game for everyone in a room.

The two ids in [src/main.ts](src/main.ts) are made up for the example: a randomizer takes its places from the checks it
hears (`items.checked`), never from the game's files. Its tests ([test/swap.test.ts](test/swap.test.ts)) ask the fake
game's `dropFor()` what a place gives. Run them from the root of a Claysong checkout (no game needed: they run headless
on the game's own engine over a fake game; or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/chest-swap
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.

In the game, the reward replaces the drop's actor name where the game reads it from the placement, as the chest's actor
is created; that is read from the game's code and not yet run ([docs/dev/reference/items.md](../../../../docs/dev/reference/items.md#what-a-placement-gives)).
