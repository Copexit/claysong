//! The engine: each mod's grant, its connections and their limits, and the game's messages handled
//! (`host/net_engine.c`'s `handle`). Every connection runs on a thread of its own and sends its events through the
//! [`Sink`]; every OPEN is answered by exactly one OPENED and then exactly one CLOSED, whether it was refused, failed or
//! worked.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use rustls::ClientConfig;
use socket2::Socket;

use crate::policy::{self, Rate};
use crate::wire::{self, EngineMsg, GameMsg, Grant, Kind, NetResult, Open};
use crate::{
    CONNECTIONS, ENGINE_CONNECTIONS, GRANTS_MAX, IPC_CONNECTIONS, IPC_CONNECTS, IPC_CONNECTS_WINDOW_MS,
    IPC_MESSAGE_MAX, IPC_RATE, MESSAGE_MAX, RATE, SEND_SLACK, ipc,
};

/// A WebSocket's (or a local connection's) messages waiting to go out, at most.
pub const OUT_QUEUE_MAX: usize = 4 * MESSAGE_MAX;

/// Where the engine looks a host up. The system's resolver by default; tests give their own. Whatever it answers, the
/// engine checks every address against the rule and connects to the one it checked.
pub trait Resolve: Send + Sync {
    /// The addresses of `host` (a name, never an address).
    fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>>;
}

/// The system's resolver (`getaddrinfo`).
pub struct SystemResolver;

impl Resolve for SystemResolver {
    fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<IpAddr>> {
        Ok((host, port).to_socket_addrs()?.map(|a| a.ip()).collect())
    }
}

/// What a mod's own manifest declares, the most its grant may hold in the broker (`host/broker_grants.h`'s `BgrBound`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bound {
    /// `net:*` required.
    pub any: bool,
    /// `net.lan` required.
    pub lan: bool,
    /// Its required `net:<origin>`s, normalized ([`policy::grant_origin`]).
    pub origins: Vec<String>,
    /// A system mod's `"ipc"` patterns, with the permission `ipc` required.
    pub ipc: Vec<String>,
}

/// A grant held to a [`Bound`] ([`Bound::clip`]): the part within it, and why each part outside was left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clipped {
    /// `net:*` kept.
    pub any: bool,
    /// `net.lan` kept.
    pub lan: bool,
    /// The origins kept.
    pub origins: Vec<String>,
    /// The local endpoints' patterns kept.
    pub ipc: Vec<String>,
    /// Each part left out: (what, why).
    pub left: Vec<(String, String)>,
}

impl Bound {
    /// A grant held to it, each part judged apart: what is within it stays, what is not is left out with why (an
    /// origin outside never costs the others; the game sends its required ones alone, `ModManifest::network`).
    #[must_use]
    pub fn clip(&self, any: bool, lan: bool, origins: &[String], ipc: &[String]) -> Clipped {
        let mut c = Clipped::default();
        let not_required = |p: &str| (p.to_owned(), format!("{p} is not among its manifest's required permissions"));
        if any && !self.any {
            c.left.push(not_required("net:*"));
        }
        c.any = any && self.any;
        if lan && !self.lan {
            c.left.push(not_required("net.lan"));
        }
        c.lan = lan && self.lan;
        for o in origins {
            if self.any || self.origins.contains(o) {
                c.origins.push(o.clone());
            } else {
                c.left.push(not_required(&format!("net:{o}")));
            }
        }
        for p in ipc {
            if self.ipc.contains(p) {
                c.ipc.push(p.clone());
            } else {
                c.left.push((p.clone(), format!("the local endpoint {p} is not in its manifest's \"ipc\"")));
            }
        }
        c
    }

    /// Whether a grant is within it whole: `Err` says why the first part outside is not.
    pub fn within(&self, any: bool, lan: bool, origins: &[String], ipc: &[String]) -> Result<(), String> {
        match self.clip(any, lan, origins, ipc).left.into_iter().next() {
            Some((_, why)) => Err(why),
            None => Ok(()),
        }
    }
}

