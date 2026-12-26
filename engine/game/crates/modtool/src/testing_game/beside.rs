//! The mods beside the tested one (`game.addMod`, `game.fakeMod`) and what a system mod's `claysong/mods` reads of
//! them all (`inspect()`, `logs()`) and asks (`restart`, `setEnabled`, `reload`), as the game's loader has them.
//!
//! An added mod is a real mod from its folder, run by the engine as the loader runs a player's. A stand-in is a mod
//! with no files: the services know it as a running mod (its manifest, its grants, its claims), and the engine's part
//! of it is the test's plain functions: a call of one of its exports, or an event it hears, is handed to the test's
//! runtime ([`Beside`], the engine the services' frame is given), and what the function returns is its answer.
//!
//! The fake game times nothing: `inspect()` gives each mod's state, faults and log as the game knows them, its numbers
//! 0 unless the test gave them (`game.modStats`).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use api::call::{CallCx, CallHost, HeapCharge, HeapCounter};
use api::error::ApiError;
use api::manifest::ModManifest;
use api::script::{ExportCall, ExportOutcome, ScriptHost, ScriptMod, StartError};
use api::services::Services;
use api::services::inspect::{InspectBudget, InspectRow, InspectView, ScriptNumbers};
use api::value::{Handle, Json};
use api::{CallbackId, ModId, Value};
use game_sites::MainThread;
use script::QuickJsHost;
use script::limits::{ALL_FRAME_WARN_NS, CALLBACK_NS, HEAP_LIMIT, MOD_FRAME_FAULT_NS, MOD_FRAME_WARN_NS};
use serde_json::{Value as J, json};

use super::session::Game;

/// Where a mod beside the tested one is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Side {
    /// Not started yet (the game starts them with the tested mod).
    Waiting,
    /// It runs.
    Running,
    /// Switched off by the player (`{ off: true }`): never started.
    Off,
    /// It stopped (the test's stop, its faults), and why.
    Stopped(String),
    /// Its start failed, and why.
    Failed(String),
    /// Not loaded, as the resolver leaves a mod that needs one switched off: why (`dependency-disabled: <id>`).
    NotLoaded(String),
}

/// A mod from its folder run beside the tested one (`game.addMod`).
#[derive(Debug)]
pub struct AddedMod {
    /// Its id.
    pub id: String,
    /// Its folder.
    pub root: PathBuf,
    /// Its manifest.
    pub manifest: Arc<ModManifest>,
    /// The permissions it starts with.
    pub grants: BTreeSet<String>,
    /// Its settings set before it started (id, JSON).
    pub settings_waiting: Vec<(String, String)>,
    /// Where it is.
    pub side: Side,
    /// The test asked for its stop.
    pub stop_wanted: bool,
}

/// What a test asked of a stand-in, done at the game's next step.
#[derive(Debug)]
pub enum StandInAsk {
    /// It hears (or no longer hears) an event by its full name.
    Listen(String),
    /// It emits its event (the short name).
    Emit(String, J),
    /// An entry added to a registry, by the test's handle.
    Add(u32, String, J),
    /// The entry of that handle removed.
    Remove(u32),
    /// It stops.
    Stop,
}

/// A mod stood in by the test's functions (`game.fakeMod`).
#[derive(Debug)]
pub struct StandIn {
    /// Its id.
    pub id: String,
    /// Its manifest, as made of the test's spec.
    pub manifest: Arc<ModManifest>,
    /// Where it is.
    pub side: Side,
    /// What the test asked, waiting for the next step.
    pub asks: Vec<StandInAsk>,
    /// The handles of its registry entries: (handle, registry, the entry's number).
    pub entries: Vec<(u32, String, u32)>,
    /// The last handle given.
    pub handles: u32,
}

/// The manifest of a stand-in, as `game.fakeMod(id, spec)` describes it: its id, name, version, permissions, claims,
/// origins, and its exports' names. `Err` with why the game would refuse such a manifest.
pub fn stand_in_manifest(id: &str, spec: &J) -> Result<(ModManifest, J), String> {
    let strings = |k: &str| -> Vec<J> { spec[k].as_array().cloned().unwrap_or_default() };
    let exports: Vec<J> = spec["exports"].as_array().cloned().unwrap_or_default();
    let manifest = json!({
        "id": id,
        "name": spec["name"].as_str().unwrap_or(id),
        "version": spec["version"].as_str().unwrap_or("1.0.0"),
        "api": "0.1",
        "runtime": "js",
        "entry": "src/main.js",
        "permissions": strings("permissions"),
        "claims": strings("claims"),
        "net": strings("net"),
        "exports": exports,
    });
    let text = manifest.to_string();
    let m = api::manifest::parse(text.as_bytes(), api::manifest::Reader::Player)
        .map_err(|e| format!("fakeMod(\"{id}\"): its manifest: {e}"))?;
    Ok((m, manifest))
}

