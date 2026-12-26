//! The Rust bindings (`api::bindings`, written by `api`'s `build.rs` into `$OUT_DIR/bindings.rs`): generate.py's C
//! header redone for Rust. `api/src/bindings.rs` says what they hold; the shape, rule by rule:
//!
//! - **Names.** A schema type keeps its name (`Vec3`, `GameMode`). A variant made of a path or a name is its words
//!   capitalised (`Feature::GameFlagsGet`, `Permission::StateRead`, `Namespace::GameFlags`, `GameMode::Play`); a
//!   field, a parameter or a method is snake case (`setLife` is `set_life`; a Rust keyword raw, `r#type`).
//! - **Traits.** One `<Namespace>Api` trait for each namespace with functions of its own or record constants
//!   (`GameFlagsApi`, `ClaysongApi`); one `<Interface>Api` for each interface, its methods told which binding was
//!   called (`StoreApi`, `StoreBinding`); one `<Handle>Api` for each handle type with methods of its own
//!   (`ActionApi`), the handle first (`this: Handle`). A namespace's `method = true` function stays in its
//!   namespace's trait, the handle its first parameter.
//! - **Methods.** `fn name(&self, cx: &mut CallCx<'_>, <binding or this>, <params>) -> ApiResult<R>`; a parameter
//!   `bool`, `i64` (`int`, a unit of one), `f64` (`number`, a unit of one), `&str`, `&[u8]`, `&Json` (a structured
//!   `value`), `&[Value]` (variadic parts), `Option<Feature>` (a `feature`: `None` for a name this version does not
//!   have), `CallbackId`, an enum by value, `Handle`, or `&Record` (an options record left out is its `Default`, every
//!   field `None`). `R` is `()` with no result, `bool`, `i64`, `f64`, `String`, `Vec<u8>`, `Json`, an enum, a record,
//!   `Handle`, `Vec<T>` for a list, `Option<T>` for `T?`. An asynchronous function takes `promise: Promise` last and
//!   returns `ApiResult<()>` (settle it with `resolve::<function>`); one that returns a subscription returns
//!   `ApiResult<()>` (the engine makes the Subscription of its callback). A record constant is a method of its
//!   namespace's trait that takes nothing.
//! - **Services.** `ApiServices`: `granted(mod, permission)`, `has(feature)`, and one accessor for each trait, its
//!   item's snake-case name (`game_flags()`, `store()`, `action()`), returning `&dyn <Trait>`.
//! - **Thunks.** `FUNCTIONS[i].call(services, cx, args)` checks, in the C thunks' order: the context, the
//!   permission (`granted`), the feature (`has`), for a handle's method the handle the engine puts first, the count
//!   of arguments, each argument (and every field of a record argument), then calls the service, fills an
//!   `UnknownNameError`'s list and name, checks the result (`HostError` when the service broke the API's rules) and
//!   makes its `Value` (a record's fields of a feature this build lacks read as null).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::load::{E_UNKNOWN, ROOT_NS};
use crate::model::{Function, Namespace, Param, Record, Schema};
use crate::names::{c_ident, camel, rust_ident};
use crate::paths;
use crate::text::{squash, wrap};
use crate::ty::Type;

/// A Rust string literal of `s`.
fn lit(s: &str) -> String {
    format!("{s:?}")
}

/// `Some(<expr>)` or `None`.
fn opt(v: Option<String>) -> String {
    v.map_or_else(|| "None".to_owned(), |x| format!("Some({x})"))
}

/// Doc text made safe for rustdoc: brackets and angle brackets outside code spans escaped, so they are not taken as
/// links or HTML.
fn doc_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut code = false;
    for c in s.chars() {
        if c == '`' {
            code = !code;
        }
        if !code && matches!(c, '[' | ']' | '<' | '>' | '*' | '_' | '#') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A doc comment of `text`, wrapped, at `indent`.
fn doc(o: &mut String, text: &str, indent: &str) {
    for line in wrap(&doc_escape(&squash(text)), 112usize.saturating_sub(indent.len())) {
        if line.is_empty() {
            let _ = writeln!(o, "{indent}///");
        } else {
            let _ = writeln!(o, "{indent}/// {line}");
        }
    }
}

fn perm_variant(p: &str) -> String {
    camel(&p.replace(":*", ".any").replace(":<", ".").replace('>', ""))
}

fn perm_expr(p: &str) -> String {
    if p == "none" { "None".into() } else { format!("Some(Permission::{})", perm_variant(p)) }
}

fn feature_expr(f: Option<&str>) -> String {
    opt(f.map(|f| format!("Feature::{}", camel(f))))
}

fn error_variant(name: &str) -> String {
    name.strip_suffix("Error").unwrap_or(name).to_owned()
}

fn since(v: &str) -> String {
    let (a, b) = v.split_once('.').unwrap_or((v, "0"));
    format!("({a}, {b})")
}

/// The type a service gets a parameter as.
fn param_type(p: &Param) -> String {
    if p.variadic {
        return "&[crate::value::Value]".into();
    }
    if p.structured {
        return "&crate::value::Json".into();
    }
    if let Some(r) = &p.list_of {
        return format!("&[{r}]");
    }
    match p.ty.base() {
        Type::Bool => "bool".into(),
        Type::Int => "i64".into(),
        Type::Number => "f64".into(),
        Type::String => "&str".into(),
        Type::Bytes => "&[u8]".into(),
        Type::Feature => "Option<Feature>".into(),
        Type::Callback => "crate::value::CallbackId".into(),
        Type::Enum(n) => n.clone(),
        Type::Handle(_) => "crate::value::Handle".into(),
        Type::Record(n) => format!("&{n}"),
        other => owned_type(other),
    }
}

/// The type a service returns (and a record's field holds) for `t`.
fn owned_type(t: &Type) -> String {
    match t.base() {
        Type::Bool => "bool".into(),
        Type::Int => "i64".into(),
        Type::Number => "f64".into(),
        Type::String => "String".into(),
        Type::Bytes => "Vec<u8>".into(),
        Type::Value => "crate::value::Json".into(),
        Type::Feature => "Feature".into(),
        Type::Callback => "crate::value::CallbackId".into(),
        Type::Subscription => "()".into(),
        Type::Enum(n) | Type::Record(n) => n.clone(),
        Type::Handle(_) => "crate::value::Handle".into(),
        Type::Optional(of) => format!("Option<{}>", owned_type(of)),
        Type::List(of) => format!("Vec<{}>", owned_type(of)),
        Type::Unit { .. } => unreachable!("base() is no unit"),
    }
}

/// The `Value` of `v`, an expression of type `&T`; `has` is the expression of a `&dyn Fn(Feature) -> bool`.
fn to_value(s: &Schema, t: &Type, v: &str, has: &str) -> String {
    match t.base() {
        Type::Bool => format!("crate::value::Value::Bool(*{v})"),
        Type::Int => format!("crate::value::Value::Int(*{v})"),
        Type::Number => format!("crate::value::Value::Number(*{v})"),
        Type::String => format!("crate::value::Value::String({v}.clone())"),
        Type::Bytes => format!("crate::value::Value::Bytes({v}.as_slice().into())"),
        Type::Value => format!("crate::value::Value::Json({v}.clone())"),
        Type::Enum(_) => format!("crate::value::Value::String({v}.name().to_owned())"),
        Type::Record(n) if s.record(n).is_some_and(|r| r.options) => {
            format!("crate::value::ToValue::to_value({})", bare(v))
        }
        Type::Record(_) => format!("{v}.to_value_for({has})"),
        Type::Handle(h) => {
            format!("crate::value::Value::Handle(crate::value::Handle {{ ty: HandleType::{h} as u16, ..*{v} }})")
        }
        Type::Optional(of) => {
            format!(
                "match {} {{ Some(x) => {}, None => crate::value::Value::Null }}",
                bare(v),
                to_value(s, of, "x", has)
            )
        }
        Type::List(of) => {
            format!("crate::value::Value::List({v}.iter().map(|x| {}).collect())", to_value(s, of, "x", has))
        }
        _ => "crate::value::Value::Null".into(),
    }
}

/// `v` without the parentheses a caller wrapped it in (`(&self.x)`, `(&r)`: kept where a method follows it), for a
/// place that needs none (a match's scrutinee, a function's argument).
fn bare(v: &str) -> &str {
    match v.strip_prefix('(').and_then(|v| v.strip_suffix(')')) {
        Some(inner) if !inner.contains(['(', ')']) => inner,
        _ => v,
    }
}

/// The check that `v` (an expression of type `&T`) keeps the API's rules, when `T` has one.
fn valid(t: &Type, v: &str) -> Option<String> {
    match t.base() {
        Type::Int => Some(format!("rt::int_ok(*{v})")),
        Type::Number => Some(format!("{v}.is_finite()")),
        Type::Bytes => Some(format!("rt::bytes_ok({})", bare(v))),
        Type::Handle(_) => Some(format!("{v}.id != 0")),
        Type::Record(_) => Some(format!("{v}.valid()")),
        Type::Optional(of) => valid(of, "x").map(|c| format!("{v}.as_ref().is_none_or(|x| {c})")),
        Type::List(of) => valid(of, "x").map(|c| format!("{v}.iter().all(|x| {c})")),
        _ => None,
    }
}

/// What a scalar field or argument must be, for an `ArgumentError`, and the helper that reads it.
fn scalar_read(t: &Type) -> Option<(&'static str, &'static str)> {
    match t.base() {
        Type::Bool => Some(("rt::boolean", "a boolean")),
        Type::Int => Some(("rt::int", "a whole number within +-2^53")),
        Type::Number => Some(("rt::number", "a finite number")),
        Type::String => Some(("rt::string_owned", "well-formed text")),
        _ => None,
    }
}

/// The trait a function's service method is in, and the accessor of `ApiServices` that gives it.
fn service_of(f: &Function, ns: Option<&Namespace>) -> (String, String) {
    if let Some(h) = &f.handle {
        (format!("{h}Api"), rust_ident(h))
    } else if let Some(i) = &f.interface {
        (format!("{i}Api"), rust_ident(i))
    } else {
        let n = ns.map_or(ROOT_NS, |n| n.name.as_str());
        (format!("{}Api", camel(n)), rust_ident(n))
    }
}

fn has_own_trait(n: &Namespace) -> bool {
    n.functions.iter().any(|f| f.interface.is_none()) || n.constants.iter().any(|c| c.value.is_none())
}

/// A parameter's name in a trait method (one that would shadow the method's own takes a `_`).
fn param_name(p: &Param) -> String {
    let n = rust_ident(&p.name);
    if matches!(n.as_str(), "cx" | "this" | "binding" | "promise") { n + "_" } else { n }
}

/// A trait method's signature (no `;`), for `f` as its trait has it: `first` is `this: Handle` or a binding.
fn method_sig(f: &Function, first: Option<String>) -> String {
    let mut args = vec!["&self".to_owned(), "cx: &mut crate::call::CallCx<'_>".to_owned()];
    args.extend(first);
    for p in &f.params {
        args.push(format!("{}: {}", param_name(p), param_type(p)));
    }
    let ret = if f.is_async {
        args.push("promise: crate::call::Promise".into());
        "()".to_owned()
    } else if f.subscribes {
        "()".to_owned()
    } else {
        f.returns.as_ref().map_or_else(|| "()".to_owned(), |r| owned_type(&r.ty))
    };
    format!("fn {}({}) -> crate::error::ApiResult<{ret}>", rust_ident(&f.name), args.join(", "))
}

fn method_doc(o: &mut String, f: &Function, indent: &str) {
    doc(o, &f.doc, indent);
    let mut tail = format!("`{}`: permission `{}`, contexts {}", f.path, f.permission, f.contexts.join(", "));
    if let Some(feat) = &f.feature {
        let _ = write!(tail, ", feature `{feat}`");
    }
    let _ = write!(tail, ", since {}.", f.since);
    let _ = writeln!(o, "{indent}///");
    doc(o, &tail, indent);
}

/// The records an argument, an event's filter or an options record holds, inner ones too: these read `FromValue`.
fn arg_records(s: &Schema) -> BTreeSet<String> {
    let mut wanted: BTreeSet<String> = s
        .all_functions()
        .flat_map(|(_, f)| f.params.iter().filter_map(|p| p.record.clone().or_else(|| p.list_of.clone())))
        .chain(s.namespaces.iter().flat_map(|n| n.events.iter().filter_map(|e| e.filter.clone())))
        .chain(s.records.iter().filter(|r| r.options).map(|r| r.name.clone()))
        // (a filter's draft, which the engine reads back from the script and checks)
        .chain(s.filters_in_order().into_iter().map(|x| x.draft.clone()))
        .collect();
    let mut todo: Vec<String> = wanted.iter().cloned().collect();
    while let Some(name) = todo.pop() {
        if let Some(r) = s.record(&name) {
            for f in &r.fields {
                // (a record inside an optional or a list is read back too: PadState's gyro, `PadGyro?`)
                let mut ty = &f.ty;
                while let Type::Optional(t) | Type::List(t) = ty {
                    ty = t;
                }
                if let Type::Record(inner) = ty
                    && wanted.insert(inner.clone())
                {
                    todo.push(inner.clone());
                }
            }
        }
    }
    wanted
}

fn simple_enum(o: &mut String, name: &str, variants: &[(String, String, String)], extra_derive: &str) {
    // (variants: Rust name, schema name, doc)
    let _ = writeln!(o, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord{extra_derive})]");
    let _ = writeln!(o, "pub enum {name} {{");
    for (v, _, d) in variants {
        if !d.is_empty() {
            doc(o, d, "    ");
        }
        let _ = writeln!(o, "    {v},");
    }
    let _ = writeln!(o, "}}\n");
    let _ = writeln!(o, "impl {name} {{");
    let _ = writeln!(o, "    /// Every one, in the schema's order.");
    let all: Vec<String> = variants.iter().map(|(v, _, _)| format!("{name}::{v}")).collect();
    let _ = writeln!(o, "    pub const ALL: [{name}; {}] = [{}];\n", variants.len(), all.join(", "));
    let _ = writeln!(o, "    /// Its name in the schema.");
    let _ = writeln!(o, "    pub const fn name(self) -> &'static str {{");
    let _ = writeln!(o, "        match self {{");
    for (v, n, _) in variants {
        let _ = writeln!(o, "            {name}::{v} => {},", lit(n));
    }
    let _ = writeln!(o, "        }}\n    }}\n");
    let _ = writeln!(o, "    /// The one of that name.");
    let _ = writeln!(o, "    pub fn by_name(name: &str) -> Option<Self> {{");
    let _ = writeln!(o, "        Self::ALL.into_iter().find(|x| x.name() == name)");
    let _ = writeln!(o, "    }}\n}}\n");
}

