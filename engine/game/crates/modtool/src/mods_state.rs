//! What the game's next start makes of a profile's mods, read by the game's own loader without the game: `mod
//! installed`, `mod resolve`, `mod settings` and `mod build-state` all read it here, so a launcher shows what the game
//! will do and keeps no copy of its rules (the manifest's reader, the resolver, the trust, the builds' lists).
//!
//! [`read`] runs [`api::loader::Loader::offline`]'s scan, the game's start's finding part, over:
//!
//! - the files as the game reads them: the system's, with the builder's mod store laid over them
//!   ([`api::store_disk::StoreDisk`]), behind a disk that writes nothing ([`ReadOnly`]);
//! - the game folder the profile's next start plays ([`Places`]): `builds/<stamp>` of the version folder for the
//!   profile's code mods' stamp (`game_files::code_mods::mods_stamp`, the builder's play's own rule), else `builds/default`; its `system_mods/`,
//!   `mod_sites.txt`, `exefs_patches.txt` and `exefs_modules.txt` are what the last build of that folder left;
//! - the profile (`--profile`): its `profile.json`, `mods/` and `trust.json`, and its `settings/settings.toml` (the
//!   player's settings file, which a setting kept in the options store is a line of);
//! - this Claysong's built-in mods: the Rust ones ([`crate::native`]) and the build's table of the script ones.
//!
//! What the game knows only when it runs is not decided here: the API features its build has (`requires` is not
//! checked), its game build (`game.builds` is not), and a release it does not know (`claysong_version.txt` missing:
//! a mod's need of a release is not checked).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use api::disk::{Disk, DiskError, Entry, EntryKind, OsDisk};
use api::loader::{Loader, LoaderConfig};
use api::manifest::Version;
use api::settings::OptionsFile;

use game_files::code_mods;

use crate::cx::BuilderCx;

/// The files a profile's next start reads.
#[derive(Debug, Clone)]
pub(crate) struct Places {
    /// The profile (`--profile`), when there is one.
    pub(crate) profile: Option<PathBuf>,
    /// The version folder, when the builder knows one.
    pub(crate) version_dir: Option<PathBuf>,
    /// The game folder read (`builds/<stamp>`, else `builds/default`; a folder that is not there when there is no
    /// version folder).
    pub(crate) game_dir: PathBuf,
    /// The profile's code mods' stamp, the game folder's name (`None`: no code mod is taken, `builds/default`).
    pub(crate) stamp: Option<String>,
    /// The game folder of the stamp is there: a build was made for the profile's code mods as they are now.
    pub(crate) built: bool,
    /// The profile names its game files (its `profile.json`'s `"game"`), or there is no profile: `false` for a profile
    /// not set up yet, which nothing has been built for.
    pub(crate) game_named: bool,
    /// The builder's mod store (`<cache>/mods`).
    pub(crate) store: PathBuf,
    /// The settings file the game reads and writes (the profile's `settings/settings.toml`, else the game folder's
    /// `settings.toml`).
    pub(crate) options: PathBuf,
    /// The older file the game reads once when [`Places::options`] is not there yet (the profile's
    /// `settings/settings.ini`, else the game folder's `longshot_options.ini`).
    pub(crate) options_old: PathBuf,
}

impl Places {
    /// The places of the builder's context, for the profile at `profile` (`None`: no profile, the system mods alone).
    pub(crate) fn of(cx: &BuilderCx<'_>, profile: Option<PathBuf>) -> Self {
        let store = crate::profile::store(cx);
        let stamp = profile.as_deref().and_then(|p| code_mods::mods_stamp(p, Some(store.root())));
        let (game_dir, built) = match &cx.version_dir {
            Some(v) => {
                let want = code_mods::game_folder(v, stamp.as_deref());
                if want.is_dir() { (want, true) } else { (code_mods::game_folder(v, None), false) }
            }
            None => (cx.cache_dir.join("no-game-folder"), false),
        };
        let (options, options_old) = match &profile {
            Some(p) => (profile_mods::Layout::new(p).settings(), profile_mods::Layout::new(p).settings_old()),
            None => (game_dir.join("settings.toml"), game_dir.join("longshot_options.ini")),
        };
        let game_named = profile.as_deref().is_none_or(names_game);
        Places {
            profile,
            version_dir: cx.version_dir.clone(),
            game_dir,
            stamp,
            built,
            game_named,
            store: mod_store::Store::in_cache(&cx.cache_dir).root().to_path_buf(),
            options,
            options_old,
        }
    }

