// Expressions' tests, against the fake game: Hero's animation controller has a body slot (0) and a face slot (4),
// with the face animations game.setFaces gave it; game.animation reads what plays in each slot and its speed.

import type { FakeGame, Tests } from "claysong/testing";

const said = (game: FakeGame) => game.logs.map((l) => l.text);
const scene = (game: FakeGame) =>
  game.enterMap("OverworldField_Child").setPlayer({ life: 12, position: { x: 0, y: 0, z: 0 } })
    .setActor("hero", { type: "Player", life: 12, maxLife: 12, position: { x: 0, y: 0, z: 0 } })
    .setFaces("hero", ["FaceCalm", "FaceGlad", "FaceWary"]);

export default {
  "each face plays in turn while the body is slowed, then the body's speed is the game's": async (game, assert) => {
    scene(game);
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");
    await game.frames(3 * 60 + 5);
    assert.equal(game.animation("hero").slots[0].rate, 0.5, "the body at half speed");
    const seen: string[] = [];
    for (let k = 0; k < 6 * 60; k++) {
      await game.frames(1);
      const face = game.animation("hero").slots[4].name;
      if (face && seen.at(-1) !== face)
        seen.push(face);
    }
    assert.deepEqual(seen, ["FaceCalm", "FaceGlad", "FaceWary"], "each face, in turn");
    assert.equal(game.animation("hero").slots[0].rate, 1, "the body's speed is the game's again");
    assert.deepEqual(said(game), ["3 faces, 0 body animations asked meanwhile"]);
  },

  "the animations the game asks for are counted": async (game, assert) => {
    scene(game);
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");
    await game.frames(3 * 60 + 5);
    game.playAnimation("hero", 0, "Idle");
    await game.frames(2);
    await game.frames(5 * 90);
    assert.deepEqual(said(game), ["3 faces, 1 body animations asked meanwhile"]);
  },

  "an actor with no face to play leaves the game alone": async (game, assert) => {
    scene(game).setFaces("hero", []);
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");
    await game.frames(3 * 60 + 5);
    assert.deepEqual(said(game), ["no faces to play"]);
    assert.equal(game.animation("hero").slots[0].rate, 1);
  },
} satisfies Tests;
