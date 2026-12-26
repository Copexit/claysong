//! The value model: what crosses between a mod (a script, or a native mod through the bindings) and the API.
//!
//! An engine converts its own values to these and back; a service never sees an engine's value. The rules are the
//! schema's (`[value]` in `api.toml`): a structured value is JSON's data, at most 64 deep and 256 KiB of text.

use std::sync::Arc;

use crate::error::{ApiError, ApiResult};

/// Arrays and objects inside each other a structured value holds, at most.
pub const VALUE_DEPTH: usize = 64;
/// The bytes of a structured value's JSON text, at most.
pub const VALUE_BYTES: usize = 262_144;
/// The largest whole number every language holds exactly: an `int`'s range is -`INT_MAX` to `INT_MAX`.
pub const INT_MAX: i64 = 9_007_199_254_740_991;
/// The most bytes a `bytes` argument or result holds (a 4 MiB part of a RomFS file is the largest result).
pub const BYTES_MAX: usize = 4 << 20;

/// A game object or a mod's resource a script holds by reference (an `Actor`, a `Rule`, an `Action`).
///
/// The type is the schema's handle type, by its index in the generated `bindings::HandleType`; the id and
/// generation name the object in its service, which says when one is stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Handle {
    /// The handle type, `bindings::HandleType as u16`.
    pub ty: u16,
    /// The object's number in its service.
    pub id: u32,
    /// Its generation: a number used again gets a new one, so an old handle is seen as stale.
    pub generation: u32,
}

/// A function of the script's the engine keeps (a timer's callback, an event's listener), by its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallbackId(pub u32);

/// A structured value: JSON text already checked against the schema's rules (the engine checks it as it makes it;
/// a service that makes one checks it with [`Json::parse`]).
///
/// A large answer the game side makes itself (the menu's declarations) is kept as its tree ([`Json::tree`]): the
/// engine builds the script's objects from it as they are, never writing it as text to parse it again on the script's
/// thread. Its text is written only when something asks for it ([`Json::as_str`]).
#[derive(Debug, Clone)]
pub struct Json {
    text: std::sync::OnceLock<Arc<str>>,
    tree: Option<Arc<serde_json::Value>>,
}

impl PartialEq for Json {
    fn eq(&self, other: &Self) -> bool {
        match (&self.tree, &other.tree) {
            (Some(a), Some(b)) => a == b,
            _ => self.as_str() == other.as_str(),
        }
    }
}

impl Eq for Json {}

impl std::hash::Hash for Json {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl Json {
    /// JSON text checked: one value (RFC 8259), at most [`VALUE_DEPTH`] deep and [`VALUE_BYTES`] long, numbers
    /// finite. `ArgumentError` naming what is wrong otherwise.
    pub fn parse(text: &str) -> ApiResult<Self> {
        if text.len() > VALUE_BYTES {
            return Err(ApiError::argument(format!(
                "a value of {} bytes is past the {VALUE_BYTES} a value holds",
                text.len()
            )));
        }
        let v: serde_json::Value =
            serde_json::from_str(text).map_err(|e| ApiError::argument(format!("not a value: {e}")))?;
        if depth(&v) > VALUE_DEPTH {
            return Err(ApiError::argument(format!("a value nests more than {VALUE_DEPTH} deep")));
        }
        Ok(Self::of_text(text.into()))
    }

    fn of_text(text: Arc<str>) -> Self {
        Self { text: std::sync::OnceLock::from(text), tree: None }
    }

    /// A value the game side made itself, kept as its tree: checked for depth (at most [`VALUE_DEPTH`]), not for its
    /// text's size, which is never written for the script ([`Json`]). For a large answer read on the script's thread.
    pub fn tree(v: serde_json::Value) -> ApiResult<Self> {
        if depth(&v) > VALUE_DEPTH {
            return Err(ApiError::argument(format!("a value nests more than {VALUE_DEPTH} deep")));
        }
        Ok(Self { text: std::sync::OnceLock::new(), tree: Some(Arc::new(v)) })
    }

    /// Its tree, when it was made as one ([`Json::tree`]).
    #[must_use]
    pub fn as_tree(&self) -> Option<&serde_json::Value> {
        self.tree.as_deref()
    }

