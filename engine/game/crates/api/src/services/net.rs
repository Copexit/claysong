//! `claysong/net` and `claysong/ipc` (Modding API spec 9.4, 9.4.1; `docs/modding/net.md`, `ipc.md`): the game's
//! side of mods' WebSockets, HTTPS requests and the system mods' local IPC, over the host's network engine
//! (`host_sys::net`: `host/net_connection.c` over `host/net_engine.c`).
//!
//! What is here is what a mod may do and what it is owed: its granted origins (sent to the engine, which enforces them
//! again whoever asks), the limits that are an exception in the script (connections, message sizes, the send rates),
//! and its promises and events, settled and delivered at the together step ([`Services::net_step`]). The engine is
//! linked at the first grant or open: with no mod using the network, nothing starts (spec 12.7).

use std::collections::{BTreeMap, VecDeque};

use game_sites::MainThread;
use host_sys::net::{self as engine, EventKind, Grant, Kind, NetEvent, NetResult, Open, Poll};

use crate::bindings::Permission;
use crate::call::{CallCx, Context, ModId};
use crate::error::{ApiError, ApiResult, ErrorClass};
use crate::manifest::{ManifestPermission, permission};
use crate::script::ScriptHost;
use crate::value::Value;

use super::Services;

/// The fake game's pid for `ipcPid()` (0: none, this process's own).
static FAKE_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Sockets and requests one mod has at once (`BNET_CONNECTIONS`).
pub const CONNECTIONS: usize = 8;
/// Bytes of one message, a request's body or a response's body (`BNET_MESSAGE_MAX`).
pub const MESSAGE_MAX: usize = 1 << 20;
/// Bytes one mod sends a second (`BNET_RATE`).
pub const RATE: usize = 1 << 20;
/// Bytes of a URL (`BNET_URL_MAX`).
pub const URL_MAX: usize = 2048;
/// A fetch's timeout when none is given, and the most it may be (seconds).
pub const TIMEOUT_S: f64 = 30.0;
/// The most a fetch's timeout may be (seconds).
pub const TIMEOUT_MAX_S: f64 = 120.0;
/// A WebSocket's handshake (ms).
pub const HANDSHAKE_MS: u32 = 30_000;
/// Protocols a WebSocket asks for, at most; each a token of at most 63 bytes.
pub const PROTOCOLS: usize = 16;
/// IPC connections one mod has at once (`BNET_IPC_CONNECTIONS`).
pub const IPC_CONNECTIONS: usize = 4;
/// Bytes of one IPC send (`BNET_IPC_MESSAGE_MAX`).
pub const IPC_MESSAGE_MAX: usize = 65_536;
/// IPC bytes one mod sends a second (`BNET_IPC_RATE`).
pub const IPC_RATE: usize = 262_144;
/// IPC connect attempts in [`IPC_CONNECTS_WINDOW_MS`].
pub const IPC_CONNECTS: usize = 40;
/// The window of [`IPC_CONNECTS`] (ms).
pub const IPC_CONNECTS_WINDOW_MS: i64 = 10_000;
/// How long an IPC connect waits (ms).
pub const IPC_TIMEOUT_MS: u32 = 2000;
/// Engine events handled in one frame; the rest wait for the next.
pub const EVENTS_A_FRAME: usize = 512;
/// No connection is asked for this long after the engine went (ns).
pub const GONE_NS: i64 = 10_000_000_000;

/// A fetch's answer, gathered until its end.
#[derive(Debug, Default)]
struct Fetched {
    status: i32,
    url: Option<String>,
    headers: Option<String>,
    body: Vec<u8>,
}

/// One connection of a mod's.
#[derive(Debug)]
struct Conn {
    owner: ModId,
    kind: Kind,
    /// Its promise until it opened (a WebSocket) or ended (a fetch); 0 after.
    promise: u64,
    opened: bool,
    /// An IPC connection the engine never got: its `ipc-closed` is delivered at the next step.
    dead: bool,
    url: String,
    fetch: Option<Fetched>,
}

/// One mod's part.
#[derive(Debug)]
struct NetMod {
    /// Its number for the engine (never 0).
    no: u32,
    /// Its grant was sent (and taken).
    granted: bool,
    second: i64,
    sent: usize,
    ipc_second: i64,
    ipc_sent: usize,
    /// The last connects' times (ms), at most [`IPC_CONNECTS`].
    tries: VecDeque<i64>,
}

/// The net service's state (`Services::net`).
#[derive(Debug, Default)]
pub(crate) struct NetService {
    conns: BTreeMap<u32, Conn>,
    mods: BTreeMap<ModId, NetMod>,
    /// The engine went: no connection is asked for before this (`host_sys::time::now_ns`).
    gone_until: i64,
    next_conn: u32,
    next_mod: u32,
}

