//! How the loader runs script mods without depending on an interpreter: the `script` crate implements
//! [`ScriptHost`], and `longshot-game` hands it to the runtime.

use game_sites::MainThread;

use crate::call::{HeapCharge, ModId};
use crate::error::ApiError;
use crate::services::Services;
use crate::value::{CallbackId, Handle, Json, Value};

/// A script mod the loader starts: its id, its folder and its entry module, and its manifest's text.
#[derive(Debug, Clone)]
pub struct ScriptMod {
    /// Its id.
    pub id: ModId,
    /// Its folder: modules are read from it only.
    pub root: std::path::PathBuf,
    /// Its entry module, a path inside the folder.
    pub entry: String,
    /// Whether it is a system mod the build's table trusts (its faults are logged as errors).
    pub system: bool,
}

/// Why a script mod did not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct StartError(pub String);

/// A mod's content module, as the content stage runs it ([`crate::loader::Loader::content_stage`]).
#[derive(Debug, Clone)]
pub struct ContentModule<'a> {
    /// The mod's id.
    pub id: &'a ModId,
    /// Its folder: modules are read from it only.
    pub root: &'a std::path::Path,
    /// The module (mod.toml's `"content"`), a path inside the folder.
    pub module: &'a str,
    /// Whether it is a system mod the build's table trusts.
    pub system: bool,
}

/// The engine side of the content stage: a content module run once, in a runtime of its own (the content context:
/// no game, no frames, no events), the services lent for the run and no main thread. The `script` crate implements
/// it; the stage runs on the host's main thread before the game's first instruction.
pub trait ContentRunner {
    /// Runs the module: its runtime made, its entry run within the entry budget, the runtime let go. `Err` with why
    /// it failed (it threw, it was stopped, it could not be made).
    fn run(&mut self, services: &Services, m: &ContentModule<'_>) -> Result<(), String>;
}

/// What a mod's handlers need to run at hits (`src/sites.ts`, docs/dev/reference/hooks.md#the-site-runtime): its
/// code, its snapshot and what it may reach.
#[derive(Debug, Clone)]
pub struct SiteCode {
    /// The mod.
    pub id: ModId,
    /// Its `src/sites.ts`'s text.
    pub source: String,
    /// Its snapshot's layout and cell (none: its handlers' snapshot is empty).
    pub layout: game_sites::snapshot::Layout,
    /// Its snapshot's cell.
    pub snap: Option<game_sites::snapshot::SnapshotId>,
    /// Whether its handlers may read and write fields through pointers (`hooks.unsafe`): `fields` in a handler.
    pub fields: bool,
}

/// A mod's site runtime: its handlers, run on each game thread that hits their sites in a small interpreter of its
/// own, made on first use there.
pub trait SiteRuntime: Send + Sync {
    /// The sites its handlers are at.
    fn sites(&self) -> Vec<game_sites::SiteId>;
    /// A hit of `site`: its handler run on the hit's registers (in budget, its draft applied; else nothing changed).
    fn hit(&self, site: game_sites::SiteId, cx: &mut game_sites::SiteCx<'_, '_>);
    /// Its handlers are let go: each thread's interpreter of it is freed at that thread's next hit of any mod's.
    fn retire(&self);
}

/// The engine side of script mods, as the loader drives it, all on the main thread.
pub trait ScriptHost {
    /// A mod's site runtime made from its `src/sites.ts` (its handlers' code checked and their sites read). `Err`
    /// with what is wrong; a host with no site runtime refuses every mod that has handlers.
    fn site_runtime(&mut self, code: SiteCode) -> Result<std::sync::Arc<dyn SiteRuntime>, String> {
        Err(format!("{}: this host runs no handlers at hits (src/sites.ts)", code.id))
    }

    /// Starts a mod: its runtime made and its entry run within its budget.
    fn start(&mut self, main: &MainThread, services: &mut Services, m: &ScriptMod) -> Result<(), StartError>;
    /// A reload's check of a mod's new code before its running instance is stopped: each TypeScript module of its
    /// folder compiled (not run). `Err` with the first error ("src/main.ts:3:7: <message>"): the old instance keeps
    /// running. The default checks nothing.
    fn check(&mut self, m: &ScriptMod) -> Result<(), String> {
        let _ = m;
        Ok(())
    }
    /// The frame begins: the budgets of a frame start.
    fn frame_begin(&mut self, main: &MainThread, frame: u64);
    /// An event fired, to every running mod subscribed (or only `to`'s), in load order.
    fn fire(&mut self, main: &MainThread, services: &mut Services, event: u16, payload: &Value, to: Option<&ModId>);
    /// The answers settled since the last frame handed to their scripts.
    fn settle(&mut self, main: &MainThread, services: &mut Services);
    /// The frame ends: the garbage collector, the frame's budget, the published numbers.
    fn frame_end(&mut self, main: &MainThread);
    /// Stops a mod; its runtime is destroyed outside its own callbacks.
    fn stop(&mut self, main: &MainThread, id: &ModId, why: &str);
    /// The mods that stopped themselves (faults) since the last call, with why.
    fn reap(&mut self, main: &MainThread) -> Vec<(ModId, Stop)>;

