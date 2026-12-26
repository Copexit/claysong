# release

Claysong's releases as a player's builder installs them: `longshot-builder fetch`. It owns the channels and version order, the signed `SHA256SUMS`, the forge's release list, the manifests, and installing a version by a delta, a chain of deltas or the full file.

## Main parts

- `versions` (`Channel`), `trust`, `forge`, `curl` (downloads by the system's curl, cancellable), `manifest`, `chain`, `patch` (zstd deltas by ruzstd), `install`, `swap` (a running program replaced; `windowed`, a Windows program made windowed).
- [`src/lib.rs`](src/lib.rs): `Cancel`, `FetchError`, `platform`, `program_name`, `sha256_hex`, `sha256_file`.

## Used by / uses

Used by `longshot-builder` and `longshot-packager`. Uses `build-core`.

## Tests

```
cargo test -p release
```

The tests run on the files in `tests/fixtures/`; none reaches the network.

See [releases](../../../docs/dev/reference/releases.md).
