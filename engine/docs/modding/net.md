# The network

A script mod can open WebSockets and make HTTPS requests to the servers its manifest declares and the player grants: a
multiworld client, a tracker, a leaderboard. The module is `claysong/net`. This page is for mod authors; the engine
behind it is described for contributors in [net-engine.md](../dev/reference/net-engine.md). The design is the
[Modding API Spec](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Spec), sections 9.4 and 12.7.

## Declaring the servers

```toml
id = "mooki/ap-client"
net = ["wss://ap.example.org:38281", "https://api.example.org"]
optionalPermissions = ["net:https://api.example.org"]
```

- `net` lists the origins the mod may reach: `wss://host[:port]` for WebSockets and `https://host[:port]` for requests.
  No path, no `ws:` or `http:` (the network is encrypted or not used). The host is written in lower case. A port is
  1 to 65535; `:443` is the default port, so `wss://x.org:443` and `wss://x.org` are one origin (each is granted as the
  manifest writes it).
- Each origin is a permission, `net:<origin>`, that the player grants: the Mods tab says "Can talk to ap.example.org".
  It is required, unless the manifest lists it in `optionalPermissions` too (then the mod starts without it, and its
  requests there are refused until it is granted). In a confined game (every game, unless
  `HOS_SANDBOX=0`) the network is the builder's, which takes only the required ones: an optional origin is
  refused there even when granted, as the builder cannot tell the player's yes from one a game taken over made up. A
  server the mod cannot work without is a required one. The game sends the builder only the required ones it holds, and the builder judges each apart: one it refuses (not
  confirmed yet, or not required) costs the others nothing, and one refused before the player's yes in its window holds from
  the next connection after it.
- `"*"` declares any server, the permission `net:*`. It is for clients where the player types the server's address, and
  the player is told "Can talk to any server on the internet".
- `net.lan` lets the mod reach addresses on the player's own network (loopback, `10.x`, `192.168.x`, local-scope and the
  like). Without it, a host that resolves to such an address is refused, even when its name is granted. A home network
  on global IPv6 addresses looks like the internet, so this rule cannot keep a mod from devices there.
