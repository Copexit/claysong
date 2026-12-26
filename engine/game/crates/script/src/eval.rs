//! The control bridge's `mod_eval` (docs/dev/reference/control-bridge.md#mod_eval), on the main thread, outside the
//! mod's callbacks: code compiled as a module of the mod's own folder (`/claysong-eval-<n>.ts`, by the game's
//! TypeScript compiler), so its imports resolve as the mod's, and evaluated in the mod's own context as one of its
//! callbacks: its grants, the callback's budget and what is left of the frame's (a loop past it is a fault of the
//! mod's, as any callback's). Its promise is handled, so a throw is the eval's error, never a fault.

use crate::limits::{CALLBACK_NS, DESCRIBE_NS};
use crate::qjs::{ModuleDef, PromiseState, Thrown, Val};
use crate::runtime::{Called, Interrupt, MadeSource, ModState};

/// The last eval of a mod.
#[derive(Default)]
pub(crate) struct EvalState {
    serial: i32,
    module: Option<Val>,
    def: Option<ModuleDef>,
    promise: Option<Val>,
}

impl EvalState {
    /// Let go of it.
    pub fn clear(&mut self) {
        self.module = None;
        self.def = None;
        self.promise = None;
    }
}

/// Where an eval is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalPoll {
    /// Not settled yet.
    Pending,
    /// Settled: its default export as JSON (undefined, a function, a symbol: `null`).
    Done(String),
    /// It threw: its error (name, message and first frame) and its whole stack.
    Failed {
        /// The error, as one line.
        error: String,
        /// Its stack.
        stack: String,
    },
}

/// The eval started: its serial (> 0), or why not (it did not compile or hero, or the mod faulted).
pub(crate) fn start(m: &ModState, code: &str) -> Result<i32, String> {
    if m.stopped.get() || m.is_worker() {
        return Err("the mod is not running".into());
    }
    if code.contains('\0') {
        return Err("the code is not UTF-8 text".into());
    }
    m.eval.borrow_mut().clear();
    let serial = {
        let mut e = m.eval.borrow_mut();
        e.serial += 1;
        e.serial
    };
    let name = format!("/claysong-eval-{serial}.ts");
    m.made.borrow_mut().push(MadeSource { name: name.clone(), src: code.to_string() });
    m.cx.update_stack_top();
    let compiled = crate::modules::compile_module(m, &name);
    m.made.borrow_mut().retain(|s| s.name != name);
    let module = compiled.map_err(|Thrown| m.describe_pending())?;
    let def = m.cx.module_def(&module);
    m.eval.borrow_mut().module = Some(module);
    // (called as the mod's callback, under its budgets: the module evaluated, and its promise handled at once)
    let w = m.weak();
    let go =
        m.cx.new_function("eval", 0, move |cx, _this, _args| {
            let Some(m) = w.upgrade() else { return Err(cx.throw_internal("no module to evaluate")) };
            let Some(module) = m.eval.borrow_mut().module.take() else {
                return Err(cx.throw_internal("no module to evaluate"));
            };
            let p = cx.eval_function(module)?;
            if cx.is_promise(&p) {
                let then = cx.get(&p, "then")?;
                let noop = cx.new_function("settled", 1, |cx, _, _| Ok(cx.undefined()))?;
                if cx.is_function(&then) {
                    cx.call(&then, &p, &[noop.clone(), noop])?;
                }
            }
            Ok(p)
        })
        .map_err(|Thrown| m.describe_pending())?;
    let faults = m.faults_total.get();
    match m.call_ex(&go, &m.cx.undefined(), &[], "eval", CALLBACK_NS, true) {
        Called::Returned(p) => {
            let mut e = m.eval.borrow_mut();
            e.module = None;
            e.promise = Some(p);
            e.def = def;
            Ok(serial)
        }
        Called::Threw(t) => {
            m.eval.borrow_mut().clear();
            Err(m.describe(&t))
        }
        Called::Faulted => {
            m.eval.borrow_mut().clear();
            if m.faults_total.get() != faults {
                Err(format!("a fault of the mod's: {}", m.last_error.borrow()))
            } else {
                Err("it did not run: the mod's frame budget is spent, or it stopped".into())
            }
        }
    }
}

/// Where eval `serial` is; its default export's JSON at most `max` bytes. A settled eval is let go.
pub(crate) fn poll(m: &ModState, serial: i32, max: usize) -> EvalPoll {
    let cx = &m.cx;
    let (promise, def) = {
        let e = m.eval.borrow();
        if e.serial != serial || e.def.is_none() {
            return EvalPoll::Failed { error: "the eval was let go".into(), stack: String::new() };
        }
        (e.promise.clone(), e.def)
    };
    let state = promise.as_ref().map_or(PromiseState::Fulfilled, |p| cx.promise_state(p));
    if state == PromiseState::Pending {
        return EvalPoll::Pending;
    }
    cx.update_stack_top();
    // (under a short deadline of its own: what reads a value can run the mod's code, a getter or a toJSON)
    let saved = m.deadline_in(CALLBACK_NS.max(DESCRIBE_NS));
    m.depth.set(m.depth.get() + 1);
    let r = if state == PromiseState::Rejected {
        let reason = promise.map(|p| cx.promise_result(&p)).unwrap_or_else(|| cx.undefined());
        let error = m.describe(&reason);
        let stack = if cx.is_error(&reason) {
            cx.get(&reason, "stack").ok().filter(|s| cx.is_string(s)).and_then(|s| cx.to_string_lossy(&s).ok())
        } else {
            None
        };
        cx.clear_exception();
        EvalPoll::Failed { error, stack: stack.unwrap_or_default() }
    } else {
        let text = def
            .ok_or(Thrown)
            .and_then(|d| cx.module_namespace(d))
            .and_then(|ns| cx.get(&ns, "default"))
            .and_then(|v| cx.stringify(&v));
        match text {
            Err(Thrown) => {
                let what = m.describe_pending();
                EvalPoll::Failed { error: format!("its default export is not JSON: {what}"), stack: String::new() }
            }
            Ok(t) => {
                // (undefined, a function, a symbol: no JSON, said as null)
                let out = if cx.is_string(&t) { cx.to_string_lossy(&t).unwrap_or_default() } else { "null".into() };
                if out.len() > max {
                    EvalPoll::Failed {
                        error: format!(
                            "its default export is {} bytes of JSON, over the {max} a reply may hold",
                            out.len()
                        ),
                        stack: String::new(),
                    }
                } else {
                    EvalPoll::Done(out)
                }
            }
        }
    };
    m.depth.set(m.depth.get() - 1);
    m.deadline_restore(saved);
    m.interrupted.set(Interrupt::No);
    m.eval.borrow_mut().clear();
    r
}
