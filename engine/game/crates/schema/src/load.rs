//! Reading and checking the schema: a port of generate.py's `load()`, check for check, each refusal with its meaning
//! and the place it names (`types.toml [[record]] #3`, `record Vec3 field x`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use toml::{Table, Value as Tv};

use crate::error::{SchemaError, fail};
use crate::model::{
    Constant, Deny, Enum, EnumValue, ErrorDef, ErrorField, Event, Feature, FeatureKind, Field, Filter, FlagRange,
    Function, HandleType, Interface, Module, Named, Namespace, Param, Permission, Phase, Record, Returns, Risk, Schema,
    Unit, UnknownName, ValueLimits, WritableKind, Writes,
};
use crate::paths;
use crate::text::{self, py_strip};
use crate::ty::{Type, TypeNames, UnitOf};

/// The namespace of the module `claysong`, and the module.
pub(crate) const ROOT_NS: &str = "claysong";
pub(crate) const ROOT_MODULE: &str = "claysong";
/// The options record every event's `on()` takes, and the one every filter takes (its field `exclusive`).
pub(crate) const SUBSCRIBE_OPTIONS: &str = "SubscribeOptions";
pub(crate) const FILTER_OPTIONS: &str = "FilterOptions";
/// What an asynchronous function's Promise may settle with.
const ASYNC_RESULTS: [&str; 8] = ["bool", "bytes", "enum", "handle", "int", "number", "string", "value"];
/// What a list result may hold (besides records).
const LIST_ITEMS: [&str; 4] = ["bool", "int", "number", "string"];
/// The errors the bindings raise themselves: the schema must have each.
pub(crate) const E_STALE: &str = "StaleHandleError";
pub(crate) const E_CLAIM: &str = "ClaimError";
pub(crate) const E_ARGUMENT: &str = "ArgumentError";
pub(crate) const E_CONTEXT: &str = "ContextError";
pub(crate) const E_PERMISSION: &str = "PermissionError";
pub(crate) const E_FEATURE: &str = "NotAvailableError";
pub(crate) const E_UNKNOWN: &str = "UnknownNameError";
pub(crate) const E_LIMIT: &str = "LimitError";
pub(crate) const E_HOST: &str = "HostError";
const NEEDED_ERRORS: [&str; 9] =
    [E_STALE, E_CLAIM, E_ARGUMENT, E_CONTEXT, E_PERMISSION, E_FEATURE, E_UNKNOWN, E_LIMIT, E_HOST];
/// The namespace whose file holds the write rules, its tables, the flag kinds a write can name, the record whose
/// fields a range names and the function that writes them.
pub(crate) const WRITES_NS: &str = "game.flags";
const WRITE_TABLES: [&str; 3] = ["writable", "deny", "range"];
const FLAG_KINDS: [&str; 2] = ["bool", "int"];
const INT32: (i64, i64) = (-(1 << 31), (1 << 31) - 1);
pub(crate) const WRITES_RECORD: &str = "PlayerState";
pub(crate) const WRITES_SETTER: &str = "player.set";

/// Names a member may not have, so the same names work in JavaScript, Lua and C.
const RESERVED: &str = "and break do else elseif end false for function goto if in local nil not or repeat return then
    true until while await case catch class const continue debugger default delete enum export extends finally import
    instanceof let new null static super switch this throw try typeof var void with yield implements interface package
    private protected public arguments eval undefined auto char double extern float goto inline int long register
    restrict short signed sizeof struct typedef union unsigned volatile bool alignas alignof and_eq asm bitand bitor
    char8_t char16_t char32_t co_await co_return co_yield compl concept const_cast consteval constexpr constinit
    decltype dynamic_cast explicit friend mutable namespace noexcept not_eq nullptr operator or_eq reinterpret_cast
    requires static_assert static_cast template thread_local typeid typename using virtual wchar_t xor xor_eq
    constructor prototype toJSON toString valueOf hasOwnProperty isPrototypeOf propertyIsEnumerable toLocaleString
    then on off";
/// Type names the outputs already use, or that would shadow a JavaScript global in the declarations.
const RESERVED_TYPES: &str = "Feature Permission ErrorName Subscription Event Opt RequiredFeatures Module Value
    ModSettings SettingId SettingValue KeybindValue Draft DeepMutable Handle Object Function Array String Number
    Boolean Symbol BigInt Error Promise Map Set WeakMap WeakSet WeakRef RegExp Date JSON Math Reflect Proxy ArrayBuffer
    DataView Uint8Array Int8Array Uint16Array Int16Array Uint32Array Int32Array Float32Array Float64Array Iterator
    Record Partial Readonly ErrorOptions InternalError TypeError RangeError SyntaxError ReferenceError EvalError
    URIError AggregateError DisposableStack";

fn reserved(name: &str) -> bool {
    RESERVED.split_whitespace().any(|w| w == name)
}

fn reserved_type(name: &str) -> bool {
    RESERVED_TYPES.split_whitespace().any(|w| w == name)
}

// ---- reading TOML values the way generate.py does ----

/// A value as Python's `%s` prints it in a place's name (a missing one is `None`).
fn py_str(v: Option<&Tv>) -> String {
    match v {
        None => "None".into(),
        Some(Tv::String(s)) => s.clone(),
        Some(Tv::Boolean(b)) => (if *b { "True" } else { "False" }).into(),
        Some(other) => other.to_string(),
    }
}

/// generate.py's `keys`: a table with every required key and no key it does not know.
fn keys<'a>(at: &str, v: &'a Tv, required: &[&str], optional: &[&str]) -> Result<&'a Table, SchemaError> {
    let Some(t) = v.as_table() else { return fail(at, "expected a table") };
    keys_of(at, t, required, optional)?;
    Ok(t)
}

fn keys_of(at: &str, t: &Table, required: &[&str], optional: &[&str]) -> Result<(), SchemaError> {
    for k in required {
        if !t.contains_key(*k) {
            return fail(at, format!("missing '{k}'"));
        }
    }
    let mut extra: Vec<&str> =
        t.keys().map(String::as_str).filter(|k| !required.contains(k) && !optional.contains(k)).collect();
    if !extra.is_empty() {
        extra.sort_unstable();
        let allowed: Vec<&str> = required.iter().chain(optional).copied().collect();
        return fail(at, format!("unknown key(s) {} (allowed: {})", extra.join(", "), allowed.join(", ")));
    }
    Ok(())
}

/// generate.py's `text`: a string that is not blank.
fn text<'a>(at: &str, v: &'a Tv) -> Result<&'a str, SchemaError> {
    match v.as_str() {
        Some(s) if !py_strip(s).is_empty() => Ok(s),
        _ => fail(at, "expected a non-empty string"),
    }
}

/// A string (blank allowed), for words generate.py prints without checking them.
fn string<'a>(at: &str, what: &str, v: &'a Tv) -> Result<&'a str, SchemaError> {
    v.as_str().map_or_else(|| fail(at, format!("{what} must be a string")), Ok)
}

/// A key's string, or none.
fn opt_string(at: &str, t: &Table, key: &str) -> Result<Option<String>, SchemaError> {
    t.get(key).map(|v| string(at, key, v).map(str::to_owned)).transpose()
}

/// A key's list, empty when it is missing.
fn list<'a>(at: &str, t: &'a Table, key: &str) -> Result<&'a [Tv], SchemaError> {
    match t.get(key) {
        None => Ok(&[]),
        Some(Tv::Array(a)) => Ok(a),
        Some(_) => fail(at, format!("{key} must be a list")),
    }
}

/// A list of strings.
fn strings(at: &str, key: &str, v: &Tv) -> Result<Vec<String>, SchemaError> {
    let Some(a) = v.as_array() else { return fail(at, format!("{key} must be a list of strings")) };
    a.iter()
        .map(|x| x.as_str().map(str::to_owned).map_or_else(|| fail(at, format!("{key} must be a list of strings")), Ok))
        .collect()
}

/// A key's true or false (false when it is missing).
fn flag(at: &str, t: &Table, key: &str) -> Result<bool, SchemaError> {
    match t.get(key) {
        None => Ok(false),
        Some(Tv::Boolean(b)) => Ok(*b),
        Some(_) => fail(at, format!("{key} is true or false")),
    }
}

/// A whole number from 0 (an event's or a filter's order).
fn order_of(at: &str, v: &Tv) -> Result<i64, SchemaError> {
    match v.as_integer() {
        Some(i) if i >= 0 => Ok(i),
        _ => fail(at, "order is a whole number from 0"),
    }
}

fn member_name(at: &str, v: &Tv) -> Result<String, SchemaError> {
    let name = text(at, v)?;
    if !text::is_member(name) {
        return fail(at, format!("'{name}' is not lowerCamelCase ASCII"));
    }
    if reserved(name) {
        return fail(at, format!("'{name}' is reserved in JavaScript, Lua or C"));
    }
    Ok(name.to_owned())
}

fn check_since(at: &str, since: &Tv, version: &str) -> Result<String, SchemaError> {
    let since = text(&format!("{at}.since"), since)?;
    if !text::is_version(since) {
        return fail(at, format!("since '{since}' is not major.minor"));
    }
    if !since.starts_with("0.") {
        return fail(at, format!("since '{since}': the API is 0.x until real mods prove it (spec 14.1)"));
    }
    if text::version_parts(since) > text::version_parts(version) {
        return fail(at, format!("since '{since}' is newer than the API's version {version}"));
    }
    Ok(since.to_owned())
}

