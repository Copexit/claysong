//! Which of a launcher profile's mods bring code of their own (the unsafe tier: docs/modding/unsafe.md), and which
//! files that code is: one rule for the builder (what it builds, its `mod_sites.txt` and its mods' stamp) and the game
//! (what its Mods tab holds for a build, and its own stamp), so the two never disagree about a mod.
//!
//! A profile's mods are found in three places, by one walk and one list read:
//!
//! - **folders** under the profile's `mods/` ([`walk`]): a folder with a `mod.toml` is a manifest mod; one of the
//!   emulators' layout (`romfs`, `exefs`, `cheats`, or a patch set in `exefs_patches/`) is not;
//! - **packages** there (`.lsmod`, a `.zip` with `mod.toml` at its root), read whole from the file (never from the
//!   unpacked copy in `modcache/`, which the game may write);
//! - **pins**: `profile.json`'s entries with a `"version"` and a `"hash"` and no `"path"` ([`pin_wanted`]), read in
//!   place from the builder's mod store through their records ([`pin_dir`]), for an id no folder or package has.
//!
//! Two copies of one id: the first found stays, but a folder replaces a package ([`replaces`]).
//!
//! A mod's code ([`code_files`]): its `sites.toml`, and, for a folder in `mods/` whose `mod.toml` asks for `exefs`,
//! the patch files (`.ips`, `.pchtxt`) and code modules (`subsdk0`..`subsdk9`) directly in its `exefs/` (a pin's too:
//! the build puts them in a folder of their own for its patcher). A package's code is its `sites.toml` alone
//! ([`exefs_read`]). Its hash
//! ([`code_hash`]) is what the player's acceptance keeps.
//!
//! The builder reads all of it with [`find`] (the real files, the archive reader and the mod store); the game reads the
//! same places through its own disk (`api::disk`, confined) with [`walk`], [`code_files`] and the rules here.

use std::path::{Path, PathBuf};

use mod_store::ModFiles;
use sha2::{Digest, Sha256};

#[doc(hidden)]
pub mod testkit;

/// How deep below the mods folder the walk looks for a mod.
pub const FIND_DEPTH: usize = 4;
/// A mod's own hook sites, at its root.
pub const SITES: &str = "sites.toml";
/// The most bytes of a `sites.toml` read (a larger one is not).
pub const SITES_MAX: u64 = 1 << 20;
/// The most bytes of one ExeFS patch file or code module read.
pub const CODE_FILE_MAX: u64 = 64 << 20;
/// The most bytes of a `mod.toml` read.
pub const MANIFEST_MAX: u64 = 1 << 20;
/// The permission a manifest mod's `exefs/` patches and modules need.
pub const EXEFS: &str = "exefs";
/// The code modules a mod's `exefs/` may hold.
pub const MODULE_NAMES: [&str; 10] =
    ["subsdk0", "subsdk1", "subsdk2", "subsdk3", "subsdk4", "subsdk5", "subsdk6", "subsdk7", "subsdk8", "subsdk9"];
/// The environment switch naming the mod store's folder (`<cache>/mods`) that the builder gives the game.
pub const STORE_SWITCH: &str = "CLAYSONG_MOD_STORE";
/// The folder of the store's virtual pins under the store: never a real one (the store's are `blobs/` and `versions/`).
const PINS: &str = "@pin";

/// What a path is (a symlink is neither a file nor a folder: never followed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A plain file.
    File,
    /// A folder.
    Dir,
    /// Anything else: a connection, a device.
    Other,
}

/// The files the walk reads: the builder's real ones ([`Fs`]), the game's disk.
pub trait Tree {
    /// What `path` is, a symlink not followed; `None` when there is nothing.
    fn kind(&self, path: &Path) -> Option<Kind>;
    /// A folder's entries (name, kind), in any order; empty when it cannot be read.
    fn list(&self, dir: &Path) -> Vec<(String, Kind)>;
    /// The file at `rel` (`/` between parts) under `root`, no part a symlink, at most `max` bytes; `None` when it cannot
    /// be read or is larger.
    fn read_inside(&self, root: &Path, rel: &str, max: u64) -> Option<Vec<u8>>;
}

