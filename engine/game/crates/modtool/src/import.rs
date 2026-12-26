//! `import`: a mod in the emulators' layout (a folder with `romfs/`, `exefs/` or `cheats/` and no manifest)
//! converted once into a manifest mod, so the loader, the stamp and the builder see one kind of mod.
//!
//! The folder `<name>` becomes `<profile>/mods/local~<slug>/` with:
//!
//! - a `mod.toml` made for it: the id `local/<slug>` (the manifest's ids are `owner/name`, so the `local/` owner the
//!   emulator mods had, not `local.<slug>`, which the manifest reader refuses), its name the folder's, version
//!   `1.0.0`, and the permission `exefs` when it has ExeFS patches (their code is the unsafe tier's, so the player
//!   accepts it as for any mod's patches); its `romfs/` needs no permission (a manifest mod's `romfs/` is served as
//!   an emulator mod's was);
//! - its `romfs/` and `exefs/` as they were (the folder names in lower case, as a manifest mod has them);
//! - not its `cheats/`: a manifest mod's cheats are not run (manifest.md: "A folder with `mod.toml` brings no code by
//!   the emulator path"), so they are left out and the result says so, as for any other file beside the three.
//!
//! The slug is the folder's name in lower case, each character a mod's id does not take written `-`.

use std::path::{Path, PathBuf};

use crate::ops::OpError;
use crate::sources::MOD_MAX;

/// An emulator mod converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    /// Its id, `local/<slug>`.
    pub id: String,
    /// Its folder's name in the profile's `mods/`.
    pub folder: String,
    /// Its files, `mod.toml` among them.
    pub files: Vec<(String, Vec<u8>)>,
    /// Whether it has ExeFS patches (code: a build applies them).
    pub exefs: bool,
    /// What of the folder was left out (`cheats`, other files), by their path in it.
    pub left_out: Vec<String>,
}

fn fail(p: &Path, e: impl std::fmt::Display) -> OpError {
    OpError::new("failed", format!("{}: {e}", p.display()))
}

/// The emulator-layout folder's parts this converts: its top folder's name in lower case.
fn part(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "romfs" => Some("romfs"),
        "exefs" => Some("exefs"),
        "cheats" => Some("cheats"),
        _ => None,
    }
}

/// Whether `dir` is an emulator mod: no manifest (`mod.toml`), and a `romfs`, `exefs` or `cheats` folder (any case).
#[must_use]
pub fn is_emulator_mod(dir: &Path) -> bool {
    !dir.join(api::manifest::file::NAME).exists()
        && std::fs::read_dir(dir).is_ok_and(|r| {
            r.flatten()
                .any(|e| e.file_type().is_ok_and(|t| t.is_dir()) && part(&e.file_name().to_string_lossy()).is_some())
        })
}

/// The emulator mods at `root`: itself when it is one, else each folder in it that is one (sorted).
pub fn find(root: &Path) -> Result<Vec<PathBuf>, OpError> {
    if is_emulator_mod(root) {
        return Ok(vec![root.to_path_buf()]);
    }
    let mut found = Vec::new();
    walk(root, 1, &mut found);
    found.sort();
    if found.is_empty() {
        return Err(OpError::new(
            "not_found",
            format!(
                "{}: no mod in the emulators' layout (romfs, exefs or cheats, and no mod.toml) within {DEPTH} folders",
                root.display()
            ),
        ));
    }
    Ok(found)
}

/// How deep below the folder given mods are looked for: an emulator's `contents/<title id>/<name>/romfs` is at 3.
pub const DEPTH: usize = 4;

/// The emulator mods in `dir`'s folders, `depth` deep (a mod's own folders not looked in; links and dot folders
/// never followed).
fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for e in read.flatten() {
        let hidden = e.file_name().to_string_lossy().starts_with('.');
        if hidden || !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let p = e.path();
        if is_emulator_mod(&p) {
            out.push(p);
        } else if depth < DEPTH && !p.join(api::manifest::file::NAME).exists() {
            walk(&p, depth + 1, out);
        }
    }
}

/// The slug of a folder's name: lower case, `a`-`z`, `0`-`9`, `.`, `_`, `-`, at most 64 bytes, not starting with
/// `.`.
#[must_use]
pub fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' })
        .collect();
    let s = s.trim_matches(|c| c == '-' || c == '.').chars().take(64).collect::<String>();
    if s.is_empty() { "mod".into() } else { s }
}

