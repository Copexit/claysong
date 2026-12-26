// Example Dependent: logs the rupees Hero gains and spends. It depends on local/example-lib (>= 1.1.0, in mod.toml),
// so the resolver loads the library first and keeps this mod off without it.
//
// It takes the library's helper with `import { count } from "mod:local/example-lib"`: a call to another mod goes
// through the host, copies its values, and answers with a Promise (resolved at the frame's serial phase), so the line
// is logged when the answer comes. It also listens to the library's event "counted", and says so every tenth count.
// The library's published declarations (lib/mod.d.ts, in tsconfig.json) give `count` its types.

import { update } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";
import { event } from "claysong/mods";
import type { PlayerState } from "claysong";
import { count } from "mod:local/example-lib";

// The wallet's size is a feature of its own (player.state.maxRupees), which a build can lack while it has the rupees:
// it reads null there, and the line leaves it out.
const wallet = (p: PlayerState): string => (p.maxRupees !== null ? ` / ${p.maxRupees}` : "");

// A call the library did not answer (it is not running, or it threw): a ModCallError, which says why.
const unanswered = (e: unknown): void => log.warn(`example-lib: ${e instanceof Error ? e.message : String(e)}`);

/** The rupees at the last update, while Hero is there. */
let last: number | null = null;

update.on(() => {
  const p = player.state();
  if (!p) {
    last = null;
    return;
  }
  if (last !== null && p.rupees !== last) {
    const change = p.rupees - last;
    const line = `(${p.rupees}${wallet(p)})`;
    const said = (text: string): void => log.info(`${change > 0 ? "+" : ""}${text} ${line}`);
    count(change, "rupee", "rupees").then(said, unanswered);
  }
  last = p.rupees;
});

event<{ total: number }>("local/example-lib:counted").on(({ total }) => {
  if (total % 10 === 0)
    log.info(`example-lib has counted ${total} times`);
});
