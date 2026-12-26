# Sprint and walk (`system/sprint-walk`)

A system mod.

Hero sprints without rolling, talking or picking things up while Sprint is held (or toggled), and the Walk key makes
him walk with the movement keys on the keyboard.

## Settings and keys

- `walk_mode` (choice: Hold, Toggle; Hold; Controls tab; legacy id 49).
- `walk_speed` (slider, 15% to 90% in steps of 5, 45%; legacy id 50): how far the movement keys tilt the stick while
  Hero walks.
- `sprint` (toggle, off; legacy id 97). Turning it on moves Shift from B to Sprint (B goes to V) and the left stick's
  press from LS to Sprint; turning it off puts them back. Controls the player rebound are left alone.

All are kept in `longshot_options.ini`. Keys: Sprint is Shift or the left stick's press, Walk is Caps Lock, unless the
Controls page changes them.

## API and permissions

A Rust system mod. Under **`hooks.unsafe`** it handles its own sites, which change Hero's state in the game's code. The
host's input calls its entry points (`walk_read`, `walk_stick`) through `game.h`.

## Sites and hooks

Its own sites (`sites.toml`): `sprint.hero` and `sprint.stance`. Its handlers come off the sites when it stops.

## Testing

```sh
cargo test -p sysmod-sprint-walk
Longshot.exe mod check game/mods/sprint-walk
```

## Why it is built in

It replaces `host/nn_hid.c`'s walk and the C sprint, keeping their keys; the host's keyboard input reaches it directly.