/// The schema's files, sorted by name: each name and its bytes.
pub(crate) fn schema_files(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, SchemaError> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| SchemaError::io(dir, e))? {
        let entry = entry.map_err(|e| SchemaError::io(dir, e))?;
        let path = entry.path();
        if path.extension().is_some_and(|x| x == "toml") {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                return fail(path.display().to_string(), "a schema file's name is UTF-8");
            };
            let bytes = std::fs::read(&path).map_err(|e| SchemaError::io(&path, e))?;
            out.push((name.to_owned(), bytes));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// generate.py's `schema_hash`: SHA-256 over each file, by name: its name, a NUL, its bytes with CR LF made LF, a NUL.
#[must_use]
pub fn schema_hash(files: &[(String, Vec<u8>)]) -> String {
    use crate::sha256::Digest as _;
    let mut h = crate::sha256::Sha256::new();
    for (name, bytes) in files {
        h.update(name.as_bytes());
        h.update(b"\0");
        let mut text = Vec::with_capacity(bytes.len());
        for (i, &b) in bytes.iter().enumerate() {
            if !(b == b'\r' && bytes.get(i + 1) == Some(&b'\n')) {
                text.push(b);
            }
        }
        h.update(&text);
        h.update(b"\0");
    }
    format!("{:x}", h.finalize())
}

fn default_module(ns: &str) -> String {
    if ns == ROOT_NS { ROOT_MODULE.to_owned() } else { format!("{ROOT_MODULE}/{}", ns.split('.').next().unwrap_or(ns)) }
}

/// What the function checks need from what is read before them.
struct Ctx<'a> {
    version: &'a str,
    perms: HashSet<String>,
    contexts: Vec<String>,
    thrown: Vec<String>,
    has_value: bool,
    names: &'a TypeNames,
    records: &'a [Record],
}

impl Ctx<'_> {
    fn record(&self, name: &str) -> &Record {
        self.records.iter().find(|r| r.name == name).expect("a parsed type names a record that exists")
    }

    fn sort_errors(&self, errs: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut v: Vec<String> = errs.into_iter().collect::<HashSet<_>>().into_iter().collect();
        v.sort_by_key(|e| self.thrown.iter().position(|x| x == e).unwrap_or(usize::MAX));
        v
    }

    /// generate.py's `parse_function`: a `[[function]]` table, its checks, its params, result and errors. `ns` is
    /// its namespace (`None` for an interface's or a handle's: its path and feature are made by the caller).
    fn function(&self, at: &str, fv: &Tv, ns: Option<&str>) -> Result<Function, SchemaError> {
        let f = keys(
            at,
            fv,
            &["name", "since", "permission", "contexts", "doc"],
            &["params", "returns", "throws", "cache", "unknown_name", "ts", "method", "features"],
        )?;
        let name = text(at, &f["name"])?;
        let ts = match f.get("ts") {
            None => None,
            Some(v) => {
                let ts = text(&format!("{at}.ts"), v)?;
                if !ts.starts_with(&format!("{name}(")) && !ts.starts_with(&format!("{name}<")) {
                    return fail(
                        at,
                        format!("ts is the function's TypeScript signature, starting with its name: '{name}(...)'"),
                    );
                }
                Some(ts.to_owned())
            }
        };
        let name = member_name(at, &f["name"])?;
        let since = check_since(at, &f["since"], self.version)?;
        let permission = string(at, "permission", &f["permission"])?.to_owned();
        if permission != "none" && !self.perms.contains(&permission) {
            return fail(at, format!("unknown permission '{permission}' (declare it in api.toml, or 'none')"));
        }
        let contexts = strings(at, "contexts", &f["contexts"])?;
        if contexts.is_empty() || contexts.iter().any(|c| !self.contexts.contains(c)) {
            let mut all = self.contexts.clone();
            all.sort();
            return fail(at, format!("contexts must name some of {}", all.join(", ")));
        }
        let only = |c: &str| contexts.len() == 1 && contexts[0] == c;
        if ns == Some("content") && !only("content") {
            return fail(at, "content's functions run in the content context only (spec 6.2)");
        }
        let settings_get = ns == Some("settings") && name == "get" && contexts == ["mod", "content"];
        if !settings_get && ns != Some("files") && !matches!(ns, Some(ROOT_NS | "log" | "content")) && !only("mod") {
            return fail(
                at,
                "only claysong, log and files are callable from a worker or the content module (spec 7.4, 6.2)",
            );
        }
        let raw_params = list(at, f, "params")?;
        let mut params: Vec<Param> = Vec::new();
        let mut pseen = HashSet::new();
        for (j, pv) in raw_params.iter().enumerate() {
            let pw = format!("{at} param {}", py_str(pv.as_table().and_then(|t| t.get("name"))));
            let p = keys(&pw, pv, &["name", "type", "doc"], &["variadic", "optional", "ts"])?;
            let pname = member_name(&pw, &p["name"])?;
            if !pseen.insert(pname.clone()) {
                return fail(&pw, "declared twice");
            }
            let t = self.names.parse(&pw, string(&pw, "type", &p["type"])?, false)?;
            let variadic = flag(&pw, p, "variadic")?;
            let optional = flag(&pw, p, "optional")?;
            // (a list parameter holds options records: each item read as a record argument is, at most 256 of them)
            let list_of = match &t {
                Type::List(of) => match &**of {
                    Type::Record(rn) if self.record(rn).options => Some(rn.clone()),
                    _ => {
                        return fail(
                            &pw,
                            format!(
                                "{} parameters are not supported by the bindings yet (a list of options records is)",
                                t.text()
                            ),
                        );
                    }
                },
                _ => None,
            };
            if matches!(t, Type::Subscription | Type::Optional(_)) {
                return fail(&pw, format!("{} parameters are not supported by the bindings yet", t.text()));
            }
            if list_of.is_some() && (variadic || optional) {
                return fail(&pw, "a list parameter is neither variadic nor optional");
            }
            if t == Type::Bytes && (variadic || optional) {
                return fail(&pw, "a bytes parameter is neither variadic nor optional");
            }
            if p.contains_key("ts") && t != Type::Callback {
                return fail(&pw, "ts (a callback's TypeScript type) is for a callback parameter");
            }
            if t == Type::Callback && (variadic || optional) {
                return fail(&pw, "a callback is neither variadic nor optional");
            }
            // (a record parameter is an options record with fields, every one of which may be left out, or a plain
            //  record of scalars, every field given: a position)
            if let Type::Record(rn) = &t {
                let r = self.record(rn);
                let mut plain = !r.options;
                if plain {
                    for x in &r.fields {
                        if let Type::Optional(inner) = &x.ty
                            && matches!(**inner, Type::Handle(_))
                        {
                            return fail(
                                &pw,
                                format!("'{}': handle cannot be optional (only a record's field may be)", x.ty.text()),
                            );
                        }
                        if !matches!(
                            x.ty,
                            Type::Bool | Type::Int | Type::Number | Type::String | Type::Enum(_) | Type::Unit { .. }
                        ) {
                            plain = false;
                            break;
                        }
                    }
                }
                if !plain && (!r.options || r.fields.is_empty() || variadic) {
                    return fail(
                        &pw,
                        "a record parameter is an options record with fields (options = true in types.toml), or a \
                         record of scalars whose every field is given",
                    );
                }
            }
            let last = j + 1 == raw_params.len();
            if variadic && !last {
                return fail(&pw, "only the last parameter can be variadic");
            }
            if optional && (!last || !matches!(t, Type::Record(_)) || variadic) {
                return fail(&pw, "only the last parameter, an options record, can be optional (optional = true)");
            }
            if variadic && t != Type::Value {
                return fail(&pw, "only a 'value' parameter can be variadic (log's parts)");
            }
            let structured = t == Type::Value && !variadic;
            if structured && !self.has_value {
                return fail(&pw, "a structured 'value' parameter needs api.toml's [value] limits");
            }
            let doc = text(&pw, &p["doc"])?.to_owned();
            let ts = if t == Type::Callback {
                Some(match p.get("ts") {
                    Some(v) => string(&pw, "ts", v)?.to_owned(),
                    None => "() => void".to_owned(),
                })
            } else {
                None
            };
            let record = t.name().filter(|_| matches!(t, Type::Record(_))).map(str::to_owned);
            params.push(Param { name: pname, ty: t, doc, variadic, structured, record, optional, list_of, ts });
        }
        let callbacks: Vec<usize> =
            params.iter().enumerate().filter(|(_, p)| p.ty == Type::Callback).map(|(k, _)| k).collect();
        if callbacks.len() > 1 {
            return fail(at, "a function takes at most one callback");
        }
        let mut returns = None;
        let mut is_async = false;
        if let Some(rv) = f.get("returns") {
            let rw = format!("{at} returns");
            let r = keys(&rw, rv, &["type", "doc"], &["async"])?;
            let rt = self.names.parse(&rw, string(&rw, "type", &r["type"])?, false)?;
            let doc = text(&rw, &r["doc"])?.to_owned();
            is_async = flag(&rw, r, "async")?;
            if rt == Type::Callback {
                return fail(at, "a callback is a parameter, not a result");
            }
            if rt == Type::Subscription && (callbacks.len() != 1 || is_async) {
                return fail(
                    at,
                    "a function that returns a subscription takes one callback (the subscription ends it), and is not async",
                );
            }
            let cache_truthy = match f.get("cache") {
                None | Some(Tv::Boolean(false)) => false,
                Some(Tv::String(s)) => !s.is_empty(),
                Some(_) => true,
            };
            if rt == Type::Bytes && cache_truthy {
                return fail(at, "a bytes result is a fresh copy at each call: never cached");
            }
            if is_async && !ASYNC_RESULTS.contains(&rt.base().kind()) {
                return fail(
                    at,
                    format!("an async function's Promise settles with one of {}", ASYNC_RESULTS.join(", ")),
                );
            }
            let listed = match &rt {
                Type::List(of) => {
                    LIST_ITEMS.contains(&of.kind()) || matches!(&**of, Type::Record(n) if !self.record(n).options)
                }
                _ => false,
            };
            if rt == Type::Feature || (matches!(rt, Type::List(_)) && !listed) {
                return fail(
                    at,
                    format!(
                        "{} returns are not supported by the bindings yet (a list result holds {}, or records)",
                        rt.text(),
                        LIST_ITEMS.join(", ")
                    ),
                );
            }
            if rt == Type::Value && !self.has_value {
                return fail(at, "a 'value' result needs api.toml's [value] limits");
            }
            if matches!(rt, Type::Handle(_)) && !only("mod") {
                return fail(at, "a handle is the mod's own: a function that makes one runs in the mod's context only");
            }
            if let Some(rec) = rt.record()
                && self.record(rec).options
            {
                return fail(at, "an options record is only an argument");
            }
            returns = Some(Returns { ty: rt, doc });
        }
        let cache_frame = match f.get("cache") {
            None => false,
            Some(c) => {
                if is_async {
                    return fail(at, "an async function is not cached");
                }
                if c.as_str() != Some("frame") {
                    return fail(at, "cache is \"frame\" (the same frozen result within a game frame) or absent");
                }
                let rec = returns.as_ref().and_then(|r| r.ty.record());
                let Some(rec) = rec.filter(|_| params.is_empty()) else {
                    return fail(at, "a function cached per frame takes nothing and returns a record (or nothing)");
                };
                if !self.record(rec).fields.iter().any(|x| x.name == "frame") {
                    return fail(at, "a record cached per frame carries its `frame`");
                }
                true
            }
        };
        let throws = match f.get("throws") {
            None => Vec::new(),
            Some(v) => strings(at, "throws", v)?,
        };
        for e in &throws {
            if !self.thrown.contains(e) {
                return fail(at, format!("throws unknown error '{e}'"));
            }
        }
        let unknown = f.get("unknown_name");
        if unknown.is_some() != throws.iter().any(|e| e == E_UNKNOWN) {
            return fail(
                at,
                format!(
                    "a function that throws {E_UNKNOWN} says which list and which argument (unknown_name), and only it"
                ),
            );
        }
        let unknown_name = match unknown {
            None => None,
            Some(u) => {
                let uw = format!("{at} unknown_name");
                let u = keys(&uw, u, &["list", "param"], &[])?;
                let list_name = text(&format!("{at} unknown_name.list"), &u["list"])?.to_owned();
                let param = u["param"].as_str().unwrap_or_default().to_owned();
                let Some(index) = params.iter().position(|p| p.name == param && !p.variadic && p.ty == Type::String)
                else {
                    return fail(at, "unknown_name.param names none of its string parameters");
                };
                Some(UnknownName { list: list_name, param, index })
            }
        };
        let mut implied = vec![E_ARGUMENT.to_owned(), E_CONTEXT.to_owned()];
        if permission != "none" {
            implied.push(E_PERMISSION.to_owned());
        }
        if ns != Some(ROOT_NS) {
            implied.push(E_FEATURE.to_owned());
        }
        let method = flag(at, f, "method").map_err(|_| SchemaError::invalid(at, "method is true or false"))?;
        if method
            && (params.is_empty() || !matches!(params[0].ty, Type::Handle(_)) || params[0].variadic || ns.is_none())
        {
            return fail(
                at,
                "a method's first parameter is the handle it is a method of (and an interface has no methods)",
            );
        }
        let path = match ns {
            None | Some(ROOT_NS) => name.clone(),
            Some(ns) => format!("{ns}.{name}"),
        };
        let options = match f.get("features") {
            None => Vec::new(),
            Some(Tv::Array(a)) if a.is_empty() || !matches!(ns, None | Some(ROOT_NS)) => {
                let mut out = Vec::new();
                for o in a {
                    let ok = o.as_str().filter(|o| {
                        text::is_feature_name(o)
                            && o.strip_prefix(&path).and_then(|r| r.strip_prefix('.')).is_some_and(|r| !r.contains('.'))
                    });
                    let Some(o) = ok else {
                        return fail(at, format!("feature '{}' is not '{path}.<lowerCamelCase>'", py_str(Some(o))));
                    };
                    out.push(o.to_owned());
                }
                out
            }
            Some(_) => return fail(at, "features is a list, of a namespace's function"),
        };
        let doc = text(at, &f["doc"])?.to_owned();
        let subscribes = returns.as_ref().is_some_and(|r| r.ty == Type::Subscription);
        let method = if method { params[0].ty.name().map(str::to_owned) } else { None };
        Ok(Function {
            name,
            path: path.clone(),
            since,
            permission,
            contexts,
            doc,
            params,
            returns,
            throws: self.sort_errors(throws.into_iter().chain(implied)),
            feature: if matches!(ns, None | Some(ROOT_NS)) { None } else { Some(path) },
            cache_frame,
            unknown_name,
            interface: None,
            binding: None,
            ts,
            is_async,
            callback: callbacks.first().copied(),
            subscribes,
            handle: None,
            method,
            dispose: false,
            options,
        })
    }
}

