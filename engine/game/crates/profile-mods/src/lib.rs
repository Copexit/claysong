//! The Mod API's part of a launcher profile, over `launcher-profile` (builder/crates/launcher-profile, #2286's: the
//! folder, `profile.json` read and written keeping every key it does not know, its settings and saves). That crate
//! keeps `"mods"` as a key it does not read; this one reads and writes it, and adds the profile's trust file and mods
//! folder (docs/dev/reference/profiles.md's "Mods" section):
//!
//! ```text
//! <profile>/
//!   profile.json         ... and "mods": its mods in their order with their switches ([`ModEntry`])
//!   trust.json           the code the player accepted and the unsafe permissions granted (the game's only trust
//!                        file, api::loader::trust's)
//!   mods/                its manual mods, each "mods/<name>" in "mods" (the game reads them, never writes them)
//!   saves/modstore/      the mods' per-save data (host/save_dir.h makes it with save/ and save-work/)
//! ```
//!
//! What is here: [`ProfileMods`], `"mods"` on a [`Profile`], and [`parse`]/[`read`], a profile whose `"mods"` must
//! be of the format; [`trust`], [`mods`], [`read_trust`]; and [`stamp`], the profile's mods and trust as `mods-stamp`
//! stamps them, which the builder's play names the profile's build by (build_driver::play::mods_stamp). The game
//! reads the profile `LONGSHOT_PROFILE` names directly (api::loader): no switch stands for its parts.

pub use launcher_profile::{Error, FILE, Layout, Profile, SAVES, SETTINGS, SWITCH};

use launcher_profile::RawValue;
use serde::de::{Deserializer, MapAccess, Visitor};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The trust file, the only one the game reads (api::loader::trust's).
pub const TRUST: &str = "trust.json";
/// The mods' folder.
pub const MODS: &str = "mods";

/// The profile's `trust.json`.
#[must_use]
pub fn trust(layout: &Layout) -> PathBuf {
    layout.dir().join(TRUST)
}

/// The profile's `mods/`.
#[must_use]
pub fn mods(layout: &Layout) -> PathBuf {
    layout.dir().join(MODS)
}

/// One entry of `"mods"`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModEntry {
    /// The mod's id (`"owner/name"`, or `"local/<its folder>"` for a mod without a manifest).
    pub id: String,
    /// Its switch (none in the file: on).
    pub on: bool,
    /// Its other keys, (key, the value's JSON text as written), in the file's order (the loader's `"granted"`,
    /// `"version"`).
    pub extra: Vec<(String, String)>,
}

impl ModEntry {
    /// A new entry with nothing else.
    #[must_use]
    pub fn new(id: impl Into<String>, on: bool) -> ModEntry {
        ModEntry { id: id.into(), on, extra: Vec::new() }
    }
}

/// `"mods"` on a launcher profile.
pub trait ProfileMods {
    /// `"mods"`, in order (none, or not of the format: an empty list; [`ProfileMods::check_mods`] says which).
    fn mods(&self) -> Vec<ModEntry>;
    /// `"mods"` set, in its place (after the others when the file had none).
    fn set_mods(&mut self, mods: &[ModEntry]);
    /// Whether `"mods"` is of the format: an array of objects, each with one `"id"` that is a string and at most one
    /// `"on"` that is `true` or `false` (none: on). No `"mods"` is.
    ///
    /// # Errors
    /// [`Error::Shape`] saying what is wrong.
    fn check_mods(&self) -> Result<(), Error>;
}

impl ProfileMods for Profile {
    fn mods(&self) -> Vec<ModEntry> {
        self.raw("mods").and_then(|m| parse_mods(m).ok()).unwrap_or_default()
    }

    fn set_mods(&mut self, mods: &[ModEntry]) {
        // (mods_text's text is JSON by construction)
        self.put("mods", RawValue::from_string(mods_text(mods)).unwrap_or_default());
    }

    fn check_mods(&self) -> Result<(), Error> {
        self.raw("mods").map_or(Ok(()), |m| parse_mods(m).map(|_| ()))
    }
}

/// `text` as a profile whose `"mods"` is of the format ([`Profile::parse`], then [`ProfileMods::check_mods`]).
///
/// # Errors
/// As [`Profile::parse`], or a `"mods"` not of the format.
pub fn parse(text: &str) -> Result<Profile, Error> {
    let p = Profile::parse(text)?;
    p.check_mods()?;
    Ok(p)
}

/// The profile at `path` whose `"mods"` is of the format ([`Profile::read`], then [`ProfileMods::check_mods`]).
///
/// # Errors
/// As [`Profile::read`], or a `"mods"` not of the format.
pub fn read(path: &Path) -> Result<Profile, Error> {
    let p = Profile::read(path)?;
    p.check_mods()?;
    Ok(p)
}

/// An object's members in order, each value as written.
struct Members(Vec<(String, Box<RawValue>)>);

