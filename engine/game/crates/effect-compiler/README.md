# effect-compiler

A mod's screen effect compiled from its GLSL to SPIR-V by shaderc (glslang built from source and linked in: no tool on the player's PC). The game compiles a mod's `.glsl` when the mod asks for the effect, cached by source and compiler; the mod tools use the same `compile`. Claysong's own effects are built with the game, not here.

## Main parts

- [`src/lib.rs`](src/lib.rs): `compile`, `key` (the cache key), `Cached` and `Plain` (the compilers the services are given).
- `examples/compile_time.rs`: how long a compile takes.

## Used by / uses

Used by `longshot-game` and `modtool`. Uses `api`.

## Tests

```
cargo test -p effect-compiler
```

See [docs/modding/gfx.md](../../../docs/modding/gfx.md).