/// The engine the services' frame is given: the game's own, and the stand-ins' exports and deliveries handed to the
/// test's runtime.
pub struct Beside<'a> {
    inner: &'a mut QuickJsHost,
    game: &'a Rc<RefCell<Game>>,
    /// The stand-ins that run.
    stand_ins: Vec<ModId>,
    /// What answers queued for a stand-in are charged to (it has no heap of its own).
    heap: Arc<HeapCounter>,
}

/// A test's code in one of the stand-ins' calls runs this long at most (the test's own budget, as its steps).
const STAND_IN_NS: i64 = 10_000_000_000;

impl<'a> Beside<'a> {
    /// The game's engine, with the stand-ins of `game` that run now.
    pub fn new(inner: &'a mut QuickJsHost, game: &'a Rc<RefCell<Game>>) -> Self {
        let stand_ins = game
            .borrow()
            .stand_ins
            .iter()
            .filter(|s| s.side == Side::Running)
            .map(|s| ModId::new(s.id.as_str()))
            .collect();
        Self { inner, game, stand_ins, heap: HeapCounter::new(HEAP_LIMIT) }
    }

    fn stands_in(&self, id: &ModId) -> bool {
        self.stand_ins.contains(id)
    }
}

fn to_j(v: &Value) -> J {
    match v {
        Value::Json(j) => j.to_value().unwrap_or(J::Null),
        Value::String(s) => J::String(s.clone()),
        Value::Bool(b) => J::Bool(*b),
        Value::Int(n) => json!(n),
        Value::Number(n) => json!(n),
        Value::List(l) => J::Array(l.iter().map(to_j).collect()),
        _ => J::Null,
    }
}

