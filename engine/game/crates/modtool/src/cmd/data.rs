//! `mod data [--out FILE] [--json] [--lists a,b] [--language L]`: the game data reference from the player's own game,
//! for a mod author reading the docs. Nothing in the SDK lists the game's names: they are the game's data, so each
//! player's game lists its own, here, and the list never leaves their PC (CONTRIBUTING's rule): it carries the
//! notice [`gamedata::NOTICE`] near its start, `mod check` and `mod pack` refuse a mod folder that holds it, and
//! `--out` is refused inside a mod's folder.
//!
//! The game's files are read where the builder has them: the version folder's romfs index (a game built from a
//! `.nup`), else its `romfs/` folder, else the game input's when it is a dump's folder. They are read with the game's
//! own readers (`content`: BYML, SARC, MSBT, BARS; the language codes) and the builder's zstd with the game's
//! dictionaries (`build_assets::zs`). It writes nowhere but `--out`, fetches nothing, and says no name unless asked:
//! without `--json` or `--out` it says each list's count.
//!
//! The JSON (lib/game-data.js's, unchanged): `{"data": 1, "notice", "claysong", "made", "game": {"language",
//! "languages"}, "lists": {name: [rows]}}`, each row an object with a `"name"`, each list sorted by name (then file,
//! then kind), so two runs on one game give the same lists. A list the game has nothing for is empty. With
//! `--output json` the document is the command's `result` when `--json` is given, else `{"file", "counts"}`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use build_assets::romfs::{Folder, Romfs};
use build_assets::zs::{DICTIONARY_PACK, Decoder, Dictionaries};
use serde_json::{Map, Value, json};

use crate::args::Args;
use crate::cx::{BuilderCx, OutputMode};
use crate::error::{Error, Result};
use crate::gamedata;
use crate::out::Out;

/// The JSON's shape (its `"data"`): a row's new key or a new list is not a new shape.
const SHAPE: u32 = 1;
/// The lists, in the order they are written.
const LISTS: [&str; 10] =
    ["actors", "maps", "items", "flags", "songs", "sounds", "messages", "models", "textures", "tables"];
/// A BYML document's JSON at most (a whole table or flag list): the game's own limit for the mod tools' reads.
const DOC_JSON: usize = 512 << 20;
/// The files an actor's name is looked up in (`content.read.actorName`'s).
const NAME_FILES: [&str; 3] = ["ActorMsg/PouchContent.msbt", "ActorMsg/Enemy.msbt", "ActorMsg/Npc.msbt"];
/// The place names' file (`content.read.mapName`'s).
const LOCATION_FILE: &str = "LocationMsg/Location.msbt";

type Row = Map<String, Value>;

/// Runs `mod data`.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("data", args, &["--json"], &["--out", "--lists", "--language"])?;
    a.at_most("data", 0)?;
    let lists: Vec<&str> = match a.value("--lists") {
        None => LISTS.to_vec(),
        Some(l) => {
            let named: Vec<&str> = l.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
            if named.is_empty() || named.iter().any(|n| !LISTS.contains(n)) {
                return Err(Error::Usage(format!("mod data --lists {l}: the lists are {}", LISTS.join(", "))));
            }
            named
        }
    };
    let target = a.value("--out").map(|o| std::path::absolute(o).unwrap_or_else(|_| PathBuf::from(o)));
    if let Some(t) = &target
        && let Some(m) = t.ancestors().skip(1).find(|d| api::manifest::file::has(d))
    {
        return Err(Error::Failed(format!(
            "--out {}: inside the mod {}: {}",
            t.display(),
            m.display(),
            gamedata::PROBLEM
        )));
    }
    let romfs = open_romfs(cx)?;
    let language = match a.value("--language") {
        Some(l) => l.to_owned(),
        None => game_language(cx.version_dir.as_deref()),
    };
    let made = Reader::new(romfs.as_ref())?.data(&lists, &language)?;
    let doc = document(&made);
    match &target {
        Some(t) => super::pack::write_whole(t, doc.as_bytes())?,
        None if a.has("--json") => {
            match out.mode() {
                OutputMode::Text => out.line(doc.trim_end()),
                OutputMode::Json => out.result(serde_json::from_str(&doc).map_err(|e| Error::Failed(e.to_string()))?),
            }
            return Ok(());
        }
        None => {}
    }
    let mut counts = Map::new();
    for (name, rows) in &made.lists {
        out.line(format!("{name}: {}", rows.len()));
        counts.insert((*name).to_owned(), json!(rows.len()));
    }
    out.line(match &target {
        Some(t) => {
            format!("written to {}: your own game's names, for you alone (never commit or share the file)", t.display())
        }
        None => "the names themselves: --json, or --out FILE (your own game's, for you alone: never commit or share \
                 them)"
            .to_owned(),
    });
    out.result(json!({"file": target.map(|t| t.display().to_string()), "counts": counts}));
    Ok(())
}

