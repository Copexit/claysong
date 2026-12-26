// Custom Enemy's tests, run with `Longshot.exe mod test` on the game's engine over a fake game: the content stage's files for the new enemy
// (its life and drop through the files its components name, its tree, its scripted component), then the component's
// dispatch: an enemy below half its life runs from Hero, and its state goes with it. The fake RomFS is the test's own.

import type { ContentPatch, FakeContent, FakeGame, Tests } from "claysong/testing";

const WORD = "M08263cb7";   // (the FNV-1a 32 of "local/custom-enemy")
const BRAVE = `Enemy_${WORD}_Brave`;
const TREE = `${WORD}_BraveAction.action.root`;

function content(game: FakeGame): FakeContent {
  if (!game.content)
    throw new Error("no content stage ran");
  return game.content;
}
function patch(game: FakeGame, path: string): ContentPatch {
  const file = content(game).outputs[path];
  if (typeof file !== "object")
    throw new Error(`${path}: no such file`);
  return file;
}

export default {
  "the Brave Octorok is a copy with its life, drop, tree and component": async (game, assert) => {
    await game.start();
    assert.equal(content(game).error, null);
    assert.deepEqual(content(game).names, { Brave: BRAVE });
    assert.equal(content(game).outputs[`packs/${BRAVE}.txt`], `claysong content pack 1\nname ${BRAVE}\nfrom Enemy_Octorok\n`
      + `component Life packs/${BRAVE}/Life.json\ncomponent Drop packs/${BRAVE}/Drop.json\ncomponent BSA packs/${BRAVE}/BSA.json\n`
      + `tree BraveAction trees/${TREE}.json AI/${TREE}.ainb\n`);
    assert.deepEqual(patch(game, `packs/${BRAVE}/Life.json`).ops,
      [{ op: "set", path: "LifeParameters/MaxLife", value: { $mul: 3 } }]);
    assert.deepEqual(patch(game, `packs/${BRAVE}/BSA.json`).ops,
      [{ op: "set", path: "ActionSlotMainAin", value: `Work/AI/Root/${TREE}.ain` }]);
    const tree = content(game).outputs[`trees/${TREE}.json`] as unknown as { from: string; add: unknown[]; patch: unknown[] };
    assert.equal(tree.from, "AI/Enemy_Octorok.action.root.ainb");
    assert.deepEqual(tree.add, [
      { id: "Start", kind: "sequence", children: ["Hop", { command: 0 }] },
      { id: "Hop", class: "OneShotPhysicsRigidBodySetVelocityMps", inputs: { LinearVelocity: [0, 3, 0] } }]);
    assert.deepEqual(tree.patch, [{ op: "root", command: 0, to: "Start" }]);
    assert.deepEqual(content(game).problems.filter((p) => p.startsWith("tree ")), []);
    assert.deepEqual(patch(game, "patches/texts-USen-0.json").texts, [{ op: "set", label: `${BRAVE}_Name`, text: "Brave Octorok" }]);
  },

  "below half its life it runs from Hero, and fights again after": async (game, assert) => {
    await game.start();
    game.enterMap("test-field");
    game.setPlayer({ life: 12 });
    game.setActor("brave", { type: BRAVE, life: 24, maxLife: 24, position: { x: 3, y: 0, z: 4 } });
    game.setActor("plain", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 1, y: 0, z: 0 } });
    await game.frames(2);
    game.damage({ target: "brave", hit: 6 });   // (18 of 24: not below half)
    await game.frames(2);
    assert.deepEqual(game.actorWrites.filter((w) => w.velocity), []);
    game.damage({ target: "brave", hit: 8 });   // (10 of 24)
    await game.frames(3);
    const runs = game.actorWrites.filter((w) => w.velocity);
    assert.ok(runs.length >= 2 && runs.every((w) => w.key === "brave"), JSON.stringify(game.actorWrites));
    const v = runs[0].velocity!;
    assert.ok(Math.abs(Math.hypot(v.x, v.z) - 6) < 1e-6 && v.x > 0 && v.z > 0, JSON.stringify(v));   // (away from Hero at 0, 0)
    game.damage({ target: "plain", hit: 6 });   // (the game's own Octorok has no component)
    const before = runs.length;
    await game.frames(4 * 60);   // (its three seconds of running over)
    const after = game.actorWrites.filter((w) => w.velocity).length;
    await game.frames(5);
    assert.equal(game.actorWrites.filter((w) => w.velocity).length, after);
    assert.ok(after > before);
  },

  "its state goes with it": async (game, assert) => {
    await game.start();
    game.enterMap("test-field");
    game.setPlayer({ life: 12 });
    game.setActor("brave", { type: BRAVE, life: 24, maxLife: 24, position: { x: 1, y: 0, z: 0 } });
    await game.frames(2);
    game.damage({ target: "brave", hit: 20 });
    await game.frames(2);
    game.removeActor("brave");
    await game.frames(2);
    assert.ok(game.logs.some((l) => l.text === `${BRAVE} gone: it fled 1 time`), JSON.stringify(game.logs));
  },
  "a Brave Octorok appears 8 m from Hero 3 s after a map is entered": async (game, assert) => {
    await game.start();
    game.enterMap("OverworldField_Child").setPlayer({ position: { x: 2, y: 0, z: 5 } });
    await game.frames(1);
    game.enterMap("ForestFolkForest_Child");   // (mapLoaded at the next frame)
    // (the game makes it at Hero's update once its play clock ticked after the ask, as it does in the game: up to a
    // second more, then a frame to make it and one to take it)
    await game.frames(4 * 60 + 5);
    const [b] = game.spawned.live;
    assert.equal(b.type, BRAVE);
    assert.deepEqual(b.position, { x: 10, y: 0, z: 5 });
    assert.ok(game.logs.some((l) => l.text === `a Brave Octorok appears (${b.key})`), JSON.stringify(game.logs));
  },
} satisfies Tests;
