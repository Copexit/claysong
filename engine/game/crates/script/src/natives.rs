//! The native parts of the JavaScript Claysong ships (`claysong/ui`'s, the together source's, `claysong/behaviour`'s):
//! the members of the `native` object each source is called with.
//!
//! The services' members are a table of [`NativeSpec`]s, each a function over the game's set of services
//! (`api::services::Services`, reached only on the main thread: in a worker's runtime they refuse), its arguments
//! converted as any API call's, and an object or a list as a structured value (JSON). [`NATIVES`] is the game's table,
//! the members whose service side the API has:
//!
//! - the together source's `running(id)`, `claimant(claim)` and `claims()`;
//! - its `load(id)`, `call(id, name, args)`, `listen(name, on)`, `emit(local, data)`, `regAdd`, `regRemove`, `regList`
//!   and `regWatch` (`api::services::together`: exports, events and registries between mods);
//! - its `netConnect`, `netFetch`, `netSend`, `netClose`, `ipcConnect`, `ipcSend`, `ipcClose` and `ipcConnected`
//!   (`api::services::net`, over the host's network engine);
//! - the UI's `project(x, y, z)` (`state.read`), and `hideGameHud()` (`camera.write`), whose result is a function that
//!   shows the HUD again once (through `showGameHud`);
//! - the UI's `commit(ops)`, `onEvents(fn)` and `requestFlush(fn)` (`api::services::ui`): a UI member's array or object
//!   argument crosses as its JSON text (`JSON.stringify`), and a function argument of any member is a callback slot
//!   kept past the call only when its service keeps it;
//! - `claysong/ui`'s (UI's channel: `api::services::ui`): `commit(ops)`, `onEvents(fn)` and
//!   `requestFlush(fn)` as the UI's, and `measure(text, style, def)`, a text's size as UI lays it out; with the UI's
//!   `project`, `hideGameHud` and `showGameHud`;
//! - the together source's `inspect()`, `logs(id)`, `restart(id)`, `setEnabled(id, on)` and `reload(id)`
//!   (`api::services::inspect`, a system mod's alone).
//!
//! A member that answers with a promise (`load`, `call`, `netConnect`, `netFetch`) makes it through its call host, and
//! the together step settles it; such a member `rejects`: an error it returns is its promise rejected, never a throw, so
//! a `mod:` import's function always answers a promise.
//!
//! The engine defines its own: the together source's `context`, `self`, `onDeliver` (how the host delivers what
//! arrives), `checkPermission`, `caller` and `callerHas` (the mod whose call of an export runs now, and what it holds),
//! `netLimits`, `ipcLimits` and `ipcPid` (any context: a worker's source reads them), and the workers' members
//! (crate::worker); the UI's `settings` (`claysong/settings`' `get`, `set` and `onChange` over its `changed` event) and
//! `actorRef` (an actor's handle object as `[id, generation]`), both the next group's too, whose `next` is `true`.
//!
//! Every member the sources name is given: the UI's, the together source's (exports, events and registries between
//! mods, the network and IPC) and the inspector's.

mod together;

use api::call::{CallCx, ModId};
use api::error::{ApiError, ApiResult};
use api::services::Services;
use api::{Context as Place, ErrorClass, Value};

use crate::bind::{self, values};
use crate::qjs::Thrown;
use crate::qjs::sys::JS_PROP_ENUMERABLE;
use crate::qjs::{JsResult, Val};
use crate::runtime::ModState;

/// Which source's `native` a member is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeGroup {
    /// `claysong/ui` and its jsx-runtime (`game/modapi/ui/runtime.js`): UI's channel.
    Ui,
    /// `claysong/mods`, `/net`, `/ipc`, `/worker` (`game/modapi/together/runtime.js`).
    Together,
    /// `claysong/behaviour` (`game/modapi/behaviour/runtime.js`).
    Behaviour,
}

impl NativeGroup {
    fn name(self) -> &'static str {
        match self {
            NativeGroup::Ui => "ui",
            NativeGroup::Together => "together",
            NativeGroup::Behaviour => "behaviour",
        }
    }
}