/// The real files, as the builder reads them.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fs;

impl Tree for Fs {
    fn kind(&self, path: &Path) -> Option<Kind> {
        let m = std::fs::symlink_metadata(path).ok()?;
        Some(if m.file_type().is_symlink() {
            Kind::Other
        } else if m.is_dir() {
            Kind::Dir
        } else if m.is_file() {
            Kind::File
        } else {
            Kind::Other
        })
    }

    fn list(&self, dir: &Path) -> Vec<(String, Kind)> {
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        rd.flatten()
            .filter_map(|e| {
                let kind = match e.file_type() {
                    Ok(t) if t.is_symlink() => Kind::Other,
                    Ok(t) if t.is_dir() => Kind::Dir,
                    Ok(t) if t.is_file() => Kind::File,
                    _ => Kind::Other,
                };
                Some((e.file_name().into_string().ok()?, kind))
            })
            .collect()
    }

    fn read_inside(&self, root: &Path, rel: &str, max: u64) -> Option<Vec<u8>> {
        let mut at = root.to_path_buf();
        for part in rel.split('/') {
            if part.is_empty() || part == "." || part == ".." || part.contains('\\') {
                return None;
            }
            at.push(part);
            if std::fs::symlink_metadata(&at).ok()?.file_type().is_symlink() {
                return None;
            }
        }
        if std::fs::metadata(&at).ok()?.len() > max {
            return None;
        }
        std::fs::read(&at).ok()
    }
}

/// A patch file's name: `.ips` or `.pchtxt`, in any case.
#[must_use]
pub fn patch_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    (l.len() > 4 && l.ends_with(".ips")) || (l.len() > 7 && l.ends_with(".pchtxt"))
}

/// A package's name: `.lsmod`, or `.zip` (a mod's when it holds `mod.toml` at its root), in any case.
#[must_use]
pub fn package_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    (l.len() > 6 && l.ends_with(".lsmod")) || (l.len() > 4 && l.ends_with(".zip"))
}

/// What the walk found at a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// A mod's folder: with a manifest (`mod.toml`), or of the emulators' layout (which folders it has).
    Folder {
        /// It has a `mod.toml`.
        manifest: bool,
        /// A `romfs` folder.
        romfs: bool,
        /// An `exefs` folder.
        exefs: bool,
        /// A `cheats` folder.
        cheats: bool,
        /// A patch set: a folder in `exefs_patches` holding patch files, none of the above.
        patch_set: bool,
    },
    /// A package file (`.lsmod`, `.zip`).
    Package,
    /// A folder or package switched off by its name (it starts with `-` or `_`).
    Off,
}

/// One place the walk found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    /// Its path from the walk's root, `/` between.
    pub rel: String,
    /// Its path.
    pub path: PathBuf,
    /// What it is.
    pub what: What,
}

/// The mods under `dir` (`rel` its path from the mods folder, `depth` its depth: 0 for the mods folder, which is never
/// a mod itself), in the order of the names' bytes: a folder that is a mod ([`What::Folder`]) is not looked into;
/// folders are walked down to [`FIND_DEPTH`]; names starting with `.` are left out unsaid, those with `-` or `_`
/// are [`What::Off`].
#[must_use]
pub fn walk(tree: &dyn Tree, dir: &Path, rel: &str, depth: usize) -> Vec<Spot> {
    let mut out = Vec::new();
    walk_into(tree, dir, rel, depth, &mut out);
    out
}

