// Pack Heal: when an enemy is defeated, the others of its kind near it heal to full. A write to actors (setLife of
// claysong/actors, the permission actors.write), no damage rule: no hit is changed, and nothing runs at a hit. The write
// is taken at the call and made by the game at each actor's next update, on its own thread (docs/modding/actors.md).
// TypeScript, compiled by the game as it loads it.

import type { Vec3 } from "claysong";
import { died, list } from "claysong/actors";
import log from "claysong/log";

/** How near a fallen enemy its kin must be to heal, in metres. */
const RANGE = 20;

function apart(a: Vec3, b: Vec3): number {
  return Math.hypot(a.x - b.x, a.y - b.y, a.z - b.z);
}

died.on((e) => {
  const fallen = e.actor.info();   // (this frame's snapshot: its life 0, and where it fell)
  let healed = 0;
  for (const a of list({ type: e.type })) {
    if (a.key === e.key || a.life === null || a.maxLife === null || a.life <= 0 || a.life >= a.maxLife)
      continue;   // (itself, one without health, another defeated one, or one at full health)
    if (fallen?.position && a.position && apart(fallen.position, a.position) > RANGE)
      continue;
    if (a.actor.setLife(a.maxLife))   // (false outside play, or for an actor that cannot take it now)
      healed++;
  }
  if (healed)
    log.info(`${e.type} fell: ${healed} of its kind healed`);
});
