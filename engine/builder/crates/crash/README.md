# crash

What happens after the game ends: whether it crashed, the crash window's decisions, the crash and build reports and their sending, and the diagnostics bundle. It runs in the builder, which starts the game and waits for it (`longshot-builder play`); the game itself only writes its crash records.

## Main parts

- [`src/lib.rs`](src/lib.rs): `after_run` (a `Run` ended: a `Shown` to show, or nothing), `at_start` (an earlier run's record nobody showed), `mark_shown`.
- `facts` (`Cause`, `Exit`, `Stage`, `Verdict`), `flow` (the window's pages: `Pages`, `Page`, `Choice`, `Desk`), `report` (`Shown`), `store` (`Paths`).
- `build_report`, `post` (sending), `redact`, `diag` (the diagnostics bundle), `oom`, `clean`, `names`.

## Used by / uses

Used by `longshot-builder` and `ui`. Uses `build-core`.

## Tests

```
cargo test -p crash
```

Unit tests in the modules, and `tests/after_run.rs` on records written to a temporary folder.

See [the crash window](../../../docs/dev/reference/crash-window.md).