/// One native member a service gives.
#[derive(Clone, Copy)]
pub struct NativeSpec {
    /// The source it is for.
    pub group: NativeGroup,
    /// Its name on `native` ("commit").
    pub name: &'static str,
    /// Its `length`.
    pub length: i32,
    /// The call, over the game's services: its arguments converted as an API call's (plain values: no structured or
    /// record argument), its result made the script's.
    pub call: fn(&Services, &mut CallCx<'_>, &[Value]) -> ApiResult<Value>,
    /// When set, the call's result is not given to the script: a function is, which calls that native member of
    /// the same group once with the result (`hideGameHud` gives the function that shows the HUD again).
    pub undo: Option<&'static str>,
    /// An error the call returns is a promise rejected with it in the caller's runtime (its reactions this callback's
    /// jobs), not a throw: the members that answer with a promise.
    pub rejects: bool,
}

/// A member of the together group (`length`, the service's call), `rejects` as said.
const fn tg(name: &'static str, length: i32, rejects: bool, call: NativeFn) -> NativeSpec {
    NativeSpec { group: NativeGroup::Together, name, length, call, undo: None, rejects }
}

/// A native member's call over the services.
type NativeFn = fn(&Services, &mut CallCx<'_>, &[Value]) -> ApiResult<Value>;

/// A member of the UI group that answers at once.
const fn ui(group: NativeGroup, name: &'static str, length: i32, call: NativeFn) -> NativeSpec {
    NativeSpec { group, name, length, call, undo: None, rejects: false }
}

/// The game's native members: the ones whose service side the API has (the module's documentation lists the rest).
pub static NATIVES: &[NativeSpec] = &[
    tg("running", 1, false, running),
    tg("claimant", 1, false, claimant),
    tg("claims", 0, false, claims),
    tg("load", 1, true, together::load),
    tg("call", 3, true, together::call),
    tg("listen", 2, false, together::listen),
    tg("emit", 2, false, together::emit),
    tg("regAdd", 2, false, together::reg_add),
    tg("regRemove", 2, false, together::reg_remove),
    tg("regList", 1, false, together::reg_list),
    tg("regWatch", 2, false, together::reg_watch),
    tg("netConnect", 2, true, together::net_connect),
    tg("netFetch", 5, true, together::net_fetch),
    tg("netSend", 2, false, together::net_send),
    tg("netClose", 3, false, together::net_close),
    tg("ipcConnect", 1, false, together::ipc_connect),
    tg("ipcSend", 2, false, together::ipc_send),
    tg("ipcClose", 1, false, together::ipc_close),
    tg("ipcConnected", 1, false, together::ipc_connected),
    NativeSpec {
        group: NativeGroup::Behaviour,
        name: "attached",
        length: 0,
        call: attached,
        undo: None,
        rejects: false,
    },
    // (claysong/ui's channel: api::services::ui, UI)
    ui(NativeGroup::Ui, "commit", 2, ui_commit),
    ui(NativeGroup::Ui, "onEvents", 1, ui_on_events),
    ui(NativeGroup::Ui, "requestFlush", 1, ui_request_flush),
    ui(NativeGroup::Ui, "measure", 3, ui_measure),
    ui(NativeGroup::Ui, "project", 3, project),
    NativeSpec {
        group: NativeGroup::Ui,
        name: "hideGameHud",
        length: 0,
        call: hide_game_hud,
        undo: Some("showGameHud"),
        rejects: false,
    },
    ui(NativeGroup::Ui, "showGameHud", 1, show_game_hud),
    ui(NativeGroup::Ui, "sliceFibers", 0, slice_fibers),
    ui(NativeGroup::Ui, "frameCpuMs", 0, frame_cpu_ms),
    // (the inspector and the loader's switches, a system mod's: api::services::inspect)
    tg("inspect", 0, false, inspect),
    tg("logs", 1, false, logs),
    tg("restart", 1, false, restart),
    tg("setEnabled", 2, false, set_enabled),
    tg("reload", 1, false, reload),
];

/// Components a flush renders at most under the fake host (`mod test`), 0 in the game: there a flush renders for 2 ms of
/// the wall clock, which a busy PC (a CI runner) stretches, so a test's page would take more frames; a count makes the
/// test's frames the same on every PC.
pub const FAKE_SLICE_FIBERS: i64 = 24;

/// UI's `sliceFibers()`: [`FAKE_SLICE_FIBERS`] under the fake host, 0 (the wall clock's slice) in the game.
#[allow(clippy::unnecessary_wraps, reason = "a native member's call")]
fn slice_fibers(_s: &Services, _cx: &mut CallCx<'_>, _args: &[Value]) -> ApiResult<Value> {
    Ok(Value::Int(if host_sys::FAKE { FAKE_SLICE_FIBERS } else { 0 }))
}

/// UI's `frameCpuMs()`: the CPU (ms, fractional) the mod's script has run this frame so far, this call's included, or
/// `null` where nothing counts it: the reconciler ends its render slice by it, as the frame's warning counts.
#[allow(clippy::unnecessary_wraps, reason = "a native member's call")]
fn frame_cpu_ms(_s: &Services, cx: &mut CallCx<'_>, _args: &[Value]) -> ApiResult<Value> {
    #[allow(clippy::cast_precision_loss, reason = "a frame's ns, far under 2^52")]
    Ok(cx.host.frame_cpu_ns().map_or(Value::Null, |ns| Value::Number(ns as f64 / 1e6)))
}

/// UI's `commit(ops)`: a batch of the next channel (its JSON text) checked whole; `false` refused (a fault).
fn ui_commit(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let text = text_arg(args, 0, "claysong/ui commit: ops are an array of ops; the argument")?;
    // (the batch's numbers: its canvases' typed arrays in one Float32Array, its draw ops' bulk commands')
    let blob: &[u8] = match args.get(1) {
        Some(Value::Bytes(b)) => b,
        _ => &[],
    };
    s.ui_commit(cx, text, blob).map(Value::Bool)
}

/// UI's `onEvents(fn)` (or null).
fn ui_on_events(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let f = match args.first() {
        Some(Value::Callback(cb)) => Some(*cb),
        Some(Value::Null) => None,
        _ => return Err(ApiError::argument("claysong/ui onEvents: a function (or null)")),
    };
    s.ui_on_events(cx, f).map(|()| Value::Null)
}

/// UI's `requestFlush(fn)`.
fn ui_request_flush(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let Some(Value::Callback(cb)) = args.first() else {
        return Err(ApiError::argument("claysong/ui requestFlush: a function"));
    };
    s.ui_request_flush(cx, *cb).map(|()| Value::Null)
}

/// UI's `measure(text, style, def)`: `{ width, height }` of a text as UI lays it out (virtual px), in the mod's style
/// `style` (an id, or null: the default text). `def`, the style's definition as JSON text, is the reconciler's for a
/// style no batch has sent yet: the service measures with it when it has no style of that id.
fn ui_measure(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let text = text_arg(args, 0, "claysong/ui measure: the text")?;
    let style = match args.get(1) {
        None | Some(Value::Null) => None,
        Some(Value::Int(n)) if *n >= 1 => u32::try_from(*n).ok(),
        _ => return Err(ApiError::argument("claysong/ui measure: a style is an id of styles() (or null)")),
    };
    let def = match args.get(2) {
        Some(Value::String(t)) if style.is_some() => Some(t.as_str()),
        _ => None,
    };
    let (width, height) = s.ui_measure(cx, text, style, def)?;
    Ok(Value::Record(vec![("width".into(), Value::Number(width)), ("height".into(), Value::Number(height))]))
}

/// `inspect()`: every mod the loader has a row of, with its numbers (one frozen value a frame).
fn inspect(s: &Services, cx: &mut CallCx<'_>, _args: &[Value]) -> ApiResult<Value> {
    s.inspect_value(cx)
}

/// `logs(id)`: a mod's last lines.
fn logs(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    s.inspect_logs(cx, args)
}

/// `restart(id)`: a stopped or failed mod started again.
fn restart(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    s.inspect_restart(cx, args)
}

/// `setEnabled(id, on)`: a mod's switch, as the Mods tab's.
fn set_enabled(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    s.inspect_set_enabled(cx, args)
}

/// `reload(id)`: a folder script mod reloaded from its files.
fn reload(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    s.inspect_reload(cx, args)
}

/// `attached()`: the `[type, component]` pairs of the mod's content declarations (content.actor's `scripts`).
fn attached(s: &Services, cx: &mut CallCx<'_>, _args: &[Value]) -> ApiResult<Value> {
    let pairs = s.content_scripts(cx.mod_id);
    Ok(Value::List(pairs.into_iter().map(|(t, c)| Value::List(vec![Value::String(t), Value::String(c)])).collect()))
}

// ---- the services' members

/// Argument `i` as text.
fn text_arg<'a>(args: &'a [Value], i: usize, what: &str) -> ApiResult<&'a str> {
    match args.get(i) {
        Some(Value::String(s) | Value::Text(s)) => Ok(s.as_str()),
        _ => Err(ApiError::argument(format!("{what} is text"))),
    }
}

