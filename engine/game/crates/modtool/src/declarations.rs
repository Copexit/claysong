//! A library mod's published declarations, `mod.d.ts` (spec 9.8; docs/modding/mods-together.md): what a dependent's
//! TypeScript sees of `import { f } from "mod:owner/name"`. Every name in the manifest's `exports` is a function the
//! entry module exports; a call to it crosses between mods through the host, so it is asynchronous: each return type
//! `R` becomes `Promise<Awaited<R>>`.
//!
//! The port of the old tools' `lib/declarations.js`, which ran tsc. Here each module's declarations are made with
//! oxc's isolated declarations (the compiler's own parser and AST, no TypeScript needed): what a declaration file can
//! say of a module from its text alone. So an export's types must be written where oxc cannot infer them from its body
//! (its parameters, and its return type unless it returns a literal or an annotated value): each one it cannot say is
//! a problem naming the place, and nothing is written. Each export's signatures are read from those declarations,
//! through `export { a as b } from "./x.js"` and `export * from` into the modules they name.
//!
//! The imports of other packages the declarations need (`"claysong"`'s `Value`) go inside the module's block; a type
//! the library declares in its own files is named, not carried, so a library's exports should take and return the
//! API's types or types written inline.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use api::manifest::ModManifest;
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Comment, Declaration, Function, ImportOrExportKind, Program, Statement, TSTypeAnnotation, VariableDeclaration,
};
use oxc_codegen::{Codegen, Context, Gen};
use oxc_diagnostics::Severity;
use oxc_isolated_declarations::{IsolatedDeclarations, IsolatedDeclarationsOptions};
use oxc_parser::Parser;
use oxc_span::{GetSpan, Span};

use crate::error::{Error, Result};
use crate::report::Pos;

/// The file, beside the manifest (`mod.toml`).
pub(crate) const FILE: &str = "mod.d.ts";

/// A module read: no deeper re-exports than this.
const DEPTH_MAX: usize = 32;

/// One signature: `<T>`, the parameters (without their parentheses) and the return type.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sig {
    type_params: String,
    params: String,
    ret: String,
}

/// A name a module declares: its signatures (none: not a function), its documentation, and what oxc could not say of
/// it.
#[derive(Debug, Clone, Default)]
struct Local {
    sigs: Vec<Sig>,
    doc: String,
    problems: Vec<String>,
}

/// What a module exports by a name.
#[derive(Debug, Clone)]
enum Export {
    /// One of its own names.
    Local(String),
    /// A name of another module.
    From { spec: String, name: String },
}

/// A module's declarations, as the search reads them.
#[derive(Debug, Default)]
struct Module {
    locals: BTreeMap<String, Local>,
    exports: BTreeMap<String, Export>,
    stars: Vec<String>,
    imports: Vec<String>,
}

/// A node printed by oxc's code generator, on one line.
fn print<T: Gen>(node: &T) -> String {
    let mut p = Codegen::new();
    node.print(&mut p, Context::default().with_typescript());
    one_line(&p.into_source_text())
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A JSDoc comment's text without its `*`s, its tags left out.
fn jsdoc(src: &str, c: &Comment) -> String {
    let text = c.content_span().source_text(src);
    let text = text.strip_prefix('*').unwrap_or(text);
    let lines: Vec<&str> = text
        .lines()
        .map(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix('*').unwrap_or(t);
            t.strip_prefix(' ').unwrap_or(t)
        })
        .take_while(|l| !l.trim_start().starts_with('@'))
        .collect();
    lines.join("\n").trim().to_owned()
}

/// A function's signature, `None` when its return type could not be said.
fn sig_of_function(f: &Function<'_>) -> Option<Sig> {
    Some(Sig {
        type_params: f.type_parameters.as_ref().map(|t| print(&**t)).unwrap_or_default(),
        params: print(&*f.params),
        ret: print(&f.return_type.as_ref()?.type_annotation),
    })
}

