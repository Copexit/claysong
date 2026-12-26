// Text speed and size's tests, on the fake game (Longshot.exe mod test game/mods/text; cargo test -p modtool runs them
// too): its rows and their lines in longshot_options.ini, and the numbers each choice publishes for its rules, as the
// native mod had them. The rules themselves are game-sites' test (program/tests.rs, this rules.toml on written hits).

import type { Tests } from "claysong/testing";
import { INSTANT, sizeScale, speedScale } from "../src/text.ts";

export default {
  "the rows are the menu's, with their keys, kept in the options file": async (game, assert) => {
    await game.frames(1);
    const speed = game.menuRow("text_speed");
    const size = game.menuRow("text_size");
    assert.ok(speed && size, "both rows in the Insert menu");
    assert.deepEqual([speed!.tab, speed!.order], ["gameplay", 320]);
    assert.deepEqual([size!.tab, size!.order], ["gameplay", 330]);
    assert.ok(speed!.presetExempt && size!.presetExempt, "the quality presets leave them alone");
    game.setSetting("text_speed", 2);
    await game.frames(1);
    assert.equal(game.optionsLine("text_speed"), "2", "kept as text_speed= in longshot_options.ini");
  },

  "each choice's number is the native mod's": async (_game, assert) => {
    assert.deepEqual([0, 1, 2, 3, 9, -1].map(speedScale), [1, 2, 4, INSTANT, INSTANT, 1]);
    assert.deepEqual([0, 1, 2, 3, 4, 5, -1].map(sizeScale), [1, 1.1, 1.25, 1.5, 1.75, 1, 1]);
  },
} satisfies Tests;
