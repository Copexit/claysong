// Debug Hitboxes' tests, against the fake game: game.gfx.world.shapes is each world shape as the mod set it, and
// game.gfx.world.items() what the host would hand the renderer this frame (a box as its 12 edges, a circle as its 48, a
// shape that follows an actor at the actor's place). Actors a test places (game.setActor) are spawned at the next frame's
// poll, so a box comes a frame after its enemy.

import type { FakeGame, FakeWorldShape, Tests } from "claysong/testing";

const shapes = (game: FakeGame, kind: FakeWorldShape["kind"]) => game.gfx.world.shapes.filter((s) => s.kind === kind);

export default {
  "a box around each enemy near Hero, following it": async (game, assert) => {
    game.enterMap("test-field");
    game.setPlayer({ position: { x: 0, y: 0, z: 0 }, life: 12, maxLife: 12 });
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 3, y: 0, z: -4 } });
    game.setActor("b", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: -5, y: 1, z: 2 } });
    game.setActor("far", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 0, y: 0, z: -30 } });
    game.setActor("npc", { type: "Npc_Mido", life: 4, maxLife: 4, position: { x: 1, y: 0, z: 1 } });
    await game.frames(3);
    const boxes = shapes(game, "box");
    assert.equal(boxes.length, 2, "the two enemies within 20 m, not the far one nor the character");
    assert.ok(boxes.every((b) => b.follow && b.occlude === "fade"), "each follows its actor, dimmed behind walls");
    const edges = game.gfx.world.items().filter((i) => i.shape === boxes[0].id);
    assert.equal(edges.length, 12, "a box is its 12 edges");
    const xs = edges.flatMap((e) => (e.b ? [e.a.x, e.b.x] : [e.a.x]));
    assert.ok(Math.min(...xs) > 2 || Math.max(...xs) < -4, "its edges are around its enemy, not the origin");
  },

  "the box moves with its enemy, with nothing sent by the mod": async (game, assert) => {
    game.enterMap("test-field");
    game.setPlayer({ position: { x: 0, y: 0, z: 0 } });
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 2, y: 0, z: -2 } });
    await game.frames(3);
    const [box] = shapes(game, "box");
    const before = game.gfx.world.items().filter((i) => i.shape === box.id).map((e) => e.a.x);
    game.setActor("a", { position: { x: 6, y: 0, z: -2 } });
    await game.frames(2);
    const after = game.gfx.world.items().filter((i) => i.shape === box.id).map((e) => e.a.x);
    assert.ok(Math.min(...after) - Math.min(...before) > 3.9, "its edges moved 4 m with the enemy");
    assert.deepEqual(shapes(game, "box")[0].a, { x: -0.6, y: 0, z: -0.6 }, "its own points stay offsets from the actor");
  },

  "a ring around Hero and his marker, with his life": async (game, assert) => {
    game.enterMap("test-field");
    game.setPlayer({ position: { x: 1, y: 0, z: 2 }, life: 10, maxLife: 12 });
    await game.frames(2);
    const [ring] = shapes(game, "circle"), [marker] = shapes(game, "billboard");
    assert.equal(ring.radius, 1.8);
    assert.deepEqual(ring.a, { x: 1, y: 0, z: 2 });
    assert.equal(marker.text, "Hero 10/12");
    assert.ok(Math.abs(marker.a.y - 2.1) < 1e-9, "over his head");
    game.setPlayer({ position: { x: 4, y: 0, z: 2 } });
    await game.frames(1);
    assert.deepEqual(shapes(game, "circle")[0].a, { x: 4, y: 0, z: 2 }, "the ring moves with him");
    const text = game.gfx.world.items().find((i) => i.kind === "text");
    assert.equal(text?.text, "Hero 10/12");
    assert.equal(text?.background, 0x00000099);
  },

  "a box goes when its enemy leaves the range or is defeated": async (game, assert) => {
    game.enterMap("test-field");
    game.setPlayer({ position: { x: 0, y: 0, z: 0 } });
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8, position: { x: 0, y: 0, z: -5 } });
    game.setActor("b", { type: "Enemy_Keese", life: 2, maxLife: 2, position: { x: 1, y: 0, z: -5 } });
    await game.frames(3);
    assert.equal(shapes(game, "box").length, 2);
    game.setActor("a", { position: { x: 0, y: 0, z: -40 } });
    game.damage({ target: "b", hit: 2 });
    await game.frames(3);
    assert.equal(shapes(game, "box").length, 0);
  },
} satisfies Tests;
