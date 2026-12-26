//! Values both ways between a script and the API's value model (`api::Value`), with every check of the C adapter
//! (`bindings.c`'s `to_value`, `to_json`, `to_fields`, `from_value`, `json_value`).
//!
//! **Script to API.** A string is UTF-8; a number the engine holds as a whole int32 is an `Int`, any other a `Number`;
//! a `Uint8Array` or `ArrayBuffer` is `Bytes` (copied now: converting a later argument runs the script's code, which
//! could detach the buffer); a handle object a `Handle`; anything else (`undefined`, objects, functions, symbols,
//! BigInts) is its `Text` as `log` prints it, which only a `value` parameter takes. A structured value (a `value`
//! parameter that is not `log`'s parts) is JSON text, refusing what JSON cannot hold as it is, with where it is
//! ([`json_of`]). A record argument is its fields ([`to_fields`]).
//!
//! **API to script.** A record is a new object, its fields in the schema's order, frozen when asked; bytes a fresh
//! frozen `ArrayBuffer`; a structured value a fresh copy, as `JSON.parse` makes it; a handle its object.

use api::value::{Handle, Json, VALUE_BYTES, VALUE_DEPTH};
use api::{CallbackId, Value};

use crate::limits::{RECORD_DEPTH, RECORD_FIELDS};
use crate::qjs::{Context, HandleData, JsResult, Own, Val};
use crate::runtime::ModState;

/// A converted argument, or why the adapter refused it (the thunk is then given a value it refuses, and its error
/// says this).
pub(crate) enum Arg {
    /// The value.
    Ok(Value),
    /// Refused here, with why ("the value.a is undefined: leave it out, or use null").
    Refused(String),
}

/// A string's text: `None` when it holds a lone surrogate (it has no UTF-8 form).
fn text_of(cx: &Context, v: &Val) -> JsResult<Option<String>> {
    Ok(cx.to_text(v)?.ok())
}

/// A value as `log` shows it: the prelude's `display()`.
pub(crate) fn display(m: &ModState, v: &Val) -> JsResult<String> {
    let cx = &m.cx;
    let Some(f) = m.display.borrow().clone() else { return cx.to_string_lossy(v) };
    let t = cx.call(&f, &cx.undefined(), std::slice::from_ref(v))?;
    cx.to_string_lossy(&t)
}

/// One argument in the value model (a plain one: neither structured nor a record).
pub(crate) fn to_value(m: &ModState, v: &Val) -> JsResult<Arg> {
    let cx = &m.cx;
    if cx.is_string(v) {
        return Ok(match text_of(cx, v)? {
            Some(s) => Arg::Ok(Value::String(s)),
            None => Arg::Refused("is a string with a lone surrogate (it has no UTF-8 form)".into()),
        });
    }
    if let Some(i) = cx.as_int(v) {
        return Ok(Arg::Ok(Value::Int(i64::from(i))));
    }
    if cx.is_number(v) {
        return Ok(Arg::Ok(Value::Number(cx.to_f64(v)?)));
    }
    if cx.is_bool(v) {
        return Ok(Arg::Ok(Value::Bool(cx.to_bool(v)?)));
    }
    if cx.is_null(v) {
        return Ok(Arg::Ok(Value::Null));
    }
    if cx.is_object(v) {
        if let Some(h) = cx.handle_of(v) {
            return Ok(Arg::Ok(Value::Handle(Handle { ty: h.ty as u16, id: h.id, generation: h.generation })));
        }
        if let Some(b) = cx.bytes_of(v)? {
            return Ok(Arg::Ok(Value::Bytes(b.into())));
        }
    }
    Ok(Arg::Ok(Value::Text(display(m, v)?)))
}

/// The same value as text, as a `value` parameter (`log`'s parts) takes bytes and handles.
pub(crate) fn as_text(m: &ModState, v: &Val) -> JsResult<Value> {
    Ok(Value::Text(display(m, v)?))
}

// ---- structured values: script to JSON text

struct JsonOut {
    buf: String,
    limit: usize,
    why: String,
}

