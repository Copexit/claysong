//! The messages between the game and the engine, as `host/net_frame.h` writes them: their frames, a message's
//! reassembly from its frames, and each message's fields, byte for byte the same, so the game's side needs no change.
//!
//! A frame is an 8-byte header (`u16` type, `u16` flags that must be 0, `u32` payload length, little-endian), then at
//! most [`PAYLOAD_MAX`] bytes of payload: `u32 conn`, `u8 chunk` ([`CHUNK_FIRST`], [`CHUNK_LAST`]) and the next piece of
//! the message. A message is its frames' pieces joined; one connection has one message in progress at a time. `str` is a
//! `u32` length and that many bytes.

use serde::{Deserialize, Serialize};

use crate::{HEADERS_MAX, IPC_PATTERNS_MAX, MESSAGE_MAX, ORIGINS_MAX, TIMEOUT_MAX_MS, URL_MAX};

/// The messages' version (2: GRANT carries the local endpoints, OPEN the kind ipc; 3: GRANT the mod's id).
pub const VERSION: u32 = 3;
/// A frame's header.
pub const HEADER: usize = 8;
/// A frame's payload at most.
pub const PAYLOAD_MAX: usize = 16 << 10;
/// The payload's own head: `u32 conn`, `u8 chunk`.
pub const CHUNK_HEAD: usize = 5;
/// Bytes of a message one frame carries.
pub const CHUNK_MAX: usize = PAYLOAD_MAX - CHUNK_HEAD;
/// A whole frame at most.
pub const FRAME_MAX: usize = HEADER + PAYLOAD_MAX;
/// One granted origin's bytes, and one local endpoint pattern's.
pub const ORIGIN_MAX: usize = 300;
/// A mod's id (GRANT), `owner/name`.
pub const ID_MAX: usize = 256;
/// A fetch's method.
pub const METHOD_MAX: usize = 16;
/// A WebSocket's protocols, `a, b`.
pub const PROTOCOLS_MAX: usize = 1024;
/// A WebSocket close frame's reason (125 bytes less the code).
pub const CLOSE_REASON_MAX: usize = 123;
/// CLOSED's reason: the close reason, or what failed.
pub const REASON_MAX: usize = 1024;

/// A message's first frame.
pub const CHUNK_FIRST: u8 = 1;
/// A message's last frame.
pub const CHUNK_LAST: u8 = 2;

/// The message types (`BNET_M_*`): 1 to 5 from the game, 17 to 20 from the engine.
pub mod ty {
    /// `u32 version`
    pub const HELLO: u16 = 1;
    /// `u32 mod, u8 any, u8 lan, u16 n, n x str origin, u16 nipc, nipc x str pattern, str id`
    pub const GRANT: u16 = 2;
    /// `u32 mod, u8 kind, u32 timeout_ms, str url, str method, str protocols, str headers, str body`
    pub const OPEN: u16 = 3;
    /// `u8 binary, str data`
    pub const SEND: u16 = 4;
    /// `u16 code, str reason`
    pub const CLOSE: u16 = 5;
    /// `u32 version, u8 available`
    pub const HELLO_R: u16 = 17;
    /// `i32 result, u16 status, str url, str protocol, str headers`
    pub const OPENED: u16 = 18;
    /// `u8 binary, str data`
    pub const DATA: u16 = 19;
    /// `i32 result, u16 code, str reason`
    pub const CLOSED: u16 = 20;
}

/// A result (a CLOSED's or an OPENED's; `NetError`'s reason in the script).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(i32)]
pub enum NetResult {
    /// Done.
    Ok = 0,
    /// The origin is not one the mod was granted (or not `wss:`/`https:`), or the request breaks a rule.
    Refused = 1,
    /// The host resolves to an address only `net.lan` reaches, and the mod has no `net.lan`.
    Address = 2,
    /// A redirect to an origin not granted, not https, or too many.
    Redirect = 3,
    /// Tried, and it failed: DNS, TCP, TLS, the handshake, the server closed.
    Failed = 4,
    /// It took longer than its timeout.
    Timeout = 5,
    /// A limit: too many connections, a message or body too big, too fast.
    Limit = 6,
    /// No engine here (no trusted certificates, no broker).
    Unavailable = 7,
}

