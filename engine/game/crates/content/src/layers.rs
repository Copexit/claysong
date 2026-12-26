//! The RomFS as layers: the one view of the game's data every open of `rom:/` goes through. Ported from
//! `host/romfs_layers.c/h`.
//!
//! **The layers.** Layer 0 is the game's own RomFS (the host's index of the player's dump). It is never indexed here: a
//! path no layer above has is the game's file. Each mod that is on is a layer above it, in the list's order (the
//! loader adds each file and folder of its `romfs/` folder with [`Builder::add`], its mod's number as the layer). A
//! path several layers have is served the last layer's copy whole: "last layer wins", the mod lowest in the list. Every
//! layer's copy of a path is kept, in the layers' order, for the steps that make one file of several (the merged
//! archives). A file made in `modcache/` is served in the copies' place ([`Builder::made`]): an archive of several
//! mods' copies. A path can also be served a host file whatever the layers have ([`Builder::serve`]): the resource size
//! table, fitted to the files the layers serve ([`Builder::fit_sizes`], `crate::restbl`) and written to the cache.
//!
//! **Publishing.** The layers are a [`Table`], built by a [`Builder`] and then published whole: the readers (the game's
//! file opens, on any game thread) take the live table with one short read lock that only a publish's pointer swap
//! ever holds the other way, so an open never waits for a rebuild, and sees either the old table or the new one, never
//! one half made. At the start the loader builds the first table and publishes it before the game's first open. In dev
//! mode a changed mod file rebuilds the layers while the game runs ([`Layers::rebuild`]): a new table is built beside
//! the live one, compared with it ([`Builder::changes`]), and published in its place.
//!
//! **What replaced the C's retired tables.** The C freed a replaced table once a count of its readers had been seen at
//! zero, and kept at most 16 retired ones (past that, a table stayed allocated for good). Here the published table is
//! an `Arc`: an open holds its own reference for the length of its lookup, and the old table is freed when the last of
//! them drops it. Nothing waits and nothing leaks, so there is no reclaim step and no count to keep; and since a
//! reader can never hold a table being freed, rebuilds are safe whatever readers did before (see
//! [`Layers::enable_rebuilds_late`]).
//!
//! An open that already resolved keeps its host path and the file there: a made file's name is its content's, so the
//! next open of the path gets the new file and one already open keeps the old.
//!
//! **The opened paths.** For the map reload (the API's `reload` service), the paths the game opened since its map began
//! loading are noted at each open while rebuilds are on ([`Layers::opened`], [`Layers::opens_new_map`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use crate::restbl::{self, Fit, FitError, SizeHost};
use crate::texts::Texts;

/// Paths served a host file whatever the layers have, at most (the size table needs one).
pub const SERVED_MAX: usize = 4;
/// First opens of a mod's file logged, at most (one line each, for the whole run).
pub const OPEN_LINES: u32 = 200;
/// Slots of the opened paths' set (a power of two).
pub const OPENS_CAP: usize = 16384;
/// Paths the set notes, at most: past that every path counts as opened (a reload offered too often, never one missed).
pub const OPENS_MOST: u32 = (OPENS_CAP / 4 * 3) as u32;

/// The key of a RomFS path ("UI/x.zs", no mount, no leading slash): in lower case (ASCII), one '/' between its parts.
/// The audio thread opens a stream as "Voice/Resource//Stream/x.bwav": a loose RomFS takes that, as Windows does, so a
/// run of slashes keys as one and a mod's file is found the same.
#[must_use]
pub fn key(rel: &str) -> String {
    let mut out = String::with_capacity(rel.len());
    for c in rel.chars() {
        let c = if c == '\\' { '/' } else { c.to_ascii_lowercase() };
        if c == '/' && out.ends_with('/') {
            continue;
        }
        out.push(c);
    }
    out
}

/// FNV-1a 64 of a key: the opened paths' hash.
fn key_hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, c| (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3))
}

/// One layer's copy of a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerCopy {
    /// The mod's number in the list.
    pub layer: usize,
    /// Its file or folder on this PC.
    pub host: PathBuf,
    /// Its bytes, as the folder's listing gave them.
    pub size: u64,
    /// Last written, in 100 ns ticks (the listing's; 0 not known).
    pub mtime: u64,
}

/// A path the layers have.
#[derive(Debug)]
pub struct Entry {
    rel: String,
    is_dir: bool,
    copies: Vec<LayerCopy>,
    made: Option<PathBuf>,
    /// Its first open is logged: claimed atomically, by the thread that writes the line.
    logged: AtomicBool,
}

impl Clone for Entry {
    fn clone(&self) -> Entry {
        Entry {
            rel: self.rel.clone(),
            is_dir: self.is_dir,
            copies: self.copies.clone(),
            made: self.made.clone(),
            logged: AtomicBool::new(self.logged.load(Ordering::Relaxed)),
        }
    }
}

