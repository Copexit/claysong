# Local IPC

A script mod can talk to another program on the player's PC over a local endpoint its manifest declares: a Unix socket,
or a Windows named pipe. The module is `claysong/ipc`. Claysong's own Discord status is built on it
([system-mods.md](system-mods.md#the-discord-status)): the protocol, the reconnects and the rate are the mod's, and the
engine only opens the endpoint and moves bytes. The engine behind it is the network's, described for contributors in
[net-engine.md](../dev/reference/net-engine.md). The design is the
[Modding API Spec](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Spec), section 9.4.1.

**For Claysong's own system mods only, for now.** The permission `ipc` is system-only: a player's mod that names it, or
`"ipc"`, is refused by the manifest reader. It may be offered to players' mods later, in the unsafe tier
([unsafe.md](unsafe.md)), since a local socket can be a door to anything on the PC.

## Declaring the endpoints

```toml
id = "system/example"
permissions = ["ipc"]
ipc = ["unix:$XDG_RUNTIME_DIR/app-ipc-{0-9}", "unix:/tmp/app-ipc-{0-9}", "pipe:app-ipc-{0-9}"]
```

- `ipc` lists 1 to 32 patterns, each at most 200 bytes. `unix:` and a path, or `pipe:` and a pipe's name (the part after
  `\\.\pipe\`).
- A path is absolute, or starts with one of the variables `$XDG_RUNTIME_DIR`, `$TMPDIR` and `$HOME`, then `/`. Its parts
  are letters, digits, `.`, `_` and `-`; no part is empty, `.` or `..`. A pipe's name is the same letters, with no `/`.
- `{a-b}` is a range of whole numbers, 0 to 65535 with a <= b, written without leading zeros: `{0-9}`. At most 4 a
  pattern.
- `"ipc"` needs the permission `ipc` in `permissions`, and the permission needs `"ipc"`.

## Connecting

```ts
import ipc from "claysong/ipc";

const c = ipc.connect("unix:$XDG_RUNTIME_DIR/app-ipc-0");   // a Connection, at once
c.data.on((bytes) => { /* a Uint8Array, as the bytes came */ });
c.closed.on((e) => { /* once: e.reason, e.error (null: the other end closed it) */ });
c.send(Uint8Array.of(0x68, 0x69));                          // queued, in order: true (false once it has closed)
c.connected();                                              // true once the other end is reached
c.close();                                                  // released: nothing more is heard of it
```

- An endpoint is written as the pattern is, with a number in place of each range and the variable left as it is: the
  engine puts the variable in, from its own environment. One that no pattern of the manifest matches is
  `PermissionError` (`permission` is `"ipc"`); one that is not an endpoint at all, `ArgumentError`.
- `connect()` never waits. The connection is tried at once, off the game's thread; `connected()` turns true when the
  other end is reached, and `closed` fires once when it ends or was never reached:
  - `error: null`: the other end closed it;
  - `"failed"`: nothing listens there, or the connection broke;
  - `"unavailable"`: not on this system: the variable is not set (or not an absolute path), `unix:` on Windows, `pipe:`
    elsewhere, or no engine;
  - `"refused"`: the engine refused the endpoint (it checks the manifest's patterns again, and that the endpoint is one
    a mod this Claysong ships declares), or a `unix:` socket's program runs as another user: the engine talks only to
    a socket whose other end is the player's own user or root (a system service), so a socket another user put where
    the mod looks is never reached;
  - `"limit"`: past a limit the engine holds.
- `send()` works before the connection is made: the bytes wait, in order. It takes a `Uint8Array`, at most
  `ipc.limits.messageBytes`. The game has no `TextEncoder`: a mod that sends text turns it into UTF-8 bytes itself
  (the Discord status's `utf8()` in `src/status.ts` does).
- `data` is a stream: the bytes arrive in pieces of any size, with no message bounds. A protocol with frames gathers them
  itself.
- `close()` is the connection's release (so is `[Symbol.dispose]`: `using c = ipc.connect(...)`): no `closed` follows,
  and every other member then throws `StaleHandleError`. Stopping the mod closes them all.
- `ipc.pid` is the game's process id, which some peers want (Discord's `SET_ACTIVITY`).
- Events come at the acquire phase, at the together step, as `claysong/net`'s do ([net.md](net.md)).
- A [worker](workers.md) has no IPC: its calls throw `ContextError`. Its mod connects.

## Limits (`ipc.limits`)

| | |
|---|---|
| `connections` | 4 open at once |
| `messageBytes` | 65,536 bytes a send |
| `bytesPerSecond` | 262,144 bytes a second each way: past it a send throws `LimitError`, and reading waits |
| `connectsPer10s` | 40 connect attempts in 10 s: past it `connect()` throws `LimitError` |

## Where it runs

The engine of mods' network opens the endpoint and moves its bytes: when the sandbox confines the game (Linux and
Windows), in Claysong's builder, outside the sandbox, which is why a confined game can reach the player's Discord at all; else on
a thread of the game's. Nothing starts until a mod connects. The engine does not need the system's TLS library for
`ipc`. See [net-engine.md](../dev/reference/net-engine.md#local-endpoints-claysongipc).

## In the fake game

`Longshot.exe mod test` gives the fake game an IPC stand-in:
`game.ipc.listen(endpoint, onConnect)` puts a fake program at an endpoint, and `onConnect(conn)` gets each connection:
`conn.on("data", fn)`, `conn.send(bytes)`, `conn.close()`, `conn.received`. An endpoint nobody listens at closes with
`"failed"`; `game.ipc.unset("$XDG_RUNTIME_DIR")` makes a variable unset and `game.ipc.platform = "windows"` makes `unix:`
the one that is `"unavailable"`; `game.ipc.attempts` lists every endpoint asked for (`{ frame, mod, endpoint }`) and `game.ipc.connections(endpoint)` the ones open there. The Discord status's tests
(`game/mods/discord/test/`) put a fake Discord there.
