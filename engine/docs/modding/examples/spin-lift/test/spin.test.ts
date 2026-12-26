// Spin and Lift's tests, against the fake game: actors placed with setActor (their rotation, and a liftable's state:
// a change is heard at the next frame's poll), Hero with setPlayer, and the writes made read from game.actorWrites.

import type { Tests } from "claysong/testing";

export default {
  "an Octorok near Hero turns to face him, one far away and one facing him already do not": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ position: { x: 5, y: 0, z: 0 } });
    game.setActor("near", { type: "Enemy_Octorok", position: { x: 0, y: 0, z: 0 }, rotation: { yaw: 0, pitch: 0, roll: 0 } });
    game.setActor("far", { type: "Enemy_Octorok", position: { x: 100, y: 0, z: 0 } });
    game.setActor("facing", { type: "Enemy_Octorok", position: { x: 5, y: 0, z: -5 } });   // (yaw 0: facing +z, him)
    await game.frames(2);
    assert.deepEqual(game.actorWrites.map((w) => [w.key, Math.round(w.rotation?.yaw ?? NaN)]), [["near", 90]]);
    // (update sees the list of the frame's start: the frame after the write still shows the old yaw, so the write is
    // asked once more; from then on it faces him and nothing more is written)
    await game.frames(3);
    assert.deepEqual(game.actorWrites.map((w) => w.key), ["near", "near"]);
  },

  "a thrown pot flies higher; lifting, throwing and putting down are logged": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("pot", { type: "Obj_Pot", movable: false, body: true, lift: "free", velocity: { x: 0, y: 0, z: 0 } });
    await game.frames(1);
    game.setActor("pot", { lift: "carried" });
    await game.frames(1);
    game.setActor("pot", { lift: "thrown", thrownVelocity: { x: 3, y: 2, z: 0 } });
    await game.frames(1);
    assert.deepEqual(game.actorWrites, [{ key: "pot", velocity: { x: 3, y: 6, z: 0 } }]);
    game.setActor("pot", { lift: "free" }).setActor("pot", { lift: "carried" });
    await game.frames(1);
    game.setActor("pot", { lift: "putDown" });
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => l.text),
      ["lifted Obj_Pot", "threw Obj_Pot", "Obj_Pot flies higher", "lifted Obj_Pot", "put down Obj_Pot"]);
  },

  "a character without a rigid body is not launched, a bomb that goes off in hand is dropped": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("stone", { type: "Obj_Stone", movable: false, lift: "carried" });
    await game.frames(1);
    game.setActor("stone", { lift: "thrown", thrownVelocity: { x: 0, y: 1, z: 0 } });
    await game.frames(1);
    game.setActor("bomb", { type: "Weapon_Bomb", movable: false, body: true, lift: "carried" });
    await game.frames(1);
    game.setActor("bomb", { lift: "fell" });
    await game.frames(1);
    assert.deepEqual(game.actorWrites, []);
    assert.deepEqual(game.logs.map((l) => l.text), ["threw Obj_Stone", "dropped Weapon_Bomb"]);
  },
} satisfies Tests;
