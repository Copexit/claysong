// Rock Guard's tests, against the fake game: game.damage() deals a hit as the game does, with `source` (the key of
// what hit) and `owner` (who threw it; left out, the source itself: a blow). The types are the test's own actors'.

import type { Tests } from "claysong/testing";

export default {
  "an Octorok's rock takes half, another's thrown rock does not": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    game.setActor("octorok", { type: "Enemy_Octorok", life: 4, maxLife: 4 });
    game.setActor("brute", { type: "Enemy_Moblin", life: 4, maxLife: 4 });
    game.setActor("rock", { type: "TestRock" });
    await game.frames(1);
    assert.equal(game.damage({ hit: 4, source: "rock", owner: "octorok" }).life, 10);   // halved
    assert.equal(game.damage({ hit: 4, source: "rock", owner: "brute" }).life, 6);     // the game's
    assert.equal(game.damage({ hit: 2, source: "octorok" }).life, 5);                   // its own blow: halved
    assert.equal(game.damage({ hit: 2 }).life, 3);                                      // a fall: nobody
  },

  "the log says what hit and who threw it": async (game, assert) => {
    game.enterMap("test-field").setPlayer({ life: 12, maxLife: 12 });
    game.setActor("Player", { type: "Player", life: 12, maxLife: 12 });   // (Hero in the actors' list, for damaged)
    game.setActor("octorok", { type: "Enemy_Octorok", life: 4, maxLife: 4 });
    game.setActor("rock", { type: "TestRock" });
    await game.frames(1);
    game.damage({ hit: 4, source: "rock", owner: "octorok" });
    await game.frames(1);
    assert.ok(game.logs.some((l) => l.text === "Hero took 2 from TestRock, thrown by Enemy_Octorok"));
  },
} satisfies Tests;
