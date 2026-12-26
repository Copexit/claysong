//! `content.read`'s reader (`api::services::host::ContentReader`, ported from `host/modapi/content_read.c`'s reader
//! thread): the game's data as the mods left it, read from the file the RomFS serves (a mod's layer's, else the
//! game's own), decompressed, and kept for the session.
//!
//! The service names and checks every argument and calls this on its own reader thread; here a request finds its
//! file, reads it once (a table indexed by key, a text archive's message files read as asked), and answers with the
//! value's JSON text.
//!
//! - **Rows**: `RSDB/<table>.Product.<n>.rstbl.byml.zs`, the highest `<n>` the RomFS has.
//! - **Texts**: `Mals/<code>.Product.<n>.sarc.zs`, the archive of the language asked (the game's own when none is).
//!   An actor's name is the label `<actor>_Name` in the pouch's, the enemies' or the people's message file; a map's
//!   place name is its name's label (its tails `_MQ`, `_Alternative`, `_Child`, `_Adult` taken off) in
//!   `LocationMsg/Location.msbt`, else the label of the `Banc/` folder its files are in.
//! - **Components**: the actor's pack (`Pack/Actor/<actor>.pack.zs`), the component resolved and made a document.
//! - **Placements**: the map's `Dynamic` and `Static` files, each in the first `Banc/` folder that has it (the game's
//!   folders and those only a mod's layer has), never kept. The answer is sent in parts of about
//!   [`PART_BYTES`](api::services::host::PART_BYTES) ([`ContentReader::read_parts`]), as the C delivered it: the
//!   service's thread waits while the mods have not taken what was sent, and the read stops when its promise is let
//!   go.
//!
//! The cache keeps every file read, [`CACHE_BYTES`] at most (the least recently used let go past it); a file that
//! cannot be read is told once and read as null for the session, as the C did.

use std::collections::BTreeMap;
use std::sync::Mutex;

use api::error::ErrorClass;
use api::services::host::{ContentReader, PART_BYTES, PartSink, PartStop, ReadJob};
use content::read::{PartEnd, PlacementQuery, Table, Texts};

/// The bytes the cache keeps, at most (`MODREAD_CACHE`).
pub const CACHE_BYTES: usize = 64 << 20;
/// A file's decoded bytes, at most (`MODREAD_FILE`).
pub const FILE_MAX: usize = 64 << 20;
/// The place names' message file.
const LOCATION_FILE: &str = "LocationMsg/Location.msbt";
/// The message files an actor's name is looked for in, in order.
const NAME_FILES: [&str; 3] = ["ActorMsg/PouchContent.msbt", "ActorMsg/Enemy.msbt", "ActorMsg/Npc.msbt"];

/// What a cached file was read as.
enum Kept {
    Table(Table),
    Texts(Texts),
    Pack(Vec<u8>),
    /// It could not be read: null for the session.
    Failed,
}

struct Entry {
    kept: Kept,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct Cache {
    files: BTreeMap<String, Entry>,
    tick: u64,
    /// `RSDB/` and `Mals/` of the RomFS, listed the first time.
    tables: Option<Vec<String>>,
    archives: Option<Vec<String>>,
}

/// What a file is read as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum As {
    Table,
    Texts,
    Pack,
}

/// The reader over the RomFS the game is served.
#[derive(Default)]
pub struct RomfsReader {
    cache: Mutex<Cache>,
}

type Failure = (ErrorClass, String);

fn warn(text: &str) {
    host_sys::log::warn(&format!("mods: content.read: {text}"));
}

/// A RomFS file as the game is served it, decompressed: a mod's layer's when one has it, else the game's.
fn read_served(rel: &str) -> Option<Vec<u8>> {
    match content::layers::LAYERS.file(rel) {
        Some(path) => crate::host::zs_read_file(&path, FILE_MAX),
        None => host_sys::romfs::read_zs(rel, FILE_MAX),
    }
}

