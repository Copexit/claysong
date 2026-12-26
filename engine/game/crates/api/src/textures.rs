//! Texture packs and recipes at the mods' start (the Modding API spec's 6.3, `gfx.textures`): which of the game's
//! textures the packs that are on replace and with which image, what the recipes size, and an upscale recipe's job
//! for the launcher's runner. Ported from `host/texture_packs.c` and `host/modapi/recipes.c`; the rules and the file
//! formats are [`content::textures`]'s, a pack's author reads docs/modding/textures.md.
//!
//! [`start`] runs once, at the game side's start, after the loader's scan and before the renderer starts:
//!
//! 1. Each mod that loads and lists `gfx.textures` ([`Pack`], in the Mods tab's order) has its `recipe.json` read
//!    ([`content::textures::recipe::Recipes`]); one with a `textures/` folder or an upscale recipe is a pack.
//! 2. With a pack, the texture index is read (`modcache/texture_index.txt`), made first from the game's own RomFS when
//!    there is none or the RomFS's texture files changed ([`Game::texture_files`], each file's header only).
//! 3. Each pack's images are named for the index's textures; a later pack wins a texture. An upscale recipe whose
//!    runner said its job is done (`done.json`) serves the job's images first, under the mod's own; one not done yet
//!    has its job collected, for [`write_job`] to write off the start.
//! 4. Each texture replaced has its numbers taken from the file the game is served for it ([`Game::served`]),
//!    kept in `modcache/texture_hashes.txt` by the file's size and time so a later start reads only what changed.
//!
//! The renderer then asks for the replacements and their images ([`State`], through `longshot-game`'s
//! `game_texture_replacement*`). With no pack nothing is read: not the index, not a file of the game. Everything made
//! here is made from the player's game and stays in `modcache/`, on the player's PC.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use content::assets::ktx2;
use content::assets::png::{self, Image, encode_rgba};
use content::textures::recipe::{self, Recipes};
use content::textures::upscale::{self, Job};
use content::textures::{
    self as rules, HASHES_NAME, INDEX_NAME, Index, Known, MAX_DEPTH, MAX_DIRS, MAX_FILE, MAX_IMAGES, MAX_SIDE,
};

use crate::disk::{Disk, EntryKind};

/// The sun's shadow cascades' render target ([`target_level`]'s), as a recipe names it `sunShadow`.
pub use content::textures::recipe::SUN_SHADOW;

/// The file the game is served for a RomFS path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    /// Where it is (`romfs:<rel>` for the game's own, else a mod's file's path): the hashes' cache keys by it.
    pub source: String,
    /// Its size.
    pub size: u64,
    /// Its last write (0 when not known: the game's own files do not change while it is installed).
    pub mtime: u64,
}

/// The renderer's CPU decoder's answer for a texture's level 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    /// RGBA8, its values as stored.
    Done(Vec<u8>),
    /// A format it does not take (float, signed, 16-bit).
    NotTaken,
    /// Data shorter than the level, or a size it refuses.
    Bad,
    /// No decoder: the renderer did not load.
    NoDecoder,
}

/// The game's files, as the game side reads them (`longshot-game`'s, over the host's RomFS and the mods' layers).
pub trait Game {
    /// Every `.bntx.zs` file of the game's own RomFS (no mod's), its path there and its stored size, in path order.
    fn texture_files(&self) -> Vec<(String, u64)>;
    /// The first `want` bytes of a game's own `.bntx.zs`, decompressed (fewer when it is shorter), and the size it
    /// decompresses to (0 when its frame does not say).
    fn head(&self, rel: &str, want: usize) -> Option<(Vec<u8>, u64)>;
    /// The file the game is served for `rel` (a mod's layer's, or its own).
    fn served(&self, rel: &str) -> Option<Served>;
    /// That file, decompressed whole.
    fn read_served(&self, rel: &str) -> Option<Vec<u8>>;
    /// Level 0 of a texture (its BRTI's format, size and block height, its data) made RGBA8 by the renderer's decoder.
    fn decode(&self, format: u32, width: u32, height: u32, gobs: u32, data: &[u8]) -> Decoded;
}

