//! Save profiles (Modding API spec 9.6): every save lives in a profile, and the player's own saves are the profile
//! with no mods, the default: the game's files in the saves' folder (a launcher profile's `saves/`, else the user folder) as they
//! always were, byte for byte what the unmodded game and the emulators read. Nothing of a profile is written there.
//!
//! A mod that changes progression declares `"saves": "separate"`; one that adds flags to the game's own save asks
//! for `save.flags` (in `permissions` or `optionalPermissions`). Each such mod that loads makes the run play in a
//! profile of its own, so the player's own saves are never opened, and a profile with a `save.flags` mod is not
//! vanilla-compatible (its saves are never offered to the default). The profile is the set of those mods, each with
//! the name it chose with `saves.profile(name)` (one per seed or room):
//!
//! ```text
//! <saves>/save/.profiles/names.json                the names the mods chose, by mod id (format 1)
//! <saves>/save/.profiles/<profile>/save/<uid>/      the profile's saves, laid out as the default's
//! <saves>/save/.profiles/<profile>/save-work/       their work copies
//! <saves>/save/.profiles/<profile>/profile.json     its record: its mods and every mod's version it was last played with
//! ```
//!
//! `<profile>` is the mods' ids sorted, `/` as `~`, each with `@` and its chosen name, joined by `+`
//! (`mooki~rando@seed-12`); past [`FOLDER_MAX`] bytes, `p-` and the FNV-1a hash of that. A dotted folder inside the
//! save folder: the sandbox already lets the game write there, and the save tools and the newest-save lookup pass
//! over dotted folders, so the profiles are never taken for a user's saves.
//!
//! The mods' own per-save data (`storage.save`) is never kept in that tree: there is one per-save store,
//! `<saves>/modstore/save/<uid>/slot_NN/`, and a profile's slot NN is its `slot_NN/.profiles/<profile>/` there
//! (`storage::StorageConfig::save_profile`). Data an older Claysong kept in `<saves>/save/.profiles/<profile>/modstore/save/`
//! is moved there once, at the start that plays the profile ([`move_mod_saves`]).
//!
//! The choice is made once, at `game_init` ([`choose`]), from the mods that load, before the game reads a save: the
//! host's `hos_saves_profile` then keeps the run's saves in the profile's folder (and with them the mods' per-save
//! data), or ends the start when it cannot. Removing a profile's mod changes the profile: the old one is not loaded
//! without it (spec 9.6's "refuses to load without it"). `saves.profile(name)` writes `names.json` and applies at the
//! next start.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use strict_json::{Kind, Node, Rules};

use crate::bindings::Permission;
use crate::disk::Disk;
use crate::json;
use crate::manifest::{ModManifest, Saves, Version};

/// The profiles' folder, inside the saves' `save/`.
pub const DIR: &str = ".profiles";
/// The names the mods chose, in [`DIR`].
pub const NAMES_FILE: &str = "names.json";
/// A profile's record, in its folder.
pub const RECORD_FILE: &str = "profile.json";
/// The files' format.
pub const FORMAT: i64 = 1;
/// A name `saves.profile` takes, at most (bytes).
pub const NAME_MAX: usize = 64;
/// A profile's folder name, at most (bytes), before it is hashed.
pub const FOLDER_MAX: usize = 120;
/// `names.json`, at most (bytes): far more than every mod's name.
pub const NAMES_BYTES: usize = 256 * 1024;

/// One mod that loads, as a profile sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileMod {
    /// `owner/name`.
    pub id: String,
    /// Its version.
    pub version: Version,
    /// It declares `"saves": "separate"`.
    pub separate: bool,
    /// It asks for `save.flags`.
    pub save_flags: bool,
}

impl ProfileMod {
    /// A mod from its manifest.
    #[must_use]
    pub fn of(m: &ModManifest) -> Self {
        let asks = |p: Permission| m.asks(p);
        Self {
            id: m.id.clone(),
            version: m.version,
            separate: m.saves == Saves::Separate,
            save_flags: asks(Permission::SaveFlags),
        }
    }

    /// Whether it plays in a profile of its own.
    #[must_use]
    pub fn own_profile(&self) -> bool {
        self.separate || self.save_flags
    }
}

