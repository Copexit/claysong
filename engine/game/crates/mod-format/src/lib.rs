//! A mod's JavaScript and TypeScript formatted with oxc's formatter, the engine of oxfmt, so a mod's author needs no
//! Node to keep its sources tidy: the builder's `Longshot.exe mod format [folder] [--check]` (the crate `modtool`).
//!
//! What it formats: every `.ts`, `.tsx`, `.mts`, `.cts`, `.js`, `.mjs`, `.cjs` and `.jsx` file of the mod's folder,
//! but for `node_modules`, `dist`, `vendor` (the npm packages `mod vendor` copied in), anything whose name starts with
//! `.`, and the declarations the tools make (`types/`'s `claysong.d.ts`, `claysong-testing.d.ts` and
//! `claysong-env.d.ts`, and a library's `mod.d.ts`): what the mod's author writes. JSON is left as it is: oxfmt formats JSON through
//! its Prettier plugin, which is JavaScript and not in the binary.
//!
//! The options are oxfmt's defaults, 120 wide, unless the mod's folder has a `.oxfmtrc.json`: then its `printWidth`,
//! `useTabs`, `tabWidth`, `semi`, `singleQuote`, `jsxSingleQuote`, `trailingComma`, `arrowParens` and
//! `bracketSpacing`, read as oxfmt reads them (any other key of it is left to oxfmt and ignored here).
//!
//! A file that does not parse is not formatted (oxc formats valid code only: a recovered parse could rewrite what was
//! written), and is named with the parser's first message.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_formatter::{ArrowParentheses, BracketSpacing, JsFormatOptions, QuoteStyle, Semicolons, TrailingCommas};
use oxc_formatter_core::{IndentStyle, IndentWidth, LineWidth};
use oxc_span::SourceType;

/// The extensions formatted.
pub const EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "mjs", "cjs", "jsx"];
/// The declarations the tools make (`mod types`, a library's published `mod.d.ts`), which are not the author's to
/// format.
pub const MADE: &[&str] = &["claysong.d.ts", "claysong-testing.d.ts", "claysong-env.d.ts", "mod.d.ts"];
/// The width when the mod sets none.
pub const DEFAULT_WIDTH: u16 = 120;

/// Why a file, or the run, could not be formatted.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    /// The file does not parse.
    #[error("{rel}: {message}")]
    Parse {
        /// The file, relative to the mod's folder.
        rel: String,
        /// The parser's first message.
        message: String,
    },
    /// The formatter could not print the file.
    #[error("{rel}: could not be printed: {message}")]
    Print {
        /// The file.
        rel: String,
        /// Why.
        message: String,
    },
    /// The mod's `.oxfmtrc.json` is not JSON, or one of its options is not a value oxfmt takes.
    #[error(".oxfmtrc.json: {0}")]
    Options(String),
    /// A file could not be read or written.
    #[error("{rel}: {source}")]
    Io {
        /// The file.
        rel: String,
        /// The error.
        #[source]
        source: std::io::Error,
    },
}

impl FormatError {
    /// A stable number for the error.
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            FormatError::Parse { .. } => 1,
            FormatError::Print { .. } => 2,
            FormatError::Options(_) => 3,
            FormatError::Io { .. } => 4,
        }
    }
}

/// The mod's files to format: '/'-separated paths relative to `dir`, sorted.
#[must_use]
pub fn files(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" || name == "dist" || name == "vendor" {
                continue;
            }
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            let Ok(ty) = e.file_type() else { continue };
            if ty.is_dir() {
                walk(&e.path(), &r, out);
            } else if ty.is_file()
                && Path::new(&name).extension().is_some_and(|x| EXTENSIONS.iter().any(|e| x == *e))
                && !MADE.contains(&name.as_str())
            {
                out.push(r);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort();
    out
}

/// The options: the mod's `.oxfmtrc.json` read over oxfmt's defaults, 120 wide.
pub fn options(dir: &Path) -> Result<JsFormatOptions, FormatError> {
    let mut o = JsFormatOptions { line_width: width(DEFAULT_WIDTH)?, ..JsFormatOptions::default() };
    let file = dir.join(".oxfmtrc.json");
    let Ok(text) = std::fs::read_to_string(&file) else { return Ok(o) };
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| FormatError::Options(format!("not JSON: {e}")))?;
    let bad = |k: &str| FormatError::Options(format!("{k} is not a value oxfmt takes"));
    if let Some(w) = v.get("printWidth") {
        o.line_width = width(w.as_u64().and_then(|w| u16::try_from(w).ok()).ok_or_else(|| bad("printWidth"))?)?;
    }
    if let Some(t) = v.get("useTabs") {
        o.indent_style = if t.as_bool().ok_or_else(|| bad("useTabs"))? { IndentStyle::Tab } else { IndentStyle::Space };
    }
    if let Some(t) = v.get("tabWidth") {
        let n = t.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or_else(|| bad("tabWidth"))?;
        o.indent_width = IndentWidth::try_from(n).map_err(|_| bad("tabWidth"))?;
    }
    if let Some(s) = v.get("semi") {
        o.semicolons = if s.as_bool().ok_or_else(|| bad("semi"))? { Semicolons::Always } else { Semicolons::AsNeeded };
    }
    let quote = |b: bool| if b { QuoteStyle::Single } else { QuoteStyle::Double };
    if let Some(q) = v.get("singleQuote") {
        o.quote_style = quote(q.as_bool().ok_or_else(|| bad("singleQuote"))?);
    }
    if let Some(q) = v.get("jsxSingleQuote") {
        o.jsx_quote_style = quote(q.as_bool().ok_or_else(|| bad("jsxSingleQuote"))?);
    }
    if let Some(t) = v.get("trailingComma") {
        o.trailing_commas = match t.as_str() {
            Some("all") => TrailingCommas::All,
            Some("es5") => TrailingCommas::Es5,
            Some("none") => TrailingCommas::None,
            _ => return Err(bad("trailingComma")),
        };
    }
    if let Some(a) = v.get("arrowParens") {
        o.arrow_parentheses = match a.as_str() {
            Some("always") => ArrowParentheses::Always,
            Some("avoid") => ArrowParentheses::AsNeeded,
            _ => return Err(bad("arrowParens")),
        };
    }
    if let Some(b) = v.get("bracketSpacing") {
        o.bracket_spacing = BracketSpacing::from(b.as_bool().ok_or_else(|| bad("bracketSpacing"))?);
    }
    Ok(o)
}