/// A variable's signature when its type is a function's (`const f: (a: number) => string`).
fn sig_of_type(t: &TSTypeAnnotation<'_>) -> Option<Sig> {
    let oxc_ast::ast::TSType::TSFunctionType(f) = &t.type_annotation else { return None };
    Some(Sig {
        type_params: f.type_parameters.as_ref().map(|t| print(&**t)).unwrap_or_default(),
        params: print(&*f.params),
        ret: print(&f.return_type.type_annotation),
    })
}

/// Module `rel`'s declarations; the problems of oxc's are kept with the names they are in.
fn read_module(src: &str, rel: &str) -> Result<Module> {
    let allocator = Allocator::default();
    let ty = script::ts::source_type(rel, false);
    let parsed = Parser::new(&allocator, src, ty).parse();
    if let Some(d) = parsed.diagnostics.iter().find(|d| d.severity == Severity::Error) {
        let p = Pos::of(src, d.labels.first().map_or(0, |l| l.offset()));
        return Err(Error::Failed(format!("{rel}:{}:{}: {}", p.line, p.col, d.message)));
    }
    let made = IsolatedDeclarations::new(&allocator, IsolatedDeclarationsOptions { strip_internal: false })
        .build(&parsed.program);
    let faults: Vec<(u32, String)> = made
        .diagnostics
        .iter()
        .map(|d| {
            let at = d.labels.first().map_or(0, |l| l.offset());
            let p = Pos::of(src, at);
            (at, format!("{rel}:{}:{}: {}", p.line, p.col, d.message))
        })
        .collect();
    let mut m = Module::default();
    Reading { src, program: &made.program, faults: &faults, module: &mut m }.statements();
    Ok(m)
}

/// One module's declarations being read.
struct Reading<'r, 'a> {
    src: &'r str,
    program: &'r Program<'a>,
    faults: &'r [(u32, String)],
    module: &'r mut Module,
}

impl Reading<'_, '_> {
    fn doc(&self, start: u32) -> String {
        self.program
            .comments
            .iter()
            .rfind(|c| c.is_jsdoc() && c.attached_to == start)
            .map(|c| jsdoc(self.src, c))
            .unwrap_or_default()
    }

    fn problems(&self, span: Span) -> Vec<String> {
        self.faults.iter().filter(|(at, _)| (span.start..span.end).contains(at)).map(|(_, t)| t.clone()).collect()
    }

    /// A name declared by a statement spanning `span`, exported or not.
    fn local(&mut self, name: &str, sig: Option<Sig>, span: Span, exported: bool) {
        let (doc, problems) = (self.doc(span.start), self.problems(span));
        let l = self.module.locals.entry(name.to_owned()).or_default();
        l.sigs.extend(sig);
        if l.doc.is_empty() {
            l.doc = doc;
        }
        for p in problems {
            if !l.problems.contains(&p) {
                l.problems.push(p);
            }
        }
        if exported {
            self.module.exports.insert(name.to_owned(), Export::Local(name.to_owned()));
        }
    }

    /// A function (one signature of it: an overload is a statement of its own).
    fn function(&mut self, name: &str, f: &Function<'_>, span: Span, exported: bool) {
        let sig = sig_of_function(f);
        let missing = sig.is_none();
        self.local(name, sig, span, exported);
        // (oxc says why where it cannot say a return type; this is for a case it does not name)
        if missing
            && let Some(l) = self.module.locals.get_mut(name)
            && l.problems.is_empty()
        {
            l.problems.push(format!("its return type cannot be said from its text: write it ({name})"));
        }
    }

    fn variables(&mut self, v: &VariableDeclaration<'_>, span: Span, exported: bool) {
        for d in &v.declarations {
            let Some(name) = d.id.get_identifier_name() else { continue };
            let sig = d.type_annotation.as_deref().and_then(sig_of_type);
            self.local(name.as_str(), sig, span, exported);
        }
    }