/// The game's files: the version folder's romfs index, else its `romfs/`, else the game input's dump folder (`mod
/// types --game` and `mod skeleton` read them too).
pub(crate) fn open_romfs(cx: &BuilderCx<'_>) -> Result<Box<dyn Romfs>> {
    let failed = |e: build_core::Error| Error::Failed(format!("the game's files: {e}"));
    if let Some(v) = &cx.version_dir {
        let idx = v.join(game_files::romfs::INDEX_FILE);
        if idx.is_file() {
            return Ok(Box::new(Indexed(game_files::romfs::Index::open(&idx).map_err(failed)?)));
        }
        if v.join("romfs").is_dir() {
            return Ok(Box::new(Folder::new(&v.join("romfs")).map_err(failed)?));
        }
    }
    if let Some(input) = cx.game_input.as_deref().filter(|p| p.is_dir()) {
        let romfs = input.join("romfs");
        return Ok(Box::new(Folder::new(if romfs.is_dir() { &romfs } else { input }).map_err(failed)?));
    }
    Err(Error::Failed(
        "no game's files to read: build the game first (Longshot.exe builds it from your game), or give --profile"
            .into(),
    ))
}

/// A decoder of the romfs's `.zs` files: with the game's zstd dictionaries when it has them.
pub(crate) fn decoder(romfs: &dyn Romfs) -> Result<Decoder> {
    if !romfs.has(DICTIONARY_PACK) {
        return Ok(Decoder::plain());
    }
    let pack = romfs.read(DICTIONARY_PACK).map_err(|e| Error::Failed(e.to_string()))?;
    Ok(Dictionaries::from_pack(&pack).map_err(|e| Error::Failed(e.to_string()))?.decoder())
}

/// A romfs read through the builder's index of the player's `.nup`.
struct Indexed(game_files::romfs::Index);

impl Romfs for Indexed {
    fn files(&self) -> build_core::Result<Vec<String>> {
        Ok(self.0.entries().iter().map(|e| e.name.clone()).collect())
    }
    fn read(&self, rel: &str) -> build_core::Result<Vec<u8>> {
        self.0.read(rel)
    }
    fn fingerprint(&self, rel: &str) -> build_core::Result<String> {
        Ok(rel.to_owned())
    }
    fn has(&self, rel: &str) -> bool {
        self.0.find(rel).is_some()
    }
}

/// The game's own language (host/nn_applet.c's): `HOS_LANGUAGE`, else the version folder's `language.txt`'s first
/// line that is not blank or a comment, else en-US.
fn game_language(version: Option<&Path>) -> String {
    if let Ok(l) = std::env::var("HOS_LANGUAGE")
        && content::read::archive_code(l.trim()).is_some()
    {
        return l.trim().to_owned();
    }
    let text = version.and_then(|v| std::fs::read_to_string(v.join("language.txt")).ok()).unwrap_or_default();
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|t| !t.is_empty() && !t.starts_with('#'))
        .filter_map(|t| t.split_whitespace().next())
        .find(|c| content::read::archive_code(c).is_some())
        .unwrap_or("en-US")
        .to_owned()
}

