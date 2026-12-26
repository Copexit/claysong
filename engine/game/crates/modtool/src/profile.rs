//! A profile's mods and trust, as the builder's `mod` tools read and write them: `profile.json`'s `"mods"`, the
//! profile's own `mods/` folder, and its trust file `trust.json`.
//!
//! ```text
//! <profile>/
//!   profile.json     its "mods" (below) beside the launcher's and the builder's keys, which are kept as written
//!   trust.json       the code the player accepted and the unsafe tier's grants (api::loader::trust's format)
//!   mods/            the player's own mods: folders and .lsmod files put there by hand
//!   .claysong-edit.lock   held while a program changes the profile (edit_lock)
//! ```
//!
//! `"mods"` is the profile's mods in their order, each an object:
//!
//! ```json
//! "mods": [
//!   {"id": "mooki/rando", "version": "1.2.0", "hash": "<content hash>", "on": true, "granted": ["storage"]},
//!   {"id": "me/tweak", "path": "mods/tweak", "on": false}
//! ]
//! ```
//!
//! - a mod from a source ([`Pin::Source`]): its `version` and its content `hash` ([`crate::hash`]), its files the
//!   store's (in the builder's cache), shared by every profile that pins the same release;
//! - a mod of the player's own ([`Pin::Manual`]): `path`, a folder or an `.lsmod` in the profile's `mods/`, read where
//!   it is and hashed when it is trusted;
//! - `on`: whether it loads (none: on);
//! - every other key (`granted`, the safe tier's grants the game's prompt keeps; a newer program's keys) kept as it is
//!   written, in its place.
//!
//! The profile is the same mod on at one release in one profile and off, or at another, in the next: an update moves a
//! pin ([`Profile::move_pin`]), a rollback moves it back while the store still holds the old release.
//!
//! Every write is made under the profile's edit lock ([`edit_lock`], [`edit`]): `profile.json` and `trust.json` in place
//! (the game's sandbox makes its rules on those files at the start, so they are never replaced; `profile.json.bak`
//! holds the text while it is written: launcher_profile::write_in_place).
//!
//! `profile.json` is read the way #2286's `launcher_profile::Profile` reads it (one object, no key twice, `"v"` 1 or
//! none, every value kept as its text): when that crate is in this tree, the file's half of this module becomes it.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use api::loader::list::ModsList;
use api::loader::trust;
use api::manifest::{self, ModManifest, Reader};
use mod_store::{FolderFiles, ModFiles, PackageFiles, PinState, RecordFiles, Store};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

use crate::cx::BuilderCx;
use crate::ops::OpError;

/// The profile's own file.
pub const FILE: &str = "profile.json";
/// Its trust file, beside it (the launcher's `ProfileMods.TrustName`).
pub const TRUST_FILE: &str = "trust.json";
/// The folder of the player's own mods.
pub const MODS_DIR: &str = "mods";
/// The edit lock's file.
pub const LOCK_FILE: &str = launcher_profile::EDIT_LOCK;
/// The format of `profile.json` this module reads and writes.
pub const VERSION: u64 = 1;
/// The most bytes of a `profile.json` (a thousand mods are about 60 KB).
pub const FILE_MAX: usize = 1 << 20;
/// The most bytes of a `mod.toml` read.
const MANIFEST_MAX: u64 = api::loader::MANIFEST_MAX as u64;
/// The most bytes of a `sites.toml` read (the loader's).
const SITES_MAX: u64 = 1 << 20;
/// The most bytes of an ExeFS patch file or code module read (the loader's).
const EXEFS_FILE_MAX: u64 = 64 << 20;

/// Why a profile could not be read or changed.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    /// The builder was given no profile.
    #[error("no profile (the builder's --profile)")]
    NoProfile,
    /// Another program holds the profile's edit lock.
    #[error("the profile is being changed by another program ({0} is held); try again")]
    Locked(PathBuf),
    /// A file of the profile is not of its format.
    #[error("{path}: {why}")]
    Unreadable {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        why: String,
    },
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The system's error.
        source: std::io::Error,
    },
    /// No such mod in the profile, or no files for it.
    #[error("{0}")]
    NotFound(String),
    /// A change the profile does not take (a mod twice, a path out of its `mods/`).
    #[error("{0}")]
    Refused(String),
    /// The mod store, or a mod's files through it, could not be read.
    #[error("{0}")]
    Store(mod_store::Error),
}

impl ProfileError {
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io { path: path.into(), source }
    }

    fn unreadable(path: impl Into<PathBuf>, why: impl Into<String>) -> Self {
        Self::Unreadable { path: path.into(), why: why.into() }
    }

    /// The op's error code: `busy` (locked), `profile_unreadable` (#2286's name), `not_found`, `refused`,
    /// `hash_mismatch` (a store's blob), `failed`.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Locked(_) => "busy",
            Self::Unreadable { .. } => "profile_unreadable",
            Self::NotFound(_) => "not_found",
            Self::Refused(_) => "refused",
            Self::Store(e) => e.code(),
            Self::NoProfile | Self::Io { .. } => "failed",
        }
    }
}

impl From<ProfileError> for OpError {
    fn from(e: ProfileError) -> Self {
        OpError::new(e.code(), e.to_string())
    }
}

impl From<ProfileError> for crate::Error {
    fn from(e: ProfileError) -> Self {
        crate::Error::Failed(e.to_string())
    }
}

/// A profile result.
pub type Result<T, E = ProfileError> = std::result::Result<T, E>;

/// A file's bytes, at most `max` of them; `None` when there is no such file. With std alone: these tools symlink no
/// host C (api::disk::OsDisk's writes are the game host's).
fn read_file(path: &Path, max: usize) -> Result<Option<Vec<u8>>> {
    use std::io::Read as _;
    let f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ProfileError::io(path, e)),
    };
    let mut out = Vec::new();
    // (one byte more than the most: a file over it is refused, never cut short)
    f.take(u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| ProfileError::io(path, e))?;
    if out.len() > max {
        return Err(ProfileError::unreadable(path, format!("it is over {max} bytes")));
    }
    Ok(Some(out))
}

// ---- the edit lock

