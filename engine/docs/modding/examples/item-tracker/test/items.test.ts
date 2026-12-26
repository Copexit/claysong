// Item Tracker's tests, against the fake game. The placement ids and map names are made up; item names are the game's
// own actor names, as docs/dev/reference/items.md lists them.

import type { FakeGame, Tests } from "claysong/testing";

const lines = (game: FakeGame, level = "info") => game.logs.filter((l) => l.level === level).map((l) => l.text);
const CHEST = "00a1b2c3d4e5f607";
const POT = "1111222233334444";

export default {
  "logs a check at the next frame, with its map and id": async (game, assert) => {
    game.enterMap("test-field");
    await game.frames(1);
    game.checkPlace(CHEST);
    assert.equal(lines(game).filter((l) => l.startsWith("check")).length, 0, "not before the frame");
    await game.frames(1);
    assert.deepEqual(lines(game).filter((l) => l.startsWith("check")), [`check 1: test-field/${CHEST}`]);
  },

  "a place the game resets is not logged": async (game, assert) => {
    game.enterMap("test-field");
    // (the game's watch of the checked places takes its first copy at the mod's first frame: a place checked before
    // then is in that copy, never told, so the places are checked after it)
    await game.frames(1);
    game.checkPlace(POT, { resets: true }).checkPlace(CHEST);
    await game.frames(1);
    assert.deepEqual(lines(game).filter((l) => l.startsWith("check")), [`check 1: test-field/${CHEST}`]);
  },

  "logs each item with its reason, several in one frame in their order": async (game, assert) => {
    game.enterMap("test-field");
    await game.frames(1);
    game.takeItem("Item_Bomb", 5).takeItem("Item_DekuNut", 10, "bought");
    await game.frames(1);
    assert.deepEqual(lines(game).filter((l) => l.startsWith("item")), [
      "item 1: 5 x Item_Bomb (pickedUp)",
      "item 2: 10 x Item_DekuNut (bought)",
    ]);
  },

  "a check and its item are two events": async (game, assert) => {
    game.enterMap("test-field");
    await game.frames(1);
    game.checkPlace(CHEST).takeItem("Item_Arrow_Normal", 10);
    await game.frames(1);
    assert.deepEqual(lines(game).slice(-2), [`check 1: test-field/${CHEST}`, "item 1: 10 x Item_Arrow_Normal (pickedUp)"]);
  },

  "says what Hero holds at the first frame in play, once": async (game, assert) => {
    game.setHeld("Item_Bomb", 7).setHeld("Item_Melody_SariaSong", 1);
    await game.frames(3);   // (the title: nothing)
    game.enterMap("test-field");
    await game.frames(3);
    assert.deepEqual(lines(game).filter((l) => l.startsWith("holding")),
      ["holding: Item_Bomb 7, Item_Arrow_Normal 0, Item_DekuNut 0, Item_Melody_SariaSong 1"]);
  },

  "without checks in the build it says so and still logs items": async (game, assert) => {
    game.removeFeature("items.checked");
    game.enterMap("test-field");
    game.takeItem("Item_Bomb");
    await game.frames(2);
    assert.deepEqual(lines(game, "warn"), ["item-tracker: this game build cannot see checks; only items are logged"]);
    assert.ok(lines(game).includes("item 1: 1 x Item_Bomb (pickedUp)"));
  },

  "cannot start without items.read": async (game, assert) => {
    game.revoke("items.read");
    await assert.rejects(game.start(), /PermissionError: .*items\.read/);
  },
} satisfies Tests;
