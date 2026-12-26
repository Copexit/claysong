//! The site runtime: a mod's handlers (`src/sites.ts`) run at the hit, in a small interpreter of the mod's own on
//! each game thread that hits their sites (docs/dev/reference/hooks.md#the-site-runtime).
//!
//! ```ts
//! import { handle } from "claysong/sites";
//! handle("shadow.fitBox", (a, snap, scratch) => {
//!   a.minX = Math.min(a.minX, -snap.margin);    // a draft: written when the handler returns in budget
//! });
//! ```
//!
//! - **One interpreter a mod a thread**, made at the thread's first hit of one of the mod's sites, its code (the
//!   transpiled `src/sites.ts`) run once there: no lock and no waiting between threads, and nothing shared but the
//!   code's text. Its heap is capped ([`HEAP`]); it has no game API, no UI and no modules but `claysong/sites`.
//! - **Inputs**: the site's named arguments (a draft object), the mod's published snapshot (a frozen object, made again
//!   on a thread when the snapshot changed), and `scratch`, an object of the thread's interpreter kept between hits.
//!   A mod holding `hooks.unsafe` also has `fields` (`import { fields } from "claysong/sites"`, undefined for any
//!   other): `fields.get(address, type)` reads a guest value now, and `fields.set(address, type, value)` drafts a write.
//! - **Drafts**: the arguments' new values and the drafted field writes are applied only when the handler returns in
//!   its budget. A handler that throws, or is cut off, leaves the hit untouched.
//! - **Budget**: a deadline of [`HIT_NS`] a hit, asked every [`POLL_STEPS`] interpreter steps (the interrupt's count
//!   set fine before each call and again at each ask). Past it the hit is untouched; [`OFF_AFTER`] hits in a row past
//!   it, or throwing, switch the handler off for that site, with a log line.
//! - **No answers**: what a handler returns is not read. Handlers change values; an outcome site takes none (its
//!   chain refuses them), and replacing a call stays native until an ordering design exists.
//! - **Reload**: a changed mod gets a new [`Sites`] (a new generation); the old one is retired when its handlers leave
//!   their chains, and each thread frees its interpreter of it at its next hit of any mod's handler.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use api::call::HeapCounter;
use api::script::{SiteCode, SiteRuntime};
use game_sites::program::{ArgSlot, ArgType, field_get, field_set};
use game_sites::snapshot::{self, Layout, SnapType};
use game_sites::{SiteCx, SiteId};

use crate::qjs::{Context, Hooks, JsResult, ModuleDef, Val, sys};

/// A thread's interpreter of one mod: its heap's most bytes.
pub const HEAP: usize = 1 << 20;
/// Its stack check's bytes.
pub const STACK: usize = 128 << 10;
/// A hit's budget, nanoseconds.
pub const HIT_NS: i64 = 200_000;
/// Interpreter steps between two asks of the deadline.
pub const POLL_STEPS: i32 = 64;
/// Hits in a row past the budget (or throwing) after which the handler is off for that site.
pub const OFF_AFTER: u32 = 8;
/// A `src/sites.ts`'s most bytes.
pub const SOURCE_MAX: usize = 256 << 10;
/// Field writes one hit drafts at most.
pub const FIELD_WRITES: usize = 64;

/// The handlers a thread's interpreter's code gave, by site name.
type Handled = Rc<RefCell<Vec<(String, Val)>>>;
/// The field writes a hit drafted: address, type, value.
type FieldDraft = Rc<RefCell<Vec<(u64, ArgType, f64)>>>;

/// The generations of the site runtimes alive: a thread's interpreter of one no longer here is freed.
static LIVE: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// One site a mod's handlers are at: its arguments, and whether the handler is still on there.
struct SiteEntry {
    site: SiteId,
    args: Vec<ArgSlot>,
    off: AtomicBool,
    /// Hits in a row past the budget or throwing.
    misses: AtomicU32,
}

/// A mod's site runtime: its code, its sites, its snapshot. Shared by every thread; each makes its interpreter of it.
pub struct Sites {
    id: String,
    js: Arc<str>,
    generation: u64,
    sites: Vec<SiteEntry>,
    layout: Layout,
    snap: Option<snapshot::SnapshotId>,
    fields: bool,
}

