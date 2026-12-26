//! System mods (`docs/modding/system-mods.md`): the mods that ship with Claysong, loaded before the player's,
//! under the ids `"system/<name>"`. They hold what no mod the player installs can: no permission prompt, and the
//! system-only permissions (`mods.inspect`, `mods.control`, `ipc`).
//!
//! Two kinds, both through the API alone:
//!
//! - **native**: a Rust crate implementing [`Mod`](crate::mods::Mod), registered at compile time (the registry of
//!   [`NativeMod`](crate::mods::NativeMod)s the loader is given, made from `game/mods/*`). Trusted by being in the
//!   binary.
//! - **script**: a folder of `game/mods/<name>/` (TypeScript and its `mod.toml`), its shipped files embedded in the
//!   program by the build ([`built::SYSTEM_FILES`]) and read through [`crate::system_disk::SystemDisk`] at
//!   `<game>/system_mods/<name>/`, a folder that is in no disk: nothing the game folder holds is read for them, so no
//!   file stands in for them and nothing is hashed at a start. Trust is being in the binary, as a native mod's. Their
//!   TypeScript is compiled by the build too ([`precompiled`]): the game loads its JavaScript, with no compile at a
//!   start (a player's mod's TypeScript is compiled as it loads, as before).
//!
//! With no mod of the player's and no system mod that loads without one (`always`), nothing here reads a file.
//! `HOS_SYSTEM_MODS_OFF` names system mods not looked at this run (`*`: none).
//!
//! `HOS_SYSTEM_MODS_DIR=<dir>` (development only, environment only: `claysong_env.txt` takes no `_DIR` switch) reads
//! the script system mods from `<dir>/<name>/` (a checkout's `game/mods`) instead of the embedded copies: their sources
//! as they are (the table still says which names are system mods), and reloaded
//! by hot reload as a folder mod is ([`crate::watch`]). Native mods are compiled in and not changed by it.

/// The build's table of its system mods' folders (`SYSTEM_MODS`, `SYSTEM_IPC`), made by `build.rs` from `game/mods`
/// with the schema crate.
#[allow(missing_docs, clippy::all, clippy::pedantic)]
pub mod built {
    include!(concat!(env!("OUT_DIR"), "/system_mods.rs"));
}

/// The script system mods' TypeScript compiled by the build (build.rs: the game's own compile, `ts_transform`).
#[allow(missing_docs, clippy::all, clippy::pedantic)]
pub mod built_js {
    include!(concat!(env!("OUT_DIR"), "/system_js.rs"));
}

/// The JavaScript and source map the build compiled for a system mod's module `rel` (`src/main.ts`) of source `src`,
/// when `src` is one of the embedded files at that path: the game loads it as it would a mod's JavaScript, with no
/// compile at the start. `None` for any other source (a live one of `HOS_SYSTEM_MODS_DIR` changed since the build):
/// that one is compiled as it loads.
#[must_use]
pub fn precompiled(rel: &str, src: &str) -> Option<(&'static str, &'static str)> {
    built_js::SYSTEM_JS
        .iter()
        .find(|(k, j, _, _)| {
            built::SYSTEM_FILES.get(*k).and_then(|f| f.get(*j)).is_some_and(|(r, b)| *r == rel && *b == src.as_bytes())
        })
        .map(|(_, _, code, map)| (*code, *map))
}

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use crate::disk::{Disk, EntryKind};

/// One script system mod of the build, as the schema crate generates its entry from `game/mods/<name>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemEntry {
    /// Its folder's name: its id is `"system/<name>"`, installed as `<game>/system_mods/<name>`.
    pub name: Cow<'static, str>,
    /// Its shipped files' tree hash (`mods_stamp::tree_hash`), 64 lower-case hex digits: their version, made at build
    /// time.
    pub sha256: Cow<'static, str>,
    /// On unless the player switched it off (its manifest's default).
    pub on: bool,
    /// Loads with no mod of the player's too (`"enabled": "always"`); else only beside one.
    pub always: bool,
    /// The player cannot switch it off.
    pub required: bool,
}

/// The build's table of script system mods, and the local endpoints they declare (the only ones the network engine
/// opens, whoever asks).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SystemTable {
    /// Each script system mod.
    pub mods: Cow<'static, [SystemEntry]>,
    /// Every `"ipc"` pattern the system mods declare.
    pub ipc: Cow<'static, [Cow<'static, str>]>,
}

/// The build's table of its script system mods, from [`built`]: what the loader is given (the game's, and the tools'
/// reading of what the game will do).
#[must_use]
pub fn table() -> SystemTable {
    use built::{SYSTEM_ALWAYS, SYSTEM_IPC, SYSTEM_MODS, SYSTEM_ON, SYSTEM_REQUIRED};
    let mods: Vec<SystemEntry> = SYSTEM_MODS
        .iter()
        .map(|m| SystemEntry {
            name: m.name.into(),
            sha256: m.sha256.into(),
            on: m.flags & SYSTEM_ON != 0,
            always: m.flags & SYSTEM_ALWAYS != 0,
            required: m.flags & SYSTEM_REQUIRED != 0,
        })
        .collect();
    SystemTable { mods: mods.into(), ipc: SYSTEM_IPC.iter().map(|&p| p.into()).collect::<Vec<_>>().into() }
}

