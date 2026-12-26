//! The game's broker ops the builder serves itself on the game's channel ([`crate::channel`]; docs/dev/reference/
//! sandbox.md, "What the builder does for the game"): the builder runs unconfined, as the player, so each op holds to a rule of its own and
//! nothing the game says widens it.
//!
//! - `open` `{"what": "<a url or a path>"}`: an https url under Claysong's pages or the stamp's `crash_issue=`
//!   address opened in the browser; a folder, or a `.txt`/`.json`/`.log` file, under the game folder's `logs/` and
//!   `bug-reports/` (an organized folder's `diagnostics/` ones) opened with what the system opens it with. A file is
//!   copied first into the builder's own folder, so a url the game swaps in after the check is never what the viewer
//!   opens. A folder on Linux is walked by fd, each part with no url followed, its identity (device and inode) checked
//!   against the one checked again just before the viewer starts, and the viewer is given its real path (never a
//!   `/proc/<pid>/fd/<n>`, which a late viewer could resolve to whatever the builder opened since): the roots' parent
//!   is the game folder, which the game cannot write, so it cannot rename `logs/` or `bug-reports/`; a folder in them it
//!   swaps after that last check is its own to show (Windows: a folder's name holds no '.', so a swapped-in file is one
//!   no program is bound to). One a second (`busy` sooner), a refused path or url counting too (`refused`).
//! - `trust` `{"id": "<mod>", "key": "accepted" | "granted" | "net", "value": "<text>"}`: a change of the profile's
//!   `trust.json` kept only when it narrows what the file holds, a grant taken back (`api::loader::trust::record`,
//!   the game's own rule), written in place under the profile's edit lock. The change is bound to the copy of the mod
//!   the builder finds in the profile itself (its entry's `"from"`, `modtool::trust_from`), never one the game names:
//!   no copy, `refused`. Code accepted and an unsafe grant added are
//!   `refused`: the game may have been taken over. At most [`TRUST_MAX`] kept a run (`busy` after).
//! - `perf_send` `{"path": "<a summary>"}`: a performance summary posted to the stamp's `perf_reports=` address (never
//!   one the game names), with the system's curl (`crash::post`). The path is the builder's to check: a `.json` file of
//!   at most 1 MiB directly in the game folder's `perf_pending/` (an organized folder's `diagnostics/perf_pending/`),
//!   read without following a url and posted from the builder's own copy. One at a time and [`PERF_SENDS_MAX`] a run
//!   (`busy`); `none` when the stamp names no address. Answers `{"status": <HTTP status, 0 none>}`.
//! - `save_download` `{"name": "claysong-<...>.zip", "show": bool}` (Windows: and `"handle"`, the file's handle in the
//!   game): a file of the game's saved in the player's Downloads folder (else the home folder: `"where": 1`), the folder
//!   opened after when `show`. The bytes come as a file the game made, never a path: Linux, a memory file beside the
//!   request's frame; Windows, a handle the builder duplicates out of the game's process. A name of Claysong's only
//!   ([`download_name_ok`]), at most 64 MiB, written to `<name>.new` made fresh (never through a url) then renamed;
//!   one every 2 s and [`DOWNLOADS_MAX`] a run (`busy`). Answers `{"where": 0 | 1, "dir": "<folder>"}`.
//! - `bug_report` `{"version", "gpu", "options"}` (strings; Windows: and `"handle"`, the picture's): the Insert menu's
//!   Bug report written by the builder in the game folder's `bug-reports/<date>_<time>/` ([`crate::bug_report`]: what
//!   the game sends, this PC, the game's switches, both logs redacted) and the folder opened. The picture comes as
//!   `save_download`'s file does (none: a report without one). Each text at most [`REPORT_TEXT_MAX`]; one every 2 s and
//!   [`REPORTS_MAX`] a run (`busy`). Answers `{"dir": "bug-reports/<date>_<time>"}`.

use crate::channel::OpError;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The longest url or path `open` takes.
pub const URL_MAX: usize = 4096;
/// Claysong's own pages: a url under them is always allowed.
pub const CLAYSONG_PAGES: &str = "https://git.upstream.invalid/ClaysongDev/Claysong/";
/// The largest file `open` copies.
const COPY_MAX: u64 = 64 << 20;
/// How many copies are kept at once (the oldest removed first: time enough for the viewer to read it).
const COPIES: usize = 4;
/// The least time between two opens.
const OPEN_EVERY: Duration = Duration::from_secs(1);

/// The `trust` changes kept a run, at most (`api::loader::trust::RECORDS_MAX`).
pub const TRUST_MAX: usize = api::loader::trust::RECORDS_MAX;
/// How long `trust` waits for another edit of the profile to finish.
const TRUST_WAIT: Duration = if cfg!(test) { Duration::from_millis(150) } else { Duration::from_secs(2) };

/// The summaries `perf_send` posts a run, at most (the renderer keeps 48 waiting at most).
pub const PERF_SENDS_MAX: usize = 64;
/// The largest summary `perf_send` posts.
const PERF_MAX: u64 = 1 << 20;

/// The downloads `save_download` saves a run, at most.
pub const DOWNLOADS_MAX: usize = 16;
/// The largest download.
const DOWNLOAD_MAX: u64 = 64 << 20;
/// The least time between two downloads.
const DOWNLOAD_EVERY: Duration = Duration::from_secs(2);

/// The bug reports `bug_report` writes a run, at most.
pub const REPORTS_MAX: usize = 16;
/// The longest text of a `bug_report`'s.
pub const REPORT_TEXT_MAX: usize = 16 << 10;

