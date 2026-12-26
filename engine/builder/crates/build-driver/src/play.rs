//! Play: the version folder players start Claysong from, and a profile (docs/dev/reference/build.md, "Play").
//!
//! ```text
//! <version>/Longshot.exe | Claysong   the builder (a release's longshot-builder): the program players start
//! <version>/builds/<build>/                  a game folder it builds (its record, crate::folder::RECORD_FILE, inside):
//!                                            `default`, or the Mod API's stamp of a profile's code mods ([`mods_stamp`])
//! <version>/profile/                         the default profile (`--profile <dir>` names another, anywhere)
//! <profile>/profile.json                     the profile (docs/dev/reference/profiles.md): this builder reads and
//!                                            writes its `game` and `upscalers` alone ([`Profile`]), every other key
//!                                            kept; the game reads its `start_slot`
//! <profile>/settings/settings.toml           the game's settings ([`settings`]; an older settings.ini there is read
//!                                            into it once by the game, [`settings_old`])
//! <profile>/saves/                           the saves alone: save/, save-work/ ([`saves`])
//! <profile>/mods/                            its mods, manifest mods alone ([`mods`])
//! ```
//!
//! The game takes the last three from `LONGSHOT_PROFILE` (host/claysong_profile.h), and from nowhere else (a
//! developer's run plays a profile of its own). Its logs and caches stay in the game folder (`builds/<build>/logs/`, `cache/`), made again by
//! any build; the rest of its user folder (recordings, the mouse's sensitivity) stays in the per-user place, as a game
//! started by itself has it.
//!
//! Playing ([`play`]): the profile's profile.json read, then the fast check ([`check`], a stamp the last build for a
//! profile left in the game folder's record against now), an update only when that says so, then the game, given the
//! profile (`LONGSHOT_PROFILE`: the game takes its saves, settings and start slot from it, and the Mod API's its mods), started
//! again after an update whenever it asked for one over its channel and exited normally (a few times in a row at most).
//! The vendors' licences the player accepted are the profile's (`"licenses"`, each for the pin it was accepted for:
//! [`Profile::licenses`]): an update downloads a vendor's files only when the profile accepted them at this builder's pin.

use crate::folder::{Record, Stamp};
use crate::{BuildOptions, GameSource, Upscaler};
use build_core::{Error, Result};
use std::path::{Path, PathBuf};

/// The names longshot-builder plays by with any arguments (RecompLauncher's zip, longshot-packager's `release
/// recomplauncher`; recomplauncher.json's `start.program`), and has in a version folder.
pub const NAMES: [&str; 2] = ["Longshot.exe", "Claysong"];

/// The profile's file in a profile folder.
pub const PROFILE_FILE: &str = launcher_profile::FILE;
// (the code mods' stamp and the game folder it names: game_files::code_mods, the one rule the tools take too)
pub use game_files::code_mods::{BUILDS, DEFAULT_BUILD};

/// The mod store the builder installs into and gives the game ([`MOD_STORE_VAR`]): `<cache>/mods` of the per-user
/// cache ([`crate::layout::cache_root`]).
#[must_use]
pub fn mod_store() -> PathBuf {
    crate::layout::cache_root(crate::env_os).join("mods")
}

/// The code mods' stamp of the profile at `profile` (`game_files::code_mods::mods_stamp`, its pins read from
/// [`mod_store`]): it names the game folder.
#[must_use]
pub fn mods_stamp(profile: &Path) -> Option<String> {
    game_files::code_mods::mods_stamp(profile, Some(&mod_store()))
}
/// The default profile's folder in a version folder.
pub const PROFILE: &str = "profile";
/// The profile's saves folder, save/ and save-work/ alone (host/claysong_profile.h's `claysong_profile_saves`).
pub const SAVES: &str = launcher_profile::SAVES;
/// The profile's settings file (build_core::settings_folder's choice for a profile).
pub const SETTINGS: &str = launcher_profile::SETTINGS;
/// The profile's mods folder: manifest mods alone (docs/dev/reference/mods.md).
pub const MODS: &str = launcher_profile::MODS;
/// The variable the game is given its profile in (absolute).
pub const PROFILE_VAR: &str = launcher_profile::SWITCH;
/// The game's switch naming the mod store (`<cache>/mods`, docs/dev/reference/mod-store.md): the loader reads a
/// profile's mods from sources through their records there, the sandbox reads its `blobs/` and `versions/`.
pub const MOD_STORE_VAR: &str = code_mods::STORE_SWITCH;
/// The variable a dev run gives the game its extra mod folders in (`longshot-builder mod run`, [`crate::modhook`]): the
/// folders joined by the OS's path separator (`:`, `;` on Windows), each a mod's folder to hero in beside the profile's
/// mods. The Mod API's game side reads it (host/claysong_profile.h's `CLAYSONG_DEV_MODS`).
pub const DEV_MODS_VAR: &str = "CLAYSONG_DEV_MODS";
/// The variable `play --safe-start` gives the game (`1`), for that play's starts: the Mod API's game side starts no mod
/// then and says why (a player's way back in when a mod stops the game starting).
pub const SAFE_START_VAR: &str = "CLAYSONG_SAFE_START";
/// The variable `play --set` sets: the mods' settings for that play alone (the game's `run_set.rs`).
pub const SET_VAR: &str = "LONGSHOT_SET";
/// The switches of a play's first start alone ([`Host::start`]'s `again`): `--safe-start` and `--set`.
pub const ONE_OFF_VARS: [&str; 2] = [SAFE_START_VAR, SET_VAR];
/// How many times in a row the game is built and started again after it asked for a build over its channel
/// (`restart` with `build`, [`crate::channel`]) and exited normally. A restart without a build is not counted, and
/// starts the count again.
pub const MAX_RESTARTS: u32 = 3;

/// profile.json, as far as this builder plays it: the copy and the upscalers. Read and written by the one reader and
/// writer, the `launcher-profile` crate (docs/dev/reference/profiles.md): every other key (the launcher's `name`,
/// `start_slot`, the Mod API's `mods`, ...) is kept as it was, in its place.
#[derive(Clone, Debug)]
pub struct Profile {
    /// The player's copy: a .nup file, or a dump folder (`romfs/` and `exefs/`). Relative: to the profile folder.
    pub game: Option<PathBuf>,
    /// The upscalers built in (`dlss`, `fsr4`, `xess`). One whose vendor's licence the profile has not accepted at
    /// this builder's pin ([`Profile::licenses`]) is left out of an update, said.
    pub upscalers: Vec<Upscaler>,
    /// `"language"`: the game's language (a code, `en-US`); none, the folder's or the system's.
    pub language: Option<String>,
    /// `"prepare_shaders"`: whether a build prepares the shaders (default true); off, the game's first start does.
    pub prepare_shaders: bool,
    /// The file as it was read (or made), every key in it: [`Profile::write`] puts the settings above into it when
    /// they changed.
    pub file: launcher_profile::Profile,
    /// `"streamline"`: whether the player chose NVIDIA Streamline (default false; written as `true`, the key taken out
    /// when off). Its runtime comes with the licenses' receipt as well: [`Profile::streamline_wanted`].
    pub streamline: bool,
}

impl Default for Profile {
    fn default() -> Profile {
        Profile {
            game: None,
            upscalers: Vec::new(),
            language: None,
            prepare_shaders: true,
            file: launcher_profile::Profile::default(),
            streamline: false,
        }
    }
}

/// The same copy and upscalers, and the same file once they are put in it (what [`Profile::write`] would write).
impl PartialEq for Profile {
    fn eq(&self, o: &Profile) -> bool {
        self.game == o.game
            && self.upscalers == o.upscalers
            && self.language == o.language
            && self.prepare_shaders == o.prepare_shaders
            && self.streamline == o.streamline
            && match (self.synced(), o.synced()) {
                (Ok(a), Ok(b)) => a == b,
                _ => self.file == o.file,
            }
    }
}

/// The builder's upscaler of the profile's.
fn upscaler_of(u: launcher_profile::Upscaler) -> Upscaler {
    match u {
        launcher_profile::Upscaler::Dlss => Upscaler::Dlss,
        launcher_profile::Upscaler::Fsr4 => Upscaler::Fsr4,
        launcher_profile::Upscaler::Xess => Upscaler::Xess,
    }
}

/// The profile's upscaler of the builder's.
fn upscaler_to(u: Upscaler) -> launcher_profile::Upscaler {
    match u {
        Upscaler::Dlss => launcher_profile::Upscaler::Dlss,
        Upscaler::Fsr4 => launcher_profile::Upscaler::Fsr4,
        Upscaler::Xess => launcher_profile::Upscaler::Xess,
    }
}

impl Profile {
    /// A new profile (`{"v":1,"name":"Default"}`) of copy `game`.
    pub fn new(game: PathBuf) -> Profile {
        let mut file = launcher_profile::Profile::new();
        file.set_string("name", Some("Default"));
        let mut p = Profile { game: Some(game), file, ..Profile::default() };
        // (the copy in the file too, when it is text: a new profile reads back as made)
        if let Ok(f) = p.synced() {
            p.file = f;
        }
        p
    }

    /// Profile folder `dir`'s profile.json: `None` when it has none; the player told when it can't be read, is not
    /// one, or is of a newer format.
    pub fn read(dir: &Path) -> Result<Option<Profile>> {
        let path = dir.join(PROFILE_FILE);
        let bad = |why: String| {
            Error::player(
                "profile_unreadable",
                format!(
                    "{} is not a profile Claysong can read ({why}). Set the game up again from your launcher, or \
                     delete that file and start Claysong again to choose your game files.",
                    path.display()
                ),
            )
        };
        let file = match launcher_profile::Profile::read(&path) {
            Ok(f) => f,
            Err(launcher_profile::Error::Missing) => return Ok(None),
            Err(launcher_profile::Error::Io(e)) => return Err(Error::io(&path, std::io::Error::other(e))),
            // (a newer one may have keys of another meaning: never written over)
            Err(launcher_profile::Error::Newer(n)) => {
                return Err(bad(format!("format {n}, from a newer Claysong: update Claysong")));
            }
            Err(e) => return Err(bad(e.to_string())),
        };
        let game = match file.raw("game").map(|v| v.get()) {
            None | Some("null") => None,
            Some(_) => Some(PathBuf::from(file.game().ok_or_else(|| bad("its \"game\" is not text".into()))?)),
        };
        let upscalers = file
            .upscalers()
            .map_err(|name| bad(format!("its upscalers name {name:?}, which this Claysong does not know")))?
            .into_iter()
            .map(upscaler_of)
            .collect();
        let language = file.string("language").filter(|l| !l.is_empty());
        let prepare_shaders = match file.raw("prepare_shaders").map(|v| v.get()) {
            None | Some("true") => true,
            Some("false") => false,
            Some(other) => return Err(bad(format!("its \"prepare_shaders\" is {other}, not true or false"))),
        };
        let streamline = match file.raw("streamline").map(|v| v.get()) {
            None | Some("false") => false,
            Some("true") => true,
            Some(other) => return Err(bad(format!("its \"streamline\" is {other}, not true or false"))),
        };
        Ok(Some(Profile { game, upscalers, language, prepare_shaders, file, streamline }))
    }