/// The permissions' part of the bindings alone (`Risk`, `Permission` and their lists), which the manifest's reader
/// needs: what `api` without its `runtime` feature includes (`longshot-game`'s build checks the built-in mods'
/// `mod.toml` with it).
#[must_use]
pub fn rust_permissions(s: &Schema) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "// Generated by the schema crate (game/crates/schema, emit::rust_permissions) from the modding API's schema, the\n\
         // .toml files in {}/\n// schema sha256 {}\n\
         // Do not edit: api's build.rs makes it again from the schema at every build.\n",
        paths::SCHEMA_DIR,
        s.hash
    );
    permissions(&mut o, s);
    o
}

/// Writes `Risk`, `Permission`, the permissions' masks and their names.
fn permissions(o: &mut String, s: &Schema) {
    let _ = writeln!(o, "/// How much a permission lets a mod do, as the player is told.");
    simple_enum(
        o,
        "Risk",
        &crate::model::Risk::ALL
            .iter()
            .map(|r| (camel(r.name()), r.name().to_owned(), String::new()))
            .collect::<Vec<_>>(),
        "",
    );
    let _ = writeln!(
        o,
        "/// A permission a manifest asks for (docs/modding/permissions.md). Its number is its bit in a mod's grants"
    );
    let _ = writeln!(o, "/// (bit 0 is none).");
    let _ = writeln!(o, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]");
    if !s.permissions.is_empty() {
        let _ = writeln!(o, "#[repr(u8)]");
    }
    let _ = writeln!(o, "pub enum Permission {{");
    for (i, p) in s.permissions.iter().enumerate() {
        doc(o, &p.told, "    ");
        let _ = writeln!(o, "    {} = {},", perm_variant(&p.name), i + 1);
    }
    let _ = writeln!(o, "}}\n");
    let _ = writeln!(o, "impl Permission {{");
    let all: Vec<String> = s.permissions.iter().map(|p| format!("Permission::{}", perm_variant(&p.name))).collect();
    let _ = writeln!(
        o,
        "    /// Every permission, in the schema's order.\n    pub const ALL: [Permission; {}] = [{}];\n",
        all.len(),
        all.join(", ")
    );
    let per = |o: &mut String, doc_line: &str, sig: &str, arm: &dyn Fn(&crate::model::Permission) -> String| {
        let _ = writeln!(o, "    /// {doc_line}\n    pub const fn {sig} {{\n        match self {{");
        for p in &s.permissions {
            let _ = writeln!(o, "            Permission::{} => {},", perm_variant(&p.name), arm(p));
        }
        let _ = writeln!(o, "        }}\n    }}\n");
    };
    per(o, "Its name as a manifest writes it (`net:<origin>` for a pattern).", "name(self) -> &'static str", &|p| {
        lit(&p.name)
    });
    per(o, "Its risk.", "risk(self) -> Risk", &|p| format!("Risk::{}", camel(p.risk.name())));
    per(o, "What the player is told at the grant.", "told(self) -> &'static str", &|p| lit(&p.told));
    per(o, "The API version it arrived in.", "since(self) -> (u16, u16)", &|p| since(&p.since));
    per(o, "Whether only Claysong's own system mods may hold it.", "system(self) -> bool", &|p| p.system.to_string());
    per(o, "Whether it is a way off the PC (never held with raw game data).", "off_pc(self) -> bool", &|p| {
        p.off_pc.to_string()
    });
    per(
        o,
        "Whether it reads raw data that stays on the PC (the game's own, or what identifies the PC): never held with a way off it.",
        "raw(self) -> bool",
        &|p| p.raw.to_string(),
    );
    per(
        o,
        "The host code that checks it, for one no schema member needs.",
        "host(self) -> Option<&'static str>",
        &|p| opt(p.host.as_deref().map(lit)),
    );
    let _ = writeln!(o, "    /// The permission of that name, as a manifest writes it.");
    let _ = writeln!(
        o,
        "    pub fn by_name(name: &str) -> Option<Self> {{\n        Self::ALL.into_iter().find(|p| p.name() == name)\n    }}\n"
    );
    let _ = writeln!(o, "    /// Its bit in a mod's grants.");
    let _ = writeln!(o, "    pub const fn bit(self) -> u64 {{\n        1u64 << (self as u8)\n    }}\n}}\n");
    let mask = |pick: &dyn Fn(&crate::model::Permission) -> bool| -> String {
        let bits: Vec<String> = s
            .permissions
            .iter()
            .filter(|p| pick(p))
            .map(|p| format!("Permission::{}.bit()", perm_variant(&p.name)))
            .collect();
        if bits.is_empty() { "0".into() } else { bits.join(" | ") }
    };
    let _ = writeln!(
        o,
        "/// The permissions only a system mod may hold, as bits.\npub const PERM_SYSTEM_MASK: u64 = {};",
        mask(&|p| p.system)
    );
    let _ = writeln!(
        o,
        "/// The ways off the PC (spec 12.5: never held with raw game data), as bits.\npub const PERM_OFF_PC_MASK: u64 = {};",
        mask(&|p| p.off_pc)
    );
    let names: Vec<String> = s.permissions.iter().filter(|p| !p.name.contains('<')).map(|p| lit(&p.name)).collect();
    let _ = writeln!(
        o,
        "/// The names a manifest may ask for (a pattern, `net:<origin>`, by the names it matches instead).\npub const PERMISSION_NAMES: &[&str] = &[{}];",
        names.join(", ")
    );
    let names: Vec<String> =
        s.permissions.iter().filter(|p| p.off_pc && !p.name.contains('<')).map(|p| lit(&p.name)).collect();
    let _ = writeln!(
        o,
        "/// The ways off the PC by the names a manifest writes.\npub const OFF_PC_PERMISSION_NAMES: &[&str] = &[{}];\n",
        names.join(", ")
    );
}

