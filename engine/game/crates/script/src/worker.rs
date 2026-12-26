//! `claysong/worker` (Modding API spec 7.4): a mod's workers. A worker is another interpreter of the same mod, made on
//! a thread of a small pool ([`WORKER_THREADS`] threads whatever the mods ask), with no game API: it imports
//! `claysong`, `claysong/log`, `claysong/worker`, `claysong/files` and its mod's own files. It talks to its mod by
//! messages, copied as the API's structured values (JSON's data, at most 1 MB, 64 waiting each way, 8 MB of them),
//! charged to its mod's heap while they wait. Its allocations count against its mod's heap.
//!
//! A worker runs in turns: its entry module first (under the entry's 1 s), then one message at a time, each under
//! [`WORKER_CALL_NS`]. A pool thread takes the worker that waited longest and has a turn to run, and no two threads run
//! one worker at once. Faults are counted as a mod's; at 3 in a minute the worker stops, and its mod hears both (its
//! `error` event). What a worker posts reaches its mod at the together step of the acquire phase ([`Pool::frame`]).
//!
//! The pool is owned by the host (`Arc`), not global: a mod's runtime reaches it through its thread's shared state.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use api::bindings::ApiServices;
use api::error::ErrorClass;
use api::{Context as Place, ModId};

use crate::bind::{self, values};
use crate::engine::{HeapCounter, Limits, RuntimeHost};
use crate::limits::{
    ENTRY_NS, WORKER_CALL_NS, WORKER_MESSAGE_BYTES, WORKER_QUEUE, WORKER_QUEUE_BYTES, WORKER_STACK, WORKER_THREADS,
    WORKERS,
};
use crate::qjs::sys::JS_PROP_ENUMERABLE;
use crate::qjs::{Detached, JsResult, Thrown, Val};
use crate::runtime::{ModState, ServiceHooks, Shared};
use crate::watchdog::InterruptHandle;

/// What a worker's runtime calls the API with (`claysong/log`, `claysong/files`): made on its pool thread for each
/// worker.
pub type WorkerServices = Arc<dyn Fn() -> Box<dyn ApiServices> + Send + Sync>;

/// What a message costs its mod's heap while it waits, beyond its bytes.
const MSG_COST: usize = 48;

static INSTANCES: AtomicU64 = AtomicU64::new(1);

/// A number no other runtime had: which mod owns a worker.
pub(crate) fn next_instance() -> u64 {
    INSTANCES.fetch_add(1, Ordering::Relaxed)
}

/// A worker's runtime and what it calls the API with, moved between the pool's threads.
struct WorkerRt {
    state: Rc<ModState>,
    services: Box<dyn ApiServices>,
}

/// What a turn needs of its worker, copied out of the lock.
#[derive(Clone)]
struct Spec {
    mod_id: ModId,
    label: String,
    root: std::path::PathBuf,
    system: bool,
    heap: Arc<HeapCounter>,
    path: String,
}

struct Worker {
    owner: u64,
    id: i32,
    spec: Spec,
    rt: Option<Detached<WorkerRt>>,
    interrupt: Option<InterruptHandle>,
    inbox: VecDeque<String>,
    outbox: VecDeque<String>,
    in_bytes: usize,
    out_bytes: usize,
    notes: Vec<(String, bool)>,
    last_turn: u64,
    started: bool,
    busy: bool,
    stop: bool,
    done: bool,
    abandoned: bool,
    told_done: bool,
}

impl Worker {
    fn cancel(&self) {
        if let Some(h) = &self.interrupt {
            h.interrupt();
        }
    }
}

#[derive(Default)]
struct PoolInner {
    workers: Vec<Worker>,
    threads: usize,
    turns: u64,
}

/// The workers of every mod, and the threads that run them.
pub struct Pool {
    inner: Mutex<PoolInner>,
    work: Condvar,
    idle: Condvar,
    tables: &'static bind::tables::Tables,
    natives: &'static [crate::natives::NativeSpec],
    services: WorkerServices,
}