impl Entry {
    fn new(rel: &str) -> Entry {
        Entry { rel: rel.to_owned(), is_dir: false, copies: Vec::new(), made: None, logged: AtomicBool::new(false) }
    }
    /// The path as the last layer spells it.
    #[must_use]
    pub fn rel(&self) -> &str {
        &self.rel
    }
    /// Whether it is a folder.
    #[must_use]
    pub fn is_dir(&self) -> bool {
        self.is_dir
    }
    /// Each layer's copy, in the layers' order: the last is served. None for a game file a made file is served for.
    #[must_use]
    pub fn copies(&self) -> &[LayerCopy] {
        &self.copies
    }
    /// The copy served (the last layer's), `None` for a path no layer has.
    #[must_use]
    pub fn top(&self) -> Option<&LayerCopy> {
        self.copies.last()
    }
    /// A file made in `modcache/` served in the copies' place.
    #[must_use]
    pub fn made(&self) -> Option<&Path> {
        self.made.as_deref()
    }
    /// The host file a mod's layers serve for it: the made file, else the top copy; `None` for a folder or a path the
    /// game's own file is served for.
    #[must_use]
    pub fn served(&self) -> Option<&Path> {
        if self.is_dir {
            return None;
        }
        self.made.as_deref().or(self.top().map(|c| c.host.as_path()))
    }
}

/// A path served a host file whatever the layers have.
#[derive(Debug)]
struct Served {
    key: String,
    host: PathBuf,
    whole: bool,
    told: AtomicBool,
}

impl Clone for Served {
    fn clone(&self) -> Served {
        Served {
            key: self.key.clone(),
            host: self.host.clone(),
            whole: self.whole,
            told: AtomicBool::new(self.told.load(Ordering::Relaxed)),
        }
    }
}

/// One table of the layers: every path a layer has, by its key, and the paths served whatever the layers have.
#[derive(Debug, Clone, Default)]
pub struct Table {
    paths: BTreeMap<String, Entry>,
    served: Vec<Served>,
}

/// An entry of a folder the layers have and the game's own folder does not ([`Layers::dir_extras`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirExtra {
    /// Its name as the mod spells it.
    pub name: String,
    /// Whether it is a folder.
    pub is_dir: bool,
    /// Its size, as the mod's folder listed it.
    pub size: u64,
}

/// A path whose served file differs between the live table and a rebuilt one ([`Builder::changes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Its key.
    pub key: String,
    /// The path as its last layer spells it (the key when none does).
    pub rel: String,
    /// The host file served before, `None` the game's own.
    pub was: Option<PathBuf>,
    /// The host file served now, `None` the game's own.
    pub now: Option<PathBuf>,
    /// Whether it is a folder now.
    pub is_dir: bool,
}

/// Why a rebuild could not begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LayersError {
    /// Rebuilds are not on: dev mode is off, or `HOS_MODS_WATCH=0`.
    #[error("the layers are not rebuilt while the game runs (dev mode is off)")]
    RebuildsOff,
    /// Another rebuild is under way.
    #[error("a rebuild of the layers is under way")]
    RebuildUnderWay,
}

impl LayersError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            LayersError::RebuildsOff => "layers.rebuilds_off",
            LayersError::RebuildUnderWay => "layers.rebuild_under_way",
        }
    }
}

impl Table {
    /// The path of a key.
    #[must_use]
    pub fn find(&self, key: &str) -> Option<&Entry> {
        self.paths.get(key)
    }
    /// Every path, by key in byte order (the C's was its hash table's order).
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.paths.iter().map(|(k, e)| (k.as_str(), e))
    }
    /// How many paths.
    #[must_use]
    pub fn len(&self) -> usize {
        self.paths.len()
    }
    /// Whether no layer has any path.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }
    /// The layers `a` and `b` changed places: every copy keeps its mod, whose number moved (the Mods tab's move).
    pub fn swap_layers(&mut self, a: usize, b: usize) {
        for c in self.paths.values_mut().flat_map(|e| e.copies.iter_mut()) {
            c.layer = if c.layer == a {
                b
            } else if c.layer == b {
                a
            } else {
                c.layer
            };
        }
    }
    fn served_at(&self, key: &str) -> Option<&Served> {
        self.served.iter().find(|s| s.key == key)
    }
}

/// What a path serves, for comparing two tables: the host file (`None` the game's own), and for a mod's own copy its
/// listing's size and last write (an edit in place keeps the name).
#[derive(PartialEq)]
struct ServedFile<'a> {
    host: Option<&'a Path>,
    is_dir: bool,
    size: u64,
    mtime: u64,
}

fn served_of(e: Option<&Entry>) -> ServedFile<'_> {
    let none = ServedFile { host: None, is_dir: false, size: 0, mtime: 0 };
    let Some(e) = e else { return none };
    if let Some(made) = &e.made {
        return ServedFile { host: Some(made), is_dir: e.is_dir, size: 0, mtime: 0 };
    }
    match e.top() {
        Some(t) => ServedFile { host: Some(&t.host), is_dir: e.is_dir, size: t.size, mtime: t.mtime },
        None => none,
    }
}

fn served_same(a: &ServedFile<'_>, b: &ServedFile<'_>) -> bool {
    if a.host.is_none() || b.host.is_none() {
        return a.host == b.host;
    }
    a == b
}

