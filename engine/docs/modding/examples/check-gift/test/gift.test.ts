// Check Gift's tests, against the fake game: the grant's queue, its key, and a save loaded after a grant.

import type { FakeGame, Tests } from "claysong/testing";

const gifts = (game: FakeGame) => game.logs.filter((l) => l.text.startsWith("gave")).map((l) => l.text);
const A = "00a1b2c3d4e5f607";
const B = "0123456789abcdef";

export default {
  "a check gives a bomb, reported the frame after it is given": async (game, assert) => {
    game.enterMap("test-field");
    // (the game's watch of the checked places takes its first copy at the mod's first frame: a place checked before
    // then is in that copy, never told, so the places are checked after it)
    await game.frames(1);
    game.checkPlace(A);
    await game.frames(1);   // (the check is seen and granted; the grant is given after this frame's events)
    assert.deepEqual(gifts(game), []);
    assert.equal(game.grants[0].state, "given");
    await game.frames(1);
    assert.deepEqual(gifts(game), [`gave 1 x Item_Bomb for test-field/${A} (0 waiting)`]);
    await game.frames(1);   // (the grant's Promise: settled given at the frame after granted)
    assert.ok(game.logs.some((l) => l.text === `arrived for test-field/${A}`));
  },

  "the same place checked again gives nothing more": async (game, assert) => {
    game.enterMap("test-field");
    // (the game's watch of the checked places takes its first copy at the mod's first frame: a place checked before
    // then is in that copy, never told, so the places are checked after it)
    await game.frames(1);
    // (in the game a lasting place is checked once: it is checked again only once a save from before the check is
    // loaded, its flag 0 there. The load gives the bomb again itself, as the grant was not saved: the second check
    // then finds the key known, and gives nothing more)
    game.saveGame(0);
    game.checkPlace(A);
    await game.frames(2);
    game.loadSlot(0);
    await game.frames(2);
    const before = gifts(game).length;
    game.checkPlace(A);
    await game.frames(2);
    assert.equal(gifts(game).length, before);
    assert.ok(game.logs.some((l) => l.text === `already given for test-field/${A}`));
  },

  "nothing is given outside play, and it waits": async (game, assert) => {
    game.enterMap("test-field");
    // (the game's watch of the checked places takes its first copy at the mod's first frame: a place checked before
    // then is in that copy, never told, so the places are checked after it)
    await game.frames(1);
    game.checkPlace(A).checkPlace(B);
    game.setState({ mode: "movie" });
    await game.frames(3);
    assert.deepEqual(gifts(game), []);
    assert.equal(game.grants.filter((g) => g.state === "queued").length, 2);
    game.setState({ mode: "play" });
    await game.frames(3);   // (one a frame)
    assert.equal(gifts(game).length, 2);
  },

  "a save loaded before the game saved gives it again; after a save it does not": async (game, assert) => {
    game.enterMap("test-field");
    // (the game's watch of the checked places takes its first copy at the mod's first frame: a place checked before
    // then is in that copy, never told, so the places are checked after it)
    await game.frames(1);
    game.checkPlace(A);
    await game.frames(2);
    game.loadSlot(0);   // (the save does not have the bomb)
    await game.frames(2);
    assert.equal(gifts(game).length, 2, "given again");
    // (the save is seen at the next frame's poll, before the load: in the game a load never comes in the save's frame)
    game.saveGame(0);
    await game.frames(1);
    game.loadSlot(0);
    await game.frames(2);
    assert.equal(gifts(game).length, 2, "in the save now");
  },

  "a place the game resets gives nothing": async (game, assert) => {
    game.enterMap("test-field");
    // (the game's watch of the checked places takes its first copy at the mod's first frame: a place checked before
    // then is in that copy, never told, so the places are checked after it)
    await game.frames(1);
    game.checkPlace(B, { resets: true });
    await game.frames(3);
    assert.deepEqual(game.grants, []);
  },

  "a grant without items.grant is refused, in the listener that asks": async (game, assert) => {
    game.revoke("items.grant");
    await game.start();   // (subscribing needs items.read only)
    game.enterMap("test-field");
    // (the game's watch of the checked places takes its first copy at the mod's first frame: a place checked before
    // then is in that copy, never told, so the places are checked after it)
    await game.frames(1);
    game.checkPlace(A);
    await assert.rejects(game.frames(1), /PermissionError: .*items\.grant/);
  },
} satisfies Tests;
