// Colour Filter's tests, against the fake game: game.gfx.effects is what the renderer would draw, the output effect's
// one pass with its params and the params the renderer fills.

import type { Tests } from "claysong/testing";

const near = (a: number, b: number) => Math.abs(a - b) < 1e-6;

export default {
  "it is one output effect, in nits in HDR, its params as the settings' defaults": async (game, assert) => {
    await game.frames(1);
    assert.equal(game.gfx.effects.length, 1);
    const [e] = game.gfx.effects;
    assert.equal(e.at, "output");
    assert.equal(e.hdr, true);
    assert.equal(e.split, null);
    const [pass] = e.passes ?? [];
    assert.equal(pass.shader, "effects/grade.glsl");
    assert.deepEqual(pass.fills, ["OutputSize", "hdr", "paperWhite"]);
    const p = pass.params;
    assert.ok(near(p.exposure[0], 0) && near(p.contrast[0], 1) && near(p.saturation[0], 1), JSON.stringify(p));
    assert.ok(near(p.look[0], 0) && near(p.lookAmount[0], 1) && near(p.vignette[0], 0), JSON.stringify(p));
    assert.ok(p.tint.every((v: number) => near(v, 1)), JSON.stringify(p.tint));
  },

  "a setting changed reaches the pass, with no new effect": async (game, assert) => {
    await game.frames(1);
    const first = game.gfx.effects[0].id;
    game.setSetting("look", 2);
    game.setSetting("saturation", 50);
    game.setSetting("exposure", -1);
    game.setSetting("tint", "#ff8000");
    await game.frames(1);
    assert.equal(game.gfx.effects.length, 1);
    assert.equal(game.gfx.effects[0].id, first);
    const p = (game.gfx.effects[0].passes ?? [])[0].params;
    assert.ok(near(p.look[0], 2) && near(p.saturation[0], 0.5) && near(p.exposure[0], -1), JSON.stringify(p));
    assert.ok(near(p.tint[0], 1) && near(p.tint[1], 128 / 255) && near(p.tint[2], 0), JSON.stringify(p.tint));
  },

  "the before/after setting moves the split, and 0 takes it off": async (game, assert) => {
    await game.frames(1);
    game.setSetting("compare", 50);
    await game.frames(1);
    assert.ok(near(game.gfx.effects[0].split ?? 0, 0.5));
    game.setSetting("compare", 0);
    await game.frames(1);
    assert.equal(game.gfx.effects[0].split, null);
  },
} satisfies Tests;
