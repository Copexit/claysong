//! Native mods: the [`Mod`] trait a system mod written in Rust implements, and the [`ModCx`] it is given.
//!
//! A native mod is registered at compile time ([`NativeMod`]: `longshot-game`'s build makes the list from
//! `game/mods/*`, each folder with a `Cargo.toml` one, its entry point [`native_mod!`](crate::native_mod)'s) and uses
//! the API exactly as a script mod does: every call goes through the same typed service methods, checked against the
//! permissions its manifest declares. What it changes is recorded in the undo journal, so turning it off undoes it.

use std::borrow::Cow;

#[cfg(feature = "runtime")]
use game_sites::MainThread;

#[cfg(feature = "runtime")]
use crate::call::ModId;
use crate::settings::decl::SettingDecl;

/// How a system mod starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enabled {
    /// On unless the player switched it off; loads with no mod of the player's too.
    Always,
    /// On unless switched off, but only loads when the player has a mod of their own on.
    WithMods,
}

/// A native mod's manifest: what `mod.toml` says for a script mod.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// Its id: `"system/<name>"`.
    pub id: Cow<'static, str>,
    /// Its name as the Mods tab shows it.
    pub name: Cow<'static, str>,
    /// Its version, `major.minor.patch`.
    pub version: Cow<'static, str>,
    /// The permissions it needs, by their schema names (`"state.read"`, `"hooks.unsafe"`): checked when it is
    /// registered, and granted to it as a system mod.
    pub permissions: Cow<'static, [&'static str]>,
    /// The game's sites its handlers use (`hooks.unsafe`), by name.
    pub sites: Cow<'static, [&'static str]>,
    /// Its settings.
    pub settings: Cow<'static, [SettingDecl]>,
    /// How it starts.
    pub enabled: Enabled,
    /// The player cannot switch it off.
    pub required: bool,
}

/// Why a native mod did not start.
#[cfg(feature = "runtime")]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModError {
    /// An API call it made at start failed.
    #[error(transparent)]
    Api(#[from] crate::error::ApiError),
    /// It refused to start, for its own reason.
    #[error("{0}")]
    Refused(String),
}

/// What a native mod is given each time it is called: the main thread's token, its id, and the API.
#[cfg(feature = "runtime")]
pub struct ModCx<'a> {
    /// Proof that it runs on the main thread, at the acquire phase.
    pub main: &'a MainThread,
    /// Its id.
    pub id: &'a ModId,
    /// The API, as this mod sees it (its grants, its journal).
    pub api: crate::services::ModApi<'a>,
}

#[cfg(feature = "runtime")]
impl ModCx<'_> {
    /// Its manifest, its `mod.toml` as the registry parsed it (`None` only in a test's context).
    #[must_use]
    pub fn manifest(&self) -> Option<&'static Manifest> {
        self.api.manifest()
    }

    /// Its settings.
    pub fn settings(&mut self) -> crate::services::ModSettings<'_> {
        self.api.settings()
    }

    /// Its own data in a scope (`storage`).
    pub fn storage(
        &mut self,
        scope: crate::storage::Scope,
    ) -> crate::error::ApiResult<crate::services::ModStorage<'_>> {
        self.api.storage(scope)
    }

    /// The claims it takes and gives back.
    pub fn claims(&mut self) -> crate::services::ModClaims<'_> {
        self.api.claims()
    }

    /// Its entries in the undo journal.
    pub fn journal(&mut self) -> crate::services::ModJournal<'_> {
        self.api.journal()
    }
}

