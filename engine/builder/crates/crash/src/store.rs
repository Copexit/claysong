//! The files: the records in `bug-reports/pending/` (the builder writes them, crate::record), which were shown
//! (`bug-reports/shown.txt`), which were sent (`bug-reports/sent/`), and the run's log.

use crate::facts::{LogFacts, record_value};
use crate::names;
use crate::redact::Who;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Where a run's files are. The play side knows them (the game folder is a build's, `builds/<stamp>/`; the saves and
/// the logs may be in the profile): [`Paths::of_game`] for the game's own defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// The game folder: `claysong_version.txt` (the report's address, the release's source) and
    /// `claysong_defaults.ini`.
    pub game: PathBuf,
    /// The records' folder, `bug-reports/` (the game's: in its game folder).
    pub reports: PathBuf,
    /// The run's log (`logs/claysong_log.txt`), None when it logged to no file.
    pub log: Option<PathBuf>,
    /// The run's settings file (a profile's `settings/settings.toml`), None for the game folder's.
    pub options: Option<PathBuf>,
    /// `claysong_crash.ini` (`send=1`: reports sent with no window), written by the launcher.
    pub crash_ini: PathBuf,
    /// What the diagnostics bundle adds to the logs: the build's record, the profile's profile.json, the update's log
    /// (never a save: [`crate::diag::allowed`]).
    pub extra: Vec<PathBuf>,
}

impl Paths {
    /// The game's own places in `game`: `bug-reports/`, `logs/claysong_log.txt`, `claysong_crash.ini`, the options file
    /// the game folder's.
    pub fn of_game(game: &Path) -> Paths {
        Paths {
            game: game.to_path_buf(),
            reports: build_core::game_layout::diagnostics(game).join("bug-reports"),
            log: Some(build_core::game_layout::diagnostics(game).join("logs").join("claysong_log.txt")),
            options: None,
            crash_ini: build_core::game_layout::config(game).join("claysong_crash.ini"),
            extra: Vec::new(),
        }
    }

    /// The diagnostics bundle: the run's log (`found`, else the one given) and the four before it
    /// (`claysong_log.<n>.txt`), then [`Paths::extra`].
    pub fn diagnostics(&self, found: Option<&Path>) -> crate::diag::Bundle {
        let mut b = crate::diag::Bundle::default();
        if let Some(log) = found.or(self.log.as_deref()) {
            b.add(log);
            if let (Some(stem), Some(ext)) = (log.file_stem(), log.extension()) {
                let (stem, ext) = (stem.to_string_lossy().into_owned(), ext.to_string_lossy().into_owned());
                let base =
                    stem.rsplit_once('.').filter(|(_, n)| n.parse::<u8>().is_ok()).map_or(stem.as_str(), |(b, _)| b);
                for n in 1..=4 {
                    b.add(log.with_file_name(format!("{base}.{n}.{ext}")));
                }
            }
        }
        for f in &self.extra {
            b.add(f);
        }
        b
    }

    /// `bug-reports/pending/`.
    pub fn pending(&self) -> PathBuf {
        self.reports.join("pending")
    }

    /// `bug-reports/sent/`.
    pub fn sent(&self) -> PathBuf {
        self.reports.join("sent")
    }

    /// `bug-reports/shown.txt`.
    pub fn ledger(&self) -> PathBuf {
        self.reports.join("shown.txt")
    }

    /// The run's options file: the one given, else the game folder's (`settings/settings.toml`, `config/` organized:
    /// build_core::settings_folder's choice without a profile).
    pub fn options_file(&self) -> PathBuf {
        self.options.clone().unwrap_or_else(|| {
            let organized = build_core::game_layout::organized(&self.game);
            build_core::settings_folder::game_folder_dir(&self.game, organized).join("settings.toml")
        })
    }

    /// The folder Open the log folder opens: the log's, else the game folder's `logs/`.
    pub fn log_folder(&self, found: Option<&Path>) -> PathBuf {
        found
            .or(self.log.as_deref())
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| build_core::game_layout::diagnostics(&self.game).join("logs"))
    }
}

/// A file's first `max` bytes as text (lossy), None when it cannot be read.
/// A settings file's text as `key=value` lines: `settings.toml`'s `key = value` (a text's quotes taken off; the tables'
/// headers and the comments left out), an older `longshot_options.ini`'s as they are.
#[must_use]
pub(crate) fn settings_lines(text: &str) -> String {
    let mut out = String::new();
    for line in text.split('\n') {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim().trim_matches('"'), v.trim());
        let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v);
        out.push_str(&format!("{k}={v}\n"));
    }
    out
}

pub(crate) fn read_text(path: &Path, max: u64) -> Option<String> {
    let mut b = Vec::new();
    fs::File::open(path).ok()?.take(max).read_to_end(&mut b).ok()?;
    Some(String::from_utf8_lossy(&b).into_owned())
}

