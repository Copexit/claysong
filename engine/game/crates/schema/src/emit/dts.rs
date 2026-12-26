//! `claysong.d.ts`: the TypeScript declarations of the API, one `declare module` a module (generate.py's
//! `emit_dts`).

use std::collections::BTreeSet;

use crate::error::SchemaError;
use crate::load::{FILTER_OPTIONS, ROOT_NS, SUBSCRIBE_OPTIONS};
use crate::model::{Event, Function, Namespace, Schema};
use crate::paths;
use crate::text::{idents, json_str_ascii as q, py_rstrip, squash, strip_block_comments, wrap};
use crate::ty::Type;

/// A type as TypeScript writes it; with a feature, `Opt<"feature", T>`.
pub(crate) fn ts_type(t: &Type, feature: Option<&str>) -> String {
    let inner = match t {
        Type::Optional(of) => ts_type(of, None) + " | null",
        Type::List(of) => {
            let inner = ts_type(of, None);
            if inner.contains(' ') { format!("readonly ({inner})[]") } else { format!("readonly {inner}[]") }
        }
        Type::Bool => "boolean".into(),
        Type::Int | Type::Number => "number".into(),
        Type::String => "string".into(),
        Type::Bytes => "ArrayBuffer".into(),
        Type::Value => "Value".into(),
        Type::Feature => "Feature".into(),
        Type::Callback => "() => void".into(),
        Type::Subscription => "Subscription".into(),
        Type::Record(n) | Type::Enum(n) | Type::Handle(n) | Type::Unit { name: n, .. } => n.clone(),
    };
    match feature {
        Some(f) => format!("Opt<\"{f}\", {inner}>"),
        None => inner,
    }
}

/// A doc comment of these lines at this indent.
pub(crate) fn ts_doc(lines: &[String], indent: &str) -> String {
    let mut out = vec![format!("{indent}/**")];
    for line in lines {
        out.push(py_rstrip(&format!("{indent} * {}", line.replace("*/", "*\\/"))).to_owned());
    }
    out.push(format!("{indent} */"));
    out.join("\n") + "\n"
}

fn doc(lines: &[&str], indent: &str) -> String {
    ts_doc(&lines.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(), indent)
}

/// The shared type names a type expression uses (for a module's import from "claysong").
fn ts_type_names(t: &Type, out: &mut BTreeSet<String>) {
    match t {
        Type::Optional(of) | Type::List(of) => ts_type_names(of, out),
        Type::Record(n) | Type::Enum(n) | Type::Unit { name: n, .. } | Type::Handle(n) => {
            out.insert(n.clone());
        }
        Type::Feature => {
            out.insert("Feature".into());
        }
        Type::Subscription => {
            out.insert("Subscription".into());
        }
        Type::Value => {
            out.insert("Value".into());
        }
        _ => {}
    }
}

fn doc_lines(text: &str, since: &str, extra: Vec<String>) -> Vec<String> {
    let mut lines = wrap(text, 108);
    lines.push(String::new());
    lines.extend(extra);
    lines.push(format!("@since {since}"));
    lines
}

fn fn_sig(f: &Function, params: &[crate::model::Param]) -> String {
    if let Some(ts) = &f.ts {
        return ts.clone();
    }
    let ps: Vec<String> = params
        .iter()
        .map(|p| {
            if p.variadic {
                let t = if p.ty == Type::Value { "unknown".to_owned() } else { ts_type(&p.ty, None) };
                format!("...{}: {t}[]", p.name)
            } else {
                let t = match (&p.ts, &p.ty) {
                    (Some(ts), _) => ts.clone(),
                    (None, Type::Bytes) => "Uint8Array | ArrayBuffer".into(),
                    (None, t) => ts_type(t, None),
                };
                format!("{}{}: {t}", p.name, if p.optional { "?" } else { "" })
            }
        })
        .collect();
    let mut ret = f.returns.as_ref().map_or_else(|| "void".to_owned(), |r| ts_type(&r.ty, None));
    if f.is_async {
        ret = format!("Promise<{ret}>");
    }
    format!("{}({}): {ret}", f.name, ps.join(", "))
}

fn fn_extra(f: &Function, params: &[crate::model::Param]) -> Vec<String> {
    let mut extra = vec![format!("@permission {}", f.permission), format!("@context {}", f.contexts.join(", "))];
    if let Some(feat) = &f.feature {
        extra.push(format!("@feature {feat}"));
    }
    for p in params {
        extra.push(format!("@param {} {}", p.name, squash(&p.doc)));
    }
    if let Some(r) = &f.returns {
        extra.push(format!("@returns {}", squash(&r.doc)));
    }
    for e in &f.throws {
        extra.push(format!("@throws {{{e}}}"));
    }
    extra
}

