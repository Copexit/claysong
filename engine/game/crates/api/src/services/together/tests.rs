use std::collections::BTreeMap;
use std::sync::Arc;

use game_sites::MainThread;

use super::*;
use crate::call::{CallHost, HeapCounter, Promise, Settlements};
use crate::disk::MemDisk;
use crate::manifest::{Reader, parse};
use crate::perms::Grants;
use crate::value::CallbackId;

/// A call's host: promises numbered from a counter, a heap of its own, faults kept.
pub(crate) struct Host {
    settlements: Arc<Settlements>,
    next: u64,
    made: Vec<u64>,
    heap: Arc<HeapCounter>,
    faults: Vec<String>,
}

impl Host {
    pub(crate) fn new() -> Self {
        Host {
            settlements: Arc::default(),
            next: 0,
            made: Vec::new(),
            heap: HeapCounter::new(1 << 20),
            faults: Vec::new(),
        }
    }
}

impl CallHost for Host {
    fn promise(&mut self) -> Promise {
        self.next += 1;
        self.made.push(self.next);
        self.settlements.promise(self.next)
    }
    fn call_now(&mut self, _cb: CallbackId) -> ApiResult<Value> {
        Err(ApiError::host("none"))
    }
    fn keep(&mut self, _cb: CallbackId) {}
    fn release(&mut self, _cb: CallbackId) {}
    fn charge(&mut self, bytes: usize) -> Option<HeapCharge> {
        HeapCharge::take(&self.heap, bytes)
    }
    fn fault(&mut self, at: &str, what: &str) {
        self.faults.push(format!("{at}: {what}"));
    }
}

/// The engine's side, scripted: each export answers what the test set, every settle and delivery kept.
#[derive(Default)]
pub(crate) struct Engine {
    answers: BTreeMap<String, ExportOutcome>,
    calls: Vec<(String, String, String, String)>,
    settled: Vec<(String, u64, Result<Value, ApiError>)>,
    pub(crate) delivered: Vec<(String, String, Vec<Value>)>,
    spent: Vec<String>,
}

impl ScriptHost for Engine {
    fn start(
        &mut self,
        _: &MainThread,
        _: &mut Services,
        _: &crate::script::ScriptMod,
    ) -> Result<(), crate::script::StartError> {
        Ok(())
    }
    fn frame_begin(&mut self, _: &MainThread, _: u64) {}
    fn fire(&mut self, _: &MainThread, _: &mut Services, _: u16, _: &Value, _: Option<&ModId>) {}
    fn settle(&mut self, _: &MainThread, _: &mut Services) {}
    fn frame_end(&mut self, _: &MainThread) {}
    fn stop(&mut self, _: &MainThread, _: &ModId, _: &str) {}
    fn reap(&mut self, _: &MainThread) -> Vec<(ModId, crate::script::Stop)> {
        Vec::new()
    }
    fn deliver(&mut self, _: &MainThread, _: &mut Services, id: &ModId, kind: &str, args: &[Value]) {
        self.delivered.push((id.to_string(), kind.to_owned(), args.to_vec()));
    }
    fn caller_left_ns(&self, id: &ModId) -> i64 {
        if self.spent.iter().any(|s| s == id.as_str()) { 0 } else { 5_000_000 }
    }
    fn export_call(&mut self, _: &MainThread, _: &mut Services, call: &ExportCall<'_>) -> ExportOutcome {
        self.calls.push((
            call.caller.to_string(),
            call.callee.to_string(),
            call.name.to_owned(),
            call.args.as_str().to_owned(),
        ));
        self.answers.get(call.name).cloned().unwrap_or(ExportOutcome::NotRunning)
    }
    fn settle_now(
        &mut self,
        _: &MainThread,
        _: &mut Services,
        id: &ModId,
        promise: u64,
        result: Result<Value, ApiError>,
    ) -> bool {
        self.settled.push((id.to_string(), promise, result));
        true
    }
    fn heap_charge(&self, _id: &ModId, bytes: usize) -> Option<HeapCharge> {
        HeapCharge::take(&HeapCounter::new(1 << 20), bytes)
    }
}

