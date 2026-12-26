//! A mod's own files as its runtime reads them: its modules, its source maps and its JSON modules, always inside its
//! folder, never through a symlink, each part of a path a name every system holds (the C's `loader.c`
//! `modrt_read_file`, `modrt_file_is` and `modrt_part_ok`, and `files.c`'s path and JSON rules for a JSON module).

use std::io::Read;
use std::path::{Path, PathBuf};

/// A path's bytes, at most (`claysong/files`' and a JSON module's).
pub const PATH_MAX_BYTES: usize = 511;
/// Bytes of a JSON module, at most (`MODRT_FILES_MAX`).
pub const FILES_MAX: usize = 4 << 20;
/// Arrays and objects a JSON file nests, at most.
pub const FILES_DEPTH: usize = 255;

/// Whether one part of a path is a name every system holds as a file's: not empty, `.` or `..`, no control character
/// or `< > : " | ? * \`, not ending with `.` or a space, not a Windows device (`CON`, `NUL`, `COM1`...).
#[must_use]
pub fn part_ok(p: &str) -> bool {
    const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    let b = p.as_bytes();
    if b.is_empty() || p == "." || p == ".." {
        return false;
    }
    if matches!(b[b.len() - 1], b'.' | b' ') {
        return false;
    }
    if b.iter().any(|&c| c < 0x20 || c == 0x7f || b"<>:\"|?*\\".contains(&c)) {
        return false;
    }
    let stem = p.split('.').next().unwrap_or("");
    if DEVICES.iter().any(|d| stem.eq_ignore_ascii_case(d)) {
        return false;
    }
    // COM0-9 and LPT0-9, and with a superscript 1, 2 or 3, which Windows takes as devices too
    let sb = stem.as_bytes();
    let head = sb.get(..3).is_some_and(|h| h.eq_ignore_ascii_case(b"COM") || h.eq_ignore_ascii_case(b"LPT"));
    if head {
        if sb.len() == 4 && sb[3].is_ascii_digit() {
            return false;
        }
        if sb.len() == 5 && sb[3] == 0xC2 && matches!(sb[4], 0xB9 | 0xB2 | 0xB3) {
            return false;
        }
    }
    true
}

fn joined(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in rel.split('/') {
        p.push(part);
    }
    p
}

/// The files the program embeds for the script system mod whose folder is `root`, when `root` is one's: a folder
/// `system_mods/<name>` ([`api::system::embedded_dir`]) of one of the build's ([`api::system_disk::built`]). The loader
/// reads them there through its disk ([`api::system_disk::SystemDisk`]) and so does the runtime, here: that folder is
/// in no disk and the build installs nothing there, so they are read from the program alone.
#[must_use]
pub fn embedded(root: &Path) -> Option<&'static [(&'static str, &'static [u8])]> {
    let leaf = api::system::embedded_dir(Path::new(""));
    let name = root.file_name()?.to_str()?;
    if root.parent()?.file_name()? != leaf.as_os_str() {
        return None;
    }
    api::system_disk::built().into_iter().find(|(n, _)| *n == name).map(|(_, f)| f)
}

/// `rel`'s parts, each a name a mod's file may have; why not.
fn parts_of(rel: &str) -> Result<Vec<&str>, String> {
    if rel.is_empty() {
        return Err("no file named".into());
    }
    let parts: Vec<&str> = rel.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() && i + 1 == parts.len() {
            return Err(format!("\"{rel}\" names a folder"));
        }
        if !part_ok(part) {
            return Err(format!("\"{rel}\" is not a name a mod's file may have"));
        }
    }
    Ok(parts)
}