impl NetResult {
    /// Its number on the wire.
    pub fn code(self) -> i32 {
        self as i32
    }
    /// The result of a number, `None` past the last.
    pub fn from_code(v: i32) -> Option<Self> {
        Some(match v {
            0 => Self::Ok,
            1 => Self::Refused,
            2 => Self::Address,
            3 => Self::Redirect,
            4 => Self::Failed,
            5 => Self::Timeout,
            6 => Self::Limit,
            7 => Self::Unavailable,
            _ => return None,
        })
    }
    /// Its name: `ok`, `refused`, ... (`bnet_result_name`).
    pub fn name(self) -> &'static str {
        ["ok", "refused", "address", "redirect", "failed", "timeout", "limit", "unavailable"][self as usize]
    }
}

/// A connection's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Kind {
    /// An HTTPS request.
    Fetch = 0,
    /// A WebSocket (`wss:`).
    WebSocket = 1,
    /// A local endpoint (`claysong/ipc`): a Unix socket or a Windows named pipe.
    Ipc = 2,
}

/// What one mod may reach (GRANT): replaces what it had.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The game's number for the mod.
    #[serde(rename = "mod")]
    pub mod_num: u32,
    /// `net:*`: any origin.
    pub any: bool,
    /// `net.lan`: addresses on this PC and the player's own network.
    pub lan: bool,
    /// Its granted origins, `https://host[:port]`, `wss://host[:port]`.
    pub origins: Vec<String>,
    /// Its local endpoints' patterns (`host/ipc_endpoint.h`).
    pub ipc: Vec<String>,
    /// The mod's id (`owner/name`, `system/<name>`), whose manifest the broker bounds the grant by.
    pub id: String,
}

/// A connection for a mod (OPEN).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    /// The game's number for the mod.
    #[serde(rename = "mod")]
    pub mod_num: u32,
    /// What it is.
    pub kind: Kind,
    /// A fetch's whole request, a WebSocket's handshake, a local connect; 0: the default.
    pub timeout_ms: u32,
    /// The URL; a local connection's endpoint.
    pub url: String,
    /// A fetch's method (empty: GET).
    pub method: String,
    /// A WebSocket's protocols, `a, b`.
    pub protocols: String,
    /// A fetch's headers, `name: value\n` lines.
    pub headers: String,
    /// A fetch's body.
    pub body: Vec<u8>,
}

/// A message from the game.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum GameMsg {
    /// The connection's first message.
    Hello {
        /// The game's [`VERSION`].
        version: u32,
    },
    /// A mod's grant (conn 0).
    Grant(Grant),
    /// A new connection (its conn).
    Open(Open),
    /// A WebSocket's message, or a local connection's bytes.
    Send {
        /// A binary message (a local connection's always are).
        binary: bool,
        /// Its bytes (text: UTF-8).
        data: Vec<u8>,
    },
    /// Closes a connection (a WebSocket with code and reason; a fetch is abandoned).
    Close {
        /// The close code.
        code: u16,
        /// The close reason.
        reason: String,
    },
}

/// A message from the engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum EngineMsg {
    /// The answer to HELLO (conn 0).
    #[serde(rename = "hello_r")]
    HelloR {
        /// The engine's [`VERSION`].
        version: u32,
        /// Whether the engine can make HTTPS and WebSockets here.
        available: bool,
    },
    /// A connection's answer to its OPEN: exactly one, before anything else of it.
    Opened {
        /// What came of it.
        result: NetResult,
        /// A fetch's HTTP status (0 when it failed); a WebSocket's (101).
        status: u16,
        /// The URL (a fetch's after its redirects).
        url: String,
        /// The protocol a WebSocket's server chose.
        protocol: String,
        /// A fetch's response headers, `name: value\n` lines, names in lower case.
        headers: String,
    },
    /// A WebSocket's message, a fetch's whole body (once), or what a local connection read.
    Data {
        /// A binary message.
        binary: bool,
        /// Its bytes.
        data: Vec<u8>,
    },
    /// A connection's end: exactly one, its last message.
    Closed {
        /// What came of it ([`NetResult::Ok`] a clean end).
        result: NetResult,
        /// A WebSocket's close code (1006 when it was not closed cleanly).
        code: u16,
        /// The close reason, or what failed.
        reason: String,
    },
}

