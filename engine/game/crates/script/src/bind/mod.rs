//! The adapter between QuickJS-ng and the mod API (Modding API spec 7.1): the API's objects built on a mod's context
//! from the generated tables (one object a namespace; the modules a script imports are made from them: there is no
//! global), every value converted to the API's value model and back ([`values`]), the calls of the generated thunks
//! with what they ask of the engine ([`api::call::CallHost`]: the call's promise, a callback called now or kept), the
//! events and their subscriptions, the filters' drafts, the promises' settling, and the prelude that takes the language
//! cuts of spec 7.2 and 12.3 before a mod's code runs.
//!
//! It does what the old Node fake game did (mod-tools' `prelude.js` and `fake-game.js`), so a mod behaves the same in
//! both: the same exports on the same modules, the same order of checks (where it runs, the permission, the feature,
//! then the
//! arguments: the generated thunks do them), errors that are the mod's own instances of the API's classes, a fresh
//! payload object for each listener, the state records frozen and the same within a frame, log parts shown as the fake
//! game shows them (one `display` function, in the prelude).

pub(crate) mod tables;
pub(crate) mod values;

use api::bindings::ApiServices;
use api::call::{CallCx, CallHost, Promise, Settled};
use api::error::{ApiError, ApiResult, ErrorClass};
use api::value::{Handle, Json};
use api::{CallbackId, Context as Place, ModId, Value};
use host_sys::time::{now_ns, thread_user_ns};

use crate::error::{EngineError, FaultKind};
use crate::limits::{ARGS, CALLBACK_NS, DESCRIBE_NS, KEYED, PROMISES, SUBSCRIPTIONS};
use crate::qjs::sys::{JS_PROP_C_W_E, JS_PROP_ENUMERABLE};
use crate::qjs::{Atom, JsResult, Thrown, Val};
use crate::runtime::{Interrupt, ModState, Shared};
use tables::{Tables, Thunk};
use values::Arg;

/// The prelude's source (bindings.c's `prelude_src`, unchanged).
const PRELUDE: &str = include_str!("prelude.js");

/// What a subscription's slot is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubKind {
    /// An event's listener (its index in the tables).
    Event(usize),
    /// A filter's (its index).
    Filter(usize),
    /// A callback argument the host keeps (a timer's).
    Callback,
}

/// One slot of a mod's subscriptions.
pub(crate) struct Sub {
    pub kind: SubKind,
    /// Its number, for `off()`: a callback's `CallbackId`.
    pub id: u32,
    /// The function; `None` once off: the slot is free for the next `on()`.
    pub func: Option<Val>,
    /// The round of the events it was made in (it waits for the next).
    pub round: u64,
    /// A filter's that took its claim: given back with `off()`.
    pub exclusive: bool,
    /// An event of one handle: only that handle's fire reaches it.
    pub handle: Option<Handle>,
    /// A filtered event's filter: each field it gives must equal the payload's.
    pub matcher: Option<Value>,
}

/// A promise of an asynchronous call, until the host settles it.
pub(crate) struct Pending {
    pub id: u64,
    pub resolve: Val,
    pub reject: Val,
    /// The array its parts' members were defined on so far, and how many (an answer settled in parts).
    pub parts: Option<(Val, u32)>,
}

/// What the running API call holds (put back after a nested one).
#[derive(Default)]
pub(crate) struct CallFrame {
    /// Its promise, made by `CallHost::promise`.
    pub promise: Option<(Val, u64)>,
    /// Why its promise could not be made (the limit, out of memory): the call throws it.
    pub promise_refused: Option<String>,
    /// Its callback argument, kept as a slot while it runs.
    pub callback: Option<u32>,
    /// The callback asked to be kept past the call.
    pub kept: bool,
    /// The exception of a callback the service called now (`call_now`): thrown again by the call.
    pub threw: Option<Val>,
    /// The result is `dev.keep`'s value under this key (`CallHost::kept_as`).
    pub kept_as: Option<String>,
}

/// The adapter's state of one runtime.
#[derive(Default)]
pub(crate) struct BindState {
    /// The API's objects, by namespace.
    pub ns: Vec<Val>,
    /// Each handle type's prototype: its methods.
    pub handle_proto: Vec<Val>,
    /// `Symbol.dispose`'s atom.
    pub dispose: Option<Atom>,
    /// The results of the functions kept for the frame: the frame they were made in.
    pub cache: Vec<Option<(u64, Val)>>,
    /// The results a service numbered this frame (`CallCx::result_key`), round robin.
    pub keyed: Vec<Option<(u64, u64, Val)>>,
    pub next_keyed: usize,
    /// The subscriptions, in the order they were made.
    pub subs: Vec<Sub>,
    pub live: usize,
    pub next_sub: u32,
    /// The API's promises not settled yet.
    pub promises: Vec<Pending>,
    /// The running call's.
    pub call: CallFrame,
    /// The running filter's draft's `cancel()` was called; the running draft's number.
    pub filter_cancel: bool,
    pub filter_draft: u32,
    /// The modules the host ships as JavaScript, made at the first import of each group.
    pub js_groups: Vec<(&'static str, Val)>,
    /// The function the together source gave `native.onDeliver`.
    pub deliver: Option<Val>,
    /// The objects `dev.keep` handed out, by key: the same one each call, read back as JSON at a reload.
    pub kept: Vec<(String, Val)>,
    /// The atoms of the records' field names the API handed the mod (`values::to_js`): made once each, not looked up
    /// (and copied into a C string) for each field of each payload. At most [`FIELD_ATOMS`] names.
    pub field_atoms: std::collections::HashMap<String, Atom>,
}

/// Field names whose atoms a runtime keeps (the API's schema has fewer; past it a name is looked up as before).
pub(crate) const FIELD_ATOMS: usize = 1024;

impl BindState {
    /// Live subscriptions, callbacks included.
    pub fn live_subs(&self) -> usize {
        self.live
    }

