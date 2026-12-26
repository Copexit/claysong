# Field of view (`system/fov`)

A system mod.

The gameplay camera's vertical angle as a percentage of the game's own, 50% to 150%. Cutscenes, conversations,
portraits, reflections and the UI keep their angle.

## Settings and keys

- `field_of_view` (slider, 50 to 150 in steps of 5, 100%; Gameplay tab): kept in `longshot_options.ini` (legacy id 51).

No keys.

## API and permissions

- `claysong/camera`'s `setFovScale`, under **`camera.write`**: it scales the game's lens. The script only sets the
  factor when the setting changes; the game's own lens applies it, held to 5 to 140 degrees.
- `claysong/settings`.

## Sites and hooks

None.

## Testing

```sh
Longshot.exe mod test game/mods/fov
```

## Why it is built in

It replaces a native mod with the same key and row, so players' files read the same.
