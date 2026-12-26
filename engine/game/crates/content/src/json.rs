//! JSON as mods write it: the tree of a file a mod brings (patches, the content stage's plan and declarations,
//! behaviour-tree changes), read by [`strict_json`]'s rules for them ([`strict_json::Rules::CONTENT`]), and a small
//! writer for the files this crate makes.

use std::fmt::{self, Write as _};

use strict_json::{JsonError, Kind, Node, Rules};

/// A JSON value. An object keeps its members in the text's order, each key once.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, always finite.
    Number(f64),
    /// A string, never holding a NUL.
    String(String),
    /// An array.
    Array(Vec<Json>),
    /// An object: its keys and values in their order.
    Object(Vec<(String, Json)>),
}

/// The text's value, by [`Rules::CONTENT`].
pub fn parse(text: &[u8]) -> Result<Json, JsonError> {
    parse_with_members(text, strict_json::MEMBERS)
}

/// [`parse`] with another cap of values in one array or object than [`strict_json::MEMBERS`].
pub fn parse_with_members(text: &[u8], members: usize) -> Result<Json, JsonError> {
    strict_json::parse_bytes(text, Rules { members: Some(members), ..Rules::CONTENT }).map(Json::from)
}

impl From<Node> for Json {
    fn from(n: Node) -> Json {
        match n.kind {
            Kind::Null => Json::Null,
            Kind::Bool(b) => Json::Bool(b),
            Kind::Number(v) => Json::Number(v),
            Kind::String(t) => Json::String(t),
            Kind::Array(v) => Json::Array(v.into_iter().map(Json::from).collect()),
            Kind::Object(m) => Json::Object(m.into_iter().map(|(k, v)| (k, Json::from(v))).collect()),
        }
    }
}

impl Json {
    /// An object's value of `key`, `None` for another key or a value that is no object.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.as_object()?.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    /// A string's text.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        if let Json::String(s) = self { Some(s) } else { None }
    }
    /// A number's value.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        if let Json::Number(n) = self { Some(*n) } else { None }
    }
    /// A bool's value.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        if let Json::Bool(b) = self { Some(*b) } else { None }
    }
    /// An array's values.
    #[must_use]
    pub fn as_array(&self) -> Option<&[Json]> {
        if let Json::Array(v) = self { Some(v) } else { None }
    }
    /// An object's members, in their order.
    #[must_use]
    pub fn as_object(&self) -> Option<&[(String, Json)]> {
        if let Json::Object(v) = self { Some(v) } else { None }
    }
    /// Whether it is `null`.
    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }
    /// The number when it is a whole number that fits an `i64` exactly (within 2^53 of 0).
    #[must_use]
    pub fn as_whole(&self) -> Option<i64> {
        let n = self.as_f64()?;
        (n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0).then_some(n as i64)
    }
    /// The value as compact JSON text.
    #[must_use]
    pub fn to_text(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for Json {
    /// Compact JSON: no white space, members in their order; a whole number within 2^53 as an integer, another
    /// number as serde_json writes a double (the shortest text that reads back as the same double).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Json::Null => f.write_str("null"),
            Json::Bool(b) => f.write_str(if *b { "true" } else { "false" }),
            Json::Number(n) => write_number(f, *n),
            Json::String(s) => write_string(f, s),
            Json::Array(v) => {
                f.write_char('[')?;
                for (i, x) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write!(f, "{x}")?;
                }
                f.write_char(']')
            }
            Json::Object(v) => {
                f.write_char('{')?;
                for (i, (k, x)) in v.iter().enumerate() {
                    if i > 0 {
                        f.write_char(',')?;
                    }
                    write_string(f, k)?;
                    write!(f, ":{x}")?;
                }
                f.write_char('}')
            }
        }
    }
}

/// A number as JSON text: see [`Json`]'s `Display`. A number that is not finite is written `null`, as JSON has none.
pub fn write_number(out: &mut impl fmt::Write, n: f64) -> fmt::Result {
    if !n.is_finite() {
        return out.write_str("null");
    }
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
        return write!(out, "{}", n as i64);
    }
    match serde_json::Number::from_f64(n) {
        Some(x) => write!(out, "{x}"),
        None => out.write_str("null"),
    }
}

