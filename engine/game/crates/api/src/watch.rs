//! Hot reload's watch (`host/modapi/watch.c`): the profile's `mods/` (its manual mods), its `profile.json` and the
//! development mods' folders (`CLAYSONG_DEV_MODS`) watched while the game runs, every player's, and what changed
//! handed to the main thread once it has been quiet (`docs/modding/dev.md`).
//! The source mods, the mod store's in the builder's cache, are never changed in place: an install or an update is
//! written into `profile.json`, which is watched.
//!
//! `HOS_MODS_WATCH` is an A/B switch: `0` watches nothing (the inspector's Reload and Shift+F8 still reload), `poll`
//! walks every [`POLL_MS`] instead of being told, anything else takes the notices of the builder that started the
//! game, which watches the profile for it: its `mods_changed` events ([`Fed`], build_driver::mods_watch). The game
//! asks the system for no change notices; with no builder that watches, it walks as `poll` does.
//!
//! One thread, `lsmod-watch`, made at the loader's start ([`Watch::start`]), waits on the notices and sleeps while
//! nothing changes. Each notice is placed by its path in a table of at most [`FOLDERS`] folders, under a lock:
//!
//! - in a folder whose script mod runs ([`Watch::script`]): that mod's reload, once the folder has been quiet
//!   [`QUIET_NS`] and its files' hash (name, size, time: at most [`WALK_FILES`] files; not `.` names or `node_modules`,
//!   nor `src/` or `test/` at its top unless its entry is there) changed: an editor's or a build's several writes make
//!   one reload;
//! - in the `romfs/` or `patches/` of a folder whose files the start serves ([`Watch::content`]), or anywhere in one
//!   with a content module (but what a start makes): its file layers to be rebuilt;
//! - anything else (a folder made, moved or deleted, a package, a mod's `mod.toml`, `exefs/`, `native/`,
//!   `sites.toml`, `cheats/`): the mods to be looked at again (their code against the build's: a change there offers
//!   Restart to apply);
//! - `profile.json`: the list to be read again.
//!
//! The development mods' folders are outside `mods/`: they are walked every [`POLL_MS`] (their scripts' and served
//! files' hashes as above, and each one's shape, whose change is a look at the mods again). Lost notices are a look at
//! everything once. Where no notices come the thread walks what it would have been told of every [`POLL_MS`] (the
//! folders' hashes with `host_sys::watch`'s walk, the mods folder's shape, the list's size and time), and a change
//! counts once two walks agree.
//!
//! The main thread takes what is due at the acquire phase ([`Watch::frame`]); a co-op room that holds the mods
//! ([`Watch::hold`]) keeps it waiting. [`Watch::request`] (the inspector's Reload, the control bridge's `mod_reload`)
//! and [`Watch::all`] (Shift+F8) ask for reloads from any thread, with the watching off too.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use game_sites::MainThread;
use host_sys::watch::Notice;

/// The builder's notices (its `mods_watch`, build_driver::mods_watch): the builder that started the game watches the
/// profile for it, and its `mods_changed` events are the notices (a confined game asks the system for none). The
/// game's connection to its builder makes one ([`Fed::new`], [`FED`]) and hands it each event's notices ([`Fed::push`]).
pub struct Fed {
    queue: Mutex<(std::collections::VecDeque<Notice>, bool)>,
    told: std::sync::Condvar,
    begin: Box<dyn Fn() -> bool + Send + Sync>,
}

/// The run's builder-fed notices, set by the game's connection to its builder when the builder serves `mods_watch`.
pub static FED: std::sync::OnceLock<Arc<Fed>> = std::sync::OnceLock::new();

impl Fed {
    /// A queue whose watching starts with `begin` (the builder asked: whether it said yes).
    #[must_use]
    pub fn new(begin: Box<dyn Fn() -> bool + Send + Sync>) -> Arc<Fed> {
        Arc::new(Fed {
            queue: Mutex::new((std::collections::VecDeque::new(), false)),
            told: std::sync::Condvar::new(),
            begin,
        })
    }

    /// Notices the builder sent, for the watch's thread (at most 4096 waiting: past that, one overflow).
    pub fn push(&self, notices: impl IntoIterator<Item = Notice>) {
        let mut q = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        for n in notices {
            if q.0.len() >= 4096 {
                q.0.clear();
                q.0.push_back(Notice::Overflow);
                break;
            }
            q.0.push_back(n);
        }
        self.told.notify_all();
    }

    fn wait(&self, timeout_ms: i32, f: &mut dyn FnMut(Notice)) -> i32 {
        let mut q = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if q.0.is_empty() && !q.1 {
            q = if timeout_ms < 0 {
                self.told.wait(q).unwrap_or_else(PoisonError::into_inner)
            } else {
                let ms = u64::try_from(timeout_ms).unwrap_or(0);
                self.told
                    .wait_timeout(q, std::time::Duration::from_millis(ms))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            };
        }
        q.1 = false;
        let taken: Vec<Notice> = q.0.drain(..).collect();
        drop(q);
        let n = i32::try_from(taken.len()).unwrap_or(i32::MAX);
        for t in taken {
            f(t);
        }
        n
    }

    fn wake(&self) {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner).1 = true;
        self.told.notify_all();
    }
}

/// Where the watch's notices come from: the builder's queue ([`Fed`], `told`: of the mods folder and the list both),
/// or none (a queue of the watch's own that only a wake ends: the thread walks every [`POLL_MS`]).
struct Source {
    queue: Arc<Fed>,
    told: bool,
}

impl Source {
    /// The builder's notices (`fed`, when it says yes to watching) in `mode`'s default, else the walk (`poll`, or no
    /// builder that watches).
    fn choose(mode: Mode, fed: Option<&Arc<Fed>>) -> Source {
        match fed.filter(|_| mode == Mode::Notices).filter(|f| (f.begin)()) {
            Some(queue) => Source { queue: Arc::clone(queue), told: true },
            None => Source { queue: Fed::new(Box::new(|| true)), told: false },
        }
    }

    fn wait(&self, timeout_ms: i32, f: &mut dyn FnMut(Notice)) -> i32 {
        self.queue.wait(timeout_ms, f)
    }
    fn wake(&self) {
        self.queue.wake();
    }
}