impl ScriptHost for Beside<'_> {
    fn site_runtime(&mut self, code: api::script::SiteCode) -> Result<Arc<dyn api::script::SiteRuntime>, String> {
        self.inner.site_runtime(code)
    }
    fn start(&mut self, main: &MainThread, services: &mut Services, m: &ScriptMod) -> Result<(), StartError> {
        self.inner.start(main, services, m)
    }
    fn frame_begin(&mut self, main: &MainThread, frame: u64) {
        self.inner.frame_begin(main, frame);
    }
    fn fire(&mut self, main: &MainThread, services: &mut Services, event: u16, payload: &Value, to: Option<&ModId>) {
        self.inner.fire(main, services, event, payload, to);
    }
    fn settle(&mut self, main: &MainThread, services: &mut Services) {
        self.inner.settle(main, services);
    }
    fn frame_end(&mut self, main: &MainThread) {
        self.inner.frame_end(main);
    }
    fn stop(&mut self, main: &MainThread, id: &ModId, why: &str) {
        self.inner.stop(main, id, why);
    }
    fn reap(&mut self, main: &MainThread) -> Vec<(ModId, api::script::Stop)> {
        self.inner.reap(main)
    }
    fn fire_handle(&mut self, main: &MainThread, services: &mut Services, event: u16, handle: Handle, payload: &Value) {
        self.inner.fire_handle(main, services, event, handle, payload);
    }
    fn filter(&mut self, main: &MainThread, services: &mut Services, filter: u16, draft: Value) -> Option<Value> {
        self.inner.filter(main, services, filter, draft)
    }
    fn filter_subscribed(&self, filter: u16) -> usize {
        self.inner.filter_subscribed(filter)
    }
    fn subscriptions(&self, event: u16) -> Vec<(ModId, Option<Value>)> {
        self.inner.subscriptions(event)
    }
    fn call_kept(
        &mut self,
        main: &MainThread,
        services: &mut Services,
        id: &ModId,
        cb: CallbackId,
        args: &[Value],
        at: &str,
    ) -> Option<Value> {
        self.inner.call_kept(main, services, id, cb, args, at)
    }
    fn call_kept_long(
        &mut self,
        main: &MainThread,
        services: &mut Services,
        id: &ModId,
        cb: CallbackId,
        args: &[Value],
        at: &str,
        budget_ns: i64,
    ) -> Option<Value> {
        self.inner.call_kept_long(main, services, id, cb, args, at, budget_ns)
    }
    fn callback_live(&self, id: &ModId, cb: CallbackId) -> bool {
        self.inner.callback_live(id, cb)
    }
    fn release_callback(&mut self, id: &ModId, cb: CallbackId) {
        self.inner.release_callback(id, cb);
    }
    fn hook_filter(
        &mut self,
        main: &MainThread,
        services: &mut Services,
        id: &ModId,
        cb: CallbackId,
        draft: Value,
        answer: bool,
        at: &str,
    ) -> Option<(Value, Option<bool>)> {
        self.inner.hook_filter(main, services, id, cb, draft, answer, at)
    }
    fn fault_mod(&mut self, main: &MainThread, id: &ModId, at: &str, what: &str) {
        self.inner.fault_mod(main, id, at, what);
    }
    fn deliver(&mut self, main: &MainThread, services: &mut Services, id: &ModId, kind: &str, args: &[Value]) {
        if !self.stands_in(id) {
            self.inner.deliver(main, services, id, kind, args);
            return;
        }
        let info = json!({ "id": id.as_str(), "kind": kind, "args": args.iter().map(to_j).collect::<Vec<_>>() });
        self.inner.tests_step(main, services, "deliver", &info.to_string(), STAND_IN_NS);
    }
    fn caller_left_ns(&self, id: &ModId) -> i64 {
        // (a stand-in calls no one: what the test's functions ask of other mods is not theirs)
        self.inner.caller_left_ns(id)
    }
    fn export_call(&mut self, main: &MainThread, services: &mut Services, call: &ExportCall<'_>) -> ExportOutcome {
        if !self.stands_in(call.callee) {
            return self.inner.export_call(main, services, call);
        }
        let info = json!({
            "key": call.key, "caller": call.caller.as_str(), "callee": call.callee.as_str(), "name": call.name,
            "args": call.args.to_value().unwrap_or(J::Array(Vec::new())),
        });
        self.inner.tests_step(main, services, "export", &info.to_string(), STAND_IN_NS);
        let mut g = self.game.borrow_mut();
        let Some(at) = g.answers.iter().position(|a| a.0 == call.key) else { return ExportOutcome::Pending };
        let (_, callee, _, answer) = g.answers.remove(at);
        ExportOutcome::Answered(answer_of(&callee, call.name, answer))
    }
    fn settle_now(
        &mut self,
        main: &MainThread,
        services: &mut Services,
        id: &ModId,
        promise: u64,
        result: Result<Value, ApiError>,
    ) -> bool {
        self.inner.settle_now(main, services, id, promise, result)
    }
    fn charge_ns(&mut self, id: &ModId, ns: i64) {
        self.inner.charge_ns(id, ns);
    }
    fn heap_charge(&self, id: &ModId, bytes: usize) -> Option<HeapCharge> {
        if self.stands_in(id) {
            return HeapCharge::take(&self.heap, bytes);
        }
        self.inner.heap_charge(id, bytes)
    }
    fn workers(&mut self, main: &MainThread, services: &mut Services) {
        self.inner.workers(main, services);
    }
    fn take_kept(&mut self, id: &ModId) -> Vec<(String, Result<Json, String>)> {
        self.inner.take_kept(id)
    }
    fn stopped(&self, id: &ModId) -> bool {
        if self.stands_in(id) {
            return false;
        }
        self.inner.stopped(id)
    }
}

/// A stand-in's answer as the caller gets it: its value copied, or what it threw (`ModCallError` `threw`, as the
/// engine says an export's throw).
pub fn answer_of(callee: &str, name: &str, answer: Result<J, String>) -> Result<Json, ApiError> {
    match answer {
        Ok(v) => Json::from_value(&v).map_err(|e| {
            ApiError::mod_call(callee, "value", format!("{callee}'s {name} answered with no value: {}", e.message))
        }),
        Err(what) => Err(ApiError::mod_call(callee, "threw", format!("{callee}'s {name} threw: {what}"))),
    }
}