impl NetService {
    fn netmod(&mut self, id: &ModId) -> &mut NetMod {
        if !self.mods.contains_key(id) {
            self.next_mod = self.next_mod.wrapping_add(1).max(1);
            let no = self.next_mod;
            self.mods.insert(
                id.clone(),
                NetMod { no, granted: false, second: -1, sent: 0, ipc_second: -1, ipc_sent: 0, tries: VecDeque::new() },
            );
        }
        self.mods.get_mut(id).expect("made above")
    }

    fn new_conn(&mut self, owner: &ModId, kind: Kind, url: &str, promise: u64) -> u32 {
        loop {
            self.next_conn = self.next_conn.wrapping_add(1).max(1);
            if !self.conns.contains_key(&self.next_conn) {
                break;
            }
        }
        let fetch = (kind == Kind::Fetch).then(Fetched::default);
        let c = Conn { owner: owner.clone(), kind, promise, opened: false, dead: false, url: url.to_owned(), fetch };
        self.conns.insert(self.next_conn, c);
        self.next_conn
    }

    fn count(&self, owner: &ModId, ipc: bool) -> usize {
        self.conns.values().filter(|c| &c.owner == owner && (c.kind == Kind::Ipc) == ipc).count()
    }
}

/// What a `NetError` of an engine's result says.
fn net_error(what: &str, url: &str, result: NetResult, reason: Option<&str>) -> ApiError {
    let tail = reason.filter(|r| !r.is_empty()).map_or(String::new(), |r| format!(": {r}"));
    ApiError::net(url, result.name(), format!("claysong/net {what} {url}: {}{tail}", result.name()))
}

/// A response's headers (`"name: value\n"` lines, names lower case) as a record; a header twice joined with ", ".
fn headers_record(h: &str) -> Value {
    let mut out: Vec<(String, Value)> = Vec::new();
    for line in h.split('\n') {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim_start_matches(' ');
        if let Some((_, Value::String(old))) = out.iter_mut().find(|(n, _)| n == name) {
            old.push_str(", ");
            old.push_str(value);
        } else {
            out.push((name.to_owned(), Value::String(value.to_owned())));
        }
    }
    Value::Record(out)
}

/// A string's or bytes' bytes, and whether they are binary.
fn bytes_of(v: &Value, what: &str) -> ApiResult<(Vec<u8>, bool)> {
    match v {
        Value::String(s) => Ok((s.as_bytes().to_vec(), false)),
        Value::Bytes(b) => Ok((b.to_vec(), true)),
        _ => Err(ApiError::argument(format!("claysong/net {what}: a string or a Uint8Array"))),
    }
}

fn now_s() -> i64 {
    host_sys::time::now_ns() / 1_000_000_000
}

fn net_in_mod(cx: &CallCx<'_>, what: &str) -> ApiResult<()> {
    if cx.context == Context::Mod {
        Ok(())
    } else {
        Err(ApiError::new(ErrorClass::Context, format!("claysong/net {what}: a worker has no network; its mod has")))
    }
}

fn ipc_in_mod(cx: &CallCx<'_>, what: &str) -> ApiResult<()> {
    if cx.context == Context::Mod {
        Ok(())
    } else {
        Err(ApiError::new(ErrorClass::Context, format!("claysong/ipc {what}: a worker has no IPC; its mod has")))
    }
}

/// A conn's number as the script gives it.
fn conn_no(v: &Value) -> u32 {
    match v {
        Value::Int(i) => u32::try_from(*i).unwrap_or(0),
        _ => 0,
    }
}

impl Services {
    /// What mod `id` may reach, as the engine is told it: its running grants within its manifest's network
    /// (`ModManifest::network`, the rule the builder's engine bounds it by too: an optional origin granted in the game
    /// is not sent, so it never costs the required ones). A mod's tests ("tests:<id>") are their mod here: its grants,
    /// which they hold, within its manifest, told by its id. (The builder bounds both by that manifest as it reads it.)
    fn grant_of(&self, id: &ModId) -> Grant {
        let g = self.perms.borrow().running_grants(id.as_str());
        let of = id.as_str().strip_prefix("tests:").unwrap_or(id.as_str());
        let network = self.manifest(of).map(|m| m.network()).unwrap_or_default();
        let within = |p: &str| network.iter().any(|n| n == p);
        let origins = g
            .iter()
            .filter_map(|p| match p {
                ManifestPermission::Net(origin) => Some(origin.clone()),
                ManifestPermission::Plain(_) => None,
            })
            .filter(|o| within(&format!("net:{o}")))
            .collect();
        let ipc = if g.holds(Permission::Ipc) {
            self.manifest(id.as_str()).map(|m| m.ipc.clone()).unwrap_or_default()
        } else {
            Vec::new()
        };
        Grant {
            id: of.to_owned(),
            any: g.holds(Permission::NetAny) && within("net:*"),
            lan: g.holds(Permission::NetLan) && within("net.lan"),
            origins,
            ipc,
        }
    }