    /// Every value given back (the runtime's end); the promises never settled stay pending.
    pub fn release(self, _shared: &Shared) {
        drop(self);
    }
}

// ---- errors: instances of the mod's own classes (the prelude's)

/// An instance of the API's class `class` in this runtime (the prelude's `makeError`), with its fields; before the
/// prelude has run (no mod code can see it), a plain `Error`.
pub(crate) fn make_error(m: &ModState, class: ErrorClass, message: &str, fields: &[Option<String>]) -> JsResult<Val> {
    let cx = &m.cx;
    let maker = m.make_error.borrow().clone();
    if let Some(f) = maker {
        let mut args = vec![cx.string(class.name())?, cx.string(message)?];
        for i in 0..2 {
            args.push(match fields.get(i).and_then(Option::as_ref) {
                Some(s) => cx.string(s)?,
                None => cx.undefined(),
            });
        }
        return cx.call(&f, &cx.undefined(), &args);
    }
    let e = cx.new_error()?;
    let flags = crate::qjs::sys::JS_PROP_WRITABLE | crate::qjs::sys::JS_PROP_CONFIGURABLE;
    cx.define(&e, "message", cx.string(message)?, flags)?;
    cx.define(&e, "name", cx.string(class.name())?, flags)?;
    Ok(e)
}

/// The same, thrown.
pub(crate) fn throw_error(m: &ModState, class: ErrorClass, message: &str, fields: &[Option<String>]) -> Thrown {
    match make_error(m, class, message, fields) {
        Ok(e) => m.cx.throw(e),
        Err(Thrown) => Thrown, // (out of memory, or out of time: that exception stands)
    }
}

/// The error of a call the API refused, as the C adapter worded it: `what` names the call ("claysong/game
/// flags.get()").
pub(crate) fn throw_api(m: &ModState, what: &str, e: &ApiError) -> Thrown {
    let f0 = e.fields[0].clone();
    match e.class {
        ErrorClass::Permission => {
            if let Some(p) = f0.as_deref().filter(|p| e.message == ApiError::permission(p).message) {
                let msg = format!(
                    "{what} needs the permission \"{p}\": its manifest (mod.toml) must ask for it in \"permissions\", and the \
                     player must grant it"
                );
                return throw_error(m, e.class, &msg, &[Some(p.to_string())]);
            }
            throw_error(m, e.class, &format!("{what}: {}", e.message), &e.fields)
        }
        ErrorClass::NotAvailable => {
            if let Some(f) = f0.as_deref().filter(|f| e.message == ApiError::not_available(f).message) {
                let msg = format!("{what}: this game build has no \"{f}\" (has() says false)");
                return throw_error(m, e.class, &msg, &[Some(f.to_string())]);
            }
            throw_error(m, e.class, &format!("{what}: {}", e.message), &e.fields)
        }
        ErrorClass::Context => throw_error(m, e.class, &format!("{what} cannot be called from here"), &[]),
        ErrorClass::Limit if e.message.is_empty() => {
            throw_error(m, e.class, &format!("{what}: a limit of the sandbox was hit (spec 12.6)"), &[])
        }
        ErrorClass::Host => throw_error(
            m,
            ErrorClass::Host,
            &format!(
                "{what}: Claysong broke its own promise{}{} (a bug in Claysong, worth reporting)",
                if e.message.is_empty() { "" } else { ": " },
                e.message
            ),
            &[],
        ),
        _ => throw_error(m, e.class, &format!("{what}: {}", e.message), &e.fields),
    }
}

// ---- the checks every subscribe makes, in the thunks' order: where it runs, the permission and the feature

fn granted(m: &ModState, p: Option<api::bindings::Permission>) -> bool {
    let Some(p) = p else { return true };
    m.shared.services.with(|s| s.is_some_and(|s| s.granted(&m.id, p)))
}

/// Whether an event of `p` reaches the mod's subscriptions ([`api::perms::Perms::delivers`]: a test runner's setup's
/// too; a worker's thread, which runs no runner, as [`granted`]).
fn delivered(m: &ModState, p: Option<api::bindings::Permission>) -> bool {
    let Some(q) = p else { return true };
    m.shared.full.with(|f| f.map_or_else(|| granted(m, p), |f| f.delivers(&m.id, q)))
}

fn has(m: &ModState, f: Option<api::bindings::Feature>) -> bool {
    let Some(f) = f else { return true };
    m.shared.services.with(|s| s.is_some_and(|s| s.has(f)))
}

fn sub_enter(
    m: &ModState,
    what: &str,
    permission: Option<api::bindings::Permission>,
    feature: Option<api::bindings::Feature>,
) -> JsResult<()> {
    if m.place != Place::Mod {
        return Err(throw_error(m, ErrorClass::Context, &format!("{what} cannot be called from here"), &[]));
    }
    if let Some(p) = permission.filter(|_| !granted(m, permission)) {
        let name = p.name();
        let msg = format!(
            "{what} needs the permission \"{name}\": its manifest (mod.toml) must ask for it in \"permissions\", and the \
             player must grant it"
        );
        return Err(throw_error(m, ErrorClass::Permission, &msg, &[Some(name.to_string())]));
    }
    if let Some(f) = feature.filter(|_| !has(m, feature)) {
        let name = f.name();
        let msg = format!("{what}: this game build has no \"{name}\" (has() says false)");
        return Err(throw_error(m, ErrorClass::NotAvailable, &msg, &[Some(name.to_string())]));
    }
    Ok(())
}

// ---- subscriptions

/// A slot for `sub` (its function duplicated, its id and round set): its id and slot, or the script's exception
/// (`LimitError` past 1024 slots). A free slot (one taken off) first, else a new one: the slots stored are bounded.
pub(crate) fn sub_take(m: &ModState, mut sub: Sub, what: &str) -> JsResult<(u32, usize)> {
    let mut b = m.bind.borrow_mut();
    let slot = b.subs.iter().position(|s| s.func.is_none()).unwrap_or(b.subs.len());
    if slot == b.subs.len() && b.subs.len() >= SUBSCRIPTIONS {
        drop(b);
        let msg = format!("{what}: a mod may have {SUBSCRIPTIONS} subscriptions and callbacks at once");
        return Err(throw_error(m, ErrorClass::Limit, &msg, &[]));
    }
    // an id from 1 to 2^31 - 1 that no live subscription has (so a stale off() never takes another one off)
    let id = loop {
        b.next_sub = b.next_sub.wrapping_add(1);
        let id = b.next_sub & 0x7fff_ffff;
        if id != 0 && !b.subs.iter().any(|s| s.func.is_some() && s.id == id) {
            break id;
        }
    };
    sub.id = id;
    sub.round = m.shared.fire_round.get();
    if slot == b.subs.len() {
        b.subs.push(sub);
    } else {
        b.subs[slot] = sub;
    }
    b.live += 1;
    Ok((id, slot))
}

pub(crate) fn plain_sub(kind: SubKind, f: &Val) -> Sub {
    Sub { kind, id: 0, func: Some(f.clone()), round: 0, exclusive: false, handle: None, matcher: None }
}

/// A slot let go (its id no longer live); a filter's claim given back.
pub(crate) fn slot_free(m: &ModState, id: u32) {
    let claim = {
        let mut b = m.bind.borrow_mut();
        let Some(s) = b.subs.iter_mut().find(|s| s.id == id && s.func.is_some()) else { return };
        s.func = None;
        s.matcher = None;
        let claim = if s.exclusive {
            match s.kind {
                SubKind::Filter(f) => m.shared.tables.filters.get(f).and_then(|f| f.claim),
                _ => None,
            }
        } else {
            None
        };
        s.exclusive = false;
        b.live -= 1;
        claim
    };
    if let Some(c) = claim {
        claim_release(m, c);
    }
}

/// One take of a filter's claim, through the services (`Err`: its holder, or why not). Outside a host call (no
/// services lent) it is refused.
fn claim_take(m: &ModState, claim: &str) -> Result<(), String> {
    m.shared.full.with(|s| {
        m.shared.main.with(|main| match (s, main) {
            (Some(s), Some(main)) => m.shared.hooks.claim_take(s, main, &m.id, claim),
            _ => Err("no mod: the game's services are not reachable here".into()),
        })
    })
}

/// One take of a filter's claim given back. Outside a host call (a runtime ended) nothing is: the services free every
/// claim of a mod that stops.
fn claim_release(m: &ModState, claim: &str) {
    m.shared.full.with(|s| {
        m.shared.main.with(|main| {
            if let (Some(s), Some(main)) = (s, main) {
                m.shared.hooks.claim_release(s, main, &m.id, claim);
            }
        });
    });
}

/// The function of a live callback, `None` when it is gone (or the mod stopped).
pub(crate) fn callback_fn(m: &ModState, cb: u32) -> Option<Val> {
    if m.stopped.get() {
        return None;
    }
    let b = m.bind.borrow();
    b.subs.iter().find(|s| s.id == cb && s.kind == SubKind::Callback).and_then(|s| s.func.clone())
}

/// Whether the callback is still kept.
pub(crate) fn callback_live(m: &ModState, cb: u32) -> bool {
    callback_fn(m, cb).is_some()
}

/// A kept callback called now with `args`, under the callback budget (`at` names it in a fault): what it returned
/// (`undefined` as `null`, and a result that is no value as `null` too, said in the log), or `None` when it is gone,
/// threw or ran out of time (a fault of the mod's, counted as any callback's).
pub(crate) fn callback_call(m: &ModState, cb: u32, args: &[Value], at: &str) -> Option<Value> {
    callback_call_budget(m, cb, args, at, CALLBACK_NS)
}

/// The same under `budget_ns`, with its time not counted in the mod's frame (a mod's first UI flush: part of its
/// start, as its entry module is).
pub(crate) fn callback_call_long(m: &ModState, cb: u32, args: &[Value], at: &str, budget_ns: i64) -> Option<Value> {
    let before = m.uncounted.replace(true);
    let r = callback_call_budget(m, cb, args, at, budget_ns);
    m.uncounted.set(before);
    r
}

fn callback_call_budget(m: &ModState, cb: u32, args: &[Value], at: &str, budget_ns: i64) -> Option<Value> {
    let f = callback_fn(m, cb)?;
    m.cx.update_stack_top();
    let mut js = Vec::with_capacity(args.len());
    for a in args {
        match values::to_js(m, a, false) {
            Ok(v) => js.push(v),
            Err(Thrown) => {
                m.cx.clear_exception();
                m.fault(FaultKind::Host, at, "its arguments could not be made: out of memory");
                return None;
            }
        }
    }
    let crate::runtime::Called::Returned(r) = m.call_ex(&f, &m.cx.undefined(), &js, at, budget_ns, false) else {
        return None;
    };
    if m.cx.is_undefined(&r) {
        return Some(Value::Null);
    }
    // (the result's toJSON and getters are the mod's code: under a deadline of their own, as a draft's reading is)
    let saved = m.deadline_in(DESCRIBE_NS);
    let conv = values::to_value(m, &r);
    m.deadline_restore(saved);
    let cut = m.interrupted.replace(Interrupt::No) != Interrupt::No;
    match conv {
        Ok(Arg::Ok(v)) => Some(v),
        Ok(Arg::Refused(why)) => {
            host_sys::log::warn(&format!("script runtime: {}: {at}: its result {why}: taken as null", m.id));
            Some(Value::Null)
        }
        Err(Thrown) => {
            m.cx.clear_exception();
            if cut {
                m.fault(FaultKind::OverBudget, at, "its result's toJSON or getters ran out of time: taken as null");
            }
            Some(Value::Null)
        }
    }
}

/// The Subscription of a slot: a frozen object whose `off()` and `[Symbol.dispose]` are one function.
fn subscription(m: &ModState, id: u32, slot: usize) -> JsResult<Val> {
    let cx = &m.cx;
    let w = m.weak();
    let off = cx.new_function("off", 0, move |cx, _this, _args| {
        if let Some(m) = w.upgrade() {
            let live = m.bind.borrow().subs.get(slot).is_some_and(|s| s.id == id && s.func.is_some());
            if live {
                slot_free(&m, id);
            }
        }
        Ok(cx.undefined())
    })?;
    let sub = cx.new_object()?;
    cx.define(&sub, "off", off.clone(), JS_PROP_ENUMERABLE)?;
    let dispose = m.bind.borrow().dispose.clone();
    if let Some(d) = dispose {
        cx.define_atom(&sub, &d, off, 0)?;
    }
    cx.freeze(&sub)?;
    Ok(sub)
}

fn subscribe(m: &ModState, what: &str, sub: Sub) -> JsResult<Val> {
    let (id, slot) = sub_take(m, sub, what)?;
    match subscription(m, id, slot) {
        Ok(v) => Ok(v),
        Err(Thrown) => {
            slot_free(m, id);
            Err(Thrown)
        }
    }
}

/// An event's options (SubscribeOptions): none yet, so an object with no field of its own, or nothing.
fn no_options(m: &ModState, what: &str, args: &[Val]) -> JsResult<()> {
    let cx = &m.cx;
    if args.is_empty() || !cx.is_function(&args[0]) {
        return Err(throw_error(
            m,
            ErrorClass::Argument,
            &format!("{what} needs a function as its first argument"),
            &[],
        ));
    }
    if args.len() > 2 {
        let msg = format!("{what} takes a listener and its options, given {} arguments", args.len());
        return Err(throw_error(m, ErrorClass::Argument, &msg, &[]));
    }
    if args.len() == 2 && !cx.is_undefined(&args[1]) {
        if !cx.is_object(&args[1]) || cx.is_function(&args[1]) {
            let msg = format!("{what}: its options are an object (SubscribeOptions)");
            return Err(throw_error(m, ErrorClass::Argument, &msg, &[]));
        }
        let keys = cx.own_keys(&args[1])?;
        if let Some(k) = keys.first() {
            let first = k.name.clone().unwrap_or_else(|_| "?".into());
            let msg = format!("{what}: its options have no field \"{first}\" in API {}", m.shared.tables.version);
            return Err(throw_error(m, ErrorClass::Argument, &msg, &[]));
        }
    }
    Ok(())
}

/// Whether a payload is one the filter takes: each field the filter gives equals the payload's, and a payload without
/// that field (an optional one absent) never matches it.
/// An id filter (a list of ids: an event's `filter_ids`) takes a payload whose `id` is one of them.
pub(crate) fn filter_takes(matcher: Option<&Value>, payload: &Value) -> bool {
    if let Some(Value::List(ids)) = matcher {
        return payload.field("id").is_some_and(|id| ids.contains(id));
    }
    let Some(Value::Record(fields)) = matcher else { return true };
    fields.iter().filter(|(_, v)| *v != Value::Null).all(|(name, v)| match payload.field(name) {
        None | Some(Value::Null) => false,
        Some(p) => match (p, v) {
            (Value::Int(a), Value::Number(b)) | (Value::Number(b), Value::Int(a)) => (*a as f64) == *b,
            _ => p == v,
        },
    })
}

/// An id filter's ids (`on(ids, listener)` of an event with `filter_ids`, `settings.changed`): a string or an array of strings, each a
/// setting the mod declares; else ArgumentError, or UnknownNameError naming the id, when the subscribe is made, so a
/// typo is said at once and not by a listener that never runs.
fn id_filter(m: &ModState, what: &str, v: &Val) -> JsResult<Value> {
    let cx = &m.cx;
    let arg_err = |msg: String| throw_error(m, ErrorClass::Argument, &msg, &[]);
    let mut ids = Vec::new();
    if cx.is_string(v) {
        ids.push(cx.to_string_lossy(v)?);
    } else if cx.is_array(v) {
        let n = cx.length(v)?;
        if n == 0 {
            return Err(arg_err(format!("{what}: its ids are empty: name one setting, or give no ids for them all")));
        }
        for i in 0..n {
            let id = cx.get_index(v, i)?;
            if !cx.is_string(&id) {
                return Err(arg_err(format!("{what}: its ids are strings, the settings' ids")));
            }
            ids.push(cx.to_string_lossy(&id)?);
        }
    } else {
        return Err(arg_err(format!("{what}: its first argument is a listener, or the ids it is told of")));
    }
    let unknown = m.shared.full.with(|s| {
        let manifest = s.and_then(|s| s.manifest(m.id.as_str()))?;
        ids.iter().find(|id| manifest.setting(id).is_none()).cloned()
    });
    if let Some(id) = unknown {
        let msg = format!("{what}: \"{id}\" is not one of the mod's settings (its mod.toml's \"settings\")");
        return Err(throw_error(m, ErrorClass::UnknownName, &msg, &[]));
    }
    Ok(Value::List(ids.into_iter().map(Value::String).collect()))
}

/// An event's `on(listener, options)` (one with `filter_ids` also `on(ids, listener, options)`: `on("text_speed", fn)`,
/// `on(["a", "b"], fn)`, the payloads whose `id` is one of them; no event per setting).
fn api_on(m: &ModState, ei: usize, args: &[Val]) -> JsResult<Val> {
    let t = m.shared.tables;
    let cx = &m.cx;
    let ev = &t.events[ei];
    let what = t.member_what(ev.ns, ev.name, ".on()");
    sub_enter(m, &what, ev.permission, ev.feature)?;
    if ev.filter_ids && args.first().is_some_and(|a| !cx.is_function(a) && !cx.is_undefined(a)) {
        let ids = id_filter(m, &what, &args[0])?;
        no_options(m, &what, &args[1..])?;
        let mut sub = plain_sub(SubKind::Event(ei), &args[1]);
        sub.matcher = Some(ids);
        return subscribe(m, &what, sub);
    }
    // a filtered event's filter (its record, checked as an argument is), or the options (SubscribeOptions)
    let mut matcher = None;
    let filtered = ev.filter.as_ref();
    if let Some(fl) = filtered.filter(|_| args.len() == 2 && !cx.is_undefined(&args[1])) {
        if !cx.is_function(&args[0]) {
            let msg = format!("{what} needs a function as its first argument");
            return Err(throw_error(m, ErrorClass::Argument, &msg, &[]));
        }
        let refused =
            |why: String| throw_error(m, ErrorClass::Argument, &format!("{what}: its filter ({}) {why}", fl.name), &[]);
        let rec = match values::to_fields(m, &args[1])? {
            Arg::Ok(v) => v,
            Arg::Refused(why) => return Err(refused(why)),
        };
        let parsed = match fl.parse {
            Some(p) => p(&rec, fl.name).map_err(|e| refused(e.message))?,
            None => rec,
        };
        matcher = Some(parsed);
    } else if let Some(fl) = filtered.filter(|f| f.required) {
        // (a watched event: what the listener is to be told of, named)
        if args.is_empty() || !cx.is_function(&args[0]) {
            let msg = format!("{what} needs a function as its first argument");
            return Err(throw_error(m, ErrorClass::Argument, &msg, &[]));
        }
        let msg = format!("{what} needs its filter ({}) as its second argument", fl.name);
        return Err(throw_error(m, ErrorClass::Argument, &msg, &[]));
    } else {
        no_options(m, &what, args)?;
    }
    if let Some(fl) = filtered.filter(|f| f.required) {
        let given = matches!(&matcher, Some(Value::Record(f)) if f.iter().any(|(_, v)| *v != Value::Null));
        if !given {
            let msg = format!("{what}: its filter ({}) names nothing: give one of its fields", fl.name);
            return Err(throw_error(m, ErrorClass::Argument, &msg, &[]));
        }
        // (the service's own refusal: a name too long, one this build's flags lack, one flag more than it watches;
        // or the filter it keeps in place of the one given: a flag named by its id, as its game name)
        let answer = match &matcher {
            Some(f) => {
                let watched = watched_now(m, ei);
                m.shared.full.with(|s| s.map(|s| m.shared.hooks.watch_refused(s, &m.id, ev.path, f, &watched)))
            }
            None => None,
        };
        match answer {
            Some(Err(e)) => return Err(throw_api(m, &what, &e)),
            Some(Ok(Some(kept))) => matcher = Some(kept),
            _ => {}
        }
    }
    let mut sub = plain_sub(SubKind::Event(ei), &args[0]);
    sub.matcher = matcher;
    subscribe(m, &what, sub)
}

/// A handle's event's `on(listener, options)`: only that handle's fire reaches it.
fn api_on_handle(m: &ModState, ei: usize, h: Handle, args: &[Val]) -> JsResult<Val> {
    let t = m.shared.tables;
    let ev = &t.events[ei];
    let owner = ev.handle.and_then(|i| t.handles.get(i)).map_or("?", |d| d.name);
    let what = format!("{owner}.{}.on()", ev.name);
    sub_enter(m, &what, ev.permission, ev.feature)?;
    no_options(m, &what, args)?;
    let mut sub = plain_sub(SubKind::Event(ei), &args[0]);
    sub.handle = Some(h);
    subscribe(m, &what, sub)
}

/// A filter's subscribe, `name(filter, options?)`: `exclusive` takes the filter's claim, refused with `ClaimError` when
/// another mod holds or declares it.
fn api_filter(m: &ModState, fi: usize, args: &[Val]) -> JsResult<Val> {
    let t = m.shared.tables;
    let cx = &m.cx;
    let f = &t.filters[fi];
    let what = t.member_what(Some(f.ns), f.name, "()");
    sub_enter(m, &what, f.permission, f.feature)?;
    let arg_err = |msg: String| throw_error(m, ErrorClass::Argument, &msg, &[]);
    if args.is_empty() || !cx.is_function(&args[0]) {
        return Err(arg_err(format!("{what} needs a function as its first argument")));
    }
    if args.len() > 2 {
        return Err(arg_err(format!("{what} takes a filter and its options, given {} arguments", args.len())));
    }
    let mut exclusive = false;
    if args.len() == 2 && !cx.is_undefined(&args[1]) {
        if !cx.is_object(&args[1]) || cx.is_function(&args[1]) || cx.is_array(&args[1]) {
            return Err(arg_err(format!("{what}: its options are an object (FilterOptions)")));
        }
        for k in cx.own_keys(&args[1])? {
            let v = cx.get_atom(&args[1], &k.atom)?;
            match k.name.as_deref() {
                Ok("exclusive") if cx.is_bool(&v) => exclusive = cx.to_bool(&v)?,
                Ok("exclusive") if cx.is_undefined(&v) => {}
                Ok("exclusive") => return Err(arg_err(format!("{what}: its options' exclusive is a boolean"))),
                other => {
                    let key = other.unwrap_or("?");
                    return Err(arg_err(format!("{what}: its options have no field \"{key}\" in API {}", t.version)));
                }
            }
        }
    }
    if exclusive && f.claim.is_none() {
        return Err(arg_err(format!("{what}: no filter here may be exclusive")));
    }
    if let Some(claim) = f.claim.filter(|_| exclusive)
        && let Err(holder) = claim_take(m, claim)
    {
        let msg = format!("{what}: the claim \"{claim}\" is {holder}'s: another mod's filter takes the controller");
        return Err(throw_error(m, ErrorClass::Claim, &msg, &[Some(claim.to_string()), Some(holder)]));
    }
    let mut sub = plain_sub(SubKind::Filter(fi), &args[0]);
    sub.exclusive = exclusive;
    let r = subscribe(m, &what, sub);
    if r.is_err()
        && exclusive
        && let Some(c) = f.claim
    {
        claim_release(m, c);
    }
    r
}

/// How many live subscriptions a filter has in this mod.
pub(crate) fn filter_subscribed(m: &ModState, fi: usize) -> usize {
    if m.stopped.get() {
        return 0;
    }
    m.bind.borrow().subs.iter().filter(|s| s.kind == SubKind::Filter(fi) && s.func.is_some()).count()
}

/// A mod's live subscriptions to event `ei`, each with the filter it gave (`None`: none), in the order it subscribed.
pub(crate) fn subscriptions(m: &ModState, ei: usize) -> Vec<(ModId, Option<Value>)> {
    if m.stopped.get() {
        return Vec::new();
    }
    let b = m.bind.borrow();
    b.subs
        .iter()
        .filter(|s| s.kind == SubKind::Event(ei) && s.func.is_some())
        .map(|s| (m.id.clone(), s.matcher.clone()))
        .collect()
}

/// Every mod's live subscription to event `ei` on this thread (the mods' runtimes, the one asking among them): what a
/// watched event's service counts.
fn watched_now(m: &ModState, ei: usize) -> Vec<(ModId, Option<Value>)> {
    m.shared.mods().iter().flat_map(|o| subscriptions(o, ei)).collect()
}

// ---- firing

/// The listener's name in a fault: "Action.pressed listener", or the namespace's event's.
/// Whether the mod has a live subscriber of event `ei` (of any handle).
pub(crate) fn listens(m: &ModState, ei: usize) -> bool {
    m.bind.borrow().subs.iter().any(|s| s.kind == SubKind::Event(ei) && s.func.is_some())
}

pub(crate) fn listener_where(t: &Tables, ei: usize) -> String {
    let ev = &t.events[ei];
    match ev.handle {
        Some(h) => format!("{}.{} listener", t.handles.get(h).map_or("?", |d| d.name), ev.name),
        None => t.member_what(ev.ns, ev.name, " listener"),
    }
}

/// One mod's subscribers of the event (of the one handle, when given), in the order it subscribed, each with its own
/// copy of the payload and its own budget. A listener added during the round waits for the next; one taken off is not
/// called.
pub(crate) fn fire_mod(m: &ModState, ei: usize, handle: Option<Handle>, payload: &Value, round: u64, at: &str) {
    let ev = &m.shared.tables.events[ei];
    if m.stopped.get() || !delivered(m, ev.permission) {
        return;
    }
    let n = m.bind.borrow().subs.len();
    for i in 0..n {
        if m.stopped.get() {
            break;
        }
        let f = {
            let b = m.bind.borrow();
            let Some(s) = b.subs.get(i) else { break };
            if s.kind != SubKind::Event(ei) || s.round == round {
                continue;
            }
            if let Some(h) = handle
                && s.handle.is_none_or(|sh| sh.id != h.id || sh.generation != h.generation)
            {
                continue;
            }
            if !filter_takes(s.matcher.as_ref(), payload) {
                continue;
            }
            match &s.func {
                Some(f) => f.clone(), // (the slot may be taken off while it runs: the call holds its own)
                None => continue,
            }
        };
        m.cx.update_stack_top();
        match values::to_js(m, payload, false) {
            Ok(arg) => {
                m.call(&f, &[arg], at, CALLBACK_NS);
            }
            Err(Thrown) => {
                m.cx.clear_exception();
                m.fault(FaultKind::Host, at, "its payload could not be made: out of memory");
            }
        }
    }
}

/// The function the together source gave `native.onDeliver` called with `kind` and `args` (a worker's message, another
/// mod's event): a throw is a fault of the mod's.
pub(crate) fn deliver(m: &ModState, kind: &str, args: &[Val]) {
    let Some(f) = m.bind.borrow().deliver.clone() else { return };
    let Ok(k) = m.cx.string(kind) else {
        m.cx.clear_exception();
        return;
    };
    let mut all = vec![k];
    all.extend(args.iter().cloned());
    let at = if m.is_worker() { "a message" } else { "a delivery" };
    m.call(&f, &all, at, if m.is_worker() { crate::limits::WORKER_CALL_NS } else { CALLBACK_NS });
}

// ---- filters: a draft of a record handed to each filter in turn, and read back

fn seal_draft(m: &ModState, obj: &Val, readonly: &[&str]) -> JsResult<()> {
    let cx = &m.cx;
    for k in cx.own_keys(obj)? {
        let Ok(name) = k.name else { continue };
        let v = cx.get_atom(obj, &k.atom)?;
        if readonly.contains(&name.as_str()) {
            cx.define_atom(obj, &k.atom, v, JS_PROP_ENUMERABLE)?;
        } else if cx.is_object(&v) && !cx.is_function(&v) {
            seal_draft(m, &v, &[])?;
        }
    }
    cx.seal(obj)
}

/// One filter run on the draft: `false` when it cancelled.
pub(crate) fn run_filter(m: &ModState, fi: usize, f: &Val, draft: &mut Value, at: &str) -> bool {
    let t = m.shared.tables;
    let desc = &t.filters[fi];
    let cx = &m.cx;
    cx.update_stack_top();
    let serial = {
        let mut b = m.bind.borrow_mut();
        b.filter_draft = b.filter_draft.wrapping_add(1).max(1);
        b.filter_draft
    };
    let made = (|| -> JsResult<Val> {
        let obj = values::to_js(m, draft, false)?;
        let w = m.weak();
        let cancel = cx.new_function("cancel", 0, move |cx, _, _| {
            if let Some(m) = w.upgrade() {
                let mut b = m.bind.borrow_mut();
                if b.filter_draft == serial {
                    b.filter_cancel = true;
                }
            }
            Ok(cx.undefined())
        })?;
        cx.define(&obj, "cancel", cancel, 0)?;
        seal_draft(m, &obj, desc.readonly)?;
        Ok(obj)
    })();
    let obj = match made {
        Ok(o) => o,
        Err(Thrown) => {
            cx.clear_exception();
            m.fault(FaultKind::Host, at, "its draft could not be made: out of memory");
            return true;
        }
    };
    m.bind.borrow_mut().filter_cancel = false;
    let ok = m.call(f, std::slice::from_ref(&obj), at, CALLBACK_NS);
    let mut go_on = true;
    if ok && m.bind.borrow().filter_cancel {
        go_on = false;
    } else if ok {
        // (own data properties only, so no code of the mod's runs; a deadline of its own all the same)
        let saved = m.deadline_in(DESCRIBE_NS);
        let back = values::draft_back(cx, &obj, "");
        m.deadline_restore(saved);
        m.interrupted.set(Interrupt::No);
        cx.clear_exception();
        match back {
            Ok(Ok(Value::Record(mut fields))) => {
                // (the fixed fields as they were: a filter cannot change them)
                if let Value::Record(orig) = &*draft {
                    for (name, v) in &mut fields {
                        if desc.readonly.contains(&name.as_str())
                            && let Some((_, o)) = orig.iter().find(|(n, _)| n == name)
                        {
                            *v = o.clone();
                        }
                    }
                }
                match (desc.check_draft)(&Value::Record(fields), "its draft") {
                    Ok(v) => *draft = v,
                    Err(e) => m.fault(FaultKind::Threw, at, &format!("its draft: {}", e.message)),
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(why)) => m.fault(FaultKind::Threw, at, &why),
            Err(Thrown) => m.fault(FaultKind::Host, at, "its draft could not be read back"),
        }
    }
    let mut b = m.bind.borrow_mut();
    b.filter_cancel = false;
    b.filter_draft = b.filter_draft.wrapping_add(1); // (this draft's cancel() is an old one's from now)
    go_on
}

/// A hook site's filter listener called in place (`claysong/hooks`, a serial filter reached on the main thread): its
/// draft (the site's named arguments) sealed, the answer so far as its second argument, under the callback budget.
/// The draft as it came back (own data properties only, read with a deadline of its own) and the listener's answer
/// (`None`: it returned nothing or null); `None` when it is gone, threw or ran out of time, or its draft is no plain
/// record (a fault).
pub(crate) fn hook_filter(
    m: &ModState,
    cb: u32,
    draft: &Value,
    answer: bool,
    at: &str,
) -> Option<(Value, Option<bool>)> {
    let f = callback_fn(m, cb)?;
    let cx = &m.cx;
    // (deep in the game's code: the stack check anchored here)
    cx.update_stack_top();
    let made = values::to_js(m, draft, false).and_then(|obj| cx.seal(&obj).map(|()| obj));
    let obj = match made {
        Ok(o) => o,
        Err(Thrown) => {
            cx.clear_exception();
            m.fault(FaultKind::Host, at, "its draft could not be made: out of memory");
            return None;
        }
    };
    let crate::runtime::Called::Returned(r) =
        m.call_ex(&f, &cx.undefined(), &[obj.clone(), cx.bool(answer)], at, CALLBACK_NS, false)
    else {
        return None;
    };
    let given = if cx.is_undefined(&r) || cx.is_null(&r) {
        None
    } else {
        match cx.to_bool(&r) {
            Ok(b) => Some(b),
            Err(Thrown) => {
                cx.clear_exception();
                None
            }
        }
    };
    let saved = m.deadline_in(DESCRIBE_NS);
    let back = values::draft_back(cx, &obj, "");
    m.deadline_restore(saved);
    m.interrupted.set(Interrupt::No);
    cx.clear_exception();
    match back {
        Ok(Ok(v)) => Some((v, given)),
        Ok(Err(why)) => {
            m.fault(FaultKind::Threw, at, &why);
            None
        }
        Err(Thrown) => {
            m.fault(FaultKind::Host, at, "its draft could not be read back");
            None
        }
    }
}

// ---- dev.keep's values: held by the instance, read back at a reload

/// `dev.keep`'s result: the object this instance holds under `key` when it holds one (the same object each call, as
/// the mod last changed it), else `v`, held from now.
fn held_value(m: &ModState, key: String, v: Val) -> Val {
    let mut b = m.bind.borrow_mut();
    if let Some((_, held)) = b.kept.iter().find(|(k, _)| *k == key) {
        return held.clone();
    }
    b.kept.push((key, v.clone()));
    v
}

/// The values this instance holds for `dev.keep`, each read back as JSON as it is now (a getter is the mod's code: under
/// the callback budget): `Err` with why for one that is no value, threw or ran out of time.
pub(crate) fn take_kept(m: &ModState) -> Vec<(String, Result<Json, String>)> {
    let kept = m.bind.borrow().kept.clone();
    let mut out = Vec::with_capacity(kept.len());
    for (key, v) in kept {
        m.cx.update_stack_top();
        let saved = m.deadline_in(CALLBACK_NS);
        m.depth.set(m.depth.get() + 1);
        let r = values::json_of(m, &v, "the value", 0);
        m.depth.set(m.depth.get() - 1);
        m.deadline_restore(saved);
        m.interrupted.set(Interrupt::No);
        let r = match r {
            Ok(Ok(text)) => Json::parse(&text).map_err(|e| e.message),
            Ok(Err(why)) => Err(why),
            Err(Thrown) => {
                m.cx.clear_exception();
                Err("it threw or ran out of time while it was read".to_owned())
            }
        };
        out.push((key, r));
    }
    out
}

// ---- asynchronous calls: their promises, settled at the acquire phase

/// A promise settled: its mod's continuation called with the value (or an instance of its own error class); a part of
/// its answer parsed in its runtime and its members defined on the promise's array, the last resolving it with the
/// array. A part that does not fit in the mod's heap rejects the promise with `LimitError` and lets the parts go.
/// `false` when this mod has no such promise.
pub(crate) fn settle(m: &ModState, id: u64, settled: &Settled) -> bool {
    settle_as(m, id, settled, false)
}

/// The same; with `delivered`, a whole value made as a delivery's is ([`values::to_js_delivered`]: bytes a
/// `Uint8Array`).
pub(crate) fn settle_as(m: &ModState, id: u64, settled: &Settled, delivered: bool) -> bool {
    if m.stopped.get() {
        return false;
    }
    let Some(i) = m.bind.borrow().promises.iter().position(|p| p.id == id) else { return false };
    m.cx.update_stack_top();
    let (json, last) = match settled {
        Settled::Whole(result) => {
            // (a rejection after parts drops them, with the promise)
            let p = m.bind.borrow_mut().promises.remove(i);
            finish(m, &p, result, delivered);
            return true;
        }
        Settled::Part { json, last } => (json, *last),
    };
    match add_part(m, i, json.as_str()) {
        Ok(()) if !last => {}
        Ok(()) => {
            let p = m.bind.borrow_mut().promises.remove(i);
            let arr = match &p.parts {
                Some((arr, _)) => Ok(arr.clone()),
                None => m.cx.new_array(),
            };
            match arr {
                Ok(arr) => {
                    m.call(&p.resolve, &[arr], "a Promise's continuation", CALLBACK_NS);
                }
                Err(Thrown) => {
                    m.cx.clear_exception();
                    m.fault(FaultKind::Host, "a Promise's settlement", "its value could not be made: out of memory");
                }
            }
        }
        Err(Thrown) => {
            m.cx.clear_exception();
            let p = m.bind.borrow_mut().promises.remove(i);
            let why =
                format!("the answer does not fit in the mod's heap ({} MB): ask for less", m.cx.heap().limit() >> 20);
            finish(m, &Pending { parts: None, ..p }, &Err(ApiError::limit(why)), false);
        }
    }
    true
}

/// A part's members defined (not set: no setter runs) on promise `i`'s array, after the members before them.
fn add_part(m: &ModState, i: usize, json: &str) -> JsResult<()> {
    let cx = &m.cx;
    let got = cx.parse_json(json, "<an answer's part>")?;
    let before = m.bind.borrow().promises[i].parts.clone();
    let (arr, mut n) = match before {
        Some(p) => p,
        None => (cx.new_array()?, 0),
    };
    if cx.is_array(&got) {
        let len = u32::try_from(cx.length(&got)?).unwrap_or(u32::MAX);
        for k in 0..len {
            let v = cx.get_index(&got, i64::from(k))?;
            cx.define_index(&arr, n, v, JS_PROP_C_W_E)?;
            n += 1;
        }
    } else {
        // (a part that is no array is one member)
        cx.define_index(&arr, n, got, JS_PROP_C_W_E)?;
        n += 1;
    }
    m.bind.borrow_mut().promises[i].parts = Some((arr, n));
    Ok(())
}

/// A whole answer handed to the promise's continuation.
fn finish(m: &ModState, p: &Pending, result: &ApiResult<Value>, delivered: bool) {
    let arg = match result {
        Ok(v) if delivered => values::to_js_delivered(m, v),
        Ok(v) => values::to_js(m, v, false),
        Err(e) => make_error(m, e.class, &e.message, &e.fields),
    };
    match arg {
        Ok(a) => {
            let f = if result.is_ok() { &p.resolve } else { &p.reject };
            m.call(f, &[a], "a Promise's continuation", CALLBACK_NS);
        }
        Err(Thrown) => {
            m.cx.clear_exception();
            m.fault(FaultKind::Host, "a Promise's settlement", "its value could not be made: out of memory");
        }
    }
}

/// What the engine lends a thunk while it runs: the call's promise, its callback.
struct CallHostImpl<'a> {
    m: &'a ModState,
}

impl CallHost for CallHostImpl<'_> {
    fn promise(&mut self) -> Promise {
        let m = self.m;
        let id = m.shared.promise_serial.get() + 1;
        m.shared.promise_serial.set(id);
        let p = m.shared.settlements.promise(id);
        {
            let mut b = m.bind.borrow_mut();
            if b.call.promise.is_some() {
                b.call.promise_refused = Some("the call made two Promises (a bug in Claysong)".into());
                return p;
            }
            if b.promises.len() >= PROMISES {
                b.call.promise_refused =
                    Some(format!("a mod may have {PROMISES} of the API's Promises waiting at once"));
                return p;
            }
        }
        match m.cx.promise_capability() {
            Ok((pv, resolve, reject)) => {
                let mut b = m.bind.borrow_mut();
                b.promises.push(Pending { id, resolve, reject, parts: None });
                b.call.promise = Some((pv, id));
            }
            Err(Thrown) => {
                m.cx.clear_exception();
                m.bind.borrow_mut().call.promise_refused = Some("out of memory".into());
            }
        }
        p
    }

