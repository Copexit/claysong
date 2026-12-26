//! The engine against local servers (127.0.0.1 only, a test CA of its own: nothing here reaches the internet): fetches,
//! redirects, the address rule and its pinning, limits and caps, WebSockets, grants in the broker, local endpoints, and
//! the raw frames.
#![allow(clippy::too_many_arguments, clippy::result_large_err)]

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use net_broker::wire::{self, ty};
use net_broker::{
    Bound, Config, Engine, EngineMsg, FrameConnection, GameMsg, Grant, GrantBounds, Kind, NetResult, Open, Resolve,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig, ServerConnection, StreamOwned};

const CA: &[u8] = include_bytes!("certs/ca.pem");
const CERT: &[u8] = include_bytes!("certs/server.pem");
const KEY: &[u8] = include_bytes!("certs/server.key");

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn client_tls() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_slice(CA).unwrap()).unwrap();
    let mut c = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(c)
}

fn server_tls() -> Arc<ServerConfig> {
    let cert = CertificateDer::from_pem_slice(CERT).unwrap();
    let key = PrivateKeyDer::from_pem_slice(KEY).unwrap();
    Arc::new(
        ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap(),
    )
}

type Tls = StreamOwned<ServerConnection, TcpStream>;

/// A TLS server on 127.0.0.1: each connection handled by `f` on a thread of its own. Its port, and how many it took.
fn serve(f: impl Fn(Tls) + Send + Sync + 'static) -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let n = Arc::new(AtomicUsize::new(0));
    let (f, count, cfg) = (Arc::new(f), n.clone(), server_tls());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            count.fetch_add(1, Ordering::SeqCst);
            let (f, cfg) = (f.clone(), cfg.clone());
            std::thread::spawn(move || {
                let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
                let Ok(c) = ServerConnection::new(cfg) else { return };
                let mut t = StreamOwned::new(c, s);
                while t.conn.is_handshaking() {
                    if t.conn.complete_io(&mut t.sock).is_err() {
                        return;
                    }
                }
                f(t);
            });
        }
    });
    (port, n)
}

/// A TCP server that takes connections and never answers (they stay open while it runs).
fn silent() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for s in l.incoming().flatten() {
            held.push(s);
        }
    });
    port
}

struct Req {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_req(t: &mut Tls) -> Option<Req> {
    let mut buf = Vec::new();
    let mut b = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = t.read(&mut b).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&b[..n]);
    };
    let mut hs = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Request::new(&mut hs);
    r.parse(&buf[..end]).ok()?;
    let headers: HashMap<String, String> = r
        .headers
        .iter()
        .map(|h| (h.name.to_ascii_lowercase(), String::from_utf8_lossy(h.value).into_owned()))
        .collect();
    let (method, path) = (r.method?.to_string(), r.path?.to_string());
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = buf[end..].to_vec();
    while body.len() < len {
        let n = t.read(&mut b).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&b[..n]);
    }
    Some(Req { method, path, headers, body })
}

fn respond(t: &mut Tls, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    let _ = t.write_all(out.as_bytes());
    let _ = t.write_all(body);
    let _ = t.flush();
    t.conn.send_close_notify();
    let _ = t.flush();
}

/// An HTTP server: `f` answers each request.
fn http(f: impl Fn(&Req, &mut Tls) + Send + Sync + 'static) -> (u16, Arc<AtomicUsize>) {
    serve(move |mut t| {
        if let Some(r) = read_req(&mut t) {
            f(&r, &mut t);
        }
    })
}

/// A resolver of a table, counting its lookups.
#[derive(Default)]
struct Table {
    map: Mutex<HashMap<String, Vec<IpAddr>>>,
    calls: AtomicUsize,
}
impl Table {
    fn with(names: &[(&str, &[&str])]) -> Arc<Self> {
        let t = Self::default();
        for (n, a) in names {
            t.map.lock().unwrap().insert(n.to_string(), a.iter().map(|s| s.parse().unwrap()).collect());
        }
        Arc::new(t)
    }
}
impl Resolve for Table {
    fn resolve(&self, host: &str, _: u16) -> io::Result<Vec<IpAddr>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.map.lock().unwrap().get(host).cloned().ok_or_else(|| io::Error::other("no such host"))
    }
}

fn local_names() -> Arc<Table> {
    Table::with(&[
        ("a.test", &["127.0.0.1"]),
        ("b.test", &["127.0.0.1"]),
        ("c.test", &["127.0.0.1"]),
        ("localhost", &["127.0.0.1"]),
    ])
}

struct H {
    engine: Engine,
    rx: Receiver<(u32, EngineMsg)>,
    early: Vec<(u32, EngineMsg)>,
}