/// A table being built: the start's, or a rebuild's beside the live one.
#[derive(Debug)]
pub struct Builder<'l> {
    layers: &'l Layers,
    table: Table,
    /// The live table a rebuild began from (`None` at the start).
    base: Option<Arc<Table>>,
}

impl Builder<'_> {
    /// Layer `layer`'s copy of a path (`key` from [`key`]). Returns the layer whose file this one takes the place of
    /// (a lower layer's file of the same path, kept under it). A layer's second copy of a path (two spellings in
    /// another case on a case-sensitive file system) replaces its first; a folder and a file of one path, or two
    /// folders: the last layer's alone.
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        key: &str,
        host: &Path,
        rel: &str,
        size: u64,
        mtime: u64,
        is_dir: bool,
        layer: usize,
    ) -> Option<usize> {
        let p = self.table.paths.entry(key.to_owned()).or_insert_with(|| Entry::new(rel));
        let mut taken = None;
        if let Some(top) = p.copies.last() {
            if top.layer == layer {
                // (the same layer's other spelling of the path: its last, as the walk found it)
                p.copies.pop();
            } else if is_dir || p.is_dir {
                p.copies.clear();
            } else {
                // (kept under the new one, for the merged archives)
                taken = Some(top.layer);
            }
        }
        p.copies.push(LayerCopy { layer, host: host.to_owned(), size, mtime });
        p.is_dir = is_dir;
        rel.clone_into(&mut p.rel);
        taken
    }

    /// The path of a key in the table being built.
    #[must_use]
    pub fn find(&self, key: &str) -> Option<&Entry> {
        self.table.find(key)
    }

    /// The path of `key`, added with no copy when there is none: a game file a made file is served for.
    pub fn path(&mut self, key: &str, rel: &str) -> &mut Entry {
        self.table.paths.entry(key.to_owned()).or_insert_with(|| Entry::new(rel))
    }

    /// The path of `key` served from the host file `host` (a file made in `modcache/`) instead of its copies, or from
    /// its copies again (`None`). Nothing when the table has no such path.
    pub fn made(&mut self, key: &str, host: Option<&Path>) {
        if let Some(e) = self.table.paths.get_mut(key) {
            e.made = host.map(Path::to_owned);
        }
    }

    /// `key` served from `host` whatever the layers have: as it is (`whole`), or with the button prompts' entries
    /// merged into it (the size table). At most [`SERVED_MAX`] paths; one more is ignored, as the C did.
    pub fn serve(&mut self, key: &str, host: &Path, whole: bool) {
        let served = &mut self.table.served;
        if let Some(s) = served.iter_mut().find(|s| s.key == key) {
            host.clone_into(&mut s.host);
            s.whole = whole;
        } else if served.len() < SERVED_MAX {
            served.push(Served { key: key.to_owned(), host: host.to_owned(), whole, told: AtomicBool::new(false) });
        }
    }

    /// The game's resource size table fitted to the files of the table being built ([`restbl::fit`]): the mods'
    /// tables merged into it and every file's entry raised to its size, written to `cache_dir`'s
    /// [`restbl::MERGED_FILE`] and served whole at the game's table's path. Called once every file is added and every
    /// made file is set, before [`Builder::publish`] (at the start and at each rebuild: a merged table the live one
    /// served is dropped first). With nothing to change, or no fit (no game table, it cannot be read, the file cannot
    /// be written), the last mod's own table, when one carries it, is served as any of the layers' files is, the
    /// button prompts' entries merged in (the C's fallback), else the game's own. Logs what it did, as the C did. The
    /// fit, `None` without one.
    pub fn fit_sizes(&mut self, host: &dyn SizeHost, cache_dir: &Path) -> Option<Fit> {
        let t0 = host_sys::time::now_ns();
        self.table.served.retain(|s| !(s.whole && restbl::is_size_table(&s.key)));
        let fit = match restbl::fit(&self.table, host) {
            Ok(Some(fit)) => fit,
            Ok(None) | Err(FitError::NoGameTable) => return None,
            Err(e @ FitError::GameTableUnread(_)) => {
                host_sys::log::info(&format!(
                    "mods: {e}: the last mod's own table is served, if one has it; mod files larger than the game's \
                     may not load"
                ));
                return None;
            }
        };
        let mut served = false;
        if let Some(bytes) = &fit.table {
            let path = restbl::merged_path(cache_dir);
            if host.write_zs(&path, bytes) {
                self.serve(&fit.key, &path, true);
                served = true;
            } else {
                host_sys::log::info(&format!(
                    "mods: cannot write {}: the last mod's own table is served, if one has it",
                    path.display()
                ));
            }
        }
        let ms = (host_sys::time::now_ns() - t0) / 1_000_000;
        host_sys::log::info(&format!(
            "mods: resource size table: {} tables of mods merged ({} entries), {} entries raised for mod files \
             ({} added files estimated){}, {ms} ms",
            fit.tables,
            fit.merged,
            fit.raised,
            fit.estimated,
            if served { ", served from modcache" } else { ": the game's fits" },
        ));
        Some(fit)
    }

    /// Layers `a` and `b` change places in the table being built.
    pub fn swap_layers(&mut self, a: usize, b: usize) {
        self.table.swap_layers(a, b);
    }

    /// Every path of the table being built.
    #[must_use]
    pub fn table(&self) -> &Table {
        &self.table
    }

    /// Each path whose served file differs between the live table this rebuild began from and the new one. A mod's
    /// own copy edited in place (the same host path) counts by its size or last write; two folders never count. The
    /// new table's paths come first, then those only the old one has (the game's file again). Empty at the start.
    #[must_use]
    pub fn changes(&self) -> Vec<Change> {
        let Some(base) = &self.base else { return Vec::new() };
        let mut out = Vec::new();
        for (key, p) in &self.table.paths {
            let (a, b) = (served_of(base.find(key)), served_of(Some(p)));
            if served_same(&a, &b) || (a.is_dir && b.is_dir) {
                continue;
            }
            out.push(Change {
                key: key.clone(),
                rel: p.rel.clone(),
                was: a.host.map(Path::to_owned),
                now: b.host.map(Path::to_owned),
                is_dir: b.is_dir,
            });
        }
        for (key, p) in &base.paths {
            if self.table.paths.contains_key(key) {
                continue;
            }
            if let Some(was) = served_of(Some(p)).host {
                out.push(Change {
                    key: key.clone(),
                    rel: p.rel.clone(),
                    was: Some(was.to_owned()),
                    now: None,
                    is_dir: false,
                });
            }
        }
        out
    }

    /// `key` in the new table as the live table has it: a change held back until the next start (the loader's size
    /// check). Nothing at the start.
    pub fn keep(&mut self, key: &str) {
        let Some(base) = &self.base else { return };
        let was = base.find(key).cloned();
        let p = self.table.paths.entry(key.to_owned()).or_insert_with(|| Entry::new(key));
        p.copies.clear();
        p.made = None;
        p.is_dir = false;
        // (none before: the game's own file, as a path with no copy and nothing made is)
        if let Some(was) = was {
            p.copies = was.copies;
            p.made = was.made;
            p.is_dir = was.is_dir;
            p.rel = was.rel;
        }
    }

    /// The new table live in the old one's place. The old one is freed once the last open holding it is done.
    pub fn publish(mut self) {
        let table = Arc::new(std::mem::take(&mut self.table));
        *self.layers.live.write().unwrap_or_else(PoisonError::into_inner) = Some(table);
    }
}

