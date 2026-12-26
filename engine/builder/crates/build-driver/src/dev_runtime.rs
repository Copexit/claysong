//! `longshot-builder dev runtime` (docs/dev/reference/build.md, "A runtime for development"): a developer's game folder
//! made from a base game folder, sharing with it what it can. Four ways:
//!
//! - a build ([`Runtime`], `BuildOptions::runtime`): `dev build`'s, its files that are the base's bytes hard links of the
//!   base's (crate::folder::install), its caches seeded before ([`Runtime::seed`]) and published after a preparation
//!   that got to its end ([`publish`]);
//! - a copy of the base ([`copy_runtime`]): the builder's files linked, every other file cloned, the play state and the
//!   game's own files left out, then the caches seeded and prepared as a build's;
//! - the preparation alone ([`prepare_only`]), for a runtime built without one;
//! - the caches given back ([`give_back`]): what a run of a runtime added to its caches, into the base's and the PC's
//!   shared shader cache folder.
//!
//! What a folder's caches are good for is its [`CacheStamp`] (the translator stamp and the program cache's format), and
//! whether they stand for a preparation is the caches' note ([`CACHES_NOTE`], [`kept`]). A cache file is one of the
//! renderer's caches that any folder of the same stamp and drivers can use ([`is_cache_file`]); they are cloned
//! (copy-on-write where the file system has it, else copied), never linked: the game writes its caches, and the renderer
//! locks its program cache per folder, so two runtimes never share one.

use crate::folder::{self, Installed};
use crate::options::CompileShaders;
use crate::{layout, shaders};
use build_core::report::{Event, Reporter};
use build_core::{Error, IoContext, Result, fsx};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// `dev runtime`'s part in a build (`BuildOptions::runtime`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Runtime {
    /// The base game folder (`--base`): its files linked where they are the same, its caches seeded from.
    pub base: Option<PathBuf>,
}

/// What a folder's shader caches are made for: the translator stamp (crate::tools::stamps) and the renderer's program
/// cache format (crate::tools::program_cache_format, which the translator stamp does not cover). Caches of another are
/// not taken; a format not known (a folder built before it was written) is never one a cache is taken for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheStamp {
    /// The translator stamp.
    pub translator: String,
    /// The program cache format, when known.
    pub format: Option<u32>,
}

impl CacheStamp {
    /// The stamp of the tree at `root`, or `None` when its stamps can't be read.
    pub fn of_tree(root: &Path) -> Option<CacheStamp> {
        let (_, translator) = crate::tools::stamps(root).ok()?;
        Some(CacheStamp { translator, format: crate::tools::program_cache_format(root) })
    }

    /// The stamp a build wrote in game folder `game`'s `claysong_version.txt`.
    pub fn of_folder(game: &Path) -> Option<CacheStamp> {
        let translator = shaders::translator_of(game)?;
        Some(CacheStamp { translator, format: shaders::program_cache_format_of(game) })
    }

    /// As one word: the translator stamp, then `f` and the format.
    fn text(&self) -> String {
        match self.format {
            Some(f) => format!("{}f{f}", self.translator),
            None => self.translator.clone(),
        }
    }

    /// Whether caches made for `old` go before this stamp's are seeded: another translator, or another known format.
    fn replaces(&self, old: &CacheStamp) -> bool {
        old.translator != self.translator || (old.format.is_some() && old.format != self.format)
    }

    /// The PC's shared shader cache folder of runtimes for this stamp and this PC's drivers, in the builder's cache:
    /// `<cache>/shaders/<translator stamp>f<format>/<drivers' key>/` ([`shaders::cache_for`]). `None` when the format
    /// or the drivers are not known.
    pub fn shared(&self) -> Option<PathBuf> {
        self.format?;
        shaders::cache_for(&layout::cache_root(crate::env_os), &self.text(), crate::env)
    }
}

/// The caches' note, in the folder's cache folder: the [`CacheStamp`] its caches are known to be made for (`stamp
/// <word>`), and the SHA-256 of the shader list they were prepared for (`shaders <hex>`), when known. Written when the
/// preparation's outputs were all seeded from folders of that stamp, or by a preparation that got to its end; gone with
/// the caches. Without it, or of another stamp, the caches stand for nothing ([`kept`]). The folder's own, never shared.
pub const CACHES_NOTE: &str = "cache/claysong_runtime_caches.txt";

/// [`CACHES_NOTE`], read.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CachesNote {
    stamp: String,
    shaders: Option<String>,
}

fn read_caches_note(game: &Path) -> Option<CachesNote> {
    let text = fs::read_to_string(game.join(CACHES_NOTE)).ok()?;
    let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.trim().to_string());
    Some(CachesNote { stamp: field("stamp ")?, shaders: field("shaders ") })
}

fn write_caches_note(game: &Path, stamp: &CacheStamp, shaders: Option<&str>) {
    let mut text = format!("stamp {}\n", stamp.text());
    if let Some(sha) = shaders {
        text.push_str(&format!("shaders {sha}\n"));
    }
    let _ = fsx::write_if_changed(&game.join(CACHES_NOTE), text.as_bytes());
}

/// The SHA-256 of game folder `game`'s shader list (`longshot_shaders.bin`), as its install note lists it: no file read.
fn shader_list(game: &Path) -> Option<String> {
    let list = build_core::game_layout::data(game).join("longshot_shaders.bin");
    let rel = list.strip_prefix(game).ok()?.to_string_lossy().replace('\\', "/");
    folder::read_note(game).remove(&rel).map(|i| i.sha256).filter(|h| h.len() == 64)
}

/// Why game folder `game`'s preparation is left out (`None`: it runs): its caches hold a preparation's outputs, its
/// caches' note says they are made for `stamp` (the folder's, or the tree's it is being built from), and that they were
/// prepared for the shader list the folder has now. The game checks every cache's stamps at its start, so a cache that
/// is wrong costs time only, never a wrong picture.
pub fn kept(game: &Path, stamp: Option<&CacheStamp>) -> Option<String> {
    let stamp = stamp?;
    if !shaders::has_prepared_outputs(&game.join("cache")) {
        return None;
    }
    let note = read_caches_note(game).filter(|n| n.stamp == stamp.text())?;
    let list = shader_list(game)?;
    (note.shaders.as_deref() == Some(list.as_str()))
        .then(|| format!("its caches are of this translator ({}) and were prepared for this shader list", stamp.text()))
}

/// A preparation of game folder `game` that got to its end, for caches of `stamp`: its caches' note says so, with the
/// folder's shader list.
pub fn prepared(game: &Path, stamp: Option<&CacheStamp>) {
    if let Some(stamp) = stamp {
        write_caches_note(game, stamp, shader_list(game).as_deref());
    }
}

