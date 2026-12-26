//! The cheats' errors.

/// What went wrong finding, reading or switching a cheat.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheatError {
    /// A build id that is not at least 8 bytes (16 hex digits).
    #[error("the build id {0:?} is not 16 hexadecimal digits")]
    BadBuildId(String),
    /// A mod's cheat file could not be read.
    #[error("{mod_folder}: {file} could not be read: {why}")]
    Read {
        /// The mod's folder name.
        mod_folder: String,
        /// The file's name.
        file: String,
        /// Why, as the file service said.
        why: String,
    },
    /// A mod's cheat file is larger than [`crate::cheats::MAX_FILE_BYTES`].
    #[error("{mod_folder}: {file} is {size} bytes, more than a cheat file may be (4 MiB)")]
    TooLarge {
        /// The mod's folder name.
        mod_folder: String,
        /// The file's name.
        file: String,
        /// Its size in bytes.
        size: usize,
    },
    /// No cheat has the switch key.
    #[error("no cheat has the switch {0}")]
    UnknownCheat(String),
    /// The cheat has no switch: a heading, a master cheat (always on) or one not supported.
    #[error("the cheat {key} has no switch: it is {kind}")]
    NotSwitchable {
        /// Its switch key.
        key: String,
        /// What it is ("a heading", "a master cheat", "not supported").
        kind: &'static str,
    },
    /// A cheat action while Enable cheats is off, or the Cheats mod is not running.
    #[error("the cheat action {0} is refused: Enable cheats is off")]
    ActionsOff(i64),
    /// A cheat action's number that names no action.
    #[error("{0} is no cheat action")]
    UnknownAction(i64),
}

impl CheatError {
    /// A stable code for the error, never changed in meaning.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::BadBuildId(_) => "cheats.bad_build_id",
            Self::Read { .. } => "cheats.read",
            Self::TooLarge { .. } => "cheats.too_large",
            Self::UnknownCheat(_) => "cheats.unknown_cheat",
            Self::NotSwitchable { .. } => "cheats.not_switchable",
            Self::ActionsOff(_) => "cheats.actions_off",
            Self::UnknownAction(_) => "cheats.unknown_action",
        }
    }
}
