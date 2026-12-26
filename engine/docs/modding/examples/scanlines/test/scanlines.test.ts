// Scanlines' tests, against the fake game: game.gfx.effects is what the renderer would draw, an output effect with its
// passes, each pass's image, inputs, params and the params the renderer fills.

import type { Tests } from "claysong/testing";

export default {
  "it is an output effect of two passes, the raster at 240 lines capped at half the output": async (game, assert) => {
    await game.frames(1);
    assert.equal(game.gfx.effects.length, 1);
    const [e] = game.gfx.effects;
    assert.equal(e.at, "output");
    assert.equal(e.hdr, true);
    const [raster, lines] = e.passes ?? [];
    assert.equal(raster.shader, "effects/raster.glsl");
    assert.deepEqual(raster.size, { lines: 240, maxScale: 0.5 });
    assert.deepEqual(raster.inputs, [{ from: "picture", filter: "linear", edge: "clamp" }]);
    assert.deepEqual(raster.fills, ["SourceSize", "OutputSize"]);
    assert.equal(lines.size, null);
    assert.deepEqual(lines.inputs, [
      { from: "previous", filter: "nearest", edge: "black" },
      { from: "picture", filter: "linear", edge: "clamp" },
    ]);
    assert.deepEqual(lines.fills, ["SourceSize", "OutputSize", "hdr", "paperWhite"]);
    assert.ok(Math.abs(lines.params.strength[0] - 0.6) < 1e-9, JSON.stringify(lines.params));
  },

  "the strength reaches the second pass; the lines make the effect again": async (game, assert) => {
    await game.frames(1);
    game.setSetting("strength", 30);
    await game.frames(1);
    assert.ok(Math.abs((game.gfx.effects[0].passes ?? [])[1].params.strength[0] - 0.3) < 1e-9);
    const first = game.gfx.effects[0].id;
    game.setSetting("lines", 1);
    await game.frames(1);
    assert.equal(game.gfx.effects.length, 1);
    assert.notEqual(game.gfx.effects[0].id, first);
    assert.deepEqual((game.gfx.effects[0].passes ?? [])[0].size, { lines: 480, maxScale: 0.5 });
  },

  "the before/after setting moves the effect's split, and 0 takes it off": async (game, assert) => {
    await game.frames(1);
    assert.equal(game.gfx.effects[0].split, null);
    game.setSetting("compare", 40);
    await game.frames(1);
    assert.ok(Math.abs((game.gfx.effects[0].split ?? 0) - 0.4) < 1e-6);
    game.setSetting("compare", 0);
    await game.frames(1);
    assert.equal(game.gfx.effects[0].split, null);
  },
} satisfies Tests;