impl std::fmt::Debug for Sites {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sites: Vec<&str> = self.sites.iter().map(|e| e.site.name()).collect();
        f.debug_struct("Sites")
            .field("id", &self.id)
            .field("generation", &self.generation)
            .field("sites", &sites)
            .finish()
    }
}

/// The deadline the interrupt asks, and the interpreter to ask again soon.
struct Deadline {
    at: std::cell::Cell<i64>,
    cut: std::cell::Cell<bool>,
    target: std::cell::Cell<Option<crate::qjs::PollTarget>>,
}

impl Hooks for Deadline {
    fn interrupt(&self) -> bool {
        if host_sys::time::now_ns() > self.at.get() {
            self.cut.set(true);
            return true;
        }
        if let Some(t) = self.target.get() {
            t.poll_every(POLL_STEPS);
        }
        false
    }
    fn rejection(&self, _: &Context, _: &Val, _: &Val, _: bool) {}
    fn normalize(&self, _: &Context, _: &str, name: &str) -> JsResult<String> {
        Ok(name.to_owned())
    }
    fn load(&self, cx: &Context, name: &str, _: &Val) -> JsResult<ModuleDef> {
        Err(cx.throw_reference(&format!("a handler imports nothing but claysong/sites, not {name}")))
    }
}

/// A thread's interpreter of one mod's site runtime.
struct Thread {
    generation: u64,
    handlers: Vec<(SiteId, Val)>,
    scratch: Val,
    snap_words: Option<Vec<u64>>,
    snap_obj: Val,
    fields: FieldDraft,
    deadline: Rc<Deadline>,
    cx: Context,
}

thread_local! {
    static THREADS: RefCell<Vec<Thread>> = const { RefCell::new(Vec::new()) };
}

