//! The script system mods the build ships: their folders, the hash of their shipped files, and their manifests'
//! `"system"` defaults, checked as generate.py's `emit_system_mods` checked them.
//!
//! The files and the hash (`shipped`, `tree_hash`): the game trusts an installed system mod only when its files hash to
//! what the build compiled in, so the build installs exactly [`shipped`]'s files, the compiled screen effects
//! (`gen/shaders/mods`, the `gen-shaders` crate's) among them.

use std::path::{Path, PathBuf};

use crate::error::{SchemaError, fail};
use crate::json::{self, J};
use crate::model::Schema;
use crate::paths;
use crate::sha256::{Digest, Sha256};

/// What a system mod's folder holds at its top that is not shipped (its tests, its tools' files, the types
/// the old mod tools wrote for its type check); anything hidden is left out at every level.
const LEFT_OUT_TOP: [&str; 7] =
    ["test", "types", "node_modules", "package.json", "package-lock.json", "tsconfig.json", "claysong-env.d.ts"];
/// A shipped file's bytes, at most.
const FILE_MAX: u64 = 4 << 20;

/// When a system mod is on, by its manifest's `"system"."enabled"`: its bits.
const SYSTEM_ENABLED: [(&str, u32); 3] = [("off", 0), ("with-mods", 1), ("always", 1 | 2)];
/// The flag bits: on unless the player switched it off, loads with no mod of the player's too, no switch.
pub const SYSTEM_ON: u32 = 1;
/// See [`SYSTEM_ON`].
pub const SYSTEM_ALWAYS: u32 = 2;
/// See [`SYSTEM_ON`].
pub const SYSTEM_REQUIRED: u32 = 4;

/// One system mod's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// The folder's name, its id's (`system/<name>`).
    pub name: String,
    /// The folder, relative to the repository's root (`game/mods/discord`).
    pub rel: String,
    /// The folder on the disk.
    pub path: PathBuf,
    /// Its compiled screen effects' folder ([`compiled_dir`]): each `.glsl` of the folder's `.glsl.spv`, made by
    /// the `gen-shaders` crate (nothing compiled is checked in).
    pub compiled: PathBuf,
}

impl Folder {
    /// Its manifest file, `mod.toml`: its path for errors and its path on the disk.
    pub fn manifest_file(&self) -> Result<(String, PathBuf), SchemaError> {
        if !mod_manifest::has(&self.path) {
            return fail(&self.rel, "has no mod.toml");
        }
        Ok((format!("{}/{}", self.rel, mod_manifest::NAME), self.path.join(mod_manifest::NAME)))
    }

    /// Its manifest file (`mod.toml`): its path for errors (`game/mods/<name>/mod.toml`), its path on the disk, and its
    /// JSON text (the JSON of the same value).
    pub fn manifest(&self) -> Result<(String, PathBuf, String), SchemaError> {
        let (at, path) = self.manifest_file()?;
        let text = std::fs::read(&path).map_err(|e| SchemaError::io(&path, e))?;
        let json = mod_manifest::to_json(&text).map_err(|e| SchemaError::invalid(&at, e.to_string()))?;
        let json = String::from_utf8(json).map_err(|e| SchemaError::invalid(&at, e.to_string()))?;
        Ok((at, path, json))
    }
}

/// Whether a build script's `OUT_DIR` is in cargo's `game` profile (`target/[<triple>/]game/build/...`): the game's
/// Rust, which is never built with a system mod left out of the table.
#[must_use]
pub fn game_profile(out_dir: &str) -> bool {
    let parts: Vec<&str> = out_dir.split(['/', '\\']).collect();
    parts.windows(2).any(|w| w[0] == "game" && w[1] == "build")
}

/// The generated shaders' folder of the built-in mods, in the repository (the `gen-shaders` crate's).
pub const COMPILED_DIR: &str = "gen/shaders/mods";

/// Where the `gen-shaders` crate compiles the screen effects of the system mod `name` of the repository at `root`.
pub fn compiled_dir(root: &Path, name: &str) -> PathBuf {
    COMPILED_DIR.split('/').fold(root.to_path_buf(), |p, part| p.join(part)).join(name)
}

