//! One mod's call of another's export, in the callee's runtime (`together.c`'s `run_call` and `answer_call`): the
//! together step's [`api::script::ScriptHost::export_call`].
//!
//! The export is read from the callee's entry namespace and called under the caller's budget, with the caller's id as
//! `caller()`. Its time is the caller's (moved from the callee's frame), and so is a fault of the call: out of time or
//! memory, in the call or in its answer's conversion (a getter, a `then`, the name or a field of what it threw), which
//! gets what is left of the budget, at least 1 ms. An answer that is a promise still pending answers later, through
//! reactions that hand it to `Services::together_answer` by the call's key.

use std::rc::Rc;

use api::Json;
use api::call::{HeapCharge, ModId};
use api::error::{ApiError, ErrorClass};
use api::script::{ExportCall, ExportOutcome};
use api::services::together::{ARGS, CALL_BYTES};
use host_sys::time::thread_user_ns;

use crate::bind::values;
use crate::error::FaultKind;
use crate::qjs::{PromiseState, Val};
use crate::runtime::{Called, Interrupt, ModState};

/// The least an answer's conversion gets, whatever the call used (ns).
const CONVERSION_MIN_NS: i64 = 1_000_000;
/// What a queued answer costs its caller's heap besides its text.
const QUEUED_OVERHEAD: usize = 64;

/// An answer's value as the JSON that crosses to the caller, or the error its promise is rejected with.
fn answer_value(callee: &ModState, call_name: &str, v: &Val) -> Result<Json, ApiError> {
    let cx = &callee.cx;
    let id = callee.id.as_str();
    if cx.is_undefined(v) {
        return Ok(Json::null());
    }
    let refused = |why: &str| {
        ApiError::mod_call(
            id,
            "value",
            format!("{id}'s {call_name} answered with what cannot cross to another mod: {why}"),
        )
    };
    match values::json_of(callee, v, "the result", CALL_BYTES) {
        Ok(Ok(text)) => Json::parse(&text).map_err(|e| refused(&e.message)),
        Ok(Err(why)) => Err(refused(&why)),
        Err(_) => {
            cx.clear_exception();
            Err(refused("its getter threw"))
        }
    }
}

/// What an export threw, as the caller's rejection: one of the API's errors keeps its class and fields (a guard's
/// `PermissionError`, its own checks' `ArgumentError`), but `HostError` and `ModCallError`; anything else is a
/// `ModCallError` `threw` saying what was thrown.
fn thrown_error(callee: &ModState, call_name: &str, exc: &Val) -> ApiError {
    let cx = &callee.cx;
    let id = callee.id.as_str();
    let what = callee.describe(exc);
    let class = if cx.is_error(exc) {
        let name = cx.get(exc, "name").ok().filter(|n| cx.is_string(n)).and_then(|n| cx.to_string_lossy(&n).ok());
        cx.clear_exception();
        name.and_then(|n| ErrorClass::by_name(&n)).filter(|c| !matches!(c, ErrorClass::Host | ErrorClass::ModCall))
    } else {
        None
    };
    let Some(class) = class else {
        return ApiError::mod_call(id, "threw", format!("{id}'s {call_name} threw: {what}"));
    };
    let mut e = ApiError::new(class, format!("{id}'s {call_name}: {what}"));
    for (i, field) in api::bindings::error_fields(class).iter().enumerate().take(2) {
        let v = cx.get(exc, field).ok().filter(|v| cx.is_string(v)).and_then(|v| cx.to_string_lossy(&v).ok());
        cx.clear_exception();
        e = e.with_field(i, v.unwrap_or_default());
    }
    e
}

/// The answer's charge to its caller's heap, found among the runtimes of the callee's thread (`None` when it does
/// not fit, or the caller is gone).
fn caller_charge(callee: &ModState, caller: &ModId, bytes: usize) -> Option<HeapCharge> {
    let c = callee.shared.mods().into_iter().find(|m| &m.id == caller && !m.stopped.get())?;
    HeapCharge::take(c.cx.heap(), bytes)
}

/// The reaction of an export's pending promise (`ok`: fulfilled), run in the callee's runtime as a job: the answer
/// handed to the together service by the call's key (it queues it while the call is still awaited).
fn reaction(callee: &ModState, key: u64, caller: ModId, name: String, ok: bool) -> crate::qjs::JsResult<Val> {
    let w = callee.weak();
    callee.cx.new_function("", 1, move |cx, _this, args| {
        let Some(m) = w.upgrade() else { return Ok(cx.undefined()) };
        let v = args.first().cloned().unwrap_or_else(|| cx.undefined());
        let mut result = if ok { answer_value(&m, &name, &v) } else { Err(thrown_error(&m, &name, &v)) };
        let charge = match &result {
            Ok(json) => {
                let c = caller_charge(&m, &caller, json.as_str().len() + QUEUED_OVERHEAD);
                if c.is_none() {
                    let id = m.id.as_str();
                    result = Err(ApiError::mod_call(
                        id,
                        "value",
                        format!("{id}'s {name} answered with more than the caller's heap has room for"),
                    ));
                }
                c
            }
            Err(_) => None,
        };
        m.shared.full.with(|s| {
            if let Some(s) = s {
                s.together_answer(key, result, charge);
            }
        });
        Ok(cx.undefined())
    })
}