/// The profile's edit lock, held until dropped: #2286's (`launcher_profile`), the one every program that writes a
/// profile takes.
pub use launcher_profile::EditGuard;

/// Takes the profile's edit lock (`<profile>/.claysong-edit.lock`), which every program that writes the profile holds
/// while it reads, changes and writes it: the launcher, the builder, these tools. It waits a moment for another edit
/// to finish (`launcher_profile::EDIT_WAIT`), then is [`ProfileError::Locked`].
pub fn edit_lock(profile: &Path) -> Result<EditGuard> {
    launcher_profile::edit_lock(profile).map_err(|e| match e {
        launcher_profile::LockError::Busy => ProfileError::Locked(profile.join(LOCK_FILE)),
        launcher_profile::LockError::Io(e) => ProfileError::io(profile.join(LOCK_FILE), e),
    })
}

/// The profile at `dir` read, changed by `f` and written back (only when `f` changed it), all under its edit lock.
pub fn edit<T>(dir: &Path, f: impl FnOnce(&mut Profile) -> Result<T>) -> Result<T> {
    let _lock = edit_lock(dir)?;
    let mut p = Profile::read(dir)?;
    let before = p.to_text();
    let out = f(&mut p)?;
    if p.to_text() != before {
        p.write()?;
    }
    Ok(out)
}

/// The builder's profile folder, or [`ProfileError::NoProfile`].
pub fn dir_of(cx: &BuilderCx<'_>) -> Result<PathBuf> {
    cx.profile_dir.clone().ok_or(ProfileError::NoProfile)
}

// ---- profile.json