    fn call_now(&mut self, cb: CallbackId) -> ApiResult<Value> {
        let m = self.m;
        if m.bind.borrow().call.callback != Some(cb.0) {
            return Err(ApiError::host("the callback is not this call's"));
        }
        let Some(f) = callback_fn(m, cb.0) else { return Err(ApiError::host("the callback is not this call's")) };
        let cx = &m.cx;
        // (inside the mod's call: under its budget and its deadline)
        let threw = |m: &ModState| {
            let e = m.cx.take_exception();
            m.bind.borrow_mut().call.threw = Some(e);
            ApiError::host("the callback threw")
        };
        let r = match cx.call(&f, &cx.undefined(), &[]) {
            Ok(r) => r,
            Err(Thrown) => return Err(threw(m)),
        };
        match values::json_of(m, &r, "the value", 0) {
            Err(Thrown) => Err(threw(m)),
            Ok(Err(why)) => {
                Err(ApiError::argument(format!("the callback's result is not a value (reference.md#values): {why}")))
            }
            Ok(Ok(text)) => Ok(Value::Json(Json::parse(&text)?)),
        }
    }

    fn keep(&mut self, cb: CallbackId) {
        let mut b = self.m.bind.borrow_mut();
        if b.call.callback == Some(cb.0) {
            b.call.kept = true;
        }
    }

