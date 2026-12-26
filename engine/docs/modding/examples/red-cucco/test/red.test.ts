// Red Cucco's tests against the fake game: the content stage's names and the files the game would make of its skin.
// UNCONFIRMED in the game: that the copy shows the mod's image (docs/dev/reference/assets.md, what a game run must confirm).

import type { FakeContent, FakeGame, Tests } from "claysong/testing";

const WORD = "Mf949833e";   // (the FNV-1a 32 of "local/red-cucco")
const RED = `Animal_${WORD}_RedCucco`;

function content(game: FakeGame): FakeContent {
  if (!game.content)
    throw new Error("no content stage ran");
  return game.content;
}

export default {
  "the red cucco is a copy of the game's, with a model project of its own": async (game, assert) => {
    await game.start();
    assert.equal(content(game).error, null);
    assert.equal(content(game).names.RedCucco, RED);
    assert.equal(content(game).outputs[`packs/${RED}.txt`], `claysong content pack 1\nname ${RED}\nfrom Animal_Cucco\n`
      + `component ModelInfoRef packs/${RED}/ModelInfoRef.json\nskin-model ${WORD}_RedCucco\n`
      + `skin Mt_Body_Animal_Cucco_Alb auto skins/${RED}/0.png\n`);
  },

  "its image goes to the game's step that makes the skin": async (game, assert) => {
    await game.start();
    assert.deepEqual(content(game).outputs[`skins/${RED}/0.png`], { from: "skins/red_body.png" });
    const mi = content(game).outputs[`packs/${RED}/ModelInfoRef.json`];
    assert.ok(typeof mi === "object" && JSON.stringify(mi.ops) === JSON.stringify(
      [{ op: "set", path: "ModelProjectName", value: `${WORD}_RedCucco` }]));
  },

  "it is placed in Forest Village": async (game, assert) => {
    await game.start();
    assert.ok(game.logs.some((l) => l.text.startsWith(`content: ${RED} at 0x`)));
  },
} satisfies Tests;
