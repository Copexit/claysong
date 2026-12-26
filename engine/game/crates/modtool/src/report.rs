//! What `mod check` (and `pack`'s lint) finds: problems, each with where it is, how bad, a stable code and the words
//! for the author. A person reads them as lines (`error: src/main.ts:3:7: ...`), a launcher as `--output json`'s list
//! of `{file, line?, col?, severity, code, text}`.

use serde::Serialize;

use crate::out::Out;

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Severity {
    /// The game, its loader or a package would refuse it: the check fails.
    Error,
    /// Allowed, but probably not what the author meant (a permission declared and never used).
    Warning,
    /// A budget hint (spec 7.5): code that costs the frame more than it needs to.
    Hint,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Finding {
    /// The file, relative to the mod's folder with `/` (`None`: the mod as a whole).
    pub file: Option<String>,
    /// Its line, from 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Its column, from 1, in characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
    /// How bad.
    pub severity: Severity,
    /// A stable code a launcher can match (`manifest`, `compile`, `linking`, `permission.undeclared`, ...).
    pub code: &'static str,
    /// What is wrong, and what to change.
    pub text: String,
}

/// The findings of one command, in the order they were found.
#[derive(Debug, Default)]
pub(crate) struct Report {
    /// Every finding.
    pub findings: Vec<Finding>,
}

impl Report {
    /// A finding of the mod as a whole, or of a file.
    pub fn add(&mut self, severity: Severity, code: &'static str, file: Option<&str>, text: impl Into<String>) {
        self.findings.push(Finding {
            file: file.map(str::to_owned),
            line: None,
            col: None,
            severity,
            code,
            text: text.into(),
        });
    }

    /// A finding at a place in a file.
    pub fn at(&mut self, severity: Severity, code: &'static str, file: &str, at: Pos, text: impl Into<String>) {
        self.findings.push(Finding {
            file: Some(file.to_owned()),
            line: Some(at.line),
            col: Some(at.col),
            severity,
            code,
            text: text.into(),
        });
    }

    /// An error of the mod as a whole, or of a file.
    pub fn error(&mut self, code: &'static str, file: Option<&str>, text: impl Into<String>) {
        self.add(Severity::Error, code, file, text);
    }

    /// A warning of the mod as a whole, or of a file.
    pub fn warning(&mut self, code: &'static str, file: Option<&str>, text: impl Into<String>) {
        self.add(Severity::Warning, code, file, text);
    }

    /// A finding of a compiler's message, `"<file>:<line>:<col>: <message>"` (the game's compiler's form), placed
    /// where it says.
    pub fn compiler(&mut self, code: &'static str, file: &str, message: &str) {
        let place = message.strip_prefix(file).and_then(|r| r.strip_prefix(':')).and_then(|r| {
            let (line, r) = r.split_once(':')?;
            let (col, text) = r.split_once(": ")?;
            Some((line.parse().ok()?, col.parse().ok()?, text))
        });
        match place {
            Some((line, col, text)) => self.at(Severity::Error, code, file, Pos { line, col }, text),
            None => {
                let text = message.strip_prefix(file).and_then(|r| r.strip_prefix(": ")).unwrap_or(message);
                self.error(code, Some(file), text);
            }
        }
    }

    /// How many findings are that bad.
    #[must_use]
    pub fn count(&self, severity: Severity) -> usize {
        self.findings.iter().filter(|f| f.severity == severity).count()
    }

    /// Each finding as a line for a person (kept as notes with `--output json`).
    pub fn print(&self, out: &mut Out) {
        for f in &self.findings {
            out.line(line_of(f));
        }
    }

    /// The findings as `--output json`'s list.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        serde_json::to_value(&self.findings).unwrap_or_default()
    }
}

/// A finding as a person reads it: `error: src/main.ts:3:7: ...`.
fn line_of(f: &Finding) -> String {
    let what = match f.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Hint => "hint",
    };
    match (&f.file, f.line, f.col) {
        (Some(file), Some(l), Some(c)) => format!("{what}: {file}:{l}:{c}: {}", f.text),
        (Some(file), Some(l), None) => format!("{what}: {file}:{l}: {}", f.text),
        (Some(file), None, _) => format!("{what}: {file}: {}", f.text),
        (None, ..) => format!("{what}: {}", f.text),
    }
}

/// A place in a source: its line and column, from 1 (the column in characters).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pos {
    /// The line.
    pub line: u32,
    /// The column.
    pub col: u32,
}

impl Pos {
    /// The place of a byte offset in `src` (an offset inside a character, or past the end, is taken at the character
    /// or the end).
    #[must_use]
    pub fn of(src: &str, offset: u32) -> Self {
        let at = (offset as usize).min(src.len());
        let at = (0..=at).rev().find(|&i| src.is_char_boundary(i)).unwrap_or(0);
        let before = &src[..at];
        let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
        let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        Self { line: u32::try_from(line).unwrap_or(u32::MAX), col: u32::try_from(col).unwrap_or(u32::MAX) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compilers_message_is_placed_where_it_says() {
        let mut r = Report::default();
        r.compiler("compile", "src/main.ts", "src/main.ts:3:7: Unexpected token");
        r.compiler("compile", "src/a.ts", "src/a.ts: a NUL byte in the source");
        assert_eq!(r.findings[0].line, Some(3));
        assert_eq!(r.findings[0].col, Some(7));
        assert_eq!(r.findings[0].text, "Unexpected token");
        assert_eq!(r.findings[1].line, None);
        assert_eq!(r.findings[1].text, "a NUL byte in the source");
        assert_eq!(line_of(&r.findings[0]), "error: src/main.ts:3:7: Unexpected token");
    }

    #[test]
    fn a_place_is_counted_in_characters() {
        assert_eq!(Pos::of("ab\ncé d", 7), Pos { line: 2, col: 4 });
        assert_eq!(Pos::of("x", 99), Pos { line: 1, col: 2 });
    }
}
