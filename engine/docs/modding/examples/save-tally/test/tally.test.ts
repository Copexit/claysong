// Save Tally's tests against the fake game: its storage through the game's save moments (saveGame, loadSlot,
// reload, copySlot, deleteSlot, toTitle; save.loaded fires for the loads) and a restart (game.fresh(): the game
// started again, its disk kept). The flag names are
// made up; in the fake game a flag exists once a test sets it.

import type { FakeGame, Tests } from "claysong/testing";

const FIRST = "example.first-goal";
const SECOND = "example.second-goal";
const allZero = (game: FakeGame) => game.setFlag(FIRST, 0).setFlag(SECOND, 0).setFlag("example.third-goal", 0);
const restart = (game: FakeGame) => game.fresh();

export default {
  "remembers when a goal was first done, and the save keeps it": async (game, assert) => {
    allZero(game).enterMap("test-room");
    await game.frames(2);
    game.setFlag(FIRST, 1);
    await game.frames(2);
    assert.deepEqual(game.storedData("save"), { firstDone: { [FIRST]: 3 } });
    assert.equal(game.storedData("save", 0), null, "nothing is committed before the game saves");
    game.saveGame(0);
    assert.deepEqual(game.storedData("save", 0), { firstDone: { [FIRST]: 3 } });
    assert.deepEqual(game.storedData("global"), { times: { [FIRST]: 1 } });
    assert.deepEqual(game.logs.map((l) => l.text),
      [`save-tally: ${FIRST} done at frame 3 (first done 1 time(s) on this PC)`]);
  },

  "a reload goes back to the last save; the global count does not": async (game, assert) => {
    allZero(game).enterMap("test-room");
    await game.frames(1);
    game.saveGame(0);
    game.setFlag(FIRST, 1);
    await game.frames(1);
    game.reload().setFlag(FIRST, 0);                 // the game went back to its save: the flag too
    await game.frames(1);
    assert.deepEqual(game.storedData("save"), {}, "what was done since the save went back with it");
    game.setFlag(FIRST, 1);
    await game.frames(1);
    assert.deepEqual(game.storedData("global"), { times: { [FIRST]: 2 } });
    assert.equal(game.logs.length, 2);
  },

  "each slot has its own, and copying or deleting a slot takes its data along": async (game, assert) => {
    allZero(game).setFlag(FIRST, 1).enterMap("test-room");
    await game.frames(1);
    game.saveGame(0);
    game.toTitle().loadSlot(1);                      // an empty slot: nothing done there yet
    assert.equal(game.saveSlot, 1);
    await game.frames(1);
    assert.deepEqual(Object.keys(game.storedData("save")?.firstDone ?? {}), [FIRST]);
    game.copySlot(0, 2).deleteSlot(0);
    assert.equal(game.storedData("save", 0), null);
    assert.deepEqual(game.storedData("save", 2), { firstDone: { [FIRST]: 1 } });
  },

  "the title screen has no playthrough": async (game, assert) => {
    allZero(game).setFlag(FIRST, 1).enterMap("test-room");
    await game.frames(1);
    game.toTitle();
    // (the title screen is seen at the game's next frame, when the stores leave the playthrough)
    await game.frames(1);
    assert.deepEqual(game.storedData("save"), {});
  },

  "save.loaded fires before update, once a slot's data is current": async (game, assert) => {
    game.seedStorage("save", { done: [FIRST] }, { dataVersion: 1, modVersion: "0.1.0", slot: 2 });
    allZero(game).enterMap("test-room");
    await game.frames(1);
    game.setFlag(FIRST, 1).loadSlot(2);              // the slot's playthrough had done it, in 0.1.0's shape
    await game.frames(1);
    // (migrated by the loaded listener before update, so update found FIRST in firstDone and counted nothing again)
    assert.deepEqual(game.storedData("save"), { firstDone: { [FIRST]: 0 } });
    assert.deepEqual(game.storedData("global"), {});
  },

  "the global count and the profile's setting survive a restart": async (game, assert) => {
    game.seedStorage("profile", { announce: false });
    allZero(game).setFlag(FIRST, 1).enterMap("test-room");
    await game.frames(1);
    game.saveGame(3);
    const again = restart(game);
    try {
      again.setFlag(FIRST, 1).setFlag(SECOND, 1).enterMap("test-room").loadSlot(3);
      await again.frames(1);
      assert.deepEqual(again.storedData("global"), { times: { [FIRST]: 1, [SECOND]: 1 } });
      assert.deepEqual(again.logs, [], "announce: false in the profile keeps it quiet");
    } finally {
      again.stop();
    }
  },

  "a save from version 0.1.0 is migrated": async (game, assert) => {
    game.seedStorage("save", { done: [SECOND] }, { dataVersion: 1, modVersion: "0.1.0", slot: 0 });
    allZero(game).setFlag(SECOND, 1).enterMap("test-room").loadSlot(0);
    await game.frames(1);
    assert.deepEqual(game.storedData("save"), { firstDone: { [SECOND]: 0 } });
    assert.deepEqual(game.logs, [], "a goal the old version saw is not counted again");
  },

  "a save from a newer version of the mod is left alone": async (game, assert) => {
    game.seedStorage("save", { firstDone: {} }, { dataVersion: 3, modVersion: "9.0.0", slot: 0 });
    allZero(game).enterMap("test-room").loadSlot(0);
    await assert.rejects(game.frames(1), /NewerDataError: .*9\.0\.0/);
    game.saveGame(0);
    assert.deepEqual(game.storedData("save", 0), { firstDone: {} }, "the newer data is never written over");
  },

  "storage is refused without its permission": async (game, assert) => {
    game.revoke("storage");
    allZero(game).setFlag(FIRST, 1).enterMap("test-room");
    await assert.rejects(game.frames(1), /PermissionError[^]*storage/);
  },
} satisfies Tests;