/// The Rust bindings of the schema, for `api`'s `build.rs` to write into `$OUT_DIR/bindings.rs` (included by
/// `api/src/bindings.rs`). The module's doc says their shape.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn rust(s: &Schema) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "// Generated by the schema crate (game/crates/schema, emit::rust; {} writes the other outputs) from the\n\
         // modding API's schema, the .toml files in {}/\n// schema sha256 {}\n\
         // Do not edit: api's build.rs makes it again from the schema at every build.\n",
        paths::GENERATOR,
        paths::SCHEMA_DIR,
        s.hash
    );
    let (major, minor) = s.version.split_once('.').unwrap_or((s.version.as_str(), "0"));
    let _ = writeln!(o, "/// The API's version, `major.minor`.\npub const API_VERSION: &str = {};", lit(&s.version));
    let _ = writeln!(o, "/// The API version's major number.\npub const API_VERSION_MAJOR: u16 = {major};");
    let _ = writeln!(o, "/// The API version's minor number.\npub const API_VERSION_MINOR: u16 = {minor};");
    let _ = writeln!(
        o,
        "/// The SHA-256 of the schema's files, which every output names.\npub const SCHEMA_SHA256: &str = {};\n",
        lit(&s.hash)
    );

    // ---- the schema's lists checked against the api's own types, at compile time ----
    let _ = writeln!(o, "// ---- the api's hand-written types are the schema's: checked when this compiles ----\n");
    if let Some(v) = &s.value {
        let _ = writeln!(o, "const _: () = assert!(crate::value::VALUE_DEPTH == {});", v.depth);
        let _ = writeln!(o, "const _: () = assert!(crate::value::VALUE_BYTES == {});", v.bytes);
    }
    let _ = writeln!(o, "const _: () = assert!(crate::value::BYTES_MAX == {});", 4u32 << 20);
    let _ = writeln!(o, "const _: () = assert!(crate::value::INT_MAX == 9_007_199_254_740_991);");
    let thrown = s.thrown();
    let _ = writeln!(o, "const _: () = assert!(crate::error::ErrorClass::ALL.len() == {});", thrown.len());
    for (i, e) in thrown.iter().enumerate() {
        let _ = writeln!(
            o,
            "const _: () = assert!(crate::error::ErrorClass::{} as u16 == {});",
            error_variant(&e.name),
            i + 1
        );
    }
    let _ = writeln!(
        o,
        "/// (Every class of the schema is one of `ErrorClass`'s, and every one of these is the schema's.)"
    );
    let _ = writeln!(
        o,
        "#[allow(dead_code)]\nconst fn schema_error_classes(c: crate::error::ErrorClass) -> u16 {{\n    match c {{"
    );
    for (i, e) in thrown.iter().enumerate() {
        let _ = writeln!(o, "        crate::error::ErrorClass::{} => {},", error_variant(&e.name), i + 1);
    }
    let _ = writeln!(o, "    }}\n}}");
    let _ =
        writeln!(o, "/// (Every context of the schema is one of `Context`'s, and every one of these is the schema's.)");
    let _ =
        writeln!(o, "#[allow(dead_code)]\nconst fn schema_contexts(c: crate::call::Context) -> u8 {{\n    match c {{");
    for (i, c) in s.contexts.iter().enumerate() {
        let _ = writeln!(o, "        crate::call::Context::{} => {},", camel(&c.name), 1u32 << i);
    }
    let _ = writeln!(o, "    }}\n}}\n");
    let _ = writeln!(o, "#[cfg(test)]\nmod schema_lists {{");
    let _ = writeln!(o, "    #[test]\n    fn the_error_classes_and_contexts_have_the_schemas_names() {{");
    let names: Vec<String> = thrown.iter().map(|e| lit(&e.name)).collect();
    let _ = writeln!(
        o,
        "        let names: Vec<&str> = crate::error::ErrorClass::ALL.iter().map(|c| c.name()).collect();\n        assert_eq!(names, [{}]);",
        names.join(", ")
    );
    for (i, c) in s.contexts.iter().enumerate() {
        let _ = writeln!(o, "        assert_eq!(crate::call::Context::{}.name(), {});", camel(&c.name), lit(&c.name));
        let _ = writeln!(o, "        assert_eq!(crate::call::Context::{}.bit(), {});", camel(&c.name), 1u32 << i);
    }
    let _ = writeln!(o, "    }}\n}}\n");
    let _ = writeln!(
        o,
        "/// The base error class, which every other extends.\npub const ERROR_BASE: &str = {};\n",
        lit(&s.error_base().name)
    );
    let _ = writeln!(o, "/// An error class's own fields, by name, in the order `ApiError::fields` holds them.");
    let _ = writeln!(
        o,
        "pub const fn error_fields(class: crate::error::ErrorClass) -> &'static [&'static str] {{\n    match class {{"
    );
    for e in thrown {
        let fields: Vec<String> = e.fields.iter().map(|f| lit(&f.name)).collect();
        let _ =
            writeln!(o, "        crate::error::ErrorClass::{} => &[{}],", error_variant(&e.name), fields.join(", "));
    }
    let _ = writeln!(o, "    }}\n}}\n");

    // ---- where code runs ----
    let threads: Vec<(String, String, String)> =
        s.threads.iter().map(|t| (camel(&t.name), t.name.clone(), t.doc.clone())).collect();
    let _ = writeln!(o, "/// The threads events fire on.");
    simple_enum(&mut o, "Thread", &threads, "");
    let phases: Vec<(String, String, String)> =
        s.phases.iter().map(|p| (camel(&p.name), p.name.clone(), p.doc.clone())).collect();
    let _ = writeln!(o, "/// The phases of a frame where events fire and filters run, in order.");
    simple_enum(&mut o, "Phase", &phases, "");
    let _ = writeln!(
        o,
        "impl Phase {{\n    /// The thread it runs on.\n    pub const fn thread(self) -> Thread {{\n        match self {{"
    );
    for p in &s.phases {
        let _ = writeln!(o, "            Phase::{} => Thread::{},", camel(&p.name), camel(&p.thread));
    }
    let _ = writeln!(o, "        }}\n    }}\n}}\n");

    // ---- permissions ----
    permissions(&mut o, s);

    // ---- features ----
    let _ = writeln!(o, "/// What a feature names.\n#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]");
    let _ = writeln!(
        o,
        "pub enum FeatureKind {{\n    Namespace,\n    Function,\n    Option,\n    Event,\n    Filter,\n    Module,\n    Field,\n}}\n"
    );
    let _ = writeln!(
        o,
        "/// A feature `has()` and a manifest's `requires` name: the closed list of API {}, sorted by name.",
        s.version
    );
    let _ = writeln!(o, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]\npub enum Feature {{");
    for f in &s.features {
        let _ = writeln!(o, "    /// `{}` ({}).\n    {},", f.name, f.kind.name(), camel(&f.name));
    }
    let _ = writeln!(o, "}}\n");
    let all: Vec<String> = s.features.iter().map(|f| format!("Feature::{}", camel(&f.name))).collect();
    let _ = writeln!(
        o,
        "impl Feature {{\n    /// Every feature, by name.\n    pub const ALL: [Feature; {}] = [{}];\n",
        all.len(),
        all.join(", ")
    );
    let _ = writeln!(o, "    /// Its name.\n    pub const fn name(self) -> &'static str {{\n        match self {{");
    for f in &s.features {
        let _ = writeln!(o, "            Feature::{} => {},", camel(&f.name), lit(&f.name));
    }
    let _ = writeln!(o, "        }}\n    }}\n");
    let _ = writeln!(o, "    /// What it names.\n    pub const fn kind(self) -> FeatureKind {{\n        match self {{");
    for f in &s.features {
        let kind = match f.kind {
            crate::model::FeatureKind::Namespace => "Namespace",
            crate::model::FeatureKind::Function => "Function",
            crate::model::FeatureKind::Option => "Option",
            crate::model::FeatureKind::Event => "Event",
            crate::model::FeatureKind::Filter => "Filter",
            crate::model::FeatureKind::Module => "Module",
            crate::model::FeatureKind::Field => "Field",
        };
        let _ = writeln!(o, "            Feature::{} => FeatureKind::{kind},", camel(&f.name));
    }
    let _ = writeln!(o, "        }}\n    }}\n");
    let _ = writeln!(
        o,
        "    /// The feature of that name; `None` for one this API version does not have (`has()` answers it false).\n    \
         pub fn by_name(name: &str) -> Option<Self> {{\n        \
         Self::ALL.binary_search_by(|f| f.name().cmp(name)).ok().map(|i| Self::ALL[i])\n    }}\n}}\n"
    );

    // ---- modules and namespaces ----
    let _ = writeln!(
        o,
        "/// A namespace: a module's object, or one nested in it.\n#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\npub enum Namespace {{"
    );
    for n in &s.namespaces {
        doc(&mut o, &format!("`{}`: {}", n.name, n.doc), "    ");
        let _ = writeln!(o, "    {},", camel(&n.name));
    }
    let _ = writeln!(o, "}}\n");
    let all: Vec<String> = s.namespaces.iter().map(|n| format!("Namespace::{}", camel(&n.name))).collect();
    let _ = writeln!(
        o,
        "impl Namespace {{\n    /// Every namespace, in the schema's order.\n    pub const ALL: [Namespace; {}] = [{}];\n",
        all.len(),
        all.join(", ")
    );
    let ns_fn = |o: &mut String, d: &str, sig: &str, arm: &dyn Fn(&Namespace) -> String| {
        let _ = writeln!(o, "    /// {d}\n    pub const fn {sig} {{\n        match self {{");
        for n in &s.namespaces {
            let _ = writeln!(o, "            Namespace::{} => {},", camel(&n.name), arm(n));
        }
        let _ = writeln!(o, "        }}\n    }}\n");
    };
    ns_fn(&mut o, "Its name (`game.flags`).", "name(self) -> &'static str", &|n| lit(&n.name));
    ns_fn(&mut o, "Its name on its parent's object (`flags`).", "member(self) -> &'static str", &|n| lit(&n.member));
    ns_fn(&mut o, "Its parent, for a nested one.", "parent(self) -> Option<Namespace>", &|n| {
        opt(n.parent.as_deref().map(|p| format!("Namespace::{}", camel(p))))
    });
    ns_fn(&mut o, "The module it is in.", "module(self) -> &'static str", &|n| lit(&n.module));
    ns_fn(&mut o, "Its feature (none for the module claysong's own).", "feature(self) -> Option<Feature>", &|n| {
        feature_expr((n.name != ROOT_NS).then_some(n.name.as_str()))
    });
    let _ = writeln!(o, "}}\n");

    // ---- handle types ----
    let _ = writeln!(
        o,
        "/// A handle type: `Handle::ty` is its number.\n#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]"
    );
    if !s.handles.is_empty() {
        let _ = writeln!(o, "#[repr(u16)]");
    }
    let _ = writeln!(o, "pub enum HandleType {{");
    for (i, h) in s.handles.iter().enumerate() {
        doc(&mut o, &h.doc, "    ");
        let _ = writeln!(o, "    {} = {i},", h.name);
    }
    let _ = writeln!(o, "}}\n");
    let all: Vec<String> = s.handles.iter().map(|h| format!("HandleType::{}", h.name)).collect();
    let _ = writeln!(
        o,
        "impl HandleType {{\n    /// Every handle type, by number.\n    pub const ALL: [HandleType; {}] = [{}];\n",
        all.len(),
        all.join(", ")
    );
    let _ = writeln!(
        o,
        "    /// Its name (`Actor`).\n    pub const fn name(self) -> &'static str {{\n        match self {{"
    );
    for h in &s.handles {
        let _ = writeln!(o, "            HandleType::{} => {},", h.name, lit(&h.name));
    }
    let _ = writeln!(o, "        }}\n    }}\n");
    let _ = writeln!(
        o,
        "    /// The function that ends it (also its `[Symbol.dispose]`); none for a game object's.\n    pub const fn release(self) -> Option<FunctionId> {{\n        match self {{"
    );
    for h in &s.handles {
        let rel =
            if h.own_release { h.release.as_ref().map(|r| format!("{}.{r}", h.lower)) } else { h.dispose.clone() };
        let _ = writeln!(
            o,
            "            HandleType::{} => {},",
            h.name,
            opt(rel.map(|r| format!("FunctionId::{}", camel(&r))))
        );
    }
    let _ = writeln!(o, "        }}\n    }}\n");
    let _ = writeln!(
        o,
        "    /// The handle type of that number.\n    pub fn from_u16(ty: u16) -> Option<Self> {{\n        Self::ALL.get(usize::from(ty)).copied()\n    }}\n}}\n"
    );

    // ---- enums ----
    let _ = writeln!(o, "// ---- the schema's enums and records (types.toml); a unit is its number type here ----\n");
    for e in &s.enums {
        doc(&mut o, &format!("{} Since {}.", e.doc, e.since), "");
        let vs: Vec<(String, String, String)> =
            e.values.iter().map(|v| (camel(&v.name), v.name.clone(), v.doc.clone())).collect();
        simple_enum(&mut o, &e.name, &vs, "");
        let names: Vec<&str> = e.values.iter().map(|v| v.name.as_str()).collect();
        let _ = writeln!(
            o,
            "impl crate::value::ToValue for {n} {{\n    fn to_value(&self) -> crate::value::Value {{\n        \
             crate::value::Value::String(self.name().to_owned())\n    }}\n}}\n\n\
             impl crate::value::FromValue for {n} {{\n    fn from_value(v: &crate::value::Value, what: &str) -> crate::error::ApiResult<Self> {{\n        \
             match v {{\n            crate::value::Value::String(s) => Self::by_name(s).ok_or_else(|| {{\n                \
             crate::error::ApiError::argument(format!(\"{{what}} must be one of {n}'s names ({}), not {{s:?}}\"))\n            }}),\n            \
             other => Err(rt::wrong(what, \"one of {n}'s names\", other)),\n        }}\n    }}\n}}\n",
            names.join(", ").replace('{', "{{").replace('}', "}}"),
            n = e.name
        );
    }

    // ---- records ----
    let from_value = arg_records(s);
    for r in &s.records {
        record(&mut o, s, r, from_value.contains(&r.name));
    }

    // ---- interfaces' bindings ----
    for it in &s.interfaces {
        let vs: Vec<(String, String, String)> =
            it.bindings.iter().map(|b| (camel(b), b.clone(), format!("`{b}`"))).collect();
        doc(&mut o, &format!("Which namespace's binding of the interface {} was called.", it.name), "");
        simple_enum(&mut o, &format!("{}Binding", it.name), &vs, "");
        let _ = writeln!(
            o,
            "impl {}Binding {{\n    /// Its namespace.\n    pub const fn namespace(self) -> Namespace {{\n        match self {{",
            it.name
        );
        for b in &it.bindings {
            let _ = writeln!(o, "            {}Binding::{} => Namespace::{},", it.name, camel(b), camel(b));
        }
        let _ = writeln!(o, "        }}\n    }}\n}}\n");
    }

    // ---- the services ----
    let _ = writeln!(o, "// ---- the services: what the api implements for each function ----\n");
    for n in &s.namespaces {
        if !has_own_trait(n) {
            continue;
        }
        doc(&mut o, &format!("The services of `{}` ({}): {}", n.name, n.module, n.doc), "");
        let _ = writeln!(o, "pub trait {}Api {{", camel(&n.name));
        for c in n.constants.iter().filter(|c| c.value.is_none()) {
            doc(&mut o, &format!("The constant `{}`: {} Read once a runtime, frozen.", c.path, c.doc), "    ");
            let _ = writeln!(
                o,
                "    fn {}(&self, cx: &mut crate::call::CallCx<'_>) -> crate::error::ApiResult<{}>;\n",
                rust_ident(&c.name),
                owned_type(&c.ty)
            );
        }
        for f in n.functions.iter().filter(|f| f.interface.is_none()) {
            method_doc(&mut o, f, "    ");
            let _ = writeln!(o, "    {};\n", method_sig(f, None));
        }
        let _ = writeln!(o, "}}\n");
    }
    for it in &s.interfaces {
        doc(
            &mut o,
            &format!(
                "The interface {}: {} Written once for every namespace that binds it ({}).",
                it.name,
                it.doc,
                it.bindings.join(", ")
            ),
            "",
        );
        let _ = writeln!(o, "pub trait {}Api {{", it.name);
        for f in &it.functions {
            method_doc(&mut o, f, "    ");
            let _ = writeln!(o, "    {};\n", method_sig(f, Some(format!("binding: {}Binding", it.name))));
        }
        let _ = writeln!(o, "}}\n");
    }
    for h in s.handles.iter().filter(|h| !h.functions.is_empty()) {
        doc(&mut o, &format!("The methods of the handle {}: {}", h.name, h.doc), "");
        let _ = writeln!(o, "pub trait {}Api {{", h.name);
        for f in &h.functions {
            method_doc(&mut o, f, "    ");
            let _ = writeln!(o, "    {};\n", method_sig(f, Some("this: crate::value::Handle".into())));
        }
        let _ = writeln!(o, "}}\n");
    }
    let _ = writeln!(o, "/// Every service, as the thunks reach them (`crate::services::Services` implements it).");
    let _ = writeln!(o, "pub trait ApiServices {{");
    let _ = writeln!(o, "    /// Whether the player granted the mod the permission.");
    let _ = writeln!(o, "    fn granted(&self, mod_id: &crate::call::ModId, permission: Permission) -> bool;\n");
    let _ = writeln!(
        o,
        "    /// Whether this game build has the feature. A member's feature is false whenever its namespace's is."
    );
    let _ = writeln!(o, "    fn has(&self, feature: Feature) -> bool;\n");
    for n in s.namespaces.iter().filter(|n| has_own_trait(n)) {
        let _ = writeln!(
            o,
            "    /// `{}`'s services.\n    fn {}(&self) -> &dyn {}Api;\n",
            n.name,
            rust_ident(&n.name),
            camel(&n.name)
        );
    }
    for it in &s.interfaces {
        let _ = writeln!(
            o,
            "    /// The interface {}'s services.\n    fn {}(&self) -> &dyn {}Api;\n",
            it.name,
            rust_ident(&it.name),
            it.name
        );
    }
    for h in s.handles.iter().filter(|h| !h.functions.is_empty()) {
        let _ = writeln!(
            o,
            "    /// The handle {}'s methods.\n    fn {}(&self) -> &dyn {}Api;\n",
            h.name,
            rust_ident(&h.name),
            h.name
        );
    }
    let _ = writeln!(o, "}}\n");

    rt_module(&mut o, s);
    tables(&mut o, s);
    o
}

/// One record: its struct, its checks, its `Value` and (for an argument) its reading from a `Value`.
fn record(o: &mut String, s: &Schema, r: &Record, reads: bool) {
    let n = &r.name;
    doc(o, &format!("{} Since {}.", r.doc, r.since), "");
    if r.options {
        let _ = writeln!(o, "///\n/// An options record: every field may be left out (`None`).");
        let _ = writeln!(o, "#[derive(Debug, Clone, PartialEq, Default)]");
    } else {
        let _ = writeln!(o, "#[derive(Debug, Clone, PartialEq)]");
    }
    let _ = writeln!(o, "pub struct {n} {{");
    for f in &r.fields {
        let mut d = f.doc.clone();
        if let Some(feat) = &f.feature {
            let _ = write!(d, " Feature `{feat}` (null on a build without it).");
        }
        doc(o, &d, "    ");
        let ty = if r.options { format!("Option<{}>", owned_type(&f.ty)) } else { owned_type(&f.ty) };
        let _ = writeln!(o, "    pub {}: {ty},", rust_ident(&f.name));
    }
    let _ = writeln!(o, "}}\n");
    if r.options {
        // (its Value: the fields given, by name)
        let _ = writeln!(
            o,
            "impl crate::value::ToValue for {n} {{\n    #[allow(unused_mut)]\n    fn to_value(&self) -> crate::value::Value {{"
        );
        let _ = writeln!(o, "        let mut fields: Vec<(String, crate::value::Value)> = Vec::new();");
        for f in &r.fields {
            let _ = writeln!(
                o,
                "        if let Some(x) = &self.{} {{\n            fields.push(({}.to_owned(), {}));\n        }}",
                rust_ident(&f.name),
                lit(&f.name),
                to_value(s, &f.ty, "x", "&|_| true")
            );
        }
        let _ = writeln!(o, "        crate::value::Value::Record(fields)\n    }}\n}}\n");
    } else {
        let _ = writeln!(o, "impl {n} {{");
        let _ = writeln!(
            o,
            "    /// Whether it keeps the API's rules (whole numbers within +-2^53, numbers finite, handles live ones)."
        );
        let checks: Vec<String> =
            r.fields.iter().filter_map(|f| valid(&f.ty, &format!("(&self.{})", rust_ident(&f.name)))).collect();
        let body = if checks.is_empty() { "true".to_owned() } else { checks.join("\n            && ") };
        let _ = writeln!(o, "    pub fn valid(&self) -> bool {{\n        {body}\n    }}\n");
        let _ = writeln!(
            o,
            "    /// Its `Value`: its fields by name, in order; a field whose feature `has` says this build lacks is null."
        );
        let _ = writeln!(
            o,
            "    #[allow(unused_variables)]\n    pub fn to_value_for(&self, has: &dyn Fn(Feature) -> bool) -> crate::value::Value {{"
        );
        let _ = writeln!(o, "        crate::value::Value::Record(vec![");
        for f in &r.fields {
            let v = to_value(s, &f.ty, &format!("(&self.{})", rust_ident(&f.name)), "has");
            let v = match &f.feature {
                Some(feat) => {
                    format!("if has(Feature::{}) {{ {v} }} else {{ crate::value::Value::Null }}", camel(feat))
                }
                None => v,
            };
            let _ = writeln!(o, "            ({}.to_owned(), {v}),", lit(&f.name));
        }
        let _ = writeln!(o, "        ])\n    }}\n}}\n");
        let _ = writeln!(
            o,
            "impl crate::value::ToValue for {n} {{\n    fn to_value(&self) -> crate::value::Value {{\n        self.to_value_for(&|_| true)\n    }}\n}}\n"
        );
    }
    if reads {
        record_from_value(o, s, r);
    }
}

/// A record argument read from a `Value::Record` of its fields by name: each known, given once, of its type, as
/// the C's `lsapi_arg_rec_*`; a plain record needs every field.
fn record_from_value(o: &mut String, s: &Schema, r: &Record) {
    let n = &r.name;
    let _ = writeln!(o, "impl crate::value::FromValue for {n} {{");
    let _ = writeln!(o, "    #[allow(unused_mut, unused_variables, unreachable_patterns)]");
    let _ = writeln!(o, "    fn from_value(v: &crate::value::Value, what: &str) -> crate::error::ApiResult<Self> {{");
    let _ = writeln!(o, "        let crate::value::Value::Record(given) = v else {{");
    let _ = writeln!(
        o,
        "            return Err(crate::error::ApiError::argument(format!(\"{{what}} is not a {n} (an object of its fields)\")));\n        }};"
    );
    for f in &r.fields {
        let _ = writeln!(o, "        let mut f_{}: Option<{}> = None;", c_ident(&f.name), owned_type(&f.ty));
    }
    let _ = writeln!(o, "        for (name, x) in given {{\n            match name.as_str() {{");
    for f in &r.fields {
        let var = format!("f_{}", c_ident(&f.name));
        let _ = writeln!(o, "                {} => {{", lit(&f.name));
        match f.ty.base() {
            Type::Record(inner) => {
                let _ = writeln!(
                    o,
                    "                    if {var}.is_some() {{\n                        return Err(crate::error::ApiError::argument(format!(\"{{what}} has a field {} twice\")));\n                    }}",
                    f.name
                );
                let _ = writeln!(
                    o,
                    "                    {var} = Some(<{inner} as crate::value::FromValue>::from_value(x, &format!(\"{{what}}.{}\"))?);",
                    f.name
                );
            }
            // (a record or null: a draft's field the game fills and a filter leaves, `PadState.gyro`)
            Type::Optional(of) if matches!(of.base(), Type::Record(_)) => {
                let Type::Record(inner) = of.base() else { unreachable!("matched a record") };
                let _ = writeln!(
                    o,
                    "                    if {var}.is_some() {{\n                        return Err(crate::error::ApiError::argument(format!(\"{{what}} has a field {} twice\")));\n                    }}",
                    f.name
                );
                let _ = writeln!(
                    o,
                    "                    {var} = Some(match x {{ crate::value::Value::Null => None, x => Some(<{inner} as crate::value::FromValue>::from_value(x, &format!(\"{{what}}.{}\"))?) }});",
                    f.name
                );
            }
            Type::Enum(e) => {
                let _ = writeln!(
                    o,
                    "                    let read = match x {{ crate::value::Value::String(s) => {e}::by_name(s), _ => None }};\n                    \
                     let (None, Some(read)) = (&{var}, read) else {{\n                        \
                     return Err(crate::error::ApiError::argument(format!(\"{{what}} has a field {} that is not one of {e}'s names, or has it twice\")));\n                    }};\n                    \
                     {var} = Some(read);",
                    f.name
                );
            }
            t => {
                let (read, want) = scalar_read(t).unwrap_or(("rt::string_owned", "well-formed text"));
                let _ = writeln!(
                    o,
                    "                    let (None, Some(read)) = (&{var}, {read}(x)) else {{\n                        \
                     return Err(crate::error::ApiError::argument(format!(\"{{what}} has a field {} that is not {want}, or has it twice\")));\n                    }};\n                    \
                     {var} = Some(read);",
                    f.name
                );
            }
        }
        let _ = writeln!(o, "                }}");
    }
    let _ = writeln!(
        o,
        "                _ => {{\n                    return Err(crate::error::ApiError::argument(format!(\n                        \
         \"{{what}} has a field {{name:?}} that {n} does not have in API {}\"\n                    )));\n                }}\n            }}\n        }}",
        s.version
    );
    if r.options {
        let fields: Vec<String> =
            r.fields.iter().map(|f| format!("{}: f_{}", rust_ident(&f.name), c_ident(&f.name))).collect();
        let _ = writeln!(o, "        Ok(Self {{ {} }})", fields.join(", "));
    } else {
        let vars: Vec<String> = r.fields.iter().map(|f| format!("f_{}", c_ident(&f.name))).collect();
        let pats: Vec<String> = r.fields.iter().map(|f| format!("Some(f_{})", c_ident(&f.name))).collect();
        let fields: Vec<String> =
            r.fields.iter().map(|f| format!("{}: f_{}", rust_ident(&f.name), c_ident(&f.name))).collect();
        let names: Vec<&str> = r.fields.iter().map(|f| f.name.as_str()).collect();
        let _ = writeln!(
            o,
            "        let ({},) = ({},) else {{\n            \
             return Err(crate::error::ApiError::argument(format!(\"{{what}} needs every field of {n} ({})\")));\n        }};\n        \
             Ok(Self {{ {} }})",
            pats.join(", "),
            vars.join(", "),
            names.join(", "),
            fields.join(", ")
        );
    }
    let _ = writeln!(o, "    }}\n}}\n");
}

/// The private helpers the thunks share.
fn rt_module(o: &mut String, s: &Schema) {
    let field_of = |error: &str, field: &str| -> Option<usize> {
        s.thrown().iter().find(|e| e.name == error).and_then(|e| e.fields.iter().position(|f| f.name == field))
    };
    let perm_field = field_of("PermissionError", "permission");
    let feature_field = field_of("NotAvailableError", "feature");
    let list_field = field_of(E_UNKNOWN, "list");
    let value_field = field_of(E_UNKNOWN, "value");
    let with = |var: &str, i: Option<usize>, v: &str| {
        i.map_or_else(|| var.to_owned(), |i| format!("{var}.with_field({i}, {v})"))
    };
    let mut contexts = String::new();
    for c in &s.contexts {
        let _ = write!(
            contexts,
            "crate::call::Context::{} => {}, ",
            camel(&c.name),
            lit(&format!("the {} context", c.name))
        );
    }
    let _ = writeln!(
        o,
        r#"/// The checks every thunk makes, in one place.
#[allow(dead_code)]
mod rt {{
    use super::{{ApiServices, Feature, Permission}};
    use crate::error::{{ApiError, ApiResult}};
    use crate::value::{{CallbackId, Handle, Json, Value, BYTES_MAX, INT_MAX}};

    /// Where the call may be made (the `Context::bit()`s), the permission it needs and the feature it is.
    pub(super) fn enter(
        svc: &dyn ApiServices,
        cx: &crate::call::CallCx<'_>,
        path: &str,
        contexts: u8,
        permission: Option<Permission>,
        feature: Option<Feature>,
    ) -> ApiResult<()> {{
        if contexts & cx.context.bit() == 0 {{
            let from = match cx.context {{ {contexts}}};
            return Err(ApiError::context(format!("{{path}} cannot be called from {{from}}")));
        }}
        if let Some(p) = permission
            && !svc.granted(cx.mod_id, p)
        {{
            let e = ApiError::permission(p.name());
            return Err({perm});
        }}
        if let Some(f) = feature
            && !svc.has(f)
        {{
            let e = ApiError::not_available(f.name());
            return Err({feat});
        }}
        Ok(())
    }}

    /// An `UnknownNameError` from the service, told its list and the name (the argument) that was not in it.
    pub(super) fn unknown(e: ApiError, list: &str, name: &str) -> ApiError {{
        if e.class == crate::error::ErrorClass::UnknownName {{ {unknown} }} else {{ e }}
    }}

    pub(super) fn wrong(what: &str, want: &str, got: &Value) -> ApiError {{
        ApiError::argument(format!("{{what}} must be {{want}}, not {{}}", got.kind()))
    }}

    pub(super) fn count(path: &str, want: &str, got: usize) -> ApiError {{
        ApiError::argument(format!("{{path}} takes {{want}}, not {{got}}"))
    }}

    pub(super) fn bad_result(path: &str) -> ApiError {{
        ApiError::host(format!("{{path}}: the service's result failed the API's checks"))
    }}

    pub(super) fn arg<T>(read: Option<T>, what: &str, want: &str, v: &Value) -> ApiResult<T> {{
        read.ok_or_else(|| wrong(what, want, v))
    }}

    pub(super) fn boolean(v: &Value) -> Option<bool> {{
        match v {{
            Value::Bool(b) => Some(*b),
            _ => None,
        }}
    }}

    /// A whole number within +-`INT_MAX` (a whole `Number` too, as the C took it).
    pub(super) fn int(v: &Value) -> Option<i64> {{
        match v {{
            Value::Int(i) if int_ok(*i) => Some(*i),
            Value::Number(n) if *n >= -(INT_MAX as f64) && *n <= INT_MAX as f64 && n.fract() == 0.0 => Some(*n as i64),
            _ => None,
        }}
    }}

    /// A finite number (NaN and the infinities are refused).
    pub(super) fn number(v: &Value) -> Option<f64> {{
        match v {{
            Value::Int(i) if int_ok(*i) => Some(*i as f64),
            Value::Number(n) if n.is_finite() => Some(*n),
            _ => None,
        }}
    }}

    pub(super) fn string(v: &Value) -> Option<&str> {{
        match v {{
            Value::String(s) => Some(s.as_str()),
            _ => None,
        }}
    }}

    pub(super) fn string_owned(v: &Value) -> Option<String> {{
        string(v).map(str::to_owned)
    }}

    /// Bytes, at most `BYTES_MAX` of them.
    pub(super) fn bytes(v: &Value) -> Option<&[u8]> {{
        match v {{
            Value::Bytes(b) if b.len() <= BYTES_MAX => Some(&b[..]),
            _ => None,
        }}
    }}

    pub(super) fn json(v: &Value) -> Option<&Json> {{
        match v {{
            Value::Json(j) => Some(j),
            _ => None,
        }}
    }}

    /// A handle of one type (a handle of another type, or one that names nothing, is refused).
    pub(super) fn handle(v: &Value, ty: u16) -> Option<Handle> {{
        match v {{
            Value::Handle(h) if h.ty == ty && h.id != 0 => Some(*h),
            _ => None,
        }}
    }}

    pub(super) fn callback(v: &Value) -> Option<CallbackId> {{
        match v {{
            Value::Callback(c) if c.0 != 0 => Some(*c),
            _ => None,
        }}
    }}

    /// One of log's parts: text, a number, a boolean, null or a handle (a record or bytes come as text).
    pub(super) fn part(v: &Value) -> bool {{
        matches!(
            v,
            Value::String(_) | Value::Text(_) | Value::Number(_) | Value::Int(_) | Value::Bool(_) | Value::Null | Value::Handle(_)
        )
    }}

    pub(super) fn int_ok(i: i64) -> bool {{
        (-INT_MAX..=INT_MAX).contains(&i)
    }}

    pub(super) fn bytes_ok(b: &[u8]) -> bool {{
        b.len() <= BYTES_MAX
    }}
}}
"#,
        perm = with("e", perm_field, "p.name()"),
        feat = with("e", feature_field, "f.name()"),
        unknown = with(&with("e", list_field, "list"), value_field, "name"),
    );
}

/// The thunk of one function.
fn thunk(o: &mut String, s: &Schema, ns: Option<&Namespace>, f: &Function) {
    let path = &f.path;
    let ctx_bits: u32 =
        f.contexts.iter().filter_map(|c| s.contexts.iter().position(|x| &x.name == c)).map(|i| 1u32 << i).sum();
    let _ = writeln!(o, "#[allow(unused_variables, clippy::all)]");
    let _ = writeln!(
        o,
        "fn call_{}(svc: &dyn ApiServices, cx: &mut crate::call::CallCx<'_>, args: &[crate::value::Value]) -> crate::error::ApiResult<crate::value::Value> {{",
        c_ident(path)
    );
    let _ = writeln!(
        o,
        "    rt::enter(svc, cx, {}, {ctx_bits}, {}, {})?;",
        lit(path),
        perm_expr(&f.permission),
        feature_expr(f.feature.as_deref())
    );
    if f.handle.is_some() {
        // (a method: the engine puts its handle first; the script's arguments follow it)
        let _ = writeln!(
            o,
            "    let (this, args) = match args.split_first() {{\n        Some((crate::value::Value::Handle(h), rest)) => (*h, rest),\n        \
             _ => return Err(crate::error::ApiError::host({})),\n    }};",
            lit(&format!("{path}: the engine did not give the handle first"))
        );
    }
    let fixed: Vec<&Param> = f.params.iter().filter(|p| !p.variadic).collect();
    let variadic = f.params.iter().any(|p| p.variadic);
    let n = fixed.len();
    let plural = |k: usize| if k == 1 { format!("{k} argument") } else { format!("{k} arguments") };
    let count = if variadic && n > 0 {
        Some((format!("args.len() < {n}"), format!("at least {}", plural(n))))
    } else if !variadic && n == 0 {
        Some(("!args.is_empty()".to_owned(), "no argument".to_owned()))
    } else if !variadic && fixed[n - 1].optional && n == 1 {
        Some(("args.len() > 1".to_owned(), "at most 1 argument".to_owned()))
    } else if !variadic && fixed[n - 1].optional {
        Some((format!("args.len() < {} || args.len() > {n}", n - 1), format!("{} to {n} arguments", n - 1)))
    } else if !variadic {
        Some((format!("args.len() != {n}"), plural(n)))
    } else {
        None
    };
    if let Some((cond, want)) = count {
        let _ = writeln!(
            o,
            "    if {cond} {{\n        return Err(rt::count({}, {}, args.len()));\n    }}",
            lit(path),
            lit(&want)
        );
    }
    let mut call: Vec<String> = vec!["cx".into()];
    let (_, accessor) = service_of(f, ns);
    if f.handle.is_some() {
        call.push("this".into());
    }
    if let (Some(iface), Some(n)) = (&f.interface, ns) {
        call.push(format!("{iface}Binding::{}", camel(&n.name)));
    }
    for (i, p) in fixed.iter().enumerate() {
        let what = lit(&format!("argument {} ({}) of {path}", i + 1, p.name));
        let a = format!("a{i}");
        let arg = format!("&args[{i}]");
        let line = if let Some(rec) = &p.list_of {
            format!("    let {a} = <Vec<{rec}> as crate::value::FromValue>::from_value({arg}, {what})?;")
        } else if let Some(rec) = &p.record {
            if p.optional {
                format!(
                    "    let {a}: {rec} = if args.len() > {i} {{ <{rec} as crate::value::FromValue>::from_value({arg}, {what})? }} else {{ {rec}::default() }};"
                )
            } else {
                format!("    let {a} = <{rec} as crate::value::FromValue>::from_value({arg}, {what})?;")
            }
        } else if p.structured {
            format!("    let {a} = rt::arg(rt::json({arg}), {what}, \"a structured value\", {arg})?;")
        } else {
            match p.ty.base() {
                Type::Handle(h) => format!(
                    "    let {a} = rt::arg(rt::handle({arg}, HandleType::{h} as u16), {what}, {}, {arg})?;",
                    lit(&format!("a {h} (a handle the API gave)"))
                ),
                Type::Enum(e) => format!("    let {a} = <{e} as crate::value::FromValue>::from_value({arg}, {what})?;"),
                Type::Bool => format!("    let {a} = rt::arg(rt::boolean({arg}), {what}, \"a boolean\", {arg})?;"),
                Type::Int => {
                    format!("    let {a} = rt::arg(rt::int({arg}), {what}, \"a whole number within +-2^53\", {arg})?;")
                }
                Type::Number => {
                    format!("    let {a} = rt::arg(rt::number({arg}), {what}, \"a finite number\", {arg})?;")
                }
                Type::String => format!("    let {a} = rt::arg(rt::string({arg}), {what}, \"a string\", {arg})?;"),
                Type::Bytes => format!(
                    "    let {a} = rt::arg(rt::bytes({arg}), {what}, {}, {arg})?;",
                    lit(&format!("bytes, at most {} of them", 4u32 << 20))
                ),
                Type::Callback => {
                    format!("    let {a} = rt::arg(rt::callback({arg}), {what}, \"a function\", {arg})?;")
                }
                Type::Feature => {
                    format!(
                        "    let {a} = rt::arg(rt::string({arg}), {what}, \"a feature's name\", {arg}).map(Feature::by_name)?;"
                    )
                }
                other => format!("    let {a}: () = unreachable!({});", lit(&format!("a {} parameter", other.kind()))),
            }
        };
        let _ = writeln!(o, "{line}");
        call.push(if p.record.is_some() || p.list_of.is_some() { format!("&{a}") } else { a });
    }
    if variadic {
        let _ = writeln!(
            o,
            "    for (k, v) in args.iter().enumerate().skip({n}) {{\n        if !rt::part(v) {{\n            \
             return Err(crate::error::ApiError::argument(format!(\"argument {{}} of {path} is not a value log can print\", k + 1)));\n        }}\n    }}"
        );
        call.push(format!("&args[{n}..]"));
    }
    if f.is_async {
        let _ = writeln!(o, "    let promise = cx.host.promise();");
        call.push("promise".into());
    }
    let mut invoke = format!("svc.{accessor}().{}({})", rust_ident(&f.name), call.join(", "));
    if let Some(u) = &f.unknown_name {
        let _ = write!(invoke, ".map_err(|e| rt::unknown(e, {}, a{}))", lit(&u.list), u.index);
    }
    match &f.returns {
        Some(r) if !f.is_async && !f.subscribes => {
            let _ = writeln!(o, "    let r = {invoke}?;");
            if let Some(check) = valid(&r.ty, "(&r)") {
                let _ = writeln!(o, "    if !({check}) {{\n        return Err(rt::bad_result({}));\n    }}", lit(path));
            }
            let _ = writeln!(o, "    Ok({})", to_value(s, &r.ty, "(&r)", "&|f| svc.has(f)"));
        }
        _ => {
            let _ = writeln!(o, "    {invoke}?;\n    Ok(crate::value::Value::Null)");
        }
    }
    let _ = writeln!(o, "}}\n");
}

/// The tables: functions (with their thunks), events, filters, modules, constants, the write rules, the shipped
/// JavaScript, and the typed resolvers of the asynchronous functions.
#[allow(clippy::too_many_lines)]
fn tables(o: &mut String, s: &Schema) {
    let fns: Vec<(Option<&Namespace>, &Function)> = s.all_functions().collect();
    let _ = writeln!(o, "// ---- functions ----\n");
    let _ = writeln!(
        o,
        "/// A function's index in `FUNCTIONS`.\n#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\npub enum FunctionId {{"
    );
    for (i, (_, f)) in fns.iter().enumerate() {
        let _ = writeln!(o, "    /// `{}`.\n    {} = {i},", f.path, camel(&f.path));
    }
    let _ = writeln!(o, "}}\n");
    let _ = writeln!(
        o,
        "impl FunctionId {{\n    /// Its spec.\n    pub fn spec(self) -> &'static FunctionSpec {{\n        &FUNCTIONS[self as usize]\n    }}\n}}\n"
    );
    let _ = writeln!(
        o,
        "/// A function's thunk: the checks (context, permission, feature, arguments), the service's call, the result's\n\
         /// check and its `Value`.\npub type Thunk = fn(&dyn ApiServices, &mut crate::call::CallCx<'_>, &[crate::value::Value]) -> crate::error::ApiResult<crate::value::Value>;\n"
    );
    let _ = writeln!(
        o,
        "/// One function a script calls.\n#[derive(Debug, Clone, Copy)]\npub struct FunctionSpec {{\n    \
         pub id: FunctionId,\n    /// `game.flags.get`; `has` in the module claysong; `action.held` for a handle's own method.\n    \
         pub path: &'static str,\n    /// Its namespace; none for a handle's own method.\n    pub namespace: Option<Namespace>,\n    \
         pub name: &'static str,\n    pub permission: Option<Permission>,\n    /// The `Context::bit()`s where it may be called.\n    \
         pub contexts: u8,\n    pub feature: Option<Feature>,\n    pub since: (u16, u16),\n    \
         /// The result is frozen and the same within a game frame (the engine keeps it).\n    pub cache_frame: bool,\n    \
         /// It returns a Promise the service settles later.\n    pub is_async: bool,\n    \
         /// Bit i: fixed argument i is a structured value, which the engine gives as `Value::Json`.\n    pub json_args: u32,\n    \
         /// Bit i: fixed argument i is a record, which the engine gives as `Value::Record`.\n    pub record_args: u32,\n    \
         /// The argument that is a callback, which the engine keeps.\n    pub callback_arg: Option<usize>,\n    \
         /// Its result is a Subscription of that callback, made by the engine; else the callback is let go when the call\n    \
         /// returns.\n    pub subscribes: bool,\n    /// A method of this handle type: its handle goes first, before the script's arguments.\n    \
         pub handle: Option<HandleType>,\n    /// The handle type its result is.\n    pub result_handle: Option<HandleType>,\n    \
         /// A method of this handle type's objects too (its handle the first argument).\n    pub method: Option<HandleType>,\n    \
         /// The method is also that handle's `[Symbol.dispose]`.\n    pub dispose: bool,\n    \
         /// The error classes it throws.\n    pub throws: &'static [crate::error::ErrorClass],\n    pub call: Thunk,\n}}\n"
    );
    for (ns, f) in &fns {
        thunk(o, s, *ns, f);
    }
    let _ =
        writeln!(o, "/// Every function, by `FunctionId`.\npub static FUNCTIONS: [FunctionSpec; {}] = [", fns.len());
    for (ns, f) in &fns {
        let json_args: u32 = f.params.iter().enumerate().filter(|(_, p)| p.structured).map(|(i, _)| 1u32 << i).sum();
        let record_args: u32 = f
            .params
            .iter()
            .enumerate()
            .filter(|(_, p)| p.record.is_some() || p.list_of.is_some())
            .map(|(i, _)| 1u32 << i)
            .sum();
        let ctx_bits: u32 =
            f.contexts.iter().filter_map(|c| s.contexts.iter().position(|x| &x.name == c)).map(|i| 1u32 << i).sum();
        let result_handle = f.returns.as_ref().and_then(|r| match &r.ty {
            Type::Handle(h) => Some(format!("HandleType::{h}")),
            _ => None,
        });
        let throws: Vec<String> =
            f.throws.iter().map(|e| format!("crate::error::ErrorClass::{}", error_variant(e))).collect();
        let _ = writeln!(
            o,
            "    FunctionSpec {{ id: FunctionId::{}, path: {}, namespace: {}, name: {}, permission: {}, contexts: {ctx_bits}, feature: {}, \
             since: {}, cache_frame: {}, is_async: {}, json_args: {json_args:#x}, record_args: {record_args:#x}, callback_arg: {}, \
             subscribes: {}, handle: {}, result_handle: {}, method: {}, dispose: {}, throws: &[{}], call: call_{} }},",
            camel(&f.path),
            lit(&f.path),
            opt(ns.map(|n| format!("Namespace::{}", camel(&n.name)))),
            lit(&f.name),
            perm_expr(&f.permission),
            feature_expr(f.feature.as_deref()),
            since(&f.since),
            f.cache_frame,
            f.is_async,
            opt(f.callback.map(|c| c.to_string())),
            f.subscribes,
            opt(f.handle.as_ref().map(|h| format!("HandleType::{h}"))),
            opt(result_handle),
            opt(f.method.as_ref().map(|h| format!("HandleType::{h}"))),
            f.dispose,
            throws.join(", "),
            c_ident(&f.path)
        );
    }
    let _ = writeln!(o, "];\n");
    let _ = writeln!(
        o,
        "/// The function at that path.\npub fn function(path: &str) -> Option<&'static FunctionSpec> {{\n    FUNCTIONS.iter().find(|f| f.path == path)\n}}\n"
    );

    // async functions: their typed resolvers
    let asyncs: Vec<&Function> = fns.iter().map(|(_, f)| *f).filter(|f| f.is_async).collect();
    let _ = writeln!(
        o,
        "/// How a service settles an asynchronous function's Promise with its typed answer (from any thread)."
    );
    let _ = writeln!(o, "pub mod resolve {{");
    for f in asyncs {
        let Some(r) = &f.returns else { continue };
        doc(o, &format!("`{}`'s Promise resolved with its {} ({}).", f.path, r.ty.text(), r.doc), "    ");
        let ty = owned_type(&r.ty);
        let ty = if matches!(r.ty.base(), Type::Enum(_) | Type::Record(_)) { format!("super::{ty}") } else { ty };
        let v = match r.ty.base() {
            Type::Bool => "crate::value::Value::Bool(value)".to_owned(),
            Type::Int => "crate::value::Value::Int(value)".to_owned(),
            Type::Number => "crate::value::Value::Number(value)".to_owned(),
            Type::String => "crate::value::Value::String(value)".to_owned(),
            Type::Value => "crate::value::Value::Json(value)".to_owned(),
            Type::Bytes => "crate::value::Value::Bytes(value.into())".to_owned(),
            Type::Handle(_) => "crate::value::Value::Handle(value)".to_owned(),
            Type::Enum(_) => "crate::value::Value::String(value.name().to_owned())".to_owned(),
            _ => "crate::value::ToValue::to_value(&value)".to_owned(),
        };
        let _ = writeln!(
            o,
            "    pub fn {}(promise: crate::call::Promise, value: {ty}) {{\n        promise.resolve({v});\n    }}\n",
            c_ident(&f.path)
        );
    }
    let _ = writeln!(o, "}}\n");

    // events
    let evs = s.events_in_order();
    let _ = writeln!(o, "// ---- events, in the order they fire within their phase ----\n");
    let _ = writeln!(
        o,
        "/// An event's index in `EVENTS`.\n#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\npub enum EventId {{"
    );
    for (i, e) in evs.iter().enumerate() {
        let _ = writeln!(o, "    /// `{}`.\n    {} = {i},", e.path, camel(&e.path));
    }
    let _ = writeln!(o, "}}\n");
    let _ = writeln!(
        o,
        "/// A filtered event's filter: the options record `on()` takes in place of the options, each of its fields a\n\
         /// payload field of the same type.\n#[derive(Debug, Clone, Copy)]\npub struct EventFilter {{\n    \
         /// The record's name.\n    pub record: &'static str,\n    /// Its fields.\n    pub fields: &'static [&'static str],\n    \
         /// Reads and checks a filter a listener gave (`what` names it in an `ArgumentError`): the fields it gave.\n    \
         pub parse: fn(&crate::value::Value, &str) -> crate::error::ApiResult<crate::value::Value>,\n}}\n\n\
         impl EventFilter {{\n    /// Whether a payload (its `Value`) matches a filter `parse` made: equal in every field the filter gives (a\n    \
         /// payload without one never matches it).\n    pub fn matches(&self, filter: &crate::value::Value, payload: &crate::value::Value) -> bool {{\n        \
         self.fields.iter().all(|name| match filter.field(name) {{\n            None | Some(crate::value::Value::Null) => true,\n            \
         Some(want) => payload.field(name).is_some_and(|got| got == want),\n        }})\n    }}\n}}\n"
    );
    let _ = writeln!(
        o,
        "/// One event: an object with `on(listener, options)`.\n#[derive(Debug, Clone, Copy)]\npub struct EventSpec {{\n    \
         pub id: EventId,\n    /// `game.frame`; `action.pressed` for a handle's.\n    pub path: &'static str,\n    \
         /// Its namespace; none for a handle's.\n    pub namespace: Option<Namespace>,\n    pub name: &'static str,\n    \
         pub phase: Phase,\n    /// Its place among the phase's events.\n    pub order: u16,\n    pub thread: Thread,\n    \
         /// Checked when a mod subscribes.\n    pub permission: Option<Permission>,\n    pub feature: Option<Feature>,\n    \
         /// The record it carries.\n    pub payload: &'static str,\n    pub since: (u16, u16),\n    \
         /// Fired for one mod at a time (scope \"mod\").\n    pub to_mod: bool,\n    \
         /// An event of each handle of this type.\n    pub handle: Option<HandleType>,\n    \
         /// Its filter: `on()` takes it in place of `SubscribeOptions`.\n    pub filter: Option<EventFilter>,\n    \
         /// `on()` needs the filter, a field of it given: it tells only what it is asked.\n    pub filter_required: bool,\n    \
         /// `on()` also takes, first, the ids (the payload's `id`, the mod's own settings) it is told of.\n    pub filter_ids: bool,\n}}\n\n\
         impl EventSpec {{\n    /// What `on(listener, filter)` gave as its second argument, read: the filter's fields given (`None` for none),\n    \
         /// or `ArgumentError` for a bad one, and for none (or one with no field) where the filter is required.\n    \
         pub fn filter_of(&self, given: Option<&crate::value::Value>, what: &str) -> crate::error::ApiResult<Option<crate::value::Value>> {{\n        \
         let Some(f) = &self.filter else {{ return Ok(None) }};\n        \
         let parsed = match given {{\n            None | Some(crate::value::Value::Null) => None,\n            Some(v) => Some((f.parse)(v, what)?),\n        }};\n        \
         let empty = parsed.as_ref().is_none_or(|v| matches!(v, crate::value::Value::Record(x) if x.is_empty()));\n        \
         if self.filter_required && empty {{\n            \
         return Err(crate::error::ApiError::argument(format!(\"{{}} needs a filter ({{}}) with at least one of its fields\", self.path, f.record)));\n        }}\n        \
         Ok(parsed)\n    }}\n}}\n"
    );
    let filters_used: BTreeSet<&str> = evs.iter().filter_map(|e| e.filter.as_deref()).collect();
    for rec in &filters_used {
        let _ = writeln!(
            o,
            "fn parse_filter_{}(v: &crate::value::Value, what: &str) -> crate::error::ApiResult<crate::value::Value> {{\n    \
             let f = <{rec} as crate::value::FromValue>::from_value(v, what)?;\n    Ok(crate::value::ToValue::to_value(&f))\n}}\n",
            c_ident(rec)
        );
    }
    let _ = writeln!(o, "/// Every event, by `EventId`.\npub static EVENTS: [EventSpec; {}] = [", evs.len());
    for e in &evs {
        // (the namespace that declares it: "claysong"'s own events, such as `stopping`, have no dot in their path)
        let ns = if e.handle.is_some() {
            None
        } else {
            s.namespaces
                .iter()
                .find(|n| n.events.iter().any(|x| std::ptr::eq(x, *e)))
                .map(|n| format!("Namespace::{}", camel(&n.name)))
        };
        let filter = e.filter.as_ref().map(|filt| {
            let fields: Vec<String> = e.filter_fields.iter().map(|x| lit(x)).collect();
            format!(
                "EventFilter {{ record: {}, fields: &[{}], parse: parse_filter_{} }}",
                lit(filt),
                fields.join(", "),
                c_ident(filt)
            )
        });
        let _ = writeln!(
            o,
            "    EventSpec {{ id: EventId::{}, path: {}, namespace: {}, name: {}, phase: Phase::{}, order: {}, thread: Thread::{}, \
             permission: {}, feature: {}, payload: {}, since: {}, to_mod: {}, handle: {}, filter: {}, filter_required: {}, filter_ids: {} }},",
            camel(&e.path),
            lit(&e.path),
            opt(ns),
            lit(&e.name),
            camel(&e.phase),
            e.order,
            camel(&e.thread),
            perm_expr(&e.permission),
            feature_expr(e.feature.as_deref()),
            lit(&e.payload),
            since(&e.since),
            e.to_mod,
            opt(e.handle.as_ref().map(|h| format!("HandleType::{h}"))),
            opt(filter),
            e.filter_required,
            e.filter_ids.is_some()
        );
    }
    let _ = writeln!(o, "];\n");

    // filters
    let fls = s.filters_in_order();
    let _ = writeln!(
        o,
        "// ---- filters (spec 8.2): `name(filter, options?)` subscribes a function that changes a draft ----\n"
    );
    let _ = writeln!(
        o,
        "/// A filter's index in `FILTERS`.\n#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\npub enum FilterId {{"
    );
    for (i, x) in fls.iter().enumerate() {
        let _ = writeln!(o, "    /// `{}`.\n    {} = {i},", x.path, camel(&x.path));
    }
    let _ = writeln!(o, "}}\n");
    let _ = writeln!(
        o,
        "/// One filter.\n#[derive(Debug, Clone, Copy)]\npub struct FilterSpec {{\n    pub id: FilterId,\n    pub path: &'static str,\n    \
         pub namespace: Namespace,\n    pub name: &'static str,\n    pub phase: Phase,\n    /// Its place among the phase's filters.\n    \
         pub order: u16,\n    pub thread: Thread,\n    pub permission: Permission,\n    pub feature: Feature,\n    \
         /// The record it filters.\n    pub draft: &'static str,\n    /// The draft's fields a filter cannot change.\n    \
         pub readonly: &'static [&'static str],\n    /// The exclusive claim `exclusive: true` takes; none: none may be exclusive.\n    \
         pub claim: Option<&'static str>,\n    pub since: (u16, u16),\n    \
         /// Reads and checks the draft a script's filter left (`what` names it in an `ArgumentError`), as an\n    \
         /// argument of its record is: the draft's `Value`.\n    \
         pub check_draft: fn(&crate::value::Value, &str) -> crate::error::ApiResult<crate::value::Value>,\n}}\n"
    );
    let drafts: BTreeSet<&str> = fls.iter().map(|x| x.draft.as_str()).collect();
    for rec in &drafts {
        let _ = writeln!(
            o,
            "fn check_draft_{}(v: &crate::value::Value, what: &str) -> crate::error::ApiResult<crate::value::Value> {{\n    \
             let d = <{rec} as crate::value::FromValue>::from_value(v, what)?;\n    Ok(crate::value::ToValue::to_value(&d))\n}}\n",
            c_ident(rec)
        );
    }
    let _ = writeln!(o, "/// Every filter, by `FilterId`.\npub static FILTERS: [FilterSpec; {}] = [", fls.len());
    for x in &fls {
        // (in the draft record's order)
        let readonly: Vec<String> = s
            .record(&x.draft)
            .map(|r| r.fields.iter().filter(|f| x.readonly.contains(&f.name)).map(|f| lit(&f.name)).collect())
            .unwrap_or_default();
        let readonly = format!("&[{}]", readonly.join(", "));
        let ns = x.path.rsplit_once('.').map_or(ROOT_NS, |(n, _)| n);
        let _ = writeln!(
            o,
            "    FilterSpec {{ id: FilterId::{}, path: {}, namespace: Namespace::{}, name: {}, phase: Phase::{}, order: {}, thread: Thread::{}, \
             permission: Permission::{}, feature: Feature::{}, draft: {}, readonly: {readonly}, claim: {}, since: {}, \
             check_draft: check_draft_{} }},",
            camel(&x.path),
            lit(&x.path),
            camel(ns),
            lit(&x.name),
            camel(&x.phase),
            x.order,
            camel(&x.thread),
            perm_variant(&x.permission),
            camel(&x.feature),
            lit(&x.draft),
            opt(x.claim.as_deref().map(lit)),
            since(&x.since),
            c_ident(&x.draft)
        );
    }
    let _ = writeln!(o, "];\n");

    // constants
    let consts: Vec<(&Namespace, &crate::model::Constant)> =
        s.namespaces.iter().flat_map(|n| n.constants.iter().map(move |c| (n, c))).collect();
    let _ = writeln!(o, "// ---- constants: a string's value is here, a record's is the service's ----\n");
    for (n, c) in consts.iter().filter(|(_, c)| c.value.is_none()) {
        let _ = writeln!(
            o,
            "#[allow(clippy::all)]\nfn const_{}(svc: &dyn ApiServices, cx: &mut crate::call::CallCx<'_>) -> crate::error::ApiResult<crate::value::Value> {{\n    \
             let r = svc.{}().{}(cx)?;",
            c_ident(&c.path),
            rust_ident(&n.name),
            rust_ident(&c.name)
        );
        if let Some(check) = valid(&c.ty, "(&r)") {
            let _ = writeln!(o, "    if !({check}) {{\n        return Err(rt::bad_result({}));\n    }}", lit(&c.path));
        }
        let _ = writeln!(o, "    Ok({})\n}}\n", to_value(s, &c.ty, "(&r)", "&|f| svc.has(f)"));
    }
    let _ = writeln!(
        o,
        "/// A constant's value: a string's, or how a record's is read (checked like a function's result).\n#[derive(Debug, Clone, Copy)]\n\
         pub enum ConstValue {{\n    Text(&'static str),\n    Record(fn(&dyn ApiServices, &mut crate::call::CallCx<'_>) -> crate::error::ApiResult<crate::value::Value>),\n}}\n\n\
         /// One constant.\n#[derive(Debug, Clone, Copy)]\npub struct ConstantSpec {{\n    pub namespace: Namespace,\n    pub name: &'static str,\n    \
         pub path: &'static str,\n    pub value: ConstValue,\n}}\n"
    );
    let _ = writeln!(o, "/// Every constant.\npub static CONSTANTS: [ConstantSpec; {}] = [", consts.len());
    for (n, c) in &consts {
        let value = match &c.value {
            Some(v) => format!("ConstValue::Text({})", lit(v)),
            None => format!("ConstValue::Record(const_{})", c_ident(&c.path)),
        };
        let _ = writeln!(
            o,
            "    ConstantSpec {{ namespace: Namespace::{}, name: {}, path: {}, value: {value} }},",
            camel(&n.name),
            lit(&c.name),
            lit(&c.path)
        );
    }
    let _ = writeln!(o, "];\n");

    // modules
    let include =
        |rel: &str| format!("include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {}))", lit(&format!("/../../{rel}")));
    let _ = writeln!(
        o,
        "// ---- modules: what a script imports ----\n\n/// A module a script imports.\n#[derive(Debug, Clone, Copy)]\npub struct ModuleSpec {{\n    \
         /// The specifier: `claysong/game`.\n    pub name: &'static str,\n    /// Its namespace, whose object is its default export; none for a reserved or JavaScript one.\n    \
         pub namespace: Option<Namespace>,\n    /// A name kept for a later version: importing it is refused with that reason.\n    pub reserved: bool,\n    \
         /// Why it is kept, or what it is.\n    pub doc: &'static str,\n    /// The JavaScript Claysong ships for it, as the repository has it, and its path (`game/modapi/ui/runtime.js`).\n    \
         pub js: Option<(&'static str, &'static str)>,\n    /// The features `has()` answers for a JavaScript module.\n    pub features: &'static [Feature],\n    \
         /// The permissions its JavaScript checks.\n    pub permissions: &'static [Permission],\n}}\n"
    );
    let _ =
        writeln!(o, "/// Every module, `claysong` first.\npub static MODULES: [ModuleSpec; {}] = [", s.modules.len());
    for m in &s.modules {
        let js = m.js.as_deref().map(|rel| format!("({}, {})", include(rel), lit(&paths::modapi_rel(rel))));
        let feats: Vec<String> = m.features.iter().map(|f| format!("Feature::{}", camel(f))).collect();
        let perms: Vec<String> = m.permissions.iter().map(|p| format!("Permission::{}", perm_variant(p))).collect();
        let _ = writeln!(
            o,
            "    ModuleSpec {{ name: {}, namespace: {}, reserved: {}, doc: {}, js: {}, features: &[{}], permissions: &[{}] }},",
            lit(&m.name),
            opt(m.ns.as_deref().map(|n| format!("Namespace::{}", camel(n)))),
            m.reserved,
            lit(&squash(&m.doc)),
            opt(js),
            feats.join(", "),
            perms.join(", ")
        );
    }
    let _ = writeln!(o, "];\n");
    let host: Vec<String> =
        paths::HOST_JS.iter().map(|rel| format!("({}, {})", lit(&paths::modapi_rel(rel)), include(rel))).collect();
    let _ = writeln!(
        o,
        "/// The JavaScript Claysong ships that is no module (the game's test runner, which `claysong/testing` evaluates): its\n\
         /// path and its source.\npub static HOST_JS: [(&str, &str); {}] = [{}];\n",
        host.len(),
        host.join(", ")
    );

    // writes
    let wr = &s.writes;
    let _ = writeln!(
        o,
        "// ---- writes: the rules every flag write keeps ({}.toml's [[writable]], [[deny]] and [[range]]) ----\n\n\
         /// A kind of flag a mod may write, and the values it takes.\n#[derive(Debug, Clone, Copy)]\n\
         pub struct FlagKind {{\n    pub kind: &'static str,\n    pub min: i64,\n    pub max: i64,\n}}\n\n\
         /// A flag whose values are bounded more than its kind: min to max, and at most `max_flag`'s value now when there\n\
         /// is one. `field` (and `max_field`): the `PlayerState` field the flag is, which `player.set` writes.\n\
         #[derive(Debug, Clone, Copy)]\npub struct FlagRange {{\n    pub flag: &'static str,\n    pub field: Option<&'static str>,\n    \
         pub min: i64,\n    pub max: i64,\n    pub max_flag: Option<&'static str>,\n    pub max_field: Option<&'static str>,\n}}\n",
        crate::load::WRITES_NS
    );
    let kinds: Vec<String> = wr
        .writable
        .iter()
        .map(|k| format!("FlagKind {{ kind: {}, min: {}, max: {} }}", lit(&k.kind), k.min, k.max))
        .collect();
    let _ = writeln!(
        o,
        "/// The kinds of flag a mod may write.\npub static FLAG_KINDS: [FlagKind; {}] = [{}];",
        kinds.len(),
        kinds.join(", ")
    );
    let deny: Vec<String> = wr.deny.iter().map(|d| lit(&d.flag)).collect();
    let _ = writeln!(
        o,
        "/// The flags no mod writes, by the game's name.\npub static FLAG_DENY: [&str; {}] = [{}];",
        deny.len(),
        deny.join(", ")
    );
    let _ = writeln!(
        o,
        "/// The flags bounded more than their kind.\npub static FLAG_RANGES: [FlagRange; {}] = [",
        wr.ranges.len()
    );
    for r in &wr.ranges {
        let _ = writeln!(
            o,
            "    FlagRange {{ flag: {}, field: {}, min: {}, max: {}, max_flag: {}, max_field: {} }},",
            lit(&r.flag),
            opt(r.field.as_deref().map(lit)),
            r.min,
            r.max,
            opt(r.max_flag.as_deref().map(lit)),
            opt(r.max_field.as_deref().map(lit))
        );
    }
    let _ = writeln!(o, "];");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_text_is_escaped_outside_code() {
        assert_eq!(doc_escape("a [b] `c[0]` <d>"), "a \\[b\\] `c[0]` \\<d\\>");
    }

    #[test]
    fn permission_variants() {
        assert_eq!(perm_variant("state.read"), "StateRead");
        assert_eq!(perm_variant("net:<origin>"), "NetOrigin");
        assert_eq!(perm_variant("net:*"), "NetAny");
    }
}
