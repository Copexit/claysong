// Spin and Lift: Octoroks near Hero turn to face him, a thrown pot or bomb flies higher, and what Hero lifts, throws and
// puts down is written to the log. Reads of actors (rotation, the liftable's state and its events) and three writes
// (setRotation, setVelocity), each made by the game at the actor's next update, on its own thread, through the game's
// own setter (docs/modding/actors.md). TypeScript, compiled by the game as it loads it.

import { dropped, lifted, list, thrown } from "claysong/actors";
import { update } from "claysong/game";
import log from "claysong/log";
import { state } from "claysong/player";

/** How near Hero an Octorok turns to face him, in metres. */
const RANGE = 12;
/** What a throw gains upward, in metres a second. */
const LIFT = 4;

// ("spin": each frame, the yaw that faces Hero: 0 faces +z, 90 faces +x, as Rotation says)
update.on(() => {
  const hero = state()?.position;
  if (!hero)
    return;
  for (const a of list({ type: "Enemy_Octorok" })) {
    if (!a.position || !a.rotation)
      continue;
    const dx = hero.x - a.position.x, dz = hero.z - a.position.z;
    if (Math.hypot(dx, dz) > RANGE)
      continue;
    const yaw = Math.atan2(dx, dz) * 180 / Math.PI;
    let turn = Math.abs(yaw - a.rotation.yaw) % 360;
    if (turn > 180)
      turn = 360 - turn;
    if (turn > 2)   // (already facing him: no write)
      a.actor.setRotation({ yaw, pitch: 0, roll: 0 });
  }
});

// ("launch": the game's own throw, then a little more upward speed, through the thrown thing's rigid body)
thrown.on((e) => {
  log.info(`threw ${e.type}`);
  if (e.velocity && e.actor.setVelocity({ x: e.velocity.x, y: e.velocity.y + LIFT, z: e.velocity.z }))
    log.info(`${e.type} flies higher`);
});
lifted.on((e) => log.info(`lifted ${e.type}`));
dropped.on((e) => log.info(e.how === "fell" ? `dropped ${e.type}` : `put down ${e.type}`));
