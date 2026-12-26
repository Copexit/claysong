// Octorok Ambush: a few seconds after Hero enters a map, an Octorok appears a little way off, facing him, and if it is
// still there a minute later it is taken away again. Spawning (actors.spawn, the game's own create, from Hero's update)
// and removing what the mod spawned (actors.remove); what the mod spawned goes with the map, and when the mod stops
// (docs/modding/actors.md#spawning). TypeScript: the game compiles src/ as it loads it.

import { removed, remove, spawn } from "claysong/actors";
import { after, mapLoaded } from "claysong/game";
import log from "claysong/log";
import { state } from "claysong/player";

/** How long after the map is entered, in seconds of play. */
const DELAY = 3;
/** How far from Hero, in metres, along +z of the world. */
const AWAY = 6;
/** How long it may stay, in seconds of play. */
const STAY = 60;

/** The key of the Octorok this mod spawned, while it is there. */
let mine: string | null = null;

mapLoaded.on(() => {
  mine = null;   // (the game took the last one with its map)
  after(DELAY, async () => {
    const at = state()?.position;
    if (!at)
      return;
    // (yaw 180: it faces -z, back toward Hero)
    const key = await spawn({ type: "Enemy_Octorok", position: { x: at.x, y: at.y, z: at.z + AWAY }, rotation: { yaw: 180 } });
    if (key === null) {
      log.info("no Octorok this time");
      return;
    }
    mine = key;
    log.info(`an Octorok appears (${key})`);
    after(STAY, () => {
      if (mine === key && remove(key))
        log.info("the Octorok leaves");
    });
  });
});

removed.on((e) => {
  if (e.key === mine) {
    mine = null;
    log.info("the Octorok is gone");
  }
});
