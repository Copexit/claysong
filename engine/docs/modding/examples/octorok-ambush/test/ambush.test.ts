// Octorok Ambush's tests, against the fake game: a map entered with enterMap (mapLoaded at the next frame), Hero placed
// with setPlayer, and what was spawned read from game.spawned (its testKey is the actor for removeActor: the game
// defeating it).

import type { Tests } from "claysong/testing";

const said = (game: { logs: { text: string }[] }) => game.logs.map((l) => l.text);

export default {
  "an Octorok appears 6 m from Hero 3 s after a map is entered, facing him, and leaves after a minute": {
    // (more than a minute of frames: the minute it stays and the seconds before it appears; a test's default is 3600)
    timeout: 4200,
    run: async (game, assert) => {
      game.enterMap("OverworldField_Child").setPlayer({ position: { x: 10, y: 0, z: 5 } });
      await game.frames(1);
      game.enterMap("ForestFolkForest_Child");
      // (the game makes it at Hero's update once its play clock ticked after the ask, as it does in the game: up to a
      // second more, then a frame to make it and one to take it)
      await game.frames(4 * 60 + 5);
      const [o] = game.spawned.live;
      assert.equal(o.type, "Enemy_Octorok");
      assert.deepEqual(o.position, { x: 10, y: 0, z: 11 });
      assert.equal(Math.round(Math.abs(o.rotation.yaw)), 180);
      assert.deepEqual(said(game), [`an Octorok appears (${o.key})`]);
      await game.frames(60 * 60 + 5);
      assert.deepEqual(said(game), [`an Octorok appears (${o.key})`, "the Octorok leaves", "the Octorok is gone"]);
      assert.deepEqual(game.spawned.ended.map((s) => s.why), ["removed"]);
    },
  },

  "one the game takes (defeated) is not removed again": {
    // (more than a minute of frames: the minute it stays and the seconds before it appears; a test's default is 3600)
    timeout: 4200,
    run: async (game, assert) => {
      game.enterMap("OverworldField_Child").setPlayer({ position: { x: 0, y: 0, z: 0 } });
      await game.frames(1);
      game.enterMap("ForestFolkForest_Child");
      // (the game makes it at Hero's update once its play clock ticked after the ask, as it does in the game: up to a
      // second more, then a frame to make it and one to take it)
      await game.frames(4 * 60 + 5);
      game.removeActor(game.spawned.live[0].testKey);
      await game.frames(60 * 60 + 5);
      assert.deepEqual(said(game).slice(1), ["the Octorok is gone"]);
      assert.deepEqual(game.spawned.ended.map((s) => s.why), ["gone"]);
    },
  },

  "when the game makes none, nothing appears": async (game, assert) => {
    game.enterMap("OverworldField_Child").setPlayer({ position: { x: 0, y: 0, z: 0 } });
    await game.frames(1);
    game.refuseSpawn("Enemy_Octorok").enterMap("ForestFolkForest_Child");
    // (the game makes it at Hero's update once its play clock ticked after the ask, as it does in the game: up to a
    // second more, then a frame to make it and one to take it)
    await game.frames(4 * 60 + 5);
    assert.deepEqual(said(game), ["no Octorok this time"]);
  },
} satisfies Tests;
