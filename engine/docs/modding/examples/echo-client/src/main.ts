// Echo Client: a WebSocket client in its smallest useful form. It connects to an echo server, tells it each map Hero
// enters, and logs what comes back. The server is declared in mod.toml's "net", which makes the permission
// net:wss://echo.example.org; the player grants it, and Claysong's network broker makes the connection
// (docs/modding/net.md). What arrives is heard at the frame's serial phase, like every other event.
//
// It is polite with the server: after a close or a failed connection it waits before trying again, twice as long each
// time (1 s, 2 s... at most 10 s), and it never retries a refusal that waiting cannot change (the permission).

import game, { frame, update } from "claysong/game";
import log from "claysong/log";
import net from "claysong/net";
import type { Socket } from "claysong/net";
import { LimitError, PermissionError } from "claysong";

const SERVER = "wss://echo.example.org/lines";
const FIRST_WAIT = 60;    // frames
const LONGEST_WAIT = 600;

let socket: Socket | null = null;
let connecting = false;
let gaveUp = false;
let wait = 0;
let backoff = FIRST_WAIT;
/** The map at the last update (sent when it changes, and again on each new connection). */
let map: string | null = null;

const why = (e: unknown): string => (e instanceof Error ? e.message : String(e));

// The next wait before connecting again, twice the last one
function later(): number {
  wait = backoff;
  backoff = Math.min(backoff * 2, LONGEST_WAIT);
  return wait;
}

function send(line: string): void {
  if (!socket)
    return;
  try {
    socket.send(line);
  } catch (e) {
    if (!(e instanceof LimitError))
      throw e;
    log.warn(`not sent: ${e.message}`);
  }
}

function opened(s: Socket): void {
  connecting = false;
  socket = s;
  backoff = FIRST_WAIT;
  log.info(`connected to ${s.url}`);
  s.message.on((m) => log.info(`echo: ${m.text ?? `${m.bytes?.length ?? 0} bytes`}`));
  s.closed.on((c) => {
    socket = null;
    const detail = `${c.code}${c.reason ? ` ${c.reason}` : ""}${c.error ? `: ${c.error}` : ""}`;
    log.info(`closed (${detail}): again in ${later()} frames`);
  });
  if (map !== null)
    send(`map ${map}`);
}

function failed(e: unknown): void {
  connecting = false;
  if (e instanceof PermissionError) {
    gaveUp = true;
    log.error(`not connecting: ${e.message}`);
    return;
  }
  log.warn(`could not connect (${why(e)}): again in ${later()} frames`);
}

frame.on(() => {
  if (socket || connecting || gaveUp)
    return;
  if (wait > 0) {
    wait--;
    return;
  }
  connecting = true;
  net.connect(SERVER, { protocols: ["lines"] }).then(opened, failed);
});

update.on(() => {
  const now = game.state().map;
  if (now === map)
    return;
  map = now;
  if (map !== null)
    send(`map ${map}`);
});