/// A call host for what the fake game asks of the services in a stand-in's name (its events, its registry entries):
/// it makes no promise, and its heap holds what it sends.
struct StandInHost(Arc<HeapCounter>);

impl CallHost for StandInHost {
    fn promise(&mut self) -> api::call::Promise {
        unreachable!("a stand-in's asks make no promise")
    }
    fn call_now(&mut self, _cb: CallbackId) -> api::error::ApiResult<Value> {
        Err(ApiError::context("a stand-in's asks pass no function"))
    }
    fn keep(&mut self, _cb: CallbackId) {}
    fn release(&mut self, _cb: CallbackId) {}
    fn charge(&mut self, bytes: usize) -> Option<HeapCharge> {
        HeapCharge::take(&self.0, bytes)
    }
    fn fault(&mut self, at: &str, what: &str) {
        host_sys::log::warn(&format!("mods: a stand-in's {at}: {what}"));
    }
}

/// What the test asked of the stand-ins since the last step, done in their names (each refusal in the game's log, as
/// a mod's thrown error would be).
pub fn stand_in_asks(main: &MainThread, services: &mut Services, game: &Rc<RefCell<Game>>) {
    let asks: Vec<(String, Vec<StandInAsk>)> = game
        .borrow_mut()
        .stand_ins
        .iter_mut()
        .filter(|s| s.side == Side::Running)
        .map(|s| (s.id.clone(), std::mem::take(&mut s.asks)))
        .collect();
    let heap = HeapCounter::new(HEAP_LIMIT);
    for (id, asks) in asks {
        let mid = ModId::new(id.as_str());
        for ask in asks {
            let mut host = StandInHost(Arc::clone(&heap));
            let mut cx = CallCx::on_main(main, &mid, &mut host);
            let done = match ask {
                StandInAsk::Listen(full) => services.together_listen(&mut cx, &full, true).map(|_| ()),
                StandInAsk::Emit(name, data) => Json::from_value(&data)
                    .and_then(|d| services.together_emit(&mut cx, &name, &Value::Json(d)))
                    .map(|_| ()),
                StandInAsk::Add(handle, reg, entry) => Json::from_value(&entry)
                    .and_then(|e| services.together_reg_add(&mut cx, &reg, &Value::Json(e)))
                    .map(|n| {
                        if let Value::Int(n) = n
                            && let Ok(n) = u32::try_from(n)
                            && let Some(s) = game.borrow_mut().stand_ins.iter_mut().find(|s| s.id == id)
                        {
                            s.entries.push((handle, reg, n));
                        }
                    }),
                StandInAsk::Remove(handle) => {
                    let entry = {
                        let mut g = game.borrow_mut();
                        g.stand_ins.iter_mut().find(|s| s.id == id).and_then(|s| {
                            let at = s.entries.iter().position(|e| e.0 == handle)?;
                            Some(s.entries.remove(at))
                        })
                    };
                    match entry {
                        Some((_, reg, n)) => services.together_reg_remove(&mut cx, &reg, n).map(|_| ()),
                        None => Ok(()),
                    }
                }
                StandInAsk::Stop => {
                    services.mod_stopped(main, &mid);
                    if let Some(s) = game.borrow_mut().stand_ins.iter_mut().find(|s| s.id == id) {
                        s.side = Side::Stopped("the test stopped it".into());
                        s.entries.clear();
                    }
                    break;
                }
            };
            if let Err(e) = done {
                host_sys::log::warn(&format!("mods: {id} (a stand-in): {}", e.message));
            }
        }
    }
}

/// The stand-ins started, as the loader starts a mod: its manifest known, its permissions granted, its claims taken.
pub fn start_stand_ins(main: &MainThread, services: &mut Services, game: &Rc<RefCell<Game>>) {
    let starts: Vec<(ModId, Arc<ModManifest>)> = game
        .borrow()
        .stand_ins
        .iter()
        .filter(|s| s.side == Side::Waiting)
        .map(|s| (ModId::new(s.id.as_str()), Arc::clone(&s.manifest)))
        .collect();
    for (id, m) in starts {
        let names: Vec<String> = m.all_permissions().map(|(p, _)| p.to_string()).collect();
        let list = serde_json::to_string(&names).unwrap_or_else(|_| "[]".into());
        let grants: api::perms::Grants = m.all_permissions().map(|(p, _)| p.clone()).collect();
        services.perms.get_mut().listed(id.as_str(), Some(list.as_str()), false);
        services.mod_starting(main, &id, &m, &grants, false);
        let mut side = Side::Running;
        for claim in &m.claims {
            if let Err(e) = services.claims.get_mut().take(main, id.as_str(), claim) {
                services.mod_stopped(main, &id);
                side = Side::Failed(format!("its claim \"{claim}\": {}", e.message));
                break;
            }
        }
        if let Some(s) = game.borrow_mut().stand_ins.iter_mut().find(|s| s.id == id.as_str()) {
            s.side = side;
        }
    }
}