    /// The engine linked and `id`'s grant sent: `false` when there is no engine (or it went less than 10 s ago).
    fn net_ready(&self, id: &ModId) -> bool {
        let gone_until = self.net.borrow().gone_until;
        if gone_until != 0 && host_sys::time::now_ns() < gone_until {
            return false;
        }
        let (no, granted) = {
            let mut n = self.net.borrow_mut();
            let m = n.netmod(id);
            (m.no, m.granted)
        };
        if granted {
            return true;
        }
        let ok = engine::grant(no, &self.grant_of(id));
        if let Some(m) = self.net.borrow_mut().mods.get_mut(id) {
            m.granted = ok;
        }
        ok
    }

    /// A running mod's grants changed (the prompt, the Mods tab): its grant is sent again now when one was sent.
    pub fn net_regrant(&self, id: &ModId) {
        let had = self.net.borrow_mut().mods.get_mut(id).is_some_and(|m| std::mem::replace(&mut m.granted, false));
        if had {
            self.net_ready(id);
        }
    }

    /// Whether `id` may reach `url` (its scheme, its origin granted or `net:*`).
    fn may_reach(&self, id: &ModId, url: &str, scheme: &str, what: &str) -> ApiResult<()> {
        let origin = url.starts_with(scheme).then(|| permission::origin_of(url)).flatten();
        let Some((origin, _)) = origin else {
            let shown: String = url.chars().take(200).collect();
            return Err(ApiError::argument(format!(
                "claysong/net {what}: \"{shown}\" is not a {scheme} URL (only wss: and https: are reached, spec 9.4)"
            )));
        };
        if url.len() > URL_MAX {
            return Err(ApiError::argument(format!("claysong/net {what}: the URL is longer than {URL_MAX} bytes")));
        }
        let perm = format!("net:{origin}");
        if self.holds(id, &perm) {
            return Ok(());
        }
        Err(ApiError::new(
            ErrorClass::Permission,
            format!(
                "claysong/net {what}: {id} is not granted {perm} (its manifest's \"net\" declares the origins; the player \
                 grants each)"
            ),
        )
        .with_field(0, perm))
    }

    /// The send rate: `bytes` more this second, or `LimitError`.
    fn rate_ok(&self, id: &ModId, bytes: usize, what: &str) -> ApiResult<()> {
        let mut n = self.net.borrow_mut();
        let m = n.netmod(id);
        let now = now_s();
        if m.second != now {
            m.second = now;
            m.sent = 0;
        }
        if m.sent + bytes > RATE {
            return Err(ApiError::limit(format!(
                "claysong/net {what}: more than {RATE} bytes a second sent (wait for the next frames)"
            )));
        }
        m.sent += bytes;
        Ok(())
    }

    /// A connection of `id`'s made and opened: its number, or the error the promise is rejected with.
    fn net_open(&self, cx: &mut CallCx<'_>, kind: Kind, mut open: Open, what: &str) -> ApiResult<Value> {
        let id = cx.mod_id.clone();
        if self.net.borrow().count(&id, false) >= CONNECTIONS {
            return Err(ApiError::limit(format!("claysong/net: a mod has {CONNECTIONS} sockets and requests at once")));
        }
        let promise = cx.host.promise().id();
        let conn = self.net.borrow_mut().new_conn(&id, kind, &open.url, promise);
        open.kind = kind;
        let no = self.net.borrow_mut().netmod(&id).no;
        if !self.net_ready(&id) || !engine::open(no, conn, &open) {
            self.net.borrow_mut().conns.remove(&conn);
            return Err(ApiError::net(
                &open.url,
                NetResult::Unavailable.name(),
                format!("claysong/net {what}({}): the network is not available here", open.url),
            ));
        }
        Ok(Value::Null)
    }

    // ---- the natives (crate `script`'s `NATIVES`, group Together)