    /// The file with the copy and the upscalers put in, each only when it changed (a value that did not keeps its
    /// text). A copy whose path is not text can't be written.
    fn synced(&self) -> Result<launcher_profile::Profile> {
        let mut f = self.file.clone();
        match &self.game {
            Some(g) => {
                let text = g.to_str().ok_or_else(|| {
                    Error::player(
                        "profile_unreadable",
                        format!("{} can't be written in a profile: its name is not text", g.display()),
                    )
                })?;
                if f.game().as_deref() != Some(text) {
                    f.set_string("game", Some(text));
                }
            }
            None => f.remove("game"),
        }
        let had: Vec<Upscaler> = f.upscalers().unwrap_or_default().into_iter().map(upscaler_of).collect();
        if self.upscalers.is_empty() {
            f.remove("upscalers");
        } else if had != self.upscalers {
            f.set_upscalers(&self.upscalers.iter().copied().map(upscaler_to).collect::<Vec<_>>());
        }
        if f.string("language") != self.language {
            f.set_string("language", self.language.as_deref());
        }
        let had_prepare = f.raw("prepare_shaders").is_none_or(|v| v.get() != "false");
        if self.prepare_shaders {
            f.remove("prepare_shaders");
        } else if had_prepare {
            f.put("prepare_shaders", serde_json::value::RawValue::from_string("false".into()).expect("JSON"));
        }
        let had_streamline = f.raw("streamline").is_some_and(|v| v.get() == "true");
        if !self.streamline {
            f.remove("streamline");
        } else if !had_streamline {
            f.put("streamline", serde_json::value::RawValue::from_string("true".into()).expect("JSON"));
        }
        Ok(f)
    }

    /// Written as `dir`'s profile.json (whole or not at all), every key it was read with kept.
    pub fn write(&self, dir: &Path) -> Result<()> {
        let path = dir.join(PROFILE_FILE);
        self.synced()?.write(&path).map_err(|e| Error::io(&path, e))
    }

    /// The vendors whose licences the profile accepted for the files this builder downloads (`"licenses"`, each
    /// vendor's at its pin: [`crate::runtimes::Vendor::pin`]). One accepted for an earlier pin is asked again.
    pub fn licenses(&self) -> Vec<crate::runtimes::Vendor> {
        let file = self.file.licenses();
        crate::runtimes::Vendor::ALL.into_iter().filter(|v| file.get(v.name()).is_some_and(|p| p == v.pin())).collect()
    }

    /// `vendors`' licences accepted, each for this builder's pin (`--accept-licenses` for a profile), in the file
    /// once it is written ([`Profile::write`]).
    pub fn accept(&mut self, vendors: &[crate::runtimes::Vendor]) {
        let file = self.file.licenses();
        for v in vendors {
            if file.get(v.name()).is_none_or(|p| p != v.pin()) {
                self.file.set_license(v.name(), v.pin());
            }
        }
    }

    /// Whether the profile accepted NVIDIA's licenses for Streamline's runtime at this builder's pin (`"licenses"`'s
    /// `streamline`: [`crate::runtimes::SL_PIN`], written by a launcher, never by the builder). One accepted for an
    /// earlier pin is asked again.
    pub fn streamline_accepted(&self) -> bool {
        self.file.licenses().get("streamline").is_some_and(|p| p == crate::runtimes::SL_PIN)
    }

    /// Whether the build takes Streamline's runtime, as far as the profile says: chosen
    /// ([`Profile::streamline`]), its licenses accepted ([`Profile::streamline_accepted`]), with DLSS, on Windows (the
    /// one platform Streamline has a runtime for; crate::runtimes::takes_streamline says the rest: no developer's
    /// Streamline SDK).
    pub fn streamline_wanted(&self) -> bool {
        self.streamline_wanted_on(cfg!(windows))
    }

    /// [`Profile::streamline_wanted`] for a build for Windows (`windows`) or not.
    fn streamline_wanted_on(&self, windows: bool) -> bool {
        windows && self.streamline && self.upscalers.contains(&Upscaler::Dlss) && self.streamline_accepted()
    }

    /// The player's copy, for profile folder `dir`.
    pub fn game_in(&self, dir: &Path) -> Option<PathBuf> {
        self.game.as_ref().map(|g| dir.join(g))
    }

    /// The key of what of the profile decides the build (the copy as resolved, the upscalers, Streamline's runtime when
    /// wanted; never a key it does not know, nor the language: the settings' game_language=, which the game reads at its
    /// start, so a change needs no build), for profile folder `dir`. The copy's path is its canonical one: the same
    /// profile reached by another path (a relative `--profile`, a symlink, a launcher's id against its folder) is
    /// the same key, not a rebuild.
    pub fn key(&self, dir: &Path) -> String {
        self.key_on(dir, cfg!(windows))
    }

    /// [`Profile::key`] for a build for Windows (`windows`) or not.
    fn key_on(&self, dir: &Path, windows: bool) -> String {
        let game = self.game_in(dir).map(|g| stable_path(&g)).unwrap_or_default();
        let mut ups: Vec<&str> = self.upscalers.iter().map(|u| u.name()).collect();
        ups.sort();
        let mut k = build_core::key::Key::new();
        k.text("game", &game.to_string_lossy()).text("upscalers", &ups.join(","));
        // (only when wanted: the key of every other profile is the one an earlier builder wrote)
        if self.streamline_wanted_on(windows) {
            k.text("streamline", crate::runtimes::SL_PIN);
        }
        k.hex()
    }
}

/// `path` as the fast check keys it: canonical when it exists (symbolic links and `..` resolved), else absolute.
fn stable_path(path: &Path) -> PathBuf {
    if let Ok(p) = std::fs::canonicalize(path) {
        return p;
    }
    // (gone: its folder canonical when that exists, so a copy removed keys as the same path, not another spelling)
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    match (abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), abs.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => abs,
    }
}

/// The game folder of the version folder at `version` for the code mods' stamp `mods` (`game_files::code_mods::mods_stamp`):
/// `<builds>/<stamp>`, or `<builds>/default`, in this installation's [`builds_dir`].
pub fn game_folder(version: &Path, mods: Option<&str>) -> PathBuf {
    builds_dir(version).join(mods.unwrap_or(DEFAULT_BUILD))
}

/// Environment setting for the builds directory of a standalone copy.
pub const BUILDS_DIR_VAR: &str = "CLAYSONG_BUILDS_DIR";

/// The builds directory of this installation. Only standalone copies take an override.
pub fn builds_dir(version: &Path) -> PathBuf {
    builds_dir_for(version, cfg!(windows), crate::env_os)
}

fn builds_dir_for(version: &Path, windows: bool, get: impl Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    if let Some(path) = get(BUILDS_DIR_VAR).filter(|value| !value.is_empty())
        && launcher_library(version, windows, &get).is_none()
    {
        return version.join(path);
    }
    version.join(BUILDS)
}

/// The default profile of the version folder at `version`.
pub fn default_profile(version: &Path) -> PathBuf {
    default_profile_with(version, crate::env_os)
}

fn default_profile_with(version: &Path, get: impl Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    default_profile_for(version, cfg!(windows), get)
}

