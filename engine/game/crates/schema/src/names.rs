//! The names the bindings give schema items: generate.py's C names (`snake`, `c_ident`, `c_upper`, `c_perm`), kept
//! because its check that no two items share one is part of the schema's checks, and the Rust names made from them.

use std::collections::HashMap;

use crate::error::{SchemaError, fail};
use crate::model::Schema;

/// C names a Windows header defines away as macros (`near`, `far`): such a name gets a `_` after it.
const C_MACROS: [&str; 2] = ["near", "far"];

/// `fooBar` as `foo_bar`: a `_` before each capital that follows a lower-case letter or a digit, all lower case.
pub(crate) fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut prev: Option<char> = None;
    for c in name.chars() {
        if c.is_ascii_uppercase() && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit()) {
            out.push('_');
        }
        out.extend(c.to_lowercase());
        prev = Some(c);
    }
    if C_MACROS.contains(&out.as_str()) {
        out.push('_');
    }
    out
}

/// A path or name as a C identifier: snake case, anything but ASCII letters and digits made `_`.
pub(crate) fn c_ident(path_or_name: &str) -> String {
    snake(path_or_name).chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

/// [`c_ident`] in capitals.
pub(crate) fn c_upper(name: &str) -> String {
    c_ident(name).to_ascii_uppercase()
}

/// A permission's C name without the `LSAPI_PERM_` (`net:<origin>` is `NET_ORIGIN`, `net:*` `NET_ANY`).
pub(crate) fn c_perm(p: &str) -> String {
    if p == "none" {
        return "NONE".into();
    }
    c_upper(&p.replace(":*", ".any").replace(":<", ".").replace('>', ""))
}

/// A Rust type or variant name for a path or name: [`c_ident`]'s words, each capitalised (`game.flags` is
/// `GameFlags`, `actors.setLife` `ActorsSetLife`).
pub(crate) fn camel(path_or_name: &str) -> String {
    camel_of_snake(&c_ident(path_or_name))
}

/// `foo_bar` as `FooBar`.
pub(crate) fn camel_of_snake(snake: &str) -> String {
    snake
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

/// The Rust keywords a schema name may become (as a field, a parameter or a method).
const RUST_KEYWORDS: [&str; 51] = [
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "where", "while", "async", "await", "dyn", "abstract", "become", "box",
    "do", "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try",
];

/// A schema member's name (`setLife`) as a Rust field, parameter or method name (`set_life`; a keyword raw,
/// `r#type`; `self`, `super` and `crate`, which cannot be raw, with a `_` after).
pub(crate) fn rust_ident(name: &str) -> String {
    let s = c_ident(name);
    // (the `_` a C name takes after a Windows macro's name is C's alone: `near` is a Rust name as it is)
    let s = match s.strip_suffix('_') {
        Some(bare) if C_MACROS.contains(&bare) => bare.to_owned(),
        _ => s,
    };
    if matches!(s.as_str(), "self" | "super" | "crate") {
        s + "_"
    } else if RUST_KEYWORDS.contains(&s.as_str()) || s == "gen" {
        format!("r#{s}")
    } else {
        s
    }
}

/// generate.py's own C names, which a schema type may not take.
const C_BUILTIN_TYPES: &str = "str bytes handle value value_kind status context thread phase phase_info permission \
    callback promise permission_info risk feature type_kind enum_desc field_desc record_desc scratch result ctx thunk \
    function function_id event_id event_info constant const_thunk module namespace json bool_list int_list \
    number_list str_list flag_kind flag_kind_info flag_range handle_type handle_type_info filter_id filter_info";
const C_SCRATCH: [&str; 5] = ["b", "i", "n", "s", "h"];

fn unique(items: Vec<(String, String)>) -> Result<(), SchemaError> {
    let mut seen: HashMap<String, String> = HashMap::new();
    for (c_name, at) in items {
        if let Some(first) = seen.get(&c_name) {
            return fail(at, format!("its C name '{c_name}' clashes with {first}"));
        }
        seen.insert(c_name, at);
    }
    Ok(())
}

/// Two schema names that become one C name (`fooBar` and `foo_bar`, a type named like a built-in) are refused:
/// the Rust names are made from the same words, so they are unique too.
pub(crate) fn check_c_names(s: &Schema) -> Result<(), SchemaError> {
    let mut types: Vec<(String, String)> = Vec::new();
    for name in s
        .enums
        .iter()
        .map(|x| &x.name)
        .chain(s.records.iter().map(|x| &x.name))
        .chain(s.interfaces.iter().map(|x| &x.name))
        .chain(s.handles.iter().map(|x| &x.name))
    {
        types.push((c_ident(name), format!("type {name}")));
    }
    for it in &s.interfaces {
        types.push((c_ident(&it.name) + "_binding", format!("interface {}'s bindings", it.name)));
    }
    for r in &s.records {
        types.push((c_ident(&r.name) + "_list", format!("list of {}", r.name)));
    }
    unique(s.handles.iter().map(|h| (c_upper(&h.name), format!("handle {}", h.name))).collect())?;
    for (c_name, at) in &types {
        if C_BUILTIN_TYPES.split_whitespace().any(|b| b == c_name) || C_SCRATCH.contains(&c_name.as_str()) {
            return fail(at.clone(), format!("its C name lsapi_{c_name} is taken by the bindings"));
        }
    }
    unique(types)?;
    let mut fns: Vec<(String, String)> = Vec::new();
    for n in &s.namespaces {
        for f in &n.functions {
            fns.push((c_ident(&f.path), format!("function {}", f.path)));
        }
    }
    for it in &s.interfaces {
        for f in &it.functions {
            fns.push((
                c_ident(&it.name) + "_" + &c_ident(&f.name),
                format!("interface function {}.{}", it.name, f.name),
            ));
        }
    }
    for h in &s.handles {
        for f in &h.functions {
            fns.push((c_ident(&f.path), format!("method {}", f.path)));
        }
    }
    unique(fns)?;
    unique(
        s.namespaces
            .iter()
            .flat_map(|n| n.events.iter())
            .chain(s.handles.iter().flat_map(|h| h.events.iter()))
            .map(|e| (c_upper(&e.path), format!("event {}", e.path)))
            .collect(),
    )?;
    unique(
        s.namespaces
            .iter()
            .flat_map(|n| n.filters.iter())
            .map(|x| (c_upper(&x.path), format!("filter {}", x.path)))
            .collect(),
    )?;
    unique(s.features.iter().map(|f| (c_upper(&f.name), format!("feature {}", f.name))).collect())?;
    unique(s.permissions.iter().map(|p| (c_perm(&p.name), format!("permission {}", p.name))).collect())?;
    unique(s.errors.iter().map(|e| (c_upper(&e.name), format!("error {}", e.name))).collect())?;
    unique(s.modules.iter().map(|m| (c_upper(&m.name), format!("module {}", m.name))).collect())?;
    for e in &s.enums {
        unique(e.values.iter().map(|v| (c_upper(&v.name), format!("enum {} value {}", e.name, v.name))).collect())?;
    }
    for r in &s.records {
        let mut members = Vec::new();
        for f in &r.fields {
            members.push((c_ident(&f.name), format!("record {} field {}", r.name, f.name)));
            if matches!(f.ty, crate::ty::Type::Optional(_)) {
                members
                    .push((format!("has_{}", c_ident(&f.name)), format!("record {} field {}'s has_", r.name, f.name)));
            }
        }
        unique(members)?;
    }
    unique(
        s.namespaces
            .iter()
            .flat_map(|n| n.constants.iter())
            .map(|c| (c_upper(&c.path), format!("constant {}", c.path)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_names_are_generate_pys() {
        assert_eq!(snake("setLife"), "set_life");
        assert_eq!(snake("HTTPGet"), "httpget");
        assert_eq!(snake("vec3Len"), "vec3_len");
        assert_eq!(snake("near"), "near_");
        assert_eq!(c_ident("game.flags.get"), "game_flags_get");
        assert_eq!(c_upper("actors.setLife"), "ACTORS_SET_LIFE");
        assert_eq!(c_perm("net:<origin>"), "NET_ORIGIN");
        assert_eq!(c_perm("net:*"), "NET_ANY");
        assert_eq!(c_perm("none"), "NONE");
    }

    #[test]
    fn rust_names() {
        assert_eq!(camel("game.flags"), "GameFlags");
        assert_eq!(camel("storage.save.flags"), "StorageSaveFlags");
        assert_eq!(camel("PlayerState"), "PlayerState");
        assert_eq!(camel("player.state.life"), "PlayerStateLife");
        assert_eq!(rust_ident("type"), "r#type");
        assert_eq!(rust_ident("self"), "self_");
        assert_eq!(rust_ident("setLife"), "set_life");
    }
}