fn walk_into(tree: &dyn Tree, dir: &Path, rel: &str, depth: usize, out: &mut Vec<Spot>) {
    let is_dir = |name: &str| tree.kind(&dir.join(name)) == Some(Kind::Dir);
    let manifest = depth > 0 && tree.kind(&dir.join(mod_manifest::NAME)) == Some(Kind::File);
    let (romfs, exefs, cheats) = (is_dir("romfs"), is_dir("exefs"), is_dir("cheats"));
    let patch_set = depth > 0 && !romfs && !exefs && !cheats && !manifest && is_patch_set(tree, dir);
    if depth > 0 && (manifest || romfs || exefs || cheats || patch_set) {
        let what = What::Folder { manifest, romfs, exefs, cheats, patch_set };
        out.push(Spot { rel: rel.to_owned(), path: dir.to_path_buf(), what });
        return;
    }
    if depth >= FIND_DEPTH {
        return;
    }
    let mut entries = tree.list(dir);
    entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    for (name, kind) in entries {
        if name.starts_with('.') {
            continue;
        }
        let folder = kind == Kind::Dir;
        if !folder && !(kind == Kind::File && package_name(&name)) {
            continue;
        }
        let sub = dir.join(&name);
        let sub_rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
        if name.starts_with(['-', '_']) {
            out.push(Spot { rel: sub_rel, path: sub, what: What::Off });
        } else if folder {
            walk_into(tree, &sub, &sub_rel, depth + 1, out);
        } else {
            out.push(Spot { rel: sub_rel, path: sub, what: What::Package });
        }
    }
}

/// A folder in an `exefs_patches` folder (any case) holding `.ips` or `.pchtxt` files: Atmosphere's patch sets.
fn is_patch_set(tree: &dyn Tree, dir: &Path) -> bool {
    let parent = dir.parent().and_then(Path::file_name).and_then(|n| n.to_str());
    parent.is_some_and(|p| p.eq_ignore_ascii_case("exefs_patches"))
        && tree.list(dir).iter().any(|(n, k)| *k == Kind::File && patch_name(n))
}

/// Whether a folder at `rel` (from the mods folder) may be the mod `id`: one directly in the mods folder may hold any
/// id; one deeper sits at `<owner>/<name>` of its id. A package may hold any id.
#[must_use]
pub fn folder_matches(rel: &str, id: &str) -> bool {
    if !rel.contains('/') {
        return true;
    }
    rel.len() >= id.len()
        && rel.ends_with(id)
        && (rel.len() == id.len() || rel.as_bytes()[rel.len() - id.len() - 1] == b'/')
}

/// Where a mod's copy is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A folder in the profile's `mods/`.
    Folder,
    /// A package file there.
    Package,
    /// A pin read from the mod store.
    Pin,
}

/// Of two copies of one id found in the walk's order, whether the `later` one replaces the `kept` one: a folder
/// replaces a package; otherwise the first stays. (A pin is looked at only for an id no copy has.)
#[must_use]
pub fn replaces(kept: Place, later: Place) -> bool {
    kept == Place::Package && later == Place::Folder
}

/// Whether a mod's ExeFS patches and code modules are its code at `place`, when its manifest asks for `exefs`: a
/// folder's and a pin's, never a package's.
#[must_use]
pub fn exefs_read(place: Place) -> bool {
    place != Place::Package
}

/// One mod's files, by path in the mod (`/` between parts).
pub trait ModRead {
    /// What `rel` is.
    fn kind(&self, rel: &str) -> Option<Kind>;
    /// The entries of the folder `rel`, in any order.
    fn list(&self, rel: &str) -> Vec<(String, Kind)>;
    /// The file `rel`, at most `max` bytes.
    fn read(&self, rel: &str, max: u64) -> Option<Vec<u8>>;
}

/// A mod in a folder of a [`Tree`].
pub struct InTree<'a> {
    /// The files.
    pub tree: &'a dyn Tree,
    /// The mod's folder.
    pub dir: &'a Path,
}