impl<'de> serde::Deserialize<'de> for Members {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Members;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members, A::Error> {
                let mut out = Vec::new();
                while let Some(entry) = map.next_entry::<String, Box<RawValue>>()? {
                    out.push(entry);
                }
                Ok(Members(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// `"mods"`'s entries, or why they are not of the format.
fn parse_mods(value: &RawValue) -> Result<Vec<ModEntry>, Error> {
    let entries: Vec<&RawValue> =
        serde_json::from_str(value.get()).map_err(|_| Error::Shape("\"mods\" is not an array".into()))?;
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let Members(fields) =
            serde_json::from_str(e.get()).map_err(|_| Error::Shape("an entry of \"mods\" is not an object".into()))?;
        let mut m = ModEntry::new(String::new(), true);
        let mut id = None;
        for (i, (k, v)) in fields.iter().enumerate() {
            if fields[..i].iter().any(|(o, _)| o == k) {
                return Err(Error::Shape(format!("an entry of \"mods\" has {k:?} twice")));
            }
            match k.as_str() {
                "id" => {
                    id = Some(
                        serde_json::from_str::<String>(v.get())
                            .map_err(|_| Error::Shape("a mod's \"id\" is not a string".into()))?,
                    );
                }
                "on" => {
                    m.on = serde_json::from_str::<bool>(v.get())
                        .map_err(|_| Error::Shape("a mod's \"on\" is not true or false".into()))?;
                }
                _ => m.extra.push((k.clone(), v.get().to_owned())),
            }
        }
        m.id = id.ok_or_else(|| Error::Shape("an entry of \"mods\" has no \"id\"".into()))?;
        out.push(m);
    }
    Ok(out)
}

/// The JSON text of a string.
fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// The text of `"mods"`: an entry a line.
fn mods_text(mods: &[ModEntry]) -> String {
    if mods.is_empty() {
        return "[]".into();
    }
    let mut t = String::from("[\n");
    for (i, m) in mods.iter().enumerate() {
        t.push_str("    { \"id\": ");
        t.push_str(&json_string(&m.id));
        t.push_str(if m.on { ", \"on\": true" } else { ", \"on\": false" });
        for (k, v) in &m.extra {
            t.push_str(", ");
            t.push_str(&json_string(k));
            t.push_str(": ");
            t.push_str(v);
        }
        t.push_str(if i + 1 < mods.len() { " },\n" } else { " }\n" });
    }
    t.push_str("  ]");
    t
}

/// The most bytes of a trust file read (the game's list limit).
const TRUST_MAX: u64 = 1 << 20;

/// Each mod's accepted code hash in the trust file at `path` (`{"mods": [{"id": ..., "from": ..., "accepted":
/// "sha256:..."}]}`), as (id, from, hash): none when there is no file. An entry without a `"from"` is left out: it
/// counts for nothing (`code_mods::FROM`); the caller compares the `"from"` with the copy it found.
///
/// # Errors
/// A file that is there and is not such a list.
pub fn read_trust(path: &Path) -> Result<Vec<(String, String, String)>, Error> {
    let f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::Io(e.to_string())),
    };
    let mut bytes = Vec::new();
    f.take(TRUST_MAX).read_to_end(&mut bytes).map_err(|e| Error::Io(e.to_string()))?;
    if bytes.len() as u64 >= TRUST_MAX {
        return Err(Error::TooLarge);
    }
    let text = String::from_utf8(bytes).map_err(|_| Error::Json("it is not UTF-8".into()))?;
    let doc: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| Error::Json(e.to_string()))?;
    let mods = doc
        .get("mods")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| Error::Shape("no \"mods\" array".into()))?;
    Ok(mods
        .iter()
        .filter_map(|m| {
            let s = |k: &str| m.get(k).and_then(serde_json::Value::as_str).map(str::to_owned);
            Some((s("id")?, s("from")?, s("accepted")?))
        })
        .collect())
}

/// The stamp of the mods of the profile at `layout`: `found` (the mods with code in its `mods/`, found by the caller,
/// as `mods-stamp` takes them) with the order and switches of its `profile.json` and the acceptances of its trust
/// file (each manifest mod's `accepted` is the trust file's entry's whose `"from"` is the mod's in `from`, (id,
/// from) each, whatever `found` said), and the build's switch table `switches`. Only the mods and the trust: the builder adds the game input and the upscalers to its own key. A
/// `profile.json` or a trust file that is there and cannot be read takes no manifest mod's code, as the game does.
#[must_use]
pub fn stamp(
    layout: &Layout,
    found: &[mods_stamp::Found],
    from: &[(String, String)],
    switches: &[String],
) -> mods_stamp::Stamp {
    let (list, list_bad) = match read(&layout.file()) {
        Ok(p) => (p.mods().into_iter().map(|m| (m.id, m.on)).collect(), false),
        Err(Error::Missing) => (Vec::new(), false),
        Err(_) => (Vec::new(), true),
    };
    let (accepted, trust_bad) = match read_trust(&trust(layout)) {
        Ok(a) => (a, false),
        Err(_) => (Vec::new(), true),
    };
    let found: Vec<mods_stamp::Found> = found
        .iter()
        .cloned()
        .map(|mut f| {
            if f.manifest {
                let mine = from.iter().find(|(id, _)| *id == f.id).map(|(_, m)| m);
                // (the first entry of the id counts, and only when it is of this copy)
                f.accepted = accepted
                    .iter()
                    .find(|(id, _, _)| *id == f.id)
                    .filter(|(_, m, _)| Some(m) == mine)
                    .map(|(_, _, h)| h.clone());
            }
            f
        })
        .collect();
    mods_stamp::stamp(&found, mods_stamp::Choices { list: &list, switches, broken: list_bad || trust_bad })
}

#[cfg(test)]
mod tests;
