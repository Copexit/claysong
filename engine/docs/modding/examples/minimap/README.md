# Minimap

A small map on the HUD (bottom right): Hero in the middle, the enemies around him as red dots and the other actors as
grey ones, north up, within 30 metres. Under it a badge, the mod's own picture, with how many enemies are near, and an
icon.

What it shows:

- `<Canvas onDraw>` ([Mods' UI](../../ui.md#free-drawing-canvas)): a circle, a line, a text and a path
  drawn in the canvas's own virtual px, one dot a circle;
- drawing again only when something moved: `useGame` returns the dots already placed (rounded to the pixel) with an
  equality of its own, so the Canvas renders, and its draw list is sent, only when a dot moved by a pixel or more;
- `<Image src="images/badge.png">`: a PNG of the mod's folder, decoded by the game, 32 px square (its style's size);
- `<Icon name tint>`: one of the built-in icons, "check" or "warning", its size its style's `fontSize`;
- the kit's `Column` and `Row`, and `styles()` with the theme's tokens (also in the draw list: `"$accent"`).

Its permissions: `actors.read` for the actors, `state.read` for Hero's position (and `useGame`), `ui.hud` for the HUD.

Its tests ([test/minimap.test.ts](test/minimap.test.ts)) place Hero and actors and read the draw list with the fake
game's `game.ui.canvas()` and the badge with `game.ui.image()`. Run them from the root of a Claysong checkout (no game
needed: they run headless on the game's own engine over a fake game; or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/minimap
```

It is TSX, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.tsx](src/main.tsx) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.

`images/badge.png` is made for this example (a gold disc and a star, 48 x 48): no game art.
