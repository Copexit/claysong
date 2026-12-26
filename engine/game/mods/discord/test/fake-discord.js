// A fake Discord client for tests in the fake game: the system mod's own (discord.test.js), and a mod's that depends on
// system/discord (docs/modding/examples/discord-status). game.ipc puts a program at one of Discord's
// endpoints that speaks its IPC as the Discord app on the PC does: the handshake answered by Ready (unless ready: false),
// each SET_ACTIVITY answered, a Pong kept. What the mod sent is kept with the game's time (s) it came at.
import { Frames, frame } from "../src/discord.ts";

/** Claysong's Discord application (the appId setting's default) */
export const APP = "1570559772111933578";
/** Discord's first endpoint on Linux */
export const FIRST = "unix:$XDG_RUNTIME_DIR/discord-ipc-0";

/**
 * A fake Discord at `endpoint`: { handshakes, activities, pongs, conns, last(), stop() }. last() is the activity Discord
 * shows now (SET_ACTIVITY's args.activity, null none); stop() is Discord quitting.
 */
export function fakeDiscord(game, endpoint = FIRST, { ready = true } = {}) {
  const d = { handshakes: [], activities: [], pongs: [], conns: [] };
  const listening = game.ipc.listen(endpoint, (conn) => {
    d.conns.push(conn);
    const f = new Frames();
    conn.on("data", (bytes) => {
      for (const fr of f.push(bytes)) {
        const j = JSON.parse(fr.json);
        if (fr.op === 0) {
          d.handshakes.push({ time: game.time, json: j });
          if (ready) conn.send(frame(1, JSON.stringify({ cmd: "DISPATCH", evt: "READY", data: { v: 1 } })));
        } else if (fr.op === 1) {
          d.activities.push({ time: game.time, json: j });
          conn.send(frame(1, JSON.stringify({ cmd: "SET_ACTIVITY", nonce: j.nonce, evt: null, data: {} })));
        } else if (fr.op === 4) {
          d.pongs.push(fr.json);
        }
      }
    });
  });
  d.last = () => d.activities.length ? d.activities[d.activities.length - 1].json.args.activity : null;
  d.stop = () => {
    listening.close();
    for (const c of d.conns) c.close();
  };
  return d;
}
