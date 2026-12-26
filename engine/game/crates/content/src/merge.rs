//! The merged-file step: files made on this PC from the RomFS layers and the parts the mods ship, served in the place
//! of the files they are made of. Ported in its role from `host/romfs_merge.c` (Modding API spec 6.1); the loader runs
//! it once every layer is added and before the resource size table is fitted (`Loader::publish_layers`), so the size
//! table sizes the files made. docs/modding/files.md is the mod author's guide.
//!
//! **The parts** ([`Parts`]), each with its mod's layer:
//!
//! - **Member files**: a mod's `romfs/<archive>/<member>`, a folder named as an archive (its name ends in `.zs`). The
//!   member's new bytes go into that archive (added when it lacks it) and into every other pack of the game's that
//!   carries a member of that path (replaced only there): the game loads a file by its path once, from whichever pack
//!   it reads first, so every copy has to agree. Two mods' member files of one path: the last layer's is used.
//! - **Typed patches** (`crate::patch`): a mod's `patches/<any path>.json`, and the patches its content stage wrote
//!   (`patches/` of the stage's folder). A patch's target is a file of the RomFS (what the layers serve, or the game's
//!   own) or else a member of the packs, changed in every pack that carries it. The patches of one target apply in the
//!   layers' order, each mod's in its files' paths' order, onto the file the layers serve (or the member a member file
//!   puts in); a mod lower in the list that serves the whole file wins over the patches of mods above it (for a pack's
//!   member: only when its copy changes that member). Two mods that write one key to different effects are a conflict,
//!   said in the log. A texts patch changes a text archive (`crate::text`); every other kind a BYML file.
//! - **Archives several mods ship whole** (the C's `merge_archives` in `host/mods.c`): a path two or more layers have,
//!   whose game file is a SARC archive (its path ends in `.zs`), is made one archive of all the copies
//!   ([`sarc::merge`]): each member from the copy that changed it from the game's, the lowest in the list where several
//!   did (said in the log as a conflict). Made first, so the member files and patches go into the archive made.
//!   A copy that cannot be read, or an archive that would be too large, leaves the lowest mod's whole copy served.
//! - **New packs** of the content stage (`packs/<name>.txt`, `crate::pack`): the pack of the actor a new actor copies,
//!   as the layers serve it once every member and patch is in, made the new actor's pack and served at
//!   `Pack/Actor/<name>.pack.zs`.
//!
//! **The cache.** Each file made is written in `modcache/files/` under a name of the content it is made of (a patched
//! file's: the file it was made of and the patches' texts; an archive's: its members put; a new pack's: its bytes),
//! so a start with the same files finds it made and writes nothing. Which of the game's packs carry which members is
//! read once, when a member file or a member's patch first needs it, and kept in `modcache/members.txt` (by the packs'
//! paths and sizes). With no part in any mod nothing is read and nothing is written.
//!
//! An archive made of several copies has a record beside it (`<file>.txt`: what each copy gave and the conflicts), so a
//! start whose copies have the same sizes and times of writing reads none of them and still says the conflicts.
//!
//! A new pack's model and animations are checked against it before it is served (a model of the mod's, or a game
//! model of `content.modelOf`'s: [`crate::assets::model_check`], [`crate::assets::skeleton_check`],
//! [`crate::assets::anim_check`]); a model that cannot be used leaves the actor out, said in the log. Its skin (the
//! spec's `skin` lines) is made after it: the copied model with the skin's textures, and each image made a BNTX, served
//! under the skin's project. A tree that adds nodes is checked against the game's tree schema, which the content stage
//! makes ([`ainb_schema`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::byml::Document;
use crate::layers::{self, Builder};
use crate::patch::{OpFailure, Patch, PatchKind, PatchUse};
use crate::sarc::{self, Put, PutStatus};
use crate::text::{self, Tags};

/// The made files' folder in `modcache/`.
pub const FILES_DIR: &str = "files";
/// The record of which game packs carry which members, in `modcache/`.
pub const MEMBERS_FILE: &str = "members.txt";
/// The record's first line.
const MEMBERS_RECORD: &str = "claysong pack members 1";
/// Bytes of a file read (an archive, a member file, a pack): the game's largest pack is 24 MiB.
pub const PART_MAX: usize = 256 << 20;
/// Bytes of a patch file read (it must be shorter than [`crate::patch::MAX`]).
const PATCH_MAX: usize = crate::patch::MAX;
/// How deep the game's `Pack/` folder is walked.
const PACK_DEPTH: usize = 8;
/// Lines of conflicts and failures logged, at most.
const LINES: usize = 32;
/// The first line of the record beside an archive made of several mods' copies.
const ARCHIVE_RECORD: &str = "claysong archive merge 1";
/// Members several mods changed that the log names, an archive.
const CLASH_LINES: usize = 16;

/// What the step reads and writes: the game's RomFS, the mods' files and the cache. [`HostRom`] is the game's; tests
/// give their own.
pub trait Rom {
    /// A file of the game's RomFS by its path (its letters in any case), decoded when it is a `.zs`; `None` when the
    /// game has none.
    fn game(&self, rel: &str) -> Option<Vec<u8>>;
    /// A folder of the game's RomFS: each entry's name and whether it is a folder; `None` when there is none.
    fn game_list(&self, rel: &str) -> Option<Vec<(String, bool)>>;
    /// A game file's size, `None` when the game has none.
    fn game_size(&self, rel: &str) -> Option<u64>;
    /// A host file (a mod's, or one made in the cache) read whole, decoded when `zs`; `None` when it cannot be.
    fn host(&self, path: &Path, zs: bool) -> Option<Vec<u8>>;
    /// Whether a host file is there.
    fn exists(&self, path: &Path) -> bool;
    /// `data` written at `path` whole (its folders made), as a zstd frame when `zs`: whether it was written.
    fn write(&self, path: &Path, data: &[u8], zs: bool) -> bool;
    /// The files directly in a host folder (not its folders), for the sweep ([`sweep`]); none by default.
    fn host_files(&self, _dir: &Path) -> Vec<HostFile> {
        Vec::new()
    }
    /// A host file removed: whether it was. Nothing by default.
    fn remove(&self, _path: &Path) -> bool {
        false
    }
}

/// A file of a host folder, as [`Rom::host_files`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFile {
    /// Its name in the folder.
    pub name: String,
    /// Its bytes.
    pub size: u64,
    /// Its last write, in any unit that orders (0 not known).
    pub mtime: u64,
}

/// The host's side: the game's RomFS through `host-sys`, the files of this PC. A text archive is the one the build
/// reworded for the PC where there is one ([`crate::texts`]), so a texts patch keeps that wording.
#[derive(Debug)]
pub struct HostRom {
    texts: crate::texts::Texts,
}

impl HostRom {
    /// The host's, with the texts as this run serves them.
    #[must_use]
    pub fn new() -> HostRom {
        HostRom { texts: crate::texts::Texts::from_host() }
    }
}

impl Default for HostRom {
    fn default() -> HostRom {
        HostRom::new()
    }
}

impl Rom for HostRom {
    fn game(&self, rel: &str) -> Option<Vec<u8>> {
        if let Some(pc) = self.texts.file(&layers::key(rel), None) {
            return host_sys::files::zs_read(&pc, PART_MAX);
        }
        let spelled = host_sys::romfs::case(rel)?;
        if is_zs(&spelled) {
            host_sys::romfs::read_zs(&spelled, PART_MAX)
        } else {
            host_sys::romfs::read(&spelled, PART_MAX)
        }
    }
    fn game_list(&self, rel: &str) -> Option<Vec<(String, bool)>> {
        Some(host_sys::romfs::list(rel)?.into_iter().map(|e| (e.name, e.is_dir)).collect())
    }
    fn game_size(&self, rel: &str) -> Option<u64> {
        host_sys::romfs::stat(&host_sys::romfs::case(rel)?)
    }
    fn host(&self, path: &Path, zs: bool) -> Option<Vec<u8>> {
        if zs {
            return host_sys::files::zs_read(path, PART_MAX);
        }
        let meta = std::fs::metadata(path).ok()?;
        if meta.len() > PART_MAX as u64 {
            return None;
        }
        std::fs::read(path).ok()
    }
    fn exists(&self, path: &Path) -> bool {
        path.is_file()
    }
    fn write(&self, path: &Path, data: &[u8], zs: bool) -> bool {
        if let Some(dir) = path.parent()
            && std::fs::create_dir_all(dir).is_err()
        {
            return false;
        }
        if zs {
            return host_sys::files::zs_write(path, data);
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".new");
        let tmp = PathBuf::from(tmp);
        if std::fs::write(&tmp, data).is_err() || std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        true
    }
    fn host_files(&self, dir: &Path) -> Vec<HostFile> {
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        rd.filter_map(Result::ok)
            .filter_map(|e| {
                let meta = e.metadata().ok().filter(std::fs::Metadata::is_file)?;
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
                Some(HostFile { name: e.file_name().into_string().ok()?, size: meta.len(), mtime })
            })
            .collect()
    }
    fn remove(&self, path: &Path) -> bool {
        std::fs::remove_file(path).is_ok()
    }
}

/// A typed patch file of a mod's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchFile {
    /// Its mod's layer.
    pub layer: usize,
    /// Its path in the mod's folder, for the log and the order (`patches/x.json`, `content/patches/x.json`).
    pub name: String,
    /// The file on this PC.
    pub host: PathBuf,
    /// Its text when Claysong made it rather than read it from `host` (a mod's game language's texts,
    /// api::loader's `language_patches`).
    pub text: Option<Vec<u8>>,
}

/// A member file of a mod's (`romfs/<archive>/<member>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberFile {
    /// Its mod's layer.
    pub layer: usize,
    /// The archive's RomFS path, as the mod spells it (`Pack/Actor/Enemy_X.pack.zs`).
    pub archive: String,
    /// The member's path inside the archive, as the mod spells it.
    pub member: String,
    /// The file on this PC.
    pub host: PathBuf,
}

/// A new pack of a content stage's (`packs/<name>.txt` of its folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPack {
    /// Its mod's layer.
    pub layer: usize,
    /// The spec on this PC.
    pub spec: PathBuf,
    /// The stage's folder, which the spec's files are read from.
    pub dir: PathBuf,
}

/// Every part the mods ship, as the loader's walk found them, in the layers' order.
#[derive(Debug, Clone, Default)]
pub struct Parts {
    /// Typed patch files.
    pub patches: Vec<PatchFile>,
    /// Member files.
    pub members: Vec<MemberFile>,
    /// New packs.
    pub packs: Vec<NewPack>,
}

impl Parts {
    /// Whether no mod ships any part.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.patches.is_empty() && self.members.is_empty() && self.packs.is_empty()
    }
}

/// What one layer's parts came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Count {
    /// Its patch files.
    pub patch_files: usize,
    /// Those that are not patch files.
    pub patch_bad: usize,
    /// Those applied (some of their ops at least).
    pub patched: usize,
    /// Those with ops that do not apply, or whose target is in no file.
    pub patch_failed: usize,
    /// Those whose target a mod lower in the list serves whole.
    pub patch_taken: usize,
    /// Its member files.
    pub members: usize,
    /// Those that went into a pack.
    pub members_used: usize,
    /// Those a mod lower in the list put in instead, or that went nowhere.
    pub members_unused: usize,
    /// Its new packs made.
    pub packs: usize,
    /// Its new packs that could not be made.
    pub packs_failed: usize,
    /// Its whole copies of archives made one with other mods' copies.
    pub archives_merged: usize,
    /// Its changes of members of those archives that another copy's change won.
    pub archive_lost: usize,
    /// The first conflict it is in, in words.
    pub conflict: String,
}

/// What the step did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Merged {
    /// Each layer's counts, by its number.
    pub counts: BTreeMap<usize, Count>,
    /// Files served from the cache in the place of others (made now or found made).
    pub served: usize,
    /// Of those, the files written now.
    pub written: usize,
    /// Every file of `modcache/files/` this step serves (made now or found made), and the records beside them: what a
    /// sweep keeps ([`sweep`]).
    pub used: BTreeSet<PathBuf>,
}

/// Whether a path names a zstd frame (`.zs`, any case).
fn is_zs(rel: &str) -> bool {
    rel.len() >= 3 && rel.as_bytes()[rel.len() - 3..].eq_ignore_ascii_case(b".zs")
}

/// FNV-1a 64 over `bytes`, from `h`.
fn mix(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, &c| (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3))
}

/// FNV-1a 64 over a string and a NUL after it, from `h`.
fn mix_str(h: u64, s: &str) -> u64 {
    mix(mix(h, s.as_bytes()), &[0])
}

const SEED: u64 = 0xcbf2_9ce4_8422_2325;