/// Argument `i` as a finite number.
#[allow(clippy::cast_precision_loss)]
fn number_arg(args: &[Value], i: usize, what: &str) -> ApiResult<f64> {
    match args.get(i) {
        Some(Value::Int(n)) => Ok(*n as f64),
        Some(Value::Number(x)) if x.is_finite() => Ok(*x),
        _ => Err(ApiError::argument(format!("{what} is a finite number"))),
    }
}

fn require(s: &Services, cx: &CallCx<'_>, permission: &str) -> ApiResult<()> {
    if s.holds(cx.mod_id, permission) { Ok(()) } else { Err(ApiError::permission(permission)) }
}

/// `running(id)`: whether that mod runs now.
fn running(s: &Services, _cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let id = text_arg(args, 0, "the mod's id")?;
    Ok(Value::Bool(s.runs(&ModId::new(id))))
}

/// `claimant(claim)`: the mod that holds it, else one that declares it, else null.
fn claimant(s: &Services, _cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let claim = text_arg(args, 0, "the claim")?;
    let c = s.claims.borrow();
    // (no mod's id is empty: the declarer is looked for among every mod)
    let who = c.holder(claim).or_else(|| c.declarer(claim, ""));
    Ok(who.map_or(Value::Null, |w| Value::String(w.to_owned())))
}

/// `claims()`: the claims the mod's manifest declares.
fn claims(s: &Services, cx: &mut CallCx<'_>, _args: &[Value]) -> ApiResult<Value> {
    let declared = s.manifest(cx.mod_id.as_str()).map(|m| m.claims.iter().cloned().map(Value::String).collect());
    Ok(Value::List(declared.unwrap_or_default()))
}

/// `project(x, y, z)`: where a point of the world is on the screen this frame (`{ x, y, visible, behind }` in the
/// 1920x1080 virtual space), or null while there is no gameplay view.
fn project(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    require(s, cx, "state.read")?;
    let p = [number_arg(args, 0, "x")?, number_arg(args, 1, "y")?, number_arg(args, 2, "z")?];
    Ok(s.project(p).map_or(Value::Null, |p| {
        Value::Record(vec![
            ("x".into(), Value::Number(p.x)),
            ("y".into(), Value::Number(p.y)),
            ("visible".into(), Value::Bool(p.on_screen)),
            ("behind".into(), Value::Bool(!p.in_front)),
        ])
    }))
}

/// `hideGameHud()`: the game's HUD hidden while the mod holds the hide (counted with every mod's): its handle, which
/// the engine keeps for `showGameHud`.
fn hide_game_hud(s: &Services, cx: &mut CallCx<'_>, _args: &[Value]) -> ApiResult<Value> {
    require(s, cx, "camera.write")?;
    if !s.hud_hidable() {
        return Err(ApiError::not_available("ui.hideGameHud"));
    }
    s.hud_hide(cx.main()?, cx.mod_id).map(Value::Handle)
}

/// `showGameHud(hide)`: a hide given back (a stale one does nothing).
fn show_game_hud(s: &Services, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
    let Some(Value::Handle(h)) = args.first() else { return Err(ApiError::argument("the hide is a handle")) };
    s.hud_show(cx.main()?, cx.mod_id, *h);
    Ok(Value::Null)
}

