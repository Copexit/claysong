//! One mod's files, read the same way wherever they are: [`ModFiles`], over a store's record ([`RecordFiles`]), a
//! folder ([`FolderFiles`]: a dev mod, a manual mod's folder in the profile's `mods/`) or a package
//! ([`PackageFiles`]: a manual mod's `.lsmod` there).
//!
//! Every path asked for is checked by the archives' rules (`content::archive::check_file_name`: `/` between parts, no
//! absolute path, no `.` or `..` part, no `\`, `:`, device or short name) and must be one of the mod's files: nothing
//! outside the mod can be named.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::record::Record;
use crate::{DEPTH_MAX, Error, FILE_MAX, FILES_MAX, Result};

/// A file of a mod, as [`ModFiles::files`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModFile {
    /// Its path in the mod, `/` between parts.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
}

/// One mod's files, read-only.
pub trait ModFiles {
    /// The mod's content hash (`mods_stamp::tree_hash`): a record's, or a folder's as it was when opened.
    fn hash(&self) -> &str;

    /// Its files, in the order of their paths' bytes.
    fn files(&self) -> &[ModFile];

    /// The bytes of the file at `path` (a path of [`ModFiles::files`]), at most `max` of them.
    fn read(&self, path: &str, max: u64) -> Result<Vec<u8>>;

    /// The file on the disk that holds `path`'s bytes: a blob of the store, or the folder's file. For a reader that
    /// maps paths rather than reading (the content stage's RomFS overlay, a streamed sound). Never written to.
    fn disk_path(&self, path: &str) -> Result<PathBuf>;

    /// Whether the mod has a file at `path`.
    fn has(&self, path: &str) -> bool {
        self.files().binary_search_by(|f| f.path.as_bytes().cmp(path.as_bytes())).is_ok()
    }
}

/// `path` checked as a mod's file's path: its case-folded key (two files must not share one), or why it is refused.
pub(crate) fn check(path: &str) -> Result<String> {
    content::archive::check_file_name(path).map_err(|e| Error::Path { path: path.to_owned(), why: e.to_string() })
}

/// The index of `path` among `files` (sorted by bytes), or the error a reader gives.
fn find(files: &[ModFile], path: &str) -> Result<usize> {
    check(path)?;
    files
        .binary_search_by(|f| f.path.as_bytes().cmp(path.as_bytes()))
        .map_err(|_| Error::Path { path: path.to_owned(), why: "the mod has no such file".into() })
}

/// A version in the store, read through its record.
#[derive(Debug, Clone)]
pub struct RecordFiles {
    record: Record,
    blobs: blobstore::Blobs,
    files: Vec<ModFile>,
    blob_of: HashMap<String, usize>,
}

impl RecordFiles {
    /// The files of `record`, whose blobs are in `blobs`.
    pub fn new(record: Record, blobs: blobstore::Blobs) -> Result<RecordFiles> {
        let mut order: Vec<usize> = (0..record.files.len()).collect();
        order.sort_unstable_by(|&a, &b| record.files[a].path.as_bytes().cmp(record.files[b].path.as_bytes()));
        let mut files = Vec::with_capacity(order.len());
        let mut blob_of = HashMap::with_capacity(order.len());
        for i in order {
            let f = &record.files[i];
            check(&f.path)?;
            if blob_of.insert(f.path.clone(), i).is_some() {
                return Err(Error::Duplicate(f.path.clone()));
            }
            files.push(ModFile { path: f.path.clone(), size: f.size });
        }
        Ok(RecordFiles { record, blobs, files, blob_of })
    }

    /// The record.
    #[must_use]
    pub fn record(&self) -> &Record {
        &self.record
    }

    fn blob(&self, path: &str) -> Result<&str> {
        find(&self.files, path)?;
        let i = self
            .blob_of
            .get(path)
            .copied()
            .ok_or_else(|| Error::Path { path: path.to_owned(), why: "the mod has no such file".into() })?;
        Ok(&self.record.files[i].blob)
    }

    /// The file at `path` read and hashed again: refused when its blob is damaged.
    pub fn read_verified(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        Ok(self.blobs.read(self.blob(path)?, max, true)?)
    }

    /// Every file's blob hashed again: the paths whose blob is missing or damaged.
    #[must_use]
    pub fn verify(&self) -> Vec<String> {
        self.files.iter().filter(|f| self.read_verified(&f.path, FILE_MAX).is_err()).map(|f| f.path.clone()).collect()
    }
}

