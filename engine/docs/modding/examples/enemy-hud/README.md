# Enemy HUD

The enemies around Hero with their health, on the HUD (top right), and how many were defeated.

What it shows:

- `list({ typePrefix: "Enemy_" })` of `claysong/actors`: this frame's live enemies as frozen snapshots (type, position,
  life, maximum, key), chosen by the host before any object is made,
  read inside `useGame` with an equality of its own, so the HUD is drawn again only when an enemy or its health changes;
- `died`, an actor's life going to 0, counted once;
- a filtered event: `spawned.on(fn, { type: "Enemy_BigOcto" })` hears that type only;
- an actor's `key`, the same in each of its snapshots and events, as a list's key.

Its permissions: `actors.read` for the actors, and `state.read` for `useGame`, which hears the game's `update`.

Labels over each enemy in the world are [enemy-names](../enemy-names); this is the HUD's version.

Its tests ([test/hud.test.ts](test/hud.test.ts)) place actors with the fake game's `setActor`, hit them with `damage`
and take them away with `removeActor`. Run them from the root of a Claysong checkout (no game needed: they run headless
on the game's own engine over a fake game; or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/enemy-hud
```

It is TSX, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.tsx](src/main.tsx) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.

In the game the list is what the game updated in its last frame: an enemy frozen out of range for three frames leaves
it and comes back with a new key ([docs/dev/reference/actors.md](../../../../docs/dev/reference/actors.md)).
