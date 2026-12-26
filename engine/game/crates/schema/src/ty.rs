//! The schema's type expressions: `int`, `string?`, `list<Vec3>`, `PlayerState`, `QuarterHearts`.

use std::collections::{HashMap, HashSet};

use crate::error::SchemaError;

/// The number type a unit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnitOf {
    /// A whole number.
    Int,
    /// A finite number.
    Number,
}

impl UnitOf {
    /// Its name in the schema.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            UnitOf::Int => "int",
            UnitOf::Number => "number",
        }
    }
}

/// A type, as a parameter, a result, a field or a constant has it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    /// `bool`.
    Bool,
    /// `int`: a whole number within +-2^53.
    Int,
    /// `number`: finite.
    Number,
    /// `string`: UTF-8 text.
    String,
    /// `bytes`.
    Bytes,
    /// `value`: a structured value (or, variadic, log's parts).
    Value,
    /// `feature`: a feature's name.
    Feature,
    /// `callback`: a function of the mod's (a parameter only).
    Callback,
    /// `subscription`: what a function that keeps its callback returns.
    Subscription,
    /// `T?`: T or nothing.
    Optional(Box<Type>),
    /// `list<T>`.
    List(Box<Type>),
    /// A record, by name.
    Record(String),
    /// An enum, by name.
    Enum(String),
    /// A unit, by name, with the number type it is.
    Unit {
        /// The unit's name.
        name: String,
        /// Its number type.
        of: UnitOf,
    },
    /// A handle type, by name.
    Handle(String),
}

static INT: Type = Type::Int;
static NUMBER: Type = Type::Number;

/// The scalar names a type expression may use.
pub(crate) const SCALARS: [&str; 7] = ["bool", "int", "number", "string", "bytes", "value", "feature"];

impl Type {
    /// Its kind as the schema's tools name it (`optional`, `record`, `int` ...).
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Type::Bool => "bool",
            Type::Int => "int",
            Type::Number => "number",
            Type::String => "string",
            Type::Bytes => "bytes",
            Type::Value => "value",
            Type::Feature => "feature",
            Type::Callback => "callback",
            Type::Subscription => "subscription",
            Type::Optional(_) => "optional",
            Type::List(_) => "list",
            Type::Record(_) => "record",
            Type::Enum(_) => "enum",
            Type::Unit { .. } => "unit",
            Type::Handle(_) => "handle",
        }
    }

    /// Written back in the schema's notation (`list<Vec3>`, `Actor?`).
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Type::Optional(of) => of.text() + "?",
            Type::List(of) => format!("list<{}>", of.text()),
            Type::Record(n) | Type::Enum(n) | Type::Handle(n) | Type::Unit { name: n, .. } => n.clone(),
            other => other.kind().to_owned(),
        }
    }

    /// A unit as its number type; anything else as it is.
    #[must_use]
    pub fn base(&self) -> &Type {
        match self {
            Type::Unit { of: UnitOf::Int, .. } => &INT,
            Type::Unit { of: UnitOf::Number, .. } => &NUMBER,
            other => other,
        }
    }

    /// The record a type names (`T` or `T?`), if any.
    #[must_use]
    pub fn record(&self) -> Option<&str> {
        let inner = match self {
            Type::Optional(of) => &**of,
            other => other,
        };
        match inner {
            Type::Record(n) => Some(n.as_str()),
            _ => None,
        }
    }

    /// The name of a record, enum, unit or handle type.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        match self {
            Type::Record(n) | Type::Enum(n) | Type::Handle(n) | Type::Unit { name: n, .. } => Some(n.as_str()),
            _ => None,
        }
    }

    /// The type inside an optional or a list.
    #[must_use]
    pub fn of(&self) -> Option<&Type> {
        match self {
            Type::Optional(of) | Type::List(of) => Some(&**of),
            _ => None,
        }
    }
}

/// The type names a type expression can refer to, while the schema is read.
#[derive(Debug, Default)]
pub(crate) struct TypeNames {
    pub records: HashSet<String>,
    pub enums: HashSet<String>,
    pub units: HashMap<String, UnitOf>,
    pub handles: HashSet<String>,
}

