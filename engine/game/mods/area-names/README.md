# Area names (`system/area-names`)

A system mod.

A banner at the top of the screen with the name of the place, whole for 3 seconds and faded out over 1, when play
begins on a map other than the last one it saw: mounted `for` 3 seconds, its style's `exit` a 1-second fade, both
played by UI. A load screen, a movie and the pause screen never show one; the title
screen forgets the last map, so a loaded save shows its place.

## Settings and keys

- `area_name_banner` (toggle, off; Gameplay tab): the banner. Kept in `longshot_options.ini` (`"store": "options"`).

No keys.

## API and permissions

- `claysong/game`'s `state()` each frame, under **`state.read`**: which map is playing, and whether it is a load, a
  movie or the pause screen.
- `claysong/ui`, a HUD root of a Box and its Text, under **`ui.hud`**: the banner.
- `claysong/settings`: its own setting.

## Sites and hooks

None.

## Testing

```sh
Longshot.exe mod test game/mods/area-names
```

## Why it is built in

As a system mod it is on in every profile and keeps the old row's place. The names are in `src/places.ts`.
