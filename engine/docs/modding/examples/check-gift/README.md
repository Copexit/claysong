# Check Gift

Each place Hero checks gives him a bomb, once for each place. It is a multiworld client's core in a few lines: a check
is reported (here, to the log; a client sends it to its server), and an item arrives with a key that makes it once only.

What it shows:

- `grant(item, { key })` of `claysong/items` (the count left out: one): the grant waits in the mod's queue, kept on the PC, and is given at the next frame
  where the game can take an item; its Promise settles `given` once the item arrived, and a second grant with the same
  key does nothing and settles `known`;
- `granted` with `mod` and `key`, which tell the mod its own grant arrived;
- a save loaded after a grant and before the game saved gives the grant again, since that save does not have it.
  [docs/dev/reference/items.md](../../../../docs/dev/reference/items.md) says how the game tells each;
- `pending()`.

Its tests ([test/gift.test.ts](test/gift.test.ts)) use the fake game's `checkPlace`, `saveGame` and `loadSlot`. Run them
from the root of a Claysong checkout (no game needed: they run headless on the game's own engine over a fake game; or
`Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/check-gift
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
