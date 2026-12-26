# net-broker

Mods' network engine, run in the builder (the game's broker): `claysong/net`'s HTTPS fetches and WebSockets and
`claysong/ipc`'s local endpoints, with each mod's grant, the address rule, redirects checked hop by hop and the limits
per mod and for the whole engine (docs/dev/reference/net-engine.md). It owns the engine's messages and their framing,
the policy and the connections' threads; TLS is rustls with the system's certificates.

## Main parts

- `engine`: `Engine` (`handle` takes a `GameMsg`, answers through a `Sink`), `FrameConnection` (the same over the game's raw
  frames), `Config`, `GrantBounds` (a grant held to the mod's manifest), `Resolve` and `SystemResolver`.
- `wire`: `GameMsg`, `EngineMsg`, `Grant`, `Open`, `Kind`, `NetResult` and their bytes.
- `policy`: origins, the address rule, methods, headers, rates and redirects.
- `ipc`: the endpoint patterns of `claysong/ipc` and where an endpoint is on this system.
- `fetch.rs`, `ws.rs`, `ipc_conn.rs`, `net.rs`, `sock.rs`: one connection's thread each kind, TLS and sockets.
- `lib.rs`: the limits (`CONNECTIONS`, `MESSAGE_MAX`, `RATE`, `REDIRECTS`, ...).

## Used by / uses

Used by `build-driver` (`src/net.rs`, `src/channel.rs`: the broker's network side of the game's channel). Uses no
other crate of ours.

## Tests

```
cargo test -p net-broker
```

Unit tests check the policy and the wire; `tests/engine.rs` runs the engine against local TLS servers (certificates in
`tests/certs`): grants, the address rule, redirects, limits and local endpoints.
