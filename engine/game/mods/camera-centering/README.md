# Camera centering (`system/camera-centering`)

A system mod.

The Controls row Disable camera centering: with it on, the follow camera no longer turns by itself toward the
direction Hero moves, useful with the native mouse look. The stick, the explicit recenter and the game's own scripted
camera turns still work.

## Settings and keys

- `disable_camera_centering` (toggle, off; Controls tab; legacy id 45), kept in `longshot_options.ini`. No keys.

## API and permissions

A Rust system mod with no permission: it sets no handler. Its engine callback is installed by `longshot-game` at the
start beside the core's, and skips the movement yaw while the mod runs and its setting is on; its stop sets it back
(the game as shipped) through the undo journal.

## Sites and hooks

Its own site (`sites.toml`): `camera.followYaw`, an outcome site (a jump): nothing may set a handler on it at run time.

## Testing

```sh
cargo test -p sysmod-camera-centering
Longshot.exe mod test game/mods/camera-centering
```

## Why it is built in

It answers an outcome site, as Voice language does. It replaces `game_core::engine`'s callback over the host's option 45
(`host/mouse_native.c` `hos_disable_camera_centering`); the mouse camera's input stays the host's.
