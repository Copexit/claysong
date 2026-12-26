//! The mod store: every version of a source's mod that is installed, kept once by content in the builder's cache, and
//! one way to read a mod's files whether it is in the store or in a folder.
//!
//! **Layout** (`<cache>/mods/`, [`Store::in_cache`]; docs/dev/reference/mod-store.md):
//!
//! - `blobs/<h[..2]>/<h>`: each file's bytes, named by their SHA-256 ([`blobstore`]), stored once across versions and
//!   mods, written whole (a temporary file renamed) and never changed;
//! - `versions/<id>/<version>.json`: one [`Record`] per installed version: its source, its content hash, each file's
//!   path, size and blob, when it was installed and last used. `<id>` and `<version>` are made safe names
//!   ([`safe_name`]).
//!
//! There are no hard links and no unpacked folders: every reader goes through the record ([`RecordFiles`]). The cache
//! may be cleared: a version whose record or blobs are missing is fetched again by its hash from its source
//! ([`Store::check_pin`] says what is missing).
//!
//! **Manual mods** (a folder or an `.lsmod` the player put in the profile's `mods/`) are not in the store: they are
//! the player's data, read where they are ([`FolderFiles`], [`PackageFiles`]), hashed when loaded, never collected.
//!
//! **The content hash** of a version is the trust hash: `mods_stamp::tree_hash` over each file's path and bytes, the
//! hash a repo's release names as `sha256` (modtool's `hash::of_files`).

mod files;
mod gc;
mod record;

use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub use blobstore::Blobs;
pub use files::{FolderFiles, ModFile, ModFiles, PackageFiles, RecordFiles};
pub use gc::{GRACE, GcReport, Ref, Removed};
pub use record::{FileRef, GitRef, Record, Source, rfc3339, unix_secs};

/// The most files one mod may have.
pub const FILES_MAX: usize = 50_000;
/// The deepest folder a mod's folder is walked into.
pub const DEPTH_MAX: usize = 32;
/// The largest file a mod may have (an archive's entry's own limit).
pub const FILE_MAX: u64 = content::archive::MAX_ENTRY;

/// Why the store could not do something.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file or folder could not be read or written.
    #[error("{}: {source}", path.display())]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// The system's error.
        #[source]
        source: std::io::Error,
    },
    /// A blob could not be put or read.
    #[error(transparent)]
    Blob(#[from] blobstore::Error),
    /// A path a mod's file may not have (the archives' rules), or that it does not have.
    #[error("{path}: {why}")]
    Path {
        /// The path asked for.
        path: String,
        /// Why it is refused.
        why: String,
    },
    /// Two files whose paths differ only by case, or the same path twice.
    #[error("two files named {0} (paths may not differ only by case)")]
    Duplicate(String),
    /// An id or version the store cannot keep (empty, or a control character).
    #[error("not a mod id or version the store keeps: {0:?}")]
    BadName(String),
    /// The files' content hash is not the one expected: nothing was recorded.
    #[error("the files' content hash is {got}, not {want}")]
    HashMismatch {
        /// The hash expected (a release's `sha256`).
        want: String,
        /// The files' hash.
        got: String,
    },
    /// No such version in the store.
    #[error("{0} is not in the store")]
    NotFound(String),
    /// A record that is not one.
    #[error("{}: a damaged record: {why}", path.display())]
    Record {
        /// The record's file.
        path: PathBuf,
        /// What is wrong.
        why: String,
    },
    /// A mod with no files, or more than [`FILES_MAX`], or folders deeper than [`DEPTH_MAX`].
    #[error("{0}")]
    Shape(String),
    /// A package that could not be read.
    #[error(transparent)]
    Package(#[from] content::archive::ArchiveError),
}

impl Error {
    pub(crate) fn io(path: impl AsRef<Path>, source: std::io::Error) -> Error {
        Error::Io { path: path.as_ref().to_path_buf(), source }
    }

    /// The short code a front end reports (mod-ops.md's errors: `hash_mismatch`, `not_found`, else `failed`).
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Error::HashMismatch { .. } | Error::Blob(blobstore::Error::Mismatch { .. }) => "hash_mismatch",
            Error::NotFound(_) | Error::Blob(blobstore::Error::Missing(_)) => "not_found",
            _ => "failed",
        }
    }
}