/// Folders watched at once (script mods' and those whose files the start serves).
pub const FOLDERS: usize = 256;
/// Files hashed in a script mod's folder, at most.
pub const WALK_FILES: usize = 4096;
/// Files hashed in a folder whose files are served, walked only where no notices can be had.
pub const CONTENT_FILES: usize = 1 << 17;
/// A change is due once its folder has been quiet this long.
pub const QUIET_NS: i64 = 300_000_000;
/// The walk where no notices can be had, every this many ms.
pub const POLL_MS: i64 = 2000;
/// Reloads asked for by id and not yet made, at most.
pub const ASKED: usize = 32;
/// The watching thread's stack.
const STACK: usize = 256 << 10;
/// How deep the mods folder's shape is walked (as the loader finds mods).
const SHAPE_DEPTH: usize = 4;

/// What `HOS_MODS_WATCH` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `0`: nothing watched; reloads only when asked.
    Off,
    /// `poll`: walked every [`POLL_MS`].
    Poll,
    /// The builder's change notices (the default).
    Notices,
}

impl Mode {
    /// The mode a value of `HOS_MODS_WATCH` names (`None`: unset).
    #[must_use]
    pub fn from_switch(value: Option<&str>) -> Mode {
        match value {
            Some("0") => Mode::Off,
            Some("poll") => Mode::Poll,
            _ => Mode::Notices,
        }
    }

    /// Whether the folders are watched at all.
    #[must_use]
    pub fn on(self) -> bool {
        self != Mode::Off
    }
}

/// Why a script mod is reloaded (`dev.reloading`'s `reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// A file in its folder changed.
    Files,
    /// Someone asked: the inspector's Reload, Shift+F8, the control bridge.
    Request,
}

impl Reason {
    /// Its name in `ReloadReason`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Reason::Files => "files",
            Reason::Request => "request",
        }
    }

    /// What the log says of it.
    #[must_use]
    pub fn why(self) -> &'static str {
        match self {
            Reason::Files => "its files changed",
            Reason::Request => "asked for",
        }
    }
}

/// What the main thread is handed at a frame: the reloads due, in order (its files' first, then those asked for), and
/// what the loader is to look at again.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Due {
    /// Script mods to reload, by id, each once.
    pub reloads: Vec<(String, Reason)>,
    /// The profile's `profile.json` to be read again.
    pub list: bool,
    /// The mods to be looked at again (a mod added, removed or changed in what a start makes, in `mods/` or a
    /// development mod's folder).
    pub rescan: bool,
    /// Folders whose served files changed: their file layers to be rebuilt.
    pub content: Vec<PathBuf>,
}

impl Due {
    /// Nothing is due.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reloads.is_empty() && !self.list && !self.rescan && self.content.is_empty()
    }
}

/// Why a reload asked for by id was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    /// The id is no folder script mod the game watches: no such mod, a package, a system mod, or one with no script.
    #[error(
        "{0} cannot be reloaded: only a script mod that is a folder of the mods folder can (not a package or a built-in mod)"
    )]
    NotWatched(String),
    /// [`ASKED`] reloads wait already.
    #[error("32 reloads wait already: ask again at a later frame")]
    Full,
}

impl RequestError {
    /// Its stable code.
    #[must_use]
    pub fn code(&self) -> u16 {
        match self {
            RequestError::NotWatched(_) => 1,
            RequestError::Full => 2,
        }
    }
}

/// How the watch reads the disk where it has no notice to go by.
pub trait Walk: Send + Sync {
    /// A folder's files as one number (see `host_sys::watch::hash`).
    fn hash(&self, dir: &Path, entry_top: Option<&str>, limit: usize) -> u64;
    /// A file's size and time as one number, 0 when it is not there.
    fn file_sig(&self, path: &Path) -> u64;
    /// The mods folder's shape: each mod's start parts (`mod.toml`, `exefs/`, `native/`, `sites.toml`, `cheats/`) and
    /// every other file's name, size and time, down to the depth the loader finds mods at.
    fn shape(&self, root: &Path) -> u64;
    /// One development mod's folder's shape: as [`Walk::shape`]'s for a mod in the mods folder.
    fn mod_shape(&self, dir: &Path) -> u64;
}

/// The host's walk (`host_sys::watch`), the shape over the file system.
#[derive(Debug, Default, Clone, Copy)]
pub struct HostWalk;

/// FNV-1a over `bytes`, from `h`.
fn mix(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

const FNV: u64 = 0xcbf2_9ce4_8422_2325;

impl HostWalk {
    fn shape_walk(&self, dir: &Path, name: &str, depth: usize, h: &mut u64) {
        const MARKS: [&str; 4] = ["mod.toml", "romfs", "exefs", "cheats"];
        if depth > 0 && MARKS.iter().any(|m| dir.join(m).exists()) {
            // (a mod: its start parts, which a rescan reads; its served files are the layers' and its scripts the
            // reloads')
            let mut e = mix(FNV, name.as_bytes());
            for part in ["mod.toml", "sites.toml"] {
                e = mix(e, &self.file_sig(&dir.join(part)).to_le_bytes());
            }
            for part in ["exefs", "native", "cheats"] {
                e = mix(e, &self.hash(&dir.join(part), None, WALK_FILES).to_le_bytes());
            }
            *h = h.wrapping_add(e);
            return;
        }
        if depth >= SHAPE_DEPTH {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let file = e.file_name();
            let Some(n) = file.to_str() else { continue };
            if n.starts_with('.') || n == "node_modules" {
                continue;
            }
            let sub = if name.is_empty() { n.to_owned() } else { format!("{name}/{n}") };
            let path = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    *h = h.wrapping_add(mix(FNV, sub.as_bytes()).wrapping_mul(3));
                    self.shape_walk(&path, &sub, depth + 1, h);
                }
                Ok(t) if t.is_file() => {
                    let e = mix(mix(FNV, sub.as_bytes()), &self.file_sig(&path).to_le_bytes());
                    *h = h.wrapping_add(e);
                }
                _ => {}
            }
        }
    }
}

impl Walk for HostWalk {
    fn hash(&self, dir: &Path, entry_top: Option<&str>, limit: usize) -> u64 {
        host_sys::watch::hash(dir, entry_top, limit)
    }

    fn file_sig(&self, path: &Path) -> u64 {
        host_sys::watch::file_sig(path)
    }

    fn shape(&self, root: &Path) -> u64 {
        let mut h = 0;
        self.shape_walk(root, "", 0, &mut h);
        h
    }

    fn mod_shape(&self, dir: &Path) -> u64 {
        let mut h = 0;
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.shape_walk(dir, &name, 1, &mut h);
        h
    }
}

// ---- the table: the folders and what waits, under the watch's lock

/// `/` between a path's names.
fn slashes(p: &str) -> String {
    p.replace('\\', "/")
}

fn same_char(a: u8, b: u8) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(&b) } else { a == b }
}

