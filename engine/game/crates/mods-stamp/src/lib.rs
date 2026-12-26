//! The mods a game was built with: the stamp the builder writes into the game folder's build record (`"mods"`), and
//! the comparison that says whether the build still matches the player's mods.
//!
//! One code for both sides: the builder (`game_files::code_mods::stamp`) and the game (`api::loader`'s
//! `Loader::mods_stamp`) each find the mods their own way and hand this crate the same facts ([`Found`], the list's
//! order and switches, the build's switch table); [`stamp`] makes the canonical list and its hashes from them, and
//! [`compare`] says what changed. Nothing here reads a file.
//!
//! The builder writes the stamp into the game folder's build record when it builds, and before it starts the game
//! compares the mods now (`game_files::code_mods::current_stamp`) with it: anything [`compare`] returns needs an update
//! first.
//!
//! What a build takes of a mod's code, and so what the list holds:
//!
//! - a manifest mod's own hook sites (`sites.toml`): whether it is on or off (a site nobody listens to costs one byte
//!   load), so switching it needs no build;
//! - its ExeFS patches (`exefs/*.ips`, `*.pchtxt`, under the permission `exefs`), and those of a mod of the emulators'
//!   layout: when it is on, or whatever its switch when the build made it a switch (`exefs_switch.txt`: the game sets
//!   it at its start);
//! - its code modules (`exefs/subsdk0` .. `subsdk9`): when it is on.
//!
//! A manifest mod's code is taken only when the player accepted it as it is now (its hash in the trust file), unless
//! it is observe-only ([`observe_only`]: its sites hook only the game's own, as events, and it asks for no more than
//! `hooks.observe`), which asks for no acceptance; a mod of the emulators' layout asks nothing.

mod sha;

pub use sha::{hex, sha256, tree_hash, tree_hash_of_digests};

use serde::{Deserialize, Serialize};

/// The stamp's format.
pub const VERSION: u32 = 1;

/// The first line of the text the list's hash is over.
const LIST_HEAD: &str = "claysong mods stamp 1\n";

/// A part of a mod's code that a build takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// ExeFS patch files.
    Patches,
    /// Its own hook sites.
    Sites,
    /// Code modules.
    Subsdk,
}

impl Part {
    /// Its name in the stamp.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Part::Patches => "patches",
            Part::Sites => "sites",
            Part::Subsdk => "subsdk",
        }
    }

    /// The part a code file is (`sites.toml`, `exefs/<name>.ips|.pchtxt`, `exefs/subsdk<n>`), by its name from the
    /// mod's folder; `None` for any other.
    #[must_use]
    pub fn of_file(name: &str) -> Option<Part> {
        if name == "sites.toml" {
            return Some(Part::Sites);
        }
        let file = name.strip_prefix("exefs/")?;
        let l = file.to_ascii_lowercase();
        if (l.len() > 4 && l.ends_with(".ips")) || (l.len() > 7 && l.ends_with(".pchtxt")) {
            Some(Part::Patches)
        } else if file.len() == 7 && file.starts_with("subsdk") && file.as_bytes()[6].is_ascii_digit() {
            Some(Part::Subsdk)
        } else {
            None
        }
    }
}

/// A mod with code, as one side found it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Its id: a manifest's, or `local/` and its folder from the mods folder for one of the emulators' layout.
    pub id: String,
    /// A manifest mod (its code needs the player's acceptance).
    pub manifest: bool,
    /// Its code files, names from its folder (`sites.toml`, `exefs/...`): what its hash is over.
    pub files: Vec<String>,
    /// The hash of those files (`sha256:` and hex, the one an acceptance keeps), `None` when they cannot be read.
    pub code_hash: Option<String>,
    /// The hash the trust file keeps as accepted for it (a manifest mod's), if any.
    pub accepted: Option<String>,
    /// A manifest mod whose code needs no acceptance ([`observe_only`] of its files and permissions).
    pub observe_only: bool,
}

/// The hooks permission an observe-only mod holds, and the two above it that make a mod's code need acceptance.
const OBSERVE: &str = "hooks.observe";
const ABOVE_OBSERVE: [&str; 2] = ["hooks.change", "hooks.unsafe"];