/// A file replaced whole: written beside it, then renamed over it.
pub(crate) fn replace_text(path: &Path, text: &str) -> bool {
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    if fs::write(&temp, text).is_err() {
        let _ = fs::remove_file(&temp);
        return false;
    }
    let ok = fs::rename(&temp, path).is_ok();
    if !ok {
        let _ = fs::remove_file(&temp);
    }
    ok
}

/// The names of the files in a folder (not starting with `.`).
pub fn names(dir: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect()
}

/// Seconds since 1970, now.
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The log's tail facts an unclean record holds: its size, time, and whether its last 4 KB say FATAL, CRASH or device
/// lost.
pub(crate) fn log_facts_lines(log: &Path) -> Vec<String> {
    let Ok(mut f) = build_core::game_log::open_plain(log) else { return Vec::new() };
    let Ok(meta) = f.metadata() else { return Vec::new() };
    if !meta.is_file() {
        return Vec::new();
    }
    let size = meta.len();
    let _ = f.seek(SeekFrom::Start(size.saturating_sub(4096)));
    let mut tail = Vec::new();
    let _ = f.take(4096).read_to_end(&mut tail);
    let t = String::from_utf8_lossy(&tail);
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    let yes = |b: bool| if b { "yes" } else { "no" };
    vec![
        format!("log_size_bytes: {size}"),
        format!("log_tail_bytes: {}", tail.len()),
        format!("log_mtime_utc: {}", names::utc(mtime)),
        format!("log_tail_fatal: {}", yes(t.contains("FATAL:"))),
        format!("log_tail_crash: {}", yes(t.contains("CRASH:"))),
        format!("log_tail_device_lost: {}", yes(t.contains("device lost") || t.contains("VK_ERROR_DEVICE_LOST"))),
    ]
}

/// `source` published in pending as `<kind>-<UTC>.txt` (`-<pid>-<n>` before .txt when that is taken): never over an
/// older record. Its name.
fn publish(pending: &Path, source: &Path, kind: &str, now: i64, pid: u64) -> Option<String> {
    let when = names::utc(now);
    for n in 0..100 {
        let name = if n == 0 { format!("{kind}-{when}.txt") } else { format!("{kind}-{when}-{pid}-{n}.txt") };
        let dest = pending.join(&name);
        match fs::hard_link(source, &dest) {
            Ok(()) => {
                let _ = fs::remove_file(source);
                return Some(name);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            // (a file system with no hard links: renamed, when the name is free)
            Err(_) if !dest.exists() => return fs::rename(source, &dest).ok().map(|()| name),
            Err(_) => continue,
        }
    }
    None
}

/// A record of the game's process `pid` written into pending (`kind`: `crash` or `unclean`) as `<kind>-<UTC>.txt`, never
/// over another, its minidump (Windows, `local-only/<pid>.dmp`) named after it, and the oldest records past the
/// newest [`PENDING_KEEP`] removed: its name.
pub fn write_record(paths: &Paths, kind: &str, text: &str, pid: u32) -> Option<String> {
    let pending = paths.pending();
    fs::create_dir_all(&pending).ok()?;
    let staging = pending.join(format!(".{pid}.{}.tmp", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&staging)?;
        out.write_all(text.as_bytes())?;
        out.sync_all()
    })();
    if written.is_err() {
        let _ = fs::remove_file(&staging);
        return None;
    }
    let name = publish(&pending, &staging, kind, now(), u64::from(pid));
    if name.is_none() {
        let _ = fs::remove_file(&staging);
    }
    let name = name?;
    name_dump(paths, pid, &name);
    prune_pending(paths);
    Some(name)
}

/// The crash and unclean records pending kept, at most (the newest by their names' times).
pub const PENDING_KEEP: usize = 15;

/// The crash and unclean records past the newest [`PENDING_KEEP`] removed (each a plain file, never a url followed).
pub fn prune_pending(paths: &Paths) {
    let pending = paths.pending();
    let mut r: Vec<(String, String)> = names(&pending)
        .into_iter()
        .filter_map(|n| names::record_name(&n).map(|(_, w)| (w.to_string(), n.clone())))
        .collect();
    r.sort();
    let extra = r.len().saturating_sub(PENDING_KEEP);
    for (_, n) in &r[..extra] {
        let p = pending.join(n);
        if fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
            let _ = fs::remove_file(p);
        }
    }
}