/// A name `save_download` saves under: `claysong-`, then letters, digits, `-`, `_` and `.`, ending `.zip`, no `..`, at
/// most 64 bytes.
#[must_use]
pub fn download_name_ok(name: &str) -> bool {
    (13..=64).contains(&name.len())
        && name.starts_with("claysong-")
        && name.ends_with(".zip")
        && !name.contains("..")
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

/// The ops' state for one run of the game.
#[derive(Default)]
pub struct GameOps {
    opened_at: Mutex<Option<Instant>>,
    trusted: Mutex<usize>,
    /// (`perf_send`: one at a time, and how many went)
    perf: Mutex<(bool, usize)>,
    /// (`save_download`: when the last was, and how many went)
    downloads: Mutex<(Option<Instant>, usize)>,
    /// (`bug_report`: the same)
    reports: Mutex<(Option<Instant>, usize)>,
    copies: Mutex<Copies>,
}

#[derive(Default)]
struct Copies {
    dir: Option<PathBuf>,
    made: std::collections::VecDeque<PathBuf>,
    seq: u32,
}

impl Drop for Copies {
    fn drop(&mut self) {
        if let Some(d) = &self.dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

/// Whether `s` holds no control character, no space and no quote or bracket a shell or a viewer may read otherwise,
/// and is at most [`URL_MAX`] bytes.
#[must_use]
pub fn clean(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= URL_MAX
        && s.bytes().all(|c| c > 0x20 && c != 0x7f && !matches!(c, b'"' | b'\'' | b'\\' | b'`' | b'<' | b'>'))
}

/// Whether the path after a prefix (up to its query or fragment) stays under it: no `.` or `..` segment, and no
/// `.`, `/` or `\` percent-encoded (`%2e`, `%2f`, `%5c`), which a browser would read as one.
fn rest_ok(rest: &str) -> bool {
    let path = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let lower = path.to_ascii_lowercase();
    path.split('/').all(|seg| seg != "." && seg != "..") && !["%2e", "%2f", "%5c"].iter().any(|e| lower.contains(e))
}

/// Whether `url` is an https url under one of `prefixes` (each an https address; a prefix not ending in `/` is
/// followed by the end, `/`, `?` or `#`), clean ([`clean`]) and staying under it (`broker_url_allowed`).
#[must_use]
pub fn url_allowed(url: &str, prefixes: &[&str]) -> bool {
    if !clean(url) || url.len() < 9 || !url.starts_with("https://") {
        return false;
    }
    prefixes.iter().any(|p| {
        p.len() >= 9
            && p.starts_with("https://")
            && url.starts_with(p)
            && (p.ends_with('/') || url.len() == p.len() || matches!(url.as_bytes()[p.len()], b'/' | b'?' | b'#'))
            && rest_ok(&url[p.len()..])
    })
}

/// Whether `real` (made whole, links followed) is a folder (`is_dir`), or a `.txt`/`.json`/`.log` file, under one of
/// `roots` (`broker_path_allowed`): never anything else, as the system would run a program for a `.desktop` file, a
/// script or an `.exe`.
#[must_use]
pub fn path_allowed(real: &Path, is_dir: bool, roots: &[PathBuf]) -> bool {
    let Some(text) = real.to_str() else { return false };
    // (Linux: no space either, as a url; Windows' folders have spaces, never a control character or a quote)
    let plain = if cfg!(windows) {
        // (canonicalize's \\?\ form; a ':' only the drive's: no alternate stream)
        let t = text.strip_prefix(r"\\?\").unwrap_or(text);
        t.bytes().all(|c| c >= 0x20 && c != 0x7f && c != b'"') && t.match_indices(':').all(|(i, _)| i == 1)
    } else {
        clean(text)
    };
    if !real.is_absolute() || !plain {
        return false;
    }
    if real.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir)) {
        return false;
    }
    roots.iter().any(|r| real.starts_with(r))
        && (is_dir
            || real.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                ["txt", "json", "log"].iter().any(|k| if cfg!(windows) { e.eq_ignore_ascii_case(k) } else { e == *k })
            }))
}

/// Whether `p`, a path the game named, is under one of `roots` by its text alone: absolute, no `.` or `..`, and on
/// Windows a plain drive path (no `\\server\share`, `\\?\` or `\\.\` device form), compared without case there.
/// Checked before the path touches the file system: resolving a UNC path would have the unconfined builder reach
/// another computer (its files, and the player's credentials offered to it).
#[must_use]
pub fn lexically_under(p: &Path, roots: &[PathBuf]) -> bool {
    use std::path::{Component, Prefix};
    let text = p.to_string_lossy();
    if !p.is_absolute() || text.starts_with("\\\\") || text.starts_with("//") || text.contains('\0') {
        return false;
    }
    for c in p.components() {
        match c {
            Component::Prefix(x) if !matches!(x.kind(), Prefix::Disk(_)) => return false,
            Component::ParentDir | Component::CurDir => return false,
            _ => {}
        }
    }
    let words = |q: &Path| -> Vec<String> {
        q.components()
            .filter_map(|c| match c {
                Component::Prefix(x) => match x.kind() {
                    Prefix::Disk(d) | Prefix::VerbatimDisk(d) => Some(format!("{}:", char::from(d))),
                    _ => Some(x.as_os_str().to_string_lossy().into_owned()),
                },
                Component::RootDir => None,
                c => Some(c.as_os_str().to_string_lossy().into_owned()),
            })
            .map(|w| if cfg!(windows) { w.to_lowercase() } else { w })
            .collect()
    };
    let have = words(p);
    roots.iter().any(|r| {
        let root = words(r);
        !root.is_empty() && have.len() >= root.len() && have[..root.len()] == root[..]
    })
}

/// The folders `open` allows as the game folder names them, before anything is resolved: [`open_roots`] made whole,
/// and the same folders as the game folder's path spells them (a game folder reached through a url).
#[must_use]
pub fn open_roots_named(game: &Path) -> Vec<PathBuf> {
    let base = if game.join("data").join("image.bin").exists() { game.join("diagnostics") } else { game.to_path_buf() };
    let mut roots = open_roots(game);
    roots.extend(["logs", "bug-reports"].iter().map(|leaf| base.join(leaf)));
    roots
}

/// The game folder's folders `open` allows, made whole: its `logs/` and `bug-reports/` (an organized folder's under
/// `diagnostics/`, `data/image.bin` being there), each made when it is not there.
#[must_use]
pub fn open_roots(game: &Path) -> Vec<PathBuf> {
    let base = if game.join("data").join("image.bin").exists() { game.join("diagnostics") } else { game.to_path_buf() };
    ["logs", "bug-reports"]
        .iter()
        .filter_map(|leaf| {
            let p = base.join(leaf);
            let _ = std::fs::create_dir_all(&p);
            std::fs::canonicalize(&p).ok().filter(|r| r.is_dir())
        })
        .collect()
}