/// `rel` under `prefix` (a folder's path under the mods folder): what follows it (`""` the folder itself), `None`
/// when it is not under it.
fn under<'a>(rel: &'a str, prefix: &str) -> Option<&'a str> {
    let (r, p) = (rel.as_bytes(), prefix.as_bytes());
    if r.len() < p.len() || !r.iter().zip(p).all(|(a, b)| same_char(*a, *b)) {
        return None;
    }
    match r.get(p.len()) {
        None => Some(""),
        Some(b'/') => Some(&rel[p.len() + 1..]),
        Some(_) if p.is_empty() => Some(rel),
        Some(_) => None,
    }
}

/// Whether `sub`'s first name is `name`.
fn first_is(sub: &str, name: &str) -> bool {
    let first = sub.split('/').next().unwrap_or("");
    first.len() == name.len() && first.bytes().zip(name.bytes()).all(|(a, b)| same_char(a, b))
}

/// What a start makes of a mod folder: a change there is the rescan's.
fn start_part(sub: &str) -> bool {
    ["mod.toml", "exefs", "native", "sites.toml", "cheats"].iter().any(|n| first_is(sub, n))
}

fn earliest(a: Option<i64>, b: i64) -> Option<i64> {
    Some(a.map_or(b, |a| a.min(b)))
}

/// One folder watched.
#[derive(Debug, Default)]
struct Folder {
    /// As given, `/` between.
    root: String,
    /// Under the mods folder, `/` between (`""` with `outside`).
    rel: String,
    /// Not under the mods folder: no notices, walked every [`POLL_MS`].
    outside: bool,
    /// The script mod that runs from it.
    id: Option<String>,
    /// Its entry's top folder (`src` for `src/main.ts`): hashed even when it is `src` or `test`.
    entry_top: Option<String>,
    /// The start serves files of it.
    content: bool,
    /// (content) a content module's: any file of it may be its scripts'.
    content_module: bool,
    /// Its script files' hash at the last reload or start; (walked) its files'.
    sig: Option<u64>,
    csig: Option<u64>,
    /// (walked) the last walk's, when it differs: a change is due once two walks agree.
    seen: Option<u64>,
    cseen: Option<u64>,
    /// The last notice for it, none waiting.
    script_at: Option<i64>,
    content_at: Option<i64>,
    script_due: bool,
    content_due: bool,
}

/// What one settle walks, outside the lock.
#[derive(Debug, Clone)]
struct Look {
    root: String,
    top: Option<String>,
    script: bool,
    content: bool,
}

/// What a settle's walks found.
#[derive(Debug, Default)]
struct Walked {
    looks: Vec<(String, Option<u64>, Option<u64>)>,
    shape: Option<u64>,
    list: Option<u64>,
    /// Each development mod's folder's shape, in [`Table::dev`]'s order (walked with the others, else empty).
    dev: Vec<u64>,
}

/// What a settle walks, worked out under the lock.
struct Plan {
    looks: Vec<Look>,
    walk_root: bool,
    walk_list: bool,
    walk_dev: bool,
    next: Option<i64>,
    mods_root: String,
    list_path: String,
    dev: Vec<String>,
}

impl Plan {
    fn walk(&self, w: &dyn Walk) -> Walked {
        let looks = self
            .looks
            .iter()
            .map(|l| {
                let dir = Path::new(&l.root);
                let script = l.script.then(|| w.hash(dir, l.top.as_deref(), WALK_FILES));
                let content = l.content.then(|| w.hash(dir, None, CONTENT_FILES));
                (l.root.clone(), script, content)
            })
            .collect();
        Walked {
            looks,
            shape: self.walk_root.then(|| w.shape(Path::new(&self.mods_root))),
            list: self
                .walk_list
                .then(|| if self.list_path.is_empty() { 0 } else { w.file_sig(Path::new(&self.list_path)) }),
            dev: if self.walk_dev { self.dev.iter().map(|d| w.mod_shape(Path::new(d))).collect() } else { Vec::new() },
        }
    }
}

/// The folders and what waits.
#[derive(Debug, Default)]
struct Table {
    folders: Vec<Folder>,
    mods_root: String,
    list_path: String,
    /// The development mods' folders, `/` between.
    dev: Vec<String>,
    dev_sigs: Vec<Option<u64>>,
    started: bool,
    root_at: Option<i64>,
    list_at: Option<i64>,
    root_due: bool,
    list_due: bool,
    asked: Vec<String>,
    list_sig: Option<u64>,
    shape_sig: Option<u64>,
}

impl Table {
    /// A folder's place under the mods folder (once the watch started).
    fn place(&self, f: &mut Folder) {
        let s = if self.started { under(&f.root, &self.mods_root) } else { None };
        f.outside = self.started && s.is_none_or(str::is_empty);
        f.rel = s.filter(|s| !s.is_empty()).unwrap_or("").to_owned();
    }

    /// The folder of `root` (made when new): `None` when the table is full.
    fn folder_of(&mut self, root: &str) -> Option<usize> {
        let r = slashes(root);
        if let Some(i) = self.folders.iter().position(|f| f.root == r) {
            return Some(i);
        }
        if self.folders.len() == FOLDERS {
            return None;
        }
        let mut f = Folder { root: r, ..Folder::default() };
        self.place(&mut f);
        self.folders.push(f);
        Some(self.folders.len() - 1)
    }

    /// Folders with nothing watched in them dropped.
    fn trim(&mut self) {
        self.folders.retain(|f| f.id.is_some() || f.content || f.content_due);
    }

    fn script(&mut self, id: &str, root: Option<&str>, entry: Option<&str>) {
        let Some(root) = root else {
            for f in self.folders.iter_mut().filter(|f| f.id.as_deref() == Some(id)) {
                f.id = None;
                f.script_due = false;
                f.sig = None;
            }
            self.trim();
            return;
        };
        let Some(i) = self.folder_of(root) else { return };
        let f = &mut self.folders[i];
        if f.id.as_deref() != Some(id) {
            f.id = Some(id.to_owned());
            f.sig = None;
            f.seen = None;
            f.script_at = None;
            f.script_due = false;
            f.entry_top = entry.and_then(|e| e.find(['/', '\\']).map(|at| e[..at].to_owned())).filter(|t| t.len() < 64);
        }
    }

    fn content(&mut self, root: &str, module: bool) {
        if let Some(i) = self.folder_of(root) {
            self.folders[i].content = true;
            self.folders[i].content_module |= module;
        }
    }

    fn has(&self, id: &str) -> bool {
        self.folders.iter().any(|f| f.id.as_deref() == Some(id))
    }

