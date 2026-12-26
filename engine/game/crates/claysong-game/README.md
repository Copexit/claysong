# longshot-game

`game/game.h`'s functions, `extern "C"`: what the game side gives the host and the renderer. It wires the other crates together: it starts the game side (`game_init`), runs its frame, and exports each function the C calls, each a thin layer over the crate that owns the work. It also holds the native system mods' registry, generated from `game/mods/*` by `build.rs`.

## Main parts

- `runtime`: the services, the loader and the script engine.
- `hosts`, `host`, `post`, `world`, `reader`, `packages`: what the services get of the host and the renderer.
- `options`, `menu`: the options file's game lines and the Insert menu's game rows; `mods_host`, `mods_store`: the Mods tab; `builder_connection`, `rebuild`: the channel to the builder.
- `control`, `input`, `net`, `registry`, `cheats`, `perf`, `inspect`.

## Used by / uses

Used by `longshot-rs`. Uses `api`, `content`, `effect-compiler`, `game-sites`, `game-ui`, `guest`, `host-sys`, `game-core`, `profile-mods`, `script` and the native system mods.

## Tests

```
cargo test -p longshot-game
```

Unit tests in the modules, and `tests/registry.rs` (the system mods' registry).

See [game/DESIGN.md](../../DESIGN.md).
