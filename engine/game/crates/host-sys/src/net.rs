#[cfg(not(feature = "fake"))]
use core::ffi::c_int;

/// What a connection is (`HOS_NET_FETCH`, `HOS_NET_WEBSOCKET`, `HOS_NET_IPC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// One HTTPS request.
    Fetch = 0,
    /// A WebSocket.
    WebSocket = 1,
    /// A local endpoint (`claysong/ipc`).
    Ipc = 2,
}

/// An event's result (`HOS_NET_OK`, `HOS_NET_E_*`): `NetError`'s reason by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetResult {
    /// It went well.
    Ok,
    /// The origin is not one the mod was granted.
    Refused,
    /// The host is on the player's own network and the mod has no `net.lan`.
    Address,
    /// A redirect to an origin not granted, or too many.
    Redirect,
    /// Tried, and it failed.
    Failed,
    /// It took too long.
    Timeout,
    /// A limit of the engine's.
    Limit,
    /// No engine.
    Unavailable,
}

impl NetResult {
    /// The result of a host code (an unknown one is `Failed`).
    #[must_use]
    pub fn from_code(code: i32) -> Self {
        match code {
            0 => NetResult::Ok,
            1 => NetResult::Refused,
            2 => NetResult::Address,
            3 => NetResult::Redirect,
            5 => NetResult::Timeout,
            6 => NetResult::Limit,
            7 => NetResult::Unavailable,
            _ => NetResult::Failed,
        }
    }

    /// Its host code.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            NetResult::Ok => 0,
            NetResult::Refused => 1,
            NetResult::Address => 2,
            NetResult::Redirect => 3,
            NetResult::Failed => 4,
            NetResult::Timeout => 5,
            NetResult::Limit => 6,
            NetResult::Unavailable => 7,
        }
    }

    /// `NetError`'s reason: `"refused"`, `"address"` ... (`"ok"` for [`NetResult::Ok`]).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            NetResult::Ok => "ok",
            NetResult::Refused => "refused",
            NetResult::Address => "address",
            NetResult::Redirect => "redirect",
            NetResult::Failed => "failed",
            NetResult::Timeout => "timeout",
            NetResult::Limit => "limit",
            NetResult::Unavailable => "unavailable",
        }
    }
}

/// What one mod may reach, as the engine is told it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grant {
    /// Its id (`"owner/name"`).
    pub id: String,
    /// Any origin (`net:*`).
    pub any: bool,
    /// Its own network's addresses (`net.lan`).
    pub lan: bool,
    /// Its granted origins (`"wss://host[:port]"`, lower case).
    pub origins: Vec<String>,
    /// Its manifest's IPC endpoints' patterns.
    pub ipc: Vec<String>,
}

impl Grant {
    /// Nothing: what withdraws a mod's grant.
    #[must_use]
    pub fn nothing(id: &str) -> Self {
        Grant { id: id.to_owned(), ..Grant::default() }
    }
}

/// A connection asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    /// What it is.
    pub kind: Kind,
    /// Its URL (an endpoint for IPC).
    pub url: String,
    /// A fetch's method.
    pub method: String,
    /// A fetch's headers, `"name: value\n"` lines.
    pub headers: String,
    /// A WebSocket's protocols, `"a, b"`.
    pub protocols: String,
    /// A fetch's body.
    pub body: Vec<u8>,
    /// A fetch's whole request, a handshake, an IPC connect.
    pub timeout_ms: u32,
}

/// What an event says (`HOS_NET_EV_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    /// The connection opened (or failed to: its result).
    Opened,
    /// A message, a fetch's body, or an IPC connection's bytes.
    Data,
    /// The end: every connection's events end with one.
    Closed,
}

/// One event of the engine's, copied out of the host's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetEvent {
    /// What it says.
    pub kind: EventKind,
    /// The game's number of the connection.
    pub conn: u32,
    /// How it went.
    pub result: NetResult,
    /// (opened, a fetch) the HTTP status.
    pub status: i32,
    /// (closed, a WebSocket) the close code, 1006 when not closed cleanly.
    pub code: i32,
    /// (data) a binary message.
    pub binary: bool,
    /// (opened) the URL after redirects.
    pub url: Option<String>,
    /// (opened, a fetch) `"name: value\n"` lines, names lower case.
    pub headers: Option<String>,
    /// (opened, a WebSocket) the protocol the server chose.
    pub protocol: Option<String>,
    /// (closed) the close reason, or what failed.
    pub reason: Option<String>,
    /// (data) the bytes.
    pub data: Vec<u8>,
}

/// What a poll found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// An event.
    Event(NetEvent),
    /// Nothing now.
    None,
    /// The engine went: every connection with it, and no new connection for 10 s.
    Gone,
}

/// Whether that kind can be had here.
#[must_use]
pub fn available(kind: Kind) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: a plain query of the host's.
        unsafe { crate::ffi::hos_net_available(kind as c_int) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::net::available(kind)
    }
}

