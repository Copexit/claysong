//! The module `claysong/storage` (spec 9.5, 9.6): each mod's own key-value data in three scopes, kept as files under
//! the user folder, never inside the game's own save files.
//!
//! ```text
//! <user>/modstore/global/<owner>~<name>.json                  storage.global: with the mod
//! <user>/modstore/profile/<list>/<owner>~<name>.json          storage.profile: with the mod list ("default", or
//!                                                             "list-" and the FNV-1a hash of the profile's
//!                                                             profile.json's path)
//! <user>/modstore/save/<user id>/slot_NN/<owner>~<name>.json  storage.save: with save slot NN (the one per-save
//!                                                             store: a mod's separate saves' slot NN is its
//!                                                             slot_NN/.profiles/<save profile>/, api::profiles)
//! ```
//!
//! A file, one a mod and a scope (format 1; `docs/modding/storage.md#on-the-disk`):
//!
//! ```text
//! {"format":1,"mod":"owner/name","modVersion":"1.2.0","scope":"save","slot":0,"dataVersion":3,"data":{
//! "key":<the value's JSON>,
//! ...
//! }}
//! ```
//!
//! Keys in byte order, one a line. A file from a newer version of the mod than the one running, or of a newer format,
//! is refused for this run (`NewerDataError`) and never written over; a file that is not one is kept aside as
//! `<file>.bad` and the scope starts empty.
//!
//! **Writes never wait for the disk** on the main thread: a write takes a snapshot of the scope (its values are shared,
//! so a snapshot is one pointer a key) and hands it to one writer thread, which makes the file's text and writes it
//! whole or not at all. The main thread reads the disk only when it is bounded and expected: a mod's global and profile
//! data when it starts, and the mods' data of a slot when the game loads that slot.
//!
//! **The save's moments.** The game's file system and save request tell [`StorageNotes`] about the save slots, from
//! any thread; [`Storage::frame`] acts on them at the next acquire phase. A save asked snapshots `storage.save`; the
//! save written commits that snapshot to the slot; a slot read makes the working data that slot's (what changed since
//! is dropped, as the game drops its own). The undo journal follows the same moments (save asked, saved, loaded), and
//! the items' grant queue follows what became of each slot's playthrough ([`SlotChange`], [`Storage::take_slot_changes`]).
//!
//! **Quotas** (spec 12.6), checked before anything changes: `storage.global` 16 MB a mod, `storage.profile` 4 MB a
//! mod and list, `storage.save` 4 MB a mod and slot, counted as each key's bytes and its value's JSON text; a key 1 to
//! 256 bytes, a scope at most 8192 keys.
//!
//! **Save flags** (`storage.save.flags`, ported from untested C): a mod's declared save flags, kept in the save scope's
//! data as one entry of the empty key, which no mod's key can be, so they are committed, read back and refused with
//! the rest of `storage.save`, and counted in its quota.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use game_sites::MainThread;
use strict_json::{Kind, Node};

use crate::disk::Disk;
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::journal::Journal;
use crate::json;
pub use crate::manifest::SettingScope as Scope;
use crate::manifest::{ModManifest, SaveFlag, SaveFlagKind, Version};

/// The most bytes of a key.
pub const KEY_BYTES: usize = 256;
/// Keys one scope holds, at most.
pub const KEYS: usize = 8192;
/// `storage.global`'s quota.
pub const GLOBAL_QUOTA: usize = 16 << 20;
/// `storage.profile`'s quota.
pub const PROFILE_QUOTA: usize = 4 << 20;
/// `storage.save`'s quota.
pub const SAVE_QUOTA: usize = 4 << 20;
/// The files' format.
pub const FORMAT: i64 = 1;
/// Global and profile data is written this long after its last change.
pub const FLUSH_NS: i64 = 1_000_000_000;
/// Save slots: `slot_00` to `slot_99`.
pub const SLOTS: i32 = 100;
/// The game's notes kept between two frames.
pub const NOTES: usize = 64;
/// Slots closed in one staged save before its Commit.
pub const STAGED_MAX: usize = 4;
/// A data version's highest.
pub const DATA_VERSION_MAX: i64 = 2_147_483_647;
/// A value's JSON text, at most (`LSAPI_VALUE_BYTES`).
pub const VALUE_BYTES: usize = 262_144;
/// A value's depth, at most (`LSAPI_VALUE_DEPTH`).
pub const VALUE_DEPTH: usize = 64;

const FLAGS_KEY: &str = "";

/// A mod's settings of a scope not read or written: the scope's file is refused (a newer version's), kept as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused;

/// A scope's quota.
#[must_use]
pub fn quota(s: Scope) -> usize {
    match s {
        Scope::Global => GLOBAL_QUOTA,
        Scope::Profile => PROFILE_QUOTA,
        Scope::Save => SAVE_QUOTA,
    }
}

/// A scope's file's largest size: its quota, each key escaped at worst and each line's punctuation, and the header.
#[must_use]
pub fn file_max(s: Scope) -> usize {
    quota(s) + KEYS * (6 * KEY_BYTES + 8) + 4096
}

/// What the game did to a save slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// The game asked for a save: each mod's `storage.save` is taken as it is now.
    Request,
    /// The game opened a slot's `progress.sav` to read it: it loads that slot.
    Read(i32),
    /// The game's save of a slot is done: the data taken at the request is committed to it.
    Written(i32),
    /// The game made a slot anew: a new playthrough there.
    Created(i32),
    /// The game deleted a slot: its mod data goes too.
    Deleted(i32),
    /// In a staged save, the slot's file closed whole, its Commit to come: the data kept for it.
    Staged(i32),
    /// That staged save is no save any more: what was kept for the slot is dropped.
    Unstaged(i32),
}

/// What became of a save slot's playthrough, for the items' grant queue (`services::items`), in the notes' order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotChange {
    /// The slot was deleted.
    Gone(i32),
    /// A new playthrough is in the slot: a new game made there, or a new game not yet saved saved into it.
    New(i32),
    /// The playthrough of slot `from` (the one played) was saved into slot `to`, which held another or none.
    Copied {
        /// The slot it was loaded or last saved as.
        from: i32,
        /// The slot it was saved into.
        to: i32,
    },
}

/// The most slot changes kept between two reads of them (more are dropped, oldest first).
const SLOT_CHANGES: usize = 64;

/// The slot a save path names, or `None`: `rel` is a path inside the save folder (`"slot_00/progress.sav"`; `/` or
/// `\`), `file` for the slot's `progress.sav` (any case), else the slot's folder itself.
#[must_use]
pub fn slot_of(rel: &str, file: bool) -> Option<i32> {
    let rel = rel.trim_start_matches(['/', '\\']);
    let rest = rel.strip_prefix("slot_")?;
    let digits = rest.bytes().take(3).take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let n: i32 = rest[..digits].parse().ok()?;
    if n >= SLOTS {
        return None;
    }
    let after = &rest[digits..];
    if !file {
        return (after.is_empty() || after == "/" || after == "\\").then_some(n);
    }
    let name = after.strip_prefix(['/', '\\'])?;
    name.eq_ignore_ascii_case("progress.sav").then_some(n)
}

/// The game's notes about its saves, from any thread; acted on at the next frame.
#[derive(Clone, Default)]
pub struct StorageNotes {
    shared: Arc<NotesShared>,
}

#[derive(Default)]
struct NotesShared {
    watching: AtomicBool,
    notes: Mutex<(VecDeque<Note>, usize)>,
}

impl StorageNotes {
    /// Whether any mod's storage is open (the notes are wanted): one relaxed load.
    #[must_use]
    pub fn watching(&self) -> bool {
        self.shared.watching.load(Ordering::Relaxed)
    }

