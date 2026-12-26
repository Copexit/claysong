//! The environment variables only the real environment may set: the sandbox's switches and what the builder hands
//! the game (its pipes, its fds: what the game needs before its channel's `hello`, which says the rest,
//! crate::channel::Start). Never from a player's `claysong_env.txt`, nor from the file `HOS_ENV_FILE`
//! names (which a confined run may be able to write): a run must not be able to turn the next run's sandbox off, or
//! hand it another builder's pipes, through a file (docs/dev/reference/sandbox.md).
//!
//! And the switches whose value is a path ([`names_path`]): a player's file sets none of them, since the Windows
//! plan grants what such a path names (crate::env_line).
//!
//! One list for the builder's environment of the game (crate::game_env) and its Linux and Windows confinement
//! ([`own`]): the game reads no file of switches, so it has no copy.

/// The names, each whole.
pub const OWN: [&str; 6] = [
    "HOS_SANDBOX",
    "CLAYSONG_BUILDER_PIPES",
    "CLAYSONG_PADS_FD",
    "CLAYSONG_FILES_FD",
    "CLAYSONG_CRASH_BLOCK",
    "CLAYSONG_NUP_HANDLE",
];

/// And every name that starts with this (the sandbox's own switches).
pub const OWN_PREFIX: &str = "CLAYSONG_SANDBOX_";

/// The name endings of a switch whose value is a path.
pub const PATH_TAILS: [&str; 7] = ["_FILE", "_DIR", "_DIRS", "_PATH", "_STORE", "_ROOT", "_HOME"];

/// The switches whose value is a file or a folder under a name that does not say so, or that press buttons and
/// menu keys on a timer (a shared file erased a save from the file select).
pub const PATH_BY_NAME: [&str; 33] = [
    "HOS_AUDIO_DUMP",
    "HOS_AUDIO_WB_DUMP",
    "HOS_SHADER_DUMP",
    "HOS_FS_OVERLAY",
    "HOS_INPUT_LIVE",
    "HOS_INPUT_SCRIPT",
    "HOS_SAMPLE_ALL",
    "HOS_SLOW_FRAMES",
    "HOS_CHAIN",
    "HOS_WATCH",
    "HOS_CRASH_TEST",
    "HOS_MOD_TESTS",
    "HOS_MOD_TESTS_OUT",
    "HOS_PRESENT_TRACE",
    "CLAYSONG_BUILDER_HOME",
    "CLAYSONG_BUILDER_CHANNEL",
    "CLAYSONG_DEV_MODS",
    "LONGSHOT_PROFILE",
    "LONGSHOT_SHADER_CACHE",
    "LONGSHOT_SHADER_STORE",
    "CLAYSONG_MOD_STORE",
    "RX_VK_SHOTS",
    "RX_VK_SHOT_GO",
    "RX_VK_FRAMELOG",
    "RX_VK_FRAME_LOG",
    "RX_VK_HANG_DUMP",
    "RX_VK_DUMP",
    "RX_VK_DUMP_SPV",
    "RX_VK_DUMP_MESH_SPV",
    "RX_VK_DUMP_STAGES",
    "RX_VK_DUMP_FAILED",
    "RX_VK_IR",
    "RX_VK_MENU_SCRIPT",
];

/// Whether `name` is a switch whose value is a path: one ending in a [`PATH_TAILS`] (and longer than it), or one of
/// [`PATH_BY_NAME`].
#[must_use]
pub fn names_path(name: &str) -> bool {
    PATH_TAILS.iter().any(|t| name.len() > t.len() && name.ends_with(t)) || PATH_BY_NAME.contains(&name)
}

/// Whether `name` is one only the real environment may set (Windows: in any case, as its names are case-blind).
#[must_use]
pub fn own(name: &str) -> bool {
    own_on(name, cfg!(windows))
}

/// [`own`], the names compared case-blind or not.
#[must_use]
pub fn own_on(name: &str, case_blind: bool) -> bool {
    let upper;
    let name = if case_blind {
        upper = name.to_ascii_uppercase();
        upper.as_str()
    } else {
        name
    };
    OWN.contains(&name) || name.starts_with(OWN_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names() {
        assert!(own("HOS_SANDBOX") && own("CLAYSONG_SANDBOX_ANYTHING") && own("CLAYSONG_PADS_FD"));
        assert!(!own("HOS_CONTROL") && !own("RX_VK_NOOPT") && !own("LONGSHOT_PROFILE"));
        assert!(names_path("RX_VK_DLSS_DIR") && names_path("HOS_PRESENT_TRACE") && names_path("LONGSHOT_SHADER_STORE"));
        assert!(!names_path("_DIR") && !names_path("RX_VK_NOOPT"));
    }
}