/// The broker's reading of mods' manifests (`bgr_bound_of`): what an id's manifests declare, read now (a mod changed
/// while the game runs is read as it is then); `None` when no manifest of the id was read (nothing may be granted).
pub trait GrantBounds: Send + Sync {
    /// The bound of `id` (`owner/name`, `system/<name>`).
    fn bound_of(&self, id: &str) -> Option<Bound>;
    /// A number that changes whenever a bound may have (the mods read again, a confirmation written): a grant judged
    /// at another is judged again, as the game asked it, before its next open.
    fn generation(&self) -> u64 {
        0
    }
}

/// An environment's variables, by name.
pub type Env = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Where a [`FrameConnection`]'s frames go, one call a frame: `false` when the channel has gone.
pub type PutFrame = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;

/// What an engine is given.
pub struct Config {
    /// The broker's manifests: each grant is held to its mod's own (`Some` in the broker, always; `None` takes the grant
    /// as it is, as the C in-process engine did).
    pub bounds: Option<Arc<dyn GrantBounds>>,
    /// The patterns this build's system mods declare (`game_system_ipc`, `api::system::built::SYSTEM_IPC`): the only
    /// local endpoints the engine opens, whatever a grant says.
    pub system_ipc: Vec<String>,
    /// Where hosts are looked up.
    pub resolver: Arc<dyn Resolve>,
    /// The TLS configuration (`None`: rustls with the system's trusted certificates, made at the first connection).
    pub tls: Option<Arc<ClientConfig>>,
    /// The environment local endpoints' variables are read from (`$XDG_RUNTIME_DIR`, `$TMPDIR`, `$HOME`).
    pub env: Env,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bounds: None,
            system_ipc: Vec::new(),
            resolver: Arc::new(SystemResolver),
            tls: None,
            env: Arc::new(|k| std::env::var(k).ok()),
        }
    }
}

/// Where the engine's messages go: `(conn, message)`, from any of its threads; `false` when the connection has gone (the engine
/// then stops every connection). A message's order is kept per connection.
pub type Sink = Arc<dyn Fn(u32, EngineMsg) -> bool + Send + Sync>;

/// A mod's grant as the engine keeps it, with its rates and its local connect attempts.
struct GrantState {
    any: bool,
    lan: bool,
    origins: Vec<String>,
    ipc: Vec<String>,
    /// Its rates and attempts: its mod id's, shared by every grant of that id while the engine lives.
    meter: Arc<Mutex<Meter>>,
    /// (why the broker refused it, "" it was not: it holds nothing then, and opens say why)
    refused: String,
    /// The parts the broker left out of it, (what, why): an open there says why.
    left: Vec<(String, String)>,
    /// The grant as the game asked it, judged again when the bounds' generation moves.
    asked: Grant,
    /// The bounds' generation it was judged at.
    judged: u64,
}

pub(crate) struct ConnState {
    mod_num: u32,
    kind: Kind,
    url: String,
    stop: Arc<AtomicBool>,
    /// Why it is closing: [`NetResult::Ok`] the game's close.
    pub(crate) close_result: NetResult,
    pub(crate) close_code: u16,
    pub(crate) close_reason: String,
    out: VecDeque<(bool, Vec<u8>)>,
    out_bytes: usize,
    /// Its socket while it connects (or a local one, all its life): a stop shuts it down.
    sock: Option<Socket>,
}

/// A mod's rates and its local connect attempts, kept by its id for the engine's life, so a grant taken back and given
/// again, or a new mod number for the same id, starts where the last left off.
struct Meter {
    rate: Rate,
    ipc_rate: Rate,
    attempts: [u64; IPC_CONNECTS],
    attempt_at: usize,
}

impl Default for Meter {
    fn default() -> Self {
        Self { rate: Rate::default(), ipc_rate: Rate::default(), attempts: [0; IPC_CONNECTS], attempt_at: 0 }
    }
}

fn meter(m: &Mutex<Meter>) -> MutexGuard<'_, Meter> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Default)]
pub(crate) struct State {
    grants: HashMap<u32, GrantState>,
    /// The meters by mod id (a grant with no id: by its number, `#n`), at most [`GRANTS_MAX`] (past it, one shared).
    meters: HashMap<String, Arc<Mutex<Meter>>>,
    pub(crate) conns: HashMap<u32, ConnState>,
}

pub(crate) struct Inner {
    pub(crate) cfg: Config,
    sink: Sink,
    st: Mutex<State>,
    pub(crate) cv: Condvar,
    epoch: Instant,
    tls: OnceLock<Result<Arc<ClientConfig>, String>>,
}

