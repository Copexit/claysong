# Rupee Alarm

Tells the player when Hero's wallet passes an amount they choose. The example of the [settings
guide](../../settings.md) and the [dev mode guide](../../dev.md):

- its `settings` in `mod.toml`: a toggle, a slider, a choice, a color, a text and a keybind, which the game draws in the
  mod's page of the Mods tab, read with `claysong/settings`' `get` and heard with `changed`;
- `Longshot.exe mod types` writes `types/claysong-env.d.ts` from them, so `settings.get("threshold")` is a `number` and
  `settings.get("nope")` does not compile;
- an optional permission (`ui.hud`, for its badge) asked for with `permissions.request` when the player turns the badge
  on, and the answer awaited;
- a timer in real time (`time.every`) and one in game time (`game.after`, which stops while the game is paused);
- `dev.keep`, so a hot reload in dev mode does not tell the player again.

```sh
Longshot.exe mod test docs/modding/examples/rupee-alarm
```
