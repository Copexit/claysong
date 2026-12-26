//! The built-in Rust mods as the tools see them: the game's registry's folders (`game/mods/*/` with a `Cargo.toml`,
//! `api::system::native_ok`, the schema crate's one walk of them), each `mod.toml` read by the game's own reader. The game's loader is given them
//! as [`api::mods::NativeMod`]s ([`registry`]) to read what its start would make of them; the tools never start one,
//! so each one's constructor makes a mod that refuses to start.

use std::sync::OnceLock;

use api::mods::{Mod, ModCx, ModError, NativeMod};

/// A built-in mod in the tools: never started.
struct NotHere;

impl Mod for NotHere {
    fn start(&mut self, _cx: &mut ModCx<'_>) -> Result<(), ModError> {
        Err(ModError::Refused("a built-in mod runs only in the game".into()))
    }
}

fn not_here() -> Box<dyn Mod> {
    Box::new(NotHere)
}

/// The built-in Rust mods, in their folders' order, as the loader takes them: each one whose `mod.toml` the game's
/// reader takes.
pub(crate) fn registry() -> &'static [NativeMod] {
    static LIST: OnceLock<Vec<NativeMod>> = OnceLock::new();
    LIST.get_or_init(|| {
        api::system::native_ok().map(|(name, json, parsed)| NativeMod { name, json, parsed, ctor: not_here }).collect()
    })
}

/// A built-in Rust mod's `mod.toml` read by the system mods' reader, settings and all (the loader's own manifest of it
/// holds its id, name, version and permissions alone).
pub(crate) fn full_manifest(id: &str) -> Option<api::manifest::ModManifest> {
    let n = registry().iter().find(|n| n.manifest().id == id)?;
    api::manifest::parse_toml(n.json.as_bytes(), api::manifest::Reader::System).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every folder of `game/mods/` with a `Cargo.toml`, or a `mod.toml` with no runtime (a settings-only system mod,
    /// its manifest alone), is in the list, its manifest the game's reader's.
    #[test]
    fn every_built_in_rust_mod_is_listed() {
        let mods = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mods");
        let settings_only = |dir: &std::path::Path| {
            std::fs::read_to_string(dir.join("mod.toml"))
                .is_ok_and(|t| !t.lines().any(|l| l.trim_start().starts_with("runtime")))
        };
        let mut folders: Vec<String> = std::fs::read_dir(&mods)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.path().join("Cargo.toml").is_file() || settings_only(&e.path()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        folders.sort();
        let listed: Vec<&str> = registry().iter().map(|n| n.name).collect();
        assert_eq!(listed, folders);
        for n in registry() {
            assert_eq!(n.manifest().id, format!("system/{}", n.name));
            let full = full_manifest(&n.manifest().id).expect("read");
            assert_eq!(full.settings.len(), n.manifest().settings.len(), "{}", n.name);
        }
    }
}