/// An object's members in the file's order, each value as its text (serde_json's own map is sorted).
struct Members(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Members {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Members;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Members, A::Error> {
                let mut out: Vec<(String, Box<RawValue>)> = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Box<RawValue>>()? {
                    if out.iter().any(|(o, _)| *o == k) {
                        return Err(serde::de::Error::custom(format!("{k:?} twice")));
                    }
                    out.push((k, v));
                }
                Ok(Members(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// The members of the JSON object `text`, no key twice.
fn members(text: &str) -> std::result::Result<Vec<(String, Box<RawValue>)>, String> {
    serde_json::from_str::<Members>(text).map(|m| m.0).map_err(|e| e.to_string())
}

/// Text this module made, as a value (JSON by construction).
fn raw(text: String) -> Box<RawValue> {
    RawValue::from_string(text).unwrap_or_default()
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// A key's value set in its place, or after the others when it is new.
fn put(members: &mut Vec<(String, Box<RawValue>)>, key: &str, value: Box<RawValue>) {
    match members.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => *v = value,
        None => members.push((key.to_owned(), value)),
    }
}

/// An object's text: its members on one line (`indent` none) or a member a line.
fn object_text(members: &[(String, Box<RawValue>)], indent: Option<&str>) -> String {
    let mut t = String::from("{");
    for (i, (k, v)) in members.iter().enumerate() {
        match indent {
            Some(pad) => {
                t.push_str(if i == 0 { "\n" } else { ",\n" });
                t.push_str(pad);
            }
            None if i > 0 => t.push_str(", "),
            None => {}
        }
        t.push_str(&json_string(k));
        t.push_str(": ");
        t.push_str(v.get());
    }
    if indent.is_some() && !members.is_empty() {
        t.push('\n');
    }
    t.push('}');
    t
}

/// Where a mod's files come from: what its entry pins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pin {
    /// A mod from a source, at a release: its files the store's, by their content hash.
    Source {
        /// The release's version.
        version: String,
        /// Its content hash ([`crate::hash`]), as the source lists it and the store keeps it.
        hash: String,
    },
    /// A mod of the player's own: a folder or an `.lsmod` in the profile's `mods/` (`"mods/<name>"`).
    Manual {
        /// Its path in the profile, with `/`.
        path: String,
    },
}

/// One entry of `"mods"`: its keys in the file's order, each value as written.
#[derive(Debug, Clone)]
pub struct Entry {
    members: Vec<(String, Box<RawValue>)>,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        object_text(&self.members, None) == object_text(&other.members, None)
    }
}

impl Eq for Entry {}

impl Entry {
    /// A new entry: its id, its pin and its switch.
    #[must_use]
    pub fn new(id: &str, pin: &Pin, on: bool) -> Self {
        let mut e = Self { members: vec![("id".into(), raw(json_string(id)))] };
        e.set_pin(pin);
        e.set_on(on);
        e
    }

    fn string(&self, key: &str) -> Option<String> {
        self.raw(key).and_then(|v| serde_json::from_str(v.get()).ok())
    }

    /// A key's value as the file has it.
    #[must_use]
    pub fn raw(&self, key: &str) -> Option<&RawValue> {
        self.members.iter().find(|(k, _)| k == key).map(|(_, v)| &**v)
    }

    /// The mod's id.
    #[must_use]
    pub fn id(&self) -> String {
        self.string("id").unwrap_or_default()
    }

    /// Whether it loads (`"on"`; none, or not `true` or `false`: on, as the launcher reads it).
    #[must_use]
    pub fn on(&self) -> bool {
        self.raw("on").and_then(|v| serde_json::from_str::<bool>(v.get()).ok()).unwrap_or(true)
    }

    /// Its switch set, in its place.
    pub fn set_on(&mut self, on: bool) {
        put(&mut self.members, "on", raw(on.to_string()));
    }

    /// Whether the player pinned it at its version (`"pinned": true`): an update leaves it where it is.
    #[must_use]
    pub fn pinned(&self) -> bool {
        self.raw("pinned").is_some_and(|v| v.get() == "true")
    }

    /// Pinned at its version, or not (the key taken out).
    pub fn set_pinned(&mut self, pinned: bool) {
        if pinned {
            put(&mut self.members, "pinned", raw("true".into()));
        } else {
            self.members.retain(|(k, _)| k != "pinned");
        }
    }

    /// What it pins: `path` (a mod of the player's own), else `version` and `hash` (a source's); `None` for an entry
    /// with neither (written by hand, or by an older launcher: it names a mod the profile does not hold).
    #[must_use]
    pub fn pin(&self) -> Option<Pin> {
        if let Some(path) = self.string("path") {
            return Some(Pin::Manual { path });
        }
        Some(Pin::Source { version: self.string("version")?, hash: self.string("hash")? })
    }

    /// Its pin set in place of the one it had (the other kind's keys taken out).
    pub fn set_pin(&mut self, pin: &Pin) {
        match pin {
            Pin::Source { version, hash } => {
                self.members.retain(|(k, _)| k != "path");
                put(&mut self.members, "version", raw(json_string(version)));
                put(&mut self.members, "hash", raw(json_string(hash)));
            }
            Pin::Manual { path } => {
                self.members.retain(|(k, _)| k != "version" && k != "hash");
                put(&mut self.members, "path", raw(json_string(path)));
            }
        }
    }

    /// `"granted"` as the file has it (the safe tier's grants the game's prompt keeps).
    #[must_use]
    pub fn granted(&self) -> Vec<String> {
        self.raw("granted").map(|g| trust::names(g.get())).unwrap_or_default()
    }

    /// Its `"granted"` set, in its place.
    pub fn set_granted(&mut self, granted: &[String]) {
        put(&mut self.members, "granted", raw(serde_json::to_string(granted).unwrap_or_else(|_| "[]".into())));
    }

    /// What an op answers of it: `{id, on}` and its pin's keys.
    #[must_use]
    pub fn summary(&self) -> serde_json::Value {
        let mut v = serde_json::json!({ "id": self.id(), "on": self.on() });
        match self.pin() {
            Some(Pin::Source { version, hash }) => {
                v["version"] = version.into();
                v["hash"] = hash.into();
            }
            Some(Pin::Manual { path }) => v["path"] = path.into(),
            None => {}
        }
        v
    }
}

/// A profile's `profile.json`: its keys in order, its `"mods"` read into entries.
#[derive(Debug, Clone)]
pub struct Profile {
    dir: PathBuf,
    members: Vec<(String, Box<RawValue>)>,
    mods: Vec<Entry>,
}

impl Profile {
    /// The profile at `dir`: its `profile.json` read (none there: a new profile, `"v": 1` alone).
    ///
    /// Read strictly: one JSON object in UTF-8 (a byte order mark before it allowed), no key twice, `"v"` 1 or none;
    /// `"mods"` (none: no mods) an array of objects, each with a string `"id"`, no id twice. A file that is not one is
    /// [`ProfileError::Unreadable`] and is never written over.
    pub fn read(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        let Some(bytes) = read_file(&path, FILE_MAX)? else {
            return Ok(Self { dir: dir.to_path_buf(), members: vec![("v".into(), raw("1".into()))], mods: vec![] });
        };
        let text = String::from_utf8(bytes).map_err(|_| ProfileError::unreadable(&path, "it is not UTF-8"))?;
        Self::parse(dir, text.strip_prefix('\u{feff}').unwrap_or(&text))
    }

    /// The profile of a `profile.json`'s text, as [`Profile::read`] reads it.
    pub fn parse(dir: &Path, text: &str) -> Result<Self> {
        let path = dir.join(FILE);
        let bad = |why: String| ProfileError::unreadable(&path, why);
        let top = members(text).map_err(|e| bad(format!("it is not one JSON object ({e})")))?;
        if let Some((_, v)) = top.iter().find(|(k, _)| k == "v") {
            match serde_json::from_str::<u64>(v.get()) {
                Ok(VERSION) => {}
                Ok(n) if n > VERSION => return Err(bad(format!("a newer profile (\"v\": {n}): update Claysong"))),
                _ => return Err(bad("\"v\" is not 1".into())),
            }
        }
        let mut mods: Vec<Entry> = Vec::new();
        if let Some((_, v)) = top.iter().find(|(k, _)| k == "mods") {
            let list: Vec<Box<RawValue>> =
                serde_json::from_str(v.get()).map_err(|_| bad("\"mods\" is not an array".into()))?;
            for item in list {
                let m = members(item.get()).map_err(|e| bad(format!("an entry of \"mods\" is not an object ({e})")))?;
                let e = Entry { members: m };
                if e.string("id").is_none_or(|id| id.is_empty()) {
                    return Err(bad("an entry of \"mods\" has no \"id\" string".into()));
                }
                let id = e.id();
                if mods.iter().any(|o| o.id() == id) {
                    return Err(bad(format!("\"mods\" lists {id} twice")));
                }
                mods.push(e);
            }
        }
        Ok(Self { dir: dir.to_path_buf(), members: top, mods })
    }

    /// Its folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Its mods, in order.
    #[must_use]
    pub fn mods(&self) -> &[Entry] {
        &self.mods
    }

    /// The entry of `id`.
    #[must_use]
    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.mods.iter().find(|e| e.id() == id)
    }

    /// The entry of `id`, to change.
    pub fn entry_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.mods.iter_mut().find(|e| e.id() == id)
    }

    /// Its mods in a new order with new switches: `order` names every mod of the profile once, each with its switch.
    /// Each entry is kept whole, only its `"on"` set. Refused: an id the profile does not have ([`ProfileError::NotFound`]),
    /// an id twice, a mod left out ([`ProfileError::Refused`]).
    pub fn reorder(&mut self, order: &[(String, bool)]) -> Result<()> {
        for (i, (id, _)) in order.iter().enumerate() {
            if self.entry(id).is_none() {
                return Err(ProfileError::NotFound(format!("{id} is not a mod of this profile")));
            }
            if order[..i].iter().any(|(o, _)| o == id) {
                return Err(ProfileError::Refused(format!("{id} is named twice")));
            }
        }
        if let Some(left) = self.mods.iter().find(|e| !order.iter().any(|(id, _)| *id == e.id())) {
            return Err(ProfileError::Refused(format!(
                "{} is left out: the list names every mod of the profile (remove takes one out)",
                left.id()
            )));
        }
        let mut old = std::mem::take(&mut self.mods);
        for (id, on) in order {
            if let Some(i) = old.iter().position(|e| e.id() == *id) {
                let mut e = old.swap_remove(i);
                e.set_on(*on);
                self.mods.push(e);
            }
        }
        Ok(())
    }

    /// A mod added at the end of the list, pinned to `pin`, with its switch. Refused when the profile has it already
    /// (an update moves its pin: [`Profile::move_pin`]), and for a [`Pin::Manual`] path out of the profile's `mods/`.
    pub fn add(&mut self, id: &str, pin: &Pin, on: bool) -> Result<()> {
        if id.is_empty() || !trust::id_ok(id) {
            return Err(ProfileError::Refused(format!("{id:?} is not a mod's id")));
        }
        if self.entry(id).is_some() {
            return Err(ProfileError::Refused(format!("{id} is in the profile already")));
        }
        if let Pin::Manual { path } = pin {
            check_manual_path(path)?;
        }
        self.mods.push(Entry::new(id, pin, on));
        Ok(())
    }

    /// A mod's pin moved (an update, a rollback), its place, switch and other keys kept; the pin it had given back.
    pub fn move_pin(&mut self, id: &str, pin: &Pin) -> Result<Option<Pin>> {
        if let Pin::Manual { path } = pin {
            check_manual_path(path)?;
        }
        let e =
            self.entry_mut(id).ok_or_else(|| ProfileError::NotFound(format!("{id} is not a mod of this profile")))?;
        let had = e.pin();
        e.set_pin(pin);
        Ok(had)
    }

    /// A mod taken out of the list; its entry given back. Its files stay (the store's are its clean-up's, a manual
    /// mod's the player's).
    pub fn remove(&mut self, id: &str) -> Result<Entry> {
        let i = self
            .mods
            .iter()
            .position(|e| e.id() == id)
            .ok_or_else(|| ProfileError::NotFound(format!("{id} is not a mod of this profile")))?;
        Ok(self.mods.remove(i))
    }

    /// What an op answers of its mods: each [`Entry::summary`], in order.
    #[must_use]
    pub fn summary(&self) -> serde_json::Value {
        self.mods.iter().map(Entry::summary).collect()
    }

    /// The file's text: a key a line, `"mods"` an entry a line, every value as it is kept.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut members = self.members.clone();
        let had_mods = members.iter().any(|(k, _)| k == "mods");
        if had_mods || !self.mods.is_empty() {
            let mut list = String::from("[");
            for (i, e) in self.mods.iter().enumerate() {
                list.push_str(if i == 0 { "\n    " } else { ",\n    " });
                list.push_str(&object_text(&e.members, None));
            }
            list.push_str(if self.mods.is_empty() { "]" } else { "\n  ]" });
            put(&mut members, "mods", raw(list));
        }
        let mut t = object_text(&members, Some("  "));
        t.push('\n');
        t
    }

    /// `profile.json` written in place, never a file moved over it (a confined game's grant names the file itself),
    /// with `profile.json.bak` holding the text while it is written (`launcher_profile::write_in_place`).
    pub fn write(&self) -> Result<()> {
        let path = self.dir.join(FILE);
        launcher_profile::write_in_place(&path, self.to_text().as_bytes()).map_err(|e| ProfileError::io(path, e))
    }
}