/// A mod that lists `gfx.textures`, in the Mods tab's order: its id and its folder (a package's unpacked one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pack {
    /// Its id.
    pub id: String,
    /// Its folder.
    pub root: PathBuf,
}

/// One texture a pack replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    /// Its data's full hash.
    pub hash: u64,
    /// Its data's signature.
    pub signature: u64,
    /// Its data's size.
    pub size: u64,
    /// The pack's image.
    pub image: PathBuf,
    /// `<file>:<name>`.
    pub label: String,
    /// The mod whose image it is.
    pub mod_id: String,
}

/// What the start worked out: fixed from then on.
#[derive(Debug, Default)]
pub struct State {
    /// The textures replaced.
    pub replacements: Vec<Replacement>,
    /// The recipes of the mods that are on.
    pub recipes: Recipes,
    /// The upscale jobs not done yet, for [`write_job`] (taken by the thread that writes them).
    pub jobs: Vec<Job>,
    /// What to log, in order (`true`: a warning).
    pub log: Vec<(bool, String)>,
}

static STATE: OnceLock<State> = OnceLock::new();

/// The start's state set, once (a second call does nothing): what the renderer and the recipes' readers see.
pub fn set(state: State) {
    let _ = STATE.set(state);
}

/// The start's state; an empty one before the start (no pack, no recipe).
#[must_use]
pub fn state() -> &'static State {
    static EMPTY: OnceLock<State> = OnceLock::new();
    STATE.get().unwrap_or_else(|| EMPTY.get_or_init(State::default))
}

/// The size a recipe gave render target `target` ([`recipe::TARGETS`]' index), as its sizes' index, with the mod
/// whose recipe it is; `None` when no mod's recipe sizes it.
#[must_use]
pub fn target_level(target: usize) -> Option<(usize, &'static str)> {
    state().recipes.targets.get(target)?.as_ref().map(|s| (s.level, s.owner.as_str()))
}

/// Replacement `i`'s image decoded to RGBA8 (a PNG, or a KTX2 by its name), no side over `max_side` (0, or past
/// [`MAX_SIDE`]: [`MAX_SIDE`]); why not, as the log says it.
pub fn image(disk: &dyn Disk, r: &Replacement, max_side: u32) -> Result<Image, String> {
    let max_side = if max_side == 0 || max_side > MAX_SIDE { MAX_SIDE } else { max_side };
    let file = disk.read(&r.image, MAX_FILE).map_err(|_| "it cannot be read, or is over 64 MB".to_owned())?;
    let ktx = r.image.extension().is_some_and(|e| e.eq_ignore_ascii_case("ktx2"));
    if ktx {
        ktx2::decode_rgba(&file, max_side).map_err(|e| e.to_string())
    } else {
        png::decode_rgba(&file, max_side).map_err(|e| e.to_string())
    }
}

struct Log(Vec<(bool, String)>);
impl Log {
    fn info(&mut self, s: String) {
        self.0.push((false, s));
    }
    fn warn(&mut self, s: String) {
        self.0.push((true, s));
    }
}

fn is_dir(disk: &dyn Disk, p: &Path) -> bool {
    disk.kind(p) == Some(EntryKind::Dir)
}

