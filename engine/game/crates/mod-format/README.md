# mod-format

A mod's JavaScript and TypeScript formatted with oxc's formatter (oxfmt's engine), so an author needs no Node: `Longshot.exe mod format [folder] [--check]`. It owns which files of a mod are formatted and the options (oxfmt's defaults, 120 wide, or the folder's `.oxfmtrc.json`).

## Main parts

- [`src/lib.rs`](src/lib.rs): `format_dir` (a `Report`), `format_source`, `files`, `options`, `FormatError`.

## Used by / uses

Used by `modtool`. Uses no other crate of ours.

## Tests

```
cargo test -p mod-format
```