/// The engine of one connection.
pub struct Engine {
    inner: Arc<Inner>,
}

fn now_ms(inner: &Inner) -> u64 {
    inner.epoch.elapsed().as_millis() as u64 + 1
}

/// The default TLS: rustls (ring) with the system's trusted certificates, HTTP/1.1 only.
fn system_tls() -> Result<Arc<ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    let found = rustls_native_certs::load_native_certs();
    for c in found.certs {
        let _ = roots.add(c);
    }
    if roots.is_empty() {
        return Err("the system has no trusted certificates".into());
    }
    let mut c = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(c))
}

impl Engine {
    /// An engine whose messages go to `sink`.
    pub fn new(cfg: Config, sink: Sink) -> Self {
        let tls = OnceLock::new();
        if let Some(t) = &cfg.tls {
            let _ = tls.set(Ok(t.clone()));
        }
        Self {
            inner: Arc::new(Inner {
                cfg,
                sink,
                st: Mutex::new(State::default()),
                cv: Condvar::new(),
                epoch: Instant::now(),
                tls,
            }),
        }
    }

    /// One whole message from the game, of connection `conn` (0 the connection's own): `false` when it breaks the connection's rules
    /// (the connection ends).
    pub fn handle(&self, conn: u32, msg: GameMsg) -> bool {
        let i = &self.inner;
        let connection = wire::type_of_connection(msg.type_code());
        if connection != (conn == 0) {
            return false;
        }
        match msg {
            GameMsg::Hello { version } => {
                // (a game of another version: told this one's, with nothing available, and the connection ends)
                let same = version == wire::VERSION;
                i.send(0, EngineMsg::HelloR { version: wire::VERSION, available: same });
                if !same {
                    tracing::warn!("broker: the game's net messages are version {version}, not {}", wire::VERSION);
                }
                same
            }
            GameMsg::Grant(g) => {
                i.grant(g);
                true
            }
            GameMsg::Open(o) => {
                Inner::open(i, conn, o);
                true
            }
            GameMsg::Send { binary, data } => {
                i.queue(conn, binary, data);
                true
            }
            GameMsg::Close { code, reason } => {
                let mut st = i.lock();
                if let Some(c) = st.conns.get_mut(&conn).filter(|c| !c.stop.load(Ordering::Acquire)) {
                    c.close_result = NetResult::Ok;
                    c.close_code = if code == 1000 || (3000..=4999).contains(&code) { code } else { 1000 };
                    c.close_reason = reason.chars().take(wire::CLOSE_REASON_MAX).collect();
                    c.stop.store(true, Ordering::Release);
                }
                drop(st);
                i.cv.notify_all();
                true
            }
        }
    }

    /// A connection's message the engine could not read (`bad_message`): that connection fails (a WebSocket with 1002),
    /// or an OPEN is refused; the connection goes on.
    pub fn unreadable(&self, msg_type: u16, conn: u32) {
        let i = &self.inner;
        let mut st = i.lock();
        let had = Inner::stop_locked(
            i,
            &mut st,
            conn,
            NetResult::Failed,
            1002,
            "the game sent a message the engine could not read",
        );
        drop(st);
        if !had && msg_type == wire::ty::OPEN {
            i.refuse_open(conn, "", NetResult::Failed, "an open the engine could not read");
        }
    }

    /// Every connection told to stop (the connection ended, the builder is closing): each ends with its CLOSED, on its thread.
    pub fn stop_all(&self, why: &str) {
        self.inner.stop_all(why);
    }

    /// Connections open now.
    pub fn connections(&self) -> usize {
        self.inner.lock().conns.len()
    }

    /// Waits until no connection is left, at most `timeout`: whether none is.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        let mut st = self.inner.lock();
        while !st.conns.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            st = self
                .inner
                .cv
                .wait_timeout(st, left.min(Duration::from_millis(50)))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        true
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.inner.stop_all("the connection to the game ended");
    }
}

impl Inner {
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn send(&self, conn: u32, m: EngineMsg) {
        if !(self.sink)(conn, m) {
            self.stop_all("the connection to the game ended");
        }
    }

