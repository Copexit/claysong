//! The fake game's reader of its data, `content.read` (`api::services::host::ContentReader`, as the game's
//! `longshot-game::reader` is): the game's data is the test's (`game.contentData(...)`: tables by name, texts by an
//! archive's code, the actors' components, the maps' place folders), with the mods' layers over it as the game serves
//! them (the content stage's text archives: a mod's own texts read as the game's). What the game's reader decodes from
//! files is given here as the test wrote it; the answers are made as the game's are (a text plain or with its tags,
//! an actor's name the label `<actor>_Name` of the same message files, the same errors in the same words).

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use api::error::ErrorClass;
use api::services::host::{ContentReader, ReadJob};
use serde_json::Value as J;

/// The message files an actor's name is looked for in, in order (the game's reader's).
const NAME_FILES: [&str; 3] = ["ActorMsg/PouchContent.msbt", "ActorMsg/Enemy.msbt", "ActorMsg/Npc.msbt"];
/// The place names' message file.
const LOCATION_FILE: &str = "LocationMsg/Location.msbt";

/// A map's name without its tails (`_MQ`, `_Alternative`, then `_Child` or `_Adult`): its place name's label, as
/// `longshot-game::reader::place_stem` takes it (`SunkenPeak_Adult` is labelled `SunkenPeak`).
fn place_stem(map: &str) -> &str {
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

/// The texts of one archive: by message file, then label, each written as `content.text` takes a text.
type Archive = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Default)]
struct Data {
    /// The test's (`contentData`).
    tables: BTreeMap<String, Vec<J>>,
    texts: BTreeMap<String, Archive>,
    components: BTreeMap<String, BTreeMap<String, J>>,
    maps: BTreeMap<String, String>,
    language: Option<String>,
    /// The content stage's texts (its outputs' `patches/texts-<code>-<n>.json`), over the game's.
    staged: BTreeMap<String, Archive>,
}

/// The reader, its data shared with the fake game's members.
#[derive(Default)]
pub struct FakeReader {
    data: Mutex<Data>,
}

fn obj_map<T>(v: &J, f: impl Fn(&J) -> Option<T>) -> BTreeMap<String, T> {
    v.as_object().map_or_else(BTreeMap::new, |o| o.iter().filter_map(|(k, v)| Some((k.clone(), f(v)?))).collect())
}

fn archive_of(v: &J) -> Option<Archive> {
    Some(obj_map(v, |file| Some(obj_map(file, |t| t.as_str().map(str::to_owned)))))
}

impl FakeReader {
    fn lock(&self) -> std::sync::MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `game.contentData(data)`: the game's data from now on, each part given replacing that part.
    pub fn set(&self, a: &J) {
        let mut d = self.lock();
        if let Some(t) = a.get("tables") {
            d.tables = obj_map(t, |rows| rows.as_array().cloned());
        }
        if let Some(t) = a.get("texts") {
            d.texts = obj_map(t, archive_of);
        }
        if let Some(c) = a.get("components") {
            d.components = obj_map(c, |a| Some(obj_map(a, |v| Some(v.clone()))));
        }
        if let Some(m) = a.get("maps") {
            d.maps = obj_map(m, |f| f.as_str().map(str::to_owned));
        }
        if let Some(l) = a.get("language").and_then(J::as_str) {
            d.language = Some(l.to_owned());
        }
    }

    /// The game's language (`en-US` unless the test gave one).
    pub fn language(&self) -> String {
        self.lock().language.clone().unwrap_or_else(|| "en-US".into())
    }

    /// The content stage's outputs (`game.content.outputs`): its text archives served over the game's.
    pub fn staged(&self, outputs: &J) {
        let mut staged: BTreeMap<String, Archive> = BTreeMap::new();
        for (path, v) in outputs.as_object().into_iter().flatten() {
            let Some(rest) = path.strip_prefix("patches/texts-") else { continue };
            let Some(code) = rest.split('-').next() else { continue };
            let Some(file) = v.get("file").and_then(J::as_str) else { continue };
            let labels = staged.entry(code.to_owned()).or_default().entry(file.to_owned()).or_default();
            for t in v.get("texts").and_then(J::as_array).into_iter().flatten() {
                if let (Some(l), Some(x)) = (t.get("label").and_then(J::as_str), t.get("text").and_then(J::as_str)) {
                    labels.insert(l.to_owned(), x.to_owned());
                }
            }
        }
        self.lock().staged = staged;
    }