    /// A value made by the game side itself, written as JSON and checked as [`Json::parse`] checks text, on the value
    /// itself: never written and read back (a large answer, the menu's declarations or the Mods tab, would be
    /// parsed twice on the script's thread for nothing; a `serde_json::Value`'s numbers are finite already).
    pub fn from_value(v: &serde_json::Value) -> ApiResult<Self> {
        if depth(v) > VALUE_DEPTH {
            return Err(ApiError::argument(format!("a value nests more than {VALUE_DEPTH} deep")));
        }
        let text =
            serde_json::to_string(v).map_err(|e| ApiError::host(format!("a value could not be written: {e}")))?;
        if text.len() > VALUE_BYTES {
            return Err(ApiError::argument(format!(
                "a value of {} bytes is past the {VALUE_BYTES} a value holds",
                text.len()
            )));
        }
        Ok(Self::of_text(text.into()))
    }

    /// The null value.
    #[must_use]
    pub fn null() -> Self {
        Self::of_text("null".into())
    }

    /// The text (a tree's written now, once).
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.text.get_or_init(|| self.tree.as_deref().map_or_else(|| Arc::from("null"), |t| Arc::from(t.to_string())))
    }

    /// The value, parsed (a tree's as it is).
    pub fn to_value(&self) -> ApiResult<serde_json::Value> {
        if let Some(t) = &self.tree {
            return Ok((**t).clone());
        }
        serde_json::from_str(self.as_str()).map_err(|e| ApiError::host(format!("a checked value did not parse: {e}")))
    }
}

fn depth(v: &serde_json::Value) -> usize {
    match v {
        serde_json::Value::Array(a) => 1 + a.iter().map(depth).max().unwrap_or(0),
        serde_json::Value::Object(o) => 1 + o.values().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// One value crossing between a mod and the API.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `null` (or `undefined` for an optional argument left out).
    Null,
    /// A boolean.
    Bool(bool),
    /// A whole number in the `int` range.
    Int(i64),
    /// A finite number.
    Number(f64),
    /// A string, well-formed UTF-8.
    String(String),
    /// Bytes (an `ArrayBuffer`).
    Bytes(Arc<[u8]>),
    /// A handle.
    Handle(Handle),
    /// A record (an options object, a result's fields): its fields by name, in the schema's order for a result.
    Record(Vec<(String, Value)>),
    /// Any other script value as the text the engine prints for it (the log's parts only).
    Text(String),
    /// A structured value.
    Json(Json),
    /// A list.
    List(Vec<Value>),
    /// A function of the script's the engine keeps.
    Callback(CallbackId),
}

impl Value {
    /// What kind of value it is, for an `ArgumentError`'s message.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "a boolean",
            Value::Int(_) | Value::Number(_) => "a number",
            Value::String(_) | Value::Text(_) => "a string",
            Value::Bytes(_) => "bytes",
            Value::Handle(_) => "a handle",
            Value::Record(_) => "an object",
            Value::Json(_) => "a value",
            Value::List(_) => "a list",
            Value::Callback(_) => "a function",
        }
    }

    /// A record's field by name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Record(f) => f.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }
}

/// A type the generated bindings turn into a [`Value`] (a result, an event's payload).
pub trait ToValue {
    /// The value.
    fn to_value(&self) -> Value;
}

/// A type the generated bindings read from a [`Value`] (an argument), checking it as the schema says.
pub trait FromValue: Sized {
    /// The argument read from `v`; `what` names it in an `ArgumentError` ("argument 2", "options.radius").
    fn from_value(v: &Value, what: &str) -> ApiResult<Self>;
}

fn wrong(what: &str, want: &str, got: &Value) -> ApiError {
    ApiError::argument(format!("{what} must be {want}, not {}", got.kind()))
}

impl ToValue for bool {
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
}
impl FromValue for bool {
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        match v {
            Value::Bool(b) => Ok(*b),
            other => Err(wrong(what, "a boolean", other)),
        }
    }
}

impl ToValue for i64 {
    fn to_value(&self) -> Value {
        Value::Int(*self)
    }
}
impl FromValue for i64 {
    /// An `int`: a whole number in range (a whole `Number` is taken too, as the C adapter did).
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        let i = match v {
            Value::Int(i) => *i,
            Value::Number(n) if n.fract() == 0.0 && n.abs() <= INT_MAX as f64 => *n as i64,
            other => return Err(wrong(what, "a whole number", other)),
        };
        // (a range check, not `abs`: i64::MIN has no absolute value)
        if !(-INT_MAX..=INT_MAX).contains(&i) {
            return Err(ApiError::argument(format!("{what} is out of the range a whole number holds")));
        }
        Ok(i)
    }
}