/// The profile a run plays in.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Profile {
    /// The folder's name, `None` for the default (the player's own saves).
    pub folder: Option<String>,
    /// The mods that make it its own, by id, each with the name it chose (`None`: its base profile).
    pub owners: BTreeMap<String, Option<String>>,
    /// No mod of it adds flags to the game's own save.
    pub vanilla_compatible: bool,
}

impl Profile {
    /// The player's own saves.
    #[must_use]
    pub fn default_profile() -> Self {
        Self { folder: None, owners: BTreeMap::new(), vanilla_compatible: true }
    }

    /// Its id as the API says it: `default`, or its folder's name.
    #[must_use]
    pub fn id(&self) -> &str {
        self.folder.as_deref().unwrap_or("default")
    }
}

/// The run's profile and where its files are: what `claysong/storage`'s `saves` reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The saves' folder the run started with (a launcher profile's `saves/`, else the user folder), `None`
    /// when the run has none.
    pub base: Option<PathBuf>,
    /// The profile it plays in.
    pub profile: Profile,
}

impl Default for Run {
    fn default() -> Self {
        Self { base: None, profile: Profile::default_profile() }
    }
}

impl Run {
    /// `<base>/save/.profiles`, where the names and the profiles are.
    #[must_use]
    pub fn dir(&self) -> Option<PathBuf> {
        self.base.as_ref().map(|b| profiles_dir(b))
    }
}

/// `<saves>/save/.profiles`.
#[must_use]
pub fn profiles_dir(saves: &Path) -> PathBuf {
    saves.join("save").join(DIR)
}

/// Whether `name` is one `saves.profile` takes: 1 to [`NAME_MAX`] bytes of ASCII letters, digits, `-`, `_` and `.`,
/// not beginning or ending with `.` (a folder's name on every system). `Err` says why not.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > NAME_MAX {
        return Err(format!("a profile's name is 1 to {NAME_MAX} characters"));
    }
    if !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')) {
        return Err("a profile's name has only a-z, A-Z, 0-9, -, _ and .".into());
    }
    if name.starts_with('.') || name.ends_with('.') {
        return Err("a profile's name does not begin or end with .".into());
    }
    Ok(())
}

