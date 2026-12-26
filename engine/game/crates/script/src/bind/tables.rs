//! The generated tables of `api::bindings`, read once into the adapter's own descriptors: the one file that names the
//! generated code, so a change of its shape is reconciled here alone, and the adapter's tests make tables by hand.
//!
//! What it reads of `api::bindings` (game/crates/api/src/bindings.rs's contract):
//!
//! - `FUNCTIONS: &[FunctionSpec]`, each `path`, `namespace: Option<Namespace>`, `name`, `permission:
//!   Option<Permission>`, `feature: Option<Feature>`, `contexts: u8` (by `Context::bit`), `cache_frame`, `is_async`,
//!   `callback_arg: Option<usize>`, `subscribes`, `handle: Option<HandleType>`, `result_handle: Option<HandleType>`,
//!   `method: Option<HandleType>` (also a method of that handle type's objects, the handle first), `dispose` (the
//!   method is also that handle's `[Symbol.dispose]`, and for a handle's own method the one that releases it),
//!   `json_args: u32` and `record_args: u32` (bit i: the script's argument i is a structured value, a record), `call`;
//! - `EVENTS: &[EventSpec]`, each `path`, `namespace: Option<Namespace>`, `name`, `permission`, `feature`, `handle`,
//!   `to_mod`, `filter: Option<EventFilter>` (its `record` name and `parse: fn(&Value, &str) -> ApiResult<Value>`,
//!   which checks the filter and makes the record the payload is matched against, field by field of the same name)
//!   and `filter_required`;
//! - `FILTERS: &[FilterSpec]`, each `path`, `namespace: Namespace`, `name`, `permission: Permission`, `feature:
//!   Feature`, `check_draft: fn(&Value, &str) -> ApiResult<Value>` (the draft a filter left, checked as an argument
//!   is), `readonly: &[&str]` and `claim: Option<&str>`;
//! - `MODULES: &[ModuleSpec]`, each `name`, `namespace: Option<Namespace>`, `reserved`, `js: Option<(source, path)>`
//!   (the JavaScript the host ships for it, by its path from the repository's root: `game/modapi/ui/runtime.js`);
//! - `CONSTANTS: &[ConstantSpec]`, each `namespace`, `name`, `value: ConstValue` (`Text(&str)` or `Record(fn(&dyn
//!   ApiServices, &mut CallCx) -> ApiResult<Value>)`);
//! - `Namespace::ALL`, `name()` ("game.flags"), `member()`, `parent()` and `module()`;
//!   `HandleType::ALL` and `HandleType::name()`; `ERROR_BASE` ("ClaysongError") and `error_fields(ErrorClass)`;
//!   `API_VERSION`.

use std::sync::OnceLock;

use api::bindings as b;
use api::bindings::{ApiServices, Feature, Permission};
use api::call::CallCx;
use api::error::{ApiResult, ErrorClass};
use api::value::Value;

