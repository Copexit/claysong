//! Files kept once by their content: a blob is a file's bytes stored at `<blobs>/<h[..2]>/<h>`, `h` the SHA-256 of
//! the bytes in lower-case hex. The mod store keeps every mod's files this way (`game/crates/mod-store`), so a file
//! two versions or two mods share is on the disk once.
//!
//! - **Put** ([`Blobs::put`], [`Blobs::put_reader`], [`Blobs::put_file`]): the bytes are written to a temporary file
//!   of this call's own beside the blobs (`build_core::fsx::temporary`), hashed while they are written, flushed,
//!   checked against the hash the caller expects when it gives one, then renamed to their place
//!   (`build_core::fsx::rename`). A blob is whole or not there; one already there is not written again.
//! - **Never changed:** a blob's name is its content. Nothing writes a blob in place; it is only made or removed.
//! - **Read** ([`Blobs::read`]): with a size cap; the bytes are hashed again only when the caller asks (`verify`),
//!   as a damaged disk is rare and the record that names the blob was written by the same store.
//! - **Collection** is the caller's: it marks the blobs its records name and removes the rest ([`Blobs::list`],
//!   [`Blobs::remove`]). A temporary file left by a stopped put goes with [`Blobs::sweep_temporaries`].

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::Digest as _;

/// Why a blob could not be put or read.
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
    /// The bytes are not those of the hash expected.
    #[error("the bytes' SHA-256 is {got}, not {want}")]
    Mismatch {
        /// The hash expected.
        want: String,
        /// The bytes' hash.
        got: String,
    },
    /// More bytes than the cap.
    #[error("more than {max} bytes")]
    TooLarge {
        /// The cap.
        max: u64,
    },
    /// Not a SHA-256 in lower-case hex.
    #[error("not a SHA-256 in lower-case hex: {0:?}")]
    BadHash(String),
    /// No such blob.
    #[error("no blob {0}")]
    Missing(String),
}

impl Error {
    fn io(path: &Path, source: std::io::Error) -> Error {
        Error::Io { path: path.to_path_buf(), source }
    }
}

/// A blob store's result.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What [`Blobs::put`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Put {
    /// The bytes' SHA-256, lower-case hex: the blob's name.
    pub hash: String,
    /// Their size.
    pub size: u64,
    /// Whether this put wrote it (`false`: it was there).
    pub new: bool,
}

/// A blob as [`Blobs::list`] finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    /// Its hash.
    pub hash: String,
    /// Its size.
    pub size: u64,
    /// When it was written (a fresh blob may be one a put has not recorded yet: a collection leaves it).
    pub modified: SystemTime,
}

/// The SHA-256 of `bytes`, lower-case hex.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    build_core::key::to_hex(&sha2::Sha256::digest(bytes))
}