fn width(w: u16) -> Result<LineWidth, FormatError> {
    LineWidth::try_from(w).map_err(|_| FormatError::Options(format!("printWidth {w} is not a width oxfmt takes")))
}

/// One file's text formatted (`rel` names it, and its extension says the language).
pub fn format_source(rel: &str, text: &str, options: &JsFormatOptions) -> Result<String, FormatError> {
    let source_type = SourceType::from_path(rel).unwrap_or_else(|_| SourceType::ts());
    let allocator = Allocator::new();
    let formatted = oxc_formatter::format(&allocator, text, source_type, options.clone())
        .map_err(|e| FormatError::Parse { rel: rel.to_owned(), message: e.message.to_string() })?;
    let printed =
        formatted.print().map_err(|e| FormatError::Print { rel: rel.to_owned(), message: format!("{e:?}") })?;
    Ok(printed.into_code())
}

/// What a run did.
#[derive(Debug, Default)]
pub struct Report {
    /// Files looked at.
    pub total: usize,
    /// Files that were not formatted (written, or named with `--check`).
    pub changed: Vec<String>,
    /// Files that could not be formatted.
    pub failed: Vec<FormatError>,
}

impl Report {
    /// The command's exit code: 0, or 1 when a file failed or, with `check`, one was not formatted.
    #[must_use]
    pub fn exit_code(&self, check: bool) -> i32 {
        i32::from(!self.failed.is_empty() || (check && !self.changed.is_empty()))
    }
}

/// Formats the mod at `dir` (with `check`, writes nothing).
pub fn format_dir(dir: &Path, check: bool) -> Result<Report, FormatError> {
    let opts = options(dir)?;
    let mut report = Report::default();
    for rel in files(dir) {
        report.total += 1;
        let path: PathBuf = dir.join(&rel);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(source) => {
                report.failed.push(FormatError::Io { rel, source });
                continue;
            }
        };
        let code = match format_source(&rel, &text, &opts) {
            Ok(c) => c,
            Err(e) => {
                report.failed.push(e);
                continue;
            }
        };
        if code == text {
            continue;
        }
        if !check && let Err(source) = replace_file(&path, code.as_bytes()) {
            report.failed.push(FormatError::Io { rel, source });
            continue;
        }
        report.changed.push(rel);
    }
    Ok(report)
}

/// `path` replaced by `data` whole: written beside it, synced, then moved over it, so a crash or a full disk never
/// leaves a source file half written (its permissions kept).
fn replace_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.claysong-format.tmp"));
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        if let Ok(m) = std::fs::metadata(path) {
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_typescript_and_is_stable() {
        let o = options(Path::new("/nonexistent")).unwrap();
        let once = format_source("src/main.ts", "export const   x = {a:1}\n", &o).unwrap();
        assert_eq!(once, "export const x = { a: 1 };\n");
        assert_eq!(format_source("src/main.ts", &once, &o).unwrap(), once, "formatting twice changes nothing");
    }

    #[test]
    fn a_file_that_does_not_parse_is_named_not_rewritten() {
        let o = options(Path::new("/nonexistent")).unwrap();
        assert!(matches!(format_source("src/bad.ts", "export const = ;", &o), Err(FormatError::Parse { .. })));
    }

    #[test]
    fn takes_the_authors_sources_only() {
        let dir = std::env::temp_dir().join(format!("claysong-mod-format-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in [
            "src/main.ts",
            "src/ui.tsx",
            "test/a.test.ts",
            "mod.d.ts",
            "node_modules/x/i.js",
            "dist/m.js",
            ".h/a.ts",
            "types/claysong.d.ts",
            "vendor/a@1.0.0/index.js",
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        std::fs::write(dir.join("mod.toml"), "").unwrap();
        assert_eq!(files(&dir), ["src/main.ts", "src/ui.tsx", "test/a.test.ts"]);
        std::fs::write(dir.join(".oxfmtrc.json"), "{\"printWidth\": 80, \"semi\": false, \"trailingComma\": \"x\"}")
            .unwrap();
        assert!(matches!(options(&dir), Err(FormatError::Options(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
