# profile-mods

The mod API's part of a launcher profile, over `launcher-profile`: it reads and writes `profile.json`'s `"mods"` (the mods in order with their switches), and adds the profile's trust file (`trust.json`) and its mods folder.

## Main parts

- [`src/lib.rs`](src/lib.rs): `ModEntry`, `ProfileMods`, `parse`, `read`, `read_trust`, `trust`, `mods`, `stamp`; `launcher-profile`'s `Layout`, `Profile` and `Error` re-exported.

## Used by / uses

Used by `api`, `build-driver`, `game-files`, `longshot-game` and `modtool`. Uses `launcher-profile` and `mods-stamp`.

## Tests

```
cargo test -p profile-mods
```

See [profiles](../../../docs/dev/reference/profiles.md).