    fn release(&mut self, cb: CallbackId) {
        slot_free(self.m, cb.0);
    }

    fn charge(&mut self, bytes: usize) -> Option<api::call::HeapCharge> {
        api::call::HeapCharge::take(self.m.cx.heap(), bytes)
    }

    fn fault(&mut self, at: &str, what: &str) {
        self.m.fault(FaultKind::Threw, at, what);
    }

    fn kept_as(&mut self, key: &str) {
        self.m.bind.borrow_mut().call.kept_as = Some(key.to_owned());
    }

    fn frame_cpu_ns(&self) -> Option<i64> {
        Some(self.m.frame_spent_ns())
    }

    fn uncounted(&mut self, cpu_ns: i64, wall_ns: i64) {
        self.m.deadline_push(cpu_ns, wall_ns);
    }
}

/// What a native member's call came to ([`native_call`]): its result, and the promise it made (or why it could not).
pub(crate) struct NativeOut {
    /// The service's answer.
    pub result: ApiResult<Value>,
    /// The promise the call made (`CallHost::promise`), and its number.
    pub promise: Option<(Val, u64)>,
    /// Why the promise it asked for could not be made (the limit, out of memory).
    pub refused: Option<String>,
    /// The callback slots of its function arguments the service kept past the call (`onEvents`, `requestFlush`).
    pub kept: Vec<u32>,
    /// The number its service gave its result (`CallCx::result_key`: the same frozen value for the rest of the
    /// frame), 0 for none.
    pub key: u64,
}