impl H {
    fn new(cfg: Config) -> Self {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let engine = Engine::new(cfg, Arc::new(move |c, m| tx.lock().unwrap().send((c, m)).is_ok()));
        Self { engine, rx, early: Vec::new() }
    }
    fn local() -> Self {
        Self::with_resolver(local_names())
    }
    fn with_resolver(r: Arc<Table>) -> Self {
        Self::new(Config { resolver: r, tls: Some(client_tls()), ..Config::default() })
    }
    fn grant(&self, mod_num: u32, lan: bool, origins: &[String]) {
        let g = Grant { mod_num, any: false, lan, origins: origins.to_vec(), ipc: vec![], id: "o/n".into() };
        assert!(self.engine.handle(0, GameMsg::Grant(g)));
    }
    fn open(
        &self,
        conn: u32,
        mod_num: u32,
        kind: Kind,
        url: &str,
        method: &str,
        headers: &str,
        body: &[u8],
        timeout_ms: u32,
    ) {
        let o = Open {
            mod_num,
            kind,
            timeout_ms,
            url: url.into(),
            method: method.into(),
            protocols: String::new(),
            headers: headers.into(),
            body: body.to_vec(),
        };
        assert!(self.engine.handle(conn, GameMsg::Open(o)));
    }
    fn get(&self, conn: u32, mod_num: u32, url: &str) {
        self.open(conn, mod_num, Kind::Fetch, url, "GET", "", b"", 10_000);
    }
    /// The next message of `conn`, within `wait`.
    fn next(&mut self, conn: u32, wait: Duration) -> EngineMsg {
        if let Some(i) = self.early.iter().position(|(c, _)| *c == conn) {
            return self.early.remove(i).1;
        }
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let (c, m) = self.rx.recv_timeout(left).unwrap_or_else(|_| panic!("no message for {conn} in {wait:?}"));
            if c == conn {
                return m;
            }
            self.early.push((c, m));
        }
    }
    /// Every message of `conn` to its CLOSED.
    fn all(&mut self, conn: u32) -> Vec<EngineMsg> {
        let mut v = Vec::new();
        loop {
            let m = self.next(conn, Duration::from_secs(15));
            let end = matches!(m, EngineMsg::Closed { .. });
            v.push(m);
            if end {
                return v;
            }
        }
    }
    fn closed(&mut self, conn: u32) -> (NetResult, u16, String) {
        match self.all(conn).pop() {
            Some(EngineMsg::Closed { result, code, reason }) => (result, code, reason),
            m => panic!("{m:?}"),
        }
    }
}

fn opened(m: &EngineMsg) -> (NetResult, u16, String, String) {
    match m {
        EngineMsg::Opened { result, status, url, headers, .. } => (*result, *status, url.clone(), headers.clone()),
        m => panic!("not OPENED: {m:?}"),
    }
}

#[test]
fn a_fetch_works_and_says_its_status_headers_and_body() {
    let (port, _) = http(|r, t| {
        assert_eq!(r.path, "/x?y=1");
        assert!(r.headers["host"].starts_with("a.test:"));
        let mine = r.headers.get("x-mine").cloned().unwrap_or_default();
        respond(t, "200 OK", &[("Content-Type", "text/plain"), ("X-Echo", &mine)], b"hello");
    });
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.open(1, 1, Kind::Fetch, &format!("{origin}/x?y=1#frag"), "GET", "X-Mine: v\n", b"", 10_000);
    let msgs = h.all(1);
    let (r, status, url, headers) = opened(&msgs[0]);
    assert_eq!((r, status), (NetResult::Ok, 200));
    assert_eq!(url, format!("{origin}/x?y=1#frag"));
    assert!(headers.contains("content-type: text/plain\n"), "{headers}");
    assert!(headers.contains("x-echo: v\n"), "{headers}");
    assert_eq!(msgs[1], EngineMsg::Data { binary: true, data: b"hello".to_vec() });
    assert_eq!(msgs[2], EngineMsg::Closed { result: NetResult::Ok, code: 0, reason: String::new() });
}

#[test]
fn a_bare_address_host_is_fetched() {
    let (port, _) = http(|_, t| respond(t, "204 No Content", &[], b""));
    let mut h = H::local();
    let origin = format!("https://127.0.0.1:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.get(1, 1, &format!("{origin}/"));
    let msgs = h.all(1);
    assert_eq!(opened(&msgs[0]).0, NetResult::Ok, "{msgs:?}");
    assert_eq!(opened(&msgs[0]).1, 204);
}

#[test]
fn local_addresses_need_net_lan_and_nothing_is_connected_without_it() {
    let (port, taken) = http(|_, t| respond(t, "200 OK", &[], b"x"));
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, false, std::slice::from_ref(&origin));
    h.get(1, 1, &format!("{origin}/"));
    let msgs = h.all(1);
    assert_eq!(opened(&msgs[0]).0, NetResult::Address);
    assert!(
        matches!(&msgs[1], EngineMsg::Closed { result: NetResult::Address, reason, .. } if reason.contains("net.lan"))
    );
    h.grant(2, false, &[format!("https://127.0.0.1:{port}")]);
    h.get(2, 2, &format!("https://127.0.0.1:{port}/"));
    assert_eq!(h.closed(2).0, NetResult::Address);
    assert_eq!(taken.load(Ordering::SeqCst), 0);
}