impl ModRead for InTree<'_> {
    fn kind(&self, rel: &str) -> Option<Kind> {
        self.tree.kind(&self.dir.join(rel))
    }

    fn list(&self, rel: &str) -> Vec<(String, Kind)> {
        self.tree.list(&self.dir.join(rel))
    }

    fn read(&self, rel: &str, max: u64) -> Option<Vec<u8>> {
        self.tree.read_inside(self.dir, rel, max)
    }
}

/// A mod read through the mod store's view of it (a package, a store record).
pub struct InFiles<'a>(pub &'a dyn ModFiles);

impl ModRead for InFiles<'_> {
    fn kind(&self, rel: &str) -> Option<Kind> {
        if self.0.has(rel) {
            return Some(Kind::File);
        }
        let dir = format!("{rel}/");
        self.0.files().iter().any(|f| f.path.starts_with(&dir)).then_some(Kind::Dir)
    }

    fn list(&self, rel: &str) -> Vec<(String, Kind)> {
        let dir = format!("{rel}/");
        let mut out: Vec<(String, Kind)> = Vec::new();
        for f in self.0.files() {
            let Some(rest) = f.path.strip_prefix(&dir) else { continue };
            let entry = match rest.split_once('/') {
                Some((d, _)) => (d.to_owned(), Kind::Dir),
                None => (rest.to_owned(), Kind::File),
            };
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
        out
    }

    fn read(&self, rel: &str, max: u64) -> Option<Vec<u8>> {
        self.0.read(rel, max).ok()
    }
}

/// A mod's code files (name in the mod, bytes), in the order of the names' bytes: its `sites.toml`, and when `exefs`
/// (its manifest asks for `exefs` and [`exefs_read`] of its place) the patch files and code modules directly in its
/// `exefs/`. A file that cannot be read is left out, so the hash differs from any the player accepted.
#[must_use]
pub fn code_files(m: &dyn ModRead, exefs: bool) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    if m.kind(SITES) == Some(Kind::File)
        && let Some(b) = m.read(SITES, SITES_MAX)
    {
        out.push((SITES.to_owned(), b));
    }
    if exefs {
        let mut names: Vec<String> = m
            .list("exefs")
            .into_iter()
            .filter(|(n, k)| *k == Kind::File && (patch_name(n) || MODULE_NAMES.contains(&n.as_str())))
            .map(|(n, _)| n)
            .collect();
        names.sort();
        for name in names {
            let rel = format!("exefs/{name}");
            if let Some(b) = m.read(&rel, CODE_FILE_MAX) {
                out.push((rel, b));
            }
        }
    }
    out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    out
}

/// Whether the file at `rel` in a mod is one of its code files by [`code_files`]' rule (for a reader with a file
/// list).
#[must_use]
pub fn is_code_file(rel: &str, exefs: bool) -> bool {
    rel == SITES
        || (exefs
            && rel
                .strip_prefix("exefs/")
                .is_some_and(|n| !n.contains('/') && (patch_name(n) || MODULE_NAMES.contains(&n))))
}