    fn declaration(&mut self, d: &Declaration<'_>, span: Span, exported: bool) {
        let name = match d {
            Declaration::FunctionDeclaration(f) => {
                if let Some(id) = &f.id {
                    self.function(id.name.as_str(), f, span, exported);
                }
                return;
            }
            Declaration::VariableDeclaration(v) => return self.variables(v, span, exported),
            Declaration::ClassDeclaration(c) => c.id.as_ref().map(|i| i.name.as_str()),
            Declaration::TSTypeAliasDeclaration(t) => Some(t.id.name.as_str()),
            Declaration::TSInterfaceDeclaration(t) => Some(t.id.name.as_str()),
            Declaration::TSEnumDeclaration(t) => Some(t.id.name.as_str()),
            _ => None,
        };
        if let Some(n) = name {
            self.local(n, None, span, exported);
        }
    }

    fn statements(mut self) {
        let program = self.program;
        for st in &program.body {
            let span = st.span();
            match st {
                Statement::ImportDeclaration(i) => {
                    if i.source.value.as_str().is_some_and(|s| !s.starts_with('.')) {
                        let text = print(st);
                        self.module.imports.push(if text.ends_with(';') { text } else { format!("{text};") });
                    }
                }
                Statement::ExportAllDeclaration(e) => {
                    if e.exported.is_none()
                        && let Some(s) = e.source.value.as_str()
                    {
                        self.module.stars.push(s.to_owned());
                    }
                }
                Statement::ExportDeclaration(e) => self.declaration(&e.declaration, span, true),
                Statement::ExportNamedDeclaration(e) => {
                    if matches!(e.export_kind, ImportOrExportKind::Type) {
                        continue;
                    }
                    for s in e.specifiers.iter().filter(|s| !matches!(s.export_kind, ImportOrExportKind::Type)) {
                        let local = s.local.name().as_str().to_owned();
                        self.module.exports.insert(s.exported.name().as_str().to_owned(), Export::Local(local));
                    }
                }
                Statement::ExportFromDeclaration(e) => {
                    let Some(spec) = e.source.value.as_str() else { continue };
                    if matches!(e.export_kind, ImportOrExportKind::Type) {
                        continue;
                    }
                    for s in e.specifiers.iter().filter(|s| !matches!(s.export_kind, ImportOrExportKind::Type)) {
                        let name = s.local.name().as_str().to_owned();
                        self.module.exports.insert(
                            s.exported.name().as_str().to_owned(),
                            Export::From { spec: spec.to_owned(), name },
                        );
                    }
                }
                Statement::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        self.function(id.name.as_str(), f, span, false);
                    }
                }
                Statement::VariableDeclaration(v) => self.variables(v, span, false),
                other => {
                    if let Some(d) = other.as_declaration() {
                        self.declaration(d, span, false);
                    }
                }
            }
        }
    }
}

/// What an export was found to be.
#[derive(Debug, Clone)]
struct Found {
    sigs: Vec<Sig>,
    doc: String,
    problems: Vec<String>,
}

/// The modules of a mod's folder, read as the search reaches them.
struct Reader<'d> {
    dir: &'d Path,
    modules: BTreeMap<String, Option<Module>>,
    /// The imports of other packages in the modules an export was found in.
    imports: BTreeSet<String>,
    /// A module that does not read: its problem.
    faults: Vec<String>,
}

