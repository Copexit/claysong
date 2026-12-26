// Discord Splits' tests, run with `Longshot.exe mod test` on the game's engine over a fake game. The mod names system/discord in its
// dependencies, so the fake game runs this checkout's system/discord beside it (game/mods/discord), as the game runs
// the one its build ships; game.systemMod("discord") reaches it, { off: true } is the player having switched it off.
// A fake Discord app (game.discord(): the fake game's own) answers at Discord's endpoint, as the Discord app on the PC
// does. Map names are made up: tests hold no game data.

import type { FakeGame, Tests } from "claysong/testing";

const fakeDiscord = (game: FakeGame) => game.discord();

/** s seconds of game frames, ten a second (the network's answers come at the frames after: frames of a whole second
 *  would make Discord's handshake, a frame each way, take longer than system/discord's 2 s wait for it) */
const seconds = (game: FakeGame, s: number) => game.frames(s * 10, { dt: 0.1 });
const texts = (game: FakeGame): string[] => game.logs.map((l) => l.text);
/** The player lets mods set the status (system/discord's "Let mods set my Discord status", off until they do) */
const allowed = (game: FakeGame) => game.systemMod("discord").setSetting("modsMaySet", true);

export default {
  "the split and the area in the Discord status, over Claysong's own, its clock from the split's start": async (game, assert) => {
    allowed(game);
    const d = fakeDiscord(game);
    await seconds(game, 16);   // (system/discord connects, and sends its own status)
    assert.equal(d.activities.length, 1);
    game.enterMap("test-field");
    await seconds(game, 16);   // (the area's own status went first, at the map's load: the split 15 s after it)
    assert.equal(d.last().details, "Speedrun: split 1");
    assert.equal(d.last().state, "test-field");
    const start = d.last().timestamps.start;   // (the game's start, 1700000000 in the fake game, and the 16 s before)
    assert.ok(start >= 1700000015 && start <= 1700000017, String(start));
    assert.equal(d.last().assets.large_image, "claysong", "the large picture stays the player's");
    game.enterMap("test-village");
    await seconds(game, 16);
    assert.equal(d.last().details, "Speedrun: split 2");
    assert.equal(d.last().state, "test-village");
    assert.deepEqual(texts(game), []);
    assert.ok(texts(game.systemMod("discord")).includes("Discord: the status is local/discord-status's now (priority 60)"));
  },

  "back on the title, it clears its status: Claysong's own again": async (game, assert) => {
    allowed(game);
    const d = fakeDiscord(game);
    await seconds(game, 1);
    game.enterMap("test-field");
    await seconds(game, 16);
    assert.equal(d.last().details, "Speedrun: split 1");
    game.toTitle();
    await seconds(game, 16);
    assert.notEqual(d.last().details, "Speedrun: split 1");
    assert.ok(texts(game.systemMod("discord")).includes("Discord: the status is its own again"));
  },

  "turned off in the Mods tab: system/discord drops its status by itself": async (game, assert) => {
    allowed(game);
    const d = fakeDiscord(game);
    await seconds(game, 1);
    game.enterMap("test-field");
    await seconds(game, 16);
    assert.equal(d.last().details, "Speedrun: split 1");
    await game.turnOff();
    await seconds(game, 16);
    assert.notEqual(d.last().details, "Speedrun: split 1");
  },

  "Discord not running: it says the status is kept for later (discord-not-running)": async (game, assert) => {
    allowed(game);
    await seconds(game, 1);
    game.enterMap("test-field");
    await seconds(game, 1);
    assert.deepEqual(texts(game), ["split 1: not shown (discord-not-running)"]);
  },

  "the Discord status switched off by the player: this mod still runs, and its calls are refused": async (game, assert) => {
    game.systemMod("discord", { off: true });
    await seconds(game, 1);
    game.enterMap("test-field");
    await seconds(game, 1);
    assert.deepEqual(game.faults, []);
    assert.deepEqual(texts(game), ["split 1: the Discord status is not there (not-running)"]);
  },

  "the player's Let mods set my Discord status off (as it is until they turn it on): it is told so": async (game, assert) => {
    fakeDiscord(game);
    await seconds(game, 2);
    game.enterMap("test-field");
    await seconds(game, 1);
    assert.deepEqual(texts(game), ["split 1: not shown (disabled-by-player)"]);
  },
} satisfies Tests;