/// Whether a manifest mod with code files `files` (names from its folder) and the permissions `permissions` is
/// observe-only, its code taken with no acceptance (and so never asked again when it changes): its code is its
/// `sites.toml` alone (no ExeFS patch, no code module, no `exefs` permission), and it asks for `hooks.observe` and
/// neither `hooks.change` nor `hooks.unsafe`. Its sites can then only hook the game's own sites by name (the build
/// leaves out a table with a site of the mod's own without `hooks.unsafe`), and the game lets it listen only to
/// events, their arguments captured (a filter needs `hooks.change`; a field or string capture `hooks.unsafe`): it
/// sees the game, never changes its code. The builder and the game both ask this.
#[must_use]
pub fn observe_only(files: &[String], permissions: &[String]) -> bool {
    let holds = |p: &str| permissions.iter().any(|q| q == p);
    matches!(files, [only] if only == "sites.toml")
        && holds(OBSERVE)
        && !ABOVE_OBSERVE.iter().any(|p| holds(p))
        && !holds("exefs")
}

/// What the build takes of the mods, and what the list's order and switches are.
#[derive(Clone, Copy, Debug)]
pub struct Choices<'a> {
    /// `profile.json`'s (id, on), in its order (an id twice: its first entry counts).
    pub list: &'a [(String, bool)],
    /// The build's switches (`exefs_switch.txt`'s mods: a manifest mod's id, an emulator mod's folder without
    /// `local/`).
    pub switches: &'a [String],
    /// The list or the trust file cannot be read: no manifest mod's code is taken.
    pub broken: bool,
}

/// One mod in the stamp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its id.
    pub id: String,
    /// Its code's hash.
    pub code_hash: String,
    /// What of its code the build takes, sorted.
    pub parts: Vec<Part>,
}

impl Entry {
    /// Whether its place among the others matters to the build: patches and code modules are applied in order (a
    /// later one wins a byte); a mod's own sites are each placed on their own.
    #[must_use]
    pub fn ordered(&self) -> bool {
        self.parts.iter().any(|p| matches!(p, Part::Patches | Part::Subsdk))
    }
}

/// The mods a build took: the record's `"mods"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    /// [`VERSION`].
    pub v: u32,
    /// The SHA-256 (hex) of the canonical list ([`list_text`]).
    pub hash: String,
    /// The mods, in the build's order.
    pub mods: Vec<Entry>,
    /// The SHA-256 (hex) of the accepted set the build relied on ([`trust_text`]).
    pub trust: String,
}

/// The canonical text of a list: [`LIST_HEAD`], then a line a mod, `<id>\t<code hash>\t<parts, comma between>`.
#[must_use]
pub fn list_text(mods: &[Entry]) -> String {
    let mut t = String::from(LIST_HEAD);
    for e in mods {
        let parts: Vec<&str> = e.parts.iter().map(|p| p.name()).collect();
        t.push_str(&format!("{}\t{}\t{}\n", e.id, e.code_hash, parts.join(",")));
    }
    t
}

/// The canonical text of the accepted set: a line a manifest mod taken, `<id>\t<accepted hash>`, sorted by id.
#[must_use]
pub fn trust_text(accepted: &[(String, String)]) -> String {
    let mut a: Vec<&(String, String)> = accepted.iter().collect();
    a.sort();
    a.iter().map(|(id, h)| format!("{id}\t{h}\n")).collect()
}

/// A mod's place: its first entry in the list, else after the list, by its id in lower case (the Mods tab's order).
fn place(list: &[(String, bool)], id: &str) -> (usize, String, String) {
    let at = list.iter().position(|(i, _)| i == id).unwrap_or(list.len());
    (at, id.to_ascii_lowercase(), id.to_owned())
}

