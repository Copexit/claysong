// Chest Swap's tests, against the fake game: game.dropFor(location, item) is what a placement whose own drop is `item`
// gives, with the rewards the game was last given (from the frame after the mod adds them).

import type { Tests } from "claysong/testing";

export default {
  "the swaps reach the game at the end of the first frame": async (game, assert) => {
    await game.start();
    assert.equal(game.dropFor("ForestFolkForest/00a1b2c3d4e5f607", "Item_Rupee_Blue"), "Item_Rupee_Blue");
    await game.frames(1);
    assert.equal(game.dropFor("ForestFolkForest/00a1b2c3d4e5f607", "Item_Rupee_Blue"), "Item_Bomb");
    assert.equal(game.dropFor("0123456789ABCDEF", "Item_Arrow"), "Obj_Heart_Piece");   // (the id alone names the place)
    assert.equal(game.dropFor("ForestFolkForest/1111111111111111", "Item_Arrow"), "Item_Arrow");   // (another: its own)
    assert.deepEqual(game.logs.map((l) => l.text), ["2 places swapped"]);
  },

  "the mod holds the claim items.rewards": async (game, assert) => {
    await game.frames(1);
    assert.equal(game.claims["items.rewards"], "local/chest-swap");
  },

  "another mod holding the claim: ClaimError at the start": async (game, assert) => {
    game.claimHeldBy("items.rewards", "other/randomizer");
    await assert.rejects(game.frames(1), /ClaimError/);
  },

  "the rewards go when the mod stops": async (game, assert) => {
    await game.frames(1);
    game.stop();
    // (the mod stops at the game's next step, and its rewards are taken back at that frame's end)
    await game.frames(1);
    assert.equal(game.dropFor("ForestFolkForest/00a1b2c3d4e5f607", "Item_Rupee_Blue"), "Item_Rupee_Blue");
    assert.deepEqual(game.rewards, {});
  },
} satisfies Tests;