    fn ask(&mut self, id: &str) -> Result<(), RequestError> {
        if self.asked.iter().any(|a| a == id) {
            return Ok(());
        }
        if self.asked.len() >= ASKED {
            return Err(RequestError::Full);
        }
        self.asked.push(id.to_owned());
        Ok(())
    }

    fn all(&mut self) {
        let ids: Vec<String> = self.folders.iter().filter_map(|f| f.id.clone()).collect();
        for id in ids {
            let _ = self.ask(&id);
        }
    }

    /// One notice, placed by its path.
    fn notice(&mut self, now: i64, n: &Notice) {
        let rel = match n {
            Notice::List => {
                self.list_at = Some(now);
                return;
            }
            Notice::Overflow => {
                self.root_at = Some(now);
                self.list_at = Some(now);
                for f in &mut self.folders {
                    if f.id.is_some() {
                        f.script_at = Some(now);
                    }
                    if f.content {
                        f.content_at = Some(now);
                    }
                }
                return;
            }
            Notice::Root(rel) => rel.as_str(),
        };
        // (the deepest folder it is under: a mod in a mod's folder is its own)
        let mut found: Option<(usize, &str)> = None;
        for (i, f) in self.folders.iter().enumerate() {
            if f.outside {
                continue;
            }
            if let Some(s) = under(rel, &f.rel)
                && found.is_none_or(|(k, _)| f.rel.len() > self.folders[k].rel.len())
            {
                found = Some((i, s));
            }
        }
        let made_by_start = found.is_none_or(|(_, sub)| sub.is_empty() || start_part(sub));
        if made_by_start {
            self.root_at = Some(now);
        }
        let Some((i, sub)) = found else { return };
        let sub = sub.to_owned();
        let f = &mut self.folders[i];
        if f.id.is_some() && (sub.is_empty() || !start_part(&sub)) {
            f.script_at = Some(now);
        }
        if f.content
            && (sub.is_empty()
                || first_is(&sub, "romfs")
                || first_is(&sub, "patches")
                || (f.content_module && !start_part(&sub)))
        {
            f.content_at = Some(now);
        }
    }

    /// What has been quiet long enough, to be walked (`walk_root`, `walk_list`: no notices for them, and their walk
    /// is due; `walk_all`: every walk is due).
    fn plan(&mut self, now: i64, walk_all: bool, root_notify: bool, list_notify: bool) -> Plan {
        let walk_root = walk_all && !root_notify;
        let walk_list = walk_all && !list_notify;
        let mut next = None;
        let mut looks = Vec::new();
        for f in &mut self.folders {
            let walked = walk_root || (walk_all && f.outside);
            let has_id = f.id.is_some();
            if walked && has_id && f.script_at.is_none() {
                f.script_at = Some(now - QUIET_NS);
            }
            let script = has_id && (f.script_at.is_some_and(|at| now - at >= QUIET_NS) || f.sig.is_none());
            let content = f.content && f.content_at.is_some_and(|at| now - at >= QUIET_NS);
            let polled = f.content && walked;
            if has_id
                && !script
                && let Some(at) = f.script_at
            {
                next = earliest(next, at + QUIET_NS);
            }
            if f.content
                && !content
                && let Some(at) = f.content_at
            {
                next = earliest(next, at + QUIET_NS);
            }
            if content {
                f.content_at = None;
                f.content_due = true;
            }
            if script || polled {
                looks.push(Look { root: f.root.clone(), top: f.entry_top.clone(), script, content: polled });
            }
        }
        Plan {
            looks,
            walk_root,
            walk_list,
            walk_dev: walk_all && !self.dev.is_empty(),
            next,
            mods_root: self.mods_root.clone(),
            list_path: self.list_path.clone(),
            dev: self.dev.clone(),
        }
    }

