//! The bindings made from the schema (`game/modapi/schema/*.toml`) by `build.rs`, through the `schema` crate.
//!
//! Nothing here is written by hand: change the schema, and the next build makes this again. What it holds, which the
//! services, the engines and the native mods build on:
//!
//! - `API_VERSION` and `SCHEMA_SHA256`;
//! - `Permission` (each with `name()`, `by_name()`, `risk()`, `told()`, its `bit()` in a mod's grants, and `ALL`), `Risk`,
//!   `Feature` (`name()`, `by_name()`, `ALL`), `Namespace` (`name()`, `module()`), `HandleType`;
//! - one Rust `enum` per schema `[[enum]]` and one `struct` per `[[record]]`, each [`ToValue`](crate::value::ToValue)
//!   and [`FromValue`](crate::value::FromValue) as the schema says (an enum by its names, a record by its fields,
//!   each checked);
//! - one trait per namespace, `<Namespace>Api` (`GameFlagsApi`), with one method per function taking `&self` (a
//!   service keeps its state behind interior mutability: a callback may call the API while a call is made) and the
//!   call's `&mut CallCx`, its arguments typed
//!   (`string` as `&str`, `int` as `i64`, `number` as `f64`, `bool`, `bytes` as `&[u8]`, `value` as `&Json`, an enum,
//!   a record, a `Handle`, a `CallbackId`, `Option<_>` for an optional one), returning `ApiResult<_>` of the result's
//!   type; an asynchronous function takes the call's [`Promise`](crate::call::Promise) last and returns
//!   `ApiResult<()>`; a trailing options record a script left out is passed as `&R::default()`; an interface's
//!   methods are in `<Interface>Api` traits, its binding first, and a handle type's in `<Handle>Api` traits, the
//!   handle first;
//! - `ApiServices`: one accessor per namespace trait, plus `granted(mod, permission)` and `has(feature)`, which the
//!   service set (`crate::services::Services`) implements;
//! - `FUNCTIONS`: every function's `FunctionSpec`, called as `(spec.call)(&dyn ApiServices, &mut CallCx, &[Value])`
//!   (its path, namespace, permission, contexts, feature, since, whether
//!   its result is kept for the frame, whether it is asynchronous, its callback argument, the handle it is a method of
//!   and the one it returns), with a thunk that checks the context, the permission, the feature and every argument
//!   before it calls the service, exactly as the C's generated thunks did;
//! - `EVENTS` and `FILTERS`: every event's and filter's spec (its path, permission, phase order, scope, payload; an
//!   event's filter with its `parse`, a filter's read-only fields and its `check_draft`);
//! - `CONSTANTS`: each namespace's constants, a text or a record the services give;
//! - `MODULES`: every module a script imports, with the JavaScript Claysong ships for the ones made of it.
//!
//! The error classes ([`ErrorClass`](crate::error::ErrorClass)) and the contexts
//! ([`Context`](crate::call::Context)) are written by hand; the generated code checks at compile time that the
//! schema's lists are the same.
#![allow(missing_docs, clippy::all, clippy::pedantic)]

#[cfg(feature = "runtime")]
include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
// (the manifest's reader alone: `Risk` and `Permission`)
#[cfg(not(feature = "runtime"))]
include!(concat!(env!("OUT_DIR"), "/permissions.rs"));

/// The API's TypeScript declarations, `claysong.d.ts`: made from the schema at each build (`schema::emit::dts`), never
/// checked in; the mod tools write them into a mod's `types/`.
#[cfg(feature = "runtime")]
pub const DTS: &str = include_str!(concat!(env!("OUT_DIR"), "/claysong.d.ts"));