    /// `netConnect(url, protocols)`: a promise of `[conn, protocol, url]` once the WebSocket opened.
    pub fn net_connect(&self, cx: &mut CallCx<'_>, url: &str, protocols: &Value) -> ApiResult<Value> {
        net_in_mod(cx, "connect()")?;
        let list: Vec<String> = match protocols {
            Value::Null => Vec::new(),
            Value::Json(j) => match j.to_value()? {
                serde_json::Value::Array(a) => {
                    a.into_iter().map(|p| p.as_str().map(str::to_owned).unwrap_or_default()).collect()
                }
                _ => return Err(ApiError::argument("claysong/net connect(): protocols is a list of strings")),
            },
            _ => return Err(ApiError::argument("claysong/net connect(): protocols is a list of strings")),
        };
        let token = |p: &str| {
            !p.is_empty()
                && p.len() < 64
                && p.bytes().all(|c| c > 0x20 && c < 0x7f && !b"()<>@,;:\\\"/[]?={}".contains(&c))
        };
        if list.len() > PROTOCOLS || !list.iter().all(|p| token(p)) {
            return Err(ApiError::argument(format!(
                "claysong/net connect(): a protocol is a token of at most 63 characters, {PROTOCOLS} of them"
            )));
        }
        self.may_reach(cx.mod_id, url, "wss://", "connect()")?;
        let open = Open {
            kind: Kind::WebSocket,
            url: url.to_owned(),
            method: String::new(),
            headers: String::new(),
            protocols: list.join(", "),
            body: Vec::new(),
            timeout_ms: HANDSHAKE_MS,
        };
        self.net_open(cx, Kind::WebSocket, open, "connect")
    }

    /// `netFetch(url, method, headers, body, timeout)`: a promise of `{status, url, headers, body, text}` once the
    /// whole response came.
    pub fn net_fetch(
        &self,
        cx: &mut CallCx<'_>,
        url: &str,
        method: &str,
        headers: &Value,
        body: &Value,
        timeout_s: f64,
    ) -> ApiResult<Value> {
        net_in_mod(cx, "fetch()")?;
        let mut lines = String::new();
        let bad = |why: &str| ApiError::argument(format!("claysong/net fetch(): its headers: {why}"));
        match headers {
            Value::Null => {}
            Value::Json(j) => {
                let serde_json::Value::Object(o) = j.to_value()? else { return Err(bad("an object of strings")) };
                for (k, v) in o {
                    let Some(v) = v.as_str() else { return Err(bad("an object of strings")) };
                    if k.is_empty() || k.contains(['\r', '\n', ':']) || v.contains(['\r', '\n']) {
                        return Err(bad("a name or a value with a line break"));
                    }
                    lines.push_str(&format!("{k}: {v}\n"));
                    if lines.len() > permission::HEADERS_MAX {
                        return Err(bad(&format!("more than {} bytes", permission::HEADERS_MAX)));
                    }
                }
            }
            _ => return Err(bad("an object of strings")),
        }
        permission::headers_ok(&lines).map_err(|why| bad(&why))?;
        let body = match body {
            Value::Null => None,
            other => Some(bytes_of(other, "fetch()'s body")?.0),
        };
        let timeout = if timeout_s > 0.0 && timeout_s <= TIMEOUT_MAX_S { timeout_s } else { TIMEOUT_S };
        if !permission::method_ok(method, body.is_some()) {
            return Err(ApiError::argument(format!(
                "claysong/net fetch(): method {method} (GET and HEAD send no body)"
            )));
        }
        let body = body.unwrap_or_default();
        if body.len() > MESSAGE_MAX {
            return Err(ApiError::limit(format!("claysong/net fetch(): a body is at most {MESSAGE_MAX} bytes")));
        }
        self.may_reach(cx.mod_id, url, "https://", "fetch()")?;
        self.rate_ok(cx.mod_id, body.len(), "fetch()")?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let timeout_ms = (timeout * 1000.0) as u32;
        let open = Open {
            kind: Kind::Fetch,
            url: url.to_owned(),
            method: method.to_owned(),
            headers: lines,
            protocols: String::new(),
            body,
            timeout_ms,
        };
        self.net_open(cx, Kind::Fetch, open, "fetch")
    }

    /// `netSend(conn, data)`: a WebSocket message (a string: text; a `Uint8Array`: binary).
    pub fn net_send(&self, cx: &mut CallCx<'_>, conn: &Value, data: &Value) -> ApiResult<Value> {
        net_in_mod(cx, "send()")?;
        let conn = conn_no(conn);
        let url = {
            let n = self.net.borrow();
            match n.conns.get(&conn) {
                Some(c) if &c.owner == cx.mod_id && c.kind == Kind::WebSocket && c.opened => c.url.clone(),
                _ => return Err(ApiError::context("socket send(): the socket is closed")),
            }
        };
        let (bytes, binary) = bytes_of(data, "send()")?;
        if bytes.len() > MESSAGE_MAX {
            return Err(ApiError::limit(format!("socket send(): a message is at most {MESSAGE_MAX} bytes")));
        }
        self.rate_ok(cx.mod_id, bytes.len(), "send()")?;
        if !engine::send(conn, binary, &bytes) {
            return Err(ApiError::net(&url, NetResult::Unavailable.name(), "socket send(): the network has gone"));
        }
        Ok(Value::Null)
    }

