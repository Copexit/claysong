# mod-store

The mod store: every installed version of a source's mod, as a record over content-addressed blobs in the builder's cache (`<cache>/mods`), and one way to read a mod's files whether they are in the store or in a folder. It also owns the collection of versions no profile uses.

## Main parts

- [`src/lib.rs`](src/lib.rs): `Store` (`in_cache`, `check_pin` ...), `Input`, `Meta`, `PinState`, `safe_name`, `Error`.
- `record`: `Record`, `Source`, `FileRef`, `GitRef`.
- `files`: `ModFiles`, `ModFile`, `RecordFiles`, `FolderFiles`, `PackageFiles`.
- `gc`: `GcReport`, `Ref`, `Removed`, `GRACE`.

## Used by / uses

Used by `api`, `build-driver` and `modtool`. Uses `blobstore`, `build-core`, `content` and `mods-stamp`.

## Tests

```
cargo test -p mod-store
```

See [the mod store](../../../docs/dev/reference/mod-store.md).
