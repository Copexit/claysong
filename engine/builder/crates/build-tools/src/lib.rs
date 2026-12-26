//! What builds Claysong and its builder, one copy of it for everyone who needs it (docs/dev/reference/releases.md,
//! "tools.lock" and "Pull requests' and main's builds"):
//!
//! - [`lock`]: tools.lock, the one list of the tools, read and checked;
//! - [`install`]: its tools downloaded, checked by size and SHA-256, and unpacked, by any of [`archive`]'s kinds;
//! - [`source`]: a commit's archive checked and unpacked;
//! - [`cargo`]: a commit's longshot-builder compiled with the tools its source pins, as the release compiles one;
//! - [`cache`]: the folder all of that is kept in, and its cap;
//! - `pack`: an archive of ours made (the feature `pack`);
//! - [`paths`]: the rule for a name an archive or a list gives.
//!
//! `longshot-builder from-source`, the Claysong Launcher and developers (`mise run tools`, the `build-tools` program)
//! use it. It downloads nothing and runs nothing by itself: the caller gives it a [`Host`], and runs the commands it
//! makes. Nothing but the standard library, and crates that read archives.
//!
//! **The Claysong Launcher holds a copy of this folder** (its `vendor/build-tools`, made and checked by its
//! `scripts/build_tools.py`): a change here reaches it when that copy is made again.

#[cfg(feature = "install")]
pub mod archive;
#[cfg(feature = "install")]
pub mod cache;
#[cfg(feature = "install")]
pub mod cargo;
#[cfg(feature = "install")]
pub mod install;
pub mod lock;
#[cfg(feature = "pack")]
pub mod pack;
pub mod paths;
#[cfg(feature = "install")]
pub mod source;

/// This system's name in tools.lock.
pub const SYSTEM: &str = if cfg!(windows) { "windows-x64" } else { "linux-x64" };
/// The Rust target a builder is built for on this system: what the release builds (Linux against glibc, Windows with
/// llvm-mingw's gnullvm).
pub const TRIPLE: &str = if cfg!(windows) { "x86_64-pc-windows-gnullvm" } else { "x86_64-unknown-linux-gnu" };

/// What the caller does for an install: its downloads, hearing how far it is, and stopping it.
#[cfg(feature = "install")]
pub trait Host {
    /// `url`'s bytes into the file `to` (made or replaced), no more than `most`, `so_far` told the bytes as they come.
    /// https only, its redirects too.
    fn get(&self, url: &str, to: &std::path::Path, most: u64, so_far: &dyn Fn(u64)) -> Result<(), String>;
    /// What is happening, and how far it is (0 to 1).
    fn say(&self, _what: &str, _done: f64) {}
    /// `Err` to stop (the player cancelled): why.
    fn go_on(&self) -> Result<(), String> {
        Ok(())
    }
}

/// A [`Host`] with no network that says nothing.
#[cfg(feature = "install")]
#[derive(Debug)]
pub struct Quiet;

#[cfg(feature = "install")]
impl Host for Quiet {
    fn get(&self, url: &str, _: &std::path::Path, _: u64, _: &dyn Fn(u64)) -> Result<(), String> {
        Err(format!("{url}: not downloaded"))
    }
}