/// The handlers' code as a script: `src/sites.ts` transpiled, its imports of `claysong/sites` made reads of the
/// interpreter's own `__sites`, inside a function so its names stay its own. `Err` for any other import or an export.
fn script_of(source: &str) -> Result<String, String> {
    let (js, _) = crate::ts::transform(source, "src/sites.ts", false, false)?;
    let mut out = String::from("(function () {\n\"use strict\";\n");
    for line in js.lines() {
        let l = line.trim_start();
        if l.starts_with("import ") {
            let names = l
                .strip_prefix("import {")
                .and_then(|r| r.split_once('}'))
                .filter(|(_, rest)| {
                    let rest = rest.trim().trim_end_matches(';').trim();
                    rest == "from \"claysong/sites\"" || rest == "from 'claysong/sites'"
                })
                .map(|(names, _)| names.trim().to_owned());
            let Some(names) = names else {
                return Err(format!("src/sites.ts imports only {{ ... }} from \"claysong/sites\": {}", l.trim()));
            };
            // (`a as b` is a destructuring's `a: b`)
            let names: Vec<String> = names
                .split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(|n| match n.split_once(" as ") {
                    Some((a, b)) => format!("{}: {}", a.trim(), b.trim()),
                    None => n.to_owned(),
                })
                .collect();
            out.push_str(&format!("const {{ {} }} = __sites;\n", names.join(", ")));
        } else if l.starts_with("export ") {
            return Err("src/sites.ts exports nothing: it calls handle(site, fn) for each of its sites".into());
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str("})();\n");
    Ok(out)
}

/// The sites a script's `handle` calls name, in order (run in a throwaway interpreter on the calling thread).
fn handled_sites(id: &str, js: &str) -> Result<Vec<String>, String> {
    let deadline = Rc::new(Deadline {
        at: std::cell::Cell::new(host_sys::time::now_ns() + 1_000_000_000),
        cut: std::cell::Cell::new(false),
        target: std::cell::Cell::new(None),
    });
    let names: Rc<RefCell<Vec<String>>> = Rc::default();
    let cx = interpreter(&deadline, &names, None, None)?;
    if cx.eval_global(js, "src/sites.ts", true).is_err() {
        let e = cx.take_exception();
        return Err(format!("{id}: src/sites.ts: {}", cx.to_string_lossy(&e).unwrap_or_default()));
    }
    Ok(names.take())
}

/// An interpreter with `__sites` (its `handle`, which records each site's name and, with `handlers`, its function)
/// and, with `fields`, the guest's fields.
fn interpreter(
    deadline: &Rc<Deadline>,
    names: &Rc<RefCell<Vec<String>>>,
    handlers: Option<&Handled>,
    fields: Option<&FieldDraft>,
) -> Result<Context, String> {
    let cx = Context::new(HeapCounter::new(HEAP), STACK).ok_or("the site runtime's interpreter could not be made")?;
    // (held weakly: the Deadline is kept by its thread's entry, or the caller, as long as the interpreter)
    let hooks: Rc<dyn Hooks> = deadline.clone();
    cx.set_hooks(Rc::downgrade(&hooks));
    deadline.target.set(Some(cx.poll_target()));
    let fail = |_| "the site runtime's interpreter could not be set up".to_string();
    let sites = cx.new_object().map_err(fail)?;
    let names = Rc::clone(names);
    let fns = handlers.cloned();
    let handle = cx
        .new_function("handle", 2, move |cx, _, a| {
            let site = a.first().map(|v| cx.to_string_lossy(v)).transpose()?.unwrap_or_default();
            let f = a.get(1).cloned().unwrap_or_else(|| cx.undefined());
            if !cx.is_function(&f) {
                return Err(cx.throw_type("handle(site, fn): fn is the handler, a function"));
            }
            if names.borrow().contains(&site) {
                return Err(cx.throw_type(&format!("handle: the site {site} has a handler already")));
            }
            names.borrow_mut().push(site.clone());
            if let Some(h) = &fns {
                h.borrow_mut().push((site, f));
            }
            Ok(cx.undefined())
        })
        .map_err(fail)?;
    cx.define(&sites, "handle", handle, sys::JS_PROP_C_W_E).map_err(fail)?;
    let field_api = match fields {
        None => cx.undefined(),
        Some(draft) => {
            let o = cx.new_object().map_err(fail)?;
            let ty_of = |cx: &Context, v: Option<&Val>| -> JsResult<ArgType> {
                let t = v.map(|v| cx.to_string_lossy(v)).transpose()?.unwrap_or_default();
                ArgType::by_name(&t)
                    .ok_or_else(|| cx.throw_type(&format!("{t:?} is not a field's type (f32, u32, ptr, ...)")))
            };
            let get = cx
                .new_function("get", 2, move |cx, _, a| {
                    let addr = a.first().map(|v| cx.to_f64(v)).transpose()?.unwrap_or(0.0);
                    let ty = ty_of(cx, a.get(1))?;
                    Ok(field_get(addr as u64, ty).map_or_else(|| cx.undefined(), |v| cx.float64(v)))
                })
                .map_err(fail)?;
            let d = Rc::clone(draft);
            let set = cx
                .new_function("set", 3, move |cx, _, a| {
                    let addr = a.first().map(|v| cx.to_f64(v)).transpose()?.unwrap_or(0.0);
                    let ty = ty_of(cx, a.get(1))?;
                    let v = a.get(2).map(|v| cx.to_f64(v)).transpose()?.unwrap_or(f64::NAN);
                    let mut d = d.borrow_mut();
                    if d.len() >= FIELD_WRITES {
                        return Err(cx.throw_type(&format!("a hit drafts at most {FIELD_WRITES} field writes")));
                    }
                    d.push((addr as u64, ty, v));
                    Ok(cx.undefined())
                })
                .map_err(fail)?;
            cx.define(&o, "get", get, sys::JS_PROP_C_W_E).map_err(fail)?;
            cx.define(&o, "set", set, sys::JS_PROP_C_W_E).map_err(fail)?;
            cx.freeze(&o).map_err(fail)?;
            o
        }
    };
    cx.define(&sites, "fields", field_api, sys::JS_PROP_C_W_E).map_err(fail)?;
    cx.freeze(&sites).map_err(fail)?;
    cx.define(&cx.global(), "__sites", sites, 0).map_err(fail)?;
    Ok(cx)
}

impl Sites {
    /// A mod's site runtime from its code: its handlers' sites read (each one this Claysong has, with a row), its
    /// code checked by running it once here.
    pub fn new(code: &SiteCode) -> Result<Sites, String> {
        if code.source.len() > SOURCE_MAX {
            return Err(format!("src/sites.ts is over {} KB", SOURCE_MAX >> 10));
        }
        let js = script_of(&code.source)?;
        let names = handled_sites(code.id.as_str(), &js)?;
        if names.is_empty() {
            return Err("src/sites.ts handles no site (handle(site, fn))".into());
        }
        let mut sites = Vec::new();
        for n in names {
            let site =
                SiteId::by_name(&n).ok_or_else(|| format!("src/sites.ts: this Claysong has no hook site {n}"))?;
            let args = game_sites::program::arg_slots(site).map_err(|e| format!("src/sites.ts: {e}"))?;
            sites.push(SiteEntry { site, args, off: AtomicBool::new(false), misses: AtomicU32::new(0) });
        }
        let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        LIVE.lock().unwrap_or_else(PoisonError::into_inner).push(generation);
        Ok(Sites {
            id: code.id.as_str().to_owned(),
            js: js.into(),
            generation,
            sites,
            layout: code.layout.clone(),
            snap: code.snap,
            fields: code.fields,
        })
    }

    /// This thread's interpreter of it: made at its first hit here (its code run), the retired ones of this thread
    /// freed first.
    fn thread<'a>(&self, all: &'a mut Vec<Thread>) -> Result<&'a mut Thread, String> {
        {
            let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
            all.retain(|t| live.contains(&t.generation));
        }
        if let Some(i) = all.iter().position(|t| t.generation == self.generation) {
            return Ok(&mut all[i]);
        }
        let deadline = Rc::new(Deadline {
            at: std::cell::Cell::new(host_sys::time::now_ns() + 50 * HIT_NS),
            cut: std::cell::Cell::new(false),
            target: std::cell::Cell::new(None),
        });
        let names = Rc::default();
        let handlers: Handled = Rc::default();
        let fields: FieldDraft = Rc::default();
        let cx = interpreter(&deadline, &names, Some(&handlers), self.fields.then_some(&fields))?;
        cx.update_stack_top();
        if cx.eval_global(&self.js, "src/sites.ts", true).is_err() {
            let e = cx.take_exception();
            return Err(cx.to_string_lossy(&e).unwrap_or_default());
        }
        let handlers = handlers.take().into_iter().filter_map(|(n, f)| SiteId::by_name(&n).map(|s| (s, f))).collect();
        let scratch = cx.new_object().map_err(|_| "no scratch object")?;
        let snap_obj = cx.new_object().map_err(|_| "no snapshot object")?;
        all.push(Thread {
            generation: self.generation,
            handlers,
            scratch,
            snap_words: None,
            snap_obj,
            fields,
            deadline,
            cx,
        });
        all.last_mut().ok_or_else(|| "the site runtime's interpreter was not kept".to_string())
    }

    /// The snapshot as a frozen object, made again when its words changed since this thread's last.
    fn snapshot(&self, t: &mut Thread) -> JsResult<()> {
        let Some(id) = self.snap else { return Ok(()) };
        let changed = snapshot::read(id, |w| match (w, &t.snap_words) {
            (Some(w), Some(old)) => (old[..] != *w).then(|| w.to_vec()),
            (Some(w), None) => Some(w.to_vec()),
            (None, _) => None,
        });
        let Some(words) = changed else { return Ok(()) };
        let cx = &t.cx;
        let o = cx.new_object()?;
        let num = |ty: SnapType, w: u64| if ty == SnapType::Bool { cx.bool(w != 0) } else { cx.float64(ty.number(w)) };
        for f in self.layout.fields() {
            let get = |i: usize| words.get(f.at + i).copied().unwrap_or(0);
            let v = if f.table {
                let a = cx.new_array()?;
                for i in 0..f.len {
                    cx.set_index(&a, i as u32, num(f.ty, get(i)))?;
                }
                cx.freeze(&a)?;
                a
            } else {
                num(f.ty, get(0))
            };
            cx.define(&o, &f.name, v, sys::JS_PROP_ENUMERABLE)?;
        }
        cx.freeze(&o)?;
        t.snap_obj = o;
        t.snap_words = Some(words);
        Ok(())
    }

    /// One hit of `e`'s site on this thread: `Ok(true)` ran in budget (its draft applied), `Ok(false)` past its
    /// budget, `Err` threw (what it said).
    fn run(&self, e: &SiteEntry, cx: &mut SiteCx<'_, '_>) -> Result<bool, String> {
        THREADS.with(|all| {
            let Ok(mut all) = all.try_borrow_mut() else { return Ok(true) };
            let t = self.thread(&mut all)?;
            let Some(f) = t.handlers.iter().find(|(s, _)| *s == e.site).map(|(_, f)| f.clone()) else {
                return Ok(true);
            };
            self.snapshot(t).map_err(|_| "the snapshot could not be made".to_string())?;
            let js = &t.cx;
            let g = cx.guest();
            let args = js.new_object().map_err(|_| "out of memory")?;
            for a in &e.args {
                js.define(&args, &a.name, js.float64(a.get(g)), sys::JS_PROP_C_W_E).map_err(|_| "out of memory")?;
            }
            js.seal(&args).map_err(|_| "out of memory")?;
            t.fields.borrow_mut().clear();
            t.deadline.cut.set(false);
            t.deadline.at.set(host_sys::time::now_ns() + HIT_NS);
            js.update_stack_top();
            js.poll_target().poll_every(POLL_STEPS);
            let r = js.call(&f, &js.undefined(), &[args.clone(), t.snap_obj.clone(), t.scratch.clone()]);
            if r.is_err() {
                let ex = js.take_exception();
                if t.deadline.cut.get() {
                    return Ok(false);
                }
                return Err(js.to_string_lossy(&ex).unwrap_or_default());
            }
            // (in budget: the draft read back whole first, then applied, so a bad value writes nothing)
            let mut values = Vec::with_capacity(e.args.len());
            for a in &e.args {
                let v = js
                    .get(&args, &a.name)
                    .and_then(|v| js.to_f64(&v))
                    .map_err(|_| format!("{}: not a number", a.name))?;
                values.push(v);
            }
            let g = cx.guest();
            for (a, v) in e.args.iter().zip(values) {
                if !a.set(g, v) {
                    return Err(format!("{}: {v} is not a {} value", a.name, a.ty().name()));
                }
            }
            for (addr, ty, v) in t.fields.borrow_mut().drain(..) {
                let _ = field_set(addr, ty, v);
            }
            Ok(true)
        })
    }
}

