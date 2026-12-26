//! A version's record: `versions/<id>/<version>.json`, what the store knows of one installed version.

use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// The record format's version (`"v"`).
pub(crate) const VERSION: u32 = 1;

/// The most bytes a record file may have (50 000 files' lines fit well within it).
const RECORD_MAX: u64 = 64 << 20;

/// One installed version of a mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The format's version: 1.
    pub v: u32,
    /// The mod's id.
    pub id: String,
    /// Its version.
    pub version: String,
    /// Its content hash: `mods_stamp::tree_hash` over its files' paths and bytes, the trust hash, a release's
    /// `sha256`.
    pub hash: String,
    /// Where it came from: what a fetch again by its hash asks.
    pub source: Source,
    /// Its files, in the order of their paths' bytes.
    pub files: Vec<FileRef>,
    /// When it was installed (seconds since 1970, UTC).
    pub installed_at: u64,
    /// When a profile last used it (an install, a play, a collection that found it pinned): the collection's grace
    /// period counts from it.
    pub last_used: u64,
    /// Kept by the collection though no profile uses it (the player's pin).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
}

/// One file of a version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    /// Its path in the mod, `/` between parts.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its blob: the SHA-256 of its bytes.
    pub blob: String,
}

/// Where a version came from: the source the player added, and the release in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// The source's URL, as the player added it.
    pub url: String,
    /// `"repo"` or `"mod"` (a single mod's source).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The git commit the files were taken from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitRef>,
    /// The release file's URL the files were taken from (an `.lsmod`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// Anything else the installer keeps (kept as it is).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A git release: the repository, the commit, the mod's folder in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRef {
    /// The repository's URL.
    pub url: String,
    /// The full commit hash.
    pub commit: String,
    /// The mod's folder in the repository (`""`: its root).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
}

impl Record {
    /// The record in the file at `path`.
    pub(crate) fn read(path: &Path) -> Result<Record> {
        use std::io::Read as _;
        let f = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
        let mut text = Vec::new();
        f.take(RECORD_MAX + 1).read_to_end(&mut text).map_err(|e| Error::io(path, e))?;
        if text.len() as u64 > RECORD_MAX {
            return Err(Error::Record { path: path.to_path_buf(), why: format!("more than {RECORD_MAX} bytes") });
        }
        let r: Record = serde_json::from_slice(&text)
            .map_err(|e| Error::Record { path: path.to_path_buf(), why: e.to_string() })?;
        if r.v != VERSION {
            return Err(Error::Record {
                path: path.to_path_buf(),
                why: format!("format {} (this store reads 1)", r.v),
            });
        }
        if !blobstore::hash_ok(&r.hash) || r.files.iter().any(|f| !blobstore::hash_ok(&f.blob)) {
            return Err(Error::Record { path: path.to_path_buf(), why: "a hash that is not SHA-256 hex".into() });
        }
        Ok(r)
    }

    /// The bytes of all its files.
    #[must_use]
    pub fn size(&self) -> u64 {
        self.files.iter().fold(0u64, |n, f| n.saturating_add(f.size))
    }
}

/// `t` as whole seconds since 1970 (0 before it).
#[must_use]
pub fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Seconds since 1970 as RFC 3339 in UTC (`2026-11-24T10:00:00Z`).
#[must_use]
pub fn rfc3339(secs: u64) -> String {
    let days = secs / 86_400;
    let rest = secs % 86_400;
    // (days to a civil date: Howard Hinnant's days_from_civil, run backwards)
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_795_521_600), "2026-11-24T12:00:00Z");
    }
}