    // ---- what the services' frame needs of the engine ----
    //
    // Each has a default that does nothing, so an engine that has not taken them yet still builds; the services then
    // see no subscriber and no live callback, and their watches stay off.

    /// An event of one handle (an `Action`'s `pressed`): only that handle's subscribers, mod by mod in load order.
    fn fire_handle(&mut self, main: &MainThread, services: &mut Services, event: u16, handle: Handle, payload: &Value) {
        let _ = (main, services, event, handle, payload);
    }

    /// A filter's round over a draft: each mod's subscribers in load order, then the exclusive one; the draft as the
    /// last left it, or `None` when one cancelled.
    fn filter(&mut self, main: &MainThread, services: &mut Services, filter: u16, draft: Value) -> Option<Value> {
        let _ = (main, services, filter);
        Some(draft)
    }

    /// Whether a running mod listens to an event now (a live subscription): a service makes no payload, and the host
    /// calls nothing, for an event no one listens to. `true` by default (a host that does not say).
    fn listened(&self, event: u16) -> bool {
        let _ = event;
        true
    }

    /// How many live subscriptions a filter has, all mods together.
    fn filter_subscribed(&self, filter: u16) -> usize {
        let _ = filter;
        0
    }

    /// Each running mod's live subscription to an event (a mod once per subscription), with the filter it gave
    /// (`None`: none): what a service watches the game for.
    fn subscriptions(&self, event: u16) -> Vec<(ModId, Option<Value>)> {
        let _ = event;
        Vec::new()
    }

    /// A kept callback of a mod's (a timer's, a hook's listener, an answer hook) called now with `args`, under the
    /// callback budget (`at` names it in a fault): its result, or `None` when it is gone, threw or ran out of time
    /// (the engine faults the mod as for any callback).
    fn call_kept(
        &mut self,
        main: &MainThread,
        services: &mut Services,
        id: &ModId,
        cb: CallbackId,
        args: &[Value],
        at: &str,
    ) -> Option<Value> {
        let _ = (main, services, id, cb, args, at);
        None
    }

    /// A kept callback called as [`ScriptHost::call_kept`] calls it, but under `budget_ns` in place of the callback
    /// budget and with its time not counted in the mod's frame (a mod's first UI flush: part of its start, as its
    /// entry module is).
    #[allow(clippy::too_many_arguments)]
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
        let _ = budget_ns;
        self.call_kept(main, services, id, cb, args, at)
    }

    /// Whether a mod's callback is still kept (its subscription not ended).
    fn callback_live(&self, id: &ModId, cb: CallbackId) -> bool {
        let _ = (id, cb);
        false
    }

    /// A mod's kept callback let go: never called again.
    fn release_callback(&mut self, id: &ModId, cb: CallbackId) {
        let _ = (id, cb);
    }