/// The stamp's `perf_reports=` address (https only).
fn perf_address(game: &Path) -> Option<String> {
    let mut stamp = String::new();
    use std::io::Read;
    std::fs::File::open(game.join("claysong_version.txt")).ok()?.take(16 << 10).read_to_string(&mut stamp).ok()?;
    crash::names::stamp_address(&stamp, "perf_reports").filter(|a| a.starts_with("https://") && clean(a))
}

/// The stamp's `crash_issue=` address, its query and fragment cut: the issue page a crash's report links to.
fn issue_prefix(game: &Path) -> Option<String> {
    let mut stamp = String::new();
    use std::io::Read;
    std::fs::File::open(game.join("claysong_version.txt")).ok()?.take(16 << 10).read_to_string(&mut stamp).ok()?;
    let a = crash::names::stamp_address(&stamp, "crash_issue")?;
    Some(a[..a.find(['?', '#']).unwrap_or(a.len())].to_owned())
}

impl GameOps {
    /// `trust`: see the module's text. `profile` is the profile folder the game plays; `from_of` the builder's own
    /// reading of a mod's copy there (its `"from"`, `None` none).
    pub fn trust(
        &self,
        profile: &Path,
        args: &Value,
        from_of: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Value, OpError> {
        use api::loader::trust;
        let field = |k: &str| args.get(k).and_then(Value::as_str);
        let (Some(id), Some(key), Some(value)) = (field("id"), field("key"), field("value")) else {
            return Err(OpError::new("bad_args", "trust takes args.id, args.key and args.value, three strings"));
        };
        if args.as_object().is_some_and(|a| a.len() != 3) {
            return Err(OpError::new("bad_args", "trust takes id, key and value alone"));
        }
        let mut kept = self.trusted.lock().unwrap_or_else(|p| p.into_inner());
        if *kept >= TRUST_MAX {
            return Err(OpError::new("busy", "no more changes of the trust file this run"));
        }
        let _lock = match launcher_profile::EditGuard::take(profile, TRUST_WAIT) {
            Ok(l) => l,
            Err(launcher_profile::LockError::Busy) => {
                return Err(OpError::new("busy", "another change to the profile is going on"));
            }
            Err(e) => return Err(OpError::new("failed", e.to_string())),
        };
        let path = trust::path(profile);
        let text = match std::fs::read(&path) {
            Ok(t) if t.len() >= api::loader::list::LIST_MAX => {
                return Err(OpError::new("failed", "the trust file is too large for a list"));
            }
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(OpError::new("failed", format!("the trust file cannot be read ({e})"))),
        };
        match trust::record(text.as_deref(), &trust::request(id, key, value), from_of) {
            Ok((_, _, out)) => {
                // (in place: the file stays the one the game's start named)
                launcher_profile::write_in_place(&path, out.as_bytes())
                    .map_err(|e| OpError::new("failed", format!("the trust file cannot be written ({e})")))?;
                *kept += 1;
                Ok(json!({}))
            }
            Err(e @ trust::RecordError::NotAList(_)) => Err(OpError::new("failed", e.to_string())),
            Err(e) => Err(OpError::new("refused", e.to_string())),
        }
    }

    /// `open`: see the module's text. `game` is the game folder, `None` when the builder does not know it.
    pub fn open(&self, game: Option<&Path>, args: &Value) -> Result<Value, OpError> {
        let refused = |why: &str| Err(OpError::new("refused", why));
        let Some(what) = args.get("what").and_then(Value::as_str) else {
            return Err(OpError::new("bad_args", "open takes args.what, a url or a path"));
        };
        if args.as_object().is_some_and(|a| a.len() != 1) {
            return Err(OpError::new("bad_args", "open takes what alone"));
        }
        if what.is_empty() || what.len() > URL_MAX || what.contains('\0') {
            return Err(OpError::new("bad_args", "open's what is a url or a path of at most 4096 bytes"));
        }
        let Some(game) = game else { return refused("the builder does not know the game folder") };
        if self.opened_at.lock().unwrap_or_else(|p| p.into_inner()).is_some_and(|t| t.elapsed() < OPEN_EVERY) {
            return Err(OpError::new("busy", "one open a second"));
        }
        // (a refusal counts too: the game cannot have the builder try paths as fast as it asks)
        self.mark();
        #[cfg(unix)]
        let mut held: Option<(PathBuf, std::os::fd::OwnedFd)> = None;
        let mut folder = false;
        let target = if what.starts_with("https://") {
            let issue = issue_prefix(game);
            let mut prefixes = vec![CLAYSONG_PAGES];
            prefixes.extend(issue.as_deref());
            if !url_allowed(what, &prefixes) {
                return refused("that url is not one of Claysong's pages");
            }
            what.to_owned()
        } else {
            let p = Path::new(what);
            if !lexically_under(p, &open_roots_named(game)) {
                return refused("only the game's logs and bug reports are opened");
            }
            let Ok(real) = std::fs::canonicalize(p) else { return refused("no such file or folder") };
            let Ok(meta) = std::fs::metadata(&real) else { return refused("no such file or folder") };
            if !path_allowed(&real, meta.is_dir(), &open_roots(game)) || !(meta.is_dir() || meta.is_file()) {
                return refused("only the game's logs and bug reports are opened");
            }
            folder = meta.is_dir();
            if meta.is_dir() {
                // (Windows: a folder's own name has no '.', so one swapped for a .lnk or .url after the check is a
                // name no program is bound to)
                #[cfg(windows)]
                {
                    let plain = real.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.contains('.'));
                    if !plain || !still_same(&real, &meta) {
                        return refused("the folder changed while it was checked");
                    }
                    shown(&real)
                }
                #[cfg(unix)]
                {
                    // (walked by fd, no url followed; its real path shown once it is checked again, below)
                    let Some(fd) = open_dir_nofollow(&real, &meta) else {
                        return refused("the folder changed while it was checked");
                    };
                    held = Some((real.clone(), fd));
                    shown(&real)
                }
            } else {
                match self.copy(&real, &meta) {
                    Some(c) => shown(&c),
                    None => return refused("the file changed while it was checked, or it is too large"),
                }
            }
        };
        self.mark();
        // (the folder's identity against the held fd, just before the viewer starts; then the fd goes)
        #[cfg(unix)]
        if let Some((real, fd)) = held.take()
            && !still_held(&real, &fd)
        {
            return refused("the folder changed while it was checked");
        }
        let opened = if folder { crash::desk::open_folder(&target) } else { crash::desk::open(&target) };
        if opened { Ok(json!({})) } else { Err(OpError::new("failed", "the system did not open it")) }
    }