    fn stop_all(&self, why: &str) {
        let mut st = self.lock();
        let ids: Vec<u32> = st.conns.keys().copied().collect();
        for id in ids {
            Self::stop_locked(self, &mut st, id, NetResult::Failed, 0, why);
        }
        drop(st);
        self.cv.notify_all();
    }

    /// Closes a connection for the engine's own reason (`conn_stop_locked`): code 0 the result's own (1009 a limit, else
    /// 1001). Whether there was such a connection.
    pub(crate) fn stop_locked(_i: &Self, st: &mut State, conn: u32, result: NetResult, code: u16, why: &str) -> bool {
        let Some(c) = st.conns.get_mut(&conn) else { return false };
        if c.stop.load(Ordering::Acquire) {
            return true;
        }
        c.close_result = result;
        c.close_code = if code != 0 {
            code
        } else if result == NetResult::Limit {
            1009
        } else {
            1001
        };
        c.close_reason = why.chars().take(wire::REASON_MAX).collect();
        c.stop.store(true, Ordering::Release);
        if let Some(s) = &c.sock {
            let _ = s.shutdown(std::net::Shutdown::Both); // (a connect or handshake that waits on the server ends now)
        }
        true
    }

    fn refuse_open(&self, conn: u32, url: &str, result: NetResult, why: &str) {
        self.send(conn, opened(result, 0, url, "", ""));
        self.send(
            conn,
            EngineMsg::Closed { result, code: 0, reason: policy::clean(why.as_bytes(), wire::REASON_MAX, false) },
        );
    }

    pub(crate) fn tls(&self) -> Result<Arc<ClientConfig>, String> {
        self.tls.get_or_init(system_tls).clone()
    }

    fn grant(&self, m: Grant) {
        let g = self.judge(&m);
        self.keep_grant(m, g);
    }

    /// `m` held to its mod's bound now ([`Bound::clip`]: each part apart), as the engine keeps it.
    fn judge(&self, m: &Grant) -> GrantState {
        let mut g = GrantState {
            any: m.any,
            lan: m.lan,
            // (an origin that is not one is left out: it grants nothing; likewise a pattern)
            origins: m.origins.iter().filter_map(|o| policy::grant_origin(o)).collect(),
            ipc: m.ipc.iter().filter(|p| ipc::pattern_ok(p)).cloned().collect(),
            meter: Arc::default(),
            refused: String::new(),
            left: Vec::new(),
            asked: m.clone(),
            judged: self.cfg.bounds.as_ref().map_or(0, |b| b.generation()),
        };
        let asks = g.any || g.lan || !g.origins.is_empty() || !g.ipc.is_empty();
        if let Some(bounds) = self.cfg.bounds.as_ref().filter(|_| asks) {
            // (the broker: no wider than the mod's own manifest says, read now, never the game's word; a grant that
            // takes everything back needs no look)
            let bound = if m.id.is_empty() { None } else { bounds.bound_of(&m.id) };
            match bound {
                Some(b) => {
                    let c = b.clip(g.any, g.lan, &g.origins, &g.ipc);
                    for (what, why) in &c.left {
                        tracing::warn!(
                            "broker: left {what} out of mod {}'s network grant ({}): {why}",
                            m.mod_num,
                            m.id
                        );
                    }
                    (g.any, g.lan, g.origins, g.ipc, g.left) = (c.any, c.lan, c.origins, c.ipc, c.left);
                }
                None => {
                    let why = format!(
                        "no manifest of the mods folder or system_mods/ declares the id \"{}\"",
                        m.id.chars().take(100).collect::<String>()
                    );
                    tracing::warn!("broker: refused mod {}'s network grant ({}): {why}", m.mod_num, m.id);
                    (g.any, g.lan) = (false, false);
                    g.origins.clear();
                    g.ipc.clear();
                    g.refused = why.chars().take(239).collect();
                }
            }
            if g.refused.is_empty() && !g.any && g.origins.is_empty() && g.ipc.is_empty() && !g.left.is_empty() {
                // (nothing of it within: an open says why)
                g.refused =
                    g.left.iter().map(|(_, w)| w.as_str()).collect::<Vec<_>>().join("; ").chars().take(239).collect();
            }
        }
        g
    }