    /// `netClose(conn, code, reason)`: the socket closed (or the request abandoned); its end is delivered.
    pub fn net_close(&self, cx: &mut CallCx<'_>, conn: &Value, code: i32, reason: &str) -> ApiResult<Value> {
        net_in_mod(cx, "close()")?;
        let conn = conn_no(conn);
        let mine = self.net.borrow().conns.get(&conn).is_some_and(|c| &c.owner == cx.mod_id);
        if mine {
            engine::close(conn, code, if reason.len() <= 123 { reason } else { "" });
        }
        Ok(Value::Null)
    }

    /// `netLimits()` (any context: a worker's `claysong/net` object reads it too).
    #[must_use]
    pub fn net_limits() -> Value {
        let n = |v: usize| Value::Int(i64::try_from(v).unwrap_or(i64::MAX));
        Value::Record(vec![
            ("connections".into(), n(CONNECTIONS)),
            ("messageBytes".into(), n(MESSAGE_MAX)),
            ("bytesPerSecond".into(), n(RATE)),
        ])
    }

    /// `ipcConnect(endpoint)`: a connection's number at once (no promise): `ipc-open` when it connected, its bytes as
    /// `ipc-data`, its end as `ipc-closed`.
    pub fn ipc_connect(&self, cx: &mut CallCx<'_>, endpoint: &str) -> ApiResult<Value> {
        ipc_in_mod(cx, "connect()")?;
        let id = cx.mod_id.clone();
        let patterns = self.manifest(id.as_str()).map(|m| m.ipc.clone()).unwrap_or_default();
        if !self.holds_p(&id, Permission::Ipc) || patterns.is_empty() {
            return Err(ApiError::new(
                ErrorClass::Permission,
                "claysong/ipc connect() needs the permission \"ipc\" and the endpoints in mod.toml's \"ipc\" (Claysong's \
                 own built-in mods only, for now)",
            )
            .with_field(0, "ipc"));
        }
        let shown: String = endpoint.chars().take(200).collect();
        if permission::ipc_endpoint_check(endpoint).is_err() {
            return Err(ApiError::argument(format!(
                "claysong/ipc connect(): \"{shown}\" is not an endpoint (\"unix:<path>\" or \"pipe:<name>\", a number in \
                 place of each range)"
            )));
        }
        if !patterns.iter().any(|p| permission::ipc_endpoint_matches(p, endpoint)) {
            return Err(ApiError::new(
                ErrorClass::Permission,
                format!(
                    "claysong/ipc connect(): {id} does not declare \"{shown}\" (its mod.toml's \"ipc\" names the endpoints \
                     it may reach)"
                ),
            )
            .with_field(0, "ipc"));
        }
        if self.net.borrow().count(&id, true) >= IPC_CONNECTIONS {
            return Err(ApiError::limit(format!(
                "claysong/ipc connect(): a mod has {IPC_CONNECTIONS} connections at once"
            )));
        }
        let now_ms = host_sys::time::now_ns() / 1_000_000;
        {
            let mut n = self.net.borrow_mut();
            let m = n.netmod(&id);
            if m.tries.len() >= IPC_CONNECTS && m.tries.front().is_some_and(|t| now_ms - t < IPC_CONNECTS_WINDOW_MS) {
                return Err(ApiError::limit(format!(
                    "claysong/ipc connect(): more than {IPC_CONNECTS} attempts in {} s",
                    IPC_CONNECTS_WINDOW_MS / 1000
                )));
            }
            m.tries.push_back(now_ms);
            while m.tries.len() > IPC_CONNECTS {
                m.tries.pop_front();
            }
        }
        let conn = self.net.borrow_mut().new_conn(&id, Kind::Ipc, endpoint, 0);
        let no = self.net.borrow_mut().netmod(&id).no;
        let open = Open {
            kind: Kind::Ipc,
            url: endpoint.to_owned(),
            method: String::new(),
            headers: String::new(),
            protocols: String::new(),
            body: Vec::new(),
            timeout_ms: IPC_TIMEOUT_MS,
        };
        // (no engine, or the connection refused the open: closed at the next step, as "unavailable", never thrown)
        if (!self.net_ready(&id) || !engine::open(no, conn, &open))
            && let Some(c) = self.net.borrow_mut().conns.get_mut(&conn)
        {
            c.dead = true;
        }
        Ok(Value::Int(i64::from(conn)))
    }