    /// A hook site's filter listener (`claysong/hooks`, a serial filter told in place) called now with `draft` (a
    /// record of the site's named arguments) sealed and `answer`, the answer so far, as its second argument, under the
    /// callback budget (`at` names it in a fault): the draft as the listener left it, and its answer (`None`: it
    /// returned nothing or null, passing the answer on). `None` when it is gone, threw, ran out of time, or left a
    /// draft that is no plain record (the engine faults the mod as for any callback).
    #[allow(clippy::too_many_arguments)]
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
        let _ = (main, services, id, cb, draft, answer, at);
        None
    }

    /// A fault of a mod's that its call did not throw (a hook filter's draft with a field of another type), counted
    /// as a thrown error is: `at` names where, `what` what.
    fn fault_mod(&mut self, main: &MainThread, id: &ModId, at: &str, what: &str) {
        let _ = (main, id, at, what);
    }

    /// What arrives for a mod (another mod's event, a registry's change, a socket's message) delivered to the
    /// together source's `onDeliver`: `kind` and the values.
    fn deliver(&mut self, main: &MainThread, services: &mut Services, id: &ModId, kind: &str, args: &[Value]) {
        let _ = (main, services, id, kind, args);
    }

    // ---- the together step: calls, answers and deliveries across two runtimes on one thread ----
    //
    // The together service holds no borrow of its own across these.

    /// What is left of a mod's budget for what it asks of other mods: min(`CALLBACK_NS`, `MOD_FRAME_FAULT_NS` - its
    /// frame's time), 0 when spent (or when it is not running).
    fn caller_left_ns(&self, id: &ModId) -> i64 {
        let _ = id;
        0
    }

    /// An export called in the callee's runtime, under `budget_ns`, with `caller` set; its time moved from the
    /// callee's frame to the caller's, and a fault for time or memory (in the call or in its answer's conversion, at
    /// least 1 ms left for that) charged to the caller ("a call of another mod's export").
    fn export_call(&mut self, main: &MainThread, services: &mut Services, call: &ExportCall<'_>) -> ExportOutcome {
        let _ = (main, services, call);
        ExportOutcome::NotRunning
    }

    /// A promise of `id`'s settled now (a `Value::Json` parsed in its runtime, `Value::Bytes` made a `Uint8Array`),
    /// its reactions run under the callback budget. `false`: `id` is not running.
    fn settle_now(
        &mut self,
        main: &MainThread,
        services: &mut Services,
        id: &ModId,
        promise: u64,
        result: Result<Value, ApiError>,
    ) -> bool {
        let _ = (main, services, id, promise, result);
        false
    }

    /// `ns` of CPU time moved onto `id`'s frame (what the step spent on its behalf: an emit's copies).
    fn charge_ns(&mut self, id: &ModId, ns: i64) {
        let _ = (id, ns);
    }

    /// `bytes` counted against a running mod's heap (an answer queued for it), `None` when they do not fit or the mod
    /// is not running.
    fn heap_charge(&self, id: &ModId, bytes: usize) -> Option<HeapCharge> {
        let _ = (id, bytes);
        None
    }

    /// What every running mod's workers posted, and their faults and exits, delivered (the together step's).
    fn workers(&mut self, main: &MainThread, services: &mut Services) {
        let _ = (main, services);
    }

    // ---- hot reload ----

    /// The values a running mod gave `dev.keep`, by key, taken as JSON as the instance holds them now (a getter runs
    /// under the callback budget): `Err` with why for one that cannot be JSON (it keeps its last copy). The loader's,
    /// as it stops the mod for a reload.
    fn take_kept(&mut self, id: &ModId) -> Vec<(String, Result<Json, String>)> {
        let _ = id;
        Vec::new()
    }

    /// Whether a mod has stopped (its faults, or it stopped itself) and waits for the reap, or does not run at all.
    fn stopped(&self, id: &ModId) -> bool {
        let _ = id;
        false
    }
}

/// One export's call, as the together step hands it to the engine.
#[derive(Debug, Clone, Copy)]
pub struct ExportCall<'a> {
    /// The mod that calls (`claysong/mods` `caller()` while the export runs).
    pub caller: &'a ModId,
    /// The mod whose export it is.
    pub callee: &'a ModId,
    /// The export's name.
    pub name: &'a str,
    /// The arguments, a JSON array (at most 16).
    pub args: &'a Json,
    /// Names the call while its answer is a pending promise: its reactions answer through
    /// [`Services::together_answer`] with it.
    pub key: u64,
    /// The caller's budget for it ([`ScriptHost::caller_left_ns`]).
    pub budget_ns: i64,
}

/// What an export's call came to.
#[derive(Debug, Clone, PartialEq)]
pub enum ExportOutcome {
    /// It answered now: its value as JSON, or the error the caller's promise is rejected with.
    Answered(Result<Json, ApiError>),
    /// It answered with a promise still pending: its reactions answer with the call's key.
    Pending,
    /// The callee is not running.
    NotRunning,
}

/// Why a mod's runtime stopped, as the reap tells it: its reason as the log and the Mods tab say it, and, when its
/// faults stopped it, those faults as fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stop {
    /// The reason, in words.
    pub why: String,
    /// Its faults stopped it (`None`: another stop, a switch, its own, a hang).
    pub faults: Option<FaultStop>,
}

/// A stop after the faults in a minute the runtime allows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FaultStop {
    /// Its faults in that minute.
    pub count: u32,
    /// Where the last one was (`claysong/ui flush`, `the frame`).
    pub at: String,
    /// What the last one was.
    pub what: String,
}

impl Stop {
    /// A stop for a reason in words, not by faults.
    #[must_use]
    pub fn plain(why: impl Into<String>) -> Self {
        Self { why: why.into(), faults: None }
    }
}