/// The index read from the cache, or made from the game's RomFS when there is none or it is old.
fn read_index(disk: &dyn Disk, game: &dyn Game, cache_dir: &Path, log: &mut Log) -> Option<Index> {
    let path = cache_dir.join(INDEX_NAME);
    let files = game.texture_files();
    let key = rules::index_key(&files);
    let old = disk.read(&path, 256 << 20).ok();
    if let Some(ix) = old.as_deref().map(String::from_utf8_lossy).and_then(|t| Index::parse(&t, &key)) {
        return Some(ix);
    }
    log.info(format!(
        "texture packs: {}: making the texture index from your game, once (each texture file's header)",
        if old.is_some() { "the game's files changed" } else { "a texture pack is on for the first time" }
    ));
    let t0 = std::time::Instant::now();
    let mut made = Vec::with_capacity(files.len());
    let mut n = 0;
    for (rel, _) in &files {
        let mut want = 16 << 10;
        while want <= 64 << 20 {
            let Some((b, total)) = game.head(rel, want) else { break };
            let total = if total == 0 { b.len() as u64 } else { total };
            match rules::brtis(&b, total) {
                Some(ts) => {
                    n += ts.len();
                    made.push((rel.clone(), ts));
                    break;
                }
                None if b.len() < want => break,
                None => want *= 4,
            }
        }
    }
    let text = rules::index_text(&key, &made);
    let ok = disk.make_dirs(cache_dir) && disk.write_atomic(&path, text.as_bytes());
    log.info(format!(
        "texture packs: the texture index made from your game: {n} textures in {} files, {:.1} s{}",
        files.len(),
        t0.elapsed().as_secs_f64(),
        if ok { "" } else { " (it could not be written)" }
    ));
    let ix = Index::parse(&text, &key)?;
    if ix.is_empty() {
        log.warn("texture packs: no texture index could be made from the game's RomFS: no texture is replaced".into());
        return None;
    }
    Some(ix)
}

/// Each image of a pack's `textures/` folder (PNG or KTX2) named for the index's textures: `picks` gets the image a
/// texture's entry takes (a later one in place of an earlier one).
struct Walk<'a> {
    disk: &'a dyn Disk,
    index: &'a Index,
    picks: &'a mut HashMap<usize, (PathBuf, String)>,
    log: &'a mut Log,
    images: &'a mut usize,
    dirs: usize,
    pngs: usize,
    used: usize,
    refused: usize,
}

impl Walk<'_> {
    fn walk(&mut self, dir: &Path, rel: &str, depth: usize, id: &str) {
        if depth > MAX_DEPTH {
            return;
        }
        self.dirs += 1;
        if self.dirs > MAX_DIRS {
            return;
        }
        let Some(mut entries) = self.disk.list(dir) else { return };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for e in entries {
            let Some(name) = e.name else { continue };
            if name.starts_with('.') || *self.images >= MAX_IMAGES {
                continue;
            }
            let host = dir.join(&name);
            let sub = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if e.kind == EntryKind::Dir {
                self.walk(&host, &sub, depth + 1, id);
                continue;
            }
            if e.kind != EntryKind::File {
                continue;
            }
            let (stem, ext) = match (rules::strip_ci(&sub, ".ktx2"), rules::strip_ci(&sub, ".png")) {
                (Some(s), _) => (s, ".ktx2"),
                (None, Some(s)) => (s, ".png"),
                _ => continue,
            };
            *self.images += 1;
            self.pngs += 1;
            match self.index.resolve(stem) {
                Err(why) => {
                    self.refused += 1;
                    if self.refused <= 40 {
                        self.log.warn(format!("texture packs: {id}: textures/{stem}{ext} is not used: {why}"));
                    }
                }
                Ok(k) => {
                    if let Some((_, was)) = self.picks.get(&k)
                        && was != id
                    {
                        self.log.info(format!(
                            "texture packs: {id}'s {} takes the place of {was}'s",
                            self.index.entries()[k].label()
                        ));
                    }
                    self.picks.insert(k, (host, id.to_owned()));
                    self.used += 1;
                }
            }
        }
    }
}