/// A built-in Rust mod's manifest from its embedded `mod.toml` ([`built::NATIVE_MANIFESTS`]): the reader's
/// ([`crate::manifest::native::parse`]); one it refuses (the game's build fails on it) is an empty manifest of its id,
/// which [`native_ok`] leaves out.
#[must_use]
pub fn native_manifest(name: &str, json: &str) -> crate::mods::Manifest {
    crate::manifest::native::parse(json).map_or_else(
        |_| crate::mods::Manifest {
            id: format!("system/{name}").into(),
            name: name.to_owned().into(),
            version: "0.0.0".into(),
            permissions: (&[][..]).into(),
            sites: (&[][..]).into(),
            settings: Vec::new().into(),
            enabled: crate::mods::Enabled::WithMods,
            required: false,
        },
        |n| n.manifest,
    )
}

/// Each built-in Rust mod whose `mod.toml` the reader takes: its folder's name, its `mod.toml` and that parsed.
pub fn native_ok()
-> impl Iterator<Item = (&'static str, &'static str, &'static std::sync::LazyLock<crate::mods::Manifest>)> {
    built::NATIVE_JSON
        .iter()
        .zip(built::NATIVE_MANIFESTS.iter())
        .filter(|((_, json), _)| crate::manifest::native::parse(json).is_ok())
        .map(|(&(name, json), parsed)| (name, json, parsed))
}

impl SystemTable {
    /// The entry of `name`.
    #[must_use]
    pub fn entry(&self, name: &str) -> Option<&SystemEntry> {
        self.mods.iter().find(|e| e.name == name)
    }
}

/// Whether system mod `name` is switched off for this run: `HOS_SYSTEM_MODS_OFF` names it (or is `*`).
#[must_use]
pub fn switched_off(entry: &SystemEntry, switch: &dyn Fn(&str) -> Option<String>) -> bool {
    let Some(v) = switch("HOS_SYSTEM_MODS_OFF") else { return false };
    v.split([',', ' ']).filter(|p| !p.is_empty()).any(|p| p == "*" || p == entry.name)
}

/// One script system mod the scan looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scanned {
    /// Its id, `"system/<name>"`.
    pub id: String,
    /// Its folder.
    pub folder: PathBuf,
    /// Its table entry.
    pub entry: SystemEntry,
}

/// The switch that reads the script system mods from a folder of sources (a checkout's `game/mods`).
pub const DIR_SWITCH: &str = "HOS_SYSTEM_MODS_DIR";

/// The folder `HOS_SYSTEM_MODS_DIR` names (set and not empty), else `None`: the embedded copies.
#[must_use]
pub fn source_dir(switch: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    switch(DIR_SWITCH).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The folder the embedded script system mods are read at ([`crate::system_disk`]), in no disk.
#[must_use]
pub fn embedded_dir(game_dir: &Path) -> PathBuf {
    game_dir.join("system_mods")
}

/// What a scan of the script system mods found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scan {
    /// The table's mods looked at this start that are installed, in the table's order.
    pub found: Vec<Scanned>,
    /// The table's mods looked at and missing (their folder is not there).
    pub missing: Vec<String>,
    /// Read from `HOS_SYSTEM_MODS_DIR`'s folder of sources ([`source_dir`]).
    pub dev: bool,
}

/// The script system mods of this start: with a mod of the player's (`player_mods`), every one of the table's; with
/// none (or Safe start's `always_only`), the ones that load without (`always`). Nothing is read when none is.
#[must_use]
pub fn scan(
    disk: &dyn Disk,
    table: &SystemTable,
    game_dir: &Path,
    player_mods: bool,
    always_only: bool,
    switch: &dyn Fn(&str) -> Option<String>,
) -> Scan {
    let looked = |e: &SystemEntry| !switched_off(e, switch) && (player_mods || e.always) && (!always_only || e.always);
    let mut out = Scan::default();
    if !table.mods.iter().any(looked) {
        return out; // (a game with no mods of the player's: nothing is read)
    }
    let dev = source_dir(switch);
    out.dev = dev.is_some();
    let base = dev.unwrap_or_else(|| embedded_dir(game_dir));
    for e in table.mods.iter().filter(|&e| looked(e)) {
        let folder = base.join(e.name.as_ref());
        if disk.kind(&folder) != Some(EntryKind::Dir) {
            out.missing.push(e.name.to_string());
            continue;
        }
        out.found.push(Scanned { id: format!("system/{}", e.name), folder, entry: e.clone() });
    }
    out
}

