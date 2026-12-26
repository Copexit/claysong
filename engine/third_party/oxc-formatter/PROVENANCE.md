# oxc's formatter

`oxc_formatter` (JavaScript and TypeScript) and `oxc_formatter_core` (its document and printer), the engine of oxfmt:
`mod format` in the builder formats a mod's sources with them (`game/crates/mod-format`), with no Node. Copyright (c)
2024-present VoidZero Inc. & Contributors, 2023 Boshen; MIT (`LICENSE`). They are based on Biome's formatter (MIT; its
notice, and the others oxc's code comes with, are in `THIRD-PARTY-LICENSE`).

oxc does not publish the two on crates.io (`publish = false`), so they are copied from <https://github.com/oxc-project/oxc>
at commit `f799f174b5db10f1fa9e136594e53de82d4f4f83` (tag `crates_v0.157.0`, the release of the oxc crates
the game's TypeScript compiler is):

- `oxc_formatter/src` and `oxc_formatter_core/src` are its `crates/oxc_formatter/src` (git tree
  `2b0aced8c11dc9dc8e0a30e178967d1f5f3a5705`) and `crates/oxc_formatter_core/src` (git tree
  `1af6245e6f9a845830db3d60ae36f8fdf2bb9c82`), and `LICENSE` and `THIRD-PARTY-LICENSE` its root's, all unmodified;
- no manifest of oxc's is here: they inherit from its workspace. `game/crates/oxc-formatter` and
  `game/crates/oxc-formatter-core` hold Longshot's, which name these sources: what oxc's inherit written out, the oxc
  crates as crates.io's `=0.157.0`, and no build script (oxc's only generates its tests);
- `rustfmt.toml` is Longshot's: `cargo fmt --all` reaches path dependencies, and leaves these as they are;
- the tests, fixtures, examples, `build.rs`, `oxc_formatter_tests`, changelogs and documents are left out.

**How it reaches the builder.** By those two crates, path dependencies of the workspace (the root `Cargo.toml`), not
members of it. Only the builder links them, so a release's pack carries none of their source (`LEFT_OUT` in
`builder/crates/build-driver/src/sources.rs`), only the licences.

**A newer oxc.** Move all of the workspace's oxc crates to the release, replace the two `src` folders and the licences
with those of its tag's commit, make the two manifests what its are again, change the commit, the tag and the two trees here
(`git rev-parse <commit>:crates/<crate>/src`), and run `python -I scripts/check_third_party.py --update oxc-formatter`.

tree-sha256: 51c00749fab5b56d4743a29dcfb6d258a26dbcfe31dca9026550cbd7f297397d