/// The minidump the builder took of the game's process `pid` while it crashed (`local-only/<pid>.dmp` and its
/// `.outcome.txt`, build_core::sandbox_windows::dump), named after its record now published (`<record stem>.dmp`), as the
/// game named its own. Local only: never sent.
pub fn name_dump(paths: &Paths, pid: u32, record: &str) {
    let dir = paths.reports.join("local-only");
    let stem = record.strip_suffix(".txt").unwrap_or(record);
    for ending in [".dmp", ".outcome.txt"] {
        let from = dir.join(format!("{pid}{ending}"));
        if from.exists() {
            let _ = fs::rename(&from, dir.join(format!("{stem}{ending}")));
        }
    }
}

/// The newest record in pending of the game's process `pid` started at or after `since` (seconds since 1970), a crash
/// record before an unclean one: its name and text.
pub fn run_record(paths: &Paths, pid: u32, since: i64) -> Option<(String, String)> {
    let pending = paths.pending();
    let mut best: Option<(u8, String, String)> = None;
    for name in names(&pending) {
        let Some((kind, _)) = names::record_name(&name) else { continue };
        let Some(text) = read_text(&pending.join(&name), 64 << 10) else { continue };
        let r = crate::facts::Record::parse(&text);
        let started = record_value(&text, "started").map_or(0, |w| names::epoch(&w));
        if r.pid != u64::from(pid) || started + 2 < since {
            continue;
        }
        let better = match &best {
            None => true,
            Some((k, n, _)) => (kind == 1 && *k == 2) || (kind == *k && name > *n),
        };
        if better {
            best = Some((kind, name, text));
        }
    }
    best.map(|(_, n, t)| (n, t))
}

/// A record in pending, by its name (a bare name, never a path): its text.
pub fn read_record(paths: &Paths, name: &str) -> Option<String> {
    names::record_name(name)?;
    read_text(&paths.pending().join(name), 64 << 10)
}

/// Adds `name` to the ledger of records shown (None: only the names still pending kept), keeping only names still
/// pending. `all`: every record pending now counts as shown (the first start with a ledger: what was pending before is
/// not news).
pub fn ledger_add(paths: &Paths, name: Option<&str>, all: bool) -> bool {
    let old = read_text(&paths.ledger(), 64 << 10);
    let mut out = String::new();
    let mut pending = names(&paths.pending());
    pending.sort();
    for n in pending {
        if names::record_name(&n).is_some() && (all || old.as_deref().is_none_or(|o| names::listed(o, &n))) {
            out.push_str(&n);
            out.push('\n');
        }
    }
    if let Some(n) = name
        && !names::listed(&out, n)
    {
        out.push_str(n);
        out.push('\n');
    }
    let _ = fs::create_dir_all(&paths.reports);
    replace_text(&paths.ledger(), &out)
}

/// The newest record nobody showed (no builder watched its run, or no window could open): its name; None when there
/// is none, or when there is no ledger yet (then every record pending is listed as shown: not news).
pub fn unshown(paths: &Paths, now: i64) -> Option<String> {
    let Some(shown) = read_text(&paths.ledger(), 64 << 10) else {
        ledger_add(paths, None, true);
        return None;
    };
    let pending = paths.pending();
    names(&pending)
        .into_iter()
        .filter(|n| {
            let oom = names::record_name(n).is_some_and(|(k, _)| k == 2)
                && read_text(&pending.join(n), 64 << 10).is_some_and(|t| crate::facts::Record::parse(&t).oom);
            names::show_at_start(n, &shown, now, oom)
        })
        .max()
}

/// `bug-reports/sent/<record>`: the answer to a report sent.
pub fn sent_already(paths: &Paths, record: &str) -> bool {
    paths.sent().join(record).is_file()
}

/// A report sent: its answer kept in `bug-reports/sent/<record>`, so it is not offered or sent again; with `copy`,
/// what went in `<record without .txt>.json` beside it.
pub fn keep_answer(paths: &Paths, record: &str, status: u16, copy: Option<&str>) {
    let sent = paths.sent();
    let _ = fs::create_dir_all(&sent);
    let _ = fs::write(sent.join(record), format!("status: {status}\n"));
    if let Some(json) = copy {
        let _ = fs::write(sent.join(format!("{}.json", record.strip_suffix(".txt").unwrap_or(record))), json);
    }
}

/// The reports Report manually saved (`pending/report-<UTC>.txt`): the newest 10 kept.
pub fn prune_reports(paths: &Paths) {
    let pending = paths.pending();
    let mut r: Vec<String> = names(&pending)
        .into_iter()
        .filter(|n| n.len() == 27 && n.starts_with("report-") && n.ends_with(".txt"))
        .collect();
    r.sort();
    let extra = r.len().saturating_sub(10);
    for n in &r[..extra] {
        let _ = fs::remove_file(pending.join(n));
    }
}

/// Records of the last day (crash and unclean ends), as the manual report counts them.
pub fn recent(paths: &Paths, now: i64) -> usize {
    names(&paths.pending())
        .iter()
        .filter_map(|n| names::record_name(n))
        .filter(|(_, w)| now - names::epoch(w) <= 86_400)
        .count()
}

