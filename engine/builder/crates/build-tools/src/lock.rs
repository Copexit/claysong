//! `tools.lock`: everything that builds the game or a builder, the one list of it (docs/dev/reference/releases.md,
//! "tools.lock"), read and checked here, the one reader of the file.
//!
//! ```text
//! tool <name> <version> <system> <sha256> <size> <dest> <prefix> <url> [<url> ...]
//! ```
//!
//! A line is one archive (`.tar.zst`, `.tar.xz`, `.tar.gz` or `.zip`). A tool of several archives (Rust: rustc, cargo, the standard library)
//! has a line for each, one after another, the same name, version, system and dest: they are unpacked into one folder.
//!
//! `dest` says who takes the tool: `tools/<name>` is the game's build's, which a release's builder carries, and
//! `toolchain/<name>` what compiles a builder from source, carried by none.
//!
//! The first URL that gives the bytes the line names is taken; every URL is https and on the line's allowlist
//! ([`hosts`]): Claysong's package store, or the one place upstream a tool of that name is published at.

use crate::paths::relative_ok;
use std::path::Path;

/// The systems a tool is for.
pub const SYSTEMS: [&str; 2] = ["windows-x64", "linux-x64"];
/// The tools each system's builds need, the game's and a builder's: a lock without one of them is refused by `check`.
pub const REQUIRED: [(&str, &[&str]); 2] = [
    ("windows-x64", &["llvm-mingw", "headers", "ffmpeg", "sdl", "rust", "glslang", "shaderc"]),
    ("linux-x64", &["llvm", "headers", "ffmpeg", "sdl", "sysroot", "rust", "glslang", "shaderc", "llvm-ar"]),
];
/// The store's owner: each archive of ours is a file of a generic package of this organization.
pub const OWNER: &str = "ClaysongDev";
/// The store's own address.
pub const SERVER: &str = "https://git.upstream.invalid";
/// The same files from Cloudflare's edge (git-cdn serves the server's package paths from its R2 store, cached).
pub const CDN: &str = "https://git-cdn.upstream.invalid";
/// The extension of an archive of ours.
pub const EXT: &str = ".tar.zst";
/// The archives a line may name.
pub const EXTS: [&str; 4] = [EXT, ".tar.xz", ".tar.gz", ".zip"];
/// Where upstream publishes a tool as it is taken, immutable and versioned, by the tool's name.
const UPSTREAM: [(&str, &str); 2] = [
    ("rust", "https://static.rust-lang.org/dist/"),
    ("glslang", "https://github.com/KhronosGroup/glslang/releases/download/"),
];

/// What a URL of the tool `name` may start with: Claysong's store (its edge, then its own address), then upstream's
/// place for it. A tool of a name not known here comes from the store alone.
pub fn hosts(name: &str) -> Vec<String> {
    let mut v: Vec<String> = [CDN, SERVER].iter().map(|s| format!("{s}/api/packages/{OWNER}/generic/")).collect();
    v.extend(UPSTREAM.iter().filter(|(n, _)| *n == name).map(|(_, u)| (*u).to_string()));
    v
}

/// One archive of a tool: one line of the lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// The archive's SHA-256, lower-case hex.
    pub sha256: String,
    /// The archive's size in bytes.
    pub size: u64,
    /// The archive's folder that becomes the tool's (`-`: its top).
    pub prefix: String,
    /// Where it is downloaded from, in order.
    pub urls: Vec<String>,
}

impl Part {
    /// What the archive's member names start with for what becomes the tool (empty: all of it).
    pub fn lead(&self) -> String {
        if self.prefix == "-" { String::new() } else { format!("{}/", self.prefix.trim_end_matches('/')) }
    }

    /// The archive's extension ([`EXTS`]), its first URL's.
    pub fn ext(&self) -> &'static str {
        EXTS.into_iter().find(|e| self.urls.first().is_some_and(|u| u.ends_with(e))).unwrap_or(EXT)
    }

    /// Its file in Claysong's package store: `(package, version, file)`; none for one of upstream's.
    pub fn in_store(&self) -> Option<(&str, &str, &str)> {
        let path = [CDN, SERVER].iter().find_map(|s| {
            self.urls.iter().find_map(|u| u.strip_prefix(&format!("{s}/api/packages/{OWNER}/generic/")))
        })?;
        let mut w = path.split('/');
        match (w.next(), w.next(), w.next(), w.next()) {
            (Some(p), Some(v), Some(f), None) => Some((p, v, f)),
            _ => None,
        }
    }
}

/// One tool for one system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    /// Its name (`[a-z0-9][a-z0-9._-]{0,63}`).
    pub name: String,
    /// Its version.
    pub version: String,
    /// One of [`SYSTEMS`].
    pub system: String,
    /// Where it is unpacked, under a tree: `tools/<name>` or `toolchain/<name>`.
    pub dest: String,
    /// Its archives, in the order they are unpacked.
    pub parts: Vec<Part>,
}

