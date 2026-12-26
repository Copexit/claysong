# Enemy Names

Each enemy's name over its head in the world, with its health as a bar, for the enemies within 25 m of Hero.

What it shows:

- `<World>` of `claysong/ui` ([World](../../ui.md#world-labels-over-the-world)): a label placed over a
  point of the world. `at={enemy.actor}` follows the actor: the game reads its position and places the label each
  frame, with no script running, and hides it behind the camera, off the screen, past `maxDistance` (40 m here, faded
  over its last 8) or once the actor is gone;
- one World root a label (a mount each, at most 64 a mod): mounted when an enemy comes within 25 m of Hero, unmounted
  when it leaves, is defeated or is gone, and sent again only when its health changes (`handle.update`), so a frame where
  enemies only move sends nothing;
- a readable name made from the actor's type, `Enemy_Peahat_Larva` as "Peahat Larva", `Enemy_DekuBaba` as "GreatTree Baba",
  with a small table for the few that read better otherwise (no text of the game's);
- `list({ typePrefix: "Enemy_", near: { position, within: 25 }, nearest: true, limit: 32 })` of `claysong/actors` once a
  frame, with `player.state()` for where Hero is: the host chooses the 32 nearest enemies before any object is made;
- a line in the log when what it sees changes (looked at once a second), `enemies: listed 3, near 1, labels 1` (the
  enemies the list had, from a `list({ typePrefix: "Enemy_" })` made only then, those within 25 m of Hero, the labels
  mounted; `(Hero is not in play)` after it on the title screen and in loads, where there is no Hero to measure from),
  beside the game's own `mods: world:` line, which says how many labels are drawn and why the others are not. It is
  `log.info`, so it shows outside dev mode too, and said only when it changes, so it never fills the log: a mod of your
  own would say it with `log.debug` once it works;
- a debug page, a `Window` mounted on `"debug"` ([A debug page](../../ui.md#a-debug-page)): **Mods > Enemy Names >
  Open debug page** (or its key on that page, once you set one), in play shows a table of the enemies the mod sees, nearest
  first, with their distance, health and whether they have a label, and a toggle for those without one (too far from
  Hero, or defeated). Its table is rendered only between `onOpen` and `onClose`, so it costs nothing while closed.

Its permissions: `actors.read` for the actors, `state.read` for Hero's position (and the `update` event), `gfx.world`
for the labels (a World is drawn in the scene, hidden behind walls with `occlude="depth"`), `ui.settings` for the debug
page.

Its tests ([test/names.test.ts](test/names.test.ts)) place enemies with the fake game's `setActor`, move and hit them,
and read each label's place with `game.ui.worlds()` (the fake camera's projection), and open and close the debug page
as the player would (`game.ui.openDebug()`, `closeDebug()`). Run them from the root of a Claysong
checkout (no game needed: they run headless on the game's own engine over a fake game; or `Longshot.exe mod test` in
this folder):

```sh
Longshot.exe mod test docs/modding/examples/enemy-names
```

It is TSX, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.tsx](src/main.tsx) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.

In the game each label is drawn in the scene (`occlude="depth"`; docs/modding/ui.md, In the scene): a tree or a pillar
in front of the enemy cuts the label at its edge, pixel by pixel, and a label over an enemy behind a low wall shows
above the wall. That is what a name over an enemy should do, so the example uses it rather than the default "hide",
which hides the whole label while the point above the enemy is behind something. An enemy's position is where it
stands; the label sits 1.5 m above it, which suits most enemies of Hero's size.