/// The last part of a path.
fn leaf(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// A patch read, with its file's text (what a made file's name is of).
struct Read {
    file: usize,
    patch: Patch,
    text: Vec<u8>,
}

/// The step's state while it runs.
struct Step<'a, 'l, 'b> {
    b: &'b mut Builder<'l>,
    rom: &'a dyn Rom,
    files_dir: PathBuf,
    cache_dir: &'a Path,
    names: &'a dyn Fn(usize) -> String,
    out: Merged,
    lines: usize,
    /// Which game packs carry each member, read once when first needed.
    carriers: Option<BTreeMap<String, Vec<String>>>,
    /// The members to put into each pack (by its key): its spelling and each member's new bytes, by name.
    puts: BTreeMap<String, (String, BTreeMap<String, PutOne>)>,
    /// The archives made of several mods' copies, by their keys.
    merged: BTreeSet<String>,
}

/// What became of an archive several layers ship whole.
enum Archive {
    /// Not an archive of the game's: the lowest copy is served whole, as any file several mods have.
    Plain,
    /// Made one of all the copies (found made before: `cached`).
    Merged { cached: bool },
    /// Nothing of the copies above the lowest would be in it, or it would be too large: the lowest copy whole.
    Kept,
    /// A copy, or the game's, cannot be read: the lowest copy whole.
    Unreadable,
}

/// The record beside an archive made of several copies: its members, each copy's counts and the conflicts.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ArchiveRecord {
    /// The archive's members; 0 when none was made (the lowest copy served whole).
    members: usize,
    copies: Vec<sarc::CopyStats>,
    /// Each conflict: the copy that lost, the one that won, the member.
    clashes: Vec<(usize, usize, String)>,
}

impl ArchiveRecord {
    fn text(&self) -> String {
        let mut t = format!("{ARCHIVE_RECORD}\nmembers {}\n", self.members);
        for c in &self.copies {
            t.push_str(&format!("copy {} {} {}\n", c.used, c.lost, c.dropped));
        }
        for (loser, winner, name) in &self.clashes {
            t.push_str(&format!("clash {loser} {winner} {name}\n"));
        }
        t
    }

    /// A record's text read, for `n` copies: `None` when it is not one of that many (anybody can have changed it).
    fn parse(text: &[u8], n: usize) -> Option<ArchiveRecord> {
        let text = std::str::from_utf8(text).ok()?;
        let mut lines = text.lines();
        if lines.next()? != ARCHIVE_RECORD {
            return None;
        }
        let members = lines.next()?.strip_prefix("members ")?.parse().ok()?;
        let mut r = ArchiveRecord { members, copies: Vec::new(), clashes: Vec::new() };
        for line in lines {
            if let Some(c) = line.strip_prefix("copy ") {
                let mut w = c.split(' ').map(str::parse::<u32>);
                let (Some(Ok(used)), Some(Ok(lost)), Some(Ok(dropped)), None) =
                    (w.next(), w.next(), w.next(), w.next())
                else {
                    return None;
                };
                r.copies.push(sarc::CopyStats { used, lost, dropped });
            } else {
                let c = line.strip_prefix("clash ")?;
                let mut w = c.splitn(3, ' ');
                let (Some(Ok(loser)), Some(Ok(winner)), Some(name)) =
                    (w.next().map(str::parse), w.next().map(str::parse), w.next())
                else {
                    return None;
                };
                if loser >= n || winner >= n {
                    return None;
                }
                r.clashes.push((loser, winner, name.to_owned()));
            }
        }
        (r.copies.len() == n).then_some(r)
    }
}

/// The record's path beside a made file.
fn record_path(made: &Path) -> PathBuf {
    let mut p = made.as_os_str().to_owned();
    p.push(".txt");
    PathBuf::from(p)
}

/// One member to put into a pack.
struct PutOne {
    data: Vec<u8>,
    /// A member the pack lacks is not added (a carrier other than the archive a member file names).
    only_replace: bool,
}