impl SiteRuntime for Sites {
    fn sites(&self) -> Vec<SiteId> {
        self.sites.iter().map(|e| e.site).collect()
    }

    fn hit(&self, site: SiteId, cx: &mut SiteCx<'_, '_>) {
        let Some(e) = self.sites.iter().find(|e| e.site == site) else { return };
        if e.off.load(Ordering::Relaxed) {
            return;
        }
        let why = match self.run(e, cx) {
            Ok(true) => {
                e.misses.store(0, Ordering::Relaxed);
                return;
            }
            Ok(false) => format!("ran past its {} us budget", HIT_NS / 1000),
            Err(what) => format!("threw: {}", what.chars().take(200).collect::<String>()),
        };
        let n = e.misses.fetch_add(1, Ordering::Relaxed) + 1;
        if n >= OFF_AFTER && !e.off.swap(true, Ordering::Relaxed) {
            host_sys::log::warn(&format!(
                "mods: {}'s handler at the site {} is off for that site: it {why} {OFF_AFTER} hits in a row (each hit \
                 untouched)",
                self.id,
                site.name()
            ));
        }
    }

    fn retire(&self) {
        LIVE.lock().unwrap_or_else(PoisonError::into_inner).retain(|g| *g != self.generation);
    }
}

#[cfg(test)]
mod tests;
