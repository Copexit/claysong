# UI demo

The example of [Mods' UI](../../ui.md): the primitives, styles and kit of `claysong/ui`.

What it shows:

- `styles()` with state blocks (`hover`, `focus`, `selected`) and the theme's tokens (`$accent`, `$space.3`), and
  logical properties (`inlineSize`, `paddingInline`);
- a HUD root mounted with `{ surface: "hud", region: "top-left" }`, an Arabic label right to left (`direction: "rtl"`)
  and a Japanese one, shaped by the game;
- a window of the kit's `Card`, `Section`, `Toggle`, `Button`, a `TextInput`, and a virtualised `List` of 10,000 rows,
  each a `Pressable` (only the rows that show are rendered);
- [test/ui.test.ts](test/ui.test.ts): `game.ui`'s real layout, the list's rows, the D-pad, and a snapshot.