/// generate.py's `named`: a section of `api.toml`, each item with a name of the pattern, given once, and its words.
fn named<'a>(
    api: &'a Table,
    section: &str,
    pattern: fn(&str) -> bool,
    extra_required: &[&str],
    extra_optional: &[&str],
    doc: bool,
) -> Result<Vec<&'a Table>, SchemaError> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (i, item) in list("api.toml", api, section)?.iter().enumerate() {
        let at = format!("api.toml [[{section}]] #{}", i + 1);
        let mut required = vec!["name"];
        if doc {
            required.push("doc");
        }
        required.extend_from_slice(extra_required);
        let t = keys(&at, item, &required, extra_optional)?;
        let name = text(&format!("{at}.name"), &t["name"])?;
        if !pattern(name) {
            return fail(&at, format!("'{name}' is not a valid {section} name"));
        }
        if !seen.insert(name.to_owned()) {
            return fail(&at, format!("'{name}' declared twice"));
        }
        if doc {
            text(&format!("{at}.doc"), &t["doc"])?;
        }
        out.push(t);
    }
    Ok(out)
}

fn s(t: &Table, k: &str) -> String {
    t.get(k).and_then(Tv::as_str).unwrap_or_default().to_owned()
}

/// The shipped JavaScript modules generate.py knew (`JS_SOURCES`), with the UI kit, TypeScript the game compiles at its
/// first import (`script::modules`' shipped TypeScript), and the declarations (`JS_TYPES`).
const JS_SOURCES: [&str; 5] = [
    "modapi/ui/runtime.js",
    "modapi/together/runtime.js",
    "modapi/behaviour/runtime.js",
    "modapi/ui/kit.tsx",
    "modapi/settings-host/store.ts",
];
const JS_TYPES: [&str; 3] = [
    "modapi/ui/claysong-ui.d.ts",
    "modapi/together/claysong-together.d.ts",
    "modapi/behaviour/claysong-behaviour.d.ts",
];