    /// What a command says of them: `{profile, version_dir, folder, stamp, built}`, or `null` when the profile names
    /// no game files yet ([`Places::game_named`]).
    pub(crate) fn json(&self) -> serde_json::Value {
        if !self.game_named {
            return serde_json::Value::Null;
        }
        let s = |p: &Path| p.to_string_lossy().into_owned();
        serde_json::json!({
            "profile": self.profile.as_deref().map(s),
            "version_dir": self.version_dir.as_deref().map(s),
            "folder": self.version_dir.is_some().then(|| s(&self.game_dir)),
            "stamp": self.stamp,
            "built": self.built,
        })
    }
}

/// Whether the profile at `dir` names its game files: its `profile.json` reads and has a `"game"` (a launcher's Easy
/// Setup, or a play with `--game`, writes it).
fn names_game(dir: &Path) -> bool {
    launcher_profile::Profile::read(&dir.join(launcher_profile::FILE))
        .ok()
        .and_then(|p| p.game())
        .is_some_and(|g| !g.is_empty())
}

/// A profile's mods as the game's next start makes them.
pub(crate) struct ModsState {
    /// Where they were read.
    pub(crate) places: Places,
    /// The loader, scanned.
    pub(crate) loader: Loader,
    /// The files as the loader read them (read-only).
    pub(crate) disk: Arc<dyn Disk>,
}

impl std::fmt::Debug for ModsState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModsState").field("places", &self.places).finish_non_exhaustive()
    }
}

