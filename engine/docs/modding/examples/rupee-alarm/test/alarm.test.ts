// Rupee Alarm's tests against the fake game: its settings changed as the player changes them, the optional permission
// asked for and answered, its timers in real and game time, and a hot reload that keeps what it was told.

import type { FakeGame, Tests } from "claysong/testing";

const texts = (game: FakeGame) => game.logs.filter((l) => l.level !== "debug").map((l) => l.text);

export default {
  "tells once when the wallet passes the amount": async (game, assert) => {
    game.enterMap("test-room").setPlayer({ rupees: 150 });
    await game.frames(2);
    assert.deepEqual(texts(game), []);
    game.setPlayer({ rupees: 210 });
    await game.frames(3);
    assert.deepEqual(texts(game), ["Spend some rupees! (210 rupees, past 200)"]);
  },

  "a setting the player changes applies at once": async (game, assert) => {
    game.enterMap("test-room").setPlayer({ rupees: 150 });
    await game.frames(1);
    game.setSetting("threshold", 100);
    await game.frames(2);
    assert.deepEqual(texts(game), ["Spend some rupees! (150 rupees, past 100)"]);
    assert.throws(() => game.setSetting("threshold", 105), /not one of the setting's values/);
  },

  "every 30 seconds, in real time, when chosen": async (game, assert) => {
    game.setSetting("style", 1).enterMap("test-room").setPlayer({ rupees: 300 });
    await game.frames(2);
    await game.frames(31, { dt: 1 });   // (31 seconds, a second a frame)
    assert.equal(texts(game).length, 2);
  },

  "the badge asks for ui.hud, and is turned off when it is not granted": async (game, assert) => {
    await game.frames(1);
    game.setSetting("badge", true);
    await game.frames(1);
    assert.deepEqual(game.prompts.map((p) => p.permission), ["ui.hud"]);
    game.answer(false);
    await game.frames(2);
    assert.equal(game.setting("badge"), false);
    assert.deepEqual(texts(game), ["no badge: the ui.hud permission was not granted"]);
  },

  "a hot reload keeps what it told": async (game, assert) => {
    game.enterMap("test-room").setPlayer({ rupees: 250 });
    await game.frames(2);
    await game.hotReload();
    await game.frames(2);
    assert.equal(texts(game).length, 1, "told once, not again after the reload");
    assert.equal(game.reloads, 1);
  },
} satisfies Tests;
