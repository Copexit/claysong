//! `mod vendor [folder] [--condition NAME]...`: the npm packages a mod imports copied into `vendor/`, its imports
//! rewritten to them, so the game loads them as the mod's own files and nothing new is needed to run it.
//!
//! - **What is read:** the mod's scripts in `src/`, `test/` and `tests/`. Each import of an npm package (`"left-pad"`,
//!   `"@scope/name/sub"`) is resolved in the `node_modules/` the author installed, with oxc's resolver (package.json's
//!   `exports` with the conditions `import`, `module` and `default`, then `module` and `main`). An import TypeScript
//!   drops (used only for its types) is left as written.
//! - **What is copied:** only the files reached (each package file's own imports followed, into the same package or
//!   another), into `vendor/<name>@<version>/` at their paths in the package; with each package its licence files,
//!   and each module's TypeScript declarations beside it (`x.d.ts` of `x.js`, and the declarations they import) for
//!   the author's type checker.
//! - **What is rewritten:** every followed specifier, in the mod's files and the copied ones, becomes the relative path
//!   of the vendored file (`../vendor/left-pad@1.3.0/index.js`), which the game's loader takes as it is.
//! - **What is recorded:** `vendor/claysong-vendor.json` (it ships): each package's name, version, licence, content
//!   hash and files, and the npm specifier each rewritten import was, so the next run knows its own folders and
//!   resolves the imports again (an update in `node_modules/` is taken; a package no longer imported is removed).
//!   Folders of `vendor/` it did not make are never touched.
//! - **What is refused:** Node's built-in modules (`node:fs`, `fs`), native addons (`.node`, `binding.gyp`), a package
//!   exported only for `require`, files the game cannot load, and CommonJS that calls `require()`. CommonJS that
//!   requires nothing (`module.exports = ...`, `exports.x = ...`, UMD) is made a module: its code runs as it did, in a
//!   function of `module` and `exports`; `module.exports` is the default export and each name it is seen to assign at
//!   its top level a named one. Nothing of a package is ever run, and npm is never contacted.
//!
//! Nothing is written unless all of it can be done. Its `--output json` result: `{"packages": [{"name", "version",
//! "license", "sha256", "files"}], "rewritten": [{"file", "from", "to"}], "removed": ["<name>@<version>"],
//! "record": "vendor/claysong-vendor.json"}`.

mod plan;
mod record;
mod scan;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::hash;
use crate::out::Out;
use plan::{Planned, join};
use record::{RECORD, Record};

/// Runs `mod vendor`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("vendor", args, &[], &["--condition"])?;
    let dir = a.at_most("vendor", 1)?.first().map_or(".", String::as_str);
    let conditions: Vec<String> = a.values("--condition").map(str::to_owned).collect();
    if let Some(c) = conditions.iter().find(|c| matches!(c.as_str(), "require" | "node" | "") || c.contains(',')) {
        return Err(Error::Usage(format!(
            "mod vendor: --condition {c}: not one mod vendor takes (the game is not Node, and loads no CommonJS)"
        )));
    }
    let mod_dir = real_dir(Path::new(dir))?;
    if !api::manifest::file::has(&mod_dir) {
        return Err(Error::Failed(format!("{}: no mod.toml (run mod vendor in the mod's folder)", mod_dir.display())));
    }
    let old = record::read(&mod_dir)?;
    let planned = plan::plan(&mod_dir, &old, &conditions);
    for n in &planned.notes {
        out.line(format!("note: {n}"));
    }
    if !planned.errors.is_empty() {
        for e in &planned.errors {
            out.line(e.clone());
        }
        let n = planned.errors.len();
        return Err(Error::Failed(format!("nothing vendored: {n} problem{} (above)", if n == 1 { "" } else { "s" })));
    }
    let new = record_of(&planned);
    let removed = apply(&mod_dir, &old, &new, &planned)?;
    for p in &new.packages {
        out.line(format!("vendored {} ({}, {} files)", p.dir(), p.license, p.files.len()));
    }
    for r in &planned.rewrites {
        for (from, to) in &r.changes {
            out.line(format!("{}: \"{from}\" is \"{to}\" now", r.rel));
        }
    }
    for dir in &removed {
        out.line(format!("removed vendor/{dir} (no longer imported)"));
    }
    if new.packages.is_empty() && removed.is_empty() {
        out.line("nothing to vendor: no file in src/, test/ or tests/ imports an npm package");
    }
    let rewritten: Vec<_> = planned
        .rewrites
        .iter()
        .flat_map(|r| r.changes.iter().map(move |(from, to)| json!({"file": r.rel, "from": from, "to": to})))
        .collect();
    out.result(json!({
        "packages": new.packages.iter().map(|p| json!({
            "name": p.name, "version": p.version, "license": p.license, "sha256": p.sha256, "files": p.files,
        })).collect::<Vec<_>>(),
        "rewritten": rewritten,
        "removed": removed,
        "record": if new.packages.is_empty() { None } else { Some(RECORD) },
    }));
    Ok(())
}