/// Whether the RomFS serves a file at `rel` (a layer's, or the game's own).
fn served_exists(rel: &str) -> bool {
    content::layers::LAYERS.file(rel).is_some() || host_sys::romfs::stat(rel).is_some()
}

/// The files of the RomFS folder `dir` ending in `tail`, as `<dir>/<name>`.
fn listing(dir: &str, tail: &str) -> Vec<String> {
    host_sys::romfs::list(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !e.is_dir && e.name.ends_with(tail))
        .map(|e| format!("{dir}/{}", e.name))
        .collect()
}

/// The file of `name` among `list` (`"<dir>/<name>.Product.<n>..."`), the last by its name where there are several (the
/// highest version).
#[must_use]
pub fn file_of<'a>(list: &'a [String], name: &str) -> Option<&'a str> {
    list.iter()
        .filter(|f| {
            let base = f.split_once('/').map_or(f.as_str(), |(_, b)| b);
            base.strip_prefix(name).is_some_and(|rest| rest.starts_with(".Product."))
        })
        .max()
        .map(String::as_str)
}

/// A map's name without its tails (`_MQ`, `_Alternative`, then `_Child` or `_Adult`): its place name's label.
#[must_use]
pub fn place_stem(map: &str) -> &str {
    let strip = |m: &str, tail: &str| -> Option<usize> {
        (m.len() > tail.len() && m.ends_with(tail)).then(|| m.len() - tail.len())
    };
    let mut s = map;
    for tail in ["_MQ", "_Alternative"] {
        if let Some(n) = strip(s, tail) {
            s = &s[..n];
        }
    }
    match strip(s, "_Child").or_else(|| strip(s, "_Adult")) {
        Some(n) => &s[..n],
        None => s,
    }
}

/// `Banc/`'s folders as the RomFS has them: the game's own and those only a mod's layer has.
fn banc_folders() -> Result<Vec<String>, String> {
    let own = host_sys::romfs::list("Banc").ok_or("the game's Banc/ folder cannot be listed")?;
    let mut out: Vec<String> = own.into_iter().filter(|e| e.is_dir).map(|e| e.name).collect();
    for e in content::layers::LAYERS.dir_extras("Banc", None) {
        if e.is_dir && !out.contains(&e.name) {
            out.push(e.name);
        }
    }
    Ok(out)
}

/// A map's placement file of `layer` (`Dynamic`, `Static`): the first `Banc/` folder that has it.
fn map_file(folders: &[String], map: &str, layer: &str) -> Option<(String, String)> {
    folders.iter().find_map(|b| {
        let rel = format!("Banc/{b}/{map}_{layer}.bcett.byml.zs");
        served_exists(&rel).then(|| (b.clone(), rel))
    })
}

fn json_text(text: Option<String>) -> Option<String> {
    text.map(|t| content::read::json_string(t.as_bytes()))
}