/// What [`seed`] did, and where the caches are published after a preparation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seeded {
    /// Cache files removed because they were made for another stamp.
    pub dropped: usize,
    /// Cache files cloned in from the base's `cache/`.
    pub from_base: usize,
    /// Cache files cloned in from the PC's shared shader cache folder.
    pub from_shared: usize,
    /// What the caches are made for now (`None`: not known, so they stand for nothing).
    pub stamp: Option<CacheStamp>,
    /// The PC's shared shader cache folder for the stamp ([`CacheStamp::shared`]), if known.
    pub shared: Option<PathBuf>,
}

impl Runtime {
    /// The game folder `game`'s caches seeded before a build from the tree at `root` ([`CacheStamp::of_tree`]):
    /// [`seed`] with the base, said in a log line. Nothing when the tree's stamps can't be read.
    pub fn seed(&self, game: &Path, root: &Path, r: &Reporter) -> Seeded {
        let Some(stamp) = CacheStamp::of_tree(root) else {
            r.log("dev runtime: the tree's translator stamp is unknown: no caches seeded");
            return Seeded::default();
        };
        let shared = stamp.shared();
        let s = seed(game, CacheStamp::of_folder(game).as_ref(), &stamp, self.base.as_deref(), shared);
        r.log(s.said());
        s
    }
}

impl Seeded {
    /// Its log line.
    fn said(&self) -> String {
        format!(
            "dev runtime: caches seeded: {} files from the base, {} from the PC's shared shader cache{}",
            self.from_base,
            self.from_shared,
            if self.dropped > 0 {
                format!(" ({} of another translator or program cache format removed first)", self.dropped)
            } else {
                String::new()
            }
        )
    }
}

/// The renderer's cache files a runtime seeds, publishes and gives back (gpu/vk, `cache_path`'s): what a preparation or
/// a run makes that any folder of the same [`CacheStamp`] and drivers can use. Besides them, the pipeline cache's play
/// files (`longshot_vk_pipelines_play_<n>.bin`).
const SHARED: [&str; 22] = [
    "longshot_programs.bin",
    "longshot_programs.idx",
    "longshot_programs.zst.bin",
    "longshot_programs.zst.idx",
    "claysong_programs.fallback.bin",
    "claysong_programs.fallback.idx",
    "claysong_shader_store_ref.txt",
    "longshot_module_ids.bin",
    "longshot_pipelines.bin",
    "longshot_pipelines.bin.predicted",
    "longshot_pipelines.bin.predicted_keys",
    "longshot_pipelines.bin.built",
    "claysong_computes.bin",
    "claysong_compute_variants.bin",
    "longshot_pipeline_states.bin",
    "longshot_pipeline_states_v1.bin",
    "longshot_prepared.bin",
    "longshot_vk_pipelines.bin",
    "longshot_vk_pipelines.stamp",
    "longshot_vk_pipelines.base",
    "claysong_textures_drawn.bin",
    "claysong_fsr4_pipelines.bin",
];

/// The renderer's files in the cache folder that are the folder's own, never shared: its driver's faults (the programs
/// that driver is not asked for there), its markers of a preparation or a load under way.
#[cfg_attr(not(test), allow(dead_code))]
const OWN: [&str; 5] = [
    "claysong_driver_faults.txt",
    "claysong_prepare_skipped",
    "claysong_driver_env.txt",
    "claysong_load_start.txt",
    "claysong_load_start.txt.waited",
];

/// Whether a file of this name directly in a game folder's `cache/` is a cache file to seed, publish or give back: one
/// of [`SHARED`], or a play file of the pipeline cache. Nothing else: the folder's own files ([`OWN`]), markers of work
/// under way (`.warming`, `.predicting`, `.running`), locks, files half written, records of the folder's preparation.
fn is_cache_file(name: &str) -> bool {
    let play = name
        .strip_prefix("longshot_vk_pipelines_play_")
        .and_then(|n| n.strip_suffix(".bin"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    play || SHARED.contains(&name)
}

/// The cache files in folder `cache` (none when it is not there), by name: each one's size and write time.
fn cache_files(cache: &Path) -> BTreeMap<String, (u64, SystemTime)> {
    let mut files = BTreeMap::new();
    for e in fs::read_dir(cache).into_iter().flatten().flatten() {
        // (the entry's own type: a symlink is not followed, so it is no cache file)
        let (Ok(kind), Ok(name)) = (e.file_type(), e.file_name().into_string()) else { continue };
        if !kind.is_file() || !is_cache_file(&name) {
            continue;
        }
        if let Ok(m) = e.metadata()
            && let Ok(time) = m.modified()
        {
            files.insert(name, (m.len(), time));
        }
    }
    files
}

/// `from` copied to `to`, a copy-on-write clone where the file system has them (else its bytes), its permissions and
/// write time kept: written beside `to` first (`<to>.new`) and then renamed over it, so a reader never sees half a file
/// and whatever is at `to` (a connection among them) is replaced, never written through.
pub(crate) fn clone_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let new = folder::with_suffix(to, ".new");
    let _ = fs::remove_file(&new);
    let made = (|| {
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir)?;
        }
        let src = File::open(from)?;
        let meta = src.metadata()?;
        let dst = File::options().write(true).create_new(true).open(&new)?;
        if !fsx::reflink(&src, &dst) {
            std::io::copy(&mut &src, &mut &dst)?;
        }
        dst.set_permissions(meta.permissions())?;
        dst.set_modified(meta.modified()?)?;
        drop(dst);
        fsx::rename(&new, to)
    })();
    if made.is_err() {
        let _ = fs::remove_file(&new);
    }
    made
}

/// The renderer's lock of cache unit `path` (`<path>.lock`, gpu/vk/vk_progcache.cpp), taken when there is one (held
/// until the file is dropped). An error when it can't be: a running game holds it.
fn renderer_lock(path: &Path) -> std::io::Result<Option<File>> {
    let Ok(file) = File::options().read(true).write(true).open(folder::with_suffix(path, ".lock")) else {
        return Ok(None);
    };
    file.try_lock()?;
    Ok(Some(file))
}

/// The cache unit of file `name`: an index (`.idx`) goes with its data (`.bin`), whose renderer lock covers both;
/// every other file is a unit alone.
fn unit_of(name: &str) -> String {
    name.strip_suffix(".idx").map_or_else(|| name.to_string(), |stem| format!("{stem}.bin"))
}

/// The cache files of `from` whose unit ([`unit_of`]) `to` (another folder's [`cache_files`]) should take: a unit none
/// of whose files `to` has larger, and one of which it lacks, has smaller, or has as large and older. A cache never
/// shrinks, and an index never goes without its data. By unit, the names of its files.
fn units_to_take(
    from: &BTreeMap<String, (u64, SystemTime)>,
    to: &BTreeMap<String, (u64, SystemTime)>,
) -> BTreeMap<String, Vec<String>> {
    let mut units: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in from.keys() {
        units.entry(unit_of(name)).or_default().push(name.clone());
    }
    // (an index whose data this side lacks is no unit to take)
    units.retain(|unit, _| from.contains_key(unit));
    units.retain(|_, names| {
        let mut gains = false;
        for name in names.iter() {
            let (size, time) = from[name];
            match to.get(name) {
                Some(&(s, _)) if s > size => return false,
                Some(&(s, t)) => gains |= size > s || time > t,
                None => gains = true,
            }
        }
        gains
    });
    units
}

