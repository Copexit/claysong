# guest

The game's memory and a guest thread's registers, from Rust: the one crate of the game side that touches guest memory, and its only `unsafe` for it. Every read and write checks its address and fails with a `GuestError` instead of faulting; a write marks the pages it touched for the renderer's write watch.

## Main parts

- `GuestPtr<T>`: a typed guest address, with reads, writes and atomics (`load_atomic`, `compare_exchange`, `wait`, `wake_one` ...).
- `Pod` and `pod!`: the types a guest address may hold.
- `GuestCtx`: a hook site's guest registers for one call; `GameFn`, `call_own_thread`: calls into the game.
- `read_bytes`, `write_bytes`, `read_cstr`.

## Used by / uses

Used by `api`, `game-sites`, `game-core`, `longshot-game` and the native system mods. Uses `host-sys`.

## Tests

```
cargo test -p guest
```

The tests run on `host-sys`'s fake host (guest memory in buffers).
