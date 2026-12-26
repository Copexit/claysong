// Enemy HUD's tests, against the fake game: actors a test places (game.setActor) are spawned at the next frame's serial
// point, after update, so the HUD (read at update) shows them a frame later.

import type { FakeGame, Tests } from "claysong/testing";

const hudText = (game: FakeGame) => game.ui.text();

export default {
  "lists the enemies with health, not the others": async (game, assert) => {
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8 });
    game.setActor("b", { type: "Npc_Mido", life: 4, maxLife: 4 });
    game.setActor("c", { type: "Enemy_Keese", life: null, maxLife: null });
    await game.frames(2);
    assert.equal(hudText(game), "Octorok 8 / 8 0 defeated");
  },

  "a low enemy is danger, and a defeat is counted once": async (game, assert) => {
    game.enterMap("test-field").setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8 });
    await game.frames(2);
    game.damage({ target: "a", hit: 6 });
    await game.frames(2);
    // (the kit's Badge: a box of the tone's colour around its text)
    const badge = game.ui.nodes().find((n) => n.kind === "Box" && n.children?.[0]?.text === "2 / 8");
    assert.ok(badge, "the badge");
    assert.deepEqual(game.ui.look(badge!).background, game.ui.color("$danger"));
    game.damage({ target: "a", hit: 6 });
    await game.frames(3);
    assert.equal(hudText(game), "1 defeated");
    assert.deepEqual(game.logs.map((l) => l.text), ["defeated Enemy_Octorok (1 so far)"]);
  },

  "a filtered event hears its type only": async (game, assert) => {
    // (the game has actors in a map only: on the title screen, where it starts, there are none)
    game.enterMap("test-field");
    game.setActor("o", { type: "Enemy_Octorok", life: 8, maxLife: 8 });
    game.setActor("big", { type: "Enemy_BigOcto", life: 64, maxLife: 64 });
    await game.frames(1);
    assert.equal(game.logs.length, 1);
    assert.match(game.logs[0].text, /^a Big Octo appeared \(\d+\.\d+\)$/);
  },

  "an enemy removed leaves the list": async (game, assert) => {
    // (the game has actors in a map only: on the title screen, where it starts, there are none)
    game.enterMap("test-field");
    game.setActor("a", { type: "Enemy_Octorok", life: 8, maxLife: 8 }).setActor("k", { type: "Enemy_Keese", life: 2 });
    await game.frames(2);
    // (two actors first seen in one frame are listed in the order the game's update set gives them, by their
    // addresses: either may come first)
    assert.ok(["Octorok 8 / 8 Keese 2 0 defeated", "Keese 2 Octorok 8 / 8 0 defeated"].includes(hudText(game)),
      hudText(game));
    game.removeActor("a");
    await game.frames(2);
    assert.equal(hudText(game), "Keese 2 0 defeated");
  },

  "without actors.read the mod cannot start": async (game, assert) => {
    game.revoke("actors.read");
    await assert.rejects(game.frames(1), /PermissionError/);
  },
} satisfies Tests;