impl Tool {
    /// The tool's lines as the lock has them.
    pub fn lines(&self) -> String {
        let line = |p: &Part| {
            format!(
                "tool {} {} {} {} {} {} {} {}",
                self.name,
                self.version,
                self.system,
                p.sha256,
                p.size,
                self.dest,
                p.prefix,
                p.urls.join(" ")
            )
        };
        self.parts.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    /// Whether the game's build takes it, so a release's builder carries it (else it compiles builders).
    pub fn carried(&self) -> bool {
        self.dest.starts_with("tools/")
    }

    /// Its bytes to download.
    pub fn size(&self) -> u64 {
        self.parts.iter().map(|p| p.size).sum()
    }

    /// The one hash that names what it unpacks to: its archive's SHA-256, or with several archives, or one taken from
    /// another kind of archive or from a folder of it, the SHA-256 of each with that.
    #[cfg(feature = "install")]
    pub fn hash(&self) -> String {
        match &self.parts[..] {
            [one] if one.prefix == "-" && one.ext() == EXT => one.sha256.clone(),
            many => crate::archive::sha256_text(
                &many.iter().map(|p| format!("{} {} {}\n", p.sha256, p.prefix, p.ext())).collect::<String>(),
            ),
        }
    }

    /// The store's two URLs for an archive of ours of this tool with this SHA-256: the file `<sha256>-<name>.tar.zst`
    /// of the generic package `<name>-<system>`, version the tool's. A package version's files never change (the store
    /// refuses a second upload of a name) and nothing prunes them.
    pub fn store_urls(&self, sha256: &str) -> Vec<String> {
        [CDN, SERVER]
            .iter()
            .map(|server| {
                format!(
                    "{server}/api/packages/{OWNER}/generic/{}-{}/{}/{sha256}-{}{EXT}",
                    self.name, self.system, self.version, self.name
                )
            })
            .collect()
    }
}

fn name_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=64).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(c))
}

fn version_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(c))
}

/// A relative path with `/` that stays inside the folder it is under, each part of `[0-9A-Za-z._+-]`.
fn path_ok(p: &str) -> bool {
    relative_ok(p) && p.bytes().all(|c| c == b'/' || c.is_ascii_alphanumeric() || b"._+-".contains(&c))
}

/// Whether `url` may be a URL of the tool `name`: on its allowlist, only plain names after that (no `.`, `..`, or `%`
/// that a server reads as one), the store's a package, a version and a file, and an archive.
fn url_ok(name: &str, url: &str) -> bool {
    let plain =
        |c: &str| !matches!(c, "" | "." | "..") && c.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b));
    let store = |h: &str| h.contains("/generic/");
    hosts(name).iter().any(|h| {
        url.strip_prefix(h.as_str())
            .is_some_and(|rest| rest.split('/').all(plain) && (!store(h) || rest.split('/').count() == 3))
    }) && EXTS.iter().any(|e| url.ends_with(e))
}

/// The lock's tools, each line checked (name, version, system, SHA-256, size, a dest that is not the tool's, a path that
/// leaves the folder, a URL off the allowlist or of another kind of archive than the first, a tool in two places).
pub fn parse(text: &str) -> Result<Vec<Tool>, String> {
    let mut tools: Vec<Tool> = Vec::new();
    let mut last = String::new();
    for (n, line) in text.lines().enumerate().map(|(i, l)| (i + 1, l.trim())) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let w: Vec<&str> = line.split_whitespace().collect();
        if w[0] != "tool" || w.len() < 9 {
            return Err(format!(
                "tools.lock line {n}: not 'tool <name> <version> <system> <sha256> <size> <dest> <prefix> <url>...'"
            ));
        }
        let (name, dest, urls) = (w[1], w[6], &w[8..]);
        let size = w[5].parse::<u64>().ok().filter(|_| w[5].bytes().all(|c| c.is_ascii_digit()));
        let ext = EXTS.into_iter().find(|e| urls[0].ends_with(e));
        let checks = [
            (name_ok(name), "name"),
            (version_ok(w[2]), "version"),
            (SYSTEMS.contains(&w[3]), "system"),
            (w[4].len() == 64 && w[4].bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)), "sha256"),
            (size.is_some_and(|s| s > 0 && s < 1 << 34), "size"),
            (dest == format!("tools/{name}") || dest == format!("toolchain/{name}"), "dest"),
            (w[7] == "-" || path_ok(w[7]), "prefix"),
            (
                urls.iter().all(|u| url_ok(name, u) && ext.is_some_and(|e| u.ends_with(e))),
                "url (docs/dev/reference/releases.md, \"tools.lock\": the places a tool may come from)",
            ),
        ];
        let problems: Vec<&str> = checks.iter().filter(|(ok, _)| !ok).map(|(_, why)| *why).collect();
        if !problems.is_empty() {
            return Err(format!("tools.lock line {n} ({name}): bad {}", problems.join(", ")));
        }
        let part = Part {
            sha256: w[4].into(),
            size: size.unwrap_or_default(),
            prefix: w[7].into(),
            urls: urls.iter().map(|u| u.to_string()).collect(),
        };
        let this = format!("{name} {} {} {dest}", w[2], w[3]);
        match tools.iter_mut().find(|t| t.name == name && t.system == w[3]) {
            Some(t) if this == last && !t.parts.iter().any(|p| p.sha256 == part.sha256) => t.parts.push(part),
            Some(_) => return Err(format!("tools.lock line {n}: {name} for {} twice", w[3])),
            None => tools.push(Tool {
                name: name.into(),
                version: w[2].into(),
                system: w[3].into(),
                dest: dest.into(),
                parts: vec![part],
            }),
        }
        last = this;
    }
    Ok(tools)
}

