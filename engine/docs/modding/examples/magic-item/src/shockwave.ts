// "magic-item.Shockwave": a scripted component (docs/modding/behaviour.md). When Hero lifts a Shock Stone, every enemy
// within RANGE metres of it is thrown back, away from the stone (actors.write's setVelocity). Each stone counts its own
// uses in its state.

import { list } from "claysong/actors";
import { component } from "claysong/behaviour";
import log from "claysong/log";

const RANGE = 8;     // metres
const PUSH = 12;     // metres a second

export default component<{ uses: number }>("magic-item.Shockwave", {
  state: () => ({ uses: 0 }),
  onLifted(a, s) {
    const at = a.position;
    if (!at)
      return;
    s.uses++;
    let pushed = 0;
    for (const e of list({ typePrefix: "Enemy_", near: { position: at, within: RANGE } })) {
      if (!e.position)
        continue;
      const dx = e.position.x - at.x, dz = e.position.z - at.z, d = Math.hypot(dx, dz) || 1;
      if (e.actor.setVelocity({ x: (dx / d) * PUSH, y: 4, z: (dz / d) * PUSH }))
        pushed++;
    }
    log.info(`shockwave ${s.uses}: ${pushed} pushed`);
  },
});