/// The file `rel` ('/'-separated, inside `root`, no part of it a symlink) read whole, at most `max` bytes; why not. A
/// script system mod's ([`embedded`]) is read from the program, never from a folder.
pub fn read_file(root: &Path, rel: &str, max: usize) -> Result<Vec<u8>, String> {
    let parts = parts_of(rel)?;
    if let Some(files) = embedded(root) {
        let Some((_, b)) = files.iter().find(|(r, _)| *r == rel) else {
            let dir = format!("{rel}/");
            return Err(if files.iter().any(|(r, _)| r.starts_with(&dir)) {
                format!("{rel}: not a file (a folder or a symlink)")
            } else {
                format!("{rel}: no such file in the mod's folder")
            });
        };
        if b.len() > max {
            return Err(format!("{rel} is larger than the {max} bytes a mod's file may be here"));
        }
        return Ok(b.to_vec());
    }
    // every folder on the way below root, then the file itself: none may be a symlink
    let mut at = root.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
            _ => return Err(format!("{rel}: not found inside the mod's folder (or a symlink)")),
        }
    }
    let full = joined(root, rel);
    let meta = std::fs::symlink_metadata(&full).map_err(|_| format!("{rel}: no such file in the mod's folder"))?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(format!("{rel}: not a file (a folder or a symlink)"));
    }
    if meta.len() > max as u64 {
        return Err(format!("{rel} is larger than the {max} bytes a mod's file may be here"));
    }
    let mut f = std::fs::File::open(&full).map_err(|_| format!("{rel} cannot be read"))?;
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    f.by_ref().take(max as u64 + 1).read_to_end(&mut buf).map_err(|_| format!("{rel} cannot be read"))?;
    if buf.len() > max {
        return Err(format!("{rel} is larger than the {max} bytes a mod's file may be here"));
    }
    Ok(buf)
}

/// Whether `rel` is a file in `root`: a cheap look, for an import's resolution (the read says the rest).
#[must_use]
pub fn file_is(root: &Path, rel: &str) -> bool {
    if let Some(files) = embedded(root) {
        return rel.split('/').all(part_ok) && files.iter().any(|(r, _)| *r == rel);
    }
    // (each part a name a mod's file may have, as read_file checks: on Windows a ".." or "C:" part would look outside
    // the mod's folder, and say whether a file is there)
    !rel.is_empty()
        && rel.split('/').all(part_ok)
        && std::fs::symlink_metadata(joined(root, rel)).is_ok_and(|m| m.is_file())
}

fn hidden(p: &str) -> bool {
    p.starts_with('.') || p.eq_ignore_ascii_case("node_modules")
}

/// `path` as a path of the mod's files: relative, '/' between, UTF-8, no empty, `.` or `..` part, no `\` or `:`, no
/// part that starts with `.` or is `node_modules` (`folder`: "" is the mod's own folder); why not.
pub fn files_path(path: &str, folder: bool) -> Result<String, String> {
    if (path.is_empty() && !folder) || path.len() > PATH_MAX_BYTES {
        return Err(format!(
            "a path is a file of the mod's folder, 1 to {PATH_MAX_BYTES} bytes, '/' between folders: \"data/table.json\""
        ));
    }
    if path.contains('\0') {
        return Err("the path is not UTF-8 text".into());
    }
    if path.is_empty() {
        return Ok(String::new());
    }
    if path.starts_with('/') || path.contains('\\') || path.contains(':') {
        return Err(format!(
            "\"{path}\" is not relative to the mod's folder with '/' between folders (no leading '/', '\\', drive or ':')"
        ));
    }
    if path.bytes().any(|c| c < 0x20 || c == 0x7f || b"<>\"|?*".contains(&c)) {
        return Err(format!(
            "\"{path}\" has a character no file name of a mod's may have (a control character or < > \" | ? *)"
        ));
    }
    for p in path.split('/') {
        if p.is_empty() || p == "." || p == ".." {
            return Err(format!("\"{path}\" has an empty, \".\" or \"..\" part: name a file inside the mod's folder"));
        }
        if hidden(p) {
            return Err(format!(
                "\"{path}\": a name that starts with '.' and node_modules are never read (the author's, which a \
                 package never holds)"
            ));
        }
        if !part_ok(p) {
            return Err(format!(
                "\"{path}\" has a part no file of a mod's may have on every system (a Windows device such as CON or \
                 COM1, or a name that ends with '.' or a space)"
            ));
        }
    }
    Ok(path.to_string())
}

