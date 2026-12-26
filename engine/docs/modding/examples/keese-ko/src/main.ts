// Keese KO: a Keese that comes within 2 m of Hero has the game's query QueryDeathIsDead answered true for it.
// actors.answer: the mod answers the query for the Keese only, once a frame, synchronously; null leaves the game's own
// answer. The answer is the query's output in the Keese's own trees, and all the mod changes: what a tree does with it is
// its own (it does not kill the Keese by itself; the mod's log says how often a tree took it).
// docs/modding/actors.md#answers. TypeScript: the game compiles src/ as it loads it.

import { answer, removed } from "claysong/actors";
import log from "claysong/log";
import { state } from "claysong/player";

/** Metres from Hero. */
const REACH = 2;

// (called once a frame for each listed Keese, with its snapshot: true, or null for the game's own answer; it must return
// at once: it has 1 ms)
answer("isDead", { type: "Enemy_Keese" }, (keese) => {
  const me = state()?.position, at = keese.position;
  if (!me || !at)
    return null;
  return Math.hypot(at.x - me.x, at.y - me.y, at.z - me.z) <= REACH ? true : null;
});

removed.on((e) => log.info(`${e.type} gone`), { type: "Enemy_Keese" });
