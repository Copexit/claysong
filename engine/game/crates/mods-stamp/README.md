# mods-stamp

The mods a game was built with: the stamp the builder writes into the game folder's build record, and the comparison that says whether a build still matches the player's mods. One code for both sides: the builder and the game hand it the same facts and it makes the canonical list and its hashes. It reads no file.

## Main parts

- [`src/lib.rs`](src/lib.rs): `stamp` (from `Found` mods and `Choices`, a `Stamp`), `compare`, `Entry`, `Part`, `list_text`, `trust_text`, `observe_only`.
- `sha`: `sha256`, `hex`, `tree_hash`.

## Used by / uses

Used by `game-files`, `build-driver`, `api`, `mod-store`, `modtool` and `profile-mods`. Uses no other crate of ours.

## Tests

```
cargo test -p mods-stamp
```
