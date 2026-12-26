// Sepia Photo's tests, against the fake game: game.gfx.effects is what the renderer would draw (each effect's shader, point,
// params by name and switch), game.gfx.report() plays the renderer.

import type { FakeGame, Tests } from "claysong/testing";

const press = async (game: FakeGame) => {
  game.input.holdKey("F7");
  await game.frames(1);
  game.input.releaseKey("F7");
  await game.frames(1);
};

export default {
  "F7 puts the sepia effect on the picture after the upscale, with the settings' params": async (game, assert) => {
    await press(game);
    assert.equal(game.gfx.effects.length, 1);
    const [e] = game.gfx.effects;
    assert.equal(e.shader, "effects/sepia.glsl");
    assert.equal(e.at, "afterUpscale");
    assert.equal(e.enabled, true);
    assert.ok(Math.abs(e.params.amount[0] - 0.8) < 1e-9 && Math.abs(e.params.vignette[0] - 0.4) < 1e-9, JSON.stringify(e.params));
    assert.deepEqual(e.params.tint, [1.07, 0.74, 0.43]);
    assert.deepEqual(game.logs.map((l) => l.text), ["sepia: on"]);
  },

  "a setting changed while it is on reaches the shader; the others keep theirs": async (game, assert) => {
    await press(game);
    game.setSetting("amount", 50);
    await game.frames(1);
    const [e] = game.gfx.effects;
    assert.ok(Math.abs(e.params.amount[0] - 0.5) < 1e-9);
    assert.deepEqual(e.params.tint, [1.07, 0.74, 0.43]);
  },

  "F7 again takes it off": async (game, assert) => {
    await press(game);
    await press(game);
    assert.equal(game.gfx.effects.length, 0);
    assert.deepEqual(game.logs.map((l) => l.text), ["sepia: on", "sepia: off"]);
  },

  "what the renderer says of it is the handle's info()": async (game, assert) => {
    await press(game);
    game.gfx.report(game.gfx.effects[0], { state: "stopped", reason: "over its GPU time budget", gpuMs: 3.1 });
    assert.deepEqual(game.gfx.info(game.gfx.effects[0].id),
      { at: "afterUpscale", enabled: true, state: "stopped", reason: "over its GPU time budget", gpuMs: 3.1 });
  },
} satisfies Tests;