    /// What the game did. Cheap: queued (the oldest of more than [`NOTES`] dropped, and the log says so).
    pub fn note(&self, n: Note) {
        if !self.watching() {
            return;
        }
        if let Note::Read(s)
        | Note::Written(s)
        | Note::Created(s)
        | Note::Deleted(s)
        | Note::Staged(s)
        | Note::Unstaged(s) = n
            && !(0..SLOTS).contains(&s)
        {
            return;
        }
        let mut g = self.shared.notes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if g.0.len() == NOTES {
            g.0.pop_front();
            g.1 += 1;
        }
        g.0.push_back(n);
    }

    fn take(&self) -> (Vec<Note>, usize) {
        let mut g = self.shared.notes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let lost = std::mem::take(&mut g.1);
        (g.0.drain(..).collect(), lost)
    }
}

/// One scope's data: its entries by key (bytes order), what they add up to, its data version, the version that wrote
/// it. Cloned for a snapshot: the values are shared.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Data {
    map: BTreeMap<String, Arc<str>>,
    bytes: usize,
    data_version: i64,
    ver: Version,
}

impl Data {
    fn put(&mut self, k: &str, v: Arc<str>) {
        let add = k.len() + v.len();
        if let Some(old) = self.map.insert(k.to_owned(), v) {
            self.bytes -= k.len() + old.len();
        }
        self.bytes += add;
    }

    fn remove(&mut self, k: &str) -> bool {
        match self.map.remove(k) {
            Some(old) => {
                self.bytes -= k.len() + old.len();
                true
            }
            None => false,
        }
    }

    fn touched(&self) -> bool {
        !self.map.is_empty() || self.data_version != 0
    }
}

#[derive(Debug, Clone, Default)]
struct ScopeData {
    d: Data,
    /// `NewerDataError`: its file is a newer version's (or format's), kept as it is and never written: (why, version).
    refused: Option<(String, String)>,
    dirty: bool,
    changed_at: i64,
    touched: bool,
}

#[derive(Debug, Default)]
struct Staged {
    slot: i32,
    refused: bool,
    touched: bool,
    d: Data,
}

#[derive(Debug)]
struct Store {
    id: String,
    file: String,
    ver: Version,
    attached: bool,
    sc: [ScopeData; 3],
    pending: Option<Data>,
    staged: Vec<Staged>,
    base: Option<(i32, Data)>,
    base_refused: Option<(i32, (String, String))>,
}

fn idx(s: Scope) -> usize {
    match s {
        Scope::Global => 0,
        Scope::Profile => 1,
        Scope::Save => 2,
    }
}

/// Whether a file name is one of Windows' device names before its first `.`: such a name opens the device.
pub(crate) fn device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    ["con", "prn", "aux", "nul"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && (b'1'..=b'9').contains(&stem.as_bytes()[3]))
}

/// `"owner/name"` as its files' name: `"owner~name.json"` (a device's name gets `_` first, which no id begins with).
#[must_use]
pub fn file_name(id: &str) -> String {
    let f: String = format!("{id}.json").chars().map(|c| if matches!(c, '/' | '\\' | ':') { '~' } else { c }).collect();
    if device_name(&f) { format!("_{f}") } else { f }
}

/// Where the stores are, and what names the profile and the save folder.
pub struct StorageConfig {
    /// The files.
    pub disk: Arc<dyn Disk>,
    /// `<user>/modstore`.
    pub root: PathBuf,
    /// Where the per-save stores go (`save/<uid>/slot_NN/`) when not under `root`: `<profile>/saves/modstore`, a
    /// launcher profile's, so two profiles' slot 0 never share a mod's save data. `None`: under `root`, as before.
    pub save_root: Option<PathBuf>,
    /// The save profile the run plays in when it is a mod's own (`api::profiles`, its folder's name): its slots' data
    /// is `slot_NN/.profiles/<it>/` of the one per-save store, never a store of the profile's tree. `None`: the
    /// player's own saves.
    pub save_profile: Option<String>,
    /// The profile's `profile.json`'s path (`LONGSHOT_PROFILE`'s), when the run has a profile.
    pub mods_list: Option<String>,
    /// The save folder's last part (the user id), `None` before the game mounted its saves ("default").
    pub save_user: Box<dyn Fn() -> Option<String> + Send + Sync>,
}

impl StorageConfig {
    /// The profile's folder name and what it stands for: `("default", "default")`, or `"list-"` and 16 hex digits of
    /// the FNV-1a hash of the list's path (`/` for `\`).
    #[must_use]
    pub fn profile(&self) -> (String, String) {
        match self.mods_list.as_deref().filter(|l| !l.is_empty()) {
            None => ("default".into(), "default".into()),
            Some(l) => {
                let label = l.replace('\\', "/");
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for b in label.bytes() {
                    h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
                }
                (format!("list-{h:016x}"), label)
            }
        }
    }

    fn scope_path(&self, file: &str, sc: Scope, slot: i32) -> PathBuf {
        match sc {
            Scope::Global => self.root.join("global").join(file),
            Scope::Profile => self.root.join("profile").join(self.profile().0).join(file),
            Scope::Save => self.slot_dir(slot).join(file),
        }
    }

    fn slot_dir(&self, slot: i32) -> PathBuf {
        let user = (self.save_user)().unwrap_or_else(|| "default".into());
        let slot =
            self.save_root.as_ref().unwrap_or(&self.root).join("save").join(user).join(format!("slot_{slot:02}"));
        match &self.save_profile {
            Some(p) => slot.join(crate::profiles::DIR).join(p),
            None => slot,
        }
    }
}

// ---- the files' text ----

/// A JSON string as the stores write one: `"` and `\` escaped, `\n`, `\t` and `\r` by their letter, other control
/// characters as `\u00XX`.
fn store_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn file_text(id: &str, ver: Version, sc: Scope, slot: i32, profile: &str, d: &Data) -> String {
    let mut t = String::with_capacity(d.bytes + 256);
    t.push_str(&format!("{{\"format\":{FORMAT},\"mod\":"));
    store_string(&mut t, id);
    t.push_str(",\"modVersion\":");
    store_string(&mut t, &ver.to_string());
    t.push_str(&format!(",\"scope\":\"{}\"", sc.name()));
    if sc == Scope::Save {
        t.push_str(&format!(",\"slot\":{slot}"));
    }
    if sc == Scope::Profile {
        t.push_str(",\"profile\":");
        store_string(&mut t, profile);
    }
    t.push_str(&format!(",\"dataVersion\":{},\"data\":{{", d.data_version));
    for (i, (k, v)) in d.map.iter().enumerate() {
        t.push_str(if i > 0 { ",\n" } else { "\n" });
        store_string(&mut t, k);
        t.push(':');
        t.push_str(v);
    }
    t.push_str(if d.map.is_empty() { "}}\n" } else { "\n}}\n" });
    t
}

fn depth(n: &Node) -> usize {
    match &n.kind {
        Kind::Array(a) => 1 + a.iter().map(depth).max().unwrap_or(0),
        Kind::Object(o) => 1 + o.iter().map(|(_, v)| depth(v)).max().unwrap_or(0),
        _ => 0,
    }
}

fn whole(n: &Node, lo: i64, hi: i64) -> Option<i64> {
    n.as_f64().filter(|v| v.fract() == 0.0 && *v >= lo as f64 && *v <= hi as f64).map(|v| v as i64)
}

/// `"%u.%u.%u"` as the C's `sscanf` read it: three numbers, what follows them aside.
fn loose_version(s: &str) -> Option<Version> {
    let mut parts = s.splitn(3, '.');
    let mut num = |last: bool| -> Option<u32> {
        let p = parts.next()?;
        let d: String = p.chars().take_while(char::is_ascii_digit).collect();
        if d.is_empty() || (!last && d.len() != p.len()) {
            return None;
        }
        d.parse().ok()
    };
    Some(Version::new(num(false)?, num(false)?, num(true)?))
}

/// A file's `"format"`, read before anything else of it (`None`: none found, or not a JSON object): a newer format's
/// file may have a shape this reader does not know, and is refused as newer.
fn format_of(root: &Node) -> Option<i64> {
    whole(root.get("format")?, 0, i64::MAX / 2)
}