impl GameMsg {
    /// Its type on the wire.
    pub fn type_code(&self) -> u16 {
        match self {
            Self::Hello { .. } => ty::HELLO,
            Self::Grant(_) => ty::GRANT,
            Self::Open(_) => ty::OPEN,
            Self::Send { .. } => ty::SEND,
            Self::Close { .. } => ty::CLOSE,
        }
    }
}

impl EngineMsg {
    /// Its type on the wire.
    pub fn type_code(&self) -> u16 {
        match self {
            Self::HelloR { .. } => ty::HELLO_R,
            Self::Opened { .. } => ty::OPENED,
            Self::Data { .. } => ty::DATA,
            Self::Closed { .. } => ty::CLOSED,
        }
    }
}

/// Why a frame breaks the framing's rules (`BNET_PARSE_*`): the connection ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Less than a header, or a payload shorter than its conn and chunk.
    Short,
    /// A length over [`PAYLOAD_MAX`], or a message past its type's size.
    Oversize,
    /// The length is not what came.
    Length,
    /// Header flags not 0, or chunk bits other than FIRST and LAST.
    Flags,
    /// A type this side does not take.
    Type,
    /// conn 0 for a connection's message, or not 0 for the connection's.
    Conn,
    /// A piece with no FIRST before it, a FIRST in the middle, or another type mid-message.
    Order,
    /// Too many messages in progress, or too many bytes of them.
    TooMany,
}

/// Whether a type comes from the game (`Some(true)`) or the engine (`Some(false)`).
pub fn type_side(t: u16) -> Option<bool> {
    match t {
        ty::HELLO..=ty::CLOSE => Some(true),
        ty::HELLO_R..=ty::CLOSED => Some(false),
        _ => None,
    }
}

/// The connection's own messages have conn 0.
pub fn type_of_connection(t: u16) -> bool {
    matches!(t, ty::HELLO | ty::GRANT | ty::HELLO_R)
}

/// The most bytes a whole message of the type may have (0: no such type).
pub fn message_max(t: u16) -> usize {
    match t {
        ty::HELLO => 4,
        ty::GRANT => {
            4 + 1 + 1 + 2 + ORIGINS_MAX * (4 + ORIGIN_MAX) + 2 + IPC_PATTERNS_MAX * (4 + ORIGIN_MAX) + 4 + ID_MAX
        }
        ty::OPEN => {
            4 + 1 + 4 + (4 + URL_MAX) + (4 + METHOD_MAX) + (4 + PROTOCOLS_MAX) + (4 + HEADERS_MAX) + (4 + MESSAGE_MAX)
        }
        ty::SEND | ty::DATA => 1 + 4 + MESSAGE_MAX,
        ty::CLOSE => 2 + 4 + CLOSE_REASON_MAX,
        ty::HELLO_R => 5,
        ty::OPENED => 4 + 2 + (4 + URL_MAX) + (4 + PROTOCOLS_MAX) + (4 + HEADERS_MAX),
        ty::CLOSED => 4 + 2 + 4 + REASON_MAX,
        _ => 0,
    }
}

/// One frame, parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame<'a> {
    /// The message's type.
    pub ty: u16,
    /// The connection.
    pub conn: u32,
    /// [`CHUNK_FIRST`], [`CHUNK_LAST`].
    pub chunk: u8,
    /// The message's piece.
    pub data: &'a [u8],
}

fn le32(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}
fn le16(p: &[u8]) -> u16 {
    u16::from_le_bytes([p[0], p[1]])
}