/// The lines a test gave for the stand-ins' logs (`modStats(id, { logs })`), each written once, in the frame it says.
pub fn stand_in_logs(game: &Rc<RefCell<Game>>) {
    let mut g = game.borrow_mut();
    let Game { stats, rings, .. } = &mut *g;
    for s in stats.iter_mut() {
        let id = ModId::new(s.id.as_str());
        for l in s.logs.drain(..) {
            let level = match l["level"].as_str() {
                Some("error") => api::services::LogLevel::Error,
                Some("warn") => api::services::LogLevel::Warn,
                Some("debug") => api::services::LogLevel::Debug,
                _ => api::services::LogLevel::Info,
            };
            rings.push_at(&id, level, l["text"].as_str().unwrap_or(""), l["frame"].as_i64().unwrap_or(0));
        }
    }
}

/// The numbers a test gave for one mod (`game.modStats`): `inspect()`'s, over the fake game's zeroes, and the log
/// lines a stand-in has.
#[derive(Debug, Default)]
pub struct GivenStats {
    /// The mod's id.
    pub id: String,
    /// The numbers, by `inspect()`'s names.
    pub numbers: serde_json::Map<String, J>,
    /// Log lines not yet written.
    pub logs: Vec<J>,
}

fn state_of(side: &Side) -> (&'static str, String) {
    match side {
        Side::Waiting => ("starting", String::new()),
        Side::Running => ("running", String::new()),
        Side::Off => ("off", "the player switched it off".into()),
        Side::Stopped(why) => ("stopped", why.clone()),
        Side::Failed(why) => ("failed", why.clone()),
        Side::NotLoaded(why) => ("off", why.clone()),
    }
}

/// What `inspect()` reads: a row for each mod of the game (the system mods first, then the player's in load order),
/// its state as the game knows it, its faults, and the numbers the test gave (the fake game times nothing).
pub fn view(g: &Game, services: &Services, scripts: &QuickJsHost) -> InspectView {
    let mut rows = Vec::new();
    let mut row = |id: &str, m: &ModManifest, system: bool, side: Side, can_reload: bool| {
        let mid = ModId::new(id);
        let running = side == Side::Running && services.runs(&mid);
        let script = running.then(|| {
            let st = scripts.stats(&mid);
            ScriptNumbers {
                faults: st.as_ref().map_or(0, |s| s.faults),
                last_fault: st.map(|s| s.last_error).unwrap_or_default(),
                heap_limit: HEAP_LIMIT,
                ..ScriptNumbers::default()
            }
        });
        let (state, why) = state_of(&side);
        let given = g.stats.iter().find(|s| s.id == id).map(|s| s.numbers.clone());
        rows.push(InspectRow {
            id: id.to_owned(),
            name: m.name.clone(),
            version: m.version.to_string(),
            system,
            required: m.system.as_ref().is_some_and(|s| s.required),
            state,
            why,
            live: true,
            can_restart: matches!(side, Side::Stopped(_) | Side::Failed(_)),
            can_reload: can_reload && !system && m.runtime.is_some(),
            script,
            given,
        });
    };
    let own = match (&g.started, &g.stopped) {
        (_, Some(why)) => Side::Stopped(why.clone()),
        (Some(Ok(())), None) => Side::Running,
        (Some(Err(why)), None) => Side::Failed(why.clone()),
        (None, None) => Side::Waiting,
    };
    for s in &g.systems {
        let side = if s.off {
            Side::Off
        } else if services.runs(&ModId::new(s.id.as_str())) {
            Side::Running
        } else {
            Side::Stopped(String::new())
        };
        row(&s.id, &s.manifest, true, side, false);
    }
    if g.system {
        row(&g.id, &g.manifest, true, own.clone(), false);
    }
    for s in &g.stand_ins {
        row(&s.id, &s.manifest, false, s.side.clone(), false);
    }
    for a in g.added.iter().filter(|a| !a.after(&g.id)) {
        row(&a.id, &a.manifest, false, a.side.clone(), true);
    }
    if !g.system {
        row(&g.id, &g.manifest, false, own, true);
    }
    for a in g.added.iter().filter(|a| a.after(&g.id)) {
        row(&a.id, &a.manifest, false, a.side.clone(), true);
    }
    InspectView {
        budget: InspectBudget {
            callback_ms: ms(CALLBACK_NS),
            frame_warn_ms: ms(MOD_FRAME_WARN_NS),
            frame_fault_ms: ms(MOD_FRAME_FAULT_NS),
            all_warn_ms: ms(ALL_FRAME_WARN_NS),
            heap_bytes: HEAP_LIMIT,
        },
        rows,
    }
}