/// The launcher uses these folder IDs in its startup and current profile settings.
pub fn is_profile_id(id: &str) -> bool {
    id == "default"
        || id.strip_prefix("p-").is_some_and(|suffix| {
            suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn default_profile_for(version: &Path, windows: bool, get: impl Fn(&str) -> Option<std::ffi::OsString>) -> PathBuf {
    if let Some(LauncherLibrary { profiles, prefs, .. }) = launcher_library(version, windows, &get) {
        for id in [prefs["startupProfile"].as_str(), prefs["currentProfile"].as_str(), Some("default")]
            .into_iter()
            .flatten()
            .filter(|id| is_profile_id(id))
        {
            let candidate = profiles.join(id);
            if matches!(Profile::read(&candidate), Ok(Some(_))) {
                return candidate;
            }
        }
    } else if let Some(path) = get("CLAYSONG_PROFILE_DIR").filter(|value| !value.is_empty()) {
        return version.join(path);
    }
    version.join(PROFILE)
}

/// The builder cache a launcher uses for this version, if it belongs to a recognized library.
pub fn launcher_cache(version: &Path, get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    launcher_library(version, cfg!(windows), &get).map(|library| library.cache)
}

struct LauncherLibrary {
    profiles: PathBuf,
    prefs: serde_json::Value,
    cache: PathBuf,
}

impl LauncherLibrary {
    fn new(profiles: PathBuf, prefs: serde_json::Value, default_cache: PathBuf) -> Self {
        let cache = prefs["work"]
            .as_str()
            .filter(|path| !path.is_empty())
            .map_or(default_cache, |work| Path::new(work).join("longshot-builder"));
        Self { profiles, prefs, cache }
    }
}

/// The upscalers selected for an installed version. The launcher's `version.json` owns
/// these choices, including an explicit selection of no modules. Earlier records without
/// module flags take the choices from the default build.
pub fn installed_upscalers(version: &Path) -> Option<Vec<Upscaler>> {
    let bytes = std::fs::read(version.join("version.json")).ok()?;
    let record: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    if record["format"] != 1
        || record["id"].as_str().is_none_or(str::is_empty)
        || record["version"].as_str().is_none_or(str::is_empty)
    {
        return None;
    }
    let flags = [("dlss", Upscaler::Dlss), ("fsr", Upscaler::Fsr4), ("xess", Upscaler::Xess)];
    let mut modules = if flags.iter().any(|(key, _)| record[key].is_boolean()) {
        flags.into_iter().filter_map(|(key, module)| (record[key] == true).then_some(module)).collect()
    } else {
        Record::read(&version.join(BUILDS).join(DEFAULT_BUILD)).map(|build| build.upscalers).unwrap_or_default()
    };
    if !cfg!(windows) {
        modules.retain(|module| *module != Upscaler::Xess);
    }
    Some(modules)
}

fn launcher_library(
    version: &Path,
    windows: bool,
    get: &impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<LauncherLibrary> {
    fn settings(control: &Path) -> serde_json::Value {
        std::fs::read(control.join("launcher-settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    if let Some((data, cache)) = crate::layout::portable_launcher_folders(version) {
        return Some(LauncherLibrary::new(data.join("profiles"), settings(data), cache));
    }
    let absolute = |key| get(key).map(PathBuf::from).filter(|path| path.is_absolute());
    let (control, default_data, default_cache) = if let Some(control) = absolute("CLAYSONG_LAUNCHER_HOME") {
        let cache = control.join("work/longshot-builder");
        (control.clone(), control, cache)
    } else if windows {
        let base = absolute("LOCALAPPDATA").or_else(|| absolute("USERPROFILE").map(|p| p.join("AppData/Local")))?;
        (base.join("ClaysongLauncher"), base.join("Claysong/data"), base.join("Claysong/cache/longshot-builder"))
    } else if cfg!(target_os = "linux") {
        let base = absolute("XDG_DATA_HOME").or_else(|| absolute("HOME").map(|p| p.join(".local/share")))?;
        let data = base.join("claysong");
        let control = data.join("launcher");
        let cache = absolute("XDG_CACHE_HOME")
            .or_else(|| absolute("HOME").map(|p| p.join(".cache")))
            .map_or_else(|| control.join("work/longshot-builder"), |p| p.join("claysong/longshot-builder"));
        (control, data, cache)
    } else {
        return None;
    };
    let prefs = settings(&control);
    let data = prefs["dataFolder"].as_str().map(Path::new).filter(|path| path.is_absolute()).unwrap_or(&default_data);
    let root = version.parent()?;
    let library = if data == control {
        prefs["buildsFolder"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|path| control.join(path))
            .unwrap_or_else(|| data.join("versions"))
    } else {
        data.join("versions")
    };
    let same = |candidate: &Path| {
        root == candidate || root.canonicalize().ok().zip(candidate.canonicalize().ok()).is_some_and(|(a, b)| a == b)
    };
    let data = if same(&library) {
        data
    } else if same(&control.join("versions")) {
        &control
    } else {
        return None;
    };
    Some(LauncherLibrary::new(data.join("profiles"), prefs, default_cache))
}

/// The saves folder of profile `profile`: its `saves/`.
pub fn saves(profile: &Path) -> PathBuf {
    profile.join(SAVES)
}

/// The settings file of profile `profile`: its `settings/settings.toml`.
pub fn settings(profile: &Path) -> PathBuf {
    profile.join(launcher_profile::SETTINGS_DIR).join(SETTINGS)
}

/// An older Claysong's settings file in profile `profile`: its `settings/settings.ini`, which the game reads once into
/// [`settings`] when that is not there.
pub fn settings_old(profile: &Path) -> PathBuf {
    profile.join(launcher_profile::SETTINGS_DIR).join(launcher_profile::SETTINGS_OLD)
}

/// The mods folder of profile `profile`: its `mods/`.
pub fn mods(profile: &Path) -> PathBuf {
    profile.join(MODS)
}

/// Whether folder `dir` has a save: a `save/` folder with something in it.
fn nonempty_dir(dir: &Path) -> std::io::Result<bool> {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        // (nor a path under a file: a version folder's `Claysong` is the program on Linux now, so the old
        // `Claysong/user` folder of [`earlier_saves`] is under it, and every play said "Could not import earlier saves")
        Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// A user folder's settings file ([`carry_saves`]: the profile's [`settings_old`], which the game reads, when it has
/// none).
const OPTIONS_FILE: &str = "longshot_options.ini";

/// Copies a player's earlier saves into profile `profile`'s empty `saves/`, once, keeping them where they were: from
/// the first of `from` that has a save (a game folder's `user/` an earlier play made, the per-user place a game moved
/// them to). Its `save/` into `saves/save/`, and its settings (`longshot_options.ini`) as the profile's
/// `settings/settings.ini` when the profile has no settings (the game reads it into `settings.toml`); never `save-work/` (a write cut halfway, which the game in the old place finishes), nor
/// anything else. Where they came from, when they did.
pub fn carry_saves(profile: &Path, from: &[PathBuf]) -> std::io::Result<Option<PathBuf>> {
    let to = saves(profile);
    if nonempty_dir(&to)? {
        return Ok(None);
    }
    let mut source = None;
    for path in from {
        if nonempty_dir(&path.join("save"))? {
            source = Some(path);
            break;
        }
    }
    let Some(old) = source else { return Ok(None) };
    std::fs::create_dir_all(profile)?;
    let part = build_core::fsx::temporary(&profile.join(".saves-copying"));
    std::fs::create_dir(&part)?;
    fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            let kind = e.file_type()?;
            if kind.is_dir() {
                copy_tree(&e.path(), &to.join(e.file_name()))?;
            } else if kind.is_file() {
                std::fs::copy(e.path(), to.join(e.file_name()))?;
            } else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("Save entry is not a regular file or directory: {}", e.path().display()),
                ));
            }
        }
        Ok(())
    }
    let done = copy_tree(&old.join("save"), &part.join("save")).and_then(|_| {
        // (the settings first, whole: the saves' folder renamed in is what says the copy was done)
        let (from, to) = (old.join(OPTIONS_FILE), settings_old(profile));
        if from.is_file() && !to.exists() && !settings(profile).exists() {
            let bytes = std::fs::read(&from)?;
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?; // (the profile's settings/ folder)
            }
            build_core::fsx::write_atomic(&to, &bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
        }
        Ok(())
    });
    let done = done.and_then(|_| {
        // (what is at the saves' place and is no folder, a file or a symlink, stays and the import fails: Linux's rename
        // refuses a folder over it, Windows' would replace it, and its remove_dir takes a symlink to a folder away)
        if std::fs::symlink_metadata(&to).is_ok_and(|m| !m.is_dir()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotADirectory,
                format!("{} is there and is not a folder", to.display()),
            ));
        }
        let _ = std::fs::remove_dir(&to);
        std::fs::rename(&part, &to)
    });
    if let Err(error) = done {
        let _ = std::fs::remove_dir_all(&part);
        return Err(error);
    }
    Ok(Some(old.clone()))
}

/// Where a player's saves were before profiles, for [`carry_saves`]: the user folders of the game folders an earlier
/// builder made in the version folder at `version` (`Claysong/`, `game/`, `builds/default/`), then the per-user place
/// the game moved them to (`%APPDATA%\Claysong` on Windows, `$XDG_DATA_HOME/claysong` or `~/.local/share/claysong` on
/// Linux), `get` the environment.
pub fn earlier_saves(version: &Path, get: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> =
        ["Claysong", "game", "builds/default"].iter().map(|f| version.join(f).join("user")).collect();
    if cfg!(windows) {
        v.extend(get("APPDATA").map(|a| Path::new(&a).join("Claysong")));
    } else {
        let data = get("XDG_DATA_HOME").filter(|x| x.starts_with('/')).map(PathBuf::from);
        let home = || get("HOME").filter(|h| h.starts_with('/')).map(|h| Path::new(&h).join(".local/share"));
        v.extend(data.or_else(home).map(|d| d.join("claysong")));
    }
    v
}

// ---- the fast check

/// The stamp of the player's copy at `game`: its size and its write time, of the .nup, or of a dump's `exefs/main` and
/// its `romfs/` folder. Empty when it can't be read (then never the stamp of a build). Never the device or the inode:
/// both change with no change to the file (a btrfs subvolume's or a removable drive's device number at each mount, an
/// exFAT or network drive's made-up inodes), and the game was built again at every start after a reboot.
pub fn game_stamp(game: &Path) -> String {
    let of = |m: &std::fs::Metadata| -> Option<String> {
        let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
        Some(format!("{} {t}", m.len()))
    };
    if !game.is_dir() {
        return std::fs::metadata(game).ok().and_then(|m| of(&m)).unwrap_or_default();
    }
    let dump = || -> Option<String> {
        let mut key = build_core::key::Key::new();
        key.text("exefs/main", &of(&std::fs::metadata(game.join("exefs/main")).ok()?)?);
        // (the sizes and times of the listing, not a `metadata` of each file: the same text, with no file opened)
        for (path, meta) in build_core::fsx::files_under_with_metadata(&game.join("romfs")).ok()? {
            key.part("path", path.as_os_str().as_encoded_bytes()).text("metadata", &of(&meta)?);
        }
        Some(key.hex())
    };
    dump().unwrap_or_default()
}

/// The stamp a build of profile `p` (at `profile`) by builder `builder` (its version
/// and source: [`check`]'s) records.
pub fn stamp(profile: &Path, p: &Profile, builder: &str) -> Stamp {
    Stamp {
        builder: builder.to_string(),
        profile: p.key(profile),
        game: p.game_in(profile).map(|g| game_stamp(&g)).unwrap_or_default(),
        mods: mods_stamp(profile),
    }
}

/// Why a game folder needs an update before the game starts ([`check`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebuildReason {
    /// Never built (no record), or its game's program is missing.
    NotBuilt,
    /// Built without a stamp (by `build` or `update` for no profile, or an earlier builder).
    NoStamp,
    /// By another builder (a new release).
    Builder,
    /// The profile's copy, upscalers or Streamline choice changed (another profile's, sharing the folder, among them).
    Profile,
    /// The player's copy changed (size, time, file).
    Game,
    /// The mods that need a build changed ([`mods_stamp`]).
    Mods,
    /// The shaders are to be prepared again (a new driver, another GPU: crate::shaders::would_prepare).
    Shaders,
    /// The game asked for it (`restart` with `build` over its channel, [`crate::channel`]) and exited normally.
    GameRequested,
    /// `verify --repair` found files the work folder has no copy of: built again to put them back.
    Repair,
    /// NVIDIA Streamline's runtime, wanted, was left out of the last build (offline, a download that failed: the
    /// record's `streamline` is `skipped`): tried again, when crate::runtimes::sl_retry_due says it is time.
    Streamline,
}

impl RebuildReason {
    /// Its words, for the log.
    pub fn why(self) -> &'static str {
        match self {
            RebuildReason::NotBuilt => "not built yet",
            RebuildReason::NoStamp => "built for no profile",
            RebuildReason::Builder => "another builder",
            RebuildReason::Profile => "the profile's game files, upscalers or Streamline choice changed",
            RebuildReason::Game => "the game files changed",
            RebuildReason::Mods => "the mods that need a build changed",
            RebuildReason::Shaders => "the shaders are to be prepared again",
            RebuildReason::GameRequested => "the game asked for a build",
            RebuildReason::Repair => "damaged files to put back",
            RebuildReason::Streamline => "NVIDIA Streamline's files were left out of the last build",
        }
    }
}

/// The variable a game started with `--wait-for-debugger` is given: it waits at its first line until a debugger is
/// attached (host/hos_main.c's `wait_for_debugger`).
pub const WAIT_FOR_DEBUGGER_VAR: &str = "CLAYSONG_WAIT_FOR_DEBUGGER";

/// The game's program in game folder `folder` (build_core::game_layout::program_name).
pub fn game_program(folder: &Path) -> PathBuf {
    folder.join(build_core::game_layout::program_name_here())
}

/// The fast check: whether the game folder profile `p` (at `profile`) plays in the version folder at `version` is up
/// to date for builder `builder` (its release and source, or a developer's build's own stamp), else why not. A few
/// file reads and stats: the record's stamp against now ([`stamp`]), then the shaders' key (`get`: the environment,
/// crate::env).
pub fn check(
    version: &Path,
    profile: &Path,
    p: &Profile,
    builder: &str,
    get: impl Fn(&str) -> Option<String>,
) -> Option<RebuildReason> {
    let now = stamp(profile, p, builder);
    let folder = game_folder(version, now.mods.as_deref());
    rebuild_reason(&now, &folder, profile, p.prepare_shaders, retries_streamline(p, &get), get)
}

/// Whether a play of profile `p` tries Streamline's runtime again when the last build left it out: it wants it, and
/// the cache's mark of that build says it is time (crate::runtimes::sl_retry_due: minutes after a download that failed
/// or a first tar that failed, never at a play for files that are not the pinned ones). `get`: the environment, for
/// the cache's place.
fn retries_streamline(p: &Profile, get: &impl Fn(&str) -> Option<String>) -> bool {
    p.streamline_wanted()
        && crate::runtimes::sl_retry_due(&crate::layout::cache_root(get), std::time::SystemTime::now())
}