thread_local! {
    /// The environment switches the loader's scan asks for, set for its run on this thread ([`switch`]).
    static SWITCHES: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// The loader's switches: the mod store's folder alone (`CLAYSONG_MOD_STORE`, as the builder starts the game with
/// it); every other switch is not set.
fn switch(name: &str) -> Option<String> {
    SWITCHES.with(|s| s.borrow().iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
}

/// Reads the profile's mods (`--profile`) as the game's next start would: the loader's scan, writing nothing.
pub(crate) fn read(cx: &BuilderCx<'_>) -> ModsState {
    read_with(cx, cx.profile_dir.clone(), &[])
}

/// A player's mod the game's next start loads ([`loading_mods`]).
#[derive(Clone, Debug)]
pub struct LoadingMod {
    /// Its id.
    pub id: String,
    /// The manifest of the copy the loader chose, `None` when more than one copy of the id would be taken (refused,
    /// never added together).
    pub manifest: Option<Arc<api::manifest::ModManifest>>,
    /// What the trust file's entry of it must name in its `"from"` to count (`api::loader::trust::entry`), as the
    /// loader read the copy itself; `None`: no entry counts.
    pub from: Option<String>,
}

/// The player's mods the game's next start loads, as its loader decides it (installed, switched on in the profile, not
/// held: its code accepted in the trust file), the development mods `dev` too ([`LoadingMod`]). System mods are not
/// among them (their manifests are the build's). `list`: the `profile.json` bytes to read in place of the file's (the
/// builder's own copy of the list), `None` the file.
pub fn loading_mods(cx: &BuilderCx<'_>, dev: Vec<PathBuf>, list: Option<Vec<u8>>) -> Vec<LoadingMod> {
    let state = read_dev(cx, cx.profile_dir.clone(), &[], dev, list);
    let l = &state.loader;
    let copies = l.copies();
    let mut out: Vec<LoadingMod> = Vec::new();
    for c in copies.iter().filter(|c| !c.system && c.manifest.is_some()) {
        if out.iter().any(|m| m.id == c.id) || !l.loads(c.id) {
            continue;
        }
        let taken = copies.iter().filter(|o| o.id == c.id && o.manifest.is_some() && !o.left_out).count();
        out.push(LoadingMod {
            id: c.id.to_owned(),
            manifest: if taken == 1 { l.manifest(c.id) } else { None },
            from: l.from_of(c.id).map(str::to_owned),
        });
    }
    out
}

/// What the trust file's entry of the mod `id` must name in its `"from"` to count for the copy the game's loader finds
/// in the profile (its folders, packages and pins, `list` as in [`loading_mods`]), loaded or not: the builder's own
/// reading, which binds its changes of the file (`api::loader::trust::record`). `None`: the profile has no copy of it.
pub fn trust_from(cx: &BuilderCx<'_>, list: Option<Vec<u8>>, id: &str) -> Option<String> {
    let state = read_dev(cx, cx.profile_dir.clone(), &[], Vec::new(), list);
    state.loader.from_of(id).map(str::to_owned)
}

/// [`read`] for the profile at `profile`, as if each mod of `switched` were switched as it says (`mod resolve --on
/// --off`: its `profile.json` read with those switches, an entry `{"id", "on"}` added for a mod it does not name; the
/// file itself is never written).
pub(crate) fn read_with(cx: &BuilderCx<'_>, profile: Option<PathBuf>, switched: &[(String, bool)]) -> ModsState {
    read_dev(cx, profile, switched, Vec::new(), None)
}

/// [`read_with`] with the development mods `dev` loaded beside the profile's.
fn read_dev(
    cx: &BuilderCx<'_>,
    profile: Option<PathBuf>,
    switched: &[(String, bool)],
    dev: Vec<PathBuf>,
    list: Option<Vec<u8>>,
) -> ModsState {
    let places = Places::of(cx, profile);
    let os: Arc<dyn Disk> = Arc::new(OsDisk);
    let mut base: Arc<dyn Disk> = Arc::new(api::store_disk::StoreDisk::new(os, &places.store));
    if let (Some(p), Some(bytes)) = (places.profile.as_deref(), list) {
        base = Arc::new(Overlay { inner: base, path: p.join(profile_mods::FILE), bytes });
    }
    if let Some(p) = places.profile.as_deref().filter(|_| !switched.is_empty()) {
        let path = p.join(profile_mods::FILE);
        let text = std::fs::read(&path).ok();
        if let Some(bytes) = switched_list(text.as_deref(), switched) {
            base = Arc::new(Overlay { inner: base, path, bytes });
        }
    }
    let disk: Arc<dyn Disk> = Arc::new(ReadOnly(base));
    let kept = Arc::clone(&disk);
    let release = places.version_dir.as_deref().and_then(crate::handle::resolve::claysong_release);
    let cfg = LoaderConfig {
        disk,
        packages: Arc::new(api::loader::ArchivePackages),
        game_dir: places.game_dir.clone(),
        profile: places.profile.clone(),
        dev_mods: dev,
        cache_dir: places.game_dir.join("modcache"),
        // (not known: the highest, so no mod's need of a release refuses it)
        claysong: Some(release.unwrap_or_else(|| Version::new(65_535, 65_535, 65_535))),
        api: crate::handle::resolve::api_version(),
        game_build: None,
        features: Vec::new(),
        system_table: api::system::table(),
        native: crate::native::registry(),
        safe_start: false,
        switch,
        confined: || true,
        held_why: String::new,
        // (the launcher's own prompt accepts a mod's code: the warning is the one the Mods tab shows when it can)
        sandboxed: || false,
        trust_request: None,
        systems_off: Vec::new(),
    };
    let store = places.store.to_string_lossy().into_owned();
    SWITCHES.with(|s| *s.borrow_mut() = vec![(api::store_disk::SWITCH.to_owned(), store)]);
    let mut loader = Loader::offline(cfg);
    loader.scan();
    SWITCHES.with(|s| s.borrow_mut().clear());
    ModsState { places, loader, disk: kept }
}

/// A `profile.json`'s text with each of `switched`'s mods switched as it says (an entry `{"id", "on"}` added for one it
/// does not name). `None` when it is not a JSON object (the game reads it as it is: nothing is previewed).
fn switched_list(text: Option<&[u8]>, switched: &[(String, bool)]) -> Option<Vec<u8>> {
    let mut v: serde_json::Value = match text {
        Some(t) => serde_json::from_slice(t.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(t)).ok()?,
        None => serde_json::json!({"v": 1}),
    };
    let o = v.as_object_mut()?;
    let mods = o.entry("mods").or_insert_with(|| serde_json::json!([]));
    let list = mods.as_array_mut()?;
    for (id, on) in switched {
        match list.iter_mut().find(|e| e["id"] == id.as_str()) {
            Some(e) => e["on"] = (*on).into(),
            None => list.push(serde_json::json!({"id": id, "on": on})),
        }
    }
    serde_json::to_vec(&v).ok()
}

/// A disk with one file's bytes in place of what the disk has (a previewed `profile.json`).
struct Overlay {
    inner: Arc<dyn Disk>,
    path: PathBuf,
    bytes: Vec<u8>,
}

impl Disk for Overlay {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError> {
        if path == self.path {
            return if self.bytes.len() > limit { Err(DiskError::TooLarge(limit)) } else { Ok(self.bytes.clone()) };
        }
        self.inner.read(path, limit)
    }
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        if root.join(rel) == self.path {
            return self.read(&self.path, limit);
        }
        self.inner.read_inside(root, rel, limit)
    }
    fn list(&self, dir: &Path) -> Option<Vec<Entry>> {
        self.inner.list(dir)
    }
    fn kind(&self, path: &Path) -> Option<EntryKind> {
        if path == self.path { Some(EntryKind::File) } else { self.inner.kind(path) }
    }
    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        self.inner.meta(path)
    }
    fn host_path(&self, path: &Path) -> PathBuf {
        self.inner.host_path(path)
    }
    fn pin_source(&self, path: &Path) -> Option<String> {
        self.inner.pin_source(path)
    }
    fn write_atomic(&self, _path: &Path, _data: &[u8]) -> bool {
        false
    }
    fn write_in_place(&self, _path: &Path, _data: &[u8]) -> bool {
        false
    }
    fn rename(&self, _from: &Path, _to: &Path) -> bool {
        false
    }
    fn remove_file(&self, _path: &Path) -> bool {
        false
    }
    fn remove_dir(&self, _path: &Path) -> bool {
        false
    }
    fn make_dirs(&self, _path: &Path) -> bool {
        false
    }
}