impl JsonOut {
    fn put(&mut self, s: &str) -> bool {
        if self.buf.len() + s.len() > self.limit {
            self.why = format!("the value is more than {} bytes as JSON", self.limit);
            return false;
        }
        self.buf.push_str(s);
        true
    }

    /// A string as JSON (`false`: past the bytes, `why` set).
    fn string(&mut self, s: &str) -> bool {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{8}' => out.push_str("\\b"),
                '\u{c}' => out.push_str("\\f"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        self.put(&out)
    }
}

/// A path past 100 bytes as its first 40 and its last 50, "..." between (each cut at a character's start): a refusal
/// deep in a value still says what is wrong.
pub(crate) fn path_shorten(p: &str) -> String {
    if p.len() <= 100 {
        return p.to_string();
    }
    let mut head = 40;
    while head > 0 && !p.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = p.len() - 50;
    while tail < p.len() && !p.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}...{}", &p[..head], &p[tail..])
}

/// Where a member is in a value: `path[i]`, `path.key`, or `path["key"]` for a key that is not a plain name (at most
/// 40 bytes of it, a lone surrogate written as its escape).
pub(crate) fn json_at(path: &str, key: Option<&Result<String, Vec<u8>>>, index: i64) -> String {
    let Some(key) = key else { return path_shorten(&format!("{path}[{index}]")) };
    if let Ok(k) = key {
        let ident = !k.is_empty()
            && k.len() < 64
            && !k.as_bytes()[0].is_ascii_digit()
            && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$');
        if ident {
            return path_shorten(&format!("{path}.{k}"));
        }
    }
    let bytes: &[u8] = match key {
        Ok(k) => k.as_bytes(),
        Err(b) => b,
    };
    let mut shown = String::new();
    let mut i = 0;
    while i < bytes.len() && i < 40 {
        let b0 = bytes[i];
        let len = if b0 < 0x80 {
            1
        } else if b0 >= 0xF0 {
            4
        } else if b0 >= 0xE0 {
            3
        } else if b0 >= 0xC0 {
            2
        } else {
            1
        };
        if i + len > bytes.len() || i + len > 40 {
            break;
        }
        if len == 3 && b0 == 0xED && bytes[i + 1] >= 0xA0 {
            let u =
                (u32::from(b0 & 0x0F) << 12) | (u32::from(bytes[i + 1] & 0x3F) << 6) | u32::from(bytes[i + 2] & 0x3F);
            shown.push_str(&format!("\\u{u:04x}"));
        } else {
            shown.push_str(&String::from_utf8_lossy(&bytes[i..i + len]));
        }
        i += len;
    }
    path_shorten(&format!("{path}[\"{shown}{}\"]", if i < bytes.len() { "..." } else { "" }))
}

