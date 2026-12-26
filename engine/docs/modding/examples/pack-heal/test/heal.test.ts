// Pack Heal's tests, against the fake game: a placed actor's death is seen at the next frame's serial point (died),
// the mod's setLife is taken then and made after the frame's update listeners (the game makes it at the actor's next
// update), so the next frame's list shows it; game.actorWrites lists the writes made.

import type { Tests } from "claysong/testing";

const at = (x: number) => ({ x, y: 0, z: 0 });

export default {
  "a defeated enemy's kin near it heal to full": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: at(0) });
    game.setActor("b", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: at(5) });
    await game.frames(1);
    game.damage({ target: "b", hit: 5 });
    game.damage({ target: "a", hit: 8 });
    await game.frames(1);   // (died: b's setLife taken, made after the frame)
    assert.deepEqual(game.actorWrites, [{ key: "b", life: 8 }]);
    assert.deepEqual(game.logs.map((l) => l.text), ["Enemy_Octorok fell: 1 of its kind healed"]);
    await game.frames(1);
    assert.equal(game.damage({ target: "b", hit: 0 }).life, 8);
  },

  "kin far away, other kinds, and those at full health are left": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: at(0) });
    game.setActor("far", { type: "Enemy_Octorok", life: 2, maxLife: 8, position: at(100) });
    game.setActor("full", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: at(1) });
    game.setActor("keese", { type: "Enemy_Keese", life: 1, maxLife: 4, position: at(1) });
    await game.frames(1);
    game.damage({ target: "a", hit: 8 });
    await game.frames(2);
    assert.deepEqual(game.actorWrites, []);
    assert.deepEqual(game.logs, []);
  },

  "outside play nothing is written": async (game, assert) => {
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: at(0) });
    game.setActor("b", { type: "Enemy_Octorok", life: 3, maxLife: 8, position: at(1) });
    await game.frames(1);
    game.damage({ target: "a", hit: 8 });
    await game.frames(2);
    assert.deepEqual(game.actorWrites, []);
  },

  "without actors.write a defeat's write is refused": async (game, assert) => {
    game.revoke("actors.write").enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: at(0) });
    game.setActor("b", { type: "Enemy_Octorok", life: 3, maxLife: 8, position: at(1) });
    await game.frames(1);
    game.damage({ target: "a", hit: 8 });
    await assert.rejects(game.frames(1), /PermissionError/);
    assert.deepEqual(game.actorWrites, []);
  },
} satisfies Tests;
