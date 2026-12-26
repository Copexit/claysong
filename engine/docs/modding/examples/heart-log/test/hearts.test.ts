// Heart Log's tests, run with `Longshot.exe mod test` on the game's engine over a fake game (it compiles them, and src/, on the fly). Map
// names are made up: tests hold no game data.

import type { FakeGame, Tests } from "claysong/testing";

const hearts = (game: FakeGame): string[] => game.logs.filter((l) => l.text.startsWith("hearts:")).map((l) => l.text);

export default {
  "loads quietly": async (game, assert) => {
    await game.start();
    assert.deepEqual(game.logs, []);
  },

  "says nothing about hearts on the title screen": async (game, assert) => {
    await game.frames(5);
    assert.deepEqual(hearts(game), []);
  },

  "logs the hearts once, then when they change": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(3);
    game.setPlayer({ life: 10 });
    await game.frames(3);
    assert.deepEqual(hearts(game), ["hearts: 3 / 3", "hearts: 2.5 / 3"]);
  },

  "starts again after the title screen": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(1);
    game.toTitle();
    await game.frames(1);
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(1);
    assert.deepEqual(hearts(game), ["hearts: 3 / 3", "hearts: 3 / 3"]);
  },

  "cannot subscribe without state.read": async (game, assert) => {
    game.revoke("state.read");
    await assert.rejects(game.start(), /PermissionError: claysong\/game update\.on\(\) needs the permission "state\.read"/);
  },
} satisfies Tests;
