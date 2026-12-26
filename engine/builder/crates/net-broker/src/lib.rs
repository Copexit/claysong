//! Mods' network engine, in the builder (the game's trusted broker): `claysong/net`'s HTTPS fetches and WebSockets and
//! `claysong/ipc`'s local endpoints, made for script mods with the rules `host/net_engine.c` keeps, rewritten in Rust
//! (docs/dev/reference/net-engine.md).
//!
//! The engine holds each mod's grant and checks everything itself, whatever the game asked: origins (exact, `wss:` and
//! `https:` only), the address rule (an address on this PC or the player's own network only with `net.lan`, every
//! address the host has checked, and the connection pinned to the checked one: no second lookup, no proxy), redirects
//! (by hand, each hop checked again), requests' methods and headers, and the limits, per mod and for the whole engine.
//! In the broker each grant is also held to what the mod's own manifest declares ([`GrantBounds`]).
//!
//! The API is the messages, independent of the transport:
//! - [`Engine::handle`] takes one of the game's messages ([`wire::GameMsg`]) and the engine answers with
//!   [`wire::EngineMsg`]s through the [`Sink`] it was made with, from its connections' threads;
//! - [`FrameConnection`] does the same over the game's raw frames (`host/net_frame.h`'s framing, byte for byte), for a
//!   channel that carries them as they always were.
//!
//! Each connection runs on a thread of its own; nothing here blocks the caller's thread on the network.

pub mod engine;
mod fetch;
pub mod ipc;
mod ipc_conn;
mod net;
pub mod policy;
mod sock;
pub mod wire;
mod ws;

pub use engine::{
    Bound, Clipped, Config, Engine, Env, FrameConnection, GrantBounds, PutFrame, Resolve, Sink, SystemResolver,
};
pub use wire::{EngineMsg, GameMsg, Grant, Kind, NetResult, Open};

/// Open sockets and requests in flight of one mod, together.
pub const CONNECTIONS: usize = 8;
/// Bytes of one WebSocket message, a request's body or a response's body.
pub const MESSAGE_MAX: usize = 1 << 20;
/// Bytes a second, each way, of one mod.
pub const RATE: u64 = 1 << 20;
/// Redirects a fetch follows at most, each checked against the grant again.
pub const REDIRECTS: u32 = 5;
/// Bytes of a URL.
pub const URL_MAX: usize = 2048;
/// Bytes of a request's or a response's headers, as `name: value\n` lines.
pub const HEADERS_MAX: usize = 16 << 10;
/// Origins one mod may be granted.
pub const ORIGINS_MAX: usize = 64;
/// The longest timeout an open may ask.
pub const TIMEOUT_MAX_MS: u32 = 120_000;
/// The engine closes a WebSocket past [`RATE`] times this in its own second (the game refuses past [`RATE`] first).
pub const SEND_SLACK: u64 = 2;
/// A fetch's or a WebSocket handshake's timeout when the open gives none.
pub const TIMEOUT_DEFAULT_MS: u32 = 30_000;

/// Local connections (`claysong/ipc`) of one mod open at once, beside the network's.
pub const IPC_CONNECTIONS: usize = 4;
/// Grants the whole engine keeps, whatever mod numbers the game sends.
pub const GRANTS_MAX: usize = 256;
/// Connections (each a thread) the whole engine has open, whatever mod numbers the game sends.
pub const ENGINE_CONNECTIONS: usize = 64;
/// Bytes of one local connection's send, and of one DATA the engine reads from it.
pub const IPC_MESSAGE_MAX: usize = 65536;
/// Bytes a second, each way, of one mod's local connections.
pub const IPC_RATE: u64 = 262_144;
/// Connect attempts of one mod's local connections ...
pub const IPC_CONNECTS: usize = 40;
/// ... in this many ms.
pub const IPC_CONNECTS_WINDOW_MS: u64 = 10_000;
/// Patterns one mod may be granted (its manifest's `"ipc"`).
pub const IPC_PATTERNS_MAX: usize = 32;
/// How long a local connect waits when the open gives no timeout.
pub const IPC_TIMEOUT_MS: u32 = 2000;