/// A system mod written in Rust.
#[cfg(feature = "runtime")]
pub trait Mod: Send + 'static {
    /// Called once when it starts, on the main thread, with its permissions granted.
    fn start(&mut self, cx: &mut ModCx<'_>) -> Result<(), ModError>;
    /// Called at each acquire phase while it runs.
    fn frame(&mut self, _cx: &mut ModCx<'_>) {}
    /// One of its settings changed (the player, the mod itself, a save).
    fn setting_changed(&mut self, _cx: &mut ModCx<'_>, _key: &str) {}
    /// Called once before it stops. What it registered is undone by the journal afterwards, whatever it does here.
    fn stop(&mut self, _cx: &mut ModCx<'_>) {}
}

/// A native mod of declarations alone (a `game/mods/<name>/mod.toml` with settings, no crate and no runtime): its
/// settings' effects are the renderer's and the host's, which read the snapshot, so it does nothing itself.
#[cfg(feature = "runtime")]
#[derive(Debug, Default)]
pub struct Declarations;

#[cfg(feature = "runtime")]
impl Mod for Declarations {
    fn start(&mut self, _cx: &mut ModCx<'_>) -> Result<(), ModError> {
        Ok(())
    }
}

/// A native mod's constructor, as the registry holds it: the loader calls it when it starts the mod, never to read
/// its manifest.
#[cfg(feature = "runtime")]
pub type ModCtor = fn() -> Box<dyn Mod>;

/// A built-in Rust mod, as the native mods' registry lists it. `longshot-game`'s build makes the list from
/// `game/mods/*`: each folder with a `Cargo.toml` is one, its manifest (`mod.toml`) checked there by [`native::parse`]
/// (`crate::manifest::native`), so a bad one fails the build.
///
/// [`native::parse`]: crate::manifest::native::parse
#[cfg(feature = "runtime")]
#[derive(Debug, Clone, Copy)]
pub struct NativeMod {
    /// Its folder's name, `game/mods/<name>`; its id is `system/<name>`.
    pub name: &'static str,
    /// Its manifest's text (`mod.toml`'s), as the build embedded it.
    pub json: &'static str,
    /// Its manifest parsed, once, at its first use.
    pub parsed: &'static std::sync::LazyLock<Manifest>,
    /// Its constructor.
    pub ctor: ModCtor,
}

#[cfg(feature = "runtime")]
impl NativeMod {
    /// Its manifest.
    #[must_use]
    pub fn manifest(&self) -> &'static Manifest {
        self.parsed
    }
}

/// A built-in Rust mod's one entry point, in its crate's `lib.rs`: `pub fn new() -> impl Mod`, the mod made of
/// `$make`, for the native mods' registry (which calls it when the loader starts the mod), and a compile-time check
/// that each setting key the code reads (`keys: [..]`) is one its manifest declares. The crate's tests also get
/// `manifest()`, its manifest parsed.
///
/// The manifest is the crate's `mod.toml`, embedded at compile time.
///
/// ```ignore
/// api::native_mod!(FovMod, keys: [settings::FIELD_OF_VIEW]);
/// ```
#[cfg(feature = "runtime")]
#[macro_export]
macro_rules! native_mod {
    (@with $make:expr, $file:literal $(, keys: [$($key:expr),*])?) => {
        /// The mod, not started: the native mods' registry's constructor (`longshot-game`), which the loader calls
        /// when it starts the mod.
        #[must_use]
        pub fn new() -> impl $crate::mods::Mod {
            $make
        }

        /// Its manifest parsed, for its crate's tests (the game reads the registry's).
        #[cfg(test)]
        #[allow(dead_code)]
        pub(crate) fn manifest() -> $crate::Manifest {
            match $crate::manifest::native::parse(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file))) {
                Ok(n) => n.manifest,
                Err(e) => panic!(concat!($file, ": {:?}"), e),
            }
        }

        const _: () = {
            const TEXT: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file));
            $($(assert!(
                $crate::manifest::native::declares(TEXT, $key),
                concat!("a setting key the code reads is not in its ", $file, ": ", stringify!($key))
            );)*)?
        };
    };
    ($make:expr $(, keys: [$($key:expr),* $(,)?])? $(,)?) => {
        $crate::native_mod!(@with $make, "mod.toml" $(, keys: [$($key),*])?);
    };
}