/// The store's result.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A file given to [`Store::put`]: its path in the mod (`/` between parts) and where its bytes are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    /// Its path in the mod.
    pub path: String,
    /// Its bytes.
    pub data: Data,
}

/// Where an [`Input`]'s bytes are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    /// In memory (a fetch, a package's entry).
    Bytes(Vec<u8>),
    /// A file on the disk (a git checkout's, a folder's), read as it is put.
    File(PathBuf),
}

/// What [`Store::put`] records: the version and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    /// The mod's id.
    pub id: String,
    /// Its version.
    pub version: String,
    /// Where it came from.
    pub source: Source,
    /// The content hash it must have (a release's `sha256`): another is refused and nothing is recorded.
    pub expected: Option<String>,
}

/// What [`Store::check_pin`] found for a profile's pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinState {
    /// The version is there, whole: it may be read.
    Ready(Record),
    /// No record of that version: fetch it whole.
    NoRecord,
    /// A record of that version with another content hash (its source re-released it): fetch the pinned one.
    OtherHash(Record),
    /// The record is there, these files' blobs are not (a cleared or damaged cache): fetch the version again.
    MissingBlobs {
        /// The record.
        record: Record,
        /// The files whose blobs are missing.
        missing: Vec<FileRef>,
    },
}

/// The name an id or a version has as a folder or a file: each byte other than `a`-`z`, `0`-`9`, `.`, `_` and `-`
/// written `%XX`, a leading or trailing `.` too (so no name is `.`, `..` or ends with a dot on Windows), and upper
/// case escaped (so two names never differ only by case on a disk that folds it). A name longer than 120 bytes is
/// `~` and its SHA-256 instead (the record inside holds the real id). Refused: empty, or with a control character.
pub fn safe_name(s: &str) -> Result<String> {
    if s.is_empty() || s.bytes().any(|c| c < 0x20 || c == 0x7f) {
        return Err(Error::BadName(s.to_owned()));
    }
    let last = s.len() - 1;
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.bytes().enumerate() {
        let plain = c.is_ascii_lowercase()
            || c.is_ascii_digit()
            || c == b'_'
            || c == b'-'
            || (c == b'.' && i != 0 && i != last);
        if plain {
            out.push(char::from(c));
        } else {
            out.push_str(&format!("%{c:02x}"));
        }
    }
    if out.len() > 120 {
        return Ok(format!("~{}", blobstore::sha256_hex(s.as_bytes())));
    }
    Ok(out)
}

/// The mod store at a folder.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
    blobs: Blobs,
}

impl Store {
    /// The store at `root` (made as it is first written).
    pub fn at(root: impl Into<PathBuf>) -> Store {
        let root = root.into();
        let blobs = Blobs::at(root.join("blobs"));
        Store { root, blobs }
    }

    /// The store in the builder's cache folder: `<cache>/mods`.
    pub fn in_cache(cache_dir: &Path) -> Store {
        Store::at(cache_dir.join("mods"))
    }

    /// The store's folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Its blobs.
    #[must_use]
    pub fn blobs(&self) -> &Blobs {
        &self.blobs
    }

    fn versions_dir(&self) -> PathBuf {
        self.root.join("versions")
    }

    /// The record file of `id` at `version` (there or not).
    pub fn record_path(&self, id: &str, version: &str) -> Result<PathBuf> {
        Ok(self.versions_dir().join(safe_name(id)?).join(format!("{}.json", safe_name(version)?)))
    }

