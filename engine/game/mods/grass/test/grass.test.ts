// Grass's tests in the real game (python -I scripts/dev.py game-tests game/mods/grass): Grass distance's factor
// follows the setting on the six scaled words, none at Game's, kept in the options file. It
// needs grass's own Rust code running, which the fake game of `Longshot.exe mod test` has not (it holds the built-in Rust
// mods' manifests, not their code): there it is reported skipped. What runs without the game is the crate's own
// tests (src/tests.rs: the reach, the hooks, the row).

import type { Tests } from "claysong/testing";

const WORDS = [
  ["383a566958350efe", 75, false],
  ["b612216258832b9c", 75, false],
  ["43ec86f35fd937b9", 46, true],
  ["43ec86f35fd937b9", 47, true],
  ["8a8304edb7bdf4bf", 46, true],
  ["8a8304edb7bdf4bf", 47, true],
];

export default {
  "Grass distance's factor follows the setting": { game: true, run: async (game, assert) => {
    await game.frames(2);
    assert.deepEqual(game.faults, [], "no fault");
    assert.ok(game.menuRow("grass_distance"), "its row in the Insert menu");
    assert.equal(game.setting("grass_distance"), 0);
    assert.deepEqual(game.gfx.constants, [], "Game's: no hook, nothing copied");
    for (const [choice, factor] of [[3, 4], [1, 2], [2, 3]]) {
      game.setSetting("grass_distance", choice);
      await game.frames(2);
      const mine = game.gfx.constants.filter((c) => c.owner === "system/grass");
      assert.deepEqual(
        mine.map((c) => [c.program, c.word, c.reciprocal]).sort(),
        [...WORDS].sort(),
        `${factor}x: the radius and both programs' fades: ${JSON.stringify(game.gfx.constants)} ${JSON.stringify(game.faults)}`,
      );
      assert.ok(mine.every((c) => c.buffer === 3 && c.factor === factor), `${factor}x: each word's factor`);
    }
    assert.equal(game.optionsLine("grass_distance"), "2", "kept in longshot_options.ini");
    game.setSetting("grass_distance", 0);
    await game.frames(2);
    assert.deepEqual(game.gfx.constants, [], "Game's again: the hooks released");
    assert.deepEqual(game.faults, [], "still no fault");
  } },

} satisfies Tests;