/// The one JSON value of `text` (RFC 8259; white space around it, nothing else; no byte order mark), at most
/// [`FILES_DEPTH`] deep: its byte range, or why not.
pub fn json_value_range(text: &str) -> Result<(usize, usize), String> {
    let b = text.as_bytes();
    if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err("it starts with a byte order mark, which JSON does not have: save it as UTF-8 without one".into());
    }
    let ws = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r');
    let mut i = 0;
    let mut e = b.len();
    while i < e && ws(b[i]) {
        i += 1;
    }
    while e > i && ws(b[e - 1]) {
        e -= 1;
    }
    if i == e {
        return Err("it is empty: a JSON file holds one value".into());
    }
    let k = json_scan(&b[i..e], FILES_DEPTH);
    if k == 0 || k != e - i {
        return Err(format!(
            "it is not JSON (RFC 8259: one value; no comments, trailing commas, single quotes or lone surrogates; at most \
             {FILES_DEPTH} arrays and objects deep){}",
            if k > 0 { ": something follows the value" } else { "" }
        ));
    }
    Ok((i, k))
}

/// The bytes of the one JSON value at the start of `b` (white space inside it allowed), 0 when it is not one.
#[must_use]
pub fn json_scan(b: &[u8], max_depth: usize) -> usize {
    let mut s = Scan { b, i: 0 };
    if s.value(max_depth) { s.i } else { 0 }
}

struct Scan<'a> {
    b: &'a [u8],
    i: usize,
}

impl Scan<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn lit(&mut self, w: &[u8]) -> bool {
        if self.b[self.i..].starts_with(w) {
            self.i += w.len();
            true
        } else {
            false
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let h = self.b.get(self.i..self.i + 4)?;
        let s = std::str::from_utf8(h).ok()?;
        let v = u32::from_str_radix(s, 16).ok()?;
        if !h.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        self.i += 4;
        Some(v)
    }