    /// The archive's code of a language (`None`: the game's own), or the game's error.
    fn code(&self, language: Option<&str>) -> Result<String, (ErrorClass, String)> {
        let lang = language.map_or_else(|| self.language(), str::to_owned);
        let d = self.lock();
        content::read::archive_code(&lang)
            .filter(|c| d.texts.contains_key(*c) || d.staged.contains_key(*c))
            .map(str::to_owned)
            .ok_or_else(|| {
                let shown: String = lang.chars().take(40).collect();
                (
                    ErrorClass::Argument,
                    format!("no text archive of the language \"{shown}\" in this game (an archive's code such as USen, or a language such as en-GB)"),
                )
            })
    }

    /// A text as the game's reader gives it: with its tags as written, or plain.
    fn text_in(&self, code: &str, file: &str, label: &str, tags: bool) -> Option<String> {
        let d = self.lock();
        let t = [&d.staged, &d.texts]
            .iter()
            .find_map(|a| a.get(code).and_then(|f| f.get(file)).and_then(|l| l.get(label)))?
            .clone();
        drop(d);
        if tags {
            return Some(t);
        }
        let enc = content::text::Encoding::Utf8;
        match content::text::tags::encode(enc, &t, content::text::Tags::game()) {
            Ok(bytes) => Some(content::read::plain(&bytes, enc)),
            Err(e) => {
                host_sys::log::warn(&format!("mods: content.read: {file}'s {label}: {e}"));
                None
            }
        }
    }
}

fn json_text(t: Option<String>) -> Option<String> {
    t.map(|t| J::String(t).to_string())
}

impl ContentReader for FakeReader {
    fn read(&self, job: &ReadJob) -> Result<Option<String>, (ErrorClass, String)> {
        match job {
            ReadJob::Row { table, key } => {
                let d = self.lock();
                let rows = d
                    .tables
                    .get(table)
                    .ok_or_else(|| (ErrorClass::UnknownName, format!("no table \"{table}\" in this game (RSDB/)")))?;
                Ok(rows.iter().find(|r| r.get("__RowId").and_then(J::as_str) == Some(key)).map(J::to_string))
            }
            ReadJob::Text { language, file, label, tags } => {
                let code = self.code(language.as_deref())?;
                Ok(json_text(self.text_in(&code, file, label, *tags)))
            }
            ReadJob::ActorName { language, actor, tags } => {
                let code = self.code(language.as_deref())?;
                let label = format!("{actor}_Name");
                Ok(json_text(NAME_FILES.iter().find_map(|f| self.text_in(&code, f, &label, *tags))))
            }
            ReadJob::MapName { language, map, tags } => {
                let code = self.code(language.as_deref())?;
                let folder = self.lock().maps.get(map).cloned();
                Ok(json_text(
                    self.text_in(&code, LOCATION_FILE, place_stem(map), *tags)
                        .or_else(|| folder.and_then(|b| self.text_in(&code, LOCATION_FILE, &b, *tags))),
                ))
            }
            ReadJob::Component { actor, name } => {
                Ok(self.lock().components.get(actor).and_then(|c| c.get(name)).map(J::to_string))
            }
            ReadJob::Placements { .. } => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::place_stem;

    #[test]
    fn a_maps_place_label_is_its_name_without_its_tails() {
        assert_eq!(place_stem("SunkenPeak_Adult"), "SunkenPeak");
        assert_eq!(place_stem("CopperFord_Child"), "CopperFord");
        assert_eq!(place_stem("GreatTree_MQ_Child"), "GreatTree_MQ", "_MQ before the age only");
        assert_eq!(place_stem("GreatTree_Child_MQ"), "GreatTree");
        assert_eq!(place_stem("GiantStage"), "GiantStage");
        assert_eq!(place_stem("_Child"), "_Child", "never the whole name");
    }
}