/// The emulator mod at `dir` converted into a manifest mod's files, named `name` (none: its folder's name).
pub fn convert(dir: &Path, name: Option<&str>) -> Result<Converted, OpError> {
    let name = name
        .map_or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), str::to_owned);
    let slug = slug(&name);
    let id = format!("local/{slug}");
    let all = build_core::fsx::files_under(dir).map_err(|e| fail(dir, e))?;
    let mut files = Vec::new();
    let mut left_out = Vec::new();
    let mut total = 0u64;
    for rel in all {
        let rel_s = rel.to_string_lossy().replace('\\', "/");
        let path = dir.join(&rel);
        let (top, rest) = rel_s.split_once('/').unwrap_or((rel_s.as_str(), ""));
        let meta = std::fs::symlink_metadata(&path).map_err(|e| fail(&path, e))?;
        let target = match part(top) {
            Some(p @ ("romfs" | "exefs")) if !rest.is_empty() && meta.is_file() => format!("{p}/{rest}"),
            Some("cheats") => {
                if !left_out.iter().any(|l| l == "cheats") {
                    left_out.push("cheats".into());
                }
                continue;
            }
            _ => {
                left_out.push(rel_s);
                continue;
            }
        };
        if !build_core::fsx::relative_ok(&target) || target.split('/').any(|p| p.starts_with('.')) {
            left_out.push(rel_s);
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|e| fail(&path, e))?;
        total = total.saturating_add(bytes.len() as u64);
        if total > MOD_MAX {
            return Err(fail(dir, format!("more than {MOD_MAX} bytes")));
        }
        files.push((target, bytes));
    }
    let exefs = files.iter().any(|(p, _)| p.starts_with("exefs/"));
    if files.is_empty() {
        return Err(fail(dir, "no romfs or exefs files to convert (a manifest mod does not run cheats)"));
    }
    // (a mod.toml, as mod init writes: the schema's line first, then the fields in the order a person reads them)
    let quoted = |s: &str| toml::Value::String(s.to_owned()).to_string();
    let mut text = format!(
        "{}\nid = {}\nname = {}\nversion = \"1.0.0\"\n",
        api::manifest::file::SCHEMA_LINE,
        quoted(&id),
        quoted(&name)
    );
    if exefs {
        text.push_str("permissions = [\"exefs\"]\n");
    }
    let text = text.into_bytes();
    api::manifest::parse_toml(&text, api::manifest::Reader::Player)
        .map_err(|e| fail(dir, format!("its mod.toml: {e}")))?;
    files.push((api::manifest::file::NAME.into(), text));
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(Converted { id, folder: format!("local~{slug}"), files, exefs, left_out })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    fn converted(s: &Scratch, name: &str) -> (Converted, api::manifest::ModManifest) {
        let c = convert(&s.path().join(name), None).unwrap();
        let m = c.files.iter().find(|(p, _)| p == "mod.toml").unwrap();
        assert!(m.1.starts_with(api::manifest::file::SCHEMA_LINE.as_bytes()), "the schema's line first");
        let manifest = api::manifest::parse_toml(&m.1, api::manifest::Reader::Player).unwrap();
        (c, manifest)
    }

    #[test]
    fn a_romfs_mod() {
        let s = Scratch::new("import-romfs");
        s.write("Green Grass/RomFS/Model/grass.bfres", "g");
        assert!(is_emulator_mod(&s.path().join("Green Grass")));
        let (c, m) = converted(&s, "Green Grass");
        assert_eq!(c.id, "local/green-grass");
        assert_eq!(m.id, "local/green-grass");
        assert!(m.permissions.is_empty() && !c.exefs);
        let paths: Vec<&str> = c.files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["mod.toml", "romfs/Model/grass.bfres"]);
        assert!(paths.iter().all(|p| crate::files::ships(p)), "every file ships");
    }

    #[test]
    fn an_exefs_patch_mod() {
        let s = Scratch::new("import-exefs");
        s.write("60fps/exefs/0123456789abcdef.ips", "PATCHEOF");
        let (c, m) = converted(&s, "60fps");
        assert!(c.exefs);
        assert_eq!(m.permissions, [api::manifest::ManifestPermission::Plain(api::bindings::Permission::Exefs)]);
        assert!(api::manifest::permission::info("exefs").is_some_and(|i| i.is_unsafe()), "the unsafe tier's");
    }

    #[test]
    fn a_mixed_mod_leaves_its_cheats_out() {
        let s = Scratch::new("import-mixed");
        s.write("all/romfs/a.bin", "a");
        s.write("all/exefs/b.pchtxt", "@nsobid-00");
        s.write("all/cheats/0123.txt", "[inf]");
        s.write("all/readme.txt", "hi");
        let found = find(s.path()).unwrap();
        assert_eq!(found, [s.path().join("all")]);
        let (c, m) = converted(&s, "all");
        assert_eq!(m.permissions, [api::manifest::ManifestPermission::Plain(api::bindings::Permission::Exefs)]);
        assert_eq!(c.left_out, ["cheats", "readme.txt"]);
        assert_eq!(c.files.len(), 3);
        // (the converted folder hashes as its files do: what the profile's entry and trust name)
        let out = Scratch::new("import-mixed-out");
        for (p, b) in &c.files {
            out.write(p, b);
        }
        let want = crate::hash::of_files(c.files.iter().map(|(p, b)| (p.as_str(), b.as_slice())));
        assert_eq!(crate::hash::of_dir(out.path()).unwrap(), want);
    }

    #[test]
    fn mods_are_found_four_folders_deep_and_not_deeper() {
        let s = Scratch::new("import-deep");
        s.write("contents/0100F2C0115B6000/Faster Text/romfs/a.bin", "a");
        s.write("a/b/c/d/too-deep/romfs/x", "x");
        let found = find(s.path()).unwrap();
        assert_eq!(found, [s.path().join("contents/0100F2C0115B6000/Faster Text")]);
    }

    #[test]
    fn a_manifest_mod_and_an_empty_folder_are_not_imported() {
        let s = Scratch::new("import-none");
        s.write("m/mod.toml", "");
        s.write("m/romfs/a", "a");
        assert!(find(s.path()).is_err());
        assert_eq!(slug("..Ünïcode Mod!"), "n-code-mod");
    }
}
