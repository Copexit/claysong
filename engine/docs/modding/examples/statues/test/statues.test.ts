// Statues' tests, against the fake game: every actor of the fake game has a skeleton of three bones (Root, Spine_2 and
// Head), which game.bones reads, with whether the actor's last update was skipped (held).

import type { FakeGame, Tests } from "claysong/testing";

const said = (game: FakeGame) => game.logs.map((l) => l.text);
const scene = (game: FakeGame) => game.enterMap("OverworldField_Child").setPlayer({ life: 12, position: { x: 0, y: 0, z: 0 } })
  .setActor("hero", { type: "Player", life: 12, maxLife: 12, position: { x: 0, y: 0, z: 0 } })
  .setActor("near", { type: "Enemy_Octorok", life: 4, maxLife: 4, position: { x: 5, y: 0, z: 0 } })
  .setActor("far", { type: "Enemy_Octorok", life: 4, maxLife: 4, position: { x: 40, y: 0, z: 0 } })
  .setActor("pot", { type: "Pot", file: "Obj_Pot_A_01", position: { x: 1, y: 0, z: 0 } });

export default {
  "the enemies near Hero stand still and his head tilts, then they move again": async (game, assert) => {
    scene(game);
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");
    await game.frames(2 * 60 + 5);
    assert.deepEqual(said(game), ["1 statues"]);
    assert.ok(game.bones("near").held, "the near enemy skips its update");
    assert.ok(!game.bones("far").held && !game.bones("pot").held, "the far one and the pot do not");
    assert.ok(Math.abs(game.bones("hero").bones.Head.rotation.roll - 15) < 0.01, "his head tilted");
    assert.ok(Math.abs(game.bones("hero").bones.Spine_2.rotation.pitch - 5) < 0.01, "his spine leant in the same frame");
    assert.equal(game.bones("hero").bones.Root.rotation.roll, 0, "and nothing else");
    await game.frames(5 * 60 + 5);
    assert.deepEqual(said(game), ["1 statues", "they move again"]);
    assert.ok(!game.bones("near").held, "it moves again");
    assert.ok(Math.abs(game.bones("hero").bones.Head.rotation.roll) < 0.01, "his head as the game has it");
  },

  "no enemy near: nothing stands still and his head is his own": async (game, assert) => {
    scene(game).removeActor("near");
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");
    await game.frames(2 * 60 + 5);
    assert.deepEqual(said(game), []);
    assert.equal(game.bones("hero").bones.Head.rotation.roll, 0);
  },
} satisfies Tests;