// ---- the run's log ----

/// The last lines of the log the report keeps.
pub const LOG_LINES: usize = 200;
/// The report's tail before the crash.
pub const TAIL_LINES: usize = 150;
/// The crash's lines at most.
pub const CRASH_LINES: usize = 80;
const LOG_MAX: u64 = 256 << 20;

/// The run's log: its facts (from its own lines on), its last lines redacted.
#[derive(Clone, Debug, Default)]
pub struct RunLog {
    /// Where it is (None: not found).
    pub path: Option<PathBuf>,
    /// What its own lines say.
    pub facts: LogFacts,
    /// Its last [`LOG_LINES`] lines, redacted.
    pub lines: Vec<String>,
}

fn log_lines(path: &Path) -> Option<impl Iterator<Item = (u64, String)>> {
    // (a log of the game folder's, which the game writes: never through a url it left there)
    let f = build_core::game_log::open_plain(path).ok()?;
    let mut r = std::io::BufReader::new(f.take(LOG_MAX));
    let mut at = 0u64;
    Some(std::iter::from_fn(move || {
        let mut b = Vec::new();
        let n = std::io::BufRead::read_until(&mut r, b'\n', &mut b).ok()?;
        if n == 0 {
            return None;
        }
        let line_at = at;
        at += n as u64;
        Some((line_at, String::from_utf8_lossy(&b).into_owned()))
    }))
}

/// Whether the log at `path` is the run's (its `run_id: <id>` line anywhere: a Linux restart appends to it), and where
/// its own lines start: its banner (`] claysong `) just before that line, else that line.
fn run_at(path: &Path, run_id: &str) -> Option<u64> {
    let want = format!("run_id: {run_id}");
    let mut banner = None;
    for (at, line) in log_lines(path)? {
        if line.contains("] claysong ") {
            banner = Some(at);
        }
        if line.contains(&want) {
            return Some(banner.unwrap_or(at));
        }
    }
    None
}

impl RunLog {
    /// The log of run `run_id`: at `log`, else its first rotated name (`claysong_log.1.txt`: a start since moved it).
    /// Without a run id, the log at `log` as it is.
    pub fn find(log: Option<&Path>, run_id: Option<&str>, who: &Who) -> RunLog {
        let Some(log) = log else { return RunLog::default() };
        let mut tries = vec![log.to_path_buf()];
        if let (Some(stem), Some(ext)) = (log.file_stem(), log.extension()) {
            tries.push(log.with_file_name(format!("{}.1.{}", stem.to_string_lossy(), ext.to_string_lossy())));
        }
        for path in tries {
            let from = match run_id {
                Some(id) => match run_at(&path, id) {
                    Some(at) => at,
                    None => continue,
                },
                None if path.is_file() => 0,
                None => continue,
            };
            return RunLog::read(&path, from, who);
        }
        RunLog::default()
    }

    fn read(path: &Path, from: u64, who: &Who) -> RunLog {
        let mut r = RunLog { path: Some(path.to_path_buf()), ..RunLog::default() };
        let mut ring = std::collections::VecDeque::with_capacity(LOG_LINES);
        for (at, line) in log_lines(path).into_iter().flatten() {
            let clean = who.redact(&line);
            if at >= from {
                r.facts.line(clean.trim_end_matches(['\n', '\r']));
            }
            if ring.len() == LOG_LINES {
                ring.pop_front();
            }
            ring.push_back(clean.trim_end_matches(['\n', '\r']).to_string());
        }
        r.lines = ring.into();
        r
    }

    /// Whether it was found.
    pub fn found(&self) -> bool {
        self.path.is_some()
    }

    /// The crash's lines as the report holds them ([`crate::clean::report_line`]: at most [`CRASH_LINES`]) and the
    /// [`TAIL_LINES`] lines before its first; None when the log has no crash.
    pub fn crash_lines(&self) -> Option<(Vec<String>, Vec<String>)> {
        let mut tail = std::collections::VecDeque::with_capacity(TAIL_LINES);
        let mut crash = Vec::new();
        let mut found = false;
        for (_, line) in log_lines(self.path.as_deref()?)? {
            let line = line.trim_end_matches(['\n', '\r']);
            let line = &line[..line.find(['\r', '\n']).unwrap_or(line.len())];
            if !found && crate::clean::starts(line) {
                found = true;
            }
            if !found {
                if tail.len() == TAIL_LINES {
                    tail.pop_front();
                }
                tail.push_back(line.to_string());
            } else if crash.len() < CRASH_LINES
                && let Some(l) = crate::clean::report_line(line)
            {
                crash.push(l);
            }
        }
        found.then(|| (crash, tail.into()))
    }
}