// ---- the calls

/// A list's trailing `undefined`s left out (an optional parameter not given: a call's arguments). A list longer than
/// a value's bytes is taken as it is: it is no value, and the conversion refuses it at once, where walking back from
/// a `length` of 2^32 - 1 would freeze the game (native code the interrupt never sees).
fn trimmed(m: &ModState, v: &Val) -> JsResult<Val> {
    let cx = &m.cx;
    let n = cx.length(v)?;
    if n > i64::try_from(api::value::VALUE_BYTES).unwrap_or(i64::MAX) {
        return Ok(v.clone());
    }
    let mut keep = n;
    while keep > 0 && cx.is_undefined(&cx.get_index(v, keep - 1)?) {
        keep -= 1;
    }
    if keep == n {
        return Ok(v.clone());
    }
    let a = cx.new_array()?;
    for i in 0..keep {
        cx.set_index(&a, u32::try_from(i).unwrap_or(u32::MAX), cx.get_index(v, i)?)?;
    }
    Ok(a)
}

/// One argument of a native member: an object or a list as a structured value (a list's trailing `undefined`s left
/// out), `undefined` as null, a function refused; anything else as an API call's plain argument. A value refused is
/// `Value::Text` with why, which the member's service refuses in its own words.
fn native_arg(m: &ModState, v: &Val) -> JsResult<Value> {
    let cx = &m.cx;
    if cx.is_undefined(v) {
        return Ok(Value::Null);
    }
    if cx.is_function(v) {
        return Ok(Value::Text("is a function: only values cross between mods".into()));
    }
    let plain = cx.is_object(v) && cx.handle_of(v).is_none() && !cx.is_typed_array(v) && !cx.is_array_buffer(v);
    if plain {
        let v = if cx.is_array(v) { trimmed(m, v)? } else { v.clone() };
        return Ok(match values::json_of(m, &v, "the value", 0)? {
            Ok(text) => match api::Json::parse(&text) {
                Ok(j) => Value::Json(j),
                Err(e) => Value::Text(e.message),
            },
            Err(why) => Value::Text(why),
        });
    }
    match values::to_value(m, v)? {
        values::Arg::Ok(v) => Ok(v),
        values::Arg::Refused(why) => Ok(Value::Text(why)),
    }
}

fn call_native(m: &ModState, spec: &NativeSpec, args: &[Val]) -> JsResult<Val> {
    let what = format!("claysong/{} {}()", spec.group.name(), spec.name);
    let cx = &m.cx;
    let mut vals = Vec::with_capacity(args.len());
    // (a function argument is a callback slot for the call: kept past it only when the service keeps it)
    let mut made: Vec<u32> = Vec::new();
    let refused = |m: &ModState, made: &[u32], why: &str| {
        for &c in made {
            bind::slot_free(m, c);
        }
        bind::throw_error(m, ErrorClass::Argument, &format!("{what}: an argument {why}"), &[])
    };
    for a in args {
        if cx.is_function(a) {
            let (id, _) = bind::sub_take(m, bind::plain_sub(bind::SubKind::Callback, a), &what)?;
            made.push(id);
            vals.push(Value::Callback(api::CallbackId(id)));
            continue;
        }
        // (the UI's arrays and objects cross as their JSON text, as the C's commit made them: JSON.stringify, the
        // script's getters run once inside its call, up to the batch's 1 MiB, read by the game's strict reader)
        if spec.group == NativeGroup::Ui
            && cx.is_object(a)
            && cx.handle_of(a).is_none()
            && !cx.is_typed_array(a)
            && !cx.is_array_buffer(a)
        {
            let t = cx.stringify(a)?;
            match cx.is_string(&t).then(|| cx.to_text(&t)).transpose()? {
                Some(Ok(text)) => vals.push(Value::String(text)),
                _ => return Err(refused(m, &made, "is no JSON data (a function, a symbol or a lone surrogate)")),
            }
            continue;
        }
        vals.push(native_arg(m, a)?);
    }
    call_spec(m, spec, &what, &vals, &made)
}

/// A member's error as the script's: the together source's members say it in their own words (the C's), the others
/// as an API call's.
fn error_of(m: &ModState, spec: &NativeSpec, what: &str, e: &ApiError) -> Thrown {
    if spec.group == NativeGroup::Together {
        bind::throw_error(m, e.class, &e.message, &e.fields)
    } else {
        bind::throw_api(m, what, e)
    }
}