/// Reads and checks the schema of the repository at `root`.
#[allow(clippy::too_many_lines)]
pub(crate) fn load(root: &Path) -> Result<Schema, SchemaError> {
    let dir = root.join(paths::SCHEMA_DIR);
    let files = schema_files(&dir)?;
    let mut raw: BTreeMap<String, Table> = BTreeMap::new();
    for (name, bytes) in &files {
        let Ok(src) = std::str::from_utf8(bytes) else {
            return Err(SchemaError::Toml { file: name.clone(), message: "not UTF-8".into() });
        };
        // (read as Python's read_text reads: CR LF and a lone CR are line ends)
        let src = src.replace("\r\n", "\n").replace('\r', "\n");
        let table: Table =
            toml::from_str(&src).map_err(|e| SchemaError::Toml { file: name.clone(), message: e.to_string() })?;
        raw.insert(name.clone(), table);
    }
    if !raw.contains_key("api.toml") || !raw.contains_key("types.toml") {
        return fail(paths::SCHEMA_DIR, "needs api.toml and types.toml");
    }
    let api = &raw["api.toml"];
    keys_of("api.toml", api, &["api"], &["module", "context", "thread", "phase", "error", "permission", "value"])?;
    let head = keys("api.toml [api]", &api["api"], &["version", "namespaces"], &[])?;
    let version = text("api.version", &head["version"])?.to_owned();
    if !text::is_version(&version) || !version.starts_with("0.") {
        return fail("api.toml", format!("version '{version}' must be 0.x as major.minor"));
    }
    let ns_names = strings("api.toml", "namespaces", &head["namespaces"])?;
    if ns_names.first().map(String::as_str) != Some(ROOT_NS) {
        return fail("api.toml", format!("namespaces must start with '{ROOT_NS}'"));
    }
    let hash = schema_hash(&files);

    // modules
    let mut modules = Vec::new();
    for m in named(
        api,
        "module",
        text::is_module_name,
        &[],
        &["reserved", "js", "types", "guide", "features", "permissions"],
        true,
    )? {
        let name = s(m, "name");
        let at = format!("api.toml [[module]] {name}");
        let module = Module {
            doc: s(m, "doc"),
            reserved: flag(&at, m, "reserved")?,
            js: opt_string(&at, m, "js")?,
            types: opt_string(&at, m, "types")?,
            guide: opt_string(&at, m, "guide")?,
            features: m.get("features").map(|v| strings(&at, "features", v)).transpose()?.unwrap_or_default(),
            permissions: m.get("permissions").map(|v| strings(&at, "permissions", v)).transpose()?.unwrap_or_default(),
            ns: None,
            name,
        };
        modules.push(module);
    }
    for m in &modules {
        let at = format!("api.toml [[module]] {}", m.name);
        if m.js.is_none() != m.types.is_none() || m.js.is_none() != m.guide.is_none() {
            return fail(
                at,
                "a module the host ships as JavaScript has `js` (its source), `types` (its declarations) and `guide` \
                 (its page), all three",
            );
        }
        if m.js.is_none() && (!m.features.is_empty() || !m.permissions.is_empty()) {
            return fail(
                at,
                "only a module the host ships as JavaScript lists its features and permissions; a schema namespace's \
                 come from its members",
            );
        }
        for f in &m.features {
            if !text::is_feature_name(f) {
                return fail(at, format!("feature '{f}' is not dotted lowerCamelCase"));
            }
        }
        // (a module's guide page is checked by schema-gen, Schema::check_guides: a build reads no docs, and a
        // player's fallback build has none)
        if let (Some(js), Some(types), Some(_)) = (&m.js, &m.types, &m.guide) {
            if m.reserved {
                return fail(at, "a module is reserved or implemented (`js`), not both");
            }
            if !JS_SOURCES.contains(&js.as_str()) {
                return fail(
                    at,
                    format!("js '{js}' is not one of schema-gen's shipped modules ({})", JS_SOURCES.join(", ")),
                );
            }
            if !JS_TYPES.contains(&types.as_str()) {
                return fail(at, format!("types '{types}' is not one of schema-gen's shipped declarations"));
            }
            for rel in [js, types] {
                if !paths::modapi_file(root, rel).is_file() {
                    return fail(at, format!("{}/{rel} is missing", paths::MODAPI_PARENT));
                }
            }
        }
    }
    if modules.first().is_none_or(|m| m.name != ROOT_MODULE || m.reserved) {
        return fail("api.toml", format!("the first [[module]] must be '{ROOT_MODULE}'"));
    }
    let named_list = |items: Vec<&Table>| -> Vec<Named> {
        items.into_iter().map(|t| Named { name: s(t, "name"), doc: s(t, "doc") }).collect()
    };
    let contexts = named_list(named(api, "context", text::is_member, &[], &[], true)?);
    let threads = named_list(named(api, "thread", text::is_member, &[], &[], true)?);
    let mut phases = Vec::new();
    for p in named(api, "phase", text::is_member, &["thread"], &[], true)? {
        let phase = Phase { name: s(p, "name"), thread: s(p, "thread"), doc: s(p, "doc") };
        if !threads.iter().any(|t| t.name == phase.thread) {
            return fail(format!("phase {}", phase.name), format!("unknown thread '{}'", py_str(p.get("thread"))));
        }
        phases.push(phase);
    }

    // errors: the base first, then the ones a call can throw, each with its fields
    let mut errors = Vec::new();
    for e in named(api, "error", text::is_error_name, &[], &["base", "fields"], true)? {
        let ename = s(e, "name");
        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        for fv in list(&format!("error {ename}"), e, "fields")? {
            let at = format!("error {ename} field {}", py_str(fv.as_table().and_then(|t| t.get("name"))));
            let f = keys(&at, fv, &["name", "type", "doc"], &[])?;
            let fname = member_name(&at, &f["name"])?;
            if !seen.insert(fname.clone()) || ["name", "message", "stack", "cause"].contains(&fname.as_str()) {
                return fail(at, "declared twice, or one an Error already has");
            }
            if f["type"].as_str() != Some("string") {
                return fail(at, "an error's fields are strings");
            }
            fields.push(ErrorField { name: fname, doc: text(&at, &f["doc"])?.to_owned() });
        }
        let base = flag(&format!("error {ename}"), e, "base")?;
        errors.push(ErrorDef { name: ename, doc: s(e, "doc"), base, fields });
    }
    if errors.first().is_none_or(|e| !e.base) || errors.iter().skip(1).any(|e| e.base) {
        return fail("api.toml", "the first [[error]] is the base (base = true), and only it");
    }
    let thrown: Vec<String> = errors[1..].iter().map(|e| e.name.clone()).collect();
    for needed in NEEDED_ERRORS {
        if !thrown.iter().any(|e| e == needed) {
            return fail("api.toml", format!("the bindings need the error {needed}"));
        }
    }

    // permissions
    let mut permissions = Vec::new();
    for p in named(
        api,
        "permission",
        text::is_permission_name,
        &["risk", "told", "since"],
        &["host", "system", "off_pc", "raw"],
        false,
    )? {
        let name = s(p, "name");
        let at = format!("permission {name}");
        let risk_names: Vec<&str> = Risk::ALL.iter().map(|r| r.name()).collect();
        let Some(risk) = p["risk"].as_str().and_then(Risk::by_name) else {
            return fail(at, format!("risk must be one of {}", risk_names.join(", ")));
        };
        let system = flag(&at, p, "system")?;
        let off_pc = flag(&at, p, "off_pc")?;
        let raw = flag(&at, p, "raw")?;
        if raw && off_pc {
            return fail(at, "raw data is never a way off the PC (raw and off_pc together)");
        }
        let since = check_since(&at, &p["since"], &version)?;
        permissions.push(Permission {
            told: string(&at, "told", &p["told"])?.to_owned(),
            host: opt_string(&at, p, "host")?,
            name,
            risk,
            since,
            system,
            off_pc,
            raw,
        });
    }
    // (a mod's grants are a 64-bit mask whose bit 0 is "none": 63 permissions at most)
    if permissions.len() > 63 {
        return fail(
            "api.toml",
            format!("{} permissions: a mod's grants are 64 bits, bit 0 none, so 63 at most", permissions.len()),
        );
    }
    if contexts.is_empty() || phases.is_empty() {
        return fail("api.toml", "needs at least one context and one phase");
    }
    let value = match api.get("value") {
        None => None,
        Some(v) => {
            let v = keys("api.toml [value]", v, &["depth", "bytes", "doc"], &[])?;
            for (k, lo, hi) in [("depth", 1, 255), ("bytes", 64, 1 << 24)] {
                if !v[k].as_integer().is_some_and(|x| (lo..=hi).contains(&x)) {
                    return fail("api.toml [value]", format!("{k} must be a whole number from {lo} to {hi}"));
                }
            }
            Some(ValueLimits {
                depth: v["depth"].as_integer().unwrap_or_default(),
                bytes: v["bytes"].as_integer().unwrap_or_default(),
                doc: text("api.toml [value].doc", &v["doc"])?.to_owned(),
            })
        }
    };

    // types
    let types = &raw["types.toml"];
    keys_of("types.toml", types, &[], &["record", "enum", "unit", "interface", "handle"])?;
    let error_names: HashSet<&str> = errors.iter().map(|e| e.name.as_str()).collect();
    let mut taken: HashSet<String> = HashSet::new();
    let mut new_type = |at: &str, v: &Tv| -> Result<String, SchemaError> {
        let name = text(&format!("{at}.name"), v)?;
        if !text::is_type_name(name) || taken.contains(name) {
            return fail(at, format!("'{name}' is not a new UpperCamelCase type name"));
        }
        if reserved_type(name) || error_names.contains(name) {
            return fail(at, format!("'{name}' is taken (by the outputs, an error class or a JavaScript global)"));
        }
        taken.insert(name.to_owned());
        Ok(name.to_owned())
    };
    let mut names = TypeNames::default();
    // handles first: records and functions name them (their members are read with the namespaces, below)
    let mut handles: Vec<HandleType> = Vec::new();
    let raw_handles = list("types.toml", types, "handle")?;
    for (i, item) in raw_handles.iter().enumerate() {
        let at = format!("types.toml [[handle]] #{}", i + 1);
        let t = keys(&at, item, &["name", "since", "doc"], &["release", "function", "event"])?;
        let name = new_type(&at, &t["name"])?;
        let since = check_since(&at, &t["since"], &version)?;
        let doc = text(&format!("{at}.doc"), &t["doc"])?.to_owned();
        let release = opt_string(&at, t, "release")?;
        let mut lower = name.clone();
        lower.replace_range(..1, &name[..1].to_ascii_lowercase());
        names.handles.insert(name.clone());
        handles.push(HandleType {
            name,
            lower,
            since,
            doc,
            release,
            functions: Vec::new(),
            events: Vec::new(),
            methods: Vec::new(),
            dispose: None,
            own_release: false,
        });
    }
    let mut raw_units: Vec<(String, &Table)> = Vec::new();
    let mut raw_enums: Vec<(String, &Table)> = Vec::new();
    let mut raw_records: Vec<(String, &Table)> = Vec::new();
    for (kind, body) in [("unit", "of"), ("enum", "values"), ("record", "fields")] {
        for (i, item) in list("types.toml", types, kind)?.iter().enumerate() {
            let at = format!("types.toml [[{kind}]] #{}", i + 1);
            let optional: &[&str] = if kind == "record" { &["options"] } else { &[] };
            let t = keys(&at, item, &["name", "since", "doc", body], optional)?;
            let name = new_type(&at, &t["name"])?;
            check_since(&at, &t["since"], &version)?;
            text(&format!("{at}.doc"), &t["doc"])?;
            match kind {
                "unit" => {
                    let of = match t["of"].as_str() {
                        Some("int") => UnitOf::Int,
                        Some("number") => UnitOf::Number,
                        _ => return fail(at, "a unit is an int or a number"),
                    };
                    names.units.insert(name.clone(), of);
                    raw_units.push((name, t));
                }
                "enum" => {
                    names.enums.insert(name.clone());
                    raw_enums.push((name, t));
                }
                _ => {
                    names.records.insert(name.clone());
                    raw_records.push((name, t));
                }
            }
        }
    }
    let units: Vec<Unit> = raw_units
        .iter()
        .map(|(n, t)| Unit { name: n.clone(), of: names.units[n], since: s(t, "since"), doc: s(t, "doc") })
        .collect();
    let mut enums = Vec::new();
    for (name, t) in &raw_enums {
        let at = format!("enum {name} value");
        let mut seen = HashSet::new();
        let mut values = Vec::new();
        let Some(raw_values) = t["values"].as_array() else {
            return fail(format!("enum {name}"), "values must be a list");
        };
        for v in raw_values {
            let vt = keys(&at, v, &["name", "doc"], &[])?;
            let vname = member_name(&at, &vt["name"])?;
            if !seen.insert(vname.clone()) {
                return fail(format!("enum {name}"), format!("value '{vname}' twice"));
            }
            values.push(EnumValue { name: vname, doc: string(&at, "doc", &vt["doc"])?.to_owned() });
        }
        enums.push(Enum { name: name.clone(), since: s(t, "since"), doc: s(t, "doc"), values });
    }

    let mut field_features: Vec<(String, String, String, String)> = Vec::new();
    let options_of: HashMap<&str, bool> =
        raw_records.iter().map(|(n, t)| (n.as_str(), matches!(t.get("options"), Some(Tv::Boolean(true))))).collect();
    let mut records: Vec<Record> = Vec::new();
    for (name, r) in &raw_records {
        let options = flag(&format!("record {name}"), r, "options")?;
        let Some(raw_fields) = r["fields"].as_array() else {
            return fail(format!("record {name}"), "fields must be a list");
        };
        if raw_fields.is_empty() && !options {
            return fail(format!("record {name}"), "has no fields (only an options record may have none yet)");
        }
        let mut fields = Vec::new();
        let mut seen = HashSet::new();
        for fv in raw_fields {
            let at = format!("record {name} field {}", py_str(fv.as_table().and_then(|t| t.get("name"))));
            let f = keys(&at, fv, &["name", "type", "doc"], &["feature", "since"])?;
            let fname = member_name(&at, &f["name"])?;
            if !seen.insert(fname.clone()) {
                return fail(at, "declared twice");
            }
            let t = names.parse(&at, string(&at, "type", &f["type"])?, true)?;
            // (bytes may be a result record's field, not an options record's: an ArrayBuffer, as stats.history's)
            if matches!(t, Type::List(_) | Type::Feature | Type::Callback | Type::Subscription)
                || (options && t == Type::Bytes)
            {
                return fail(at, format!("a record field cannot be {} yet", t.text()));
            }
            // (an options record's field may be another options record declared before it: `where` of a rule)
            let nested_options = matches!(&t, Type::Record(n) if options_of.get(n.as_str()).copied().unwrap_or(false));
            if options
                && !matches!(t.base(), Type::Bool | Type::Int | Type::Number | Type::String | Type::Enum(_))
                && !nested_options
            {
                return fail(
                    at,
                    "an options record's field is a scalar, an enum, a unit or an options record (it may be left out, \
                     never null)",
                );
            }
            let doc = text(&format!("{at}.doc"), &f["doc"])?.to_owned();
            let since = match f.get("since") {
                Some(v) => v.clone(),
                None => r["since"].clone(),
            };
            let since = check_since(&at, &since, &version)?;
            let feature = opt_string(&at, f, "feature")?;
            if let Some(feat) = &feature {
                if !text::is_feature_name(feat) {
                    return fail(at, format!("feature '{feat}' is not dotted lowerCamelCase"));
                }
                if options {
                    return fail(at, "an options record's fields have no feature");
                }
                field_features.push((feat.clone(), name.clone(), fname.clone(), at.clone()));
            }
            fields.push(Field { name: fname, ty: t, doc, since, feature });
        }
        records.push(Record { name: name.clone(), since: s(r, "since"), doc: s(r, "doc"), fields, options });
    }
    // (a record may only contain records declared before it)
    let record_order: Vec<&str> = records.iter().map(|r| r.name.as_str()).collect();
    for (ri, r) in records.iter().enumerate() {
        for f in &r.fields {
            if let Some(inner) = f.ty.record() {
                if record_order.iter().position(|x| *x == inner).unwrap_or(0) >= ri {
                    return fail(
                        format!("record {} field {}", r.name, f.name),
                        format!("record {inner} must be declared earlier"),
                    );
                }
                if options_of[inner] && !r.options {
                    return fail(
                        format!("record {} field {}", r.name, f.name),
                        "an options record is only an argument",
                    );
                }
            }
        }
    }

    let cx = Ctx {
        version: &version,
        perms: permissions.iter().map(|p| p.name.clone()).collect(),
        contexts: contexts.iter().map(|c| c.name.clone()).collect(),
        thrown: thrown.clone(),
        has_value: value.is_some(),
        names: &names,
        records: &records,
    };
    let phase_thread = |p: &str| phases.iter().find(|x| x.name == p).map(|x| x.thread.clone());
    let record_is = |n: &str, options: bool| records.iter().any(|r| r.name == n && r.options == options);

    // interfaces: functions defined once and bound by each namespace that implements one
    let mut interfaces: Vec<Interface> = Vec::new();
    for (i, it) in list("types.toml", types, "interface")?.iter().enumerate() {
        let at = format!("types.toml [[interface]] #{}", i + 1);
        let t = keys(&at, it, &["name", "since", "doc", "function"], &[])?;
        let name = new_type(&at, &t["name"])?;
        let since = check_since(&at, &t["since"], &version)?;
        let mut fns = Vec::new();
        let mut fseen = HashSet::new();
        let Some(raw_fns) = t["function"].as_array() else { return fail(at, "function must be a list of tables") };
        for (j, fv) in raw_fns.iter().enumerate() {
            let fw = format!("{at} [[interface.function]] #{}", j + 1);
            let fname = fv.as_table().and_then(|x| x.get("name")).map(|v| py_str(Some(v)));
            if !fv.is_table() || !fseen.insert(fname) {
                return fail(fw, "declared twice, or not a table");
            }
            let f = cx.function(&fw, fv, None)?;
            if f.cache_frame {
                return fail(fw, "an interface's function is not cached per frame");
            }
            fns.push(f);
        }
        if fns.is_empty() {
            return fail(at, "an interface has functions");
        }
        let doc = text(&format!("{at}.doc"), &t["doc"])?.to_owned();
        interfaces.push(Interface { name, since, doc, functions: fns, bindings: Vec::new() });
    }

    // handles' own members: their methods and events
    for (i, item) in raw_handles.iter().enumerate() {
        let h = item.as_table().expect("checked above");
        let at = format!("types.toml [[handle]] #{}", i + 1);
        let (name, lower, release) = (handles[i].name.clone(), handles[i].lower.clone(), handles[i].release.clone());
        let mut fns: Vec<Function> = Vec::new();
        let mut fseen: HashSet<String> = HashSet::new();
        for (j, fv) in list(&at, h, "function")?.iter().enumerate() {
            let fw = format!("{at} [[handle.function]] #{}", j + 1);
            let fname = fv.as_table().and_then(|x| x.get("name")).map(|v| py_str(Some(v)));
            if !fv.is_table() || fname.as_ref().is_some_and(|n| fseen.contains(n)) {
                return fail(fw, "declared twice, or not a table");
            }
            fseen.insert(fname.unwrap_or_else(|| "None".into()));
            let mut f = cx.function(&fw, fv, None)?;
            if f.cache_frame || f.contexts != ["mod"] {
                return fail(fw, "a handle's method is not cached, and runs in the mod's context only");
            }
            if f.returns.as_ref().is_some_and(|r| matches!(r.ty, Type::Handle(_))) {
                return fail(fw, "a handle's method does not make another handle yet");
            }
            if f.method.is_some() {
                return fail(
                    fw,
                    "a handle's own method is its method already (method = true is for a namespace's function)",
                );
            }
            let mut throws: Vec<String> = f.throws.iter().filter(|e| *e != E_FEATURE).cloned().collect();
            if release.is_some() && release.as_deref() != Some(f.name.as_str()) {
                throws.push(E_STALE.to_owned());
            }
            f.throws = cx.sort_errors(throws);
            f.path = format!("{lower}.{}", f.name);
            f.feature = None;
            f.handle = Some(name.clone());
            fns.push(f);
        }
        // (its own release is also its [Symbol.dispose], as a namespace's release is: `using` and `h[Symbol.dispose]()`)
        if let Some(rel) = fns.iter_mut().find(|f| Some(f.name.as_str()) == release.as_deref()) {
            rel.dispose = true;
        }
        let rel = fns.iter().find(|f| Some(f.name.as_str()) == release.as_deref());
        handles[i].own_release = rel.is_some();
        if let Some(rel) = rel
            && (!rel.params.is_empty() || rel.returns.is_some() || rel.permission != "none")
        {
            return fail(
                at,
                format!(
                    "release '{}' names one of its methods that takes nothing, returns nothing and needs no permission",
                    release.unwrap_or_default()
                ),
            );
        }
        let mut evs = Vec::new();
        let mut eseen = fseen.clone();
        for (j, ev) in list(&at, h, "event")?.iter().enumerate() {
            let ew = format!("{at} [[handle.event]] #{}", j + 1);
            let e = keys(&ew, ev, &["name", "since", "permission", "phase", "order", "payload", "doc"], &[])?;
            let ename = member_name(&ew, &e["name"])?;
            if !eseen.insert(ename.clone()) {
                return fail(ew, format!("'{ename}' is already a member of {name}"));
            }
            let since = check_since(&ew, &e["since"], &version)?;
            let permission = string(&ew, "permission", &e["permission"])?.to_owned();
            if permission != "none" && !cx.perms.contains(&permission) {
                return fail(ew, format!("unknown permission '{permission}'"));
            }
            let phase = string(&ew, "phase", &e["phase"])?.to_owned();
            let Some(thread) = phase_thread(&phase) else { return fail(ew, format!("unknown phase '{phase}'")) };
            let payload = string(&ew, "payload", &e["payload"])?.to_owned();
            if !record_is(&payload, false) {
                return fail(ew, "the payload must be a record of types.toml");
            }
            let order = order_of(&ew, &e["order"])?;
            evs.push(Event {
                path: format!("{lower}.{ename}"),
                name: ename,
                since,
                permission,
                phase,
                thread,
                order,
                payload,
                doc: text(&ew, &e["doc"])?.to_owned(),
                feature: None,
                to_mod: false,
                handle: Some(name.clone()),
                filter: None,
                filter_fields: Vec::new(),
                filter_required: false,
                filter_ids: None,
            });
        }
        handles[i].functions = fns;
        handles[i].events = evs;
    }

    // namespaces
    let mut namespaces: Vec<Namespace> = Vec::new();
    let mut files_used: HashSet<String> = ["api.toml".to_owned(), "types.toml".to_owned()].into();
    for ns in &ns_names {
        let fname = format!("{ns}.toml");
        let Some(d) = raw.get(&fname) else { return fail("api.toml", format!("namespace '{ns}' has no file {fname}")) };
        files_used.insert(fname.clone());
        let mut optional = vec!["function", "event", "constant", "filter"];
        if ns == WRITES_NS {
            optional.extend_from_slice(&WRITE_TABLES);
        }
        keys_of(&fname, d, &["namespace"], &optional)?;
        let head = keys(
            &format!("{fname} [namespace]"),
            &d["namespace"],
            &["name", "since", "doc"],
            &["module", "implements", "ts_types"],
        )?;
        if head["name"].as_str() != Some(ns.as_str()) {
            return fail(&fname, format!("[namespace] name must be '{ns}'"));
        }
        for part in ns.split('.') {
            member_name(&fname, &Tv::String(part.to_owned()))?;
        }
        let parent = ns.rsplit_once('.').map(|(p, _)| p.to_owned());
        if let Some(p) = &parent
            && !namespaces.iter().any(|n| &n.name == p)
        {
            return fail(&fname, "its parent namespace must come earlier in api.toml's list");
        }
        let module = match head.get("module") {
            Some(v) => string(&fname, "module", v)?.to_owned(),
            None => default_module(ns),
        };
        let Some(m) = modules.iter().find(|m| m.name == module) else {
            return fail(&fname, format!("module '{module}' is not one of api.toml's [[module]]"));
        };
        if m.reserved {
            return fail(&fname, format!("module '{module}' is reserved: drop reserved = true from it first"));
        }
        if m.js.is_some() {
            return fail(
                &fname,
                format!("module '{module}' is JavaScript the host ships (`js`): it has no schema namespace"),
            );
        }
        if let Some(p) = &parent
            && namespaces.iter().find(|n| &n.name == p).is_some_and(|n| n.module != module)
        {
            return fail(&fname, "a nested namespace is in its parent's module");
        }
        let since = check_since(&fname, &head["since"], &version)?;
        let mut out = Namespace {
            name: ns.clone(),
            module,
            parent: parent.clone(),
            member: ns.rsplit('.').next().unwrap_or(ns).to_owned(),
            since,
            doc: text(&format!("{fname}.doc"), &head["doc"])?.to_owned(),
            functions: Vec::new(),
            events: Vec::new(),
            constants: Vec::new(),
            filters: Vec::new(),
            implements: opt_string(&fname, head, "implements")?,
            ts_types: head
                .get("ts_types")
                .map(|v| text(&format!("{fname}.ts_types"), v).map(str::to_owned))
                .transpose()?,
        };
        let mut seen: HashSet<String> = ns_names
            .iter()
            .filter_map(|n| n.rsplit_once('.').filter(|(p, _)| p == ns).map(|(_, m)| m.to_owned()))
            .collect();
        if ns == ROOT_NS {
            seen.extend(errors.iter().map(|e| e.name.clone()));
        }
        // an interface's functions first, bound to this namespace: each its own path and feature
        if let Some(iname) = &out.implements {
            let Some(iface) = interfaces.iter_mut().find(|x| &x.name == iname) else {
                return fail(&fname, format!("implements '{iname}', which is no [[interface]] of types.toml"));
            };
            if ns == ROOT_NS {
                return fail(&fname, "the module claysong's namespace implements nothing");
            }
            for f in &iface.functions {
                if !seen.insert(f.name.clone()) {
                    return fail(&fname, format!("'{}' of {} is already a member of {ns}", f.name, iface.name));
                }
                let mut bound = f.clone();
                bound.path = format!("{ns}.{}", f.name);
                bound.feature = Some(bound.path.clone());
                bound.interface = Some(iface.name.clone());
                bound.binding = Some(iface.bindings.len());
                out.functions.push(bound);
            }
            iface.bindings.push(ns.clone());
        }

        for (i, cv) in list(&fname, d, "constant")?.iter().enumerate() {
            let at = format!("{fname} [[constant]] #{}", i + 1);
            let c = keys(&at, cv, &["name", "type", "since", "doc"], &["value"])?;
            let cname = member_name(&at, &c["name"])?;
            if !seen.insert(cname.clone()) {
                return fail(at, format!("'{cname}' is already a member of {ns}"));
            }
            let since = check_since(&at, &c["since"], &version)?;
            let t = names.parse(&at, string(&at, "type", &c["type"])?, false)?;
            let value = match &t {
                Type::String => {
                    let Some(v) = c.get("value") else { return fail(at, "a string constant has its value here") };
                    Some(string(&at, "value", v)?.replace("{api.version}", &version))
                }
                Type::Record(r) if record_is(r, false) => {
                    if c.contains_key("value") {
                        return fail(at, "a record constant's value is the host's (no value here)");
                    }
                    None
                }
                _ => return fail(at, "a constant is a string or a record"),
            };
            out.constants.push(Constant {
                path: if ns == ROOT_NS { cname.clone() } else { format!("{ns}.{cname}") },
                name: cname,
                ty: t,
                value,
                since,
                doc: text(&at, &c["doc"])?.to_owned(),
            });
        }

        for (i, fv) in list(&fname, d, "function")?.iter().enumerate() {
            let at = format!("{fname} [[function]] #{}", i + 1);
            let raw_name = py_str(fv.as_table().and_then(|t| t.get("name")));
            if !seen.insert(raw_name.clone()) {
                return fail(at, format!("'{raw_name}' is already a member of {ns}"));
            }
            let mut f = cx.function(&at, fv, Some(ns.as_str()))?;
            if let Some(hname) = f.method.clone() {
                let h = handles.iter_mut().find(|h| h.name == hname).expect("a method's handle exists");
                if h.methods.iter().any(|x| x.name == f.name) {
                    return fail(at, format!("handle {} already has a method {}", h.name, f.name));
                }
                if h.release.as_deref() == Some(f.name.as_str()) && !h.own_release {
                    // (its release: also its [Symbol.dispose])
                    if f.params.len() != 1 {
                        return fail(at, format!("handle {}'s release {} takes only the handle", h.name, f.name));
                    }
                    if let Some(d) = &h.dispose {
                        return fail(at, format!("handle {}'s [Symbol.dispose] is already {d}", h.name));
                    }
                    f.dispose = true;
                    h.dispose = Some(f.path.clone());
                } else if h.release.is_some() {
                    // (a released handle's other members throw StaleHandleError)
                    f.throws = cx.sort_errors(f.throws.iter().cloned().chain([E_STALE.to_owned()]));
                }
                h.methods.push(f.clone());
            }
            out.functions.push(f);
        }

        for (i, ev) in list(&fname, d, "event")?.iter().enumerate() {
            let at = format!("{fname} [[event]] #{}", i + 1);
            let e = keys(
                &at,
                ev,
                &["name", "since", "permission", "phase", "order", "payload", "doc"],
                &["scope", "filter", "filter_required", "filter_ids"],
            )?;
            let to_mod = match e.get("scope").map(Tv::as_str) {
                None | Some(Some("all")) => false,
                Some(Some("mod")) => true,
                Some(_) => return fail(at, "scope is \"all\" (every mod that subscribed) or \"mod\" (one mod's own)"),
            };
            let ename = member_name(&at, &e["name"])?;
            if !seen.insert(ename.clone()) {
                return fail(at, format!("'{ename}' is already a member of {ns}"));
            }
            let since = check_since(&at, &e["since"], &version)?;
            let permission = string(&at, "permission", &e["permission"])?.to_owned();
            if permission != "none" && !cx.perms.contains(&permission) {
                return fail(at, format!("unknown permission '{permission}'"));
            }
            let phase = string(&at, "phase", &e["phase"])?.to_owned();
            let Some(thread) = phase_thread(&phase) else { return fail(at, format!("unknown phase '{phase}'")) };
            let payload = string(&at, "payload", &e["payload"])?.to_owned();
            if !record_is(&payload, false) {
                return fail(at, "the payload must be a record of types.toml");
            }
            let order = order_of(&at, &e["order"])?;
            if !record_is(SUBSCRIBE_OPTIONS, true) {
                return fail(
                    at,
                    format!("an event's on() takes the options record {SUBSCRIBE_OPTIONS}: declare it in types.toml"),
                );
            }
            // a filtered event: on(listener, filter?) takes an options record whose fields each name a field of the
            // payload, of the same type
            let filter = opt_string(&at, e, "filter")?;
            let mut filter_fields = Vec::new();
            if let Some(filt) = &filter {
                let Some(fr) = records.iter().find(|r| &r.name == filt && r.options && !r.fields.is_empty()) else {
                    return fail(at, "filter names an options record of types.toml with fields");
                };
                let pr = records.iter().find(|r| r.name == payload).expect("checked above");
                for x in &fr.fields {
                    let xt = x.ty.base();
                    let pf = pr.fields.iter().find(|p| p.name == x.name);
                    let mut pt = pf.map(|p| &p.ty);
                    if let Some(Type::Optional(inner)) = pt {
                        if matches!(**inner, Type::Handle(_)) {
                            return fail(
                                &at,
                                format!(
                                    "'{}': handle cannot be optional (only a record's field may be)",
                                    pf.map(|p| p.ty.text()).unwrap_or_default()
                                ),
                            );
                        }
                        // (a payload without it never matches)
                        pt = Some(&**inner);
                    }
                    let ok = matches!(xt, Type::Bool | Type::Int | Type::String | Type::Enum(_))
                        && pt.map(Type::base) == Some(xt);
                    if !ok {
                        return fail(
                            at,
                            format!(
                                "filter {filt}'s field {} is a bool, an int, a string or an enum that the payload {payload} \
                                 has too, of the same type (or T?)",
                                x.name
                            ),
                        );
                    }
                    filter_fields.push(x.name.clone());
                }
            }
            // (filter_required: on() needs the filter, with at least one field given)
            let filter_required = match e.get("filter_required") {
                None => false,
                Some(Tv::Boolean(b)) if !*b || filter.is_some() => *b,
                Some(_) => return fail(at, "filter_required is true or false, and true only with a filter"),
            };
            // (filter_ids: on() takes the payload's ids it is told of first, of this TypeScript type)
            let filter_ids = match e.get("filter_ids") {
                None => None,
                Some(Tv::String(t)) if filter.is_none() && !t.is_empty() => Some(t.clone()),
                Some(_) => return fail(at, "filter_ids is the ids' TypeScript type, on an event with no filter"),
            };
            // (the module claysong's own event, `stopping`, is named alone, as its functions are)
            let path = if ns == ROOT_NS { ename.clone() } else { format!("{ns}.{ename}") };
            out.events.push(Event {
                name: ename,
                path: path.clone(),
                since,
                permission,
                phase,
                thread,
                order,
                payload,
                doc: text(&at, &e["doc"])?.to_owned(),
                feature: Some(path),
                to_mod,
                handle: None,
                filter,
                filter_fields,
                filter_required,
                filter_ids,
            });
        }

        // filters (spec 8.2): `name(filter, options?)` subscribes a function that changes a draft at the phase
        for (i, xv) in list(&fname, d, "filter")?.iter().enumerate() {
            let at = format!("{fname} [[filter]] #{}", i + 1);
            let x = keys(
                &at,
                xv,
                &["name", "since", "permission", "phase", "order", "draft", "doc"],
                &["readonly", "claim"],
            )?;
            let xname = member_name(&at, &x["name"])?;
            if !seen.insert(xname.clone()) {
                return fail(at, format!("'{xname}' is already a member of {ns}"));
            }
            if ns == ROOT_NS {
                return fail(at, "filters belong to a namespace, not to the module claysong");
            }
            let since = check_since(&at, &x["since"], &version)?;
            let permission = string(&at, "permission", &x["permission"])?.to_owned();
            if !cx.perms.contains(&permission) {
                return fail(at, "a filter changes the game: it needs a permission of api.toml");
            }
            let phase = string(&at, "phase", &x["phase"])?.to_owned();
            let Some(thread) = phase_thread(&phase) else { return fail(at, format!("unknown phase '{phase}'")) };
            let draft = string(&at, "draft", &x["draft"])?.to_owned();
            if !record_is(&draft, false) {
                return fail(at, "the draft must be a record of types.toml");
            }
            let fields: Vec<&str> = records
                .iter()
                .find(|r| r.name == draft)
                .map(|r| r.fields.iter().map(|f| f.name.as_str()).collect())
                .unwrap_or_default();
            if fields.len() > 32 {
                return fail(at, "a draft has at most 32 fields");
            }
            let readonly = match x.get("readonly") {
                None => Vec::new(),
                Some(v) => strings(&at, "readonly", v)?,
            };
            for r in &readonly {
                if !fields.contains(&r.as_str()) {
                    return fail(at, format!("readonly '{r}' is not a field of {draft}"));
                }
            }
            let order = order_of(&at, &x["order"])?;
            let claim = opt_string(&at, x, "claim")?;
            if let Some(c) = &claim
                && !text::is_claim_name(c)
            {
                return fail(at, format!("claim '{c}' is not a claim's name (as a manifest's claims)"));
            }
            let fo = records.iter().find(|r| r.name == FILTER_OPTIONS);
            if !fo.is_some_and(|r| r.options && r.fields.len() == 1 && r.fields[0].name == "exclusive") {
                return fail(
                    at,
                    format!(
                        "a filter takes the options record {FILTER_OPTIONS} with its one field `exclusive`: declare it in types.toml"
                    ),
                );
            }
            let path = format!("{ns}.{xname}");
            out.filters.push(Filter {
                name: xname,
                path: path.clone(),
                since,
                permission,
                phase,
                thread,
                order,
                draft,
                readonly,
                claim,
                doc: text(&at, &x["doc"])?.to_owned(),
                feature: path,
            });
        }
        namespaces.push(out);
    }
    for h in &handles {
        if let Some(rel) = &h.release
            && !h.own_release
            && h.dispose.is_none()
        {
            return fail(
                format!("types.toml [[handle]] {}", h.name),
                format!(
                    "release '{rel}' names none of its methods (its own, or a namespace's function with method = true \
                     that takes only it)"
                ),
            );
        }
    }
    for it in &interfaces {
        if it.bindings.is_empty() {
            return fail(
                format!("interface {}", it.name),
                "no namespace implements it; declare it with its first user",
            );
        }
    }
    let unused: Vec<&str> = raw.keys().filter(|k| !files_used.contains(*k)).map(String::as_str).collect();
    if !unused.is_empty() {
        return fail(paths::SCHEMA_DIR, format!("file(s) not in api.toml's namespaces: {}", unused.join(", ")));
    }

    // each module that is not reserved holds exactly one namespace at its top: the module's object
    for m in &mut modules {
        if m.reserved || m.js.is_some() {
            continue;
        }
        let tops: Vec<&Namespace> = namespaces.iter().filter(|n| n.module == m.name && n.parent.is_none()).collect();
        if tops.len() != 1 {
            return fail(
                format!("module {}", m.name),
                format!("holds {} namespaces at its top; it needs exactly one", tops.len()),
            );
        }
        m.ns = Some(tops[0].name.clone());
    }

    // one event order per phase
    for ph in &phases {
        let mut orders: Vec<i64> = namespaces
            .iter()
            .flat_map(|n| n.events.iter())
            .chain(handles.iter().flat_map(|h| h.events.iter()))
            .filter(|e| e.phase == ph.name)
            .map(|e| e.order)
            .collect();
        let n = orders.len();
        orders.sort_unstable();
        orders.dedup();
        if orders.len() != n {
            return fail(format!("phase {}", ph.name), "two events share an order");
        }
        let mut orders: Vec<i64> =
            namespaces.iter().flat_map(|n| n.filters.iter()).filter(|x| x.phase == ph.name).map(|x| x.order).collect();
        let n = orders.len();
        orders.sort_unstable();
        orders.dedup();
        if orders.len() != n {
            return fail(format!("phase {}", ph.name), "two filters share an order");
        }
    }

    // features: every namespace below claysong's own, every function and event in them, and the fields' own
    let mut features: BTreeMap<String, FeatureKind> = BTreeMap::new();
    for n in &namespaces {
        if n.name != ROOT_NS {
            features.insert(n.name.clone(), FeatureKind::Namespace);
        }
        for f in &n.functions {
            if let Some(feat) = &f.feature {
                features.insert(feat.clone(), FeatureKind::Function);
            }
            for o in &f.options {
                if let Some(k) = features.get(o) {
                    return fail(format!("function {}", f.path), format!("feature '{o}' is already a {}", k.name()));
                }
                features.insert(o.clone(), FeatureKind::Option);
            }
        }
        for e in &n.events {
            if let Some(feat) = &e.feature {
                features.insert(feat.clone(), FeatureKind::Event);
            }
        }
        for x in &n.filters {
            features.insert(x.feature.clone(), FeatureKind::Filter);
        }
    }
    for m in &modules {
        for f in &m.features {
            if let Some(k) = features.get(f) {
                return fail(
                    format!("api.toml [[module]] {}", m.name),
                    format!("feature '{f}' is already a {}", k.name()),
                );
            }
            features.insert(f.clone(), if f.contains('.') { FeatureKind::Function } else { FeatureKind::Module });
        }
    }
    let mut returning: HashMap<String, Vec<String>> = HashMap::new();
    for n in &namespaces {
        for f in &n.functions {
            if let (Some(rec), Some(_)) = (f.returns.as_ref().and_then(|r| r.ty.record()), &f.feature) {
                returning.entry(rec.to_owned()).or_default().push(f.path.clone());
            }
        }
        for e in &n.events {
            if e.feature.is_some() {
                returning.entry(e.payload.clone()).or_default().push(e.path.clone());
            }
        }
    }
    for (name, rec, field, at) in &field_features {
        let want: Vec<String> =
            returning.get(rec).map(|v| v.iter().map(|p| format!("{p}.{field}")).collect()).unwrap_or_default();
        if !want.contains(name) {
            let list = if want.is_empty() { "no function does".to_owned() } else { want.join(", ") };
            return fail(
                at.clone(),
                format!(
                    "feature '{name}' is not the path of a function returning {rec} or an event carrying it, then '.{field}' ({list})"
                ),
            );
        }
        if let Some(k) = features.get(name)
            && *k != FeatureKind::Field
        {
            return fail(at.clone(), format!("feature '{name}' is already a {}", k.name()));
        }
        features.insert(name.clone(), FeatureKind::Field);
    }
    let features: Vec<Feature> = features.into_iter().map(|(name, kind)| Feature { name, kind }).collect();

    let empty = Table::new();
    let writes_table = if ns_names.iter().any(|n| n == WRITES_NS) {
        raw.get(&format!("{WRITES_NS}.toml")).unwrap_or(&empty)
    } else {
        &empty
    };
    let writes = load_writes(writes_table, &records, &namespaces, &version)?;

    let schema = Schema {
        root: root.to_path_buf(),
        version,
        hash,
        modules,
        contexts,
        threads,
        phases,
        errors,
        permissions,
        value,
        handles,
        units,
        enums,
        records,
        interfaces,
        namespaces,
        features,
        writes,
    };
    crate::names::check_c_names(&schema)?;
    check_uses(&schema)?;
    Ok(schema)
}

