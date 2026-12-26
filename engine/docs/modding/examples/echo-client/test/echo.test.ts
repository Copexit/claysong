// Echo Client's tests, against the fake game and its fake network: game.net.server(origin) is a server the test
// scripts (no real network is reached). The rules are the game's: only a declared and granted origin, wss: only for a
// WebSocket, a server on the player's own network only with net.lan, and 1 MiB a message.

import type { FakeGame, FakeServer, Tests } from "claysong/testing";

const ORIGIN = "wss://echo.example.org";
const texts = (game: FakeGame): string[] => game.logs.map((l) => l.text);

// An echo server: it chooses the protocol the mod offers, and sends every message back
function echo(game: FakeGame): FakeServer {
  return game.net.server(ORIGIN).on("connect", (s) => {
    s.protocol = "lines";
    s.on("message", (m) => s.send(m.text ?? m.bytes!));
  });
}

export default {
  "connects at its first frame, and hears its line back two frames after": async (game, assert) => {
    const server = echo(game);
    game.enterMap("test-field");
    // (the network answers at the frames after: the socket opens at the frame after the connect, and a line sent is
    // heard back two frames after it is sent, as the game's network engine delivers at each frame's poll)
    await game.frames(3);
    assert.deepEqual(texts(game), ["connected to wss://echo.example.org/lines", "echo: map test-field"]);
    assert.equal(server.sockets.length, 1);
    assert.deepEqual(server.sockets[0].protocols, ["lines"]);
    assert.deepEqual(server.sockets[0].messages, [{ text: "map test-field", bytes: null }]);
  },

  "sends each map Hero enters": async (game, assert) => {
    echo(game);
    game.enterMap("test-field");
    // (the network answers at the frames after: the socket opens at the frame after the connect, and a line sent is
    // heard back two frames after it is sent, as the game's network engine delivers at each frame's poll)
    await game.frames(3);
    game.enterMap("test-village");
    await game.frames(2);
    game.toTitle();
    await game.frames(1);
    assert.deepEqual(texts(game).filter((t) => t.startsWith("echo:")), ["echo: map test-field", "echo: map test-village"]);
  },

  "without its permission it is refused, says so once and never retries": async (game, assert) => {
    const server = echo(game);
    game.revoke("net:wss://echo.example.org");
    await game.frames(200);
    assert.equal(game.logs.length, 1);
    assert.equal(game.logs[0].level, "error");
    assert.match(game.logs[0].text, /^not connecting: .*net:wss:\/\/echo\.example\.org/);
    assert.equal(server.sockets.length, 0);
  },

  "closed by the server: says so, and connects again after a pause": async (game, assert) => {
    const server = game.net.server(ORIGIN).on("connect", (s) => {
      s.on("message", () => s.close(4000, "going away"));
    });
    game.enterMap("test-field");
    // (the network answers at the frames after: the socket opens at the frame after the connect, and a line sent is
    // heard back two frames after it is sent, as the game's network engine delivers at each frame's poll)
    await game.frames(3);
    assert.deepEqual(texts(game), ["connected to wss://echo.example.org/lines", "closed (4000 going away): again in 60 frames"]);
    await game.frames(60);
    assert.equal(server.sockets.length, 1);
    await game.frames(1);
    assert.equal(server.sockets.length, 2);
  },

  "nothing answers: it tries again later, waiting longer each time": async (game, assert) => {
    // (each failed connect is heard at the frame after it: the second, 60 frames after the first was heard)
    await game.frames(64);
    const warns = game.logs.filter((l) => l.level === "warn").map((l) => l.text);
    assert.equal(warns.length, 2);
    assert.match(warns[0], /^could not connect \(.*could not be resolved.*\): again in 60 frames$/);
    assert.match(warns[1], /again in 120 frames$/);
  },

  "a server on the player's own network needs net.lan": async (game, assert) => {
    game.net.server(ORIGIN, { local: true });
    // (the refusal is heard at the frame after the connect)
    await game.frames(2);
    assert.match(texts(game)[0], /^could not connect \(.*own network.*net\.lan\)/);
  },

  "a line over 1 MiB from the server is never delivered: the socket closes (1009), and it connects again": async (game, assert) => {
    // (in the game a map's name is a flag of at most 63 bytes, so this mod never sends a line near 1 MiB: the limit is
    // met from the other side, a server's message over it. The game's network engine does not deliver it: it stops the
    // socket with 1009, and the mod hears the close, with the engine's reason)
    const server = game.net.server(ORIGIN).on("connect", (s) => {
      s.protocol = "lines";
      s.on("message", () => s.send("x".repeat((1 << 20) + 1)));
    });
    game.enterMap("test-field");
    await game.frames(4);
    assert.deepEqual(server.sockets[0].messages.map((m) => m.text), ["map test-field"]);
    assert.ok(!texts(game).some((t) => t.startsWith("echo:")), "the long line never arrives");
    assert.match(texts(game).at(-1)!, /^closed \(1009: a message larger than the limit\): again in 60 frames$/);
  },

  "when the mod stops, the server hears it go (1001)": async (game, assert) => {
    const codes: number[] = [];
    game.net.server(ORIGIN).on("connect", (s) => {
      s.on("close", (code) => codes.push(code));
    });
    await game.frames(1);
    game.stop();
    // (the server hears the close the game's network engine sends at the stop, told to it after the next frame)
    await game.frames(1);
    assert.deepEqual(codes, [1001]);
  },
} satisfies Tests;
