# site-table

The [hook sites'](../../../docs/dev/reference/hooks.md) tables, read and checked: the one reader of the format, for
the core's sites and every mod's. The lifter (`sites`) places what this reads, game-sites' `build.rs` makes the game
side's flags, slots and placed-site lists from it, and `Longshot.exe mod` checks and ports a mod's tables with it, so
all of them read a table one way.

## Main parts

- [`src/table.rs`](src/table.rs): the format: each site's definition joined with where it is in a build, every rule
  checked before anything is placed (`parse_definitions`, `parse_locations`, `join`, `check_site`, `Site`).
- [`src/signature.rs`](src/signature.rs): `Signature`, `MaskedWord`: a few instruction words with masked nibbles or
  bits.
- [`src/host.rs`](src/host.rs): `HostList`, what the host gives the sites (a flag and a slot
  each, the engine callbacks, the outcome sites, the values and tables), read from the tables.
- [`src/fixtures.rs`](src/fixtures.rs) (feature `fixtures`): made-up tables for this crate's tests and the lifter's.

## Used by / uses

Used by `sites` (which re-exports it), `game-sites` (and its `build.rs`), `api` and `modtool`. Uses toml only, so a build script can
take it.

## Tests

```
cargo test -p site-table
```