impl Drop for Builder<'_> {
    /// A rebuild dropped without publishing is abandoned: the live table stays, and another rebuild may begin.
    fn drop(&mut self) {
        if self.base.is_some() {
            self.layers.rebuilding.store(false, Ordering::Release);
        }
    }
}

/// The paths opened since the map began loading: open addressing, a slot taken by one compare-and-swap, so opens on
/// many threads never wait for each other.
struct Opens {
    /// A key's hash with its low bit set; 0 empty.
    slots: [AtomicU64; OPENS_CAP],
    n: AtomicU32,
    full: AtomicBool,
}

impl Opens {
    const fn new() -> Opens {
        Opens { slots: [const { AtomicU64::new(0) }; OPENS_CAP], n: AtomicU32::new(0), full: AtomicBool::new(false) }
    }

    fn probes(h: u64) -> impl Iterator<Item = usize> {
        let start = h as usize & (OPENS_CAP - 1);
        (0..OPENS_CAP).map(move |k| (start + k) & (OPENS_CAP - 1))
    }

    fn note(&self, key: &str) {
        let h = key_hash(key) | 1;
        for i in Self::probes(h) {
            let was = self.slots[i].load(Ordering::Relaxed);
            if was == h {
                return;
            }
            if was != 0 {
                continue;
            }
            if self.n.load(Ordering::Relaxed) >= OPENS_MOST {
                break;
            }
            match self.slots[i].compare_exchange(0, h, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => {
                    self.n.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                // (another thread noted the same path in this slot first)
                Err(now) if now == h => return,
                Err(_) => {}
            }
        }
        self.full.store(true, Ordering::Relaxed);
    }

    fn clear(&self) {
        self.full.store(false, Ordering::Relaxed);
        for s in &self.slots {
            s.store(0, Ordering::Relaxed);
        }
        self.n.store(0, Ordering::Relaxed);
    }

    fn has(&self, key: &str) -> bool {
        if self.full.load(Ordering::Relaxed) {
            return true;
        }
        let h = key_hash(key) | 1;
        for i in Self::probes(h) {
            let at = self.slots[i].load(Ordering::Relaxed);
            if at == h {
                return true;
            }
            if at == 0 {
                return false;
            }
        }
        false
    }
}

/// The RomFS layers as the game is served them: the published table and what the opens share.
///
/// The game has one, [`LAYERS`]; tests make their own.
pub struct Layers {
    /// The live table (`None`: no mod has any file yet, every open the game's own).
    live: RwLock<Option<Arc<Table>>>,
    /// Rebuilds are allowed (dev mode), and opens are noted for the map reload.
    rebuilds: AtomicBool,
    /// A rebuild's [`Builder`] is out.
    rebuilding: AtomicBool,
    /// First opens logged so far ([`OPEN_LINES`] at most).
    logged: AtomicU32,
    opens: Opens,
    texts: OnceLock<Texts>,
}

impl std::fmt::Debug for Layers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layers").field("live", &self.live).field("rebuilds", &self.rebuilds).finish_non_exhaustive()
    }
}

