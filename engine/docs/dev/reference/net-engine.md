# Mods' network engine

How script mods reach the network (the Modding API spec, sections 9.4 and 12.7). For contributors; mod authors want
[the `claysong/net` guide](../../modding/net.md). The code is `host/net_engine.c` (the engine and the game's URL to it),
`host/net_engine.h` (what the game calls) and `host/net_frame.h` (the messages, plain C); the game's side of
`claysong/net` (the mods' grants, limits and promises) is the game side's `services::net`
(`game/crates/api/src/services/net.rs`), which reaches the engine through `host/net_connection.c` (`game_host.h`'s
`hos_net_*`). The builder's engine is its Rust port, `builder/crates/net-broker`, served by `build_driver::net`; `tests/test_net_engine.py` checks the C engine's address rule. The same engine and connection carry `claysong/ipc`'s local connections (a Unix socket, a Windows named
pipe: [Local endpoints](#local-endpoints-claysongipc) below; authors read [the `claysong/ipc` guide](../../modding/ipc.md)).

## What runs where

The engine is the only code that opens a socket for a mod. It reads the game's messages on one thread, keeps each mod's
grant, and runs each connection on a thread of its own, which does the connection's I/O and sends its events back.

| Where | When | How the game reaches it |
|---|---|---|
| The builder (`builder/crates/net-broker`, served by `build_driver::net` on a thread of its own) | Whenever the sandbox sets out to confine the game (every run unless `HOS_SANDBOX=0`), both systems | Linux a `SOCK_SEQPACKET` socket pair, its end beside the reply; Windows a message-mode pipe pair, its end duplicated into the game: the game channel's `net_channel` op (`game_builder_net_channel`; `bnet_connection_from_fd`, `bnet_connection_from_handle`) |
| A thread of the game process (`bnet_connection_open`'s in-process engine) | Whenever the sandbox does not set out to confine the game (`HOS_SANDBOX=0`) | Two in-memory queues of frames |

Both carry the same frames and run the same engine, with the same checks. The engine starts only when a connection is opened
(`host/net_connection.c` opens it at a mod's first grant or open), so a game with no network mod starts no thread, and a
builder with no network mod starts no engine. In-process, `bnet_available()` only loads libcurl and looks its functions
up; libcurl's protocols are checked and libcurl initialised (and with it its TLS library) at the first fetch or
WebSocket. The in-process connection opens without libcurl too: local connections need none, and a fetch or a WebSocket is then
refused `unavailable` at its open.

The Discord status (`system/discord`, a system mod on in every game until the player switches it off) looks for Discord
through `claysong/ipc`, so with it on the engine starts in every game: in-process when the game is not confined. Its
local connections never initialise libcurl.

**The builder's channel.** The sandbox's start (`host/sandbox_linux.c`; on Windows `hos_sandbox_start`) calls
`bnet_use_builder(game_builder_net_running, game_builder_net_channel)` first thing: from then on every connection is the
builder's. `bnet_connection_open` asks it for a net channel (the game channel's `net_channel` op, through
`game_builder_net_channel`), and returns a connection over it, or NULL when the builder serves none, which the game side reports
as `unavailable`. A run the sandbox set out to confine never falls back to the in-process engine: confined, it could not
connect, and the network would be the game's own again. `bnet_available()` is then whether the builder serves the game;
the builder's engine answers in its `HELLO_R`, and an open is refused with `unavailable` when it has none.

The builder serves one net channel at a time (`busy` while one is served): it makes the pair, hands one end to the
game and runs `net_broker::FrameConnection` on the other, on a thread of its own, until the game closes it; then the next may
be asked for. The sandbox's rules are not touched: the
confined game makes no socket but `AF_UNIX`, and the net channel is a socket pair it was handed. The builder is not
confined, and the engine's checks (grants, origins, the address rule and its pinning, redirects, limits) are what bound a
mod there, as in-process, with one more: each grant is held to the mod's own manifest, which the builder reads itself
([grants in the builder](#grants-in-the-builder)).

**Neither end blocks the other for long.** The game's end never waits: a frame the socket cannot take now is kept, in
order, and sent at the next call (every `bnet_poll` sends what waits first), up to 16 MiB; past that the connection is dead and
the game opens another later. The builder's end waits at most 10 s for a game that does not read (`SO_SNDTIMEO`), then
ends the channel. Either way a frame that could not go ends the connection rather than leave the two sides out of step.

**The connection's life.** `bnet_connection_close` returns at once: it marks the connection closed and lets go of it. The engine sees that
at its next look, closes every connection, waits for their threads on its own thread, and frees itself; nothing waits on
the game's thread, even for a connection stuck in a TLS handshake. A connection can be opened again after one was closed or
died. `bnet_poll` says -1 once the connection is dead (the engine gone, or a frame that broke the framing), and every call after
it says -1 too: close that connection and open another. At the process's exit, after the last close, `bnet_shutdown()` tells
every engine still running to stop and waits at most 2 s for their threads (it never cleans libcurl up, since a thread
may still hold it); the host calls it once.

## The messages

A frame is framed like the builder's other connections' (`build_core::frame`): an 8-byte header (`u16` type, `u16` flags that must be 0, `u32` payload length,
little-endian), then at most 16 KiB of payload. The payload starts with `u32 conn` (the connection the message is about;
0 for the connection's own messages) and `u8 chunk` (`FIRST` = 1 on a message's first frame, `LAST` = 2 on its last), then the
next piece of the message. A message of up to 1 MiB (a WebSocket message, a body) travels as many frames; one connection
has one message in progress at a time.

The net channel is a channel of its own, so its types have a space of their own, and either side may send at any time.
`str` is a `u32` length and that many bytes.

| Type | From | conn | Fields |
|---|---|---|---|
| 1 `HELLO` | game | 0 | `u32` version (2) |
| 2 `GRANT` | game | 0 | `u32` mod, `u8` any (`net:*`), `u8` lan (`net.lan`), `u16` n, n × `str` origin (at most 64, 300 bytes each), `u16` nipc, nipc × `str` local endpoint pattern (at most 32), `str` id (the mod's, at most 256 bytes). Replaces what the mod had; nothing granted means its connections close. The builder holds it to the id's own manifest ([below](#grants-in-the-builder)) |
| 3 `OPEN` | game | the new connection | `u32` mod, `u8` kind (0 fetch, 1 WebSocket, 2 local endpoint), `u32` timeout in ms (at most 120 s), `str` url (a local connection's endpoint), `str` method (fetch only), `str` protocols (WebSocket), `str` headers (`name: value\n` lines, at most 16 KiB), `str` body (fetch only, at most 1 MiB); a local connection's are all empty |
| 4 `SEND` | game | a WebSocket or a local connection | `u8` binary, `str` data (at most 1 MiB; text must be UTF-8; a local connection's always binary, at most 64 KiB) |
| 5 `CLOSE` | game | a connection | `u16` code, `str` reason (at most 123 bytes) |
| 17 `HELLO_R` | engine | 0 | `u32` version, `u8` available (the engine has TLS here) |
| 18 `OPENED` | engine | the connection | `i32` result, `u16` status (a fetch's HTTP status), `str` url (after redirects), `str` protocol (WebSocket), `str` headers (a fetch's response, names in lower case, at most 16 KiB) |
| 19 `DATA` | engine | the connection | `u8` binary, `str` data: a WebSocket message, a fetch's whole body once, or the bytes a local connection read (binary, at most 64 KiB: a stream, no message bounds) |
| 20 `CLOSED` | engine | the connection | `i32` result, `u16` code (a WebSocket's close code, 1006 when it was not closed cleanly), `str` reason (the close reason, or what failed) |

Every `OPEN` is answered by exactly one `OPENED` and then exactly one `CLOSED`, whether it was refused, failed or
worked. A fetch that works sends `OPENED`, one `DATA` with the body, then `CLOSED` with result 0.

Results are `BNET_E_*` in `host/net_engine.h`, and `NetError`'s `reason` in the script: `refused`, `address`, `redirect`,
`failed`, `timeout`, `limit`, `unavailable`.

**Strict reading.** A frame that is short, too long, of the other side's type or an unknown one, with flags set, with
conn 0 where a connection is named (or the other way round), out of order (a piece with no `FIRST`, a second `FIRST`, a
frame of another type mid-message) or past its message type's size ends the connection: the side that reads it answers nothing
more and closes the channel, as the builder does on its other connections. So does a connection message (`HELLO`, `GRANT`,
`HELLO_R`) whose fields break their limits.

**One connection's bad message fails that connection, not the connection.** A connection's message whose fields break their
limits or leave bytes over ends only that connection: the engine closes it (a WebSocket with 1002) or refuses the open;
the game's side gives a `CLOSED` with `failed` for it, tells the engine to close it, and drops whatever else comes for it
until the engine's own `CLOSED`. An `OPEN` for a connection number still in use fails that connection.

**What each side sends, the other reads.** The engine cleans every text it sends to what the game's reader takes: header
names that are not tokens are dropped, and in header values, the protocol, the URL and a close reason each control
character and DEL becomes a space (`bnet_clean`, `bnet_header_keep`). The game's side does the same for a close reason
(`bnet_close`) and origins, and refuses to send an open whose URL, method, protocols or headers hold a control
character.

## The rules the engine keeps

The engine checks these itself, whatever the game asked: a game whose script runtime was taken over can ask anything,
and is refused the same way.

- **Origins.** A URL is `wss://` or `https://`, a host of letters, digits, `-` and `.` (an IDN in punycode) or a
  bracketed IPv6 literal, an optional port, no userinfo, and no space, control character, backslash or byte outside
  ASCII anywhere. Its origin is the scheme and host in lower case with the port, and port 443 dropped. A WebSocket goes
  to a `wss:` URL and a fetch to an `https:` one. The origin must be one the mod was granted, exactly (no subdomains),
  or the mod holds `net:*`.
- **Addresses.** The host is resolved once per connection. If any of its addresses is one only `net.lan` reaches
  (loopback, private, the shared address space 100.64/10, local-scope, unspecified, multicast and reserved, IPv6 unique
  local, local-scope and site-local, and an IPv4 address inside IPv6 by the IPv4 rule), the connection is refused with
  `address` unless the mod holds `net.lan`. The ranges also hold 198.18/15, 64:ff9b:1::/48 (a network's own NAT64) and
  the IPv4-translated ::ffff:0:a.b.c.d. A home network on global IPv6 addresses cannot be told from the internet: the rule
  does not cover it. On Linux the connection then goes to the address that was checked (pinned with
  `CURLOPT_RESOLVE`, `bnet_resolve_entry`), so a second lookup cannot answer differently. On Windows WinHTTP resolves the
  host itself, so the engine checks the address WinHTTP connected to, in its `CONNECTED_TO_SERVER` status callback, and
  closes the request there, before the TLS handshake and before anything is sent, when it is one the rule refuses
  (`bnet_peer_refused`).
- **Redirects.** A fetch follows at most 5, by hand: each new URL is joined to the last and checked against the grant as
  it is then (`bnet_redirect_step`; a refused one ends the fetch with `redirect`), and every hop, the first included,
  goes through the same check of the grant, the lookup and the address rule (`bnet_hop_check`). 301 and 302 (for anything but HEAD) and
  303 become a GET with no body; 307 and 308 keep the method and the body.
- **Requests.** The method is GET, HEAD, POST, PUT, PATCH or DELETE, and a GET or HEAD has no body. A mod's headers
  are `name: value` with a token name and no control character, and none of the network's own: `host`,
  `content-length`, `transfer-encoding`, `connection`, `upgrade`, `te`, `trailer`, `expect`, `keep-alive`, `proxy-*`,
  `sec-websocket-*`. No cookies are kept.
- **No proxy.** Neither engine uses a proxy, from the environment or the system's settings: a proxy would resolve the
  host itself, past the address rule. A player behind a proxy that is the only way out has no mods' network.
- **Limits, per mod** (`host/net_engine.h`): 8 connections (sockets and fetches in flight together; the ninth is
  refused with `limit`), 1 MiB a message or body (a larger one received closes the WebSocket with 1009, or ends the
  fetch, with `limit`), 1 MiB a second each way. Receiving is paced: past the second's budget the engine stops reading
  the mod's sockets until the next second. Sending is refused by the game's side first (`LimitError`); the engine also
  counts, and closes a WebSocket with `limit` past twice the rate in its own second (`bnet_send_allowed`), or past 4 MiB
  of messages waiting.
- **Grants change.** A `GRANT` replaces what the mod had, and every connection of the mod the new grant does not cover
  is closed with `refused` (a WebSocket with 1008), whatever it is doing.
- **Close frames.** The engine sends a WebSocket's messages whole, on the connection's own thread, and its close frame
  only between them; a message that could be sent only in part ends the connection with no close frame.
- **Text.** A WebSocket text message is UTF-8 both ways; one from the server that is not is closed with 1007.

## Grants in the builder

The game sends the grants, and a confined game taken over could send any. So the builder's engine (never the in-process
one, whose game is not confined) holds each `GRANT` to what the mod's own manifest (`mod.toml`) declares,
which the builder reads itself (`build_driver::net` `Bounds`, `net_broker`'s bound): the mods the game's next start
loads, as the game's own loader decides it (`modtool::loading_mods`: installed in the profile's `mods/` or the mod store,
or a `CLAYSONG_DEV_MODS` folder; switched on in `profile.json`; not held, its code accepted in `trust.json`), read once a
run and again after each `mods_changed`, and for a `system/<name>` id the manifest the build embeds in the program
(`api::system_manifests`, as the loader reads system mods). A disabled or held mod bounds nothing, and an id two copies
claim is refused (never the two added together). What the copy the loader chose requires is the most the grant may hold: `net:*`, `net.lan`, its `net:<origin>`s, and, for a system mod
(`system/<name>`) that requires the permission `ipc`, its `"ipc"` patterns. Required means in `permissions`, or a `"net"`
origin that `optionalPermissions` does not list: the player is asked those when the mod is switched on. An optional one
is not in the bound: the player is asked it only when the mod asks, the yes is the profile's `profile.json`'s, and a game taken over
could claim a yes no player saw. So in a confined game a mod's optional network permission is refused by the builder,
granted or not; it works in a game that is not confined. A grant wider than that, or for an id no manifest has, grants
nothing: the builder says so in its log, the mod's connections
close, and each open is refused with `refused` and the reason ("the builder refused the mod's grant: net:* is not among
its mod.toml's required permissions"). The mods are read once a run and kept until a `mods_changed` event (sent only
when the game asked for `mods_watch`) or the builder's own `set_mods`: a mod installed while the game runs is read at
its first grant after that; a grant that takes everything back reads nothing. Whether the mod is on is the builder's
own copy of `profile.json` (taken at the start, changed only by its `set_mods`), and which of the required network
permissions the player said yes to is `trust.json`'s `"net"` of the entry bound to the copy the builder reads itself
(its `"from"`, [the trust file](sandbox.md#the-trust-file)), written by the builder alone after its own window (a
grant for a loaded mod not confirmed yet has the builder ask; a `CLAYSONG_DEV_MODS` mod is confirmed by the
developer's environment). So a game taken over can still use what an installed, switched-on and confirmed mod
requires (and the shipped `system/discord`'s Discord sockets, over which it can speak Discord's RPC with its own text),
never more.

## Local endpoints (`claysong/ipc`)

The kind 2 (`BNET_IPC`) is a local connection: a Unix socket (`unix:`) or a Windows named pipe (`pipe:`), the endpoint
in `OPEN`'s url as the mod wrote it (`unix:$XDG_RUNTIME_DIR/app-ipc-0`; the grammar and the match are
`host/ipc_endpoint.h`, shared with the manifest reader and the game's side). It needs no TLS library, so it works where
the network does not. The engine checks again, whoever asks:

- **The grammar, and the grant.** The endpoint is one, and one of the patterns the mod's `GRANT` carries (its manifest's
  `"ipc"`; the game side sends them).
- **The build's own list.** The endpoint is also one that a system mod this build ships declares
  (`game/game.h` `game_system_ipc`, the build's table of the system mods' `"ipc"` lists,
  `game/crates/longshot-game/src/net.rs`: `bnet_ipc_allowed`). This is the check a game taken over cannot pass: confined, it could otherwise grant itself any
  socket of the player's and have the builder open it. The builder also holds the patterns to the system mod's own
  `mod.toml` ([grants in the builder](#grants-in-the-builder)), so a player's mod is never granted one. Offering `ipc` to a
  player's mod later needs this list widened from what the builder reads itself (not the game's word).
- **Limits** (`host/net_engine.h`, per mod): 4 local connections at once (`limit`), 40 connect attempts in 10 s (each
  `OPEN` counted, refused or not: `limit`), 64 KiB a send and 256 KiB a second each way (receiving paced; past twice the
  rate in its own second, or past 4 MiB waiting, the connection closes with `limit`).
- **Where it is** (`bnet_ipc_resolve`, in the engine's environment: the builder's when confined): `$XDG_RUNTIME_DIR`,
  `$TMPDIR` and `$HOME` put in (unset, empty or not absolute: `unavailable`), a path past a socket's 108 bytes `failed`;
  `unix:` on Windows and `pipe:` elsewhere `unavailable`; `pipe:<name>` is `\\.\pipe\<name>`, opened with
  `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION` (a program that made a pipe of that name cannot act as the game).
- **Whose it is** (Unix): once connected, the socket's peer user (`SO_PEERCRED` on Linux, `getpeereid` elsewhere) must
  be the engine's own or root (a system service), else `refused`: a socket another user put where the mod looks is
  never talked to.

Each connection has one thread. On Linux: a non-blocking `AF_UNIX` stream socket, its connect tried again every 50 ms
while the listener's queue is full, within the open's timeout (2 s when none); then the queued sends are written (sends
before it connected are kept, in order), and the socket polled every 100 ms. On Windows: `CreateFileW` (waiting on a busy
pipe within the timeout), overlapped, then `PeekNamedPipe` and `ReadFile`, each read and write waited for in 100 ms
slices (a close, a revoke or a stop cancels one that waits on a peer that stopped reading), waiting on the engine's condition (a send wakes it) up to
50 ms when there is nothing to read. `OPENED` with `ok` once connected (`failed` when nothing listens there); `CLOSED` with
`ok` when the other end ended it or the game closed it, `failed` when it broke, `refused` when a new grant no longer
covers it, `limit` past a limit.

## Linux: libcurl

The engine loads the system's libcurl at run time (`dlopen("libcurl.so.4")`, then `libcurl-gnutls.so.4`), so the game
has no build-time dependency and no TLS library of its own. It declares the handful of functions and option numbers it
uses itself, checked against curl's headers. `bnet_available()` is true when libcurl loads, has every function, and lists
both `https` and `wss` among its protocols (WebSockets came in 7.86 and were experimental until 8.11; a libcurl built
without them makes the network unavailable rather than half there). A fetch is one `curl_easy_perform` a hop; a
WebSocket uses `CURLOPT_CONNECT_ONLY = 2`, then polls its socket and calls `curl_ws_recv` and `curl_ws_send`, joining a
message's fragments. libcurl answers pings itself. libcurl reads no `.curlrc`; the engine sets no cookie file, no
proxy, `CURLOPT_PROTOCOLS_STR` to the one protocol, and no signals.

## Windows: WinHTTP

WinHTTP (already on the game's connection) makes both: a fetch with redirects and cookies switched off, a WebSocket with
`WINHTTP_OPTION_UPGRADE_TO_WEB_SOCKET` and the `WinHttpWebSocket*` functions, which the engine looks up at run time so the
game still starts where they are missing. A WebSocket has two threads, since WinHTTP's receive waits: one receives, the
other sends and closes. Once upgraded, a WebSocket's receive has no timeout (an idle socket stays open; WinHTTP's
keepalive pings it). `getaddrinfo` (ws2_32, on the Windows connection for this) checks the host's addresses before WinHTTP
connects, and the status callback checks the one it connected to.

## The builder's engine (Rust)

The same engine, rewritten in Rust for the builder, the trusted parent that serves the confined game:
[`builder/crates/net-broker`](../../../builder/crates/net-broker), wired in by `build_driver::net` (its grants' bounds
from the mods the game's loader would load, `modtool::loading_mods`, and the system mods' manifests the build embeds,
`api::system_manifests`). `host/net_engine.c` remains the in-process engine of a game the sandbox does not confine. It keeps the
messages byte for byte (`wire.rs`, a port of `host/net_frame.h`, with the same limits and strict reading), the op
names, the results and their reasons, and every rule above: origins (`policy.rs`), the address rule with its ranges,
pinning and no proxy, redirects by hand, requests' headers and methods, the limits per mod and the engine's caps (256
grants, 64 connections), grants changed and taken back, grants held to the manifest (`GrantBounds`, which the builder
implements from the profile and the game folder it knows), and local endpoints (`ipc.rs`, a port of
`host/ipc_endpoint.h`, and `ipc_conn.rs`).

- **One TLS stack.** rustls with ring and the system's trusted certificates (`rustls-native-certs`) on both systems, in
  place of libcurl and WinHTTP; WebSockets are tungstenite's protocol over the engine's own TLS stream; a fetch is
  HTTP/1.1 written and read by the engine itself (httparse for the head; `Content-Length`, chunked, or to the close).
  `HELLO_R` says available; an open is refused `unavailable` when the system has no trusted certificate.
- **Pinned the same way everywhere.** The engine connects a socket itself to the address it checked, on Windows too (no
  `CONNECTED_TO_SERVER` check after the fact). A host that is an address is that address, checked and connected to as
  it is (the C on Linux refused it as "out of memory"). A stop shuts the socket down while it connects or shakes hands.
- **The API** is the messages, not the transport: `Engine::handle(conn, GameMsg)`, its answers through a `Sink` from the
  connections' threads; `FrameConnection` takes and gives the raw frames. `GameMsg` and `EngineMsg` also derive serde, with
  `op` tags (`hello`, `grant`, `open`, `send`, `close`; `hello_r`, `opened`, `data`, `closed`).
- **Tests** (`cargo test -p net-broker`) run against servers on 127.0.0.1 with a test CA of their own (`tests/certs`)
  and a resolver of their own: nothing reaches the internet.

## Not verified here

Nothing in this engine has run against a server yet: the checks are game-free and reach no network (the stuck-handshake
check talks to a listener on 127.0.0.1 that never answers; the broker's case runs the engine in a child process over a
real socket pair, with opens it refuses). What only a run would confirm: libcurl's
WebSocket calls across its versions (`curl_ws_send` on `CURLE_AGAIN`, `CURLWS_CONT` and `bytesleft` at a message's end,
and whether `CURLOPT_TIMEOUT_MS` bounds only the handshake in `CONNECT_ONLY` mode); whether loading libcurl (its
constructors) already initialises its TLS library; WinHTTP's WebSocket upgrade and close, closing a request from inside
its `CONNECTED_TO_SERVER` callback, and an infinite receive timeout on a WebSocket handle; and the receive pacing under a
fast server. The local connections ran against a fake Unix-socket peer in-process and through a broker child, and on
Linux in the game, where `system/discord` set the Discord status (on the mod API branch, before the game side moved to
Rust); the Windows pipe code is only compiled (llvm-mingw),
never run.