/// `Ok(true)` done; `Ok(false)` refused (`j.why` says why); `Err` the script's exception is pending.
fn json_value(m: &ModState, v: &Val, j: &mut JsonOut, plain: &Val, path: &str, depth: usize) -> JsResult<bool> {
    let cx = &m.cx;
    macro_rules! refuse {
        ($($t:tt)*) => {{
            j.why = format!($($t)*);
            return Ok(false);
        }};
    }
    if cx.is_null(v) {
        return Ok(j.put("null"));
    }
    if cx.is_bool(v) {
        return Ok(j.put(if cx.to_bool(v)? { "true" } else { "false" }));
    }
    if cx.is_number(v) {
        let d = cx.to_f64(v)?;
        if !d.is_finite() {
            let what = if d.is_nan() {
                "NaN"
            } else if d < 0.0 {
                "-Infinity"
            } else {
                "Infinity"
            };
            refuse!("{path} is {what}: a value's numbers are finite");
        }
        // (JavaScript's own String(n), as JSON.stringify writes it: -0 is "0")
        let t = cx.to_string_lossy(v)?;
        return Ok(j.put(&t));
    }
    if cx.is_string(v) {
        let Some(t) = text_of(cx, v)? else {
            refuse!("{path} is a string with a lone surrogate (it has no UTF-8 form)")
        };
        return Ok(j.string(&t));
    }
    if cx.is_undefined(v) {
        refuse!("{path} is undefined: leave it out, or use null");
    }
    if !cx.is_object(v) {
        let kind = if cx.is_symbol(v) {
            "symbol"
        } else if cx.is_bigint(v) {
            "bigint"
        } else {
            "value of another kind"
        };
        refuse!("{path} is a {kind}: a value is data (null, booleans, numbers, strings, lists, objects)");
    }
    if cx.is_function(v) {
        refuse!("{path} is a function: a value is data (null, booleans, numbers, strings, lists, objects)");
    }
    if cx.handle_of(v).is_some() {
        refuse!("{path} is a handle: a handle is not data and cannot be kept");
    }
    if cx.is_proxy(v) {
        refuse!("{path} is a Proxy: a value's objects are plain ones, {{...}}");
    }
    if depth >= VALUE_DEPTH {
        refuse!("{path} is nested deeper than {VALUE_DEPTH} lists and objects");
    }
    if cx.is_array(v) {
        let n = cx.length(v)?;
        if !j.put("[") {
            return Ok(false);
        }
        for i in 0..n {
            let at = json_at(path, None, i);
            let a = cx.atom_index(u32::try_from(i).unwrap_or(u32::MAX))?;
            if !cx.has_atom(v, &a)? {
                refuse!("{at} is a hole: use null");
            }
            let e = cx.get_atom(v, &a)?;
            if i > 0 && !j.put(",") {
                return Ok(false);
            }
            if !json_value(m, &e, j, plain, &at, depth + 1)? {
                return Ok(false);
            }
        }
        return Ok(j.put("]"));
    }
    let proto = cx.prototype(v)?;
    let is_plain = cx.is_null(&proto) || cx.same_object(&proto, plain);
    if !is_plain {
        refuse!(
            "{path} is not a plain object (a class's instance, a Map, a Date...): a value's objects are plain ones, {{...}}"
        );
    }
    if !j.put("{") {
        return Ok(false);
    }
    for (i, k) in cx.own_keys(v)?.into_iter().enumerate() {
        let at = json_at(path, Some(&k.name), 0);
        if i > 0 && !j.put(",") {
            return Ok(false);
        }
        match &k.name {
            Ok(name) => {
                if !j.string(name) {
                    return Ok(false);
                }
            }
            Err(_) => refuse!("{at}'s key has a lone surrogate (it has no UTF-8 form)"),
        }
        if !j.put(":") {
            return Ok(false);
        }
        let e = cx.get_atom(v, &k.atom)?;
        if !json_value(m, &e, j, plain, &at, depth + 1)? {
            return Ok(false);
        }
    }
    Ok(j.put("}"))
}

/// A structured value (api.toml `[value]`, reference.md#values) as JSON text of at most `limit` bytes (0: the value
/// model's 256 KiB) and 64 deep, refusing what JSON cannot hold as it is: `Ok(Ok(text))`; `Ok(Err(why))` refused (why
/// names it by `what`, "the value"); `Err` the script's exception is pending (a getter threw).
pub(crate) fn json_of(m: &ModState, v: &Val, what: &str, limit: usize) -> JsResult<Result<String, String>> {
    let cx = &m.cx;
    // (the realm's Object.prototype, which a mod cannot replace: the prelude froze it)
    let probe = cx.new_object()?;
    let plain = cx.prototype(&probe)?;
    let mut j = JsonOut { buf: String::new(), limit: if limit == 0 { VALUE_BYTES } else { limit }, why: String::new() };
    if json_value(m, v, &mut j, &plain, what, 0)? { Ok(Ok(j.buf)) } else { Ok(Err(j.why)) }
}

/// A structured argument: its JSON, checked.
pub(crate) fn to_json(m: &ModState, v: &Val) -> JsResult<Arg> {
    Ok(match json_of(m, v, "the value", 0)? {
        Ok(text) => match Json::parse(&text) {
            Ok(j) => Arg::Ok(Value::Json(j)),
            Err(e) => Arg::Refused(e.message),
        },
        Err(why) => Arg::Refused(why),
    })
}

fn is_fields(cx: &Context, v: &Val) -> bool {
    cx.is_object(v) && !cx.is_array(v) && !cx.is_function(v) && cx.handle_of(v).is_none() && !cx.is_typed_array(v)
}

