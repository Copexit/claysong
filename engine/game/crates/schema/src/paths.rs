//! Where the schema, the files it names and its outputs are in the repository, relative to its root.

use std::path::{Path, PathBuf};

/// The schema's folder: one `.toml` a namespace, plus `api.toml` and `types.toml`.
pub const SCHEMA_DIR: &str = "game/modapi/schema";
/// The folder the schema's JavaScript paths (`modapi/ui/runtime.js`) are under: the schema names them as they were
/// before `modapi/` moved into `game/`.
pub const MODAPI_PARENT: &str = "game";
/// The modding docs, where a JavaScript module's `guide` is.
pub const DOCS_DIR: &str = "docs/modding";
/// The reference.
pub const OUT_REFERENCE: &str = "docs/modding/reference.md";
/// The permission table.
pub const OUT_PERMISSIONS: &str = "docs/modding/permissions.md";
/// The author's guide: hand-written, with blocks the schema fills (`<!-- generated:NAME -->`).
pub const GUIDE: &str = "docs/modding/scripting.md";
/// Where the system mods are: a folder each, one with a `Cargo.toml` a native mod, else a script one.
pub const SYSTEM_MOD_DIR: &str = "game/mods";

/// The tool the outputs' first lines say made them.
pub const GENERATOR: &str = "game/tools/schema-gen";
/// What the outputs' first lines say to run.
pub const RUN: &str = "cargo run -p schema-gen";

/// The shipped JavaScript that is no module of the API (the game's test runner), as the schema names it.
pub const HOST_JS: [&str; 1] = ["modapi/testing/runner.js"];

/// A file the schema names under `modapi/` (`modapi/ui/runtime.js`), in the repository at `root`.
#[must_use]
pub fn modapi_file(root: &Path, rel: &str) -> PathBuf {
    root.join(MODAPI_PARENT).join(rel)
}

/// The same path as the repository writes it (`game/modapi/ui/runtime.js`).
#[must_use]
pub fn modapi_rel(rel: &str) -> String {
    format!("{MODAPI_PARENT}/{rel}")
}

/// The settings snapshot's C header, made from the area mods' `mod.toml` (`emit::settings_abi`).
pub const OUT_SETTINGS_ABI_H: &str = "game/settings_abi.h";
/// Its Rust mirror, in `host-sys`.
pub const OUT_SETTINGS_ABI_RS: &str = "game/crates/host-sys/src/settings_abi.rs";
