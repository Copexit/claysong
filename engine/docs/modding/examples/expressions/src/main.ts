// Expressions: a few seconds after Hero enters a map, his face plays each face animation his animation set has, a
// second and a half each (actors.expression: the name is checked against actors.faceNames, read from the game's data),
// while his body moves at half speed (actors.setAnimRate, held every frame until it is cleared), and the mod counts
// the animations the game asks for meanwhile (the actors.animated event). The game plays its own face again at each
// update, so a rule cancels its plays of the face slot while the faces play (a mod's own expression is never ruled). docs/modding/actors.md#animations.
// TypeScript: the game compiles src/ as it loads it.

import type { Actor } from "claysong";
import { animSlots, animated, clearAnimRate, clearAnimationRules, expression, faceNames, list, setAnimRate, setAnimationRules } from "claysong/actors";
import { after, mapLoaded } from "claysong/game";
import log from "claysong/log";

/** Seconds of play after the map is entered, and how long each face is held. */
const DELAY = 3;
const HOLD = 1.5;
/** The body's speed meanwhile. */
const SLOW = 0.5;

let asked = 0;
animated.on((e) => {
  if (e.label === "body")
    asked++;
});

mapLoaded.on(() => {
  after(DELAY, () => {
    const [hero] = list({ type: "Player", limit: 1 });
    const faces = hero ? faceNames(hero.actor) : null;
    if (!hero || !faces || faces.length === 0) {
      log.info("no faces to play");
      return;
    }
    run(hero.actor, faces);
  });
});

/** Each face in turn, the body slowed down until the last. */
function run(hero: Actor, faces: string[]): void {
  asked = 0;
  setAnimRate(hero, animSlots.body, SLOW);
  setAnimationRules([{ slot: animSlots.face, cancel: true }]);
  const play = (i: number): void => {
    if (i === faces.length) {
      clearAnimRate(hero);
      clearAnimationRules();
      log.info(`${faces.length} faces, ${asked} body animations asked meanwhile`);
      return;
    }
    expression(hero, faces[i]);
    after(HOLD, () => play(i + 1));
  };
  play(0);
}