/// Every permission is needed by something (or says which host code checks it), and every unit is used.
fn check_uses(s: &Schema) -> Result<(), SchemaError> {
    let mut used: HashSet<&str> = HashSet::new();
    for n in &s.namespaces {
        used.extend(n.functions.iter().map(|f| f.permission.as_str()));
        used.extend(n.events.iter().map(|e| e.permission.as_str()));
        used.extend(n.filters.iter().map(|x| x.permission.as_str()));
    }
    for h in &s.handles {
        used.extend(h.functions.iter().map(|f| f.permission.as_str()));
        used.extend(h.events.iter().map(|e| e.permission.as_str()));
    }
    for m in &s.modules {
        for p in &m.permissions {
            if !s.permissions.iter().any(|q| &q.name == p) {
                return fail(format!("api.toml [[module]] {}", m.name), format!("permission '{p}' is not declared"));
            }
            used.insert(p);
        }
    }
    for p in &s.permissions {
        let host = p.host.as_deref().is_some_and(|h| !h.is_empty());
        if !used.contains(p.name.as_str()) && !host {
            return fail(
                format!("permission {}", p.name),
                "nothing in the schema needs it; declare it with its first user (or say which host code checks it: host)",
            );
        }
        if used.contains(p.name.as_str()) && host {
            return fail(format!("permission {}", p.name), "host is for a permission no member of the schema needs");
        }
    }
    let mut units_used: HashSet<&str> = HashSet::new();
    fn walk<'a>(t: &'a Type, out: &mut HashSet<&'a str>) {
        match t {
            Type::Unit { name, .. } => {
                out.insert(name);
            }
            Type::Optional(of) | Type::List(of) => walk(of, out),
            _ => {}
        }
    }
    for r in &s.records {
        for f in &r.fields {
            walk(&f.ty, &mut units_used);
        }
    }
    for (_, f) in s.all_functions() {
        for p in &f.params {
            walk(&p.ty, &mut units_used);
        }
        if let Some(r) = &f.returns {
            walk(&r.ty, &mut units_used);
        }
    }
    for u in &s.units {
        if !units_used.contains(u.name.as_str()) {
            return fail(format!("unit {}", u.name), "nothing in the schema uses it; declare it with its first user");
        }
    }
    Ok(())
}

