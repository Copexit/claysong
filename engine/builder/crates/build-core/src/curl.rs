//! The system's curl, as every download the builder makes runs it (the runtimes, the tools' store, `mod`'s sources):
//! its options and where it is found. No HTTP client of the builder's own: curl is on every Windows 10 and 11 and on
//! most Linux systems, and it carries the system's certificates and proxies.

use std::path::{Path, PathBuf};

/// curl's options: no .curlrc read (`-q`, first), the URL taken as it is (`--globoff`), HTTPS alone and on every
/// redirect, a few retries, and a download that stalls (under 1 KB/s for a minute) given up, not waited on for ever.
pub const CURL: [&str; 15] = [
    "-q",
    "--globoff",
    "--proto",
    "=https",
    "--proto-redir",
    "=https",
    "-fsSL",
    "--retry",
    "3",
    "--connect-timeout",
    "60",
    "--speed-limit",
    "1024",
    "--speed-time",
    "60",
];

/// The part of [`CURL`] every curl the builder runs starts with: no .curlrc, the URL as it is, HTTPS alone and on
/// every redirect (the store's asks and uploads add their own time limits; perf.rs's POST, which may go to this PC
/// over http, has its own).
pub const CURL_SAFE: &[&str] = CURL.split_at(6).0;

/// The downloader `name` the builder runs: Windows' own curl (`%SystemRoot%\System32\curl.exe`, by its full path:
/// never one beside the program or in the folder it runs in); elsewhere the first on the PATH, its relative and empty
/// entries skipped, and none in `avoid` (the program's folder, the game folder: a file there is not the system's).
pub fn downloader(name: &str, path: Option<std::ffi::OsString>, avoid: &[&Path]) -> Option<PathBuf> {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from)?;
        return Some(root.join("System32").join(format!("{name}.exe"))).filter(|p| p.is_file());
    }
    let same =
        |a: &Path, b: &Path| std::fs::canonicalize(a).ok().is_some_and(|a| Some(a) == std::fs::canonicalize(b).ok());
    std::env::split_paths(&path?)
        .filter(|d| d.is_absolute())
        .filter(|d| !avoid.iter().any(|a| same(d, a)))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}