/// A string as a JSON string: `"` and `\` escaped, the control characters as `\n`, `\t` ... or `\u00XX`, everything
/// else as it is (UTF-8).
pub fn write_string(out: &mut impl fmt::Write, s: &str) -> fmt::Result {
    out.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => out.write_str("\\\"")?,
            '\\' => out.write_str("\\\\")?,
            '\n' => out.write_str("\\n")?,
            '\r' => out.write_str("\\r")?,
            '\t' => out.write_str("\\t")?,
            '\u{8}' => out.write_str("\\b")?,
            '\u{c}' => out.write_str("\\f")?,
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32)?,
            c => out.write_char(c)?,
        }
    }
    out.write_char('"')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(depth: usize) -> String {
        "[".repeat(depth) + &"]".repeat(depth)
    }

    #[test]
    fn reads_values_in_order() {
        let v = parse(r#"{"b": [1, 2.5, -3e2], "a": "xé😀", "c": null, "d": true}"#.as_bytes()).unwrap();
        let o = v.as_object().unwrap();
        assert_eq!(o.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["b", "a", "c", "d"]);
        assert_eq!(v.get("b").unwrap().as_array().unwrap()[2], Json::Number(-300.0));
        assert_eq!(v.get("a").unwrap().as_str(), Some("x\u{e9}\u{1F600}"));
        assert!(v.get("c").unwrap().is_null());
        assert_eq!(v.get("d").unwrap().as_bool(), Some(true));
    }

    #[test]
    fn takes_a_byte_order_mark() {
        assert_eq!(parse(b"\xEF\xBB\xBF 1 ").unwrap(), Json::Number(1.0));
    }

    /// What `text` is refused for.
    fn why(text: &[u8]) -> String {
        parse(text).unwrap_err().what
    }

    #[test]
    fn refuses_a_key_twice() {
        assert_eq!(why(br#"{"a": 1, "b": 2, "a": 3}"#), "the key \"a\" twice in one object");
    }

    #[test]
    fn refuses_nul_and_lone_surrogates() {
        assert_eq!(why(br#""a\u0000b""#), "\\u0000 in a string");
        assert_eq!(why(br#"{"a\u0000": 1}"#), "\\u0000 in a string");
        assert_eq!(why(br#""\ud800""#), "a lone surrogate");
        assert_eq!(why(br#""\udc00""#), "a lone surrogate");
        assert_eq!(why(b"\"\xff\""), "text that is not UTF-8");
        assert_eq!(why(b"\"a\nb\""), "a control character in a string");
    }

    #[test]
    fn keeps_the_depth_limit() {
        assert!(parse(nested(strict_json::DEPTH).as_bytes()).is_ok());
        assert_eq!(why(nested(strict_json::DEPTH + 1).as_bytes()), "nested deeper than 64");
    }

    #[test]
    fn keeps_the_members_limit() {
        let three = b"[1,2,3]";
        assert!(parse_with_members(three, 3).is_ok());
        assert_eq!(parse_with_members(three, 2).unwrap_err().what, "more than 2 values in one array");
        assert_eq!(parse_with_members(br#"{"a":1,"b":2}"#, 1).unwrap_err().what, "more than 1 values in one object");
    }

    #[test]
    fn takes_a_number_of_any_length() {
        let long = format!("1{}", "0".repeat(70));
        assert_eq!(parse(long.as_bytes()).unwrap(), Json::Number(1e70));
    }

    #[test]
    fn refuses_text_after_the_value_and_says_where() {
        let e = parse(b"{}\n  x").unwrap_err();
        assert_eq!((e.what.as_str(), e.line, e.column), ("text after the value", 2, 3), "{e}");
        assert!(parse(b"").is_err());
        assert!(parse(b"01").is_err());
        assert!(parse(b"1.").is_err());
        assert_eq!(why(b"1e999"), "a number too large");
    }

    #[test]
    fn writes_back_what_it_read() {
        // (1e300 is past 2^53, so it is written as serde_json writes a double: "1e+300", as JavaScript's JSON.stringify)
        let text = r#"{"a":[1,2.5,-0.125,1e+300],"b":"q\"\\\n\u0001é","c":{},"d":[],"e":null,"f":false}"#;
        let v = parse(text.as_bytes()).unwrap();
        assert_eq!(v.to_text(), text);
        assert_eq!(parse(v.to_text().as_bytes()).unwrap(), v);
    }
}