/// A manual mod's path: `mods/<name>`, `<name>` one plain part (no `..`, no dot folder).
pub(crate) fn check_manual_path(path: &str) -> Result<()> {
    match api::disk::rel_ok(path) {
        Ok(parts) if parts.len() == 2 && parts[0] == MODS_DIR && !parts[1].starts_with('.') => Ok(()),
        _ => Err(ProfileError::Refused(format!("{path:?} is not a mod in the profile's mods/ (mods/<name>)"))),
    }
}

// ---- a mod's files

/// A profile's mod's files, read through the mod store's readers wherever they are.
pub enum Files {
    /// A source mod's release, read through the store's record.
    Store(Box<mod_store::RecordFiles>),
    /// A manual mod's folder in the profile's `mods/` (its shipped files, [`crate::files::ships`]).
    Folder(mod_store::FolderFiles),
    /// A manual mod's `.lsmod` in the profile's `mods/`.
    Package(Box<mod_store::PackageFiles>),
}

impl std::fmt::Debug for Files {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self {
            Files::Store(_) => "Store",
            Files::Folder(_) => "Folder",
            Files::Package(_) => "Package",
        };
        f.debug_struct("Files").field("kind", &kind).field("hash", &self.files().hash()).finish()
    }
}

impl Files {
    /// The reader.
    #[must_use]
    pub fn files(&self) -> &dyn ModFiles {
        match self {
            Files::Store(r) => &**r,
            Files::Folder(r) => r,
            Files::Package(r) => &**r,
        }
    }

    /// Where a source mod's release came from (its source's URL), as the store's record says.
    #[must_use]
    pub fn source_url(&self) -> Option<&str> {
        match self {
            Files::Store(r) => Some(r.record().source.url.as_str()),
            Files::Folder(_) | Files::Package(_) => None,
        }
    }

    /// What the trust file's entry of the mod `id` held here must name in its `"from"` (`api::loader::trust::entry`),
    /// by the loader's rule (`code_mods`): a store mod's record's source and its id; a package's content. A folder's
    /// is [`trust_from`]'s (its files as the game reads them, not only those it ships).
    #[must_use]
    pub fn trust_from(&self, id: &str) -> String {
        match self {
            Files::Store(r) => code_mods::from_source(id, &r.record().source.url),
            Files::Folder(_) | Files::Package(_) => code_mods::from_content(&code_mods::InFiles(self.files())),
        }
    }

    /// Its manifest's name, `mod.toml`, an error when it has none.
    fn manifest_name(&self) -> Result<&'static str> {
        let name = manifest::file::NAME;
        if self.files().has(name) {
            Ok(name)
        } else {
            Err(ProfileError::Unreadable { path: PathBuf::from(name), why: format!("no {name}") })
        }
    }

    /// A file's bytes (a store's checked against its blob's hash).
    fn read(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        match self {
            Files::Store(r) => r.read_verified(path, max),
            other => other.files().read(path, max),
        }
        .map_err(ProfileError::Store)
    }
}

/// The builder's mod store (in its cache).
#[must_use]
pub fn store(cx: &BuilderCx<'_>) -> Store {
    Store::in_cache(&cx.cache_dir)
}