/// The built-in native mods' folders of the repository at `root`, sorted by name: each folder of `game/mods/` with a
/// manifest (`mod.toml`) and either a `Cargo.toml` (its crate, `sysmod-<name>`) or no runtime (its
/// settings' declarations alone, which the game and the native sides read: no code to run). The one walk of them: the
/// game's registry (`longshot-game`'s build) and the tools' list of them (`api::system::native`) both take it.
pub fn native_folders(root: &Path) -> Result<Vec<Folder>, SchemaError> {
    Ok(every_folder(root)?.into_iter().filter_map(|(f, native)| native.then_some(f)).collect())
}

/// The script system mods' folders of the repository at `root`, sorted by name: each folder of `game/mods/` with a
/// manifest (`mod.toml`), no `Cargo.toml` and a runtime.
pub fn folders(root: &Path) -> Result<Vec<Folder>, SchemaError> {
    Ok(every_folder(root)?.into_iter().filter_map(|(f, native)| (!native).then_some(f)).collect())
}

/// Every system mod's folder, sorted by name, and whether it is native ([`native_folders`]).
fn every_folder(root: &Path) -> Result<Vec<(Folder, bool)>, SchemaError> {
    let base = paths::SYSTEM_MOD_DIR;
    let dir = root.join(base);
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(&dir).map_err(|e| SchemaError::io(&dir, e))? {
        let entry = entry.map_err(|e| SchemaError::io(&dir, e))?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        let path = dir.join(&name);
        if !path.is_dir() || !mod_manifest::has(&path) {
            continue;
        }
        if !id_name(&name) {
            return fail(format!("{base}/{name}"), "a system mod's folder is its id's name (a-z, 0-9, . _ -)");
        }
        let compiled = compiled_dir(root, &name);
        let folder = Folder { rel: format!("{base}/{name}"), name, path, compiled };
        let native = folder.path.join("Cargo.toml").is_file() || {
            let (at, _, text) = folder.manifest()?;
            json::parse(&text).map_err(|e| SchemaError::invalid(&at, e))?.get("runtime").is_none()
        };
        out.push((folder, native));
    }
    out.sort_by(|(a, _), (b, _)| a.name.cmp(&b.name));
    Ok(out)
}

/// The folders whose `mod.d.ts` `claysong.d.ts` includes (a library system mod's published declarations), sorted by
/// name; any folder of `game/mods/` with no `Cargo.toml`.
pub(crate) fn declaration_files(root: &Path) -> Result<Vec<(String, PathBuf)>, SchemaError> {
    let base = paths::SYSTEM_MOD_DIR;
    let dir = root.join(base);
    let mut out: Vec<(String, String, PathBuf)> = Vec::new();
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    for entry in std::fs::read_dir(&dir).map_err(|e| SchemaError::io(&dir, e))? {
        let entry = entry.map_err(|e| SchemaError::io(&dir, e))?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        let d = dir.join(&name).join("mod.d.ts");
        if d.is_file() && !dir.join(&name).join("Cargo.toml").exists() {
            out.push((name.clone(), format!("{base}/{name}/mod.d.ts"), d));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out.into_iter().map(|(_, rel, path)| (rel, path)).collect())
}

/// The name part of an id: `[a-z0-9][a-z0-9._-]{0,63}`.
fn id_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..].iter().all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
}