/// The start: the packs among `mods` (each mod that loads and lists `gfx.textures`, in the Mods tab's order) read,
/// with the recipes; `cache_dir` the mods' cache folder (`modcache/`).
pub fn start(disk: &dyn Disk, game: &dyn Game, cache_dir: &Path, mods: &[Pack]) -> State {
    let mut log = Log(Vec::new());
    let mut recipes = Recipes::default();
    let mut packs: Vec<(&Pack, bool)> = Vec::new();
    for m in mods.iter().take(64) {
        if let Ok(text) = disk.read(&m.root.join(recipe::FILE), recipe::MAX_BYTES) {
            for (warn, line) in recipes.read(&m.id, &text) {
                log.0.push((warn, line));
            }
        }
        let own = is_dir(disk, &m.root.join("textures"));
        if !own && recipes.upscale(&m.id).is_none() {
            if disk.kind(&m.root.join(recipe::FILE)).is_none() {
                log.info(format!("texture packs: {} asks for gfx.textures but has no textures folder", m.id));
            }
            continue;
        }
        packs.push((m, own));
    }
    let mut state = State { recipes, ..State::default() };
    // (no pack: nothing read, not even the index)
    let Some(index) = (!packs.is_empty()).then(|| read_index(disk, game, cache_dir, &mut log)).flatten() else {
        state.log = log.0;
        return state;
    };
    let mut picks: HashMap<usize, (PathBuf, String)> = HashMap::new();
    let mut images = 0;
    for (m, own) in &packs {
        let mut w = Walk {
            disk,
            index: &index,
            picks: &mut picks,
            log: &mut log,
            images: &mut images,
            dirs: 0,
            pngs: 0,
            used: 0,
            refused: 0,
        };
        if let Some(u) = state.recipes.upscale(&m.id) {
            // (an upscale recipe: its runner's images first, so the mod's own textures win over them)
            let dir = cache_dir.join(upscale::job_dir(&m.id, u.key));
            let done = disk
                .read(&dir.join(upscale::DONE), 1 << 16)
                .is_ok_and(|t| upscale::done(&String::from_utf8_lossy(&t), u.key));
            if done && is_dir(disk, &dir.join("textures")) {
                w.walk(&dir.join("textures"), "", 0, &m.id);
                w.log.info(format!(
                    "texture packs: {}'s upscale (job {:016x}): {} images, {} name a texture of the game",
                    m.id, u.key, w.pngs, w.used
                ));
                (w.pngs, w.used) = (0, 0);
            } else {
                let job = upscale::collect(&index, &m.id, u);
                w.log.info(format!(
                    "texture packs: {}'s upscale is not made on this PC yet: the launcher's runner makes it ({} textures, \
                     {}x; its job, written once their pictures are: {}{}), the game's own are drawn until then",
                    m.id,
                    job.textures.len(),
                    u.scale,
                    dir.display(),
                    upscale::JOB
                ));
                if job.over_side + job.over_most > 0 {
                    w.log.info(format!(
                        "texture packs: {}'s upscale: {} of the textures it names are left out: {} would be made over {MAX_SIDE} \
                         a side (the game would not use the image), {} are past the job's {} million pixels",
                        m.id,
                        job.over_side + job.over_most,
                        job.over_side,
                        job.over_most,
                        upscale::MOST_PIXELS / 1_000_000
                    ));
                }
                state.jobs.push(job);
            }
        }
        if *own {
            w.walk(&m.root.join("textures"), "", 0, &m.id);
            let (pngs, used, refused) = (w.pngs, w.used, w.refused);
            log.info(format!(
                "texture packs: {}: {pngs} images, {used} name a texture of the game{}",
                m.id,
                if refused > 0 { " (the others are not used: the lines above say why)" } else { "" }
            ));
        }
    }
    // (each picked texture's numbers, from the file the game is served for it: a file at a time)
    let hashes_path = cache_dir.join(HASHES_NAME);
    let mut known: Vec<Known> =
        disk.read(&hashes_path, 64 << 20).map(|t| rules::known_parse(&String::from_utf8_lossy(&t))).unwrap_or_default();
    let read_count = known.len();
    let mut used = vec![false; known.len()];
    let lookup: HashMap<(String, String), usize> =
        known.iter().enumerate().map(|(i, k)| ((k.source.clone(), k.name.clone()), i)).collect();
    let mut order: Vec<usize> = picks.keys().copied().collect();
    order.sort_by(|&a, &b| index.entries()[a].file.cmp(&index.entries()[b].file).then(a.cmp(&b)));
    let (mut from_cache, mut missing) = (0, 0);
    let mut file: Option<(String, Option<Vec<u8>>)> = None;
    for k in order {
        let e = &index.entries()[k];
        let Some(served) = game.served(&e.file) else {
            missing += 1;
            if missing <= 8 {
                log.warn(format!("texture packs: {} cannot be read: {} is not replaced", e.file, e.label()));
            }
            continue;
        };
        let was = lookup
            .get(&(served.source.clone(), e.name.clone()))
            .copied()
            .filter(|&i| known[i].file_size == served.size && known[i].mtime == served.mtime);
        let numbers = if let Some(i) = was {
            used[i] = true;
            from_cache += 1;
            known[i].clone()
        } else {
            if file.as_ref().is_none_or(|(f, _)| f != &e.file) {
                file = Some((e.file.clone(), game.read_served(&e.file)));
            }
            let b = file.as_ref().and_then(|(_, b)| b.as_deref());
            let t = b.and_then(|b| rules::find(b, &e.name).filter(|t| t.kind == rules::Kind::Plain2d));
            let Some((b, t)) = b.zip(t) else {
                log.warn(format!(
                    "texture packs: {} has no plain 2D texture {} (a mod's file in the game's place?): not replaced",
                    served.source, e.name
                ));
                continue;
            };
            let data = t.bytes(b).unwrap_or_default();
            let n = Known {
                source: served.source.clone(),
                name: e.name.clone(),
                file_size: served.size,
                mtime: served.mtime,
                signature: rules::signature(data),
                hash: rules::full_hash(data),
                size: data.len() as u64,
            };
            known.push(n.clone());
            used.push(true);
            n
        };
        let (image, mod_id) = picks.remove(&k).unwrap_or_default();
        state.replacements.push(Replacement {
            hash: numbers.hash,
            signature: numbers.signature,
            size: numbers.size,
            image,
            label: e.label(),
            mod_id,
        });
    }
    // (what was worked out, kept for the next start: this run's alone)
    if known.len() > read_count || used.iter().any(|u| !u) {
        let keep: Vec<Known> = known.into_iter().zip(used).filter_map(|(k, u)| u.then_some(k)).collect();
        let _ = disk.make_dirs(cache_dir) && disk.write_atomic(&hashes_path, rules::known_text(&keep).as_bytes());
    }
    log.info(format!(
        "texture packs: {} textures replaced ({from_cache} known from the last start)",
        state.replacements.len()
    ));
    state.log = log.0;
    state
}