impl Step<'_, '_, '_> {
    fn count(&mut self, layer: usize) -> &mut Count {
        self.out.counts.entry(layer).or_default()
    }

    fn say(&mut self, line: &str) {
        if self.lines < LINES {
            host_sys::log::info(&format!("mods: {line}"));
        } else if self.lines == LINES {
            host_sys::log::info("mods: (more lines of the merged files are left out)");
        }
        self.lines = self.lines.saturating_add(1);
    }

    /// The bytes the layers serve for a RomFS path, decoded, and the layer of its top copy (`None`: the game's own).
    fn served(&self, rel: &str) -> Option<(Vec<u8>, Option<usize>)> {
        let zs = is_zs(rel);
        if let Some(e) = self.b.find(&layers::key(rel)) {
            if e.is_dir() {
                return None;
            }
            let top = e.top().map(|t| t.layer);
            if let Some(m) = e.made() {
                return self.rom.host(m, zs).map(|d| (d, top));
            }
            if let Some(t) = e.top() {
                return self.rom.host(&t.host, zs).map(|d| (d, top));
            }
        }
        self.rom.game(rel).map(|d| (d, None))
    }

    /// Whether the layers or the game have a file at a RomFS path.
    fn is_file(&self, rel: &str) -> bool {
        match self.b.find(&layers::key(rel)) {
            Some(e) if e.is_dir() => false,
            Some(e) if e.top().is_some() || e.made().is_some() => true,
            _ => self.rom.game_size(rel).is_some(),
        }
    }

    /// A made file written into the cache (unless it is there already) under a name of `key`, and served at `rel` in
    /// the place of what the layers had there.
    fn serve(&mut self, rel: &str, key: u64, data: &[u8]) -> bool {
        let path = self.made_path(rel, key);
        if !self.rom.exists(&path) {
            if !self.rom.write(&path, data, is_zs(rel)) {
                host_sys::log::warn(&format!(
                    "mods: cannot write {}: {rel} is served as the layers have it",
                    path.display()
                ));
                return false;
            }
            self.out.written += 1;
        }
        self.serve_made(rel, &path);
        true
    }

    /// The path in `modcache/files/` of the file made for `rel` of the content `key`.
    fn made_path(&self, rel: &str, key: u64) -> PathBuf {
        self.files_dir.join(format!("{key:016x}.{}", leaf(rel)))
    }

    /// A file of the cache, there already, served at `rel` in the place of what the layers had there.
    fn serve_made(&mut self, rel: &str, path: &Path) {
        let k = layers::key(rel);
        self.b.path(&k, rel);
        self.b.made(&k, Some(path));
        self.out.served += 1;
        self.out.used.insert(path.to_owned());
    }

    /// The game's packs that carry each member (`Pack/` and below, `*.pack.zs`): read from the record when it was made
    /// of the same packs, else looked into now and the record written.
    fn carriers(&mut self) -> &BTreeMap<String, Vec<String>> {
        if self.carriers.is_none() {
            let made = self.read_carriers();
            self.carriers = Some(made);
        }
        self.carriers.get_or_insert_with(BTreeMap::new)
    }

    fn read_carriers(&self) -> BTreeMap<String, Vec<String>> {
        let t0 = host_sys::time::now_ns();
        let mut packs: Vec<(String, u64)> = Vec::new();
        walk_packs(self.rom, "Pack", 0, &mut packs);
        packs.sort();
        let key = packs
            .iter()
            .fold(mix_str(SEED, MEMBERS_RECORD), |h, (rel, size)| mix(mix_str(h, rel), &size.to_le_bytes()));
        let head = format!("{MEMBERS_RECORD}\nkey {key:016x}\n");
        let record = self.cache_dir.join(MEMBERS_FILE);
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if let Some(text) = self.rom.host(&record, false)
            && text.starts_with(head.as_bytes())
        {
            for line in String::from_utf8_lossy(&text[head.len()..]).lines() {
                if let Some((pack, member)) = line.split_once('\t') {
                    out.entry(member.to_owned()).or_default().push(pack.to_owned());
                }
            }
            return out;
        }
        let mut text = head;
        for (rel, _) in &packs {
            let Some(data) = self.rom.game(rel) else { continue };
            let Ok(members) = sarc::members(&data) else { continue };
            for m in members {
                // (a member's name is a line of the record: no control characters)
                let Some(name) = m.name_str().filter(|n| !n.bytes().any(|c| c < 0x20 || c == 0x7f)) else { continue };
                out.entry(name.to_owned()).or_default().push(rel.clone());
                text.push_str(rel);
                text.push('\t');
                text.push_str(name);
                text.push('\n');
            }
        }
        if !self.rom.write(&record, text.as_bytes(), false) {
            host_sys::log::warn(&format!(
                "mods: cannot write {}: the game's packs are looked into again at the next start",
                record.display()
            ));
        }
        host_sys::log::info(&format!(
            "mods: the game's packs looked into for their members ({} packs, {} member paths), {} ms",
            packs.len(),
            out.len(),
            (host_sys::time::now_ns() - t0) / 1_000_000
        ));
        out
    }

    /// The member as it goes into a pack now: one put this step already, else the pack's as the layers serve it.
    fn member_now(&self, pack: &str, member: &str) -> Option<Vec<u8>> {
        if let Some((_, puts)) = self.puts.get(&layers::key(pack))
            && let Some(p) = puts.get(member)
        {
            return Some(p.data.clone());
        }
        let (data, _) = self.served(pack)?;
        sarc::find(&data, member.as_bytes()).ok()?.first().map(|d| d.to_vec())
    }

    fn put(&mut self, pack: &str, member: &str, data: Vec<u8>, only_replace: bool) {
        let e = self.puts.entry(layers::key(pack)).or_insert_with(|| (pack.to_owned(), BTreeMap::new()));
        let only_replace = e.1.get(member).map_or(only_replace, |p| p.only_replace && only_replace);
        e.1.insert(member.to_owned(), PutOne { data, only_replace });
    }

    /// The top layer of a pack, when it is a mod's copy that changes `member` from the game's (a mod lower in the list
    /// that serves the whole pack with its own change of the member wins over the parts of mods above it).
    fn pack_changes(&self, pack: &str, member: &str) -> Option<usize> {
        let (served, top) = self.served(pack)?;
        let top = top?;
        let of = |data: &[u8]| sarc::find(data, member.as_bytes()).ok()?.first().map(|d| d.to_vec());
        let theirs = of(&served);
        let game = self.rom.game(pack).and_then(|g| of(&g));
        if theirs == game {
            return None;
        }
        let key = layers::key(pack);
        if !self.merged.contains(&key) {
            return Some(top);
        }
        // (an archive made of several copies: the copy that changed the member decides, not the lowest one)
        let e = self.b.find(&key)?;
        e.copies()
            .iter()
            .rev()
            .find(|c| self.rom.host(&c.host, is_zs(pack)).is_some_and(|d| of(&d) != game))
            .map_or(Some(top), |c| Some(c.layer))
    }

    /// The archives several layers ship whole (see the module's doc): each made one of all its copies, in the paths'
    /// order, before the member files and patches go in.
    fn archives(&mut self) {
        let several: Vec<(String, Vec<layers::LayerCopy>)> = self
            .b
            .table()
            .iter()
            .filter(|(_, e)| several_copies(e))
            .map(|(_, e)| (e.rel().to_owned(), e.copies().to_vec()))
            .collect();
        if several.is_empty() {
            return;
        }
        let t0 = host_sys::time::now_ns();
        let (mut merged, mut cached, mut kept, mut unreadable) = (0, 0, 0, 0);
        for (rel, copies) in several {
            match self.archive_one(&rel, &copies) {
                Archive::Plain => {}
                Archive::Merged { cached: c } => {
                    merged += 1;
                    cached += usize::from(c);
                    self.merged.insert(layers::key(&rel));
                }
                Archive::Kept => kept += 1,
                Archive::Unreadable => unreadable += 1,
            }
        }
        if merged + kept + unreadable > 0 {
            host_sys::log::info(&format!(
                "mods: archives several mods have: {merged} served as one archive of the mods' copies ({cached} as made \
                 before), {} as the lowest mod's own file ({unreadable} of them: a copy cannot be read), {} ms",
                kept + unreadable,
                (host_sys::time::now_ns() - t0) / 1_000_000
            ));
        }
    }

    /// One archive several layers ship whole: made one of its copies (or found made, by their sizes and times of
    /// writing), and served in their place.
    fn archive_one(&mut self, rel: &str, copies: &[layers::LayerCopy]) -> Archive {
        let Some(game_size) = self.rom.game_size(rel) else { return Archive::Plain };
        let Some(top) = copies.last().map(|c| c.layer) else { return Archive::Plain };
        // (what it is made of: the game's file by its size, each copy by its place, path, size and last write)
        let mut key = mix_str(mix_str(SEED, ARCHIVE_RECORD), &layers::key(rel));
        key = mix(key, &game_size.to_le_bytes());
        for c in copies {
            key = mix(key, &(c.layer as u64).to_le_bytes());
            key = mix_str(key, &c.host.to_string_lossy());
            key = mix(mix(key, &c.size.to_le_bytes()), &c.mtime.to_le_bytes());
        }
        let path = self.made_path(rel, key);
        let record = record_path(&path);
        // (a copy whose last write is not known is read every time)
        if copies.iter().all(|c| c.mtime != 0)
            && let Some(r) = self.rom.host(&record, false).and_then(|t| ArchiveRecord::parse(&t, copies.len()))
        {
            if r.members == 0 {
                self.out.used.insert(record);
                return Archive::Kept;
            }
            if self.rom.exists(&path) {
                self.out.used.insert(record);
                self.archive_said(rel, copies, &r, true);
                self.serve_made(rel, &path);
                return Archive::Merged { cached: true };
            }
        }
        let Some(game) = self.rom.game(rel) else { return Archive::Plain };
        if !game.starts_with(b"SARC") {
            return Archive::Plain;
        }
        let mut data = Vec::with_capacity(copies.len());
        for c in copies {
            let Some(d) = self.rom.host(&c.host, is_zs(rel)) else {
                let line = format!(
                    "{rel}: {}'s copy cannot be decompressed (its frame gives no size, names a dictionary the game \
                     does not have, or holds too much): the copies are not made one, {}'s whole file is served",
                    (self.names)(c.layer),
                    (self.names)(top)
                );
                self.say(&line);
                return Archive::Unreadable;
            };
            data.push(d);
        }
        let refs: Vec<&[u8]> = data.iter().map(Vec::as_slice).collect();
        let m = match sarc::merge(&game, &refs, PART_MAX) {
            Ok(m) => m,
            Err(e) => {
                let line = match e {
                    sarc::SarcError::TooLarge => format!(
                        "{rel}: one archive of the mods' copies would be too large (over {} MiB, or larger than the \
                         copies together) or hold too many files: {}'s whole file is served",
                        PART_MAX >> 20,
                        (self.names)(top)
                    ),
                    sarc::SarcError::CopyUnreadable { copy } => format!(
                        "{rel}: {}'s copy cannot be read as an archive: the copies are not made one, {}'s whole file \
                         is served",
                        copies.get(copy).map(|c| (self.names)(c.layer)).unwrap_or_default(),
                        (self.names)(top)
                    ),
                    sarc::SarcError::Unreadable => format!(
                        "{rel}: the game's copy cannot be read as an archive: the copies are not made one, {}'s whole \
                         file is served",
                        (self.names)(top)
                    ),
                    sarc::SarcError::HashClash => format!(
                        "{rel}: two names of the copies have one hash, which an archive cannot hold: the copies are not \
                         made one, {}'s whole file is served",
                        (self.names)(top)
                    ),
                };
                self.say(&line);
                return if e == sarc::SarcError::TooLarge { Archive::Kept } else { Archive::Unreadable };
            }
        };
        let clashes = m
            .clashes
            .iter()
            .filter_map(|c| {
                let name = String::from_utf8_lossy(&c.member);
                (!name.bytes().any(|b| b < 0x20 || b == 0x7f)).then(|| (c.loser, c.winner, name.into_owned()))
            })
            .collect();
        let r = ArchiveRecord { members: m.archive.as_ref().map_or(0, |a| a.1), copies: m.copies, clashes };
        let Some((bytes, _)) = m.archive else {
            if self.rom.write(&record, r.text().as_bytes(), false) {
                self.out.used.insert(record);
            }
            return Archive::Kept;
        };
        if !self.rom.exists(&path) {
            if !self.rom.write(&path, &bytes, is_zs(rel)) {
                host_sys::log::warn(&format!(
                    "mods: cannot write {}: {}'s whole file is served for {rel}",
                    path.display(),
                    (self.names)(top)
                ));
                return Archive::Kept;
            }
            self.out.written += 1;
        }
        // (the record after the archive: a record never stands for an archive that is not there whole)
        if self.rom.write(&record, r.text().as_bytes(), false) {
            self.out.used.insert(record);
        }
        self.archive_said(rel, copies, &r, false);
        self.serve_made(rel, &path);
        Archive::Merged { cached: false }
    }

    /// An archive made of several copies said in the log and counted for each copy's mod.
    fn archive_said(&mut self, rel: &str, copies: &[layers::LayerCopy], r: &ArchiveRecord, cached: bool) {
        let mut list = Vec::new();
        for (c, s) in copies.iter().zip(&r.copies) {
            let k = self.count(c.layer);
            k.archives_merged += 1;
            k.archive_lost += s.lost as usize;
            list.push(format!("{} of {}", s.used, (self.names)(c.layer)));
        }
        let dropped = r.copies.last().is_some_and(|c| c.dropped > 0);
        let line = format!(
            "{rel}: {} mods' copies served as one archive, each file inside it from the mod that changed it ({}); {} \
             files in it{}, {}",
            copies.len(),
            list.join(", "),
            r.members,
            if dropped { ", some of the game's left out as the lowest mod has it" } else { "" },
            if cached { "as made before" } else { "made now" }
        );
        self.say(&line);
        for (k, (loser, winner, member)) in r.clashes.iter().enumerate() {
            let (Some(lo), Some(win)) = (copies.get(*loser), copies.get(*winner)) else { continue };
            let (a, b) = ((self.names)(lo.layer), (self.names)(win.layer));
            let words = format!("{rel}: {member} is changed by both {a} and {b}: {b}'s is used (lower in the list)");
            for layer in [lo.layer, win.layer] {
                let c = self.count(layer);
                if c.conflict.is_empty() {
                    c.conflict.clone_from(&words);
                }
            }
            if k < CLASH_LINES {
                self.say(&words);
            } else if k == CLASH_LINES {
                let more = format!("{rel}: and {} more files changed by several mods", r.clashes.len() - CLASH_LINES);
                self.say(&more);
            }
        }
    }

    /// The member files: each member's last layer's file into the archive it names (added there when it lacks it) and
    /// into every game pack that carries it.
    fn members(&mut self, parts: &Parts) {
        let mut by: BTreeMap<(String, String), Vec<&MemberFile>> = BTreeMap::new();
        for m in &parts.members {
            self.count(m.layer).members += 1;
            by.entry((layers::key(&m.archive), m.member.clone())).or_default().push(m);
        }
        for ((_, member), mut files) in by {
            files.sort_by_key(|m| m.layer);
            let Some(&last) = files.last() else { continue };
            for lost in &files[..files.len() - 1] {
                self.count(lost.layer).members_unused += 1;
                let line = format!(
                    "{}'s {}/{member} is not used: {} (lower in the list) puts its own in",
                    (self.names)(lost.layer),
                    lost.archive,
                    (self.names)(last.layer)
                );
                self.say(&line);
            }
            let Some(data) = self.rom.host(&last.host, false) else {
                self.count(last.layer).members_unused += 1;
                continue;
            };
            let mut packs: Vec<(String, bool)> = Vec::new();
            if self.is_file(&last.archive) {
                packs.push((last.archive.clone(), false));
            }
            let named = layers::key(&last.archive);
            let carriers = self.carriers().get(&member).cloned().unwrap_or_default();
            packs.extend(carriers.into_iter().filter(|p| layers::key(p) != named).map(|p| (p, true)));
            let mut used = false;
            for (pack, only_replace) in packs {
                // (a mod lower in the list whose whole copy of the pack changes the member wins)
                if self.pack_changes(&pack, &member).is_some_and(|top| top > last.layer) {
                    continue;
                }
                self.put(&pack, &member, data.clone(), only_replace);
                used = true;
            }
            let c = self.count(last.layer);
            if used {
                c.members_used += 1;
            } else {
                c.members_unused += 1;
                let line = format!(
                    "{}'s {}/{member} goes nowhere: no archive of that path, and no game pack carries it",
                    (self.names)(last.layer),
                    last.archive
                );
                self.say(&line);
            }
        }
    }

    /// The patches of one target applied to `base` (a BYML document, a text archive or an event flow): the bytes
    /// made, `None` when nothing applied. Says the conflicts and the ops that failed, and counts each file.
    fn apply(&mut self, target: &str, base: &[u8], reads: &[&Read], parts: &Parts) -> Option<Vec<u8>> {
        let uses: Vec<PatchUse<'_>> = reads
            .iter()
            .map(|r| PatchUse {
                patch: &r.patch,
                layer: i32::try_from(parts.patches[r.file].layer).unwrap_or(i32::MAX),
            })
            .collect();
        // (the target's own header picks the applier: an event flow takes the flow patches, any other file the rest; a
        // patch of the other kind fails alone, and the others still apply)
        let flow = crate::evfl::is_flow(base);
        let fits = |u: &PatchUse<'_>| (u.patch.kind == PatchKind::Flow) == flow;
        let index: Vec<usize> = (0..uses.len()).filter(|&i| fits(&uses[i])).collect();
        let fit: Vec<PatchUse<'_>> = index.iter().map(|&i| uses[i]).collect();
        let mut wrong: Vec<OpFailure> = Vec::new();
        for (i, u) in uses.iter().enumerate().filter(|(_, u)| !fits(u)) {
            let why = if flow {
                format!(
                    "{target} is an event flow: only flow patches apply to it ({} patches do not)",
                    u.patch.kind.key()
                )
            } else {
                format!("{target} is no event flow: a flow patch does not apply to it")
            };
            wrong.push(OpFailure { patch: i, op: 0, why });
        }
        let texts = fit.iter().any(|u| u.patch.kind == PatchKind::Texts);
        let (made, failures) = if fit.is_empty() {
            (None, Vec::new())
        } else if flow {
            // (each mod's new events named after it)
            let names = self.names;
            let mod_id = |layer: i32| usize::try_from(layer).map(names).unwrap_or_default();
            let out = crate::evfl::apply(base, &fit, &mod_id);
            (out.flow, out.failures)
        } else if texts {
            let out = text::apply(base, &fit, Tags::game());
            (out.archive, out.failures)
        } else {
            match Document::read(base) {
                Ok(mut doc) => {
                    let out = crate::patch::apply(&mut doc, &fit);
                    let made = if out.applied > 0 { doc.write().ok() } else { None };
                    (made, out.failures)
                }
                Err(e) => {
                    for &i in &index {
                        let layer = parts.patches[reads[i].file].layer;
                        self.count(layer).patch_failed += 1;
                        let line = format!(
                            "{}'s {}: {target} is no BYML file ({e})",
                            (self.names)(layer),
                            parts.patches[reads[i].file].name
                        );
                        self.say(&line);
                    }
                    if wrong.is_empty() {
                        return None;
                    }
                    (None, Vec::new())
                }
            }
        };
        let mut failures: Vec<OpFailure> =
            failures.into_iter().map(|f| OpFailure { patch: index[f.patch], ..f }).collect();
        failures.append(&mut wrong);
        for c in crate::patch::conflicts(&uses) {
            let (lose, win) = (parts.patches[reads[c.loser].file].layer, parts.patches[reads[c.winner].file].layer);
            let (a, b) = ((self.names)(lose), (self.names)(win));
            let words =
                format!("Both {a} and {b} set {}'s {}: {b}'s is used", leaf(target), c.path.trim_start_matches('/'));
            for layer in [lose, win] {
                let k = self.count(layer);
                if k.conflict.is_empty() {
                    k.conflict.clone_from(&words);
                }
            }
            self.say(&words);
        }
        let mut failed: BTreeSet<usize> = BTreeSet::new();
        for f in &failures {
            if !failed.insert(f.patch) {
                continue;
            }
            let p = &parts.patches[reads[f.patch].file];
            let line = format!(
                "{}'s {}: op {} does not apply to {target}: {}",
                (self.names)(p.layer),
                p.name,
                f.op + 1,
                f.why
            );
            self.say(&line);
        }
        for (u, r) in reads.iter().enumerate() {
            let layer = parts.patches[r.file].layer;
            if failed.contains(&u) {
                self.count(layer).patch_failed += 1;
            }
            if made.is_some() {
                self.count(layer).patched += 1;
            }
        }
        made
    }

    /// The patches whose layer is below `top` are taken by that layer's whole copy: said and left out.
    fn keep_above<'r>(&mut self, target: &str, reads: &[&'r Read], top: Option<usize>, parts: &Parts) -> Vec<&'r Read> {
        let mut kept = Vec::new();
        for &r in reads {
            let p = &parts.patches[r.file];
            match top {
                Some(top) if top > p.layer => {
                    self.count(p.layer).patch_taken += 1;
                    let line = format!(
                        "{}'s {} is not used: {} (lower in the list) serves {target} whole",
                        (self.names)(p.layer),
                        p.name,
                        (self.names)(top)
                    );
                    self.say(&line);
                }
                _ => kept.push(r),
            }
        }
        kept
    }

    /// The typed patches: each target's, onto the file the layers serve, or onto the member in every pack that
    /// carries it.
    fn patches(&mut self, parts: &Parts) {
        let mut reads: Vec<Read> = Vec::new();
        for (i, f) in parts.patches.iter().enumerate() {
            self.count(f.layer).patch_files += 1;
            let text = match &f.text {
                Some(t) => Some(t.clone()),
                None => self.rom.host(&f.host, false),
            }
            .filter(|t| t.len() < PATCH_MAX);
            match text.as_deref().map(Patch::parse) {
                Some(Ok(patch)) => reads.push(Read { file: i, patch, text: text.unwrap_or_default() }),
                Some(Err(e)) => {
                    self.count(f.layer).patch_bad += 1;
                    let line = format!("{}'s {} is not a patch file: {e}", (self.names)(f.layer), f.name);
                    self.say(&line);
                }
                None => {
                    self.count(f.layer).patch_bad += 1;
                    let line = format!("{}'s {} cannot be read", (self.names)(f.layer), f.name);
                    self.say(&line);
                }
            }
        }
        // (by target, then the layers' order, then the file's path)
        reads.sort_by(|a, b| {
            let (pa, pb) = (&parts.patches[a.file], &parts.patches[b.file]);
            (layers::key(&a.patch.target), pa.layer, &pa.name).cmp(&(layers::key(&b.patch.target), pb.layer, &pb.name))
        });
        let mut at = 0;
        while at < reads.len() {
            let key = layers::key(&reads[at].patch.target);
            let end =
                reads[at..].iter().position(|r| layers::key(&r.patch.target) != key).map_or(reads.len(), |n| at + n);
            let group: Vec<&Read> = reads[at..end].iter().collect();
            let target = group[0].patch.target.clone();
            if self.is_file(&target) {
                self.patch_file(&target, &group, parts);
            } else {
                self.patch_member(&target, &group, parts);
            }
            at = end;
        }
    }

    fn patch_file(&mut self, target: &str, group: &[&Read], parts: &Parts) {
        let Some((base, top)) = self.served(target) else {
            for r in group {
                let p = &parts.patches[r.file];
                self.count(p.layer).patch_failed += 1;
            }
            let line = format!("{target} cannot be read: its patches are not applied");
            self.say(&line);
            return;
        };
        let kept = self.keep_above(target, group, top, parts);
        if kept.is_empty() {
            return;
        }
        let Some(made) = self.apply(target, &base, &kept, parts) else { return };
        let mut key = mix_str(mix(SEED, b"claysong merged file 1"), target);
        key = mix(key, &mix(SEED, &base).to_le_bytes());
        for r in &kept {
            key = mix(key, &r.text);
            if r.patch.kind == PatchKind::Flow {
                // (a flow patch's new events and its own flags are named after its mod: the same text of another mod
                // makes another file)
                key = mix_str(key, &(self.names)(parts.patches[r.file].layer));
            }
        }
        self.serve(target, key, &made);
    }

    fn patch_member(&mut self, member: &str, group: &[&Read], parts: &Parts) {
        let carriers = self.carriers().get(member).cloned().unwrap_or_default();
        // (the packs a member file of this path goes into, though no game pack carries it)
        let mut packs: Vec<String> = carriers;
        for (pack, puts) in self.puts.values() {
            if puts.contains_key(member) && !packs.iter().any(|p| layers::key(p) == layers::key(pack)) {
                packs.push(pack.clone());
            }
        }
        if packs.is_empty() {
            for r in group {
                let p = &parts.patches[r.file];
                self.count(p.layer).patch_failed += 1;
                let line =
                    format!("{}'s {}: {member} is in no file, and no pack carries it", (self.names)(p.layer), p.name);
                self.say(&line);
            }
            return;
        }
        // (the member file a mod put in wins over the patches of mods above it, as a whole copy of the pack does)
        let file_layer = parts.members.iter().filter(|m| m.member == member).map(|m| m.layer).max();
        let mut said = false;
        for pack in packs {
            let top = self.pack_changes(&pack, member).into_iter().chain(file_layer).max();
            let kept = if said {
                group.iter().copied().filter(|r| top.is_none_or(|t| t <= parts.patches[r.file].layer)).collect()
            } else {
                self.keep_above(member, group, top, parts)
            };
            if kept.is_empty() {
                continue;
            }
            let Some(base) = self.member_now(&pack, member) else { continue };
            // (the conflicts and failures said once, at the first pack)
            let made = if said {
                apply_quiet(&base, &kept, parts)
            } else {
                said = true;
                self.apply(member, &base, &kept, parts)
            };
            if let Some(made) = made {
                self.put(&pack, member, made, true);
            }
        }
    }

    /// Every pack with members to put into it written again and served in its place.
    fn write_packs(&mut self) {
        let puts = std::mem::take(&mut self.puts);
        for (_, (pack, members)) in puts {
            let Some((base, _)) = self.served(&pack) else { continue };
            let list: Vec<Put<'_>> = members
                .iter()
                .map(|(name, p)| Put { name: name.as_str(), data: &p.data, only_replace: p.only_replace })
                .collect();
            let out = match sarc::put(&base, &list, PART_MAX) {
                Ok(out) => out,
                Err(e) => {
                    let line = format!("{pack} cannot be read as an archive ({e}): its members are not put in");
                    self.say(&line);
                    continue;
                }
            };
            for (q, s) in list.iter().zip(&out.status) {
                if *s == PutStatus::Not && !q.only_replace {
                    let line =
                        format!("{}/{} cannot be put in (its name, or the archive holds it twice)", pack, q.name);
                    self.say(&line);
                }
            }
            let Some(archive) = out.archive else { continue };
            let mut key = mix_str(mix(SEED, b"claysong pack put 1"), &pack);
            key = mix(key, &mix(SEED, &base).to_le_bytes());
            for q in &list {
                key = mix(mix_str(key, q.name), &mix(SEED, q.data).to_le_bytes());
            }
            self.serve(&pack, key, &archive);
        }
    }

    /// The content stages' new packs, each made of the pack the layers serve for the actor it copies, its model and
    /// animations checked against it, and its skin made after it.
    fn new_packs(&mut self, parts: &Parts) {
        for np in &parts.packs {
            let Some(spec) = self.rom.host(&np.spec, false) else {
                self.count(np.layer).packs_failed += 1;
                continue;
            };
            let Some((name, from)) = crate::pack::names(&spec) else {
                self.count(np.layer).packs_failed += 1;
                let line = format!("{}: {} is not a pack spec", (self.names)(np.layer), np.spec.display());
                self.say(&line);
                continue;
            };
            let base_rel = format!("Pack/Actor/{from}.pack.zs");
            let Some((base, _)) = self.served(&base_rel) else {
                self.count(np.layer).packs_failed += 1;
                let line = format!("{}: {name} copies {from}, which the game has no pack of", (self.names)(np.layer));
                self.say(&line);
                continue;
            };
            let made = {
                let step = &*self;
                let mut read = |rel: &str| -> Option<Vec<u8>> {
                    if let Some(file) = rel.strip_prefix("romfs:") {
                        return rel_ok(file).then(|| step.served(file)).flatten().map(|(data, _)| data);
                    }
                    if let Some(actor) = rel.strip_prefix("pack:") {
                        return step.served(&format!("Pack/Actor/{actor}.pack.zs")).map(|(d, _)| d);
                    }
                    if rel == "schema:ainb" {
                        return step.rom.host(&step.cache_dir.join(crate::ainb::add::SCHEMA_FILE), false);
                    }
                    if rel.starts_with("schema:") || !rel_ok(rel) {
                        return None;
                    }
                    step.rom.host(&np.dir.join(rel), false)
                };
                crate::pack::make(&base, &spec, &mut read)
            };
            let pack = match made {
                Ok(pack) => pack,
                Err(e) => {
                    self.count(np.layer).packs_failed += 1;
                    let line = format!("{}: the pack of {name} cannot be made: {e}", (self.names)(np.layer));
                    self.say(&line);
                    continue;
                }
            };
            let rel = format!("Pack/Actor/{name}.pack.zs");
            // (the pack's key: its bytes, and the model and animations it is checked against, by what serves them)
            let mut key = mix(mix_str(mix(SEED, b"claysong content pack 1"), &rel), &pack);
            let model = model_of(&spec);
            if let Some((model_rel, _)) = &model {
                key = mix(key, &self.identity(model_rel).to_le_bytes());
            }
            for a in spec_lines_of(&spec, "anim ") {
                key = mix(key, &self.identity(&a).to_le_bytes());
            }
            let path = self.made_path(&rel, key);
            let record = record_path(&path);
            let existed = self.rom.exists(&path);
            let note = if existed {
                // (checked when it was made: its note said again)
                self.rom.host(&record, false).and_then(|t| check_note(&t)).unwrap_or_default()
            } else {
                match self.pack_checks(&spec, &name, &from, &base, &pack, model.as_ref()) {
                    Ok(note) => note,
                    Err(why) => {
                        self.count(np.layer).packs_failed += 1;
                        let line = format!(
                            "{}: content: {name} (a copy of {from}) is not added: {why}",
                            (self.names)(np.layer)
                        );
                        self.say(&line);
                        continue;
                    }
                }
            };
            if !note.is_empty() {
                let line = format!("{}: content: {name}: {note}", (self.names)(np.layer));
                self.say(&line);
            }
            if !self.serve(&rel, key, &pack) {
                self.count(np.layer).packs_failed += 1;
                continue;
            }
            if existed || self.rom.write(&record, format!("{CHECK_RECORD}\nnote {note}\n").as_bytes(), false) {
                self.out.used.insert(record);
            }
            self.count(np.layer).packs += 1;
            self.skin(np, &spec, &name, &from, &base);
        }
    }

    /// What serves a RomFS path, as a number: a made file by its path (named by its content), a layer's file by its
    /// path, size and last write (its bytes when the last write is not known), the game's by its size; 0 when none
    /// does. What a made file's key takes of a file it reads, without reading it.
    fn identity(&self, rel: &str) -> u64 {
        let h = mix_str(SEED, &layers::key(rel));
        if let Some(e) = self.b.find(&layers::key(rel)).filter(|e| !e.is_dir()) {
            if let Some(m) = e.made() {
                return mix_str(mix_str(h, "made"), &m.to_string_lossy());
            }
            if let Some(t) = e.top() {
                let h = mix_str(mix_str(h, "layer"), &t.host.to_string_lossy());
                if t.mtime == 0 {
                    return self.rom.host(&t.host, false).map_or(h, |d| mix(h, &d));
                }
                return mix(mix(h, &t.size.to_le_bytes()), &t.mtime.to_le_bytes());
            }
        }
        self.rom.game_size(rel).map_or(0, |n| mix(mix_str(h, "game"), &n.to_le_bytes()))
    }

    /// The checks of a new pack's model of the mod's (or a game model of `content.modelOf`'s) and its animations
    /// (the C's `content_model_check`, `content_skeleton_check` and `content_anim_check`): `Ok` with what to say of
    /// them ("" nothing), or why the actor is not added.
    fn pack_checks(
        &self,
        spec: &[u8],
        name: &str,
        from: &str,
        base: &[u8],
        pack: &[u8],
        model: Option<&(String, bool)>,
    ) -> Result<String, String> {
        let mut notes: Vec<String> = Vec::new();
        if let Some((rel, game)) = model {
            let bytes = if self.is_file(rel) { self.served(rel).map(|(d, _)| d) } else { None };
            match bytes {
                None if *game => {
                    // (a game model kept in another form, .bfres.mc: the game's, not read here)
                    let mc = format!("{}.mc", rel.strip_suffix(".zs").unwrap_or(rel));
                    if !self.is_file(&mc) {
                        return Err(format!("its model {rel} is not a file of the game's"));
                    }
                    notes.push(format!("its model {rel} is not checked (the game keeps it as .bfres.mc)"));
                }
                None if self.is_file(rel) => return Err(format!("its model {rel} cannot be decompressed")),
                None => return Err(format!("its model {rel} is not a file of the mod's")),
                Some(m) => {
                    let fmdb = leaf(rel).split_once('.').map(|(_, f)| f.strip_suffix(".bfres.zs").unwrap_or(f));
                    let mut has = |t: &str| self.is_file(&format!("Tex/{t}.bntx.zs"));
                    let missing = crate::assets::model_check(&m, fmdb, Some(&mut has), Some(pack))
                        .map_err(|e| format!("its model {rel}: {e}"))?;
                    if !missing.is_empty() {
                        notes.push(format!(
                            "its model lacks bones its components name (they find none): {}",
                            crate::assets::join_listed(&missing, 400)
                        ));
                    }
                    // (the skeleton: the bones the actor uses on its own model, the copied or changed actor's)
                    match self.model_rel_of(base, from).and_then(|own| self.served(&own)).map(|(d, _)| d) {
                        None => notes.push(format!("its bones are not checked: {from}'s own model is not known")),
                        Some(own) => {
                            let files = self.anim_files(pack, name);
                            let anims: Vec<crate::assets::Anim<'_>> =
                                files.iter().map(|(n, d)| crate::assets::Anim { name: n, data: d }).collect();
                            let bones = crate::pack::tree_bones(pack);
                            let mut seen = BTreeSet::new();
                            let trees: Vec<&str> =
                                bones.iter().map(String::as_str).filter(|b| seen.insert(*b)).take(256).collect();
                            crate::assets::skeleton_check(&m, Some(&own), Some(pack), &anims, &trees)
                                .map_err(|e| format!("its model is not {from}'s skeleton: {e}"))?;
                        }
                    }
                }
            }
        }
        // (its animation files, against the model its new pack names: said, never refused)
        let anim_lines = spec_lines_of(spec, "anim ");
        if !anim_lines.is_empty() {
            let model = self.model_rel_of(pack, name).and_then(|r| self.served(&r)).map(|(d, _)| d);
            for rel in anim_lines {
                let said = match self.served(&rel) {
                    None => format!("{rel} is not there"),
                    Some((b, _)) => match crate::assets::anim_check(&b, model.as_deref()) {
                        Err(e) => format!("{rel} is no animation file the game reads: {e}"),
                        Ok(a) => format!(
                            "{rel}: {} animations ({}){}{}",
                            a.count,
                            crate::assets::join_listed(&a.names, 300),
                            if a.missing.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "; it moves bones the model lacks: {}",
                                    crate::assets::join_listed(&a.missing, 300)
                                )
                            },
                            if model.is_some() { "" } else { "; the model's bones not known" }
                        ),
                    },
                };
                notes.push(said);
            }
        }
        Ok(notes.join("; "))
    }

    /// The model a pack's actor names (its ModelInfo's ModelProjectName and FmdbName) as its RomFS path.
    fn model_rel_of(&self, pack: &[u8], actor: &str) -> Option<String> {
        let (doc, _) = crate::pack::component(pack, actor, "ModelInfo").ok()?;
        let root = doc.root.as_ref()?;
        let project = root.get("ModelProjectName")?.text()?;
        let fmdb = root.get("FmdbName")?.text()?;
        Some(format!("Model/{project}.{fmdb}.bfres.zs"))
    }

    /// The animation files the actor's Animation component names (its AnimationResources' projects, as the layers
    /// serve them, decompressed), [`crate::assets::ANIMS`] at most.
    fn anim_files(&self, pack: &[u8], actor: &str) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        let Ok((doc, _)) = crate::pack::component(pack, actor, "Animation") else { return out };
        let Some(list) = doc.root.as_ref().and_then(|r| r.get("AnimationResources")).and_then(|l| l.as_array()) else {
            return out;
        };
        for e in list {
            if out.len() >= crate::assets::ANIMS {
                break;
            }
            let Some(n) = e.get("ModelProjectName").and_then(|n| n.text()) else { continue };
            let n = cut_str(n, 63);
            if let Some((d, _)) = self.served(&format!("Model/{n}.anim.bfres.zs")) {
                out.push((n.to_owned(), d));
            }
        }
        out
    }

    /// A new actor's skin, once its pack is served (the C's `content_skin`): the copied actor's model made again
    /// with the skin's textures and served under the skin's project, with each texture its image made a BNTX
    /// (`crate::assets::skin`). Said when it cannot be made: the actor then shows the copied model's textures.
    fn skin(&mut self, np: &NewPack, spec: &[u8], name: &str, from: &str, base: &[u8]) {
        let who = (self.names)(np.layer);
        let sk = match crate::pack::skin(spec) {
            Ok(sk) if sk.textures.is_empty() => return,
            Ok(sk) => sk,
            Err(_) => {
                let line = format!("{who}: content: {name}'s skin is not a pack spec's");
                self.say(&line);
                return;
            }
        };
        let Some(model_rel) = self.model_rel_of(base, from) else {
            let line = format!(
                "{who}: content: {name}'s skin: {from} has no model to skin (no ModelProjectName and FmdbName)"
            );
            self.say(&line);
            return;
        };
        let fmdb =
            leaf(&model_rel).split_once('.').map_or("", |(_, f)| f.strip_suffix(".bfres.zs").unwrap_or(f)).to_owned();
        if !self.is_file(&model_rel) {
            let line = format!("{who}: content: {name}'s skin: the model {model_rel} is not a file of the game's");
            self.say(&line);
            return;
        }
        // (the key: the spec, the model as served, each image's bytes and each game texture as served)
        let mut key = mix(mix_str(mix(SEED, b"claysong content skin 1"), &fmdb), spec);
        key = mix(key, &self.identity(&model_rel).to_le_bytes());
        for t in &sk.textures {
            let image = if rel_ok(&t.file) { self.rom.host(&np.dir.join(&t.file), false) } else { None };
            key = image.map_or(mix(key, &[0]), |d| mix(mix(key, &[1]), &d));
            key = mix(key, &self.identity(&format!("Tex/{}.bntx.zs", t.texture)).to_le_bytes());
        }
        let mut rels: Vec<String> = (0..sk.textures.len()).map(|i| format!("Tex/{}_{i}.bntx.zs", sk.project)).collect();
        rels.push(format!("Model/{}.{fmdb}.bfres.zs", sk.project));
        if rels.iter().all(|r| self.rom.exists(&self.made_path(r, key))) {
            for r in &rels {
                let path = self.made_path(r, key);
                self.serve_made(r, &path);
            }
            return;
        }
        let t0 = host_sys::time::now_ns();
        let Some((model, _)) = self.served(&model_rel) else {
            let line = format!("{who}: content: {name}'s skin is not made: {model_rel} cannot be decompressed");
            self.say(&line);
            return;
        };
        let made = {
            let step = &*self;
            let read = |rel: &str| -> Option<Vec<u8>> {
                if rel.starts_with("Tex/") {
                    return step.served(&format!("{rel}.zs")).map(|(d, _)| d);
                }
                if !rel_ok(rel) {
                    return None;
                }
                step.rom.host(&np.dir.join(rel), false)
            };
            crate::assets::skin(&model, &sk.project, &fmdb, &sk.textures, read)
        };
        let made = match made {
            Ok(m) => m,
            Err(e) => {
                let line = format!("{who}: content: {name}'s skin is not made: {e}");
                self.say(&line);
                return;
            }
        };
        // (all written, then all served: a skin half made is not served)
        let mut paths = Vec::with_capacity(made.len());
        for m in &made {
            let rel = format!("{}.zs", m.path);
            let path = self.made_path(&rel, key);
            if !self.rom.exists(&path) {
                if !self.rom.write(&path, &m.data, true) {
                    host_sys::log::warn(&format!("mods: cannot write {}: {name}'s skin is not served", path.display()));
                    return;
                }
                self.out.written += 1;
            }
            paths.push((rel, path));
        }
        for (rel, path) in &paths {
            self.serve_made(rel, path);
        }
        let line = format!(
            "{who}: content: {name}'s skin made: {} textures and the model {}.{fmdb}, {} ms",
            sk.textures.len(),
            sk.project,
            (host_sys::time::now_ns() - t0) / 1_000_000
        );
        self.say(&line);
    }
}

