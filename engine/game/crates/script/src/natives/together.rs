//! The together source's members whose service side is `api::services::{together, net}`:
//! `load`, `call`, `listen`, `emit`, the registries', and `net*`/`ipc*`. Each reads its arguments as
//! the source passes them and calls the service; an object or a list arrives as a structured value
//! (`Value::Json`), one the adapter refused as `Value::Text` with why (super's argument conversion).

use api::Value;
use api::call::CallCx;
use api::error::ApiResult;
use api::services::Services;

use super::{number_arg, text_arg};

/// Argument `i` as a boolean (anything else is `false`, as the C's `JS_ToBool` of the source's `want`).
fn bool_arg(args: &[Value], i: usize) -> bool {
    matches!(args.get(i), Some(Value::Bool(true)))
}

/// Argument `i` as it is, `null` when it is left out.
fn value_arg(args: &[Value], i: usize) -> &Value {
    args.get(i).unwrap_or(&Value::Null)
}

/// Argument `i` as a whole number (anything else is 0).
fn int_arg(args: &[Value], i: usize) -> i64 {
    match args.get(i) {
        Some(Value::Int(n)) => *n,
        _ => 0,
    }
}

pub(super) fn load(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let id = text_arg(args, 0, "claysong/mods load(): the mod's id")?;
    s.together_load(cx, id)
}

pub(super) fn call(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let id = text_arg(args, 0, "a call to another mod: the mod's id")?;
    let name = text_arg(args, 1, "a call to another mod: the export's name")?;
    s.together_call(cx, id, name, value_arg(args, 2))
}

pub(super) fn listen(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let full = text_arg(args, 0, "claysong/mods event(): the event's name")?;
    s.together_listen(cx, full, bool_arg(args, 1))
}

pub(super) fn emit(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let local = text_arg(args, 0, "claysong/mods emit(): the event's name")?;
    s.together_emit(cx, local, value_arg(args, 1))
}

pub(super) fn reg_add(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let name = text_arg(args, 0, "registry add(): the registry's name")?;
    s.together_reg_add(cx, name, value_arg(args, 1))
}

pub(super) fn reg_remove(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let name = text_arg(args, 0, "registry remove(): the registry's name")?;
    s.together_reg_remove(cx, name, u32::try_from(int_arg(args, 1)).unwrap_or(0))
}

pub(super) fn reg_list(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let name = text_arg(args, 0, "registry list(): the registry's name")?;
    s.together_reg_list(cx, name)
}

pub(super) fn reg_watch(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let name = text_arg(args, 0, "registry changed.on(): the registry's name")?;
    s.together_reg_watch(cx, name, bool_arg(args, 1))
}

pub(super) fn net_connect(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let url = text_arg(args, 0, "claysong/net connect(): the URL")?;
    s.net_connect(cx, url, value_arg(args, 1))
}

pub(super) fn net_fetch(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let url = text_arg(args, 0, "claysong/net fetch(): the URL")?;
    let method = text_arg(args, 1, "claysong/net fetch(): the method")?;
    let timeout = number_arg(args, 4, "claysong/net fetch(): the timeout").unwrap_or(api::services::net::TIMEOUT_S);
    s.net_fetch(cx, url, method, value_arg(args, 2), value_arg(args, 3), timeout)
}

pub(super) fn net_send(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    s.net_send(cx, value_arg(args, 0), value_arg(args, 1))
}

pub(super) fn net_close(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let code = i32::try_from(int_arg(args, 1)).ok().filter(|c| *c != 0).unwrap_or(1000);
    let reason = match args.get(2) {
        Some(Value::String(r)) => r.as_str(),
        _ => "",
    };
    s.net_close(cx, value_arg(args, 0), code, reason)
}

pub(super) fn ipc_connect(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let endpoint = text_arg(args, 0, "claysong/ipc connect(): the endpoint")?;
    s.ipc_connect(cx, endpoint)
}

pub(super) fn ipc_send(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    s.ipc_send(cx, value_arg(args, 0), value_arg(args, 1))
}

pub(super) fn ipc_close(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    s.ipc_close(cx, value_arg(args, 0))
}

pub(super) fn ipc_connected(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    s.ipc_connected(cx, value_arg(args, 0))
}