/// A record argument (an options record: `player.set`'s changes) as its fields by name, each converted as an argument
/// is; a field holding `undefined` left out (as TypeScript's optional fields are); a field that is itself such an object
/// a record too, at most 4 deep. Anything that is not such an object goes as any argument does, and the thunk refuses
/// it. Refused here: more than 16 fields, or records deeper than that.
pub(crate) fn to_fields(m: &ModState, v: &Val) -> JsResult<Arg> {
    fields_at(m, v, 0)
}

/// A record argument given as an array (a `list<R>` parameter's): each item a record as [`to_fields`] makes it, at
/// most `RECORD_LIST` of them, no holes; a proxy goes as any argument does, and the thunk refuses it.
pub(crate) fn to_record_list(m: &ModState, v: &Val) -> JsResult<Arg> {
    let cx = &m.cx;
    if !cx.is_array(v) || cx.is_proxy(v) {
        return to_fields(m, v);
    }
    let n = usize::try_from(cx.length(v)?).unwrap_or(usize::MAX);
    if n > RECORD_LIST {
        return Ok(Arg::Refused(format!("is a list of more than {RECORD_LIST} items")));
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let a = cx.atom_index(u32::try_from(i).unwrap_or(u32::MAX))?;
        if !cx.has_atom(v, &a)? {
            return Ok(Arg::Refused(format!("has a hole at {i}")));
        }
        let e = cx.get_atom(v, &a)?;
        match fields_at(m, &e, 0)? {
            Arg::Ok(val) => out.push(val),
            Arg::Refused(why) => return Ok(Arg::Refused(format!("[{i}] {why}"))),
        }
    }
    Ok(Arg::Ok(Value::List(out)))
}

/// The most items a list-of-records argument holds.
const RECORD_LIST: usize = 256;

fn fields_at(m: &ModState, v: &Val, depth: usize) -> JsResult<Arg> {
    let cx = &m.cx;
    if !is_fields(cx, v) {
        return to_value(m, v);
    }
    if depth >= RECORD_DEPTH {
        return Ok(Arg::Refused(format!("has records inside records more than {RECORD_DEPTH} deep")));
    }
    let mut out = Vec::new();
    for k in cx.own_keys(v)? {
        let e = cx.get_atom(v, &k.atom)?; // (a getter is the mod's own code, in its budget)
        if cx.is_undefined(&e) {
            continue;
        }
        if out.len() == RECORD_FIELDS {
            return Ok(Arg::Refused(format!("has more than {RECORD_FIELDS} fields")));
        }
        let Ok(name) = k.name else {
            return Ok(Arg::Refused("has a field whose name has a lone surrogate".into()));
        };
        match fields_at(m, &e, depth + 1)? {
            Arg::Ok(val) => out.push((name, val)),
            Arg::Refused(why) => return Ok(Arg::Refused(why)),
        }
    }
    Ok(Arg::Ok(Value::Record(out)))
}

// ---- values: API to script

/// A record's field defined by its name's kept atom ([`BindState::field_atoms`](crate::bind::BindState)).
fn define_field(m: &ModState, obj: &Val, name: &str, v: Val) -> JsResult<()> {
    let cx = &m.cx;
    let flags = crate::qjs::sys::JS_PROP_C_W_E;
    // (the adapter's state is borrowed by a caller: the name looked up as before)
    let Ok(mut b) = m.bind.try_borrow_mut() else { return cx.define(obj, name, v, flags) };
    if let Some(a) = b.field_atoms.get(name) {
        return cx.define_atom(obj, a, v, flags);
    }
    if b.field_atoms.len() >= crate::bind::FIELD_ATOMS {
        drop(b);
        return cx.define(obj, name, v, flags);
    }
    let a = cx.atom(name)?;
    let r = cx.define_atom(obj, &a, v, flags);
    b.field_atoms.insert(name.to_owned(), a);
    r
}

