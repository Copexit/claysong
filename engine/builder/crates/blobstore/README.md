# blobstore

Files kept once by their content: a blob is a file's bytes at `<blobs>/<h[..2]>/<h>`, `h` their SHA-256 in lower-case hex. It owns putting a blob whole or not at all, reading one back (with an optional hash check) and listing and removing them; which blobs to keep is the caller's.

## Main parts

- [`src/lib.rs`](src/lib.rs): `Blobs` (`put`, `put_reader`, `put_file`, `read`, `list`, `remove`, `sweep_temporaries`), `Put`, `Listed`, `Error`; `sha256_hex`, `hash_ok`.

## Used by / uses

Used by `mod-store`. Uses `build-core` (its temporary files and renames).

## Tests

```
cargo test -p blobstore
```

The unit tests in `src/lib.rs` run on a temporary folder.

See [the mod store](../../../docs/dev/reference/mod-store.md).
