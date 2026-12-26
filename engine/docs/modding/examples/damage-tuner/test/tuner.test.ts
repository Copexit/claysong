// Damage Tuner's tests, against the fake game: game.damage() deals a hit the way the game does where it writes a life,
// with the rules the game was given (from the frame after the mod sets them), and game.rules shows them.

import type { Tests } from "claysong/testing";

export default {
  "the rules reach the game at the end of the first frame": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    assert.equal(game.damage({ hit: 4 }).life, 8);   // (the mod has not run a frame yet: the game's own hit)
    await game.frames(1);
    assert.equal(game.rules.length, 3);
    game.setPlayer({ life: 12 });
    assert.deepEqual(game.damage({ hit: 4 }), { life: 10, hit: 2 });   // halved
  },

  "Hero's hits are doubled, others' are not": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    game.setActor("octorok", { type: "Enemy_Octorok", life: 8, maxLife: 8 });
    await game.frames(1);
    assert.equal(game.damage({ target: "octorok", hit: 2, sourceKind: "player" }).life, 4);
    assert.equal(game.damage({ target: "octorok", hit: 1, sourceKind: "other" }).life, 3);
  },

  "no hit takes more than two hearts": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(1);
    assert.deepEqual(game.damage({ hit: 40 }), { life: 4, hit: 8 });   // 40 halved is 20, held to 8
  },

  "a changed setting changes the rules from the next frame": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(1);
    game.setSetting("taken", 0).setSetting("cap", false);
    await game.frames(1);
    assert.equal(game.rules.length, 2);
    assert.deepEqual(game.damage({ hit: 6 }), { life: 12, hit: 0 });
    assert.ok(game.logs.some((l) => l.text === "tuned: Hero takes x0 and deals x2"));
  },

  "the same settings again make no new rules": async (game, assert) => {
    await game.frames(3);
    assert.equal(game.rulesPublished, 1);
    assert.equal(game.logs.filter((l) => l.text.startsWith("tuned")).length, 1);
  },

  "the rules go when the mod stops": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    await game.frames(1);
    game.stop();
    // (the mod stops at the game's next step, and its rules are taken back at that frame's end)
    await game.frames(1);
    assert.deepEqual(game.rules, []);
    assert.equal(game.damage({ hit: 4 }).life, 8);
  },
} satisfies Tests;