fn fn_doc(f: &Function, indent: &str) -> String {
    ts_doc(&doc_lines(&f.doc, &f.since, fn_extra(f, &f.params)), indent)
}

fn ev_type(e: &Event) -> String {
    match &e.filter {
        Some(filt) => {
            format!("{}<{}, {filt}>", if e.filter_required { "WatchedEvent" } else { "FilteredEvent" }, e.payload)
        }
        None => match &e.filter_ids {
            Some(ids) => format!("IdFilteredEvent<{}, {ids}>", e.payload),
            None => format!("Event<{}>", e.payload),
        },
    }
}

fn ev_extra(e: &Event) -> Vec<String> {
    let mut extra = vec![
        format!(
            "Fires at the `{}` phase on the {} thread, #{} in its order. Subscribe with `{}.on(listener)`.",
            e.phase, e.thread, e.order, e.name
        ),
        String::new(),
        format!("@permission {}", e.permission),
        format!("@feature {}", e.feature.as_deref().unwrap_or("None")),
    ];
    if e.permission != "none" {
        extra.push("@throws {PermissionError} from on()".into());
    }
    extra.push("@throws {NotAvailableError} from on()".into());
    extra
}

fn const_type(c: &crate::model::Constant) -> String {
    match &c.value {
        Some(v) => q(v),
        None => format!("Readonly<{}>", ts_type(&c.ty, None)),
    }
}

/// generate.py's last step: no blank line before a line that is only spaces and a closing brace.
fn tighten(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\n' {
            let mut j = i;
            while j < b.len() && b[j] == b'\n' {
                j += 1;
            }
            let mut k = j;
            while k < b.len() && b[k] == b' ' {
                k += 1;
            }
            if j - i >= 2 && k < b.len() && b[k] == b'}' {
                out.push('\n');
            } else {
                out.push_str(&text[i..j]);
            }
            i = j;
        } else {
            let next = text[i..].find('\n').map_or(b.len(), |p| i + p);
            out.push_str(&text[i..next]);
            i = next;
        }
    }
    let trimmed = out.trim_end_matches('\n');
    format!("{trimmed}\n")
}

