// Rock Guard: whatever an Octorok hits Hero with (the rocks it spits, or itself) takes half as much, and the log says
// what hit him and who threw it. A rule's `where.source` names a hit's source by type: `type` what hit (a projectile,
// or the attacker itself), `owner` who threw or shot it, as the game links a projectile to its creator.

import { damaged } from "claysong/actors";
import log from "claysong/log";
import { damageTaken } from "claysong/rules";

damageTaken.add({ scale: 0.5, where: { source: { owner: "Enemy_Octorok" } } });

damaged.on((e) => {
  const what = e.sourceType ?? "nothing the game names";
  const by = e.ownerType !== null && e.ownerType !== e.sourceType ? `, thrown by ${e.ownerType}` : "";
  log.info(`Hero took ${e.amount} from ${what}${by}`);
}, { type: "Player" });