/// The mod's folder as a real, absolute path (the resolver's paths are real ones), without Windows' `\\?\`.
fn real_dir(dir: &Path) -> Result<PathBuf> {
    let real = std::fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
    #[cfg(windows)]
    {
        let s = real.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && !rest.starts_with("UNC\\")
        {
            return Ok(PathBuf::from(rest));
        }
    }
    Ok(real)
}

/// The record of what was planned.
fn record_of(planned: &Planned) -> Record {
    let packages = planned
        .packages
        .values()
        .map(|p| record::Package {
            name: p.name.clone(),
            version: p.version.clone(),
            license: p.license.clone(),
            sha256: hash::of_files(p.files.iter().map(|(n, b)| (n.as_str(), b.as_slice()))),
            files: p.files.keys().cloned().collect(),
        })
        .collect();
    Record { v: 1, packages, imports: planned.imports.clone() }
}

/// Writes the plan: the last run's packages no longer wanted removed, each package's folder made exactly its files
/// (a file written only when its bytes change), the mod's files rewritten, the record written (or removed with
/// `vendor/` when nothing is vendored). The folders removed.
fn apply(mod_dir: &Path, old: &Record, new: &Record, planned: &Planned) -> Result<Vec<String>> {
    let vendor = mod_dir.join("vendor");
    let mut removed = Vec::new();
    for p in &old.packages {
        let dir = p.dir();
        if planned.packages.contains_key(&dir) {
            continue;
        }
        let path = join(&vendor, &dir);
        if path.exists() {
            std::fs::remove_dir_all(&path).map_err(|e| Error::io(&path, e))?;
        }
        remove_if_empty(path.parent())?;
        removed.push(dir);
    }
    for (dir, p) in &planned.packages {
        let base = join(&vendor, dir);
        for (name, bytes) in &p.files {
            write_if_changed(&join(&base, name), bytes)?;
        }
        prune(&base, "", &p.files.keys().cloned().collect())?;
    }
    for r in &planned.rewrites {
        let path = join(mod_dir, &r.rel);
        std::fs::write(&path, &r.text).map_err(|e| Error::io(&path, e))?;
    }
    let record = join(mod_dir, RECORD);
    if new.packages.is_empty() {
        match std::fs::remove_file(&record) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&record, e)),
        }
        remove_if_empty(Some(&vendor))?;
    } else {
        write_if_changed(&record, record::text(new).as_bytes())?;
    }
    Ok(removed)
}

/// Writes `bytes` at `path` (its folders made) unless it holds them already.
fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(path).is_ok_and(|had| had == bytes) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    }
    std::fs::write(path, bytes).map_err(|e| Error::io(path, e))
}

/// Removes what is in the folder `dir` (`rel` in its package) and not in `keep`, and the folders left empty.
fn prune(dir: &Path, rel: &str, keep: &BTreeSet<String>) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let sub = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
        if kind.is_dir() {
            prune(&path, &sub, keep)?;
            remove_if_empty(Some(&path))?;
        } else if !keep.contains(&sub) {
            std::fs::remove_file(&path).map_err(|e| Error::io(&path, e))?;
        }
    }
    Ok(())
}

/// Removes the folder when it is empty.
fn remove_if_empty(dir: Option<&Path>) -> Result<()> {
    let Some(dir) = dir else { return Ok(()) };
    let empty = std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none());
    if empty { std::fs::remove_dir(dir).map_err(|e| Error::io(dir, e)) } else { Ok(()) }
}

#[cfg(test)]
mod tests;
