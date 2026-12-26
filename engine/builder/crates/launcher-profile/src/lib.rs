//! A launcher profile: one folder that is what a player's profile plays with, which the launcher (or the builder's
//! first run) makes and the builder and the game are given whole (`LONGSHOT_PROFILE=<folder>`, [`SWITCH`]). The layout
//! and the file's format are docs/dev/reference/profiles.md's; the C# launcher follows the same page, and the game's
//! own paths are host/claysong_profile.h's.
//!
//! ```text
//! <profile>/
//!   profile.json         which profile it is: its name, colour, the version and the game copy it plays, its build's
//!                        upscalers, the save slot it starts on ([`Profile`]); every key it does not know kept
//!   settings/            the game's settings, its own folder: settings.toml, one table per mod, only what differs
//!                        from the defaults (game/crates/longshot-game/src/settings_file.rs); an older Claysong's
//!                        settings.ini there is read into it once by the game; RecompLauncher's launcher.ini there
//!                        read over it at each start ([`SETTINGS_LAUNCHER`])
//!   saves/               the saves alone: save/<uid>/slot_NN/, save-work/
//!   mods/                its mods, manifest mods alone (a folder with mod.toml each; one in an emulator's layout is
//!                        imported first: `Longshot.exe mod import`)
//! ```
//!
//! What is here: [`Profile`], `profile.json` read and written keeping every key it does not know as it is, in its
//! place (the Mod API's `"mods"` among them); [`Layout`], the folder's paths. The builder's play
//! (build_driver::play::Profile) reads and writes the file through it alone.

mod edit;
mod file;
mod mods;

pub use edit::{EDIT_LOCK, EditGuard, LockError, WAIT as EDIT_WAIT, edit_lock};
pub use mods::{ModsError, UNSAFE_TIER, set_mods};

pub use file::{Error, FILE_MAX, Profile, Upscaler, VERSION, write_in_place};
/// A value as the file has it ([`Profile::raw`], [`Profile::put`]).
pub use serde_json::value::RawValue;

use std::path::{Path, PathBuf};

/// The environment switch that names the profile's folder (host/claysong_profile.h's `LONGSHOT_PROFILE`).
pub const SWITCH: &str = "LONGSHOT_PROFILE";

/// The profile's own file.
pub const FILE: &str = "profile.json";
/// The game's settings' folder, its own (build_core::settings_folder makes it and tells the game its file): the
/// confined game reads it alone, the builder writes its file.
pub const SETTINGS_DIR: &str = "settings";
/// The game's settings file, in [`SETTINGS_DIR`] (build_core::settings_folder's choice, said in the game's `hello`):
/// TOML, one table per mod, written for the game alone.
pub const SETTINGS: &str = "settings.toml";
/// An older Claysong's settings file, `longshot_options.ini`'s `key=value` lines, in [`SETTINGS_DIR`] (at the profile's
/// top before that): the game reads it once into [`SETTINGS`] when that is not there, and leaves it as it is.
pub const SETTINGS_OLD: &str = "settings.ini";
/// A launcher's settings, in [`SETTINGS_DIR`]: `key=value` lines that RecompLauncher writes before each start
/// (recomplauncher.json `config`: it cannot write [`SETTINGS`]' quoted tables). The game reads, at each start, the
/// lines changed since it last read them over [`SETTINGS`] (game/crates/longshot-game settings_file::LAUNCHER_FILE).
pub const SETTINGS_LAUNCHER: &str = "launcher.ini";
/// The saves' folder: `save/` and `save-work/` alone (host/claysong_profile.h's `claysong_profile_saves`).
pub const SAVES: &str = "saves";
/// The mods' folder: manifest mods alone (docs/dev/reference/mods.md).
pub const MODS: &str = "mods";
/// The builder's own state for the profile (the game log's tail halves): no rule or ACL grants the game anything in
/// it, so what the builder reads back from it is its own.
pub const BUILDER_STATE: &str = "builder";

/// A profile's folder and the paths in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    dir: PathBuf,
}

impl Layout {
    /// The profile in `dir` (made whole from the working folder when it is relative).
    #[must_use]
    pub fn new(dir: impl AsRef<Path>) -> Layout {
        let dir = dir.as_ref();
        Layout { dir: std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()) }
    }

    /// The folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `profile.json`.
    #[must_use]
    pub fn file(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    /// `settings/settings.toml`.
    #[must_use]
    pub fn settings(&self) -> PathBuf {
        self.dir.join(SETTINGS_DIR).join(SETTINGS)
    }

    /// `settings/settings.ini`: an older Claysong's, read once by the game ([`SETTINGS_OLD`]).
    #[must_use]
    pub fn settings_old(&self) -> PathBuf {
        self.dir.join(SETTINGS_DIR).join(SETTINGS_OLD)
    }

    /// `saves/`.
    #[must_use]
    pub fn saves(&self) -> PathBuf {
        self.dir.join(SAVES)
    }

    /// `mods/`.
    #[must_use]
    pub fn mods(&self) -> PathBuf {
        self.dir.join(MODS)
    }

    /// `builder/`, the builder's own ([`BUILDER_STATE`]).
    #[must_use]
    pub fn builder_state(&self) -> PathBuf {
        self.dir.join(BUILDER_STATE)
    }

    /// The edit lock's file ([`EDIT_LOCK`]).
    #[must_use]
    pub fn edit_lock(&self) -> PathBuf {
        self.dir.join(EDIT_LOCK)
    }

    /// `profile.json` read ([`Profile::read`]).
    ///
    /// # Errors
    /// As [`Profile::read`].
    pub fn read(&self) -> Result<Profile, Error> {
        Profile::read(&self.file())
    }
}

#[cfg(test)]
mod tests;
