# strict-json

The one strict JSON reader of the game's crates: the rules of the C's `mod_json.c` (depth, member and size limits, no
duplicate keys, no lone surrogates, numbers within a double), with the C's own error wording and its line and column.
Standard library and `thiserror` only.

## Main types

- `check(text, rules)` and `parse` / `parse_bytes`: validate only, or build a `Node` tree (`Kind`, spans into the text).
- `Rules`: `MANIFEST`, `CONTENT`, `LIST` and `VALUE`, what each reader takes (long or huge numbers, the member limit).
- `JsonError { what, line, column }`: why a text is refused, and where.

## Used by / uses

Used by `api` (manifests, profiles, storage, UI batches) and `content` (content files, patches, plans, ainb edits).
Uses nothing of the workspace.

## Tests

```
cargo test -p strict-json
```
