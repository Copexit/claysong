// Memory Viewer's tests, against the fake game's memory (game.memory: lib/fake-unsafe.js). Nothing here is the game's: the
// parts and their bytes are made up.

import type { FakeGame, Tests } from "claysong/testing";

const lines = (game: FakeGame) => game.ui.findAll(/^[0-9a-f]{10}$/).map((n) => n.text);
const button = (game: FakeGame, text: string) => game.ui.find({ kind: "Pressable", text });

export default {
  "shows the first part, 16 bytes a line, and reads it again each frame": async (game, assert) => {
    game.memory.map(0x84000000, Array.from({ length: 256 }, (_, i) => i), { kind: "data" });
    await game.frames(1);
    assert.deepEqual(lines(game).slice(0, 2), ["0084000000", "0084000010"]);
    assert.ok(game.ui.find(/^00 01 02 03/));
    game.memory.poke(0x84000000, [0xab]);
    await game.frames(2);
    assert.ok(game.ui.find(/^ab 01 02 03/));
  },

  "an address typed in moves the view, and past the part's end the read is refused": async (game, assert) => {
    game.memory.map(0x84000000, 256);
    await game.frames(1);
    game.ui.submit(game.ui.find({ kind: "TextInput" }), "84000080");
    await game.frames(2);
    assert.equal(lines(game)[0], "0084000080");
    game.ui.activate(button(game, "On"));
    await game.frames(2);
    assert.ok(game.ui.find("Refused: unmapped at 0x84000100"));
  },

  "Claysong's own memory is refused too": async (game, assert) => {
    game.memory.map(0x01000000, 256, { kind: "system" });
    await game.frames(1);
    assert.ok(game.ui.find("0 parts of the game's memory"));
    assert.ok(game.ui.find("Refused: unmapped at 0x0"));
    game.ui.submit(game.ui.find({ kind: "TextInput" }), "1000000");
    await game.frames(2);
    assert.ok(game.ui.find("Refused: system at 0x1000000"));
  },

} satisfies Tests;