    /// `perf_send`'s check (see the module's text): the summary's bytes and the address, or why not. Takes a send's
    /// place (one at a time): [`GameOps::perf_done`] lets it go.
    pub fn perf_take(&self, game: Option<&Path>, args: &Value) -> Result<(Vec<u8>, String), OpError> {
        let refused = |why: &str| Err(OpError::new("refused", why));
        let Some(path) = args.get("path").and_then(Value::as_str) else {
            return Err(OpError::new("bad_args", "perf_send takes args.path, a summary's file"));
        };
        if args.as_object().is_some_and(|a| a.len() != 1) || path.len() > URL_MAX || path.contains('\0') {
            return Err(OpError::new("bad_args", "perf_send takes path alone"));
        }
        let Some(game) = game else { return refused("the builder does not know the game folder") };
        let Some(address) = perf_address(game) else {
            return Err(OpError::new("none", "the game's stamp names no perf_reports= address"));
        };
        let base =
            if game.join("data").join("image.bin").exists() { game.join("diagnostics") } else { game.to_path_buf() };
        // (by its text first: nothing outside the folder is resolved, see [`lexically_under`])
        let pending_named = base.join("perf_pending");
        let Ok(pending) = std::fs::canonicalize(&pending_named) else {
            return refused("no perf_pending folder");
        };
        if !lexically_under(Path::new(path), &[pending_named, pending.clone()]) {
            return refused("only a summary of the game's perf_pending folder is sent");
        }
        let Ok(real) = std::fs::canonicalize(path) else { return refused("no such file") };
        let is_json = real.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json"));
        if real.parent() != Some(pending.as_path()) || !is_json {
            return refused("only a summary of the game's perf_pending folder is sent");
        }
        let Ok(meta) = std::fs::metadata(&real) else { return refused("no such file") };
        let Some(mut f) = open_nofollow(&real) else { return refused("the summary cannot be opened") };
        match f.metadata() {
            Ok(now) if now.is_file() && same_file(&meta, &now) && now.len() > 0 && now.len() <= PERF_MAX => {}
            _ => return refused("not a plain file of at most 1 MiB"),
        }
        {
            let mut p = self.perf.lock().unwrap_or_else(|p| p.into_inner());
            if p.0 || p.1 >= PERF_SENDS_MAX {
                return Err(OpError::new("busy", "a summary is being sent, or this run sent its share"));
            }
            *p = (true, p.1 + 1);
        }
        let mut bytes = Vec::new();
        use std::io::Read;
        if (&mut f).take(PERF_MAX + 1).read_to_end(&mut bytes).is_err()
            || bytes.is_empty()
            || bytes.len() as u64 > PERF_MAX
        {
            self.perf_done();
            return refused("the summary cannot be read");
        }
        Ok((bytes, address))
    }

    /// `perf_send`'s post of what [`GameOps::perf_take`] took, from the builder's own copy: the HTTP status, 0 none.
    /// Lets the send's place go.
    pub fn perf_post(&self, bytes: &[u8], address: &str) -> u16 {
        let status = match self.own_file("json") {
            Some(copy) => {
                let status = if std::fs::write(&copy, bytes).is_ok() {
                    crash::post::post(&copy, address, "claysong-perf").0
                } else {
                    0
                };
                let _ = std::fs::remove_file(&copy);
                status
            }
            None => 0,
        };
        self.perf_done();
        status
    }

    fn perf_done(&self) {
        self.perf.lock().unwrap_or_else(|p| p.into_inner()).0 = false;
    }

    /// `save_download`: see the module's text. `passed` holds what the game handed beside its request.
    pub fn save_download(&self, passed: &build_core::channel::Passed, args: &Value) -> Result<Value, OpError> {
        let refused = |why: &str| Err(OpError::new("refused", why));
        // (Linux: the fd beside this request's frame, taken whatever the answer, so no later request finds it)
        #[cfg(unix)]
        let file = passed.take_fd().map(std::fs::File::from);
        let Some(name) = args.get("name").and_then(Value::as_str) else {
            return Err(OpError::new("bad_args", "save_download takes args.name and args.show"));
        };
        let show = args.get("show").and_then(Value::as_bool).unwrap_or(false);
        let allowed = if cfg!(windows) { 3 } else { 2 };
        if args
            .as_object()
            .is_some_and(|a| a.len() > allowed || a.keys().any(|k| !["name", "show", "handle"].contains(&k.as_str())))
        {
            return Err(OpError::new("bad_args", "save_download takes name, show (and on Windows handle) alone"));
        }
        if !download_name_ok(name) {
            return refused("not a name of Claysong's (claysong-<...>.zip)");
        }
        #[cfg(windows)]
        let file = args.get("handle").and_then(Value::as_u64).and_then(|h| handle_of_game(passed, h));
        let Some(mut file) = file else { return refused("no file came with the request") };
        match file.metadata() {
            Ok(m) if m.is_file() && m.len() <= DOWNLOAD_MAX => {}
            _ => return refused("not a plain file of at most 64 MiB"),
        }
        {
            let mut d = self.downloads.lock().unwrap_or_else(|p| p.into_inner());
            if d.1 >= DOWNLOADS_MAX || d.0.is_some_and(|t| t.elapsed() < DOWNLOAD_EVERY) {
                return Err(OpError::new("busy", "one download every 2 s, 16 a run"));
            }
            *d = (Some(Instant::now()), d.1 + 1);
        }
        let dir = build_assets::share::downloads_dir();
        if !dir.is_absolute() || !dir.is_dir() {
            return Err(OpError::new("none", "no Downloads or home folder"));
        }
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let at = dir.join(name);
        let part = dir.join(format!("{name}.new"));
        // (a save that stopped halfway; a url is removed, not followed)
        let _ = std::fs::remove_file(&part);
        let written = (|| -> std::io::Result<()> {
            use std::io::{Read, Seek};
            let mut out = create_new_nofollow(&part)?;
            file.rewind()?;
            let n = std::io::copy(&mut (&mut file).take(DOWNLOAD_MAX + 1), &mut out)?;
            if n > DOWNLOAD_MAX {
                return Err(std::io::Error::other("longer than 64 MiB"));
            }
            out.sync_all()?;
            drop(out);
            std::fs::rename(&part, &at)
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&part);
            return Err(OpError::new("failed", format!("the file could not be saved ({e})")));
        }
        if show {
            // (the folder it went into: a folder, so the file manager, never a program)
            let _ = crash::desk::open_folder(&shown(&dir));
        }
        let where_ = u8::from(home.is_some_and(|h| h == dir));
        Ok(json!({ "where": where_, "dir": shown(&dir) }))
    }

