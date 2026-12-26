# About this public source snapshot

This tree is the engine source of a Claysong release: the renderer and builder compiled into `libclaysong_vk.so` and
`libclaysong_builder.so`. It is exported from the private development tree, one squashed snapshot per release, and
checked by the leak gates of the Claysong app repository (`release/leak_scan_a.py`, `release/leak_audit_b.py`).

What the export changes:

- **Names.** The upstream project names are replaced by Claysong in code, paths and docs. Credits keep the upstream
  names: `ATTRIBUTION.md`, every `LICENSE`, `NOTICE` and `PROVENANCE` file, and the SPDX and copyright lines. A few
  old file and environment names stay as they are where the code still reads them as legacy fallbacks next to the
  new name (for example `longshot_pipelines.bin` beside `claysong_pipelines.bin`). Upstream web addresses point to the
  reserved `upstream.invalid` domain, so no build or tool of this tree contacts the upstream services.
- **Removed, derived from the game:** the PGO profiles (`assets/profiles/`, see its README: builds run without PGO,
  CI included) and the recorded pipeline state lists (`assets/pipeline_states/*.bin.xz` and the players' lists in
  `contrib/`). A desktop release package expects a list in `assets/pipeline_states/`; record your own with your copy
  of the game.
- **Removed, not ours to relicense or not needed:** the upstream project's logos and website (`assets/branding/`,
  the upstream icons, `website/`), its development tool notes, and the test TLS key of the network
  engine (`builder/crates/net-broker/tests/certs/`: run `make-test-certs.sh` there before `cargo test -p net-broker`).
- **Rewritten:** personal paths, e-mail addresses and game terms.

The tree is GPL-3.0-or-later (`LICENSE`); third-party parts keep their licenses (`third_party/*/LICENSE*`,
`gpu/vk/sirit/`), see `ATTRIBUTION.md`.