/// What a native member's call is lent: the mod's own call host, but a function argument it keeps is recorded (the
/// caller lets the others go), a kept one let go is freed, and no callback is called now.
struct NativeCallHost<'a> {
    inner: CallHostImpl<'a>,
    kept: &'a mut Vec<u32>,
}

impl CallHost for NativeCallHost<'_> {
    fn promise(&mut self) -> Promise {
        self.inner.promise()
    }

    fn call_now(&mut self, _cb: CallbackId) -> ApiResult<Value> {
        Err(ApiError::host("a native member calls no callback now"))
    }

    fn keep(&mut self, cb: CallbackId) {
        self.kept.push(cb.0);
    }

    fn release(&mut self, cb: CallbackId) {
        slot_free(self.inner.m, cb.0);
    }

    fn charge(&mut self, bytes: usize) -> Option<api::call::HeapCharge> {
        self.inner.charge(bytes)
    }

    fn fault(&mut self, at: &str, what: &str) {
        self.inner.fault(at, what);
    }

    fn kept_as(&mut self, key: &str) {
        self.inner.kept_as(key);
    }

    fn frame_cpu_ns(&self) -> Option<i64> {
        self.inner.frame_cpu_ns()
    }

    fn uncounted(&mut self, cpu_ns: i64, wall_ns: i64) {
        self.inner.uncounted(cpu_ns, wall_ns);
    }
}