    /// The judged grant `g` of `m` kept (replacing the mod's grant), and what it no longer covers closed.
    fn keep_grant(&self, m: Grant, mut g: GrantState) {
        let mut keep = g.any || !g.origins.is_empty() || !g.ipc.is_empty() || !g.refused.is_empty();
        let mut st = self.lock();
        let replaces = st.grants.contains_key(&m.mod_num);
        if keep && !replaces && st.grants.len() >= GRANTS_MAX {
            // (a new mod number past the cap: it grants nothing)
            tracing::warn!("broker: refused mod {}'s network grant: more than {GRANTS_MAX} mods' grants", m.mod_num);
            keep = false;
        }
        let old = st.grants.remove(&m.mod_num);
        let key = if m.id.is_empty() { format!("#{}", m.mod_num) } else { m.id.clone() };
        g.meter = match st.meters.get(&key) {
            Some(k) => Arc::clone(k),
            None if st.meters.len() < GRANTS_MAX => {
                let k = old.map_or_else(Arc::default, |o| o.meter);
                st.meters.insert(key, Arc::clone(&k));
                k
            }
            // (past the cap: the ids after it share one)
            None => Arc::clone(st.meters.entry(String::new()).or_default()),
        };
        // (what the new grant does not cover is closed: every grant change)
        let gone: Vec<u32> = st
            .conns
            .iter()
            .filter(|(_, c)| {
                c.mod_num == m.mod_num
                    && !(if c.kind == Kind::Ipc {
                        ipc::endpoint_in(&g.ipc, &c.url)
                    } else {
                        policy::origin_granted(&c.url, g.any, &g.origins)
                    })
            })
            .map(|(&id, _)| id)
            .collect();
        for id in gone {
            Self::stop_locked(self, &mut st, id, NetResult::Refused, 1008, "the mod's grant was taken back");
        }
        if keep {
            st.grants.insert(m.mod_num, g);
        }
        drop(st);
        self.cv.notify_all();
    }