/// The hash of a mod's code files (from [`code_files`]), the one its acceptance keeps: with its `sites.toml` alone,
/// `sha256:` and the hex of that file's SHA-256; else of the SHA-256 over each file as its name's bytes, a 0 byte, its
/// size (8 bytes, little-endian) and its bytes.
#[must_use]
pub fn code_hash(files: &[(String, Vec<u8>)]) -> String {
    let mut h = Sha256::new();
    match files {
        [(name, bytes)] if name == SITES => h.update(bytes),
        _ => {
            for (name, bytes) in files {
                h.update(name.as_bytes());
                h.update([0]);
                h.update((bytes.len() as u64).to_le_bytes());
                h.update(bytes);
            }
        }
    }
    let d = h.finalize();
    let mut s = String::with_capacity(7 + 64);
    s.push_str("sha256:");
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// The trust file's key that binds an entry to the copy of the mod the player said yes to ([`from_source`],
/// [`from_content`]): an entry whose `"from"` is not the loaded copy's, or that has none, counts for nothing.
pub const FROM: &str = "from";
/// The folder of a mod's scripts, part of what [`from_content`] binds.
pub const SCRIPTS: &str = "src";
/// The most script files [`from_content`] reads (more: the rest left out, so the value differs).
const SCRIPTS_MAX: usize = 4096;
/// How deep below [`SCRIPTS`] [`from_content`] looks.
const SCRIPTS_DEPTH: usize = 16;

fn sha_hex(h: Sha256) -> String {
    let d = h.finalize();
    let mut s = String::with_capacity(64);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// The `"from"` of a mod from the mod store: its store record's source (`source`, the record's source URL) and its id,
/// `source:sha256:` and the hex of the SHA-256 of the source's bytes, a 0 byte, and the id's.
#[must_use]
pub fn from_source(id: &str, source: &str) -> String {
    let mut h = Sha256::new();
    h.update(source.as_bytes());
    h.update([0]);
    h.update(id.as_bytes());
    format!("source:sha256:{}", sha_hex(h))
}

/// The `"from"` of a mod a player added by hand (a folder or a package): bound to its content, its `mod.toml`, its
/// `sites.toml`, its scripts (every file under [`SCRIPTS`], and its manifest's `entry` when that is elsewhere):
/// `content:sha256:` and the hex of the SHA-256 over each file, in the order of the names' bytes, as its name's bytes,
/// a 0 byte, its size (8 bytes, little-endian) and its bytes. Editing any of them makes another value: the player is
/// asked again. Its other files (art, RomFS) are not part of it.
#[must_use]
pub fn from_content(m: &dyn ModRead) -> String {
    let mut names: Vec<String> = Vec::new();
    for top in [mod_manifest::NAME, SITES] {
        if m.kind(top) == Some(Kind::File) {
            names.push(top.to_owned());
        }
    }
    let mut dirs = vec![(SCRIPTS.to_owned(), 0usize)];
    while let Some((dir, depth)) = dirs.pop() {
        if m.kind(&dir) != Some(Kind::Dir) {
            continue;
        }
        for (n, k) in m.list(&dir) {
            let rel = format!("{dir}/{n}");
            match k {
                Kind::File if names.len() < SCRIPTS_MAX => names.push(rel),
                Kind::Dir if depth + 1 < SCRIPTS_DEPTH => dirs.push((rel, depth + 1)),
                _ => {}
            }
        }
    }
    let entry =
        m.read(mod_manifest::NAME, MANIFEST_MAX - 1).and_then(|t| mod_manifest::to_value(&t).ok()).and_then(|v| {
            v.get("entry").and_then(serde_json::Value::as_str).map(|e| e.trim_start_matches("./").to_owned())
        });
    if let Some(e) = entry
        && !names.contains(&e)
        && m.kind(&e) == Some(Kind::File)
    {
        names.push(e);
    }
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    names.dedup();
    let mut h = Sha256::new();
    for name in &names {
        // (a file that cannot be read counts as empty and missing: the value differs from the readable copy's)
        let bytes = m.read(name, CODE_FILE_MAX).unwrap_or_default();
        h.update(name.as_bytes());
        h.update([0]);
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(&bytes);
    }
    format!("content:sha256:{}", sha_hex(h))
}

/// The folder a profile's pin of `id` at `version` with content hash `hash` is read at under the store `store`
/// (`<store>/@pin/<id hex>/<version hex>/<hash>`): the game's disk lays the record over it; no real folder.
#[must_use]
pub fn pin_dir(store: &Path, id: &str, version: &str, hash: &str) -> PathBuf {
    store.join(PINS).join(hex(id)).join(hex(version)).join(hash.to_ascii_lowercase())
}

/// Whether `path` is a pin's folder, or in one, under the store `store`.
#[must_use]
pub fn is_pin(store: &Path, path: &Path) -> bool {
    path.starts_with(store.join(PINS))
}

/// A pin: id, version, content hash.
pub type Pin = (String, String, String);

/// The pin `path` names under `store` (id, version, hash) and the rest of the path's parts, if it is in one.
#[must_use]
pub fn pin_of<'p>(store: &Path, path: &'p Path) -> Option<(Pin, Vec<&'p str>)> {
    let rest = path.strip_prefix(store.join(PINS)).ok()?;
    let parts: Vec<&str> = rest.iter().map(|p| p.to_str().unwrap_or("\u{0}")).collect();
    match parts.as_slice() {
        [id, version, hash, more @ ..] => Some(((unhex(id)?, unhex(version)?, (*hash).to_owned()), more.to_vec())),
        _ => None,
    }
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<String> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Option<Vec<u8>> =
        (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
    String::from_utf8(bytes?).ok()
}

/// A `profile.json` entry's pin, (version, hash), when it is one: a `"version"` and a `"hash"`, both non-empty
/// strings, and no `"path"` (a manual mod's).
#[must_use]
pub fn pin_wanted(has_path: bool, version: Option<&str>, hash: Option<&str>) -> Option<(String, String)> {
    match (has_path, version, hash) {
        (false, Some(v), Some(h)) if !v.is_empty() && !h.is_empty() => Some((v.to_owned(), h.to_owned())),
        _ => None,
    }
}

/// Whether `id` is a mod's id: `owner/name`, each 1 to 64 of `a-z` and `0-9` with one of `-`, `_`, `.` between them.
#[must_use]
pub fn id_valid(id: &str) -> bool {
    let part = |p: &str| {
        let b = p.as_bytes();
        let alnum = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        !b.is_empty()
            && b.len() <= 64
            && alnum(&b[0])
            && alnum(&b[b.len() - 1])
            && b.iter().all(|c| alnum(c) || matches!(c, b'-' | b'_' | b'.'))
            && !b.windows(2).any(|w| !alnum(&w[0]) && !alnum(&w[1]))
    };
    matches!(id.split_once('/'), Some((o, n)) if part(o) && part(n))
}

/// (id, permissions) of a `mod.toml`'s text, `None` when it is not one with a valid id.
#[must_use]
pub fn manifest_of(text: &[u8]) -> Option<(String, Vec<String>)> {
    let doc = mod_manifest::to_value(text).ok()?;
    let id = doc.get("id")?.as_str().filter(|i| id_valid(i))?.to_owned();
    let permissions = doc
        .get("permissions")
        .and_then(serde_json::Value::as_array)
        .map(|a| a.iter().filter_map(|p| p.as_str().map(String::from)).collect())
        .unwrap_or_default();
    Some((id, permissions))
}

/// A manifest mod with code or not, as [`find`] found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeMod {
    /// Its id.
    pub id: String,
    /// Where it is from the mods folder (a pin's: its id).
    pub rel: String,
    /// What holds it.
    pub place: Place,
    /// Its folder, package file or pin's folder ([`pin_dir`]).
    pub path: PathBuf,
    /// Its `permissions`.
    pub permissions: Vec<String>,
    /// Its code files ([`code_files`]), empty for none.
    pub files: Vec<(String, Vec<u8>)>,
    /// What the trust file's entry of it must say in its `"from"` ([`from_source`] of a pin, [`from_content`] of a
    /// folder or a package).
    pub from: String,
}

impl CodeMod {
    /// Its code files' names.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.files.iter().map(|(n, _)| n.clone()).collect()
    }
}

