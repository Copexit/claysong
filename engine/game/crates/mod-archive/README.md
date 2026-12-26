# mod-archive

A mod's package (`<owner>.<name>_<version>.lsmod`, or an emulator mod's plain `.zip`) read and unpacked with every
check of the Modding API spec's section 5.5. It owns the zip reading (inflated with miniz_oxide), the checks of names,
entries and sizes, the unpack cache's names (SHA-256) and the reading of a package's manifest (`mod.toml`, through
`mod-manifest`).

## Main parts

- `Archive`: an archive opened and checked whole, its entries and their unpack.
- `Limits` and `MAX_*`, `RATIO_FLOOR`: how many entries and how large, at most.
- `ArchiveError`, `EntryProblem`: why an archive is refused.
- `check_file_name`, `utf8_at` (`names.rs`): a name's rules.
- `sweep`: old unpacks taken out of the cache.
- `crc`, `Sha256`, `sha256_hex`; `stored_zip` (feature `testkit`): a package made for other crates' tests.

## Used by / uses

Used by `content` (a mod's package found and unpacked) and the builder's `build-driver`. Uses `mod-manifest`.

## Tests

```
cargo test -p mod-archive
```

Its unit tests refuse each kind of bad archive the spec lists (names, links, sizes, ratios, overlaps, case-folded
twins) and unpack good ones.
