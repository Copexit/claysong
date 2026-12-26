//! The mod API's schema read and checked, and everything made from it: the Rust bindings, claysong.d.ts, the reference.
//!
//! game/DESIGN.md says what this crate owns and how it fits with the others. It is the port of `modapi/generate.py`:
//!
//! - [`Schema::load`] reads `game/modapi/schema/*.toml` and makes every check generate.py's `load()` made, each
//!   refusal a [`SchemaError`] naming the file and the item;
//! - [`emit`] makes the outputs: the Rust bindings ([`emit::rust`], for `api`'s `build.rs`), the system mods' table
//!   ([`emit::system_mods_rust`]), and the files `schema-gen` writes into the repository ([`emit::outputs`]):
//!   `claysong.d.ts`, `schema.json`, the reference, the permission table, the guide's generated blocks and the fake
//!   game's copies of the shipped JavaScript, byte for byte what generate.py made from the same schema (but the first
//!   lines, which name `game/tools/schema-gen` and `game/modapi/schema/`);
//! - [`system_mods`] reads the script system mods' folders and hashes them as `nx2/system_mods.py` did.

pub mod emit;
pub mod error;
pub mod model;
pub mod paths;
pub mod sha256;
pub mod system_mods;
pub mod ty;

mod json;
mod load;
mod names;
mod text;

use std::path::Path;

pub use error::SchemaError;
pub use load::schema_hash;
pub use model::*;
pub use ty::{Type, UnitOf};

impl Schema {
    /// Reads and checks the schema of the repository at `root` (`root/game/modapi/schema/*.toml`), and the files a
    /// build needs of what it names (the shipped JavaScript, its declarations).
    pub fn load(root: &Path) -> Result<Self, SchemaError> {
        load::load(root)
    }

    /// Checks that each shipped JavaScript module's guide page is in the repository at `root`'s modding docs:
    /// schema-gen's, as a build (a player's fallback build has no docs) never reads them.
    pub fn check_guides(&self, root: &Path) -> Result<(), SchemaError> {
        load::check_guides(self, root)
    }
}
