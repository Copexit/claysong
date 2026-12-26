use std::sync::Arc;

use game_sites::MainThread;
use host_sys::fake::net as fake;
use host_sys::net::{EventKind, Kind, NetEvent, NetResult};

use super::*;
use crate::call::{CallHost, HeapCharge, HeapCounter, Promise, Settlements};
use crate::disk::MemDisk;
use crate::manifest::{ModManifest, Reader, parse};
use crate::perms::Grants;
use crate::value::{CallbackId, Json};

struct Host {
    settlements: Arc<Settlements>,
    next: u64,
}

impl CallHost for Host {
    fn promise(&mut self) -> Promise {
        self.next += 1;
        self.settlements.promise(self.next)
    }
    fn call_now(&mut self, _cb: CallbackId) -> ApiResult<Value> {
        Err(ApiError::host("none"))
    }
    fn keep(&mut self, _cb: CallbackId) {}
    fn release(&mut self, _cb: CallbackId) {}
    fn charge(&mut self, bytes: usize) -> Option<HeapCharge> {
        HeapCharge::take(&HeapCounter::new(1 << 20), bytes)
    }
    fn fault(&mut self, _at: &str, _what: &str) {}
}

fn host() -> Host {
    Host { settlements: Arc::default(), next: 0 }
}

/// What the engine's side was asked of: settles and deliveries.
#[derive(Default)]
struct Engine {
    settled: Vec<(String, u64, Result<Value, ApiError>)>,
    delivered: Vec<(String, String, Vec<Value>)>,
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
}

fn manifest(json: &str, reader: Reader) -> Arc<ModManifest> {
    Arc::new(parse(json.as_bytes(), reader).unwrap_or_else(|e| panic!("{json}: {e:?}")))
}

fn event(kind: EventKind, conn: u32) -> NetEvent {
    NetEvent {
        kind,
        conn,
        result: NetResult::Ok,
        status: 0,
        code: 0,
        binary: false,
        url: None,
        headers: None,
        protocol: None,
        reason: None,
        data: Vec::new(),
    }
}

/// Services with `app/net` running, granted `net:*`.
fn with_net(main: &MainThread) -> Services {
    host_sys::fake::reset();
    let mut s = Services::for_tests(Arc::new(MemDisk::new()));
    let m = manifest(r#"{"id":"app/net","name":"Net","version":"1.0.0","permissions":["net:*"]}"#, Reader::Player);
    s.mod_starting(main, &ModId::new("app/net"), &m, &Grants::from_names(["net:*"]), false);
    s
}

#[test]
fn a_connect_is_checked_before_anything_is_sent() {
    let main = MainThread::for_tests();
    host_sys::fake::reset();
    let mut s = Services::for_tests(Arc::new(MemDisk::new()));
    let m = manifest(r#"{"id":"app/a","name":"A","version":"1.0.0"}"#, Reader::Player);
    let me = ModId::new("app/a");
    s.mod_starting(&main, &me, &m, &Grants::default(), false);
    fake::set_available(Kind::WebSocket, true);
    let mut h = host();
    let mut cx = CallCx::on_main(&main, &me, &mut h);
    let e = s.net_connect(&mut cx, "wss://x.org/a", &Value::Null).unwrap_err();
    assert_eq!((e.class, e.fields[0].as_deref()), (ErrorClass::Permission, Some("net:wss://x.org")));
    assert_eq!(s.net_connect(&mut cx, "https://x.org", &Value::Null).unwrap_err().class, ErrorClass::Argument);
    let bad = Value::Json(Json::parse("[\"a b\"]").unwrap());
    assert_eq!(s.net_connect(&mut cx, "wss://x.org", &bad).unwrap_err().class, ErrorClass::Argument);
    let mut cx = CallCx::elsewhere(Context::Worker, &me, &mut h);
    assert_eq!(s.net_connect(&mut cx, "wss://x.org", &Value::Null).unwrap_err().class, ErrorClass::Context);
    assert!(fake::grants().is_empty() && fake::opens().is_empty());
}

#[test]
fn a_socket_opens_talks_and_closes() {
    let main = MainThread::for_tests();
    let mut s = with_net(&main);
    fake::set_available(Kind::WebSocket, true);
    let me = ModId::new("app/net");
    let mut h = host();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut h);
        let protocols = Value::Json(Json::parse("[\"a\",\"b\"]").unwrap());
        assert_eq!(s.net_connect(&mut cx, "wss://x.org/ws", &protocols), Ok(Value::Null));
    }
    let grants = fake::grants();
    assert_eq!(grants.len(), 1);
    assert!(grants[0].1.any);
    let (_, conn, open) = fake::opens().remove(0);
    assert_eq!((open.kind, open.protocols.as_str()), (Kind::WebSocket, "a, b"));
    fake::push(NetEvent { protocol: Some("b".into()), ..event(EventKind::Opened, conn) });
    fake::push(NetEvent { data: b"hi".to_vec(), ..event(EventKind::Data, conn) });
    fake::push(NetEvent { code: 1000, reason: Some("bye".into()), ..event(EventKind::Closed, conn) });
    let mut engine = Engine::default();
    s.net_step(&main, &mut engine);
    let v = engine.settled[0].2.clone().unwrap();
    assert_eq!(
        v,
        Value::List(vec![
            Value::Int(i64::from(conn)),
            Value::String("b".into()),
            Value::String("wss://x.org/ws".into())
        ])
    );
    assert_eq!(engine.delivered[0].1, "net-message");
    assert_eq!(engine.delivered[0].2[1], Value::String("hi".into()));
    assert_eq!(engine.delivered[1].1, "net-close");
    assert_eq!(engine.delivered[1].2[1..], [Value::Int(1000), Value::String("bye".into()), Value::Null]);
}