/// Every manifest mod of the profile at `profile` as the game finds it ([`walk`] of its `mods/`, its packages, then
/// the pins of its `profile.json` from the store at `store`), copies of one id merged ([`replaces`]), each with its
/// code files. A copy whose manifest cannot be read, or sits where its id does not say, is left out (the game holds
/// it with why and builds nothing of it).
#[must_use]
pub fn find(profile: &Path, store: Option<&Path>) -> Vec<CodeMod> {
    let layout = profile_mods::Layout::new(profile);
    let root = profile_mods::mods(&layout);
    let mut out: Vec<CodeMod> = Vec::new();
    let add = |m: CodeMod, out: &mut Vec<CodeMod>| match out.iter().position(|o| o.id == m.id) {
        None => out.push(m),
        Some(k) if replaces(out[k].place, m.place) => out[k] = m,
        Some(_) => {}
    };
    if Fs.kind(&root) == Some(Kind::Dir) {
        for s in walk(&Fs, &root, "", 0) {
            match s.what {
                What::Folder { manifest: true, .. } => {
                    let Some(text) = Fs.read_inside(&s.path, mod_manifest::NAME, MANIFEST_MAX - 1) else { continue };
                    let Some((id, permissions)) = manifest_of(&text).filter(|(id, _)| folder_matches(&s.rel, id))
                    else {
                        continue;
                    };
                    let exefs = exefs_read(Place::Folder) && permissions.iter().any(|p| p == EXEFS);
                    let files = code_files(&InTree { tree: &Fs, dir: &s.path }, exefs);
                    let from = from_content(&InTree { tree: &Fs, dir: &s.path });
                    add(
                        CodeMod { id, rel: s.rel, place: Place::Folder, path: s.path, permissions, files, from },
                        &mut out,
                    );
                }
                What::Package => {
                    let Ok(p) = mod_store::PackageFiles::open(&s.path, None) else { continue };
                    let Some((id, permissions)) =
                        p.read(mod_manifest::NAME, MANIFEST_MAX - 1).ok().and_then(|t| manifest_of(&t))
                    else {
                        continue;
                    };
                    let files = code_files(&InFiles(&p), false);
                    let from = from_content(&InFiles(&p));
                    add(
                        CodeMod { id, rel: s.rel, place: Place::Package, path: s.path, permissions, files, from },
                        &mut out,
                    );
                }
                What::Folder { .. } | What::Off => {}
            }
        }
    }
    let Some(store_dir) = store else { return out };
    let Ok(list) = profile_mods::read(&layout.file()) else { return out };
    let store = mod_store::Store::at(store_dir);
    let string = |e: &profile_mods::ModEntry, k: &str| {
        e.extra.iter().find(|(n, _)| n == k).and_then(|(_, v)| serde_json::from_str::<String>(v).ok())
    };
    for e in profile_mods::ProfileMods::mods(&list) {
        let has_path = e.extra.iter().any(|(n, _)| n == "path");
        let Some((version, hash)) =
            pin_wanted(has_path, string(&e, "version").as_deref(), string(&e, "hash").as_deref())
        else {
            continue;
        };
        if out.iter().any(|m| m.id == e.id) {
            continue;
        }
        let Ok(mod_store::PinState::Ready(_)) = store.check_pin(&e.id, &version, &hash) else { continue };
        let Some(files) = store.open(&e.id, &version).ok().filter(|f| f.hash() == hash) else { continue };
        let Some((id, permissions)) =
            files.read(mod_manifest::NAME, MANIFEST_MAX - 1).ok().and_then(|t| manifest_of(&t))
        else {
            continue;
        };
        if id != e.id {
            continue;
        }
        let exefs = exefs_read(Place::Pin) && permissions.iter().any(|p| p == EXEFS);
        let code = code_files(&InFiles(&files), exefs);
        let path = pin_dir(store_dir, &id, &version, &hash);
        let from = from_source(&id, &files.record().source.url);
        out.push(CodeMod { rel: id.clone(), id, place: Place::Pin, path, permissions, files: code, from });
    }
    out
}

#[cfg(test)]
mod tests;
