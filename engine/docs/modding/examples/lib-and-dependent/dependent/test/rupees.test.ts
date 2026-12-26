// Example Dependent's tests, run with `Longshot.exe mod test` on the game's engine over a fake game. The dependent imports
// "mod:local/example-lib", so each test runs the library beside it (game.addMod, from its folder), or a stand-in for it
// (game.fakeMod), as the game would: the resolver loads the library first, and keeps this mod off without it (checked
// against the resolver by tests/mod_vectors/resolve.json; tests/test_mod_examples.py checks those cases use these
// manifests).

import type { AddedFakeMod, FakeGame, Tests } from "claysong/testing";

const texts = (game: FakeGame | AddedFakeMod): string[] => game.logs.map((l) => l.text);
const withLib = (game: FakeGame): AddedFakeMod => game.addMod("../lib");

export default {
  "runs after the library, which it names in its dependencies": async (game, assert) => {
    const lib = withLib(game);
    assert.deepEqual(game.manifest.dependencies, ["local/example-lib >= 1.1.0"]);
    await game.frames(3);
    assert.deepEqual(game.faults, []);
    assert.deepEqual(texts(lib), ["example-lib ready: 1 helper"]);
  },

  "logs each gain and spend, not the rupees Hero starts with": async (game, assert) => {
    withLib(game);
    game.enterMap("test-shop").setPlayer({ rupees: 20, maxRupees: 99 });
    await game.frames(2);
    game.setPlayer({ rupees: 25 });
    await game.frames(2);
    game.setPlayer({ rupees: 24 });
    await game.frames(1);
    game.setPlayer({ rupees: 4 });
    await game.frames(1);
    assert.deepEqual(texts(game), ["+5 rupees (25 / 99)", "-1 rupee (24 / 99)", "-20 rupees (4 / 99)"]);
  },

  "the line is logged in the frame of the change: the library answers at that frame's serial phase": async (game, assert) => {
    withLib(game);
    game.enterMap("test-shop").setPlayer({ rupees: 20, maxRupees: 99 });
    await game.frames(1);
    game.setPlayer({ rupees: 21 });
    await game.frames(1);
    assert.deepEqual(game.logs.map((l) => [l.frame, l.text]), [[2, "+1 rupee (21 / 99)"]]);
  },

  "hears the library's event, and says so every tenth count": async (game, assert) => {
    withLib(game);
    game.enterMap("test-shop").setPlayer({ rupees: 0, maxRupees: 99 });
    await game.frames(1);
    for (let i = 1; i <= 10; i++) {
      game.setPlayer({ rupees: i });
      await game.frames(1);
    }
    // (the event is heard in the same serial phase as the tenth answer: it was emitted while the library counted)
    assert.deepEqual(texts(game).filter((t) => t.startsWith("example-lib has")), ["example-lib has counted 10 times"]);
    assert.equal(texts(game).length, 11);
  },

  "a stand-in for the library: what it is called with": async (game, assert) => {
    const lib = game.fakeMod("local/example-lib", {
      exports: { count: (n: number, one: string, many: string) => `${n} ${Math.abs(n) === 1 ? one : many}!` },
    });
    game.enterMap("test-shop").setPlayer({ rupees: 20, maxRupees: 99 });
    await game.frames(1);
    game.setPlayer({ rupees: 23 });
    await game.frames(1);
    assert.deepEqual(lib.calls, [{ caller: "local/example-dependent", name: "count", args: [3, "rupee", "rupees"] }]);
    assert.deepEqual(texts(game), ["+3 rupees! (23 / 99)"]);
  },

  "with the library stopped, a call is refused and says why": async (game, assert) => {
    withLib(game);
    game.enterMap("test-shop").setPlayer({ rupees: 20, maxRupees: 99 });
    await game.frames(1);
    game.mod("local/example-lib")!.stop();
    game.setPlayer({ rupees: 25 });
    await game.frames(1);
    assert.equal(game.logs.length, 1);
    assert.equal(game.logs[0].level, "warn");
    assert.equal(game.logs[0].text,
      "example-lib: local/example-lib is not running (not installed, off, failed or stopped)");
  },

  "starts again after the title screen": async (game, assert) => {
    withLib(game);
    game.enterMap("test-shop").setPlayer({ rupees: 20, maxRupees: 99 });
    await game.frames(1);
    game.toTitle();
    await game.frames(1);
    game.enterMap("test-shop").setPlayer({ rupees: 50, maxRupees: 99 });
    await game.frames(1);
    assert.deepEqual(texts(game), []);
  },

  "without player.state.maxRupees the line leaves the wallet out, rather than showing a 0": async (game, assert) => {
    withLib(game);
    game.removeFeature("player.state.maxRupees");
    game.enterMap("test-shop").setPlayer({ rupees: 20, maxRupees: 99 });
    await game.frames(2);
    game.setPlayer({ rupees: 25 });
    await game.frames(1);
    assert.deepEqual(texts(game), ["+5 rupees (25)"]);
  },

  "without player.state.rupees the rupees read null, which is why mod.toml requires it": async (game, assert) => {
    withLib(game);
    game.removeFeature("player.state.rupees");
    game.enterMap("test-shop").setPlayer({ rupees: 20, maxRupees: 99 });
    await game.frames(1);
    game.setPlayer({ rupees: 30 });
    await game.frames(1);
    assert.deepEqual(texts(game), []);
  },
} satisfies Tests;
