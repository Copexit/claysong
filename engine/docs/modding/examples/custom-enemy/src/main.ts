// Custom Enemy's script: its scripted component, and one Brave Octorok in each map Hero enters. Importing flee.ts
// declares the component, and the Brave Octoroks (content.ts's `scripts`) run it from then on; `attach` would give it to
// one of the game's own types too. The game places no Brave Octorok of its own, so the mod asks for one
// (actors.spawn, by the mod's own id, ":Brave"), 3 s after a map is entered, 8 m from Hero; the game takes it with its map.
import flee from "./flee.ts";
import { spawn } from "claysong/actors";
import { after, mapLoaded } from "claysong/game";
import log from "claysong/log";
import { state } from "claysong/player";

log.info(`${flee.name} ready`);

mapLoaded.on(() => {
  after(3, async () => {
    const at = state()?.position;
    if (!at)
      return;
    const key = await spawn({ type: ":Brave", position: { x: at.x + 8, y: at.y, z: at.z }, rotation: { yaw: -90 } });
    log.info(key === null ? "no Brave Octorok this time" : `a Brave Octorok appears (${key})`);
  });
});
