//! What a mod's module imports and uses of the API, read with the game compiler's parser (oxc) without running it:
//! its imports and re-exports (the parser's module record), each binding an import makes, and each place a binding
//! of the API is used with the member chain written after it (`game.flags.set(...)`, `update.on(...)`), from the
//! parser's tokens, so a comment or a string is never code.
//!
//! This is a reading, not a type checker: a binding copied to another name, or a namespace passed around and used
//! elsewhere, is not followed. `mod check` says "seems" for that reason, and a call the scan misses still fails in the
//! game with a `PermissionError`.

use oxc_allocator::Allocator;
use oxc_diagnostics::Severity;
use oxc_parser::config::TokensParserConfig;
use oxc_parser::{Kind, Parser};
use oxc_syntax::module_record::ImportImportName;

use crate::report::Pos;

/// One import or re-export of a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Import {
    /// The specifier as written (`"claysong/game"`, `"./x.js"`).
    pub specifier: String,
    /// Where the specifier is (its byte offset).
    pub at: u32,
    /// `import type` (or `export type ... from`): nothing of it is loaded.
    pub type_only: bool,
    /// It says `with { type: "json" }`.
    pub json: bool,
}

/// What a binding of an import is of its module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Imported {
    /// `import x from`.
    Default,
    /// `import * as x from`.
    Namespace,
    /// `import { name as x } from`.
    Name(String),
}

/// A binding an import makes (type-only ones left out).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    /// The module's specifier.
    pub specifier: String,
    /// What it is of the module.
    pub imported: Imported,
    /// Its local name.
    pub local: String,
}

/// A use of a binding: the member chain written after it, and what follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Use {
    /// The binding's index in [`Scan::bindings`].
    pub binding: usize,
    /// The members after it (`flags.set` of `game.flags.set`: `["flags", "set"]`).
    pub members: Vec<String>,
    /// Where the binding's name is (its byte offset).
    pub at: u32,
    /// It is called with no arguments: `(` then `)` right after the chain.
    pub called_empty: bool,
    /// The string literal its call starts with, alone or before a `,` (`files.text("data/a.json")`).
    pub first_literal: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct Tok {
    kind: Kind,
    start: u32,
    end: u32,
}

/// A module read.
#[derive(Debug)]
pub(crate) struct Scan {
    src: String,
    /// Its imports and re-exports, in the order of their place.
    pub imports: Vec<Import>,
    /// The bindings its imports make.
    pub bindings: Vec<Binding>,
    toks: Vec<Tok>,
    /// The import and re-export statements' spans: a binding's own import is not a use of it.
    statements: Vec<(u32, u32)>,
}

impl Scan {
    /// The module `rel` (its name in the mod, which says whether it is TypeScript) of source `src`; the first syntax
    /// error the parser finds, as `"<rel>:<line>:<col>: <message>"`.
    pub fn read(src: &str, rel: &str) -> Result<Self, String> {
        let allocator = Allocator::default();
        let ty = script::ts::source_type(rel, false);
        let ret = Parser::new(&allocator, src, ty).with_config(TokensParserConfig).parse();
        if let Some(d) = ret.diagnostics.iter().find(|d| d.severity == Severity::Error) {
            let at = d.labels.first().map_or(0, |l| l.offset());
            let p = Pos::of(src, at);
            return Err(format!("{rel}:{}:{}: {}", p.line, p.col, d.message));
        }
        let mr = &ret.module_record;
        let mut imports = Vec::new();
        let mut statements = Vec::new();
        for (spec, reqs) in &mr.requested_modules {
            for r in reqs {
                let tail = src.get(r.span.end as usize..r.statement_span.end as usize).unwrap_or("");
                imports.push(Import {
                    specifier: spec.as_str().to_owned(),
                    at: r.span.start,
                    type_only: r.is_type,
                    json: tail.contains("json") && tail.contains("type"),
                });
                statements.push((r.statement_span.start, r.statement_span.end));
            }
        }
        imports.sort_by_key(|i| i.at);
        statements.sort_unstable();
        let bindings = mr
            .import_entries
            .iter()
            .filter(|e| !e.is_type)
            .map(|e| Binding {
                specifier: e.module_request.name.as_str().to_owned(),
                imported: match &e.import_name {
                    ImportImportName::Name(n) => Imported::Name(n.name.as_str().to_owned()),
                    ImportImportName::NamespaceObject => Imported::Namespace,
                    ImportImportName::Default(_) => Imported::Default,
                },
                local: e.local_name.name.as_str().to_owned(),
            })
            .collect();
        let toks = ret.tokens.iter().map(|t| Tok { kind: t.kind(), start: t.start(), end: t.end() }).collect();
        Ok(Self { src: src.to_owned(), imports, bindings, toks, statements })
    }

    /// The place of a byte offset.
    #[must_use]
    pub fn pos(&self, at: u32) -> Pos {
        Pos::of(&self.src, at)
    }

    fn text(&self, t: Tok) -> &str {
        self.src.get(t.start as usize..t.end as usize).unwrap_or("")
    }

    fn kind(&self, i: usize) -> Kind {
        self.toks.get(i).map_or(Kind::Eof, |t| t.kind)
    }

    fn in_statement(&self, at: u32) -> bool {
        let i = self.statements.partition_point(|&(s, _)| s <= at);
        i > 0 && at < self.statements[i - 1].1
    }

    /// A string literal token's value (its quotes taken off; an escape left as written).
    fn literal(&self, i: usize) -> Option<String> {
        let t = *self.toks.get(i)?;
        if t.kind != Kind::Str {
            return None;
        }
        let s = self.text(t);
        Some(s.get(1..s.len().saturating_sub(1)).unwrap_or("").to_owned())
    }

