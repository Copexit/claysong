//! What the builder hands `mod`: its context ([`BuilderCx`]), the same for every command.
//!
//! The builder parses its own flags (`--profile`, `--output`; the cache is CLAYSONG_CACHE's) before the command's and
//! passes the rest through untouched; it finds the profile, the game input and the version folder its usual way. `mod run` plays
//! through [`BuilderCx::play`], the builder's normal play path (the fast check, an update when needed, the start,
//! crash and restart handling), with the mod's folder linked in as a dev mod.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

/// How a command reports: lines for a person, or one JSON document on stdout for a launcher (`--output json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputMode {
    /// Lines for a person.
    #[default]
    Text,
    /// One JSON document on stdout.
    Json,
}

/// A play the builder runs for `mod run`: its normal play path, with more mod folders and arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayRequest {
    /// The profile to play (`None`: the builder's own).
    pub profile: Option<PathBuf>,
    /// Mod folders the game takes as dev mods, beside the profile's (through `CLAYSONG_DEV_MODS`).
    pub extra_mod_dirs: Vec<PathBuf>,
    /// Arguments for the game.
    pub game_args: Vec<OsString>,
    /// Variables for the game's environment.
    pub env: Vec<(OsString, OsString)>,
}

/// A question for the player in the builder's own confirmation window (#2286's: the title, the body, the facts as
/// key and value lines, Accept and Decline, an input guard).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Confirmation {
    /// The window's title.
    pub title: String,
    /// What it asks.
    pub body: String,
    /// The facts: the mod, its source, its code hash, its permissions.
    pub facts: Vec<(String, String)>,
}

/// The builder's context for `mod`.
pub struct BuilderCx<'a> {
    /// The profile's folder (`--profile`), when there is one.
    pub profile_dir: Option<PathBuf>,
    /// The game input (a `.nup` or a dump folder) the builder knows of.
    pub game_input: Option<PathBuf>,
    /// The game version's folder (the built game).
    pub version_dir: Option<PathBuf>,
    /// The builder's cache folder (CLAYSONG_CACHE): the mods installed from sources live in its `mods/` (fetched again by
    /// their hash when missing), with the sources' indexes and the media. A profile's manual mods are its own
    /// `mods/` folder, never here.
    pub cache_dir: PathBuf,
    /// `--output`.
    pub output: OutputMode,
    /// The builder's play path.
    pub play: &'a dyn Fn(PlayRequest) -> ExitCode,
    /// The builder's confirmation window: whether the player accepted.
    pub confirm: &'a dyn Fn(&Confirmation) -> bool,
}

impl std::fmt::Debug for BuilderCx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuilderCx")
            .field("profile_dir", &self.profile_dir)
            .field("game_input", &self.game_input)
            .field("version_dir", &self.version_dir)
            .field("cache_dir", &self.cache_dir)
            .field("output", &self.output)
            .finish_non_exhaustive()
    }
}
