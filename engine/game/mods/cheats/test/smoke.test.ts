// Cheats' smoke test, on the fake game (Longshot.exe mod test game/mods/cheats): it starts with no fault, its rows are
// on the Debug tab's Cheats page, and its settings read back as set. Its tools themselves are the Rust crate's tests.

import type { Tests } from "claysong/testing";

export default {
  "it starts, its rows are the Cheats page's, and its settings read back": async (game, assert) => {
    await game.frames(2);
    assert.deepEqual(game.faults, [], "no fault");
    assert.equal(game.menuRow("debug_tools")?.tab, "cheats");
    assert.equal(game.setting("debug_tools"), false, "Enable cheats: off at first");
    assert.equal(game.setting("movement_speed"), 0);
    game.setSetting("debug_tools", true).setSetting("movement_speed", 2);
    await game.frames(1);
    assert.equal(game.setting("debug_tools"), true);
    assert.equal(game.setting("movement_speed"), 2);
    assert.deepEqual(game.faults, [], "still no fault");
  },
} satisfies Tests;