    fn open(this: &Arc<Self>, conn: u32, o: Open) {
        // (a grant judged at another generation of the bounds: judged again as the game asked it, so a yes written
        // after it was refused, or a mod read again, counts from this open)
        if let Some(generation) = this.cfg.bounds.as_ref().map(|b| b.generation()) {
            let stale = this.lock().grants.get(&o.mod_num).filter(|g| g.judged != generation).map(|g| g.asked.clone());
            if let Some(asked) = stale {
                let g = this.judge(&asked);
                this.keep_grant(asked, g);
            }
        }
        let ipc_kind = o.kind == Kind::Ipc;
        let now = now_ms(this);
        let mut st = this.lock();
        let exists = st.conns.contains_key(&conn);
        let all = st.conns.len();
        let count = st.conns.values().filter(|c| c.mod_num == o.mod_num && (c.kind == Kind::Ipc) == ipc_kind).count();
        let mut attempts = 0;
        // (an origin the broker left out of the grant: the open says why)
        let wanted = if ipc_kind { None } else { policy::origin_of(&o.url).map(|(w, _)| format!("net:{}", w.text())) };
        let left_why = |g: &GrantState| {
            wanted.as_ref().and_then(|w| g.left.iter().find(|(what, _)| what == w)).map(|(_, why)| why.clone())
        };
        let (granted, refused) = match st.grants.get_mut(&o.mod_num) {
            None => (false, String::new()),
            Some(g) if !g.refused.is_empty() => (false, g.refused.clone()),
            Some(g) if left_why(g).is_some() => (false, left_why(g).unwrap_or_default()),
            Some(g) => {
                let mut granted = true;
                if ipc_kind {
                    // (the endpoint one of its patterns; every attempt counted, refused or not)
                    granted = ipc::endpoint_ok(&o.url) && ipc::endpoint_in(&g.ipc, &o.url);
                    let mut mt = meter(&g.meter);
                    attempts = mt.attempts.iter().filter(|&&t| t != 0 && now - t < IPC_CONNECTS_WINDOW_MS).count();
                    if attempts < IPC_CONNECTS {
                        let at = mt.attempt_at;
                        mt.attempts[at] = now;
                        mt.attempt_at = (at + 1) % IPC_CONNECTS;
                    }
                }
                (granted, String::new())
            }
        };
        if exists {
            // (a number still in use: that connection fails, and no second one is made)
            Self::stop_locked(
                this,
                &mut st,
                conn,
                NetResult::Failed,
                1002,
                "the game sent a message the engine could not read",
            );
            drop(st);
            this.cv.notify_all();
            return;
        }
        drop(st);
        let refused_why =
            |r: &str| format!("the broker refused the mod's grant: {}", r.chars().take(200).collect::<String>());
        let url200: String = o.url.chars().take(200).collect();
        let verdict: Result<(), (NetResult, String)> = if ipc_kind {
            // (a local endpoint: no TLS needed; the build's own list holds whatever was granted)
            if !ipc::endpoint_ok(&o.url) {
                Err((NetResult::Refused, "not a local endpoint".into()))
            } else if !refused.is_empty() {
                Err((NetResult::Refused, refused_why(&refused)))
            } else if !granted {
                Err((NetResult::Refused, format!("{url200} is not an endpoint the mod declares")))
            } else if !ipc::endpoint_in(&this.cfg.system_ipc, &o.url) {
                Err((NetResult::Refused, format!("{url200} is not an endpoint this build's mods declare")))
            } else if count >= IPC_CONNECTIONS {
                Err((NetResult::Limit, format!("a mod has at most {IPC_CONNECTIONS} local connections")))
            } else if attempts >= IPC_CONNECTS {
                Err((
                    NetResult::Limit,
                    format!("more than {IPC_CONNECTS} connect attempts in {} s", IPC_CONNECTS_WINDOW_MS / 1000),
                ))
            } else {
                Ok(())
            }
        } else if let Err(why) = this.tls() {
            Err((NetResult::Unavailable, format!("no network engine on this system ({why})")))
        } else if !refused.is_empty() {
            Err((NetResult::Refused, refused_why(&refused)))
        } else if !granted {
            Err((NetResult::Refused, "the mod holds no network permission".into()))
        } else if count >= CONNECTIONS {
            Err((NetResult::Limit, format!("a mod has at most {CONNECTIONS} connections")))
        } else if let Err(why) = policy::headers_ok(&o.headers) {
            Err((NetResult::Refused, why))
        } else if o.kind == Kind::Fetch && !policy::method_ok(&o.method, !o.body.is_empty()) {
            Err((
                NetResult::Refused,
                "the method is not GET, HEAD, POST, PUT, PATCH or DELETE, or a GET or HEAD has a body".into(),
            ))
        } else {
            Ok(())
        };
        let verdict = verdict.and_then(|()| {
            if all >= ENGINE_CONNECTIONS {
                Err((NetResult::Limit, format!("the mods have at most {ENGINE_CONNECTIONS} connections together")))
            } else {
                Ok(())
            }
        });
        if let Err((result, why)) = verdict {
            this.refuse_open(conn, &o.url, result, &why);
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let mut st = this.lock();
        // (looked at again under the lock: the counts were read before it was let go)
        if st.conns.len() >= ENGINE_CONNECTIONS || st.conns.contains_key(&conn) {
            drop(st);
            this.refuse_open(conn, &o.url, NetResult::Limit, "the mods have at most 64 connections together");
            return;
        }
        st.conns.insert(
            conn,
            ConnState {
                mod_num: o.mod_num,
                kind: o.kind,
                url: o.url.clone(),
                stop: stop.clone(),
                close_result: NetResult::Ok,
                close_code: 1000,
                close_reason: String::new(),
                out: VecDeque::new(),
                out_bytes: 0,
                sock: None,
            },
        );
        drop(st);
        let ctx = Ctx { inner: this.clone(), id: conn, mod_num: o.mod_num, stop, open: o };
        let spawned = std::thread::Builder::new().name(format!("net {conn}")).stack_size(1 << 20).spawn({
            let ctx = ctx.clone();
            move || match ctx.open.kind {
                Kind::Fetch => crate::fetch::run(&ctx),
                Kind::WebSocket => crate::ws::run(&ctx),
                Kind::Ipc => crate::ipc_conn::run(&ctx),
            }
        });
        if spawned.is_err() {
            ctx.send(opened(NetResult::Failed, 0, &ctx.open.url, "", ""));
            ctx.finish(NetResult::Failed, 0, "out of threads");
        }
    }

    fn queue(&self, conn: u32, binary: bool, data: Vec<u8>) {
        let now = now_ms(self);
        let mut st = self.lock();
        let State { grants, conns, .. } = &mut *st;
        let Some(c) = conns.get_mut(&conn) else { return };
        if !(c.kind == Kind::WebSocket || c.kind == Kind::Ipc) || c.stop.load(Ordering::Acquire) {
            return; // (a connection that has just ended: the game hears CLOSED)
        }
        let n = data.len();
        let mut allowed = true;
        if let Some(g) = grants.get_mut(&c.mod_num) {
            if c.kind == Kind::Ipc {
                // (a local connection's own limits: one send, and its bytes a second)
                let r = &mut meter(&g.meter).ipc_rate;
                r.roll(now);
                allowed = n <= IPC_MESSAGE_MAX && r.tx + n as u64 <= IPC_RATE * SEND_SLACK;
                r.tx += n as u64;
            } else {
                let r = &mut meter(&g.meter).rate;
                r.roll(now);
                allowed = policy::send_allowed(r.tx, n);
                r.tx += n as u64;
            }
        }
        let why = if !allowed {
            Some("it sent more than the mod's bytes a second")
        } else if c.out_bytes + n > OUT_QUEUE_MAX {
            Some("too many messages waiting to be sent")
        } else {
            c.out.push_back((binary, data));
            c.out_bytes += n;
            None
        };
        if let Some(why) = why {
            Self::stop_locked(self, &mut st, conn, NetResult::Limit, 0, why);
        }
        drop(st);
        self.cv.notify_all();
    }
}

/// An OPENED with its texts cleaned to what the game's reader takes.
pub(crate) fn opened(result: NetResult, status: u16, url: &str, protocol: &str, headers: &str) -> EngineMsg {
    EngineMsg::Opened {
        result,
        status,
        url: if url.len() <= crate::URL_MAX {
            policy::clean(url.as_bytes(), crate::URL_MAX, false)
        } else {
            String::new()
        },
        protocol: policy::clean(protocol.as_bytes(), wire::PROTOCOLS_MAX, false),
        headers: policy::clean(headers.as_bytes(), crate::HEADERS_MAX, true),
    }
}

/// What a connection's thread holds: its engine, its number, its mod, its stop flag and its open.
#[derive(Clone)]
pub(crate) struct Ctx {
    pub(crate) inner: Arc<Inner>,
    pub(crate) id: u32,
    pub(crate) mod_num: u32,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) open: Open,
}