    /// The record of `id` at `version`, `None` when there is none.
    pub fn record(&self, id: &str, version: &str) -> Result<Option<Record>> {
        let path = self.record_path(id, version)?;
        match Record::read(&path) {
            Ok(r) if r.id == id && r.version == version => Ok(Some(r)),
            Ok(_) => Err(Error::Record { path, why: "it names another mod or version".into() }),
            Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Every version of `id` in the store, the earliest installed first.
    pub fn versions(&self, id: &str) -> Result<Vec<Record>> {
        let dir = self.versions_dir().join(safe_name(id)?);
        let mut out: Vec<Record> =
            read_records(&dir)?.into_iter().filter_map(|(_, r)| r.ok()).filter(|r| r.id == id).collect();
        out.sort_by(|a, b| (a.installed_at, &a.version).cmp(&(b.installed_at, &b.version)));
        Ok(out)
    }

    /// Every record in the store with its file, a damaged one as its error.
    pub(crate) fn all_records(&self) -> Result<Vec<(PathBuf, Result<Record>)>> {
        let mut out = Vec::new();
        let dir = self.versions_dir();
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(Error::io(&dir, e)),
        };
        for e in entries {
            let e = e.map_err(|x| Error::io(&dir, x))?;
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                out.extend(read_records(&e.path())?);
            }
        }
        Ok(out)
    }

    /// Every record in the store, by id then the earliest installed first (damaged ones left out).
    pub fn records(&self) -> Result<Vec<Record>> {
        let mut out: Vec<Record> = self.all_records()?.into_iter().filter_map(|(_, r)| r.ok()).collect();
        out.sort_by(|a, b| (&a.id, a.installed_at, &a.version).cmp(&(&b.id, b.installed_at, &b.version)));
        Ok(out)
    }

    /// A mod's files put in the store: each file's blob, then its record (written last, so a record is only ever
    /// over blobs that are there). With `meta.expected`, files whose content hash is another are refused
    /// ([`Error::HashMismatch`]): no record is written (blobs already put stay for the collection). A version
    /// already recorded is recorded again (its install time kept when its hash is the same).
    pub fn put(&self, meta: &Meta, inputs: Vec<Input>, now: SystemTime) -> Result<Record> {
        safe_name(&meta.id)?;
        safe_name(&meta.version)?;
        if inputs.is_empty() {
            return Err(Error::Shape(format!("{} {}: no files", meta.id, meta.version)));
        }
        if inputs.len() > FILES_MAX {
            return Err(Error::Shape(format!("{} {}: more than {FILES_MAX} files", meta.id, meta.version)));
        }
        let mut keys = std::collections::BTreeSet::new();
        for f in &inputs {
            let key = files::check(&f.path)?;
            if !keys.insert(key) {
                return Err(Error::Duplicate(f.path.clone()));
            }
        }
        let mut refs = Vec::with_capacity(inputs.len());
        for f in inputs {
            let put = match &f.data {
                Data::Bytes(b) => self.blobs.put_reader(b.as_slice(), FILE_MAX, None)?,
                Data::File(p) => {
                    let file = std::fs::File::open(p).map_err(|e| Error::io(p, e))?;
                    self.blobs.put_reader(file, FILE_MAX, None)?
                }
            };
            refs.push(FileRef { path: f.path, size: put.size, blob: put.hash });
        }
        refs.sort_unstable_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
        let hash = mods_stamp::tree_hash_of_digests(refs.iter().map(|r| (r.path.as_str(), r.blob.as_str())));
        if let Some(want) = meta.expected.as_deref().filter(|w| *w != hash) {
            return Err(Error::HashMismatch { want: want.to_owned(), got: hash });
        }
        let now = unix_secs(now);
        let installed_at = match self.record(&meta.id, &meta.version) {
            Ok(Some(old)) if old.hash == hash => old.installed_at,
            _ => now,
        };
        let record = Record {
            v: record::VERSION,
            id: meta.id.clone(),
            version: meta.version.clone(),
            hash,
            source: meta.source.clone(),
            files: refs,
            installed_at,
            last_used: now,
            keep: false,
        };
        self.write(&record)?;
        Ok(record)
    }

