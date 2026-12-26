# code-mods

Which of a launcher profile's mods bring code of their own (the unsafe tier: [docs/modding/unsafe.md](../../../docs/modding/unsafe.md)) and which files that code is. One rule for the builder (what it builds, its `mod_sites.txt` and its mods' stamp) and the game (what its Mods tab holds for a build, and its own stamp), so the two never disagree about a mod. It finds mods in a profile's `mods/` folders, its packages (`.lsmod`) and its pins in the builder's mod store.

## Main parts

- [`src/lib.rs`](src/lib.rs): `find` (a profile's `CodeMod`s, for the builder), `walk` and `Spot` (the same walk over any `Tree`, for the game's confined disk), `code_files`, `is_code_file` and `code_hash` (a mod's code and the hash a player's acceptance keeps), `replaces` and `exefs_read` (which copy of an id stays, and whose `exefs/` is read), `pin_dir`, `pin_of` and `pin_wanted` (the mod store's pins), `manifest_of`, `id_valid`.
- [`src/testkit.rs`](src/testkit.rs): profiles and packages made on disk for the tests of this crate and its users.

## Used by / uses

Used by `build-driver` (builder), `api` (the game's loader), `mods-stamp` and `modtool`. Uses `content`, `mod-manifest`, `mod-store` and `profile-mods`.

## Tests

```
cargo test -p code-mods
```