/// Why the game folder `folder` is not current for stamp `now`, or `None`. `prepare`: whether the profile has its
/// builds prepare the shaders: when it does not, the shaders' state is never a reason (it was: a profile built with
/// preparation off was built again at every start, its shaders never prepared). `streamline`: [`retries_streamline`].
fn rebuild_reason(
    now: &Stamp,
    folder: &Path,
    profile: &Path,
    prepare: bool,
    streamline: bool,
    get: impl Fn(&str) -> Option<String>,
) -> Option<RebuildReason> {
    let program = game_program(folder);
    let Ok(rec) = Record::read(folder) else { return Some(RebuildReason::NotBuilt) };
    if !program.is_file() {
        return Some(RebuildReason::NotBuilt);
    }
    let Some(was) = rec.stamp else { return Some(RebuildReason::NoStamp) };
    if was.builder != now.builder {
        return Some(RebuildReason::Builder);
    }
    if was.profile != now.profile {
        return Some(RebuildReason::Profile);
    }
    if now.game.is_empty() || was.game != now.game {
        return Some(RebuildReason::Game);
    }
    if now.mods.is_some() && was.mods != now.mods {
        return Some(RebuildReason::Mods);
    }
    let windows = program.extension().is_some_and(|e| e == "exe");
    // (left out of the last build: tried again at a play until it is had (`streamline`: when it is time), the update
    // quick, the game started after it either way; a developer's own Streamline SDK takes none, read as the build reads
    // it)
    let own_sl_sdk = get("CLAYSONG_SL_SDK").is_some_and(|s| !s.trim().is_empty());
    if streamline && !own_sl_sdk && rec.streamline.as_deref() == Some(crate::runtimes::SL_SKIPPED) {
        return Some(RebuildReason::Streamline);
    }
    let level = crate::folder::folder_compile_shaders(folder).unwrap_or(crate::CompileShaders::Most);
    let shaders_dir = program.parent().unwrap_or(folder);
    if prepare && crate::shaders::would_prepare(shaders_dir, Some(profile), windows, level, get) {
        return Some(RebuildReason::Shaders);
    }
    None
}

/// The options of the build of profile `p` (at `profile`) in the version folder at `version` by builder `builder`:
/// the profile's copy, upscalers, language and shader preparation (and Streamline's runtime when wanted); its game
/// folder ([`game_folder`]); the profile, whose manifest mods the build takes (BuildOptions::profile); the licences the
/// profile accepted ([`Profile::licenses`]); the stamp it records. A folder built before is rebuilt
/// (BuildOptions::update: its language kept when the profile names none, an upscaler whose licence is no longer
/// accepted left out).
pub fn options(version: &Path, profile: &Path, p: &Profile, builder: &str) -> Result<BuildOptions> {
    let stamp = stamp(profile, p, builder);
    let folder = game_folder(version, stamp.mods.as_deref());
    options_for(profile, p, stamp, folder)
}

/// [`ensure_built`]'s routine, shared by `longshot-builder build` and `play`: profile `p` (at `profile`, absolute) in
/// the version folder at `version` for builder `builder`, checked (the fast check, `checked` told its answer and how
/// long it took; `force`: a reason given instead of checking, the game's `restart` with `build`), then built by `build`
/// with the options and the reason when it is not current: a build or a rebuild, or for [`RebuildReason::Shaders`]
/// alone the shaders' preparation (BuildOptions::shaders_only), or nothing. The reason it built for, `None` when it
/// was current; the error's text when the build stopped.
#[allow(clippy::too_many_arguments)]
pub fn ensure_built(
    version: &Path,
    profile: &Path,
    p: &Profile,
    builder: &str,
    force: Option<RebuildReason>,
    get: &dyn Fn(&str) -> Option<String>,
    checked: &mut dyn FnMut(Option<RebuildReason>, std::time::Duration),
    build: &mut dyn FnMut(&BuildOptions, RebuildReason) -> std::result::Result<(), String>,
) -> std::result::Result<Option<RebuildReason>, String> {
    let t = std::time::Instant::now();
    let current = stamp(profile, p, builder);
    let folder = game_folder(version, current.mods.as_deref());
    let stale = force
        .or_else(|| rebuild_reason(&current, &folder, profile, p.prepare_shaders, retries_streamline(p, &get), get));
    checked(stale, t.elapsed());
    if let Some(why) = stale {
        let mut o = options_for(profile, p, current, folder).map_err(|e| e.to_string())?;
        o.shaders_only = why == RebuildReason::Shaders;
        build(&o, why)?;
    }
    Ok(stale)
}

fn options_for(profile: &Path, p: &Profile, stamp: Stamp, folder: PathBuf) -> Result<BuildOptions> {
    let Some(game) = p.game_in(profile) else {
        return Err(Error::player(
            "profile_unreadable",
            format!(
                "{} names no game files: choose your copy of the game (--game <your .nup file or dump folder>).",
                profile.join(PROFILE_FILE).display()
            ),
        ));
    };
    let game = GameSource::from_path(&game)?;
    let mut o = BuildOptions::new(game, crate::layout::game_folder(&folder));
    o.update = Record::read(&folder).is_ok();
    o.language = p.language.clone();
    o.prepare_shaders = p.prepare_shaders;
    o.upscalers = p.upscalers.clone();
    o.licenses = p.licenses();
    o.streamline = p.streamline_wanted();
    o.profile = Some(std::path::absolute(profile).unwrap_or_else(|_| profile.to_path_buf()));
    o.stamp = Some(stamp);
    Ok(o)
}

// ---- play

/// What [`play`] asks of the program around it: the update and the game's start (longshot-builder's play.rs, a
/// test's).
pub trait Host {
    /// A notice from the profile check, on the same stream as the host's other logs.
    fn log(&mut self, text: &str) {
        eprintln!("claysong: {text}");
    }

    /// The update with options `o`, for reason `why`: the error's text when it stopped.
    fn update(&mut self, o: &BuildOptions, why: RebuildReason) -> std::result::Result<(), String>;
    /// An update that stopped, the game folder's game still there: whether to start it anyway (said to the player).
    fn play_anyway(&mut self, text: &str) -> bool;
    /// The game's program started with `args`, its environment with [`PROFILE_VAR`] (`profile`, absolute) and its
    /// channel to this builder ([`crate::channel`]), waited for: how it ended. `again`: a start after the game asked
    /// for a restart, without this play's one-off switches ([`ONE_OFF_VARS`]: a Safe start's restart has the mods
    /// again).
    fn start(&mut self, program: &Path, args: &[String], profile: &Path, again: bool) -> std::io::Result<Started>;
    /// Said to the player: the game asked for a build more than [`MAX_RESTARTS`] times in a row, and is not started
    /// again.
    fn too_many_restarts(&mut self);
}

/// The profile's folders the game writes in, made when missing and tried for writing: the profile itself (its
/// `settings.toml`), `mods/`, `saves/save` and `saves/save-work`. The sentence for the player when one can't be used
/// (`profile_unwritable`: which folder, and why).
pub fn prepare_profile(profile: &Path) -> std::result::Result<(), String> {
    let folders = [
        profile.to_path_buf(),
        profile.join(launcher_profile::SETTINGS_DIR),
        profile.join("mods"),
        saves(profile).join("save"),
        saves(profile).join("save-work"),
    ];
    for d in folders {
        let tried = std::fs::create_dir_all(&d).and_then(|()| {
            let probe = d.join(".claysong-write-test");
            std::fs::write(&probe, b"")?;
            std::fs::remove_file(&probe)
        });
        if let Err(e) = tried {
            return Err(format!(
                "Claysong can't write in {} ({e}): the profile keeps its saves, settings and mods there. Fix the folder's \
                 permissions or choose another profile folder.",
                d.display()
            ));
        }
    }
    Ok(())
}

/// How a game ended ([`Host::start`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Started {
    /// Its exit status.
    pub status: i32,
    /// What it asked of its next start over its channel (`restart`).
    pub restart: crate::channel::Restart,
}

/// How a [`play`] ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Played {
    /// The game ran and exited with this status.
    Exited(i32),
    /// The update stopped and there was no game to start (or the host chose not to): its text.
    UpdateFailed(String),
    /// The game could not be started: why.
    StartFailed(String),
    /// A folder of the profile the game writes in can't be used (`profile_unwritable`): its text.
    ProfileUnusable(String),
}