/// The lock at `path`, read and checked.
pub fn load(path: &Path) -> Result<Vec<Tool>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text)
}

/// The tool `name` for `system`.
pub fn named<'a>(tools: &'a [Tool], name: &str, system: &str) -> Result<&'a Tool, String> {
    tools
        .iter()
        .find(|t| t.name == name && t.system == system)
        .ok_or_else(|| format!("no {name} for {system} in tools.lock"))
}

/// The tools `system` needs that the lock lacks.
pub fn missing(tools: &[Tool], system: &str) -> Vec<&'static str> {
    REQUIRED
        .iter()
        .filter(|(s, _)| *s == system)
        .flat_map(|(_, names)| names.iter().copied())
        .filter(|n| named(tools, n, system).is_err())
        .collect()
}

/// `tool`'s lines written into the lock `text` in place of those with its name and system, or added at the end; the
/// comments stay. The new lock is checked whole.
pub fn with_tool(text: &str, tool: &Tool) -> Result<String, String> {
    let mut found = false;
    let mut out: Vec<String> = Vec::new();
    for l in text.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        if w.len() > 3 && w[0] == "tool" && w[1] == tool.name && w[3] == tool.system {
            if !found {
                out.push(tool.lines());
            }
            found = true;
        } else {
            out.push(l.to_string());
        }
    }
    if !found {
        out.push(tool.lines());
    }
    let new = out.join("\n") + "\n";
    parse(&new)?;
    Ok(new)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A line of ours, as `dev tools add` writes one.
    pub(crate) fn line(name: &str, version: &str, system: &str, sha: &str, size: u64) -> String {
        tool(name, version, system, sha, size).lines()
    }

    pub(crate) fn tool(name: &str, version: &str, system: &str, sha: &str, size: u64) -> Tool {
        let mut t = Tool {
            name: name.into(),
            version: version.into(),
            system: system.into(),
            dest: format!("tools/{name}"),
            parts: vec![],
        };
        let urls = t.store_urls(sha);
        t.parts.push(Part { sha256: sha.into(), size, prefix: "-".into(), urls });
        t
    }

    #[test]
    fn a_tool_of_several_archives_is_one_tool() {
        let part = |p: &str, sha: char| {
            format!(
                "tool rust 1.99.1 linux-x64 {} 7 toolchain/rust {p}-1.99.1-x/{p} \
                 https://static.rust-lang.org/dist/{p}-1.99.1-x.tar.xz",
                sha.to_string().repeat(64)
            )
        };
        let text = format!("# a comment\n\n{}\n{}\n", part("rustc", 'a'), part("cargo", 'b'));
        let tools = parse(&text).unwrap();
        assert_eq!((tools.len(), tools[0].parts.len(), tools[0].size()), (1, 2, 14));
        assert!(!tools[0].carried());
        assert_eq!(tools[0].lines() + "\n", text.trim_start_matches("# a comment\n\n"));
        assert_eq!((tools[0].parts[0].ext(), tools[0].parts[0].lead()), (".tar.xz", "rustc-1.99.1-x/rustc/".into()));
        assert_eq!(tools[0].parts[0].in_store(), None);
        // (its lines together, of one version and place)
        let llvm = line("llvm", "1", "linux-x64", &"c".repeat(64), 1);
        for bad in [
            format!("{}\n{llvm}\n{}", part("rustc", 'a'), part("cargo", 'b')),
            format!("{}\n{}", part("rustc", 'a'), part("cargo", 'b').replace("rust 1.99.1 ", "rust 1.99.2 ")),
            format!("{}\n{}", part("rustc", 'a'), part("rustc", 'a')),
        ] {
            assert!(parse(&bad).unwrap_err().contains("twice"), "{bad}");
        }
    }

    #[test]
    fn a_url_is_on_its_line_s_allowlist() {
        let sha = "a".repeat(64);
        let of = |name: &str, url: &str| parse(&format!("tool {name} 1 linux-x64 {sha} 7 toolchain/{name} - {url}"));
        let gl = "https://github.com/KhronosGroup/glslang/releases/download/16.6.0/glslang.tar.gz";
        let rust = "https://static.rust-lang.org/dist/rustc-1.tar.xz";
        assert!(of("glslang", gl).is_ok() && of("rust", rust).is_ok());
        for (name, url) in [
            ("llvm", gl),
            ("glslang", rust),
            ("glslang", "https://github.com/someone/glslang/releases/download/16.6.0/glslang.tar.gz"),
            ("glslang", "https://github.com/KhronosGroup/glslang/releases/download/../../../x/y/z.tar.gz"),
            ("glslang", "https://github.com/KhronosGroup/glslang/releases/download/%2e%2e/%2E%2e/x/y/z.tar.gz"),
            ("glslang", "https://github.com/KhronosGroup/glslang/releases/download/./16.6.0/z.tar.gz"),
            ("llvm", "https://git.upstream.invalid/api/packages/ClaysongDev/generic/p/1/f/x.tar.zst"),
            ("rust", "http://static.rust-lang.org/dist/rustc-1.tar.xz"),
            ("rust", "https://static.rust-lang.org.example/dist/rustc-1.tar.xz"),
            ("rust", "https://static.rust-lang.org/dist/rustc-1.tar.xz?x=.tar.xz"),
            ("rust", "https://static.rust-lang.org/dist/rustc-1.exe"),
            ("rust", &format!("{rust} {}", "https://static.rust-lang.org/dist/rustc-1.zip")),
        ] {
            assert!(of(name, url).is_err(), "{name} {url}");
        }
    }

    /// Another folder of the same archive is another tool in the store, as what it unpacks to differs.
    #[cfg(feature = "install")]
    #[test]
    fn the_hash_is_of_what_it_unpacks_to() {
        let t = tool("llvm", "1", "linux-x64", &"a".repeat(64), 5);
        assert_eq!(t.hash(), "a".repeat(64), "an archive of ours, whole: its own");
        let mut other = t.clone();
        other.parts[0].prefix = "bin".into();
        assert_ne!(other.hash(), t.hash());
    }

    #[test]
    fn a_bad_line_is_refused() {
        let good = line("zstd", "1.0", "windows-x64", &"a".repeat(64), 10);
        assert_eq!(parse(&good).unwrap()[0].parts[0].prefix, "-");
        // (an indented comment is a comment, and an indented line a line)
        assert_eq!(parse(&format!("  # a note\n\t{good}")).unwrap().len(), 1);
        let a64 = "a".repeat(64);
        for bad in [
            good.replace("https://", "http://"),
            good.replace(&format!(" {a64} "), &format!(" {} ", "A".repeat(64))),
            good.replace("https://git-cdn.upstream.invalid", "https://elsewhere.example"),
            good.replace("ClaysongDev/generic", "Someone/generic"),
            good.replace(" 10 ", " -1 "),
            good.replace("tools/zstd", "../zstd"),
            good.replace("tools/zstd", "tools/other"),
            good.replace(" - ", " a/../b "),
            good.replace("windows-x64 a", "mac a"),
            format!("{good}\n{good}"),
            "part x".into(),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn systems_are_apart_and_a_tool_is_replaced_in_place() {
        let text = format!(
            "# a comment\n{}\n{}\n",
            line("ffmpeg", "1", "windows-x64", &"a".repeat(64), 10),
            line("ffmpeg", "1", "linux-x64", &"b".repeat(64), 11)
        );
        let both = parse(&text).unwrap();
        assert_eq!(named(&both, "ffmpeg", "windows-x64").unwrap().size(), 10);
        assert_eq!(named(&both, "ffmpeg", "linux-x64").unwrap().size(), 11);
        let new = with_tool(&text, &tool("ffmpeg", "2", "linux-x64", &"c".repeat(64), 12)).unwrap();
        let after: Vec<(String, String)> = parse(&new).unwrap().into_iter().map(|t| (t.system, t.version)).collect();
        assert_eq!(after, [("windows-x64".to_string(), "1".to_string()), ("linux-x64".into(), "2".into())]);
        assert!(new.starts_with("# a comment\n"));
        assert_eq!(missing(&both, "linux-x64").len(), REQUIRED[1].1.len() - 1);
        let p = &parse(&new).unwrap()[1].parts[0];
        let file = format!("{}-ffmpeg.tar.zst", "c".repeat(64));
        assert_eq!(p.in_store(), Some(("ffmpeg-linux-x64", "2", file.as_str())));
    }
}