#[test]
fn a_host_with_one_local_address_among_public_ones_is_refused() {
    // (a lookup that answers a public address and a private one: the connection could use either, so it is refused,
    // before any connect is tried)
    let r = Table::with(&[("rebind.test", &["203.0.113.5", "127.0.0.1"])]);
    let mut h = H::with_resolver(r.clone());
    h.grant(1, false, &["https://rebind.test".into()]);
    h.get(1, 1, "https://rebind.test/");
    assert_eq!(h.closed(1).0, NetResult::Address);
    assert_eq!(r.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn every_hop_is_looked_up_once_and_connected_to_the_address_checked() {
    // (the lookup answers 127.0.0.1, then 127.0.0.2, where no server is: each hop is looked up once and goes to what
    // that lookup said, never to another answer)
    let (port, _) = http(|r, t| {
        if r.path == "/one" {
            respond(t, "302 Found", &[("Location", "/two")], b"");
        } else {
            respond(t, "200 OK", &[], b"two");
        }
    });
    struct Shifty(AtomicUsize);
    impl Resolve for Shifty {
        fn resolve(&self, _: &str, _: u16) -> io::Result<Vec<IpAddr>> {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec![if n.is_multiple_of(2) { "127.0.0.1" } else { "127.0.0.2" }.parse().unwrap()])
        }
    }
    let shifty = Arc::new(Shifty(AtomicUsize::new(0)));
    let mut h = H::new(Config { resolver: shifty.clone(), tls: Some(client_tls()), ..Config::default() });
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    // (Windows asks a closed port again for 2 s before it says so)
    h.open(1, 1, Kind::Fetch, &format!("{origin}/one"), "GET", "", b"", 10_000);
    // (hop 2's lookup says 127.0.0.2, where nothing listens: it fails there rather than reach the server again)
    let msgs = h.all(1);
    assert_eq!(opened(&msgs[0]).0, NetResult::Failed, "{msgs:?}");
    assert_eq!(shifty.0.load(Ordering::SeqCst), 2);
}

#[test]
fn origins_not_granted_and_wrong_schemes_are_refused() {
    let mut h = H::local();
    h.grant(1, true, &["https://a.test".into()]);
    h.get(1, 1, "https://b.test/");
    assert!(h.closed(1).2.contains("not an origin the mod was granted"));
    h.get(2, 1, "wss://a.test/");
    assert_eq!(h.closed(2).0, NetResult::Refused);
    h.open(3, 1, Kind::WebSocket, "https://a.test/", "", "", b"", 0);
    assert_eq!(h.closed(3).0, NetResult::Refused);
    h.get(4, 9, "https://a.test/");
    assert!(h.closed(4).2.contains("no network permission"));
    h.open(5, 1, Kind::Fetch, "https://a.test/", "GET", "Host: evil\n", b"", 0);
    assert!(h.closed(5).2.contains("the network's own"));
    h.open(6, 1, Kind::Fetch, "https://a.test/", "TRACE", "", b"", 0);
    assert_eq!(h.closed(6).0, NetResult::Refused);
    h.open(7, 1, Kind::Fetch, "https://a.test/", "GET", "", b"body", 0);
    assert_eq!(h.closed(7).0, NetResult::Refused);
}

fn redirector(hops: usize, last: &'static str) -> (u16, Arc<AtomicUsize>) {
    http(move |r, t| {
        let n: usize = r.path.trim_start_matches('/').parse().unwrap_or(0);
        if n < hops {
            let loc = if n + 1 == hops && !last.is_empty() { last.to_string() } else { format!("/{}", n + 1) };
            respond(t, "302 Found", &[("Location", &loc)], b"");
        } else {
            respond(t, "200 OK", &[], format!("at {n}").as_bytes());
        }
    })
}

#[test]
fn redirects_are_followed_five_times_at_most() {
    let (port, _) = redirector(5, "");
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.get(1, 1, &format!("{origin}/0"));
    let msgs = h.all(1);
    assert_eq!(opened(&msgs[0]).2, format!("{origin}/5"));
    assert_eq!(msgs[1], EngineMsg::Data { binary: true, data: b"at 5".to_vec() });
    let (port, _) = redirector(6, "");
    let origin = format!("https://a.test:{port}");
    h.grant(2, true, std::slice::from_ref(&origin));
    h.get(2, 2, &format!("{origin}/0"));
    assert_eq!(h.closed(2).0, NetResult::Redirect);
}

#[test]
fn a_redirect_to_a_host_not_granted_or_not_https_is_not_followed() {
    let (port, taken) = http(|r, t| {
        let loc = if r.path == "/b" { "https://b.test:1/" } else { "http://a.test/" };
        respond(t, "301 Moved", &[("Location", loc)], b"");
    });
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.get(1, 1, &format!("{origin}/b"));
    assert_eq!(h.closed(1).0, NetResult::Redirect);
    h.get(2, 1, &format!("{origin}/h"));
    assert_eq!(h.closed(2).0, NetResult::Redirect);
    assert_eq!(taken.load(Ordering::SeqCst), 2);
}

#[test]
fn a_redirect_to_another_granted_origin_is_checked_and_followed() {
    let (pb, _) = http(|_, t| respond(t, "200 OK", &[], b"b"));
    let (pa, _) =
        http(move |_, t| respond(t, "307 Temporary", &[("Location", &format!("https://b.test:{pb}/z"))], b""));
    let mut h = H::local();
    let (a, b) = (format!("https://a.test:{pa}"), format!("https://b.test:{pb}"));
    h.grant(1, true, &[a.clone(), b.clone()]);
    h.get(1, 1, &format!("{a}/"));
    let msgs = h.all(1);
    assert_eq!(opened(&msgs[0]).2, format!("{b}/z"));
    // (b granted, but without net.lan the second hop's address is refused: as a redirect)
    let mut h = H::local();
    h.grant(1, false, &[a.clone(), b.clone()]);
    h.get(1, 1, &format!("{a}/"));
    assert_eq!(h.closed(1).0, NetResult::Address);
}

#[test]
fn a_redirect_to_another_origin_drops_the_mods_credentials() {
    let seen = |r: &Req| {
        let mut v: Vec<&str> =
            ["authorization", "cookie", "x-mine"].into_iter().filter(|k| r.headers.contains_key(*k)).collect();
        v.sort_unstable();
        v.join(",")
    };
    let (pb, _) = http(move |r, t| respond(t, "200 OK", &[], seen(r).as_bytes()));
    let (pa, _) = http(move |r, t| match r.path.as_str() {
        "/same" => respond(t, "308 Permanent", &[("Location", "/end")], b""),
        "/end" => respond(t, "200 OK", &[], seen(r).as_bytes()),
        _ => respond(t, "307 Temporary", &[("Location", &format!("https://b.test:{pb}/z"))], b""),
    });
    let mut h = H::local();
    let (a, b) = (format!("https://a.test:{pa}"), format!("https://b.test:{pb}"));
    h.grant(1, true, &[a.clone(), b]);
    let hd = "Authorization: Bearer x\nCookie: c=1\nX-Mine: v\n";
    h.open(1, 1, Kind::Fetch, &format!("{a}/same"), "GET", hd, b"", 10_000);
    let all = b"authorization,cookie,x-mine".to_vec();
    assert_eq!(h.all(1)[1], EngineMsg::Data { binary: true, data: all });
    h.open(2, 1, Kind::Fetch, &format!("{a}/cross"), "GET", hd, b"", 10_000);
    assert_eq!(h.all(2)[1], EngineMsg::Data { binary: true, data: b"x-mine".to_vec() });
}

#[test]
fn a_303_becomes_a_get_and_a_307_keeps_the_body() {
    let (port, _) = http(|r, t| match r.path.as_str() {
        "/303" => respond(t, "303 See Other", &[("Location", "/echo")], b""),
        "/307" => respond(t, "307 Temporary", &[("Location", "/echo")], b""),
        _ => {
            let e = format!("{} {}", r.method, String::from_utf8_lossy(&r.body));
            respond(t, "200 OK", &[], e.as_bytes());
        }
    });
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.open(1, 1, Kind::Fetch, &format!("{origin}/303"), "POST", "", b"data", 10_000);
    assert_eq!(h.all(1)[1], EngineMsg::Data { binary: true, data: b"GET ".to_vec() });
    h.open(2, 1, Kind::Fetch, &format!("{origin}/307"), "POST", "", b"data", 10_000);
    assert_eq!(h.all(2)[1], EngineMsg::Data { binary: true, data: b"POST data".to_vec() });
}

#[test]
fn bodies_past_the_limit_and_chunked_bodies() {
    let (port, _) = http(|r, t| {
        if r.path == "/big" {
            respond(t, "200 OK", &[], &vec![7u8; (1 << 20) + 1]);
        } else {
            let body = if r.path == "/chunked" {
                "5\r\nhello\r\n6;x=y\r\n world\r\n0\r\nT: v\r\n\r\n".to_string()
            } else {
                // (chunks past the limit)
                let c = format!("{:x}\r\n{}\r\n", 600_000, "z".repeat(600_000));
                format!("{c}{c}0\r\n\r\n")
            };
            let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            let _ = t.write_all(head.as_bytes());
            let _ = t.write_all(body.as_bytes());
            let _ = t.flush();
        }
    });
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.get(1, 1, &format!("{origin}/big"));
    assert_eq!(h.closed(1).0, NetResult::Limit);
    h.get(2, 1, &format!("{origin}/chunked"));
    assert_eq!(h.all(2)[1], EngineMsg::Data { binary: true, data: b"hello world".to_vec() });
    h.get(3, 1, &format!("{origin}/chunkedbig"));
    assert_eq!(h.closed(3).0, NetResult::Limit);
}

#[test]
fn transfer_codings_are_chunked_last_or_refused() {
    let (port, _) = http(|r, t| {
        let te = match r.path.as_str() {
            "/upper" => "Chunked",
            "/gzip-last" => "chunked, gzip",
            "/gzip-first" => "gzip, chunked",
            _ => "chunked, chunked",
        };
        let head = format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: {te}\r\nConnection: close\r\n\r\n");
        let _ = t.write_all(head.as_bytes());
        let _ = t.write_all(b"2\r\nhi\r\n0\r\n\r\n");
        let _ = t.flush();
    });
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.get(1, 1, &format!("{origin}/upper"));
    assert_eq!(h.all(1)[1], EngineMsg::Data { binary: true, data: b"hi".to_vec() });
    for (conn, path, says) in [(2, "gzip-last", "end in chunked"), (3, "gzip-first", "gzip"), (4, "twice", "twice")] {
        h.get(conn, 1, &format!("{origin}/{path}"));
        let (r, _, why) = h.closed(conn);
        assert_eq!(r, NetResult::Failed, "{path}: {why}");
        assert!(why.contains(says), "{path}: {why}");
    }
}

#[test]
fn informational_responses_and_heads_are_bounded() {
    let (port, _) = http(|r, t| {
        let one = b"HTTP/1.1 100 Continue\r\n\r\n";
        match r.path.as_str() {
            "/two" => {
                let _ = t.write_all(one);
                let _ = t.write_all(b"HTTP/1.1 103 Early Hints\r\nLink: </x>\r\n\r\n");
                respond(t, "200 OK", &[], b"ok");
            }
            "/flood" => {
                // (1xx after 1xx, each split across reads, until the fetch gives up)
                for _ in 0..100_000 {
                    if t.write_all(&one[..10]).and_then(|()| t.flush()).is_err() {
                        return;
                    }
                    if t.write_all(&one[10..]).and_then(|()| t.flush()).is_err() {
                        return;
                    }
                }
            }
            _ => {
                let long = "v".repeat(20 << 10);
                respond(t, "200 OK", &[("X-Long", &long)], b"");
            }
        }
    });
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.get(1, 1, &format!("{origin}/two"));
    assert_eq!(h.all(1)[1], EngineMsg::Data { binary: true, data: b"ok".to_vec() });
    let t0 = Instant::now();
    h.get(2, 1, &format!("{origin}/flood"));
    let (r, _, why) = h.closed(2);
    assert_eq!(r, NetResult::Failed, "{why}");
    assert!(why.contains("informational"), "{why}");
    assert!(t0.elapsed() < Duration::from_secs(5));
    h.get(3, 1, &format!("{origin}/long"));
    let (r, _, why) = h.closed(3);
    assert_eq!(r, NetResult::Failed, "{why}");
    assert!(why.contains("too long"), "{why}");
}

#[test]
fn a_fetch_times_out_and_a_close_or_a_grant_taken_back_ends_it() {
    let port = silent();
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    let t0 = Instant::now();
    h.open(1, 1, Kind::Fetch, &format!("{origin}/"), "GET", "", b"", 300);
    assert_eq!(h.closed(1).0, NetResult::Timeout);
    assert!(t0.elapsed() < Duration::from_secs(3));
    h.get(2, 1, &format!("{origin}/"));
    std::thread::sleep(Duration::from_millis(200));
    assert!(h.engine.handle(2, GameMsg::Close { code: 1000, reason: String::new() }));
    assert_eq!(h.closed(2), (NetResult::Failed, 0, "closed".into()));
    h.get(3, 1, &format!("{origin}/"));
    std::thread::sleep(Duration::from_millis(200));
    h.grant(1, true, &[]);
    let (r, _, why) = h.closed(3);
    assert_eq!(r, NetResult::Refused);
    assert!(why.contains("taken back"));
}

#[test]
fn per_mod_engine_and_grant_caps() {
    let port = silent();
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    for m in 1..=9 {
        h.grant(m, true, std::slice::from_ref(&origin));
    }
    let url = format!("{origin}/");
    for c in 1..=8 {
        h.get(c, 1, &url);
    }
    h.get(9, 1, &url);
    let (r, _, why) = h.closed(9);
    assert_eq!(r, NetResult::Limit);
    assert!(why.contains("at most 8"), "{why}");
    // (eight more mods: 64 in all, the 65th refused for the engine's cap)
    let mut c = 100;
    for m in 2..=8 {
        for _ in 0..8 {
            c += 1;
            h.get(c, m, &url);
        }
    }
    let t0 = Instant::now();
    while h.engine.connections() < 64 && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(h.engine.connections(), 64);
    h.get(999, 9, &url);
    let (r, _, why) = h.closed(999);
    assert_eq!(r, NetResult::Limit);
    assert!(why.contains("64"), "{why}");
    h.engine.stop_all("test over");
    assert!(h.engine.wait_idle(Duration::from_secs(5)));
    // (grants: 256 kept; a 257th mod number is granted nothing)
    let h = H::local();
    for m in 1000..1256 {
        h.grant(m, false, std::slice::from_ref(&origin));
    }
    let mut h = h;
    h.grant(5000, false, std::slice::from_ref(&origin));
    h.get(1, 5000, &url);
    assert!(h.closed(1).2.contains("no network permission"));
    // (a grant replaced is not a new one)
    h.grant(1000, false, &["https://c.test".into()]);
    h.get(2, 1000, "https://c.test/");
    assert_eq!(h.closed(2).0, NetResult::Address);
}

#[test]
fn messages_the_engine_cannot_read_fail_their_connection() {
    let port = silent();
    let mut h = H::local();
    let origin = format!("https://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    h.engine.unreadable(ty::OPEN, 5);
    assert_eq!(opened(&h.next(5, Duration::from_secs(5))).0, NetResult::Failed);
    assert_eq!(h.closed(5).0, NetResult::Failed);
    h.get(6, 1, &format!("{origin}/"));
    std::thread::sleep(Duration::from_millis(100));
    // (an OPEN for a number in use fails that connection and makes no second)
    h.get(6, 1, &format!("{origin}/"));
    let (r, _, why) = h.closed(6);
    assert_eq!(r, NetResult::Failed);
    assert!(why.contains("could not read"));
    // (a connection message with a conn, or the other way round, ends the connection)
    assert!(!h.engine.handle(3, GameMsg::Hello { version: 3 }));
}

struct Manifests;
impl GrantBounds for Manifests {
    fn bound_of(&self, id: &str) -> Option<Bound> {
        (id == "o/n").then(|| Bound { any: false, lan: false, origins: vec!["https://a.test".into()], ipc: vec![] })
    }
}

#[test]
fn the_broker_holds_each_grant_to_its_manifest() {
    let mut h = H::new(Config {
        bounds: Some(Arc::new(Manifests)),
        resolver: local_names(),
        tls: Some(client_tls()),
        ..Config::default()
    });
    // (each part judged apart, B10: net.lan outside the bound is left out, the origin within it kept; a.test is a
    // local name here, so without net.lan its address is refused)
    h.grant(1, true, &["https://a.test".into()]);
    h.get(1, 1, "https://a.test/");
    assert_eq!(h.closed(1).0, NetResult::Address);
    // (an origin outside the bound costs the one within it nothing, and an open there says why)
    h.grant(1, false, &["https://a.test".into(), "https://b.test".into()]);
    h.get(2, 1, "https://a.test/");
    assert_eq!(h.closed(2).0, NetResult::Address, "a.test still granted");
    h.get(5, 1, "https://b.test/");
    let (r, _, why) = h.closed(5);
    assert_eq!(r, NetResult::Refused);
    assert!(why.contains("net:https://b.test is not among"), "{why}");
    let g = Grant {
        mod_num: 2,
        any: false,
        lan: false,
        origins: vec!["https://a.test".into()],
        ipc: vec![],
        id: "x/y".into(),
    };
    assert!(h.engine.handle(0, GameMsg::Grant(g)));
    h.get(3, 2, "https://a.test/");
    assert!(h.closed(3).2.contains("declares the id"));
    // (within its bound: the grant holds, and the address rule still applies)
    h.grant(1, false, &["https://a.test".into()]);
    h.get(4, 1, "https://a.test/");
    assert_eq!(h.closed(4).0, NetResult::Address);
}

/// Bounds the player widens while the game runs (a yes in the builder's window), moving the generation as
/// `build_driver::net::Bounds::stale` does.
struct Widened(std::sync::atomic::AtomicU64);
impl GrantBounds for Widened {
    fn bound_of(&self, id: &str) -> Option<Bound> {
        let yes = self.0.load(std::sync::atomic::Ordering::SeqCst) > 0;
        let origins = if yes { vec!["https://a.test".into()] } else { vec![] };
        (id == "o/n").then(|| Bound { any: false, lan: false, origins, ipc: vec![] })
    }
    fn generation(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[test]
fn a_grant_refused_before_the_players_yes_is_judged_again_after_it() {
    let bounds = Arc::new(Widened(std::sync::atomic::AtomicU64::new(0)));
    let mut h = H::new(Config {
        bounds: Some(bounds.clone()),
        resolver: local_names(),
        tls: Some(client_tls()),
        ..Config::default()
    });
    h.grant(1, false, &["https://a.test".into()]);
    h.get(1, 1, "https://a.test/");
    let (r, _, why) = h.closed(1);
    assert_eq!(r, NetResult::Refused, "not confirmed yet: {why}");
    // (the yes written: the bounds move, and the same grant, never sent again, now holds)
    bounds.0.store(1, std::sync::atomic::Ordering::SeqCst);
    h.get(2, 1, "https://a.test/");
    assert_eq!(h.closed(2).0, NetResult::Address, "granted now; the address rule still applies");
}

/// A WebSocket server: `f` gets each upgraded connection.
fn ws_server(f: impl Fn(tungstenite::WebSocket<Tls>) + Send + Sync + 'static) -> u16 {
    serve(move |t| {
        let cb = |req: &tungstenite::handshake::server::Request, mut resp: tungstenite::handshake::server::Response| {
            let p = req.headers().get("sec-websocket-protocol").and_then(|p| p.to_str().ok()).unwrap_or("");
            if p.contains('b') {
                resp.headers_mut().insert("sec-websocket-protocol", "b".parse().unwrap());
            }
            Ok(resp)
        };
        if let Ok(ws) = tungstenite::accept_hdr(t, cb) {
            f(ws);
        }
    })
    .0
}

fn echo(mut ws: tungstenite::WebSocket<Tls>) {
    loop {
        match ws.read() {
            Ok(m @ (tungstenite::Message::Text(_) | tungstenite::Message::Binary(_))) => {
                if ws.send(m).is_err() {
                    return;
                }
            }
            Ok(_) => {}
            Err(_) => {
                let _ = ws.flush();
                return;
            }
        }
    }
}

fn ws_open(h: &H, conn: u32, mod_num: u32, url: &str, protocols: &str) {
    let o = Open {
        mod_num,
        kind: Kind::WebSocket,
        timeout_ms: 10_000,
        url: url.into(),
        method: String::new(),
        protocols: protocols.into(),
        headers: String::new(),
        body: vec![],
    };
    assert!(h.engine.handle(conn, GameMsg::Open(o)));
}

#[test]
fn a_websocket_echoes_and_closes_with_the_games_code() {
    let port = ws_server(echo);
    let mut h = H::local();
    let origin = format!("wss://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    ws_open(&h, 1, 1, &format!("{origin}/s"), "a, b");
    match h.next(1, Duration::from_secs(10)) {
        EngineMsg::Opened { result, status, protocol, .. } => {
            assert_eq!((result, status, protocol.as_str()), (NetResult::Ok, 101, "b"));
        }
        m => panic!("{m:?}"),
    }
    assert!(h.engine.handle(1, GameMsg::Send { binary: false, data: "héllo".into() }));
    assert_eq!(h.next(1, Duration::from_secs(5)), EngineMsg::Data { binary: false, data: "héllo".into() });
    assert!(h.engine.handle(1, GameMsg::Send { binary: true, data: vec![0, 1, 2] }));
    assert_eq!(h.next(1, Duration::from_secs(5)), EngineMsg::Data { binary: true, data: vec![0, 1, 2] });
    assert!(h.engine.handle(1, GameMsg::Close { code: 4000, reason: "bye".into() }));
    assert_eq!(h.closed(1), (NetResult::Ok, 4000, "bye".into()));
}

#[test]
fn a_websocket_server_past_the_limits_or_not_utf8_is_closed() {
    let port = ws_server(|mut ws| {
        let raw: &[u8] = &[0x81, 2, 0xC3, 0x28]; // (a text frame that is not UTF-8)
        let _ = ws.get_mut().write_all(raw);
        let _ = ws.get_mut().flush();
        loop {
            if ws.read().is_err() {
                let _ = ws.flush();
                return;
            }
        }
    });
    let mut h = H::local();
    let origin = format!("wss://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    ws_open(&h, 1, 1, &format!("{origin}/"), "");
    assert_eq!(opened(&h.next(1, Duration::from_secs(10))).0, NetResult::Ok);
    let (r, code, _) = h.closed(1);
    assert_eq!((r, code), (NetResult::Failed, 1007));

    let port = ws_server(|mut ws| {
        let _ = ws.send(tungstenite::Message::Binary(vec![1u8; (1 << 20) + 1].into()));
        loop {
            if ws.read().is_err() {
                return;
            }
        }
    });
    let origin = format!("wss://a.test:{port}");
    h.grant(2, true, std::slice::from_ref(&origin));
    ws_open(&h, 2, 2, &format!("{origin}/"), "");
    assert_eq!(opened(&h.next(2, Duration::from_secs(10))).0, NetResult::Ok);
    let (r, code, _) = h.closed(2);
    assert_eq!((r, code), (NetResult::Limit, 1009));
}

#[test]
fn a_websocket_that_sends_past_twice_the_rate_is_closed() {
    let port = ws_server(|mut ws| {
        loop {
            if ws.read().is_err() {
                let _ = ws.flush();
                return;
            }
        }
    });
    let mut h = H::local();
    let origin = format!("wss://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    ws_open(&h, 1, 1, &format!("{origin}/"), "");
    assert_eq!(opened(&h.next(1, Duration::from_secs(10))).0, NetResult::Ok);
    for _ in 0..3 {
        assert!(h.engine.handle(1, GameMsg::Send { binary: true, data: vec![0; 1 << 20] }));
    }
    let (r, code, why) = h.closed(1);
    assert_eq!((r, code), (NetResult::Limit, 1009), "{why}");
}

#[test]
fn a_servers_pings_count_in_the_mods_rate() {
    let port = ws_server(|mut ws| {
        let _ = ws.get_mut().sock.set_read_timeout(Some(Duration::from_millis(1)));
        // (about 3.8 MB of pings: past three seconds of the rate)
        for _ in 0..30_000 {
            if ws.send(tungstenite::Message::Ping(vec![0u8; 125].into())).is_err() {
                return;
            }
            let _ = ws.read(); // (the pongs taken, so the client's writes never wait)
        }
        let _ = ws.send(tungstenite::Message::Text("after".into()));
        let _ = ws.get_mut().sock.set_read_timeout(Some(Duration::from_secs(10)));
        while ws.read().is_ok() {}
    });
    let mut h = H::local();
    let origin = format!("wss://a.test:{port}");
    h.grant(1, true, std::slice::from_ref(&origin));
    ws_open(&h, 1, 1, &format!("{origin}/"), "");
    assert_eq!(opened(&h.next(1, Duration::from_secs(10))).0, NetResult::Ok);
    let t0 = Instant::now();
    assert_eq!(h.next(1, Duration::from_secs(30)), EngineMsg::Data { binary: false, data: b"after".to_vec() });
    assert!(t0.elapsed() >= Duration::from_secs(2), "{:?}", t0.elapsed());
}

#[test]
fn a_hello_of_another_version_ends_the_connection() {
    let mut h = H::local();
    assert!(!h.engine.handle(0, GameMsg::Hello { version: wire::VERSION + 1 }));
    assert_eq!(h.next(0, Duration::from_secs(1)), EngineMsg::HelloR { version: wire::VERSION, available: false });
    assert!(h.engine.handle(0, GameMsg::Hello { version: wire::VERSION }));
    assert_eq!(h.next(0, Duration::from_secs(1)), EngineMsg::HelloR { version: wire::VERSION, available: true });
}

#[test]
fn the_raw_frames_go_through_a_frame_connection() {
    let out: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
    let o = out.clone();
    let mut connection = FrameConnection::new(
        Config { resolver: local_names(), tls: Some(client_tls()), ..Config::default() },
        Arc::new(move |f| {
            o.lock().unwrap().push(f.to_vec());
            true
        }),
    );
    let hello = wire::encode_game_msg(&GameMsg::Hello { version: wire::VERSION });
    for f in wire::message_frames(ty::HELLO, 0, &hello) {
        assert!(connection.feed(&f));
    }
    let open = wire::encode_game_msg(&GameMsg::Open(Open {
        mod_num: 1,
        kind: Kind::Fetch,
        timeout_ms: 0,
        url: "https://a.test/".into(),
        method: String::new(),
        protocols: String::new(),
        headers: String::new(),
        body: vec![],
    }));
    for f in wire::message_frames(ty::OPEN, 4, &open) {
        assert!(connection.feed(&f));
    }
    // (a connection's unreadable message fails it; the connection goes on)
    for f in wire::message_frames(ty::CLOSE, 8, &[1]) {
        assert!(connection.feed(&f));
    }
    let t0 = Instant::now();
    while out.lock().unwrap().len() < 3 && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let frames = out.lock().unwrap().clone();
    let mut asm = wire::Assembler::new();
    let msgs: Vec<(u32, EngineMsg)> = frames
        .iter()
        .filter_map(|f| asm.feed(&wire::parse_frame(f, true).unwrap()).unwrap())
        .map(|(t, c, m)| (c, wire::parse_engine_msg(t, &m).unwrap()))
        .collect();
    assert_eq!(msgs[0], (0, EngineMsg::HelloR { version: wire::VERSION, available: true }));
    assert!(msgs.iter().any(|(c, m)| *c == 4 && matches!(m, EngineMsg::Closed { result: NetResult::Refused, .. })));
    // (a frame that breaks the framing ends the connection)
    assert!(!connection.feed(&[1, 0, 0, 0]));
    let mut bad = wire::message_frames(ty::HELLO, 0, &hello).remove(0);
    bad[2] = 1;
    assert!(!connection.feed(&bad));
    // (a connection message that cannot be read ends it too)
    let mut connection2 = FrameConnection::new(Config::default(), Arc::new(|_| true));
    assert!(!connection2.feed(&wire::message_frames(ty::HELLO, 0, &[1, 2])[0]));
}

#[cfg(unix)]
mod local {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("nb-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn h(d: &std::path::Path) -> H {
        let d = d.to_string_lossy().into_owned();
        H::new(Config {
            system_ipc: vec!["unix:$TMPDIR/s-{0-3}".into()],
            env: Arc::new(move |k| (k == "TMPDIR").then(|| d.clone())),
            ..Config::default()
        })
    }

    fn grant(h: &H, mod_num: u32, ipc: &[&str]) {
        grant_id(h, mod_num, &format!("system/x{mod_num}"), ipc);
    }

    fn grant_id(h: &H, mod_num: u32, id: &str, ipc: &[&str]) {
        let g = Grant { mod_num, ipc: ipc.iter().map(|s| s.to_string()).collect(), id: id.into(), ..Grant::default() };
        assert!(h.engine.handle(0, GameMsg::Grant(g)));
    }

    fn open(h: &H, conn: u32, mod_num: u32, url: &str) {
        let o = Open {
            mod_num,
            kind: Kind::Ipc,
            timeout_ms: 0,
            url: url.into(),
            method: String::new(),
            protocols: String::new(),
            headers: String::new(),
            body: vec![],
        };
        assert!(h.engine.handle(conn, GameMsg::Open(o)));
    }

    #[test]
    fn a_local_endpoint_carries_bytes_both_ways() {
        let d = dir("echo");
        let l = UnixListener::bind(d.join("s-1")).unwrap();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut b = [0u8; 100];
                while let Ok(n) = s.read(&mut b) {
                    if n == 0 || s.write_all(&b[..n]).is_err() {
                        break;
                    }
                }
            }
        });
        let mut h = h(&d);
        grant(&h, 1, &["unix:$TMPDIR/s-{0-9}"]);
        // (sent before it is connected: kept, in order)
        open(&h, 1, 1, "unix:$TMPDIR/s-1");
        assert!(h.engine.handle(1, GameMsg::Send { binary: true, data: b"ping".to_vec() }));
        assert_eq!(opened(&h.next(1, Duration::from_secs(5))).0, NetResult::Ok);
        assert_eq!(h.next(1, Duration::from_secs(5)), EngineMsg::Data { binary: true, data: b"ping".to_vec() });
        assert!(h.engine.handle(1, GameMsg::Close { code: 1000, reason: String::new() }));
        assert_eq!(h.closed(1), (NetResult::Ok, 1000, "closed".into()));
    }

    #[test]
    fn local_endpoints_are_refused_by_the_grant_the_build_and_the_caps() {
        let d = dir("caps");
        let _l = UnixListener::bind(d.join("s-2")).unwrap();
        let mut h = h(&d);
        grant(&h, 1, &["unix:$TMPDIR/s-{0-9}"]);
        open(&h, 1, 1, "unix:$TMPDIR/s-7");
        assert!(h.closed(1).2.contains("this build's mods"));
        open(&h, 2, 1, "unix:$TMPDIR/q");
        assert!(h.closed(2).2.contains("the mod declares"));
        open(&h, 3, 1, "unix:$TMPDIR/s-3");
        let (r, code, why) = h.closed(3);
        assert_eq!((r, code), (NetResult::Failed, 1006));
        assert!(why.contains("nothing listens there"), "{why}");
        open(&h, 4, 1, "unix:$TMPDIR/s-{0-1}");
        assert!(h.closed(4).2.contains("not a local endpoint"));
        for c in 10..14 {
            open(&h, c, 1, "unix:$TMPDIR/s-2");
            assert_eq!(opened(&h.next(c, Duration::from_secs(5))).0, NetResult::Ok);
        }
        open(&h, 20, 1, "unix:$TMPDIR/s-2");
        assert!(h.closed(20).2.contains("at most 4 local"));
        // (a grant taken back closes what it no longer covers)
        grant(&h, 1, &[]);
        for c in 10..14 {
            assert_eq!(h.closed(c).0, NetResult::Refused);
        }
        // (40 attempts in 10 s, refused ones counted: 9 made above, and a grant taken back and given again keeps its
        // count, as does a new mod number for the same id)
        grant(&h, 1, &["unix:$TMPDIR/s-{0-9}"]);
        for c in 30..50 {
            open(&h, c, 1, "unix:$TMPDIR/s-3");
            h.closed(c);
        }
        grant_id(&h, 7, "system/x1", &["unix:$TMPDIR/s-{0-9}"]);
        for c in 50..61 {
            open(&h, c, 7, "unix:$TMPDIR/s-3");
            h.closed(c);
        }
        open(&h, 98, 7, "unix:$TMPDIR/s-3");
        assert!(h.closed(98).2.contains("connect attempts"));
        grant(&h, 1, &[]);
        grant(&h, 1, &["unix:$TMPDIR/s-{0-9}"]);
        open(&h, 99, 1, "unix:$TMPDIR/s-3");
        assert!(h.closed(99).2.contains("connect attempts"));
        // (a send past 64 KiB closes it with limit)
        grant(&h, 2, &["unix:$TMPDIR/s-2"]);
        open(&h, 70, 2, "unix:$TMPDIR/s-2");
        assert_eq!(opened(&h.next(70, Duration::from_secs(5))).0, NetResult::Ok);
        assert!(h.engine.handle(70, GameMsg::Send { binary: true, data: vec![0; 65537] }));
        assert_eq!(h.closed(70).0, NetResult::Limit);
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod pipe {
    use super::*;

    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};

    /// A pipe server that takes one connection and never reads it (small buffers: a send soon waits on it).
    fn stalled(name: &str) {
        let wide: Vec<u16> = format!("\\\\.\\pipe\\{name}").encode_utf16().chain([0]).collect();
        // SAFETY: wide is a NUL-ended name; the handle is kept, never closed, for the test's life.
        let h = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                4096,
                4096,
                0,
                std::ptr::null(),
            )
        };
        assert!(!h.is_null() && h as isize != -1);
        let h = h as usize;
        std::thread::spawn(move || {
            // SAFETY: h is the pipe made above, open.
            unsafe { ConnectNamedPipe(h as _, std::ptr::null_mut()) };
            std::thread::sleep(Duration::from_secs(600));
        });
    }

    #[test]
    fn a_close_ends_a_pipe_whose_other_end_stopped_reading() {
        let name = format!("l84-stall-{}", std::process::id() % 10);
        stalled(&name);
        let mut h = H::new(Config { system_ipc: vec!["pipe:l84-stall-{0-9}".into()], ..Config::default() });
        let g =
            Grant { mod_num: 1, ipc: vec!["pipe:l84-stall-{0-9}".into()], id: "system/x".into(), ..Grant::default() };
        assert!(h.engine.handle(0, GameMsg::Grant(g)));
        let o = Open {
            mod_num: 1,
            kind: Kind::Ipc,
            timeout_ms: 0,
            url: format!("pipe:{name}"),
            method: String::new(),
            protocols: String::new(),
            headers: String::new(),
            body: vec![],
        };
        assert!(h.engine.handle(1, GameMsg::Open(o)));
        assert_eq!(opened(&h.next(1, Duration::from_secs(5))).0, NetResult::Ok);
        assert!(h.engine.handle(1, GameMsg::Send { binary: true, data: vec![7; 60_000] }));
        std::thread::sleep(Duration::from_millis(300)); // (the write waits on the pipe now)
        let t0 = Instant::now();
        assert!(h.engine.handle(1, GameMsg::Close { code: 1000, reason: String::new() }));
        assert_eq!(h.closed(1).0, NetResult::Ok);
        assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    }
}