/// The system's files, a whole-file write made on the disk itself (`build_core::fsx::write_atomic`): the tools run on
/// the stand-in host (`host-sys`'s `fake`), whose own whole-file write keeps the bytes in memory.
pub(crate) struct FileDisk(pub(crate) Arc<dyn Disk>);

impl Disk for FileDisk {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError> {
        self.0.read(path, limit)
    }
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        self.0.read_inside(root, rel, limit)
    }
    fn list(&self, dir: &Path) -> Option<Vec<Entry>> {
        self.0.list(dir)
    }
    fn kind(&self, path: &Path) -> Option<EntryKind> {
        self.0.kind(path)
    }
    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        self.0.meta(path)
    }
    fn host_path(&self, path: &Path) -> PathBuf {
        self.0.host_path(path)
    }
    fn pin_source(&self, path: &Path) -> Option<String> {
        self.0.pin_source(path)
    }
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        build_core::fsx::write_atomic(path, data).is_ok()
    }
    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        self.0.write_in_place(path, data)
    }
    fn rename(&self, from: &Path, to: &Path) -> bool {
        self.0.rename(from, to)
    }
    fn remove_file(&self, path: &Path) -> bool {
        self.0.remove_file(path)
    }
    fn remove_dir(&self, path: &Path) -> bool {
        self.0.remove_dir(path)
    }
    fn make_dirs(&self, path: &Path) -> bool {
        self.0.make_dirs(path)
    }
}

/// A disk that reads and never writes: every write answers that it was not made.
pub(crate) struct ReadOnly(pub(crate) Arc<dyn Disk>);

impl Disk for ReadOnly {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, DiskError> {
        self.0.read(path, limit)
    }
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, DiskError> {
        self.0.read_inside(root, rel, limit)
    }
    fn list(&self, dir: &Path) -> Option<Vec<Entry>> {
        self.0.list(dir)
    }
    fn kind(&self, path: &Path) -> Option<EntryKind> {
        self.0.kind(path)
    }
    fn meta(&self, path: &Path) -> Option<(u64, u64)> {
        self.0.meta(path)
    }
    fn host_path(&self, path: &Path) -> PathBuf {
        self.0.host_path(path)
    }
    fn pin_source(&self, path: &Path) -> Option<String> {
        self.0.pin_source(path)
    }
    fn write_atomic(&self, _path: &Path, _data: &[u8]) -> bool {
        false
    }
    fn write_in_place(&self, _path: &Path, _data: &[u8]) -> bool {
        false
    }
    fn rename(&self, _from: &Path, _to: &Path) -> bool {
        false
    }
    fn remove_file(&self, _path: &Path) -> bool {
        false
    }
    fn remove_dir(&self, _path: &Path) -> bool {
        false
    }
    fn make_dirs(&self, _path: &Path) -> bool {
        false
    }
}