/// `claysong.d.ts`, as generate.py's `emit_dts` wrote it.
#[allow(clippy::too_many_lines)]
pub fn dts(s: &Schema) -> Result<String, SchemaError> {
    let mut o = String::new();
    let ind = "  ";
    o += &super::slash_header(&s.hash);
    o += &format!(
        "//\n// The Claysong modding API, version {}, as modules: a mod reaches it only by import (there is no global).\n",
        s.version
    );
    o += "// Each module has named exports and a default export, its namespace object:\n//\n";
    o += "//     import { update } from \"claysong/game\";\n//     import log from \"claysong/log\";\n//\n";
    o += "// Each member says the permission it needs (`@permission`, granted through the manifest's `permissions`), where\n\
          // it may be called (`@context`), the version it arrived in (`@since`), its feature (`@feature`, for has() and a\n\
          // manifest's `requires`) and the error classes it throws. While the API is 0.x, a minor version may break.\n\n";
    o += "/// <reference lib=\"es2023\" />\n/// <reference lib=\"esnext.disposable\" />\n\n";

    // ---- the module claysong ----
    let root = s.namespace(ROOT_NS).expect("the schema has the namespace claysong");
    o += &ts_doc(&wrap(&root.doc, 108), "");
    o += "declare module \"claysong\" {\n";
    for c in &root.constants {
        o += &ts_doc(&doc_lines(&c.doc, &c.since, Vec::new()), ind);
        o += &format!("{ind}export const {}: {};\n\n", c.name, const_type(c));
    }
    for f in &root.functions {
        o += &fn_doc(f, ind);
        o += &format!("{ind}export function {};\n\n", fn_sig(f, &f.params));
    }
    for e in &root.events {
        o += &ts_doc(&doc_lines(&e.doc, &e.since, ev_extra(e)), ind);
        o += &format!("{ind}export const {}: {};\n\n", e.name, ev_type(e));
    }
    o += &ts_doc(
        &[format!(
            "A feature's name, for {{@url has}} and a manifest's `requires`: the closed list of API {}.",
            s.version
        )],
        ind,
    );
    let feature_list: String = s.features.iter().map(|f| format!("{ind}  | {}\n", q(&f.name))).collect();
    o += &format!("{ind}export type Feature =\n{};\n\n", feature_list.trim_end_matches('\n'));
    o += &doc(
        &[
            "The features the mod names in its manifest's `requires`: a mod's `claysong-env.d.ts` (written by",
            "`Longshot.exe mod types` from mod.toml) adds them, and {@url Opt} then drops their `null`. Empty here.",
        ],
        ind,
    );
    o += &format!("{ind}export interface RequiredFeatures {{}}\n\n");
    o += &doc(
        &[
            "A value whose feature a game build can lack: `T` when the mod `requires` feature `F` (so it never runs",
            "without it), `T | null` otherwise.",
        ],
        ind,
    );
    o += &format!("{ind}export type Opt<F extends Feature, T> = F extends keyof RequiredFeatures ? T : T | null;\n\n");
    o += &doc(&["A permission a manifest can ask for."], ind);
    let perms: Vec<String> = s
        .permissions
        .iter()
        .map(|p| match p.name.split_once('<') {
            Some((head, _)) => format!("`{head}${{string}}`"),
            None => q(&p.name),
        })
        .collect();
    o += &format!("{ind}export type Permission = {};\n\n", perms.join(" | "));
    o += &doc(&["The `name` of an error the API throws: one of its classes below (never the base)."], ind);
    let names: Vec<String> = s.thrown().iter().map(|e| q(&e.name)).collect();
    o += &format!("{ind}export type ErrorName = {};\n\n", names.join(" | "));
    if let Some(v) = &s.value {
        let mut lines = wrap(&format!("A structured value: {}", v.doc), 108);
        lines.push(String::new());
        lines.push(format!(
            "Limits: at most {} arrays and objects inside each other, and {} bytes as JSON text.",
            v.depth, v.bytes
        ));
        lines.push(
            "Give it a `type` alias rather than an `interface` for your own shapes: TypeScript lets a type alias, not \
             an interface, stand for an object of string keys."
                .into(),
        );
        o += &ts_doc(&lines, ind);
        o += &format!(
            "{ind}export type Value = null | boolean | number | string | readonly Value[] | {{ readonly [key: string]: Value }};\n\n"
        );
        o += &doc(
            &[
                "The mod's declared settings by id, each with its value's type: empty here. A mod's `claysong-env.d.ts`",
                "(written by `Longshot.exe mod types` from mod.toml's `settings`) adds them, and `settings.get`, `settings.set`",
                "and `useSetting` are typed from it.",
            ],
            ind,
        );
        o += &format!("{ind}export interface ModSettings {{}}\n\n");
        o += &doc(
            &["A declared setting's id: one of {@url ModSettings}' keys, or any string while the mod has none."],
            ind,
        );
        o += &format!(
            "{ind}export type SettingId = [keyof ModSettings] extends [never] ? string : Extract<keyof ModSettings, string>;\n\n"
        );
        o += &doc(&["A declared setting's value: its type in {@url ModSettings}, or a {@url Value}."], ind);
        o += &format!("{ind}export type SettingValue<K> = K extends keyof ModSettings ? ModSettings[K] : Value;\n\n");
        o += &doc(
            &[
                "A keybind setting's value: a key's name (`\"F6\"`) and a controller button's (`\"ZL\"`), each null when",
                "not bound.",
            ],
            ind,
        );
        o += &format!(
            "{ind}export type KeybindValue = {{ readonly key: string | null; readonly pad: string | null }};\n\n"
        );
        o += &doc(
            &[
                "A screen effect's params (`gfx.effect`, `Effect.set`): each a member of the shader's params block by name,",
                "a number for a `float` and a list of 2 to 4 numbers for a `vec2` to `vec4`.",
            ],
            ind,
        );
        o += &format!("{ind}export type EffectParams = {{ readonly [name: string]: number | readonly number[] }};\n\n");
        o += &doc(
            &[
                "What `gfx.effect` takes: the GLSL file in the mod's folder (compiled beside it by `Longshot.exe mod shaders`),",
                "where it runs (`afterUpscale` when left out), and its params' first values (0 when left out).",
            ],
            ind,
        );
        o += &format!(
            "{ind}export type EffectOptions = {{ readonly shader: string; readonly at?: Exclude<EffectPoint, \"output\">; readonly params?: EffectParams; readonly inputs?: readonly \"depth\"[] }};\n\n"
        );
    }
    o += &doc(
        &[
            "What an event's `on()` returns. `off()` ends it, and so does leaving a `using` block (the same",
            "function as `[Symbol.dispose]`); calling it twice does nothing. Stopping a mod ends them all (spec 7.6).",
        ],
        ind,
    );
    o += &format!(
        "{ind}export interface Subscription {{\n{ind}  off(): void;\n{ind}  [Symbol.dispose](): void;\n{ind}}}\n\n"
    );
    o += &doc(
        &[
            "An event of the game, such as `frame` and `update` of \"claysong/game\". Listeners are called in the",
            "mods' load order, then the order they subscribed in, each with its own copy of the payload.",
        ],
        ind,
    );
    o += &format!("{ind}export interface Event<T> {{\n");
    let inner = format!("{ind}  ");
    o += &doc(
        &[
            "Calls `listener` each time the event fires, from the next time on.",
            "",
            "@param listener Called with the event's payload.",
            "@param options None yet: a field this version does not have is an {@url ArgumentError}.",
            "@throws {PermissionError} {NotAvailableError} {ArgumentError} {LimitError}",
        ],
        &inner,
    );
    o += &format!("{ind}  on(listener: (e: T) => void, options?: {SUBSCRIBE_OPTIONS}): Subscription;\n");
    o += &format!("{ind}}}\n\n");
    o += &doc(
        &[
            "An event whose `on()` may name, first, the ids it is told of: `changed.on(\"text_speed\", fn)` or",
            "`changed.on([\"text_speed\", \"text_size\"], fn)` calls `fn` only with the payloads whose `id` is one of",
            "them. Without ids, with all.",
        ],
        ind,
    );
    o += &format!("{ind}export interface IdFilteredEvent<T, K extends string> extends Event<T> {{\n");
    o += &doc(
        &[
            "Calls `listener` each time the event fires for one of `ids`, from the next time on.",
            "",
            "@param ids An id, or a list of them: each the mod's own (one it does not declare is an",
            "{@url UnknownNameError}, when it subscribes).",
            "@param listener Called with the event's payload.",
            "@param options None yet: a field this version does not have is an {@url ArgumentError}.",
            "@throws {PermissionError} {NotAvailableError} {ArgumentError} {UnknownNameError} {LimitError}",
        ],
        &inner,
    );
    o += &format!(
        "{ind}  on(ids: K | readonly K[], listener: (e: T) => void, options?: {SUBSCRIBE_OPTIONS}): Subscription;\n"
    );
    o += &format!("{ind}  on(listener: (e: T) => void, options?: {SUBSCRIBE_OPTIONS}): Subscription;\n");
    o += &format!("{ind}}}\n\n");
    o += &doc(
        &[
            "What a filter's function is given (spec 8.2): the record it filters, its fields writable but `Fixed`,",
            "and `cancel()`, which gives the game nothing this time and runs no later filter. Nested records are",
            "drafts too (`draft.left.x = 0`); a field cannot be added, removed or given a value of another type.",
        ],
        ind,
    );
    o += &format!(
        "{ind}export type DeepMutable<T> = T extends object ? {{ -readonly [K in keyof T]: DeepMutable<T[K]> }} : T;\n"
    );
    o += &format!(
        "{ind}export type Draft<T, Fixed extends keyof T = never> = {{ readonly [K in Fixed]: T[K] }} & \
         DeepMutable<Omit<T, Fixed>> & {{\n{ind}  cancel(): void;\n{ind}}};\n\n"
    );
    o += &doc(
        &[
            "What every handle has: `release()` ends it, and so does leaving a `using` block (the same function as",
            "`[Symbol.dispose]`); releasing twice does nothing, and anything else a released handle is asked throws",
            "{@url StaleHandleError}. Stopping a mod releases all of its own.",
        ],
        ind,
    );
    o += &format!(
        "{ind}export interface Handle {{\n{ind}  release(): void;\n{ind}  [Symbol.dispose](): void;\n{ind}}}\n\n"
    );
    o += &doc(
        &[
            "An event whose `on()` takes a filter: the listener is called only with the payloads whose fields equal",
            "every field the filter gives (`spawned.on(fn, { type: \"Enemy_Octorok\" })`). Without one, with all.",
        ],
        ind,
    );
    o += &format!("{ind}export interface FilteredEvent<T, F> {{\n");
    o += &doc(
        &[
            "Calls `listener` each time the event fires with a payload the filter takes, from the next time on.",
            "",
            "@param listener Called with the event's payload.",
            "@param filter The payload's fields to match; left out, every payload.",
            "@throws {PermissionError} {NotAvailableError} {ArgumentError} {LimitError}",
        ],
        &inner,
    );
    o += &format!("{ind}  on(listener: (e: T) => void, filter?: F): Subscription;\n");
    o += &format!("{ind}}}\n\n");
    o += &doc(
        &[
            "An event that tells a listener only what its filter names, and nothing without one: the game watches only",
            "what some listener asked for (`flagChanged.on(fn, { flag: \"PlayerStatus.Life\" })`).",
        ],
        ind,
    );
    o += &format!("{ind}export interface WatchedEvent<T, F> {{\n");
    o += &doc(
        &[
            "Calls `listener` each time the event fires with a payload the filter takes, from the next time on.",
            "",
            "@param listener Called with the event's payload.",
            "@param filter What to be told of: at least one of its fields given.",
            "@throws {PermissionError} {NotAvailableError} {ArgumentError} {LimitError}",
        ],
        &inner,
    );
    o += &format!("{ind}  on(listener: (e: T) => void, filter: F): Subscription;\n");
    o += &format!("{ind}}}\n\n");
    if !s.handles.is_empty() {
        o +=
            &doc(&["What tells one kind of handle from another in the types (it is not a property at run time)."], ind);
        o += &format!("{ind}const handleKind: unique symbol;\n\n");
    }
    // error classes
    for e in &s.errors {
        o += &ts_doc(&wrap(&e.doc, 108), ind);
        if e.base {
            o += &format!(
                "{ind}export class {} extends Error {{\n{ind}  constructor(message?: string, options?: ErrorOptions);\n{ind}}}\n\n",
                e.name
            );
            continue;
        }
        let field_ty = |name: &str| match name {
            "permission" => "Permission",
            "feature" => "Feature",
            _ => "string",
        };
        let fields: String =
            e.fields.iter().map(|f| format!("{ind}  readonly {}: {};\n", f.name, field_ty(&f.name))).collect();
        let opts = if e.fields.is_empty() {
            "ErrorOptions".to_owned()
        } else {
            let parts: Vec<String> =
                e.fields.iter().map(|f| format!("readonly {}?: {}", f.name, field_ty(&f.name))).collect();
            format!("ErrorOptions & {{ {} }}", parts.join("; "))
        };
        o += &format!(
            "{ind}export class {} extends {} {{\n{ind}  readonly name: {};\n{fields}{ind}  constructor(message?: string, options?: {opts});\n{ind}}}\n\n",
            e.name,
            s.error_base().name,
            q(&e.name)
        );
    }
    // interfaces: written once, each binding a const of its type in its module
    for it in &s.interfaces {
        let mut lines = wrap(&it.doc, 108);
        lines.push(String::new());
        let bindings: Vec<String> = it.bindings.iter().map(|b| format!("`{b}`")).collect();
        lines.push(format!(
            "Bound as {}: each is an object with these functions (no `this`: they may be taken off it).",
            bindings.join(", ")
        ));
        lines.push(String::new());
        lines.push(format!("@since {}", it.since));
        o += &ts_doc(&lines, ind);
        o += &format!("{ind}export interface {} {{\n", it.name);
        for f in &it.functions {
            let mut extra = fn_extra(f, &f.params);
            extra.push(format!("@feature `<binding>.{}` (`{}.{}`...)", f.name, it.bindings[0], f.name));
            o += &ts_doc(&doc_lines(&f.doc, &f.since, extra), &inner);
            o += &format!("{ind}  {};\n", fn_sig(f, &f.params));
        }
        o += &format!("{ind}}}\n\n");
    }
    // handles: opaque objects whose only members are their methods and events
    for h in &s.handles {
        let mut lines = wrap(&h.doc, 108);
        if h.release.is_none() {
            lines.push(String::new());
            lines.push(
                "A handle of the game's: an object with no data of its own, only these members (a method of its module \
                 is the same as that function with the handle first). It is not data: it cannot be stored or sent as a \
                 `value`."
                    .into(),
            );
        }
        lines.push(String::new());
        lines.push(format!("@since {}", h.since));
        o += &ts_doc(&lines, ind);
        o += &format!("{ind}export interface {}{} {{\n", h.name, if h.own_release { " extends Handle" } else { "" });
        o += &format!("{ind}  readonly [handleKind]: {};\n", q(&h.name));
        for f in &h.functions {
            if Some(&f.name) == h.release.as_ref() {
                continue;
            }
            o += &fn_doc(f, &inner);
            o += &format!("{ind}  {};\n", fn_sig(f, &f.params));
        }
        for f in &h.methods {
            let rest = &f.params[1..];
            let (ns_path, _) = f.path.rsplit_once('.').unwrap_or((f.path.as_str(), ""));
            let mut extra = vec![format!("The same as `{}({}, ...)` of `{ns_path}`.", f.path, f.params[0].name)];
            extra.extend(fn_extra(f, rest));
            o += &ts_doc(&doc_lines(&f.doc, &f.since, extra), &inner);
            o += &format!("{ind}  {};\n", fn_sig(f, rest));
        }
        if let Some(d) = &h.dispose {
            let last = d.rsplit('.').next().unwrap_or(d);
            o += &ts_doc(&[format!("The same as `{last}()`: `using` ends it at the end of its block.")], &inner);
            o += &format!("{ind}  [Symbol.dispose](): void;\n");
        }
        for e in &h.events {
            let extra = vec![format!(
                "Fires at the `{}` phase on the {} thread, #{} in its order.",
                e.phase, e.thread, e.order
            )];
            o += &ts_doc(&doc_lines(&e.doc, &e.since, extra), &inner);
            o += &format!("{ind}  readonly {}: Event<{}>;\n", e.name, e.payload);
        }
        o += &format!("{ind}}}\n\n");
    }
    for u in &s.units {
        let mut lines = wrap(&u.doc, 108);
        lines.push(String::new());
        lines.push(format!("@since {}", u.since));
        o += &ts_doc(&lines, ind);
        o += &format!("{ind}export type {} = number;\n\n", u.name);
    }
    for e in &s.enums {
        let mut lines = wrap(&e.doc, 108);
        lines.push(String::new());
        lines.extend(e.values.iter().map(|v| format!("- `{}`: {}", v.name, squash(&v.doc))));
        lines.push(String::new());
        lines.push(format!("@since {}", e.since));
        o += &ts_doc(&lines, ind);
        let values: Vec<String> = e.values.iter().map(|v| q(&v.name)).collect();
        o += &format!("{ind}export type {} = {};\n\n", e.name, values.join(" | "));
    }
    for r in &s.records {
        let mut lines = wrap(&r.doc, 108);
        lines.push(String::new());
        lines.push(format!("@since {}", r.since));
        o += &ts_doc(&lines, ind);
        if r.fields.is_empty() {
            o += &format!("{ind}export interface {} {{}}\n\n", r.name);
            continue;
        }
        o += &format!("{ind}export interface {} {{\n", r.name);
        for f in &r.fields {
            let mut lines = wrap(&f.doc, 108);
            if let Some(feat) = &f.feature {
                lines.push(format!("Feature: `{feat}` (null on a build without it)."));
            }
            if f.since != r.since {
                lines.push(format!("@since {}", f.since));
            }
            o += &ts_doc(&lines, &inner);
            o += &format!(
                "{ind}  readonly {}{}: {};\n",
                f.name,
                if r.options { "?" } else { "" },
                ts_type(&f.ty, f.feature.as_deref())
            );
        }
        o += &format!("{ind}}}\n\n");
    }
    o += "}\n\n";

    // ---- the other modules ----
    let mut root_types: BTreeSet<String> = [
        "Value",
        "Subscription",
        "ModSettings",
        "SettingId",
        "SettingValue",
        "KeybindValue",
        "Feature",
        "EffectOptions",
        "EffectParams",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    root_types.extend(s.records.iter().map(|x| x.name.clone()));
    root_types.extend(s.enums.iter().map(|x| x.name.clone()));
    root_types.extend(s.units.iter().map(|x| x.name.clone()));
    root_types.extend(s.handles.iter().map(|x| x.name.clone()));
    let shared = |text: &str, names: &mut BTreeSet<String>| {
        for w in idents(text) {
            if root_types.contains(w) {
                names.insert(w.to_owned());
            }
        }
    };
    for m in s.modules.iter().skip(1) {
        if m.reserved || m.js.is_some() {
            continue;
        }
        let ns = s.namespace(m.ns.as_deref().unwrap_or_default()).expect("a module's namespace exists");
        let mut names: BTreeSet<String> = BTreeSet::new();
        let collect = |n: &Namespace, names: &mut BTreeSet<String>| {
            if let Some(i) = &n.implements {
                names.insert(i.clone());
            }
            for f in &n.functions {
                if f.interface.is_some() {
                    continue;
                }
                if let Some(ts) = &f.ts {
                    shared(ts, names);
                    continue;
                }
                for p in &f.params {
                    if let Some(ts) = &p.ts {
                        shared(ts, names);
                    }
                }
                for p in &f.params {
                    ts_type_names(&p.ty, names);
                }
                if let Some(r) = &f.returns {
                    ts_type_names(&r.ty, names);
                }
            }
            for e in &n.events {
                match &e.filter {
                    Some(filt) => {
                        names.insert((if e.filter_required { "WatchedEvent" } else { "FilteredEvent" }).into());
                        names.insert(e.payload.clone());
                        names.insert(filt.clone());
                    }
                    None => {
                        names.insert((if e.filter_ids.is_some() { "IdFilteredEvent" } else { "Event" }).into());
                        names.insert(e.payload.clone());
                    }
                }
            }
            for x in &n.filters {
                for name in ["Draft", "Subscription", FILTER_OPTIONS, x.draft.as_str()] {
                    names.insert(name.to_owned());
                }
            }
            for c in &n.constants {
                ts_type_names(&c.ty, names);
            }
        };
        collect(ns, &mut names);
        let children: Vec<&Namespace> =
            s.namespaces.iter().filter(|n| n.parent.as_deref() == Some(ns.name.as_str())).collect();
        // (a namespace nested in a child, storage.save.flags: a member of its parent's type, bound() below)
        let grandchildren = |c: &Namespace| -> Vec<&Namespace> {
            s.namespaces.iter().filter(|n| n.parent.as_deref() == Some(c.name.as_str())).collect()
        };
        // the module's namespace and every one nested in it, whose own types (ts_types) the module declares
        let mut nested: Vec<&Namespace> = vec![ns];
        for c in &children {
            collect(c, &mut names);
            nested.push(c);
            for g in grandchildren(c) {
                collect(g, &mut names);
                nested.push(g);
            }
        }
        for n in &nested {
            if let Some(ts) = &n.ts_types {
                shared(&strip_block_comments(ts), &mut names);
            }
        }
        let mut lines = wrap(&ns.doc, 108);
        lines.push(String::new());
        lines.push(format!("@feature {}", ns.name));
        lines.push(format!("@since {}", ns.since));
        o += &ts_doc(&lines, "");
        o += &format!("declare module {} {{\n", q(&m.name));
        if !names.is_empty() {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            o += &format!("{ind}import type {{ {} }} from \"claysong\";\n\n", list.join(", "));
        }
        for ts in nested.iter().filter_map(|n| n.ts_types.as_ref()) {
            for line in ts.trim_matches('\n').split('\n') {
                if line.is_empty() {
                    o += "\n";
                } else {
                    o += &format!("{ind}{line}\n");
                }
            }
            o += "\n";
        }
        let members = |n: &Namespace, indent: &str, o: &mut String| {
            for c in &n.constants {
                *o += &ts_doc(&doc_lines(&c.doc, &c.since, Vec::new()), indent);
                *o += &format!("{indent}export const {}: {};\n\n", c.name, const_type(c));
            }
            for f in &n.functions {
                *o += &fn_doc(f, indent);
                *o += &format!("{indent}export function {};\n\n", fn_sig(f, &f.params));
            }
            for e in &n.events {
                *o += &ts_doc(&doc_lines(&e.doc, &e.since, ev_extra(e)), indent);
                *o += &format!("{indent}export const {}: {};\n\n", e.name, ev_type(e));
            }
            for x in &n.filters {
                let fixed = if x.readonly.is_empty() {
                    "never".to_owned()
                } else {
                    x.readonly.iter().map(|r| q(r)).collect::<Vec<_>>().join(" | ")
                };
                let extra = vec![
                    format!(
                        "A filter: `filter` is called with a draft of {{@url {}}} at the `{}` phase, #{} in its order.",
                        x.draft, x.phase, x.order
                    ),
                    format!("@permission {}", x.permission),
                    format!("@feature {}", x.feature),
                    "@param filter Changes the draft; returns nothing.".into(),
                    match &x.claim {
                        Some(c) => format!("@param options `exclusive`: take the claim `{c}` and run last."),
                        None => "@param options Nothing may be exclusive here.".into(),
                    },
                    format!(
                        "@throws {{PermissionError}} {{NotAvailableError}} {{ArgumentError}} {{LimitError}}{}",
                        if x.claim.is_some() { " {ClaimError}" } else { "" }
                    ),
                ];
                *o += &ts_doc(&doc_lines(&x.doc, &x.since, extra), indent);
                *o += &format!(
                    "{indent}export function {}(filter: (draft: Draft<{}, {fixed}>) => void, options?: {FILTER_OPTIONS}): Subscription;\n\n",
                    x.name, x.draft
                );
            }
        };
        // a namespace that implements an interface: a const of that type, with its own members beside
        let bound = |n: &Namespace, indent: &str, o: &mut String| -> Result<(), SchemaError> {
            let own: Vec<&Function> = n.functions.iter().filter(|f| f.interface.is_none()).collect();
            let nested = grandchildren(n);
            let implements = n.implements.as_deref().unwrap_or_default();
            if own.is_empty() && n.events.is_empty() && n.constants.is_empty() && nested.is_empty() {
                *o += &format!("{indent}export const {}: {implements};\n\n", n.member);
                return Ok(());
            }
            *o += &format!("{indent}export const {}: {implements} & {{\n", n.member);
            let inner = format!("{indent}  ");
            for c in &n.constants {
                *o += &ts_doc(&doc_lines(&c.doc, &c.since, Vec::new()), &inner);
                *o += &format!("{indent}  readonly {}: {};\n", c.name, const_type(c));
            }
            for f in own {
                *o += &fn_doc(f, &inner);
                *o += &format!("{indent}  {};\n", fn_sig(f, &f.params));
            }
            for e in &n.events {
                *o += &ts_doc(&doc_lines(&e.doc, &e.since, ev_extra(e)), &inner);
                *o += &format!("{indent}  readonly {}: {};\n", e.name, ev_type(e));
            }
            for g in nested {
                // (its own nested namespaces: an object type of their functions)
                if !g.events.is_empty() || !g.constants.is_empty() || !g.filters.is_empty() || g.implements.is_some() {
                    return Err(SchemaError::invalid(g.name.clone(), "a namespace nested twice has functions only"));
                }
                let mut lines = wrap(&g.doc, 108);
                lines.push(String::new());
                lines.push(format!("@feature {}", g.name));
                lines.push(format!("@since {}", g.since));
                *o += &ts_doc(&lines, &inner);
                *o += &format!("{indent}  readonly {}: {{\n", g.member);
                for f in &g.functions {
                    *o += &fn_doc(f, &format!("{indent}    "));
                    *o += &format!("{indent}    {};\n", fn_sig(f, &f.params));
                }
                *o += &format!("{indent}  }};\n");
            }
            *o += &format!("{indent}}};\n\n");
            Ok(())
        };
        members(ns, ind, &mut o);
        for c in &children {
            let mut lines = wrap(&c.doc, 108);
            lines.push(String::new());
            lines.push(format!("@feature {}", c.name));
            lines.push(format!("@since {}", c.since));
            o += &ts_doc(&lines, ind);
            if c.implements.is_some() {
                bound(c, ind, &mut o)?;
                continue;
            }
            o += &format!("{ind}export namespace {} {{\n", c.member);
            members(c, &inner, &mut o);
            o += &format!("{ind}}}\n\n");
        }
        o += &ts_doc(
            &[format!("The module's namespace object, frozen: `import {} from {}`.", ns.member, q(&m.name))],
            ind,
        );
        let mut own: Vec<&str> = Vec::new();
        own.extend(ns.constants.iter().map(|c| c.name.as_str()));
        own.extend(ns.functions.iter().map(|f| f.name.as_str()));
        own.extend(ns.events.iter().map(|e| e.name.as_str()));
        own.extend(ns.filters.iter().map(|x| x.name.as_str()));
        own.extend(children.iter().map(|c| c.member.as_str()));
        let members_text: String = own.iter().map(|x| format!("{ind}  readonly {x}: typeof {x};\n")).collect();
        o += &format!("{ind}const namespace: {{\n{members_text}{ind}}};\n{ind}export default namespace;\n");
        o += "}\n\n";
    }
    // ---- the modules the host ships as JavaScript: their hand-written declarations ----
    let types: BTreeSet<&str> = s.modules.iter().filter_map(|m| m.types.as_deref()).collect();
    for rel in types {
        o += &format!("// ---- {} (hand-written, included by {}) ----\n\n", paths::modapi_rel(rel), paths::GENERATOR);
        let text = super::read_text(&paths::modapi_file(&s.root, rel))?;
        o += text.trim_end_matches('\n');
        o += "\n\n";
    }
    // ---- the system mods' exports: each library system mod's published declarations ----
    for (rel, path) in crate::system_mods::declaration_files(&s.root)? {
        let name = rel.rsplit('/').nth(1).unwrap_or_default().to_owned();
        o += &format!(
            "// ---- {rel} (system/{name}'s exports, written by hand; included by {}) ----\n\n",
            paths::GENERATOR
        );
        let text = super::read_text(&path)?;
        o += text.trim_end_matches('\n');
        o += "\n\n";
    }
    Ok(tighten(&o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_as_typescript() {
        let list = Type::List(Box::new(Type::Optional(Box::new(Type::Int))));
        assert_eq!(ts_type(&list, None), "readonly (number | null)[]");
        assert_eq!(ts_type(&Type::List(Box::new(Type::String)), None), "readonly string[]");
        assert_eq!(
            ts_type(&Type::Record("ActorTarget".into()), Some("actors.info.target")),
            "Opt<\"actors.info.target\", ActorTarget>"
        );
    }

    #[test]
    fn doc_comments() {
        assert_eq!(ts_doc(&["a */ b".into(), String::new()], "  "), "  /**\n   * a *\\/ b\n   *\n   */\n");
    }

    #[test]
    fn blank_lines_before_a_closing_brace_go() {
        assert_eq!(tighten("a {\n  b;\n\n  }\n\n}\n\n\n"), "a {\n  b;\n  }\n}\n");
        assert_eq!(tighten("a\n\n  b\n"), "a\n\n  b\n");
    }
}