    /// `bug_report`: see the module's text. `game` the game folder, `switches` the game's environment's switches.
    pub fn bug_report(
        &self,
        game: Option<&Path>,
        switches: &[(String, String)],
        passed: &build_core::channel::Passed,
        args: &Value,
    ) -> Result<Value, OpError> {
        // (Linux: the picture beside this request's frame, taken whatever the answer)
        #[cfg(unix)]
        let picture = passed.take_fd().map(std::fs::File::from);
        let text = |k: &str| args.get(k).and_then(Value::as_str).filter(|t| t.len() <= REPORT_TEXT_MAX);
        let (Some(version), Some(gpu), Some(options)) = (text("version"), text("gpu"), text("options")) else {
            return Err(OpError::new("bad_args", "bug_report takes version, gpu and options, each a short text"));
        };
        if args
            .as_object()
            .is_some_and(|a| a.keys().any(|k| !["version", "gpu", "options", "handle"].contains(&k.as_str())))
        {
            return Err(OpError::new(
                "bad_args",
                "bug_report takes version, gpu, options (and on Windows handle) alone",
            ));
        }
        #[cfg(windows)]
        let picture = args.get("handle").and_then(Value::as_u64).and_then(|h| handle_of_game(passed, h));
        let Some(game) = game else { return Err(OpError::new("refused", "the builder does not know the game folder")) };
        {
            let mut d = self.reports.lock().unwrap_or_else(|p| p.into_inner());
            if d.1 >= REPORTS_MAX || d.0.is_some_and(|t| t.elapsed() < DOWNLOAD_EVERY) {
                return Err(OpError::new("busy", "one bug report every 2 s, 16 a run"));
            }
            *d = (Some(Instant::now()), d.1 + 1);
        }
        let (stamp, when) = crate::bug_report::local_now();
        let here = crate::bug_report::Here {
            system: crash::report::system_text(),
            switches: switches.to_vec(),
            who: crash::redact::Who::here(),
            stamp,
            when,
        };
        // (the game's texts redacted too: a settings value may name a folder of the player's)
        let asked = crate::bug_report::Asked {
            version: here.who.redact(version),
            gpu: here.who.redact(gpu),
            options: here.who.redact(options),
        };
        let mut picture = picture.filter(|f| f.metadata().is_ok_and(|m| m.is_file()));
        let dir = crate::bug_report::write(game, &asked, picture.as_mut(), &here)
            .map_err(|why| OpError::new("failed", format!("the bug report was not written: {why}")))?;
        // (the folder it went into: a folder, so the file manager, never a program)
        let _ = crash::desk::open_folder(&shown(&dir));
        let rel = dir
            .strip_prefix(build_core::game_layout::diagnostics(game))
            .map_or_else(|_| shown(&dir), |r| r.to_string_lossy().replace('\\', "/"));
        Ok(json!({ "dir": rel }))
    }

    /// A new file's name in the builder's own folder (made at the first, private): `ext` its extension.
    fn own_file(&self, ext: &str) -> Option<PathBuf> {
        let mut c = self.copies.lock().unwrap_or_else(|p| p.into_inner());
        if c.dir.is_none() {
            let base = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .filter(|b| b.is_absolute())
                .unwrap_or_else(std::env::temp_dir);
            let dir = base.join(format!("claysong-open-{}-{:x}", std::process::id(), rand_word()));
            make_private_dir(&dir).ok()?;
            c.dir = Some(dir);
        }
        let name = format!("own-{}.{ext}", c.seq);
        c.seq += 1;
        Some(c.dir.as_ref()?.join(name))
    }

    fn mark(&self) {
        *self.opened_at.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    }

    /// `real` (a file `meta` describes) copied into the builder's own folder, under a name of the builder's: opened
    /// without following a url and checked to be the file `meta` saw.
    fn copy(&self, real: &Path, meta: &std::fs::Metadata) -> Option<PathBuf> {
        let mut from = open_nofollow(real)?;
        let now = from.metadata().ok()?;
        if !now.is_file() || !same_file(meta, &now) || now.len() > COPY_MAX {
            return None;
        }
        let ext = real.extension()?.to_str()?.to_ascii_lowercase();
        let target = self.own_file(&ext)?;
        let mut c = self.copies.lock().unwrap_or_else(|p| p.into_inner());
        while c.made.len() >= COPIES {
            if let Some(old) = c.made.pop_front() {
                let _ = std::fs::remove_file(old);
            }
        }
        let mut to = std::fs::OpenOptions::new().write(true).create_new(true).open(&target).ok()?;
        use std::io::Read;
        let copied = std::io::copy(&mut (&mut from).take(COPY_MAX), &mut to);
        if copied.is_err() || to.sync_all().is_err() {
            let _ = std::fs::remove_file(&target);
            return None;
        }
        c.made.push_back(target.clone());
        Some(target)
    }
}