/// Where an entry's files are: a manual mod's in the profile's `mods/` (a folder or a package of its own, never a
/// symlink), a source mod's the store's release with the pinned content hash. A release the store does not hold whole
/// (a cleared cache, another hash under the version) is [`ProfileError::NotFound`]: an install fetches it again.
pub fn files_of(cx: &BuilderCx<'_>, profile: &Path, entry: &Entry) -> Result<Files> {
    let id = entry.id();
    match entry.pin() {
        Some(Pin::Manual { path }) => {
            check_manual_path(&path)?;
            let at = profile.join(&path);
            let meta = std::fs::symlink_metadata(&at)
                .map_err(|_| ProfileError::NotFound(format!("{id}: {path} is not in the profile")))?;
            if meta.is_dir() {
                Ok(Files::Folder(FolderFiles::open_with(&at, crate::files::ships).map_err(ProfileError::Store)?))
            } else if meta.is_file() {
                Ok(Files::Package(Box::new(PackageFiles::open(&at, None).map_err(ProfileError::Store)?)))
            } else {
                Err(ProfileError::Refused(format!("{id}: {path} is a symlink (a mod is a folder or a file of its own)")))
            }
        }
        Some(Pin::Source { version, hash }) => {
            let s = store(cx);
            let missing = |why: String| ProfileError::NotFound(format!("{id} {version}: {why}: install it again"));
            match s.check_pin(&id, &version, &hash).map_err(ProfileError::Store)? {
                PinState::Ready(record) => Ok(Files::Store(Box::new(
                    RecordFiles::new(record, s.blobs().clone()).map_err(ProfileError::Store)?,
                ))),
                PinState::NoRecord => Err(missing("not in the mod store".into())),
                PinState::OtherHash(r) => Err(missing(format!(
                    "the store holds it with another content hash ({}, the profile pins {hash})",
                    r.hash
                ))),
                PinState::MissingBlobs { missing: m, .. } => {
                    Err(missing(format!("{} of its files are not in the store (a cleared cache)", m.len())))
                }
            }
        }
        None => Err(ProfileError::NotFound(format!("{id}: its entry pins no release and no path"))),
    }
}

/// Every manifest the store holds (each release, its `mod.toml` read through its record), for `resolve`. A record
/// that cannot be read, or a manifest that is not one, is left out (the loader would not load it either).
#[must_use]
pub fn store_manifests(cx: &BuilderCx<'_>) -> Vec<ModManifest> {
    let s = store(cx);
    let Ok(records) = s.records() else { return Vec::new() };
    records
        .into_iter()
        .filter_map(|r| RecordFiles::new(r, s.blobs().clone()).ok())
        .filter_map(|r| manifest_of(&Files::Store(Box::new(r))).ok())
        .collect()
}

/// What the tools need to know of a mod's files to trust it.
#[derive(Debug, Clone)]
pub struct ModInfo {
    /// Its manifest.
    pub manifest: ModManifest,
    /// Its content hash ([`crate::hash`]): a store release's record's, a manual mod's as it was read now.
    pub content_hash: String,
    /// Its code files ([`code_of`]), empty for a mod without code.
    pub code: Vec<(String, Vec<u8>)>,
}

impl ModInfo {
    /// The hash its acceptance is of (`api::loader::code_hash`), `None` for a mod without code.
    #[must_use]
    pub fn code_hash(&self) -> Option<String> {
        (!self.code.is_empty()).then(|| api::loader::code_hash(&self.code))
    }
}

/// A mod's manifest, read as the game's loader reads a player's mod.
pub fn manifest_of(files: &Files) -> Result<ModManifest> {
    let name = files.manifest_name()?;
    let text = files.read(name, MANIFEST_MAX)?;
    manifest::parse_toml(&text, Reader::Player)
        .map_err(|e| ProfileError::Unreadable { path: PathBuf::from(name), why: e.to_string() })
}

