# launcher-profile

A launcher profile's folder: what one player's profile plays with (`profile.json`, `settings.ini`, `saves/`, `mods/`), given whole to the builder and the game (`LONGSHOT_PROFILE`). It owns the folder's layout and `profile.json` read and written, keeping every key it does not know.

## Main parts

- [`src/lib.rs`](src/lib.rs): `Layout` (the folder's paths), `SWITCH`.
- `file`: `Profile`, `Upscaler`, `VERSION`, `write_in_place`, `Error`.
- `edit`: `edit_lock`, `EditGuard` (one writer at a time); `mods`: `set_mods`.

## Used by / uses

Used by `profile-mods`, `build-driver` and `modtool`. Uses no other crate of ours.

## Tests

```
cargo test -p launcher-profile
```

See [profiles](../../../docs/dev/reference/profiles.md).
