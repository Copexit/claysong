// Site Event's tests, against the fake game: its sites.toml as the build reads it (game.sites), the site reached as the
// game's threads would (game.sites.reach: a worker site's visits are told at the next frame).

import type { FakeGame, Tests } from "claysong/testing";

const infos = (game: FakeGame) => game.logs.filter((l) => l.level === "info").map((l) => l.text);

export default {
  "the visits of a worker site are told at the next frame, and counted each second": async (game, assert) => {
    await game.frames(1);
    game.sites.reach("letterStep", { anim: 0x85001000 });
    game.sites.reach("letterStep", { anim: 0x85001000 });
    game.sites.reach("letterStep", { anim: 0x85002000 });
    await game.frames(60);
    assert.deepEqual(infos(game), ["letters stepped 3 times in 2 text panes"]);
    await game.frames(60);
    assert.deepEqual(infos(game), ["letters stepped 3 times in 2 text panes"]);
  },

  "a worker site answers nothing and changes nothing": async (game, assert) => {
    await game.frames(1);
    assert.deepEqual(game.sites.reach("letterStep", { anim: 1 }), { answer: false, args: null });
  },

  "a game not built with the site says so, and nothing listens": async (game, assert) => {
    game.sites.notBuilt("letterStep", "not found in this game's code");
    await game.frames(1);
    assert.equal(game.logs[0].text, "letterStep is not in this game: letterStep: not found in this game's code");
    assert.equal(game.sites.reach("letterStep", { anim: 1 }).off, true);
  },
} satisfies Tests;