/// `spec` (relative) from module `from`, as a module of the mod (`a/b.ts`): the file it names, its `.js` read as the
/// `.ts` beside it as the game reads it; `None` when it leaves the folder or names no file.
fn target(dir: &Path, from: &str, spec: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for p in spec.split('/') {
        match p {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    let base = parts.join("/");
    let mut tries = vec![base.clone()];
    if let Some(stem) = base.strip_suffix(".js") {
        tries.splice(0..0, [format!("{stem}.ts"), format!("{stem}.tsx")]);
    } else if let Some(stem) = base.strip_suffix(".mjs") {
        tries.insert(0, format!("{stem}.mts"));
    } else {
        if !base.ends_with(".ts") && !base.ends_with(".tsx") && !base.ends_with(".mts") {
            tries.extend([format!("{base}.ts"), format!("{base}.tsx"), format!("{base}/index.ts")]);
        }
    }
    tries.into_iter().find(|t| dir.join(t).is_file())
}

impl Reader<'_> {
    fn module(&mut self, rel: &str) -> Option<&Module> {
        if !self.modules.contains_key(rel) {
            let read = std::fs::read_to_string(self.dir.join(rel))
                .map_err(|e| Error::Failed(format!("{rel}: {e}")))
                .and_then(|src| read_module(&src, rel));
            let m = match read {
                Ok(m) => Some(m),
                Err(e) => {
                    self.faults.push(e.to_string());
                    None
                }
            };
            self.modules.insert(rel.to_owned(), m);
        }
        self.modules.get(rel)?.as_ref()
    }

    /// The exported `name` of module `rel`, `None` when it exports no such name.
    fn exported(&mut self, rel: &str, name: &str, seen: &mut BTreeSet<String>) -> Option<Found> {
        if seen.len() > DEPTH_MAX || !seen.insert(format!("{rel}#{name}")) {
            return None;
        }
        let m = self.module(rel)?;
        let export = m.exports.get(name).cloned();
        let stars = m.stars.clone();
        let imports = m.imports.clone();
        let found = match export {
            Some(Export::Local(l)) => {
                let l = self.module(rel)?.locals.get(&l)?;
                Some(Found { sigs: l.sigs.clone(), doc: l.doc.clone(), problems: l.problems.clone() })
            }
            Some(Export::From { spec, name: n }) => {
                let to = spec.starts_with('.').then(|| target(self.dir, rel, &spec)).flatten()?;
                self.exported(&to, &n, seen)
            }
            None => stars.iter().filter(|s| s.starts_with('.')).find_map(|s| {
                let to = target(self.dir, rel, s)?;
                self.exported(&to, name, seen)
            }),
        };
        if found.is_some() {
            self.imports.extend(imports);
        }
        found
    }
}

/// A library's declarations: the text of `mod.d.ts`, or the problems that keep it from being written.
pub(crate) fn of_mod(dir: &Path, m: &ModManifest) -> Result<std::result::Result<String, Vec<String>>> {
    if m.exports.is_empty() {
        return Err(Error::Failed(
            "its manifest (mod.toml) has no \"exports\": only a library (a mod whose functions other mods call) has a mod.d.ts".into(),
        ));
    }
    let entry = m.entry.as_deref().unwrap_or_default().trim_start_matches("./");
    if !(entry.ends_with(".ts") || entry.ends_with(".mts")) || !dir.join(entry).is_file() {
        return Err(Error::Failed(format!(
            "the entry ({}) is not a TypeScript source of the mod: no declarations",
            if entry.is_empty() { "none" } else { entry }
        )));
    }
    let mut r = Reader { dir, modules: BTreeMap::new(), imports: BTreeSet::new(), faults: Vec::new() };
    let mut problems = Vec::new();
    let mut lines = Vec::new();
    for name in &m.exports {
        let found = r.exported(entry, name, &mut BTreeSet::new());
        problems.append(&mut r.faults);
        let Some(f) = found else {
            problems.push(format!(
                "its manifest's (mod.toml) \"exports\" names {name}, which the entry module ({entry}) does not export"
            ));
            continue;
        };
        if !f.problems.is_empty() {
            problems.extend(f.problems.into_iter().map(|p| format!("{name}: {p}")));
            continue;
        }
        if f.sigs.is_empty() {
            problems.push(format!(
                "its manifest's (mod.toml) \"exports\" names {name}, which is not a function (another mod calls an export)"
            ));
            continue;
        }
        if !f.doc.is_empty() {
            lines.push(format!("  /** {} */", f.doc.replace("*/", "* /").replace('\n', "\n   *  ")));
        }
        for s in &f.sigs {
            lines
                .push(format!("  export function {name}{}({}): Promise<Awaited<{}>>;", s.type_params, s.params, s.ret));
        }
    }
    if !problems.is_empty() {
        return Ok(Err(problems));
    }
    let mut body: String = r.imports.iter().map(|i| format!("  {i}\n")).collect();
    body.push_str(&lines.join("\n"));
    if !lines.is_empty() {
        body.push('\n');
    }
    Ok(Ok(format!(
        "// The published declarations of {} {}, written by Longshot.exe mod types --lib from its manifest's \"exports\".\n\
         // A call to another mod is asynchronous: each export returns a Promise (docs/modding/mods-together.md).\n\
         declare module \"mod:{}\" {{\n{body}}}\n",
        m.id, m.version, m.id
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    fn manifest(exports: &str) -> ModManifest {
        let text = format!(
            r#"{{"id": "me/lib", "name": "Lib", "version": "1.2.0", "api": "0.1", "runtime": "js",
               "entry": "src/main.ts", "game": {{"builds": ["*"]}}, "exports": {exports}}}"#
        );
        api::manifest::parse(text.as_bytes(), api::manifest::Reader::Player).expect("a manifest")
    }

    #[test]
    fn each_export_is_async_through_reexports() {
        let s = Scratch::new("decl");
        s.write(
            "src/main.ts",
            "import type { Value } from \"claysong\";\n\
             export { greet as hello } from \"./greet.js\";\n\
             export * from \"./more.js\";\n\
             /** Adds two numbers.\n * @param a one */\n\
             export function add(a: number, b: number): number { return a + b; }\n\
             export function add2<T>(a: T): T[] { return [a]; }\n\
             export const twice: (v: Value) => Value = (v) => v;\n\
             export const k = 5;\n\
             function inner(): void {}\n",
        );
        s.write("src/greet.ts", "export function greet(name: string): string { return `hi ${name}`; }\n");
        s.write("src/more.ts", "export async function later(): Promise<boolean> { return true; }\n");
        let m = manifest(r#"["add", "add2", "hello", "later", "twice"]"#);
        let text = of_mod(s.path(), &m).expect("read").expect("no problems");
        assert!(
            text.contains("declare module \"mod:me/lib\" {\n  import type { Value } from \"claysong\";\n"),
            "{text}"
        );
        assert!(text.contains("  /** Adds two numbers. */\n"), "{text}");
        assert!(text.contains("  export function add(a: number, b: number): Promise<Awaited<number>>;\n"), "{text}");
        assert!(text.contains("  export function add2<T>(a: T): Promise<Awaited<T[]>>;\n"), "{text}");
        assert!(text.contains("  export function hello(name: string): Promise<Awaited<string>>;\n"), "{text}");
        assert!(text.contains("  export function later(): Promise<Awaited<Promise<boolean>>>;\n"), "{text}");
        assert!(text.contains("  export function twice(v: Value): Promise<Awaited<Value>>;\n"), "{text}");

        let problems = of_mod(s.path(), &manifest(r#"["k", "inner", "nope"]"#)).expect("read").expect_err("problems");
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems[0].contains("k, which is not a function"), "{problems:?}");
        assert!(problems[1].contains("inner, which the entry module"), "{problems:?}");
    }

    #[test]
    fn an_export_whose_types_cannot_be_said_is_a_problem() {
        let s = Scratch::new("decl-untyped");
        s.write("src/main.ts", "export function f(a) { return a; }\n");
        let problems = of_mod(s.path(), &manifest(r#"["f"]"#)).expect("read").expect_err("problems");
        assert!(problems.iter().all(|p| p.starts_with("f: ")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("src/main.ts:1:")), "{problems:?}");
        assert!(of_mod(s.path(), &manifest("[]")).is_err(), "no exports: not a library");
    }
}
