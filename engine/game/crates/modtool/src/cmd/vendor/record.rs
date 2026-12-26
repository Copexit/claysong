//! `vendor/claysong-vendor.json`: what `mod vendor` put in `vendor/`. It ships with the mod (a reviewer and a player
//! see each package's name, version, licence and hash), and the next `mod vendor` reads it to know which folders of
//! `vendor/` are its own (it never touches another) and which npm specifier each rewritten import was.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The record's path in the mod.
pub(crate) const RECORD: &str = "vendor/claysong-vendor.json";

/// The record's format.
const FORMAT: u32 = 1;

/// The record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    /// Its format (1).
    pub v: u32,
    /// The packages vendored, by name and version.
    pub packages: Vec<Package>,
    /// Each npm specifier the mod's own files import, and the vendored file it became (`vendor/<name>@<version>/...`).
    pub imports: BTreeMap<String, String>,
}

/// A package vendored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Package {
    /// package.json's name (`left-pad`, `@scope/name`).
    pub name: String,
    /// package.json's version.
    pub version: String,
    /// package.json's licence (an SPDX expression), or `UNKNOWN` when it states none.
    pub license: String,
    /// The content hash of its files in `vendor/<name>@<version>/` (the tree hash, as a mod's).
    pub sha256: String,
    /// Its files there, in the order of their paths' bytes.
    pub files: Vec<String>,
}

impl Package {
    /// Its folder under `vendor/`: `<name>@<version>`.
    pub(crate) fn dir(&self) -> String {
        dir_of(&self.name, &self.version)
    }
}

/// A package's folder under `vendor/`.
pub(crate) fn dir_of(name: &str, version: &str) -> String {
    format!("{name}@{version}")
}

/// Whether `name` is an npm package's name `mod vendor` takes: `name` or `@scope/name`, each part of letters, digits
/// and `-._~`, not starting with `.` or `_`, 214 bytes at most (npm's own rules; capitals only in old packages, which
/// npm still serves).
pub(crate) fn name_ok(name: &str) -> bool {
    let part_ok = |p: &str| {
        !p.is_empty()
            && !p.starts_with(['.', '_'])
            && p.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c))
    };
    let parts = match name.strip_prefix('@') {
        Some(rest) => match rest.split_once('/') {
            Some((scope, n)) => vec![scope, n],
            None => return false,
        },
        None => vec![name],
    };
    name.len() <= 214 && parts.into_iter().all(part_ok)
}

/// Whether `version` is a version `mod vendor` takes: semver's letters, digits and `.+-`, 64 bytes at most.
pub(crate) fn version_ok(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 64
        && version.bytes().all(|c| c.is_ascii_alphanumeric() || b".+-".contains(&c))
        && !version.starts_with(['.', '-', '+'])
        && !version.ends_with('.')
}

/// The record of the mod at `mod_dir`: none yet is an empty one.
pub(crate) fn read(mod_dir: &Path) -> Result<Record> {
    let path = mod_dir.join(RECORD);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Record { v: FORMAT, ..Record::default() }),
        Err(e) => return Err(Error::io(&path, e)),
    };
    let record: Record = serde_json::from_str(&text)
        .map_err(|e| Error::Failed(format!("{RECORD}: not a record mod vendor reads: {e}")))?;
    if record.v != FORMAT {
        return Err(Error::Failed(format!("{RECORD}: format {} (this Claysong reads {FORMAT})", record.v)));
    }
    for p in &record.packages {
        if !name_ok(&p.name) || !version_ok(&p.version) {
            return Err(Error::Failed(format!(
                "{RECORD}: {}@{} is not a package's name and version",
                p.name, p.version
            )));
        }
    }
    Ok(record)
}

/// The record's text: pretty JSON with a line break at its end.
pub(crate) fn text(record: &Record) -> String {
    let mut t = serde_json::to_string_pretty(record).unwrap_or_default();
    t.push('\n');
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_versions() {
        for yes in ["a", "left-pad", "@scope/name", "lodash.merge", "a~b", "JSONStream"] {
            assert!(name_ok(yes), "{yes}");
        }
        for no in ["", "@scope", "@/x", "../x", "a/b", ".x", "_x", "@s/.x", "a b", "a:b"] {
            assert!(!name_ok(no), "{no}");
        }
        for yes in ["1.0.0", "1.2.3-beta.1", "1.0.0+build.5"] {
            assert!(version_ok(yes), "{yes}");
        }
        for no in ["", "..", "1/2", "-1", "1.", "1 2", "1:2"] {
            assert!(!version_ok(no), "{no}");
        }
    }
}