/// A member called with values: its result made the script's (its promise, for a member that made one; or, for one
/// with an `undo`, the function that undoes it).
fn call_spec(m: &ModState, spec: &NativeSpec, what: &str, vals: &[Value], made: &[u32]) -> JsResult<Val> {
    let cx = &m.cx;
    let out = bind::native_call(m, |svc, c| (spec.call)(svc, c, vals));
    for &c in made {
        if !out.kept.contains(&c) || out.result.is_err() {
            bind::slot_free(m, c); // (let go: the call is over)
        }
    }
    let v = match out.result {
        Err(e) => {
            if let Some((_, id)) = out.promise {
                bind::promise_drop(m, id); // (never handed out)
            }
            if spec.rejects {
                return bind::rejected(m, &e);
            }
            return Err(error_of(m, spec, what, &e));
        }
        Ok(v) => v,
    };
    if let Some((p, _)) = out.promise {
        return Ok(p);
    }
    if let Some(why) = out.refused {
        let e = ApiError::limit(format!("{what}: {why}"));
        return if spec.rejects { bind::rejected(m, &e) } else { Err(error_of(m, spec, what, &e)) };
    }
    // (a result its service numbered: the same frozen value for the rest of the frame, as inspect()'s)
    if out.key != 0 {
        return bind::keyed_result(m, out.key, m.shared.frame.get(), &v);
    }
    let Some(undo) = spec.undo else { return values::to_js(m, &v, false) };
    let Some(back) = m.shared.natives.iter().find(|n| n.group == spec.group && n.name == undo).copied() else {
        return values::to_js(m, &v, false);
    };
    let w = m.weak();
    let done = std::cell::Cell::new(false);
    let back_what = format!("claysong/{} {}()", back.group.name(), back.name);
    // (the result is kept as it is, never made the script's: it goes back to the service unchanged)
    cx.new_function(undo, 0, move |cx, _this, _args| {
        if done.replace(true) {
            return Ok(cx.undefined()); // (a second time does nothing)
        }
        let Some(m) = w.upgrade() else { return Ok(cx.undefined()) };
        call_spec(&m, &back, &back_what, std::slice::from_ref(&v), &[])?;
        Ok(cx.undefined())
    })
}

/// The function a `mod:<id>` import gives for export `name`: a call of it over `call`'s path, always a promise.
pub(crate) fn import_function(m: &ModState, id: &str, name: &str) -> JsResult<Val> {
    let w = m.weak();
    let (id, export) = (id.to_owned(), name.to_owned());
    let natives = m.shared.natives;
    m.cx.new_function(name, 0, move |cx, _this, args| {
        let Some(m) = w.upgrade() else { return Err(cx.throw_internal("the mod is gone")) };
        let Some(spec) = natives.iter().find(|n| n.group == NativeGroup::Together && n.name == "call") else {
            return Err(bind::throw_error(
                &m,
                ErrorClass::Host,
                "a call to another mod: no call member (a bug in Claysong)",
                &[],
            ));
        };
        if args.len() > api::services::together::ARGS {
            let e = ApiError::argument(format!(
                "a call to {id}'s {export}: at most {} arguments",
                api::services::together::ARGS
            ));
            return bind::rejected(&m, &e);
        }
        let list = cx.new_array()?;
        for (i, a) in args.iter().enumerate() {
            cx.set_index(&list, u32::try_from(i).unwrap_or(u32::MAX), a.clone())?;
        }
        let vals = [Value::String(id.clone()), Value::String(export.clone()), native_arg(&m, &list)?];
        call_spec(&m, spec, "a call to another mod", &vals, &[])
    })
}

/// The UI's `native.settings`: `claysong/settings`' `get` and `set`, and `onChange(fn)` over its `changed` event.
fn define_settings(m: &ModState, native: &Val) -> JsResult<()> {
    let cx = &m.cx;
    let Some(ns) = bind::module_object(m, "claysong/settings") else { return Ok(()) };
    let null = cx.null();
    let s = cx.new_object_proto(&null)?;
    // (the closure keeps no value of the context: it finds the event again on the namespace at each call)
    let w = m.weak();
    let on_change = cx.new_function("onChange", 1, move |cx, _this, args| {
        let Some(m) = w.upgrade() else { return Ok(cx.undefined()) };
        let Some(ns) = bind::module_object(&m, "claysong/settings") else { return Ok(cx.undefined()) };
        let ev = cx.get(&ns, "changed")?;
        let on = cx.get(&ev, "on")?;
        cx.call(&on, &ev, &args[..args.len().min(1)])
    })?;
    cx.define(&s, "onChange", on_change, JS_PROP_ENUMERABLE)?;
    // (`<SettingRow id>`'s description of a declared setting: what its row shows and takes, as JSON text)
    let w = m.weak();
    let spec = cx.new_function("spec", 1, move |cx, _this, args| {
        let Some(m) = w.upgrade() else { return cx.string("null") };
        let id = match args.first().filter(|a| cx.is_string(a)) {
            Some(a) => cx.to_text(a)?.ok(),
            None => None,
        };
        let json = id
            .and_then(|id| {
                m.shared
                    .full
                    .with(|s| s.and_then(|s| s.manifest(m.id.as_str())).and_then(|man| setting_spec_json(&man, &id)))
            })
            .unwrap_or_else(|| "null".to_owned());
        cx.string(&json)
    })?;
    cx.define(&s, "spec", spec, JS_PROP_ENUMERABLE)?;
    cx.define(&s, "get", cx.get(&ns, "get")?, JS_PROP_ENUMERABLE)?;
    cx.define(&s, "set", cx.get(&ns, "set")?, JS_PROP_ENUMERABLE)?;
    cx.freeze(&s)?;
    cx.define(native, "settings", s, JS_PROP_ENUMERABLE)
}