/// What the call came to.
fn answer(callee: &ModState, call: &ExportCall<'_>, called: Called) -> ExportOutcome {
    let cx = &callee.cx;
    let id = callee.id.as_str();
    let name = call.name;
    let r = match called {
        Called::Threw(exc) => return ExportOutcome::Answered(Err(thrown_error(callee, name, &exc))),
        Called::Faulted => {
            let why = if callee.stopped.get() {
                callee.stop_why.borrow().clone()
            } else {
                "it ran out of its budget or its memory".to_owned()
            };
            return ExportOutcome::Answered(Err(ApiError::mod_call(
                id,
                "threw",
                format!("{id}'s {name} did not finish: {why}"),
            )));
        }
        Called::Returned(r) => r,
    };
    if !cx.is_promise(&r) {
        return ExportOutcome::Answered(answer_value(callee, name, &r));
    }
    match cx.promise_state(&r) {
        PromiseState::Fulfilled => ExportOutcome::Answered(answer_value(callee, name, &cx.promise_result(&r))),
        // (is_promise said it is one: never here, but a value is its own answer)
        PromiseState::NotAPromise => ExportOutcome::Answered(answer_value(callee, name, &r)),
        PromiseState::Rejected => ExportOutcome::Answered(Err(thrown_error(callee, name, &cx.promise_result(&r)))),
        PromiseState::Pending => {
            // (it waits: its reactions answer, whenever the callee's promise settles)
            let attached = (|| {
                let on_ok = reaction(callee, call.key, call.caller.clone(), name.to_owned(), true)?;
                let on_err = reaction(callee, call.key, call.caller.clone(), name.to_owned(), false)?;
                let then = cx.get(&r, "then")?;
                cx.call(&then, &r, &[on_ok, on_err])
            })();
            match attached {
                Ok(_) => ExportOutcome::Pending,
                Err(_) => {
                    // (its own then threw, or ran out of time: the caller is told, not left waiting)
                    cx.clear_exception();
                    ExportOutcome::Answered(Err(ApiError::mod_call(
                        id,
                        "threw",
                        format!("{id}'s {name} answered with a promise whose then did not finish"),
                    )))
                }
            }
        }
    }
}

