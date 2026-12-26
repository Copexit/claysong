# gen-shaders

Claysong's own shaders compiled with the pinned glslang (a program this runs): the renderer's SPIR-V headers and the built-in mods' screen effects. Nothing compiled is checked in; every path that builds Claysong runs this first. What is compiled, and how, is data: [`gpu/vk/shaders/recipes.toml`](../../../gpu/vk/shaders/recipes.toml).

## Main parts

- [`src/lib.rs`](src/lib.rs): `make` (the sets compiled and written, `gen/shaders/STAMP` after all of them; nothing when `STAMP` is current), `check` (compiled twice, nothing written), `Set`, and the glslang: `pinned`, `pinned_version` (`tools.lock`'s), `on_path`.
- [`src/main.rs`](src/main.rs): the command, `cargo run -q --locked -p gen-shaders -- all --pinned` (`mise run shaders`).

## Used by / uses

Used by `api` (its build script), `longshot-builder from-source` and, as the command, by `mise run shaders`, `dev.py`, the checks and CI. Uses no other crate of ours.

## Tests

```
cargo test -p gen-shaders
```

Unit tests on the repository's recipes and on made-up trees; no glslang is needed. `tests/test_fsr3_shaders.py` and `tests/test_host_shaders.py` compile the real sources.
