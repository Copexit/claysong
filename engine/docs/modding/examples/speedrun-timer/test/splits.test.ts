// Speedrun Timer's tests, run with `Longshot.exe mod test` on the game's engine over a fake game. Area names are made up: tests hold no
// game data. Most steps use a frame time of 0.25 s, which adds up exactly, so the splits are known to the hundredth.

import type { FakeGame, Tests } from "claysong/testing";

const texts = (game: FakeGame): string[] => game.logs.map((l) => l.text);
const quarter = { dt: 0.25 };

export default {
  "no splits on the title screen": async (game, assert) => {
    await game.frames(10);
    assert.deepEqual(texts(game), []);
  },

  "a split when the area changes, counting only play": async (game, assert) => {
    game.enterMap("area-a");
    await game.frames(4, quarter);                 // 1 s in play
    game.setState({ mode: "paused" });
    await game.frames(4, quarter);                 // paused: not counted
    game.setState({ mode: "play" });
    await game.frames(2, quarter);                 // 0.5 s more
    assert.deepEqual(texts(game), [], "no split while the area stays the same");

    game.setState({ mode: "loading", map: "area-b" });
    await game.frames(3, quarter);                 // the split closes as the next area starts loading
    assert.deepEqual(texts(game), ["split 1: area-a 1.50 s"]);

    game.setState({ mode: "play" });
    await game.frames(8, quarter);                 // 2 s in play
    game.setState({ mode: "movie" });
    await game.frames(2, quarter);                 // a movie: not counted
    game.enterMap("area-a");
    await game.frames(1, quarter);
    assert.deepEqual(texts(game), ["split 1: area-a 1.50 s", "split 2: area-b 2.00 s"]);
  },

  "the run's total and the time per area at the title screen": async (game, assert) => {
    game.enterMap("area-a");
    await game.frames(4, quarter);
    game.enterMap("area-b");
    await game.frames(2, quarter);
    game.enterMap("area-a");
    await game.frames(2, quarter);
    game.toTitle();
    await game.frames(1, quarter);
    assert.deepEqual(texts(game), [
      "split 1: area-a 1.00 s",
      "split 2: area-b 0.50 s",
      "split 3: area-a 0.50 s",
      "run: 3 splits, 2.00 s; area-a 1.50, area-b 0.50",
    ]);
  },

  "a second run starts again from split 1": async (game, assert) => {
    game.enterMap("area-a");
    await game.frames(2, quarter);
    game.toTitle();
    await game.frames(5, quarter);
    game.enterMap("area-c");
    await game.frames(4, quarter);
    game.enterMap("area-d");
    await game.frames(1, quarter);
    assert.deepEqual(texts(game).slice(2), ["split 1: area-c 1.00 s"]);
  },

  "real frame times add up": async (game, assert) => {
    game.enterMap("area-a");
    await game.frames(60);                         // 60 frames at the default 1/60 s
    await game.frames(30, { dt: 1 / 30 });         // and 30 slower ones
    game.enterMap("area-b");
    await game.frames(1);
    assert.deepEqual(texts(game), ["split 1: area-a 2.00 s"]);
  },

  "cannot start without state.read (frame needs none, update does)": async (game, assert) => {
    game.revoke("state.read");
    await assert.rejects(game.start(), /PermissionError: claysong\/game update\.on\(\)/);
  },

  "a build without the frame event refuses the subscription (so mod.toml requires it)": async (game, assert) => {
    game.removeFeature("game.frame");
    await assert.rejects(game.start(), /NotAvailableError: claysong\/game frame\.on\(\): this game build has no "game\.frame"/);
  },
} satisfies Tests;