pub(crate) fn manifest(json: &str, reader: Reader) -> Arc<ModManifest> {
    Arc::new(parse(json.as_bytes(), reader).unwrap_or_else(|e| panic!("{json}: {e:?}")))
}

/// Services with `app/main` (depending on `app/lib`, and optionally on the system mod `system/x`) and `app/lib`
/// (exporting `add` and `slow`), both running, every manifest linked.
fn two_mods(main: &MainThread) -> Services {
    host_sys::fake::reset();
    let mut s = Services::for_tests(Arc::new(MemDisk::new()));
    let app = manifest(
        r#"{"id":"app/main","name":"Main","version":"1.0.0","dependencies":["app/lib","? system/x"]}"#,
        Reader::Player,
    );
    let lib = manifest(
        r#"{"id":"app/lib","name":"Lib","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","exports":["add","slow"]}"#,
        Reader::Player,
    );
    let sys = manifest(
        r#"{"id":"system/x","name":"X","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","exports":["hello"]}"#,
        Reader::System,
    );
    for (id, m) in [("app/main", &app), ("app/lib", &lib)] {
        s.mod_starting(main, &ModId::new(id), m, &Grants::default(), false);
    }
    s.set_resolved(vec![(ModId::new("app/main"), app), (ModId::new("app/lib"), lib), (ModId::new("system/x"), sys)]);
    s
}

#[test]
fn names_are_the_cs() {
    assert!(local_ok("changed") && local_ok("a1B"));
    assert!(!local_ok("") && !local_ok("Changed") && !local_ok("a-b") && !local_ok(&"a".repeat(65)));
    assert_eq!(full_ok("me/mod:changed"), Some("me/mod"));
    assert_eq!(full_ok("me/mod:Changed"), None);
    assert_eq!(full_ok("nobody:changed"), None);
    assert!(registry_ok("hud") && registry_ok("me/mod:targets"));
    assert!(!registry_ok("targets"));
}

#[test]
fn values_cross_as_json_and_a_refusal_says_why() {
    assert_eq!(crossing(&Value::Null).unwrap().as_str(), "null");
    assert_eq!(crossing(&Value::String("a".into())).unwrap().as_str(), "\"a\"");
    assert_eq!(crossing(&Value::Int(3)).unwrap().as_str(), "3");
    assert!(crossing(&Value::Number(f64::NAN)).is_err());
    assert_eq!(crossing(&Value::Text("is a function".into())), Err("is a function".into()));
    assert!(crossing(&Value::Bytes(Arc::from(&b"x"[..]))).is_err());
}

#[test]
fn imports_follow_the_manifests_dependencies() {
    let main = MainThread::for_tests();
    let s = two_mods(&main);
    let me = ModId::new("app/main");
    assert_eq!(s.import_ok(&me, Context::Mod, "app/lib"), Ok(vec!["add".to_string(), "slow".to_string()]));
    // (an optional dependency on a system mod imports its exports, known while it is off)
    assert_eq!(s.import_ok(&me, Context::Mod, "system/x"), Ok(vec!["hello".to_string()]));
    assert!(s.import_ok(&me, Context::Worker, "app/lib").unwrap_err().contains("worker"));
    assert!(s.import_ok(&me, Context::Content, "app/lib").is_err());
    assert!(s.import_ok(&me, Context::Mod, "other/mod").unwrap_err().contains("dependencies"));
    assert!(s.import_ok(&me, Context::Mod, "Not An Id").is_err());
}