/// The files a system mod ships: paths relative to its folder (`/` between parts), sorted by their UTF-8 bytes. A
/// url to a file is refused; a url to a folder is not followed.
pub fn shipped_files(folder: &Path) -> Result<Vec<String>, SchemaError> {
    let mut out = Vec::new();
    walk(folder, "", &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(dir: &Path, rel_top: &str, out: &mut Vec<String>) -> Result<(), SchemaError> {
    for entry in std::fs::read_dir(dir).map_err(|e| SchemaError::io(dir, e))? {
        let entry = entry.map_err(|e| SchemaError::io(dir, e))?;
        let path = entry.path();
        let Ok(name) = entry.file_name().into_string() else {
            return fail(path.display().to_string(), "a system mod's file names are UTF-8");
        };
        if name.starts_with('.') || (rel_top.is_empty() && LEFT_OUT_TOP.contains(&name.as_str())) {
            continue;
        }
        let ty = entry.file_type().map_err(|e| SchemaError::io(&path, e))?;
        if ty.is_symlink() {
            if path.is_dir() {
                continue;
            }
            return fail(path.display().to_string(), "a url; a system mod ships files only");
        }
        if ty.is_dir() {
            walk(&path, &format!("{rel_top}{name}/"), out)?;
        } else {
            out.push(format!("{rel_top}{name}"));
        }
    }
    Ok(())
}

/// A shipped file's SHA-256, hex; a file past 4 MiB is refused.
fn file_sha256(path: &Path) -> Result<String, SchemaError> {
    let meta = std::fs::metadata(path).map_err(|e| SchemaError::io(path, e))?;
    if meta.len() > FILE_MAX {
        return fail(
            path.display().to_string(),
            format!("larger than the {FILE_MAX} bytes a system mod's file may be"),
        );
    }
    let data = std::fs::read(path).map_err(|e| SchemaError::io(path, e))?;
    if data.len() as u64 > FILE_MAX {
        return fail(
            path.display().to_string(),
            format!("larger than the {FILE_MAX} bytes a system mod's file may be"),
        );
    }
    Ok(crate::sha256::hex(&data))
}

/// The tree hash: SHA-256 over `"<rel>\n<sha256 of the file>\n"` for each shipped file of `folder` in order, as the
/// game hashes an installed system mod's folder (`api::system::tree_hash`).
pub fn tree_hash(folder: &Path) -> Result<String, SchemaError> {
    let files: Vec<(String, PathBuf)> =
        shipped_files(folder)?.into_iter().map(|rel| (rel.clone(), join(folder, &rel))).collect();
    hash_files(&files)
}

fn join(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |p, part| p.join(part))
}

fn hash_files(files: &[(String, PathBuf)]) -> Result<String, SchemaError> {
    let mut h = Sha256::new();
    for (rel, file) in files {
        h.update(format!("{rel}\n{}\n", file_sha256(file)?).as_bytes());
    }
    Ok(format!("{:x}", h.finalize()))
}

/// The files the build installs for the system mod `f`, as (path in its installed folder, file), sorted by path: its
/// folder's [`shipped_files`] (bar any `.glsl.spv`, which is never a source) and, for each `.glsl`, its `.glsl.spv` from
/// [`Folder::compiled`]. A `.glsl` with none there (the generated shaders not made, or out of date) is refused with the
/// command that makes it, so the trust hash always covers the compiled effects the game loads.
pub fn shipped(f: &Folder) -> Result<Vec<(String, PathBuf)>, SchemaError> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for rel in shipped_files(&f.path)? {
        if rel.ends_with(".glsl.spv") {
            continue;
        }
        if rel.ends_with(".glsl") {
            let spv = join(&f.compiled, &format!("{rel}.spv"));
            if !spv.is_file() {
                return fail(
                    format!("{}/{rel}", f.rel),
                    format!(
                        "its compiled effect {} is missing: make the generated shaders with `mise run shaders` \
                         (cargo run -q --locked -p gen-shaders -- all --pinned)",
                        spv.display()
                    ),
                );
            }
            out.push((format!("{rel}.spv"), spv));
        }
        out.push((rel.clone(), join(&f.path, &rel)));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// [`tree_hash`] of the folder the build installs for `f` ([`shipped`]).
pub fn shipped_hash(f: &Folder) -> Result<String, SchemaError> {
    hash_files(&shipped(f)?)
}

/// One system mod as the game's table holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemMod {
    /// Its folder's name.
    pub name: String,
    /// Its folder, relative to the repository's root.
    pub rel: String,
    /// Its shipped files' tree hash.
    pub sha256: String,
    /// [`SYSTEM_ON`], [`SYSTEM_ALWAYS`], [`SYSTEM_REQUIRED`].
    pub flags: u32,
    /// Its `"system"."enabled"`: `off`, `with-mods` or `always`.
    pub enabled: String,
    /// Whether the player cannot switch it off.
    pub required: bool,
}

/// Every system mod's row and the local endpoints they declare (`"ipc"`, each once, in order).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemMods {
    /// The mods, by name.
    pub mods: Vec<SystemMod>,
    /// Every `"ipc"` pattern, each once.
    pub ipc: Vec<String>,
}