/// Whether several layers ship a whole copy of a file that may be an archive (its path ends in `.zs`), none made yet.
fn several_copies(e: &layers::Entry) -> bool {
    !e.is_dir() && e.made().is_none() && e.copies().len() > 1 && is_zs(e.rel())
}

/// The patches applied with nothing said (a pack after the first that carries a member).
fn apply_quiet(base: &[u8], reads: &[&Read], parts: &Parts) -> Option<Vec<u8>> {
    let uses: Vec<PatchUse<'_>> = reads
        .iter()
        .map(|r| PatchUse { patch: &r.patch, layer: i32::try_from(parts.patches[r.file].layer).unwrap_or(i32::MAX) })
        .collect();
    let mut doc = Document::read(base).ok()?;
    let out = crate::patch::apply(&mut doc, &uses);
    if out.applied == 0 {
        return None;
    }
    doc.write().ok()
}

/// A path inside a stage's folder that stays inside it: parts between `/`, none empty, `.` or `..`, no `\` or `:`.
fn rel_ok(rel: &str) -> bool {
    !rel.is_empty() && !rel.contains(['\\', ':']) && rel.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// The first line of the record beside a new pack: what its checks said when it was made.
const CHECK_RECORD: &str = "claysong content pack check 1";

/// A new pack's record's note ("" none), `None` when it is not one.
fn check_note(text: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(text).ok()?;
    let mut lines = text.lines();
    (lines.next()? == CHECK_RECORD).then_some(())?;
    Some(lines.next()?.strip_prefix("note")?.trim_start().to_owned())
}

/// A pack spec's model (`model <project> <fmdb>`, a model of the mod's; `game-model <project> <fmdb>`, a game model
/// of `content.modelOf`'s): its RomFS path, `Model/<project>.<fmdb>.bfres.zs`, and whether it is a game model.
fn model_of(spec: &[u8]) -> Option<(String, bool)> {
    let text = String::from_utf8_lossy(spec);
    text.lines().find_map(|l| {
        let (rest, game) = match (l.strip_prefix("model "), l.strip_prefix("game-model ")) {
            (Some(r), _) => (r, false),
            (_, Some(r)) => (r, true),
            _ => return None,
        };
        let (project, fmdb) = rest.split_once(' ')?;
        Some((format!("Model/{project}.{fmdb}.bfres.zs"), game))
    })
}

/// The rest of each spec line that starts with `word` (`"anim "`), in order.
fn spec_lines_of(spec: &[u8], word: &str) -> Vec<String> {
    String::from_utf8_lossy(spec).lines().filter_map(|l| l.strip_prefix(word)).map(str::to_owned).collect()
}

/// `s` cut to at most `n` bytes, on a character's boundary.
fn cut_str(s: &str, n: usize) -> &str {
    let mut end = s.len().min(n);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The game's packs under `rel`: each `.pack.zs` file's path and size.
fn walk_packs(rom: &dyn Rom, rel: &str, depth: usize, out: &mut Vec<(String, u64)>) {
    if depth > PACK_DEPTH {
        return;
    }
    let Some(entries) = rom.game_list(rel) else { return };
    for (name, is_dir) in entries {
        let sub = format!("{rel}/{name}");
        if is_dir {
            walk_packs(rom, &sub, depth + 1, out);
        } else if name.to_ascii_lowercase().ends_with(".pack.zs") {
            let size = rom.game_size(&sub).unwrap_or(0);
            out.push((sub, size));
        }
    }
}

/// `modcache/files/` at most, beyond what this start uses: about 1 GiB.
pub const FILES_MAX: u64 = 1 << 30;

/// The sweep of `modcache/files/` (the C's `modcache_trim`), at the end of a start: half-written files (`.new`) and
/// records whose file is gone are removed; then, while the folder holds more than `cap` bytes, the files this start
/// does not use (`used`, [`Merged::used`]), oldest first, each with its record. A file this start serves is never
/// removed. How many made files were removed (said in the log when any were).
pub fn sweep(rom: &dyn Rom, cache_dir: &Path, used: &BTreeSet<PathBuf>, cap: u64) -> usize {
    let dir = cache_dir.join(FILES_DIR);
    let files = rom.host_files(&dir);
    let names: BTreeSet<&str> = files.iter().map(|f| f.name.as_str()).collect();
    let mut total: u64 = 0;
    let mut stale: Vec<&HostFile> = Vec::new();
    for f in &files {
        let path = dir.join(&f.name);
        if f.name.starts_with('.') {
            continue;
        }
        if f.name.ends_with(".new") {
            // (half written: a start that stopped)
            rom.remove(&path);
            continue;
        }
        if let Some(file) = f.name.strip_suffix(".txt")
            && !names.contains(file)
        {
            // (a record without its file)
            rom.remove(&path);
            continue;
        }
        total = total.saturating_add(f.size);
        if f.name.ends_with(".txt") || used.contains(&path) {
            continue;
        }
        stale.push(f);
    }
    stale.sort_by(|a, b| (a.mtime, &a.name).cmp(&(b.mtime, &b.name)));
    let sizes: BTreeMap<&str, u64> = files.iter().map(|f| (f.name.as_str(), f.size)).collect();
    let mut removed = 0;
    for f in stale {
        if total <= cap {
            break;
        }
        if !rom.remove(&dir.join(&f.name)) {
            continue;
        }
        total = total.saturating_sub(f.size);
        removed += 1;
        let record = format!("{}.txt", f.name);
        if let Some(&n) = sizes.get(record.as_str())
            && rom.remove(&dir.join(&record))
        {
            total = total.saturating_sub(n);
        }
    }
    if removed > 0 {
        host_sys::log::info(&format!(
            "mods: modcache: {removed} made files no mod that is on uses now removed (the folder is kept under {} MiB)",
            cap >> 20
        ));
    }
    removed
}

/// The folders of the game's RomFS the tree schema is made from: its packs, and each category's loose trees and
/// NodeDefinition file.
const SCHEMA_TOPS: [&str; 4] = ["Pack", "AI", "Logic", "Sequence"];

/// The game's files under `rel` the tree schema reads (packs, trees, NodeDefinition files), each with its size: four
/// folders deep at most, `.` names left out.
fn schema_walk(rom: &dyn Rom, rel: &str, depth: usize, out: &mut Vec<(String, u64)>) {
    if depth >= 4 {
        return;
    }
    let Some(entries) = rom.game_list(rel) else { return };
    for (name, is_dir) in entries {
        if name.starts_with('.') {
            continue;
        }
        let sub = format!("{rel}/{name}");
        if is_dir {
            schema_walk(rom, &sub, depth + 1, out);
        } else if [".pack.zs", ".ainb", ".aidefn.byml.zs"].iter().any(|e| sub.ends_with(e)) {
            out.push((sub.clone(), rom.game_size(&sub).unwrap_or(0)));
        }
    }
}

/// The game's behaviour-tree schema made in `cache_dir` (`modcache/ainb-schema.txt`, [`crate::ainb::add`]) when it is
/// not there or was made of other files (its key: every file it reads, by its path and size), the C's `ainb_schema`
/// of `host/modapi/content.c`. The content stage calls it when a mod's tree adds nodes; the new packs' trees are
/// checked by it (`"schema:ainb"`). Each category's NodeDefinition is its last file by name; every loose tree and
/// every tree in a pack is read. `true` when the schema is there for the game's files (made now or before).
pub fn ainb_schema(rom: &dyn Rom, cache_dir: &Path) -> bool {
    let t0 = host_sys::time::now_ns();
    let mut files: Vec<(String, u64)> = Vec::new();
    for top in SCHEMA_TOPS {
        schema_walk(rom, top, 0, &mut files);
    }
    files.sort();
    let key = files
        .iter()
        .fold(mix_str(SEED, "claysong ainb schema 1"), |h, (rel, size)| mix(mix_str(h, rel), &size.to_le_bytes()));
    let key = format!("{key:016x}");
    let path = cache_dir.join(crate::ainb::add::SCHEMA_FILE);
    let want = format!("claysong ainb schema 1\nkey {key}\n");
    if rom.host(&path, false).is_some_and(|old| old.starts_with(want.as_bytes())) {
        return true;
    }
    if files.is_empty() {
        host_sys::log::warn(
            "mods: content: the RomFS has no behaviour trees to make the tree schema of: new nodes are refused",
        );
        return false;
    }
    let mut b = crate::ainb::add::SchemaBuilder::new();
    let mut defs = 0;
    for cat in &SCHEMA_TOPS[1..] {
        let prefix = format!("{cat}/NodeDefinition/");
        let last = files.iter().rfind(|(r, _)| r.starts_with(&prefix) && r.ends_with(".aidefn.byml.zs"));
        if let Some((rel, _)) = last
            && let Some(d) = rom.game(rel)
        {
            defs += usize::from(b.definitions(cat, &d));
        }
    }
    let mut packs = 0;
    for (rel, _) in &files {
        if rel.ends_with(".ainb") {
            if let Some(d) = rom.game(rel) {
                b.tree(None, &d);
            }
        } else if rel.ends_with(".pack.zs")
            && let Some(d) = rom.game(rel)
            && let Ok(members) = sarc::members(&d)
        {
            packs += 1;
            for m in members {
                if let Some(name) = m.name_str().filter(|n| n.ends_with(".ainb")) {
                    b.tree(Some(name), m.data);
                }
            }
        }
    }
    let (trees, unread) = b.counts();
    if b.is_full() {
        host_sys::log::warn(
            "mods: content: the game's tree schema cannot be made (too many classes): new nodes are refused",
        );
        return false;
    }
    let text = b.finish(&key);
    if !rom.write(&path, text.as_bytes(), false) {
        host_sys::log::warn("mods: content: the game's tree schema cannot be made: new nodes are refused");
        return false;
    }
    host_sys::log::info(&format!(
        "mods: content: the game's tree schema made (modcache/{}): {defs} NodeDefinition files, {trees} trees ({packs} \
         of {} files are packs; {unread} not read), {} ms",
        crate::ainb::add::SCHEMA_FILE,
        files.len(),
        (host_sys::time::now_ns() - t0) / 1_000_000
    ));
    true
}

/// The merged-file step over the table being built (see the module's doc): every file made served in its place.
/// `cache_dir` is `modcache/`; `names` names a layer (its mod) for the log. Nothing is read when `parts` is empty.
pub fn merge(
    b: &mut Builder<'_>,
    parts: &Parts,
    rom: &dyn Rom,
    cache_dir: &Path,
    names: &dyn Fn(usize) -> String,
) -> Merged {
    if parts.is_empty() && !b.table().iter().any(|(_, e)| several_copies(e)) {
        return Merged::default();
    }
    let t0 = host_sys::time::now_ns();
    let mut step = Step {
        b,
        rom,
        files_dir: cache_dir.join(FILES_DIR),
        cache_dir,
        names,
        out: Merged::default(),
        lines: 0,
        carriers: None,
        puts: BTreeMap::new(),
        merged: BTreeSet::new(),
    };
    step.archives();
    step.members(parts);
    step.patches(parts);
    step.write_packs();
    step.new_packs(parts);
    let out = step.out;
    host_sys::log::info(&format!(
        "mods: merged files: {} served from modcache ({} written now), {} ms",
        out.served,
        out.written,
        (host_sys::time::now_ns() - t0) / 1_000_000
    ));
    out
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::byml::{Dict, Node};
    use crate::layers::Layers;
    use crate::text::{Encoding, Msbt};

    /// The game's files and the host's in memory (a `.zs` is kept decoded, as the stand-in host keeps it).
    #[derive(Default)]
    struct MemRom {
        game: BTreeMap<String, Vec<u8>>,
        host: RefCell<BTreeMap<PathBuf, Vec<u8>>>,
        writes: Cell<usize>,
        /// Each host file's last write, by a clock of puts and writes.
        times: RefCell<BTreeMap<PathBuf, u64>>,
        clock: Cell<u64>,
    }

    impl MemRom {
        fn put(&self, path: &str, data: &[u8]) {
            self.stamp(Path::new(path));
            self.host.borrow_mut().insert(PathBuf::from(path), data.to_vec());
        }
        fn stamp(&self, path: &Path) {
            self.clock.set(self.clock.get() + 1);
            self.times.borrow_mut().insert(path.to_owned(), self.clock.get());
        }
    }

    impl Rom for MemRom {
        fn game(&self, rel: &str) -> Option<Vec<u8>> {
            self.game.iter().find(|(k, _)| k.eq_ignore_ascii_case(rel)).map(|(_, v)| v.clone())
        }
        fn game_list(&self, rel: &str) -> Option<Vec<(String, bool)>> {
            let prefix = format!("{rel}/");
            let mut out: Vec<(String, bool)> = Vec::new();
            for k in self.game.keys() {
                let Some(rest) = k.strip_prefix(&prefix) else { continue };
                let (name, is_dir) = rest.split_once('/').map_or((rest, false), |(d, _)| (d, true));
                if !out.iter().any(|(n, _)| n == name) {
                    out.push((name.to_owned(), is_dir));
                }
            }
            (!out.is_empty()).then_some(out)
        }
        fn game_size(&self, rel: &str) -> Option<u64> {
            self.game(rel).map(|d| d.len() as u64)
        }
        fn host(&self, path: &Path, _zs: bool) -> Option<Vec<u8>> {
            self.host.borrow().get(path).cloned()
        }
        fn exists(&self, path: &Path) -> bool {
            self.host.borrow().contains_key(path)
        }
        fn write(&self, path: &Path, data: &[u8], _zs: bool) -> bool {
            self.writes.set(self.writes.get() + 1);
            self.stamp(path);
            self.host.borrow_mut().insert(path.to_owned(), data.to_vec());
            true
        }
        fn host_files(&self, dir: &Path) -> Vec<HostFile> {
            let times = self.times.borrow();
            self.host
                .borrow()
                .iter()
                .filter(|(p, _)| p.parent() == Some(dir))
                .map(|(p, d)| HostFile {
                    name: p.file_name().unwrap().to_string_lossy().into_owned(),
                    size: d.len() as u64,
                    mtime: times.get(p).copied().unwrap_or(0),
                })
                .collect()
        }
        fn remove(&self, path: &Path) -> bool {
            self.host.borrow_mut().remove(path).is_some()
        }
    }

    fn byml(pairs: &[(&str, Node)]) -> Vec<u8> {
        let mut d = Dict::new();
        for (k, v) in pairs {
            d.insert(*k, v.clone());
        }
        Document { big_endian: false, version: 7, root: Some(Node::Dict(d)) }.write().unwrap()
    }

    fn field(data: &[u8], key: &str) -> Node {
        Document::read(data).unwrap().root.unwrap().get(key).unwrap().clone()
    }

    fn name(layer: usize) -> String {
        format!("mod{layer}")
    }

    fn patch(rom: &MemRom, parts: &mut Parts, layer: usize, file: &str, text: &str) {
        let host = format!("/mods/{layer}/{file}");
        rom.put(&host, text.as_bytes());
        parts.patches.push(PatchFile { layer, name: file.to_owned(), host: host.into(), text: None });
    }

    /// One merge over a new table: the bytes served at each path asked for (`None`: the game's own).
    fn run(rom: &MemRom, parts: &Parts, copies: &[(&str, usize, &str)], ask: &[&str]) -> Vec<Option<Vec<u8>>> {
        run_named(rom, parts, copies, ask, &name)
    }

    /// [`run`], each layer's mod named by `names`.
    fn run_named(
        rom: &MemRom,
        parts: &Parts,
        copies: &[(&str, usize, &str)],
        ask: &[&str],
        names: &dyn Fn(usize) -> String,
    ) -> Vec<Option<Vec<u8>>> {
        let layers = Layers::new();
        let mut b = layers.builder();
        for (rel, layer, host) in copies {
            b.add(&layers::key(rel), Path::new(host), rel, 1, 1, false, *layer);
        }
        merge(&mut b, parts, rom, Path::new("/g/modcache"), names);
        ask.iter()
            .map(|rel| {
                let e = b.find(&layers::key(rel))?;
                e.made().map(|m| rom.host(m, false).unwrap())
            })
            .collect()
    }

    const OCTOROK: &str = "Param/Octorok.bgyml";

    fn rebalance_game() -> MemRom {
        let mut rom = MemRom::default();
        rom.game.insert(OCTOROK.into(), byml(&[("Life", Node::Int(4)), ("Speed", Node::Float(1.0))]));
        rom
    }

    #[test]
    fn a_rebalance_patch_changes_the_served_parameter_file_and_its_cache_is_reused() {
        let rom = rebalance_game();
        let mut parts = Parts::default();
        patch(
            &rom,
            &mut parts,
            1,
            "patches/o.json",
            r#"{"target": "Param/Octorok.bgyml", "ops": [{"op": "set", "path": "Life", "value": 12}]}"#,
        );
        let served = run(&rom, &parts, &[], &[OCTOROK]);
        let made = served[0].as_ref().expect("the patched file is served");
        assert_eq!(field(made, "Life"), Node::Int(12));
        assert_eq!(field(made, "Speed"), Node::Float(1.0), "the keys it does not name are the game's");
        assert_eq!(rom.writes.get(), 1);
        let again = run(&rom, &parts, &[], &[OCTOROK]);
        assert_eq!(again[0].as_deref(), Some(&made[..]));
        assert_eq!(rom.writes.get(), 1, "the same files make nothing again");
    }

    #[test]
    fn patches_apply_in_the_layers_order_and_a_whole_file_below_wins() {
        let rom = rebalance_game();
        let mut parts = Parts::default();
        patch(
            &rom,
            &mut parts,
            1,
            "patches/a.json",
            r#"{"target": "Param/Octorok.bgyml", "ops": [{"op": "set", "path": "Life", "value": 12}]}"#,
        );
        patch(
            &rom,
            &mut parts,
            2,
            "patches/b.json",
            r#"{"target": "Param/Octorok.bgyml", "ops": [{"op": "set", "path": "Life", "value": 14}, {"op": "set", "path": "Speed", "value": 2.5}]}"#,
        );
        let layers = Layers::new();
        let mut b = layers.builder();
        let out = merge(&mut b, &parts, &rom, Path::new("/g/modcache"), &name);
        let made = rom.host(b.find(&layers::key(OCTOROK)).unwrap().made().unwrap(), false).unwrap();
        assert_eq!(field(&made, "Life"), Node::Int(14), "the mod lower in the list wins");
        assert_eq!(out.counts[&1].conflict, "Both mod1 and mod2 set Octorok.bgyml's Life: mod2's is used");
        // (a third mod serves the whole file: the patches of the mods above it are not used)
        rom.put("/mods/3/romfs/Param/Octorok.bgyml", &byml(&[("Life", Node::Int(99))]));
        let served = run(&rom, &parts, &[(OCTOROK, 3, "/mods/3/romfs/Param/Octorok.bgyml")], &[OCTOROK]);
        assert_eq!(served[0], None, "its own copy is served as it is");
    }

    #[test]
    fn a_patch_of_a_pack_member_changes_it_in_every_pack_that_carries_it() {
        let member = "Component/EnemyParam/X.game__component__EnemyParam.bgyml";
        let param = byml(&[("Life", Node::Int(4))]);
        let other = byml(&[("Other", Node::Int(1))]);
        let mut rom = MemRom::default();
        let a = sarc::build(&[(member, &param), ("Actor/A.bgyml", &other)]).unwrap();
        let b = sarc::build(&[(member, &param)]).unwrap();
        let c = sarc::build(&[("Actor/C.bgyml", &other)]).unwrap();
        rom.game.insert("Pack/Actor/Enemy_A.pack.zs".into(), a);
        rom.game.insert("Pack/Actor/Enemy_B.pack.zs".into(), b);
        rom.game.insert("Pack/Actor/Obj_C.pack.zs".into(), c);
        let mut parts = Parts::default();
        let text = format!(r#"{{"target": "{member}", "ops": [{{"op": "set", "path": "Life", "value": 20}}]}}"#);
        patch(&rom, &mut parts, 1, "patches/x.json", &text);
        let packs = ["Pack/Actor/Enemy_A.pack.zs", "Pack/Actor/Enemy_B.pack.zs", "Pack/Actor/Obj_C.pack.zs"];
        let served = run(&rom, &parts, &[], &packs);
        for p in &served[..2] {
            let pack = p.as_ref().expect("a carrier is made again");
            let m = sarc::find(pack, member.as_bytes()).unwrap();
            assert_eq!(field(m[0], "Life"), Node::Int(20));
        }
        assert_eq!(served[2], None, "a pack that does not carry it is the game's");
        let record = rom.host(Path::new("/g/modcache/members.txt"), false).expect("the record is kept");
        assert!(String::from_utf8(record).unwrap().starts_with("claysong pack members 1\n"));
        // (the record is read at the next start: the packs are not looked into again)
        let writes = rom.writes.get();
        run(&rom, &parts, &[], &packs);
        assert_eq!(rom.writes.get(), writes);
    }

    #[test]
    fn a_member_file_goes_into_its_archive_and_the_carriers() {
        let member = "Component/Drop/Shared.bgyml";
        let mut rom = MemRom::default();
        let old = byml(&[("Drop", Node::Int(1))]);
        rom.game.insert("Pack/Actor/A.pack.zs".into(), sarc::build(&[(member, &old)]).unwrap());
        rom.game.insert("Pack/Actor/B.pack.zs".into(), sarc::build(&[(member, &old)]).unwrap());
        let new = byml(&[("Drop", Node::Int(7))]);
        rom.put("/mods/1/romfs/Pack/Actor/A.pack.zs/Component/Drop/Shared.bgyml", &new);
        let parts = Parts {
            members: vec![MemberFile {
                layer: 1,
                archive: "Pack/Actor/A.pack.zs".into(),
                member: member.into(),
                host: "/mods/1/romfs/Pack/Actor/A.pack.zs/Component/Drop/Shared.bgyml".into(),
            }],
            ..Parts::default()
        };
        let served = run(&rom, &parts, &[], &["Pack/Actor/A.pack.zs", "Pack/Actor/B.pack.zs"]);
        for p in served {
            let pack = p.expect("made");
            assert_eq!(sarc::find(&pack, member.as_bytes()).unwrap()[0], &new[..]);
        }
    }

    #[test]
    fn a_translation_patch_changes_the_served_text_archive() {
        let mals = "Mals/USen.Product.1.sarc.zs";
        let mut m = Msbt::new(Encoding::Utf16);
        m.set("Boots_Name", "Iron Boots", Tags::game()).unwrap();
        m.set("Boots_Caption", "Heavy.", Tags::game()).unwrap();
        let mut rom = MemRom::default();
        rom.game.insert(mals.into(), sarc::build(&[("ActorMsg/Item.msbt", &m.write().unwrap())]).unwrap());
        let mut parts = Parts::default();
        patch(
            &rom,
            &mut parts,
            1,
            "patches/fr.json",
            r#"{"target": "Mals/USen.Product.1.sarc.zs", "file": "ActorMsg/Item.msbt", "texts": [{"op": "set", "label": "Boots_Name", "text": "Bottes de fer"}]}"#,
        );
        let served = run(&rom, &parts, &[], &[mals]);
        let arc = served[0].as_ref().expect("the archive is made");
        let file = Msbt::read(sarc::find(arc, b"ActorMsg/Item.msbt").unwrap()[0]).unwrap();
        let text =
            |label: &[u8]| crate::text::tags::tagged_text(&file.get(label).unwrap().text, file.encoding, Tags::game());
        assert_eq!(text(b"Boots_Name"), "Bottes de fer");
        assert_eq!(text(b"Boots_Caption"), "Heavy.", "the labels it does not name are the game's");
    }

    #[test]
    fn a_made_replace_patch_changes_only_the_labels_the_archive_has() {
        // (a mod's game language's texts, api::loader::language: a patch file's text made in memory, "replace": true; a
        // mod lower in the list still wins a label)
        let mals = "Mals/USen.Product.1.sarc.zs";
        let mut m = Msbt::new(Encoding::Utf16);
        m.set("Boots_Name", "Iron Boots", Tags::game()).unwrap();
        m.set("Boots_Caption", "Heavy.", Tags::game()).unwrap();
        let mut rom = MemRom::default();
        rom.game.insert(mals.into(), sarc::build(&[("ActorMsg/Item.msbt", &m.write().unwrap())]).unwrap());
        let mut parts = Parts::default();
        parts.patches.push(PatchFile {
            layer: 1,
            name: "languages/en-US-x-retold/ActorMsg/Item.msbt.json#0".to_owned(),
            host: "/mods/1/languages/en-US-x-retold/ActorMsg/Item.msbt.json".into(),
            text: Some(
                br#"{"target": "Mals/USen.Product.1.sarc.zs", "file": "ActorMsg/Item.msbt", "replace": true, "texts": [
                    {"op": "set", "label": "Boots_Name", "text": "Boots of Iron"},
                    {"op": "set", "label": "Boots_Caption", "text": "Very heavy."},
                    {"op": "set", "label": "Typo_Name", "text": "never added"}]}"#
                    .to_vec(),
            ),
        });
        patch(
            &rom,
            &mut parts,
            2,
            "patches/caption.json",
            r#"{"target": "Mals/USen.Product.1.sarc.zs", "file": "ActorMsg/Item.msbt", "texts": [{"op": "set", "label": "Boots_Caption", "text": "Lower wins."}]}"#,
        );
        let served = run(&rom, &parts, &[], &[mals]);
        let arc = served[0].as_ref().expect("the archive is made");
        let file = Msbt::read(sarc::find(arc, b"ActorMsg/Item.msbt").unwrap()[0]).unwrap();
        let text =
            |label: &[u8]| crate::text::tags::tagged_text(&file.get(label).unwrap().text, file.encoding, Tags::game());
        assert_eq!(text(b"Boots_Name"), "Boots of Iron");
        assert_eq!(text(b"Boots_Caption"), "Lower wins.");
        assert!(file.get(b"Typo_Name").is_none(), "a label the file has not is not added");
    }

    #[test]
    fn two_mods_flow_patches_add_their_events_to_the_served_event_flow_in_order() {
        let target = "Event/EventFlow/MadeUp.bfevfl.zs";
        let mut rom = MemRom::default();
        rom.game.insert(target.into(), crate::evfl::tests::made_up_flow());
        let mut parts = Parts::default();
        patch(
            &rom,
            &mut parts,
            1,
            "patches/tune.json",
            r#"{"target": "Event/EventFlow/MadeUp.bfevfl.zs", "flow": [
                {"op": "action", "id": "Tune", "actor": "EventSystemActor", "action": "EventWait", "next": "End1"},
                {"op": "branch", "id": "TuneIfSung", "before": "Start", "flag": ":Sung", "then": "Tune"}]}"#,
        );
        patch(
            &rom,
            &mut parts,
            2,
            "patches/check.json",
            r#"{"target": "Event/EventFlow/MadeUp.bfevfl.zs", "flow": [
                {"op": "branch", "id": "Check", "before": "Start", "flag": "Other.Flag", "then": "End0"}]}"#,
        );
        let served = run(&rom, &parts, &[], &[target]);
        let flow = served[0].as_ref().expect("the flow is made");
        let has = |s: &str| flow.windows(s.len()).any(|w| w == s.as_bytes());
        assert!(has("mod1.Tune") && has("mod1.TuneIfSung"), "the first mod's events, named after it");
        assert!(has("mod2.Check"), "the second mod's, on what the first made");
        assert!(has(&format!("{}.Sung", crate::plan::word("mod1"))), "\":Sung\": the patching mod's own flag");
    }

    #[test]
    fn the_same_flow_patch_of_another_mod_is_made_again_for_it() {
        // (a flow patch's new events and its own flags are named after its mod: another mod with the same patch text,
        // or the mod renamed, must not be served the file made for the first)
        let target = "Event/EventFlow/MadeUp.bfevfl.zs";
        let mut rom = MemRom::default();
        rom.game.insert(target.into(), crate::evfl::tests::made_up_flow());
        let mut parts = Parts::default();
        patch(
            &rom,
            &mut parts,
            1,
            "patches/tune.json",
            r#"{"target": "Event/EventFlow/MadeUp.bfevfl.zs", "flow": [
                {"op": "action", "id": "Tune", "actor": "EventSystemActor", "action": "EventWait", "next": "End1"},
                {"op": "branch", "id": "TuneIfSung", "before": "Start", "flag": ":Sung", "then": "Tune"}]}"#,
        );
        let has = |b: &[u8], s: &str| b.windows(s.len()).any(|w| w == s.as_bytes());
        let first = run_named(&rom, &parts, &[], &[target], &|l| format!("first{l}"));
        assert!(has(first[0].as_ref().unwrap(), "first1.Tune"));
        let second = run_named(&rom, &parts, &[], &[target], &|l| format!("second{l}"));
        let second = second[0].as_ref().expect("the flow is made");
        assert!(has(second, "second1.Tune") && !has(second, "first1.Tune"), "its own events, not the first mod's");
        assert!(has(second, &format!("{}.Sung", crate::plan::word("second1"))), "and its own flag");
    }

    #[test]
    fn a_flow_patch_on_a_file_that_is_no_event_flow_fails_alone() {
        // (one mod's flow patch aimed at a parameter file leaves another mod's patch of it applied)
        let rom = rebalance_game();
        let mut parts = Parts::default();
        patch(
            &rom,
            &mut parts,
            1,
            "patches/o.json",
            r#"{"target": "Param/Octorok.bgyml", "ops": [{"op": "set", "path": "Life", "value": 12}]}"#,
        );
        patch(
            &rom,
            &mut parts,
            2,
            "patches/wrong.json",
            r#"{"target": "Param/Octorok.bgyml", "flow": [
                {"op": "action", "id": "Tune", "actor": "EventSystemActor", "action": "EventWait"}]}"#,
        );
        let served = run(&rom, &parts, &[], &[OCTOROK]);
        let made = served[0].as_ref().expect("the parameter patch still applies");
        assert_eq!(field(made, "Life"), Node::Int(12));
    }

    /// The game's pack `Pack/Actor/A.pack.zs` (members a, b, c) and two mods' whole copies of it, each changing a
    /// member of its own and both changing `c`.
    fn two_copies() -> MemRom {
        let mut rom = MemRom::default();
        let game = sarc::build(&[("a", b"A"), ("b", b"B"), ("c", b"C")]).unwrap();
        rom.game.insert("Pack/Actor/A.pack.zs".into(), game);
        rom.put(
            "/mods/1/romfs/Pack/Actor/A.pack.zs",
            &sarc::build(&[("a", b"A1"), ("b", b"B"), ("c", b"C1")]).unwrap(),
        );
        rom.put(
            "/mods/2/romfs/Pack/Actor/A.pack.zs",
            &sarc::build(&[("a", b"A"), ("b", b"B2"), ("c", b"C2")]).unwrap(),
        );
        rom
    }

    const PACK_A: &str = "Pack/Actor/A.pack.zs";
    const COPIES: [(&str, usize, &str); 2] =
        [(PACK_A, 1, "/mods/1/romfs/Pack/Actor/A.pack.zs"), (PACK_A, 2, "/mods/2/romfs/Pack/Actor/A.pack.zs")];

    #[test]
    fn several_mods_whole_copies_of_an_archive_are_made_one() {
        let rom = two_copies();
        let layers = Layers::new();
        let mut b = layers.builder();
        for (rel, layer, host) in COPIES {
            b.add(&layers::key(rel), Path::new(host), rel, 1, 1, false, layer);
        }
        let out = merge(&mut b, &Parts::default(), &rom, Path::new("/g/modcache"), &name);
        let made =
            b.find(&layers::key(PACK_A)).unwrap().made().expect("one archive of the copies is served").to_owned();
        let arc = rom.host(&made, false).unwrap();
        assert_eq!(sarc::find(&arc, b"a").unwrap(), [&b"A1"[..]], "mod1's change, which mod2 does not touch");
        assert_eq!(sarc::find(&arc, b"b").unwrap(), [&b"B2"[..]], "mod2's change");
        assert_eq!(sarc::find(&arc, b"c").unwrap(), [&b"C2"[..]], "both changed it: the lower in the list wins");
        assert_eq!((out.counts[&1].archives_merged, out.counts[&1].archive_lost), (1, 1));
        assert_eq!(
            out.counts[&1].conflict,
            "Pack/Actor/A.pack.zs: c is changed by both mod1 and mod2: mod2's is used (lower in the list)"
        );
        assert!(
            out.used.contains(&made) && out.used.contains(&record_path(&made)),
            "the archive and its record are kept"
        );
        // (a start with the same copies reads none of them: their record is taken, and the conflict said again)
        let writes = rom.writes.get();
        rom.host.borrow_mut().remove(Path::new("/mods/1/romfs/Pack/Actor/A.pack.zs"));
        let mut b = layers.builder();
        for (rel, layer, host) in COPIES {
            b.add(&layers::key(rel), Path::new(host), rel, 1, 1, false, layer);
        }
        let again = merge(&mut b, &Parts::default(), &rom, Path::new("/g/modcache"), &name);
        assert_eq!(b.find(&layers::key(PACK_A)).unwrap().made(), Some(made.as_path()));
        assert_eq!(rom.writes.get(), writes, "nothing made again");
        assert_eq!(again.counts[&2].conflict, out.counts[&2].conflict);
    }

    #[test]
    fn a_member_file_goes_into_the_archive_made_of_the_copies() {
        let rom = two_copies();
        rom.put("/mods/3/romfs/Pack/Actor/A.pack.zs/a", b"A3");
        let parts = Parts {
            members: vec![MemberFile {
                layer: 3,
                archive: PACK_A.into(),
                member: "a".into(),
                host: "/mods/3/romfs/Pack/Actor/A.pack.zs/a".into(),
            }],
            ..Parts::default()
        };
        let served = run(&rom, &parts, &COPIES, &[PACK_A]);
        let arc = served[0].as_ref().expect("made");
        assert_eq!(sarc::find(arc, b"a").unwrap(), [&b"A3"[..]], "the member file, below both copies");
        assert_eq!(sarc::find(arc, b"b").unwrap(), [&b"B2"[..]], "the copies' changes stay");
        assert_eq!(sarc::find(arc, b"c").unwrap(), [&b"C2"[..]]);
        // (mod 1 changed a, mod 2 did not: a member file of a mod between them is not won by mod 2's whole copy)
        let parts = Parts { members: vec![MemberFile { layer: 2, ..parts.members[0].clone() }], ..Parts::default() };
        let mid = [COPIES[0], (PACK_A, 3, "/mods/2/romfs/Pack/Actor/A.pack.zs")];
        let served = run(&rom, &parts, &mid, &[PACK_A]);
        assert_eq!(sarc::find(served[0].as_ref().unwrap(), b"a").unwrap(), [&b"A3"[..]]);
    }

    #[test]
    fn copies_of_a_file_that_is_no_archive_stay_the_lowest_whole() {
        let mut rom = MemRom::default();
        rom.game.insert("UI/x.bntx.zs".into(), b"BNTX....".to_vec());
        rom.put("/mods/1/x", b"one");
        rom.put("/mods/2/x", b"two");
        let served = run(
            &rom,
            &Parts::default(),
            &[("UI/x.bntx.zs", 1, "/mods/1/x"), ("UI/x.bntx.zs", 2, "/mods/2/x")],
            &["UI/x.bntx.zs"],
        );
        assert_eq!(served[0], None, "nothing made: the lowest copy is served as it is");
        assert_eq!(rom.writes.get(), 0);
    }

    /// The game's Obj_A (its model `Game.Body`: textures Tex_A and Tex_B, the bone Root) and the layers' table of
    /// a stage's new pack `/g/stage/packs/n.txt`.
    fn actor_game() -> MemRom {
        let mut rom = MemRom::default();
        let param = byml(&[(
            "Components",
            Node::Dict({
                let mut d = Dict::new();
                d.insert("ModelInfoRef", Node::string("?Component/ModelInfo/Obj_A.game__component__ModelInfo.bgyml"));
                d
            }),
        )]);
        let model_info = byml(&[("ModelProjectName", Node::string("Game")), ("FmdbName", Node::string("Body"))]);
        let pack = sarc::build(&[
            ("Actor/Obj_A.engine__actor__ActorParam.bgyml", &param),
            ("Component/ModelInfo/Obj_A.game__component__ModelInfo.bgyml", &model_info),
        ])
        .unwrap();
        rom.game.insert("Pack/Actor/Obj_A.pack.zs".into(), pack);
        rom.game.insert(
            "Model/Game.Body.bfres.zs".into(),
            crate::assets::bfres::make::bfres("Body", "Game.Body", &["Tex_A", "Tex_B"], &["Root"], 64),
        );
        rom
    }

    fn stage_pack(rom: &MemRom, spec: &str, copies: &[(&str, usize, &str)]) -> (Merged, Vec<Option<Vec<u8>>>) {
        rom.put("/g/stage/packs/n.txt", spec.as_bytes());
        let parts = Parts {
            packs: vec![NewPack { layer: 1, spec: "/g/stage/packs/n.txt".into(), dir: "/g/stage".into() }],
            ..Parts::default()
        };
        let layers = Layers::new();
        let mut b = layers.builder();
        for (rel, layer, host) in copies {
            b.add(&layers::key(rel), Path::new(host), rel, 1, 1, false, *layer);
        }
        let out = merge(&mut b, &parts, rom, Path::new("/g/modcache"), &name);
        let ask = ["Pack/Actor/Obj_N.pack.zs", "Model/M_W.Body.bfres.zs", "Tex/M_W_0.bntx.zs"];
        let served = ask
            .iter()
            .map(|rel| b.find(&layers::key(rel)).and_then(|e| e.made().map(|m| rom.host(m, false).unwrap())))
            .collect();
        (out, served)
    }

    #[test]
    fn a_new_actors_skin_is_made_and_served() {
        let rom = actor_game();
        rom.put("/g/stage/skins/n/0.png", &crate::assets::png::make::rgba(1, 1, &[255, 0, 0, 255]));
        let spec = "claysong content pack 1\nname Obj_N\nfrom Obj_A\nskin-model M_W\nskin Tex_A rgba8 skins/n/0.png\n";
        let (out, served) = stage_pack(&rom, spec, &[]);
        assert_eq!(out.counts[&1].packs, 1);
        let model = served[1].as_ref().expect("the skinned model is served under the skin's project");
        assert_eq!(crate::assets::bfres::textures(model).unwrap(), ["M_W_0", "Tex_B"]);
        let tex = served[2].as_ref().expect("the image made a texture");
        assert_eq!(crate::assets::bntx::info(tex).unwrap().name, "M_W_0");
        // (the same files: found made, nothing written)
        let writes = rom.writes.get();
        let (_, again) = stage_pack(&rom, spec, &[]);
        assert_eq!(again, served);
        assert_eq!(rom.writes.get(), writes, "nothing made again");
        // (an image that cannot be read: the actor stays, with the copied model's look)
        rom.host.borrow_mut().remove(Path::new("/g/stage/skins/n/0.png"));
        let (out, served) = stage_pack(&rom, spec, &[]);
        assert_eq!((out.counts[&1].packs, &served[1]), (1, &None));
    }

    #[test]
    fn a_mods_model_is_checked_against_its_actor() {
        let mut rom = actor_game();
        let spec = "claysong content pack 1\nname Obj_N\nfrom Obj_A\nmodel Mine Body\n";
        let mine = ("Model/Mine.Body.bfres.zs", 1, "/mods/1/romfs/Model/Mine.Body.bfres.zs");
        rom.put(mine.2, &crate::assets::bfres::make::bfres("Body", "Mine.Body", &["Tex_X"], &["Root"], 0));
        let (out, served) = stage_pack(&rom, spec, &[mine]);
        assert_eq!((out.counts[&1].packs, out.counts[&1].packs_failed), (0, 1), "a texture nobody has: refused");
        assert_eq!(served[0], None);
        rom.game.insert("Tex/Tex_X.bntx.zs".into(), b"BNTX".to_vec());
        let (out, served) = stage_pack(&rom, spec, &[mine]);
        assert_eq!(out.counts[&1].packs, 1);
        assert!(served[0].is_some());
        // (a skeleton without the bone the copied actor's model has and a component names)
        let rom = actor_game();
        let own = crate::assets::bfres::make::bfres("Body", "Game.Body", &["Tex_A"], &["Root", "Head"], 0);
        let mut rom = rom;
        rom.game.insert("Model/Game.Body.bfres.zs".into(), own);
        rom.game.insert("Tex/Tex_X.bntx.zs".into(), b"BNTX".to_vec());
        let attach = byml(&[("AttachBoneName", Node::string("Head"))]);
        let base = rom.game["Pack/Actor/Obj_A.pack.zs"].clone();
        let members: Vec<(String, Vec<u8>)> = sarc::members(&base)
            .unwrap()
            .iter()
            .map(|m| (m.name_str().unwrap().to_owned(), m.data.to_vec()))
            .chain([("Component/Attach/Obj_A.bgyml".to_owned(), attach)])
            .collect();
        let list: Vec<(&str, &[u8])> = members.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
        rom.game.insert("Pack/Actor/Obj_A.pack.zs".into(), sarc::build(&list).unwrap());
        rom.put(mine.2, &crate::assets::bfres::make::bfres("Body", "Mine.Body", &["Tex_X"], &["Root"], 0));
        let (out, _) = stage_pack(&rom, spec, &[mine]);
        assert_eq!(out.counts[&1].packs_failed, 1, "its skeleton lacks Head");
    }

    #[test]
    fn the_tree_schema_is_made_of_the_games_files_once() {
        let mut defs = Dict::new();
        defs.insert("Root", Node::Dict(Dict::new()));
        let mut rom = MemRom::default();
        rom.game.insert(
            "AI/NodeDefinition/Node.Product.100.aidefn.byml.zs".into(),
            Document { big_endian: false, version: 7, root: Some(Node::Dict(defs)) }.write().unwrap(),
        );
        rom.game.insert("Pack/Actor/X.pack.zs".into(), sarc::build(&[("AI/X.ainb", b"not a tree")]).unwrap());
        assert!(ainb_schema(&rom, Path::new("/g/modcache")));
        let text = rom.host(Path::new("/g/modcache/ainb-schema.txt"), false).expect("written in modcache/");
        assert!(text.starts_with(b"claysong ainb schema 1\nkey "));
        assert!(ainb_schema(&rom, Path::new("/g/modcache")));
        assert_eq!(rom.writes.get(), 1, "made of the same files: kept");
        rom.game.insert("AI/Y.ainb".into(), b"another".to_vec());
        assert!(ainb_schema(&rom, Path::new("/g/modcache")));
        assert_eq!(rom.writes.get(), 2, "a file more: made again");
        assert!(!ainb_schema(&MemRom::default(), Path::new("/g/modcache")), "a RomFS with no trees makes none");
    }

    #[test]
    fn the_sweep_removes_the_oldest_unused_files_past_the_cap() {
        let rom = MemRom::default();
        let big = vec![0u8; 600];
        rom.put("/g/modcache/files/a.zs", &big);
        rom.put("/g/modcache/files/a.zs.txt", b"r");
        rom.put("/g/modcache/files/b.zs", &big);
        rom.put("/g/modcache/files/c.zs", &big);
        rom.put("/g/modcache/files/half.zs.new", b"x");
        rom.put("/g/modcache/files/lone.zs.txt", b"r");
        let used: BTreeSet<PathBuf> = [PathBuf::from("/g/modcache/files/b.zs")].into();
        assert_eq!(sweep(&rom, Path::new("/g/modcache"), &used, 700), 2);
        let left: Vec<PathBuf> = rom.host.borrow().keys().cloned().collect();
        assert_eq!(left, [PathBuf::from("/g/modcache/files/b.zs")], "the used one stays, whatever its age");
        // (under the cap: nothing more goes)
        rom.put("/g/modcache/files/d.zs", b"small");
        assert_eq!(sweep(&rom, Path::new("/g/modcache"), &BTreeSet::new(), 700), 0);
    }

    #[test]
    fn a_bad_patch_is_counted_and_nothing_is_read_without_parts() {
        let rom = rebalance_game();
        let mut parts = Parts::default();
        patch(&rom, &mut parts, 1, "patches/bad.json", "{\"target\": 1}");
        let layers = Layers::new();
        let mut b = layers.builder();
        let out = merge(&mut b, &parts, &rom, Path::new("/g/modcache"), &name);
        assert_eq!((out.counts[&1].patch_files, out.counts[&1].patch_bad), (1, 1));
        let out = merge(&mut b, &Parts::default(), &rom, Path::new("/g/modcache"), &name);
        assert_eq!(out, Merged::default());
        assert_eq!(rom.writes.get(), 0);
    }
}