impl ModFiles for RecordFiles {
    fn hash(&self) -> &str {
        &self.record.hash
    }

    fn files(&self) -> &[ModFile] {
        &self.files
    }

    fn read(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        Ok(self.blobs.read(self.blob(path)?, max, false)?)
    }

    fn disk_path(&self, path: &str) -> Result<PathBuf> {
        let blob = self.blob(path)?;
        self.blobs.path(blob).ok_or_else(|| Error::Path { path: path.to_owned(), why: "a damaged record".into() })
    }
}

/// A mod in a folder, read in place: listed and hashed when opened.
#[derive(Debug, Clone)]
pub struct FolderFiles {
    root: PathBuf,
    hash: String,
    files: Vec<ModFile>,
}

impl FolderFiles {
    /// Every plain file under `root` (a symlink or a special file anywhere refuses the folder). Its content hash is
    /// taken now; a file changed later is read as it is then, under the hash of now.
    pub fn open(root: &Path) -> Result<FolderFiles> {
        FolderFiles::open_with(root, |_| true)
    }

    /// The files under `root` whose path `keep` takes (a folder whose path it refuses is not walked, so that
    /// `node_modules` and `.git` cost nothing): a dev mod's shipped files with modtool's `files::ships`.
    pub fn open_with(root: &Path, keep: impl Fn(&str) -> bool) -> Result<FolderFiles> {
        let mut rels = Vec::new();
        walk(root, "", 0, &keep, &mut rels)?;
        rels.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        let mut keys = std::collections::BTreeSet::new();
        let mut files = Vec::with_capacity(rels.len());
        let mut digests = Vec::with_capacity(rels.len());
        for rel in rels {
            if !keys.insert(check(&rel)?) {
                return Err(Error::Duplicate(rel));
            }
            let (digest, size) = hash_file(&root.join(&rel))?;
            digests.push(digest);
            files.push(ModFile { path: rel, size });
        }
        if files.is_empty() {
            return Err(Error::Shape(format!("{}: no files", root.display())));
        }
        let hash = mods_stamp::tree_hash_of_digests(
            files.iter().map(|f| f.path.as_str()).zip(digests.iter().map(String::as_str)),
        );
        Ok(FolderFiles { root: root.to_path_buf(), hash, files })
    }

    /// The folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `path`'s file, checked again to be no symlink at any part below the folder (the folder may have changed since it
    /// was opened).
    fn file(&self, path: &str) -> Result<PathBuf> {
        find(&self.files, path)?;
        let mut p = self.root.clone();
        for part in path.split('/') {
            p.push(part);
            let m = std::fs::symlink_metadata(&p).map_err(|e| Error::io(&p, e))?;
            if m.file_type().is_symlink() {
                return Err(Error::Path { path: path.to_owned(), why: "a symlink".into() });
            }
        }
        Ok(p)
    }
}

impl ModFiles for FolderFiles {
    fn hash(&self) -> &str {
        &self.hash
    }

    fn files(&self) -> &[ModFile] {
        &self.files
    }

    fn read(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        let p = self.file(path)?;
        let f = std::fs::File::open(&p).map_err(|e| Error::io(&p, e))?;
        let mut data = Vec::new();
        f.take(max.saturating_add(1)).read_to_end(&mut data).map_err(|e| Error::io(&p, e))?;
        if data.len() as u64 > max {
            return Err(Error::Blob(blobstore::Error::TooLarge { max }));
        }
        Ok(data)
    }

    fn disk_path(&self, path: &str) -> Result<PathBuf> {
        self.file(path)
    }
}

/// A mod in an `.lsmod` (or an emulator mod's `.zip`), read from the package: checked whole and hashed when opened.
/// Its files are not on the disk until a reader needs a path ([`ModFiles::disk_path`]): then the package is unpacked
/// once into the cache given (`content::archive`'s, keyed by the package's SHA-256).
pub struct PackageFiles {
    path: PathBuf,
    archive: content::archive::Archive,
    hash: String,
    files: Vec<ModFile>,
    entry: Vec<usize>,
    unpack_cache: Option<PathBuf>,
    unpacked: std::sync::OnceLock<PathBuf>,
}