#[test]
fn a_call_is_answered_in_the_same_step_and_its_time_is_the_callers() {
    let main = MainThread::for_tests();
    let mut s = two_mods(&main);
    let me = ModId::new("app/main");
    let mut host = Host::new();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        let args = Value::Json(Json::parse("[1,2]").unwrap());
        assert_eq!(s.together_call(&mut cx, "app/lib", "add", &args), Ok(Value::Null));
        // (refusals: not a dependency, no such export, too many arguments, a value that cannot cross)
        let e = s.together_call(&mut cx, "other/mod", "add", &args).unwrap_err();
        assert_eq!((e.class, e.fields[1].as_deref()), (ErrorClass::ModCall, Some("refused")));
        let e = s.together_call(&mut cx, "app/lib", "nope", &args).unwrap_err();
        assert_eq!(e.fields[1].as_deref(), Some("no-export"));
        let many = Value::Json(Json::parse(&format!("[{}]", vec!["0"; 17].join(","))).unwrap());
        assert_eq!(s.together_call(&mut cx, "app/lib", "add", &many).unwrap_err().class, ErrorClass::Argument);
        let e = s.together_call(&mut cx, "app/lib", "add", &Value::Text("is a function".into())).unwrap_err();
        assert_eq!(e.fields[1].as_deref(), Some("value"));
    }
    assert!(host.heap.used() > 0, "the arguments waiting are charged to the caller's heap");
    let mut engine = Engine::default();
    engine.answers.insert("add".into(), ExportOutcome::Answered(Ok(Json::parse("3").unwrap())));
    s.together_step(&main, &mut engine);
    assert_eq!(engine.calls, vec![("app/main".into(), "app/lib".into(), "add".into(), "[1,2]".into())]);
    assert_eq!(engine.settled.len(), 1);
    let (who, promise, result) = &engine.settled[0];
    assert_eq!((who.as_str(), *promise), ("app/main", host.made[0]));
    assert_eq!(result, &Ok(Value::Json(Json::parse("3").unwrap())));
    assert_eq!(host.heap.used(), 0, "given back once the call was made");
}

#[test]
fn a_pending_answer_comes_through_together_answer_and_a_spent_caller_waits() {
    let main = MainThread::for_tests();
    let mut s = two_mods(&main);
    let me = ModId::new("app/main");
    let mut host = Host::new();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        s.together_call(&mut cx, "app/lib", "slow", &Value::Null).unwrap();
    }
    let mut engine = Engine::default();
    engine.answers.insert("slow".into(), ExportOutcome::Pending);
    s.together_step(&main, &mut engine);
    assert!(engine.settled.is_empty());
    let key = s.together.borrow().awaiting.keys().next().copied().expect("awaited");
    s.together_answer(key, Ok(Json::parse("\"done\"").unwrap()), None);
    s.together_answer(key, Ok(Json::null()), None); // (a second answer is no one's)
    engine.spent.push("app/main".into());
    s.together_step(&main, &mut engine);
    assert!(engine.settled.is_empty(), "the caller's budget is spent: its answer waits");
    engine.spent.clear();
    s.together_step(&main, &mut engine);
    assert_eq!(engine.settled.len(), 1);
    assert_eq!(engine.settled[0].2, Ok(Value::Json(Json::parse("\"done\"").unwrap())));
}

#[test]
fn a_callee_that_stops_answers_not_running() {
    let main = MainThread::for_tests();
    let mut s = two_mods(&main);
    let me = ModId::new("app/main");
    let mut host = Host::new();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        s.together_call(&mut cx, "app/lib", "slow", &Value::Null).unwrap();
    }
    let mut engine = Engine::default();
    engine.answers.insert("slow".into(), ExportOutcome::Pending);
    s.together_step(&main, &mut engine);
    s.mod_stopped(&main, &ModId::new("app/lib"));
    s.together_step(&main, &mut engine);
    let e = engine.settled[0].2.clone().unwrap_err();
    assert_eq!((e.class, e.fields[1].as_deref()), (ErrorClass::ModCall, Some("not-running")));
    assert!(e.message.contains("stopped before it answered"));
}

#[test]
fn load_answers_the_exports_of_a_running_mod() {
    let main = MainThread::for_tests();
    let mut s = two_mods(&main);
    let me = ModId::new("app/main");
    let mut host = Host::new();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        s.together_load(&mut cx, "app/lib").unwrap();
        s.together_load(&mut cx, "system/x").unwrap();
        assert_eq!(s.together_load(&mut cx, "other/mod").unwrap_err().class, ErrorClass::Argument);
    }
    let mut engine = Engine::default();
    s.together_step(&main, &mut engine);
    let names = Value::List(vec![Value::String("add".into()), Value::String("slow".into())]);
    assert_eq!(engine.settled[0].2, Ok(names));
    assert_eq!(engine.settled[1].2, Ok(Value::Null), "system/x is not running");
}