/// A declared setting of the manifest as `<SettingRow>` reads it (`native.settings.spec`): `{id, type, label, help,
/// options, min, max, step, unit, maxLength, secret, restart}` as JSON (a field the type has not is null); `None` for an
/// id the manifest does not declare (or a native mod's button, which has no row).
#[must_use]
pub fn setting_spec_json(man: &api::manifest::ModManifest, id: &str) -> Option<String> {
    use api::manifest::SettingType as T;
    use serde_json::{Value as J, json};
    let s = man.settings.iter().find(|s| s.id == id)?;
    let (kind, options, min, max, step, unit, max_length) = match &s.kind {
        T::Toggle => ("toggle", J::Null, None, None, None, None, None),
        T::Choice { options } => ("choice", json!(options), None, None, None, None, None),
        T::Slider { min, max, step, unit } => {
            ("slider", J::Null, Some(*min), Some(*max), Some(*step), unit.clone(), None)
        }
        T::Number { min, max, step, unit } => ("number", J::Null, *min, *max, Some(*step), unit.clone(), None),
        T::Text { max_length, .. } => ("text", J::Null, None, None, None, None, Some(*max_length)),
        T::Keybind => ("keybind", J::Null, None, None, None, None, None),
        T::Color => ("color", J::Null, None, None, None, None, None),
        T::Button | T::Binding { .. } => return None,
    };
    Some(
        json!({
            "id": s.id, "type": kind, "label": s.label, "help": s.help, "options": options, "min": min, "max": max,
            "step": step, "unit": unit, "maxLength": max_length, "secret": s.secret(), "restart": s.restart,
        })
        .to_string(),
    )
}

/// The UI's `native.actorRef(v)`: an actor's handle object as `[id, generation]` (what a `<World at={actor}>` follows),
/// null for anything else.
fn define_actor_ref(m: &ModState, native: &Val) -> JsResult<()> {
    let actor = m.shared.tables.handles.iter().position(|h| h.name == "Actor");
    let f = m.cx.new_function("actorRef", 1, move |cx, _this, args| {
        let h = args.first().filter(|v| cx.is_object(v)).and_then(|v| cx.handle_of(v));
        match (h, actor) {
            (Some(h), Some(actor)) if h.ty as usize == actor => {
                let a = cx.new_array()?;
                cx.set_index(&a, 0, cx.int64(i64::from(h.id)))?;
                cx.set_index(&a, 1, cx.int64(i64::from(h.generation)))?;
                Ok(a)
            }
            _ => Ok(cx.null()),
        }
    })?;
    cx_define(m, native, "actorRef", f)
}

fn cx_define(m: &ModState, native: &Val, name: &str, v: Val) -> JsResult<()> {
    m.cx.define(native, name, v, JS_PROP_ENUMERABLE)
}

/// What `claysong/mods guard()` is told of a permission's name: nothing for a permission of this API (or a `net:`
/// origin's), why not for anything else.
fn permission_refused(name: Option<&str>) -> Option<String> {
    match name {
        Some(n) if api::manifest::permission::known(n) => None,
        Some(n) => Some(format!("claysong/mods guard(): \"{n}\" is no permission of this API")),
        None => Some("claysong/mods guard(): its first argument is a permission's name".into()),
    }
}

/// The together source's engine members: `self`, `checkPermission`, `caller` and `callerHas` (module documentation).
fn define_together_own(m: &ModState, native: &Val) -> JsResult<()> {
    let cx = &m.cx;
    cx_define(m, native, "self", cx.string(m.id.as_str())?)?;
    let w = m.weak();
    let check = cx.new_function("checkPermission", 1, move |cx, _this, args| {
        let name = match args.first().filter(|a| cx.is_string(a)) {
            Some(a) => cx.to_text(a)?.ok(),
            None => None,
        };
        match (permission_refused(name.as_deref()), w.upgrade()) {
            (Some(why), Some(m)) => Err(bind::throw_error(&m, ErrorClass::Argument, &why, &[])),
            _ => Ok(cx.undefined()),
        }
    })?;
    cx_define(m, native, "checkPermission", check)?;
    // (the mod whose call of an export runs now, for its synchronous part; null outside one)
    let w = m.weak();
    let caller = cx.new_function("caller", 0, move |cx, _this, _args| {
        match w.upgrade().and_then(|m| m.caller.borrow().clone()) {
            Some(id) => cx.string(id.as_str()),
            None => Ok(cx.null()),
        }
    })?;
    cx_define(m, native, "caller", caller)?;
    let w = m.weak();
    let caller_has = cx.new_function("callerHas", 1, move |cx, _this, args| {
        let Some(m) = w.upgrade() else { return Ok(cx.bool(false)) };
        let Some(caller) = m.caller.borrow().clone() else { return Ok(cx.bool(false)) };
        let perm = match args.first().filter(|a| cx.is_string(a)) {
            Some(a) => cx.to_text(a)?.ok(),
            None => None,
        };
        let holds = perm.is_some_and(|p| m.shared.full.with(|s| s.is_some_and(|s| s.holds_by_name(&caller, &p))));
        Ok(cx.bool(holds))
    })?;
    cx_define(m, native, "callerHas", caller_has)?;
    // (any context: a worker's claysong/net and claysong/ipc objects read them when they are made)
    for (name, v) in
        [("netLimits", Services::net_limits()), ("ipcLimits", Services::ipc_limits()), ("ipcPid", Services::ipc_pid())]
    {
        let w = m.weak();
        let f = cx.new_function(name, 0, move |cx, _this, _args| match w.upgrade() {
            Some(m) => values::to_js(&m, &v, false),
            None => Ok(cx.undefined()),
        })?;
        cx_define(m, native, name, f)?;
    }
    Ok(())
}

