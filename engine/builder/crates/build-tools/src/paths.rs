//! The one rule for a name read from a list, an archive or a note: it stays inside the folder it is under.

use std::path::{Path, PathBuf};

/// A path a list, an archive or a note may name inside its folder: relative, `/`-separated, each part a name (no
/// empty part, no `.` or `..`), with no drive, stream or `\` in it.
pub fn relative_ok(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains(':')
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

/// An archive's member's name: [`relative_ok`], and one every system can write as it is (no control character, none of
/// `"<>|?*`, no part ending in a space or a dot, which Windows drops).
pub fn member_ok(p: &str) -> bool {
    relative_ok(p)
        && p.len() <= 4096
        && !p.bytes().any(|b| b < 0x20 || b"\"<>|?*".contains(&b))
        && !p.split('/').any(|c| c.ends_with(' ') || c.ends_with('.'))
}

/// A symlink at `rel` (inside its folder, [`relative_ok`]) to `target` that stays inside the folder: relative,
/// its `..` all first and fewer than `rel`'s folders, the rest names (a `..` in the middle, `a/../b`, is refused too).
pub fn symlink_inside(rel: &str, target: &str) -> bool {
    let parts: Vec<&str> = target.split('/').collect();
    let ups = parts.iter().take_while(|p| **p == "..").count();
    if target.is_empty() || target.starts_with('/') || target.contains('\\') || target.contains(':') {
        return false;
    }
    if parts[ups..].iter().any(|p| p.is_empty() || *p == "..") {
        return false;
    }
    ups < rel.split('/').count()
}

/// The first folder of `rel` under `dir` that is a symlink already there: an unpacker writes nothing whose path
/// goes through a symlink (`a/b -> ..`, then `a/b/c -> ..`, would escape the folder).
pub fn through_symlink(dir: &Path, rel: &str) -> Option<String> {
    let mut at = dir.to_path_buf();
    let mut so_far = Vec::new();
    for part in rel.split('/') {
        at.push(part);
        so_far.push(part);
        if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(so_far.join("/"));
        }
    }
    None
}

/// The extended spelling of an absolute Windows path, which has no 260-character limit (an archive's deep tree); any
/// other path as it is. Its separators all `\`, as that spelling needs.
pub fn long(path: &Path) -> PathBuf {
    if cfg!(windows) && path.is_absolute() {
        let text = path.to_string_lossy().replace('/', "\\");
        if !text.starts_with(r"\\") {
            return PathBuf::from(format!(r"\\?\{text}"));
        }
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_links_stay_inside_their_folder() {
        for good in ["a", "a/b.c", "a-b/c_d", "_cargo"] {
            assert!(member_ok(good), "{good}");
        }
        for bad in
            ["", "/a", "a//b", "a/../b", "..", "./a", "a\\b", "C:/x", "a/b/", "a /b", "a/b.", "a/\u{1}", "a?b", "a:b"]
        {
            assert!(!member_ok(bad), "{bad:?}");
        }
        assert!(relative_ok("fonts/a & b"));
        assert!(symlink_inside("lib", "usr/lib") && symlink_inside("a/b/c", "../../x"));
        for (rel, target) in [("a/b", "../../x"), ("a", "/etc/passwd"), ("a", ""), ("a/b", "c/../../../x")] {
            assert!(!symlink_inside(rel, target), "{rel} -> {target}");
        }
    }
}