/// A frame; `from_engine`: whether this side takes the engine's types (the game) or the game's (the engine).
pub fn parse_frame(buf: &[u8], from_engine: bool) -> Result<Frame<'_>, FrameError> {
    if buf.len() < HEADER {
        return Err(FrameError::Short);
    }
    let length = le32(&buf[4..]) as usize;
    if length > PAYLOAD_MAX || buf.len() > FRAME_MAX {
        return Err(FrameError::Oversize);
    }
    if buf.len() - HEADER != length {
        return Err(FrameError::Length);
    }
    if le16(&buf[2..]) != 0 {
        return Err(FrameError::Flags);
    }
    let t = le16(buf);
    if type_side(t) != Some(!from_engine) {
        return Err(FrameError::Type);
    }
    if length < CHUNK_HEAD {
        return Err(FrameError::Short);
    }
    let p = &buf[HEADER..];
    let conn = le32(p);
    let chunk = p[4];
    if chunk & !(CHUNK_FIRST | CHUNK_LAST) != 0 {
        return Err(FrameError::Flags);
    }
    if type_of_connection(t) == (conn != 0) {
        return Err(FrameError::Conn);
    }
    Ok(Frame { ty: t, conn, chunk, data: &p[CHUNK_HEAD..] })
}

/// A message cut into frames (at least one: an empty message is one frame).
pub fn message_frames(t: u16, conn: u32, msg: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::with_capacity(msg.len() / CHUNK_MAX + 1);
    let mut at = 0;
    loop {
        let k = (msg.len() - at).min(CHUNK_MAX);
        let chunk = if at == 0 { CHUNK_FIRST } else { 0 } | if at + k == msg.len() { CHUNK_LAST } else { 0 };
        let mut f = Vec::with_capacity(HEADER + CHUNK_HEAD + k);
        f.extend_from_slice(&t.to_le_bytes());
        f.extend_from_slice(&0u16.to_le_bytes());
        f.extend_from_slice(&((CHUNK_HEAD + k) as u32).to_le_bytes());
        f.extend_from_slice(&conn.to_le_bytes());
        f.push(chunk);
        f.extend_from_slice(&msg[at..at + k]);
        out.push(f);
        at += k;
        if at >= msg.len() {
            return out;
        }
    }
}

/// The messages of one side in progress, one a connection: at most this many ...
pub const ASMS_MAX: usize = 64;
/// ... and this many bytes together, so a peer that starts messages it never ends cannot grow the engine without end.
pub const ASMS_BYTES_MAX: usize = 16 << 20;

struct Asm {
    conn: u32,
    ty: u16,
    buf: Vec<u8>,
}

/// The reassembly of one side's messages from their frames.
#[derive(Default)]
pub struct Assembler {
    asms: Vec<Asm>,
    bytes: usize,
}

impl Assembler {
    /// A new one.
    pub fn new() -> Self {
        Self::default()
    }

    /// A frame added: `Some((type, conn, message))` once a message is whole, `None` more to come, or why the frame breaks
    /// the rules (the connection ends).
    pub fn feed(&mut self, f: &Frame<'_>) -> Result<Option<(u16, u32, Vec<u8>)>, FrameError> {
        let first = f.chunk & CHUNK_FIRST != 0;
        let at = self.asms.iter().position(|a| a.conn == f.conn);
        let i = match (at, first) {
            (Some(_), true) | (None, false) => return Err(FrameError::Order),
            (Some(i), false) => {
                if self.asms[i].ty != f.ty {
                    return Err(FrameError::Order);
                }
                i
            }
            (None, true) => {
                if self.asms.len() >= ASMS_MAX {
                    return Err(FrameError::TooMany);
                }
                self.asms.push(Asm { conn: f.conn, ty: f.ty, buf: Vec::new() });
                self.asms.len() - 1
            }
        };
        if f.data.len() > ASMS_BYTES_MAX - self.bytes {
            return Err(FrameError::TooMany);
        }
        let a = &mut self.asms[i];
        if f.data.len() > message_max(f.ty) - a.buf.len() {
            return Err(FrameError::Oversize);
        }
        a.buf.extend_from_slice(f.data);
        self.bytes += f.data.len();
        if f.chunk & CHUNK_LAST == 0 {
            return Ok(None);
        }
        let a = self.asms.swap_remove(i);
        self.bytes -= a.buf.len();
        Ok(Some((a.ty, a.conn, a.buf)))
    }
}

/// Why a message's fields could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreadable;

struct Reader<'a> {
    p: &'a [u8],
    at: usize,
}