/// Game folder `game`'s caches made ready for caches of `stamp`: all of them removed first when they were made for
/// another (`old`: [`CacheStamp::of_folder`] before its build or copy changes it; [`CacheStamp::replaces`]), the
/// folder's records of them with them; then each cache file it lacks cloned in from `base`'s `cache/` (only a base of
/// the same stamp), then from `shared`, the PC's shared shader cache folder for the stamp ([`CacheStamp::shared`]).
/// When the preparation's outputs were all seeded now, from a base whose caches' note says they are of the stamp or from
/// the shared folder, the caches' note says the stamp (with the base's shader list when the base gave them all);
/// otherwise a note there stays only if it already said the stamp. Best effort: a file that can't be copied is the
/// game's to make.
pub fn seed(
    game: &Path,
    old: Option<&CacheStamp>,
    stamp: &CacheStamp,
    base: Option<&Path>,
    shared: Option<PathBuf>,
) -> Seeded {
    let cache = game.join("cache");
    let mut s = Seeded { shared, stamp: Some(stamp.clone()), ..Seeded::default() };
    if old.is_some_and(|o| stamp.replaces(o)) {
        s.dropped = drop_caches(&cache);
    }
    let base = base.filter(|b| CacheStamp::of_folder(b).as_ref() == Some(stamp));
    let from_base = base.map(|b| fill(&cache, &b.join("cache"))).unwrap_or_default();
    let from_shared = s.shared.as_deref().map(|d| fill(&cache, d)).unwrap_or_default();
    (s.from_base, s.from_shared) = (from_base.len(), from_shared.len());
    if read_caches_note(game).is_some_and(|n| n.stamp == stamp.text()) {
        return s;
    }
    let base_note = base.and_then(read_caches_note).filter(|n| n.stamp == stamp.text());
    let has = |names: &[String], f: &str| names.iter().any(|n| n == f);
    let seeded = shaders::LEFT.iter().all(|f| has(&from_shared, f) || (base_note.is_some() && has(&from_base, f)));
    if seeded {
        let all_base = shaders::LEFT.iter().all(|f| has(&from_base, f));
        write_caches_note(game, stamp, base_note.filter(|_| all_base).and_then(|n| n.shaders).as_deref());
    } else {
        let _ = fs::remove_file(game.join(CACHES_NOTE));
    }
    s
}

/// The regular files directly in `cache` removed but its locks (a running game's): the caches of another stamp and the
/// records that describe them. How many.
fn drop_caches(cache: &Path) -> usize {
    let mut n = 0;
    for e in fs::read_dir(cache).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type().is_ok_and(|t| t.is_file()) && !name.ends_with(".lock") && fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// Each cache file of `from` that `cache` has none of, cloned in. Their names.
fn fill(cache: &Path, from: &Path) -> Vec<String> {
    let mut cloned = Vec::new();
    for name in cache_files(from).into_keys() {
        let to = cache.join(&name);
        if to.symlink_metadata().is_err() && clone_file(&from.join(&name), &to).is_ok() {
            cloned.push(name);
        }
    }
    cloned
}

/// `cache`'s cache units that the shared shader cache folder `shared` lacks, or has smaller, or as large and older (a
/// shared file is never made smaller: [`units_to_take`]), each whole (an index with its data), cloned there
/// ([`clone_file`]: each whole or not at all), under the folder's preparation lock (a builder preparing there holds it:
/// nothing is published then). A unit whose renderer lock a running game holds, on either side, is left as it is. A
/// failure is a warning, never the run's. The names published.
pub fn publish(cache: &Path, shared: &Path, r: &Reporter) -> Vec<String> {
    let not = |why: String| {
        r.warn(
            "shader_cache_not_published",
            format!(
                "The shader caches were not published into the PC's shared shader cache {}: {why}.",
                shared.display()
            ),
        );
    };
    let _lease = match shaders::preparation_lease(shared, false) {
        Ok(lease) => lease,
        Err(e) => {
            not(format!("its lock is held (another builder prepares there) or could not be taken ({e})"));
            return Vec::new();
        }
    };
    let (mut published, mut failed) = (Vec::new(), Vec::new());
    for (unit, names) in units_to_take(&cache_files(cache), &cache_files(shared)) {
        let (Ok(_ours), Ok(_theirs)) = (renderer_lock(&cache.join(&unit)), renderer_lock(&shared.join(&unit))) else {
            continue;
        };
        for name in names {
            match clone_file(&cache.join(&name), &shared.join(&name)) {
                Ok(()) => published.push(name),
                Err(e) => failed.push(format!("{name} ({e})")),
            }
        }
    }
    if !failed.is_empty() {
        not(format!("{} could not be written", failed.join(", ")));
    }
    if !published.is_empty() {
        crate::storage::mark_used(shared); // (its last use, for the cache's budget)
        r.log(format!("the PC's shared shader cache {}: {} published", shared.display(), published.join(", ")));
    }
    published
}

/// The error for a folder `dev runtime` takes only when the builder made it.
fn not_built_here(dir: &Path, what: &str) -> Error {
    Error::player(
        "not_built_here",
        format!("{} {what}: it has no {} (dev runtime).", dir.display(), folder::RECORD_FILE),
    )
}

/// The refusal of a runtime and a base one inside the other: a copy or a clean-up of one would take the other.
fn check_apart(dir: &Path, base: &Path) -> Result<()> {
    if folder::overlap(dir, base) {
        return Err(Error::player(
            "game_folder_overlaps",
            format!(
                "The runtime {} and its base game folder {} are one inside the other. Choose another folder.",
                dir.display(),
                base.display()
            ),
        ));
    }
    Ok(())
}

/// `--give-back`: `runtime`'s cache units that `base`'s `cache/` lacks, or has smaller, or as large and older (a run of
/// the runtime made or grew them; never a smaller one: [`units_to_take`]), each whole (an index with its data) under
/// the renderer's lock of the unit on both sides (a unit a running game holds is skipped and said), cloned into it
/// ([`clone_file`]: never through a symlink in either folder), under the base's game folder lock; then the runtime's
/// caches published into `shared`, the PC's shared shader cache folder for its stamp ([`CacheStamp::shared`],
/// [`publish`]). Refused unless the two are of one known [`CacheStamp`]: caches of another translator or format are no
/// good to the base. What was given back is said.
pub fn give_back(runtime: &Path, base: &Path, shared: Option<&Path>, r: &Reporter) -> Result<()> {
    let (runtime, base) = (layout::game_folder(runtime), layout::game_folder(base));
    for dir in [&runtime, &base] {
        if !dir.join(folder::RECORD_FILE).is_file() {
            return Err(not_built_here(dir, "is not a game folder the builder made"));
        }
    }
    check_apart(&runtime, &base)?;
    let (ours, theirs) = (CacheStamp::of_folder(&runtime), CacheStamp::of_folder(&base));
    if ours.as_ref().is_none_or(|s| s.format.is_none()) || ours != theirs {
        let said = |s: &Option<CacheStamp>| s.as_ref().map_or("unknown".to_string(), CacheStamp::text);
        return Err(Error::player(
            "runtime_not_of_base",
            format!(
                "The runtime {} has caches for translator and program cache format {}, its base {} for {}: they are \
                 not given back (build the runtime from the base's tree, or make it again).",
                runtime.display(),
                said(&ours),
                base.display(),
                said(&theirs)
            ),
        ));
    }
    let _lock = build_core::lock::GameLock::take(&base)?;
    let (from, to) = (runtime.join("cache"), base.join("cache"));
    let (mut given, mut held) = (Vec::new(), Vec::new());
    for (unit, names) in units_to_take(&cache_files(&from), &cache_files(&to)) {
        let (Ok(_ours), Ok(_theirs)) = (renderer_lock(&from.join(&unit)), renderer_lock(&to.join(&unit))) else {
            held.push(unit);
            continue;
        };
        for name in names {
            clone_file(&from.join(&name), &to.join(&name)).at(to.join(&name))?;
            given.push(name);
        }
    }
    r.log(if given.is_empty() {
        format!("given back to {}: nothing (its caches have all of the runtime's)", base.display())
    } else {
        format!("given back to {}: {}", base.display(), given.join(", "))
    });
    if !held.is_empty() {
        r.log(format!("not given back, a running game holds them: {}", held.join(", ")));
    }
    if let Some(shared) = shared {
        publish(&from, shared, r);
    }
    Ok(())
}

/// A game folder's play state, never copied from the base: its caches (seeded on their own), logs, reports, the
/// player's data.
const PLAY_STATE: [&str; 5] = ["cache", "logs", "diagnostics", "user", "bug-reports"];

/// The runtime's note of the files its last copy put there (`{"base": ..., "files": [...]}`, names with `/`): what a
/// refresh removes when the base no longer has it.
pub const COPIED_NOTE: &str = ".claysong_runtime.json";

/// The files at the top of a runtime that are the tools' around it (dev.py's `dev_packs.json`): a copy neither copies
/// them from the base nor removes them.
const WRAPPERS: [&str; 1] = ["dev_packs.json"];

/// Whether a copy leaves the file of name `rel` (`/` between folders) alone: the play state, its own note, a wrapper's.
fn left_alone(rel: &str) -> bool {
    PLAY_STATE.iter().any(|p| rel.split('/').next() == Some(p)) || rel == COPIED_NOTE || WRAPPERS.contains(&rel)
}

/// The files the game (or its player) writes in its folder at the top: its switches, its language, its performance
/// choice and the settings of a flat folder.
const THE_GAMES: [&str; 5] = ["claysong_env.txt", "language.txt", crate::perf::CHOICE, "settings.ini", "settings.toml"];

/// Whether `rel` is a file the game writes in its folder, so a runtime's own is never replaced or removed by a copy:
/// what is in `config/` (the organized folder's) or `settings/` (a flat one's), and [`THE_GAMES`]; but not the build's
/// own settings file (`settings`, folder::options_path: `config/build.ini`, or a flat folder's `longshot_options.ini`),
/// which the builder writes (`compile_shaders=`).
fn the_games(rel: &str, settings: &str) -> bool {
    rel != settings && (rel.starts_with("config/") || rel.starts_with("settings/") || THE_GAMES.contains(&rel))
}

/// What [`copy`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Copied {
    /// Files hard-linked from the base (the builder's files as its note lists them, a noted folder's files).
    pub linked: usize,
    /// Files cloned (every other one, and a builder's file that could not be linked).
    pub cloned: usize,
    /// Files already as they would be.
    pub kept: usize,
    /// Files of the last copy the base no longer has, removed.
    pub removed: usize,
}