impl RomfsReader {
    fn lock(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The archive of a language (`None`: the game's own), its file.
    fn archive(&self, language: Option<&str>) -> Result<String, Failure> {
        let lang = language.map_or_else(crate::host::game_language, str::to_owned);
        let mut c = self.lock();
        let archives = c.archives.get_or_insert_with(|| listing("Mals", ".sarc.zs"));
        content::read::archive_code(&lang).and_then(|code| file_of(archives, code)).map(str::to_owned).ok_or_else(|| {
            let shown: String = lang.chars().take(40).collect();
            (
                ErrorClass::Argument,
                format!("no text archive of the language \"{shown}\" in this game (an archive's code such as USen, or a language such as en-GB)"),
            )
        })
    }

    /// `rel` read as `how`, kept; `f` given what it is. `None` when it cannot be read (told once).
    fn with<R>(&self, rel: &str, how: As, f: impl FnOnce(&mut Kept) -> R) -> Option<R> {
        let mut c = self.lock();
        c.tick += 1;
        let tick = c.tick;
        if !c.files.contains_key(rel) {
            let t0 = host_sys::time::now_ns();
            let kept = match read_served(rel) {
                None => Err("it cannot be read or decompressed".to_owned()),
                Some(data) => match how {
                    As::Pack => Ok(Kept::Pack(data)),
                    As::Texts => Texts::new(data).map(Kept::Texts).map_err(|e| e.to_string()),
                    As::Table => Table::new(data).map(Kept::Table).map_err(|e| e.to_string()),
                },
            };
            let (kept, bytes) = match kept {
                Ok(k) => {
                    let bytes = match &k {
                        Kept::Table(t) => t.bytes(),
                        Kept::Texts(t) => t.bytes(),
                        Kept::Pack(p) => p.len(),
                        Kept::Failed => 0,
                    };
                    host_sys::log::info(&format!(
                        "mods: content.read: {rel} read ({} KiB{}, {:.1} ms)",
                        bytes >> 10,
                        if how == As::Table { ", its rows indexed" } else { "" },
                        (host_sys::time::now_ns() - t0) as f64 / 1e6
                    ));
                    (k, bytes)
                }
                Err(why) => {
                    warn(&format!("{rel}: {why} (its reads are null this session)"));
                    (Kept::Failed, 0)
                }
            };
            c.files.insert(rel.to_owned(), Entry { kept, bytes, used: tick });
            // (past the cache's bytes: the least recently used let go, read again when asked)
            loop {
                let total: usize = c.files.values().map(|e| e.bytes).sum();
                if total <= CACHE_BYTES {
                    break;
                }
                let Some(old) = c
                    .files
                    .iter()
                    .filter(|(k, e)| *k != rel && e.bytes > 0)
                    .min_by_key(|(_, e)| e.used)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                c.files.remove(&old);
            }
        }
        let e = c.files.get_mut(rel)?;
        e.used = tick;
        if matches!(e.kept, Kept::Failed) {
            return None;
        }
        Some(f(&mut e.kept))
    }

    fn text_in(&self, archive: &str, file: &str, label: &str, tags: bool) -> Option<String> {
        self.with(archive, As::Texts, |k| match k {
            Kept::Texts(t) => t.text(file, label, tags).unwrap_or_else(|e| {
                warn(&format!("{archive}'s {file}: {e}"));
                None
            }),
            _ => None,
        })
        .flatten()
    }

    fn row(&self, table: &str, key: &str) -> Result<Option<String>, Failure> {
        let rel = {
            let mut c = self.lock();
            let tables = c.tables.get_or_insert_with(|| listing("RSDB", ".rstbl.byml.zs"));
            file_of(tables, table)
                .map(str::to_owned)
                .ok_or_else(|| (ErrorClass::UnknownName, format!("no table \"{table}\" in this game (RSDB/)")))?
        };
        Ok(self
            .with(&rel, As::Table, |k| match k {
                Kept::Table(t) => t.row(key.as_bytes()).unwrap_or_else(|e| {
                    let key: String = key.chars().take(80).collect();
                    warn(&format!("{rel}'s row {key}: {e}"));
                    None
                }),
                _ => None,
            })
            .flatten())
    }

    fn map_name(&self, archive: &str, map: &str, tags: bool) -> Option<String> {
        let stem = place_stem(map);
        if !stem.is_empty()
            && let Some(t) = self.text_in(archive, LOCATION_FILE, stem, tags)
        {
            return Some(t);
        }
        // (the folder its Dynamic or Static file is in: a boss's room is in its place's)
        match banc_folders() {
            Ok(folders) => {
                let b = folders.iter().find(|b| {
                    ["Dynamic", "Static"].iter().any(|l| served_exists(&format!("Banc/{b}/{map}_{l}.bcett.byml.zs")))
                })?;
                self.text_in(archive, LOCATION_FILE, b, tags)
            }
            Err(why) => {
                warn(&format!("map {map}'s place name: {why}"));
                None
            }
        }
    }

    fn component(&self, actor: &str, name: &str) -> Option<String> {
        let rel = format!("Pack/Actor/{actor}.pack.zs");
        self.with(&rel, As::Pack, |k| {
            let Kept::Pack(p) = k else { return None };
            let (doc, _) = content::pack::component(p, actor, name).ok()?;
            let bytes = doc.write().map_err(|e| warn(&format!("{actor}'s {name}: {e}"))).ok()?;
            content::read::doc_json(&bytes).map_err(|e| warn(&format!("{actor}'s {name}: {e}"))).ok()
        })
        .flatten()
    }

    fn placements(map: &str, param: Option<&str>, actor: Option<&str>) -> Result<Option<String>, Failure> {
        let host = |m: String| (ErrorClass::Host, m);
        let folders = banc_folders().map_err(|why| host(format!("map {map}: {why}")))?;
        let files: Vec<(&str, String)> = [("Dynamic", "dynamic"), ("Static", "static")]
            .into_iter()
            .filter_map(|(layer, name)| map_file(&folders, map, layer).map(|(_, rel)| (name, rel)))
            .collect();
        if files.is_empty() {
            return Ok(None);
        }
        let t0 = host_sys::time::now_ns();
        let mut json = String::from("[");
        let mut count = 0usize;
        for (layer, rel) in &files {
            let data = read_served(rel).ok_or_else(|| host(format!("{rel}: it cannot be read or decompressed")))?;
            let q = PlacementQuery { layer, file: Some(rel), param, actor };
            content::read::placements_json(&data, &q, &mut json, &mut count).map_err(|e| match e {
                content::read::ReadError::PlacementsTooLarge => (
                    ErrorClass::Limit,
                    format!(
                        "map {map}: its placements are over {} KiB as JSON (read fewer: options.param or options.actor)",
                        content::read::PLACEMENTS_JSON >> 10
                    ),
                ),
                e => host(format!("{rel}: {e}")),
            })?;
        }
        json.push(']');
        host_sys::log::info(&format!(
            "mods: content.read: map {map}: {count} placements ({:.1} ms)",
            (host_sys::time::now_ns() - t0) as f64 / 1e6
        ));
        Ok(Some(json))
    }
}

/// One part sent: `members` (comma-separated) as an array. `false`: its promise is gone, the read stops.
fn send(out: &mut dyn PartSink, members: &str, last: bool) -> Result<bool, Failure> {
    match out.part(&format!("[{members}]"), last) {
        Ok(()) => Ok(true),
        Err(PartStop::Gone) => Ok(false),
        Err(PartStop::Refused(why)) => Err((ErrorClass::Host, why)),
    }
}

impl RomfsReader {
    /// A map's placements in parts of about [`PART_BYTES`]: each part's members are whole placements, and one part
    /// waits for the next before it is sent, so the last can say it is. `Ok(false)`: the map has no placements file.
    fn placements_parts(
        map: &str,
        param: Option<&str>,
        actor: Option<&str>,
        out: &mut dyn PartSink,
    ) -> Result<bool, Failure> {
        let host = |m: String| (ErrorClass::Host, m);
        let folders = banc_folders().map_err(|why| host(format!("map {map}: {why}")))?;
        let files: Vec<(&str, String)> = [("Dynamic", "dynamic"), ("Static", "static")]
            .into_iter()
            .filter_map(|(layer, name)| map_file(&folders, map, layer).map(|(_, rel)| (name, rel)))
            .collect();
        if files.is_empty() {
            return Ok(false);
        }
        let t0 = host_sys::time::now_ns();
        let (mut buf, mut count, mut total, mut parts) = (String::new(), 0usize, 0usize, 0usize);
        let mut ready: Option<String> = None;
        for (layer, rel) in &files {
            let data = read_served(rel).ok_or_else(|| host(format!("{rel}: it cannot be read or decompressed")))?;
            let q = PlacementQuery { layer, file: Some(rel), param, actor };
            let mut next = 0u32;
            loop {
                let end = content::read::placements_part(&data, &q, &mut next, PART_BYTES, &mut buf, &mut count)
                    .map_err(|e| match e {
                        content::read::ReadError::PlacementTooLarge => (
                            ErrorClass::Limit,
                            format!(
                                "map {map}: a placement of {rel} is over {} KiB as JSON",
                                content::read::JSON >> 10
                            ),
                        ),
                        e => host(format!("{rel}: {e}")),
                    })?;
                if buf.len() >= PART_BYTES {
                    // (a full part: the one before it sent, this one held for the next)
                    if let Some(r) = ready.take() {
                        parts += 1;
                        if !send(out, &r, false)? {
                            return Ok(true);
                        }
                    }
                    ready = Some(std::mem::take(&mut buf));
                    total += count;
                    count = 0;
                }
                if matches!(end, PartEnd::Done) {
                    break;
                }
            }
        }
        total += count;
        if let Some(r) = ready {
            parts += 1;
            if buf.is_empty() {
                send(out, &r, true)?;
            } else if send(out, &r, false)? {
                parts += 1;
                send(out, &buf, true)?;
            }
        } else {
            parts += 1;
            send(out, &buf, true)?;
        }
        host_sys::log::info(&format!(
            "mods: content.read: map {map}: {total} placements in {parts} parts ({:.1} ms)",
            (host_sys::time::now_ns() - t0) as f64 / 1e6
        ));
        Ok(true)
    }
}

impl ContentReader for RomfsReader {
    fn read(&self, job: &ReadJob) -> Result<Option<String>, (ErrorClass, String)> {
        match job {
            ReadJob::Row { table, key } => self.row(table, key),
            ReadJob::Text { language, file, label, tags } => {
                let archive = self.archive(language.as_deref())?;
                Ok(json_text(self.text_in(&archive, file, label, *tags)))
            }
            ReadJob::ActorName { language, actor, tags } => {
                let archive = self.archive(language.as_deref())?;
                let label = format!("{actor}_Name");
                Ok(json_text(NAME_FILES.iter().find_map(|f| self.text_in(&archive, f, &label, *tags))))
            }
            ReadJob::MapName { language, map, tags } => {
                let archive = self.archive(language.as_deref())?;
                Ok(json_text(self.map_name(&archive, map, *tags)))
            }
            ReadJob::Component { actor, name } => Ok(self.component(actor, name)),
            ReadJob::Placements { map, param, actor } => Self::placements(map, param.as_deref(), actor.as_deref()),
        }
    }

    fn read_parts(&self, job: &ReadJob, out: &mut dyn PartSink) -> Option<Result<bool, Failure>> {
        let ReadJob::Placements { map, param, actor } = job else { return None };
        Some(Self::placements_parts(map, param.as_deref(), actor.as_deref(), out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_version_of_a_name_is_its_file() {
        let list = vec![
            "RSDB/ActorInfo.Product.100.rstbl.byml.zs".to_owned(),
            "RSDB/ActorInfo.Product.110.rstbl.byml.zs".to_owned(),
            "RSDB/ActorInfoX.Product.120.rstbl.byml.zs".to_owned(),
        ];
        assert_eq!(file_of(&list, "ActorInfo"), Some("RSDB/ActorInfo.Product.110.rstbl.byml.zs"));
        assert_eq!(file_of(&list, "Actor"), None);
    }

    #[test]
    fn a_maps_tails_are_taken_off_for_its_place_name() {
        assert_eq!(place_stem("ForestFolkForest_Child"), "ForestFolkForest");
        assert_eq!(place_stem("ForestTemple_MQ"), "ForestTemple");
        assert_eq!(place_stem("DekuTree_MQ_Alternative"), "DekuTree_MQ", "each tail once, in its order");
        assert_eq!(place_stem("_Child"), "_Child", "never the whole name");
    }
}
