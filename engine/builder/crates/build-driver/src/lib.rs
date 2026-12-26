//! The builder's driver (`longshot-builder`): a player's own dump to a game folder.
//!
//! [`build::build`] runs the stages in order, each with its cache ([`build`]'s docs): the read stage
//! ([`read::ReadStage`], over game-files and image), the lift (lift::whole), the compile (build_compile), the
//! finish (the game folder's files, [`folder`]; the assets, [`assets`], over build-assets) and the shader preparation
//! ([`shaders`], supervised by [`supervisor`]). Each stage is called through one seam ([`stages`]), so a test runs the
//! driver with its own and a stage still being written is one change to bring in.
//!
//! - [`options`]: what a build is asked (the game, the folder, the player's choices);
//! - [`layout`]: the per-user cache, a work folder per game folder, the stores every work folder shares;
//! - [`folder`]: the game folder's checks, the files swapped in, its own files and its record for `update`;
//! - [`play`]: the version folder players start Claysong from, a profile's profile.json, the fast check and play;
//! - [`dev_runtime`]: `dev runtime`, a developer's game folder sharing a base game folder's files and caches;
//! - [`verify`]: a game folder checked against what the builder put there, and repaired;
//! - [`sdk`]: the SDK tools' old place in the game folder (`sdk/tools/`), which the finish empties;
//! - [`times`], [`log`]: the builds' times and the run log.
//!
//! Everything it says goes through build-core's [`build_core::report::Reporter`]: JSON Lines with `--output json`, text for
//! a person otherwise (docs/dev/reference/build-events.md).

pub mod assets;
pub mod bug_report;
pub mod build;
pub mod channel;
pub mod clashes;
pub mod dev_runtime;
pub mod folder;
pub mod game_ops;
pub mod hle;
pub mod layout;
pub mod log;
pub mod modhook;
pub mod mods_watch;
pub mod modsites;
pub mod net;
pub mod net_ask;
pub mod options;
pub mod perf;
pub mod play;
pub mod read;
pub mod runtimes;
pub mod sdk;
pub mod shaders;
pub mod sources;
pub mod stages;
pub mod storage;
pub mod supervisor;
pub mod times;
pub mod tools;
pub mod verify;

pub use build::{Built, Places};
/// What a compile makes (`longshot-builder compile`'s modes).
pub use build_compile::Mode as CompileMode;
pub use options::{BuildOptions, CompileShaders, GameSource, GuestProfile, Upscaler};
pub use stages::Stages;

static FLAGS: std::sync::Mutex<std::collections::BTreeMap<String, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// A build setting given on the command line (`--cache`, `--ngx-sdk`, `--builder-exe`), by the variable it once was
/// only: [`env`] answers it over the environment's (docs/dev/reference/build.md, "Build switches").
pub fn set_flag(name: &str, value: &str) {
    FLAGS.lock().unwrap_or_else(|p| p.into_inner()).insert(name.to_string(), value.to_string());
}

/// The file of switches' values the builder takes for itself ([`use_switches_file`]).
static FILE: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// The file of switches (`HOS_ENV_FILE`'s, else the profile's `claysong_env.txt`, else the game folder's) is the
/// builder's as well as the game's: its lines, as [`build_core::game_env::resolve`] takes them for the game (`get` the
/// real environment, `cwd` the game's working folder, `game` its folder), answer [`env`] for a name the real
/// environment leaves unset. Its notes are said once, when the game starts (`game_env::apply`), not here.
pub fn use_switches_file(
    get: &dyn Fn(&str) -> Option<std::ffi::OsString>,
    cwd: &std::path::Path,
    game: Option<&std::path::Path>,
) {
    let set = build_core::game_env::resolve(get, cwd, game).set;
    *FILE.lock().unwrap_or_else(|p| p.into_inner()) = set;
}

/// The file of switches' value for `name` ([`use_switches_file`]).
fn from_file(name: &str) -> Option<String> {
    let file = FILE.lock().unwrap_or_else(|p| p.into_inner());
    file.iter().find(|(k, _)| build_core::game_env::same_name(k, name)).map(|(_, v)| v.clone())
}

/// An environment variable, `None` when unset or not Unicode (the one place the driver reads the environment): a
/// command line's setting of the same name ([`set_flag`]) first, then the environment, then the file of switches
/// ([`use_switches_file`]) for a name the environment leaves unset.
pub fn env(name: &str) -> Option<String> {
    env_os(name).and_then(|v| v.into_string().ok())
}

/// [`env`] as the system has it: a value that is not Unicode (a home folder's name on Linux) is kept, not dropped.
pub fn env_os(name: &str) -> Option<std::ffi::OsString> {
    let flag = FLAGS.lock().unwrap_or_else(|p| p.into_inner()).get(name).cloned();
    flag.map(Into::into).or_else(|| std::env::var_os(name)).or_else(|| from_file(name).map(Into::into))
}

pub use build_tools::archive::sha256_file;

/// The SHA-256 of a text, lower-case hex.
pub fn sha256_text(text: &str) -> String {
    use sha2::Digest;
    build_core::key::to_hex(&sha2::Sha256::digest(text.as_bytes()))
}

/// A test's own empty folder (`<target>/test-scratch/build-driver-<name>-<pid>`), spelled as `std::path::absolute`
/// spells it: the form the code under test gives a folder it was handed (a profile's, `--profile`'s), so a test that
/// compares the two compares one spelling (Windows drops the `..` and writes `\`; Unix keeps them).
#[cfg(test)]
pub(crate) fn scratch(name: &str) -> std::path::PathBuf {
    // (under the target folder, on the disk: the system's temporary folder may be memory, and these hold game-folder
    // sized trees and stand-in games)
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), |t| root.join(t));
    let d = target.join("test-scratch").join(format!("build-driver-{name}-{}", std::process::id()));
    let d = std::path::absolute(&d).unwrap_or(d);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod switches_file_tests {
    /// The file of switches answers the builder's own switches ([`super::env`]) for a name the environment leaves
    /// unset, never over the environment's (here `PATH`), and never a name the game would not get from it either.
    #[test]
    fn a_builder_switch_from_the_file_takes_effect() {
        let d = super::scratch("switches-file");
        let file = d.join("switches.txt");
        std::fs::write(&file, "CLAYSONG_TEST_FROM_FILE=3\nPATH=/nowhere\nHOS_SANDBOX=0\n").unwrap();
        let real = |k: &str| match k {
            "HOS_ENV_FILE" => Some(file.clone().into_os_string()),
            _ => std::env::var_os(k),
        };
        assert_eq!(super::env("CLAYSONG_TEST_FROM_FILE"), None, "nothing before the file is taken");
        super::use_switches_file(&real, &d, None);
        assert_eq!(super::env("CLAYSONG_TEST_FROM_FILE").as_deref(), Some("3"));
        assert_eq!(super::env_os("PATH"), std::env::var_os("PATH"), "the environment goes first");
        assert_eq!(super::env("HOS_SANDBOX"), std::env::var("HOS_SANDBOX").ok(), "the sandbox's own: never a file's");
        let _ = std::fs::remove_dir_all(&d);
    }
}
