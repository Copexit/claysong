# game-sites

The hook-site runtime: what runs where the lifted game calls out to the game side. The builder places a hook at each site of the site tables; the hook tests a flag and calls the site's slot. This crate defines those flags and slots (from the site tables, `game/sites/sites.toml` and the built-in mods' `sites.toml`, by `build.rs`) and everything behind them.

## Main parts

- `chain`: a site's handlers, its owner and subscribers (`Handler`, `SiteFn`, `SiteCx`, `SubHandle`).
- `rules`: data rules' values and tables (`ValueId`, `TableId`), read by the lifted code without calling back.
- `phase`: the frame's phases (`Phase`, `MainThread`, `MainCell`).
- `capture`, `lane`, `modsite`, `program`, `retire`, `scratch`, `snapshot`, `stats`, `vslot`; [`src/lib.rs`](src/lib.rs): `SiteId`, `SiteError`, `placed`.

## Used by / uses

Used by `api`, `game-core`, `script`, `longshot-game`, `modtool` and the native system mods. Uses `guest`, `host-sys` and `site-table`.

## Tests

```
cargo test -p game-sites
```

See [hooks](../../../docs/dev/reference/hooks.md).
