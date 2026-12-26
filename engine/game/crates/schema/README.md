# schema

The mod API's schema (`game/modapi/schema/*.toml`) read and checked, and everything made from it: the Rust bindings, `claysong.d.ts`, `schema.json`, the reference and the permission table.

## Main parts

- `Schema::load`, `SchemaError`, `schema_hash`; `model` and `ty` (`Type`): the schema as types.
- `emit`: the outputs (`emit::rust` for `api`'s `build.rs`, `emit::system_mods_rust`, `emit::outputs` for `schema-gen`).
- `system_mods`: the script system mods' folders read and hashed.

## Used by / uses

Used by `api` and `longshot-game` (at build time), `build-driver` and `schema-gen`. Uses no other crate of ours.

## Tests

```
cargo test -p schema
```

`tests/schema.rs` loads the repository's schema; `cargo run -p schema-gen -- --check` says whether the outputs in the repository are current.
