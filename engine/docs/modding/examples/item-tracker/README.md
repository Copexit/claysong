# Item Tracker

Logs each place Hero checks (`check 3: <map>/<placement id>`) and each item that reaches his inventory (`item 5: 10 x
Item_Arrow_Normal (pickedUp)`), and at the first frame in play how many he holds of a few items. Places the game resets
by itself (pots, grass, enemies) are counted but not logged.

What it shows:

- `checked.on()` and `granted.on()` of `claysong/items`, two events for two things: a chest opened, and the item it gave
  (spec 8.2; in a multiworld one comes without the other);
- the game's own names: items by their actor names (`Item_Bomb`), places by map and placement id, reasons as the game
  gives them (`pickedUp`, `bought`, `event`...). [docs/dev/reference/items.md](../../../../docs/dev/reference/items.md) says where each comes from;
- `held()` asked once, not every frame, since it calls into the game;
- `has()` per event, so a build that has items but not checks still logs items.

Its tests ([test/items.test.ts](test/items.test.ts)) script the fake game's `checkPlace`, `takeItem` and `setHeld`. Run
them from the root of a Claysong checkout (no game needed: they run headless on the game's own engine over a fake game;
or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/item-tracker
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
