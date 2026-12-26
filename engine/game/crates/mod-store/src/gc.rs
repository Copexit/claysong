//! The collection (`store_gc`): versions no profile uses removed, then blobs no record names.
//!
//! The caller (modtool, which reads every profile) gives the versions profiles pin ([`Ref`]); this crate knows no
//! profile format. A version is kept when:
//!
//! - a profile pins it (by id and version, or id and content hash): its last use is set to now;
//! - the player keeps it ([`Record::keep`]);
//! - it is its mod's previous version: of the versions of one mod no profile pins, the one used last, for
//!   [`GRACE`] after that use (a rollback after an update, an undo after a remove).
//!
//! Then each blob no kept record names is removed, unless it was written in the last [`FRESH`] (an install between
//! writing its blobs and its record). A dry run changes nothing and says what would go.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, SystemTime};

use crate::record::{Record, unix_secs};
use crate::{Result, Store};

/// How long a mod's previous version is kept after its last use: 14 days.
pub const GRACE: Duration = Duration::from_secs(14 * 86_400);
/// Blobs younger than this are never collected: an install may not have written their record yet.
pub const FRESH: Duration = Duration::from_secs(3600);
/// A put's temporary file older than this is a stopped put's.
const STALE_TEMPORARY: Duration = Duration::from_secs(86_400);

/// A version a profile pins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    /// The mod's id.
    pub id: String,
    /// Its version, when the pin names one.
    pub version: Option<String>,
    /// Its content hash, when the pin names one.
    pub hash: Option<String>,
}

impl Ref {
    fn pins(&self, r: &Record) -> bool {
        self.id == r.id && (self.version.as_deref() == Some(&r.version) || self.hash.as_deref() == Some(&r.hash))
    }
}

/// A version the collection removed (or would).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The mod's id.
    pub id: String,
    /// Its version.
    pub version: String,
    /// Its content hash.
    pub hash: String,
}

/// What a collection did (or would).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GcReport {
    /// The versions removed.
    pub removed: Vec<Removed>,
    /// The versions kept for the grace period only.
    pub in_grace: Vec<Removed>,
    /// The blobs removed.
    pub blobs: Vec<String>,
    /// The bytes freed (the blobs').
    pub freed: u64,
    /// Damaged record files removed.
    pub damaged: usize,
}

impl Store {
    /// The collection at `now`, keeping what `pinned` names ([module doc](self)); with `dry_run`, nothing changes.
    pub fn gc(&self, pinned: &[Ref], now: SystemTime, dry_run: bool) -> Result<GcReport> {
        let mut report = GcReport::default();
        let now_secs = unix_secs(now);
        let mut keep: Vec<Record> = Vec::new();
        let mut loose: BTreeMap<String, Vec<(std::path::PathBuf, Record)>> = BTreeMap::new();
        for (path, r) in self.all_records()? {
            let Ok(mut r) = r else {
                // (a record that cannot be read names no blob anyone can read through it)
                report.damaged += 1;
                if !dry_run {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            };
            if pinned.iter().any(|p| p.pins(&r)) {
                if !dry_run && r.last_used != now_secs {
                    r.last_used = now_secs;
                    self.write(&r)?;
                }
                keep.push(r);
            } else if r.keep {
                keep.push(r);
            } else {
                loose.entry(r.id.clone()).or_default().push((path, r));
            }
        }
        let grace = GRACE.as_secs();
        for mut versions in loose.into_values() {
            versions.sort_by_key(|a| std::cmp::Reverse((a.1.last_used, a.1.installed_at)));
            for (i, (path, r)) in versions.into_iter().enumerate() {
                let entry = Removed { id: r.id.clone(), version: r.version.clone(), hash: r.hash.clone() };
                if i == 0 && now_secs.saturating_sub(r.last_used) < grace {
                    report.in_grace.push(entry);
                    keep.push(r);
                    continue;
                }
                if !dry_run {
                    std::fs::remove_file(&path).map_err(|e| crate::Error::io(&path, e))?;
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::remove_dir(dir);
                    }
                }
                report.removed.push(entry);
            }
        }
        let live: HashSet<&str> = keep.iter().flat_map(|r| r.files.iter().map(|f| f.blob.as_str())).collect();
        for b in self.blobs().list()? {
            let fresh = !now.duration_since(b.modified).is_ok_and(|age| age >= FRESH);
            if live.contains(b.hash.as_str()) || fresh {
                continue;
            }
            if !dry_run {
                self.blobs().remove(&b.hash)?;
            }
            report.freed = report.freed.saturating_add(b.size);
            report.blobs.push(b.hash);
        }
        if !dry_run {
            self.blobs().sweep_temporaries(STALE_TEMPORARY, now);
        }
        Ok(report)
    }
}