struct Parsed {
    d: Data,
    format: i64,
    has_ver: bool,
}

fn parse_file(text: &str, root: &Node) -> Result<Parsed, String> {
    let Kind::Object(members) = &root.kind else { return Err("it is not a JSON object".into()) };
    let mut p = Parsed { d: Data::default(), format: 0, has_ver: false };
    let (mut has_format, mut has_data) = (false, false);
    for (name, v) in members {
        match name.as_str() {
            "format" => {
                p.format = whole(v, 0, 1_000_000).ok_or("its \"format\" is not a number")?;
                has_format = true;
            }
            "modVersion" => {
                p.d.ver = v.as_str().and_then(loose_version).ok_or("its \"modVersion\" is not a version")?;
                p.has_ver = true;
            }
            "dataVersion" => {
                p.d.data_version = whole(v, 0, DATA_VERSION_MAX).ok_or("its \"dataVersion\" is not a number")?
            }
            "data" => {
                let Kind::Object(entries) = &v.kind else { return Err("its \"data\" is not an object".into()) };
                has_data = true;
                for (key, val) in entries {
                    // (the empty key is the save flags': no mod's key can be it)
                    if key.len() > KEY_BYTES {
                        return Err(format!("a key of its \"data\" is longer than {KEY_BYTES} bytes"));
                    }
                    let raw = val.raw(text);
                    if depth(val) > VALUE_DEPTH || raw.len() > VALUE_BYTES {
                        let k: String = key.chars().take(40).collect();
                        return Err(format!("the value of \"{k}\" is deeper or bigger than a value may be"));
                    }
                    if p.d.map.len() >= KEYS && !p.d.map.contains_key(key) {
                        return Err(format!("it has more than {KEYS} keys"));
                    }
                    // (a key twice: the later one counts, as JSON.parse has it)
                    p.d.put(key, Arc::from(raw));
                }
            }
            _ => {} // ("mod", "scope", "slot", "profile" are for people; unknown ones are a newer format's)
        }
    }
    if !has_format || !has_data {
        return Err(format!("it has no \"{}\"", if has_format { "data" } else { "format" }));
    }
    Ok(p)
}

// ---- the writer ----

#[derive(Clone)]
enum Job {
    Write { path: PathBuf, id: String, ver: Version, sc: Scope, slot: i32, profile: String, d: Data },
    DeleteDir(PathBuf),
    DeleteFile(PathBuf),
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    busy: bool,
    current: Option<Job>,
    started: bool,
}

struct WriterShared {
    q: Mutex<Queue>,
    work: Condvar,
    done: Condvar,
    disk: Arc<dyn Disk>,
    /// The global and profile scopes whose write failed, (mod, scope): made dirty again at the next hand-over, so
    /// a failed write is tried again (a second later), not lost until the mod's next change.
    failed: Mutex<Vec<(String, Scope)>>,
}

/// A job done: `false` when a write failed.
fn run_job(disk: &dyn Disk, j: &Job) -> bool {
    match j {
        Job::DeleteDir(dir) => {
            // (only the mods' files are here; a folder or a symlink is not ours and is left, never followed)
            for e in disk.list(dir).unwrap_or_default() {
                if let (Some(n), crate::disk::EntryKind::File) = (e.name, e.kind) {
                    disk.remove_file(&dir.join(n));
                }
            }
            disk.remove_dir(dir);
        }
        Job::DeleteFile(p) => {
            disk.remove_file(p);
        }
        Job::Write { path, id, ver, sc, slot, profile, d } => {
            let text = file_text(id, *ver, *sc, *slot, profile, d);
            if let Some(parent) = path.parent() {
                disk.make_dirs(parent);
            }
            if !disk.write_atomic(path, text.as_bytes()) {
                host_sys::log::warn(&format!(
                    "mod storage: {id}: {} could not be written: the last copy on the disk stays",
                    path.display()
                ));
                return false;
            }
        }
    }
    true
}