#[allow(clippy::cast_precision_loss)]
fn ms(ns: i64) -> f64 {
    ns as f64 / 1e6
}

impl AddedMod {
    /// It starts after the tested mod: it depends on it.
    #[must_use]
    pub fn after(&self, tested: &str) -> bool {
        self.manifest.dependencies.iter().any(|d| d.id == tested)
    }
}

/// What a system mod asked of the loader this frame (`restart`, `setEnabled`, `reload`), as `game.controls` lists
/// them: the fake game switches nothing itself.
pub fn take_controls(services: &Services, game: &Rc<RefCell<Game>>) {
    use api::services::inspect::ControlAsk;
    let asks = services.inspect_take_asks();
    let mut g = game.borrow_mut();
    for a in asks {
        g.controls.push(match a {
            ControlAsk::Restart(id) => json!({ "op": "restart", "id": id }),
            ControlAsk::SetEnabled(id, on) => json!({ "op": "setEnabled", "id": id, "on": on }),
            ControlAsk::Reload(id) => json!({ "op": "reload", "id": id }),
        });
    }
}

/// The fields `game.modStats` takes, by `inspect()`'s names (`logs` apart: a stand-in's log lines).
const STATS: &[&str] = &[
    "frameMs",
    "averageMs",
    "maxMs",
    "history",
    "warnings",
    "faults",
    "heapBytes",
    "gcMs",
    "gcRuns",
    "subscriptions",
    "ui",
    "claims",
    "lastFault",
    "lastBreakdown",
    "lastSlow",
    "native",
    "logs",
];

/// A number of a given record, 0 when left out.
fn num(v: &J, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

/// `lastSlow` as the host makes it, from what a test gave: what is left out worked out as the host does (the API's
/// time the calls' sum, its own JavaScript the rest of the wall clock).
fn last_slow(s: &J) -> J {
    let calls: Vec<J> = s["calls"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            json!({ "name": c["name"].as_str().unwrap_or(""), "ms": num(c, "ms"), "cpuMs": num(c, "cpuMs"),
                    "count": c["count"].as_u64().unwrap_or(1) })
        })
        .collect();
    let api_ms = s["apiMs"].as_f64().unwrap_or_else(|| calls.iter().map(|c| num(c, "ms")).sum());
    let api_cpu_ms = s["apiCpuMs"].as_f64().unwrap_or_else(|| calls.iter().map(|c| num(c, "cpuMs")).sum());
    let api_calls =
        s["apiCalls"].as_u64().unwrap_or_else(|| calls.iter().map(|c| c["count"].as_u64().unwrap_or(0)).sum());
    let cpu = num(s, "cpuMs");
    let wall = s["wallMs"].as_f64().unwrap_or(cpu);
    let gc = num(s, "gcMs");
    let own = s["ownMs"].as_f64().unwrap_or_else(|| (wall - api_ms - gc).max(0.0));
    json!({
        "frame": s["frame"].as_u64().unwrap_or(0), "faulted": s["faulted"].as_bool().unwrap_or(false), "cpuMs": cpu,
        "wallMs": wall, "apiMs": api_ms, "apiCpuMs": api_cpu_ms, "kernelMs": num(s, "kernelMs"),
        "apiCalls": api_calls, "calls": calls, "gcMs": gc,
        "gcRuns": s["gcRuns"].as_u64().unwrap_or(0), "ownMs": own,
        "pageFaults": s["pageFaults"].as_u64().map_or(J::Null, |n| json!(n)),
    })
}