fn fnv64(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The profile of the mods that load (`mods`, any order), with the names they chose (`names`, by id; a name that is
/// not one [`check_name`] takes is no name): the default when none plays in a profile of its own.
#[must_use]
pub fn choose(mods: &[ProfileMod], names: &BTreeMap<String, String>) -> Profile {
    let owners: BTreeMap<String, Option<String>> = mods
        .iter()
        .filter(|m| m.own_profile())
        .map(|m| (m.id.clone(), names.get(&m.id).filter(|n| check_name(n).is_ok()).cloned()))
        .collect();
    if owners.is_empty() {
        return Profile::default_profile();
    }
    let mut folder = String::new();
    for (i, (id, name)) in owners.iter().enumerate() {
        if i > 0 {
            folder.push('+');
        }
        folder.extend(id.chars().map(|c| if matches!(c, '/' | '\\' | ':') { '~' } else { c }));
        if let Some(n) = name {
            folder.push('@');
            folder.push_str(n);
        }
    }
    // (too long a folder, or one Windows would trim: its hash)
    if folder.len() > FOLDER_MAX || folder.ends_with(['.', ' ']) {
        folder = format!("p-{:016x}", fnv64(&folder));
    }
    let vanilla_compatible = !mods.iter().any(|m| m.save_flags);
    Profile { folder: Some(folder), owners, vanilla_compatible }
}

/// The names in `names.json`'s text (format 1: `{"format":1,"names":{"owner/name":"seed-12"}}`), by mod id. A file
/// of another shape is no names (the next `saves.profile` writes it anew); a newer format's is no names too, and the
/// caller does not write over it.
#[must_use]
pub fn names_from(text: &str) -> (BTreeMap<String, String>, bool) {
    let mut out = BTreeMap::new();
    let Ok(root) = strict_json::parse(text, Rules::LIST) else { return (out, false) };
    let format = root.get("format").and_then(Node::as_f64);
    if format.is_some_and(|f| f > FORMAT as f64) {
        return (out, true);
    }
    if let Some(Kind::Object(m)) = root.get("names").map(|n| &n.kind) {
        for (id, v) in m {
            if let Some(n) = v.as_str().filter(|n| check_name(n).is_ok()) {
                out.insert(id.clone(), n.to_owned());
            }
        }
    }
    (out, false)
}

/// `names.json`'s text.
#[must_use]
pub fn names_text(names: &BTreeMap<String, String>) -> String {
    let mut t = format!("{{\"format\":{FORMAT},\"names\":{{");
    for (i, (id, n)) in names.iter().enumerate() {
        t.push_str(if i > 0 { ",\n" } else { "\n" });
        json::push_string(&mut t, id);
        t.push(':');
        json::push_string(&mut t, n);
    }
    t.push_str(if names.is_empty() { "}}\n" } else { "\n}}\n" });
    t
}

/// A profile's record: its id, whether it is vanilla-compatible, the mods that make it its own (with their names),
/// and every mod that loads with its version (`mods`, written in id order).
#[must_use]
pub fn record_text(p: &Profile, mods: &[ProfileMod]) -> String {
    let mut t = format!("{{\"format\":{FORMAT},\"profile\":");
    json::push_string(&mut t, p.id());
    let _ = write!(t, ",\"vanillaCompatible\":{},\"owners\":{{", p.vanilla_compatible);
    for (i, (id, name)) in p.owners.iter().enumerate() {
        if i > 0 {
            t.push(',');
        }
        json::push_string(&mut t, id);
        t.push(':');
        match name {
            Some(n) => json::push_string(&mut t, n),
            None => t.push_str("null"),
        }
    }
    t.push_str("},\"mods\":[");
    let mut sorted: Vec<&ProfileMod> = mods.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    for (i, m) in sorted.iter().enumerate() {
        t.push_str(if i > 0 { ",\n" } else { "\n" });
        t.push_str("{\"id\":");
        json::push_string(&mut t, &m.id);
        t.push_str(",\"version\":");
        json::push_string(&mut t, &m.version.to_string());
        t.push('}');
    }
    t.push_str(if sorted.is_empty() { "]}\n" } else { "\n]}\n" });
    t
}

/// The mods and versions a record says it was last played with, by id (empty when it is no record).
#[must_use]
pub fn record_mods(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(root) = strict_json::parse(text, Rules::LIST) else { return out };
    if let Some(Kind::Array(a)) = root.get("mods").map(|n| &n.kind) {
        for m in a {
            if let (Some(id), Some(v)) = (m.get("id").and_then(Node::as_str), m.get("version").and_then(Node::as_str)) {
                out.insert(id.to_owned(), v.to_owned());
            }
        }
    }
    out
}

/// The names the mods chose, read from `<base>/save/.profiles/names.json` (none when it is missing or not one).
#[must_use]
pub fn read_names(disk: &dyn Disk, base: &Path) -> (BTreeMap<String, String>, bool) {
    match disk.read(&profiles_dir(base).join(NAMES_FILE), NAMES_BYTES) {
        Ok(b) => names_from(&String::from_utf8_lossy(&b)),
        Err(_) => (BTreeMap::new(), false),
    }
}

/// What a start's record of its profile changed since the last: a line for the log for each mod added, removed or
/// at another version (empty for a new profile).
#[must_use]
pub fn changes(before: &BTreeMap<String, String>, mods: &[ProfileMod]) -> Vec<String> {
    if before.is_empty() {
        return Vec::new();
    }
    let now: BTreeMap<&str, String> = mods.iter().map(|m| (m.id.as_str(), m.version.to_string())).collect();
    let mut out = Vec::new();
    for (id, v) in &now {
        match before.get(*id) {
            None => out.push(format!("{id} {v} is new to it")),
            Some(old) if old != v => out.push(format!("{id} was {old}, is {v}")),
            Some(_) => {}
        }
    }
    for (id, old) in before {
        if !now.contains_key(id.as_str()) {
            out.push(format!("{id} {old} is not loaded now"));
        }
    }
    out
}

/// The mods' per-save data an older Claysong kept in the profile's own tree (`<saves>/save/.profiles/<profile>/
/// modstore/save/<uid>/slot_NN/<file>`) moved into the one per-save store at `store` (`<store>/save/<uid>/slot_NN/
/// .profiles/<profile>/<file>`), once: each file written there and then deleted where it was; a file the store has
/// already is left where it was, never overwritten; a file that cannot be read or written stays. Emptied folders are
/// taken away. (moved, left because the store has it).
pub fn move_mod_saves(disk: &dyn Disk, saves: &Path, store: &Path, profile: &str) -> (usize, usize) {
    let old = profiles_dir(saves).join(profile).join("modstore");
    let old_save = old.join("save");
    let (mut moved, mut kept) = (0, 0);
    let names = |d: &Path, kind| -> Vec<String> {
        disk.list(d).unwrap_or_default().into_iter().filter(|e| e.kind == kind).filter_map(|e| e.name).collect()
    };
    for uid in names(&old_save, crate::disk::EntryKind::Dir) {
        for slot in names(&old_save.join(&uid), crate::disk::EntryKind::Dir) {
            let from_dir = old_save.join(&uid).join(&slot);
            let to_dir = store.join("save").join(&uid).join(&slot).join(DIR).join(profile);
            for file in names(&from_dir, crate::disk::EntryKind::File) {
                let (from, to) = (from_dir.join(&file), to_dir.join(&file));
                if disk.kind(&to).is_some() {
                    kept += 1;
                    continue;
                }
                let Ok(data) = disk.read(&from, crate::storage::SAVE_QUOTA + 4096) else { continue };
                if disk.make_dirs(&to_dir)
                    && disk.write_atomic(&to, &data)
                    && disk.read(&to, crate::storage::SAVE_QUOTA + 4096).is_ok_and(|d| d == data)
                {
                    disk.remove_file(&from);
                    moved += 1;
                }
            }
            disk.remove_dir(&from_dir);
        }
        disk.remove_dir(&old_save.join(&uid));
    }
    disk.remove_dir(&old_save);
    disk.remove_dir(&old);
    (moved, kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str, separate: bool, save_flags: bool) -> ProfileMod {
        ProfileMod { id: id.into(), version: Version::new(1, 2, 3), separate, save_flags }
    }

    #[test]
    fn no_mod_of_its_own_is_the_players_own_saves() {
        let p = choose(&[m("a/shared", false, false)], &BTreeMap::new());
        assert_eq!(p, Profile::default_profile());
        assert_eq!(p.id(), "default");
        assert!(p.vanilla_compatible);
        assert_eq!(choose(&[], &BTreeMap::new()), Profile::default_profile(), "vanilla: the profile with no mods");
    }

    #[test]
    fn a_separate_mod_plays_in_its_own_profile_one_per_name() {
        let mods = [m("b/shared", false, false), m("mooki/rando", true, false)];
        let p = choose(&mods, &BTreeMap::new());
        assert_eq!(p.folder.as_deref(), Some("mooki~rando"));
        assert!(p.vanilla_compatible, "no save.flags: its saves keep the game's layout");
        let names = BTreeMap::from([("mooki/rando".to_owned(), "seed-12".to_owned())]);
        assert_eq!(choose(&mods, &names).folder.as_deref(), Some("mooki~rando@seed-12"), "one per seed");
        // (a name that is not one is no name)
        let bad = BTreeMap::from([("mooki/rando".to_owned(), "../x".to_owned())]);
        assert_eq!(choose(&mods, &bad).folder.as_deref(), Some("mooki~rando"));
    }

    #[test]
    fn save_flags_make_a_profile_of_its_own_that_is_not_vanilla_compatible() {
        let p = choose(&[m("z/flags", false, true), m("a/sep", true, false)], &BTreeMap::new());
        assert_eq!(p.folder.as_deref(), Some("a~sep+z~flags"), "both, in id order");
        assert!(!p.vanilla_compatible);
        assert_eq!(p.owners.keys().collect::<Vec<_>>(), ["a/sep", "z/flags"]);
        // (without the flags mod, another profile: the one with its flags is never loaded without it)
        assert_eq!(choose(&[m("a/sep", true, false)], &BTreeMap::new()).folder.as_deref(), Some("a~sep"));
    }

    #[test]
    fn a_long_profile_is_hashed() {
        let mods: Vec<ProfileMod> = (0..10).map(|i| m(&format!("owner{i}/a-long-mod-name"), true, false)).collect();
        let p = choose(&mods, &BTreeMap::new());
        let f = p.folder.expect("a profile");
        assert!(f.starts_with("p-") && f.len() == 18, "{f}");
        assert_eq!(choose(&[m("a/b.", true, false)], &BTreeMap::new()).folder.unwrap().len(), 18, "a trailing dot");
    }

    #[test]
    fn names_are_checked() {
        for ok in ["seed-12", "a", "room_3.v2", &"x".repeat(NAME_MAX)] {
            assert_eq!(check_name(ok), Ok(()), "{ok}");
        }
        for bad in ["", ".hidden", "end.", "a/b", "a b", "ü", "con:", &"x".repeat(NAME_MAX + 1)] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_round_trip_and_a_newer_format_is_kept() {
        let names = BTreeMap::from([("a/b".to_owned(), "seed-1".to_owned()), ("c/\"d".to_owned(), "x".to_owned())]);
        let (back, newer) = names_from(&names_text(&names));
        assert_eq!((back, newer), (names, false));
        assert_eq!(names_from(&names_text(&BTreeMap::new())), (BTreeMap::new(), false));
        assert_eq!(names_from("{\"format\":2,\"names\":{\"a/b\":\"x\"}}"), (BTreeMap::new(), true));
        assert_eq!(names_from("not json"), (BTreeMap::new(), false));
        assert_eq!(names_from("{\"format\":1,\"names\":{\"a/b\":\"../up\"}}").0, BTreeMap::new(), "a bad name dropped");
    }

    #[test]
    fn a_record_has_its_mods_and_versions() {
        let mods = [m("z/flags", false, true), m("a/shared", false, false)];
        let p = choose(&mods, &BTreeMap::from([("z/flags".to_owned(), "s".to_owned())]));
        let t = record_text(&p, &mods);
        assert!(
            t.starts_with(
                "{\"format\":1,\"profile\":\"z~flags@s\",\"vanillaCompatible\":false,\"owners\":{\"z/flags\":\"s\"}"
            ),
            "{t}"
        );
        let back = record_mods(&t);
        assert_eq!(back, BTreeMap::from([("a/shared".into(), "1.2.3".into()), ("z/flags".into(), "1.2.3".into())]));
        assert!(changes(&BTreeMap::new(), &mods).is_empty(), "a new profile");
        assert!(changes(&back, &mods).is_empty(), "the same mods");
        let mut newer = mods.to_vec();
        newer[1].version = Version::new(2, 0, 0);
        newer.push(m("n/new", false, false));
        let c = changes(&back, &newer[1..]);
        assert_eq!(c, ["a/shared was 1.2.3, is 2.0.0", "n/new 1.2.3 is new to it", "z/flags 1.2.3 is not loaded now"]);
    }

    #[test]
    fn a_profiles_old_mod_save_data_moves_into_the_one_store_once() {
        use crate::disk::MemDisk;
        let disk = MemDisk::new();
        let old = "/s/save/.profiles/mooki~rando/modstore/save/0001";
        disk.put(format!("{old}/slot_00/mooki~rando.json"), "{\"a\":1}");
        disk.put(format!("{old}/slot_02/mooki~rando.json"), "{\"b\":2}");
        disk.put(format!("{old}/slot_02/other~mod.json"), "old");
        let new = "/s/modstore/save/0001/slot_02/.profiles/mooki~rando/other~mod.json";
        disk.put(new, "new");
        disk.put("/s/save/.profiles/mooki~rando/save/0001/slot_00/progress.sav", "game");
        let (moved, kept) = move_mod_saves(&disk, Path::new("/s"), Path::new("/s/modstore"), "mooki~rando");
        assert_eq!((moved, kept), (2, 1));
        assert_eq!(
            disk.text("/s/modstore/save/0001/slot_00/.profiles/mooki~rando/mooki~rando.json").as_deref(),
            Some("{\"a\":1}")
        );
        assert_eq!(disk.text(new).as_deref(), Some("new"), "never overwritten");
        assert_eq!(disk.text(format!("{old}/slot_02/other~mod.json")).as_deref(), Some("old"), "left where it was");
        assert!(disk.get(format!("{old}/slot_00/mooki~rando.json")).is_none(), "moved, not copied");
        assert_eq!(
            disk.text("/s/save/.profiles/mooki~rando/save/0001/slot_00/progress.sav").as_deref(),
            Some("game"),
            "game saves stay"
        );
        // (once: nothing left to move)
        assert_eq!(move_mod_saves(&disk, Path::new("/s"), Path::new("/s/modstore"), "mooki~rando"), (0, 1));
    }
}