    /// `ipcSend(conn, bytes)`: `true` queued, `false` once the connection closed (its `ipc-closed` says why).
    pub fn ipc_send(&self, cx: &mut CallCx<'_>, conn: &Value, bytes: &Value) -> ApiResult<Value> {
        ipc_in_mod(cx, "send()")?;
        let Value::Bytes(b) = bytes else { return Err(ApiError::argument("connection send(): sends a Uint8Array")) };
        let conn = conn_no(conn);
        let live =
            self.net.borrow().conns.get(&conn).is_some_and(|c| &c.owner == cx.mod_id && c.kind == Kind::Ipc && !c.dead);
        if !live {
            return Ok(Value::Bool(false));
        }
        if b.len() > IPC_MESSAGE_MAX {
            return Err(ApiError::limit(format!("connection send(): at most {IPC_MESSAGE_MAX} bytes a send")));
        }
        {
            let mut n = self.net.borrow_mut();
            let m = n.netmod(cx.mod_id);
            let now = now_s();
            if m.ipc_second != now {
                m.ipc_second = now;
                m.ipc_sent = 0;
            }
            if m.ipc_sent + b.len() > IPC_RATE {
                return Err(ApiError::limit(format!(
                    "connection send(): more than {IPC_RATE} bytes a second sent (wait for the next frames)"
                )));
            }
            m.ipc_sent += b.len();
        }
        if !engine::send(conn, true, b) {
            if let Some(c) = self.net.borrow_mut().conns.get_mut(&conn) {
                c.dead = true; // (the connection has gone: closed at the next step)
            }
            return Ok(Value::Bool(false));
        }
        Ok(Value::Bool(true))
    }

    /// `ipcClose(conn)`: the mod's release; nothing more is delivered of it.
    pub fn ipc_close(&self, cx: &mut CallCx<'_>, conn: &Value) -> ApiResult<Value> {
        ipc_in_mod(cx, "close()")?;
        let conn = conn_no(conn);
        let c = {
            let mut n = self.net.borrow_mut();
            let mine = n.conns.get(&conn).is_some_and(|c| &c.owner == cx.mod_id && c.kind == Kind::Ipc);
            if mine { n.conns.remove(&conn) } else { None }
        };
        if c.is_some_and(|c| !c.dead) {
            engine::close(conn, 1000, "");
        }
        Ok(Value::Null)
    }

    /// `ipcConnected(conn)`.
    pub fn ipc_connected(&self, cx: &mut CallCx<'_>, conn: &Value) -> ApiResult<Value> {
        let conn = conn_no(conn);
        let n = self.net.borrow();
        Ok(Value::Bool(
            n.conns.get(&conn).is_some_and(|c| &c.owner == cx.mod_id && c.kind == Kind::Ipc && c.opened && !c.dead),
        ))
    }

    /// `ipcLimits()` (any context).
    #[must_use]
    pub fn ipc_limits() -> Value {
        let n = |v: usize| Value::Int(i64::try_from(v).unwrap_or(i64::MAX));
        Value::Record(vec![
            ("connections".into(), n(IPC_CONNECTIONS)),
            ("messageBytes".into(), n(IPC_MESSAGE_MAX)),
            ("bytesPerSecond".into(), n(IPC_RATE)),
            ("connectsPer10s".into(), n(IPC_CONNECTS)),
        ])
    }

    /// `ipcPid()`: this process's id (any context), or the fake game's (`game.ipc.pid`).
    #[must_use]
    pub fn ipc_pid() -> Value {
        let fake = FAKE_PID.load(std::sync::atomic::Ordering::Relaxed);
        Value::Int(i64::from(if fake == 0 { std::process::id() } else { fake }))
    }

    /// The pid `ipcPid()` gives from now (a realm reads it when its claysong/ipc is made), as the fake game sets it;
    /// `None`: this process's own.
    pub fn set_fake_ipc_pid(pid: Option<std::num::NonZeroU32>) {
        FAKE_PID.store(pid.map_or(0, std::num::NonZeroU32::get), std::sync::atomic::Ordering::Relaxed);
    }

    // ---- the together step's part