/// `native` as the host makes it, what is left out 0 (and on).
fn native(n: &J) -> J {
    json!({
        "frameMs": num(n, "frameMs"), "averageMs": num(n, "averageMs"), "maxMs": num(n, "maxMs"),
        "sitesMs": num(n, "sitesMs"), "siteCalls": n["siteCalls"].as_u64().unwrap_or(0), "totalMs": num(n, "totalMs"),
        "on": n["on"].as_bool().unwrap_or(true),
    })
}

/// Whether `id` is one of the game's mods: the tested one, a system mod beside it, an added one, a stand-in.
fn is_mod(g: &Game, id: &str) -> bool {
    g.id == id
        || g.systems.iter().any(|m| m.id == id)
        || g.added.iter().any(|m| m.id == id)
        || g.stand_ins.iter().any(|m| m.id == id)
}

fn str_arg<'a>(a: &'a J, k: &str, what: &str) -> Result<&'a str, String> {
    a[k].as_str().ok_or_else(|| format!("{what} is a string"))
}

/// The fake game's calls of the mods beside the tested one (`fakeMod`, `addMod`, `modStats`, `controls`, `system`),
/// `None` for another call.
pub fn call(g: &mut Game, op: &str, a: &J) -> Option<Result<J, String>> {
    let before = g.started.is_none();
    Some(match op {
        "system" => Ok(json!(g.system)),
        "controls" => Ok(J::Array(g.controls.clone())),
        "modStats" => mod_stats(g, a),
        "fakeMod" => fake_mod(g, a, before),
        "standIn" => stand_in(g, a),
        "standInAnswer" => {
            let Some(key) = a["key"].as_u64() else { return Some(Err("standInAnswer: the call's key".into())) };
            let answer = if a["ok"].as_bool() == Some(true) {
                Ok(a["value"].clone())
            } else {
                Err(a["error"].as_str().unwrap_or("an error").to_owned())
            };
            let callee = a["callee"].as_str().unwrap_or("").to_owned();
            let name = a["name"].as_str().unwrap_or("").to_owned();
            g.answers.push((key, callee, name, answer));
            Ok(J::Null)
        }
        "addMod" => add_mod(g, a, before),
        "added" => {
            let id = a["id"].as_str().unwrap_or("");
            let Some(m) = g.added.iter_mut().find(|m| m.id == id) else {
                return Some(Err(format!("no added mod {id:?}")));
            };
            match a["ask"].as_str() {
                Some("stop") => {
                    m.stop_wanted = true;
                    Ok(J::Null)
                }
                Some("granted") => Ok(json!(m.grants.iter().collect::<Vec<_>>())),
                Some("state") => Ok(json!(state_of(&m.side).0)),
                Some("notLoaded") => Ok(match &m.side {
                    Side::NotLoaded(why) => json!(why),
                    _ => J::Null,
                }),
                _ => Err("added: no such ask".into()),
            }
        }
        _ => return None,
    })
}

/// `modStats(id, stats)`: the numbers `inspect()` gives for the mod from now on, each over the last given.
fn mod_stats(g: &mut Game, a: &J) -> Result<J, String> {
    let id = str_arg(a, "id", "modStats(id, stats): the id")?.to_owned();
    if !is_mod(g, &id) {
        return Err(format!("modStats(\"{id}\"): no mod of this game's (the tested mod, an added one or a stand-in)"));
    }
    let Some(stats) = a["stats"].as_object() else { return Err("modStats(id, stats): stats is an object".into()) };
    if let Some(k) = stats.keys().find(|k| !STATS.contains(&k.as_str())) {
        return Err(format!("modStats: no number \"{k}\" ({})", STATS.join(", ")));
    }
    let at = match g.stats.iter().position(|s| s.id == id) {
        Some(i) => i,
        None => {
            g.stats.push(GivenStats { id: id.clone(), ..GivenStats::default() });
            g.stats.len() - 1
        }
    };
    let given = &mut g.stats[at];
    for (k, v) in stats {
        let v = match k.as_str() {
            "logs" => {
                given.logs.extend(v.as_array().cloned().unwrap_or_default());
                continue;
            }
            "lastSlow" if v.is_object() => last_slow(v),
            "native" if v.is_object() => native(v),
            "ui" => json!({ "nodes": v["nodes"].as_u64().unwrap_or(0), "ops": v["ops"].as_u64().unwrap_or(0) }),
            _ => v.clone(),
        };
        given.numbers.insert(k.clone(), v);
    }
    Ok(J::Null)
}