/// What mod number `no` (never 0) may reach: `true` sent, `false` no engine.
#[must_use]
pub fn grant(no: u32, g: &Grant) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        let id = crate::c_string(&g.id);
        let origins: Vec<std::ffi::CString> = g.origins.iter().map(|o| crate::c_string(o)).collect();
        let ipc: Vec<std::ffi::CString> = g.ipc.iter().map(|o| crate::c_string(o)).collect();
        let op: Vec<*const core::ffi::c_char> = origins.iter().map(|c| c.as_ptr()).collect();
        let ip: Vec<*const core::ffi::c_char> = ipc.iter().map(|c| c.as_ptr()).collect();
        let n = |v: &[*const core::ffi::c_char]| c_int::try_from(v.len()).unwrap_or(c_int::MAX);
        // SAFETY: every string is NUL-terminated and lives across the call, which copies them; the arrays hold
        // `n` pointers each.
        unsafe {
            crate::ffi::hos_net_grant(
                no,
                id.as_ptr(),
                c_int::from(g.any),
                c_int::from(g.lan),
                op.as_ptr(),
                n(&op),
                ip.as_ptr(),
                n(&ip),
            ) != 0
        }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::net::grant(no, g)
    }
}

/// A connection of mod number `no`, the game's number `conn` (never 0): `true` sent (an opened event answers),
/// `false` no engine.
#[must_use]
pub fn open(no: u32, conn: u32, o: &Open) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        let url = crate::c_string(&o.url);
        let method = crate::c_string(&o.method);
        let headers = crate::c_string(&o.headers);
        let protocols = crate::c_string(&o.protocols);
        // SAFETY: NUL-terminated strings and a body of `len` bytes, all living across the call, which copies them.
        unsafe {
            crate::ffi::hos_net_open(
                no,
                conn,
                o.kind as c_int,
                url.as_ptr(),
                method.as_ptr(),
                headers.as_ptr(),
                protocols.as_ptr(),
                o.body.as_ptr(),
                o.body.len(),
                o.timeout_ms,
            ) != 0
        }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::net::open(no, conn, o)
    }
}

/// A message (or an IPC connection's bytes) sent, in order: `true`, `false` no engine.
#[must_use]
pub fn send(conn: u32, binary: bool, data: &[u8]) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        // SAFETY: `data.len()` bytes that live across the call, which copies them.
        unsafe { crate::ffi::hos_net_send(conn, c_int::from(binary), data.as_ptr(), data.len()) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::net::send(conn, binary, data)
    }
}

/// A connection closed (a WebSocket's code and reason, at most 123 bytes): a closed event follows.
pub fn close(conn: u32, code: i32, reason: &str) -> bool {
    #[cfg(not(feature = "fake"))]
    {
        let reason = crate::c_string(reason);
        // SAFETY: a NUL-terminated reason, copied by the call.
        unsafe { crate::ffi::hos_net_close(conn, code, reason.as_ptr()) != 0 }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::net::close(conn, code, reason)
    }
}

/// The next event, without waiting.
#[must_use]
pub fn poll() -> Poll {
    #[cfg(not(feature = "fake"))]
    {
        let mut ev = core::mem::MaybeUninit::<crate::ffi::HosNetEvent>::zeroed();
        // SAFETY: the host fills the event (it zeroes it first), whatever it answers.
        let r = unsafe { crate::ffi::hos_net_poll(ev.as_mut_ptr()) };
        match r {
            0 => Poll::None,
            r if r < 0 => Poll::Gone,
            _ => {
                // SAFETY: filled by the host's poll, which answered 1.
                let mut ev = unsafe { ev.assume_init() };
                let out = copied(&ev);
                // SAFETY: the event the host filled, given back once.
                unsafe { crate::ffi::hos_net_event_free(&raw mut ev) };
                Poll::Event(out)
            }
        }
    }
    #[cfg(feature = "fake")]
    {
        crate::fake::net::poll()
    }
}

/// The host's event copied out.
#[cfg(not(feature = "fake"))]
fn copied(ev: &crate::ffi::HosNetEvent) -> NetEvent {
    let data = if ev.data.is_null() || ev.len == 0 {
        Vec::new()
    } else {
        // SAFETY: the host's `len` bytes at `data`, alive until the event is freed.
        unsafe { core::slice::from_raw_parts(ev.data, ev.len) }.to_vec()
    };
    NetEvent {
        kind: match ev.kind {
            1 => EventKind::Opened,
            2 => EventKind::Data,
            _ => EventKind::Closed,
        },
        conn: ev.conn,
        result: NetResult::from_code(ev.result),
        status: ev.status,
        code: ev.code,
        binary: ev.binary != 0,
        url: crate::host_str(ev.url),
        headers: crate::host_str(ev.headers),
        protocol: crate::host_str(ev.protocol),
        reason: crate::host_str(ev.reason),
        data,
    }
}