/// How a str's bytes are held: any (a body), text (no control character), text with newlines and tabs (headers).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Text {
    Bytes,
    Line,
    Lines,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Unreadable> {
        if self.p.len() - self.at < n {
            return Err(Unreadable);
        }
        let s = &self.p[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32, Unreadable> {
        self.take(4).map(le32)
    }
    fn u16(&mut self) -> Result<u16, Unreadable> {
        self.take(2).map(le16)
    }
    fn u8(&mut self) -> Result<u8, Unreadable> {
        self.take(1).map(|b| b[0])
    }
    fn flag(&mut self) -> Result<bool, Unreadable> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Unreadable),
        }
    }
    fn bytes(&mut self, max: usize, text: Text) -> Result<&'a [u8], Unreadable> {
        let n = self.u32()? as usize;
        if n > max {
            return Err(Unreadable);
        }
        let s = self.take(n)?;
        if text != Text::Bytes {
            let lines = text == Text::Lines;
            if s.iter().any(|&c| c == 0 || c == 0x7f || (c < 0x20 && !(lines && (c == b'\n' || c == b'\t')))) {
                return Err(Unreadable);
            }
        }
        Ok(s)
    }
    /// (text the game's Rust side wrote: UTF-8; anything else is not read)
    fn string(&mut self, max: usize, text: Text) -> Result<String, Unreadable> {
        let b = self.bytes(max, text)?;
        String::from_utf8(b.to_vec()).map_err(|_| Unreadable)
    }
    fn end(&self) -> Result<(), Unreadable> {
        if self.at == self.p.len() { Ok(()) } else { Err(Unreadable) }
    }
}

/// A whole message from the game (`bnet_msg_parse`): its fields, or [`Unreadable`] when one breaks its rule or bytes are
/// left over.
pub fn parse_game_msg(t: u16, msg: &[u8]) -> Result<GameMsg, Unreadable> {
    let mut r = Reader { p: msg, at: 0 };
    let m = match t {
        ty::HELLO => GameMsg::Hello { version: r.u32()? },
        ty::GRANT => {
            let mod_num = r.u32()?;
            let any = r.flag()?;
            let lan = r.flag()?;
            let k = r.u16()? as usize;
            if k > ORIGINS_MAX {
                return Err(Unreadable);
            }
            let mut origins = Vec::with_capacity(k);
            for _ in 0..k {
                origins.push(r.string(ORIGIN_MAX, Text::Line)?);
            }
            let ki = r.u16()? as usize;
            if ki > IPC_PATTERNS_MAX {
                return Err(Unreadable);
            }
            let mut ipc = Vec::with_capacity(ki);
            for _ in 0..ki {
                ipc.push(r.string(ORIGIN_MAX, Text::Line)?);
            }
            let id = r.string(ID_MAX, Text::Line)?;
            GameMsg::Grant(Grant { mod_num, any, lan, origins, ipc, id })
        }
        ty::OPEN => {
            let mod_num = r.u32()?;
            let kind = match r.u8()? {
                0 => Kind::Fetch,
                1 => Kind::WebSocket,
                2 => Kind::Ipc,
                _ => return Err(Unreadable),
            };
            let timeout_ms = r.u32()?;
            let url = r.string(URL_MAX, Text::Line)?;
            let method = r.string(METHOD_MAX, Text::Line)?;
            let protocols = r.string(PROTOCOLS_MAX, Text::Line)?;
            let headers = r.string(HEADERS_MAX, Text::Lines)?;
            let body = r.bytes(MESSAGE_MAX, Text::Bytes)?.to_vec();
            if timeout_ms > TIMEOUT_MAX_MS
                || (kind == Kind::WebSocket && (!body.is_empty() || !method.is_empty()))
                || (kind == Kind::Ipc
                    && (!body.is_empty() || !method.is_empty() || !protocols.is_empty() || !headers.is_empty()))
            {
                return Err(Unreadable);
            }
            GameMsg::Open(Open { mod_num, kind, timeout_ms, url, method, protocols, headers, body })
        }
        ty::SEND => {
            let binary = r.flag()?;
            let data = r.bytes(MESSAGE_MAX, Text::Bytes)?.to_vec();
            if !binary && std::str::from_utf8(&data).is_err() {
                return Err(Unreadable);
            }
            GameMsg::Send { binary, data }
        }
        ty::CLOSE => {
            let code = r.u16()?;
            let reason = r.string(CLOSE_REASON_MAX, Text::Line)?;
            GameMsg::Close { code, reason }
        }
        _ => return Err(Unreadable),
    };
    r.end()?;
    Ok(m)
}

