// Camera centering's smoke test, on the fake game (Longshot.exe mod test game/mods/camera-centering): it starts with
// no fault, and its setting reads back as set and is kept in the options file under its old key. Its hook is the Rust
// crate's tests.

import type { Tests } from "claysong/testing";

export default {
  "it starts, and its setting reads back as set": async (game, assert) => {
    await game.frames(2);
    assert.deepEqual(game.faults, [], "no fault");
    assert.ok(game.menuRow("disable_camera_centering"), "its row in the Insert menu");
    assert.equal(game.setting("disable_camera_centering"), false);
    game.setSetting("disable_camera_centering", true);
    await game.frames(1);
    assert.equal(game.setting("disable_camera_centering"), true);
    assert.equal(game.optionsLine("disable_camera_centering"), "1", "kept in longshot_options.ini");
    assert.deepEqual(game.faults, [], "still no fault");
  },
} satisfies Tests;