/// The table of the lines no mod declares (longshot-game's `settings_file::LINES`).
const LINES: &str = "lines";

/// The player's settings file as the game writes it (`settings.toml`: one table per mod id, longshot-game's
/// `settings_file`), read and written by line: a key's text, from whichever table holds it. A line set goes in the table
/// that held it, else its mod's (`owned_by`), else `[lines]`; the game, at its next start, reads each by its setting and
/// writes the file again in its own form (a value at its default left out). With no `settings.toml` yet, the older
/// file the game would read once (`old`: `settings.ini`, `longshot_options.ini`) gives the lines, under `[lines]`.
#[derive(Debug)]
pub(crate) struct TomlFile {
    path: PathBuf,
    tables: Mutex<toml::Table>,
    owners: Mutex<std::collections::BTreeMap<String, String>>,
    /// The built-in mods' settings kept in the file, by line: their mod and declaration, the game's form of each
    /// (a toggle `true` or `false`, a choice by its name: longshot-game's `settings_file::encode`).
    native: std::collections::BTreeMap<String, (String, api::settings::SettingDecl)>,
    /// The file is there but is not TOML: it is never written over.
    broken: bool,
    changed: Mutex<bool>,
}

/// A line's text as the file holds it (as the game reads a line no mod declares).
fn unraw(v: &toml::Value) -> Option<String> {
    match v {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Integer(n) => Some(n.to_string()),
        toml::Value::Boolean(b) => Some(if *b { "1" } else { "0" }.to_owned()),
        toml::Value::Float(f) => Some(f.to_string()),
        _ => None,
    }
}

impl TomlFile {
    /// The file at `path` (none there: `old`'s `key=text` lines, else no lines).
    pub(crate) fn open(path: &Path, old: Option<&Path>) -> Self {
        let mut broken = false;
        let tables = match std::fs::read(path) {
            Ok(b) => String::from_utf8_lossy(&b).parse::<toml::Table>().unwrap_or_else(|_| {
                broken = true;
                toml::Table::new()
            }),
            Err(_) => {
                let mut lines = toml::Table::new();
                let text = old.and_then(|o| std::fs::read(o).ok()).map(|b| String::from_utf8_lossy(&b).into_owned());
                for l in text.as_deref().unwrap_or("").lines() {
                    if let Some((k, v)) = l.split_once('=') {
                        let k = k.trim();
                        if !k.is_empty() && !k.starts_with('#') {
                            lines.insert(k.to_owned(), toml::Value::String(v.trim_end_matches('\r').to_owned()));
                        }
                    }
                }
                let mut t = toml::Table::new();
                if !lines.is_empty() {
                    t.insert(LINES.to_owned(), toml::Value::Table(lines));
                }
                t
            }
        };
        TomlFile {
            path: path.to_path_buf(),
            tables: Mutex::new(tables),
            owners: Mutex::default(),
            native: native_lines().clone(),
            broken,
            changed: Mutex::new(false),
        }
    }

    /// The file written again when a line changed, in place (a file the sandbox's rule names: a move over it would
    /// lose the rule). A file that is not TOML is left as it is: an error.
    pub(crate) fn save(&self) -> std::io::Result<bool> {
        if !*self.changed.lock().unwrap_or_else(PoisonError::into_inner) {
            return Ok(false);
        }
        if self.broken {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the settings file is not TOML: left as it is",
            ));
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string(&*self.tables.lock().unwrap_or_else(PoisonError::into_inner))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        launcher_profile::write_in_place(&self.path, text.as_bytes())?;
        Ok(true)
    }
}

/// The built-in Rust mods' settings kept in the settings file, by line ([`TomlFile::native`]).
fn native_lines() -> &'static std::collections::BTreeMap<String, (String, api::settings::SettingDecl)> {
    static LINES: std::sync::OnceLock<std::collections::BTreeMap<String, (String, api::settings::SettingDecl)>> =
        std::sync::OnceLock::new();
    LINES.get_or_init(|| {
        let mut out = std::collections::BTreeMap::new();
        for n in crate::native::registry() {
            let m = n.manifest();
            let id = m.id.to_string();
            for d in m.settings.iter().filter(|d| d.store == api::settings::Store::Options) {
                let line = d.native.codec.binding_line(&d.key).unwrap_or_else(|| d.key.to_string());
                out.insert(line, (id.clone(), d.clone()));
            }
        }
        out
    })
}