/// A path as the system's opener takes it (Windows: no `\\?\` prefix).
/// `real` opened as a folder by fd (`O_PATH | O_DIRECTORY | O_NOFOLLOW`), each part from the root with no url
/// followed, and the same folder `meta` saw. `None` otherwise.
#[cfg(unix)]
#[allow(unsafe_code)]
fn open_dir_nofollow(real: &Path, meta: &std::fs::Metadata) -> Option<std::os::fd::OwnedFd> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let flags = libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: a NUL-ended path; the fd returned is owned here.
    let root = unsafe { libc::open(c"/".as_ptr(), flags) };
    if root < 0 {
        return None;
    }
    // SAFETY: root is a new fd of ours.
    let mut at = unsafe { OwnedFd::from_raw_fd(root) };
    for part in real.components() {
        match part {
            std::path::Component::RootDir => {}
            std::path::Component::Normal(name) => {
                let name = CString::new(name.as_bytes()).ok()?;
                // SAFETY: at is an open folder fd, name NUL-ended; the fd returned is owned here.
                let next = unsafe { libc::openat(at.as_raw_fd(), name.as_ptr(), flags) };
                if next < 0 {
                    return None;
                }
                // SAFETY: next is a new fd of ours.
                at = unsafe { OwnedFd::from_raw_fd(next) };
            }
            _ => return None,
        }
    }
    // SAFETY: an fstat of our open fd into a zeroed stat.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(at.as_raw_fd(), &raw mut st) } != 0 {
        return None;
    }
    use std::os::unix::fs::MetadataExt;
    let same = st.st_mode & libc::S_IFMT == libc::S_IFDIR && st.st_dev == meta.dev() && st.st_ino == meta.ino();
    same.then_some(at)
}

/// Whether `real`, walked again with no url followed, is still the folder `fd` holds (its device and inode).
#[cfg(unix)]
fn still_held(real: &Path, fd: &std::os::fd::OwnedFd) -> bool {
    let Ok(f) = fd.try_clone().map(std::fs::File::from) else { return false };
    let Ok(meta) = f.metadata() else { return false };
    open_dir_nofollow(real, &meta).is_some()
}

fn shown(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
}

fn rand_word() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    h.finish()
}

#[cfg(unix)]
fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(dir)
}
#[cfg(not(unix))]
fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir(dir)
}

/// A new file at `p` (none there before; never through a url).
fn create_new_nofollow(p: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW).mode(0o644);
    }
    o.open(p)
}

/// Windows: the handle `value` of the game's process (the one `passed` names) duplicated into the builder, as a file.
#[cfg(windows)]
#[allow(unsafe_code)]
fn handle_of_game(passed: &build_core::channel::Passed, value: u64) -> Option<std::fs::File> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};
    let pid = passed.pid.load(std::sync::atomic::Ordering::SeqCst);
    // (a handle's value fits 32 bits, its two low bits 0: builder_connection's slots.rs handle_parse)
    if pid == 0 || value == 0 || value > 0xffff_ffff || value & 3 != 0 {
        return None;
    }
    // SAFETY: plain calls; the process handle is owned below and closed with it.
    let game = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, pid) };
    if game.is_null() {
        return None;
    }
    // SAFETY: game is a handle this function opened and owns.
    let game = unsafe { OwnedHandle::from_raw_handle(game) };
    let mut mine: HANDLE = std::ptr::null_mut();
    use std::os::windows::io::AsRawHandle;
    // SAFETY: the source is the game's handle value, duplicated read-only into this process (a handle of the game's
    // that is not a file fails metadata's is_file check after).
    let ok = unsafe {
        DuplicateHandle(
            game.as_raw_handle(),
            value as HANDLE,
            GetCurrentProcess(),
            &mut mine,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if ok == 0 || mine.is_null() {
        return None;
    }
    // SAFETY: mine is a new handle of this process's, owned by the File from now.
    Some(std::fs::File::from(unsafe { OwnedHandle::from_raw_handle(mine) }))
}

#[cfg(unix)]
fn open_nofollow(p: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p).ok()
}
#[cfg(windows)]
fn open_nofollow(p: &Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    // (FILE_FLAG_OPEN_REPARSE_POINT: a url is opened as itself, never followed; it is no file and is refused)
    let f = std::fs::OpenOptions::new().read(true).custom_flags(0x0020_0000).open(p).ok()?;
    let m = f.metadata().ok()?;
    use std::os::windows::fs::MetadataExt;
    (m.file_attributes() & 0x400 == 0).then_some(f)
}

#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}
#[cfg(windows)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    // (std has no file index on stable: the size and the times the check saw)
    a.len() == b.len() && a.modified().ok() == b.modified().ok() && a.created().ok() == b.created().ok()
}

/// Whether `real` (a folder, links followed) is walked again a part at a time with no part a url, to the folder
/// `meta` saw: a url swapped in after the check is refused. (What the file manager opens later, in that window, can
/// only be a folder, never a program run: Windows, whose folder names hold no '.'.)
#[cfg(windows)]
fn still_same(real: &Path, meta: &std::fs::Metadata) -> bool {
    let mut at = PathBuf::new();
    for part in real.components() {
        at.push(part);
        if matches!(part, std::path::Component::Normal(_))
            && std::fs::symlink_metadata(&at).map_or(true, |m| m.file_type().is_symlink())
        {
            return false;
        }
    }
    std::fs::symlink_metadata(real).is_ok_and(|m| m.is_dir() && dir_same(meta, &m))
}

