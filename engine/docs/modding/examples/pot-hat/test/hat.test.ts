// Pot Hat's tests, against the fake game: actors placed with setActor (Hero's actor too, of type Player), a map entered
// with enterMap (mapLoaded at the next frame), and what is attached read from game.attached.

import type { FakeGame, Tests } from "claysong/testing";

const said = (game: FakeGame) => game.logs.map((l) => l.text);
const scene = (game: FakeGame) => game.enterMap("OverworldField_Child").setPlayer({ life: 12, position: { x: 0, y: 0, z: 0 } })
  .setActor("hero", { type: "Player", life: 12, maxLife: 12, position: { x: 0, y: 0, z: 0 } })
  .setActor("near", { type: "Pot", file: "Obj_Pot_A_01", position: { x: 2, y: 0, z: 0 } })
  .setActor("far", { type: "Pot", file: "Obj_Pot_A_01", position: { x: 4, y: 0, z: 3 } })
  .setActor("big", { type: "Pot", file: "Obj_Pot_B_01", position: { x: 1, y: 0, z: 0 } });   // (another file: not a hat)

export default {
  "the nearest pot goes on Hero's head 2 s after a map is entered": async (game, assert) => {
    scene(game);
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");
    await game.frames(2 * 60 + 5);
    assert.deepEqual(game.attached.live.map((a) => [a.child, a.parent, a.bone, a.mode, a.offset.y]),
      [["near", "hero", "Head", "follow", 0.5]]);
    assert.deepEqual(said(game), ["a pot hat"]);
  },

  "it falls off the first time he is hurt": async (game, assert) => {
    scene(game);
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");
    await game.frames(2 * 60 + 5);
    game.setPlayer({ life: 8 });
    await game.frames(2);
    assert.deepEqual(said(game), ["a pot hat", "the hat falls off"]);
    assert.deepEqual(game.attached.ended.map((a) => [a.child, a.why]), [["near", "detached"]]);
  },

  "no pot near: no hat; one the game holds: none either": async (game, assert) => {
    scene(game).holdActor("near").removeActor("far");
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");
    await game.frames(2 * 60 + 5);
    assert.deepEqual(said(game), []);
    assert.equal(game.attached.live.length, 0);
  },
} satisfies Tests;
