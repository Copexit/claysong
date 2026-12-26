//! Source maps for a script mod's stack lines (spec 7.2): a mod built from TypeScript ships `<file>.js.map` beside
//! each `<file>.js`, or names its map with a last line `//# sourceMappingURL=<file>` (a path relative to the module,
//! or a `data:application/json;base64` URL). A fault's line, and the lines a mod logs with a stack in them, then name
//! the original place first:
//!
//! ```text
//! TypeError: x is undefined (at tick (src/main.ts:12:5 (main.js:40:3)))
//! ```
//!
//! Cheap: nothing is read until a line holds a frame of one of the mod's own modules (`/<path>.js:<line>:<col>`,
//! QuickJS's form); then that module's map is read once (inside the mod's folder, never through a symlink, at most 8 MB),
//! and only its `sources`, `sourceRoot` and `mappings` kept; the mappings' VLQ are decoded at the first look-up. A
//! module the game compiled itself (crate::ts) gives its map as it is compiled, and its frames are named by the source
//! alone (`src/main.ts:12:5`). Version 3 maps only (no index maps). QuickJS's lines and columns are 1-based, a map's
//! 0-based.

use std::path::Path;

use crate::limits::{MODULE_MAX, SRCMAP_MAX};

/// Modules of a mod looked up, at most.
const FILES: usize = 64;
/// Sources of one map, at most.
const SOURCES: usize = 4096;
/// Decoded segments of one map, at most.
const SEGS: usize = 1 << 21;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seg {
    gl: i32,
    gc: i32,
    src: i32,
    sl: i32,
    sc: i32,
}

#[derive(Debug, Default)]
struct SrcFile {
    js: String,
    mapped: bool,
    game: bool,
    sources: Vec<Option<String>>,
    mappings: Option<String>,
    segs: Vec<Seg>,
    decoded: bool,
}

/// A mod's modules' maps, read as its lines need them.
#[derive(Debug, Default)]
pub struct SourceMaps {
    files: Vec<SrcFile>,
    told: bool,
}

/// "a/b/../c" made "a/c", "./" parts dropped; ".." kept where it climbs past the start.
fn normalize(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut up = 0;
    for s in p.split('/') {
        if s == ".." {
            if parts.len() > up {
                parts.pop();
            } else {
                parts.push(s);
                up += 1;
            }
        } else if !s.is_empty() && s != "." {
            parts.push(s);
        }
    }
    parts.join("/")
}

/// `dir` (with its '/', or "") + `root` + `name`, normalized.
fn join(dir: &str, root: Option<&str>, name: &str) -> String {
    if let Some(n) = name.strip_prefix('/') {
        return normalize(n);
    }
    let mut p = dir.to_string();
    if let Some(r) = root.filter(|r| !r.is_empty()) {
        p.push_str(r);
        if !r.ends_with('/') {
            p.push('/');
        }
    }
    p.push_str(name);
    normalize(&p)
}

/// A map's text read into `f`, its sources made relative to the mod's folder through `dir` (the map's own folder).
fn parse_into(text: &str, dir: &str, f: &mut SrcFile) -> Result<(), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("not JSON text of a source map ({e})"))?;
    let o = v.as_object().ok_or("not JSON text of a source map (not an object)")?;
    if o.contains_key("sections") {
        return Err("an index map (\"sections\"), which is not read".into());
    }
    let version = o.get("version").and_then(serde_json::Value::as_i64).unwrap_or(0);
    let mappings = o.get("mappings").and_then(|m| m.as_str());
    let sources = o.get("sources").and_then(|s| s.as_array());
    let (Some(mappings), Some(sources)) = (mappings, sources) else {
        return Err("not a version 3 map with sources and mappings".into());
    };
    if version != 3 || sources.is_empty() {
        return Err("not a version 3 map with sources and mappings".into());
    }
    if sources.len() > SOURCES {
        return Err("not JSON text of a source map (too many sources)".into());
    }
    let root = o.get("sourceRoot").and_then(|r| r.as_str());
    f.sources = sources
        .iter()
        .map(|s| {
            s.as_str().map(|s| {
                // (a name is shown in the log: no control character of the mod's may make a line of its own there)
                join(dir, root, s).chars().map(|c| if (c as u32) < 0x20 || c == '\u{7f}' { '?' } else { c }).collect()
            })
        })
        .collect();
    f.mappings = Some(mappings.to_string());
    Ok(())
}

