# game-core

The game itself, typed: its addresses and fields, its structs, calls into its functions, the game services the API reads through, and the core fixes that are always on. No raw offset is written anywhere else, there is no `unsafe` here, and nothing is exported: guest memory is `guest`'s, the host is `host-sys`'s.

## Main parts

- `layout`: every named guest address and field offset, and the `#[repr(C)]` mirrors of the game's structs; `mem` reads and writes them, bounded.
- `locations`: what each game build names; `call`: calling the game's functions.
- The services: `actors`, `camera`, `items`, `pad`, `pause`, `player`, `queries`, `state`, `texts`, `flags` ...
- The core: `fixes`, `state_tap`, `menus`, `session`, `engine::install`.

## Used by / uses

Used by `api`, `longshot-game`, `longshot-rs`, `modtool` and the native system mods. Uses `game-sites`, `guest` and `host-sys`.

## Tests

```
cargo test -p game-core
```

The tests run on `host-sys`'s fake host.

See [game/DESIGN.md](../../DESIGN.md).