/// What the lists were made of, and the lists.
#[derive(Debug)]
struct Made {
    /// The text archive's code.
    language: &'static str,
    /// The codes of the text archives the game has.
    languages: Vec<String>,
    /// The lists, in [`LISTS`]'s order.
    lists: Vec<(&'static str, Vec<Value>)>,
}

/// The document's text: its head (the notice within its first bytes), then each list.
fn document(made: &Made) -> String {
    let mut s = format!(
        "{{\"data\":{SHAPE},\"notice\":{},\"claysong\":{},\"made\":{},\"game\":{},\"lists\":{{",
        json!(gamedata::NOTICE),
        json!(env!("CARGO_PKG_VERSION")),
        json!(crate::sources::now()),
        json!({"language": made.language, "languages": made.languages}),
    );
    for (i, (name, rows)) in made.lists.iter().enumerate() {
        s.push_str(if i == 0 { "\n" } else { ",\n" });
        s.push_str(&json!(name).to_string());
        s.push(':');
        s.push_str(&Value::Array(rows.clone()).to_string());
    }
    s.push_str("\n}}\n");
    s
}

fn base(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn in_dir(rel: &str, dir: &str) -> bool {
    rel.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
}

/// The newest file of each name under `dir` (`<name>.Product.<n>.<rest>`): name to file.
fn newest(files: &[String], dir: &str, rest: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, (u64, String)> = BTreeMap::new();
    for rel in files.iter().filter(|f| in_dir(f, dir)) {
        let Some((name, tail)) = base(rel).split_once(".Product.") else { continue };
        let Some((n, r)) = tail.split_once('.') else { continue };
        let Ok(n) = n.parse::<u64>() else { continue };
        if r != rest || name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        if out.get(name).is_none_or(|(m, f)| n > *m || (n == *m && rel > f)) {
            out.insert(name.to_owned(), (n, rel.clone()));
        }
    }
    out.into_iter().map(|(k, (_, f))| (k, f)).collect()
}

/// A JSON value as a 64-bit hash (a number, or a number's text past 2^53), `None` when it is not one.
fn big(v: &Value) -> Option<i128> {
    match v {
        Value::Number(n) => n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from)),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// A BYML document's root count (an array's rows), `None` when it has none.
fn root_count(b: &[u8]) -> Option<u32> {
    if b.len() < 16 || !(b.starts_with(b"BY") || b.starts_with(b"YB")) {
        return None;
    }
    let be = b[0] == b'B';
    let rd = |o: usize, n: usize| -> u32 {
        (0..n).fold(0u32, |v, i| (v << 8) | u32::from(b[o + if be { i } else { n - 1 - i }]))
    };
    let root = rd(12, 4) as usize;
    (root != 0 && root.checked_add(4).is_some_and(|e| e <= b.len()) && matches!(b[root], 0xC0 | 0xC1))
        .then(|| rd(root + 1, 3))
}

fn obj(pairs: &[(&str, Value)]) -> Row {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

fn row_id(r: &Row) -> String {
    r.get("__RowId").and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// The romfs's files as the lists read them: `.zs` files unpacked with the game's dictionaries.
struct Reader<'r> {
    romfs: &'r dyn Romfs,
    files: Vec<String>,
    decoder: Decoder,
    rsdb: BTreeMap<String, String>,
    tables: BTreeMap<String, Vec<Row>>,
    /// Each message file's labels and their plain texts.
    texts: BTreeMap<String, BTreeMap<String, String>>,
}

impl<'r> Reader<'r> {
    fn new(romfs: &'r dyn Romfs) -> Result<Self> {
        let files = romfs.files().map_err(|e| Error::Failed(format!("the game's files: {e}")))?;
        let decoder = decoder(romfs)?;
        let rsdb = newest(&files, "RSDB", "rstbl.byml.zs");
        Ok(Self { romfs, files, decoder, rsdb, tables: BTreeMap::new(), texts: BTreeMap::new() })
    }

    fn read(&mut self, rel: &str) -> Result<Vec<u8>> {
        let raw = self.romfs.read(rel).map_err(|e| Error::Failed(format!("{rel}: it cannot be read ({e})")))?;
        self.decoder.unpack(&raw, rel).map_err(|e| Error::Failed(format!("{rel}: it does not decompress ({e})")))
    }

    /// A BYML document read as the game's `content.read` gives it (JSON).
    fn byml(&mut self, rel: &str) -> Result<Value> {
        let bytes = self.read(rel)?;
        let text = content::read::doc_json_max(&bytes, DOC_JSON).map_err(|e| Error::Failed(format!("{rel}: {e}")))?;
        serde_json::from_str(&text).map_err(|e| Error::Failed(format!("{rel}: {e}")))
    }

    fn under(&self, dir: &str) -> Vec<String> {
        self.files.iter().filter(|f| in_dir(f, dir)).cloned().collect()
    }

    /// A table's rows (each a dictionary with its `__RowId`), read once.
    fn table(&mut self, name: &str) -> Result<Vec<Row>> {
        if let Some(t) = self.tables.get(name) {
            return Ok(t.clone());
        }
        let rel = self
            .rsdb
            .get(name)
            .cloned()
            .ok_or_else(|| Error::Failed(format!("this game's RSDB/ has no {name} table")))?;
        let Value::Array(rows) = self.byml(&rel)? else {
            return Err(Error::Failed(format!("{rel}: not a table (its root is no array of rows)")));
        };
        let rows: Vec<Row> = rows
            .into_iter()
            .filter_map(|r| match r {
                Value::Object(m) if m.get("__RowId").is_some_and(Value::is_string) => Some(m),
                _ => None,
            })
            .collect();
        self.tables.insert(name.to_owned(), rows.clone());
        Ok(rows)
    }

    /// The text archive `rel`'s message files read into [`Reader::texts`].
    fn read_texts(&mut self, rel: &str) -> Result<()> {
        let sarc = self.read(rel)?;
        let members = content::sarc::members(&sarc)
            .map_err(|_| Error::Failed(format!("{rel}: not an archive, or a member lies outside it")))?;
        for m in members {
            let Some(name) = m.name_str().filter(|n| n.ends_with(".msbt")) else { continue };
            let msbt = content::text::Msbt::read(m.data).map_err(|e| Error::Failed(format!("{rel}: {name}: {e}")))?;
            let labels = msbt
                .entries
                .iter()
                .filter_map(|e| {
                    let label = String::from_utf8_lossy(e.label.as_ref()?).into_owned();
                    Some((label, content::read::plain(&e.text, msbt.encoding)))
                })
                .collect();
            self.texts.insert(name.to_owned(), labels);
        }
        Ok(())
    }

    fn text(&self, file: &str, label: &str) -> Option<String> {
        self.texts.get(file).and_then(|m| m.get(label)).cloned()
    }

    /// `row` with the actor's name as the player reads it, when the texts have one.
    fn with_name(&self, mut row: Row, actor: &str) -> Row {
        if let Some(t) = NAME_FILES.iter().find_map(|f| self.text(f, &format!("{actor}_Name"))) {
            row.insert("displayName".into(), Value::String(t));
        }
        row
    }

    fn data(mut self, lists: &[&str], language: &str) -> Result<Made> {
        let mals = newest(&self.files, "Mals", "sarc.zs");
        let languages: Vec<String> = mals.keys().cloned().collect();
        let code = content::read::archive_code(language).ok_or_else(|| {
            Error::Usage(format!(
                "--language {language}: no language the game has (an archive's code such as USen, or a language such \
                 as en-GB)"
            ))
        })?;
        let texts_needed = lists.iter().any(|l| matches!(*l, "actors" | "items" | "songs" | "messages"));
        match mals.get(code) {
            Some(rel) if texts_needed || lists.contains(&"maps") => self.read_texts(rel)?,
            None if texts_needed => {
                return Err(Error::Failed(format!(
                    "no text archive of the language {language} ({code}) in this game's Mals/ (it has {})",
                    if languages.is_empty() { "none".to_owned() } else { languages.join(", ") }
                )));
            }
            _ => {}
        }
        let mut out = Vec::new();
        for &l in LISTS.iter().filter(|l| lists.contains(l)) {
            let mut rows = match l {
                "actors" => self.actors()?,
                "maps" => self.maps(),
                "items" => self.items()?,
                "flags" => self.flags()?,
                "songs" => self.songs()?,
                "sounds" => self.sounds(),
                "messages" => self.messages(),
                "models" => self.named_files("Model", ".bfres.zs"),
                "textures" => self.named_files("Tex", ".bntx.zs"),
                _ => self.tables_list()?,
            };
            let key = |r: &Row, k: &str| {
                r.get(k).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).unwrap_or_default()
            };
            rows.sort_by_cached_key(|r| (key(r, "name"), key(r, "file"), key(r, "kind")));
            out.push((l, rows.into_iter().map(Value::Object).collect()));
        }
        Ok(Made { language: code, languages, lists: out })
    }

    fn actors(&mut self) -> Result<Vec<Row>> {
        let info = self.table("ActorInfo")?;
        let mut names: BTreeSet<String> = info.iter().map(row_id).collect();
        if self.rsdb.contains_key("GameActorInfo") {
            names.extend(self.table("GameActorInfo")?.iter().map(row_id));
        }
        let by_id: BTreeMap<String, &Row> = info.iter().map(|r| (row_id(r), r)).collect();
        Ok(names
            .into_iter()
            .map(|name| {
                let category = name.split('_').next().unwrap_or_default().to_owned();
                let mut row = self.with_name(obj(&[("name", json!(name)), ("category", json!(category))]), &name);
                let model = by_id.get(&name).and_then(|r| {
                    let m = r.get("ModelProjectName").and_then(Value::as_str).filter(|m| !m.is_empty())?;
                    let fmdb = r.get("FmdbName").and_then(Value::as_str).filter(|f| !f.is_empty());
                    Some(fmdb.map_or_else(|| m.to_owned(), |f| format!("{m}.{f}")))
                });
                if let Some(m) = model {
                    row.insert("model".into(), json!(m));
                }
                row
            })
            .collect())
    }

    fn maps(&self) -> Vec<Row> {
        let age = |s: &str| {
            ["Child", "Adult"].into_iter().find(|a| s.ends_with(&format!("_{a}")) || s.contains(&format!("_{a}_")))
        };
        let plain = |s: &str| s.replacen("_Child", "", 1).replacen("_Adult", "", 1);
        let folders: BTreeSet<String> = self
            .under("Banc")
            .iter()
            .filter_map(|f| f.strip_prefix("Banc/")?.split_once('/').map(|(d, _)| d.to_owned()))
            .collect();
        let mut rows = Vec::new();
        for folder in folders {
            let mut stems: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for rel in self.under(&format!("Banc/{folder}")) {
                let b = base(&rel);
                if rel != format!("Banc/{folder}/{b}") {
                    continue;
                }
                let stem = b.strip_suffix("_Dynamic.bcett.byml.zs").or_else(|| b.strip_suffix("_Static.bcett.byml.zs"));
                if let Some(stem) = stem.filter(|s| !s.is_empty()) {
                    stems.entry(stem.to_owned()).or_default().push(rel.clone());
                }
            }
            for (stem, files) in &stems {
                let ages: BTreeSet<&str> =
                    stems.keys().filter(|s| plain(s) == plain(stem)).filter_map(|s| age(s)).collect();
                let mut row = obj(&[("name", json!(stem)), ("folder", json!(folder))]);
                // (its place's name, as content.read.mapName finds it: its name's label without its tails, else its
                // folder's)
                let short = stem.trim_end_matches("_MQ").trim_end_matches("_Alternative");
                let short = short.trim_end_matches("_Child").trim_end_matches("_Adult");
                let place = Some(short)
                    .filter(|s| !s.is_empty())
                    .and_then(|s| self.text(LOCATION_FILE, s))
                    .or_else(|| self.text(LOCATION_FILE, &folder));
                if let Some(p) = place {
                    row.insert("displayName".into(), json!(p));
                }
                let versions: Vec<&str> = ["Child", "Adult"].into_iter().filter(|a| ages.contains(a)).collect();
                row.insert("versions".into(), json!(versions));
                let mut files = files.clone();
                files.sort();
                row.insert("files".into(), json!(files));
                rows.push(row);
            }
        }
        rows
    }

    fn items(&mut self) -> Result<Vec<Row>> {
        Ok(self
            .table("PouchActorInfo")?
            .iter()
            .map(|r| {
                let id = row_id(r);
                let mut row = self.with_name(obj(&[("name", json!(id))]), &id);
                if let Some(p) = r.get("PouchCategory") {
                    row.insert("pouch".into(), p.clone());
                }
                row
            })
            .collect())
    }

    fn flags(&mut self) -> Result<Vec<Row>> {
        let Some(rel) = newest(&self.files, "GameData", "byml.zs").get("GameDataList").cloned() else {
            return Ok(Vec::new());
        };
        let doc = self.byml(&rel)?;
        let data = doc.get("Data").and_then(Value::as_object).cloned().unwrap_or_default();
        let mut rows = Vec::new();
        for (list, entries) in data {
            let Value::Array(entries) = entries else { continue };
            let kind = match list.as_str() {
                "Bool" => "bool",
                "Int" => "int",
                "UInt" => "uint",
                "Enum" => "enum",
                "Float" => "float",
                "String64" => "string",
                other => other,
            };
            for e in entries {
                let Some(h) = e.get("Hash").and_then(big).filter(|h| *h >= 0) else { continue };
                let name = if h > 0xFFFF_FFFF { format!("0x{h:016x}") } else { format!("0x{h:08x}") };
                let mut row = obj(&[("name", json!(name)), ("kind", json!(kind))]);
                if let Some(d) = e.get("DefaultValue") {
                    row.insert("default".into(), d.clone());
                }
                // (an enum: its names, its default by name)
                if let Some(Value::Array(raw)) = e.get("RawValues") {
                    row.insert("values".into(), Value::Array(raw.clone()));
                    let d = e.get("DefaultValue").and_then(big);
                    let at = e
                        .get("Values")
                        .and_then(Value::as_array)
                        .and_then(|vs| vs.iter().position(|v| d.is_some() && big(v) == d));
                    if let Some(v) = at.and_then(|i| raw.get(i)) {
                        row.insert("default".into(), v.clone());
                    }
                }
                if let Some(i) = e.get("SaveFileIndex").and_then(Value::as_i64) {
                    row.insert("saved".into(), json!(i >= 0));
                }
                rows.push(row);
            }
        }
        Ok(rows)
    }

    fn sound_files(&self) -> Vec<String> {
        let mut files = self.under("Sound");
        files.extend(self.under("Voice"));
        files
    }

    fn songs(&mut self) -> Result<Vec<Row>> {
        let mut rows = Vec::new();
        for rel in self.sound_files() {
            let b = base(&rel);
            if let Some(n) = b.strip_suffix(".bwav").filter(|_| b.starts_with("BGM_")) {
                rows.push(obj(&[("name", json!(n)), ("kind", json!("bgm")), ("file", json!(rel))]));
            }
        }
        let mut melodies: BTreeSet<String> = self.table("ActorInfo")?.iter().map(row_id).collect();
        if self.rsdb.contains_key("PouchActorInfo") {
            melodies.extend(self.table("PouchActorInfo")?.iter().map(row_id));
        }
        for name in melodies.into_iter().filter(|n| n.starts_with("Item_Melody_")) {
            rows.push(self.with_name(obj(&[("name", json!(name)), ("kind", json!("clayflute"))]), &name));
        }
        Ok(rows)
    }

    fn sounds(&mut self) -> Vec<Row> {
        let mut rows = Vec::new();
        for rel in self.sound_files() {
            if let Some(n) = base(&rel).strip_suffix(".bwav") {
                rows.push(obj(&[("name", json!(n)), ("file", json!(rel))]));
            } else if rel.ends_with(".bars.zs") {
                // (not a sound archive of this shape: nothing of it listed)
                let Ok(names) = self.read(&rel).and_then(|b| content::bars::names(&b).map_err(Error::Failed)) else {
                    continue;
                };
                for n in names.into_iter().collect::<BTreeSet<_>>() {
                    rows.push(obj(&[("name", json!(n)), ("file", json!(rel))]));
                }
            }
        }
        rows
    }

    fn messages(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (file, labels) in &self.texts {
            for (name, t) in labels {
                rows.push(obj(&[("file", json!(file)), ("name", json!(name)), ("text", json!(t))]));
            }
        }
        rows
    }

    fn named_files(&self, dir: &str, ext: &str) -> Vec<Row> {
        self.under(dir)
            .into_iter()
            .filter_map(|rel| {
                let n = base(&rel).strip_suffix(ext)?.to_owned();
                Some(obj(&[("name", json!(n)), ("file", json!(rel))]))
            })
            .collect()
    }

    fn tables_list(&mut self) -> Result<Vec<Row>> {
        let mut rows = Vec::new();
        for (name, rel) in self.rsdb.clone() {
            let count = root_count(&self.read(&rel)?);
            rows.push(obj(&[("name", json!(name)), ("rows", json!(count)), ("file", json!(rel))]));
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use content::byml::{Dict, Document, Node};
    use serde_json::json;

    use crate::cx::OutputMode;
    use crate::testing::{FakeBuilder, Scratch};

    fn s(t: &str) -> Node {
        Node::String(t.as_bytes().to_vec())
    }

    fn dict(e: Vec<(&str, Node)>) -> Node {
        Node::Dict(Dict::from_entries(e.into_iter().map(|(k, v)| (k.as_bytes().to_vec(), v)).collect()).expect("dict"))
    }

    fn byml(root: Node) -> Vec<u8> {
        Document { big_endian: false, version: 7, root: Some(root) }.write().expect("a document")
    }

    fn zs(data: &[u8]) -> Vec<u8> {
        build_assets::zs::compress(data)
    }

    fn rows(ids: &[(&str, Vec<(&str, Node)>)]) -> Vec<u8> {
        let rows = ids
            .iter()
            .map(|(id, more)| {
                let mut e = vec![("__RowId", s(id))];
                e.extend(more.iter().cloned());
                dict(e)
            })
            .collect();
        byml(Node::Array(rows))
    }

    fn msbt(labels: &[(&str, &str)]) -> Vec<u8> {
        let mut m = content::text::Msbt::new(content::text::Encoding::Utf16);
        for (l, t) in labels {
            m.set(l, t, content::text::Tags::game()).expect("set");
        }
        m.write().expect("a message file")
    }

    /// A made-up game's files: no real game's names or bytes.
    fn fake_game(v: &Scratch) {
        v.write(
            "romfs/RSDB/ActorInfo.Product.110.rstbl.byml.zs",
            zs(&rows(&[("Npc_Fake", vec![("ModelProjectName", s("FakeModel"))]), ("Item_Melody_Test", vec![])])),
        );
        v.write("romfs/RSDB/ActorInfo.Product.100.rstbl.byml.zs", zs(&rows(&[("Old_Actor", vec![])])));
        v.write(
            "romfs/RSDB/PouchActorInfo.Product.110.rstbl.byml.zs",
            zs(&rows(&[("Item_Stone", vec![("PouchCategory", s("Material"))])])),
        );
        let flag = dict(vec![
            ("Hash", Node::UInt(0x1234)),
            ("DefaultValue", Node::Bool(true)),
            ("SaveFileIndex", Node::Int(0)),
        ]);
        let doc = dict(vec![("Data", dict(vec![("Bool", Node::Array(vec![flag]))]))]);
        v.write("romfs/GameData/GameDataList.Product.110.byml.zs", zs(&byml(doc)));
        let names = msbt(&[("Npc_Fake_Name", "Fakey"), ("Item_Stone_Name", "A Stone")]);
        let places = msbt(&[("FakeField", "The Fake Field")]);
        let sarc = content::sarc::build(&[
            ("ActorMsg/PouchContent.msbt", names.as_slice()),
            ("LocationMsg/Location.msbt", places.as_slice()),
        ])
        .expect("an archive");
        v.write("romfs/Mals/USen.Product.110.sarc.zs", zs(&sarc));
        v.write("romfs/Banc/FakeField/FakeField_Child_Dynamic.bcett.byml.zs", "x");
        v.write("romfs/Banc/FakeField/FakeField_Adult_Static.bcett.byml.zs", "x");
        v.write("romfs/Sound/Resource/BGM_Fake.bwav", "x");
        v.write("romfs/Model/FakeModel.bfres.zs", "x");
    }

    #[test]
    fn the_lists_of_a_made_up_game() {
        let v = Scratch::new("data");
        fake_game(&v);
        let mut b = FakeBuilder::new("data");
        b.version_dir = Some(v.path().to_path_buf());
        b.output = OutputMode::Json;
        let (r, text) = b.run(&["data", "--json", "--language", "en-US"]);
        assert!(r.is_ok(), "{text}");
        let doc: serde_json::Value = serde_json::from_str(text.trim()).expect("one document");
        let d = &doc["result"];
        assert_eq!(d["notice"], crate::gamedata::NOTICE);
        assert_eq!(d["game"]["language"], "USen");
        let l = &d["lists"];
        assert_eq!(l["actors"].as_array().map(Vec::len), Some(2), "the newest table alone");
        assert_eq!(l["actors"][0]["name"], "Item_Melody_Test");
        assert_eq!(
            l["actors"][1],
            json!({"name": "Npc_Fake", "category": "Npc", "displayName": "Fakey", "model": "FakeModel"})
        );
        assert_eq!(l["items"][0], json!({"name": "Item_Stone", "displayName": "A Stone", "pouch": "Material"}));
        assert_eq!(l["flags"][0], json!({"name": "0x00001234", "kind": "bool", "default": true, "saved": true}));
        assert_eq!(l["maps"][0]["name"], "FakeField_Adult");
        assert_eq!(l["maps"][0]["versions"], json!(["Child", "Adult"]));
        assert_eq!(l["maps"][0]["displayName"], "The Fake Field");
        assert_eq!(l["songs"].as_array().map(Vec::len), Some(2));
        assert_eq!(l["sounds"][0]["name"], "BGM_Fake");
        assert_eq!(l["models"][0]["name"], "FakeModel");
        assert_eq!(
            l["tables"][0],
            json!({"name": "ActorInfo", "rows": 2, "file": "RSDB/ActorInfo.Product.110.rstbl.byml.zs"})
        );
        assert_eq!(l["messages"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn the_file_is_marked_and_never_written_in_a_mod() {
        let v = Scratch::new("data-out");
        fake_game(&v);
        let mut b = FakeBuilder::new("data-out");
        b.version_dir = Some(v.path().to_path_buf());
        let out = v.path().join("names.json");
        let (r, text) = b.run(&["data", "--out", &out.to_string_lossy(), "--lists", "actors,flags"]);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("actors: 2"), "{text}");
        assert!(crate::gamedata::is_game_data(&out));
        v.write("mymod/mod.toml", "");
        let inside = v.path().join("mymod/notes/names.json");
        let (r, _) = b.run(&["data", "--out", &inside.to_string_lossy()]);
        assert!(r.is_err());
        assert!(!inside.exists());
        let (r, _) = b.run(&["data", "--lists", "nope"]);
        assert!(matches!(r, Err(crate::Error::Usage(_))));
        assert!(FakeBuilder::new("data-none").run(&["data"]).0.is_err());
    }
}