    fn string(&mut self) -> bool {
        self.i += 1;
        loop {
            match self.peek() {
                None => return false,
                Some(b'"') => {
                    self.i += 1;
                    return true;
                }
                Some(c) if c < 0x20 => return false,
                Some(b'\\') => {
                    self.i += 1;
                    match self.peek() {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => self.i += 1,
                        Some(b'u') => {
                            self.i += 1;
                            let Some(u) = self.hex4() else { return false };
                            if (0xD800..0xDC00).contains(&u) {
                                // a high surrogate needs its low one
                                if !self.lit(b"\\u") {
                                    return false;
                                }
                                match self.hex4() {
                                    Some(l) if (0xDC00..0xE000).contains(&l) => {}
                                    _ => return false,
                                }
                            } else if (0xDC00..0xE000).contains(&u) {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
                Some(_) => self.i += 1,
            }
        }
    }

    fn number(&mut self) -> bool {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
            }
            _ => return false,
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return false;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return false;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
        }
        self.i > start
    }

    fn value(&mut self, depth: usize) -> bool {
        self.ws();

        match self.peek() {
            Some(b'"') => self.string(),
            Some(b't') => self.lit(b"true"),
            Some(b'f') => self.lit(b"false"),
            Some(b'n') => self.lit(b"null"),
            Some(b'[' | b'{') if depth == 0 => false,
            Some(b'[') => {
                self.i += 1;
                self.ws();
                if self.peek() == Some(b']') {
                    self.i += 1;
                    true
                } else {
                    loop {
                        if !self.value(depth - 1) {
                            break false;
                        }
                        self.ws();
                        match self.peek() {
                            Some(b',') => self.i += 1,
                            Some(b']') => {
                                self.i += 1;
                                break true;
                            }
                            _ => break false,
                        }
                    }
                }
            }
            Some(b'{') => {
                self.i += 1;
                self.ws();
                if self.peek() == Some(b'}') {
                    self.i += 1;
                    true
                } else {
                    loop {
                        self.ws();
                        if self.peek() != Some(b'"') || !self.string() {
                            break false;
                        }
                        self.ws();
                        if self.peek() != Some(b':') {
                            break false;
                        }
                        self.i += 1;
                        if !self.value(depth - 1) {
                            break false;
                        }
                        self.ws();
                        match self.peek() {
                            Some(b',') => self.i += 1,
                            Some(b'}') => {
                                self.i += 1;
                                break true;
                            }
                            _ => break false,
                        }
                    }
                }
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_script_system_mod_starts_from_the_program_alone() {
        // (the folder the loader names them at, in no disk: nothing is there, as in a game folder the build made)
        let at = api::system::embedded_dir(Path::new("/l87-no-such-game"));
        let mut entries = 0;
        for (name, files) in api::system_disk::built() {
            let root = at.join(name);
            assert!(embedded(&root).is_some(), "system/{name} is not read from the program");
            let toml = files.iter().find(|(r, _)| *r == "mod.toml").map(|(_, b)| String::from_utf8_lossy(b));
            let entry = toml.as_deref().and_then(|t| {
                t.lines()
                    .find_map(|l| l.strip_prefix("entry = \"").and_then(|r| r.strip_suffix('"')).map(str::to_owned))
            });
            if let Some(entry) = entry {
                entries += 1;
                assert!(file_is(&root, &entry), "system/{name}: its entry {entry} is not found");
                let src = read_file(&root, &entry, 1 << 22).unwrap_or_else(|e| panic!("system/{name}: {e}"));
                let src = String::from_utf8(src).unwrap();
                assert!(api::system::precompiled(&entry, &src).is_some(), "system/{name}: {entry} is not precompiled");
            }
            for (rel, _) in
                files.iter().filter(|(r, _)| (r.ends_with(".ts") && !r.ends_with(".d.ts")) || r.ends_with(".tsx"))
            {
                let src = read_file(&root, rel, 1 << 22).unwrap_or_else(|e| panic!("system/{name}: {e}"));
                let src = String::from_utf8(src).unwrap();
                assert!(api::system::precompiled(rel, &src).is_some(), "system/{name}: {rel} is not precompiled");
            }
            assert!(read_file(&root, "no-such.ts", 1 << 22).is_err());
        }
        assert!(entries >= 12, "only {entries} script system mods have an entry");
        // (a player's mod of the same name elsewhere is read from its folder)
        assert!(embedded(Path::new("/l87-no-such-game/mods/skip-title")).is_none());
    }

    #[test]
    fn a_look_at_a_file_takes_only_a_mods_names() {
        let root = std::env::temp_dir();
        assert!(!file_is(&root, "../x.js"));
        assert!(!file_is(&root, "a/c:x.js"));
        assert!(!file_is(&root, "a//x.js"));
    }

    #[test]
    fn names_every_system_holds() {
        assert!(part_ok("main.js"));
        for bad in ["", ".", "..", "a.", "a ", "a:b", "CON", "con.txt", "COM1", "lpt9.x", "a\u{1}b", "COM\u{b9}"] {
            assert!(!part_ok(bad), "{bad:?}");
        }
        assert!(part_ok("COM10"));
        assert!(part_ok("console.js"));
    }

    #[test]
    fn a_files_path_is_relative_and_plain() {
        assert_eq!(files_path("data/t.json", false), Ok("data/t.json".into()));
        assert_eq!(files_path("", true), Ok(String::new()));
        for bad in ["", "/a", "a\\b", "c:/x", "a//b", "./a", "a/../b", ".git/x", "node_modules/x", "a/CON"] {
            assert!(files_path(bad, false).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn json_is_one_value_and_nothing_after() {
        assert_eq!(json_value_range("  {\"a\": [1, 2.5e3, true, null, \"\\u00e9\"]}\n"), Ok((2, 39)));
        assert!(json_value_range("").is_err());
        assert!(json_value_range("{} {}").unwrap_err().contains("something follows"));
        assert!(json_value_range("[1,]").is_err());
        assert!(json_value_range("\"\\ud800\"").is_err());
        assert!(json_value_range("\"\\ud83d\\ude00\"").is_ok());
        assert!(json_value_range("\u{feff}1").is_err());
        assert!(json_value_range("01").is_err());
        let deep = "[".repeat(FILES_DEPTH + 1) + &"]".repeat(FILES_DEPTH + 1);
        assert!(json_value_range(&deep).is_err());
        let ok = "[".repeat(FILES_DEPTH) + &"]".repeat(FILES_DEPTH);
        assert!(json_value_range(&ok).is_ok());
    }
}
