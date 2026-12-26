# ffi-gen

The command that writes the C–Rust declarations into the repository: `game/game.h` from `longshot-game`'s exports (with cbindgen) and `game/crates/host-sys/src/ffi.rs` from `host/game_host.h`. With `--check` it writes nothing and exits 1 naming each stale file (2: a source it reads is wrong). See [the C–Rust line](../../../docs/dev/reference/ffi.md).

## Main parts

- [`src/main.rs`](src/main.rs): `ffi-gen [--check] [--root <repo>]`.
- [`src/game_h.rs`](src/game_h.rs): cbindgen's settings for `game.h`.
- [`src/host_rs.rs`](src/host_rs.rs): `game_host.h`'s bound part read, and `ffi.rs` written.

## Used by / uses

Used by nobody (a tool; CI runs its `--check`). Uses cbindgen (its library alone).

## Tests

```
cargo test -p ffi-gen
```

`cargo run -p ffi-gen -- --check` checks the repository.
