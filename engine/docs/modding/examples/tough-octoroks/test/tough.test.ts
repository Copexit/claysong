// Tough Octoroks' tests against the fake game: the patch the content stage writes as a file of the mod's.

import type { FakeContent, FakeGame, Tests } from "claysong/testing";

function content(game: FakeGame): FakeContent {
  if (!game.content)
    throw new Error("no content stage ran");
  return game.content;
}

export default {
  "the patch is written as the mod's patches/ file": async (game, assert) => {
    await game.start();
    assert.equal(content(game).error, null);
    const p = content(game).outputs["patches/patch-0.json"];
    if (typeof p !== "object")
      throw new Error("no patch file");
    assert.equal(p.target, "Life/LifeParameters/Enemy_Octorok.game__life__LifeParameters.bgyml");
    assert.deepEqual(p.ops, [{ op: "set", path: "MaxLife", value: 12 }]);
  },
} satisfies Tests;