/// A mod's code files, by the loader's and the builder's rule (`code_mods`), in the order of their paths' bytes: its
/// `sites.toml`, and when its manifest lists `exefs` its ExeFS patches and code modules (a package's never:
/// `code_mods::exefs_read`).
pub fn code_of(files: &Files, manifest: &ModManifest) -> Result<Vec<(String, Vec<u8>)>> {
    let place = match files {
        Files::Store(_) => code_mods::Place::Pin,
        Files::Folder(_) => code_mods::Place::Folder,
        Files::Package(_) => code_mods::Place::Package,
    };
    let exefs = code_mods::exefs_read(place) && manifest.lists(api::bindings::Permission::Exefs);
    let mut out = Vec::new();
    for f in files.files().files() {
        if api::loader::is_code_file(&f.path, exefs) {
            let max = if f.path == "sites.toml" { SITES_MAX } else { EXEFS_FILE_MAX };
            out.push((f.path.clone(), files.read(&f.path, max)?));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// A mod's manifest, content hash and code files.
pub fn inspect(files: &Files) -> Result<ModInfo> {
    let manifest = manifest_of(files)?;
    let code = code_of(files, &manifest)?;
    Ok(ModInfo { content_hash: files.files().hash().to_owned(), manifest, code })
}

// ---- trust.json

/// What the trust file's entry of `entry`'s mod must name in its `"from"` to count for the copy the profile holds
/// (`api::loader::trust::entry`, the loader's own reading: a folder's files read as the game reads them).
pub fn trust_from(cx: &BuilderCx<'_>, profile: &Path, entry: &Entry) -> Result<String> {
    let files = files_of(cx, profile, entry)?;
    Ok(match (&files, entry.pin()) {
        (Files::Folder(_), Some(Pin::Manual { path })) => {
            code_mods::from_content(&code_mods::InTree { tree: &code_mods::Fs, dir: &profile.join(path) })
        }
        _ => files.trust_from(&entry.id()),
    })
}

/// The `"from"` of the manual mod `id` of the profile at `dir` (a test's: its folder or package read as the game does).
#[cfg(test)]
pub(crate) fn from_in(dir: &Path, id: &str) -> String {
    let p = Profile::read(dir).expect("profile");
    let e = p.entry(id).expect("entry");
    let Some(Pin::Manual { path }) = e.pin() else { panic!("{id}: not a manual mod") };
    let at = dir.join(path);
    if at.is_dir() {
        code_mods::from_content(&code_mods::InTree { tree: &code_mods::Fs, dir: &at })
    } else {
        code_mods::from_content(&code_mods::InFiles(&PackageFiles::open(&at, None).expect("package")))
    }
}

/// A profile's trust file: what the player accepted (each mod's code hash, `"accepted"`) and the unsafe tier's grants
/// (`"granted"`), in api::loader::trust's format, which the game's loader reads. Each entry counts only for the copy
/// of its mod its `"from"` names ([`trust_from`]): every read and write here names it.
#[derive(Debug, Clone)]
pub struct Trust {
    path: PathBuf,
    text: Option<Vec<u8>>,
    list: ModsList,
}

impl Trust {
    /// The trust file of the profile at `dir` (none there: nothing trusted).
    pub fn read(dir: &Path) -> Result<Self> {
        let path = dir.join(TRUST_FILE);
        let text = read_file(&path, api::loader::list::LIST_MAX)?;
        let list = match &text {
            Some(t) if !t.is_empty() => {
                ModsList::parse(t).map_err(|e| ProfileError::unreadable(&path, e.to_string()))?
            }
            _ => ModsList::default(),
        };
        Ok(Self { path, text, list })
    }

    /// The code hash the player accepted for `id`'s copy `from`.
    #[must_use]
    pub fn accepted(&self, id: &str, from: &str) -> Option<String> {
        trust::entry(&self.list, id, from).and_then(|e| e.string("accepted")).flatten()
    }

    /// The unsafe tier's permissions granted to `id`'s copy `from`.
    #[must_use]
    pub fn granted(&self, id: &str, from: &str) -> Vec<String> {
        trust::entry(&self.list, id, from).and_then(|e| e.raw("granted")).map(trust::names).unwrap_or_default()
    }

    /// `key` of `id`'s copy `from` set (`"accepted"`: a code hash; `"granted"`: a JSON array of unsafe permissions),
    /// as `api::loader::trust::edit` checks and writes it (another copy's entry of the id started again).
    pub fn set(&mut self, id: &str, from: &str, key: &str, value: &str) -> Result<()> {
        let out = trust::edit(self.text.as_deref(), id, from, key, value)
            .map_err(|e| ProfileError::Refused(format!("{id}: {key}: {e}")))?;
        self.list = ModsList::parse(out.as_bytes()).map_err(|e| ProfileError::unreadable(&self.path, e.to_string()))?;
        self.text = Some(out.into_bytes());
        Ok(())
    }

    /// Everything the player accepted for `id` and granted it (its code, its unsafe permissions) forgotten: a
    /// replaced mod is asked again.
    pub fn forget(&mut self, id: &str) {
        let n = self.list.mods.len();
        self.list.mods.retain(|m| m.id != id);
        if self.list.mods.len() != n {
            self.text = Some(self.list.write_trust().into_bytes());
        }
    }

    /// Written in place (never a new file moved over it: the sandbox's read rule is on the file).
    pub fn write(&self) -> Result<()> {
        let data = self.text.as_deref().unwrap_or_default();
        // (on the disk before it says written: the file holds the player's answers)
        let written = (|| {
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(&self.path)?;
            f.write_all(data)?;
            f.set_len(data.len() as u64)?;
            f.sync_all()
        })();
        written.map_err(|e| ProfileError::io(&self.path, e))
    }
}

// ---- every profile's pins

/// One source mod a profile pins: what the store's clean-up keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePin {
    /// The profile's folder.
    pub profile: PathBuf,
    /// The mod's id.
    pub id: String,
    /// The release's version.
    pub version: String,
    /// Its content hash.
    pub hash: String,
}

/// The profiles these tools know of: the builder's (`--profile`) and the folders beside it that hold a
/// `profile.json` (a launcher keeps its profiles side by side, `<launcher data>/profiles/<id>/`).
///
/// A profile elsewhere (another launcher's, a builder's default `profile/` beside another version) is not seen: the
/// store's clean-up must be given those too, or it would take what they pin.
#[must_use]
pub fn known_profiles(cx: &BuilderCx<'_>) -> Vec<PathBuf> {
    cx.profile_dir.as_deref().map(profiles_beside).unwrap_or_default()
}

/// The profile at `dir` and the folders beside it that hold a `profile.json`: [`known_profiles`]' rule, for a caller
/// with a profile's folder and no context (the builder's storage budget).
#[must_use]
pub fn profiles_beside(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![dir.to_path_buf()];
    if let Some(parent) = dir.parent()
        && let Ok(entries) = std::fs::read_dir(parent)
    {
        let mut siblings: Vec<PathBuf> =
            entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| *p != dir && p.join(FILE).is_file()).collect();
        siblings.sort();
        out.extend(siblings);
    }
    out
}

/// Every source mod the profiles at `dirs` pin. A profile that cannot be read stops it (its pins are not known, so a
/// clean-up must not run).
pub fn source_pins(dirs: &[PathBuf]) -> Result<Vec<SourcePin>> {
    let mut out = Vec::new();
    for dir in dirs {
        let p = Profile::read(dir)?;
        for e in p.mods() {
            if let Some(Pin::Source { version, hash }) = e.pin() {
                out.push(SourcePin { profile: dir.clone(), id: e.id(), version, hash });
            }
        }
    }
    Ok(out)
}

/// A list of permission names for a person: `a, b` or `none`.
#[must_use]
pub fn names_text(names: &[String]) -> String {
    if names.is_empty() { "none".into() } else { names.join(", ") }
}

// ---- the build's code mods from the store

/// The profile's source mods that are on and that the store at `cache` does not hold whole (a cleared cache, a blob
/// gone, another content hash under the version): `(id, version, hash)`, in the profile's order. A profile that
/// cannot be read has none.
#[must_use]
pub fn missing_source_mods(cache: &Path, profile: &Path) -> Vec<(String, String, String)> {
    let Ok(p) = Profile::read(profile) else { return Vec::new() };
    let store = Store::in_cache(cache);
    p.mods()
        .iter()
        .filter(|e| e.on())
        .filter_map(|e| match e.pin() {
            Some(Pin::Source { version, hash }) => Some((e.id(), version, hash)),
            _ => None,
        })
        .filter(|(id, version, hash)| !matches!(store.check_pin(id, version, hash), Ok(PinState::Ready(_))))
        .collect()
}

/// The profile's source mods that bring ExeFS code, for the build (`build_driver::read::manifest_mods`, beside the
/// manual mods `game_files::code_mods` finds in the profile's `mods/`): each `(id, its folder, taken)`. A store
/// release is read through its record, so its code files (`mod.toml`, `sites.toml`, `exefs/`) are put in a folder of
/// their own under `<cache>/mods/code/<content hash>/` for the patch reader, once. Taken when it is on and its code is
/// accepted in the profile's trust file as it is now; a mod without the permission `exefs`, or not in the store whole
/// (a cleared cache: `mod install` fetches it again), is left out, said to `log`.
pub fn store_code_mods(cache: &Path, profile: &Path, log: &mut dyn FnMut(String)) -> Vec<(String, PathBuf, bool)> {
    let Ok(p) = Profile::read(profile) else { return Vec::new() };
    let trust = Trust::read(profile).ok();
    let store = Store::in_cache(cache);
    let mut out = Vec::new();
    for e in p.mods() {
        let Some(Pin::Source { version, hash }) = e.pin() else { continue };
        let id = e.id();
        let files = match store.check_pin(&id, &version, &hash) {
            Ok(PinState::Ready(record)) => match RecordFiles::new(record, store.blobs().clone()) {
                Ok(r) => Files::Store(Box::new(r)),
                Err(err) => {
                    log(format!("exefs: {id} {version}: not read from the mod store ({err})"));
                    continue;
                }
            },
            _ => {
                log(format!("exefs: {id} {version}: not in the mod store whole (mod install fetches it again)"));
                continue;
            }
        };
        let info = match inspect(&files) {
            Ok(info) => info,
            Err(err) => {
                log(format!("exefs: {id} {version}: its exefs patches are not applied: {err}"));
                continue;
            }
        };
        if !info.code.iter().any(|(p, _)| p.starts_with("exefs/")) {
            continue;
        }
        if !info.manifest.lists(api::bindings::Permission::Exefs) {
            log(format!(
                "exefs: {id}: its exefs patches are not applied: its mod.toml does not ask for the permission exefs"
            ));
            continue;
        }
        let code_hash = info.code_hash();
        let from = files.trust_from(&id);
        let taken = code_hash.is_some() && trust.as_ref().and_then(|t| t.accepted(&id, &from)) == code_hash;
        if !taken {
            log(format!(
                "exefs: {id}: its exefs patches are not applied: the player has not accepted its code as it is now"
            ));
        }
        let dir = cache.join("mods").join("code").join(&info.content_hash);
        if !manifest::file::has(&dir) {
            let manifest = files.manifest_name().and_then(|n| Ok((n, files.read(n, MANIFEST_MAX)?)));
            let written = manifest.and_then(|(name, m)| {
                let tmp = build_core::fsx::temporary(&dir);
                let put = |rel: &str, bytes: &[u8]| -> Result<()> {
                    let path = tmp.join(rel);
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| ProfileError::io(parent, e))?;
                    }
                    std::fs::write(&path, bytes).map_err(|e| ProfileError::io(&path, e))
                };
                put(name, &m)?;
                for (rel, bytes) in &info.code {
                    put(rel, bytes)?;
                }
                build_core::fsx::rename(&tmp, &dir).map_err(|e| ProfileError::io(&dir, e))
            });
            if let Err(err) = written {
                log(format!("exefs: {id}: its code files could not be put for the build ({err})"));
                continue;
            }
        }
        out.push((id, dir, e.on() && taken));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    const FILE_TEXT: &str = r#"{
  "v": 1,
  "name": "Ana",
  "mods": [{"id": "a/one", "version": "1.0.0", "hash": "h1", "on": true, "granted": ["storage"], "x": {"k": [1, 2]}},
           {"id": "b/two", "path": "mods/two", "on": false}],
  "game": "/g/game.nup"
}"#;

    #[test]
    fn unknown_keys_and_order_are_kept() {
        let s = Scratch::new("profile-keep");
        let p = Profile::parse(s.path(), FILE_TEXT).unwrap();
        assert_eq!(p.mods().len(), 2);
        assert_eq!(p.mods()[0].pin(), Some(Pin::Source { version: "1.0.0".into(), hash: "h1".into() }));
        assert_eq!(p.mods()[1].pin(), Some(Pin::Manual { path: "mods/two".into() }));
        assert!(!p.mods()[1].on());
        assert_eq!(p.mods()[0].granted(), ["storage"]);
        let t = p.to_text();
        assert!(t.find("\"name\"").unwrap() < t.find("\"mods\"").unwrap());
        assert!(t.find("\"mods\"").unwrap() < t.find("\"game\"").unwrap(), "{t}");
        assert!(t.contains(r#""x": {"k": [1, 2]}"#), "{t}");
        let back = Profile::parse(s.path(), &t).unwrap();
        assert_eq!(back.to_text(), t, "written again: the same");
        assert_eq!(back.mods(), p.mods());
    }

    #[test]
    fn not_a_profile() {
        let s = Scratch::new("profile-bad");
        for bad in [
            "[]",
            r#"{"v": 2}"#,
            r#"{"v": "1"}"#,
            r#"{"a": 1, "a": 2}"#,
            r#"{"mods": {}}"#,
            r#"{"mods": [1]}"#,
            r#"{"mods": [{"on": true}]}"#,
            r#"{"mods": [{"id": "a/b"}, {"id": "a/b"}]}"#,
            r#"{"mods": [{"id": "a/b", "id": "c/d"}]}"#,
        ] {
            assert!(matches!(Profile::parse(s.path(), bad), Err(ProfileError::Unreadable { .. })), "{bad}");
        }
        let p = Profile::read(s.path()).unwrap();
        assert!(p.mods().is_empty(), "no file: a new profile");
    }

    #[test]
    fn reorder_keeps_entries_and_refuses_a_changed_set() {
        let s = Scratch::new("profile-order");
        let mut p = Profile::parse(s.path(), FILE_TEXT).unwrap();
        p.reorder(&[("b/two".into(), true), ("a/one".into(), false)]).unwrap();
        assert_eq!(p.mods()[0].id(), "b/two");
        assert!(p.mods()[0].on() && !p.mods()[1].on());
        assert_eq!(p.mods()[1].granted(), ["storage"], "granted kept");
        assert!(matches!(p.reorder(&[("a/one".into(), true)]), Err(ProfileError::Refused(_))), "one left out");
        assert!(matches!(
            p.reorder(&[("a/one".into(), true), ("b/two".into(), true), ("c/new".into(), true)]),
            Err(ProfileError::NotFound(_))
        ));
        assert!(matches!(p.reorder(&[("a/one".into(), true), ("a/one".into(), true)]), Err(ProfileError::Refused(_))));
    }

    #[test]
    fn pins_are_added_moved_and_removed() {
        let s = Scratch::new("profile-pins");
        let src = Pin::Source { version: "2.0.0".into(), hash: "h2".into() };
        edit(s.path(), |p| p.add("c/three", &src, false)).unwrap();
        assert!(!s.path().join(LOCK_FILE).exists(), "the lock is let go");
        let had =
            edit(s.path(), |p| p.move_pin("c/three", &Pin::Source { version: "1.0.0".into(), hash: "h1".into() }))
                .unwrap();
        assert_eq!(had, Some(src.clone()));
        let p = Profile::read(s.path()).unwrap();
        assert_eq!(p.entry("c/three").unwrap().summary()["version"], "1.0.0");
        assert!(matches!(edit(s.path(), |p| p.add("c/three", &src, true)), Err(ProfileError::Refused(_))));
        for bad in ["../x", "mods/../x", "mods/a/b", "other/x", "mods/.hidden", "/abs"] {
            let r = edit(s.path(), |p| p.add("d/four", &Pin::Manual { path: bad.into() }, true));
            assert!(matches!(r, Err(ProfileError::Refused(_))), "{bad}");
        }
        edit(s.path(), |p| p.move_pin("c/three", &Pin::Manual { path: "mods/three".into() })).unwrap();
        let p = Profile::read(s.path()).unwrap();
        let e = p.entry("c/three").unwrap();
        assert!(e.raw("version").is_none() && e.raw("hash").is_none(), "the other kind's keys go");
        let pins = source_pins(&[s.path().to_path_buf()]).unwrap();
        assert!(pins.is_empty());
        edit(s.path(), |p| p.remove("c/three").map(|_| ())).unwrap();
        assert!(Profile::read(s.path()).unwrap().mods().is_empty());
        assert!(matches!(edit(s.path(), |p| p.remove("c/three").map(|_| ())), Err(ProfileError::NotFound(_))));
    }

    #[test]
    fn the_edit_lock_is_one_at_a_time() {
        let s = Scratch::new("profile-lock");
        let held = edit_lock(s.path()).unwrap();
        assert!(matches!(edit(s.path(), |_| Ok(())), Err(ProfileError::Locked(_))));
        assert_eq!(ProfileError::Locked(PathBuf::new()).code(), "busy");
        drop(held);
        edit(s.path(), |_| Ok(())).unwrap();
    }

    #[test]
    fn trust_is_the_loaders_format() {
        let s = Scratch::new("profile-trust");
        let hash = format!("sha256:{}", "a".repeat(64));
        let (f, other) = (format!("content:sha256:{}", "1".repeat(64)), format!("source:sha256:{}", "2".repeat(64)));
        let mut t = Trust::read(s.path()).unwrap();
        assert_eq!(t.accepted("a/b", &f), None);
        t.set("a/b", &f, "accepted", &hash).unwrap();
        t.set("a/b", &f, "granted", "[\"memory.read\"]").unwrap();
        assert!(t.set("a/b", &f, "granted", "[\"storage\"]").is_err(), "the safe tier is not the trust file's");
        t.write().unwrap();
        let back = Trust::read(s.path()).unwrap();
        assert_eq!(back.accepted("a/b", &f).as_deref(), Some(hash.as_str()));
        assert_eq!(back.granted("a/b", &f), ["memory.read"]);
        assert!(back.accepted("a/b", &other).is_none() && back.granted("a/b", &other).is_empty(), "another copy's");
        let text = std::fs::read(s.path().join(TRUST_FILE)).unwrap();
        let list = ModsList::parse(&text).unwrap();
        assert_eq!(list.entry("a/b").unwrap().string("accepted"), Some(Some(hash)));
    }

    #[test]
    fn a_manual_mods_files_and_hashes() {
        let s = Scratch::new("profile-files");
        s.write("mods/tweak/mod.toml", "id = \"me/tweak\"\nname = \"Tweak\"\nversion = \"1.0.0\"\n");
        s.write("mods/tweak/sites.toml", "x = 1\n");
        let b = crate::testing::FakeBuilder::new("profile-files");
        let e = Entry::new("me/tweak", &Pin::Manual { path: "mods/tweak".into() }, true);
        let f = b.with(|cx| files_of(cx, s.path(), &e)).unwrap();
        assert!(matches!(f, Files::Folder(_)));
        let info = inspect(&f).unwrap();
        assert_eq!(info.manifest.id, "me/tweak");
        assert_eq!(info.content_hash, crate::hash::of_dir(&s.path().join("mods/tweak")).unwrap(), "modtool's hash");
        assert_eq!(info.code_hash().unwrap(), api::loader::code_hash(&[("sites.toml".into(), b"x = 1\n".to_vec())]));
        let gone = Entry::new("me/gone", &Pin::Manual { path: "mods/gone".into() }, true);
        assert!(matches!(b.with(|cx| files_of(cx, s.path(), &gone)), Err(ProfileError::NotFound(_))));
        let src = Entry::new("me/src", &Pin::Source { version: "1.0.0".into(), hash: "h".into() }, true);
        assert!(
            matches!(b.with(|cx| files_of(cx, s.path(), &src)), Err(ProfileError::NotFound(_))),
            "not in the store"
        );
    }
}