/// A value of the value model as the script's; records and lists of records frozen when `frozen` (a list of records
/// is snapshots: always frozen, each record with it).
pub(crate) fn to_js(m: &ModState, v: &Value, frozen: bool) -> JsResult<Val> {
    let cx = &m.cx;
    Ok(match v {
        Value::Null => cx.null(),
        Value::Bool(b) => cx.bool(*b),
        Value::Int(i) => cx.int64(*i),
        Value::Number(n) => cx.float64(*n),
        Value::String(s) | Value::Text(s) => cx.string(s)?,
        Value::Bytes(b) => {
            // (a fresh ArrayBuffer of the mod's, frozen; a view of it reads it)
            let buf = cx.array_buffer(b)?;
            cx.freeze(&buf)?;
            buf
        }
        Value::Handle(h) => crate::bind::handle_object(m, Some(usize::from(h.ty)), *h)?,
        Value::Record(fields) => {
            let obj = cx.new_object()?;
            for (name, f) in fields {
                let fv = to_js(m, f, frozen)?;
                define_field(m, &obj, name, fv)?;
            }
            if frozen {
                cx.freeze(&obj)?;
            }
            obj
        }
        Value::Json(j) => match j.as_tree() {
            // (a tree the game side made: its objects built as they are, no text written and parsed again)
            Some(t) => tree_to_js(cx, t)?,
            None => cx.parse_json(j.as_str(), "<value>")?,
        },
        Value::List(items) => {
            let arr = cx.new_array()?;
            let records = items.iter().any(|i| matches!(i, Value::Record(_)));
            for (i, item) in items.iter().enumerate() {
                let e = to_js(m, item, frozen || records)?;
                cx.define_index(&arr, u32::try_from(i).unwrap_or(u32::MAX), e, crate::qjs::sys::JS_PROP_C_W_E)?;
            }
            if frozen || records {
                cx.freeze(&arr)?;
            }
            arr
        }
        Value::Callback(CallbackId(_)) => cx.undefined(),
    })
}

