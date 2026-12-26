//! The game's TypeScript compile (Modding API spec 7.2), oxc 0.157.0 called from Rust: types stripped, JSX for the
//! automatic runtime of `claysong/ui/jsx-runtime`, what is newer than ES2023 lowered, and a source map. A feature
//! lowered with one of oxc's runtime helpers imports it (`using`'s `@oxc-project/runtime/helpers/usingCtx`): the game
//! serves the helpers of [`HELPERS`] (third_party/oxc-runtime, embedded) and refuses a module that needs another.
//!
//! Its own crate so that two compile the same: `script::ts` (a mod's module as it loads, re-exported there) and the
//! api crate's build script, which compiles the script system mods' TypeScript ahead into the program
//! (`api::system::precompiled`), so the game loads their JavaScript with no compile at a start.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{EnvOptions, JsxOptions, JsxRuntime, TransformOptions, Transformer};

/// The compiler and its options, as the cache key and the log name them.
pub const VERSION: &str =
    "claysong_ts 2 (oxc 0.157.0; es2023, jsx automatic claysong/ui, source map, helpers usingCtx)";

/// The runtime helpers the game provides as modules.
pub const HELPERS: &[&str] = &["usingCtx"];

const USING_CTX: &str = include_str!("../../../../third_party/oxc-runtime/src/helpers/esm/usingCtx.js");

/// A runtime helper's module source by its specifier ("@oxc-project/runtime/helpers/usingCtx"), or `None`.
#[must_use]
pub fn helper(name: &str) -> Option<&'static str> {
    (name == "@oxc-project/runtime/helpers/usingCtx").then_some(USING_CTX)
}

/// The transform options: the old mod tools' `OXC_OPTIONS` as oxc-transform turned them into these: `{ target:
/// "es2023", jsx: { runtime: "automatic", importSource: "claysong/ui" }, sourcemap: true }`, every other option its
/// default.
pub fn options() -> Result<TransformOptions, String> {
    Ok(TransformOptions {
        env: EnvOptions::from_target("es2023")?,
        jsx: JsxOptions {
            runtime: JsxRuntime::Automatic,
            import_source: Some("claysong/ui".to_string()),
            ..JsxOptions::enable()
        },
        ..TransformOptions::default()
    })
}

/// The source type oxc-transform gives a file of that name and `sourceType: "module"`: .ts, .mts and .cts TypeScript,
/// .tsx TypeScript with JSX, .jsx JavaScript with JSX, anything else JavaScript; always a module.
#[must_use]
pub fn source_type(filename: &str, tsx: bool) -> SourceType {
    let ext = Path::new(filename).extension().and_then(|e| e.to_str()).unwrap_or("");
    let ts = tsx || matches!(ext, "ts" | "mts" | "cts" | "tsx");
    let jsx = tsx || matches!(ext, "tsx" | "jsx");
    SourceType::unambiguous().with_typescript(ts).with_jsx(jsx).with_module(true)
}

/// "<file>:<line>:<col>: <message>" of a diagnostic (line and column 1-based, the column in characters).
fn describe(src: &str, filename: &str, d: &OxcDiagnostic) -> String {
    let mut msg = d.message.to_string();
    if let Some(help) = &d.help {
        msg.push_str(" (");
        msg.push_str(help);
        msg.push(')');
    }
    match d.labels.first() {
        Some(l) => {
            let at = (l.offset() as usize).min(src.len());
            let at = (0..=at).rev().find(|&i| src.is_char_boundary(i)).unwrap_or(0);
            let before = &src[..at];
            let line = before.matches('\n').count() + 1;
            let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
            format!("{filename}:{line}:{col}: {msg}")
        }
        None => format!("{filename}: {msg}"),
    }
}

/// One module compiled (oxc's own pipeline, as oxc-transform runs it): parse, semantic, transform, code generation;
/// any error is the module's. The JavaScript, and the map's JSON when `map`.
pub fn transform(src: &str, filename: &str, tsx: bool, map: bool) -> Result<(String, Option<String>), String> {
    let options = options()?;
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, src, source_type(filename, tsx)).parse();
    if let Some(d) = parsed.diagnostics.iter().find(|d| d.severity == oxc_diagnostics::Severity::Error) {
        return Err(describe(src, filename, d));
    }
    let mut program = parsed.program;
    let semantic = SemanticBuilder::new_compiler()
        .with_excess_capacity(2.0)
        .with_enum_eval(true)
        .with_check_syntax_error(true)
        .with_build_nodes(false)
        .build(&program);
    if let Some(d) = semantic.diagnostics.first() {
        return Err(describe(src, filename, d));
    }
    let scoping = semantic.semantic.into_scoping();
    let path = Path::new(filename);
    let ret = Transformer::new(&allocator, path, &options).build_with_scoping(scoping, &mut program);
    if let Some(d) = ret.diagnostics.iter().find(|d| d.severity == oxc_diagnostics::Severity::Error) {
        return Err(describe(src, filename, d));
    }
    #[expect(deprecated)]
    let missing = ret.helpers_used.keys().map(|h| h.name()).filter(|n| !HELPERS.contains(n)).min();
    if let Some(helper) = missing {
        return Err(format!(
            "{filename}: it uses a feature that compiles to oxc's runtime helper {helper}, which the game does not \
             have: write it another way"
        ));
    }
    let out = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: if map { Some(path.to_path_buf()) } else { None },
            ..CodegenOptions::default()
        })
        .build(&program);
    Ok((out.code, out.map.map(|m| m.to_json_string())))
}

/// The first syntax error of a JavaScript module (parsed as `filename` names it, no type stripped), as [`transform`]
/// words one; `None` when it parses. A panic inside oxc is caught and said as an error. What the mod tool's
/// `realmModule` checks when the module is made, before QuickJS compiles it at its hero.
#[must_use]
pub fn syntax_error(src: &str, filename: &str) -> Option<String> {
    let check = || {
        let allocator = Allocator::default();
        let ty = SourceType::mjs();
        let parsed = Parser::new(&allocator, src, ty).parse();
        parsed
            .diagnostics
            .iter()
            .find(|d| d.severity == oxc_diagnostics::Severity::Error)
            .map(|d| describe(src, filename, d))
    };
    catch_unwind(AssertUnwindSafe(check))
        .unwrap_or_else(|_| Some(format!("{filename}: the parser failed on it (an internal error of oxc)")))
}

/// [`transform`] with a map, a NUL refused and a panic inside oxc caught (see the module's top).
pub fn transform_caught(src: &str, filename: &str, tsx: bool) -> Result<(String, String), String> {
    if src.contains('\0') {
        return Err(format!("{filename}: a NUL byte in the source"));
    }
    match catch_unwind(AssertUnwindSafe(|| transform(src, filename, tsx, true))) {
        Ok(Ok((code, map))) => {
            if code.contains('\0') {
                return Err(format!("{filename}: the compiled module holds a NUL byte"));
            }
            Ok((code, map.unwrap_or_default()))
        }
        Ok(Err(e)) => Err(e),
        Err(_) => Err(format!("{filename}: the compiler failed on it (an internal error of oxc)")),
    }
}