/// A native member's call over the game's services (`crate::natives`): run with this mod's call host (its promise,
/// its heap, its faults) as an API call is, on the main thread in its own runtime, elsewhere (a worker) refused.
pub(crate) fn native_call(
    m: &ModState,
    call: impl FnOnce(&api::services::Services, &mut CallCx<'_>) -> ApiResult<Value>,
) -> NativeOut {
    let outer = std::mem::take(&mut m.bind.borrow_mut().call);
    let (mut kept, mut key) = (Vec::new(), 0u64);
    let result = m.shared.full.with(|svc| {
        let Some(svc) = svc else {
            return Err(ApiError::context("only a mod's own runtime on the game's thread reaches this, not a worker"));
        };
        let mut host = NativeCallHost { inner: CallHostImpl { m }, kept: &mut kept };
        m.shared.main.with(|main| {
            let mut cx = match (main, m.place) {
                (Some(main), Place::Mod) => CallCx::on_main(main, &m.id, &mut host),
                (_, place) => CallCx::elsewhere(place, &m.id, &mut host),
            };
            let r = call(svc, &mut cx);
            key = cx.result_key;
            r
        })
    });
    let frame = std::mem::replace(&mut m.bind.borrow_mut().call, outer);
    NativeOut { result, promise: frame.promise, refused: frame.promise_refused, kept, key }
}

/// A promise of the mod's already rejected with `e` (an instance of its own class): its reactions are this callback's
/// jobs.
pub(crate) fn rejected(m: &ModState, e: &ApiError) -> JsResult<Val> {
    let cx = &m.cx;
    let (p, _resolve, reject) = cx.promise_capability()?;
    let err = make_error(m, e.class, &e.message, &e.fields)?;
    cx.call(&reject, &cx.undefined(), &[err])?;
    Ok(p)
}

/// A promise of the mod's let go before it was handed out (its call failed after making it).
pub(crate) fn promise_drop(m: &ModState, id: u64) {
    m.bind.borrow_mut().promises.retain(|p| p.id != id);
}

/// A thunk run with the lent services and the main thread's token (none on a worker: its calls are made elsewhere):
/// its result and the key its service gave it.
///
/// The CPU the service's own code spends on this thread is counted apart for the stats (`Cost`'s per-call CPU), the
/// mod's script callbacks it ran left out (theirs is the script's). It is the budget's as well: it ran on the mod's
/// thread, in the frame (crate::limits, "time"). What a service does off this thread is no one's budget.
fn run_thunk(m: &ModState, thunk: Thunk, vals: &[Value]) -> (ApiResult<Value>, u64) {
    let api0 = m.api_cpu_ns();
    let script0 = m.script_cpu_ns();
    let excused0 = m.excused_cpu_ns();
    let c0 = thread_user_ns();
    let out = run_with(m, |svc, cx| thunk(svc, cx, vals));
    // (a compile no budget counts, CallHost::uncounted's, is not the call's either)
    let inner = (m.api_cpu_ns() - api0) + (m.script_cpu_ns() - script0) + (m.excused_cpu_ns() - excused0);
    m.api_cpu_spent(thread_user_ns() - c0 - inner);
    out
}

/// A call of the services, as [`run_thunk`] makes one: with a `CallCx` of this mod and its place. A callback a
/// service calls now (`CallHost::call_now`) may call the API again: the services are shared (`&self`, each service's
/// state in a cell of its own, never borrowed across a call back into a script), and what the outer call holds of the
/// adapter's is put back after it ([`CallFrame`]).
fn run_with(
    m: &ModState,
    call: impl FnOnce(&dyn ApiServices, &mut CallCx<'_>) -> ApiResult<Value>,
) -> (ApiResult<Value>, u64) {
    m.shared.services.with(|svc| {
        let Some(svc) = svc else {
            // (code run outside any host call: nothing the engine does runs a script so, but say it rather than fail)
            return (Err(ApiError::host("the API is not reachable here: no call of the game's is under way")), 0);
        };
        let mut host = CallHostImpl { m };
        m.shared.main.with(|main| {
            let mut cx = match (main, m.place) {
                (Some(main), Place::Mod) => CallCx::on_main(main, &m.id, &mut host),
                (_, place) => CallCx::elsewhere(place, &m.id, &mut host),
            };
            let r = call(svc, &mut cx);
            (r, cx.result_key)
        })
    })
}

/// Whether an argument error is about a value given as bytes or a handle to a parameter that takes text (`log`'s
/// parts), which the C offered again as its text.
fn refused_bytes_or_handle(e: &ApiError) -> bool {
    e.class == ErrorClass::Argument && (e.message.ends_with("not bytes") || e.message.ends_with("not a handle"))
}

/// One call of the API's function `fi`: a namespace's (no handle), or a handle's method (its handle first, ahead of the
/// script's arguments).
pub(crate) fn api_call(m: &ModState, fi: usize, this_handle: Option<Handle>, argv: &[Val]) -> JsResult<Val> {
    let t = m.shared.tables;
    let cx = &m.cx;
    let f = &t.fns[fi];
    let frame = m.shared.frame.get();
    // a result kept for this frame: what the call would give again (its checks hold for the whole frame)
    if f.cache_frame
        && argv.is_empty()
        && let Some(v) = frame_cached(m, fi, frame)
    {
        return Ok(v);
    }
    let what = match f.handle {
        Some(h) => format!("{}.{}()", t.handles.get(h).map_or("?", |d| d.name), f.name),
        None => t.member_what(f.ns, f.name, "()"),
    };
    if argv.len() > ARGS {
        return Err(throw_error(m, ErrorClass::Argument, &format!("{what}: more than {ARGS} arguments"), &[]));
    }
    // a trailing options record given as undefined is left out (grant(item, undefined) is grant(item))
    let mut argc = argv.len();
    if argc > 0 && argc <= 32 && (f.record_args >> (argc - 1)) & 1 == 1 && cx.is_undefined(&argv[argc - 1]) {
        argc -= 1;
    }
    let CallArgs { mut vals, off, refused, cb } = call_args(m, f, this_handle, &argv[..argc], &what)?;
    // (a callback the service calls at once can call the API again: what this call holds is put back after it)
    let outer = std::mem::replace(&mut m.bind.borrow_mut().call, CallFrame { callback: cb, ..CallFrame::default() });
    let t0 = now_ns();
    let api0 = m.api_cpu_ns();
    let (mut res, mut key) = run_thunk(m, f.call, &vals);
    if let Err(e) = &res
        && refused_bytes_or_handle(e)
    {
        // (bytes and handles offered to a `value` parameter as their text, which is what it takes)
        match bytes_and_handles_as_text(m, &argv[..argc], &mut vals[off..]) {
            Ok(true) => (res, key) = run_thunk(m, f.call, &vals),
            Ok(false) => {}
            Err(Thrown) => {
                let frame = std::mem::replace(&mut m.bind.borrow_mut().call, outer);
                drop(frame);
                if let Some(c) = cb {
                    slot_free(m, c);
                }
                return Err(Thrown);
            }
        }
    }
    let frame_state = std::mem::replace(&mut m.bind.borrow_mut().call, outer);
    if let (Err(e), Some(why)) = (&mut res, &refused)
        && e.class == ErrorClass::Argument
    {
        e.message.clone_from(why);
    }
    // a handle released: its events' subscriptions go with it (they would never fire again)
    if res.is_ok()
        && f.dispose
        && let (Some(h), Some(ht)) = (this_handle, f.handle)
    {
        free_handle_subs(m, h, ht);
    }
    let promise = frame_state.promise;
    let kept_as = frame_state.kept_as;
    let out: JsResult<Val> = if let Some(exc) = frame_state.threw {
        // (a callback the service called threw: its exception stands)
        Err(cx.throw(exc))
    } else {
        call_result(m, f, &what, res, key, frame, cb, promise.as_ref(), frame_state.promise_refused.as_deref())
    };
    // (dev.keep: this instance's own object for the key, the same each call)
    let out = match (out, kept_as) {
        (Ok(v), Some(key)) => Ok(held_value(m, key, v)),
        (out, _) => out,
    };
    if let Some((_, id)) = promise.as_ref().filter(|_| out.is_err()) {
        // (never handed out)
        m.bind.borrow_mut().promises.retain(|p| p.id != *id);
    }
    if let Some(c) = cb
        && (!(f.subscribes || frame_state.kept) || out.is_err())
    {
        slot_free(m, c); // (let go: the call is over)
    }
    m.cost.borrow_mut().host(f.path, now_ns() - t0, m.api_cpu_ns() - api0);
    if let Ok(v) = &out
        && f.cache_frame
    {
        let mut b = m.bind.borrow_mut();
        if b.cache.len() <= fi {
            b.cache.resize_with(fi + 1, || None);
        }
        b.cache[fi] = Some((frame, v.clone()));
    }
    out
}

/// The result of function `fi` kept this frame, if there is one.
fn frame_cached(m: &ModState, fi: usize, frame: u64) -> Option<Val> {
    let b = m.bind.borrow();
    match b.cache.get(fi) {
        Some(Some((fr, v))) if *fr == frame => Some(v.clone()),
        _ => None,
    }
}

/// A call's arguments as values for its thunk.
struct CallArgs {
    /// The handle it is called on (if any), then each argument.
    vals: Vec<Value>,
    /// Where the arguments start in `vals`.
    off: usize,
    /// The first argument the adapter refused, and why (the thunk is given text it refuses, and says this).
    refused: Option<String>,
    /// Its callback argument's slot.
    cb: Option<u32>,
}

/// Converts `args` (the call's, its left-out trailing record gone) for the thunk. A callback argument takes a slot;
/// when a conversion throws, that slot is let go.
fn call_args(
    m: &ModState,
    f: &tables::FnDesc,
    this_handle: Option<Handle>,
    args: &[Val],
    what: &str,
) -> JsResult<CallArgs> {
    let cx = &m.cx;
    let mut vals = Vec::with_capacity(args.len() + 1);
    if let Some(h) = this_handle {
        vals.push(Value::Handle(h));
    }
    let off = vals.len();
    let mut refused: Option<String> = None;
    let mut cb: Option<u32> = None;
    for (i, a) in args.iter().enumerate() {
        if Some(i) == f.callback_arg {
            if !cx.is_function(a) {
                refused.get_or_insert_with(|| format!("argument {} is not a function", i + 1));
                vals.push(Value::Text(String::new()));
                continue;
            }
            let (id, _) = sub_take(m, plain_sub(SubKind::Callback, a), what)?;
            cb = Some(id);
            vals.push(Value::Callback(CallbackId(id)));
            continue;
        }
        let structured = i < 32 && (f.json_args >> i) & 1 == 1;
        let record = i < 32 && (f.record_args >> i) & 1 == 1;
        let arg = if structured {
            values::to_json(m, a)
        } else if record {
            // (a record's bit is a list of records' too: an array goes as one, anything else as a record)
            values::to_record_list(m, a)
        } else {
            values::to_value(m, a)
        };
        match arg {
            Ok(Arg::Ok(v)) => vals.push(v),
            Ok(Arg::Refused(why)) => {
                let why = if structured { why } else { format!("argument {} {why}", i + 1) };
                refused.get_or_insert(why);
                vals.push(Value::Text(String::new()));
            }
            Err(Thrown) => {
                if let Some(c) = cb {
                    slot_free(m, c);
                }
                return Err(Thrown);
            }
        }
    }
    Ok(CallArgs { vals, off, refused, cb })
}

/// Puts each bytes or handle argument in `vals` (one per `args`) as its text; true when any was.
fn bytes_and_handles_as_text(m: &ModState, args: &[Val], vals: &mut [Value]) -> JsResult<bool> {
    let mut again = false;
    for (a, v) in args.iter().zip(vals.iter_mut()) {
        if matches!(v, Value::Bytes(_) | Value::Handle(_)) {
            *v = values::as_text(m, a)?;
            again = true;
        }
    }
    Ok(again)
}

/// Lets go of every subscription to events of handle `h` (of handle type `ht`), as it is released.
fn free_handle_subs(m: &ModState, h: Handle, ht: usize) {
    let t = m.shared.tables;
    let ids: Vec<u32> = m
        .bind
        .borrow()
        .subs
        .iter()
        .filter(|s| {
            s.func.is_some()
                && matches!(s.kind, SubKind::Event(e) if t.events[e].handle == Some(ht))
                && s.handle.is_some_and(|sh| sh.id == h.id && sh.generation == h.generation)
        })
        .map(|s| s.id)
        .collect();
    for id in ids {
        slot_free(m, id);
    }
}

/// What a call that ran (no callback of it threw) gives the script: its Promise, its subscription, its handle object,
/// its keyed value or its value; or the error it throws.
#[allow(clippy::too_many_arguments)]
fn call_result(
    m: &ModState,
    f: &tables::FnDesc,
    what: &str,
    res: ApiResult<Value>,
    key: u64,
    frame: u64,
    cb: Option<u32>,
    promise: Option<&(Val, u64)>,
    promise_refused: Option<&str>,
) -> JsResult<Val> {
    let cx = &m.cx;
    match res {
        Err(e) => Err(throw_api(m, what, &e)),
        Ok(_) if f.is_async => match (promise, promise_refused) {
            // (its `call` number: the Promise's own, read-only, as a log or a later answer names the call)
            #[allow(clippy::cast_precision_loss)]
            (Some((p, id)), _) => cx.define(p, "call", cx.float64(*id as f64), JS_PROP_ENUMERABLE).map(|()| p.clone()),
            (None, Some(why)) => Err(throw_error(m, ErrorClass::Limit, &format!("{what}: {why}"), &[])),
            (None, None) => Err(throw_error(
                m,
                ErrorClass::Host,
                &format!("{what}: no Promise was made for it (a bug in Claysong)"),
                &[],
            )),
        },
        Ok(_) if f.subscribes => {
            let slot = cb.and_then(|id| {
                m.bind.borrow().subs.iter().position(|s| s.id == id && s.func.is_some()).map(|slot| (id, slot))
            });
            match slot {
                Some((id, slot)) => subscription(m, id, slot),
                None => Err(throw_error(m, ErrorClass::Host, &format!("{what}: no callback (a bug in Claysong)"), &[])),
            }
        }
        Ok(Value::Handle(h)) if f.result_handle.is_some() => handle_object(m, f.result_handle, h),
        Ok(v @ Value::List(_)) if key != 0 => keyed_result(m, key, frame, &v),
        Ok(v) => values::to_js(m, &v, f.cache_frame),
    }
}

/// A result its service numbered: the frozen value made of it this frame, or made now and kept.
pub(crate) fn keyed_result(m: &ModState, key: u64, frame: u64, v: &Value) -> JsResult<Val> {
    {
        let b = m.bind.borrow();
        if let Some(Some((_, _, js))) =
            b.keyed.iter().find(|k| matches!(k, Some((kk, fr, _)) if *kk == key && *fr == frame))
        {
            return Ok(js.clone());
        }
    }
    let out = values::to_js(m, v, true)?;
    let mut b = m.bind.borrow_mut();
    if b.keyed.len() < KEYED {
        b.keyed.resize_with(KEYED, || None);
    }
    let k = b.next_keyed;
    b.next_keyed = (k + 1) % KEYED;
    b.keyed[k] = Some((key, frame, out.clone()));
    Ok(out)
}

// ---- handles: objects a call gives the mod, each its handle and its own members

/// The object of a handle: of the handle class (so it crosses back as a `Handle`, its id, generation and type kept
/// inside where no script reaches them), with its type's prototype, its own methods, its events (each an object with
/// `on()`), and `[Symbol.dispose]` the same function as its release; frozen. A handle of no schema type (`ty` out of
/// range): the class's object alone.
pub(crate) fn handle_object(m: &ModState, ty: Option<usize>, mut h: Handle) -> JsResult<Val> {
    let t = m.shared.tables;
    let cx = &m.cx;
    let typed = ty.filter(|&i| i < t.handles.len());
    if let Some(i) = typed {
        h.ty = u16::try_from(i).unwrap_or(h.ty);
    }
    let proto = typed.and_then(|i| m.bind.borrow().handle_proto.get(i).cloned());
    let obj = cx.new_handle(proto.as_ref(), values::handle_data(h))?;
    let Some(ty) = typed else {
        cx.freeze(&obj)?;
        return Ok(obj);
    };
    let dispose = m.bind.borrow().dispose.clone();
    for (fi, f) in t.fns.iter().enumerate().filter(|(_, f)| f.handle == Some(ty)) {
        let w = m.weak();
        let func = cx.new_function(f.name, 0, move |cx, _this, args| match w.upgrade() {
            Some(m) => api_call(&m, fi, Some(h), args),
            None => Err(cx.throw_internal("the mod is gone")),
        })?;
        cx.define(&obj, f.name, func.clone(), JS_PROP_ENUMERABLE)?;
        if f.dispose
            && let Some(d) = &dispose
        {
            cx.define_atom(&obj, d, func, 0)?;
        }
    }
    for (ei, ev) in t.events.iter().enumerate().filter(|(_, e)| e.handle == Some(ty)) {
        let w = m.weak();
        let on = cx.new_function("on", 1, move |cx, _this, args| match w.upgrade() {
            Some(m) => api_on_handle(&m, ei, h, args),
            None => Err(cx.throw_internal("the mod is gone")),
        })?;
        let e = cx.new_object()?;
        cx.define(&e, "on", on, JS_PROP_ENUMERABLE)?;
        cx.freeze(&e)?;
        cx.define(&obj, ev.name, e, JS_PROP_ENUMERABLE)?;
    }
    cx.freeze(&obj)?;
    Ok(obj)
}

// ---- the API's objects, and the prelude

/// The API's objects (one per namespace, from the tables) made on the mod's context, then the prelude run.
pub(crate) fn setup(m: &ModState) -> Result<(), EngineError> {
    let r = bind(m).and_then(|()| prelude(m));
    if let Err(e) = &r {
        m.cx.clear_exception();
        let _ = e;
    }
    r
}

fn js<T>(m: &ModState, r: JsResult<T>, why: &str) -> Result<T, EngineError> {
    r.map_err(|Thrown| {
        let what = m.describe_pending();
        EngineError::Bind(format!("{why}: {what}"))
    })
}

fn bind(m: &ModState) -> Result<(), EngineError> {
    let t = m.shared.tables;
    let cx = &m.cx;
    let setup_err = "the API could not be set up in its context";
    // the handle class's own prototype: none of its own, frozen
    let null = cx.null();
    let proto = js(m, cx.new_object_proto(&null), setup_err)?;
    js(m, cx.freeze(&proto), setup_err)?;
    cx.set_handle_class_proto(proto);
    // each handle type's prototype: no prototype of its own, its methods, its [Symbol.dispose]
    let mut handle_proto = Vec::with_capacity(t.handles.len());
    for _ in &t.handles {
        handle_proto.push(js(m, cx.new_object_proto(&null), setup_err)?);
    }
    // Symbol.dispose, read before any of the mod's code runs
    let global = cx.global();
    let sym = js(m, cx.get(&global, "Symbol"), setup_err)?;
    let disp = js(m, cx.get(&sym, "dispose"), setup_err)?;
    let dispose = if cx.is_symbol(&disp) { Some(js(m, cx.atom_of(&disp), setup_err)?) } else { None };
    let Some(dispose) = dispose else { return Err(EngineError::Bind(setup_err.into())) };
    m.bind.borrow_mut().dispose = Some(dispose.clone());
    // one object a namespace, a nested one on its parent
    let mut ns: Vec<Option<Val>> = vec![None; t.ns.len()];
    let mut order: Vec<usize> = (0..t.ns.len()).collect();
    order.sort_by_key(|&i| t.ns[i].name.matches('.').count());
    for &i in &order {
        let obj = js(m, cx.new_object(), setup_err)?;
        if let Some(p) = t.ns[i].parent.and_then(|p| ns[p].clone()) {
            js(m, cx.define(&p, t.ns[i].member, obj.clone(), JS_PROP_ENUMERABLE), setup_err)?;
        }
        ns[i] = Some(obj);
    }
    let ns: Vec<Val> = ns.into_iter().map(|o| o.unwrap_or_else(|| cx.undefined())).collect();
    for c in &t.consts {
        let v = match c.value {
            tables::ConstValue::Str(s) => js(m, cx.string(s), setup_err)?,
            tables::ConstValue::Get(get) => match run_with(m, get).0 {
                Ok(v) => js(m, values::to_js(m, &v, true), setup_err)?,
                Err(e) => {
                    let why = format!("{}: {}", e.class.name(), e.message);
                    host_sys::log::error(&format!(
                        "script runtime: the constant {} could not be read ({why}: a bug in Claysong)",
                        c.name
                    ));
                    return Err(EngineError::Bind(format!("the constant {} could not be read", c.name)));
                }
            },
        };
        js(m, cx.define(&ns[c.ns], c.name, v, JS_PROP_ENUMERABLE), setup_err)?;
    }
    for (fi, f) in t.fns.iter().enumerate() {
        let Some(n) = f.ns else { continue }; // (a handle's method: on each handle's object)
        let w = m.weak();
        let func = js(
            m,
            cx.new_function(f.name, 0, move |cx, _this, args| match w.upgrade() {
                Some(m) => api_call(&m, fi, None, args),
                None => Err(cx.throw_internal("the mod is gone")),
            }),
            setup_err,
        )?;
        js(m, cx.define(&ns[n], f.name, func, JS_PROP_ENUMERABLE), setup_err)?;
        if let Some(ht) = f.method.filter(|&h| h < handle_proto.len()) {
            // the function on its handle's prototype: the handle first (on anything else, the function called with
            // that as its first argument, which the thunk refuses as any argument)
            let w = m.weak();
            let method = js(
                m,
                cx.new_function(f.name, 0, move |cx, this, args| match w.upgrade() {
                    Some(m) => {
                        let mut all = Vec::with_capacity(args.len() + 1);
                        all.push(this.clone());
                        all.extend(args.iter().cloned());
                        api_call(&m, fi, None, &all)
                    }
                    None => Err(cx.throw_internal("the mod is gone")),
                }),
                setup_err,
            )?;
            js(m, cx.define(&handle_proto[ht], f.name, method.clone(), JS_PROP_ENUMERABLE), setup_err)?;
            if f.dispose {
                js(m, cx.define_atom(&handle_proto[ht], &dispose, method, 0), setup_err)?;
            }
        }
    }
    for (fi, f) in t.filters.iter().enumerate() {
        let w = m.weak();
        let func = js(
            m,
            cx.new_function(f.name, 1, move |cx, _this, args| match w.upgrade() {
                Some(m) => api_filter(&m, fi, args),
                None => Err(cx.throw_internal("the mod is gone")),
            }),
            setup_err,
        )?;
        js(m, cx.define(&ns[f.ns], f.name, func, JS_PROP_ENUMERABLE), setup_err)?;
    }
    for p in &handle_proto {
        js(m, cx.freeze(p), setup_err)?;
    }
    for (ei, ev) in t.events.iter().enumerate() {
        let Some(n) = ev.ns else { continue }; // (a handle's event: on each handle's object)
        let w = m.weak();
        let on = js(
            m,
            cx.new_function("on", 1, move |cx, _this, args| match w.upgrade() {
                Some(m) => api_on(&m, ei, args),
                None => Err(cx.throw_internal("the mod is gone")),
            }),
            setup_err,
        )?;
        let obj = js(m, cx.new_object(), setup_err)?;
        js(m, cx.define(&obj, "on", on, JS_PROP_ENUMERABLE), setup_err)?;
        js(m, cx.define(&ns[n], ev.name, obj, JS_PROP_ENUMERABLE), setup_err)?;
    }
    let mut b = m.bind.borrow_mut();
    b.ns = ns;
    b.handle_proto = handle_proto;
    b.cache.resize_with(t.fns.len(), || None);
    Ok(())
}

/// The prelude (the language cuts, the error classes, the freeze of the built-ins and the API), run before any of the
/// mod's code: its `display` and `makeError` kept.
fn prelude(m: &ModState) -> Result<(), EngineError> {
    let t = m.shared.tables;
    let cx = &m.cx;
    cx.update_stack_top();
    let failed = |m: &ModState| {
        let s = if m.cx.has_exception() {
            let e = m.cx.take_exception();
            m.cx.to_string_lossy(&e).unwrap_or_default()
        } else {
            "it gave no display and makeError functions".into()
        };
        EngineError::Prelude(s)
    };
    let Ok(f) = cx.eval_global(PRELUDE, "<claysong prelude>", true) else { return Err(failed(m)) };
    let Ok(mods) = cx.new_array() else { return Err(failed(m)) };
    let mut n = 0u32;
    for md in t.modules.iter().filter(|md| !md.reserved && md.js.is_none()) {
        // (the JavaScript ones freeze themselves)
        let Some(obj) = md.ns.and_then(|i| m.bind.borrow().ns.get(i).cloned()) else { continue };
        if cx.set_index(&mods, n, obj).is_err() {
            return Err(failed(m));
        }
        n += 1;
    }
    let Ok(spec) = cx.string(&t.error_spec) else { return Err(failed(m)) };
    let Ok(r) = cx.call(&f, &cx.undefined(), &[cx.global(), mods, spec]) else { return Err(failed(m)) };
    let display = cx.get_index(&r, 0).ok().filter(|v| cx.is_function(v));
    let make = cx.get_index(&r, 1).ok().filter(|v| cx.is_function(v));
    match (display, make) {
        (Some(d), Some(e)) => {
            *m.display.borrow_mut() = Some(d);
            *m.make_error.borrow_mut() = Some(e);
            Ok(())
        }
        _ => Err(failed(m)),
    }
}

/// A namespace's object, by its module's specifier ("claysong/settings").
pub(crate) fn module_object(m: &ModState, specifier: &str) -> Option<Val> {
    let i = m.shared.tables.module(specifier)?.ns?;
    m.bind.borrow().ns.get(i).cloned()
}

/// The object a native member of the host's JavaScript is (defined on `native`).
pub(crate) fn define_native(m: &ModState, native: &Val, name: &str, v: Val) -> JsResult<()> {
    m.cx.define(native, name, v, JS_PROP_ENUMERABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mod's runtime over hand-made tables (no services lent), its entry `src` run.
    fn runtime(src: &str) -> std::rc::Rc<ModState> {
        let shared = Shared::new(
            tables::fake::tables(Vec::new(), Vec::new()),
            &[],
            Box::new(crate::runtime::ServiceHooks),
            std::sync::Arc::new(api::call::Settlements::default()),
        );
        let dir = std::path::PathBuf::from("/nonexistent/claysong-script-test");
        let host = crate::engine::RuntimeHost::for_mod(ModId::new("me/test"), dir, false);
        let m = crate::runtime::make(host, &crate::engine::Limits::default(), &shared).expect("a runtime");
        m.made.borrow_mut().push(crate::runtime::MadeSource { name: "/main.js".into(), src: src.into() });
        assert_eq!(m.run_entry("main.js", crate::limits::ENTRY_NS), Ok(()));
        m
    }

    fn kept(m: &ModState, name: &str) -> u32 {
        let f = m.cx.get(&m.cx.global(), name).expect("the global");
        sub_take(m, plain_sub(SubKind::Callback, &f), "a test").expect("a slot").0
    }

    #[test]
    fn a_kept_callback_gives_back_what_it_returned() {
        let m = runtime(
            "globalThis.add = (a) => a + 1;\n\
             globalThis.nothing = () => {};\n\
             globalThis.fails = () => { throw new Error('no'); };\n",
        );
        let add = kept(&m, "add");
        let got = callback_call(&m, add, &[Value::Int(1)], "a test");
        assert!(matches!(got, Some(Value::Int(2))) || got == Some(Value::Number(2.0)), "{got:?}");
        // (undefined is null: a timer's callback that returns nothing is still called next time)
        let nothing = kept(&m, "nothing");
        assert_eq!(callback_call(&m, nothing, &[], "a test"), Some(Value::Null));
        let fails = kept(&m, "fails");
        assert_eq!(callback_call(&m, fails, &[], "a test"), None);
        assert_eq!(m.faults_total.get(), 1);
        // (let go: gone)
        slot_free(&m, add);
        assert!(!callback_live(&m, add));
        assert_eq!(callback_call(&m, add, &[Value::Int(1)], "a test"), None);
        m.destroy();
    }

    #[test]
    fn an_events_subscriptions_are_listed_with_their_filters() {
        let m = runtime("globalThis.on = () => {};\n");
        let f = m.cx.get(&m.cx.global(), "on").expect("the global");
        let filter = Value::Record(vec![("flag".into(), Value::String("A".into()))]);
        let mut with = plain_sub(SubKind::Event(0), &f);
        with.matcher = Some(filter.clone());
        let (a, _) = sub_take(&m, with, "a test").expect("a slot");
        sub_take(&m, plain_sub(SubKind::Event(0), &f), "a test").expect("a slot");
        sub_take(&m, plain_sub(SubKind::Event(1), &f), "a test").expect("a slot");
        let id = ModId::new("me/test");
        assert_eq!(subscriptions(&m, 0), vec![(id.clone(), Some(filter)), (id.clone(), None)]);
        slot_free(&m, a);
        assert_eq!(subscriptions(&m, 0), vec![(id, None)]);
        // (the thread's mods: this one, which watched_now counts)
        assert_eq!(watched_now(&m, 1).len(), 1);
        m.destroy();
    }

    /// A promise of the API's numbered `id`, pending in `m`.
    fn pending(m: &ModState, id: u64) -> Val {
        let (pv, resolve, reject) = m.cx.promise_capability().expect("a promise");
        m.bind.borrow_mut().promises.push(Pending { id, resolve, reject, parts: None });
        pv
    }

    fn part(text: &str, last: bool) -> Settled {
        Settled::Part { json: Json::parse(text).expect("JSON"), last }
    }

    #[test]
    fn an_answer_in_parts_resolves_with_every_parts_members_in_order() {
        let m = runtime("");
        let p = pending(&m, 5);
        assert!(settle(&m, 5, &part("[1,2]", false)));
        assert!(matches!(m.cx.promise_state(&p), crate::qjs::PromiseState::Pending), "not before its last part");
        assert!(settle(&m, 5, &part("[{\"a\":3}]", true)));
        assert!(matches!(m.cx.promise_state(&p), crate::qjs::PromiseState::Fulfilled));
        let got = m.cx.stringify(&m.cx.promise_result(&p)).expect("its text");
        assert_eq!(m.cx.to_string_lossy(&got).expect("a string"), "[1,2,{\"a\":3}]");
        assert!(!settle(&m, 5, &part("[9]", true)), "settled: no such promise any more");
        m.destroy();
    }

    #[test]
    fn a_rejection_after_parts_drops_them() {
        let m = runtime("");
        let p = pending(&m, 6);
        assert!(settle(&m, 6, &part("[1]", false)));
        assert!(settle(&m, 6, &Settled::Whole(Err(ApiError::limit("no more")))));
        assert!(matches!(m.cx.promise_state(&p), crate::qjs::PromiseState::Rejected));
        assert!(m.bind.borrow().promises.is_empty());
        m.destroy();
    }

    #[test]
    fn dev_keep_hands_back_the_same_object_and_reads_it_back_as_it_is() {
        let m = runtime("");
        let first = m.cx.parse_json("{\"n\":1}", "<test>").expect("an object");
        let held = held_value(&m, "count".into(), first.clone());
        let again = held_value(&m, "count".into(), m.cx.parse_json("{\"n\":0}", "<test>").expect("an object"));
        assert!(m.cx.same_object(&held, &again), "the same object each call");
        m.cx.set_index(&first, 0, m.cx.int32(7)).expect("a change");
        let kept = take_kept(&m);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "count");
        let j = kept[0].1.as_ref().expect("JSON").to_value().expect("a value");
        assert_eq!(j["n"], 1);
        assert_eq!(j["0"], 7, "as the instance last changed it");
        m.destroy();
    }

    #[test]
    fn a_callbacks_result_is_read_under_a_deadline() {
        let m = runtime("globalThis.hangs = () => ({ toJSON() { for (;;) {} } });\n");
        let f = kept(&m, "hangs");
        // (the stand-in host's clock stands still: each read moves it 50 us on, so the deadline passes)
        host_sys::fake::set_tick(50_000);
        let got = callback_call(&m, f, &[], "a test");
        host_sys::fake::set_tick(0);
        assert_eq!(got, Some(Value::Null));
        assert!(m.last_error.borrow().contains("ran out of time"), "{}", m.last_error.borrow());
        m.destroy();
    }

    #[test]
    fn a_draft_that_holds_itself_is_refused_not_followed() {
        let m = runtime(
            "globalThis.cycle = { a: 1, n: { b: 2 } };\n\
             cycle.n.back = cycle;\n\
             globalThis.wide = {};\n\
             let o = wide;\n\
             for (let i = 0; i < 48; i++) { const x = { s: 'x'.repeat(64) }; o.a = x; o.b = x; o = x; }\n",
        );
        let cycle = m.cx.get(&m.cx.global(), "cycle").expect("the global");
        let got = values::draft_back(&m.cx, &cycle, "").expect("no throw");
        assert!(got.as_ref().is_err_and(|why| why.contains("deeper than")), "{got:?}");
        // (each object twice, 48 deep: 2^48 visits unless the reading stops at a size)
        let wide = m.cx.get(&m.cx.global(), "wide").expect("the global");
        let got = values::draft_back(&m.cx, &wide, "").expect("no throw");
        assert!(got.as_ref().is_err_and(|why| why.contains("bytes")), "{got:?}");
        m.destroy();
    }

    #[test]
    fn a_filter_takes_payloads_whose_fields_it_names() {
        let payload = Value::Record(vec![("flag".into(), Value::String("A".into())), ("value".into(), Value::Int(1))]);
        let f = |v: Value| Value::Record(vec![("flag".into(), v)]);
        assert!(filter_takes(None, &payload));
        assert!(filter_takes(Some(&f(Value::String("A".into()))), &payload));
        assert!(!filter_takes(Some(&f(Value::String("B".into()))), &payload));
        assert!(filter_takes(Some(&f(Value::Null)), &payload));
        let other = Value::Record(vec![("missing".into(), Value::Int(1))]);
        assert!(!filter_takes(Some(&other), &payload));
        let num = Value::Record(vec![("value".into(), Value::Number(1.0))]);
        assert!(filter_takes(Some(&num), &payload));
    }
}