/// Reads and checks every system mod of the repository: its id, its `"system"` object, its permissions (each one of
/// the schema's, or `net:`), its `"ipc"`, and its tree hash. A system mod whose screen effects are not compiled is an
/// error ([`shipped`]).
pub fn read(schema: &Schema) -> Result<SystemMods, SchemaError> {
    Ok(read_leaving(schema, false)?.0)
}

/// Whether the system mod `f` has a screen effect (a `.glsl`) whose compiled `.glsl.spv` is not in
/// [`Folder::compiled`] (the generated shaders not made: no pinned glslang).
pub fn uncompiled(f: &Folder) -> Result<bool, SchemaError> {
    Ok(shipped_files(&f.path)?
        .iter()
        .any(|rel| rel.ends_with(".glsl") && !join(&f.compiled, &format!("{rel}.spv")).is_file()))
}

/// [`read`], or with `leave_uncompiled`, every system mod that is [`uncompiled`] left out of the table (so the game
/// trusts no folder of that name) and named in the second list, instead of an error: a tools or tests build on a PC with
/// no pinned glslang. A game build is never made so (the api crate's build script).
pub fn read_leaving(schema: &Schema, leave_uncompiled: bool) -> Result<(SystemMods, Vec<String>), SchemaError> {
    let mut out = SystemMods::default();
    let mut left = Vec::new();
    for folder in folders(&schema.root)? {
        if leave_uncompiled && uncompiled(&folder)? {
            left.push(folder.name.clone());
            continue;
        }
        let (at, _, text) = folder.manifest()?;
        let man = json::parse(&text).map_err(|e| SchemaError::invalid(&at, e))?;
        if man.get("id").and_then(J::as_str) != Some(format!("system/{}", folder.name).as_str()) {
            return fail(at, format!("its id is \"system/{}\" (a system mod's folder is its id's name)", folder.name));
        }
        let empty = J::Obj(Vec::new());
        let sysd = man.get("system").unwrap_or(&empty);
        let allowed = ["enabled", "required", "titleSkip"];
        let J::Obj(sys_members) = sysd else {
            return fail(
                at,
                "\"system\" is an object of \"enabled\", \"required\" and \"titleSkip\" (a run sets a setting with LONGSHOT_SET)",
            );
        };
        if sys_members.iter().any(|(k, _)| !allowed.contains(&k.as_str())) {
            return fail(
                at,
                "\"system\" is an object of \"enabled\", \"required\" and \"titleSkip\" (a run sets a setting with LONGSHOT_SET)",
            );
        }
        let enabled = match sysd.get("enabled") {
            None => "with-mods",
            Some(J::Str(e)) if SYSTEM_ENABLED.iter().any(|(n, _)| n == e) => e.as_str(),
            Some(_) => {
                let names: Vec<&str> = SYSTEM_ENABLED.iter().map(|(n, _)| *n).collect();
                return fail(at, format!("\"system\".\"enabled\" is one of {}", names.join(", ")));
            }
        };
        let required = match sysd.get("required") {
            None => false,
            Some(J::Bool(b)) if !(*b && enabled == "off") => *b,
            Some(_) => return fail(at, "\"system\".\"required\" is true or false, and a required one is not \"off\""),
        };
        for key in ["permissions", "optionalPermissions"] {
            if let Some(J::Arr(perms)) = man.get(key) {
                for p in perms {
                    let name = p.as_str().unwrap_or_default();
                    if !schema.permissions.iter().any(|q| q.name == name) && !name.starts_with("net:") {
                        return fail(at, format!("\"{name}\" is not a permission of API {}", schema.version));
                    }
                }
            }
        }
        let digest = shipped_hash(&folder)?;
        let bits = SYSTEM_ENABLED.iter().find(|(n, _)| *n == enabled).map_or(0, |(_, b)| *b)
            | if required { SYSTEM_REQUIRED } else { 0 };
        out.mods.push(SystemMod {
            name: folder.name.clone(),
            rel: folder.rel.clone(),
            sha256: digest,
            flags: bits,
            enabled: enabled.to_owned(),
            required,
        });
        match man.get("ipc") {
            None => {}
            Some(J::Arr(pats)) if pats.iter().all(|p| matches!(p, J::Str(_))) => {
                for p in pats.iter().filter_map(J::as_str) {
                    if !out.ipc.iter().any(|x| x == p) {
                        out.ipc.push(p.to_owned());
                    }
                }
            }
            Some(_) => return fail(at, "\"ipc\" is a list of endpoint patterns (docs/modding/ipc.md)"),
        }
    }
    Ok((out, left))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/tmp"), PathBuf::from);
        let dir = base.join(format!("schema-system-mods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn shipped_files_leave_out_the_tools_and_the_hidden() {
        let dir = scratch("files");
        for (rel, body) in [
            ("mod.toml", "api = \"0.1\"\n"),
            ("src/main.ts", "x"),
            ("src/.hidden", "x"),
            ("test/a.ts", "x"),
            ("package.json", "{}"),
            ("src/test/b.ts", "x"),
            ("B.txt", "x"),
        ] {
            let p = rel.split('/').fold(dir.clone(), |p, x| p.join(x));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        assert_eq!(shipped_files(&dir).unwrap(), ["B.txt", "mod.toml", "src/main.ts", "src/test/b.ts"]);
        // (each line "<rel>\n<sha256>\n", in that order)
        let mut want = Sha256::new();
        for rel in ["B.txt", "mod.toml", "src/main.ts", "src/test/b.ts"] {
            let body: &[u8] = if rel == "mod.toml" { b"api = \"0.1\"\n" } else { b"x" };
            want.update(format!("{rel}\n{}\n", crate::sha256::hex(body)).as_bytes());
        }
        assert_eq!(tree_hash(&dir).unwrap(), format!("{:x}", want.finalize()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_and_keys() {
        assert!(id_name("mod-inspector") && !id_name("Mod") && !id_name(""));
    }

    #[test]
    fn the_game_profile_is_told_by_its_out_dir() {
        assert!(game_profile("/w/target/game/build/api-1/out"));
        assert!(game_profile("C:\\w\\target\\x86_64-pc-windows-gnullvm\\game\\build\\api-1\\out"));
        assert!(!game_profile("/w/target/debug/build/api-1/out"));
        assert!(!game_profile("/w/target/release/build/api-1/out"));
    }

    #[test]
    fn a_mod_whose_effects_are_not_compiled_is_uncompiled_until_they_are() {
        let d = scratch("uncompiled");
        std::fs::create_dir_all(d.join("effects")).unwrap();
        std::fs::write(d.join("mod.toml"), "api = \"0.1\"\n").unwrap();
        std::fs::write(d.join("effects/a.glsl"), "void main() {}").unwrap();
        let f = Folder { name: "crt".into(), rel: "game/mods/crt".into(), path: d.clone(), compiled: d.join("out") };
        assert!(uncompiled(&f).unwrap());
        assert!(shipped(&f).is_err(), "a game build stops");
        std::fs::create_dir_all(d.join("out/effects")).unwrap();
        std::fs::write(d.join("out/effects/a.glsl.spv"), "x").unwrap();
        assert!(!uncompiled(&f).unwrap());
        let files: Vec<String> = shipped(&f).unwrap().into_iter().map(|(r, _)| r).collect();
        assert_eq!(files, ["effects/a.glsl", "effects/a.glsl.spv", "mod.toml"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