/// Plays profile `p` (at `profile`) in the version folder at `version` for builder `builder` with the game's arguments
/// `args`: the fast check, the update only when it says so, the game (given the profile in [`PROFILE_VAR`] alone: the
/// game keeps its saves in `<profile>/saves` and its settings in `<profile>/settings/settings.toml`; the player's earlier saves
/// copied in first, [`carry_saves`]);
/// after the game asked to be started again (`restart`) and exited normally (0), the game again with the same
/// arguments, through the fast check as any start, and built first when it asked for a build (at most
/// [`MAX_RESTARTS`] builds in a row). `get`: the environment, for the shaders' key and the earlier saves. `checked`: told
/// each fast check's answer and how long it took.
#[allow(clippy::too_many_arguments)]
pub fn play(
    version: &Path,
    profile: &Path,
    p: &Profile,
    builder: &str,
    args: &[String],
    get: &dyn Fn(&str) -> Option<String>,
    host: &mut dyn Host,
    checked: &mut dyn FnMut(Option<RebuildReason>, std::time::Duration),
) -> Played {
    let (mut asked, mut builds, mut restarts_asked) = (false, 0, 0u32);
    let profile = std::path::absolute(profile).unwrap_or_else(|_| profile.to_path_buf());
    // (the profile's saves (host/claysong_profile.h, claysong_profile_saves): made, as the game makes only its last
    // folder; a player's earlier saves copied in, once)
    match carry_saves(&profile, &earlier_saves(version, get)) {
        Ok(Some(from)) => {
            host.log(&format!("your saves in {} copied into the profile (kept there too)", from.display()));
        }
        Ok(None) => {}
        Err(error) => {
            return Played::ProfileUnusable(format!(
                "Could not import earlier saves into {}: {error}",
                profile.display()
            ));
        }
    }
    // (the profile's folders made and tried before the game starts, not the game's to find: it treats a missing or
    // unwritable one as a plain fatal error)
    if let Err(text) = prepare_profile(&profile) {
        return Played::ProfileUnusable(text);
    }
    let game_args = args.to_vec();
    loop {
        // (the profile's game folder, as the Mod API's stamp names it now)
        let folder = game_folder(version, mods_stamp(&profile).as_deref());
        let force = asked.then_some(RebuildReason::GameRequested);
        let done = ensure_built(version, &profile, p, builder, force, get, checked, &mut |o, why| host.update(o, why));
        if let Err(text) = done {
            // (an update that failed leaves the folder's game as it was, whole (the swap puts in all or nothing):
            // played, when there is one and the host says so)
            let built = Record::read(&folder).is_ok() && game_program(&folder).is_file();
            if !(built && host.play_anyway(&text)) {
                return Played::UpdateFailed(text);
            }
        }
        let program = game_program(&folder);
        let again = restarts_asked > 0;
        let Started { status, restart } = match host.start(&program, &game_args, &profile, again) {
            Ok(s) => s,
            Err(e) => return Played::StartFailed(format!("{}: {e}", program.display())),
        };
        // (a game that asked and then crashed is not started again)
        if restart == crate::channel::Restart::No || status != 0 {
            return Played::Exited(status);
        }
        restarts_asked += 1;
        asked = restart == crate::channel::Restart::Build;
        if asked {
            if builds == MAX_RESTARTS {
                host.too_many_restarts();
                return Played::Exited(status);
            }
            builds += 1;
        } else {
            builds = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::Restart;
    use crate::scratch;

    #[test]
    fn windows_launcher_uses_startup_then_current_then_default_and_standalone_stays_local() {
        let local = scratch("windows-default-profile");
        let control = local.join("ClaysongLauncher");
        let data = local.join("Claysong/data");
        let managed = data.join("versions/nightly");
        let standalone = local.join("Downloads/Claysong");
        std::fs::create_dir_all(&control).unwrap();
        for folder in [&managed, &standalone] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let profiles = data.join("profiles");
        for id in ["default", "p-12345678", "p-87654321"] {
            let profile = profiles.join(id);
            std::fs::create_dir_all(&profile).unwrap();
            std::fs::write(profile.join("profile.json"), r#"{"v":1}"#).unwrap();
        }
        let get = |key: &str| (key == "LOCALAPPDATA").then(|| local.as_os_str().to_owned());
        assert_eq!(default_profile_for(&standalone, true, get), standalone.join("profile"));
        let overrides = |key: &str| match key {
            "CLAYSONG_PROFILE_DIR" => Some("player data".into()),
            BUILDS_DIR_VAR => Some(local.join("custom builds").into_os_string()),
            _ => get(key),
        };
        assert_eq!(default_profile_for(&standalone, true, overrides), standalone.join("player data"));
        assert_eq!(builds_dir_for(&standalone, true, overrides), local.join("custom builds"));
        assert_eq!(builds_dir_for(&managed, true, overrides), managed.join(BUILDS));
        assert_eq!(
            builds_dir_for(&standalone, true, |key| (key == BUILDS_DIR_VAR).then(|| "output".into())),
            standalone.join("output")
        );
        let prefs = control.join("launcher-settings.json");
        std::fs::write(&prefs, r#"{"format":2,"startupProfile":"p-12345678","currentProfile":"p-87654321"}"#).unwrap();
        assert_eq!(default_profile_for(&managed, true, overrides), profiles.join("p-12345678"));
        std::fs::write(profiles.join("p-12345678/profile.json"), r#"{"v":1,"game":42}"#).unwrap();
        assert_eq!(default_profile_for(&managed, true, get), profiles.join("p-87654321"));
        std::fs::remove_file(profiles.join("p-87654321/profile.json")).unwrap();
        assert_eq!(default_profile_for(&managed, true, get), profiles.join("default"));
        std::fs::remove_dir_all(local).unwrap();
    }

    #[test]
    fn a_portable_launchers_version_reuses_its_sibling_profile() {
        let dir = scratch("marked-portable-profile");
        let container = dir.join("Claysong");
        let version = container.join("data/versions/nightly");
        let profile = container.join("data/profiles/p-12345678");
        for folder in [&version, &profile] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(container.join(".portable"), "").unwrap();
        std::fs::write(profile.join("profile.json"), r#"{"v":1}"#).unwrap();
        std::fs::write(container.join("data/launcher-settings.json"), r#"{"format":2,"currentProfile":"p-12345678"}"#)
            .unwrap();
        assert_eq!(default_profile_with(&version, |_| None), profile);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_configured_linux_library_uses_its_own_profiles() {
        let dir = scratch("xdg-profile-location");
        let control = dir.join("claysong/launcher");
        let data = dir.join("library on another drive");
        let version = data.join("versions/nightly");
        let profile = data.join("profiles/default");
        for folder in [&control, &version, &profile] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(profile.join("profile.json"), r#"{"v":1}"#).unwrap();
        std::fs::write(
            control.join("launcher-settings.json"),
            serde_json::to_vec(&serde_json::json!({"format":2,"dataFolder":data})).unwrap(),
        )
        .unwrap();
        let get = |key: &str| (key == "XDG_DATA_HOME").then(|| dir.as_os_str().to_owned());
        assert_eq!(default_profile_with(&version, get), profile);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn profile_json_round_trips_and_keeps_what_it_does_not_know() {
        let d = scratch("play-profile");
        assert_eq!(Profile::read(&d).unwrap(), None, "no profile.json: none");
        let text = r##"{
  "v": 1,
  "name": "Ann",
  "color": "#3a7",
  "mods": [{"id": "x", "on": true}],
  "game": "/games/game.nup",
  "upscalers": ["dlss", "fsr4"]
}"##;
        std::fs::write(d.join(PROFILE_FILE), text).unwrap();
        let p = Profile::read(&d).unwrap().unwrap();
        assert_eq!(p.game.as_deref(), Some(Path::new("/games/game.nup")));
        assert_eq!(p.upscalers, [Upscaler::Dlss, Upscaler::Fsr4]);
        assert_eq!(p.file.keys().collect::<Vec<_>>(), ["v", "name", "color", "mods", "game", "upscalers"]);
        // (written again: what it knows and what it does not, the same, in its place and as it was written)
        let mut q = p.clone();
        q.upscalers = vec![Upscaler::Xess];
        q.write(&d).unwrap();
        let back = Profile::read(&d).unwrap().unwrap();
        assert_eq!(back.upscalers, [Upscaler::Xess]);
        assert_eq!(back.file.keys().collect::<Vec<_>>(), ["v", "name", "color", "mods", "game", "upscalers"]);
        assert_eq!(back.file.raw("mods").unwrap().get(), r#"[{"id": "x", "on": true}]"#, "the Mod API's mods kept");
        assert_eq!((back.file.name().as_deref(), back.file.color().as_deref()), (Some("Ann"), Some("#3a7")));
        // (nothing changed: written as it was read)
        back.write(&d).unwrap();
        assert_eq!(Profile::read(&d).unwrap().unwrap(), back);
        // (a new one: the Mod API's two keys and the copy)
        let n = Profile::new("/g.nup".into());
        assert_eq!(n.file.to_text(), "{\n  \"v\": 1,\n  \"name\": \"Default\",\n  \"game\": \"/g.nup\"\n}\n");
        // (the licences: each vendor's at this builder's pin counts; one of an earlier pin is asked again)
        use crate::runtimes::Vendor;
        let mut with = back.clone();
        assert!(with.licenses().is_empty());
        with.file.set_license("amd", "an earlier pin");
        with.accept(&[Vendor::Nvidia]);
        with.write(&d).unwrap();
        let read = Profile::read(&d).unwrap().unwrap();
        assert_eq!(read.licenses(), [Vendor::Nvidia]);
        assert_eq!(read.file.licenses().get("nvidia").map(String::as_str), Some(Vendor::Nvidia.pin()));
        let mut again = read.clone();
        again.accept(&[Vendor::Nvidia]);
        assert_eq!(again.file, read.file, "accepted already: the file as it was");
        // (no upscalers: the key gone, as before)
        let mut none = with.clone();
        none.upscalers.clear();
        none.write(&d).unwrap();
        assert!(Profile::read(&d).unwrap().unwrap().file.raw("upscalers").is_none());
        // (a profile of the Mod API's with no copy yet: read, its copy none)
        std::fs::write(d.join(PROFILE_FILE), r#"{"v":1,"name":"Bo"}"#).unwrap();
        assert_eq!(Profile::read(&d).unwrap().unwrap().game, None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_profile_json_it_cannot_take_is_said() {
        let d = scratch("play-profile-bad");
        for (text, says) in [
            ("{", "profile_unreadable"),
            ("[1]", "object"),
            (r#"{"v": 2, "game": "/g.nup"}"#, "newer"),
            (r#"{"v": 1, "game": "/g.nup", "upscalers": ["dlsss"]}"#, "dlsss"),
            (r#"{"v": 1, "game": 3}"#, "game"),
            (r#"{"v": 1, "v": 1}"#, "twice"),
        ] {
            std::fs::write(d.join(PROFILE_FILE), text).unwrap();
            let e = Profile::read(&d).unwrap_err();
            assert_eq!(e.code(), "profile_unreadable", "{text}");
            assert!(e.to_string().contains(says) || says == "profile_unreadable", "{text}: {e}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_game_folder_is_the_builds_one_of_the_mods_stamp() {
        let v = Path::new("/v");
        assert_eq!(game_folder(v, None), Path::new("/v/builds/default"));
        assert_eq!(game_folder(v, Some("ab12")), Path::new("/v/builds/ab12"));
        assert_eq!(default_profile_with(v, |_| None), Path::new("/v/profile"));
        assert_eq!(saves(&default_profile_with(v, |_| None)), Path::new("/v/profile/saves"));
        assert_eq!(settings(&default_profile_with(v, |_| None)), Path::new("/v/profile/settings/settings.toml"));
        assert_eq!(mods_stamp(&default_profile_with(v, |_| None)), None, "no mods: the default build");
    }

    #[test]
    fn a_profiles_code_mods_name_its_build() {
        let d = std::env::temp_dir().join(format!("play-mods-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let prof = default_profile_with(&d, |_| None);
        let m = prof.join("mods/code");
        std::fs::create_dir_all(m.join("exefs")).unwrap();
        std::fs::write(m.join("mod.toml"), b"id = \"x/code\"\npermissions = [\"exefs\"]\n").unwrap();
        assert_eq!(mods_stamp(&prof), None, "a mods folder with no code");
        std::fs::write(m.join("exefs/E0.ips"), b"PATCHEOF").unwrap();
        assert_eq!(mods_stamp(&prof), None, "its code not accepted: not taken");
        let hash = game_files::code_mods::code_hash(&[("exefs/E0.ips".to_owned(), b"PATCHEOF".to_vec())]);
        let from = ::code_mods::from_content(&::code_mods::InTree { tree: &::code_mods::Fs, dir: &m });
        let trust = format!(r#"{{"mods": [{{"id": "x/code", "from": "{from}", "accepted": "{hash}"}}]}}"#);
        std::fs::write(prof.join("trust.json"), trust).unwrap();
        let on = mods_stamp(&prof).expect("an accepted manifest mod's patch: a build of its own");
        assert_eq!(on.len(), 16);
        assert_eq!(mods_stamp(&prof).as_deref(), Some(on.as_str()), "the same mods: the same build");
        std::fs::write(prof.join("profile.json"), r#"{"v": 1, "mods": [{"id": "x/code", "on": false}]}"#).unwrap();
        assert_eq!(mods_stamp(&prof), None, "switched off in the profile: no patch taken");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A version folder at `d` with its default profile of a stand-in .nup, its default game folder made by hand as a
    /// build leaves it, its record stamped for builder `b`.
    fn built(d: &Path, b: &str) -> (PathBuf, Profile) {
        let prof = d.join(PROFILE);
        std::fs::create_dir_all(&prof).unwrap();
        std::fs::write(d.join("g.nup"), b"nup").unwrap();
        let p = Profile::new(d.join("g.nup"));
        p.write(&prof).unwrap();
        let folder = game_folder(d, None);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(game_program(&folder), b"game").unwrap();
        let mut rec = Record::new("v1", &GameSource::Nup(d.join("g.nup")), &[]);
        rec.stamp = Some(stamp(&prof, &p, b));
        rec.write(&folder).unwrap();
        (prof, p)
    }

    /// The environment of the tests' checks: no shader preparation (the stand-in game has none to keep).
    fn no_prepare(k: &str) -> Option<String> {
        (k == "CLAYSONG_NO_PREPARE").then(|| "1".into())
    }

    /// A second check straight after a build says current, whatever path the same profile and copy are reached by and
    /// however the profile's shader preparation is set: the causes of "it builds again at every Play".
    #[test]
    fn a_build_is_current_for_the_next_check_by_any_path_and_with_preparation_off() {
        let d = scratch("play-stable");
        let (prof, p) = built(&d, "b1");
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), None);
        // (the same profile by another path: with a `..` in it, and by a symlink)
        let around = d.join("profile/../profile");
        assert_eq!(check(&d, &around, &p, "b1", no_prepare), None, "a path with ..");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&prof, d.join("linked")).unwrap();
            assert_eq!(check(&d, &d.join("linked"), &p, "b1", no_prepare), None, "a symlink");
        }
        // (the copy's stamp: its size and time, nothing a mount changes)
        let s = game_stamp(&d.join("g.nup"));
        assert_eq!(s.split(' ').count(), 2, "{s}");
        // (preparation off in the profile: never prepared here is no reason to build)
        let mut off = p.clone();
        off.prepare_shaders = false;
        assert_eq!(check(&d, &prof, &off, "b1", |_| None), None, "preparation off");
        assert_eq!(check(&d, &prof, &p, "b1", |_| None), Some(RebuildReason::Shaders), "on, never prepared");
        // (the profile's settings round-trip: language and preparation)
        off.language = Some("fr".into());
        off.write(&prof).unwrap();
        let back = Profile::read(&prof).unwrap().unwrap();
        assert_eq!((back.language.as_deref(), back.prepare_shaders), (Some("fr"), false));
        // (the language is the settings' game_language=, which the game reads at its start: a change needs no build)
        let mut lang = p.clone();
        lang.language = Some("fr".into());
        assert_eq!(lang.key(&prof), p.key(&prof), "the language does not decide the build");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// ensure_built: nothing built when current; a rebuild for a change; the shaders alone for RebuildReason::Shaders.
    #[test]
    fn ensure_built_builds_only_when_the_check_says_so() {
        let d = scratch("play-ensure");
        let (prof, p) = built(&d, "b1");
        let mut built_for = Vec::new();
        let mut build = |o: &BuildOptions, why: RebuildReason| {
            built_for.push((why, o.shaders_only));
            Ok(())
        };
        let r = ensure_built(&d, &prof, &p, "b1", None, &no_prepare, &mut |_, _| {}, &mut build);
        assert_eq!(r, Ok(None));
        let r = ensure_built(&d, &prof, &p, "b2", None, &no_prepare, &mut |_, _| {}, &mut build);
        assert_eq!(r, Ok(Some(RebuildReason::Builder)));
        let r = ensure_built(&d, &prof, &p, "b1", None, &|_| None, &mut |_, _| {}, &mut build);
        assert_eq!(r, Ok(Some(RebuildReason::Shaders)));
        assert_eq!(built_for, [(RebuildReason::Builder, false), (RebuildReason::Shaders, true)]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_fast_check_says_up_to_date_and_each_change_needs_an_update() {
        let d = scratch("play-check");
        let (prof, p) = built(&d, "b1");
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), None, "fresh and up to date");
        // (a warm check, timed: a few file reads and stats)
        let t = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(check(&d, &prof, &p, "b1", no_prepare), None);
        }
        eprintln!("the fast check: {:?} each", t.elapsed() / 100);
        assert!(t.elapsed() / 100 < std::time::Duration::from_millis(100));
        // (each input changed)
        assert_eq!(check(&d, &prof, &p, "b2", no_prepare), Some(RebuildReason::Builder), "another builder");
        let mut ups = p.clone();
        ups.upscalers = vec![Upscaler::Fsr4];
        assert_eq!(check(&d, &prof, &ups, "b1", no_prepare), Some(RebuildReason::Profile), "the profile's upscalers");
        let mut other = p.clone();
        other.game = Some("other.nup".into());
        assert_eq!(check(&d, &prof, &other, "b1", no_prepare), Some(RebuildReason::Profile), "the profile's copy");
        let mut named = p.clone();
        named.file.set_string("name", Some("Ann"));
        named.file.put("mods", launcher_profile::RawValue::from_string("[]".into()).unwrap());
        assert_eq!(check(&d, &prof, &named, "b1", no_prepare), None, "the profile's other keys build nothing");
        std::fs::write(d.join("g.nup"), b"nup, another dump").unwrap();
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), Some(RebuildReason::Game), "the copy's size");
        std::fs::write(d.join("g.nup"), b"nup").unwrap();
        let f = std::fs::File::options().write(true).open(d.join("g.nup")).unwrap();
        f.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), Some(RebuildReason::Game), "the copy's time");
        std::fs::remove_file(d.join("g.nup")).unwrap();
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), Some(RebuildReason::Game), "the copy gone");
        // (the shaders: their key not the folder's, with the preparation on)
        let (prof, p) = built(&d, "b1");
        assert_eq!(check(&d, &prof, &p, "b1", |_| None), Some(RebuildReason::Shaders), "never prepared here");
        // (the mods' stamp, when the record has one and the builder none: not compared)
        let folder = game_folder(&d, None);
        let mut rec = Record::read(&folder).unwrap();
        rec.stamp.as_mut().unwrap().mods = Some("m1".into());
        rec.write(&folder).unwrap();
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), None);
        // (the record without a stamp, or none, or no game)
        rec.stamp = None;
        rec.write(&folder).unwrap();
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), Some(RebuildReason::NoStamp));
        std::fs::remove_file(game_program(&folder)).unwrap();
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), Some(RebuildReason::NotBuilt));
        std::fs::remove_file(folder.join(crate::folder::RECORD_FILE)).unwrap();
        assert_eq!(check(&d, &prof, &p, "b1", no_prepare), Some(RebuildReason::NotBuilt));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The profile's choice of Streamline: `"streamline": true` in profile.json, read; written when chosen, the key
    /// taken out when not, so a profile that never chose it is the file it was; any other value said.
    #[test]
    fn the_profile_holds_its_streamline_choice_and_one_never_chosen_is_the_file_it_was() {
        let d = scratch("play-streamline-profile");
        let (prof, p) = built(&d, "b1");
        let path = prof.join(PROFILE_FILE);
        let before = std::fs::read(&path).unwrap();
        assert!(!Profile::read(&prof).unwrap().unwrap().streamline, "none said: not chosen");
        let mut on = p.clone();
        on.streamline = true;
        assert_ne!(on, p, "the choice alone is a change to write");
        on.write(&prof).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"streamline\": true") || text.contains("\"streamline\":true"), "{text}");
        let back = Profile::read(&prof).unwrap().unwrap();
        assert!(back.streamline);
        assert_eq!(back, on);
        let mut off = back.clone();
        off.streamline = false;
        off.write(&prof).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before, "set off: the file it was");
        assert!(!Profile::read(&prof).unwrap().unwrap().streamline);
        for (value, read) in [("false", Some(false)), ("\"yes\"", None), ("1", None)] {
            let t = String::from_utf8(before.clone()).unwrap().replacen('{', &format!("{{\"streamline\": {value},"), 1);
            std::fs::write(&path, t).unwrap();
            match (Profile::read(&prof), read) {
                (Ok(Some(q)), Some(r)) => assert_eq!(q.streamline, r, "{value}"),
                (Err(e), None) => assert!(e.to_string().contains("\"streamline\""), "{value}: {e}"),
                (other, _) => panic!("{value}: {other:?}"),
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_profile_s_streamline_changes_the_key_only_when_wanted_and_one_left_out_is_tried_again() {
        let d = scratch("play-streamline");
        let (prof, mut p) = built(&d, "b1");
        p.upscalers = vec![Upscaler::Dlss];
        // (the key an earlier builder wrote: the copy and the upscalers alone)
        let game = p.game_in(&prof).unwrap();
        let mut k = build_core::key::Key::new();
        k.text("game", &stable_path(&game).to_string_lossy()).text("upscalers", "dlss");
        let before = k.hex();
        assert_eq!(p.key(&prof), before);
        let pin = crate::runtimes::SL_PIN;
        let with = |chosen: bool, receipt: Option<&str>, ups: &[Upscaler]| {
            let mut q = p.clone();
            q.streamline = chosen;
            q.upscalers = ups.to_vec();
            if let Some(r) = receipt {
                q.file.set_license("streamline", r);
            }
            q
        };
        let dlss = [Upscaler::Dlss];
        for (q, why) in [
            (with(true, None, &dlss), "chosen, its licenses not accepted"),
            (with(true, Some("an earlier pin"), &dlss), "accepted for an earlier pin"),
            (with(false, Some(pin), &dlss), "accepted, not chosen in the profile"),
        ] {
            assert!(!q.streamline_wanted_on(true), "{why}");
            assert_eq!(q.key_on(&prof, true), before, "{why}: the key as before");
            assert!(!options(&d, &prof, &q, "b1").unwrap().streamline, "{why}");
        }
        let fsr = with(true, Some(pin), &[Upscaler::Fsr4]);
        assert!(!fsr.streamline_wanted_on(true), "no DLSS");
        let wanted = with(true, Some(pin), &dlss);
        // (on Windows alone: Streamline has no runtime for Linux, and a Linux profile that says it takes it keeps
        // its key, and gets no update for it; both checked on either, CI's tests being Linux's)
        assert!(wanted.streamline_wanted_on(true) && !wanted.streamline_wanted_on(false));
        assert_ne!(wanted.key_on(&prof, true), before, "chosen and accepted: an update, as an upscaler's");
        assert_eq!(wanted.key_on(&prof, false), before, "on Linux: the key as before");
        assert_eq!(wanted.streamline_wanted(), cfg!(windows));
        assert_eq!(wanted.key(&prof), wanted.key_on(&prof, cfg!(windows)), "this platform's");
        assert_eq!(options(&d, &prof, &wanted, "b1").unwrap().streamline, cfg!(windows));
        // (left out of the last build: tried again; placed, kept or not asked: nothing to do)
        let folder = game_folder(&d, None);
        let now = stamp(&prof, &wanted, "b1");
        let mut rec = Record::read(&folder).unwrap();
        rec.stamp = Some(now.clone());
        let own = |k: &str| if k == "CLAYSONG_SL_SDK" { Some("C:/sl-sdk".into()) } else { no_prepare(k) };
        for (state, retried) in [
            (Some(crate::runtimes::SL_SKIPPED), true),
            (Some(crate::runtimes::SL_PLACED), false),
            (Some(crate::runtimes::SL_KEPT), false),
            (None, false),
        ] {
            rec.streamline = state.map(str::to_string);
            rec.write(&folder).unwrap();
            let want = retried.then_some(RebuildReason::Streamline);
            assert_eq!(rebuild_reason(&now, &folder, &prof, true, true, no_prepare), want, "{state:?}");
            assert_eq!(rebuild_reason(&now, &folder, &prof, true, false, no_prepare), None, "{state:?}: not wanted");
            assert_eq!(
                rebuild_reason(&now, &folder, &prof, true, true, own),
                None,
                "{state:?}: the developer's own SDK"
            );
        }
        // (a play tries again when the cache's mark of the last try says it is time: crate::runtimes::sl_retry_due)
        let cache = d.join("cache");
        let env = |k: &str| (k == "CLAYSONG_CACHE").then(|| cache.to_string_lossy().into_owned());
        assert_eq!(retries_streamline(&wanted, &env), cfg!(windows), "no mark");
        assert!(!retries_streamline(&with(false, Some(pin), &dlss), &env), "not wanted");
        std::fs::create_dir_all(cache.join("runtimes")).unwrap();
        std::fs::write(cache.join(format!("runtimes/sl-runtime-{}.tried", &pin[..12])), "pinned").unwrap();
        assert!(!retries_streamline(&wanted, &env), "not the pinned files: not at a play, for this pin");
        // (the record of an earlier builder, with no streamline: read)
        let text = std::fs::read_to_string(folder.join(crate::folder::RECORD_FILE)).unwrap();
        assert!(!text.contains("\"streamline\":"), "none written when not asked: {text}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A play's one check weighs Streamline's runtime left out of the last build and the shaders the played profile's
    /// own settings need, together: the shaders' key is read with that profile's settings (its HDR and tone mapper
    /// decide the scene's pipelines), and a runtime to try again comes first, its update a whole one (not the shaders
    /// alone, which would leave the runtime out again) that prepares the shaders too.
    #[test]
    fn a_play_weighs_streamline_left_out_and_the_profile_s_shaders_together() {
        let d = scratch("play-streamline-shaders");
        let (prof, mut p) = built(&d, "b1");
        let folder = game_folder(&d, None);
        let program = game_program(&folder);
        let windows = program.extension().is_some_and(|e| e == "exe");
        let dir = program.parent().unwrap().to_path_buf();
        // (the files a preparation is keyed by and the caches it leaves, as a preparation leaves them)
        for f in crate::shaders::key_files(windows) {
            std::fs::write(dir.join(f), f.as_bytes()).unwrap();
        }
        let cache = dir.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("longshot_prepared.bin"), [1; 48]).unwrap();
        let mut programs = [0; 17];
        programs[..4].copy_from_slice(b"HSP1");
        std::fs::write(cache.join("longshot_programs.bin"), programs).unwrap();
        std::fs::write(cache.join("longshot_vk_pipelines.bin"), b"pipelines").unwrap();
        let none = |_: &str| None;
        let level = crate::CompileShaders::Most;
        crate::shaders::remember(&dir, Some(&prof), windows, level, none);
        let now = stamp(&prof, &p, "b1");
        assert_eq!(
            rebuild_reason(&now, &folder, &prof, true, false, none),
            None,
            "prepared for the profile's settings"
        );
        // (the played profile's settings now prepare the RGBX16F pipelines too: the key the profile's, not the folder's)
        // (#2434: the settings folder's settings.toml, the hdr system mod's table)
        std::fs::create_dir_all(prof.join(launcher_profile::SETTINGS_DIR)).unwrap();
        std::fs::write(
            prof.join(launcher_profile::SETTINGS_DIR).join(launcher_profile::SETTINGS),
            "[\"system/hdr\"]\nhdr = \"native-the-game-s\"\nhdr_tone_mapper = \"psychov35\"\n",
        )
        .unwrap();
        assert_eq!(rebuild_reason(&now, &folder, &prof, true, false, none), Some(RebuildReason::Shaders));
        let mut rec = Record::read(&folder).unwrap();
        rec.streamline = Some(crate::runtimes::SL_SKIPPED.to_string());
        rec.write(&folder).unwrap();
        assert_eq!(
            rebuild_reason(&now, &folder, &prof, true, true, none),
            Some(RebuildReason::Streamline),
            "the runtime to try again first"
        );
        assert_eq!(rebuild_reason(&now, &folder, &prof, true, false, none), Some(RebuildReason::Shaders), "not due");
        // (the routine a play runs: a whole update, with the runtime and the profile the preparation reads; Windows
        // alone wants Streamline)
        if cfg!(windows) {
            p.streamline = true;
            p.upscalers = vec![Upscaler::Dlss];
            p.file.set_license("streamline", crate::runtimes::SL_PIN);
            rec.stamp = Some(stamp(&prof, &p, "b1"));
            rec.write(&folder).unwrap();
            let runtimes = d.join("builder-cache");
            let env = |k: &str| (k == "CLAYSONG_CACHE").then(|| runtimes.to_string_lossy().into_owned());
            let mut built_for = Vec::new();
            let mut build = |o: &BuildOptions, why: RebuildReason| {
                built_for.push((why, o.shaders_only, o.streamline, o.profile.clone()));
                Ok(())
            };
            let r = ensure_built(&d, &prof, &p, "b1", None, &env, &mut |_, _| {}, &mut build);
            assert_eq!(r, Ok(Some(RebuildReason::Streamline)));
            let absolute = std::path::absolute(&prof).unwrap();
            assert_eq!(built_for, [(RebuildReason::Streamline, false, true, Some(absolute))]);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_update_s_options_are_the_profile_s_and_its_stamp() {
        let d = scratch("play-options");
        let prof = d.join("players/ann");
        std::fs::create_dir_all(&prof).unwrap();
        std::fs::write(prof.join("g.nup"), b"nup").unwrap();
        let mut p = Profile::new("g.nup".into());
        p.upscalers = vec![Upscaler::Fsr4];
        let o = options(&d, &prof, &p, "b1").unwrap();
        assert_eq!(
            o.game,
            GameSource::Nup(std::path::absolute(prof.join("g.nup")).unwrap()),
            "relative: the profile's"
        );
        assert_eq!(o.out, crate::layout::game_folder(&d.join("builds/default")));
        assert_eq!((o.upscalers.as_slice(), o.update), (&[Upscaler::Fsr4][..], false));
        assert_eq!(o.profile, Some(std::path::absolute(&prof).unwrap()), "the profile's mods");
        assert_eq!(o.stamp, Some(stamp(&prof, &p, "b1")));
        // (built before: an update of it, a record's older keys (a user folder, a launcher) ignored)
        let folder = game_folder(&d, None);
        std::fs::create_dir_all(&folder).unwrap();
        let rec = Record::new("v1", &GameSource::Nup(prof.join("g.nup")), &[]);
        rec.write(&folder).unwrap();
        let o = options(&d, &prof, &p, "b1").unwrap();
        assert!(o.update);
        assert_eq!(o.upscalers, [Upscaler::Fsr4], "the profile's, not the record's");
        assert_eq!(o.profile, Some(std::path::absolute(&prof).unwrap()), "the profile's, not a record's");
        // (no copy: said)
        p.game = None;
        assert_eq!(options(&d, &prof, &p, "b1").unwrap_err().code(), "profile_unreadable");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_dump_s_stamp_is_what_it_was_when_each_file_was_opened_for_it() {
        let dump = scratch("stamp-same");
        std::fs::create_dir_all(dump.join("exefs")).unwrap();
        std::fs::create_dir_all(dump.join("romfs/scene")).unwrap();
        std::fs::write(dump.join("exefs/main"), b"main").unwrap();
        std::fs::write(dump.join("romfs/scene/object"), b"old").unwrap();
        std::fs::write(dump.join("romfs/top"), b"t").unwrap();
        let one = |p: &Path| {
            let m = std::fs::metadata(p).unwrap();
            let t = m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            format!("{} {t}", m.len())
        };
        let mut key = build_core::key::Key::new();
        key.text("exefs/main", &one(&dump.join("exefs/main")));
        for path in build_core::fsx::files_under(&dump.join("romfs")).unwrap() {
            key.part("path", path.as_os_str().as_encoded_bytes())
                .text("metadata", &one(&dump.join("romfs").join(path)));
        }
        assert_eq!(game_stamp(&dump), key.hex());
    }

    #[test]
    fn nested_romfs_edits_invalidate_the_build() {
        let dump = scratch("nested-romfs");
        std::fs::create_dir_all(dump.join("exefs")).unwrap();
        std::fs::create_dir_all(dump.join("romfs/scene")).unwrap();
        std::fs::write(dump.join("exefs/main"), b"main").unwrap();
        let file = dump.join("romfs/scene/object");
        std::fs::write(&file, b"old").unwrap();
        let before = game_stamp(&dump);
        assert!(!before.is_empty());
        std::fs::write(file, b"updated").unwrap();
        assert_ne!(before, game_stamp(&dump));
    }

    #[cfg(unix)]
    #[test]
    fn linked_save_is_reported_without_publishing_a_partial_copy() {
        let root = scratch("linked-save-import");
        let old = root.join("old");
        let profile = root.join("profile");
        std::fs::create_dir_all(old.join("save")).unwrap();
        let hero = old.join("save/progress.sav");
        std::os::unix::fs::symlink("missing", &hero).unwrap();
        let error = carry_saves(&profile, std::slice::from_ref(&old)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(!saves(&profile).exists());
        assert!(hero.is_symlink());
        std::fs::remove_file(&hero).unwrap();
        std::fs::write(&hero, b"progress").unwrap();
        assert_eq!(carry_saves(&profile, std::slice::from_ref(&old)).unwrap(), Some(old));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_import_keeps_source_and_can_retry() {
        let root = scratch("failed-save-import");
        let old = root.join("old");
        let profile = root.join("profile");
        std::fs::create_dir_all(old.join("save")).unwrap();
        std::fs::write(old.join("save/test"), b"fixture").unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(saves(&profile), b"obstruction").unwrap();
        assert!(carry_saves(&profile, std::slice::from_ref(&old)).is_err());
        assert_eq!(std::fs::read(old.join("save/test")).unwrap(), b"fixture");
        std::fs::remove_file(saves(&profile)).unwrap();
        assert_eq!(carry_saves(&profile, std::slice::from_ref(&old)).unwrap(), Some(old));
        assert_eq!(std::fs::read(saves(&profile).join("save/test")).unwrap(), b"fixture");
    }

    #[test]
    fn an_earlier_place_under_a_file_has_no_saves() {
        // (a version folder's Claysong, the program itself on Linux: its old Claysong/user is no folder)
        let d = scratch("play-saves-file");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Claysong"), b"the program").unwrap();
        let profile = d.join("profile");
        assert_eq!(carry_saves(&profile, &earlier_saves(&d, |_| None)).unwrap(), None);
    }

    #[test]
    fn earlier_saves_are_copied_into_an_empty_profile_once_and_kept() {
        let d = scratch("play-saves");
        let (old, appdata, profile) = (d.join("game/user"), d.join("appdata/Claysong"), d.join("profile"));
        // (none anywhere: nothing)
        assert_eq!(carry_saves(&profile, &[old.clone(), appdata.clone()]).unwrap(), None);
        std::fs::create_dir_all(old.join("save/0000")).unwrap();
        std::fs::create_dir_all(old.join("save-work/0000")).unwrap();
        std::fs::create_dir_all(old.join("recordings")).unwrap();
        std::fs::create_dir_all(appdata.join("save/1111")).unwrap();
        std::fs::write(old.join("save/0000/file"), b"slot").unwrap();
        std::fs::write(old.join("mouse_sens.txt"), b"1.5").unwrap();
        std::fs::write(old.join("longshot_options.ini"), b"dlss=1\n").unwrap();
        // (the first place that has a save: copied, the original kept, the journal of a cut write left)
        assert_eq!(carry_saves(&profile, &[old.clone(), appdata.clone()]).unwrap(), Some(old.clone()));
        let to = saves(&profile);
        assert_eq!(std::fs::read(to.join("save/0000/file")).unwrap(), b"slot");
        assert_eq!(std::fs::read(settings_old(&profile)).unwrap(), b"dlss=1\n", "the settings: for the game to read");
        assert!(!settings(&profile).exists(), "the game writes settings.toml");
        // (the saves alone in saves/: the rest stays in the user folder the game keeps)
        let mut names: Vec<_> = std::fs::read_dir(&to).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["save"]);
        assert!(!to.join("save/1111").exists());
        assert!(old.join("save/0000/file").is_file(), "kept where it was");
        assert!(!profile.join(".saves-copying").exists());
        // (once: the profile has saves now)
        std::fs::write(old.join("save/0000/file"), b"newer").unwrap();
        assert_eq!(carry_saves(&profile, std::slice::from_ref(&old)).unwrap(), None);
        assert_eq!(std::fs::read(to.join("save/0000/file")).unwrap(), b"slot");
        // (the profile is the per-user place itself (RecompLauncher's {config}/Claysong on Windows): its own save/
        // copied into its saves/)
        let own = d.join("own");
        std::fs::create_dir_all(own.join("save/2222")).unwrap();
        assert_eq!(carry_saves(&own, std::slice::from_ref(&own)).unwrap(), Some(own.clone()));
        assert!(saves(&own).join("save/2222").is_dir() && own.join("save/2222").is_dir());
        // (a profile with settings of its own keeps them)
        let kept = d.join("kept");
        std::fs::create_dir_all(kept.join(launcher_profile::SETTINGS_DIR)).unwrap();
        std::fs::write(settings(&kept), b"dlss=4\n").unwrap();
        assert_eq!(carry_saves(&kept, std::slice::from_ref(&old)).unwrap(), Some(old.clone()));
        assert_eq!(std::fs::read(settings(&kept)).unwrap(), b"dlss=4\n");
        assert!(!settings_old(&kept).exists(), "no old file beside a profile's own settings");
        // (the places looked in)
        let env = |k: &str| match k {
            "HOME" => Some("/home/p".to_string()),
            "APPDATA" => Some("C:\\A".to_string()),
            _ => None,
        };
        let places = earlier_saves(Path::new("/v"), env);
        assert_eq!(
            places[..3],
            [PathBuf::from("/v/Claysong/user"), "/v/game/user".into(), "/v/builds/default/user".into()]
        );
        let last =
            if cfg!(windows) { Path::new("C:\\A").join("Claysong") } else { "/home/p/.local/share/claysong".into() };
        assert_eq!(places[3], last);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A host that records what it was asked, the game's statuses given in turn.
    #[derive(Default)]
    struct Fake {
        statuses: Vec<(i32, Restart)>,
        updates: Vec<RebuildReason>,
        starts: Vec<(Vec<String>, PathBuf)>,
        again: Vec<bool>,
        fail_update: bool,
        too_many: bool,
    }

    impl Host for Fake {
        fn update(&mut self, o: &BuildOptions, why: RebuildReason) -> std::result::Result<(), String> {
            self.updates.push(why);
            if self.fail_update {
                return Err("stopped".into());
            }
            // (as a build: the game and its record, stamped)
            std::fs::create_dir_all(&o.out).unwrap();
            std::fs::write(game_program(&o.out), b"game").unwrap();
            let mut rec = Record::new("v1", &o.game, &o.upscalers);
            rec.stamp = o.stamp.clone();
            rec.write(&o.out).unwrap();
            Ok(())
        }
        fn play_anyway(&mut self, _: &str) -> bool {
            true
        }
        fn start(&mut self, _: &Path, args: &[String], profile: &Path, again: bool) -> std::io::Result<Started> {
            self.starts.push((args.to_vec(), profile.to_path_buf()));
            self.again.push(again);
            let (status, restart) = if self.statuses.is_empty() { (0, Restart::No) } else { self.statuses.remove(0) };
            Ok(Started { status, restart })
        }
        fn too_many_restarts(&mut self) {
            self.too_many = true;
        }
    }

    fn fake(statuses: &[(i32, Restart)]) -> Fake {
        Fake { statuses: statuses.to_vec(), ..Fake::default() }
    }

    #[test]
    fn the_profile_s_folders_are_made_and_one_that_cannot_be_used_is_said() {
        let d = scratch("play-prepare");
        let prof = d.join("p");
        prepare_profile(&prof).unwrap();
        for f in ["saves/save", "saves/save-work", "mods"] {
            assert!(prof.join(f).is_dir(), "{f}");
        }
        assert!(!prof.join("mods/.claysong-write-test").exists(), "the probe is gone");
        // (a file where a folder goes: said, with the folder)
        let bad = d.join("r");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("mods"), b"a file").unwrap();
        let text = prepare_profile(&bad).unwrap_err();
        assert!(text.contains(&bad.join("mods").display().to_string()) && text.contains("can't write"), "{text}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn restart_now_starts_the_game_again_without_a_build_as_often_as_asked() {
        // (main's #2884, Windows' Restart now when the builder started the game: here the game asks over its channel on
        // every platform, host/hos_close.c. Started again with the same arguments and the profile, never built, never
        // counted against MAX_RESTARTS)
        let d = scratch("play-restart-now");
        let prof = d.join(PROFILE);
        std::fs::create_dir_all(&prof).unwrap();
        std::fs::write(d.join("g.nup"), b"nup").unwrap();
        let p = Profile::new(d.join("g.nup"));
        p.write(&prof).unwrap();
        let args = vec!["--fullscreen".to_string()];
        let mut h = fake(&[]);
        play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |_, _| {});
        let mut asks = vec![(0, Restart::Start); MAX_RESTARTS as usize + 2];
        asks.push((5, Restart::No));
        let mut h = fake(&asks);
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |_, _| {});
        assert_eq!((r, h.starts.len(), h.updates.len()), (Played::Exited(5), MAX_RESTARTS as usize + 3, 0));
        assert!(h.starts.iter().all(|(a, pr)| *a == args && *pr == prof) && !h.too_many);
        // (a build asked, then Restart now: built once, as asked)
        let mut h = fake(&[(0, Restart::Build), (0, Restart::Start), (0, Restart::No)]);
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |_, _| {});
        assert_eq!(
            (r, h.starts.len(), h.updates.as_slice()),
            (Played::Exited(0), 3, &[RebuildReason::GameRequested][..])
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn play_updates_only_when_needed_and_builds_again_when_the_game_asks() {
        let d = scratch("play-loop");
        let prof = d.join(PROFILE);
        std::fs::create_dir_all(&prof).unwrap();
        std::fs::write(d.join("g.nup"), b"nup").unwrap();
        let p = Profile::new(d.join("g.nup"));
        p.write(&prof).unwrap();
        let args = vec!["--fullscreen".to_string()];
        let mut said = vec![];
        // (the first: built, then started, with the profile's saves as its user folder, made)
        let mut h = fake(&[]);
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |s, _| said.push(s));
        assert_eq!((r, h.updates.as_slice(), h.starts.len()), (Played::Exited(0), &[RebuildReason::NotBuilt][..], 1));
        let game_args = vec!["--fullscreen".to_string()];
        assert_eq!(h.starts[0], (game_args.clone(), prof.clone()));
        assert!(saves(&prof).is_dir());
        // (again: up to date, started at once)
        let mut h = fake(&[(3, Restart::No)]);
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |s, _| said.push(s));
        assert_eq!((r, h.updates.len()), (Played::Exited(3), 0), "its status, nothing built");
        // (the game asks for a build twice: built and started again with the same arguments each time)
        let mut h = fake(&[(0, Restart::Build), (0, Restart::Build), (0, Restart::No)]);
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |s, _| said.push(s));
        assert_eq!(r, Played::Exited(0));
        assert_eq!(h.updates, [RebuildReason::GameRequested, RebuildReason::GameRequested]);
        assert!(h.starts.iter().all(|(a, _)| *a == game_args) && h.starts.len() == 3);
        assert!(!h.too_many);
        // (a restart without a build: started again, nothing built, and the builds' count starts again)
        let mut h = fake(&[(0, Restart::Start), (0, Restart::Start), (0, Restart::No)]);
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |s, _| said.push(s));
        assert_eq!((r, h.updates.len(), h.starts.len()), (Played::Exited(0), 0, 3));
        assert_eq!(
            h.again,
            [false, true, true],
            "a restart's start leaves the one-off switches (Safe start, --set) out"
        );
        let mut builds = [(0, Restart::Build); 6];
        builds[3].1 = Restart::Start;
        let mut h = fake(&builds);
        play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |_, _| {});
        assert_eq!((h.updates.len(), h.too_many), (5, false), "three builds, a start, two builds, then the end");
        // (the guard: three in a row, then the game's status is the end)
        let mut h = fake(&[(0, Restart::Build); 10]);
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |s, _| said.push(s));
        assert_eq!(r, Played::Exited(0));
        assert_eq!(h.updates.len() as u32, MAX_RESTARTS);
        assert_eq!(h.starts.len() as u32, MAX_RESTARTS + 1);
        assert!(h.too_many);
        assert_eq!(said[..2], [Some(RebuildReason::NotBuilt), None]);
        // (a game that asked and then crashed is not started again)
        let mut h = fake(&[(139, Restart::Build)]);
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |_, _| {});
        assert_eq!((r, h.starts.len(), h.updates.len()), (Played::Exited(139), 1, 0));
        // (the profile's folders are made before the game starts: its saves, mods and settings' folder)
        assert!(
            saves(&prof).join("save").is_dir() && saves(&prof).join("save-work").is_dir() && prof.join("mods").is_dir()
        );
        // (a user folder of the player's own: passed on as it is, the profile's saves made all the same: the game
        // takes them from the profile alone)
        let mut h = fake(&[]);
        let own = vec!["--user".to_string(), "/mine".into()];
        std::fs::remove_dir_all(saves(&prof)).unwrap();
        play(&d, &prof, &p, "b1", &own, &no_prepare, &mut h, &mut |_, _| {});
        assert_eq!(h.starts[0].0, own);
        assert!(saves(&prof).is_dir());
        // (an update that stops: the game there is played; none there, the error)
        let mut h = fake(&[]);
        h.fail_update = true;
        let mut newer = p.clone();
        newer.upscalers = vec![Upscaler::Fsr4];
        let r = play(&d, &prof, &newer, "b1", &args, &no_prepare, &mut h, &mut |_, _| {});
        assert_eq!((r, h.starts.len()), (Played::Exited(0), 1), "the game it had");
        std::fs::remove_dir_all(game_folder(&d, None)).unwrap();
        let mut h = fake(&[]);
        h.fail_update = true;
        let r = play(&d, &prof, &p, "b1", &args, &no_prepare, &mut h, &mut |_, _| {});
        assert_eq!((r, h.starts.len()), (Played::UpdateFailed("stopped".into()), 0));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