    /// Each use of each binding, in the order of the source.
    #[must_use]
    pub fn uses(&self) -> Vec<Use> {
        let mut out = Vec::new();
        for (i, t) in self.toks.iter().enumerate() {
            if t.kind != Kind::Ident || self.in_statement(t.start) {
                continue;
            }
            if i > 0 && matches!(self.kind(i - 1), Kind::Dot | Kind::QuestionDot) {
                continue;
            }
            let name = self.text(*t);
            let Some(binding) = self.bindings.iter().position(|b| b.local == name) else { continue };
            let mut members = Vec::new();
            let mut j = i + 1;
            while matches!(self.kind(j), Kind::Dot | Kind::QuestionDot) && self.kind(j + 1).is_identifier_name() {
                members.push(self.text(self.toks[j + 1]).to_owned());
                j += 2;
            }
            let called = self.kind(j) == Kind::LParen;
            let first_literal = (called && matches!(self.kind(j + 2), Kind::RParen | Kind::Comma))
                .then(|| self.literal(j + 1))
                .flatten();
            out.push(Use {
                binding,
                members,
                at: t.start,
                called_empty: called && self.kind(j + 1) == Kind::RParen,
                first_literal,
            });
        }
        out
    }

    /// Where a loop that cannot end starts: `while (true)`, `while (1)`, `for (;;)`.
    #[must_use]
    pub fn endless_loops(&self) -> Vec<u32> {
        let mut out = Vec::new();
        for (i, t) in self.toks.iter().enumerate() {
            let endless = match t.kind {
                Kind::While => {
                    self.kind(i + 1) == Kind::LParen
                        && self.kind(i + 3) == Kind::RParen
                        && (self.kind(i + 2) == Kind::True
                            || (self.kind(i + 2) == Kind::Decimal && self.text(self.toks[i + 2]) == "1"))
                }
                Kind::For => {
                    self.kind(i + 1) == Kind::LParen
                        && self.kind(i + 2) == Kind::Semicolon
                        && self.kind(i + 3) == Kind::Semicolon
                        && self.kind(i + 4) == Kind::RParen
                }
                _ => false,
            };
            if endless {
                out.push(t.start);
            }
        }
        out
    }

    /// The string literals that are URLs (`ws:`, `wss:`, `http:`, `https:`), with where each is.
    #[must_use]
    pub fn urls(&self) -> Vec<(String, u32)> {
        (0..self.toks.len())
            .filter_map(|i| {
                let s = self.literal(i)?;
                let scheme = s.split_once("://")?.0.to_ascii_lowercase();
                matches!(scheme.as_str(), "ws" | "wss" | "http" | "https").then(|| (s, self.toks[i].start))
            })
            .collect()
    }

    /// Whether a method of that name is called anywhere (`.name(`).
    #[must_use]
    pub fn calls_method(&self, name: &str) -> bool {
        (1..self.toks.len()).any(|i| {
            self.kind(i - 1) == Kind::Dot && self.text(self.toks[i]) == name && self.kind(i + 1) == Kind::LParen
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_bindings_and_uses() {
        let src = "import player from \"claysong/player\";\n\
                   import { flags, update as u } from \"claysong/game\";\n\
                   import type { Actor } from \"claysong/actors\";\n\
                   import * as files from \"claysong/files\";\n\
                   import data from \"./data/a.json\" with { type: \"json\" };\n\
                   export { x } from \"./x.js\";\n\
                   // player.set()\n\
                   const s = \"player.set(1)\";\n\
                   u.on(() => { if (flags.get(\"X\")) player?.set({ life: 4 }); });\n\
                   files.text(\"data/b.txt\");\n";
        let s = Scan::read(src, "src/main.ts").expect("it parses");
        let specs: Vec<(&str, bool, bool)> =
            s.imports.iter().map(|i| (i.specifier.as_str(), i.type_only, i.json)).collect();
        assert_eq!(
            specs,
            [
                ("claysong/player", false, false),
                ("claysong/game", false, false),
                ("claysong/actors", true, false),
                ("claysong/files", false, false),
                ("./data/a.json", false, true),
                ("./x.js", false, false),
            ]
        );
        assert!(s.bindings.iter().any(|b| b.local == "u" && b.imported == Imported::Name("update".into())));
        assert!(!s.bindings.iter().any(|b| b.local == "Actor"));
        let uses: Vec<(String, Vec<String>)> =
            s.uses().into_iter().map(|u| (s.bindings[u.binding].local.clone(), u.members)).collect();
        assert_eq!(
            uses,
            [
                ("u".to_string(), vec!["on".to_string()]),
                ("flags".to_string(), vec!["get".to_string()]),
                ("player".to_string(), vec!["set".to_string()]),
                ("files".to_string(), vec!["text".to_string()]),
            ]
        );
        let text = s.uses().into_iter().find(|u| s.bindings[u.binding].local == "files").expect("files.text");
        assert_eq!(text.first_literal.as_deref(), Some("data/b.txt"));
        assert_eq!(s.pos(text.at).line, 10);
    }

    #[test]
    fn loops_urls_and_a_syntax_error() {
        let s = Scan::read("while (true) {}\nfor (;;) {}\nconst u = 'wss://a.example.org/x';\n", "a.js").expect("ok");
        assert_eq!(s.endless_loops().len(), 2);
        assert_eq!(s.urls(), [("wss://a.example.org/x".to_string(), 38)]);
        let e = Scan::read("let = ;\n", "src/a.ts").expect_err("a syntax error");
        assert!(e.starts_with("src/a.ts:1:"), "{e}");
    }
}