/// SHA-256 and lower-case hex, shared with the builder through `mods-stamp` (the mods' stamp hashes with them).
pub use mods_stamp::{hex, sha256};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::MemDisk;

    /// Every embedded TypeScript module has the build's JavaScript, the very output of the game's compile of it.
    #[test]
    fn the_build_compiled_each_embedded_module_as_the_game_would() {
        let mut n = 0;
        for (k, files) in built::SYSTEM_FILES.iter().enumerate() {
            for (rel, bytes) in files.iter() {
                let ts = rel.ends_with(".ts") || rel.ends_with(".tsx") || rel.ends_with(".mts");
                if !ts || rel.ends_with(".d.ts") || rel.ends_with(".d.mts") {
                    continue;
                }
                let name = built::SYSTEM_MODS[k].name;
                let src = std::str::from_utf8(bytes).expect("a module is UTF-8");
                let (code, map) =
                    precompiled(rel, src).unwrap_or_else(|| panic!("{name}/{rel}: not compiled by the build"));
                let now = ts_transform::transform_caught(src, rel, rel.ends_with(".tsx")).expect("it compiles");
                assert_eq!((now.0.as_str(), now.1.as_str()), (code, map), "{name}/{rel}");
                n += 1;
            }
        }
        assert!(n >= 10, "the system mods' modules: {n}");
        assert_eq!(precompiled("src/main.ts", "export {};\n"), None, "another source is compiled as it loads");
    }

    /// The embedded files are the schema crate's shipped files of each folder, and hash to the table's entry.
    #[test]
    fn the_embedded_files_are_the_shipped_ones_and_hash_to_the_table() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let folders = schema::system_mods::folders(&root).unwrap();
        for (m, files) in built::SYSTEM_MODS.iter().zip(built::SYSTEM_FILES.iter()) {
            let f = folders.iter().find(|f| f.name == m.name).expect("a folder of the table's");
            let shipped = schema::system_mods::shipped(f).unwrap();
            let rels: Vec<&str> = shipped.iter().map(|(r, _)| r.as_str()).collect();
            assert_eq!(files.iter().map(|(r, _)| *r).collect::<Vec<_>>(), rels, "{}", m.name);
            assert_eq!(mods_stamp::tree_hash(files.iter().copied()), m.sha256, "{}", m.name);
        }
    }

    #[test]
    fn sha256_vectors() {
        assert_eq!(hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let long = vec![b'a'; 1000];
        assert_eq!(hex(&sha256(&long)), "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3");
    }

    fn table(sha: String) -> SystemTable {
        SystemTable {
            mods: vec![SystemEntry {
                name: "inspector".into(),
                sha256: sha.into(),
                on: true,
                always: false,
                required: false,
            }]
            .into(),
            ipc: Vec::new().into(),
        }
    }

    #[test]
    fn the_scan_reads_the_embedded_folder_and_the_switches() {
        let d = MemDisk::new();
        d.put("/g/system_mods/inspector/mod.toml", "api = \"0.1\"\n");
        let t = table("0".repeat(64));
        let none = |_: &str| None;
        let s = scan(&d, &t, Path::new("/g"), true, false, &none);
        assert_eq!(s.found.len(), 1);
        assert_eq!(s.found[0].folder, embedded_dir(Path::new("/g")).join("inspector"));
        assert!(scan(&d, &t, Path::new("/g"), false, false, &none).found.is_empty(), "with-mods: not without one");
        let off = |k: &str| (k == "HOS_SYSTEM_MODS_OFF").then(|| "discord,inspector".to_owned());
        assert!(scan(&d, &t, Path::new("/g"), true, false, &off).found.is_empty(), "HOS_SYSTEM_MODS_OFF names it");
    }

    #[test]
    fn the_dir_switch_reads_the_sources() {
        let d = MemDisk::new();
        d.put("/g/system_mods/inspector/mod.toml", "api = \"0.1\"\n");
        d.put("/src/mods/inspector/mod.toml", "api = \"0.1\"\n");
        d.put("/src/mods/inspector/src/main.ts", "edited");
        d.put("/src/mods/crt/mod.toml", "api = \"0.1\"\n");
        let t = table("0".repeat(64));
        let dir = |k: &str| (k == DIR_SWITCH).then(|| "/src/mods".to_owned());
        let s = scan(&d, &t, Path::new("/g"), true, false, &dir);
        assert!(s.dev);
        assert_eq!(s.found.len(), 1);
        assert_eq!(s.found[0].folder, Path::new("/src/mods/inspector"), "the switch's folder, not system_mods/");
        let empty = |k: &str| (k == DIR_SWITCH).then(String::new);
        assert!(!scan(&d, &t, Path::new("/g"), true, false, &empty).dev, "empty: the embedded copies");
    }
}
