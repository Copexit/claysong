# longshot-rs

The Rust the game links, as one staticlib (`liblongshot_rs.a`): it re-exports the game's crates so their `extern "C"` functions are in the library. Nothing is defined here. One staticlib for the whole program (two would each carry a `std`), built with the workspace's `game` profile (`panic = "abort"`).

## Main parts

- [`src/lib.rs`](src/lib.rs): `pub use longshot_game; pub use game-core;`.

## Used by / uses

Used by the game's linking (the builder links it). Uses `longshot-game` and `game-core`.

## Tests

```
cargo build -p longshot-rs --profile game
```

It has no tests of its own; the crates it links have theirs.