/// The together source's `context`, `onDeliver` and its other engine members, and the workers'.
fn define_together(m: &ModState, native: &Val) -> JsResult<()> {
    let cx = &m.cx;
    let context = match m.place {
        Place::Mod => "mod",
        Place::Worker => "worker",
        Place::Content => "content",
    };
    cx.define(native, "context", cx.string(context)?, JS_PROP_ENUMERABLE)?;
    let w = m.weak();
    let on_deliver = cx.new_function("onDeliver", 1, move |cx, _this, args| {
        if let (Some(m), Some(f)) = (w.upgrade(), args.first())
            && cx.is_function(f)
        {
            m.bind.borrow_mut().deliver = Some(f.clone());
        }
        Ok(cx.undefined())
    })?;
    cx.define(native, "onDeliver", on_deliver, JS_PROP_ENUMERABLE)?;
    define_together_own(m, native)?;
    crate::worker::define(m, native)
}

/// Every native member of `group` ("ui", "together", "behaviour") defined on `native`.
pub(crate) fn define(m: &ModState, group: &str, native: &Val) -> JsResult<()> {
    let g = group_named(group);
    match g {
        NativeGroup::Ui => {
            define_settings(m, native)?;
            define_actor_ref(m, native)?;
        }
        NativeGroup::Together => define_together(m, native)?,
        NativeGroup::Behaviour => {}
    }
    for (i, spec) in m.shared.natives.iter().enumerate().filter(|(_, n)| n.group == g) {
        let w = m.weak();
        let natives = m.shared.natives;
        let f = m.cx.new_function(spec.name, spec.length, move |cx, _this, args| match w.upgrade() {
            Some(m) => call_native(&m, &natives[i], args),
            None => Err(cx.throw_internal("the mod is gone")),
        })?;
        bind::define_native(m, native, spec.name, f)?;
    }
    Ok(())
}