/// generate.py's `load_writes`: kinds known and unique, a deny list of distinct flags, ranges inside their 32 bits, on
/// flags not denied, naming `PlayerState`'s int fields, and `player.set`'s record holding exactly the ranges' fields.
fn load_writes(d: &Table, records: &[Record], namespaces: &[Namespace], version: &str) -> Result<Writes, SchemaError> {
    let mut out = Writes::default();
    let whole = |at: &str, v: &Tv| -> Result<i64, SchemaError> {
        match v.as_integer() {
            Some(i) if (INT32.0..=INT32.1).contains(&i) => Ok(i),
            _ => fail(at, format!("expected a whole number within 32 bits ({} to {})", INT32.0, INT32.1)),
        }
    };
    let mut kinds: HashSet<String> = HashSet::new();
    for (i, wv) in list(&format!("{WRITES_NS}.toml"), d, "writable")?.iter().enumerate() {
        let at = format!("{WRITES_NS}.toml [[writable]] #{}", i + 1);
        let w = keys(&at, wv, &["kind", "since", "min", "max", "doc"], &[])?;
        let kind = w["kind"].as_str().filter(|k| FLAG_KINDS.contains(k) && !kinds.contains(*k));
        let Some(kind) = kind else {
            return fail(at, format!("kind must be one of {}, each once", FLAG_KINDS.join(", ")));
        };
        kinds.insert(kind.to_owned());
        let since = check_since(&at, &w["since"], version)?;
        let (lo, hi) = (whole(&format!("{at}.min"), &w["min"])?, whole(&format!("{at}.max"), &w["max"])?);
        if lo > hi {
            return fail(at, "min is above max");
        }
        out.writable.push(WritableKind {
            kind: kind.to_owned(),
            since,
            min: lo,
            max: hi,
            doc: text(&format!("{at}.doc"), &w["doc"])?.to_owned(),
        });
    }
    let mut denied: HashSet<String> = HashSet::new();
    for (i, ev) in list(&format!("{WRITES_NS}.toml"), d, "deny")?.iter().enumerate() {
        let at = format!("{WRITES_NS}.toml [[deny]] #{}", i + 1);
        let e = keys(&at, ev, &["flag", "since", "doc"], &[])?;
        let flag = text(&format!("{at}.flag"), &e["flag"])?;
        if denied.contains(flag) || !flag.is_ascii() || flag.chars().any(text::is_py_space) {
            return fail(at, format!("'{flag}' is listed twice, or is not one ASCII word"));
        }
        denied.insert(flag.to_owned());
        let since = check_since(&at, &e["since"], version)?;
        out.deny.push(Deny { flag: flag.to_owned(), since, doc: text(&format!("{at}.doc"), &e["doc"])?.to_owned() });
    }
    let int_fields: HashSet<&str> = records
        .iter()
        .find(|r| r.name == WRITES_RECORD)
        .map(|r| r.fields.iter().filter(|f| *f.ty.base() == Type::Int).map(|f| f.name.as_str()).collect())
        .unwrap_or_default();
    let mut seen: HashSet<String> = HashSet::new();
    for (i, rv) in list(&format!("{WRITES_NS}.toml"), d, "range")?.iter().enumerate() {
        let at = format!("{WRITES_NS}.toml [[range]] #{}", i + 1);
        let r = keys(&at, rv, &["flag", "since", "min", "max", "doc"], &["field", "maxFlag", "maxField"])?;
        let flag = text(&format!("{at}.flag"), &r["flag"])?;
        if seen.contains(flag) || denied.contains(flag) {
            return fail(at, format!("'{flag}' has a range twice, or is denied (a denied flag needs no range)"));
        }
        seen.insert(flag.to_owned());
        let since = check_since(&at, &r["since"], version)?;
        let (lo, hi) = (whole(&format!("{at}.min"), &r["min"])?, whole(&format!("{at}.max"), &r["max"])?);
        if lo > hi {
            return fail(at, "min is above max");
        }
        if r.contains_key("maxFlag") != r.contains_key("maxField") {
            return fail(
                at,
                format!("maxFlag and maxField go together (the flag, and the {WRITES_RECORD} field it is)"),
            );
        }
        for k in ["field", "maxField"] {
            if let Some(v) = r.get(k) {
                let name = py_str(Some(v));
                if !int_fields.contains(name.as_str()) {
                    return fail(at, format!("{k} '{name}' is not an int field of {WRITES_RECORD}"));
                }
            }
        }
        out.ranges.push(FlagRange {
            flag: flag.to_owned(),
            field: opt_string(&at, r, "field")?,
            since,
            min: lo,
            max: hi,
            max_flag: opt_string(&at, r, "maxFlag")?,
            max_field: opt_string(&at, r, "maxField")?,
            doc: text(&format!("{at}.doc"), &r["doc"])?.to_owned(),
        });
    }
    // player.set's record: one field for each range's field, and no other (each an int, or a unit of one)
    let fields: HashSet<&str> = out.ranges.iter().filter_map(|r| r.field.as_deref()).collect();
    let setter = namespaces.iter().flat_map(|n| n.functions.iter()).find(|f| f.path == WRITES_SETTER);
    if !fields.is_empty() && setter.is_none() {
        return fail(
            format!("{WRITES_NS}.toml [[range]]"),
            format!("a range names a field, and there is no {WRITES_SETTER} to write it"),
        );
    }
    if let Some(setter) = setter {
        let one_record = setter.params.len() == 1 && setter.params[0].record.is_some();
        if !one_record || setter.returns.as_ref().is_none_or(|r| r.ty != Type::Bool) {
            return fail(WRITES_SETTER, "takes one options record (the changes) and returns a bool (false: not now)");
        }
        let rname = setter.params[0].record.as_deref().unwrap_or_default();
        let rec = records.iter().find(|r| r.name == rname).expect("a parameter's record exists");
        let have: HashSet<&str> = rec.fields.iter().map(|f| f.name.as_str()).collect();
        if have != fields {
            let mut h: Vec<&str> = have.into_iter().collect();
            h.sort_unstable();
            let mut w: Vec<&str> = fields.into_iter().collect();
            w.sort_unstable();
            return fail(
                WRITES_SETTER,
                format!(
                    "its record {} has the fields {}; the ranges' fields are {}",
                    rec.name,
                    h.join(", "),
                    w.join(", ")
                ),
            );
        }
        for f in &rec.fields {
            if *f.ty.base() != Type::Int {
                return fail(
                    WRITES_SETTER,
                    format!("{}.{} is an int (or a unit of one), as its flag is", rec.name, f.name),
                );
            }
        }
    }
    Ok(out)
}

/// Each shipped JavaScript module's guide page is in the modding docs (`Schema::check_guides`).
pub(crate) fn check_guides(s: &Schema, root: &Path) -> Result<(), SchemaError> {
    for m in &s.modules {
        if let Some(guide) = &m.guide
            && !root.join(paths::DOCS_DIR).join(guide).is_file()
        {
            return fail(
                format!("api.toml [[module]] {}", m.name),
                format!("guide {}/{guide} is missing", paths::DOCS_DIR),
            );
        }
    }
    Ok(())
}