#[test]
fn a_fetch_gathers_its_answer_and_settles_once_it_ended() {
    let main = MainThread::for_tests();
    let mut s = with_net(&main);
    fake::set_available(Kind::Fetch, true);
    let me = ModId::new("app/net");
    let mut h = host();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut h);
        let headers = Value::Json(Json::parse("{\"accept\":\"text/plain\"}").unwrap());
        // (GET sends no body; a header of the network's own is refused)
        let e = s.net_fetch(&mut cx, "https://x.org", "GET", &headers, &Value::String("b".into()), 30.0).unwrap_err();
        assert_eq!(e.class, ErrorClass::Argument);
        let own = Value::Json(Json::parse("{\"Host\":\"y\"}").unwrap());
        assert_eq!(
            s.net_fetch(&mut cx, "https://x.org", "GET", &own, &Value::Null, 30.0).unwrap_err().class,
            ErrorClass::Argument
        );
        assert_eq!(s.net_fetch(&mut cx, "https://x.org/a", "GET", &headers, &Value::Null, 500.0), Ok(Value::Null));
    }
    let (_, conn, open) = fake::opens().remove(0);
    assert_eq!((open.headers.as_str(), open.timeout_ms), ("accept: text/plain\n", 30_000));
    fake::push(NetEvent { status: 200, headers: Some("a: 1\na: 2\n".into()), ..event(EventKind::Opened, conn) });
    fake::push(NetEvent { data: b"body".to_vec(), ..event(EventKind::Data, conn) });
    fake::push(event(EventKind::Closed, conn));
    let mut engine = Engine::default();
    s.net_step(&main, &mut engine);
    let Ok(Value::Record(f)) = engine.settled[0].2.clone() else { panic!("a record") };
    assert_eq!(f[0], ("status".into(), Value::Int(200)));
    assert_eq!(f[2].1, Value::Record(vec![("a".into(), Value::String("1, 2".into()))]));
    assert_eq!(f[4], ("text".into(), Value::String("body".into())));
}

#[test]
fn with_no_engine_a_connect_is_rejected_unavailable() {
    let main = MainThread::for_tests();
    let s = with_net(&main);
    let me = ModId::new("app/net");
    let mut h = host();
    let mut cx = CallCx::on_main(&main, &me, &mut h);
    let e = s.net_connect(&mut cx, "wss://x.org", &Value::Null).unwrap_err();
    assert_eq!((e.class, e.fields[1].as_deref()), (ErrorClass::Net, Some("unavailable")));
    assert!(s.net.borrow().conns.is_empty());
}

#[test]
fn the_engine_gone_ends_every_connection() {
    let main = MainThread::for_tests();
    let mut s = with_net(&main);
    fake::set_available(Kind::WebSocket, true);
    fake::set_available(Kind::Fetch, true);
    let me = ModId::new("app/net");
    let mut h = host();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut h);
        s.net_connect(&mut cx, "wss://x.org", &Value::Null).unwrap();
        s.net_fetch(&mut cx, "https://x.org", "GET", &Value::Null, &Value::Null, 30.0).unwrap();
    }
    let ws = fake::opens()[0].1;
    fake::push(event(EventKind::Opened, ws));
    fake::push_gone();
    let mut engine = Engine::default();
    s.net_step(&main, &mut engine);
    assert_eq!(engine.delivered.iter().filter(|d| d.1 == "net-close").count(), 1);
    let rejected: Vec<_> = engine.settled.iter().filter_map(|(_, _, r)| r.clone().err()).collect();
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].fields[1].as_deref(), Some("unavailable"));
    assert!(s.net.borrow().conns.is_empty());
    assert!(s.net.borrow().gone_until > 0);
    // (no connection for 10 s: the next connect is refused at once)
    let mut cx = CallCx::on_main(&main, &me, &mut h);
    assert_eq!(s.net_connect(&mut cx, "wss://x.org", &Value::Null).unwrap_err().class, ErrorClass::Net);
}