/// A generated thunk: the context, the permission, the feature and every argument checked, then the service called.
pub(crate) type Thunk = fn(&dyn ApiServices, &mut CallCx<'_>, &[Value]) -> ApiResult<Value>;

/// A constant's getter: its record, from the services (the C asked the service once, at the runtime's start).
pub(crate) type Thunk0 = fn(&dyn ApiServices, &mut CallCx<'_>) -> ApiResult<Value>;

/// One API function.
#[derive(Clone)]
pub(crate) struct FnDesc {
    pub path: &'static str,
    pub ns: Option<usize>,
    pub name: &'static str,
    pub cache_frame: bool,
    pub is_async: bool,
    pub callback_arg: Option<usize>,
    pub subscribes: bool,
    pub handle: Option<usize>,
    pub result_handle: Option<usize>,
    pub method: Option<usize>,
    pub dispose: bool,
    pub json_args: u32,
    pub record_args: u32,
    pub call: Thunk,
}

/// One namespace: its object, a member of its parent's.
#[derive(Clone)]
pub(crate) struct NsDesc {
    pub name: &'static str,
    pub member: &'static str,
    pub parent: Option<usize>,
    pub module: &'static str,
}

/// One module a script imports.
#[derive(Clone)]
pub(crate) struct ModDesc {
    pub name: &'static str,
    pub ns: Option<usize>,
    pub reserved: bool,
    /// Made by JavaScript the host ships (crate::modules), evaluated at the first import: its source and its path.
    pub js: Option<(&'static str, &'static str)>,
}

/// A filtered event's filter.
#[derive(Clone)]
pub(crate) struct EventFilter {
    pub name: &'static str,
    pub parse: Option<fn(&Value, &str) -> ApiResult<Value>>,
    pub required: bool,
}

/// One event.
#[derive(Clone)]
pub(crate) struct EvDesc {
    pub path: &'static str,
    pub ns: Option<usize>,
    pub name: &'static str,
    pub permission: Option<Permission>,
    pub feature: Option<Feature>,
    pub handle: Option<usize>,
    pub to_mod: bool,
    pub filter: Option<EventFilter>,
    /// `on()` also takes, first, the mod's own setting ids it is told of (`settings.changed`).
    pub filter_ids: bool,
}

/// One filter (a draft of a record handed to each subscriber in turn).
#[derive(Clone)]
pub(crate) struct FiDesc {
    pub ns: usize,
    pub name: &'static str,
    pub permission: Option<Permission>,
    pub feature: Option<Feature>,
    pub check_draft: fn(&Value, &str) -> ApiResult<Value>,
    pub readonly: &'static [&'static str],
    pub claim: Option<&'static str>,
}

/// One handle type.
#[derive(Clone)]
pub(crate) struct HandleDesc {
    pub name: &'static str,
}

/// One constant of a namespace.
#[derive(Clone)]
pub(crate) enum ConstValue {
    Str(&'static str),
    Get(Thunk0),
}

/// One constant.
#[derive(Clone)]
pub(crate) struct ConstDesc {
    pub ns: usize,
    pub name: &'static str,
    pub value: ConstValue,
}

/// The tables.
pub(crate) struct Tables {
    pub fns: Vec<FnDesc>,
    pub ns: Vec<NsDesc>,
    pub modules: Vec<ModDesc>,
    pub events: Vec<EvDesc>,
    pub filters: Vec<FiDesc>,
    pub handles: Vec<HandleDesc>,
    pub consts: Vec<ConstDesc>,
    /// The error classes as the prelude takes them: "ClaysongError|ArgumentError:|PermissionError:permission|...".
    pub error_spec: String,
    /// The API version ("0.1").
    pub version: &'static str,
}

impl Tables {
    /// The module of that specifier.
    pub fn module(&self, name: &str) -> Option<&ModDesc> {
        self.modules.iter().find(|m| m.name == name)
    }

    /// The "module member" text a message names a namespace's member by: "claysong/game flags.get".
    pub fn member_what(&self, ns: Option<usize>, name: &str, suffix: &str) -> String {
        let Some(n) = ns.and_then(|i| self.ns.get(i)) else { return format!("{name}{suffix}") };
        if n.parent.is_some() {
            format!("{} {}.{name}{suffix}", n.module, n.member)
        } else {
            format!("{} {name}{suffix}", n.module)
        }
    }
}

/// The error classes as the prelude takes them.
pub(crate) fn error_spec(base: &str, fields: &dyn Fn(ErrorClass) -> &'static [&'static str]) -> String {
    let mut s = base.to_string();
    for c in ErrorClass::ALL {
        s.push('|');
        s.push_str(c.name());
        s.push(':');
        s.push_str(&fields(c).join(","));
    }
    s
}

fn ns_index(n: b::Namespace) -> usize {
    b::Namespace::ALL.iter().position(|x| *x == n).unwrap_or(0)
}

fn handle_index(h: b::HandleType) -> usize {
    h as usize
}

fn from_bindings() -> Tables {
    let ns: Vec<NsDesc> = b::Namespace::ALL
        .iter()
        .map(|n| NsDesc { name: n.name(), member: n.member(), parent: n.parent().map(ns_index), module: n.module() })
        .collect();
    let fns = b::FUNCTIONS
        .iter()
        .map(|f| FnDesc {
            path: f.path,
            ns: f.namespace.map(ns_index),
            name: f.name,
            cache_frame: f.cache_frame,
            is_async: f.is_async,
            callback_arg: f.callback_arg,
            subscribes: f.subscribes,
            handle: f.handle.map(handle_index),
            result_handle: f.result_handle.map(handle_index),
            method: f.method.map(handle_index),
            dispose: f.dispose,
            json_args: f.json_args,
            record_args: f.record_args,
            call: f.call,
        })
        .collect();
    let modules = b::MODULES
        .iter()
        .map(|m| ModDesc { name: m.name, ns: m.namespace.map(ns_index), reserved: m.reserved, js: m.js })
        .collect();
    let events = b::EVENTS
        .iter()
        .map(|e| EvDesc {
            path: e.path,
            ns: e.namespace.map(ns_index),
            name: e.name,
            permission: e.permission,
            feature: e.feature,
            handle: e.handle.map(handle_index),
            to_mod: e.to_mod,
            filter: e.filter.map(|f| EventFilter { name: f.record, parse: Some(f.parse), required: e.filter_required }),
            filter_ids: e.filter_ids,
        })
        .collect();
    let filters = b::FILTERS
        .iter()
        .map(|f| FiDesc {
            ns: ns_index(f.namespace),
            name: f.name,
            permission: Some(f.permission),
            feature: Some(f.feature),
            check_draft: f.check_draft,
            readonly: f.readonly,
            claim: f.claim,
        })
        .collect();
    let handles = b::HandleType::ALL.iter().map(|h| HandleDesc { name: h.name() }).collect();
    let consts = b::CONSTANTS
        .iter()
        .map(|c| ConstDesc {
            ns: ns_index(c.namespace),
            name: c.name,
            value: match c.value {
                b::ConstValue::Text(s) => ConstValue::Str(s),
                b::ConstValue::Record(g) => ConstValue::Get(g),
            },
        })
        .collect();
    Tables {
        fns,
        ns,
        modules,
        events,
        filters,
        handles,
        consts,
        error_spec: error_spec(b::ERROR_BASE, &|c| b::error_fields(c)),
        version: b::API_VERSION,
    }
}

/// The game's tables, read once.
pub(crate) fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(from_bindings)
}

