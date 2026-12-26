//! A patch file's JSON values as the patches need them: [`crate::json::Json`] tells `1` from `1.0` only by value, but
//! a patch makes a new value an int when it is written as a whole number and a float otherwise, and a 64-bit int
//! needs its exact digits. So a patch file is read twice: first by [`strict_json::check`], which checks
//! it by every rule and limit, then by [`Value`]'s reader here, which keeps how each number was written.

use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};

use crate::json::Json;

/// A number as the text wrote it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Num {
    /// Its value.
    pub value: f64,
    /// Written as a whole number (no fraction, no exponent) that fits 64 bits: its sign and magnitude.
    pub int: Option<(bool, u64)>,
}

impl PartialEq for Num {
    /// The C's equality: the same form, the same value and the same sign (so 0.0 and -0.0 differ).
    fn eq(&self, other: &Num) -> bool {
        self.int == other.int && self.value.to_bits() == other.value.to_bits()
    }
}

/// A JSON value with its numbers as written. An object's members keep the text's order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Num(Num),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// An object's member of `key`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    /// A string's text.
    pub fn as_str(&self) -> Option<&str> {
        if let Value::Str(s) = self { Some(s) } else { None }
    }
    /// A number's value.
    pub fn as_f64(&self) -> Option<f64> {
        if let Value::Num(n) = self { Some(n.value) } else { None }
    }
    /// The same value as plain JSON.
    pub fn to_json(&self) -> Json {
        match self {
            Value::Null => Json::Null,
            Value::Bool(b) => Json::Bool(*b),
            Value::Num(n) => Json::Number(n.value),
            Value::Str(s) => Json::String(s.clone()),
            Value::Arr(v) => Json::Array(v.iter().map(Value::to_json).collect()),
            Value::Obj(m) => Json::Object(m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
        }
    }
}

/// The text read again as [`Value`]s: only after [`strict_json::check`] has checked it, so this reader keeps no limit.
pub(crate) fn read(body: &[u8]) -> Option<Value> {
    serde_json::from_slice(body).ok()
}

struct ValueVisitor;

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
        d.deserialize_any(ValueVisitor)
    }
}

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    // (serde_json gives a whole number that fits 64 bits to visit_u64 or, when negative, visit_i64; anything written
    // with a fraction or an exponent, and a whole number past 64 bits, to visit_f64)
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Num(Num { value: v as f64, int: Some((false, v)) }))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Num(Num { value: v as f64, int: Some((v < 0, v.unsigned_abs())) }))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Num(Num { value: v, int: None }))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::Str(v.to_owned()))
    }
    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::Str(v))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut v = Vec::new();
        while let Some(x) = seq.next_element()? {
            v.push(x);
        }
        Ok(Value::Arr(v))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut m = Vec::new();
        while let Some((k, v)) = map.next_entry::<String, Value>()? {
            m.push((k, v));
        }
        Ok(Value::Obj(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_how_numbers_were_written() {
        let v = read(br#"[1, 1.0, -5, 18446744073709551615, 1e3]"#).unwrap();
        let Value::Arr(v) = v else { panic!() };
        let ints: Vec<_> = v.iter().map(|x| if let Value::Num(n) = x { n.int } else { None }).collect();
        assert_eq!(ints, [Some((false, 1)), None, Some((true, 5)), Some((false, u64::MAX)), None]);
        assert_ne!(v[0], v[1], "1 and 1.0 are not the same value to a patch");
    }

    #[test]
    fn keeps_the_members_order() {
        let v = read(br#"{"b": 1, "a": "x"}"#).unwrap();
        let Value::Obj(m) = &v else { panic!() };
        assert_eq!(m[0].0, "b");
        assert_eq!(v.get("a").and_then(Value::as_str), Some("x"));
        assert_eq!(v.to_json().get("b"), Some(&Json::Number(1.0)));
    }
}
