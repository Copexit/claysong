# ts-transform

The game's TypeScript compile: oxc 0.157.0 called from Rust, types stripped, JSX for the automatic runtime of
`claysong/ui/jsx-runtime`, what is newer than ES2023 lowered, and a source map. Its own crate so that the two places
that compile a mod's TypeScript compile it alike: `script::ts` (a player's mod's module as it loads, re-exported there,
with the cache) and the `api` crate's build script, which compiles the script system mods' TypeScript ahead into the
program (`api::system::precompiled`), so the game loads their JavaScript with no compile at a start.

## Main parts

- [`src/lib.rs`](src/lib.rs): `transform`, `transform_caught` (a NUL refused, a panic inside oxc caught),
  `syntax_error`, `options`, `source_type`, `VERSION` (the cache's key and the log name it), `HELPERS` and `helper`
  (oxc's runtime helpers the game serves, `third_party/oxc-runtime`).

## Used by / uses

Used by `script` (a dependency) and `api` (a build dependency, and its tests). Uses no other crate of ours.

## Tests

```
cargo test -p script ts::
cargo test -p api system::
```
