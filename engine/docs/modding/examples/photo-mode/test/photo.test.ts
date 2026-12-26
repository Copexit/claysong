// Photo Mode's tests, against the fake game: game.camera.view is the view the game would draw, game.input.gameReads what
// Hero reads, game.claims who holds what.

import type { FakeGame, Tests } from "claysong/testing";

/** The view the game would draw (there is a camera in every test here). */
function view(game: FakeGame) {
  const v = game.camera.view;
  if (!v)
    throw new Error("no camera view");
  return v;
}

const enter = async (game: FakeGame) => {
  game.enterMap("Field");   // (in play: the game is held still there, not on the title screen)
  game.camera.set({ position: { x: 0, y: 2, z: 5 }, target: { x: 0, y: 2, z: 0 }, fov: 50 });
  // (the game's camera is watched from the mod's first frame, and its view is known from the frame after: P is
  // pressed once it is)
  await game.frames(1);
  game.input.holdKey("P");
  await game.frames(1);
  game.input.releaseKey("P");
  await game.frames(1);
};

export default {
  "P takes the camera where it is, and the controller from Hero": async (game, assert) => {
    await enter(game);
    const v = view(game);
    assert.equal(v.overridden, true);
    assert.deepEqual(v.position, { x: 0, y: 2, z: 5 });
    assert.ok(Math.abs(v.target.z - 4) < 1e-9 && Math.abs(v.target.x) < 1e-9, JSON.stringify(v.target));
    assert.deepEqual(game.claims, { camera: "local/photo-mode", "input.pad": "local/photo-mode" });
    game.input.setPad({ buttons: { a: true }, left: { x: 0, y: 1 } });
    await game.frames(1);
    assert.equal(game.input.gameReads.buttons.a, false);
    assert.deepEqual(game.input.gameReads.left, { x: 0, y: 0 });
    assert.deepEqual(game.logs.map((l) => l.text), ["photo mode: on"]);
  },

  "the left stick flies forward, the D-pad's up narrows the view": async (game, assert) => {
    await enter(game);
    game.input.setPad({ left: { x: 0, y: 1 }, buttons: { dpadUp: true } });
    await game.frames(31, { dt: 1 / 30 });   // (the stick is read after the first frame's update: 30 frames of flight)
    const v = view(game);
    assert.ok(Math.abs(v.position.z - 1) < 1e-6, "flew 4 m toward -z: " + JSON.stringify(v.position));
    assert.ok(Math.abs((v.fov ?? NaN) - 20) < 1e-6, "30 degrees a second narrower: " + v.fov);
  },

  "the D-pad's right rolls the view": async (game, assert) => {
    await enter(game);
    game.input.setPad({ buttons: { dpadRight: true } });
    await game.frames(31, { dt: 1 / 30 });
    assert.ok(Math.abs(view(game).roll - 45) < 1e-6, "45 degrees a second: " + view(game).roll);
  },

  "O saves a picture, I takes four tiles twice the screen's size": async (game, assert) => {
    await enter(game);
    game.input.holdKey("O");
    await game.frames(1);
    game.input.releaseKey("O");
    await game.frames(2);
    assert.ok(game.logs.some((l) => /^photo mode: saved .*photo-\d+\.png$/.test(l.text)), JSON.stringify(game.logs));
    game.input.holdKey("I");
    await game.frames(1);
    game.input.releaseKey("I");
    await game.frames(1);
    assert.deepEqual(view(game).lens, { zoom: 2, x: -0.25, y: 0.25 }, "the top left tile first");
    await game.frames(4 * (20 + 3) + 2);   // (each tile: its settling, then its picture taken before the next)
    const tiles = game.logs.filter((l) => l.text.startsWith("photo mode: tile")).map((l) => l.text.split(" ")[3]);
    assert.deepEqual(tiles, ["r0c0", "r0c1", "r1c0", "r1c1"]);
    assert.equal(view(game).lens, null, "the lens taken away after the last");
  },

  "the mouse turns it while it holds the camera": async (game, assert) => {
    await enter(game);
    game.input.movePointer(-523.6, 0);   // (pi/2 at 0.003 a count: to the left)
    await game.frames(2);
    const v = view(game);
    assert.ok(Math.abs(v.target.x - -1) < 1e-3 && Math.abs(v.target.z - 5) < 1e-3, JSON.stringify(v.target));
  },

  "P again gives everything back": async (game, assert) => {
    await enter(game);
    game.input.holdKey("P");
    await game.frames(1);
    assert.equal(view(game).overridden, false);
    assert.deepEqual(game.claims, {});
    game.input.setPad({ buttons: { a: true } });
    await game.frames(1);
    assert.equal(game.input.gameReads.buttons.a, true);
  },

  "it holds the game still and hides the HUD, and gives both back": async (game, assert) => {
    await enter(game);
    assert.equal(game.paused, true);
    assert.equal(game.hudHidden, true);
    game.input.holdKey("P");
    await game.frames(1);
    assert.equal(game.paused, false);
    assert.equal(game.hudHidden, false);
  },

  "a game build without the pause or the HUD's hide: it flies all the same": async (game, assert) => {
    game.allowPause(false).allowHideHud(false);
    await enter(game);
    assert.equal(view(game).overridden, true);
    assert.equal(game.paused, false);
    assert.equal(game.hudHidden, false);
    assert.deepEqual(game.logs.map((l) => l.text), ["photo mode: on"]);
  },

  "another mod's camera: refused, and the mod faults instead of flying": async (game, assert) => {
    game.claimHeldBy("camera", "someone/first-person");
    game.camera.set({ position: { x: 0, y: 2, z: 5 }, target: { x: 0, y: 2, z: 0 } });
    // (the view is known from the frame after the mod's first, as enter() waits for)
    await game.frames(1);
    game.input.holdKey("P");
    await assert.rejects(game.frames(1), /ClaimError.*someone\/first-person/s);
    assert.equal(view(game).overridden, false);
  },
} satisfies Tests;
