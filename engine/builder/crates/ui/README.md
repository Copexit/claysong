# ui

The builder's windows under `--output user`: a build's progress, an error, the crash window's pages and the first run's `.nup` picker. Slint with its winit back end and software renderer only (no GPU: a crash may have been the GPU's), on a thread of its own.

## Main parts

- [`src/lib.rs`](src/lib.rs): `Ui`, the handle any thread calls (`step`, `done`, `page`, `error`, `crash_window`, `pick_game`); `NoWindow` when none can open; `UiPages`, `Confirm`.
- [`ui/`](ui/): the `.slint` windows, built by `build.rs`.
- `examples/shots.rs`: screenshots of the windows.

## Used by / uses

Used by `longshot-builder`. Uses `crash`.

## Tests

```
cargo test -p ui
```