/// A group by the name `modules::js_module` gives it.
fn group_named(group: &str) -> NativeGroup {
    match group {
        "ui" => NativeGroup::Ui,
        "behaviour" => NativeGroup::Behaviour,
        _ => NativeGroup::Together,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each group's name is the one `define` is given back, and the UI group has UI's channel members.
    #[test]
    fn the_ui_has_its_channel_members() {
        for g in [NativeGroup::Ui, NativeGroup::Together, NativeGroup::Behaviour] {
            assert_eq!(group_named(g.name()), g);
        }
        let of = |g: NativeGroup| -> Vec<&str> { NATIVES.iter().filter(|n| n.group == g).map(|n| n.name).collect() };
        let ui = of(NativeGroup::Ui);
        for name in ["commit", "onEvents", "requestFlush", "measure", "project", "hideGameHud", "showGameHud"] {
            assert!(ui.contains(&name), "{name}");
        }
    }

    /// `<SettingRow>`'s description of each declared type, with the fields its type has; nothing for an id the
    /// manifest does not declare.
    #[test]
    fn a_settings_spec_is_its_rows_description() {
        let text = r##"{"id": "a/rows", "name": "Rows", "version": "1.0.0", "api": "0.1", "runtime": "js",
            "entry": "main.js", "game": {"builds": ["*"]}, "settings": [
            {"id": "loud", "type": "toggle", "label": "Loud"},
            {"id": "corner", "type": "choice", "label": "Corner", "options": ["Left", "Right"]},
            {"id": "scale", "type": "slider", "label": "Size", "min": 50, "max": 200, "step": 10, "unit": "%"},
            {"id": "token", "type": "text", "label": "Token", "secret": true, "maxLength": 32, "restart": true},
            {"id": "open", "type": "keybind", "label": "Open"}]}"##;
        let man = api::manifest::parse(text.as_bytes(), api::manifest::Reader::Player).expect("a manifest");
        let spec = |id: &str| -> serde_json::Value {
            serde_json::from_str(&setting_spec_json(&man, id).expect("declared")).expect("JSON")
        };
        let loud = spec("loud");
        assert_eq!((loud["type"].as_str(), loud["label"].as_str()), (Some("toggle"), Some("Loud")));
        assert!(loud["options"].is_null() && loud["min"].is_null() && loud["help"].is_null());
        assert_eq!(spec("corner")["options"], serde_json::json!(["Left", "Right"]));
        let scale = spec("scale");
        assert_eq!(
            (scale["min"].as_f64(), scale["max"].as_f64(), scale["step"].as_f64()),
            (Some(50.0), Some(200.0), Some(10.0))
        );
        assert_eq!(scale["unit"].as_str(), Some("%"));
        let token = spec("token");
        assert_eq!(
            (token["secret"].as_bool(), token["restart"].as_bool(), token["maxLength"].as_u64()),
            (Some(true), Some(true), Some(32))
        );
        assert_eq!(spec("open")["type"].as_str(), Some("keybind"));
        assert!(setting_spec_json(&man, "nothing").is_none());
    }

    #[test]
    fn the_games_members_are_named_once_and_their_undo_is_there() {
        for (i, n) in NATIVES.iter().enumerate() {
            assert!(!NATIVES[..i].iter().any(|o| o.group == n.group && o.name == n.name), "{} twice", n.name);
            if let Some(u) = n.undo {
                assert!(NATIVES.iter().any(|o| o.group == n.group && o.name == u), "{}'s undo {u} missing", n.name);
            }
        }
    }

    #[test]
    fn a_huge_lists_length_is_not_walked() {
        let shared = crate::runtime::Shared::new(
            crate::bind::tables::fake::tables(Vec::new(), Vec::new()),
            &[],
            Box::new(crate::runtime::ServiceHooks),
            std::sync::Arc::new(api::call::Settlements::default()),
        );
        let dir = std::path::PathBuf::from("/nonexistent/claysong-script-test");
        let host = crate::engine::RuntimeHost::for_mod(ModId::new("me/test"), dir, false);
        let m = crate::runtime::make(host, &crate::engine::Limits::default(), &shared).expect("a runtime");
        let a =
            m.cx.eval_global("const big = [1, null]; big.length = 2 ** 32 - 1; big", "<test>", false).expect("a list");
        let t0 = std::time::Instant::now();
        let got = trimmed(&m, &a).expect("no throw");
        assert!(t0.elapsed() < std::time::Duration::from_secs(1), "walked {:?}", t0.elapsed());
        assert_eq!(m.cx.length(&got).expect("a list"), 4_294_967_295);
        let short = m.cx.eval_global("const short = [1, 2]; short.length = 4; short", "<test>", false).expect("a list");
        assert_eq!(m.cx.length(&trimmed(&m, &short).expect("no throw")).expect("a list"), 2);
        m.destroy();
    }

    #[test]
    fn guard_takes_the_apis_permissions_only() {
        assert_eq!(permission_refused(Some("state.read")), None);
        assert_eq!(permission_refused(Some("net:https://example.org")), None);
        assert!(permission_refused(Some("native")).is_some());
        assert!(permission_refused(Some("no.such")).is_some());
        assert!(permission_refused(None).is_some());
    }

    #[test]
    fn the_members_read_their_arguments_as_the_api_does() {
        let args = [Value::String("me/a".into()), Value::Int(2), Value::Number(f64::NAN)];
        assert_eq!(text_arg(&args, 0, "the id"), Ok("me/a"));
        assert_eq!(text_arg(&args, 1, "the id").map_err(|e| e.class), Err(ErrorClass::Argument));
        assert_eq!(number_arg(&args, 1, "y"), Ok(2.0));
        assert_eq!(number_arg(&args, 2, "z").map_err(|e| e.class), Err(ErrorClass::Argument));
        assert_eq!(number_arg(&args, 3, "w").map_err(|e| e.class), Err(ErrorClass::Argument));
    }

    struct TestHost<'a> {
        settlements: &'a std::sync::Arc<api::call::Settlements>,
    }

    impl api::call::CallHost for TestHost<'_> {
        fn promise(&mut self) -> api::Promise {
            self.settlements.promise(0)
        }
        fn call_now(&mut self, _cb: api::CallbackId) -> ApiResult<Value> {
            Err(ApiError::host("none"))
        }
        fn keep(&mut self, _cb: api::CallbackId) {}
        fn release(&mut self, _cb: api::CallbackId) {}
        fn charge(&mut self, _bytes: usize) -> Option<api::call::HeapCharge> {
            None
        }
        fn fault(&mut self, _at: &str, _what: &str) {}
    }

    #[test]
    fn the_ui_and_inspector_members_refuse_what_they_do_not_take() {
        host_sys::fake::reset();
        let main = game_sites::MainThread::for_tests();
        let s = Services::for_tests(std::sync::Arc::new(api::disk::MemDisk::new()));
        let me = ModId::new("me/a");
        let settlements = std::sync::Arc::new(api::call::Settlements::default());
        let mut host = TestHost { settlements: &settlements };
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        assert_eq!(ui_on_events(&s, &mut cx, &[Value::Int(1)]).map_err(|e| e.class), Err(ErrorClass::Argument));
        assert_eq!(ui_request_flush(&s, &mut cx, &[Value::Null]).map_err(|e| e.class), Err(ErrorClass::Argument));
        assert_eq!(ui_commit(&s, &mut cx, &[Value::Int(1)]).map_err(|e| e.class), Err(ErrorClass::Argument));
        // (a player's mod never holds mods.inspect or mods.control)
        assert_eq!(inspect(&s, &mut cx, &[]).map_err(|e| e.class), Err(ErrorClass::Permission));
        let id = [Value::String("me/b".into())];
        assert_eq!(restart(&s, &mut cx, &id).map_err(|e| e.class), Err(ErrorClass::Permission));
        assert_eq!(reload(&s, &mut cx, &id).map_err(|e| e.class), Err(ErrorClass::Permission));
    }

    #[test]
    fn running_and_claimant_answer_from_the_services() {
        host_sys::fake::reset();
        let main = game_sites::MainThread::for_tests();
        let s = Services::for_tests(std::sync::Arc::new(api::disk::MemDisk::new()));
        let me = ModId::new("me/a");
        s.claims.borrow_mut().take(&main, "me/b", "camera").unwrap();
        let settlements = std::sync::Arc::new(api::call::Settlements::default());
        let mut host = TestHost { settlements: &settlements };
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        assert_eq!(running(&s, &mut cx, &[Value::String("me/b".into())]), Ok(Value::Bool(false)));
        assert_eq!(claimant(&s, &mut cx, &[Value::String("camera".into())]), Ok(Value::String("me/b".into())));
        assert_eq!(claimant(&s, &mut cx, &[Value::String("input.pad".into())]), Ok(Value::Null));
        assert_eq!(claims(&s, &mut cx, &[]), Ok(Value::List(Vec::new())));
        // (without the permissions: refused)
        let origin = [Value::Int(0), Value::Int(0), Value::Int(0)];
        assert_eq!(project(&s, &mut cx, &origin).map_err(|e| e.class), Err(ErrorClass::Permission));
        assert_eq!(hide_game_hud(&s, &mut cx, &[]).map_err(|e| e.class), Err(ErrorClass::Permission));
    }
}
