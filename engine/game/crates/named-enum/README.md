# named-enum

`named_enum!`: an enum whose variants each have one name, written once. It makes the enum, its `ALL` list, `name()` and
`by_name()` from a single list, so the two directions cannot drift. No dependencies.

## Main types

- `named_enum::named_enum!(Fit { Contain => "contain", Cover => "cover", ... });`: the macro, exported at the crate root.

## Used by / uses

Used by `api` (setting scopes, readers, codecs), `game-ui` (`Fit`) and `site-table` (`SnapType`, `ArgType`). Uses
nothing of the workspace.

## Tests

```
cargo test -p named-enum
```
