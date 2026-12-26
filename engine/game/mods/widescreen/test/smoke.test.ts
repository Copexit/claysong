// Widescreen's smoke test, on the fake game (Longshot.exe mod test game/mods/widescreen): it starts with no fault, and
// its settings read back as set and are kept in the options file. Its layout is the Rust crate's tests.

import type { Tests } from "claysong/testing";

export default {
  "it starts, and its settings read back as set": async (game, assert) => {
    await game.frames(2);
    assert.deepEqual(game.faults, [], "no fault");
    assert.ok(game.menuRow("hud_layout"), "its row in the Insert menu");
    assert.equal(game.setting("ultrawide_menus"), 1);
    assert.equal(game.setting("hud_health_scale"), 100);
    game.setSetting("hud_health_scale", 110);
    await game.frames(1);
    assert.equal(game.setting("hud_health_scale"), 110);
    assert.equal(game.optionsLine("hud_health_scale"), "110", "kept in longshot_options.ini");
    assert.deepEqual(game.faults, [], "still no fault");
  },
} satisfies Tests;