fn b64(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => u32::from(c - b'A'),
        b'a'..=b'z' => u32::from(c - b'a') + 26,
        b'0'..=b'9' => u32::from(c - b'0') + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

fn vlq(b: &[u8], i: &mut usize) -> Option<i32> {
    let mut v: i64 = 0;
    let mut shift = 0;
    loop {
        let d = b64(*b.get(*i)?)?;
        if shift > 30 {
            return None;
        }
        *i += 1;
        v |= i64::from(d & 31) << shift;
        shift += 5;
        if d & 32 == 0 {
            break;
        }
    }
    // (a value past i32's range is no map's: refused, not cut)
    i32::try_from(if v & 1 == 1 { -(v >> 1) } else { v >> 1 }).ok()
}

fn decode(f: &mut SrcFile) {
    f.decoded = true;
    let Some(m) = f.mappings.take() else { return };
    let b = m.as_bytes();
    let (mut gl, mut gc, mut src, mut sl, mut sc) = (0i32, 0i32, 0i32, 0i32, 0i32);
    let mut i = 0;
    let n = i32::try_from(f.sources.len()).unwrap_or(i32::MAX);
    while i < b.len() {
        match b[i] {
            b';' => {
                gl = gl.saturating_add(1);
                gc = 0;
                i += 1;
                continue;
            }
            b',' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let mut v = [0i32; 5];
        let mut k = 0;
        let mut bad = false;
        while k < 5 && i < b.len() && b[i] != b',' && b[i] != b';' {
            match vlq(b, &mut i) {
                Some(x) => {
                    v[k] = x;
                    k += 1;
                }
                None => {
                    bad = true;
                    break;
                }
            }
        }
        if bad || (i < b.len() && b[i] != b',' && b[i] != b';') {
            break; // (not VLQ: what came before is kept)
        }
        // (the sums of a mod's numbers: one past i32's range ends the map there, what came before kept)
        let Some(c) = gc.checked_add(v[0]) else { break };
        gc = c;
        if k < 4 {
            continue; // (a segment with no source)
        }
        let (Some(a), Some(l), Some(c)) = (src.checked_add(v[1]), sl.checked_add(v[2]), sc.checked_add(v[3])) else {
            break;
        };
        (src, sl, sc) = (a, l, c);
        if src < 0 || src >= n || sl < 0 || sc < 0 || gc < 0 {
            continue;
        }
        if f.segs.len() >= SEGS {
            break;
        }
        f.segs.push(Seg { gl, gc, src, sl, sc });
    }
}

/// The segment at generated line `gl` and column `gc` (0-based): the last of its line at or before `gc`.
fn lookup(f: &mut SrcFile, gl: i32, gc: i32) -> Option<Seg> {
    if !f.decoded {
        decode(f);
    }
    let lo = f.segs.partition_point(|s| s.gl < gl || (s.gl == gl && s.gc <= gc));
    let s = *f.segs.get(lo.checked_sub(1)?)?;
    (s.gl == gl && f.sources.get(s.src as usize).is_some_and(Option::is_some)).then_some(s)
}

fn b64_decode(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 3);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for &c in s.iter().take_while(|&&c| c != b'=') {
        acc = (acc << 6) | b64(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

impl SourceMaps {
    fn bad_map(&mut self, label: &str, rel: &str, why: &str) {
        if self.told {
            return;
        }
        self.told = true;
        host_sys::log::warn(&format!(
            "script runtime: {label}: the source map of {rel} is left out: {why} (its stack lines name the built file)"
        ));
    }

    /// The map of a module the game compiled (crate::ts): `rel` its path in the mod's folder, which its frames name.
    pub fn put(&mut self, label: &str, rel: &str, map: &str) {
        let at = match self.files.iter().position(|f| f.js == rel) {
            Some(i) => i,
            None if self.files.len() >= FILES => return,
            None => {
                self.files.push(SrcFile::default());
                self.files.len() - 1
            }
        };
        let mut f = SrcFile { js: rel.to_string(), game: true, ..SrcFile::default() };
        match parse_into(map, "", &mut f) {
            Ok(()) => f.mapped = true,
            Err(why) => {
                f = SrcFile { js: rel.to_string(), game: true, ..SrcFile::default() };
                self.bad_map(label, rel, &why);
            }
        }
        self.files[at] = f;
    }

    /// The module's map, found and read once.
    fn file_of(&mut self, root: &Path, label: &str, js: &str) -> Option<usize> {
        if let Some(i) = self.files.iter().position(|f| f.js == js) {
            return self.files[i].mapped.then_some(i);
        }
        if self.files.len() >= FILES {
            return None;
        }
        self.files.push(SrcFile { js: js.to_string(), ..SrcFile::default() });
        let at = self.files.len() - 1;
        let dir = js.rfind('/').map_or("", |i| &js[..=i]).to_string();
        let src = crate::files::read_file(root, js, MODULE_MAX).ok().map(|b| String::from_utf8_lossy(&b).into_owned());
        // its last sourceMappingURL comment, else <module>.map
        let mut url: Option<&str> = None;
        if let Some(s) = &src {
            for (i, _) in s.match_indices("sourceMappingURL=") {
                // (bytes: the four before may split a character of the mod's text)
                let before = i.checked_sub(4).and_then(|k| s.as_bytes().get(k..i));
                if before == Some(b"//# ") || before == Some(b"//@ ") {
                    let rest = &s[i + 17..];
                    url = Some(&rest[..rest.find([' ', '\t', '\r', '\n']).unwrap_or(rest.len())]);
                }
            }
        }
        let mut map: Option<String> = None;
        let mut path: Option<String> = None;
        if let Some(u) = url.filter(|u| u.len() > 5 && u.starts_with("data:")) {
            let decoded = u
                .find(',')
                .filter(|&c| u[..c].ends_with(";base64"))
                .and_then(|c| b64_decode(&u.as_bytes()[c + 1..]))
                .and_then(|b| String::from_utf8(b).ok());
            if decoded.is_none() {
                self.bad_map(label, js, "its data: URL is not base64 JSON");
            }
            map = decoded;
        } else {
            let p = match url.filter(|u| !u.is_empty() && u.len() < 400 && !u.contains(':')) {
                Some(u) => join(&dir, None, u),
                None => format!("{js}.map"),
            };
            if !p.is_empty() && !p.starts_with("../") {
                match crate::files::read_file(root, &p, SRCMAP_MAX) {
                    Ok(b) => map = String::from_utf8(b).ok(),
                    Err(why) => {
                        if url.is_some() {
                            // (named and not there: said; none named and none beside: quiet)
                            self.bad_map(label, js, &why);
                        }
                    }
                }
            }
            path = Some(p);
        }
        let map = map?;
        // the sources are relative to the map's own folder
        let mdir = match &path {
            Some(p) => p.rfind('/').map_or(String::new(), |i| p[..=i].to_string()),
            None => dir,
        };
        let mut f = SrcFile { js: js.to_string(), ..SrcFile::default() };
        match parse_into(&map, &mdir, &mut f) {
            Ok(()) => {
                f.mapped = true;
                self.files[at] = f;
                Some(at)
            }
            Err(why) => {
                let named = path.unwrap_or_else(|| "its data: URL".into());
                self.bad_map(label, js, &format!("{named}: {why}"));
                None
            }
        }
    }

    /// `text` with each frame of the mod's own modules ("/dist/main.js:40:3") named by its source map first
    /// ("src/main.ts:12:5 (dist/main.js:40:3)"), cut at `cap` bytes: `None` when no frame was mapped.
    pub fn map_text(&mut self, root: &Path, label: &str, text: &str, cap: usize) -> Option<String> {
        let b = text.as_bytes();
        let mut out = String::new();
        let mut copied = 0;
        let mut mapped = false;
        let mut p = 0;
        while p < b.len() {
            if b[p] != b'/' || p == 0 || (b[p - 1] != b'(' && b[p - 1] != b' ') {
                p += 1;
                continue;
            }
            let mut q = p + 1;
            while q < b.len() && !matches!(b[q], b':' | b')' | b' ' | b'(') {
                q += 1;
            }
            if q >= b.len() || b[q] != b':' || q - p < 4 {
                p += 1;
                continue;
            }
            let js = &text[p + 1..q];
            if ![".js", ".ts", ".mjs", ".tsx", ".mts"].iter().any(|e| js.ends_with(e) && js.len() > e.len()) {
                p += 1;
                continue;
            }
            let digits = |from: usize| -> Option<(i32, usize)> {
                let mut e = from;
                while e < b.len() && b[e].is_ascii_digit() && e - from < 9 {
                    e += 1;
                }
                (e > from).then(|| (text[from..e].parse().unwrap_or(0), e))
            };
            let Some((line, after)) = digits(q + 1) else {
                p += 1;
                continue;
            };
            if after >= b.len() || b[after] != b':' {
                p += 1;
                continue;
            }
            let Some((col, after)) = digits(after + 1) else {
                p += 1;
                continue;
            };
            let f = if line > 0 && col > 0 { self.file_of(root, label, js) } else { None };
            let Some(fi) = f else {
                p += 1;
                continue;
            };
            let Some(s) = lookup(&mut self.files[fi], line - 1, col - 1) else {
                p += 1;
                continue;
            };
            let f = &self.files[fi];
            let source = f.sources[s.src as usize].as_deref().unwrap_or("");
            let source = crate::budget::cut(source, 400);
            let frame = if f.game {
                format!("{source}:{}:{}", i64::from(s.sl) + 1, i64::from(s.sc) + 1)
            } else {
                format!(
                    "{source}:{}:{} ({}:{line}:{col})",
                    i64::from(s.sl) + 1,
                    i64::from(s.sc) + 1,
                    crate::budget::cut(js, 200)
                )
            };
            if out.len() + (p - copied) + frame.len() >= cap {
                break;
            }
            out.push_str(&text[copied..p]);
            out.push_str(&frame);
            copied = after;
            p = after;
            mapped = true;
        }
        if !mapped {
            return None;
        }
        out.push_str(&text[copied..]);
        Some(crate::budget::cut(&out, cap.saturating_sub(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // "AAAA;AACA": line 0 col 0 -> source 0 line 0 col 0; line 1 col 0 -> source 0 line 1 col 0
    const MAP: &str = r#"{"version":3,"sources":["src/main.ts"],"names":[],"mappings":"AAAA;AACA,IAAI"}"#;

    #[test]
    fn a_games_own_module_is_named_by_its_source_alone() {
        let mut m = SourceMaps::default();
        m.put("me/x", "src/main.ts", MAP);
        let r = m.map_text(Path::new("/none"), "me/x", "at f (/src/main.ts:2:5)", 480);
        assert_eq!(r.as_deref(), Some("at f (src/main.ts:2:5)"));
        let r = m.map_text(Path::new("/none"), "me/x", "at f (/src/main.ts:2:1)", 480);
        assert_eq!(r.as_deref(), Some("at f (src/main.ts:2:1)"));
        assert_eq!(m.map_text(Path::new("/none"), "me/x", "at f (/other.js:1:1)", 480), None);
        assert_eq!(m.map_text(Path::new("/none"), "me/x", "no frame here", 480), None);
    }

    #[test]
    fn vlq_and_paths_decode_as_maps_write_them() {
        let mut i = 0;
        assert_eq!(vlq(b"D", &mut i), Some(-1));
        let mut i = 0;
        assert_eq!(vlq(b"gB", &mut i), Some(16));
        assert_eq!(normalize("a/b/../c/./d"), "a/c/d");
        assert_eq!(normalize("../src/x.ts"), "../src/x.ts");
        assert_eq!(join("dist/", Some("../"), "src/a.ts"), "src/a.ts");
        assert_eq!(b64_decode(b"e30="), Some(b"{}".to_vec()));
    }

    #[test]
    fn a_maps_numbers_past_i32_are_dropped_not_added() {
        // (+/////D is i32::MAX: the second one passes it)
        let mut m = SourceMaps::default();
        let map = r#"{"version":3,"sources":["src/main.ts"],"mappings":"+/////D,+/////D;AAAA"}"#;
        m.put("me/x", "src/main.ts", map);
        assert_eq!(m.map_text(Path::new("/none"), "me/x", "at f (/src/main.ts:1:1)", 480), None);
        // (a source line of i32::MAX: shown 1-based all the same)
        let mut m = SourceMaps::default();
        m.put("me/x", "src/main.ts", r#"{"version":3,"sources":["src/main.ts"],"mappings":"AA+/////DA"}"#);
        let r = m.map_text(Path::new("/none"), "me/x", "at f (/src/main.ts:1:1)", 480);
        assert_eq!(r.as_deref(), Some("at f (src/main.ts:2147483648:1)"));
    }

    #[test]
    fn a_comment_after_a_wide_character_is_read_by_its_bytes() {
        let dir = std::env::temp_dir().join(format!("claysong-sourcemap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.js"), "let s = '\u{20ac}\u{20ac}sourceMappingURL=x';\n").unwrap();
        let mut m = SourceMaps::default();
        assert_eq!(m.map_text(&dir, "me/x", "at f (/main.js:1:1)", 480), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_index_map_is_left_out() {
        let mut f = SrcFile::default();
        assert!(parse_into(r#"{"version":3,"sections":[]}"#, "", &mut f).unwrap_err().contains("index map"));
    }
}