#[test]
fn events_reach_their_listeners_in_load_order_and_go_with_the_listen() {
    let main = MainThread::for_tests();
    let mut s = two_mods(&main);
    let (me, lib) = (ModId::new("app/main"), ModId::new("app/lib"));
    let mut host = Host::new();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        s.together_listen(&mut cx, "app/lib:changed", true).unwrap();
        assert_eq!(s.together_listen(&mut cx, "changed", true).unwrap_err().class, ErrorClass::Argument);
    }
    {
        let mut cx = CallCx::on_main(&main, &lib, &mut host);
        s.together_emit(&mut cx, "changed", &Value::Json(Json::parse("{\"a\":1}").unwrap())).unwrap();
        assert_eq!(s.together_emit(&mut cx, "app/lib:changed", &Value::Null).unwrap_err().class, ErrorClass::Argument);
    }
    let mut engine = Engine::default();
    s.together_step(&main, &mut engine);
    assert_eq!(engine.delivered.len(), 1);
    let (to, kind, args) = &engine.delivered[0];
    assert_eq!((to.as_str(), kind.as_str()), ("app/main", "event"));
    assert_eq!(args[0], Value::String("app/lib:changed".into()));
    assert_eq!(args[2], Value::String("app/lib".into()));
    // (the listener's mod stopped: its listen went with its journal)
    s.mod_stopped(&main, &me);
    {
        let mut cx = CallCx::on_main(&main, &lib, &mut host);
        s.together_emit(&mut cx, "changed", &Value::Null).unwrap();
    }
    s.together_step(&main, &mut engine);
    assert_eq!(engine.delivered.len(), 1);
}

#[test]
fn a_mod_emits_at_most_its_frames_events() {
    let main = MainThread::for_tests();
    let s = two_mods(&main);
    let lib = ModId::new("app/lib");
    let mut host = Host::new();
    let mut cx = CallCx::on_main(&main, &lib, &mut host);
    for _ in 0..EMITS_A_FRAME {
        s.together_emit(&mut cx, "tick", &Value::Null).unwrap();
    }
    assert_eq!(s.together_emit(&mut cx, "tick", &Value::Null).unwrap_err().class, ErrorClass::Limit);
}

#[test]
fn registries_list_in_load_order_tell_their_watchers_and_lose_a_stopped_mods_entries() {
    let main = MainThread::for_tests();
    let mut s = two_mods(&main);
    let (me, lib) = (ModId::new("app/main"), ModId::new("app/lib"));
    let mut host = Host::new();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        // (another mod's registry exists once it made it)
        assert_eq!(s.together_reg_watch(&mut cx, "app/lib:targets", true).unwrap_err().class, ErrorClass::Argument);
        s.together_reg_watch(&mut cx, "hud", true).unwrap();
        s.together_reg_add(&mut cx, "hud", &Value::String("main's".into())).unwrap();
    }
    {
        let mut cx = CallCx::on_main(&main, &lib, &mut host);
        assert_eq!(s.together_reg_add(&mut cx, "hud", &Value::Int(1)), Ok(Value::Int(2)));
        s.together_reg_add(&mut cx, "app/lib:targets", &Value::Null).unwrap();
        let big = Value::String("x".repeat(ENTRY_BYTES));
        assert_eq!(s.together_reg_add(&mut cx, "hud", &big).unwrap_err().class, ErrorClass::Limit);
    }
    let list = {
        let mut cx = CallCx::on_main(&main, &lib, &mut host);
        s.together_reg_list(&mut cx, "hud").unwrap()
    };
    let Value::List(items) = list else { panic!("a list") };
    let mods: Vec<&Value> = items
        .iter()
        .map(|i| match i {
            Value::Record(f) => &f[0].1,
            _ => panic!("records"),
        })
        .collect();
    assert_eq!(mods, vec![&Value::String("app/main".into()), &Value::String("app/lib".into())]);
    let mut engine = Engine::default();
    s.together_step(&main, &mut engine);
    assert_eq!(engine.delivered, vec![("app/main".into(), "registry".into(), vec![Value::String("hud".into())])]);
    s.mod_stopped(&main, &lib);
    let left = {
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        s.together_reg_list(&mut cx, "hud").unwrap()
    };
    assert!(matches!(left, Value::List(ref l) if l.len() == 1));
    // (a registry it made stays)
    assert!(s.together.borrow().registry("app/lib:targets").is_some());
}

