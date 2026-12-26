//! The mod API: what a mod, a script or a native system mod, can do to the game, and everything that keeps it in
//! bounds (game/DESIGN.md).
//!
//! - [`value`] and [`error`]: the value model and the error classes every call uses;
//! - [`json`] and [`manifest`]: JSON written back as the C wrote it, and `mod.toml` read (checked by [`strict_json`]);
//! - [`call`]: a call's context ([`call::CallCx`]), promises, mod ids;
//! - [`bindings`]: generated from the schema: the types, the per-namespace traits, the function and event tables;
//! - [`services`]: each namespace's service, and the set of them;
//! - [`settings`]: declared settings, the game's own included;
//! - [`loader`] and [`system`]: the mods found, listed, resolved, started and stopped; Claysong's system mods;
//! - [`disk`]: the files, behind a trait (in memory for tests);
//! - [`perms`] and [`claims`]: what the player granted each mod and the prompt that asks; what one mod may own;
//! - [`spirv`]: a mod's shader checked against the effects' template (the renderer's `fx_spirv_check`);
//! - [`storage`]: each mod's own data in three scopes, and the save's moments;
//! - [`mods`]: the [`mods::Mod`] trait of native system mods;
//! - [`script`]: the loader's view of the script engine;
//! - [`watch`]: hot reload's watch of the mods folder and `profile.json`;
//! - [`textures`]: texture packs and recipes (`gfx.textures`) worked out at the start, for the renderer;
//! - [`game_languages`]: the game's languages, and those the mods add (`gameLanguages`) for the run.

pub mod bindings;
#[cfg(feature = "runtime")]
pub mod call;
#[cfg(feature = "runtime")]
pub mod claims;
#[cfg(feature = "runtime")]
pub mod disk;
#[cfg(feature = "runtime")]
pub mod error;
pub mod game_languages;
#[cfg(feature = "runtime")]
pub mod journal;
pub mod json;
#[cfg(feature = "runtime")]
pub mod loader;
/// The loader's list and trust file alone, without the runtime: the builder's `trust` op keeps a confined game's
/// narrowing of `trust.json` with the game's own rules (build_driver::game_ops).
#[cfg(not(feature = "runtime"))]
pub mod loader {
    pub mod list;
    pub mod trust;
}
pub mod manifest;
pub mod mods;
#[cfg(feature = "runtime")]
pub mod perms;
#[cfg(feature = "runtime")]
pub mod profiles;
#[cfg(feature = "runtime")]
pub mod save_start;
#[cfg(feature = "runtime")]
pub mod script;
#[cfg(feature = "runtime")]
pub mod services;
pub mod settings;
#[cfg(feature = "runtime")]
pub mod spirv;
#[cfg(feature = "runtime")]
pub mod storage;
#[cfg(feature = "runtime")]
pub mod store_disk;
#[cfg(feature = "runtime")]
pub mod system;
#[cfg(feature = "runtime")]
pub mod system_disk;
/// The script system mods' manifests as the build embeds them (`mod.toml` of each of `game/mods`'s), with or without
/// the feature `runtime`: what the builder holds a system mod's network grants to (build_driver::net).
pub mod system_manifests {
    include!(concat!(env!("OUT_DIR"), "/system_manifests.rs"));

    /// System mod `name`'s `mod.toml`, when the build has it.
    #[must_use]
    pub fn of(name: &str) -> Option<&'static [u8]> {
        SYSTEM_MANIFESTS.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
    }
}
#[cfg(feature = "runtime")]
pub mod textures;
#[cfg(feature = "runtime")]
pub mod title_skip;
#[cfg(feature = "runtime")]
pub mod value;
#[cfg(feature = "runtime")]
pub mod watch;

#[cfg(feature = "runtime")]
pub use call::{CallCx, Context, ModId, Promise};
#[cfg(feature = "runtime")]
pub use error::{ApiError, ApiResult, ErrorClass};
pub use mods::Manifest;
#[cfg(feature = "runtime")]
pub use mods::{Mod, ModCx, ModError};
#[cfg(feature = "runtime")]
pub use value::{CallbackId, Handle, Json, Value};