/// C's atoi, as the renderer and the game read a line's number: its leading whole number, else 0.
fn atoi(text: &str) -> i64 {
    let t = text.trim_start();
    let end = t.char_indices().take_while(|&(i, c)| c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+'))).count();
    t[..end].parse().unwrap_or(0)
}

/// A built-in setting's line as the game's file writes it (longshot-game `settings_file::encode`): a toggle as `true` or
/// `false`, a choice by its name, a choice or a slider as a number; `None` for a line written as one no mod declares
/// (the game's language: its code).
fn encode(d: &api::settings::SettingDecl, text: &str) -> Option<toml::Value> {
    use api::settings::{Codec, SettingKind};
    if matches!(d.native.codec, Codec::Size | Codec::Language) {
        return None;
    }
    if matches!(d.kind, SettingKind::Toggle) || d.native.codec == Codec::Binding {
        return Some(toml::Value::Boolean(atoi(text) != 0));
    }
    if let Some(n) = d
        .choice_names()
        .and_then(|names| usize::try_from(atoi(text) - d.native.first).ok().and_then(|i| names.get(i).cloned()))
    {
        return Some(toml::Value::String(n));
    }
    matches!(d.kind, SettingKind::Choice { .. } | SettingKind::Slider { .. }).then(|| toml::Value::Integer(atoi(text)))
}

/// A built-in choice's name in the file as its line (its index, from the declaration's first): `None` for any other.
fn decode_name(d: &api::settings::SettingDecl, v: &toml::Value) -> Option<String> {
    let toml::Value::String(s) = v else { return None };
    let names = d.choice_names()?;
    let i = names.iter().position(|n| *n == api::settings::choice_name(s))?;
    Some((d.native.first + i64::try_from(i).ok()?).to_string())
}

impl OptionsFile for TomlFile {
    fn line(&self, key: &str) -> Option<String> {
        let tables = self.tables.lock().unwrap_or_else(PoisonError::into_inner);
        let v = tables.values().filter_map(toml::Value::as_table).find_map(|t| t.get(key))?;
        self.native.get(key).and_then(|(_, d)| decode_name(d, v)).or_else(|| unraw(v))
    }

    fn owned_by(&self, key: &str, mod_id: &str) {
        self.owners.lock().unwrap_or_else(PoisonError::into_inner).insert(key.to_owned(), mod_id.to_owned());
    }

    fn set_line(&self, key: &str, text: &str) {
        let mut tables = self.tables.lock().unwrap_or_else(PoisonError::into_inner);
        let held =
            tables.iter().find(|(_, t)| t.as_table().is_some_and(|t| t.contains_key(key))).map(|(n, _)| n.clone());
        let table = held.unwrap_or_else(|| {
            self.owners
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(key)
                .cloned()
                .or_else(|| self.native.get(key).map(|(id, _)| id.clone()))
                .unwrap_or_else(|| LINES.to_owned())
        });
        let t = tables.entry(table).or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let Some(t) = t.as_table_mut() else { return };
        // (a toggle the game wrote as true or false stays one; any other line as the game writes one it does not know)
        let value = match (self.native.get(key).and_then(|(_, d)| encode(d, text)), t.get(key)) {
            (Some(v), _) => v,
            (None, Some(toml::Value::Boolean(_))) => toml::Value::Boolean(text == "1" || text == "true"),
            _ => match text.parse::<i64>() {
                Ok(n) if n.to_string() == text => toml::Value::Integer(n),
                _ => toml::Value::String(text.to_owned()),
            },
        };
        if t.get(key) != Some(&value) {
            t.insert(key.to_owned(), value);
            *self.changed.lock().unwrap_or_else(PoisonError::into_inner) = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    #[test]
    fn the_settings_file_keeps_every_other_line() {
        let s = Scratch::new("toml-keep");
        let p =
            s.write("settings.toml", "[\"system/graphics\"]\nvsync = true\nfov = 100\n\n[lines]\npad_a = \"1,2\"\n");
        let mut f = TomlFile::open(&p, None);
        f.native.clear(); // (no built-in setting's form: lines as the game keeps ones no mod declares)
        assert_eq!(f.line("fov").as_deref(), Some("100"));
        assert_eq!(f.line("vsync").as_deref(), Some("1"));
        assert_eq!(f.line("nope"), None);
        assert!(!f.save().unwrap(), "nothing changed: not written");
        f.set_line("fov", "120");
        f.set_line("vsync", "0");
        f.owned_by("zoom", "me/good");
        f.set_line("zoom", "1");
        f.set_line("new_key", "x");
        assert!(f.save().unwrap());
        let t: toml::Table = std::fs::read_to_string(&p).unwrap().parse().unwrap();
        assert_eq!(t["system/graphics"]["fov"].as_integer(), Some(120));
        assert_eq!(t["system/graphics"]["vsync"].as_bool(), Some(false));
        assert_eq!(t["me/good"]["zoom"].as_integer(), Some(1));
        assert_eq!(t["lines"]["new_key"].as_str(), Some("x"));
        assert_eq!(t["lines"]["pad_a"].as_str(), Some("1,2"));
    }

    #[test]
    fn a_built_in_choice_is_written_by_its_name_and_read_back_as_its_index() {
        let s = Scratch::new("toml-native");
        let p = s.path().join("settings.toml");
        let mut f = TomlFile::open(&p, None);
        let decl = |key: &'static str, kind| api::settings::SettingDecl {
            key: key.into(),
            kind,
            ..native_lines().values().next().expect("a built-in setting kept in the file").1.clone()
        };
        let choice = api::settings::SettingKind::Choice {
            choices: std::borrow::Cow::Borrowed(&["Off", "Auto (this PC)", "On"]),
            hints: std::borrow::Cow::Borrowed(&[]),
        };
        let mut d = decl("mode", choice);
        d.native.choices_from = None;
        d.native.first = 0;
        d.native.codec = api::settings::Codec::default();
        f.native.insert("mode".into(), ("system/graphics".into(), d));
        let mut t = decl("sharp", api::settings::SettingKind::Toggle);
        t.native.codec = api::settings::Codec::default();
        f.native.insert("sharp".into(), ("system/graphics".into(), t));
        f.set_line("mode", "1");
        f.set_line("sharp", "1");
        assert_eq!(f.line("mode").as_deref(), Some("1"), "read back as its index, as the settings service reads it");
        assert!(f.save().unwrap());
        let t: toml::Table = std::fs::read_to_string(&p).unwrap().parse().unwrap();
        assert_eq!(t["system/graphics"]["mode"].as_str(), Some("auto-this-pc"), "by its name, as the game writes it");
        assert_eq!(t["system/graphics"]["sharp"].as_bool(), Some(true));
    }

    #[test]
    fn a_settings_file_that_is_not_there_is_made_from_the_older_one() {
        let s = Scratch::new("toml-new");
        let old = s.write("settings.ini", "# mine\r\nfov=100\r\n");
        let p = s.path().join("p/settings.toml");
        let f = TomlFile::open(&p, Some(&old));
        assert_eq!(f.line("fov").as_deref(), Some("100"));
        f.set_line("a", "1");
        assert!(f.save().unwrap());
        let t: toml::Table = std::fs::read_to_string(&p).unwrap().parse().unwrap();
        assert_eq!(t["lines"]["a"].as_integer(), Some(1));
        assert_eq!(t["lines"]["fov"].as_str(), Some("100"));
    }

    #[test]
    fn a_settings_file_that_is_not_toml_is_never_written() {
        let s = Scratch::new("toml-bad");
        let p = s.write("settings.toml", "fov=100\n[");
        let f = TomlFile::open(&p, None);
        f.set_line("a", "1");
        assert!(f.save().is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "fov=100\n[");
    }

    #[test]
    fn a_read_only_disk_writes_nothing() {
        let s = Scratch::new("ro-disk");
        let d = ReadOnly(Arc::new(OsDisk));
        let p = s.path().join("x.txt");
        assert!(!d.write_atomic(&p, b"x"));
        assert!(!d.make_dirs(&s.path().join("d")));
        assert!(!p.exists());
    }

    #[test]
    fn the_game_language_is_written_by_its_code() {
        let s = Scratch::new("toml-language");
        let p = s.write("settings.toml", "[\"system/interface\"]\ngame_language = \"ja\"\n");
        let f = TomlFile::open(&p, None);
        f.set_line("game_language", "it");
        assert_eq!(f.line("game_language").as_deref(), Some("it"));
        assert!(f.save().unwrap());
        let t: toml::Table = std::fs::read_to_string(&p).unwrap().parse().unwrap();
        assert_eq!(t["system/interface"]["game_language"].as_str(), Some("it"));
    }
}