/// How [`copy`] places a file of the base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// A hardlink of it.
    Hero,
    /// A clone of it.
    Clone,
    /// A clone of it only when the runtime has none (the game's own: [`the_games`]).
    Missing,
}

/// Runtime `dir` made a copy of game folder `base`: each file of the builder's (its install note lists it, and it is
/// still the file noted) and each file of a folder noted whole (`romfs/`, a dump's) hard-linked, every other file cloned
/// (the record and its note as files); the game's own files ([`the_games`]) cloned only when `dir` has none; none of the
/// play state ([`PLAY_STATE`]), no lock, nothing half written, no symlink. A `dir` copied before is refreshed in place: a
/// linked file that is still the base's, or a clone of the same size and write time, kept, any other replaced (beside
/// it, then renamed), and what the last copy put there ([`COPIED_NOTE`]) or the builder installed there that the base no
/// longer has removed (never the game's own). Refused when the two are one inside the other, `base` is no game folder
/// the builder made, or `dir` holds files and is none either.
pub fn copy(base: &Path, dir: &Path) -> Result<Copied> {
    let (base, dir) = (layout::game_folder(base), layout::game_folder(dir));
    if !base.join(folder::RECORD_FILE).is_file() {
        return Err(not_built_here(&base, "is not a game folder the builder made, which a runtime is copied from"));
    }
    check_apart(&dir, &base)?;
    let empty = fs::read_dir(&dir).map_or(true, |mut d| d.next().is_none());
    if !empty && !dir.join(folder::RECORD_FILE).is_file() {
        return Err(not_built_here(
            &dir,
            "holds files and is no game folder the builder made, which a runtime replaces",
        ));
    }
    fs::create_dir_all(&dir).at(&dir)?;
    let _lock = build_core::lock::GameLock::take(&dir)?;
    let before: BTreeSet<String> = last_copied(&dir).into_iter().chain(folder::installed(&dir)).collect();
    let (wanted, settings) = wanted(&base)?;
    let mut c = Copied::default();
    for (rel, how) in &wanted {
        let (src, dst) = (base.join(rel), dir.join(rel));
        let placed = place(&src, &dst, *how).at(&dst)?;
        match placed {
            None => c.kept += 1,
            Some(How::Hero) => c.linked += 1,
            Some(_) => c.cloned += 1,
        }
    }
    let gone = |r: &&String| {
        !r.ends_with('/')
            && !wanted.contains_key(*r)
            && fsx::relative_ok(r)
            && !left_alone(r)
            && !the_games(r, &settings)
    };
    for rel in before.iter().filter(gone) {
        let path = dir.join(rel);
        if path.is_file() && fs::remove_file(&path).is_ok() {
            c.removed += 1;
            if let Some(up) = path.parent().filter(|u| *u != dir) {
                let _ = fs::remove_dir(up); // (its folder too, once empty)
            }
        }
    }
    let note = serde_json::json!({"base": base.display().to_string(), "files": wanted.keys().collect::<Vec<_>>()});
    fsx::write_if_changed(&dir.join(COPIED_NOTE), note.to_string().as_bytes())?;
    Ok(c)
}

