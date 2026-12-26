// Keese KO's tests, against the fake game: Keese placed with setActor, and what the game's query answers from the next
// frame read with game.answers("isDead").

import type { Tests } from "claysong/testing";

export default {
  "a Keese within 2 m of Hero is answered dead; the others keep the game's answer": async (game, assert) => {
    game.enterMap("ForestFolkForest_Child").setPlayer({ position: { x: 0, y: 0, z: 0 } })
      .setActor("close", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 1, y: 1, z: 0 } })
      .setActor("away", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 6, y: 0, z: 0 } })
      .setActor("oct", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 1, y: 0, z: 0 } });
    await game.frames(2);
    assert.deepEqual(game.answers("isDead"), { close: true });
    game.setActor("away", { position: { x: 1.5, y: 0, z: 0 } });
    await game.frames(2);
    assert.deepEqual(Object.keys(game.answers("isDead")).sort(), ["away", "close"]);
  },

  "one that goes is told, whatever took it": async (game, assert) => {
    game.enterMap("ForestFolkForest_Child").setPlayer({ position: { x: 0, y: 0, z: 0 } })
      .setActor("close", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 1, y: 0, z: 0 } });
    await game.frames(2);
    game.removeActor("close");   // (gone, for whatever reason: the answer alone does not remove it)
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text), ["Enemy_Keese gone"]);
  },
} satisfies Tests;
