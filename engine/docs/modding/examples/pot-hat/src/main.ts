// Pot Hat: a few seconds after Hero enters a map, the nearest pot (of the file Obj_Pot_A_01) within 5 m of him goes on
// his head, as the game holds what he carries (actors.attach: the game's own model bind, to a bone of his model); the
// first time he is hurt, it falls off (detach). docs/modding/actors.md#attaching. TypeScript: the game compiles src/ as it loads it.

import type { Actor } from "claysong";
import { attach, attached, detach, list } from "claysong/actors";
import { after, mapLoaded, update } from "claysong/game";
import log from "claysong/log";
import { state } from "claysong/player";

/** Hero's head bone, by its name in his model ("Head" is one of his child model's bones; that the bind follows it is
 *  what a game run confirms: tests/game-features/attach tries it and others). */
const BONE = "Head";
/** The pot, by its actor file: every pot's type is "Pot", whatever its file, so the file names the one kind. */
const POT = "Obj_Pot_A_01";
/** Metres from the head bone: enough to keep the pot clear of Hero's body, which breaks a pot bound into it. */
const OFFSET = 0.5;
/** Seconds of play after the map is entered. */
const DELAY = 2;

let hat: Actor | null = null;
let life: number | null = null;

mapLoaded.on(() => {
  hat = null;   // (the game took the last one with its map)
  after(DELAY, () => {
    const me = state();
    const at = me?.position ?? null;
    const [hero] = list({ type: "Player", limit: 1 });
    const [pot] = at ? list({ file: POT, near: { position: at, within: 5 }, nearest: true, limit: 1 }) : [];
    if (!hero || !pot)
      return;
    // (half a metre from the bone, turned to face where he faces; "position" would keep the pot's own turn. Clear of his
    // body: a pot bound into it breaks there, as one bound to his hand did in a game run. The offset is in the bone's
    // own axes: that y is up from his head is what a run shows)
    if (attach(pot.actor, hero.actor, { bone: BONE, offset: { x: 0, y: OFFSET, z: 0 }, mode: "follow" })) {
      hat = pot.actor;
      life = me?.life ?? null;
      log.info("a pot hat");
    }
  });
});

update.on(() => {
  const me = state();
  if (hat === null || !me)
    return;
  if (!attached(hat)) {   // (the game took it: Hero lifted it, or it broke)
    log.info("the hat is gone (lifted, or broken)");
    hat = null;
    return;
  }
  if (life !== null && me.life !== null && me.life < life && detach(hat)) {
    log.info("the hat falls off");
    hat = null;
  }
  life = me.life;
});