/// The game's RomFS layers: the one shared instance (the host's file opens reach it from every game thread through
/// `game.h`). It holds only the published table and the opens' shared notes; the loader in `api` owns what builds it.
pub static LAYERS: Layers = Layers::new();

/// A reader's hold of one table, for several lookups in the same table (the C's `romfs_hold`; not noted as opens).
#[derive(Debug)]
pub struct Held<'l> {
    layers: &'l Layers,
    table: Arc<Table>,
}

impl Held<'_> {
    /// [`Layers::resolve`] in the table held, without noting the open.
    #[must_use]
    pub fn resolve(&self, rel: &str) -> Option<PathBuf> {
        self.layers.resolve_in(&self.table, rel, false)
    }
    /// The table held.
    #[must_use]
    pub fn table(&self) -> &Table {
        &self.table
    }
}

impl Default for Layers {
    fn default() -> Layers {
        Layers::new()
    }
}

impl Layers {
    /// Layers with no table: every open the game's own.
    #[must_use]
    pub const fn new() -> Layers {
        Layers {
            live: RwLock::new(None),
            rebuilds: AtomicBool::new(false),
            rebuilding: AtomicBool::new(false),
            logged: AtomicU32::new(0),
            opens: Opens::new(),
            texts: OnceLock::new(),
        }
    }