/// `call`'s export of `callee` called (see the module's documentation); `caller` is the caller's runtime, when it is
/// on this thread.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn call(callee: &Rc<ModState>, caller: Option<&Rc<ModState>>, call: &ExportCall<'_>) -> ExportOutcome {
    let cx = &callee.cx;
    let id = callee.id.as_str();
    let name = call.name;
    callee.cx.update_stack_top();
    let ns = callee.exports.borrow().clone();
    let f = match &ns {
        Some(ns) => cx.get(ns, name).unwrap_or_else(|_| {
            // (an export read before it was initialised: a module still evaluating)
            cx.clear_exception();
            cx.undefined()
        }),
        None => cx.undefined(),
    };
    if !cx.is_function(&f) {
        let unfinished = if ns.is_none() { " (its entry module has not finished)" } else { "" };
        return ExportOutcome::Answered(Err(ApiError::mod_call(
            id,
            "no-export",
            format!("{id}'s entry module exports no function \"{name}\"{unfinished}"),
        )));
    }
    let args = match cx.parse_json(call.args.as_str(), "<arguments>") {
        Ok(a) => a,
        Err(_) => {
            cx.clear_exception();
            return ExportOutcome::Answered(Err(ApiError::mod_call(
                id,
                "value",
                format!("the arguments could not be read in {id} (out of memory)"),
            )));
        }
    };
    let n = cx.length(&args).unwrap_or(0).clamp(0, i64::try_from(ARGS).unwrap_or(16));
    let mut argv = Vec::with_capacity(usize::try_from(n).unwrap_or(0));
    for i in 0..n {
        argv.push(cx.get_index(&args, i).unwrap_or_else(|_| cx.undefined()));
    }
    let at = format!("its export {}, called by {}", crate::budget::cut(name, 64), call.caller);
    let saved_caller = callee.caller.replace(Some(call.caller.clone()));
    let saved_to = callee.fault_to.replace(caller.map(|c| c.weak()));
    let t0 = thread_user_ns();
    let called = callee.call_ex(&f, &cx.undefined(), &argv, &at, call.budget_ns, true);
    let took = thread_user_ns() - t0;
    *callee.caller.borrow_mut() = saved_caller;
    // (the caller's budget pays for it: spec 9.8)
    callee.frame_ns.set(callee.frame_ns.get() - took);
    if let Some(c) = caller {
        c.frame_ns.set(c.frame_ns.get() + took);
    }
    // (the callee's code can run here too, after its call: a getter of its answer, the own then of the promise it
    // answers with, the name or a field of what it threw. It is the call's: under what is left of the call's budget,
    // at least 1 ms, charged to the caller's frame, and an overrun there is the caller's fault)
    let conv = (call.budget_ns - took).max(CONVERSION_MIN_NS);
    let t1 = thread_user_ns();
    let saved = callee.deadline_in(conv);
    callee.interrupted.set(Interrupt::No);
    let outcome = answer(callee, call, called);
    let interrupted = callee.interrupted.get() != Interrupt::No;
    callee.deadline_restore(saved);
    callee.interrupted.set(Interrupt::No);
    *callee.fault_to.borrow_mut() = saved_to;
    let conv_took = thread_user_ns() - t1;
    if let Some(c) = caller {
        c.frame_ns.set(c.frame_ns.get() + conv_took);
        if interrupted || conv_took > conv {
            let what = format!(
                "the answer of {}'s {} ran {:.1} ms of CPU in {id}'s code (a getter, a then), over the {:.1} ms left of \
                 the call",
                id,
                crate::budget::cut(name, 64),
                conv_took as f64 / 1e6,
                conv as f64 / 1e6
            );
            c.fault(FaultKind::OverBudget, "a call of another mod's export", &what);
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use api::call::ModId;
    use api::disk::MemDisk;
    use api::manifest::{Reader, parse};
    use api::perms::Grants;
    use api::script::{ScriptHost, ScriptMod};
    use api::services::Services;
    use game_sites::MainThread;

    use crate::{QuickJsHost, ServiceHooks};

    fn write(dir: &std::path::Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().expect("a folder")).expect("made");
        std::fs::write(p, text).expect("written");
    }

    #[test]
    fn a_mod_imports_another_and_its_calls_are_answered_in_the_step() {
        host_sys::fake::reset();
        let main = MainThread::for_tests();
        let dir = std::env::temp_dir().join(format!("claysong-export-{}", std::process::id()));
        write(
            &dir,
            "lib/main.js",
            "let done = null;\n\
             export function add(a, b) { return a + b; }\n\
             export function slow() { return new Promise((r) => { done = r; }); }\n\
             export function finish(v) { done(v); }\n\
             export function boom() { throw new RangeError('no'); }\n",
        );
        write(
            &dir,
            "app/main.js",
            "import { add, slow, finish, boom } from 'mod:app/lib';\n\
             import { info } from 'claysong/log';\n\
             add(1, 2).then((v) => info('add ' + v));\n\
             slow().then((v) => info('slow ' + v));\n\
             finish(7);\n\
             boom().catch((e) => info('boom ' + e.name + ' ' + e.reason));\n",
        );
        let mut s = Services::for_tests(Arc::new(MemDisk::new()));
        let lib = Arc::new(
            parse(
                br#"{"id":"app/lib","name":"Lib","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js",
                    "exports":["add","slow","finish","boom"]}"#,
                Reader::Player,
            )
            .expect("a manifest"),
        );
        let app = Arc::new(
            parse(
                br#"{"id":"app/main","name":"Main","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js",
                    "dependencies":["app/lib"]}"#,
                Reader::Player,
            )
            .expect("a manifest"),
        );
        let (lib_id, app_id) = (ModId::new("app/lib"), ModId::new("app/main"));
        s.mod_starting(&main, &lib_id, &lib, &Grants::default(), false);
        s.mod_starting(&main, &app_id, &app, &Grants::default(), false);
        s.set_resolved(vec![(lib_id.clone(), lib), (app_id.clone(), app)]);
        let workers: crate::worker::WorkerServices =
            Arc::new(|| Box::new(Services::for_tests(Arc::new(MemDisk::new()))) as Box<dyn api::bindings::ApiServices>);
        let mut host = QuickJsHost::new(crate::NATIVES, Box::new(ServiceHooks), workers);
        for (id, folder) in [(&lib_id, "lib"), (&app_id, "app")] {
            let m = ScriptMod { id: id.clone(), root: dir.join(folder), entry: "main.js".into(), system: false };
            host.start(&main, &mut s, &m).expect("started");
        }
        host.frame_begin(&main, 1);
        s.together_step(&main, &mut host);
        let lines: Vec<String> = s.log_lines(&app_id).into_iter().map(|(_, l)| l).collect();
        assert!(lines.iter().any(|l| l == "add 3"), "{lines:?}");
        assert!(lines.iter().any(|l| l == "slow 7"), "{lines:?}");
        assert!(lines.iter().any(|l| l == "boom ModCallError threw"), "{lines:?}");
        assert!(host.caller_left_ns(&app_id) > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