impl ToValue for f64 {
    fn to_value(&self) -> Value {
        Value::Number(*self)
    }
}
impl FromValue for f64 {
    /// A `number`: finite.
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        let n = match v {
            Value::Int(i) => *i as f64,
            Value::Number(n) => *n,
            other => return Err(wrong(what, "a number", other)),
        };
        if !n.is_finite() {
            return Err(ApiError::argument(format!("{what} must be a finite number")));
        }
        Ok(n)
    }
}

impl ToValue for String {
    fn to_value(&self) -> Value {
        Value::String(self.clone())
    }
}
impl ToValue for str {
    fn to_value(&self) -> Value {
        Value::String(self.to_owned())
    }
}
impl FromValue for String {
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        match v {
            Value::String(s) => Ok(s.clone()),
            other => Err(wrong(what, "a string", other)),
        }
    }
}

impl ToValue for Json {
    fn to_value(&self) -> Value {
        Value::Json(self.clone())
    }
}
impl FromValue for Json {
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        match v {
            Value::Json(j) => Ok(j.clone()),
            other => Err(wrong(what, "a value", other)),
        }
    }
}

impl ToValue for Handle {
    fn to_value(&self) -> Value {
        Value::Handle(*self)
    }
}
impl FromValue for Handle {
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        match v {
            Value::Handle(h) => Ok(*h),
            other => Err(wrong(what, "a handle", other)),
        }
    }
}

impl FromValue for CallbackId {
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        match v {
            Value::Callback(c) => Ok(*c),
            other => Err(wrong(what, "a function", other)),
        }
    }
}

impl ToValue for Vec<u8> {
    fn to_value(&self) -> Value {
        Value::Bytes(self.as_slice().into())
    }
}
impl FromValue for Vec<u8> {
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        match v {
            Value::Bytes(b) if b.len() <= BYTES_MAX => Ok(b.to_vec()),
            Value::Bytes(_) => Err(ApiError::argument(format!("{what} holds more than {BYTES_MAX} bytes"))),
            other => Err(wrong(what, "bytes", other)),
        }
    }
}

impl<T: ToValue> ToValue for Option<T> {
    fn to_value(&self) -> Value {
        self.as_ref().map_or(Value::Null, ToValue::to_value)
    }
}
impl<T: FromValue> FromValue for Option<T> {
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        match v {
            Value::Null => Ok(None),
            v => T::from_value(v, what).map(Some),
        }
    }
}

impl<T: ToValue> ToValue for Vec<T> {
    fn to_value(&self) -> Value {
        Value::List(self.iter().map(ToValue::to_value).collect())
    }
}
impl<T: FromValue> FromValue for Vec<T> {
    fn from_value(v: &Value, what: &str) -> ApiResult<Self> {
        match v {
            Value::List(items) => {
                items.iter().enumerate().map(|(i, x)| T::from_value(x, &format!("{what}[{i}]"))).collect()
            }
            other => Err(wrong(what, "a list", other)),
        }
    }
}

impl ToValue for () {
    fn to_value(&self) -> Value {
        Value::Null
    }
}

impl ToValue for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_int_takes_a_whole_number_and_refuses_the_rest() {
        assert_eq!(i64::from_value(&Value::Number(3.0), "a"), Ok(3));
        assert!(i64::from_value(&Value::Number(3.5), "a").is_err());
        assert!(i64::from_value(&Value::Int(INT_MAX + 1), "a").is_err());
        assert!(f64::from_value(&Value::Number(f64::NAN), "a").is_err());
    }

    #[test]
    fn json_is_checked_for_depth_and_size() {
        assert!(Json::parse("{\"a\":[1,2]}").is_ok());
        let deep = "[".repeat(VALUE_DEPTH + 1) + &"]".repeat(VALUE_DEPTH + 1);
        assert!(Json::parse(&deep).is_err());
        assert!(Json::parse("not json").is_err());
    }

    #[test]
    fn a_value_is_checked_as_its_text_would_be() {
        let v = serde_json::json!({ "a": [1, 2.5, "x", null, { "b": true }] });
        let j = Json::from_value(&v).unwrap();
        assert_eq!(j, Json::parse(j.as_str()).unwrap());
        assert_eq!(j.to_value().unwrap(), v);
        let mut deep = serde_json::Value::Null;
        for _ in 0..=VALUE_DEPTH {
            deep = serde_json::Value::Array(vec![deep]);
        }
        assert!(Json::from_value(&deep).is_err());
        let big = serde_json::Value::String("x".repeat(VALUE_BYTES));
        assert!(Json::from_value(&big).is_err());
    }
}