/// A whole message from the engine (the game side's reader, for tests and a Rust game side).
pub fn parse_engine_msg(t: u16, msg: &[u8]) -> Result<EngineMsg, Unreadable> {
    let mut r = Reader { p: msg, at: 0 };
    let result = |v: u32| NetResult::from_code(v as i32).ok_or(Unreadable);
    let m = match t {
        ty::HELLO_R => EngineMsg::HelloR { version: r.u32()?, available: r.flag()? },
        ty::OPENED => EngineMsg::Opened {
            result: result(r.u32()?)?,
            status: r.u16()?,
            url: r.string(URL_MAX, Text::Line)?,
            protocol: r.string(PROTOCOLS_MAX, Text::Line)?,
            headers: r.string(HEADERS_MAX, Text::Lines)?,
        },
        ty::DATA => EngineMsg::Data { binary: r.flag()?, data: r.bytes(MESSAGE_MAX, Text::Bytes)?.to_vec() },
        ty::CLOSED => {
            EngineMsg::Closed { result: result(r.u32()?)?, code: r.u16()?, reason: r.string(REASON_MAX, Text::Line)? }
        }
        _ => return Err(Unreadable),
    };
    r.end()?;
    Ok(m)
}

fn put_str(w: &mut Vec<u8>, s: &[u8]) {
    w.extend_from_slice(&(s.len() as u32).to_le_bytes());
    w.extend_from_slice(s);
}

/// A game's message's bytes (the game side's writer, for tests and a Rust game side).
pub fn encode_game_msg(m: &GameMsg) -> Vec<u8> {
    let mut w = Vec::new();
    match m {
        GameMsg::Hello { version } => w.extend_from_slice(&version.to_le_bytes()),
        GameMsg::Grant(g) => {
            w.extend_from_slice(&g.mod_num.to_le_bytes());
            w.push(u8::from(g.any));
            w.push(u8::from(g.lan));
            w.extend_from_slice(&(g.origins.len() as u16).to_le_bytes());
            for o in &g.origins {
                put_str(&mut w, o.as_bytes());
            }
            w.extend_from_slice(&(g.ipc.len() as u16).to_le_bytes());
            for o in &g.ipc {
                put_str(&mut w, o.as_bytes());
            }
            put_str(&mut w, g.id.as_bytes());
        }
        GameMsg::Open(o) => {
            w.extend_from_slice(&o.mod_num.to_le_bytes());
            w.push(o.kind as u8);
            w.extend_from_slice(&o.timeout_ms.to_le_bytes());
            put_str(&mut w, o.url.as_bytes());
            put_str(&mut w, o.method.as_bytes());
            put_str(&mut w, o.protocols.as_bytes());
            put_str(&mut w, o.headers.as_bytes());
            put_str(&mut w, &o.body);
        }
        GameMsg::Send { binary, data } => {
            w.push(u8::from(*binary));
            put_str(&mut w, data);
        }
        GameMsg::Close { code, reason } => {
            w.extend_from_slice(&code.to_le_bytes());
            put_str(&mut w, reason.as_bytes());
        }
    }
    w
}