#[cfg(test)]
pub(crate) mod fake {
    //! Tables made by hand, for the adapter's tests: a few functions over a services stand-in.

    use super::*;

    /// Tables of `fns` in one namespace "t" of a module "claysong/t", and the module "claysong" itself.
    pub(crate) fn tables(fns: Vec<FnDesc>, events: Vec<EvDesc>) -> &'static Tables {
        let ns = vec![
            NsDesc { name: "claysong", member: "claysong", parent: None, module: "claysong" },
            NsDesc { name: "t", member: "t", parent: None, module: "claysong/t" },
        ];
        let modules = vec![
            ModDesc { name: "claysong", ns: Some(0), reserved: false, js: None },
            ModDesc { name: "claysong/t", ns: Some(1), reserved: false, js: None },
            ModDesc { name: "claysong/later", ns: None, reserved: true, js: None },
        ];
        let fields = |c: ErrorClass| -> &'static [&'static str] {
            match c {
                ErrorClass::Permission => &["permission"],
                ErrorClass::UnknownName => &["list", "value"],
                _ => &[],
            }
        };
        Box::leak(Box::new(Tables {
            fns,
            ns,
            modules,
            events,
            filters: Vec::new(),
            handles: vec![HandleDesc { name: "Thing" }],
            consts: vec![ConstDesc { ns: 0, name: "API_VERSION", value: ConstValue::Str("0.1") }],
            error_spec: error_spec("ClaysongError", &fields),
            version: "0.1",
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_error_spec_lists_every_class_with_its_fields() {
        let s = error_spec("ClaysongError", &|c| if c == ErrorClass::Permission { &["permission"] } else { &[] });
        assert!(s.starts_with("ClaysongError|ArgumentError:|ContextError:|PermissionError:permission|"));
        assert!(s.ends_with("|HostError:|SettingsHostError:|ModsHostError:"));
        assert_eq!(s.matches('|').count(), ErrorClass::ALL.len());
    }
}
