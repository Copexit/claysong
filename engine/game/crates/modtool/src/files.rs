//! A mod's shipped files: what its package holds, what the store keeps, and what its content hash is over.
//!
//! What goes in: `mod.toml` at the root, the mod's sources in `src/` (TypeScript as written: the game compiles it as it
//! loads it), a library's declarations (`mod.d.ts`), the npm packages it vendored (`vendor/`), and the mod's other
//! files (its data, assets, README, LICENSE). What stays out: tests (`test/`, `tests/`, and `*.test.ts` files under
//! `src/`), declaration files under `src/`, `node_modules`, dot files and dot folders (`.git` among them), the npm and
//! TypeScript project files, the author's tools' files, packages already made, and compiled screen effects
//! (`*.glsl.spv`: the game compiles a mod's `.glsl` itself, docs/modding/gfx.md).

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// Top-level names that are the author's tools, not the mod.
const LEFT_OUT: &[&str] = &[
    "test",
    "tests",
    "node_modules",
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lockb",
    "tsconfig.json",
    "claysong-env.d.ts",
    // (mise's: the tools the author runs)
    "mise.toml",
    "mise.local.toml",
    // (`mod types`' API declarations and other mods' declarations: the author's, not the mod's)
    "types",
    "claysong-lock.json",
    // (made of the player's own game files, which never ship)
    "claysong-components.d.ts",
    "claysong-components.json",
    "claysong-ainb-schema.txt",
    // (`mod init`'s instructions for a coding agent)
    "AGENTS.md",
];

/// The most files a mod may ship, and the deepest folder: what a walk stops at.
pub const FILES_MAX: usize = 50_000;
/// The deepest folder a walk goes into.
pub const DEPTH_MAX: usize = 32;

/// One shipped file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shipped {
    /// Its path in the mod, with `/`.
    pub rel: String,
    /// Where it is on disk.
    pub path: PathBuf,
}

/// Whether the file at `rel` (relative to the mod's folder, with `/`) ships.
#[must_use]
pub fn ships(rel: &str) -> bool {
    let top = rel.split('/').next().unwrap_or_default();
    if rel.split('/').any(|p| p.starts_with('.') || p == "node_modules") || LEFT_OUT.contains(&top) {
        return false;
    }
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let lower = name.to_ascii_lowercase();
    if top == "src" && (is_test(name) || is_declarations(name)) {
        return false;
    }
    let tsconfig = !rel.contains('/') && name.starts_with("tsconfig.") && name.ends_with(".json");
    !(tsconfig
        || name.ends_with(".tsbuildinfo")
        || lower.ends_with(".lsmod")
        || lower.ends_with(".skeleton.gltf")
        || lower.ends_with(".glsl.spv"))
}

/// `*.test.{js,mjs,cjs,ts,mts,cts,jsx,tsx}`.
fn is_test(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        matches!(ext, "js" | "mjs" | "cjs" | "ts" | "mts" | "cts" | "jsx" | "tsx") && stem.ends_with(".test")
    })
}

/// `*.d.ts`, `*.d.mts`, `*.d.cts`.
fn is_declarations(name: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"].iter().any(|e| name.ends_with(e))
}

/// The files of the mod at `dir` that ship, in the order of their paths' bytes. A symlink, or a name that is not
/// Unicode, is refused: a mod's files are plain files.
pub fn shipped(dir: &Path) -> Result<Vec<Shipped>> {
    let mut out = Vec::new();
    walk(dir, "", 0, &mut out)?;
    out.sort_unstable_by(|a, b| a.rel.as_bytes().cmp(b.rel.as_bytes()));
    Ok(out)
}

fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<Shipped>) -> Result<()> {
    if depth > DEPTH_MAX {
        return Err(Error::Failed(format!("{}: folders deeper than {DEPTH_MAX}", dir.display())));
    }
    let entries = std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let path = entry.path();
        let name = entry
            .file_name()
            .into_string()
            .map_err(|n| Error::Failed(format!("{}: a name that is not Unicode: {}", dir.display(), n.display())))?;
        let sub = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
        if kind.is_dir() {
            // (a folder left out whole is not walked: node_modules can be large)
            if sub.split('/').any(|p| p.starts_with('.') || p == "node_modules")
                || (!sub.contains('/') && LEFT_OUT.contains(&sub.as_str()))
            {
                continue;
            }
            walk(&path, &sub, depth + 1, out)?;
        } else if !ships(&sub) {
            continue;
        } else if kind.is_file() {
            if out.len() >= FILES_MAX {
                return Err(Error::Failed(format!("{}: more than {FILES_MAX} files", dir.display())));
            }
            out.push(Shipped { rel: sub, path });
        } else {
            return Err(Error::Failed(format!("{sub}: a symlink or a special file (a mod ships plain files)")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_ships() {
        for yes in ["mod.toml", "src/main.ts", "mod.d.ts", "vendor/a@1.0.0/index.js", "assets/x.png", "README.md"] {
            assert!(ships(yes), "{yes}");
        }
        for no in [
            "test/a.test.ts",
            "src/a.test.ts",
            "src/env.d.ts",
            ".git/config",
            "src/.hidden",
            "node_modules/a/index.js",
            "package.json",
            "tsconfig.json",
            "tsconfig.build.json",
            "x.tsbuildinfo",
            "old.LSMOD",
            "symlink.skeleton.gltf",
            "effects/tone.glsl.spv",
            "types/claysong.d.ts",
            "AGENTS.md",
        ] {
            assert!(!ships(no), "{no}");
        }
        assert!(ships("data/tsconfig.x.json"), "tsconfig.*.json only at the root");
    }
}