#[test]
fn a_worker_has_no_mods_api() {
    let main = MainThread::for_tests();
    let s = two_mods(&main);
    let me = ModId::new("app/main");
    let mut host = Host::new();
    let mut cx = CallCx::elsewhere(Context::Worker, &me, &mut host);
    let e = s.together_listen(&mut cx, "app/lib:changed", true).unwrap_err();
    assert_eq!(e.class, ErrorClass::Context);
    assert!(e.message.contains("a worker has no mods API"));
}

#[test]
fn nothing_crosses_from_a_raw_mod_to_one_with_the_network() {
    let main = MainThread::for_tests();
    host_sys::fake::reset();
    let mut s = Services::for_tests(Arc::new(MemDisk::new()));
    let raw = manifest(
        r#"{"id":"app/raw","name":"Raw","version":"1.0.0","permissions":["romfs.read"],"dependencies":["app/net"]}"#,
        Reader::Player,
    );
    let net = manifest(
        r#"{"id":"app/net","name":"Net","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","permissions":["net:*"],"exports":["f"]}"#,
        Reader::Player,
    );
    s.mod_starting(&main, &ModId::new("app/raw"), &raw, &Grants::from_names(["romfs.read"]), false);
    s.mod_starting(&main, &ModId::new("app/net"), &net, &Grants::from_names(["net:*"]), false);
    s.set_resolved(vec![(ModId::new("app/raw"), Arc::clone(&raw)), (ModId::new("app/net"), Arc::clone(&net))]);
    assert!(s.raw_data(&ModId::new("app/raw")) && !s.raw_data(&ModId::new("app/net")));
    assert!(s.has_net(&ModId::new("app/net")) && !s.has_net(&ModId::new("app/raw")));
    let mut host = Host::new();
    {
        let me = ModId::new("app/raw");
        let mut cx = CallCx::on_main(&main, &me, &mut host);
        s.together_call(&mut cx, "app/net", "f", &Value::Null).unwrap();
    }
    let mut engine = Engine::default();
    s.together_step(&main, &mut engine);
    assert!(engine.calls.is_empty(), "the export was never called");
    let e = engine.settled[0].2.clone().unwrap_err();
    assert_eq!(e.fields[1].as_deref(), Some("refused"));
}

#[test]
fn the_frames_check_of_the_linked_manifests_is_the_same_list_in_order() {
    let s = Services::for_tests(Arc::new(MemDisk::new()));
    let m = |id: &str| manifest(&format!(r#"{{"id":"{id}","name":"N","version":"1.0.0"}}"#), Reader::Player);
    let (a, b) = (m("app/a"), m("app/b"));
    s.set_resolved(vec![(ModId::new("app/a"), Arc::clone(&a)), (ModId::new("app/b"), Arc::clone(&b))]);
    let list = |l: &[(&'static str, &Arc<ModManifest>)]| l.iter().map(|(i, m)| (*i, Arc::clone(m))).collect::<Vec<_>>();
    assert!(s.resolved_is(list(&[("app/a", &a), ("app/b", &b)]).into_iter()), "the same");
    assert!(!s.resolved_is(list(&[("app/a", &a)]).into_iter()), "one fewer");
    assert!(!s.resolved_is(list(&[("app/a", &a), ("app/b", &b), ("app/b", &b)]).into_iter()), "one more");
    let b2 = m("app/b");
    assert!(!s.resolved_is(list(&[("app/a", &a), ("app/b", &b2)]).into_iter()), "another manifest of the same id");
    // (another order: not the same list, though the same set; set again, it is)
    assert!(!s.resolved_is(list(&[("app/b", &b), ("app/a", &a)]).into_iter()));
    s.set_resolved(vec![(ModId::new("app/b"), Arc::clone(&b)), (ModId::new("app/a"), Arc::clone(&a))]);
    assert!(s.resolved_is(list(&[("app/b", &b), ("app/a", &a)]).into_iter()));
}
