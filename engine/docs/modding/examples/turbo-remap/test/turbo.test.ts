// Turbo Remap's tests, against the fake game: the player's pad and keys are scripted, and game.input.gameReads is what
// the game reads after the mod's filter, its consumed buttons and its presses.

import type { Tests } from "claysong/testing";

export default {
  "L and R together reach the game as ZL": async (game, assert) => {
    game.input.setPad({ buttons: { l: true, r: true } });
    await game.frames(1);
    assert.equal(game.input.gameReads.buttons.zl, true);
    assert.equal(game.input.gameReads.buttons.l, false);
    assert.equal(game.input.gameReads.buttons.r, false);
  },

  "L alone is L": async (game, assert) => {
    game.input.setPad({ buttons: { l: true } });
    await game.frames(1);
    assert.equal(game.input.gameReads.buttons.l, true);
    assert.equal(game.input.gameReads.buttons.zl, false);
  },

  "the D-pad's down flips the left stick": async (game, assert) => {
    game.input.setPad({ buttons: { dpadDown: true }, left: { x: 0.75, y: 0.5 } });
    await game.frames(1);
    assert.deepEqual(game.input.gameReads.left, { x: -0.75, y: 0.5 });
    assert.equal(game.input.gameReads.buttons.dpadDown, false);
  },

  "turbo by its key taps A eight times a second, and rumbles once": async (game, assert) => {
    game.input.holdKey("T");
    await game.frames(60, { dt: 1 / 60 });
    assert.equal(game.input.presses.length, 8);
    assert.ok(game.input.presses.every((p) => p.button === "a" && p.seconds === 0.06));
    assert.deepEqual(game.input.rumbles.map((r) => [r.strength, r.seconds]), [[0.3, 0.1]]);
    game.input.releaseKey("T");
    await game.frames(30);
    assert.equal(game.input.presses.length, 8);
    assert.deepEqual(game.logs.map((l) => l.text), ["turbo: on", "turbo: off"]);
  },

  "turbo by ZL+ZR keeps the chord from the game": async (game, assert) => {
    game.input.setPad({ buttons: { zl: true, zr: true } });
    await game.frames(2);
    assert.equal(game.input.gameReads.buttons.zl, false);
    assert.equal(game.input.gameReads.buttons.zr, false);
    assert.equal(game.input.gameReads.buttons.a, true);   // (the first tap, held 0.06 s)
  },

  "without input.write, the filter cannot be set: the mod does not start": async (game, assert) => {
    game.revoke("input.write");
    await assert.rejects(game.frames(1), /input\.write/);
  },
} satisfies Tests;
