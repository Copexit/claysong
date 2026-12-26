// Shadows' smoke test, on the fake game (Longshot.exe mod test game/mods/shadows): it starts with no fault, and its
// settings read back as set and are kept in the options file. Its hooks are the Rust crate's tests (tests/).

import type { Tests } from "claysong/testing";

export default {
  "it starts, and its settings read back as set": async (game, assert) => {
    await game.frames(2);
    assert.deepEqual(game.faults, [], "no fault");
    assert.ok(game.menuRow("shadow_resolution"), "its row in the Insert menu");
    assert.equal(game.setting("shadow_resolution"), 0);
    assert.equal(game.setting("shadow_steady_fit"), 1);
    // (the renderer's part, for the run alone: the biases as the renderer had them, the tree shadows' smoothing off)
    assert.equal(game.setting("character_shadow_bias"), "250000,0");
    assert.equal(game.setting("sun_shadow_bias"), "");
    assert.equal(game.setting("tree_shadow_smoothing"), 0);
    assert.equal(game.setting("tree_shadow_radius"), 0);
    game.setSetting("shadow_resolution", 2);
    await game.frames(1);
    assert.equal(game.setting("shadow_resolution"), 2);
    assert.equal(game.optionsLine("shadow_resolution"), "2", "kept in longshot_options.ini");
    assert.deepEqual(game.faults, [], "still no fault");
  },
} satisfies Tests;
