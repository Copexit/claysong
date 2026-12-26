// Colour vision's tests, on the fake game (Longshot.exe mod test game/mods/colour-vision; cargo test -p modtool runs
// them too): the output effect it makes for each mode, what the Rust mod it replaced made (one pass in nits, full
// floats, after the CRT filter), its row in the Insert menu and its line in longshot_options.ini. The pixels, normal and
// HDR, are tests/test_output_fx_parity.py's and test_colour_vision.py's (the same shader).

import type { FakeGame, Tests } from "claysong/testing";
import { MODES, ORDER, modeOf, options } from "../src/correct.ts";

const effects = (game: FakeGame) => game.gfx.effects.filter((e) => e.at === "output");

export default {
  "off by default: no effect": async (game, assert) => {
    await game.frames(2);
    assert.equal(effects(game).length, 0);
  },

  "each mode is one pass in nits, in full floats, after the CRT filter": async (game, assert) => {
    await game.frames(1);
    for (let m = 1; m < MODES.length; m++) {
      game.setSetting("colour_vision", m);
      await game.frames(1);
      const all = effects(game);
      assert.equal(all.length, 1);
      const [e] = all;
      assert.equal(e.hdr, true, "corrected in nits while the game presents HDR, Native included");
      assert.equal(e.nitsFormat, "rgba32f", "for PQ-code parity with the renderer's old pass");
      assert.equal(e.order, ORDER);
      assert.ok(ORDER > -10, "after the CRT filter's (-10)");
      const [pass] = e.passes ?? [];
      assert.equal((e.passes ?? []).length, 1);
      assert.equal(pass.shader, "effects/correct.glsl");
      assert.equal(pass.size, null);
      assert.deepEqual(pass.inputs, [{ from: "picture", filter: "linear", edge: "clamp" }]);
      assert.deepEqual(pass.params.mode, [m]);
      assert.deepEqual(pass.fills, ["OutputSize", "hdr"]);
    }
  },

  "a new mode is a param of the same effect; Off takes it away": async (game, assert) => {
    game.setSetting("colour_vision", 1);
    await game.frames(1);
    const first = effects(game)[0].id;
    game.setSetting("colour_vision", 3);
    await game.frames(1);
    assert.equal(effects(game)[0].id, first);
    assert.deepEqual((effects(game)[0].passes ?? [])[0].params.mode, [3]);
    game.setSetting("colour_vision", 0);
    await game.frames(1);
    assert.equal(effects(game).length, 0);
  },

  "the row is where the menu had it, kept in the options file": async (game, assert) => {
    await game.frames(1);
    const row = game.menuRow("colour_vision");
    assert.ok(row);
    assert.deepEqual([row!.tab, row!.section, row!.order], ["graphics", "accessibility", 0]);
    assert.ok(row!.presetExempt);
    game.setSetting("colour_vision", 2);
    await game.frames(1);
    assert.equal(game.optionsLine("colour_vision"), "2");
    assert.equal(game.menuRow("colour_vision")!.text, "Deutan (red-green)");
  },

  "a player's colour_vision= line is its setting": async (game, assert) => {
    game.setOptionsLine("colour_vision", "3");
    await game.frames(1);
    assert.deepEqual((effects(game)[0].passes ?? [])[0].params.mode, [3]);
  },

  "turned off, its effect goes": async (game, assert) => {
    game.setSetting("colour_vision", 1);
    await game.frames(1);
    await game.turnOff();
    await game.frames(1);
    assert.equal(effects(game).length, 0);
  },

  "the modes, out of range too": async (_game, assert) => {
    assert.equal(modeOf(0), null);
    assert.equal(modeOf(1), 1);
    assert.equal(modeOf(3), 3);
    assert.equal(modeOf(4), null);
    assert.equal(modeOf(-2), null);
    assert.deepEqual(options(2).passes[0].params, { mode: 2 });
  },
} satisfies Tests;