/// A structured value's tree as the script's value: what JSON.parse of its text would give, made directly.
fn tree_to_js(cx: &Context, v: &serde_json::Value) -> JsResult<Val> {
    use serde_json::Value as J;
    Ok(match v {
        J::Null => cx.null(),
        J::Bool(b) => cx.bool(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) if i.unsigned_abs() <= api::value::INT_MAX.unsigned_abs() => cx.int64(i),
            _ => cx.float64(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => cx.string(s)?,
        J::Array(items) => {
            let arr = cx.new_array()?;
            for (i, item) in items.iter().enumerate() {
                let e = tree_to_js(cx, item)?;
                cx.define_index(&arr, u32::try_from(i).unwrap_or(u32::MAX), e, crate::qjs::sys::JS_PROP_C_W_E)?;
            }
            arr
        }
        J::Object(fields) => {
            let obj = cx.new_object()?;
            for (name, f) in fields {
                let fv = tree_to_js(cx, f)?;
                cx.define(&obj, name, fv, crate::qjs::sys::JS_PROP_C_W_E)?;
            }
            obj
        }
    })
}

/// A value handed to a mod's together source (a delivery, a promise the together step settles): as [`to_js`], but
/// bytes at the top are a `Uint8Array` (a socket's binary message, an IPC connection's data), as the source hands them
/// on.
pub(crate) fn to_js_delivered(m: &ModState, v: &Value) -> JsResult<Val> {
    match v {
        Value::Bytes(b) => m.cx.uint8_array(b),
        other => to_js(m, other, false),
    }
}

/// A handle's data as the script's handle carries it.
pub(crate) fn handle_data(h: Handle) -> HandleData {
    HandleData { ty: u32::from(h.ty), id: h.id, generation: h.generation }
}

/// What a filter left in its draft, read back as a record: only a plain object's own data properties (a getter, a
/// Proxy or an array is the mod's code or not a record), nested records the same, at most [`VALUE_DEPTH`] deep and
/// [`VALUE_BYTES`] of names and strings in all (a draft that holds itself, or one object many times, is refused, not
/// followed: no JavaScript runs here, so no deadline would stop it); why not.
pub(crate) fn draft_back(cx: &Context, obj: &Val, path: &str) -> JsResult<Result<Value, String>> {
    let mut left = VALUE_BYTES;
    draft_record(cx, obj, path, 0, &mut left)
}

fn draft_record(
    cx: &Context,
    obj: &Val,
    path: &str,
    depth: usize,
    left: &mut usize,
) -> JsResult<Result<Value, String>> {
    if cx.is_proxy(obj) || cx.is_array(obj) {
        return Ok(Err(format!("its draft's {} is not a plain object", if path.is_empty() { "draft" } else { path })));
    }
    if depth >= VALUE_DEPTH {
        return Ok(Err(format!(
            "its draft's {path} is nested deeper than {VALUE_DEPTH} records (does it hold itself?)"
        )));
    }
    let mut out = Vec::new();
    for k in cx.own_keys(obj)? {
        let Ok(name) = k.name.clone() else { continue };
        if name == "cancel" && path.is_empty() {
            continue;
        }
        // (each field counted, its name and a few bytes, so a draft of many empty records ends too)
        let Some(l) = left.checked_sub(name.len() + 8) else {
            return Ok(Err(format!("its draft is more than {VALUE_BYTES} bytes")));
        };
        *left = l;
        let at = if path.is_empty() { name.clone() } else { format!("{path}.{name}") };
        let v = match cx.own_property(obj, &k.atom)? {
            None => return Ok(Err(format!("its draft's {at} is missing"))),
            Some(Own::Accessor) => return Ok(Err(format!("its draft's {at} is a getter or setter, not a value"))),
            Some(Own::Value(v)) => v,
        };
        let val = if cx.is_null(&v) {
            Value::Null
        } else if cx.is_bool(&v) {
            Value::Bool(cx.to_bool(&v)?)
        } else if let Some(i) = cx.as_int(&v) {
            Value::Int(i64::from(i))
        } else if cx.is_number(&v) {
            Value::Number(cx.to_f64(&v)?)
        } else if cx.is_string(&v) {
            match cx.to_text(&v)? {
                Ok(s) if s.len() > crate::limits::DRAFT_STRING_MAX => {
                    return Ok(Err(format!(
                        "its draft's {at} is longer than {} bytes",
                        crate::limits::DRAFT_STRING_MAX
                    )));
                }
                Ok(s) => match left.checked_sub(s.len()) {
                    Some(l) => {
                        *left = l;
                        Value::String(s)
                    }
                    None => return Ok(Err(format!("its draft is more than {VALUE_BYTES} bytes"))),
                },
                Err(_) => {
                    return Ok(Err(format!("its draft's {at} was given a value of another type (or not finite)")));
                }
            }
        } else if cx.is_object(&v) && !cx.is_function(&v) {
            match draft_record(cx, &v, &at, depth + 1, left)? {
                Ok(r) => r,
                Err(why) => return Ok(Err(why)),
            }
        } else {
            return Ok(Err(format!("its draft's {at} was given a value of another type (or not finite)")));
        };
        out.push((name, val));
    }
    Ok(Ok(Value::Record(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_keeps_its_ends() {
        let p = format!("the value{}", ".abcdefghij".repeat(12));
        let s = path_shorten(&p);
        assert!(s.len() <= 100);
        assert!(s.starts_with("the value.abc"));
        assert!(s.contains("..."));
        assert!(s.ends_with("abcdefghij"));
    }

    #[test]
    fn a_member_is_named_as_javascript_would() {
        assert_eq!(json_at("the value", None, 3), "the value[3]");
        assert_eq!(json_at("v", Some(&Ok("a_b$1".into())), 0), "v.a_b$1");
        assert_eq!(json_at("v", Some(&Ok("1a".into())), 0), "v[\"1a\"]");
        assert_eq!(json_at("v", Some(&Ok("a b".into())), 0), "v[\"a b\"]");
        // (a lone surrogate's 3 bytes of WTF-8 written as its escape)
        assert_eq!(json_at("v", Some(&Err(vec![0xED, 0xB0, 0x80])), 0), "v[\"\\udc00\"]");
        let long = "x".repeat(50);
        assert_eq!(json_at("v", Some(&Ok(format!("-{long}"))), 0), format!("v[\"-{}...\"]", "x".repeat(39)));
    }
}
