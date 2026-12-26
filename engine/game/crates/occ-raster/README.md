# occ-raster

The game's software occlusion rasterizer and Hi-Z pyramid on host code (`HOS_NATIVE_OCC_RASTER`, on by default):
f_808226e0's cell loop and pyramid build (+0x48c..+0x117c), which fill the occlusion test's depth tiles each frame, run
on a kernel that gives the game's bits exactly; the lifted code runs whatever the hook declines. `src/lib.rs`'s top
comment says what is hooked, what is declined and what check mode compares.

## Main parts

- `src/kernel.rs`: the kernel. The cells' corners projected eight at a time on AVX2 + FMA (found at run time) or one at
  a time with the same fused operations (any CPU: the same bits), each cell's rectangle ORed into the tiles a tile at a
  time instead of the game's pixel at a time, then the tiles classified and the Hi-Z levels reduced.
- `src/lib.rs`: the switch, `callbacks()` (the engine callbacks `game_core::engine` installs at start: none with
  `HOS_NATIVE_OCC_RASTER=0`, the way out's compare only in check mode), the hook (what it reads from the routine's
  object, stack frame and registers, what it hands back), check mode, and `end()` at the close.
- `src/reference.rs` (tests only): the game's loop pixel by pixel, as its AArch64 code does it.

## Used by / uses

Used by `game-core` (its engine callbacks) and `longshot-game` (`end()` at `game_shutdown`). Uses `host-sys` (guest
memory, the log, the switches, `HOS_AB`) and `game-sites` (the sites, `occ.raster` and `occ.rasterEnd` in
`game/sites/sites.toml`).

## Tests

```
cargo test -p occ-raster
```

The kernel against the pixel-by-pixel reference on main's 24 cases (tiles of 1 to 4 pixels, the interior fast path off
and on) and on 399 random ones (NaN, infinite and boundary heights, random transforms), on the scalar path and, where
the CPU has it, the AVX2 path: every byte of the tiles and the Hi-Z cells and every value handed back. The hook on the
stand-in host: the switch, what it reads and hands back, its declines and check mode's compare. Exactness against the
game's own routine is checked in the game with `HOS_NATIVE_OCC_RASTER=check` (it needs the game).
