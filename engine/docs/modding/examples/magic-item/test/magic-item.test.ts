// Magic Item's tests, run with `Longshot.exe mod test` on the game's engine over a fake game: the content stage's item and its component,
// then a lift: the enemies near the stone are pushed away, the far ones and the stone's other copies are not.

import type { FakeContent, FakeGame, Tests } from "claysong/testing";

const WORD = "Mf4405914";   // (the FNV-1a 32 of "local/magic-item")
const STONE = `Obj_${WORD}_ShockStone`;

function content(game: FakeGame): FakeContent {
  if (!game.content)
    throw new Error("no content stage ran");
  return game.content;
}

export default {
  "the Shock Stone is an item with its scripted component": async (game, assert) => {
    await game.start();
    assert.equal(content(game).error, null);
    assert.deepEqual(content(game).names, { ShockStone: STONE });
    const plan = content(game).plan as { decls: { def: { scripts?: string[] } }[] };
    assert.deepEqual(plan.decls[0].def.scripts, ["magic-item.Shockwave"]);
    assert.ok(game.logs.some((l) => l.text === "magic-item.Shockwave ready"));
  },

  "lifting it throws back the enemies near it": async (game, assert) => {
    await game.start();
    game.enterMap("test-field");
    game.setActor("stone", { type: STONE, position: { x: 0, y: 0, z: 0 }, lift: "free" });
    game.setActor("near", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 3, y: 0, z: 4 }, body: true });
    game.setActor("far", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 30, y: 0, z: 0 }, body: true });
    game.setActor("pot", { type: "Obj_Pot", position: { x: 1, y: 0, z: 0 }, body: true });
    await game.frames(2);
    game.setActor("stone", { lift: "lifting" });
    await game.frames(2);
    const pushed = game.actorWrites.filter((w) => w.velocity);
    assert.deepEqual(pushed.map((w) => w.key), ["near"]);
    assert.ok(Math.abs(pushed[0].velocity!.x - 7.2) < 1e-6 && Math.abs(pushed[0].velocity!.z - 9.6) < 1e-6);
    assert.ok(game.logs.some((l) => l.text === "shockwave 1: 1 pushed"), JSON.stringify(game.logs));
  },
} satisfies Tests;
