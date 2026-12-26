# cloth

The Havok cloth on host kernels (`HOS_NATIVE_CLOTH`, on by default): thirteen pieces of the game's cloth step (the
solver's passes, the collisions, the skinning) run on host code that gives the game's results bit for bit, and the
lifted code runs whatever a kernel declines. What each piece is, how its kernel was written and what was proven:
[docs/dev/reference/native-cloth](../../../docs/dev/reference/native-cloth/README.md).

## Main parts

- `kernels/`: the kernels, C++ written from the specs (`cloth_*.cpp`, each with its C interface `cloth_*.h`; the Arm's
  float rules they share in `cloth_common.hpp` and `cloth_wlane.hpp`). `build.rs` compiles them with `cc` (C++17, no
  exceptions, no RTTI, no C++ runtime, no contraction, x86-64-v3) into this crate, so they reach the game inside
  `liblongshot_rs.a`; `kernels/layout.cpp` measures their structs for `src/ffi.rs`'s test.
- `src/lib.rs`: the switch, the float-mode gate, and `callbacks()`, the engine callbacks `game_core::engine` installs
  at start (none with `HOS_NATIVE_CLOTH=0`; the loops' ways out only in check mode); `end()` at the close.
- `src/whole.rs` (the three whole functions), `src/links.rs` (the connection, bend connection and tether loops), `src/loops.rs` (the
  boxes, the cull, the Verlet step, bone deform), `src/collide.rs` (the capsule and the sphere), `src/skin.rs`: each
  piece's hook: what it resolves and declines, the kernel, what it hands back.
- `src/check.rs` (`HOS_NATIVE_CLOTH=check`'s copies and compares), `src/stats.rs` (the counts and the `cloth`
  lines), `src/declines.rs` (`HOS_CLOTH_DECLINES`, `HOS_CLOTH_CAPTURE`).
- `src/layout.rs`: the supported build's addresses the hooks read.

## Used by / uses

Used by `game-core` (its engine callbacks) and `longshot-game` (`end()` at `game_shutdown`). Uses `host-sys` (guest
memory, the log, the switches, running the lifted routine) and `game-sites` (the sites).

## Tests

```
cargo test -p cloth
python -I -B tests/test_cloth_kernels.py
python -I -B tests/test_cloth_loops.py
python -I -B tests/test_cloth_step8.py
python -I -B tests/test_cloth_step9.py
python -I -B tests/test_cloth_step12.py
python -I -B tests/test_cloth_sphere.py
```

The Rust tests run the hooks on the stand-in host (what each hands back and writes against the kernel on the same
bytes, the declines, check mode's compare, the log); the Python ones hold the kernels to their specs, built four or
five ways (this CPU, x86-64-v2, plain x86-64, contraction on) to one digest. Exactness against the game's own routines
is held offline in an Arm emulator: it needs the game.
