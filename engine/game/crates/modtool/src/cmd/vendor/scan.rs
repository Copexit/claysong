//! What a script imports, and what kind of module it is, read with the compiler's parser (oxc, as `script::ts`
//! parses it). Nothing is run: a package's code is only ever read.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, Expression, ImportAttributeKey, ImportOrExportKind, ObjectPropertyKind, PropertyKey, Statement,
    StringLiteral, WithClause,
};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

/// Node's globals, which the game does not have: a package that reads one works only behind a check.
const NODE_GLOBALS: &[&str] = &["Buffer", "__dirname", "__filename", "global", "process", "require", "setImmediate"];

/// One static import's (or `export ... from`'s) specifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Import {
    /// The specifier, its escapes undone.
    pub spec: String,
    /// Where its text is in the source, between the quotes (bytes).
    pub inner: (usize, usize),
    /// Whether it says `with { type: "json" }`.
    pub json: bool,
    /// Whether it is TypeScript's `import type` or `export type`, which the compiled module does not have.
    pub type_only: bool,
}

/// What kind of module a file is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shape {
    /// An ES module (`import`, `export`), or a script with neither and no CommonJS: the game loads either as it is.
    Module,
    /// CommonJS: `module.exports`, `exports.x`.
    CommonJs(CommonJs),
}

/// A CommonJS file's exports, as far as reading it (never running it) sees them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CommonJs {
    /// The names it assigns at its top level: `exports.x = `, `module.exports.x = `, `module.exports = { x }`,
    /// `Object.defineProperty(exports, "x", ...)`.
    pub named: BTreeSet<String>,
    /// Whether it marks itself `__esModule` (an ES module a compiler made CommonJS: its default is `exports.default`).
    pub es_module: bool,
    /// Whether it calls `require`.
    pub requires: bool,
}

/// A script, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scanned {
    /// Its static imports and `export ... from`s, in source order.
    pub imports: Vec<Import>,
    /// Its `import(...)`s: the specifier when it is a string, else `None`.
    pub dynamic: Vec<Option<String>>,
    /// What kind of module it is.
    pub shape: Shape,
    /// Node's globals it reads without declaring them.
    pub node_globals: BTreeSet<String>,
}

/// `src` (named `filename`, parsed as `ty`) read: its imports and its shape, or its first syntax error.
pub(crate) fn scan(src: &str, filename: &str, ty: SourceType) -> Result<Scanned, String> {
    catch_unwind(AssertUnwindSafe(|| scan_inner(src, filename, ty)))
        .unwrap_or_else(|_| Err(format!("{filename}: the parser failed on it (an internal error of oxc)")))
}

fn scan_inner(src: &str, filename: &str, ty: SourceType) -> Result<Scanned, String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, src, ty).parse();
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        let (at, why) = parsed.diagnostics.errors().next().map_or((0, "it does not parse".into()), |d| {
            (d.labels.first().map_or(0, |l| l.offset()), d.message.to_string())
        });
        let line = src.get(..at as usize).map_or(1, |b| b.matches('\n').count() + 1);
        return Err(format!("{filename}:{line}: {why}"));
    }
    let mut imports = Vec::new();
    for st in &parsed.program.body {
        let (source, with, kind) = match st {
            Statement::ImportDeclaration(d) => (Some(&d.source), d.with_clause.as_deref(), d.import_kind),
            Statement::ExportAllDeclaration(d) => (Some(&d.source), d.with_clause.as_deref(), d.export_kind),
            Statement::ExportFromDeclaration(d) => (Some(&d.source), d.with_clause.as_deref(), d.export_kind),
            _ => (None, None, ImportOrExportKind::Value),
        };
        let Some(source) = source else { continue };
        let mut import = import_of(src, filename, source, with)?;
        import.type_only = kind == ImportOrExportKind::Type;
        imports.push(import);
    }
    let dynamic = parsed
        .module_record
        .dynamic_imports
        .iter()
        .map(|d| {
            let text = src.get(d.module_request.start as usize..d.module_request.end as usize).unwrap_or("");
            let quoted = text.len() >= 2 && (text.starts_with('"') || text.starts_with('\''));
            quoted.then(|| text[1..text.len() - 1].to_owned()).filter(|s| !s.contains('\\'))
        })
        .collect();
    let semantic = SemanticBuilder::new().build(&parsed.program).semantic;
    let free: BTreeSet<&str> = semantic.scoping().root_unresolved_references().keys().map(|k| k.as_str()).collect();
    let node_globals = NODE_GLOBALS.iter().filter(|g| free.contains(*g)).map(|g| (*g).to_owned()).collect();
    let shape = if parsed.module_record.has_module_syntax || !(free.contains("module") || free.contains("exports")) {
        Shape::Module
    } else {
        let mut cjs = CommonJs { requires: free.contains("require"), ..CommonJs::default() };
        for st in &parsed.program.body {
            if let Statement::ExpressionStatement(e) = st {
                exports_of(&e.expression, &mut cjs);
            }
        }
        Shape::CommonJs(cjs)
    };
    Ok(Scanned { imports, dynamic, shape, node_globals })
}

