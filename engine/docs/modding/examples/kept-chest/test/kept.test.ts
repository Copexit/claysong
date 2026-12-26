// Kept Chest's tests against the fake game: the content stage's flag list patch holds the chest's key, saved.

import type { FakeContent, FakeGame, Tests } from "claysong/testing";

function content(game: FakeGame): FakeContent {
  if (!game.content)
    throw new Error("no content stage ran");
  return game.content;
}

export default {
  "the chest's done flag is put in the game's list, saved": async (game, assert) => {
    await game.start();
    assert.equal(content(game).error, null);
    const list = content(game).outputs["patches/flags.json"];
    if (typeof list !== "object")
      throw new Error("no flags patch");
    assert.equal(list.flags?.length, 1, "one key: the chest is placed for the child only");
    const [f] = list.flags ?? [];
    assert.equal(f.kind, "bool64");
    assert.equal(f.saved, true);
    assert.ok(/^0x[0-9a-f]{16}$/.test(f.name), `its key is the placement's id (${f.name})`);
    assert.ok(game.logs.some((l) => l.text === `the chest's saved flag: ${f.name}`), "the module was given that key");
  },
} satisfies Tests;