impl std::fmt::Debug for PackageFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackageFiles").field("path", &self.path).field("hash", &self.hash).finish_non_exhaustive()
    }
}

impl PackageFiles {
    /// The package at `path`; `unpack_cache` is where [`ModFiles::disk_path`] unpacks it (`None`: it cannot).
    pub fn open(path: &Path, unpack_cache: Option<PathBuf>) -> Result<PackageFiles> {
        let archive = content::archive::Archive::open(path, None)?;
        let max = usize::try_from(FILE_MAX).unwrap_or(usize::MAX);
        let mut each = Vec::new();
        for i in 0..archive.count() {
            if archive.is_folder(i) {
                continue;
            }
            let Some(name) = archive.name(i) else { continue };
            check(name)?;
            let data = archive.read(i, max)?;
            each.push((name.to_owned(), data.len() as u64, content::archive::sha256_hex(&data), i));
        }
        if each.is_empty() {
            return Err(Error::Shape(format!("{}: no files", path.display())));
        }
        each.sort_unstable_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let hash = mods_stamp::tree_hash_of_digests(each.iter().map(|e| (e.0.as_str(), e.2.as_str())));
        let files = each.iter().map(|e| ModFile { path: e.0.clone(), size: e.1 }).collect();
        let entry = each.iter().map(|e| e.3).collect();
        Ok(PackageFiles {
            path: path.to_path_buf(),
            archive,
            hash,
            files,
            entry,
            unpack_cache,
            unpacked: std::sync::OnceLock::new(),
        })
    }

    /// The package's file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl ModFiles for PackageFiles {
    fn hash(&self) -> &str {
        &self.hash
    }

    fn files(&self) -> &[ModFile] {
        &self.files
    }

    fn read(&self, path: &str, max: u64) -> Result<Vec<u8>> {
        let i = find(&self.files, path)?;
        if self.files[i].size > max {
            return Err(Error::Blob(blobstore::Error::TooLarge { max }));
        }
        Ok(self.archive.read(self.entry[i], usize::try_from(max).unwrap_or(usize::MAX))?)
    }

    fn disk_path(&self, path: &str) -> Result<PathBuf> {
        find(&self.files, path)?;
        let dir = match self.unpacked.get() {
            Some(d) => d.clone(),
            None => {
                let cache = self.unpack_cache.as_deref().ok_or_else(|| Error::Path {
                    path: path.to_owned(),
                    why: "a package's file, and no folder to unpack it into".into(),
                })?;
                std::fs::create_dir_all(cache).map_err(|e| Error::io(cache, e))?;
                let d = self.archive.unpack(cache)?;
                self.unpacked.get_or_init(|| d).clone()
            }
        };
        Ok(path.split('/').fold(dir, |p, part| p.join(part)))
    }
}

/// A file's SHA-256 (hex) and size, read in parts.
fn hash_file(path: &Path) -> Result<(String, u64)> {
    let mut f = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    use content::archive::Digest as _;
    let mut h = content::archive::Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut size = 0u64;
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::io(path, e)),
        };
        size = size.saturating_add(n as u64);
        if size > FILE_MAX {
            return Err(Error::Shape(format!("{}: more than {FILE_MAX} bytes", path.display())));
        }
        h.update(&buf[..n]);
    }
    Ok((format!("{:x}", h.finalize()), size))
}

fn walk(dir: &Path, rel: &str, depth: usize, keep: &dyn Fn(&str) -> bool, out: &mut Vec<String>) -> Result<()> {
    if depth > DEPTH_MAX {
        return Err(Error::Shape(format!("{}: folders deeper than {DEPTH_MAX}", dir.display())));
    }
    for entry in std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let path = entry.path();
        let name = entry.file_name().into_string().map_err(|n| Error::Path {
            path: format!("{rel}/{}", n.display()),
            why: "a name that is not Unicode".into(),
        })?;
        let sub = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        if !keep(&sub) {
            continue;
        }
        let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
        if kind.is_dir() {
            walk(&path, &sub, depth + 1, keep, out)?;
        } else if kind.is_file() {
            if out.len() >= FILES_MAX {
                return Err(Error::Shape(format!("{}: more than {FILES_MAX} files", dir.display())));
            }
            out.push(sub);
        } else {
            return Err(Error::Path { path: sub, why: "a symlink or a special file (a mod has plain files)".into() });
        }
    }
    Ok(())
}
