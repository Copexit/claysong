// Worker Sum's tests, against the fake game. The fake game runs a worker's turns between the frame's rounds (in the
// game it is a host thread), so an answer arrives in the frame the request was made in, the same every run.

import type { FakeGame, Tests } from "claysong/testing";

// (the mod's own lines: its worker's are the mod's too, marked with the worker's number, and the second test reads them)
const texts = (game: FakeGame): string[] => game.logs.filter((l) => l.worker === undefined).map((l) => l.text);

export default {
  "answers each request, and a request the worker throws on is its error": async (game, assert) => {
    await game.frames(1);
    // (the game hands the mod a worker's answers first, then what went wrong, at the frame's together step; a fault
    // in a message is said so, with where it was thrown)
    const t = texts(game);
    assert.deepEqual(t.slice(0, 2), ["1 + ... + 1000 = 500500", "1 + ... + 100000 = 5000050000"]);
    assert.equal(t.length, 3);
    assert.ok(t[2].startsWith("the worker failed: fault in a message: RangeError: upTo must be a whole number of 1 or more, not -1"), t[2]);
    assert.deepEqual(game.faults, []);
  },

  "the worker's own log lines are its mod's, marked with its number": async (game, assert) => {
    await game.frames(1);
    assert.deepEqual(game.logs.filter((l) => l.worker !== undefined).map((l) => [l.worker, l.level, l.text]),
      [[1, "debug", "worker ready"]]);
  },
} satisfies Tests;