/// Whether `h` is a SHA-256 in lower-case hex (a blob's name).
#[must_use]
pub fn hash_ok(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A blob store: the folder its blobs are in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blobs {
    root: PathBuf,
}

/// The name temporary files are made from (`fsx::temporary` adds this process's and this call's own suffix).
const INCOMING: &str = "incoming";

impl Blobs {
    /// The store at `root` (`<store>/blobs`); made when a blob is first put.
    pub fn at(root: impl Into<PathBuf>) -> Blobs {
        Blobs { root: root.into() }
    }

    /// The store's folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where the blob `hash` is (there or not), or `None` when `hash` is not a blob's name.
    #[must_use]
    pub fn path(&self, hash: &str) -> Option<PathBuf> {
        hash_ok(hash).then(|| self.root.join(&hash[..2]).join(hash))
    }

    /// Whether the blob `hash` is there.
    #[must_use]
    pub fn has(&self, hash: &str) -> bool {
        self.path(hash).is_some_and(|p| p.is_file())
    }

    /// The blob's size, when it is there.
    #[must_use]
    pub fn size(&self, hash: &str) -> Option<u64> {
        let p = self.path(hash)?;
        fs::symlink_metadata(p).ok().filter(fs::Metadata::is_file).map(|m| m.len())
    }

    /// `bytes` put as a blob.
    pub fn put(&self, bytes: &[u8]) -> Result<Put> {
        self.put_reader(bytes, u64::MAX, None)
    }

    /// The file at `path` put as a blob.
    pub fn put_file(&self, path: &Path) -> Result<Put> {
        let f = fs::File::open(path).map_err(|e| Error::io(path, e))?;
        self.put_reader(f, u64::MAX, None)
    }

    /// What `from` reads put as a blob: at most `max` bytes (more: [`Error::TooLarge`], nothing put), and when
    /// `expected` is given, only if they hash to it ([`Error::Mismatch`], nothing put).
    pub fn put_reader(&self, mut from: impl Read, max: u64, expected: Option<&str>) -> Result<Put> {
        if let Some(want) = expected.filter(|w| !hash_ok(w)) {
            return Err(Error::BadHash(want.to_owned()));
        }
        fs::create_dir_all(&self.root).map_err(|e| Error::io(&self.root, e))?;
        let tmp = build_core::fsx::temporary(&self.root.join(INCOMING));
        let written = (|| -> Result<(String, u64)> {
            // (create_new: a name of this call's own, never a symlink someone left at it followed)
            let mut f =
                fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| Error::io(&tmp, e))?;
            let mut h = sha2::Sha256::new();
            let mut buf = vec![0u8; 1 << 16];
            let mut size = 0u64;
            loop {
                let n = match from.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(Error::io(&tmp, e)),
                };
                size = size.saturating_add(n as u64);
                if size > max {
                    return Err(Error::TooLarge { max });
                }
                h.update(&buf[..n]);
                f.write_all(&buf[..n]).map_err(|e| Error::io(&tmp, e))?;
            }
            f.sync_all().map_err(|e| Error::io(&tmp, e))?;
            Ok((build_core::key::to_hex(&h.finalize()), size))
        })();
        let (hash, size) = match written {
            Ok(w) => w,
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        };
        if let Some(want) = expected.filter(|w| *w != hash) {
            let _ = fs::remove_file(&tmp);
            return Err(Error::Mismatch { want: want.to_owned(), got: hash });
        }
        let to = self.root.join(&hash[..2]).join(&hash);
        if to.is_file() {
            let _ = fs::remove_file(&tmp);
            // (its date made new, so a collection running now takes it for fresh and leaves it until its record is
            // written; its bytes are not touched)
            let _ = fs::OpenOptions::new().write(true).open(&to).and_then(|f| f.set_modified(SystemTime::now()));
            return Ok(Put { hash, size, new: false });
        }
        let placed = to
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| build_core::fsx::rename(&tmp, &to))
            .map_err(|e| Error::io(&to, e));
        if let Err(e) = placed {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(Put { hash, size, new: true })
    }

    /// The blob's bytes, at most `max` of them ([`Error::TooLarge`]); with `verify`, hashed again and refused when
    /// they are not the blob's ([`Error::Mismatch`]: a damaged disk).
    pub fn read(&self, hash: &str, max: u64, verify: bool) -> Result<Vec<u8>> {
        let path = self.path(hash).ok_or_else(|| Error::BadHash(hash.to_owned()))?;
        let f = match fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Error::Missing(hash.to_owned())),
            Err(e) => return Err(Error::io(&path, e)),
        };
        let mut data = Vec::new();
        f.take(max.saturating_add(1)).read_to_end(&mut data).map_err(|e| Error::io(&path, e))?;
        if data.len() as u64 > max {
            return Err(Error::TooLarge { max });
        }
        if verify {
            let got = sha256_hex(&data);
            if got != hash {
                return Err(Error::Mismatch { want: hash.to_owned(), got });
            }
        }
        Ok(data)
    }

    /// The blob removed: the bytes freed (0: it was not there).
    pub fn remove(&self, hash: &str) -> Result<u64> {
        let path = self.path(hash).ok_or_else(|| Error::BadHash(hash.to_owned()))?;
        let size = match fs::symlink_metadata(&path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(Error::io(&path, e)),
        };
        match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::io(&path, e)),
            _ => {}
        }
        if let Some(dir) = path.parent() {
            // (the two-digit folder goes when it is empty; another put may have just made it: that is fine)
            let _ = fs::remove_dir(dir);
        }
        Ok(size)
    }

    /// Every blob there, in the order of their hashes. Anything else in the folders (a temporary file, a stray
    /// name) is not listed.
    pub fn list(&self) -> Result<Vec<Listed>> {
        let mut out = Vec::new();
        let top = match fs::read_dir(&self.root) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(Error::io(&self.root, e)),
        };
        for d in top {
            let d = d.map_err(|e| Error::io(&self.root, e))?;
            let Some(prefix) = d.file_name().to_str().map(str::to_owned) else { continue };
            if prefix.len() != 2 || !d.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let dir = d.path();
            for f in fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
                let f = f.map_err(|e| Error::io(&dir, e))?;
                let Some(hash) = f.file_name().to_str().map(str::to_owned) else { continue };
                if !hash_ok(&hash) || !hash.starts_with(&prefix) {
                    continue;
                }
                let m = f.metadata().map_err(|e| Error::io(&f.path(), e))?;
                if m.is_file() {
                    out.push(Listed { hash, size: m.len(), modified: m.modified().unwrap_or(SystemTime::UNIX_EPOCH) });
                }
            }
        }
        out.sort_unstable_by(|a, b| a.hash.cmp(&b.hash));
        Ok(out)
    }

    /// Temporary files of puts that stopped (older than `age` at `now`) removed: how many.
    pub fn sweep_temporaries(&self, age: Duration, now: SystemTime) -> usize {
        let Ok(entries) = fs::read_dir(&self.root) else { return 0 };
        entries
            .flatten()
            .filter(|e| {
                e.file_name().to_str().is_some_and(|n| n.starts_with(INCOMING) && n.ends_with(".tmp"))
                    && e.metadata().is_ok_and(|m| {
                        m.is_file() && m.modified().is_ok_and(|t| now.duration_since(t).is_ok_and(|d| d >= age))
                    })
            })
            .filter(|e| fs::remove_file(e.path()).is_ok())
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        // (under the target folder, on the disk: the system's temporary folder may be memory)
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/tmp"));
        let d = base.join(format!("blobstore-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn put_once_read_back_and_remove() {
        let d = scratch("put");
        let b = Blobs::at(d.join("blobs"));
        let p = b.put(b"hello").unwrap();
        assert_eq!(p.hash, sha256_hex(b"hello"));
        assert!(p.new);
        assert_eq!(b.path(&p.hash).unwrap(), d.join("blobs").join(&p.hash[..2]).join(&p.hash));
        assert!(!b.put(b"hello").unwrap().new, "stored once");
        assert_eq!(b.read(&p.hash, 5, true).unwrap(), b"hello");
        assert!(matches!(b.read(&p.hash, 4, false), Err(Error::TooLarge { max: 4 })));
        assert_eq!(b.list().unwrap().len(), 1);
        assert_eq!(b.remove(&p.hash).unwrap(), 5);
        assert!(!b.has(&p.hash));
        assert!(matches!(b.read(&p.hash, 5, false), Err(Error::Missing(_))));
        assert_eq!(b.remove(&p.hash).unwrap(), 0);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn an_expected_hash_or_a_cap_missed_puts_nothing() {
        let d = scratch("expect");
        let b = Blobs::at(d.join("blobs"));
        let other = sha256_hex(b"other");
        assert!(matches!(b.put_reader(&b"bytes"[..], 100, Some(&other)), Err(Error::Mismatch { .. })));
        assert!(matches!(b.put_reader(&b"bytes"[..], 3, None), Err(Error::TooLarge { max: 3 })));
        assert!(matches!(b.put_reader(&b"bytes"[..], 3, Some("x")), Err(Error::BadHash(_))));
        assert!(b.list().unwrap().is_empty());
        let left: Vec<_> = fs::read_dir(d.join("blobs")).unwrap().flatten().collect();
        assert!(left.is_empty(), "no temporary file stays: {left:?}");
        assert!(b.path("../x").is_none());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn verify_finds_a_damaged_blob_and_temporaries_are_swept() {
        let d = scratch("verify");
        let b = Blobs::at(d.join("blobs"));
        let p = b.put(b"good").unwrap();
        fs::write(b.path(&p.hash).unwrap(), b"bad!").unwrap();
        assert!(b.read(&p.hash, 10, false).is_ok());
        assert!(matches!(b.read(&p.hash, 10, true), Err(Error::Mismatch { .. })));
        fs::write(d.join("blobs").join("incoming.1-2.tmp"), b"half").unwrap();
        let later = SystemTime::now() + Duration::from_secs(7200);
        assert_eq!(b.sweep_temporaries(Duration::from_secs(3600), SystemTime::now()), 0);
        assert_eq!(b.sweep_temporaries(Duration::from_secs(3600), later), 1);
        let _ = fs::remove_dir_all(d);
    }
}