impl TypeNames {
    /// `expr` parsed; optional only at the outside. `field`: a record's field, where a handle may be optional too
    /// (`Actor?`: an actor, or null where there is none).
    pub(crate) fn parse(&self, at: &str, expr: &str, field: bool) -> Result<Type, SchemaError> {
        let expr = crate::text::py_strip(expr);
        if let Some(inner) = expr.strip_suffix('?') {
            let inner = self.parse(at, inner, false)?;
            let bad =
                matches!(inner, Type::Optional(_) | Type::Value | Type::Feature | Type::Callback | Type::Subscription)
                    || (matches!(inner, Type::Handle(_)) && !field);
            if bad {
                let only = if matches!(inner, Type::Handle(_)) { " (only a record's field may be)" } else { "" };
                return Err(SchemaError::invalid(at, format!("'{expr}': {} cannot be optional{only}", inner.kind())));
            }
            return Ok(Type::Optional(Box::new(inner)));
        }
        if let Some(inner) = expr.strip_prefix("list<").and_then(|e| e.strip_suffix('>'))
            && !inner.is_empty()
        {
            let inner = self.parse(at, inner, false)?;
            if matches!(
                inner,
                Type::Optional(_) | Type::Feature | Type::Callback | Type::Subscription | Type::Handle(_)
            ) {
                return Err(SchemaError::invalid(at, format!("'{expr}': a list's items cannot be {}", inner.kind())));
            }
            return Ok(Type::List(Box::new(inner)));
        }
        let t = match expr {
            "bool" => Type::Bool,
            "int" => Type::Int,
            "number" => Type::Number,
            "string" => Type::String,
            "bytes" => Type::Bytes,
            "value" => Type::Value,
            "feature" => Type::Feature,
            "callback" => Type::Callback,
            "subscription" => Type::Subscription,
            name if self.records.contains(name) => Type::Record(name.to_owned()),
            name if self.enums.contains(name) => Type::Enum(name.to_owned()),
            name if self.units.contains_key(name) => Type::Unit { name: name.to_owned(), of: self.units[name] },
            name if self.handles.contains(name) => Type::Handle(name.to_owned()),
            _ => {
                let mut scalars = SCALARS.to_vec();
                scalars.sort_unstable();
                return Err(SchemaError::invalid(
                    at,
                    format!(
                        "unknown type '{expr}' (a scalar: {}; list<T>; T?; or a unit, record, enum or handle of types.toml)",
                        scalars.join(", ")
                    ),
                ));
            }
        };
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> TypeNames {
        let mut n = TypeNames::default();
        n.records.insert("Vec3".into());
        n.enums.insert("Age".into());
        n.units.insert("Seconds".into(), UnitOf::Number);
        n.handles.insert("Actor".into());
        n
    }

    #[test]
    fn expressions_parse_and_write_back() {
        let n = names();
        for e in ["int", "string?", "list<Vec3>", "Vec3?", "Age", "Seconds", "list<string>", "Actor"] {
            assert_eq!(n.parse("t", e, false).unwrap().text(), e);
        }
        assert_eq!(n.parse("t", " list<int> ", false).unwrap(), Type::List(Box::new(Type::Int)));
        assert_eq!(n.parse("t", "Seconds", false).unwrap().base(), &Type::Number);
        assert_eq!(n.parse("t", "Vec3?", false).unwrap().record(), Some("Vec3"));
    }

    #[test]
    fn bad_expressions_are_refused_with_the_reason() {
        let n = names();
        let e = n.parse("here", "Actor?", false).unwrap_err().to_string();
        assert_eq!(e, "here: 'Actor?': handle cannot be optional (only a record's field may be)");
        assert!(n.parse("here", "Actor?", true).is_ok());
        let e = n.parse("here", "list<int?>", false).unwrap_err().to_string();
        assert_eq!(e, "here: 'list<int?>': a list's items cannot be optional");
        let e = n.parse("here", "value?", false).unwrap_err().to_string();
        assert_eq!(e, "here: 'value?': value cannot be optional");
        let e = n.parse("here", "Nope", false).unwrap_err().to_string();
        assert!(
            e.starts_with("here: unknown type 'Nope' (a scalar: bool, bytes, feature, int, number, string, value;")
        );
    }
}
