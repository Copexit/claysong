// Sprint and walk's smoke test, on the fake game (Longshot.exe mod test game/mods/sprint-walk): it starts with no
// fault, and its settings read back as set and are kept in the options file. Its machine is the Rust crate's tests.

import type { Tests } from "claysong/testing";

export default {
  "it starts, and its settings read back as set": async (game, assert) => {
    await game.frames(2);
    assert.deepEqual(game.faults, [], "no fault");
    assert.ok(game.menuRow("walk_speed"), "its row in the Insert menu");
    assert.equal(game.setting("walk_speed"), 45);
    assert.equal(game.setting("sprint"), false);
    game.setSetting("walk_speed", 60).setSetting("sprint", true);
    await game.frames(1);
    assert.equal(game.setting("walk_speed"), 60);
    assert.equal(game.setting("sprint"), true);
    assert.equal(game.optionsLine("walk_speed"), "60", "kept in longshot_options.ini");
    assert.deepEqual(game.faults, [], "still no fault");
  },
} satisfies Tests;