/// An engine's message's bytes. Its texts must already be what the game's reader takes (the engine cleans them).
pub fn encode_engine_msg(m: &EngineMsg) -> Vec<u8> {
    let mut w = Vec::new();
    match m {
        EngineMsg::HelloR { version, available } => {
            w.extend_from_slice(&version.to_le_bytes());
            w.push(u8::from(*available));
        }
        EngineMsg::Opened { result, status, url, protocol, headers } => {
            w.extend_from_slice(&result.code().to_le_bytes());
            w.extend_from_slice(&status.to_le_bytes());
            put_str(&mut w, url.as_bytes());
            put_str(&mut w, protocol.as_bytes());
            put_str(&mut w, headers.as_bytes());
        }
        EngineMsg::Data { binary, data } => {
            w.push(u8::from(*binary));
            put_str(&mut w, data);
        }
        EngineMsg::Closed { result, code, reason } => {
            w.extend_from_slice(&result.code().to_le_bytes());
            w.extend_from_slice(&code.to_le_bytes());
            put_str(&mut w, reason.as_bytes());
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(t: u16, flags: u16, conn: u32, chunk: u8, data: &[u8]) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(&t.to_le_bytes());
        f.extend_from_slice(&flags.to_le_bytes());
        f.extend_from_slice(&((CHUNK_HEAD + data.len()) as u32).to_le_bytes());
        f.extend_from_slice(&conn.to_le_bytes());
        f.push(chunk);
        f.extend_from_slice(data);
        f
    }

    #[test]
    fn frames_are_checked_as_the_c_reader_checks_them() {
        let ok = frame(ty::OPEN, 0, 7, 3, b"x");
        assert_eq!(parse_frame(&ok, false).unwrap().conn, 7);
        assert_eq!(parse_frame(&ok[..7], false), Err(FrameError::Short));
        assert_eq!(parse_frame(&ok, true), Err(FrameError::Type));
        assert_eq!(parse_frame(&frame(ty::OPEN, 1, 7, 3, b""), false), Err(FrameError::Flags));
        assert_eq!(parse_frame(&frame(ty::OPEN, 0, 7, 4, b""), false), Err(FrameError::Flags));
        assert_eq!(parse_frame(&frame(ty::OPEN, 0, 0, 3, b""), false), Err(FrameError::Conn));
        assert_eq!(parse_frame(&frame(ty::GRANT, 0, 1, 3, b""), false), Err(FrameError::Conn));
        assert_eq!(parse_frame(&frame(99, 0, 1, 3, b""), false), Err(FrameError::Type));
        let mut long = ok.clone();
        long.push(0);
        assert_eq!(parse_frame(&long, false), Err(FrameError::Length));
        let mut big = frame(ty::SEND, 0, 1, 3, &[]);
        big[4..8].copy_from_slice(&((PAYLOAD_MAX + 1) as u32).to_le_bytes());
        assert_eq!(parse_frame(&big, false), Err(FrameError::Oversize));
        let mut short_payload = vec![0u8; 8];
        short_payload[0] = 4;
        short_payload[4] = 2;
        short_payload.extend_from_slice(&[1, 0]);
        assert_eq!(parse_frame(&short_payload, false), Err(FrameError::Short));
    }

    #[test]
    fn a_message_goes_whole_through_many_frames_and_order_is_kept() {
        let body: Vec<u8> = (0..40_000u32).map(|i| i as u8).collect();
        let m = GameMsg::Send { binary: true, data: body };
        let bytes = encode_game_msg(&m);
        let frames = message_frames(ty::SEND, 9, &bytes);
        assert_eq!(frames.len(), 3);
        let mut a = Assembler::new();
        let mut got = None;
        for f in &frames {
            got = a.feed(&parse_frame(f, false).unwrap()).unwrap();
        }
        let (t, conn, msg) = got.unwrap();
        assert_eq!((t, conn), (ty::SEND, 9));
        assert_eq!(parse_game_msg(t, &msg).unwrap(), m);

        let mut a = Assembler::new();
        assert_eq!(a.feed(&parse_frame(&frames[1], false).unwrap()), Err(FrameError::Order));
        let mut a = Assembler::new();
        a.feed(&parse_frame(&frames[0], false).unwrap()).unwrap();
        assert_eq!(a.feed(&parse_frame(&frames[0], false).unwrap()), Err(FrameError::Order));
        let other = frame(ty::CLOSE, 0, 9, 0, b"");
        assert_eq!(a.feed(&parse_frame(&other, false).unwrap()), Err(FrameError::Order));
    }

    #[test]
    fn messages_in_progress_are_capped() {
        let mut a = Assembler::new();
        for c in 1..=ASMS_MAX as u32 {
            assert_eq!(a.feed(&parse_frame(&frame(ty::SEND, 0, c, 1, b"x"), false).unwrap()), Ok(None));
        }
        assert_eq!(a.feed(&parse_frame(&frame(ty::SEND, 0, 999, 1, b"x"), false).unwrap()), Err(FrameError::TooMany));
        // (one message past its type's size)
        let mut a = Assembler::new();
        let piece = vec![0u8; CHUNK_MAX];
        a.feed(&parse_frame(&frame(ty::CLOSE, 0, 1, 1, &[]), false).unwrap()).unwrap();
        assert_eq!(a.feed(&parse_frame(&frame(ty::CLOSE, 0, 1, 0, &piece), false).unwrap()), Err(FrameError::Oversize));
    }

    #[test]
    fn fields_past_their_limits_are_unreadable() {
        let open = |kind: Kind, method: &str, body: &[u8], timeout_ms: u32| {
            encode_game_msg(&GameMsg::Open(Open {
                mod_num: 1,
                kind,
                timeout_ms,
                url: "https://a.example".into(),
                method: method.into(),
                protocols: String::new(),
                headers: String::new(),
                body: body.to_vec(),
            }))
        };
        assert!(parse_game_msg(ty::OPEN, &open(Kind::Fetch, "GET", b"", 1000)).is_ok());
        assert!(parse_game_msg(ty::OPEN, &open(Kind::Fetch, "GET", b"", TIMEOUT_MAX_MS + 1)).is_err());
        assert!(parse_game_msg(ty::OPEN, &open(Kind::WebSocket, "GET", b"", 0)).is_err());
        assert!(parse_game_msg(ty::OPEN, &open(Kind::Ipc, "", b"x", 0)).is_err());
        let mut extra = open(Kind::Fetch, "", b"", 0);
        extra.push(0);
        assert!(parse_game_msg(ty::OPEN, &extra).is_err());
        let mut bad_kind = open(Kind::Fetch, "", b"", 0);
        bad_kind[4] = 3;
        assert!(parse_game_msg(ty::OPEN, &bad_kind).is_err());
        assert!(
            parse_game_msg(ty::SEND, &encode_game_msg(&GameMsg::Send { binary: false, data: vec![0xff] })).is_err()
        );
        let ctl = GameMsg::Close { code: 1000, reason: "a\u{1}".into() };
        assert!(parse_game_msg(ty::CLOSE, &encode_game_msg(&ctl)).is_err());
        let long = GameMsg::Close { code: 1000, reason: "x".repeat(CLOSE_REASON_MAX + 1) };
        assert!(parse_game_msg(ty::CLOSE, &encode_game_msg(&long)).is_err());
        let mut g = Grant { mod_num: 1, origins: vec!["https://a".into(); ORIGINS_MAX + 1], ..Grant::default() };
        assert!(parse_game_msg(ty::GRANT, &encode_game_msg(&GameMsg::Grant(g.clone()))).is_err());
        g.origins.truncate(ORIGINS_MAX);
        assert!(parse_game_msg(ty::GRANT, &encode_game_msg(&GameMsg::Grant(g))).is_ok());
        // (a flag that is not 0 or 1)
        let mut grant = encode_game_msg(&GameMsg::Grant(Grant::default()));
        grant[4] = 2;
        assert!(parse_game_msg(ty::GRANT, &grant).is_err());
    }

    #[test]
    fn engine_messages_round_trip_and_serde_names_hold() {
        for m in [
            EngineMsg::HelloR { version: VERSION, available: true },
            EngineMsg::Opened {
                result: NetResult::Ok,
                status: 200,
                url: "https://a".into(),
                protocol: String::new(),
                headers: "a: b\n".into(),
            },
            EngineMsg::Data { binary: true, data: vec![1, 2] },
            EngineMsg::Closed { result: NetResult::Limit, code: 1009, reason: "x".into() },
        ] {
            assert_eq!(parse_engine_msg(m.type_code(), &encode_engine_msg(&m)).unwrap(), m);
        }
        let j =
            serde_json::to_string(&EngineMsg::Closed { result: NetResult::Address, code: 0, reason: String::new() })
                .unwrap();
        assert_eq!(j, r#"{"op":"closed","result":"address","code":0,"reason":""}"#);
        let g: GameMsg = serde_json::from_str(
            r#"{"op":"grant","mod":3,"any":false,"lan":false,"origins":["https://a"],"ipc":[],"id":"o/n"}"#,
        )
        .unwrap();
        assert!(matches!(g, GameMsg::Grant(Grant { mod_num: 3, .. })));
    }
}
