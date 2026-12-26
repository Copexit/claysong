# mod-manifest

A mod folder's manifest file, found and read: `mod.toml`, read as its JSON value. It owns the file's name, the
TOML-to-JSON reading and the `#:schema` first line of a `mod.toml`. What the fields mean is the game's reader's
(`api::manifest`), not this crate's (docs/modding/manifest.md).

## Main parts

- `NAME`, `is_name`, `has`: the file, and whether a folder has it.
- `to_json`, `to_value`, `SyntaxError`: a manifest's text as JSON.
- `read`, `File`, `ReadError`: a folder's manifest read, at most a size.
- `SCHEMA_URL`, `SCHEMA_LINE`: the JSON Schema a manifest names.

## Used by / uses

Used by `api` (re-exported as `api::manifest::file`: the loader, the builder hero's readers in `longshot-game`, modtool),
`content` (a package's manifest), `schema` (the system mods' folders) and the builder's `game-files`. Uses no other
crate of ours.

## Tests

```
cargo test -p mod-manifest
```

Its unit tests read a `mod.toml` into its JSON value, take no `mod.json`, and refuse a bad syntax, a file too large
and what TOML has and JSON has not.
