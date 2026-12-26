# Hero HUD

Hero's hearts and rupees on the HUD, his rupees over his head in the world, and a window that lists each change of
rupees with a button that clears it: the example of [Mods' UI](../../ui.md), written in TSX.

**F7** shows the rupee log and hides it (the key is the mod's setting "Show the rupee log", in its page of the Mods tab).
The window opens without taking the game's input: click it to use it, click outside it to play on with it open, and close
it with its close box or Esc (or F7 while the game has the input).

What it shows:

- TSX with `"jsx": "react-jsx"` and `"jsxImportSource": "claysong/ui"` ([tsconfig.json](tsconfig.json));
  [src/main.tsx](src/main.tsx) is the file the game runs (mod.toml's `entry`): the game compiles the TSX as it loads it,
  so there is nothing to build;
- a custom hook over `useGame`, which reads `player.state()` at each `update` and renders again only when the hearts or
  the rupees change, so an idle HUD sends nothing;
- `mount()` of a HUD root (`{ surface: "hud", region: "top-left" }`), of a `World` root at Hero's point (permission
  `gfx.world`: its point rounded to a tenth of a metre, so it moves without a batch a frame) and of a `Window` (`open:
  false`: its tree renders and keeps its state, so changes made while it is closed are listed), `useState`, `useRef`,
  `useEffect`, a `List` with `itemSize`, `keyOf`, `render` and `onPress`, the kit's `Row`, `Column`, `Badge` and
  `Button`, and `styles()` with the theme's tokens (`$danger`, `$muted`);
- a keybind setting (`"rupee_log"`, F7) and `claysong/input`'s `action()` (permission `input.read`) that opens and
  closes the window by its handle (`isOpen`, `open()`, `close()`); the window has no `focus: true`, so opening it never
  takes the input from the game, the title screen or the game's menus;
- `onClose` as a notice: the player's close has hidden the window already, and the handle says closed;
- `requires` for the four fields it reads and the action, and `types/claysong-env.d.ts` (`Longshot.exe mod types`) so their
  types drop `null`.

Its tests ([test/hud.test.ts](test/hud.test.ts)) read the HUD, the World label and the window from the fake game's UI
(`game.ui`), check that an idle frame sends no batch and a change sends one op (`commits`, `lastBatch`), open and close
the window by its key (`game.input.holdKey("F7")`), check that it takes the input only once the player clicks it
(`game.ui.click`, `focused()`) and gives it back on a click outside (`game.ui.clickOutside`), press the window's
button and the list's rows, and close the window as the player (`game.ui.close`; then the key opens it again).

Run them from the root of a Claysong checkout (no game needed: they run headless on the game's own engine over a fake
game; or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/hero-hud
```