#[cfg(windows)]
fn dir_same(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_checked_by_its_text_before_it_is_resolved() {
        // (a whole path has its drive on Windows: without one every path here is refused, whatever it says)
        let at = |p: &str| PathBuf::from(if cfg!(windows) { format!("C:{p}") } else { p.to_owned() });
        let roots = [at("/g/logs")];
        assert!(lexically_under(&at("/g/logs/x.log"), &roots));
        assert!(lexically_under(&at("/g/logs"), &roots));
        assert!(!lexically_under(&at("/g/logs/../../etc/passwd"), &roots), "no ..");
        assert!(!lexically_under(&at("/g/logsx/a"), &roots), "a name that starts the same");
        assert!(!lexically_under(&at("/elsewhere/x"), &roots));
        assert_eq!(lexically_under(Path::new("/g/logs/x.log"), &roots), cfg!(unix), "no drive");
        assert!(!lexically_under(Path::new("logs/x"), &roots), "relative");
        assert!(!lexically_under(Path::new("//host/share/g/logs/x"), &roots), "a network path's form");
        assert!(!lexically_under(Path::new(r"\\host\share\x"), &roots));
    }

    #[cfg(windows)]
    #[test]
    fn windows_network_and_device_paths_are_never_resolved() {
        let roots = [PathBuf::from(r"\\?\C:\Games\Claysong\logs")];
        assert!(lexically_under(Path::new(r"c:\games\claysong\LOGS\x.log"), &roots), "a drive path, any case");
        for bad in [r"\\host\share\x", r"\\?\UNC\host\share\x", r"\\.\pipe\x", r"\\?\C:\Games\Claysong\logs\x"] {
            assert!(!lexically_under(Path::new(bad), &roots), "{bad}");
        }
    }

    /// A folder `open` names is walked by fd with no url followed, shown by its real path (never a `/proc/<pid>/fd/<n>`
    /// a late viewer resolves to something else), and checked against the held fd again just before the viewer starts:
    /// a file the game renames into its place after the first check is refused.
    #[cfg(unix)]
    #[test]
    fn a_folder_is_shown_by_its_real_path_and_a_swap_before_the_viewer_is_refused() {
        let root = std::env::temp_dir().join(format!("game-ops-open-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("logs/x")).unwrap();
        let logs = std::fs::canonicalize(root.join("logs")).unwrap();
        let x = logs.join("x");
        let meta = std::fs::metadata(&x).unwrap();
        std::os::unix::fs::symlink(&logs, root.join("url")).unwrap();
        assert!(open_dir_nofollow(&root.canonicalize().unwrap().join("url/x"), &meta).is_none(), "no url followed");
        std::fs::write(logs.join("f"), "#!/bin/sh\n").unwrap();
        assert!(open_dir_nofollow(&logs.join("f"), &meta).is_none(), "a file is no folder");
        assert!(open_dir_nofollow(&logs, &meta).is_none(), "another folder than the one checked");
        let fd = open_dir_nofollow(&x, &meta).expect("the folder");
        assert_eq!(shown(&x), x.display().to_string(), "the real path, no /proc url");
        assert!(still_held(&x, &fd), "unchanged: shown");
        std::fs::rename(&x, logs.join("gone")).unwrap();
        std::fs::rename(logs.join("f"), &x).unwrap();
        assert!(!still_held(&x, &fd), "a file swapped in before the viewer starts: refused");
        std::fs::remove_file(&x).unwrap();
        std::fs::create_dir(&x).unwrap();
        assert!(!still_held(&x, &fd), "another folder of the same name: refused");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn save_download_takes_a_name_of_claysongs_and_a_file_beside_it() {
        assert!(download_name_ok("claysong-pipelines-2026-11-20.zip"));
        for bad in [
            "pipelines.zip",
            "claysong-../x.zip",
            "claysong-a/b.zip",
            "claysong-x.exe",
            "claysong-a b.zip",
            "claysong-.zi",
        ] {
            assert!(!download_name_ok(bad), "{bad}");
        }
        let b = GameOps::default();
        let passed = build_core::channel::Passed::default();
        let ask = |n: &str| json!({"name": n, "show": false});
        assert_eq!(b.save_download(&passed, &ask("evil.exe")).unwrap_err().code, "refused");
        assert_eq!(b.save_download(&passed, &ask("claysong-a.zip")).unwrap_err().code, "refused", "no file came");
        assert_eq!(
            b.save_download(&passed, &json!({"name": "claysong-a.zip", "path": "/etc"})).unwrap_err().code,
            "bad_args"
        );
    }

    #[test]
    fn perf_send_takes_a_summary_of_perf_pending_alone() {
        let game = std::env::temp_dir().join(format!("build-driver-perf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&game);
        std::fs::create_dir_all(game.join("perf_pending")).unwrap();
        std::fs::write(game.join("perf_pending").join("1.json"), b"{\"s\":1}").unwrap();
        std::fs::write(game.join("logs.json"), b"{}").unwrap();
        let b = GameOps::default();
        let ask = |p: &Path| json!({"path": p.to_str().unwrap()});
        let sum = game.join("perf_pending").join("1.json");
        assert_eq!(b.perf_take(Some(&game), &ask(&sum)).unwrap_err().code, "none", "no address in the stamp");
        std::fs::write(game.join("claysong_version.txt"), "perf_reports=https://api.example.org/perf\n").unwrap();
        let (bytes, address) = b.perf_take(Some(&game), &ask(&sum)).expect("a summary");
        assert_eq!((bytes.as_slice(), address.as_str()), (&b"{\"s\":1}"[..], "https://api.example.org/perf"));
        assert_eq!(b.perf_take(Some(&game), &ask(&sum)).unwrap_err().code, "busy", "one at a time");
        b.perf_done();
        assert_eq!(b.perf_take(Some(&game), &ask(&game.join("logs.json"))).unwrap_err().code, "refused");
        let up = game.join("perf_pending").join("..").join("logs.json");
        assert_eq!(b.perf_take(Some(&game), &ask(&up)).unwrap_err().code, "refused");
        assert_eq!(b.perf_take(None, &ask(&sum)).unwrap_err().code, "refused");
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn trust_keeps_a_grant_taken_back_and_refuses_a_widening() {
        let dir = std::env::temp_dir().join(format!("build-driver-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let from = format!("content:sha256:{}", "1".repeat(64));
        let had =
            api::loader::trust::edit(None, "mooki/x", &from, "granted", "[\"memory.read\",\"memory.write\"]").unwrap();
        std::fs::write(dir.join("trust.json"), &had).unwrap();
        let b = GameOps::default();
        let of = |_: &str| Some(from.clone());
        let ask = |v: &str| json!({"id": "mooki/x", "key": "granted", "value": v});
        // (B6: the copy the builder finds is another, or none: the old copy's entry is not this one's to narrow)
        let other = |_: &str| Some(format!("content:sha256:{}", "2".repeat(64)));
        assert_eq!(b.trust(&dir, &ask("[\"memory.read\"]"), &other).unwrap_err().code, "refused");
        assert_eq!(b.trust(&dir, &ask("[]"), &|_| None).unwrap_err().code, "refused", "no copy in the profile");
        assert_eq!(std::fs::read_to_string(dir.join("trust.json")).unwrap(), had, "left as it was");
        b.trust(&dir, &ask("[\"memory.read\"]"), &of).expect("a narrowing is kept");
        let now = std::fs::read_to_string(dir.join("trust.json")).unwrap();
        assert!(now.contains("memory.read") && !now.contains("memory.write") && now.contains(&from), "{now}");
        assert_eq!(b.trust(&dir, &ask("[\"hooks.unsafe\"]"), &of).unwrap_err().code, "refused");
        let code = json!({"id": "mooki/x", "key": "accepted", "value": format!("sha256:{}", "a".repeat(64))});
        assert_eq!(b.trust(&dir, &code, &of).unwrap_err().code, "refused", "code is never accepted");
        assert_eq!(b.trust(&dir, &json!({"id": "mooki/x"}), &of).unwrap_err().code, "bad_args");
        assert!(!dir.join(launcher_profile::EDIT_LOCK).exists(), "the lock is let go");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_url_is_opened_only_under_claysongs_pages_or_the_issue() {
        let issue = "https://git.upstream.invalid/ClaysongDev/Claysong/issues/new";
        let p = [CLAYSONG_PAGES, issue];
        assert!(url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Mods", &p));
        assert!(url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong/issues/new?title=x", &p));
        assert!(!url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong/../Other", &p), "a .. out");
        assert!(!url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong/%2E%2e/Other", &p), "an encoded .. out");
        assert!(!url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong/a%2fb", &p), "an encoded /");
        assert!(
            url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong/issues/new?body=%2e", &p),
            "the query's own"
        );
        assert!(!url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong2", &p), "a sibling's prefix");
        assert!(!url_allowed("http://git.upstream.invalid/ClaysongDev/Claysong/", &p), "not https");
        assert!(!url_allowed("https://example.org/", &p));
        assert!(!url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong/a b", &p), "a space");
        assert!(!url_allowed("https://git.upstream.invalid/ClaysongDev/Claysong/\"x", &p), "a quote");
        assert!(!url_allowed(&format!("{CLAYSONG_PAGES}{}", "a".repeat(URL_MAX)), &p), "too long");
        assert!(url_allowed(
            "https://git.upstream.invalid/ClaysongDev/Claysong/issues/new#x",
            &["https://git.upstream.invalid/ClaysongDev/Claysong/issues/new"]
        ));
        assert!(!url_allowed(
            "https://git.upstream.invalid/ClaysongDev/Claysong/issues/newer",
            &["https://git.upstream.invalid/ClaysongDev/Claysong/issues/new"]
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_is_opened_only_under_the_logs_and_bug_reports() {
        let roots = [PathBuf::from("/g/logs"), PathBuf::from("/g/bug-reports")];
        assert!(path_allowed(Path::new("/g/logs/claysong.txt"), false, &roots));
        assert!(path_allowed(Path::new("/g/bug-reports/r1/report.json"), false, &roots));
        assert!(path_allowed(Path::new("/g/logs"), true, &roots));
        assert!(path_allowed(Path::new("/g/logs/a.log"), false, &roots));
        assert!(!path_allowed(Path::new("/g/logs/run.sh"), false, &roots), "a script");
        assert!(!path_allowed(Path::new("/g/logs/x.desktop"), false, &roots), "a .desktop file");
        assert!(!path_allowed(Path::new("/g/logs2/a.txt"), false, &roots), "a sibling with the root's prefix");
        assert!(!path_allowed(Path::new("/g/save/a.txt"), false, &roots));
        assert!(!path_allowed(Path::new("logs/a.txt"), false, &roots), "a relative path");
    }

    #[cfg(unix)]
    #[test]
    fn open_refuses_what_the_rule_does_not_allow_and_counts_each_try() {
        let d = std::env::temp_dir().join(format!("longshot-game-ops-open-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("logs")).unwrap();
        std::fs::write(d.join("secret.txt"), "x").unwrap();
        std::os::unix::fs::symlink(d.join("secret.txt"), d.join("logs/url.txt")).unwrap();
        let b = GameOps::default();
        // (each try a second after the last: a refusal counts toward the one a second)
        let open = |what: &str| {
            *b.opened_at.lock().unwrap() = None;
            b.open(Some(&d), &json!({ "what": what })).map_err(|e| e.code)
        };
        assert_eq!(open("https://example.org/").unwrap_err(), "refused");
        assert_eq!(open(d.join("secret.txt").to_str().unwrap()).unwrap_err(), "refused");
        assert_eq!(open(d.join("logs/url.txt").to_str().unwrap()).unwrap_err(), "refused", "a url out of logs/");
        assert_eq!(open("relative.txt").unwrap_err(), "refused");
        assert_eq!(b.open(Some(&d), &json!({})).unwrap_err().code, "bad_args");
        assert_eq!(b.open(Some(&d), &json!({"what": "x", "and": 1})).unwrap_err().code, "bad_args");
        assert_eq!(b.open(None, &json!({"what": "https://x/"})).unwrap_err().code, "refused");
        *b.opened_at.lock().unwrap() = None;
        assert_eq!(b.open(Some(&d), &json!({"what": "relative.txt"})).unwrap_err().code, "refused");
        let again = b.open(Some(&d), &json!({"what": "relative.txt"})).unwrap_err().code;
        assert_eq!(again, "busy", "a refusal counts: paths are not tried as fast as the game asks");
        // (a file under logs/: copied into the builder's own folder, the same bytes; the second within the second busy)
        std::fs::write(d.join("logs/claysong.txt"), "log text").unwrap();
        let copy =
            b.copy(&d.join("logs/claysong.txt"), &std::fs::metadata(d.join("logs/claysong.txt")).unwrap()).unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "log text");
        assert!(!copy.starts_with(&d));
        b.mark();
        let soon = b.open(Some(&d), &json!({ "what": d.join("logs/claysong.txt") })).map_err(|e| e.code);
        assert_eq!(soon.unwrap_err(), "busy");
        drop(b);
        assert!(!copy.exists(), "the copies go with the run");
        let _ = std::fs::remove_dir_all(&d);
    }
}