    /// What the engine said since the last frame (at most [`EVENTS_A_FRAME`] events): promises settled, messages and
    /// ends delivered. The engine gone: every connection ends, every grant is sent again on the next connection, and no connection
    /// is asked for for 10 s.
    pub(crate) fn net_step(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        // (IPC connections the engine never got: closed now, to their mod)
        let dead: Vec<u32> =
            self.net.get_mut().conns.iter().filter(|(_, c)| c.kind == Kind::Ipc && c.dead).map(|(k, _)| *k).collect();
        for k in dead {
            if let Some(c) = self.net.get_mut().conns.remove(&k) {
                self.ipc_closed(
                    main,
                    scripts,
                    k,
                    &c,
                    "the network engine is not available here",
                    Some(NetResult::Unavailable),
                );
            }
        }
        for _ in 0..EVENTS_A_FRAME {
            match engine::poll() {
                Poll::None => break,
                Poll::Gone => {
                    self.net_gone_engine(main, scripts);
                    return;
                }
                Poll::Event(ev) => self.net_event(main, scripts, ev),
            }
        }
    }

    fn net_gone_engine(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        host_sys::log::warn("mods' network: the engine has gone: every socket and request ends");
        let n = self.net.get_mut();
        for m in n.mods.values_mut() {
            m.granted = false;
        }
        n.gone_until = host_sys::time::now_ns() + GONE_NS;
        let all = std::mem::take(&mut n.conns);
        for (k, c) in all {
            match c.kind {
                Kind::Ipc => {
                    self.ipc_closed(main, scripts, k, &c, "the network engine has gone", Some(NetResult::Unavailable))
                }
                Kind::WebSocket if c.opened => {
                    let args = [
                        Value::Int(i64::from(k)),
                        Value::Int(1006),
                        Value::String(String::new()),
                        Value::String("the network engine has gone".into()),
                    ];
                    scripts.deliver(main, self, &c.owner, "net-close", &args);
                }
                _ => self.net_fail(main, scripts, &c, NetResult::Unavailable, Some("the network engine has gone")),
            }
        }
    }

    /// A connection's promise rejected with a `NetError`.
    fn net_fail(
        &mut self,
        main: &MainThread,
        scripts: &mut dyn ScriptHost,
        c: &Conn,
        result: NetResult,
        reason: Option<&str>,
    ) {
        if c.promise != 0 {
            let what = if c.kind == Kind::Fetch { "fetch" } else { "connect" };
            scripts.settle_now(main, self, &c.owner, c.promise, Err(net_error(what, &c.url, result, reason)));
        }
    }

    /// An IPC connection's one `ipc-closed` (it was taken out of the table first: a listener that connects again at
    /// once sees it gone).
    fn ipc_closed(
        &mut self,
        main: &MainThread,
        scripts: &mut dyn ScriptHost,
        k: u32,
        c: &Conn,
        reason: &str,
        error: Option<NetResult>,
    ) {
        let args = [
            Value::Int(i64::from(k)),
            Value::String(reason.to_owned()),
            error.map_or(Value::Null, |e| Value::String(e.name().to_owned())),
        ];
        scripts.deliver(main, self, &c.owner, "ipc-closed", &args);
    }