/// The stamp of the mods `found` under `choices`: each mod whose code the build takes ([`Found`]: accepted, or no
/// acceptance needed: observe-only, or a mod of the emulators' layout), with the parts it takes, in the list's order (the mods it does not name after, by id in lower
/// case), and the hashes of the list and of the accepted set.
#[must_use]
pub fn stamp(found: &[Found], choices: Choices<'_>) -> Stamp {
    let mut found: Vec<&Found> = found.iter().collect();
    found.sort_by_cached_key(|f| place(choices.list, &f.id));
    found.dedup_by(|a, b| a.id == b.id);
    let mut mods = Vec::new();
    let mut accepted = Vec::new();
    for f in found {
        let Some(hash) = &f.code_hash else { continue };
        if f.manifest && (choices.broken || (!f.observe_only && f.accepted.as_ref() != Some(hash))) {
            continue;
        }
        let on = choices.list.iter().find(|(i, _)| *i == f.id).is_none_or(|(_, on)| *on);
        let name = if f.manifest { f.id.as_str() } else { f.id.strip_prefix("local/").unwrap_or(&f.id) };
        let switch = choices.switches.iter().any(|s| s == name);
        let mut parts: Vec<Part> = f
            .files
            .iter()
            .filter_map(|n| Part::of_file(n))
            .filter(|p| match p {
                Part::Sites => f.manifest,
                Part::Patches => on || switch,
                Part::Subsdk => on,
            })
            .collect();
        parts.sort();
        parts.dedup();
        if parts.is_empty() {
            continue;
        }
        if f.manifest && !f.observe_only {
            accepted.push((f.id.clone(), hash.clone()));
        }
        mods.push(Entry { id: f.id.clone(), code_hash: hash.clone(), parts });
    }
    Stamp {
        v: VERSION,
        hash: hex(&sha256(list_text(&mods).as_bytes())),
        trust: hex(&sha256(trust_text(&accepted).as_bytes())),
        mods,
    }
}

/// The mods of a build's switch table (`exefs_switch.txt`: a line `switch\t<n>\t<mod>` each), in its order.
#[must_use]
pub fn switch_mods(table: &str) -> Vec<String> {
    table
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            (f.next() == Some("switch")).then(|| f.nth(1)).flatten().filter(|m| !m.is_empty()).map(str::to_owned)
        })
        .collect()
}

/// A change since the build that needs another build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// A mod whose code the build would take now and did not.
    Added(String),
    /// A mod whose code the build took and would not now (gone, switched off, no longer accepted).
    Removed(String),
    /// Its code, or what of it is taken, is not the build's.
    Changed(String),
    /// Its place among the mods whose order matters moved.
    Reordered(String),
    /// The accepted set is not the build's, and no mod above says why.
    Trust,
}

impl Change {
    /// The mod it names, if one.
    #[must_use]
    pub fn id(&self) -> Option<&str> {
        match self {
            Change::Added(i) | Change::Removed(i) | Change::Changed(i) | Change::Reordered(i) => Some(i),
            Change::Trust => None,
        }
    }
}

/// What changed from `built` (the record's) to `now` that needs a build: nothing when the game matches. A mod switched
/// that the build takes either way (its own sites, a switch's patches), or mods whose order does not matter moved, is
/// no change.
#[must_use]
pub fn compare(built: &Stamp, now: &Stamp) -> Vec<Change> {
    if built.hash == now.hash && built.trust == now.trust {
        return Vec::new();
    }
    let find = |s: &Stamp, id: &str| s.mods.iter().find(|e| e.id == id).cloned();
    let mut out = Vec::new();
    for e in &now.mods {
        match find(built, &e.id) {
            None => out.push(Change::Added(e.id.clone())),
            Some(b) if b != *e => out.push(Change::Changed(e.id.clone())),
            Some(_) => {}
        }
    }
    out.extend(built.mods.iter().filter(|e| find(now, &e.id).is_none()).map(|e| Change::Removed(e.id.clone())));
    // (the order of the mods both have, among those whose order matters)
    let common = |a: &Stamp, b: &Stamp| -> Vec<String> {
        a.mods
            .iter()
            .filter(|e| e.ordered() && find(b, &e.id).is_some_and(|o| o.ordered()))
            .map(|e| e.id.clone())
            .collect()
    };
    let (was, is) = (common(built, now), common(now, built));
    out.extend(was.iter().zip(&is).filter(|(w, i)| w != i).map(|(_, i)| Change::Reordered(i.clone())));
    if out.is_empty() && built.trust != now.trust {
        out.push(Change::Trust);
    }
    out
}

#[cfg(test)]
mod tests;