impl Ctx {
    pub(crate) fn closing(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    pub(crate) fn send(&self, m: EngineMsg) {
        self.inner.send(self.id, m);
    }

    /// Closes it for the engine's own reason (`conn_stop`).
    pub(crate) fn stop(&self, result: NetResult, code: u16, why: &str) {
        let mut st = self.inner.lock();
        Inner::stop_locked(&self.inner, &mut st, self.id, result, code, why);
        drop(st);
        self.inner.cv.notify_all();
    }

    /// Why it is closing: the result ([`NetResult::Ok`] the game's close), the code and the reason.
    pub(crate) fn stop_info(&self) -> (NetResult, u16, String) {
        let st = self.inner.lock();
        st.conns.get(&self.id).map_or((NetResult::Failed, 1006, String::new()), |c| {
            (c.close_result, c.close_code, c.close_reason.clone())
        })
    }

    /// The next message the game queued for it.
    pub(crate) fn pop(&self) -> Option<(bool, Vec<u8>)> {
        let mut st = self.inner.lock();
        let c = st.conns.get_mut(&self.id)?;
        let m = c.out.pop_front()?;
        c.out_bytes -= m.1.len();
        Some(m)
    }

    /// Waits up to `ms` for a send or a stop (nothing waiting now).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn wait_out(&self, ms: u64) {
        let st = self.inner.lock();
        let idle = st.conns.get(&self.id).is_some_and(|c| c.out.is_empty()) && !self.closing();
        if idle {
            let _ = self.inner.cv.wait_timeout(st, Duration::from_millis(ms));
        }
    }

