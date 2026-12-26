//! `mod data`'s output kept out of a mod: its names and texts are the player's own game's, which never leave their
//! PC (CONTRIBUTING's rule), so `mod check` and `mod pack` refuse a mod folder that holds one, packed or not (a mod's
//! folder is often a repository). The output says so near its start, in its notice; a file is that output when its
//! first 4 KiB hold the notice's mark.

use std::io::Read;
use std::path::Path;

/// The notice `mod data`'s output carries near its start.
pub(crate) const NOTICE: &str = "claysong mod data: made on this PC from the player's own game (its names and texts). \
                                 Keep it on this PC: never put it in a mod, a package, a repository, an issue or a chat.";
/// What is looked for: the notice's start.
const MARK: &[u8] = b"claysong mod data: made on this PC from the player's own game";
/// How much of a file is looked at.
const HEAD: usize = 4096;
/// The deepest folder walked.
const DEPTH_MAX: usize = 32;

/// Whether the file at `path` is `mod data`'s output (its mark in its first 4 KiB).
#[must_use]
pub(crate) fn is_game_data(path: &Path) -> bool {
    let Ok(f) = std::fs::File::open(path) else { return false };
    let mut head = Vec::with_capacity(HEAD);
    if f.take(HEAD as u64).read_to_end(&mut head).is_err() {
        return false;
    }
    head.windows(MARK.len()).any(|w| w == MARK)
}

/// The files of the mod's folder that are `mod data`'s output, relative with `/`, sorted: every file, shipped or not,
/// dot files too (`node_modules`, `.git` and `.jj` left out; links not followed).
#[must_use]
pub(crate) fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    walk(dir, "", 0, &mut out);
    out.sort_unstable();
    out
}

fn walk(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if matches!(name.as_str(), "node_modules" | ".git" | ".jj") {
            continue;
        }
        let sub = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() && depth < DEPTH_MAX {
            walk(&entry.path(), &sub, depth + 1, out);
        } else if kind.is_file() && is_game_data(&entry.path()) {
            out.push(sub);
        }
    }
}

/// What `check` and `pack` say of such a file.
pub(crate) const PROBLEM: &str = "mod data's reference of your own game (its names and texts), which must never be in a \
                                  mod's folder, a package or a repository: delete it (mod data --out writes one \
                                  anywhere outside the mod)";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    #[test]
    fn the_output_is_found_anywhere_in_the_folder_but_node_modules() {
        let s = Scratch::new("gamedata");
        let doc = format!("{{\"v\": 1, \"notice\": \"{NOTICE}\", \"actors\": []}}");
        s.write("notes/names.json", &doc);
        s.write(".hidden/copy.json", &doc);
        s.write("node_modules/x/names.json", &doc);
        s.write("src/main.ts", "export {};\n");
        assert_eq!(files(s.path()), [".hidden/copy.json", "notes/names.json"]);
    }
}