    fn net_event(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost, mut ev: NetEvent) {
        let k = ev.conn;
        let Some(kind) = self.net.get_mut().conns.get(&k).map(|c| c.kind) else { return }; // (closed and forgotten)
        if kind == Kind::Ipc {
            self.ipc_event(main, scripts, ev);
            return;
        }
        match ev.kind {
            EventKind::Opened => {
                if ev.result != NetResult::Ok {
                    let c = if kind == Kind::Fetch {
                        self.net.get_mut().conns.remove(&k)
                    } else {
                        // (a WebSocket's CLOSED follows and drops it; its promise is settled now)
                        self.net.get_mut().conns.get_mut(&k).map(|c| {
                            let promise = std::mem::take(&mut c.promise);
                            Conn { promise, ..clone_conn(c) }
                        })
                    };
                    if let Some(c) = c {
                        self.net_fail(main, scripts, &c, ev.result, ev.reason.as_deref());
                    }
                    return;
                }
                let c = self.net.get_mut().conns.get_mut(&k).expect("looked up");
                if kind == Kind::WebSocket {
                    c.opened = true;
                    let p = std::mem::take(&mut c.promise);
                    let (owner, url) = (c.owner.clone(), ev.url.take().unwrap_or_else(|| c.url.clone()));
                    let v = Value::List(vec![
                        Value::Int(i64::from(k)),
                        Value::String(ev.protocol.take().unwrap_or_default()),
                        Value::String(url),
                    ]);
                    scripts.settle_now(main, self, &owner, p, Ok(v));
                } else if let Some(f) = c.fetch.as_mut() {
                    f.status = ev.status;
                    f.url = ev.url.take();
                    f.headers = ev.headers.take();
                }
            }
            EventKind::Data => {
                let c = self.net.get_mut().conns.get_mut(&k).expect("looked up");
                if let Some(f) = c.fetch.as_mut() {
                    f.body = std::mem::take(&mut ev.data);
                    return;
                }
                if !c.opened {
                    return;
                }
                let owner = c.owner.clone();
                let data = std::mem::take(&mut ev.data);
                // (the engine passes text it read as text; one that is not UTF-8 arrives as bytes)
                let (text, bytes) = match (ev.binary, String::from_utf8(data)) {
                    (false, Ok(t)) => (Value::String(t), Value::Null),
                    (_, Ok(t)) => (Value::Null, Value::Bytes(t.into_bytes().into())),
                    (_, Err(e)) => (Value::Null, Value::Bytes(e.into_bytes().into())),
                };
                scripts.deliver(main, self, &owner, "net-message", &[Value::Int(i64::from(k)), text, bytes]);
            }
            EventKind::Closed => {
                let Some(c) = self.net.get_mut().conns.remove(&k) else { return };
                if let Some(f) = &c.fetch {
                    if ev.result != NetResult::Ok {
                        self.net_fail(main, scripts, &c, ev.result, ev.reason.as_deref());
                    } else if c.promise != 0 {
                        let text = std::str::from_utf8(&f.body).map_or(Value::Null, |t| Value::String(t.to_owned()));
                        let v = Value::Record(vec![
                            ("status".into(), Value::Int(i64::from(f.status))),
                            ("url".into(), Value::String(f.url.clone().unwrap_or_else(|| c.url.clone()))),
                            ("headers".into(), headers_record(f.headers.as_deref().unwrap_or(""))),
                            ("body".into(), Value::Bytes(f.body.clone().into())),
                            ("text".into(), text),
                        ]);
                        scripts.settle_now(main, self, &c.owner, c.promise, Ok(v));
                    }
                } else if !c.opened {
                    let r = if ev.result == NetResult::Ok { NetResult::Failed } else { ev.result };
                    self.net_fail(main, scripts, &c, r, ev.reason.as_deref());
                } else {
                    let ok = ev.result == NetResult::Ok;
                    let reason = ev.reason.clone().unwrap_or_default();
                    let args = [
                        Value::Int(i64::from(k)),
                        Value::Int(i64::from(if ev.code != 0 { ev.code } else { 1006 })),
                        Value::String(if ok { reason.clone() } else { String::new() }),
                        if ok {
                            Value::Null
                        } else {
                            Value::String(if reason.is_empty() { ev.result.name().to_owned() } else { reason })
                        },
                    ];
                    scripts.deliver(main, self, &c.owner, "net-close", &args);
                }
            }
        }
    }

    fn ipc_event(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost, mut ev: NetEvent) {
        let k = ev.conn;
        match ev.kind {
            EventKind::Opened => {
                let Some(c) = self.net.get_mut().conns.get_mut(&k) else { return };
                if ev.result == NetResult::Ok && !c.opened {
                    c.opened = true;
                    let owner = c.owner.clone();
                    scripts.deliver(main, self, &owner, "ipc-open", &[Value::Int(i64::from(k))]);
                }
                // (a refused open: its CLOSED follows and says why)
            }
            EventKind::Data => {
                let Some(owner) = self.net.get_mut().conns.get(&k).map(|c| c.owner.clone()) else { return };
                let data = Value::Bytes(std::mem::take(&mut ev.data).into());
                scripts.deliver(main, self, &owner, "ipc-data", &[Value::Int(i64::from(k)), data]);
            }
            EventKind::Closed => {
                let Some(c) = self.net.get_mut().conns.remove(&k) else { return };
                let error = (ev.result != NetResult::Ok).then_some(ev.result);
                self.ipc_closed(main, scripts, k, &c, ev.reason.as_deref().unwrap_or(""), error);
            }
        }
    }

    /// A mod stopped: its connections closed (1001, "the mod stopped") and forgotten, its grant withdrawn.
    pub(crate) fn net_gone(&mut self, id: &ModId) {
        let n = self.net.get_mut();
        let mine: Vec<u32> = n.conns.iter().filter(|(_, c)| &c.owner == id).map(|(k, _)| *k).collect();
        for k in mine {
            if n.conns.remove(&k).is_some_and(|c| !c.dead) {
                engine::close(k, 1001, "the mod stopped");
            }
        }
        if let Some(m) = n.mods.remove(id)
            && m.granted
        {
            let _ = engine::grant(m.no, &Grant::nothing(id.as_str()));
        }
    }
}

/// A connection's copy for a failure told while it stays in the table.
fn clone_conn(c: &Conn) -> Conn {
    Conn {
        owner: c.owner.clone(),
        kind: c.kind,
        promise: c.promise,
        opened: c.opened,
        dead: c.dead,
        url: c.url.clone(),
        fetch: None,
    }
}

#[cfg(test)]
mod tests;