    /// The start's builder: an empty table, published with [`Builder::publish`] before the game's first open.
    #[must_use]
    pub fn builder(&self) -> Builder<'_> {
        Builder { layers: self, table: Table::default(), base: None }
    }

    /// Rebuilds allowed from now on, and the game's opens noted for the map reload: dev mode, before the game's first
    /// open (the C's `romfs_counted`). Without it no table is replaced while the game runs.
    pub fn enable_rebuilds(&self) {
        self.rebuilds.store(true, Ordering::SeqCst);
    }

    /// The same once the game runs (a game that started with no mods and got its first ones): always `true` here.
    ///
    /// The C refused (0) when the start's table was not empty, since a reader that had entered without counting itself
    /// might still hold it; with the table behind an `Arc` no reader can hold a freed table, so nothing is refused.
    pub fn enable_rebuilds_late(&self) -> bool {
        self.enable_rebuilds();
        true
    }

    /// A rebuild: a new, empty table beside the live one, which stays as it is until [`Builder::publish`]. The paths
    /// served whatever the layers have (the size table) carry over. Refused while rebuilds are off or another rebuild
    /// is under way.
    pub fn rebuild(&self) -> Result<Builder<'_>, LayersError> {
        if !self.rebuilds.load(Ordering::SeqCst) {
            return Err(LayersError::RebuildsOff);
        }
        if self.rebuilding.swap(true, Ordering::AcqRel) {
            return Err(LayersError::RebuildUnderWay);
        }
        let base = self.live();
        let table = Table { paths: BTreeMap::new(), served: base.served.clone() };
        Ok(Builder { layers: self, table, base: Some(base) })
    }

    /// The live table (an empty one when none is published).
    #[must_use]
    pub fn live(&self) -> Arc<Table> {
        self.live.read().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default()
    }

    /// A hold of the live table, for several lookups in it.
    #[must_use]
    pub fn hold(&self) -> Held<'_> {
        Held { layers: self, table: self.live() }
    }

    /// Layers `a` and `b` change places in the live table (the Mods tab's move after the start; the loader rebuilds
    /// nothing while the list's order is not the start's): a copy of it, changed, published.
    pub fn swap_layers(&self, a: usize, b: usize) {
        let mut table = (*self.live()).clone();
        table.swap_layers(a, b);
        *self.live.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(table));
    }

    /// The texts reworded for the PC, read from the host once.
    pub fn texts(&self) -> &Texts {
        self.texts.get_or_init(Texts::from_host)
    }

    /// The host file for a RomFS path ("UI/x.zs", no mount, no leading slash), `None` for the game's own: what the
    /// game's opens ask. While rebuilds are on, the open is noted for the map reload.
    ///
    /// In order: a path served whatever the layers have (as it is, or with the button prompts' entries merged in);
    /// else a mod's file of the path (made of the copies, or the last layer's), the button prompts' entries merged
    /// into it when it is the size table; else, for a path no mod has, the button prompts' own files and the texts
    /// reworded for the PC. Each mod file's first open is logged, [`OPEN_LINES`] at most in all.
    #[must_use]
    pub fn resolve(&self, rel: &str) -> Option<PathBuf> {
        let note = self.rebuilds.load(Ordering::SeqCst);
        self.resolve_in(&self.live(), rel, note)
    }

    fn resolve_in(&self, t: &Table, rel: &str, note: bool) -> Option<PathBuf> {
        let key = key(rel);
        if note {
            self.opens.note(&key);
        }
        if let Some(s) = t.served_at(&key) {
            if s.whole {
                // (the size table made from the final files: the prompts' entries are in it)
                if !s.told.swap(true, Ordering::Relaxed) {
                    host_sys::log::info(&format!("mods: {rel} <- {} (merged)", s.host.display()));
                }
                return Some(s.host.clone());
            }
            // (none made: the last mod's own table, the prompts' merged in)
            let merged = host_sys::prompts::romfs(&key, Some(&s.host));
            if !s.told.swap(true, Ordering::Relaxed) {
                let how = if merged.is_some() { " (with the button prompts' sizes merged in)" } else { "" };
                host_sys::log::info(&format!("mods: {rel} <- {}{how}", s.host.display()));
            }
            return Some(merged.unwrap_or_else(|| s.host.clone()));
        }
        let Some((p, host)) = t.find(&key).and_then(|p| p.served().map(|h| (p, h))) else {
            return host_sys::prompts::romfs(&key, None).or_else(|| self.texts().file(&key, None));
        };
        // (the size table: the prompts' entries merged in)
        let merged = host_sys::prompts::romfs(&key, Some(host));
        // (claimed before it is written: the game's threads and content.read's reader open the same paths at once)
        if !p.logged.swap(true, Ordering::Relaxed) && self.logged.fetch_add(1, Ordering::Relaxed) < OPEN_LINES {
            let how = if merged.is_some() {
                " (with the button prompts' sizes merged in)"
            } else if p.made.is_some() {
                " (made of the mods' copies)"
            } else {
                ""
            };
            host_sys::log::info(&format!("mods: {rel} <- {}{how}", host.display()));
        }
        Some(merged.unwrap_or_else(|| host.to_owned()))
    }

    /// The layers' file for this exact RomFS path, before the button prompts' replacements (what the prompts build
    /// on): a path served whatever the layers have only when the prompts may merge theirs into it.
    #[must_use]
    pub fn file(&self, rel: &str) -> Option<PathBuf> {
        let key = key(rel);
        let t = self.live();
        if let Some(s) = t.served_at(&key) {
            return (!s.whole).then(|| s.host.clone());
        }
        t.find(&key).and_then(Entry::served).map(Path::to_owned)
    }

    /// Listing a RomFS folder: each entry directly in it that the layers have and the game's own folder (`base_dir`, a
    /// host folder; `None` when there is none) does not, by the name its mod spells it. A game file a made file is
    /// served for is not one: the game's folder lists it. In key order.
    #[must_use]
    pub fn dir_extras(&self, rel: &str, base_dir: Option<&Path>) -> Vec<DirExtra> {
        let t = self.live();
        let mut prefix = key(rel);
        while prefix.ends_with('/') {
            prefix.pop();
        }
        let mut out = Vec::new();
        for (k, p) in t.iter() {
            let Some(top) = p.top() else { continue };
            let name = if prefix.is_empty() {
                k
            } else {
                match k.strip_prefix(prefix.as_str()).and_then(|r| r.strip_prefix('/')) {
                    Some(r) => r,
                    None => continue,
                }
            };
            if name.is_empty() || name.contains('/') {
                continue;
            }
            // (the name as the mod spells it: the host file's last part)
            let host = top.host.to_string_lossy();
            let real = host.rsplit(['\\', '/']).next().unwrap_or(&host).to_owned();
            if base_dir.is_some_and(|d| d.join(&real).exists()) {
                continue;
            }
            out.push(DirExtra { name: real, is_dir: p.is_dir, size: top.size });
        }
        out
    }

    /// Whether the game opened the path (`key` from [`key`]) since its map began loading, noted at each open while
    /// rebuilds are on; before the first map's load, since the start. `true` also when more paths were opened than
    /// are noted (a reload offered too often, never one missed). Any thread.
    #[must_use]
    pub fn opened(&self, key: &str) -> bool {
        self.opens.has(key)
    }

    /// A map begins loading: the paths opened are forgotten (the main thread, at the map watch's loading). An open
    /// racing this may keep its note or lose it, nothing else.
    pub fn opens_new_map(&self) {
        self.opens.clear();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_run_of_slashes_keys_as_one() {
        assert_eq!(super::key("Voice/Resource//Stream/X.bwav"), "voice/resource/stream/x.bwav");
        assert_eq!(super::key("Voice\\\\Resource/\\Stream/x.bwav"), "voice/resource/stream/x.bwav");
        assert_eq!(super::key("UI/x.zs"), "ui/x.zs");
    }

    use super::*;

    fn add(b: &mut Builder<'_>, rel: &str, host: &str, layer: usize) -> Option<usize> {
        b.add(&key(rel), Path::new(host), rel, 1, 0, false, layer)
    }

    #[test]
    fn keys_are_lower_case_with_slashes() {
        assert_eq!(key("UI\\Tex/A.ZS"), "ui/tex/a.zs");
    }

    #[test]
    fn the_last_layer_wins_and_keeps_the_others() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        assert_eq!(add(&mut b, "Pack/A.pack", "/m0/A.pack", 0), None);
        assert_eq!(add(&mut b, "Pack/a.pack", "/m1/a.pack", 1), Some(0), "takes mod 0's place");
        assert_eq!(add(&mut b, "Pack/A.PACK", "/m1/A.PACK", 1), None, "the same layer's other spelling");
        let e = b.find("pack/a.pack").unwrap();
        assert_eq!(e.copies().iter().map(|c| c.layer).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(e.rel(), "Pack/A.PACK");
        b.publish();
        assert_eq!(layers.resolve("pack/A.pack"), Some(PathBuf::from("/m1/A.PACK")));
        assert_eq!(layers.resolve("Pack/B.pack"), None, "the game's own");
        assert_eq!(layers.file("Pack/A.pack"), Some(PathBuf::from("/m1/A.PACK")));
    }

    #[test]
    fn a_folder_and_a_file_keep_the_last_alone() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "X", "/m0/X", 0);
        assert_eq!(b.add("x", Path::new("/m1/X"), "X", 0, 0, true, 1), None);
        assert_eq!(b.find("x").unwrap().copies().len(), 1);
        assert!(b.find("x").unwrap().served().is_none(), "a folder serves no file");
    }

    #[test]
    fn made_files_and_served_paths() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "Pack/A.pack", "/m0/A.pack", 0);
        b.made("pack/a.pack", Some(Path::new("/cache/merged")));
        b.serve("sys/sizes.zs", Path::new("/cache/sizes"), true);
        b.serve("sys/other.zs", Path::new("/m0/other"), false);
        for i in 0..SERVED_MAX {
            b.serve(&format!("more/{i}"), Path::new("/x"), true);
        }
        assert_eq!(b.table().served.len(), SERVED_MAX, "one more is ignored");
        b.publish();
        assert_eq!(layers.resolve("Pack/A.pack"), Some(PathBuf::from("/cache/merged")));
        assert_eq!(layers.resolve("Sys/Sizes.zs"), Some(PathBuf::from("/cache/sizes")));
        assert_eq!(layers.file("sys/sizes.zs"), None, "a whole size table is not the prompts' to build on");
        assert_eq!(layers.file("sys/other.zs"), Some(PathBuf::from("/m0/other")));
        let lines = host_sys::fake::log_lines();
        assert!(lines.iter().any(|(_, l)| l == "mods: Pack/A.pack <- /cache/merged (made of the mods' copies)"));
        assert!(lines.iter().any(|(_, l)| l == "mods: Sys/Sizes.zs <- /cache/sizes (merged)"));
        let _ = layers.resolve("Pack/A.pack");
        assert_eq!(host_sys::fake::log_lines().len(), lines.len(), "a path's first open alone is logged");
    }

    #[test]
    fn rebuilds_compare_keep_and_publish() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "a", "/m0/a", 0);
        add(&mut b, "b", "/m0/b", 0);
        add(&mut b, "gone", "/m0/gone", 0);
        b.publish();
        assert_eq!(layers.rebuild().unwrap_err(), LayersError::RebuildsOff);
        layers.enable_rebuilds();
        let mut r = layers.rebuild().unwrap();
        assert_eq!(layers.rebuild().unwrap_err(), LayersError::RebuildUnderWay);
        add(&mut r, "a", "/m0/a", 0);
        add(&mut r, "b", "/m1/b", 1);
        add(&mut r, "new", "/m1/new", 1);
        let changes = r.changes();
        let keys: Vec<_> = changes.iter().map(|c| (c.key.as_str(), c.now.is_some())).collect();
        assert_eq!(keys, [("b", true), ("new", true), ("gone", false)]);
        r.keep("b");
        assert_eq!(r.find("b").unwrap().top().unwrap().host, PathBuf::from("/m0/b"), "held back");
        r.publish();
        assert_eq!(layers.resolve("new"), Some(PathBuf::from("/m1/new")));
        assert_eq!(layers.resolve("gone"), None);
        assert!(layers.rebuild().is_ok(), "the rebuild is over once published");
    }

    #[test]
    fn an_abandoned_rebuild_leaves_the_live_table() {
        let layers = Box::new(Layers::new());
        layers.enable_rebuilds();
        let mut r = layers.rebuild().unwrap();
        add(&mut r, "a", "/m0/a", 0);
        drop(r);
        assert!(layers.live().is_empty());
        assert!(layers.rebuild().is_ok());
    }

    #[test]
    fn a_held_table_outlives_a_publish() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "a", "/old", 0);
        b.publish();
        let held = layers.hold();
        layers.enable_rebuilds();
        let mut r = layers.rebuild().unwrap();
        add(&mut r, "a", "/new", 0);
        r.publish();
        assert_eq!(held.resolve("a"), Some(PathBuf::from("/old")));
        assert_eq!(layers.resolve("a"), Some(PathBuf::from("/new")));
    }

    #[test]
    fn the_fitted_size_table_is_served_whole() {
        use crate::restbl::tests::{FakeSizes, GAME_TABLE, table};
        host_sys::fake::reset();
        let mut h = FakeSizes { table: Some(GAME_TABLE.to_owned()), ..FakeSizes::default() };
        h.game.insert(GAME_TABLE.to_owned(), table(&[("Model/A.bfres", 3000)], &[], 160));
        h.game.insert("Model/A.bfres.zs".to_owned(), vec![0; 1000]);
        h.host.insert(PathBuf::from("/m0/A.bfres.zs"), vec![0; 2000]);
        h.host.insert(PathBuf::from("/m0/sizes.zs"), table(&[("Sound/B.bars", 9)], &[], 160));
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        b.add(&key("Model/A.bfres.zs"), Path::new("/m0/A.bfres.zs"), "Model/A.bfres.zs", 2000, 0, false, 0);
        b.add(&key(GAME_TABLE), Path::new("/m0/sizes.zs"), GAME_TABLE, 9, 0, false, 0);
        let fit = b.fit_sizes(&h, Path::new("/g/modcache")).unwrap();
        assert_eq!((fit.merged, fit.raised), (1, 1));
        b.publish();
        let merged = PathBuf::from("/g/modcache/rsizetable.zs");
        assert_eq!(layers.resolve(GAME_TABLE), Some(merged.clone()), "the merged table, not the mod's");
        assert_eq!(layers.file(GAME_TABLE), None, "the prompts do not build on a whole table");
        let written = h.written.borrow();
        assert_eq!(written[0].0, merged);
        let t = crate::restbl::Restbl::parse(&written[0].1).unwrap();
        assert_eq!((t.get("Model/A.bfres"), t.get("Sound/B.bars")), (Some(6016), Some(9)));
        assert!(host_sys::fake::log_lines().iter().any(|(_, l)| l.contains("served from modcache")));
    }

    #[test]
    fn a_rebuild_that_fits_drops_the_merged_table() {
        use crate::restbl::tests::{FakeSizes, GAME_TABLE, table};
        let mut h = FakeSizes { table: Some(GAME_TABLE.to_owned()), ..FakeSizes::default() };
        h.game.insert(GAME_TABLE.to_owned(), table(&[("A", 10)], &[], 160));
        h.host.insert(PathBuf::from("/m0/New.bfres"), vec![0; 1]);
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        b.add(&key("New.bfres"), Path::new("/m0/New.bfres"), "New.bfres", 1, 0, false, 0);
        assert!(b.fit_sizes(&h, Path::new("/c")).unwrap().table.is_some());
        b.publish();
        assert!(layers.resolve(GAME_TABLE).is_some());
        layers.enable_rebuilds();
        let mut r = layers.rebuild().unwrap();
        // (the mod gone: nothing to fit, the game's own table again)
        h.game.insert("New.bfres".to_owned(), vec![0; 1]);
        r.add(&key("New.bfres"), Path::new("/m0/New.bfres"), "New.bfres", 1, 0, false, 0);
        assert_eq!(r.fit_sizes(&h, Path::new("/c")).unwrap().table, None);
        r.publish();
        assert_eq!(layers.resolve(GAME_TABLE), None);
    }

    #[test]
    fn swaps_layers() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "a", "/m0/a", 0);
        add(&mut b, "b", "/m1/b", 1);
        b.publish();
        layers.swap_layers(0, 1);
        let t = layers.live();
        assert_eq!(t.find("a").unwrap().top().unwrap().layer, 1);
        assert_eq!(t.find("b").unwrap().top().unwrap().layer, 0);
    }

    #[test]
    fn lists_a_folders_extras() {
        let layers = Box::new(Layers::new());
        let mut b = layers.builder();
        add(&mut b, "UI/New.zs", "/m0/romfs/UI/New.zs", 0);
        add(&mut b, "UI/Deep/x.zs", "/m0/romfs/UI/Deep/x.zs", 0);
        b.add("ui/deep", Path::new("/m0/romfs/UI/Deep"), "UI/Deep", 0, 0, true, 0);
        add(&mut b, "Top.zs", "/m0/romfs/Top.zs", 0);
        b.path("ui/made.zs", "UI/Made.zs");
        b.made("ui/made.zs", Some(Path::new("/cache/m")));
        b.publish();
        let names: Vec<_> = layers.dir_extras("UI/", None).into_iter().map(|e| (e.name, e.is_dir)).collect();
        assert_eq!(names, [("Deep".to_owned(), true), ("New.zs".to_owned(), false)]);
        let root: Vec<_> = layers.dir_extras("", None).into_iter().map(|e| e.name).collect();
        assert_eq!(root, ["Top.zs"]);
    }

    #[test]
    fn notes_the_opens_while_rebuilds_are_on() {
        host_sys::fake::reset();
        let layers = Box::new(Layers::new());
        let _ = layers.resolve("A/b");
        assert!(!layers.opened("a/b"), "not noted while rebuilds are off");
        layers.enable_rebuilds();
        let _ = layers.resolve("A/b");
        assert!(layers.opened("a/b"));
        assert!(!layers.opened("a/c"));
        layers.opens_new_map();
        assert!(!layers.opened("a/b"));
    }

    #[test]
    fn a_full_set_says_every_path_was_opened() {
        let layers = Box::new(Layers::new());
        for i in 0..=OPENS_MOST {
            layers.opens.note(&format!("p/{i}"));
        }
        assert!(layers.opened("never/opened"));
        layers.opens_new_map();
        assert!(!layers.opened("never/opened"));
    }
}
