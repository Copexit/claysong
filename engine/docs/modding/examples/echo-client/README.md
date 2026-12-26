# Echo Client

A WebSocket client in its smallest useful form ([the network](../../net.md)): it connects to an echo
server, tells it each map Hero enters, and logs what comes back.

What it shows:

- a server declared in `mod.toml`'s `net` (`"wss://echo.example.org"`), which is the permission
  `net:wss://echo.example.org` the player grants; Claysong's network broker makes the connection, not the game;
- `connect()` of `claysong/net` resolving to a `Socket`, its `message` and `closed` events heard at the frame's serial
  phase, and `send()` of a text line;
- being polite with a server: after a close or a failed connection it waits before trying again, twice as long each
  time (60 frames, then 120... at most 600), and a refusal of the permission (`PermissionError`) is said once and never
  retried;
- a line over the 1 MiB a message may be is a `LimitError` at `send()`: not sent, and the socket stays open.

Its tests ([test/echo.test.ts](test/echo.test.ts)) script the server with the fake game's `game.net.server(origin)`:
an echo, a server that closes, no server at all, a server on the player's own network (which needs `net.lan`), the
permission revoked, an oversize line, and the server hearing the mod stop (1001). No real network is reached.

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says, with
nothing to build: the game compiles `src/` as it loads it. In this folder: `Longshot.exe mod test`, `Longshot.exe mod
check --types`. From the root of a Claysong checkout (the tests run headless on the game's own engine over a fake game,
no game needed):

```sh
Longshot.exe mod test docs/modding/examples/echo-client
```