impl WriterShared {
    /// A job run; a global or profile write that failed noted for the next hand-over.
    fn ran(&self, j: &Job) {
        if !run_job(self.disk.as_ref(), j)
            && let Job::Write { id, sc: sc @ (Scope::Global | Scope::Profile), .. } = j
        {
            let mut f = self.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !f.iter().any(|(i, s)| i == id && s == sc) {
                f.push((id.clone(), *sc));
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.q.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn worker(self: Arc<Self>) {
        loop {
            let job = {
                let mut q = self.lock();
                while q.jobs.is_empty() {
                    q = self.work.wait(q).unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                q.busy = true;
                let job = q.jobs.pop_front().expect("a job");
                q.current = Some(job.clone());
                job
            };
            self.ran(&job);
            let mut q = self.lock();
            q.busy = false;
            q.current = None;
            self.done.notify_all();
        }
    }

    /// A job to the writer: a write over a queued write of the same file (with no delete of it or its folder after
    /// it) replaces it.
    fn enqueue(self: &Arc<Self>, j: Job) {
        let mut q = self.lock();
        if !q.started {
            let me = Arc::clone(self);
            q.started = std::thread::Builder::new()
                .name("lsmod-store".into())
                .stack_size(256 << 10)
                .spawn(move || me.worker())
                .is_ok();
        }
        if !q.started {
            drop(q);
            host_sys::log::warn("mod storage: the writer thread could not start: writing on this thread");
            self.ran(&j);
            return;
        }
        if let Job::Write { path, .. } = &j {
            let mut same = None;
            for (k, x) in q.jobs.iter().enumerate() {
                match x {
                    Job::Write { path: p, .. } if p == path => same = Some(k),
                    Job::DeleteDir(d) if path.starts_with(d) => same = None,
                    Job::DeleteFile(p) if p == path => same = None,
                    _ => {}
                }
            }
            if let Some(k) = same {
                q.jobs[k] = j;
                return;
            }
        }
        q.jobs.push_back(j);
        self.work.notify_one();
    }

    /// What the writer will leave in `path`, when a job for it waits: `Some(Some(data))` a write, `Some(None)` a
    /// delete, `None` nothing waits (the disk has it).
    fn peek(&self, path: &Path) -> Option<Option<Data>> {
        let q = self.lock();
        let mut found = None;
        for x in q.current.iter().chain(q.jobs.iter()) {
            match x {
                Job::Write { path: p, d, .. } if p == path => found = Some(Some(d.clone())),
                Job::DeleteDir(dir) if path.starts_with(dir) => found = Some(None),
                Job::DeleteFile(p) if p == path => found = Some(None),
                _ => {}
            }
        }
        found
    }

    /// Up to `timeout_ns` waiting for the queue to be written: `true` when it is.
    fn wait(&self, timeout_ns: i64) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_nanos(timeout_ns.max(0) as u64);
        let mut q = self.lock();
        while (q.busy || !q.jobs.is_empty()) && q.started {
            let now = std::time::Instant::now();
            if now >= until {
                return false;
            }
            q = self.done.wait_timeout(q, until - now).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
        true
    }
}

// ---- the stores ----

struct Inner {
    cfg: StorageConfig,
    stores: Vec<Store>,
    cur_slot: Option<i32>,
    title_was: bool,
    title_seen: bool,
    loaded_pending: bool,
    loaded_slot: Option<i32>,
    save_serial: u32,
    slot_changes: VecDeque<SlotChange>,
}

/// The storage service.
pub struct Storage {
    inner: Arc<Mutex<Inner>>,
    writer: Arc<WriterShared>,
    notes: StorageNotes,
}

/// A handle that writes everything kept so far and waits for the disk, from any thread (the game's close).
#[derive(Clone)]
pub struct FlushHandle {
    inner: Arc<Mutex<Inner>>,
    writer: Arc<WriterShared>,
    notes: StorageNotes,
}

impl FlushHandle {
    /// Every change kept so far handed to the writer (the notes not yet acted on, first), then up to `timeout_ns`
    /// waiting for it to be on the disk.
    pub fn flush(&self, timeout_ns: i64, journal: Option<&mut Journal>) {
        if !self.notes.watching() {
            return;
        }
        {
            let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.act_on_notes(&self.notes, &self.writer, journal);
            inner.hand_over(&self.writer, true, 0);
        }
        if !self.writer.wait(timeout_ns) {
            host_sys::log::warn(
                "mod storage: the writer had not finished when the game closed: the files it had not written keep their last copy",
            );
        }
    }
}

fn newer_data(sc: Scope, why: &str, ver: &str) -> ApiError {
    ApiError::new(ErrorClass::NewerData, why).with_field(0, sc.name()).with_field(1, ver)
}

fn check_key(key: &str) -> ApiResult<()> {
    if (1..=KEY_BYTES).contains(&key.len()) {
        Ok(())
    } else {
        Err(ApiError::argument(format!("a key is 1 to {KEY_BYTES} bytes of text (this one is {})", key.len())))
    }
}

impl Inner {
    fn find(&self, id: &str) -> Option<usize> {
        self.stores.iter().position(|s| s.id == id)
    }

    /// A store for the mod, its global and profile data read (judged against `ver` when `attached`).
    fn make(&mut self, writer: &WriterShared, id: &str, ver: Version, attached: bool) -> usize {
        let mut s = Store {
            id: id.to_owned(),
            file: file_name(id),
            ver,
            attached,
            sc: Default::default(),
            pending: None,
            staged: Vec::new(),
            base: None,
            base_refused: None,
        };
        for sc in [Scope::Global, Scope::Profile] {
            let path = self.cfg.scope_path(&s.file, sc, 0);
            let (d, refused) = self.load_file(&s, sc, &path);
            s.sc[idx(sc)].d = d;
            s.sc[idx(sc)].refused = refused;
        }
        self.stores.push(s);
        let k = self.stores.len() - 1;
        if let Some(slot) = self.cur_slot {
            self.work_from_slot(writer, k, slot);
        }
        k
    }

    /// A scope's file read (empty when there is none). A newer version's or format's is refused (kept, never
    /// written); one that is not ours is put aside as `<file>.bad`. Logged.
    fn load_file(&self, s: &Store, sc: Scope, path: &Path) -> (Data, Option<(String, String)>) {
        let disk = &self.cfg.disk;
        let text = match disk.read(path, file_max(sc)) {
            Ok(t) => t,
            Err(crate::disk::DiskError::Missing) => return (Data::default(), None),
            Err(e) => {
                host_sys::log::warn(&format!(
                    "mod storage: {}: storage.{} cannot be read ({e}): it is kept, and not used or written this session",
                    s.id,
                    sc.name()
                ));
                return (
                    Data::default(),
                    Some((format!("its data cannot be read ({e}): it is kept as it is"), "unknown".into())),
                );
            }
        };
        let text = String::from_utf8_lossy(&text).into_owned();
        let rules = strict_json::Rules { depth: VALUE_DEPTH + 2, ..strict_json::Rules::VALUE };
        let root = strict_json::parse(&text, rules);
        let newer = |f: i64| {
            format!(
                "its data was written by a newer Claysong (storage format {f}): it is kept as it is and not read (update Claysong)"
            )
        };
        if let Ok(r) = &root
            && let Some(f) = format_of(r).filter(|&f| f > FORMAT)
        {
            let why = newer(f);
            host_sys::log::warn(&format!("mod storage: {}: storage.{}: {why}", s.id, sc.name()));
            return (Data::default(), Some((why, "unknown".into())));
        }
        let parsed = root.map_err(|e| e.what).and_then(|r| parse_file(&text, &r));
        let p = match parsed {
            Ok(p) => p,
            Err(why) => {
                let bad = PathBuf::from(format!("{}.bad", path.display()));
                let moved = disk.rename(path, &bad);
                host_sys::log::warn(&format!(
                    "mod storage: {}: {} is not a storage file ({why}): {}, and storage.{} starts empty",
                    s.id,
                    path.display(),
                    if moved { "kept aside as .bad" } else { "left where it is (it could not be moved aside)" },
                    sc.name()
                ));
                return if moved {
                    (Data::default(), None)
                } else {
                    (
                        Data::default(),
                        Some((format!("its file is not one Claysong can read ({why})"), "unknown".into())),
                    )
                };
            }
        };
        let have = p.d.ver.to_string();
        let ver = if p.has_ver { have.clone() } else { "unknown".into() };
        let why = if p.format > FORMAT {
            newer(p.format)
        } else if s.attached && p.has_ver && p.d.ver > s.ver {
            format!(
                "its data was written by version {have} of this mod, newer than the {} running: it is kept as it is and not read (update the mod)",
                s.ver
            )
        } else {
            return (p.d, None);
        };
        host_sys::log::warn(&format!("mod storage: {}: storage.{}: {why}", s.id, sc.name()));
        (Data::default(), Some((why, ver)))
    }

    /// The slot's committed data into the store's base (from memory, the writer's queue or the disk).
    fn load_base(&mut self, writer: &WriterShared, k: usize, slot: i32) {
        if self.stores[k].base.as_ref().is_some_and(|b| b.0 == slot)
            || self.stores[k].base_refused.as_ref().is_some_and(|b| b.0 == slot)
        {
            return;
        }
        self.stores[k].base = None;
        self.stores[k].base_refused = None;
        let path = self.cfg.scope_path(&self.stores[k].file, Scope::Save, slot);
        match writer.peek(&path) {
            Some(Some(d)) => self.stores[k].base = Some((slot, d)),
            Some(None) => self.stores[k].base = Some((slot, Data::default())),
            None => {
                let (d, refused) = self.load_file(&self.stores[k], Scope::Save, &path);
                match refused {
                    Some(r) => self.stores[k].base_refused = Some((slot, r)),
                    None => self.stores[k].base = Some((slot, d)),
                }
            }
        }
    }

    /// `storage.save` becomes `slot`'s committed data (the game loaded it).
    fn work_from_slot(&mut self, writer: &WriterShared, k: usize, slot: i32) {
        self.stores[k].pending = None;
        self.load_base(writer, k, slot);
        let s = &mut self.stores[k];
        let w = &mut s.sc[2];
        w.refused = s.base_refused.as_ref().filter(|b| b.0 == slot).map(|b| b.1.clone());
        w.d = if w.refused.is_some() {
            Data::default()
        } else {
            s.base.as_ref().map(|b| b.1.clone()).unwrap_or_default()
        };
        w.touched = w.d.touched();
    }

    fn work_empty(&mut self, k: usize) {
        let s = &mut self.stores[k];
        s.pending = None;
        s.sc[2] = ScopeData::default();
    }

    fn write_scope(&self, writer: &Arc<WriterShared>, k: usize, sc: Scope, slot: i32, mut d: Data) {
        let s = &self.stores[k];
        d.ver = s.ver;
        let (_, profile) = self.cfg.profile();
        let path = self.cfg.scope_path(&s.file, sc, slot);
        writer.enqueue(Job::Write { path, id: s.id.clone(), ver: s.ver, sc, slot, profile, d });
    }

    /// The mod's `storage.save` file of `slot` removed, in order with the writer's other jobs: a save that keeps
    /// nothing of this playthrough must not leave another playthrough's file there.
    fn delete_scope_file(&mut self, writer: &Arc<WriterShared>, k: usize, slot: i32) {
        let path = self.cfg.scope_path(&self.stores[k].file, Scope::Save, slot);
        writer.enqueue(Job::DeleteFile(path));
        if self.stores[k].base.as_ref().is_some_and(|b| b.0 == slot) {
            self.stores[k].base = None;
        }
    }

    fn stage(&mut self, k: usize, slot: i32) {
        let s = &mut self.stores[k];
        s.staged.retain(|x| x.slot != slot);
        if s.staged.len() >= STAGED_MAX {
            host_sys::log::warn(&format!(
                "mod storage: {}: more than {STAGED_MAX} slots saved before a Commit: slot {}'s data is not kept",
                s.id, s.staged[0].slot
            ));
            s.staged.remove(0);
        }
        let d = s.pending.take().unwrap_or_else(|| s.sc[2].d.clone());
        s.staged.push(Staged { slot, refused: s.sc[2].refused.is_some(), touched: s.sc[2].touched, d });
    }

    /// `storage.save` committed to `slot`: what a staged save's close kept for it, else the snapshot of the game's
    /// save request (or the data now, when no request was seen).
    fn commit(&mut self, writer: &Arc<WriterShared>, k: usize, slot: i32) {
        let s = &mut self.stores[k];
        let (d, refused, touched) = match s.staged.iter().position(|x| x.slot == slot) {
            Some(i) => {
                let x = s.staged.remove(i);
                (x.d, x.refused, x.touched)
            }
            None => (s.pending.take().unwrap_or_else(|| s.sc[2].d.clone()), s.sc[2].refused.is_some(), s.sc[2].touched),
        };
        if refused {
            // (a newer version's data: kept on the disk as it is, in the slot it was read from)
            if !s.base_refused.as_ref().is_some_and(|b| b.0 == slot) {
                let from = s.base_refused.as_ref().map_or(-1, |b| b.0);
                host_sys::log::warn(&format!(
                    "mod storage: {}: storage.save is a newer version's, read from slot {from}: it stays there, and slot {slot} keeps none of this mod's data",
                    s.id
                ));
                self.delete_scope_file(writer, k, slot);
            }
            return;
        }
        let base_has = s.base.as_ref().is_some_and(|b| b.0 == slot && b.1.touched());
        if !touched && !base_has {
            self.delete_scope_file(writer, k, slot); // (nothing to keep: no file made, and none left of another's)
            return;
        }
        s.base = Some((slot, d.clone()));
        s.base_refused = None;
        self.write_scope(writer, k, Scope::Save, slot, d);
    }

    fn act(&mut self, writer: &Arc<WriterShared>, n: Note, journal: Option<&mut Journal>) {
        match n {
            Note::Request => {
                if let Some(j) = journal {
                    j.save_asked();
                }
                for s in &mut self.stores {
                    s.pending = Some(s.sc[2].d.clone());
                }
            }
            Note::Read(slot) => {
                if let Some(j) = journal {
                    j.loaded(slot);
                }
                for k in 0..self.stores.len() {
                    self.work_from_slot(writer, k, slot);
                }
                self.cur_slot = Some(slot);
                self.loaded(Some(slot));
            }
            Note::Written(slot) => {
                if let Some(j) = journal {
                    j.saved(slot);
                }
                for k in 0..self.stores.len() {
                    self.commit(writer, k, slot);
                }
                match self.cur_slot {
                    None => self.slot_changed(SlotChange::New(slot)),
                    Some(c) if c != slot => self.slot_changed(SlotChange::Copied { from: c, to: slot }),
                    Some(_) => (),
                }
                self.cur_slot = Some(slot);
            }
            Note::Staged(slot) => {
                for k in 0..self.stores.len() {
                    self.stage(k, slot);
                }
            }
            Note::Unstaged(slot) => {
                for s in &mut self.stores {
                    s.staged.retain(|x| x.slot != slot);
                }
            }
            Note::Created(slot) => {
                // (a slot made anew while another one's playthrough is loaded: a new game there, whose data starts
                // empty. The game remaking the slot it plays, or a new game's first save, keeps the data)
                if self.cur_slot.is_none_or(|c| c == slot) {
                    return;
                }
                if let Some(j) = journal {
                    j.playthrough_gone();
                }
                self.slot_changed(SlotChange::New(slot));
                for k in 0..self.stores.len() {
                    self.work_empty(k);
                }
                self.cur_slot = None;
                self.loaded(None);
            }
            Note::Deleted(slot) => {
                self.slot_changed(SlotChange::Gone(slot));
                writer.enqueue(Job::DeleteDir(self.cfg.slot_dir(slot)));
                for s in &mut self.stores {
                    s.staged.retain(|x| x.slot != slot);
                    if s.base.as_ref().is_some_and(|b| b.0 == slot) {
                        s.base = None;
                    }
                }
                if self.cur_slot == Some(slot) {
                    self.cur_slot = None;
                }
            }
        }
    }

    fn slot_changed(&mut self, c: SlotChange) {
        if self.slot_changes.len() == SLOT_CHANGES {
            self.slot_changes.pop_front();
        }
        self.slot_changes.push_back(c);
    }

    fn loaded(&mut self, slot: Option<i32>) {
        self.save_serial = self.save_serial.wrapping_add(1);
        self.loaded_pending = true;
        self.loaded_slot = slot;
    }

    fn act_on_notes(&mut self, notes: &StorageNotes, writer: &Arc<WriterShared>, mut journal: Option<&mut Journal>) {
        let (got, lost) = notes.take();
        if lost > 0 {
            host_sys::log::warn(&format!(
                "mod storage: {lost} of the game's save notes were lost (more than {NOTES} in a frame)"
            ));
        }
        for n in got {
            self.act(writer, n, journal.as_deref_mut());
        }
    }

    /// The global and profile data that changed handed to the writer: all of it (`now`), or what has been quiet for
    /// [`FLUSH_NS`].
    fn hand_over(&mut self, writer: &Arc<WriterShared>, now: bool, t: i64) {
        // (a write that failed: its scope dirty again, written again once quiet, or now)
        let failed = std::mem::take(&mut *writer.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        for (id, sc) in failed {
            if let Some(k) = self.find(&id) {
                let c = &mut self.stores[k].sc[idx(sc)];
                if !c.dirty {
                    c.dirty = true;
                    c.changed_at = t;
                }
            }
        }
        for k in 0..self.stores.len() {
            for sc in [Scope::Global, Scope::Profile] {
                let c = &self.stores[k].sc[idx(sc)];
                if !c.dirty || c.refused.is_some() || (!now && t - c.changed_at < FLUSH_NS) {
                    continue;
                }
                let d = c.d.clone();
                self.stores[k].sc[idx(sc)].dirty = false;
                self.write_scope(writer, k, sc, 0, d);
            }
        }
    }

    /// The mod's scope, or `NewerDataError` (its fields: the scope, the version that wrote it) when its data is
    /// refused. A store for a mod not attached (a test's) is made at version 0.0.0.
    fn enter(&mut self, writer: &WriterShared, id: &str, sc: Scope) -> ApiResult<usize> {
        let k = match self.find(id) {
            Some(k) => k,
            None => self.make(writer, id, Version::default(), false),
        };
        if let Some((why, ver)) = &self.stores[k].sc[idx(sc)].refused {
            return Err(newer_data(sc, why, ver));
        }
        Ok(k)
    }

    /// `key`'s value put into the scope, checked against the scope's keys and quota first: nothing changes when it
    /// is refused.
    fn put(&mut self, k: usize, sc: Scope, key: &str, value: &str, now_ns: i64) -> ApiResult<()> {
        let c = &mut self.stores[k].sc[idx(sc)];
        let had = c.d.map.get(key).map(|v| key.len() + v.len());
        let before = c.d.bytes;
        let after = before - had.unwrap_or(0) + key.len() + value.len();
        if had.is_none() && c.d.map.len() >= KEYS {
            return Err(ApiError::new(
                ErrorClass::Quota,
                format!("storage.{} holds at most {KEYS} keys; nothing was changed", sc.name()),
            )
            .with_field(0, sc.name()));
        }
        if after > quota(sc) && after > before {
            return Err(ApiError::new(
                ErrorClass::Quota,
                format!(
                    "{after} bytes would pass storage.{}'s quota of {} (spec 12.6); nothing was changed",
                    sc.name(),
                    quota(sc)
                ),
            )
            .with_field(0, sc.name()));
        }
        c.d.put(key, Arc::from(value));
        changed(c, now_ns);
        Ok(())
    }
}

fn changed(c: &mut ScopeData, now_ns: i64) {
    c.dirty = true;
    c.touched = true;
    c.changed_at = now_ns;
}

impl Storage {
    /// A service over these places. Nothing is read until a mod's storage is attached.
    #[must_use]
    pub fn new(cfg: StorageConfig) -> Self {
        let writer = Arc::new(WriterShared {
            q: Mutex::default(),
            work: Condvar::new(),
            done: Condvar::new(),
            disk: Arc::clone(&cfg.disk),
            failed: Mutex::default(),
        });
        let inner = Inner {
            cfg,
            stores: Vec::new(),
            cur_slot: None,
            title_was: false,
            title_seen: false,
            loaded_pending: false,
            loaded_slot: None,
            save_serial: 0,
            slot_changes: VecDeque::new(),
        };
        Storage { inner: Arc::new(Mutex::new(inner)), writer, notes: StorageNotes::default() }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The handle the game's file system and save request tell their moments through (any thread).
    #[must_use]
    pub fn notes(&self) -> StorageNotes {
        self.notes.clone()
    }

    /// The handle the game's close flushes through (any thread).
    #[must_use]
    pub fn flush_handle(&self) -> FlushHandle {
        FlushHandle { inner: Arc::clone(&self.inner), writer: Arc::clone(&self.writer), notes: self.notes.clone() }
    }

    /// A mod that starts with `storage`: its store opened (its global and profile data read now, before its entry
    /// runs; its `storage.save` data when a slot is loaded). Started again in this session (perhaps updated): what it
    /// wrote stays, the version is the new one's.
    pub fn attach(&mut self, _main: &MainThread, id: &str, ver: Version) {
        let mut inner = self.lock();
        match inner.find(id) {
            None => {
                inner.make(&self.writer, id, ver, true);
            }
            Some(k) => {
                let s = &mut inner.stores[k];
                s.ver = ver;
                s.attached = true;
            }
        }
        self.notes.shared.watching.store(true, Ordering::Relaxed);
    }

    /// The game's save notes wanted from now on, with no store open: the undo journal follows the saves' moments for
    /// every mod (a mod that only writes flags has no store, and its writes are kept when a save takes them).
    pub fn watch(&self, _main: &MainThread) {
        self.notes.shared.watching.store(true, Ordering::Relaxed);
    }

    /// At the acquire phase, before the mods' frame event: the title screen seen (`on_title`: the game's state says
    /// so, `None` when the game cannot tell), the notes acted on (the journal following the save's moments), and the
    /// global and profile data quiet for a second handed to the writer.
    pub fn frame(&mut self, _main: &MainThread, now_ns: i64, on_title: Option<bool>, journal: &mut Journal) {
        if !self.notes.watching() {
            return;
        }
        let mut inner = self.lock();
        if let Some(title) = on_title {
            if title && !inner.title_was {
                journal.playthrough_gone();
                for k in 0..inner.stores.len() {
                    inner.work_empty(k);
                }
                inner.cur_slot = None;
                inner.loaded(None);
            }
            inner.title_was = title;
            if title {
                inner.title_seen = true;
            }
        }
        inner.act_on_notes(&self.notes, &self.writer, Some(journal));
        inner.hand_over(&self.writer, false, now_ns);
    }

    /// `storage.save.loaded`'s payload, when the working data became a slot's (or none) since the last time: the slot.
    pub fn take_loaded(&mut self, _main: &MainThread) -> Option<Option<i32>> {
        let mut inner = self.lock();
        if !std::mem::take(&mut inner.loaded_pending) {
            return None;
        }
        Some(inner.loaded_slot)
    }

    /// What became of the slots' playthroughs since the last call, in order (for the items' grant queue).
    pub fn take_slot_changes(&mut self, _main: &MainThread) -> Vec<SlotChange> {
        self.lock().slot_changes.drain(..).collect()
    }

    /// A number that changes each time `storage.save`'s working data becomes a slot's (or none).
    #[must_use]
    pub fn save_serial(&self) -> u32 {
        self.lock().save_serial
    }

    /// Whether a playthrough's data is open (a slot loaded or saved, or play begun since the title screen).
    #[must_use]
    pub fn save_open(&self) -> bool {
        let inner = self.lock();
        inner.cur_slot.is_some() || (inner.title_seen && !inner.title_was)
    }

    /// `storage.save.slot`: the slot the data belongs to, `None` on a new game not saved yet and on the title screen.
    #[must_use]
    pub fn slot(&self, _main: &MainThread) -> Option<i32> {
        self.lock().cur_slot
    }

    // ---- the Store interface, each scope's ----

    /// A key's value's JSON text, `None` for none.
    pub fn get(&self, _main: &MainThread, id: &str, sc: Scope, key: &str) -> ApiResult<Option<Arc<str>>> {
        let mut inner = self.lock();
        let k = inner.enter(&self.writer, id, sc)?;
        check_key(key)?;
        Ok(inner.stores[k].sc[idx(sc)].d.map.get(key).cloned())
    }

    /// Whether the scope has the key.
    pub fn has(&self, main: &MainThread, id: &str, sc: Scope, key: &str) -> ApiResult<bool> {
        self.get(main, id, sc, key).map(|v| v.is_some())
    }

    /// A key's value set to `json` (checked JSON text: the thunks check it); `null` takes the key out.
    pub fn set(&mut self, _main: &MainThread, id: &str, sc: Scope, key: &str, json: &str) -> ApiResult<()> {
        let now = host_sys::time::now_ns();
        let mut inner = self.lock();
        let k = inner.enter(&self.writer, id, sc)?;
        check_key(key)?;
        if json == "null" {
            if inner.stores[k].sc[idx(sc)].d.remove(key) {
                changed(&mut inner.stores[k].sc[idx(sc)], now);
            }
            return Ok(());
        }
        inner.put(k, sc, key, json, now)
    }

    /// A key taken out.
    pub fn remove(&mut self, main: &MainThread, id: &str, sc: Scope, key: &str) -> ApiResult<()> {
        self.set(main, id, sc, key, "null")
    }

    /// The scope's keys, in byte order (never the save flags' entry).
    pub fn keys(&self, _main: &MainThread, id: &str, sc: Scope) -> ApiResult<Vec<String>> {
        let mut inner = self.lock();
        let k = inner.enter(&self.writer, id, sc)?;
        Ok(inner.stores[k].sc[idx(sc)].d.map.keys().filter(|k| !k.is_empty()).cloned().collect())
    }

    /// The bytes the scope counts against its quota.
    pub fn used_bytes(&self, _main: &MainThread, id: &str, sc: Scope) -> ApiResult<i64> {
        let mut inner = self.lock();
        let k = inner.enter(&self.writer, id, sc)?;
        Ok(inner.stores[k].sc[idx(sc)].d.bytes as i64)
    }

    /// The mod's own number for its data's shape.
    pub fn data_version(&self, _main: &MainThread, id: &str, sc: Scope) -> ApiResult<i64> {
        let mut inner = self.lock();
        let k = inner.enter(&self.writer, id, sc)?;
        Ok(inner.stores[k].sc[idx(sc)].d.data_version)
    }

    /// The data version set, 0 to [`DATA_VERSION_MAX`].
    pub fn set_data_version(&mut self, _main: &MainThread, id: &str, sc: Scope, version: i64) -> ApiResult<()> {
        let now = host_sys::time::now_ns();
        let mut inner = self.lock();
        let k = inner.enter(&self.writer, id, sc)?;
        if !(0..=DATA_VERSION_MAX).contains(&version) {
            return Err(ApiError::argument(format!("the version is from 0 to {DATA_VERSION_MAX}")));
        }
        let c = &mut inner.stores[k].sc[idx(sc)];
        if c.d.data_version != version {
            c.d.data_version = version;
            changed(c, now);
        }
        Ok(())
    }

    // ---- storage.save.flags (ported from untested C) ----

    fn flags_of(c: &ScopeData) -> BTreeMap<String, f64> {
        let Some(raw) = c.d.map.get(FLAGS_KEY) else { return BTreeMap::new() };
        match strict_json::parse(raw, strict_json::Rules::VALUE) {
            Ok(Node { kind: Kind::Object(m), .. }) => {
                m.into_iter().filter_map(|(k, v)| v.as_f64().map(|n| (k, n))).collect()
            }
            _ => BTreeMap::new(), // (not an object: as none)
        }
    }

    fn flag_value(all: &BTreeMap<String, f64>, f: &SaveFlag) -> i64 {
        match all.get(&f.id) {
            Some(&v) if v >= f.min as f64 && v <= f.max as f64 && v.fract() == 0.0 => v as i64,
            _ => f.default, // (a stored value outside its range, a later version's narrower one, reads the default)
        }
    }

    /// A declared save flag's value (its default when never set).
    pub fn flag_get(&self, _main: &MainThread, id: &str, m: &ModManifest, name: &str) -> ApiResult<i64> {
        let mut inner = self.lock();
        let k = inner.enter(&self.writer, id, Scope::Save)?;
        let f = m.save_flag(name).ok_or_else(|| flag_unknown(name))?;
        Ok(Self::flag_value(&Self::flags_of(&inner.stores[k].sc[2]), f))
    }

    /// Whether the manifest declares the flag.
    #[must_use]
    pub fn flag_has(m: &ModManifest, name: &str) -> bool {
        m.save_flag(name).is_some()
    }

    /// A declared save flag set, within its range: the stored object written again with this flag's value (ids in
    /// byte order; a stored member that is no flag's id now is kept, for a later version).
    pub fn flag_set(&mut self, _main: &MainThread, id: &str, m: &ModManifest, name: &str, value: i64) -> ApiResult<()> {
        let now = host_sys::time::now_ns();
        let mut inner = self.lock();
        let k = inner.enter(&self.writer, id, Scope::Save)?;
        let f = m.save_flag(name).ok_or_else(|| flag_unknown(name))?;
        if value < f.min || value > f.max {
            let kind = if f.kind == SaveFlagKind::Switch { "switch" } else { "counter" };
            return Err(ApiError::argument(format!(
                "\"{}\" is a {kind}, from {} to {}; {value} is refused and nothing was changed",
                f.id, f.min, f.max
            )));
        }
        let mut all = Self::flags_of(&inner.stores[k].sc[2]);
        all.insert(f.id.clone(), value as f64);
        let body: Vec<String> = all
            .iter()
            .filter(|(k, _)| k.len() <= crate::manifest::SAVE_FLAG_ID)
            .map(|(k, v)| format!("{}:{}", json::string(k), *v as i64))
            .collect();
        let text = format!("{{{}}}", body.join(","));
        inner.put(k, Scope::Save, FLAGS_KEY, &text, now)
    }

    /// The manifest's flags' ids, in its order.
    #[must_use]
    pub fn flag_names(m: &ModManifest) -> Vec<String> {
        m.save_flags.iter().map(|f| f.id.clone()).collect()
    }

    // ---- a mod's settings' values: a store of their own beside its data ----

    fn settings_store(inner: &mut Inner, writer: &WriterShared, id: &str, ver: Version) -> usize {
        let name = format!("{id}+settings");
        match inner.find(&name) {
            Some(k) => k,
            None => inner.make(writer, &name, ver, false),
        }
    }

    /// A mod that starts with declared settings: their store opened, `"<id>+settings"` (a `+` no mod's id has), in
    /// the same three folders, never counted against the mod's own data, needing no permission.
    pub fn settings_attach(&mut self, main: &MainThread, id: &str, ver: Version) {
        self.attach(main, &format!("{id}+settings"), ver);
    }

    /// A setting's stored value: `Ok(Some(json))`, `Ok(None)` when none is stored, `Err(Refused)` when the scope's
    /// file is refused (a newer one's). `ver`: the mod's version, for a store made now (a mod that does not run).
    pub fn setting_get(&self, id: &str, ver: Version, sc: Scope, key: &str) -> Result<Option<Arc<str>>, Refused> {
        let mut inner = self.lock();
        let k = Self::settings_store(&mut inner, &self.writer, id, ver);
        let c = &inner.stores[k].sc[idx(sc)];
        if c.refused.is_some() {
            return Err(Refused);
        }
        Ok(c.d.map.get(key).cloned())
    }

    /// A setting's value kept (`None`: taken out, its default again): `Ok(true)` kept, `Ok(false)` not (the scope full),
    /// `Err(Refused)` the scope's file is refused. `now`: handed to the writer at once (the Mods tab's: no frame may
    /// come).
    pub fn setting_put(
        &mut self,
        id: &str,
        ver: Version,
        sc: Scope,
        key: &str,
        json: Option<&str>,
        now: bool,
    ) -> Result<bool, Refused> {
        let t = host_sys::time::now_ns();
        let mut inner = self.lock();
        let k = Self::settings_store(&mut inner, &self.writer, id, ver);
        let c = &mut inner.stores[k].sc[idx(sc)];
        if c.refused.is_some() {
            return Err(Refused);
        }
        match json {
            None => {
                if c.d.remove(key) {
                    changed(c, t);
                }
            }
            Some(v) => {
                if c.d.map.len() >= KEYS && !c.d.map.contains_key(key) {
                    return Ok(false);
                }
                c.d.put(key, Arc::from(v));
                changed(c, t);
            }
        }
        if now && sc != Scope::Save && inner.stores[k].sc[idx(sc)].dirty {
            let d = inner.stores[k].sc[idx(sc)].d.clone();
            inner.stores[k].sc[idx(sc)].dirty = false;
            inner.write_scope(&self.writer, k, sc, 0, d);
        }
        Ok(true)
    }

    /// Up to `timeout_ns` waiting for everything handed over to be written (the tests', and the close's after its
    /// flush).
    pub fn wait_written(&self, timeout_ns: i64) -> bool {
        self.writer.wait(timeout_ns)
    }
}

fn flag_unknown(name: &str) -> ApiError {
    let n: String = name.chars().take(80).collect();
    ApiError::new(ErrorClass::UnknownName, format!("no flag named \"{n}\" in mod.toml's \"saveFlags\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::MemDisk;
    use crate::manifest::{Reader, parse};

    fn storage(disk: &Arc<MemDisk>) -> Storage {
        Storage::new(StorageConfig {
            disk: Arc::clone(disk) as Arc<dyn Disk>,
            root: "/u/modstore".into(),
            save_root: None,
            save_profile: None,
            mods_list: None,
            save_user: Box::new(|| Some("0001".into())),
        })
    }

    const SECOND: i64 = 1_000_000_000;

    #[test]
    fn a_profiles_save_folder_holds_the_per_save_stores() {
        // (LONGSHOT_PROFILE: a launcher profile's saves, and with them its mods' per-save data; the global and profile stores
        // stay in the user folder's modstore)
        let cfg = |save_root: Option<&str>| StorageConfig {
            disk: Arc::new(MemDisk::new()) as Arc<dyn Disk>,
            root: "/u/modstore".into(),
            save_root: save_root.map(PathBuf::from),
            save_profile: None,
            mods_list: None,
            save_user: Box::new(|| Some("0001".into())),
        };
        let two = cfg(Some("/profiles/two/modstore"));
        assert_eq!(
            two.scope_path("a.json", Scope::Save, 0),
            PathBuf::from("/profiles/two/modstore/save/0001/slot_00/a.json")
        );
        assert_eq!(two.scope_path("a.json", Scope::Global, 0), PathBuf::from("/u/modstore/global/a.json"));
        // (a mod's separate saves: a flag of the one store, never a store of their own tree)
        let sep =
            StorageConfig { save_profile: Some("mooki~rando@seed-1".into()), ..cfg(Some("/profiles/two/modstore")) };
        assert_eq!(
            sep.scope_path("a.json", Scope::Save, 3),
            PathBuf::from("/profiles/two/modstore/save/0001/slot_03/.profiles/mooki~rando@seed-1/a.json")
        );
        assert!(two.scope_path("a.json", Scope::Profile, 0).starts_with("/u/modstore/profile"));
        let one = cfg(Some("/profiles/one/modstore"));
        assert_ne!(one.scope_path("a.json", Scope::Save, 0), two.scope_path("a.json", Scope::Save, 0), "never shared");
        assert_eq!(
            cfg(None).scope_path("a.json", Scope::Save, 3),
            PathBuf::from("/u/modstore/save/0001/slot_03/a.json"),
            "unset: as before"
        );
    }

    #[test]
    fn global_data_is_written_a_second_after_its_last_change() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let mut s = storage(&disk);
        let mut j = Journal::new();
        s.attach(&main, "a/b", Version::new(1, 2, 0));
        s.set(&main, "a/b", Scope::Global, "z", "[1,2]").unwrap();
        s.set(&main, "a/b", Scope::Global, "a\n", "\"x\"").unwrap();
        s.frame(&main, 0, None, &mut j);
        assert!(s.wait_written(SECOND));
        assert_eq!(disk.get("/u/modstore/global/a~b.json"), None, "not yet");
        s.frame(&main, 2 * SECOND, None, &mut j);
        assert!(s.wait_written(SECOND));
        assert_eq!(
            disk.text("/u/modstore/global/a~b.json").unwrap(),
            "{\"format\":1,\"mod\":\"a/b\",\"modVersion\":\"1.2.0\",\"scope\":\"global\",\"dataVersion\":0,\"data\":{\n\"a\\n\":\"x\",\n\"z\":[1,2]\n}}\n"
        );
        assert_eq!(s.keys(&main, "a/b", Scope::Global).unwrap(), ["a\n", "z"]);
        assert_eq!(s.used_bytes(&main, "a/b", Scope::Global).unwrap(), 1 + 5 + 2 + 3);
    }

    #[test]
    fn the_save_follows_the_games_moments() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let mut s = storage(&disk);
        let mut j = Journal::new();
        s.attach(&main, "a/b", Version::new(1, 0, 0));
        let notes = s.notes();
        s.set(&main, "a/b", Scope::Save, "k", "1").unwrap();
        notes.note(Note::Request);
        s.frame(&main, 0, None, &mut j);
        s.set(&main, "a/b", Scope::Save, "k", "2").unwrap(); // (after the request: not in that save)
        notes.note(Note::Written(3));
        s.frame(&main, 0, None, &mut j);
        assert!(s.wait_written(SECOND));
        let path = "/u/modstore/save/0001/slot_03/a~b.json";
        assert!(disk.text(path).unwrap().contains("\"k\":1"));
        assert_eq!(s.slot(&main), Some(3));
        notes.note(Note::Read(3));
        s.frame(&main, 0, None, &mut j);
        assert_eq!(s.get(&main, "a/b", Scope::Save, "k").unwrap().as_deref(), Some("1"), "the slot's committed data");
        assert_eq!(s.take_loaded(&main), Some(Some(3)));
        assert_eq!(s.take_loaded(&main), None);
        s.frame(&main, 0, Some(true), &mut j);
        assert_eq!(s.get(&main, "a/b", Scope::Save, "k").unwrap(), None, "the title screen empties it");
        assert_eq!(s.take_loaded(&main), Some(None));
    }

    #[test]
    fn what_became_of_each_slot_is_told_in_order() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let mut s = storage(&disk);
        let mut j = Journal::new();
        let notes = s.notes();
        s.watch(&main);
        notes.note(Note::Written(1)); // (a new game's first save)
        notes.note(Note::Written(1)); // (saved again: nothing new)
        notes.note(Note::Written(2)); // (slot 1's playthrough saved into slot 2)
        notes.note(Note::Created(2)); // (the slot it plays remade: nothing new)
        notes.note(Note::Created(4)); // (a new game made in slot 4)
        notes.note(Note::Deleted(1));
        s.frame(&main, 0, None, &mut j);
        let got = s.take_slot_changes(&main);
        assert_eq!(
            got,
            [SlotChange::New(1), SlotChange::Copied { from: 1, to: 2 }, SlotChange::New(4), SlotChange::Gone(1)]
        );
        assert!(s.take_slot_changes(&main).is_empty());
    }

    #[test]
    fn newer_data_is_refused_and_kept() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let text = "{\"format\":1,\"mod\":\"a/b\",\"modVersion\":\"2.0.0\",\"scope\":\"global\",\"dataVersion\":0,\"data\":{}}\n";
        disk.put("/u/modstore/global/a~b.json", text);
        disk.put("/u/modstore/profile/default/a~b.json", "not json");
        let mut s = storage(&disk);
        s.attach(&main, "a/b", Version::new(1, 0, 0));
        let e = s.set(&main, "a/b", Scope::Global, "k", "1").unwrap_err();
        assert_eq!(e.class, ErrorClass::NewerData);
        assert_eq!(e.fields, [Some("global".into()), Some("2.0.0".into())]);
        assert_eq!(disk.text("/u/modstore/global/a~b.json").as_deref(), Some(text), "never written over");
        assert!(disk.get("/u/modstore/profile/default/a~b.json.bad").is_some(), "kept aside");
        s.set(&main, "a/b", Scope::Profile, "k", "1").unwrap();
    }

    #[test]
    fn quotas_and_keys() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let mut s = storage(&disk);
        assert_eq!(s.set(&main, "a/b", Scope::Save, "", "1").unwrap_err().class, ErrorClass::Argument);
        let big = format!("\"{}\"", "x".repeat(SAVE_QUOTA));
        assert_eq!(s.set(&main, "a/b", Scope::Save, "k", &big).unwrap_err().class, ErrorClass::Quota);
        assert_eq!(s.used_bytes(&main, "a/b", Scope::Save).unwrap(), 0, "nothing was changed");
    }

    #[test]
    fn save_flags() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let disk = Arc::new(MemDisk::new());
        let mut s = storage(&disk);
        let m = parse(
            b"{\"id\":\"a/b\",\"name\":\"B\",\"version\":\"1.0.0\",\"permissions\":[\"storage\"],\"saveFlags\":[{\"id\":\"met\",\"kind\":\"switch\"},{\"id\":\"kills\",\"kind\":\"counter\",\"min\":2,\"max\":9}]}",
            Reader::Player,
        )
        .unwrap();
        assert_eq!(s.flag_get(&main, "a/b", &m, "kills").unwrap(), 2);
        s.flag_set(&main, "a/b", &m, "met", 1).unwrap();
        s.flag_set(&main, "a/b", &m, "kills", 5).unwrap();
        assert_eq!(s.get(&main, "a/b", Scope::Save, "").unwrap_err().class, ErrorClass::Argument, "no mod's key");
        assert!(s.keys(&main, "a/b", Scope::Save).unwrap().is_empty());
        assert_eq!(s.flag_get(&main, "a/b", &m, "kills").unwrap(), 5);
        assert_eq!(s.flag_set(&main, "a/b", &m, "met", 2).unwrap_err().class, ErrorClass::Argument);
        assert_eq!(s.flag_get(&main, "a/b", &m, "nope").unwrap_err().class, ErrorClass::UnknownName);
    }

    #[test]
    fn slots_and_names() {
        assert_eq!(slot_of("slot_03/progress.sav", true), Some(3));
        assert_eq!(slot_of("\\slot_99\\PROGRESS.SAV", true), Some(99));
        assert_eq!(slot_of("slot_100/progress.sav", true), None);
        assert_eq!(slot_of("slot_07/", false), Some(7));
        assert_eq!(slot_of("slot_07/x", false), None);
        // (a device's name is the part before the first '.': "con.x~y.json" opens CON on Windows, "con~x.json" does not)
        assert_eq!(file_name("con.x/y"), "_con.x~y.json");
        assert_eq!(file_name("lpt1.a/b"), "_lpt1.a~b.json");
        assert_eq!(file_name("con/x"), "con~x.json");
        assert_eq!(file_name("a/b"), "a~b.json");
    }
}
