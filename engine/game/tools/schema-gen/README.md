# schema-gen

The command that writes the mod API schema's outputs into the repository: the reference, the permission table and the guide's generated blocks. With `--check` it writes nothing and exits 1 naming each stale file (2: the schema is wrong).

## Main parts

- [`src/main.rs`](src/main.rs): `schema-gen [--check] [--root <repo>]`, over the crate `schema`.

## Used by / uses

Used by nobody (a tool). Uses `schema`.

## Tests

```
cargo test -p schema-gen
```

`cargo run -p schema-gen -- --root <checkout> --check` checks the repository.