- The game asks for each origin in its permission prompt ([scripting.md](scripting.md#the-permission-prompt)): the
  required ones when the mod is turned on or waits to start, an optional one when the mod calls
  `permissions.request("net:<origin>")`; an optional one can be switched in the Mods tab too. Each origin granted is
  kept in the profile's `profile.json`, in the mod's entry, as the game compares origins (`:443` left out):
  `"granted": ["net:wss://ap.example.org:38281"]` ([manifest.md](manifest.md)), and can be written there by hand the
  same way. One granted while the mod runs works from its next call (`permissions.changed` fires with its name); one
  taken back is refused from then on, and the engine closes the mod's connections there; at every start and
  reload the mod has exactly the origins granted then. A mod keeps at most 64.
- **In a confined game the builder confirms the network itself.** When the player switches on a mod whose manifest
  requires `net:*`, `net.lan` or a `net:<origin>` in the game, or when such a mod first asks for its network however
  it was switched on (the launcher, an older profile), the builder (not the game) shows its own window: "A mod asks for the
  network", with the mod and the permissions. A yes is kept in the profile's `trust.json` as the mod's `"net"`
  (`"net": ["net:*", "net.lan"]`), a file the confined game can read and never write; until then the mod gets no
  network at all, this start or the next, whatever the game's own prompt said. The questions come one at a time; each
  mod is asked about at most once a run, and a "no" holds until the game starts again. A window left unanswered (behind
  a fullscreen game) lets the next question come after 2 minutes, and an answer given in it later still counts. A
  development mod (`CLAYSONG_DEV_MODS`) is never asked: the developer chose it, so its required network is taken as
  confirmed, and the builder's log says so (the game's own grant still applies: it starts once its network is
  granted in the game, as any mod's does). A new version that requires more asks for the new
  ones only. The builder reads which mods are on from its own copy of the list, taken when the game started and
  changed only by its own `set_mods`: the confined game cannot write `profile.json`.

## WebSockets

```ts
import net from "claysong/net";
import log from "claysong/log";

const ws = await net.connect("wss://ap.example.org:38281", { protocols: ["archipelago"] });
ws.message.on((m) => {
  if (m.text !== null) log.info(`got ${m.text}`);
});
ws.closed.on((c) => log.info(`closed ${c.code} ${c.reason}${c.error ? ` (${c.error})` : ""}`));
ws.send(JSON.stringify({ cmd: "Connect" }));
```

- `connect()` resolves with a `Socket` once the handshake is done, at a serial phase of the frame. It rejects with
  `PermissionError` (the origin is not granted, naming `net:<origin>`) or `NetError` (refused, unreachable, the handshake
  failed).
- `send()` takes a string (a text message) or a `Uint8Array` (a binary one). Messages go out in order.
- `message` is heard at the serial phase after a message arrived, with `text` for a text message or `bytes` for a binary
  one (the other is `null`).
- `close(code?, reason?)` closes it (1000, or 3000 to 4999); `closed` is heard once it has, with `error` saying why when
  it was not closed cleanly (the network, a limit, the mod stopped).
- A stopped mod's sockets are closed.

## HTTPS requests

```ts
const r = await net.fetch("https://api.example.org/v1/seed", {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ players: 2 }),
  timeout: 20,
});
if (r.ok) log.info(r.json());
```

- `fetch()` resolves at a serial phase with the whole answer: `status`, `ok` (200 to 299), the `url` that answered,
  `headers` (names in lower case), and the body as `bytes()`, `text()` (UTF-8; `NetError` when it is not) or `json()`.
- `method` is `GET` (the default), `HEAD`, `POST`, `PUT`, `PATCH` or `DELETE`; GET and HEAD send no body.
- The network's own headers are refused (`host`, `content-length`, `connection`, `upgrade`, `transfer-encoding`,
  `proxy-*`, `sec-websocket-*` and the like): `ArgumentError`.
- **Redirects** are followed, at most 5, and each is checked against the grant again: a redirect to an origin the mod was
  not granted is `NetError` with reason `redirect`.
- `timeout` is in seconds, 30 by default, at most 120.
- There are no cookies, and no proxy is used.

## Limits

Each mod has, at once and each way (`net.limits` says them):

| Limit | | When passed |
|---|---|---|
| Sockets and requests open | 8 | `LimitError` |
| A message, a body | 1 MB | `LimitError` (sent); the socket is closed (received) |
| Bytes a second | 1 MB | `LimitError` for a send; receiving waits |

`NetError` says why in its `reason`: `refused`, `address`, `redirect`, `failed`, `timeout`, `limit`, `not-text` or
`unavailable`.

## Where it happens

The network is not the game's. Every connection is made by Claysong's network engine, which holds each mod's granted
origins and checks them itself: an origin not granted, a local address without `net.lan` and a redirect elsewhere are
refused there whatever the game asks. The address is looked up once per connection and kept, so a name cannot point
somewhere else halfway through (on Windows the engine checks the address but WinHTTP looks it up itself).

- On Linux the engine uses the system's libcurl (with WebSocket support, curl 7.86 or later) for TLS. Without it,
  `has("net")` is false and every connection is `NetError` with reason `unavailable`.
- On Windows it uses WinHTTP (Windows 8 or later for WebSockets).
- When the game runs in its sandbox (spec 12.2: every run unless `HOS_SANDBOX=0`), the engine runs in Claysong's
  builder, the program that started the game, on Linux and on Windows, and the game itself has no network at all; the same checks are made there. Without the
  sandbox (`HOS_SANDBOX=0`) it runs on a thread of the game. Your mod sees no difference: the same grants, limits and
  errors.

With no mod using the network, the engine never starts.

What a grant means: the server learns the player's IP address, and whatever the mod sends it. The named API's facts
about play (positions, flags, item names) may go to a granted server; raw game data never can (spec 12.5,
[mods together](mods-together.md#game-data-stays-on-the-pc)).

## Testing it

The fake game has a fake server per origin, `game.net.server(origin)`: see the
[echo-client example](examples/echo-client) and its tests.

In the real game (`Longshot.exe mod test --game`, `--live`, `dev.py game-tests`) your tests reach what your mod may, and
no more. A mod tested there is asked about in the builder's window as any mod is: until a yes its requests are refused,
so a run with no window to ask in has no network. A development mod (`CLAYSONG_DEV_MODS`, as `mod run` sets it for
`--live`) is not asked about.
