// Flag Tracker's tests, run with `Longshot.exe mod test` on the game's engine over a fake game. The flag names are the mod's own made-up
// ones; in the fake game a flag exists once a test sets it (game.setFlag).

import type { FakeGame, Tests } from "claysong/testing";

const FIRST = "example.first-goal";
const SECOND = "example.second-goal";
const THIRD = "example.third-goal";

const lines = (game: FakeGame, level: string): string[] => game.logs.filter((l) => l.level === level).map((l) => l.text);
const allZero = (game: FakeGame): FakeGame => game.setFlag(FIRST, 0).setFlag(SECOND, 0).setFlag(THIRD, 0);

export default {
  "reports the progress at the first frame": async (game, assert) => {
    allZero(game).setFlag(SECOND, 1);
    await game.frames(1);
    assert.deepEqual(lines(game, "info"), ["flags: 1 / 3"]);
    assert.deepEqual(lines(game, "warn"), []);
  },

  "reports each change once, and when all are done": async (game, assert) => {
    allZero(game);
    await game.frames(2);
    game.setFlag(FIRST, 1);
    await game.frames(3);
    game.setFlag(SECOND, 5).setFlag(THIRD, 1);    // a counter above 0 is done too; two changes in one frame
    await game.frames(3);
    assert.deepEqual(lines(game, "info"), [
      "flags: 0 / 3",
      "flags: 1 / 3 (+example.first-goal)",
      "flags: 3 / 3 (+example.second-goal +example.third-goal), all done",
    ]);
  },

  "a flag set back to 0 is reported as undone": async (game, assert) => {
    allZero(game).setFlag(FIRST, 1);
    await game.frames(1);
    game.setFlag(FIRST, 0);
    await game.frames(1);
    assert.deepEqual(lines(game, "info"), ["flags: 1 / 3", "flags: 0 / 3 (-example.first-goal)"]);
  },

  "a name the build's list lacks is said once and counts as not done": async (game, assert) => {
    game.setFlag(FIRST, 1).setFlag(SECOND, 0);    // THIRD never set: not in the fake build's list
    await game.frames(5);
    assert.deepEqual(lines(game, "warn"), ["flag-tracker: not in this build's flag list: example.third-goal"]);
    assert.deepEqual(lines(game, "info"), ["flags: 1 / 3"]);
    game.setFlag(THIRD, 1);                       // (a fake build's list grows when a test sets a flag)
    await game.frames(1);
    assert.deepEqual(lines(game, "info"), ["flags: 1 / 3", "flags: 2 / 3 (+example.third-goal)"]);
  },

  "flags are read on the title screen too": async (game, assert) => {
    allZero(game);
    await game.frames(1);
    game.enterMap("test-room");
    game.setFlag(FIRST, 1);
    await game.frames(1);
    game.toTitle();
    game.setFlag(FIRST, 0);
    await game.frames(1);
    assert.equal(lines(game, "info").length, 3);
  },

  "without game.flags it says so once and stays quiet": async (game, assert) => {
    game.removeFeature("game.flags");
    allZero(game).setFlag(FIRST, 1);
    assert.equal(game.hasFeature("game.flags.get"), false, "removing a namespace removes its members");
    await game.frames(5);
    assert.deepEqual(game.logs.map((l) => l.text), ["flag-tracker: this game build cannot read flags; tracking is off"]);
    assert.deepEqual(game.faults, []);
  },

  "without game.flags.get alone it is off too": async (game, assert) => {
    game.removeFeature("game.flags.get");
    allZero(game).setFlag(FIRST, 1);
    await game.frames(3);
    assert.deepEqual(lines(game, "warn"), ["flag-tracker: this game build cannot read flags; tracking is off"]);
    assert.deepEqual(lines(game, "info"), []);
  },

  "cannot start without state.read": async (game, assert) => {
    game.revoke("state.read");
    await assert.rejects(game.start(), /PermissionError: .*state\.read/);
  },
} satisfies Tests;
