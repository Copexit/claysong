// Example Library's tests, run with `Longshot.exe mod test` on the game's engine over a fake game. The helper is a plain function, so
// the tests import it directly too: by its built name, ../src/format.js, which is src/format.ts until the build.
// Calls from another mod are tested with the dependent beside it (game.addMod), and the library's event with a
// stand-in that only listens (game.fakeMod).

import type { Tests } from "claysong/testing";
import { count } from "../src/format.ts";

export default {
  "says it is ready when it loads": async (game, assert) => {
    await game.start();
    assert.deepEqual(game.logs.map((l) => l.text), ["example-lib ready: 1 helper"]);
  },

  "needs no permission": async (game, assert) => {
    game.revoke("state.read");
    await game.frames(3);
    assert.equal(game.logs.length, 1);
    assert.deepEqual(game.faults, []);
  },

  "count picks the word": (game, assert) => {
    assert.equal(count(0, "rupee", "rupees"), "0 rupees");
    assert.equal(count(1, "rupee", "rupees"), "1 rupee");
    assert.equal(count(-1, "rupee", "rupees"), "-1 rupee");
    assert.equal(count(20, "rupee", "rupees"), "20 rupees");
  },

  "counts for the mods that call it, and says so in its event": async (game, assert) => {
    const dependent = game.addMod("../dependent");
    const ear = game.fakeMod("local/ear").on("local/example-lib:counted", () => {});
    game.enterMap("test-shop").setPlayer({ rupees: 20, maxRupees: 99 });
    await game.frames(1);
    game.setPlayer({ rupees: 25 });
    await game.frames(1);
    game.setPlayer({ rupees: 24 });
    await game.frames(1);
    assert.deepEqual(ear.heard.map((h) => h.data), [{ total: 1 }, { total: 2 }]);
    assert.deepEqual(ear.heard.map((h) => h.from), ["local/example-lib", "local/example-lib"]);
    assert.deepEqual(dependent.logs.map((l) => l.text), ["+5 rupees (25 / 99)", "-1 rupee (24 / 99)"]);
  },
} satisfies Tests;