/// The names [`COPIED_NOTE`] holds (none when there is none).
fn last_copied(dir: &Path) -> Vec<String> {
    let note: Option<serde_json::Value> =
        fs::read(dir.join(COPIED_NOTE)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    note.as_ref()
        .and_then(|n| n["files"].as_array())
        .map(|files| files.iter().filter_map(|f| f.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Every file of `base` a copy places, by name (`/` between folders), and how ([`copy`]); and the name of the build's
/// settings file (folder::options_path).
fn wanted(base: &Path) -> Result<(BTreeMap<String, How>, String)> {
    let note: BTreeMap<String, Installed> = folder::read_note(base);
    let trees: Vec<&String> =
        note.iter().filter(|(rel, i)| rel.ends_with('/') && i.sha256 == folder::TREE).map(|e| e.0).collect();
    let options = folder::options_path(base);
    let settings = options.strip_prefix(base).unwrap_or(&options).to_string_lossy().replace('\\', "/");
    let mut wanted = BTreeMap::new();
    for rel in fsx::files_under(base)? {
        let name = rel.to_string_lossy().replace('\\', "/");
        let src = base.join(&rel);
        let skip = left_alone(&name)
            || [".lock", ".new", ".old"].iter().any(|s| name.ends_with(s))
            || src.symlink_metadata().is_ok_and(|m| m.is_symlink());
        if skip {
            continue;
        }
        let noted = note.get(&name).is_some_and(|i| i.sha256 != folder::TREE && folder::still_noted(i, &src).is_some());
        let how = if the_games(&name, &settings) {
            How::Missing
        } else if name != settings && (noted || trees.iter().any(|t| name.starts_with(t.as_str()))) {
            How::Hero
        } else {
            How::Clone
        };
        wanted.insert(name, how);
    }
    Ok((wanted, settings))
}

/// `src` placed at `dst` as `how` says, unless it is there already (a symlink of `src`; a clone of its size and write
/// time; for [`How::Missing`], any file): how it was placed, `None` when kept. A symlink that can't be made (another
/// drive) is a clone.
fn place(src: &Path, dst: &Path, how: How) -> std::io::Result<Option<How>> {
    let there = fs::symlink_metadata(dst).ok().filter(fs::Metadata::is_file);
    let linked = there.is_some() && fsx::same_file(src, dst);
    let kept = match how {
        How::Hero => linked,
        How::Missing => there.is_some() && !linked,
        How::Clone => {
            let src_meta = fs::metadata(src)?;
            !linked && there.is_some_and(|m| m.len() == src_meta.len() && m.modified().ok() == src_meta.modified().ok())
        }
    };
    if kept {
        return Ok(None);
    }
    if how == How::Hero {
        let new = folder::with_suffix(dst, ".new");
        let _ = fs::remove_file(&new);
        if let Some(dir) = dst.parent() {
            fs::create_dir_all(dir)?;
        }
        if fs::hard_link(src, &new).is_ok() {
            if let Err(e) = fsx::rename(&new, dst) {
                let _ = fs::remove_file(&new);
                return Err(e);
            }
            return Ok(Some(How::Hero));
        }
    }
    clone_file(src, dst).map(|()| Some(How::Clone))
}

/// Runtime `dir`'s shaders prepared unless [`kept`] says its caches stand for it (never with `prepare` false, where
/// [`shaders::skipped`] says so, or with no game program for this system; said in one log line), as `dev prepare` does;
/// a preparation that got to its end noted ([`prepared`]) and published into `shared`.
fn prepare_step(
    dir: &Path,
    stamp: Option<&CacheStamp>,
    shared: Option<&Path>,
    prepare: bool,
    level: Option<CompileShaders>,
    jobs: usize,
    r: &Reporter,
) {
    let exe = crate::play::game_program(dir);
    let why = shaders::skipped(prepare, false, crate::env)
        .map(str::to_string)
        .or_else(|| (!exe.is_file()).then(|| format!("{} has no game program for this system", dir.display())))
        .or_else(|| kept(dir, stamp));
    if let Some(why) = why {
        r.log(format!("shaders: not prepared: {why}"));
        return;
    }
    let level = level.or_else(|| folder::folder_compile_shaders(dir)).unwrap_or(CompileShaders::Most);
    if shaders::prepare(&exe, dir, level, jobs, r) {
        prepared(dir, stamp);
        if let Some(shared) = shared {
            publish(&dir.join("cache"), shared, r);
        }
    }
}

/// `done` for runtime `dir` after `t`.
fn done(dir: &Path, t: std::time::Instant, r: &Reporter) {
    r.send(Event::Done {
        folder: dir.display().to_string(),
        seconds: t.elapsed().as_secs_f64(),
        compile_seconds: 0.0,
        previous_seconds: None,
    });
}

/// Copy mode (`dev runtime <dir> --base <game folder>`, no `--game`): `dir` made a copy of `base` ([`copy`]), its caches
/// seeded for the base's stamp ([`seed`]), then its shaders prepared as a build's are ([`prepare_step`]) and published.
/// Its log line of what was linked and copied, then `done`.
pub fn copy_runtime(
    base: &Path,
    dir: &Path,
    prepare: bool,
    level: Option<CompileShaders>,
    jobs: usize,
    r: &Reporter,
) -> Result<()> {
    let t = std::time::Instant::now();
    let (base, dir) = (layout::game_folder(base), layout::game_folder(dir));
    // (what its caches were made for, before the copy's claysong_version.txt says the base's)
    let old = CacheStamp::of_folder(&dir);
    let c = copy(&base, &dir)?;
    let seeded = match CacheStamp::of_folder(&base) {
        Some(stamp) => {
            let shared = stamp.shared();
            let s = seed(&dir, old.as_ref(), &stamp, Some(&base), shared);
            r.log(s.said());
            s
        }
        None => Seeded::default(),
    };
    prepare_step(&dir, seeded.stamp.as_ref(), seeded.shared.as_deref(), prepare, level, jobs, r);
    r.log(format!(
        "the runtime {}: {} files linked from the base, {} copied, {} already there, {} removed",
        dir.display(),
        c.linked,
        c.cloned,
        c.kept,
        c.removed
    ));
    done(&dir, t, r);
    Ok(())
}

/// `--prepare-only`: nothing built or copied, runtime `dir`'s shaders prepared unless its caches stand for it
/// ([`prepare_step`], for the folder's own [`CacheStamp`]), under its game folder lock; then `done`. Quick, and one log
/// line, when they stand.
pub fn prepare_only(dir: &Path, level: Option<CompileShaders>, jobs: usize, r: &Reporter) -> Result<()> {
    let t = std::time::Instant::now();
    let dir = layout::game_folder(dir);
    if !dir.join(folder::RECORD_FILE).is_file() {
        return Err(not_built_here(&dir, "is not a game folder the builder made"));
    }
    let _lock = build_core::lock::GameLock::take(&dir)?;
    let stamp = CacheStamp::of_folder(&dir);
    let shared = stamp.as_ref().and_then(CacheStamp::shared);
    prepare_step(&dir, stamp.as_ref(), shared.as_deref(), true, level, jobs, r);
    done(&dir, t, r);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch;

    fn quiet() -> Reporter {
        Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()))
    }

    /// A Write the test reads back: what the Reporter said.
    #[derive(Clone, Default)]
    struct Said(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Said {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn stamp(t: &str) -> CacheStamp {
        CacheStamp { translator: t.into(), format: Some(3) }
    }

    /// A game folder the builder made, as far as a runtime reads it: its record, its noted program, renderer and
    /// shader list, its stamp, and caches its caches' note says are prepared for that list.
    fn game(dir: &Path, translator: &str) {
        let src = dir.with_extension("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("longshot-game"), b"program").unwrap();
        fs::write(src.join("longshot_vk.so"), b"renderer").unwrap();
        fs::write(src.join("longshot_shaders.bin"), b"list").unwrap();
        let files = ["longshot-game", "longshot_vk.so", "longshot_shaders.bin"].map(|n| (src.join(n), dir.join(n)));
        folder::install(dir, &files, &[], &[], None).unwrap();
        let version = format!("translator_stamp={translator}\nprogram_cache_format=3\n");
        fs::write(dir.join("claysong_version.txt"), version).unwrap();
        fs::create_dir_all(dir.join("cache")).unwrap();
        for name in shaders::LEFT {
            fs::write(dir.join("cache").join(name), name).unwrap();
        }
        fs::write(dir.join("cache/claysong_prepared_key.txt"), b"key").unwrap();
        fs::write(dir.join("cache/longshot_programs.bin.lock"), b"").unwrap();
        prepared(dir, Some(&stamp(translator)));
    }

    #[test]
    fn cache_files_are_the_renderer_s_shared_caches_alone() {
        for name in ["longshot_programs.bin", "longshot_vk_pipelines.bin", "claysong_vk_pipelines_play_12.bin"] {
            assert!(is_cache_file(name), "{name}");
        }
        for name in [
            "claysong_driver_faults.txt",
            "claysong_prepare_skipped",
            "claysong_load_start.txt.waited",
            "longshot_pipelines.bin.running",
            "longshot_pipelines.bin.warming",
            "longshot_pipelines.bin.predicting",
            "longshot_vk_pipelines_play_.bin",
            "claysong_prepared_key.txt",
            "claysong_runtime_caches.txt",
            "longshot_programs.bin.lock",
            "longshot_programs.bin.new",
            ".used",
            "claysong_legacy_shader_store.txt",
        ] {
            assert!(!is_cache_file(name), "{name}");
        }
    }

    /// Every file the renderer names in its shader cache folder (`cache_path("claysong_...")` in gpu/vk) is one a
    /// runtime shares ([`SHARED`]) or one it never does ([`OWN`]): a new cache file is a choice made here.
    #[test]
    fn every_file_the_renderer_keeps_in_its_cache_folder_is_shared_or_its_own() {
        let vk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../gpu/vk");
        let mut named = BTreeSet::new();
        for rel in fsx::files_under(&vk).unwrap() {
            if !rel.extension().is_some_and(|e| e == "cpp" || e == "h" || e == "c") {
                continue;
            }
            let text = fs::read_to_string(vk.join(&rel)).unwrap_or_default();
            for (i, _) in text.match_indices("cache_path(") {
                let args = &text[i..text[i..].find(')').map_or(text.len(), |e| i + e)];
                for lit in args.split('"').skip(1).step_by(2).filter(|l| l.starts_with("claysong_")) {
                    named.insert(lit.to_string());
                }
            }
        }
        assert!(named.contains("longshot_prepared.bin"), "the renderer's cache_path names are read: {named:?}");
        for name in &named {
            assert!(SHARED.contains(&name.as_str()) || OWN.contains(&name.as_str()), "{name}: shared or its own?");
        }
    }

    #[test]
    fn a_seed_drops_another_stamps_caches_then_fills_from_the_base() {
        let d = scratch("runtime-seed");
        let (base, rt) = (d.join("base"), d.join("rt"));
        game(&base, "new");
        fs::create_dir_all(rt.join("cache/prompts")).unwrap();
        fs::write(rt.join("cache/longshot_programs.bin"), b"old programs").unwrap();
        fs::write(rt.join("cache/claysong_prepared_key.txt"), b"old key").unwrap();
        fs::write(rt.join("cache/a.lock"), b"").unwrap();
        fs::write(rt.join("cache/prompts/p"), b"kept").unwrap();
        let s = seed(&rt, Some(&stamp("old")), &stamp("new"), Some(&base), None);
        assert_eq!((s.dropped, s.from_base), (2, 3));
        // (the base's caches in, with their write times; its records and lock not)
        assert_eq!(fs::read(rt.join("cache/longshot_programs.bin")).unwrap(), b"longshot_programs.bin");
        let time = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        assert_eq!(time(&rt.join("cache/longshot_programs.bin")), time(&base.join("cache/longshot_programs.bin")));
        assert!(!fsx::same_file(&rt.join("cache/longshot_programs.bin"), &base.join("cache/longshot_programs.bin")));
        assert!(!rt.join("cache/claysong_prepared_key.txt").exists());
        assert!(!rt.join("cache/longshot_programs.bin.lock").exists());
        assert!(rt.join("cache/a.lock").exists() && rt.join("cache/prompts/p").exists());
        // (the same stamp: nothing dropped, what is there kept)
        fs::write(rt.join("cache/longshot_programs.bin"), b"grown").unwrap();
        let again = seed(&rt, Some(&stamp("new")), &stamp("new"), Some(&base), None);
        assert_eq!((again.dropped, again.from_base), (0, 0));
        assert_eq!(fs::read(rt.join("cache/longshot_programs.bin")).unwrap(), b"grown");
        // (another program cache format is another stamp: dropped; and a base of another seeds nothing)
        let other = CacheStamp { format: Some(4), ..stamp("new") };
        assert_eq!(seed(&rt, Some(&stamp("new")), &other, Some(&base), None).from_base, 0);
        assert!(!rt.join("cache/longshot_programs.bin").exists());
        // (a folder built before the format was written: not dropped for it)
        fs::write(rt.join("cache/longshot_programs.bin"), b"of before").unwrap();
        let before = CacheStamp { format: None, ..stamp("new") };
        assert_eq!(seed(&rt, Some(&before), &stamp("new"), None, None).dropped, 0);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn caches_stand_for_a_preparation_only_when_known_to_be_the_stamps_and_the_lists() {
        let d = scratch("runtime-kept");
        let (base, rt, seeded) = (d.join("base"), d.join("rt"), d.join("seeded"));
        game(&base, "t");
        assert!(kept(&base, Some(&stamp("t"))).is_some(), "prepared for its own list");
        assert_eq!(kept(&base, Some(&stamp("u"))), None, "another stamp");
        assert_eq!(kept(&base, None), None, "a stamp not known");
        // (a copy seeded from the base takes its note and list)
        copy(&base, &rt).unwrap();
        seed(&rt, None, &stamp("t"), Some(&base), None);
        assert!(kept(&rt, Some(&stamp("t"))).is_some());
        // (a new shader list in the folder: prepared again)
        let src = rt.with_extension("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("longshot_shaders.bin"), b"another list").unwrap();
        folder::install(&rt, &[(src.join("longshot_shaders.bin"), rt.join("longshot_shaders.bin"))], &[], &[], None)
            .unwrap();
        assert_eq!(kept(&rt, Some(&stamp("t"))), None, "another shader list");
        prepared(&rt, Some(&stamp("t")));
        assert!(kept(&rt, Some(&stamp("t"))).is_some(), "prepared for it");
        // (caches put there by hand (packs base --seed: no claysong_version.txt): they stand for nothing, and a copy
        // seeded from such a folder neither)
        for name in shaders::LEFT {
            fs::create_dir_all(seeded.join("cache")).unwrap();
            fs::write(seeded.join("cache").join(name), name).unwrap();
        }
        let s = seed(&seeded, None, &stamp("t"), None, None);
        assert_eq!(s.from_base, 0);
        assert_eq!(kept(&seeded, Some(&stamp("t"))), None);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_publish_writes_what_the_shared_folder_lacks_or_has_older_never_smaller() {
        let d = scratch("runtime-publish");
        let (cache, shared) = (d.join("cache"), d.join("shaders/t/drivers"));
        fs::create_dir_all(&cache).unwrap();
        fs::create_dir_all(&shared).unwrap();
        let (a, b, c) = ("longshot_programs.bin", "longshot_vk_pipelines.bin", "claysong_computes.bin");
        fs::write(cache.join(a), b"a").unwrap();
        fs::write(cache.join(b), b"b").unwrap();
        fs::write(cache.join("claysong_driver_faults.txt"), b"faults").unwrap();
        clone_file(&cache.join(b), &shared.join(b)).unwrap();
        assert_eq!(publish(&cache, &shared, &quiet()), [a]);
        assert!(!shared.join("claysong_driver_faults.txt").exists(), "the folder's own");
        let later = |p: &Path, secs| {
            let t = fs::metadata(p).unwrap().modified().unwrap() + std::time::Duration::from_secs(secs);
            File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
        };
        fs::write(cache.join(b), b"bigger").unwrap();
        later(&cache.join(b), 10);
        assert_eq!(publish(&cache, &shared, &quiet()), [b]);
        assert_eq!(fs::read(shared.join(b)).unwrap(), b"bigger");
        assert!(publish(&cache, &shared, &quiet()).is_empty());
        // (newer but smaller: a shared file is never made smaller)
        fs::write(cache.join(b), b"b").unwrap();
        later(&cache.join(b), 20);
        assert!(publish(&cache, &shared, &quiet()).is_empty());
        // (a running game holds the file's renderer lock: that file left as it is)
        fs::write(cache.join(c), b"c").unwrap();
        let lock = File::create(shared.join(format!("{c}.lock"))).unwrap();
        lock.lock().unwrap();
        assert!(publish(&cache, &shared, &quiet()).is_empty());
        drop(lock);
        assert_eq!(publish(&cache, &shared, &quiet()), [c]);
        // (a builder preparing there holds the folder's lock: nothing published)
        fs::write(cache.join(a), b"aa").unwrap();
        later(&cache.join(a), 30);
        let _held = shaders::preparation_lease(&shared, false).unwrap();
        assert!(publish(&cache, &shared, &quiet()).is_empty());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_copy_refreshes_a_folder_the_old_packs_made() {
        // (dev.py's packs before: the record and note copied, every file cloned from the base, its dev_packs.json)
        let d = scratch("runtime-old-packs");
        let (base, rt) = (d.join("base"), d.join("rt"));
        game(&base, "t");
        fs::create_dir_all(&rt).unwrap();
        for name in ["longshot-game", "longshot_vk.so", "claysong_version.txt", folder::RECORD_FILE] {
            clone_file(&base.join(name), &rt.join(name)).unwrap();
        }
        fs::write(rt.join("dev_packs.json"), b"{}").unwrap();
        let c = copy(&base, &rt).unwrap();
        assert_eq!(c.linked, 3, "the clones of the builder's files made links");
        assert!(fsx::same_file(&rt.join("longshot_vk.so"), &base.join("longshot_vk.so")));
        assert!(rt.join("dev_packs.json").is_file());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_give_back_copies_what_the_runtime_made_or_grew_for_the_same_stamp_alone() {
        let d = scratch("runtime-give-back");
        let (base, rt) = (d.join("base"), d.join("rt"));
        game(&base, "t");
        copy(&base, &rt).unwrap();
        seed(&rt, None, &stamp("t"), Some(&base), None);
        fs::write(rt.join("cache/longshot_vk_pipelines.bin"), b"longshot_vk_pipelines.bin, grown").unwrap();
        fs::write(rt.join("cache/claysong_computes.bin"), b"new").unwrap();
        fs::write(rt.join("cache/claysong_driver_faults.txt"), b"its own").unwrap();
        give_back(&rt, &base, None, &quiet()).unwrap();
        assert_eq!(
            fs::read(base.join("cache/longshot_vk_pipelines.bin")).unwrap(),
            b"longshot_vk_pipelines.bin, grown"
        );
        assert_eq!(fs::read(base.join("cache/claysong_computes.bin")).unwrap(), b"new");
        assert_eq!(fs::read(base.join("cache/longshot_programs.bin")).unwrap(), b"longshot_programs.bin");
        assert!(!base.join("cache/claysong_driver_faults.txt").exists());
        assert!(!fsx::same_file(&base.join("cache/claysong_computes.bin"), &rt.join("cache/claysong_computes.bin")));
        assert!(matches!(give_back(&rt, &d, None, &quiet()), Err(Error::Player { code: "not_built_here", .. })));
        // (a runtime of another translator or program cache format gives nothing back)
        fs::write(rt.join("claysong_version.txt"), "translator_stamp=t\nprogram_cache_format=4\n").unwrap();
        assert!(matches!(
            give_back(&rt, &base, None, &quiet()),
            Err(Error::Player { code: "runtime_not_of_base", .. })
        ));
        fs::write(rt.join("claysong_version.txt"), "translator_stamp=t\n").unwrap();
        fs::write(base.join("claysong_version.txt"), "translator_stamp=t\n").unwrap();
        assert!(matches!(
            give_back(&rt, &base, None, &quiet()),
            Err(Error::Player { code: "runtime_not_of_base", .. })
        ));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_unit_is_taken_whole_and_never_to_shrink_a_cache() {
        let t0 = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let at = |secs| t0 + std::time::Duration::from_secs(secs);
        let files = |list: &[(&str, u64, u64)]| -> BTreeMap<String, (u64, SystemTime)> {
            list.iter().map(|&(n, size, secs)| (n.to_string(), (size, at(secs)))).collect()
        };
        let (bin, idx, pipes) = ("longshot_programs.bin", "longshot_programs.idx", "longshot_vk_pipelines.bin");
        let ours = files(&[(bin, 10, 5), (idx, 2, 5), (pipes, 4, 9)]);
        // (a smaller, newer file: the larger kept; the program cache grew, so its index goes with it)
        let got = units_to_take(&ours, &files(&[(bin, 8, 1), (idx, 2, 9), (pipes, 9, 1)]));
        assert_eq!(got.into_iter().collect::<Vec<_>>(), [(bin.to_string(), vec![bin.to_string(), idx.to_string()])]);
        // (the other side's index is larger: the unit stays as it is there)
        assert!(units_to_take(&ours, &files(&[(bin, 8, 1), (idx, 3, 1), (pipes, 4, 9)])).is_empty());
        // (as large and newer: taken; as large and older: not)
        assert_eq!(units_to_take(&ours, &files(&[(bin, 10, 5), (idx, 2, 5), (pipes, 4, 1)])).len(), 1);
        assert!(units_to_take(&ours, &files(&[(bin, 10, 5), (idx, 2, 5), (pipes, 4, 10)])).is_empty());
    }

    #[test]
    fn a_give_back_skips_a_unit_a_running_game_holds() {
        let d = scratch("runtime-give-back-held");
        let (base, rt) = (d.join("base"), d.join("rt"));
        game(&base, "t");
        copy(&base, &rt).unwrap();
        seed(&rt, None, &stamp("t"), Some(&base), None);
        fs::write(rt.join("cache/longshot_programs.bin"), b"longshot_programs.bin, grown").unwrap();
        fs::write(rt.join("cache/longshot_programs.idx"), b"its index").unwrap();
        let lock = File::create(rt.join("cache/longshot_programs.bin.lock")).unwrap();
        lock.lock().unwrap();
        give_back(&rt, &base, None, &quiet()).unwrap();
        assert_eq!(fs::read(base.join("cache/longshot_programs.bin")).unwrap(), b"longshot_programs.bin");
        assert!(!base.join("cache/longshot_programs.idx").exists(), "the index not without its data");
        drop(lock);
        give_back(&rt, &base, None, &quiet()).unwrap();
        assert_eq!(fs::read(base.join("cache/longshot_programs.idx")).unwrap(), b"its index");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn prepare_only_says_in_one_line_when_the_caches_stand() {
        let d = scratch("runtime-prepare-only");
        let base = d.join("base");
        game(&base, "t");
        // (a game program that fails if it runs: the caches stand, so it never does. By this system's name: the step
        // finds the program as play::game_program does, longshot-game.exe on Windows)
        fs::write(base.join(build_core::game_layout::program_name_here()), b"#!/bin/sh\nexit 9\n").unwrap();
        let said = Said::default();
        prepare_only(&base, None, 1, &Reporter::to(build_core::report::Format::Text, Box::new(said.clone()))).unwrap();
        let said = String::from_utf8(said.0.lock().unwrap().clone()).unwrap();
        assert!(said.contains("shaders: not prepared: its caches are of this translator"), "{said}");
        assert!(matches!(prepare_only(&d, None, 1, &quiet()), Err(Error::Player { code: "not_built_here", .. })));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_copy_links_the_builders_files_clones_the_rest_and_refreshes_in_place() {
        let d = scratch("runtime-copy");
        let (base, rt) = (d.join("base"), d.join("rt"));
        game(&base, "t");
        fs::write(base.join("longshot_options.ini"), b"compile_shaders=0\n").unwrap();
        fs::create_dir_all(base.join("logs")).unwrap();
        fs::write(base.join("logs/run.log"), b"log").unwrap();
        fs::write(base.join("loose.txt"), b"loose").unwrap();
        fs::write(base.join(".longshot-builder.lock"), b"").unwrap();
        fs::write(base.join("claysong_env.txt"), b"HOS_X=1\n").unwrap();
        let c = copy(&base, &rt).unwrap();
        assert_eq!((c.linked, c.kept, c.removed), (3, 0, 0));
        assert!(fsx::same_file(&rt.join("longshot-game"), &base.join("longshot-game")));
        for name in ["longshot_options.ini", "loose.txt", "claysong_env.txt", folder::RECORD_FILE] {
            assert!(rt.join(name).is_file() && !fsx::same_file(&rt.join(name), &base.join(name)), "{name}: a clone");
        }
        assert!(
            !rt.join("logs").exists() && !rt.join("cache").exists() && !rt.join(".longshot-builder.lock.new").exists()
        );
        // (the copy's note lists the linked files as the base's: verify reads them as the builder's)
        assert!(folder::ours(&rt, &rt.join("longshot-game")));
        // (a refresh keeps what is the same, replaces what is not, removes what the base no longer has)
        let again = copy(&base, &rt).unwrap();
        assert_eq!((again.linked, again.cloned, again.removed), (0, 0, 0));
        fs::write(rt.join("loose.txt"), b"changed in the runtime").unwrap();
        fs::write(rt.join("claysong_env.txt"), b"HOS_X=2\n").unwrap();
        fs::write(rt.join("longshot_options.ini"), b"compile_shaders=1\n").unwrap();
        fs::remove_file(base.join("loose.txt")).unwrap();
        let src = base.with_extension("src");
        fs::write(src.join("longshot_vk.so"), b"renderer 2").unwrap();
        let files = ["longshot-game", "longshot_vk.so"].map(|n| (src.join(n), base.join(n)));
        folder::install(&base, &files, &[], &[], None).unwrap();
        let third = copy(&base, &rt).unwrap();
        assert_eq!((third.linked, third.removed), (1, 1));
        assert_eq!(fs::read(rt.join("longshot_vk.so")).unwrap(), b"renderer 2");
        assert!(!rt.join("loose.txt").exists());
        // (the build's settings file is the builder's: the base's again; the game's own file is the runtime's)
        assert_eq!(fs::read(rt.join("longshot_options.ini")).unwrap(), b"compile_shaders=0\n");
        assert_eq!(fs::read(rt.join("claysong_env.txt")).unwrap(), b"HOS_X=2\n");
        fs::remove_file(base.join("claysong_env.txt")).unwrap();
        copy(&base, &rt).unwrap();
        assert!(rt.join("claysong_env.txt").is_file(), "the game's own file is never removed");
        // (the wrapper's file is neither copied nor removed)
        fs::write(base.join("dev_packs.json"), b"base's").unwrap();
        fs::write(rt.join("dev_packs.json"), b"runtime's").unwrap();
        copy(&base, &rt).unwrap();
        assert_eq!(fs::read(rt.join("dev_packs.json")).unwrap(), b"runtime's");
        // (a folder of something else, or one inside the base, is refused)
        fs::create_dir_all(d.join("theirs")).unwrap();
        fs::write(d.join("theirs/x"), b"x").unwrap();
        assert!(matches!(copy(&base, &d.join("theirs")), Err(Error::Player { code: "not_built_here", .. })));
        assert!(matches!(copy(&base, &base.join("rt")), Err(Error::Player { code: "game_folder_overlaps", .. })));
        fs::remove_dir_all(&d).unwrap();
    }
}
