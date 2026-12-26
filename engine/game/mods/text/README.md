# Text speed and size (`system/text`)

A system mod.

How fast the letters of dialogue, GuideWisp and signs appear, and how large they are drawn. `rules.toml` scales each
letter step's time and keeps the pane's text scale, natively, on whichever game thread steps a text pane; the script
only publishes the two settings' numbers (the snapshot of `mod.toml`). Turning it off gives each pane its game's scale
back.

## Settings and keys

- `text_speed` (choice: Normal, 2x, 4x, Instant; Normal; Gameplay tab; legacy id 5).
- `text_size` (choice: Original, 110%, 125%, 150%, 175%; Original; legacy id 10).

Both are kept in `longshot_options.ini`. No keys.

## API and permissions

- `claysong/hooks`, rules at its own site, under **`hooks.unsafe`**: a mod's own site needs the unsafe tier.
- `claysong/settings`: its two settings, published as the snapshot the rules read.

## Sites and hooks

Its own site (`sites.toml`): `text.letterStep`, with the rules of `rules.toml`.

## Testing

```sh
Longshot.exe mod test game/mods/text
Longshot.exe mod check game/mods/text
```

## Why it is built in

It replaces a native mod, keeping its keys and rows; game-sites' tests hold `rules.toml` to the old behaviour.
