// Rupee Rain's tests, run with `Longshot.exe mod test` on the game's engine over a fake game. The switch and the map are made up: tests
// hold no game data. With dt 0.25 a drop falls every second frame (0.5 s), the first at once.

import type { FakeGame, Tests } from "claysong/testing";

const SWITCH = "example.rupee-rain";
const rain = (game: FakeGame, rupees = 10) =>
  game.enterMap("test-field").setPlayer({ rupees }).setFlag(SWITCH, 1, { kind: "bool" });

export default {
  "does nothing while the switch is off": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ rupees: 10 }).setFlag(SWITCH, 0, { kind: "bool" });
    await game.frames(10, { dt: 0.25 });
    assert.equal(game.flag("PlayerStatus.CurrentRupee"), 10);
    assert.deepEqual(game.writes, []);
  },

  "rains 5 rupees every half second while the switch is on": async (game, assert) => {
    rain(game);
    await game.frames(4, { dt: 0.25 });
    assert.equal(game.flag("PlayerStatus.CurrentRupee"), 20);
    assert.deepEqual(game.writes.map((w) => [w.call, w.before, w.value, w.result]),
      [["player.set", 10, 15, "ok"], ["player.set", 15, 20, "ok"]]);
    assert.deepEqual(game.logs.map((l) => l.text), ["rupee rain: on"]);
  },

  "stops when the switch goes off": async (game, assert) => {
    rain(game);
    await game.frames(2, { dt: 0.25 });
    game.setFlag(SWITCH, 0, { kind: "bool" });
    await game.frames(6, { dt: 0.25 });
    assert.equal(game.flag("PlayerStatus.CurrentRupee"), 15);
    assert.deepEqual(game.logs.map((l) => l.text), ["rupee rain: on", "rupee rain: off"]);
  },

  "fills the wallet to 999, never past it, and turns its switch off": async (game, assert) => {
    rain(game, 997);
    await game.frames(4, { dt: 0.25 });
    assert.equal(game.flag("PlayerStatus.CurrentRupee"), 999);
    assert.equal(game.flag(SWITCH), 0);
    assert.deepEqual(game.writes.map((w) => [w.call, w.flag, w.value, w.result]),
      [["player.set", "PlayerStatus.CurrentRupee", 999, "ok"], ["game.flags.set", SWITCH, 0, "ok"]]);
    assert.equal(game.logs.at(-1)?.text, "rupee rain: the wallet is full (999), switching off");
  },

  "waits outside play: no write is tried in the pause menu": async (game, assert) => {
    rain(game).setState({ mode: "paused" });
    await game.frames(4, { dt: 0.25 });
    assert.deepEqual(game.writes, []);
    game.setState({ mode: "play" });
    await game.frames(1, { dt: 0.25 });
    assert.equal(game.flag("PlayerStatus.CurrentRupee"), 15);
  },

  "a write lands after update: the frame that wrote still reads the old count": async (game, assert) => {
    rain(game);
    await game.frames(1, { dt: 0.25 });
    assert.equal(game.writes[0].before, 10, "read in the frame that wrote");
    assert.equal(game.flag("PlayerStatus.CurrentRupee"), 15, "made by the end of that frame");
  },

  "a build without player.set keeps the mod off (its manifest requires it)": async (game, assert) => {
    game.removeFeature("player.set");
    assert.equal(game.hasFeature("player.set"), false);
    // (the game would not start it; the fake game shows what the mod would meet: NotAvailableError at its first drop)
    rain(game);
    await assert.rejects(game.frames(1), /NotAvailableError: claysong\/player set\(\): this game build has no "player\.set"/);
  },

  "cannot write without state.write": async (game, assert) => {
    game.revoke("state.write");
    rain(game);
    await assert.rejects(game.frames(1), /PermissionError: claysong\/player set\(\) needs the permission "state\.write"/);
    assert.equal(game.flag("PlayerStatus.CurrentRupee"), 10);
  },
} satisfies Tests;
