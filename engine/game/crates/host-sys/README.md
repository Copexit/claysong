# host-sys

The host's side of the game boundary as Rust: what `host/game_host.h` gives the game. The game side calls the host only through this crate: `ffi` has the C declarations, and each module wraps them in functions safe to call, so no other crate holds an `extern` block or `unsafe` for the host.

## Main parts

- `ffi`: `host/game_host.h`'s declarations, by their own names, generated from the header (`cargo run -p ffi-gen`; never edited by hand); `ffi_types`: the C records they take, laid out by hand.
- One module per area of the header (`mem`, `log`, `time`, `sites`, `paths`, `control`, `options`, `input`, `romfs`, ...); `Ctx`.
- `fake` (feature `fake`): an in-process stand-in host for game-free tests; the game never builds with it.

## Used by / uses

Used by every crate of the game side (`guest`, `game-sites`, `game-core`, `content`, `api`, `script`, `modtool`, `longshot-game`, the native system mods). Uses no other crate of ours.

## Tests

```
cargo test -p host-sys --features fake
```

See [game/DESIGN.md](../../DESIGN.md).