fn import_of(
    src: &str,
    filename: &str,
    source: &StringLiteral<'_>,
    with: Option<&WithClause<'_>>,
) -> Result<Import, String> {
    let (start, end) = (source.span.start as usize, source.span.end as usize);
    let quoted = src.get(start..end).is_some_and(|t| t.len() >= 2 && (t.starts_with('"') || t.starts_with('\'')));
    let spec = source.value.as_str().filter(|_| quoted);
    let Some(spec) = spec else {
        return Err(format!("{filename}: an import's specifier is not a plain string"));
    };
    let json = with.is_some_and(|w| {
        w.with_entries.iter().any(|a| {
            let key = match &a.key {
                ImportAttributeKey::Identifier(i) => i.name.as_str(),
                ImportAttributeKey::StringLiteral(s) => s.value.as_str().unwrap_or(""),
            };
            key == "type" && a.value.value.as_str() == Some("json")
        })
    });
    Ok(Import { spec: spec.to_owned(), inner: (start + 1, end - 1), json, type_only: false })
}

/// Whether `e` is `exports` or `module.exports`.
fn is_exports(e: &Expression<'_>) -> bool {
    e.is_specific_id("exports") || e.is_specific_member_access("module", "exports")
}

/// The exports a top-level expression of a CommonJS file makes, into `cjs`.
fn exports_of(e: &Expression<'_>, cjs: &mut CommonJs) {
    match e.without_parentheses() {
        Expression::AssignmentExpression(a) => {
            if let Some(m) = a.left.as_member_expression() {
                if is_exports(m.object()) {
                    if let Some(name) = m.static_property_name().and_then(|n| n.as_str()) {
                        name_export(name, cjs);
                    }
                } else if m.is_specific_member_access("module", "exports")
                    && let Expression::ObjectExpression(o) = a.right.without_parentheses()
                {
                    for p in &o.properties {
                        if let ObjectPropertyKind::ObjectProperty(p) = p {
                            match &p.key {
                                PropertyKey::StaticIdentifier(id) => name_export(id.name.as_str(), cjs),
                                PropertyKey::StringLiteral(s) => {
                                    if let Some(name) = s.value.as_str() {
                                        name_export(name, cjs);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            // (`exports.a = exports.b = void 0`, as TypeScript writes it)
            exports_of(&a.right, cjs);
        }
        Expression::SequenceExpression(s) => {
            for e in &s.expressions {
                exports_of(e, cjs);
            }
        }
        Expression::CallExpression(c) if c.callee.is_specific_member_access("Object", "defineProperty") => {
            let target = c.arguments.first().and_then(Argument::as_expression);
            if target.is_some_and(is_exports)
                && let Some(Argument::StringLiteral(s)) = c.arguments.get(1)
                && let Some(name) = s.value.as_str()
            {
                name_export(name, cjs);
            }
        }
        _ => {}
    }
}

fn name_export(name: &str, cjs: &mut CommonJs) {
    if name == "__esModule" {
        cjs.es_module = true;
    } else if is_plain_name(name) {
        cjs.named.insert(name.to_owned());
    }
}

/// The words a binding may not be named (ES2023's reserved words, strict mode's too).
const RESERVED: &[&str] = &[
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "eval",
    "arguments",
];

/// A name that can be a module's own binding: ASCII letters, digits, `_` and `$`, not a reserved word, not the
/// converted module's own `__cjs`.
fn is_plain_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !RESERVED.contains(&name)
        && name != "__cjs"
}

/// A CommonJS file that requires nothing, as an ES module: its code runs as it did in a function of `module` and
/// `exports` with `this` the exports; `module.exports` is the default export (`exports.default` when it marks itself
/// `__esModule`), and each name it is seen to export a named export, read when it has run.
pub(crate) fn module_of_commonjs(src: &str, cjs: &CommonJs) -> String {
    // (a `#!` line is only allowed first in a file)
    let body = if src.starts_with("#!") { src.find('\n').map_or("", |i| &src[i..]) } else { src };
    let mut out = String::with_capacity(body.len() + 256);
    out.push_str("// (mod vendor: this CommonJS file made an ES module; its code is as it was)\n");
    out.push_str("const __cjs = { exports: {} };\n(function (module, exports) {\n");
    out.push_str(body);
    out.push_str("\n}).call(__cjs.exports, __cjs, __cjs.exports);\n");
    if cjs.es_module {
        out.push_str(
            "export default __cjs.exports && __cjs.exports.__esModule ? __cjs.exports.default : __cjs.exports;\n",
        );
    } else {
        out.push_str("export default __cjs.exports;\n");
    }
    if !cjs.named.is_empty() {
        let names: Vec<&str> = cjs.named.iter().map(String::as_str).collect();
        out.push_str(&format!("export const {{ {} }} = __cjs.exports;\n", names.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_by_span_with_their_kind() {
        let src = "import a from 'a';\nimport type { T } from \"t\";\nexport * from \"./b.js\";\n\
                   export { c } from 'c';\nimport d from './d.json' with { type: 'json' };\nconst e = import('e');\n";
        let s = scan(src, "x.ts", SourceType::ts()).unwrap();
        let specs: Vec<&str> = s.imports.iter().map(|i| i.spec.as_str()).collect();
        assert_eq!(specs, ["a", "t", "./b.js", "c", "./d.json"]);
        assert_eq!(&src[s.imports[0].inner.0..s.imports[0].inner.1], "a");
        assert!(s.imports[1].type_only && !s.imports[0].type_only);
        assert!(s.imports[4].json && !s.imports[0].json);
        assert_eq!(s.dynamic, [Some("e".to_owned())]);
        assert_eq!(s.shape, Shape::Module);
    }

    #[test]
    fn commonjs_and_its_exports() {
        let src = "\"use strict\";\nObject.defineProperty(exports, \"__esModule\", { value: true });\n\
                   exports.b = exports.a = void 0;\nexports.a = 1;\nmodule.exports.c = 2;\nexports.default = 3;\n";
        let s = scan(src, "x.js", SourceType::mjs()).unwrap();
        let Shape::CommonJs(c) = s.shape else { panic!("CommonJS") };
        assert!(c.es_module && !c.requires);
        assert_eq!(c.named.iter().collect::<Vec<_>>(), ["a", "b", "c"]);
        let s = scan("module.exports = { x, 'y': 1, z() {} };\n", "y.js", SourceType::mjs()).unwrap();
        let Shape::CommonJs(c) = s.shape else { panic!("CommonJS") };
        assert_eq!(c.named.iter().collect::<Vec<_>>(), ["x", "y", "z"]);
        let s = scan("const m = require('m');\nmodule.exports = m;\n", "z.js", SourceType::mjs()).unwrap();
        assert!(matches!(s.shape, Shape::CommonJs(CommonJs { requires: true, .. })));
        assert!(s.node_globals.contains("require"));
    }

    #[test]
    fn a_commonjs_module_made_parses() {
        let src = "#!/usr/bin/env node\nexports.a = 1;\nexports.class = 2;\n// the end";
        let Shape::CommonJs(c) = scan(src, "x.js", SourceType::mjs()).unwrap().shape else { panic!("CommonJS") };
        let made = module_of_commonjs(src, &c);
        let again = scan(&made, "x.js", SourceType::mjs()).unwrap();
        assert_eq!(again.shape, Shape::Module);
        assert!(made.contains("export const { a } = __cjs.exports;"), "{made}");
    }
}