    /// The socket a stop shuts down (`None`: none from now on).
    pub(crate) fn hold(&self, s: Option<Socket>) {
        let mut st = self.inner.lock();
        if let Some(c) = st.conns.get_mut(&self.id) {
            c.sock = s;
            if let Some(s) = c.sock.as_ref().filter(|_| self.closing()) {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
    }

    /// The mod's grant as it is now: whether it holds `url`'s origin, and whether it holds `net.lan`.
    pub(crate) fn grant_for(&self, url: &str) -> (bool, bool) {
        let st = self.inner.lock();
        st.grants.get(&self.mod_num).map_or((false, false), |g| (policy::origin_granted(url, g.any, &g.origins), g.lan))
    }

    /// The mod's grant as it is now: `any` and its origins (a redirect's check).
    pub(crate) fn grant_origins(&self) -> (bool, Vec<String>) {
        let st = self.inner.lock();
        st.grants.get(&self.mod_num).map_or((false, Vec::new()), |g| (g.any, g.origins.clone()))
    }

    /// How long, ms, before the mod may receive more (0 now): its network's rate, or its local connections'.
    pub(crate) fn rate_wait(&self, local: bool) -> u64 {
        let now = now_ms(&self.inner);
        let mut st = self.inner.lock();
        let Some(g) = st.grants.get_mut(&self.mod_num) else { return 0 };
        let mut mt = meter(&g.meter);
        if local { mt.ipc_rate.rx_wait(now, IPC_RATE) } else { mt.rate.rx_wait(now, RATE) }
    }

    pub(crate) fn rate_add(&self, local: bool, n: usize) {
        let now = now_ms(&self.inner);
        let mut st = self.inner.lock();
        if let Some(g) = st.grants.get_mut(&self.mod_num) {
            let mut mt = meter(&g.meter);
            let r = if local { &mut mt.ipc_rate } else { &mut mt.rate };
            r.roll(now);
            r.rx += n as u64;
        }
    }

    /// Waits while the mod's receive budget for this second is spent: `false` when it is closing meanwhile.
    pub(crate) fn pace_rx(&self, local: bool) -> bool {
        loop {
            let w = self.rate_wait(local);
            if w == 0 || self.closing() {
                return !self.closing();
            }
            std::thread::sleep(Duration::from_millis(w.min(50)));
        }
    }

    /// The connection's end: CLOSED sent, the connection out of the engine.
    pub(crate) fn finish(&self, result: NetResult, code: u16, reason: &str) {
        self.send(EngineMsg::Closed {
            result,
            code,
            reason: policy::clean(reason.as_bytes(), wire::REASON_MAX, false),
        });
        let mut st = self.inner.lock();
        st.conns.remove(&self.id);
        drop(st);
        self.inner.cv.notify_all();
    }
}

/// The engine over the game's raw frames (`host/net_frame.h`), as `broker_net_serve` served them: the game's frames
/// go in through [`FrameConnection::feed`], the engine's go out through `put`, one call a frame, a message's frames in a row.
pub struct FrameConnection {
    engine: Engine,
    asm: wire::Assembler,
}

impl FrameConnection {
    /// A connection whose engine's frames go to `put` (`false` from it: the channel has gone).
    pub fn new(cfg: Config, put: PutFrame) -> Self {
        let lock = Arc::new(Mutex::new(()));
        let sink: Sink = Arc::new(move |conn, m| {
            let bytes = wire::encode_engine_msg(&m);
            let _g = lock.lock().unwrap_or_else(|e| e.into_inner());
            wire::message_frames(m.type_code(), conn, &bytes).iter().all(|f| put(f))
        });
        Self { engine: Engine::new(cfg, sink), asm: wire::Assembler::new() }
    }

    /// One frame from the game: `false` when it, or the message it ends, breaks the connection's rules: the channel is then
    /// closed and the connection dropped (every connection ends).
    pub fn feed(&mut self, frame: &[u8]) -> bool {
        let Ok(f) = wire::parse_frame(frame, false) else { return false };
        match self.asm.feed(&f) {
            Err(_) => false,
            Ok(None) => true,
            Ok(Some((t, conn, msg))) => match wire::parse_game_msg(t, &msg) {
                Ok(m) => self.engine.handle(conn, m),
                // (one connection's: it fails, the connection goes on; the connection's own: the connection ends)
                Err(_) if conn != 0 => {
                    self.engine.unreadable(t, conn);
                    true
                }
                Err(_) => false,
            },
        }
    }

    /// The engine.
    pub fn engine(&self) -> &Engine {
        &self.engine
    }
}