    /// What the walks found applied: a script folder whose hash changed is due (where it was walked, once two walks
    /// agree), and so is what has been quiet long enough. The ms to the next look (-1: none waits).
    fn apply(&mut self, now: i64, plan: &Plan, walked: &Walked) -> i32 {
        for (root, script, content) in &walked.looks {
            if let Some(h) = *script {
                for f in self.folders.iter_mut().filter(|f| &f.root == root && f.id.is_some()) {
                    f.script_at = None;
                    match f.sig {
                        None => f.sig = Some(h), // (its first walk: what it started with)
                        Some(s) if s != h => {
                            if plan.walk_root || f.outside {
                                // (walked: two walks alike, or a build still writing reloads twice)
                                if f.seen == Some(h) {
                                    f.sig = Some(h);
                                    f.script_due = true;
                                } else {
                                    f.seen = Some(h);
                                }
                            } else {
                                f.sig = Some(h);
                                f.script_due = true;
                            }
                        }
                        Some(_) => {}
                    }
                }
            }
            if let Some(h) = *content {
                for f in self.folders.iter_mut().filter(|f| &f.root == root && f.content) {
                    match f.csig {
                        None => f.csig = Some(h),
                        Some(c) if c != h => {
                            if f.cseen == Some(h) {
                                f.csig = Some(h);
                                f.content_due = true;
                            } else {
                                f.cseen = Some(h);
                            }
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        if let Some(h) = walked.shape {
            if self.shape_sig.is_some_and(|s| s != h) {
                self.root_due = true;
            }
            self.shape_sig = Some(h);
        }
        if let Some(h) = walked.list {
            if self.list_sig.is_some_and(|s| s != h) {
                self.list_due = true;
            }
            self.list_sig = Some(h);
        }
        if walked.dev.len() == self.dev_sigs.len() {
            for (sig, &h) in self.dev_sigs.iter_mut().zip(&walked.dev) {
                if sig.is_some_and(|s| s != h) {
                    self.root_due = true;
                }
                *sig = Some(h);
            }
        }
        if self.root_at.is_some_and(|at| now - at >= QUIET_NS) {
            self.root_at = None;
            self.root_due = true;
        }
        if self.list_at.is_some_and(|at| now - at >= QUIET_NS) {
            self.list_at = None;
            self.list_due = true;
        }
        let mut next = plan.next;
        for at in [self.root_at, self.list_at].into_iter().flatten() {
            next = earliest(next, at + QUIET_NS);
        }
        match next {
            None => -1,
            Some(at) => i32::try_from(((at - now) / 1_000_000 + 1).clamp(1, 60_000)).unwrap_or(60_000),
        }
    }

    /// Whether files and reloads are due (the frames' one load each).
    fn due_flags(&self) -> (bool, bool) {
        let files = self.root_due || self.list_due || self.folders.iter().any(|f| f.content_due);
        let scripts = !self.asked.is_empty() || self.folders.iter().any(|f| f.script_due);
        (files, scripts)
    }

    /// What is due, taken.
    fn take(&mut self) -> Due {
        let mut due = Due {
            list: std::mem::take(&mut self.list_due),
            rescan: std::mem::take(&mut self.root_due),
            ..Due::default()
        };
        for f in &mut self.folders {
            if std::mem::take(&mut f.content_due) {
                due.content.push(PathBuf::from(&f.root));
            }
            if std::mem::take(&mut f.script_due)
                && let Some(id) = &f.id
            {
                due.reloads.push((id.clone(), Reason::Files));
            }
        }
        for id in std::mem::take(&mut self.asked) {
            if !due.reloads.iter().any(|(d, _)| *d == id) {
                due.reloads.push((id, Reason::Request));
            }
        }
        self.trim();
        due
    }
}

// ---- the watch

/// Hot reload's watch: the folder table under a lock, the notices' thread, and what the main thread takes. Shared
/// (`Arc`): every method but [`Watch::frame`] is any thread's.
pub struct Watch {
    mode: Mode,
    table: Mutex<Table>,
    files_due: AtomicBool,
    scripts_due: AtomicBool,
    held: AtomicI32,
    host: Mutex<Option<Arc<Source>>>,
    walk: Arc<dyn Walk>,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch").field("mode", &self.mode).finish_non_exhaustive()
    }
}

impl Watch {
    /// A watch in `mode` over the host's walk, not started.
    #[must_use]
    pub fn new(mode: Mode) -> Arc<Watch> {
        Watch::with_walk(mode, Arc::new(HostWalk))
    }

    /// A watch in `mode` that walks with `walk` (a test's), not started.
    #[must_use]
    pub fn with_walk(mode: Mode, walk: Arc<dyn Walk>) -> Arc<Watch> {
        Arc::new(Watch {
            mode,
            table: Mutex::new(Table::default()),
            files_due: AtomicBool::new(false),
            scripts_due: AtomicBool::new(false),
            held: AtomicI32::new(0),
            host: Mutex::new(None),
            walk,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// (under the lock) the due flags the frames look at.
    fn publish(&self, t: &Table) {
        let (files, scripts) = t.due_flags();
        self.files_due.store(files, Ordering::Release);
        self.scripts_due.store(scripts, Ordering::Release);
    }

    fn wake(&self) {
        let host = self.host.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(h) = host {
            h.wake();
        }
    }

    /// Its mode.
    #[must_use]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Whether its thread watches.
    #[must_use]
    pub fn started(&self) -> bool {
        self.lock().started
    }

    /// The watching started: the profile's `mods/` `root` and its `profile.json` `list` told of by the builder's
    /// notices (walked where there are none), the development mods' folders `dev` walked, and the thread
    /// `lsmod-watch` made. `false` (said in the log) with the watch off, started already, or when the thread cannot
    /// be had: what changes then waits for the next start.
    pub fn start(self: &Arc<Self>, root: &Path, list: Option<&Path>, dev: &[PathBuf]) -> bool {
        if !self.mode.on() || self.started() {
            return false;
        }
        let host = Arc::new(Source::choose(self.mode, FED.get()));
        let mut mods_root = slashes(&root.to_string_lossy());
        while mods_root.len() > 1 && mods_root.ends_with('/') {
            mods_root.pop();
        }
        let list_path = list.map(|l| slashes(&l.to_string_lossy())).unwrap_or_default();
        {
            let mut t = self.lock();
            t.mods_root.clone_from(&mods_root);
            t.list_path.clone_from(&list_path);
            t.dev = dev.iter().map(|d| slashes(&d.to_string_lossy())).collect();
            t.dev_sigs = vec![None; t.dev.len()];
            t.started = true;
            let mut folders = std::mem::take(&mut t.folders);
            for f in &mut folders {
                t.place(f);
            }
            t.folders = folders;
        }
        *self.host.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&host));
        let me = Arc::clone(self);
        let thread_host = Arc::clone(&host);
        let made = std::thread::Builder::new()
            .name("lsmod-watch".into())
            .stack_size(STACK)
            .spawn(move || me.run(&thread_host));
        if made.is_err() {
            // (undone: the folders placed as before a start, the watch closed with its last reference)
            host_sys::log::warn(
                "mods: the thread that watches the mods folder could not be made: what changes there waits for the \
                 next start",
            );
            *self.host.lock().unwrap_or_else(PoisonError::into_inner) = None;
            let mut t = self.lock();
            t.started = false;
            for f in &mut t.folders {
                f.outside = false;
                f.rel.clear();
            }
            return false;
        }
        host_sys::log::info(&format!(
            "mods: watching {mods_root}{}{list_path}{} for changes while the game runs ({})",
            if list_path.is_empty() { "" } else { " and " },
            if dev.is_empty() { String::new() } else { format!(" and {} development mods' folders", dev.len()) },
            if host.told {
                "the builder's notices"
            } else if self.mode == Mode::Poll {
                "walked every 2 s: HOS_MODS_WATCH=poll"
            } else {
                "walked every 2 s: no builder watches it for the game"
            }
        ));
        true
    }

    /// The thread: waits on the notices, places each, and settles what has been quiet long enough.
    fn run(&self, host: &Source) {
        let mut last_walk = host_sys::time::now_ns();
        self.settle(host, true);
        let mut timeout: i32 = -1;
        loop {
            let walks = self.needs_walk(host);
            if walks {
                // (no notices for some of it: walked every POLL_MS)
                let due = last_walk + POLL_MS * 1_000_000 - host_sys::time::now_ns();
                let ms = if due <= 0 { 0 } else { i32::try_from(due / 1_000_000 + 1).unwrap_or(i32::MAX) };
                timeout = if timeout < 0 { ms } else { timeout.min(ms) };
            }
            host.wait(timeout, &mut |n| {
                let mut t = self.lock();
                t.notice(host_sys::time::now_ns(), &n);
            });
            let walk_all = walks && host_sys::time::now_ns() - last_walk >= POLL_MS * 1_000_000;
            if walk_all {
                last_walk = host_sys::time::now_ns();
            }
            timeout = self.settle(host, walk_all);
        }
    }

    fn needs_walk(&self, host: &Source) -> bool {
        let t = self.lock();
        !host.told || !t.dev.is_empty() || t.folders.iter().any(|f| f.outside)
    }

    /// One settle on the thread: planned under the lock, walked outside it, applied under it.
    fn settle(&self, host: &Source, walk_all: bool) -> i32 {
        self.settle_at(host_sys::time::now_ns(), walk_all, host.told, host.told)
    }

    /// One settle at `now`, with the notices the host has (`root_notify`, `list_notify`): the ms to the next look,
    /// -1 when nothing waits.
    fn settle_at(&self, now: i64, walk_all: bool, root_notify: bool, list_notify: bool) -> i32 {
        let plan = self.lock().plan(now, walk_all, root_notify, list_notify);
        let walked = plan.walk(self.walk.as_ref());
        let mut t = self.lock();
        let ms = t.apply(now, &plan, &walked);
        self.publish(&t);
        ms
    }

    /// One notice placed (the thread's; a test's).
    #[cfg(test)]
    fn notice_at(&self, now: i64, n: &Notice) {
        self.lock().notice(now, n);
    }

    /// The table placed under `root` and `list` as a start would, with no thread (a test's).
    #[cfg(test)]
    pub(crate) fn start_for_tests(&self, root: &str, list: &str, dev: &[&str]) {
        let mut t = self.lock();
        t.mods_root = root.to_owned();
        t.list_path = list.to_owned();
        t.dev = dev.iter().map(|&d| d.to_owned()).collect();
        t.dev_sigs = vec![None; dev.len()];
        t.started = true;
        let mut folders = std::mem::take(&mut t.folders);
        for f in &mut folders {
            t.place(f);
        }
        t.folders = folders;
    }

    /// A settle at `now` (a test's), with notices for both.
    #[cfg(test)]
    pub(crate) fn settle_for_tests(&self, now: i64) -> i32 {
        self.settle_at(now, false, true, true)
    }

    /// A notice at `now` (a test's).
    #[cfg(test)]
    pub(crate) fn notice_for_tests(&self, now: i64, rel: &str) {
        self.notice_at(now, &Notice::Root(rel.to_owned()));
    }

    /// The folder `root` of the script mod `id`, whose entry is `entry` (a path in it), watched for its reload; or,
    /// `root` `None`, `id`'s folder no longer watched (it was turned off). Main thread (the loader's).
    pub fn script(&self, id: &str, root: Option<&Path>, entry: Option<&str>) {
        let root = root.map(|r| r.to_string_lossy().into_owned());
        {
            let mut t = self.lock();
            t.script(id, root.as_deref(), entry);
            self.publish(&t);
        }
        if root.is_some() {
            self.wake(); // (its first walk: what it started with)
        }
    }

    /// A folder whose files the start serves (`module`: it has a content module), watched for its layers' rebuild.
    pub fn content(&self, root: &Path, module: bool) {
        if !self.mode.on() {
            return;
        }
        let mut t = self.lock();
        t.content(&root.to_string_lossy(), module);
    }

    /// Whether `id` is a folder script mod the watch knows (running, failed or stopped): one that can be reloaded.
    #[must_use]
    pub fn has(&self, id: &str) -> bool {
        self.lock().has(id)
    }

    /// A reload of `id` asked for (the inspector's Reload, the control bridge's `mod_reload`), made at the next
    /// frame's end: [`RequestError::NotWatched`] for what is no folder script mod, [`RequestError::Full`] with
    /// [`ASKED`] waiting. Asking again for one that waits is no new reload. Any thread; with the watching off too.
    pub fn request(&self, id: &str) -> Result<(), RequestError> {
        let mut t = self.lock();
        if !t.has(id) {
            return Err(RequestError::NotWatched(id.to_owned()));
        }
        let r = t.ask(id);
        self.publish(&t);
        r
    }

    /// Every watched folder mod's reload asked for (Shift+F8). Any thread.
    pub fn all(&self) {
        let mut t = self.lock();
        t.all();
        self.publish(&t);
    }

    /// A co-op room holds the mods (`on`) or lets one hold go: while any hold, nothing due is handed out; it waits.
    pub fn hold(&self, on: bool) {
        let now = self.held.fetch_add(if on { 1 } else { -1 }, Ordering::AcqRel) + if on { 1 } else { -1 };
        if now < 0 {
            self.held.store(0, Ordering::Release);
        }
        host_sys::log::info(&format!(
            "mods: {}",
            if on {
                "the co-op room holds the mods: what changes in the mods folder waits until it lets go"
            } else if now <= 0 {
                "the co-op room let the mods go: what changed in the mods folder applies now"
            } else {
                "the co-op room let go of one hold"
            }
        ));
    }

    /// Whether a co-op room holds the mods.
    #[must_use]
    pub fn held(&self) -> bool {
        self.held.load(Ordering::Acquire) > 0
    }

    /// What is due, handed to the main thread at the acquire phase (two loads while nothing is): nothing while a
    /// co-op room holds the mods.
    pub fn frame(&self, _main: &MainThread) -> Due {
        let files = self.files_due.load(Ordering::Acquire);
        let scripts = self.scripts_due.load(Ordering::Acquire);
        if !(files || scripts) || self.held() {
            return Due::default();
        }
        let mut t = self.lock();
        let due = t.take();
        self.publish(&t);
        due
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// A disk whose hashes the test sets.
    #[derive(Default)]
    struct FakeWalk {
        hashes: Mutex<HashMap<String, u64>>,
        shape: Mutex<u64>,
        list: Mutex<u64>,
        mod_shapes: Mutex<HashMap<String, u64>>,
    }

    impl FakeWalk {
        fn set(&self, dir: &str, h: u64) {
            self.hashes.lock().unwrap().insert(dir.to_owned(), h);
        }
    }

    impl Walk for FakeWalk {
        fn hash(&self, dir: &Path, _entry_top: Option<&str>, _limit: usize) -> u64 {
            *self.hashes.lock().unwrap().get(&*dir.to_string_lossy()).unwrap_or(&0)
        }
        fn file_sig(&self, _path: &Path) -> u64 {
            *self.list.lock().unwrap()
        }
        fn shape(&self, _root: &Path) -> u64 {
            *self.shape.lock().unwrap()
        }
        fn mod_shape(&self, dir: &Path) -> u64 {
            *self.mod_shapes.lock().unwrap().get(&*dir.to_string_lossy()).unwrap_or(&0)
        }
    }

    const MS: i64 = 1_000_000;

    fn watch() -> (Arc<Watch>, Arc<FakeWalk>) {
        let walk = Arc::new(FakeWalk::default());
        let w = Watch::with_walk(Mode::Notices, Arc::clone(&walk) as Arc<dyn Walk>);
        w.start_for_tests("/p/mods", "/p/profile.json", &[]);
        (w, walk)
    }

    fn due(w: &Watch) -> Due {
        w.frame(&MainThread::for_tests())
    }

    #[test]
    fn a_change_is_due_once_its_folder_is_quiet_and_its_hash_moved() {
        let (w, walk) = watch();
        walk.set("/p/mods/a/hud", 1);
        w.script("a/hud", Some(Path::new("/p/mods/a/hud")), Some("main.js"));
        // (its first walk: what it started with, not a change)
        assert_eq!(w.settle_for_tests(0), -1);
        assert!(due(&w).is_empty());
        // (an editor's writes: each notice pushes the quiet time on)
        walk.set("/p/mods/a/hud", 2);
        w.notice_for_tests(100 * MS, "a/hud/main.js");
        assert_eq!(w.settle_for_tests(200 * MS), 201, "the ms to the quiet time, and one");
        assert!(due(&w).is_empty());
        w.notice_for_tests(350 * MS, "a/hud/main.js");
        w.settle_for_tests(500 * MS);
        assert!(due(&w).is_empty(), "still not quiet: 150 ms since the last write");
        assert_eq!(w.settle_for_tests(650 * MS), -1);
        assert_eq!(due(&w).reloads, [("a/hud".to_owned(), Reason::Files)], "one reload for every write");
        assert!(due(&w).is_empty(), "taken once");
    }

    #[test]
    fn a_notice_whose_files_hash_the_same_reloads_nothing() {
        let (w, walk) = watch();
        walk.set("/p/mods/a/hud", 7);
        w.script("a/hud", Some(Path::new("/p/mods/a/hud")), Some("dist/main.js"));
        w.settle_for_tests(0);
        // (src/ with the entry in dist/: the host's walk leaves it out, so the hash holds)
        w.notice_for_tests(10 * MS, "a/hud/src/main.ts");
        w.settle_for_tests(400 * MS);
        assert!(due(&w).is_empty());
    }

    #[test]
    fn what_changed_is_placed_by_its_path() {
        let (w, walk) = watch();
        walk.set("/p/mods/a/hud", 1);
        w.script("a/hud", Some(Path::new("/p/mods/a/hud")), Some("main.js"));
        w.content(Path::new("/p/mods/grass"), false);
        w.settle_for_tests(0);
        // (a manifest: what a start makes, the mods folder looked at again, no reload)
        walk.set("/p/mods/a/hud", 2);
        w.notice_for_tests(MS, "a/hud/mod.toml");
        w.settle_for_tests(400 * MS);
        let d = due(&w);
        assert!(d.rescan && d.reloads.is_empty() && d.content.is_empty(), "{d:?}");
        // (a served file: the layers; a file elsewhere in a files mod: nothing of it)
        w.notice_for_tests(500 * MS, "grass/romfs/Model/x.bfres");
        w.notice_for_tests(500 * MS, "grass/readme.txt");
        w.settle_for_tests(900 * MS);
        let d = due(&w);
        assert_eq!(d.content, [PathBuf::from("/p/mods/grass")]);
        assert!(!d.rescan && !d.list);
        // (a folder made beside the mods: the mods folder looked at again; the list read again)
        w.notice_for_tests(1000 * MS, "new-mod");
        w.lock().notice(1000 * MS, &Notice::List);
        w.settle_for_tests(1400 * MS);
        let d = due(&w);
        assert!(d.rescan && d.list, "{d:?}");
    }

    #[test]
    fn lost_notices_look_at_everything_once() {
        let (w, walk) = watch();
        walk.set("/p/mods/a/hud", 1);
        w.script("a/hud", Some(Path::new("/p/mods/a/hud")), Some("main.js"));
        w.settle_for_tests(0);
        walk.set("/p/mods/a/hud", 2);
        w.lock().notice(10 * MS, &Notice::Overflow);
        w.settle_for_tests(400 * MS);
        let d = due(&w);
        assert!(d.rescan && d.list);
        assert_eq!(d.reloads, [("a/hud".to_owned(), Reason::Files)]);
    }

    #[test]
    fn a_walked_folder_counts_a_change_once_two_walks_agree() {
        let walk = Arc::new(FakeWalk::default());
        let w = Watch::with_walk(Mode::Poll, Arc::clone(&walk) as Arc<dyn Walk>);
        w.start_for_tests("/p/mods", "/p/profile.json", &[]);
        walk.set("/p/mods/a/hud", 1);
        w.script("a/hud", Some(Path::new("/p/mods/a/hud")), Some("main.js"));
        w.settle_at(0, true, false, false);
        walk.set("/p/mods/a/hud", 2);
        w.settle_at(2000 * MS, true, false, false);
        assert!(due(&w).is_empty(), "a build may still be writing");
        w.settle_at(4000 * MS, true, false, false);
        assert_eq!(due(&w).reloads, [("a/hud".to_owned(), Reason::Files)]);
        // (the shape and the list: changed between two walks)
        *walk.shape.lock().unwrap() = 9;
        *walk.list.lock().unwrap() = 9;
        w.settle_at(6000 * MS, true, false, false);
        let d = due(&w);
        assert!(d.rescan && d.list, "{d:?}");
    }

    #[test]
    fn a_request_names_a_watched_folder_mod_and_waits_once() {
        let (w, _) = watch();
        assert_eq!(w.request("a/hud"), Err(RequestError::NotWatched("a/hud".into())));
        w.script("a/hud", Some(Path::new("/p/mods/a/hud")), Some("main.js"));
        w.script("b/map", Some(Path::new("/p/mods/b/map")), Some("main.js"));
        assert_eq!(w.request("a/hud"), Ok(()));
        assert_eq!(w.request("a/hud"), Ok(()), "asked again: the same reload");
        w.all();
        assert_eq!(due(&w).reloads, [("a/hud".to_owned(), Reason::Request), ("b/map".to_owned(), Reason::Request)]);
        // (turned off: no longer watched)
        w.script("a/hud", None, None);
        assert!(!w.has("a/hud"));
        assert_eq!(w.request("a/hud").unwrap_err().code(), 1);
    }

    #[test]
    fn requests_past_the_limit_are_refused() {
        let (w, _) = watch();
        for i in 0..=ASKED {
            w.script(&format!("m/m{i}"), Some(Path::new(&format!("/p/mods/m/m{i}"))), Some("main.js"));
        }
        for i in 0..ASKED {
            assert_eq!(w.request(&format!("m/m{i}")), Ok(()));
        }
        assert_eq!(w.request(&format!("m/m{ASKED}")), Err(RequestError::Full));
    }

    #[test]
    fn a_hold_keeps_what_is_due_waiting() {
        let (w, _) = watch();
        w.script("a/hud", Some(Path::new("/p/mods/a/hud")), Some("main.js"));
        w.request("a/hud").unwrap();
        w.hold(true);
        assert!(due(&w).is_empty());
        w.hold(false);
        assert_eq!(due(&w).reloads.len(), 1);
    }

    #[test]
    fn a_mod_in_a_mods_folder_is_its_own() {
        let (w, walk) = watch();
        walk.set("/p/mods/pack", 1);
        walk.set("/p/mods/pack/inner", 1);
        w.script("p/outer", Some(Path::new("/p/mods/pack")), Some("main.js"));
        w.script("p/inner", Some(Path::new("/p/mods/pack/inner")), Some("main.js"));
        w.settle_for_tests(0);
        walk.set("/p/mods/pack/inner", 2);
        w.notice_for_tests(MS, "pack/inner/main.js");
        w.settle_for_tests(400 * MS);
        assert_eq!(due(&w).reloads, [("p/inner".to_owned(), Reason::Files)]);
    }

    /// The profile's layout: a manual mod's script edit reloads it, a served file rebuilds its layers, its code
    /// (`exefs/`, `sites.toml`) is a look at the mods again (whose code check offers Restart to apply), `profile.json`
    /// is read again, and a development mod's folder is walked: its script reloads, its code is a look again.
    #[test]
    fn the_profiles_mods_and_the_development_mods_are_watched() {
        let walk = Arc::new(FakeWalk::default());
        let w = Watch::with_walk(Mode::Notices, Arc::clone(&walk) as Arc<dyn Walk>);
        w.start_for_tests("/p/mods", "/p/profile.json", &["/dev/hud"]);
        walk.set("/p/mods/grass", 1);
        walk.set("/dev/hud", 1);
        w.script("a/grass", Some(Path::new("/p/mods/grass")), Some("main.js"));
        w.content(Path::new("/p/mods/grass"), false);
        w.script("a/hud", Some(Path::new("/dev/hud")), Some("main.js"));
        w.settle_at(0, true, true, true);
        assert!(due(&w).is_empty(), "the first walks: what it started with");
        // (a manual mod's script)
        walk.set("/p/mods/grass", 2);
        w.notice_for_tests(MS, "grass/main.js");
        w.settle_at(400 * MS, false, true, true);
        assert_eq!(due(&w).reloads, [("a/grass".to_owned(), Reason::Files)]);
        // (its served files)
        w.notice_for_tests(500 * MS, "grass/romfs/Model/x.bfres");
        w.settle_at(900 * MS, false, true, true);
        assert_eq!(due(&w).content, [PathBuf::from("/p/mods/grass")]);
        // (its code)
        for code in ["grass/exefs/main.ips", "grass/sites.toml"] {
            w.notice_for_tests(1000 * MS, code);
            w.settle_at(1400 * MS, false, true, true);
            let d = due(&w);
            assert!(d.rescan && d.reloads.is_empty(), "{code}: {d:?}");
        }
        // (the profile's list)
        w.lock().notice(1500 * MS, &Notice::List);
        w.settle_at(1900 * MS, false, true, true);
        assert!(due(&w).list);
        // (a development mod: its script walked, two walks alike)
        walk.set("/dev/hud", 2);
        w.settle_at(2000 * MS, true, true, true);
        w.settle_at(4000 * MS, true, true, true);
        assert_eq!(due(&w).reloads, [("a/hud".to_owned(), Reason::Files)]);
        // (its code: its shape)
        walk.mod_shapes.lock().unwrap().insert("/dev/hud".into(), 5);
        w.settle_at(6000 * MS, true, true, true);
        assert!(due(&w).rescan, "the development mod's code changed");
    }

    /// The notices are the builder's, or none: `poll`, a builder that does not watch and no builder at all walk.
    #[test]
    fn the_notices_are_the_builders_or_the_folders_are_walked() {
        let yes = Fed::new(Box::new(|| true));
        let no = Fed::new(Box::new(|| false));
        assert!(Source::choose(Mode::Notices, Some(&yes)).told);
        assert!(!Source::choose(Mode::Poll, Some(&yes)).told, "poll: walked though the builder would tell");
        assert!(!Source::choose(Mode::Notices, Some(&no)).told, "the builder said no");
        assert!(!Source::choose(Mode::Notices, None).told, "no builder");
        // (the builder's notices reach the thread's wait; the walk's own queue sleeps until a wake)
        let told = Source::choose(Mode::Notices, Some(&yes));
        yes.push([Notice::Root("a/main.js".into()), Notice::List]);
        let mut got = Vec::new();
        assert_eq!(told.wait(0, &mut |n| got.push(n)), 2);
        assert_eq!(got, [Notice::Root("a/main.js".into()), Notice::List]);
        let walked = Arc::new(Source::choose(Mode::Poll, Some(&yes)));
        let w = Arc::clone(&walked);
        let t = std::thread::spawn(move || w.wait(-1, &mut |_| {}));
        std::thread::sleep(std::time::Duration::from_millis(20));
        walked.wake();
        assert_eq!(t.join().unwrap(), 0, "woken, with nothing told");
        // (with no notices the thread walks the mods folder and the list too)
        let (w, _) = watch();
        assert!(w.needs_walk(&Source::choose(Mode::Notices, None)));
        assert!(!w.needs_walk(&Source::choose(Mode::Notices, Some(&yes))));
        // (end to end: a start with no builder's queue (FED, which no test of this crate sets) walks)
        assert!(FED.get().is_none());
        let walk = Arc::new(FakeWalk::default());
        let w = Watch::with_walk(Mode::Notices, Arc::clone(&walk) as Arc<dyn Walk>);
        assert!(w.start(Path::new("/p/mods"), Some(Path::new("/p/profile.json")), &[]));
        let host = w.host.lock().unwrap().clone().expect("started");
        assert!(!host.told && w.needs_walk(&host), "no builder: the mods folder and the list walked");
    }

    #[test]
    fn paths_are_compared_by_their_names() {
        assert_eq!(under("a/hud/main.js", "a/hud"), Some("main.js"));
        assert_eq!(under("a/hud", "a/hud"), Some(""));
        assert_eq!(under("a/hudx/main.js", "a/hud"), None);
        assert!(
            !start_part("mod.json")
                && start_part("mod.toml")
                && start_part("exefs/main.npdm")
                && !start_part("romfs/x")
        );
        assert!(first_is("romfs/a", "romfs") && !first_is("romfsx", "romfs"));
        assert_eq!(Mode::from_switch(Some("0")), Mode::Off);
        assert_eq!(Mode::from_switch(Some("poll")), Mode::Poll);
        assert_eq!(Mode::from_switch(None), Mode::Notices);
    }
}