impl Pool {
    /// A pool over the tables, its workers' API made by `services` on their threads.
    pub(crate) fn new(
        tables: &'static bind::tables::Tables,
        natives: &'static [crate::natives::NativeSpec],
        services: WorkerServices,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(PoolInner::default()),
            work: Condvar::new(),
            idle: Condvar::new(),
            tables,
            natives,
            services,
        })
    }

    fn lock(&self) -> MutexGuard<'_, PoolInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start_threads(self: &Arc<Self>, inner: &mut PoolInner) -> bool {
        while inner.threads < WORKER_THREADS {
            let me = Arc::clone(self);
            let ok = std::thread::Builder::new()
                .name("script worker".into())
                .stack_size(WORKER_STACK)
                .spawn(move || me.run())
                .is_ok();
            if !ok {
                break;
            }
            inner.threads += 1;
        }
        inner.threads > 0
    }

    fn run(self: Arc<Self>) {
        let mut g = self.lock();
        loop {
            // (round robin: of the workers with a turn to run, the one whose last turn is oldest)
            let pick = g
                .workers
                .iter()
                .enumerate()
                .filter(|(_, w)| !w.busy && !w.done && !w.stop && (!w.started || !w.inbox.is_empty()))
                .min_by_key(|(_, w)| w.last_turn)
                .map(|(i, _)| i);
            let Some(i) = pick else {
                g = self.work.wait(g).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            g.turns += 1;
            let turns = g.turns;
            let w = &mut g.workers[i];
            w.busy = true;
            w.last_turn = turns;
            let msg = if w.started { w.inbox.pop_front() } else { None };
            if let Some(m) = &msg {
                w.in_bytes -= m.len();
                w.spec.heap.uncharge(m.len() + MSG_COST);
            }
            w.started = true;
            let rt = w.rt.take();
            let (owner, id, spec) = (w.owner, w.id, w.spec.clone());
            drop(g);
            let (rt, note) = self.turn(rt, msg, &spec, owner, id);
            g = self.lock();
            let mut end = None;
            if let Some(w) = g.workers.iter_mut().find(|w| w.owner == owner && w.id == id) {
                w.busy = false;
                if let Some((text, stopped)) = note {
                    w.notes.push((text, stopped));
                    w.done |= stopped;
                }
                match rt {
                    Some(rt) if w.abandoned => end = Some(rt),
                    Some(rt) => w.rt = Some(rt),
                    None => w.done = true,
                }
            }
            if let Some(rt) = end {
                // (its mod went during the turn: ended here, on its own thread)
                g.workers.retain(|w| !(w.owner == owner && w.id == id));
                drop(g);
                rt.0.state.destroy();
                drop(rt);
                host_sys::log::info(&format!("script runtime: {} ended its turn after its mod had gone", spec.label));
                g = self.lock();
            }
            self.idle.notify_all();
        }
    }

    /// One turn, outside the lock: the entry (no runtime yet), or one message.
    fn turn(
        self: &Arc<Self>,
        rt: Option<Detached<WorkerRt>>,
        msg: Option<String>,
        spec: &Spec,
        owner: u64,
        id: i32,
    ) -> (Option<Detached<WorkerRt>>, Option<(String, bool)>) {
        let Some(Detached(wr)) = rt else {
            let shared = Shared::new(self.tables, self.natives, Box::new(ServiceHooks), Arc::default());
            *shared.pool.borrow_mut() = Some(Arc::clone(self));
            shared.worker.set(Some((owner, id)));
            let host = RuntimeHost {
                id: spec.mod_id.clone(),
                label: spec.label.clone(),
                root: spec.root.clone(),
                context: Place::Worker,
                system: spec.system,
                heap: Some(Arc::clone(&spec.heap)),
            };
            let services = (self.services)();
            let made = shared.services.lend(&*services, || {
                let m = crate::runtime::make(host, &Limits::default(), &shared).map_err(|e| e.to_string())?;
                // (its runtime is the worker's before its entry runs: its mod may stop it meanwhile)
                {
                    let mut g = self.lock();
                    if let Some(w) = g.workers.iter_mut().find(|w| w.owner == owner && w.id == id) {
                        w.interrupt = Some(m.interrupt_handle());
                        if w.stop {
                            w.cancel();
                        }
                    }
                }
                match m.run_entry(&spec.path, ENTRY_NS) {
                    Ok(()) => Ok(m),
                    Err(why) => {
                        m.destroy();
                        Err(why)
                    }
                }
            });
            return match made {
                Ok(state) => (Some(Detached(WorkerRt { state, services })), None),
                Err(why) => {
                    host_sys::log::warn(&format!("script runtime: {} did not start: {why}", spec.label));
                    (None, Some((format!("the worker {} did not start: {why}", spec.path), true)))
                }
            };
        };
        let Some(msg) = msg else { return (Some(Detached(wr)), None) };
        let m = Rc::clone(&wr.state);
        let faults = m.faults_total.get();
        m.shared.services.lend(&*wr.services, || {
            m.cx.update_stack_top();
            match m.cx.parse_json(&msg, "<message>") {
                Ok(v) => bind::deliver(&m, "parent-message", &[v]),
                Err(Thrown) => {
                    m.cx.clear_exception();
                    m.fault(crate::error::FaultKind::Host, "a message", "it could not be read (out of memory)");
                }
            }
        });
        let note = (m.faults_total.get() != faults || m.stopped.get()).then(|| {
            if m.stopped.get() { (m.stop_why.borrow().clone(), true) } else { (m.last_fault.borrow().clone(), false) }
        });
        (Some(Detached(wr)), note)
    }

    /// Stops a worker and waits for a turn that runs now to end (interrupted at its next check), then gives back its
    /// runtime and takes it off the list. Main thread.
    fn stop_and_remove(&self, owner: u64, id: i32) {
        let mut g = self.lock();
        loop {
            let Some(w) = g.workers.iter_mut().find(|w| w.owner == owner && w.id == id) else { return };
            w.stop = true;
            w.cancel();
            if !w.busy {
                let rt = w.rt.take();
                for msg in w.inbox.drain(..).chain(w.outbox.drain(..)) {
                    w.spec.heap.uncharge(msg.len() + MSG_COST);
                }
                g.workers.retain(|w| !(w.owner == owner && w.id == id));
                drop(g);
                if let Some(rt) = rt {
                    rt.0.state.cx.update_stack_top();
                    rt.0.state.destroy();
                }
                return;
            }
            g = self.idle.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The together step of the acquire phase, for one mod (on the main thread): what its workers posted and what went
    /// wrong delivered to it, and the workers that ended reaped.
    pub(crate) fn frame(&self, m: &ModState) {
        let owner = m.instance;
        let ids: Vec<i32> =
            self.lock().workers.iter().filter(|w| w.owner == owner && !w.abandoned).map(|w| w.id).collect();
        for id in ids {
            let (out, notes, done, told_done) = {
                let mut g = self.lock();
                let Some(w) = g.workers.iter_mut().find(|w| w.owner == owner && w.id == id) else { continue };
                let out: Vec<String> = w.outbox.drain(..).collect();
                for o in &out {
                    w.spec.heap.uncharge(o.len() + MSG_COST);
                }
                w.out_bytes = 0;
                (out, std::mem::take(&mut w.notes), (w.done || w.stop) && !w.busy, w.told_done)
            };
            if done {
                self.stop_and_remove(owner, id);
            }
            let cx = &m.cx;
            let live = || !m.stopped.get() && !told_done;
            for msg in &out {
                if !live() {
                    break;
                }
                match cx.parse_json(msg, "<message>") {
                    Ok(v) => bind::deliver(m, "worker-message", &[cx.int32(id), v]),
                    Err(Thrown) => cx.clear_exception(),
                }
            }
            for (text, stopped) in &notes {
                if !live() {
                    break;
                }
                if let Ok(t) = cx.string(text) {
                    bind::deliver(m, "worker-error", &[cx.int32(id), t, cx.bool(*stopped)]);
                }
            }
            if done && live() {
                bind::deliver(m, "worker-exit", &[cx.int32(id)]);
            }
        }
    }

    /// A mod's runtime goes: its workers stopped; one in a turn is cancelled and left to its thread, never waited for.
    pub(crate) fn gone(&self, owner: u64) {
        let ids: Vec<(i32, bool)> =
            self.lock().workers.iter().filter(|w| w.owner == owner).map(|w| (w.id, w.busy)).collect();
        for (id, busy) in ids {
            if busy {
                let mut g = self.lock();
                if let Some(w) = g.workers.iter_mut().find(|w| w.owner == owner && w.id == id) {
                    w.stop = true;
                    w.abandoned = true;
                    w.cancel();
                    for msg in w.inbox.drain(..).chain(w.outbox.drain(..)) {
                        w.spec.heap.uncharge(msg.len() + MSG_COST);
                    }
                    host_sys::log::info(&format!(
                        "script runtime: {} is left to end its turn on its own thread",
                        w.spec.label
                    ));
                }
                continue;
            }
            self.stop_and_remove(owner, id);
        }
    }

    /// Waits until every worker is idle ([`Pool::idle`]), at most `limit`: whether they are.
    pub fn settle(&self, limit: std::time::Duration) -> bool {
        let end = std::time::Instant::now() + limit;
        let mut g = self.lock();
        loop {
            let idle = g.workers.iter().all(|w| !w.busy && (w.done || w.stop || (w.started && w.inbox.is_empty())));
            let now = std::time::Instant::now();
            if idle || now >= end {
                return idle;
            }
            g = self.idle.wait_timeout(g, end - now).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Whether every worker is idle (no turn runs, none waits).
    #[must_use]
    pub fn idle(&self) -> bool {
        self.lock().workers.iter().all(|w| !w.busy && (w.done || w.stop || (w.started && w.inbox.is_empty())))
    }
}

/// A message refused for its size is a limit of workers (`LimitError`); any other refusal is the value's.
fn too_big(why: &str) -> bool {
    why.contains("bytes as JSON")
}

fn throw(m: &ModState, class: ErrorClass, msg: &str) -> Thrown {
    bind::throw_error(m, class, msg, &[])
}

fn pool_of(m: &ModState) -> Option<Arc<Pool>> {
    m.shared.pool.borrow().clone()
}

fn n_start(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    if m.is_worker() {
        return Err(throw(m, ErrorClass::Context, "claysong/worker start(): a worker starts no workers"));
    }
    let path = match args.first().filter(|a| cx.is_string(a)) {
        Some(a) => cx.to_string_lossy(a)?,
        None => return Err(throw(m, ErrorClass::Argument, "claysong/worker start(): the module's path is a string")),
    };
    // the module, by its path in the mod's folder ("./gen.js" or "src/gen.ts")
    let rel = path.strip_prefix("./").unwrap_or(&path).to_string();
    let n = rel.len();
    let kind_ok = (rel.ends_with(".js") && n > 3) || (rel.ends_with(".mjs") && n > 4) || crate::modules::is_ts(&rel);
    if n == 0 || rel.starts_with(['/', '\\']) || rel.contains("..") || rel.contains('\\') || n > 512 || !kind_ok {
        return Err(throw(
            m,
            ErrorClass::Argument,
            &format!(
                "claysong/worker start(\"{path}\"): a .js, .mjs, .ts, .tsx or .mts file of the mod's own folder, by its \
                 path there"
            ),
        ));
    }
    let Some(pool) = pool_of(m) else {
        return Err(throw(m, ErrorClass::Limit, "claysong/worker start(): the workers' threads could not start"));
    };
    let mut g = pool.lock();
    let running = g.workers.iter().filter(|w| w.owner == m.instance && !w.done && !w.stop).count();
    let top = g.workers.iter().filter(|w| w.owner == m.instance).map(|w| w.id).max().unwrap_or(0);
    if running >= WORKERS {
        drop(g);
        return Err(throw(
            m,
            ErrorClass::Limit,
            &format!("claysong/worker start(): a mod runs {WORKERS} workers at once"),
        ));
    }
    if !pool.start_threads(&mut g) {
        drop(g);
        return Err(throw(m, ErrorClass::Limit, "claysong/worker start(): the workers' threads could not start"));
    }
    let id = top + 1;
    let label = format!("{} (worker {id}, {rel})", m.id);
    let spec = Spec {
        mod_id: m.id.clone(),
        label: label.clone(),
        root: m.root.clone(),
        system: m.system,
        heap: Arc::clone(m.cx.heap()),
        path: rel,
    };
    g.workers.push(Worker {
        owner: m.instance,
        id,
        spec,
        rt: None,
        interrupt: None,
        inbox: VecDeque::new(),
        outbox: VecDeque::new(),
        in_bytes: 0,
        out_bytes: 0,
        notes: Vec::new(),
        last_turn: 0,
        started: false,
        busy: false,
        stop: false,
        done: false,
        abandoned: false,
        told_done: false,
    });
    drop(g);
    pool.work.notify_all();
    host_sys::log::info(&format!("script runtime: {label} starts"));
    Ok(cx.int32(id))
}

fn message(m: &ModState, v: Option<&Val>, what: &str) -> JsResult<String> {
    let null = m.cx.null();
    match values::json_of(m, v.unwrap_or(&null), "the message", WORKER_MESSAGE_BYTES)? {
        Ok(t) => Ok(t),
        Err(why) => {
            let class = if too_big(&why) { ErrorClass::Limit } else { ErrorClass::Argument };
            Err(throw(m, class, &format!("{what}: {why} (a message is a value)")))
        }
    }
}

fn n_post(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    if m.is_worker() {
        return Err(throw(m, ErrorClass::Context, "worker post(): a worker posts to its parent"));
    }
    let id = cx.to_i32(args.first().unwrap_or(&cx.undefined()))?;
    let text = message(m, args.get(1), "worker post()")?;
    let stopped = || (ErrorClass::Context, "worker post(): the worker has stopped".to_string());
    let Some(pool) = pool_of(m) else {
        let (c, s) = stopped();
        return Err(throw(m, c, &s));
    };
    let refusal = {
        let mut g = pool.lock();
        match g.workers.iter_mut().find(|w| w.owner == m.instance && w.id == id) {
            None => Some(stopped()),
            Some(w) if w.done || w.stop => Some(stopped()),
            Some(w) if w.inbox.len() >= WORKER_QUEUE => {
                Some((ErrorClass::Limit, format!("worker post(): {WORKER_QUEUE} messages wait for the worker already")))
            }
            Some(w) if w.in_bytes + text.len() > WORKER_QUEUE_BYTES => Some((
                ErrorClass::Limit,
                format!("worker post(): the messages waiting for the worker would pass {WORKER_QUEUE_BYTES} bytes"),
            )),
            Some(w) if !w.spec.heap.charge(text.len() + MSG_COST) => {
                Some((ErrorClass::Limit, "worker post(): the message does not fit in the mod's heap".to_string()))
            }
            Some(w) => {
                w.in_bytes += text.len();
                w.inbox.push_back(text);
                None
            }
        }
    };
    if let Some((class, msg)) = refusal {
        return Err(throw(m, class, &msg));
    }
    pool.work.notify_all();
    Ok(cx.undefined())
}

fn n_stop(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    if m.is_worker() {
        return Err(throw(m, ErrorClass::Context, "worker terminate(): only its mod stops a worker"));
    }
    let id = cx.to_i32(args.first().unwrap_or(&cx.undefined()))?;
    if let Some(pool) = pool_of(m) {
        let mut g = pool.lock();
        if let Some(w) = g.workers.iter_mut().find(|w| w.owner == m.instance && w.id == id) {
            // (not waited for here: the mod's callback goes on; the main thread reaps it at the together step)
            w.stop = true;
            w.told_done = true; // (the mod asked: its script forgot the worker already)
            w.cancel();
        }
    }
    Ok(cx.undefined())
}

fn n_parent_post(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    let Some((owner, id)) = m.shared.worker.get() else {
        return Err(throw(m, ErrorClass::Context, "parent.post(): only a worker has a parent"));
    };
    let text = message(m, args.first(), "parent.post()")?;
    let stopping = || (ErrorClass::Context, "parent.post(): the worker is stopping".to_string());
    let Some(pool) = pool_of(m) else {
        let (c, s) = stopping();
        return Err(throw(m, c, &s));
    };
    let refusal = {
        let mut g = pool.lock();
        match g.workers.iter_mut().find(|w| w.owner == owner && w.id == id) {
            None => Some(stopping()),
            Some(w) if w.stop => Some(stopping()),
            Some(w) if w.outbox.len() >= WORKER_QUEUE => Some((
                ErrorClass::Limit,
                format!("parent.post(): {WORKER_QUEUE} messages wait for the mod already (it hears them once a frame)"),
            )),
            Some(w) if w.out_bytes + text.len() > WORKER_QUEUE_BYTES => Some((
                ErrorClass::Limit,
                format!(
                    "claysong/worker parent.post(): the messages waiting for the mod would pass {WORKER_QUEUE_BYTES} bytes"
                ),
            )),
            Some(w) if !w.spec.heap.charge(text.len() + MSG_COST) => {
                Some((ErrorClass::Limit, "parent.post(): the message does not fit in the mod's heap".to_string()))
            }
            Some(w) => {
                w.out_bytes += text.len();
                w.outbox.push_back(text);
                None
            }
        }
    };
    match refusal {
        Some((class, msg)) => Err(throw(m, class, &msg)),
        None => Ok(cx.undefined()),
    }
}

fn n_limits(m: &ModState, _args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    let o = cx.new_object()?;
    cx.define(&o, "workers", cx.int64(WORKERS as i64), JS_PROP_ENUMERABLE)?;
    cx.define(&o, "messageBytes", cx.int64(WORKER_MESSAGE_BYTES as i64), JS_PROP_ENUMERABLE)?;
    cx.define(&o, "queue", cx.int64(WORKER_QUEUE as i64), JS_PROP_ENUMERABLE)?;
    cx.define(&o, "callMs", cx.int64(WORKER_CALL_NS / 1_000_000), JS_PROP_ENUMERABLE)?;
    Ok(o)
}

/// The workers' native members of the together source: `workerStart`, `workerPost`, `workerStop`, `parentPost`,
/// `workerLimits`.
pub(crate) fn define(m: &ModState, native: &Val) -> JsResult<()> {
    type Native = fn(&ModState, &[Val]) -> JsResult<Val>;
    let fns: [(&str, i32, Native); 5] = [
        ("workerStart", 1, n_start),
        ("workerPost", 2, n_post),
        ("workerStop", 1, n_stop),
        ("parentPost", 1, n_parent_post),
        ("workerLimits", 0, n_limits),
    ];
    for (name, length, f) in fns {
        let w = m.weak();
        let func = m.cx.new_function(name, length, move |cx, _this, args| match w.upgrade() {
            Some(m) => f(&m, args),
            None => Err(cx.throw_internal("the mod is gone")),
        })?;
        bind::define_native(m, native, name, func)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_too_big_is_a_limit_and_any_other_refusal_the_values() {
        assert!(too_big("the value is more than 1048576 bytes as JSON"));
        assert!(!too_big("the message.a is undefined: leave it out, or use null"));
        assert_ne!(next_instance(), next_instance());
    }
}