/// `fakeMod(id, spec)`: a stand-in, before the first frame. Its manifest's JSON.
fn fake_mod(g: &mut Game, a: &J, before: bool) -> Result<J, String> {
    let id = str_arg(a, "id", "fakeMod(id): the id")?.to_owned();
    if !before {
        return Err(format!("fakeMod(\"{id}\"): before the game starts (its first frames())"));
    }
    if is_mod(g, &id) {
        return Err(format!("fakeMod(\"{id}\"): the game has a mod of that id already"));
    }
    let (m, json) = stand_in_manifest(&id, &a["spec"])?;
    g.stand_ins.push(StandIn {
        id,
        manifest: Arc::new(m),
        side: Side::Waiting,
        asks: Vec::new(),
        entries: Vec::new(),
        handles: 0,
    });
    Ok(json)
}

/// A test's ask of a stand-in, at the next step (`add`: the entry's handle; `running`: whether it runs).
fn stand_in(g: &mut Game, a: &J) -> Result<J, String> {
    let id = a["id"].as_str().unwrap_or("");
    let Some(s) = g.stand_ins.iter_mut().find(|s| s.id == id) else { return Err(format!("no stand-in {id:?}")) };
    let ask = match a["ask"].as_str() {
        Some("running") => return Ok(json!(s.side == Side::Running)),
        Some("listen") => StandInAsk::Listen(str_arg(a, "full", "on(fullName): the event's full name")?.to_owned()),
        Some("emit") => {
            StandInAsk::Emit(str_arg(a, "name", "emit(name): the event's name")?.to_owned(), a["data"].clone())
        }
        Some("add") => {
            s.handles = s.handles.wrapping_add(1);
            let reg = str_arg(a, "registry", "addEntry(registry): the registry's name")?.to_owned();
            s.asks.push(StandInAsk::Add(s.handles, reg, a["entry"].clone()));
            return Ok(json!(s.handles));
        }
        Some("remove") => StandInAsk::Remove(a["handle"].as_u64().and_then(|h| u32::try_from(h).ok()).unwrap_or(0)),
        Some("stop") => StandInAsk::Stop,
        _ => return Err("standIn: no such ask".into()),
    };
    s.asks.push(ask);
    Ok(J::Null)
}

/// `addMod(dir, options)`: a mod from its folder (relative to the tested mod's), before the first frame: its id,
/// folder and manifest.
fn add_mod(g: &mut Game, a: &J, before: bool) -> Result<J, String> {
    let dir = str_arg(a, "dir", "addMod(dir): the folder")?;
    if !before {
        return Err(format!("addMod(\"{dir}\"): before the game starts (its first frames())"));
    }
    let root = g.root.join(dir);
    let root = std::fs::canonicalize(&root).map_err(|e| format!("addMod(\"{dir}\"): {}: {e}", root.display()))?;
    let file = api::manifest::file::read(&root, usize::MAX)
        .map_err(|e| format!("addMod(\"{dir}\"): {e}"))?
        .ok_or_else(|| format!("addMod(\"{dir}\"): {}: no mod.toml", root.display()))?;
    let path = file.path.clone();
    let text = file.json().map_err(|e| format!("addMod(\"{dir}\"): {e}"))?;
    let m = api::manifest::parse(&text, api::manifest::Reader::Player)
        .map_err(|e| format!("addMod(\"{dir}\"): {}: {e}", path.display()))?;
    if is_mod(g, &m.id) {
        return Err(format!("addMod(\"{dir}\"): the game has a mod {} already", m.id));
    }
    let o = &a["options"];
    let grants = match o["grant"].as_array() {
        Some(list) => list.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect(),
        None => super::session::default_grants(&m),
    };
    let off = o["off"].as_bool() == Some(true);
    let json = serde_json::from_slice::<J>(&text).unwrap_or(J::Null);
    let out = json!({ "id": m.id, "modDir": root.to_string_lossy(), "manifest": json });
    g.added.push(AddedMod {
        id: m.id.clone(),
        root,
        manifest: Arc::new(m),
        grants,
        settings_waiting: Vec::new(),
        side: if off { Side::Off } else { Side::Waiting },
        stop_wanted: false,
    });
    Ok(out)
}