    /// An opened `.lsmod`'s files put in the store ([`Store::put`]); its folders are left out (a record holds
    /// files).
    pub fn put_package(&self, meta: &Meta, package: &content::archive::Archive, now: SystemTime) -> Result<Record> {
        let max = usize::try_from(FILE_MAX).unwrap_or(usize::MAX);
        let mut files = Vec::with_capacity(package.count());
        for i in 0..package.count() {
            if package.is_folder(i) {
                continue;
            }
            let Some(name) = package.name(i) else { continue };
            files.push(Input { path: name.to_owned(), data: Data::Bytes(package.read(i, max)?) });
        }
        self.put(meta, files, now)
    }

    /// The record written (whole: a temporary file renamed over it).
    pub(crate) fn write(&self, record: &Record) -> Result<()> {
        let path = self.record_path(&record.id, &record.version)?;
        let text = serde_json::to_string_pretty(record)
            .map_err(|e| Error::Record { path: path.clone(), why: e.to_string() })?;
        build_core::fsx::write_atomic(&path, format!("{text}\n").as_bytes()).map_err(|e| match e {
            build_core::Error::Io { path, source } => Error::Io { path, source },
            other => Error::io(&path, std::io::Error::other(other.to_string())),
        })
    }

    /// The record of `id` at `version` removed (its blobs stay for the collection): whether there was one.
    pub fn remove(&self, id: &str, version: &str) -> Result<bool> {
        let path = self.record_path(id, version)?;
        match std::fs::remove_file(&path) {
            Ok(()) => {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::remove_dir(dir);
                }
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(Error::io(&path, e)),
        }
    }

    /// The version's last use set to `now` (a play, an install into a profile): the collection's grace period
    /// counts from it.
    pub fn touch(&self, id: &str, version: &str, now: SystemTime) -> Result<Record> {
        self.change(id, version, |r| r.last_used = unix_secs(now))
    }

    /// Whether the collection keeps the version though no profile uses it (the player's pin).
    pub fn set_keep(&self, id: &str, version: &str, keep: bool) -> Result<Record> {
        self.change(id, version, |r| r.keep = keep)
    }

    fn change(&self, id: &str, version: &str, f: impl FnOnce(&mut Record)) -> Result<Record> {
        let mut r = self.record(id, version)?.ok_or_else(|| Error::NotFound(format!("{id} {version}")))?;
        f(&mut r);
        self.write(&r)?;
        Ok(r)
    }

    /// What the store has for a profile's pin of `id` at `version` with content hash `hash`: whether it can be
    /// read, or what must be fetched again.
    pub fn check_pin(&self, id: &str, version: &str, hash: &str) -> Result<PinState> {
        let Some(record) = self.record(id, version)? else { return Ok(PinState::NoRecord) };
        if record.hash != hash {
            return Ok(PinState::OtherHash(record));
        }
        let missing: Vec<FileRef> = record.files.iter().filter(|f| !self.blobs.has(&f.blob)).cloned().collect();
        Ok(if missing.is_empty() { PinState::Ready(record) } else { PinState::MissingBlobs { record, missing } })
    }

    /// The files of `id` at `version`, read through its record.
    pub fn open(&self, id: &str, version: &str) -> Result<RecordFiles> {
        let record = self.record(id, version)?.ok_or_else(|| Error::NotFound(format!("{id} {version}")))?;
        RecordFiles::new(record, self.blobs.clone())
    }
}

/// The records in one id's folder.
fn read_records(dir: &Path) -> Result<Vec<(PathBuf, Result<Record>)>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(dir, e)),
    };
    let mut out = Vec::new();
    for e in entries {
        let e = e.map_err(|x| Error::io(dir, x))?;
        let p = e.path();
        if p.extension().is_some_and(|x| x == "json") && e.file_type().is_ok_and(|t| t.is_file()) {
            let r = Record::read(&p);
            out.push((p, r));
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod testing;

#[cfg(test)]
mod tests;
