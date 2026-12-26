# modtool

`Longshot.exe mod <command>`: every mod tool, in the builder, on the game's own crates, so Node is never needed to make, check, test, pack or install a mod. It owns the commands (make, check, test, pack, vendor, publish; mod sources and the store) and their output for the launcher.

## Main parts

- [`src/lib.rs`](src/lib.rs): `run` (a command's arguments and its `BuilderCx`), `Error`; `cx`: `BuilderCx`, `OutputMode`, `PlayRequest`.
- `cmd`: one module per command; `args`, `out` (lines or `--output json`), `files` and `hash` (a mod's shipped files and their content hash).
- `service`, `sources`, `repo`, `profile`, `import`, `emulators`, `bridge`, `ops`.

## Used by / uses

Used by `build-driver` (and so `longshot-builder`). Uses `api`, `script`, `content`, `mod-format`, `mod-store`, `effect-compiler`, `game-ui`, `game-sites`, `game-core`, `host-sys`, `sites`, `site-table`, `mods-stamp`, `profile-mods`, `launcher-profile` and the builder's
`build-core`, `build-assets`, `game-files` and `image`.

## Tests

```
cargo test -p modtool
```

See [docs/modding/](../../../docs/modding/).