#[test]
fn ipc_needs_the_permission_and_the_endpoint_declared() {
    let main = MainThread::for_tests();
    host_sys::fake::reset();
    let mut s = Services::for_tests(Arc::new(MemDisk::new()));
    let m = manifest(
        r#"{"id":"system/d","name":"D","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","permissions":["ipc"],"ipc":["unix:/tmp/d-{0-9}"]}"#,
        Reader::System,
    );
    let me = ModId::new("system/d");
    s.mod_starting(&main, &me, &m, &Grants::from_names(["ipc"]), true);
    let mut h = host();
    let conn = {
        let mut cx = CallCx::on_main(&main, &me, &mut h);
        assert_eq!(s.ipc_connect(&mut cx, "unix:/tmp/other").unwrap_err().class, ErrorClass::Permission);
        assert_eq!(s.ipc_connect(&mut cx, "unix:/tmp/d-{1-2}").unwrap_err().class, ErrorClass::Argument);
        // (no engine: a number at once, closed at the next step)
        let Ok(Value::Int(conn)) = s.ipc_connect(&mut cx, "unix:/tmp/d-3") else { panic!("a connection") };
        assert_eq!(s.ipc_send(&mut cx, &Value::Int(conn), &Value::Bytes(Arc::from(&b"x"[..]))), Ok(Value::Bool(false)));
        conn
    };
    let mut engine = Engine::default();
    s.net_step(&main, &mut engine);
    let (to, kind, args) = &engine.delivered[0];
    assert_eq!((to.as_str(), kind.as_str()), ("system/d", "ipc-closed"));
    assert_eq!(args[0], Value::Int(conn));
    assert_eq!(args[2], Value::String("unavailable".into()));
    assert!(s.net.borrow().conns.is_empty());
}

#[test]
fn a_stopped_mods_connections_close_and_its_grant_is_withdrawn() {
    let main = MainThread::for_tests();
    let mut s = with_net(&main);
    fake::set_available(Kind::WebSocket, true);
    let me = ModId::new("app/net");
    let mut h = host();
    {
        let mut cx = CallCx::on_main(&main, &me, &mut h);
        s.net_connect(&mut cx, "wss://x.org", &Value::Null).unwrap();
    }
    let conn = fake::opens()[0].1;
    s.mod_stopped(&main, &me);
    assert_eq!(fake::closes(), vec![(conn, 1001, "the mod stopped".to_string())]);
    let grants = fake::grants();
    let last = &grants.last().expect("withdrawn").1;
    assert!(!last.any && last.origins.is_empty() && last.ipc.is_empty());
}

#[test]
fn the_limits_are_the_guides() {
    let Value::Record(l) = Services::net_limits() else { panic!("a record") };
    assert_eq!(l[0], ("connections".into(), Value::Int(8)));
    let Value::Record(l) = Services::ipc_limits() else { panic!("a record") };
    assert_eq!(l[3], ("connectsPer10s".into(), Value::Int(40)));
}

/// B10: the game sends a running mod's grants within its manifest's required network (`ModManifest::network`, the
/// rule the builder bounds it by), so an optional origin granted in the game is not sent and never costs the
/// required ones there.
#[test]
fn an_optional_origin_granted_is_not_sent_and_the_required_ones_are() {
    let main = MainThread::for_tests();
    host_sys::fake::reset();
    let mut s = Services::for_tests(Arc::new(MemDisk::new()));
    let m = manifest(
        r#"{"id":"app/net","name":"Net","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","net":["wss://a.org","wss://b.org"],
            "optionalPermissions":["net:wss://b.org"]}"#,
        Reader::Player,
    );
    assert_eq!(m.network(), ["net:wss://a.org"]);
    let id = ModId::new("app/net");
    s.mod_starting(&main, &id, &m, &Grants::from_names(["net:wss://a.org", "net:wss://b.org"]), false);
    let g = s.grant_of(&id);
    assert_eq!(g.origins, ["wss://a.org"], "{g:?}");
    assert!(!g.any && !g.lan);
}

/// A mod's tests, "tests:<id>", reach what their mod may, as its tests in the game do everything else: its grants, its
/// manifest, and its id, the only one the builder knows a manifest by. No more than the mod, and nothing of another's.
#[test]
fn a_mods_tests_reach_what_the_mod_may_and_no_more() {
    let main = MainThread::for_tests();
    host_sys::fake::reset();
    let mut s = Services::for_tests(Arc::new(MemDisk::new()));
    let m = manifest(
        r#"{"id":"app/net","name":"Net","version":"1.0.0","api":"0.3","runtime":"js","entry":"main.js","net":["wss://a.org","wss://b.org"],
            "optionalPermissions":["net:wss://b.org"]}"#,
        Reader::Player,
    );
    let id = ModId::new("app/net");
    s.mod_starting(&main, &id, &m, &Grants::from_names(["net:wss://a.org", "net:wss://b.org"]), false);
    let tests = ModId::new("tests:app/net");
    let g = s.grant_of(&tests);
    assert!(g.origins.is_empty() && !g.any && !g.lan, "no runner: no grant ({g:?})");
    s.perms.get_mut().runner_of("tests:app/net", "app/net", Grants::from_names(["state.write"]));
    let g = s.grant_of(&tests);
    assert_eq!((g.id.as_str(), &g.origins[..]), ("app/net", &["wss://a.org".to_owned()][..]), "{g:?}");
    assert!(!g.any && !g.lan && g.ipc.is_empty());
    assert_eq!(g.origins, s.grant_of(&id).origins, "as the mod");
    // (another mod's tests: nothing of this one's)
    assert!(s.grant_of(&ModId::new("tests:app/other")).origins.is_empty());
}