/// A job's pictures, then its `job.json` (off the game's start: a thread of `longshot-game`'s). Each texture's
/// picture: level 0 of the texture in the file the game is served for it (a mod's file in the game's place is what is
/// upscaled), decoded by the renderer's decoder and written as an RGBA PNG, `in/<file>/<name>.png`. A picture whose
/// `in/sources.txt` line says it was made from the same file is kept. Textures with no picture (a format the decoder
/// does not take, a file that cannot be read) are left out of the job. With no decoder nothing is written: the next
/// start tries again. What to log, in order.
pub fn write_job(disk: &dyn Disk, game: &dyn Game, cache_dir: &Path, mut job: Job) -> Vec<(bool, String)> {
    let mut log = Log(Vec::new());
    let t0 = std::time::Instant::now();
    let dir = cache_dir.join(upscale::job_dir(&job.id, job.recipe.key));
    let sources = disk
        .read(&dir.join(upscale::SOURCES), 64 << 20)
        .map(|t| upscale::sources_read(&String::from_utf8_lossy(&t)))
        .unwrap_or_default();
    let mut missing = 0;
    for t in &mut job.textures {
        match game.served(&t.file) {
            Some(s) => t.source = format!("{}\t{}\t{}", s.source, s.size, s.mtime),
            None => missing += 1,
        }
    }
    let need = job.keep(&sources, |rel| disk.kind(&dir.join(rel)) == Some(EntryKind::File));
    let kept = job.textures.iter().filter(|t| t.picture == Some(true)).count();
    let (mut made, mut unread) = (0, 0);
    let mut file: Option<(String, Option<Vec<u8>>)> = None;
    for k in need {
        let t = &mut job.textures[k];
        if file.as_ref().is_none_or(|(f, _)| f != &t.file) {
            file = Some((t.file.clone(), game.read_served(&t.file)));
        }
        let b = file.as_ref().and_then(|(_, b)| b.as_deref());
        let l = b.and_then(|b| rules::find(b, &t.name));
        let fits =
            l.as_ref().is_some_and(|l| l.kind == rules::Kind::Plain2d && l.width == t.width && l.height == t.height);
        let (Some(b), Some(l), true) = (b, l, fits) else {
            // (a mod's file in the game's place, of another size)
            unread += 1;
            if unread <= 8 {
                log.warn(format!(
                    "texture packs: {}'s upscale: {} has no plain 2D texture {} of {}x{}: it is left out",
                    job.id, t.file, t.name, t.width, t.height
                ));
            }
            continue;
        };
        let rgba = match game.decode(l.format, l.width, l.height, l.gobs, l.bytes(b).unwrap_or_default()) {
            Decoded::Done(rgba) => rgba,
            Decoded::NotTaken => {
                t.picture = Some(false);
                continue;
            }
            Decoded::Bad => {
                unread += 1;
                if unread <= 8 {
                    log.warn(format!(
                        "texture packs: {}'s upscale: {}:{} (format {:x}) could not be decoded: it is left out",
                        job.id, t.file, t.name, l.format
                    ));
                }
                continue;
            }
            Decoded::NoDecoder => {
                log.warn(format!(
                    "texture packs: {}'s upscale: the renderer's texture decoder is not there (the renderer did not \
                     load): its job is not written",
                    job.id
                ));
                return log.0;
            }
        };
        let out = dir.join(t.in_rel());
        let png = encode_rgba(t.width, t.height, &rgba);
        let written =
            png.is_some_and(|png| out.parent().is_some_and(|p| disk.make_dirs(p)) && disk.write_atomic(&out, &png));
        if written {
            t.picture = Some(true);
            made += 1;
        } else {
            unread += 1;
            if unread <= 8 {
                log.warn(format!(
                    "texture packs: {}'s upscale: {} could not be written: {}:{} is left out",
                    job.id,
                    out.display(),
                    t.file,
                    t.name
                ));
            }
        }
    }
    let sources_path = dir.join(upscale::SOURCES);
    let _ = sources_path.parent().is_some_and(|p| disk.make_dirs(p))
        && disk.write_atomic(&sources_path, job.sources_text().as_bytes());
    if !disk.write_atomic(&dir.join(upscale::JOB), job.json().as_bytes()) {
        log.warn(format!("texture packs: {}'s upscale: its job could not be written in {}", job.id, dir.display()));
        return log.0;
    }
    let pictures = job.textures.iter().filter(|t| t.picture == Some(true)).count();
    let untaken = job.textures.iter().filter(|t| t.picture == Some(false)).count();
    log.info(format!(
        "texture packs: {}'s upscale: its job is written for the launcher's runner ({}): {pictures} textures, {made} \
         pictures made in {:.1} s, {kept} kept from an earlier start{}",
        job.id,
        dir.join(upscale::JOB).display(),
        t0.elapsed().as_secs_f64(),
        if pictures < job.textures.len() { " (the others are left out: below)" } else { "" }
    ));
    if untaken > 0 {
        log.info(format!(
            "texture packs: {}'s upscale: {untaken} textures are left out: a format the decoder does not take (float, \
             signed or 16-bit: a pack's image cannot replace them either)",
            job.id
        ));
    }
    if missing + unread > 0 {
        log.warn(format!(
            "texture packs: {}'s upscale: {} textures are left out: their files could not be read",
            job.id,
            missing + unread
        ));
    }
    log.0
}

#[cfg(test)]
mod tests;
