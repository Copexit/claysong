// Seven Rupee's tests, run with `Longshot.exe mod test` on the game's engine over a fake game: the content stage's names and files, then the
// grant by the item's id. The fake RomFS is the test's own (names only).

import type { ContentPatch, FakeContent, FakeGame, Tests } from "claysong/testing";

const WORD = "M37444242";   // (the FNV-1a 32 of "local/seven-rupee")
const RUPEE = `Obj_${WORD}_Rupee7`;
const POT = `Obj_${WORD}_LuckyPot`;

/** What the content stage made (after start(): the mod has a content module). */
function content(game: FakeGame): FakeContent {
  if (!game.content)
    throw new Error("no content stage ran");
  return game.content;
}

/** One of the patches the content stage made (a .json of its outputs). */
function patch(game: FakeGame, path: string): ContentPatch {
  const file = content(game).outputs[path];
  if (typeof file !== "object")
    throw new Error(`${path}: no such patch`);
  return file;
}

export default {
  "the content module names the rupee and the pot by the mod's word": async (game, assert) => {
    await game.start();
    assert.equal(content(game).error, null);
    assert.deepEqual(content(game).names, { Rupee7: RUPEE, LuckyPot: POT });
    assert.ok(game.logs.some((l) => l.text === `content: ${RUPEE}, ${POT} at ${content(game).results[2].name}`));
  },

  "the rupee is a copy of the blue one, worth seven, in the purple frame": async (game, assert) => {
    await game.start();
    assert.equal(content(game).outputs[`packs/${RUPEE}.txt`], `claysong content pack 1\nname ${RUPEE}\nfrom Obj_Rupee_Blue\n`
      + `component PouchContentRef packs/${RUPEE}/PouchContentRef.json\ncomponent ModelInfoRef packs/${RUPEE}/ModelInfoRef.json\n`);
    assert.deepEqual(patch(game, `packs/${RUPEE}/PouchContentRef.json`).ops,
      [{ op: "set", path: "BundleActorNum", value: 7 }]);
    const pouch = patch(game, "patches/rows-PouchActorInfo.json").rows;
    assert.deepEqual(pouch, [{ op: "add", key: RUPEE, from: "Obj_Rupee_Blue", set: { BundleActorNum: 7 } }]);
    const actorRows = patch(game, "patches/rows-ActorInfo.json").rows?.map((r) => r.key);
    assert.deepEqual(actorRows, [RUPEE, POT]);
  },

  "its name and description are in each language's text archive": async (game, assert) => {
    await game.start();
    const texts = patch(game, "patches/texts-USen-0.json");
    assert.equal(texts.file, "ActorMsg/PouchContent.msbt");
    assert.deepEqual(texts.texts?.map((t) => [t.label, t.text]), [
      [`${RUPEE}_Name`, "Seven Rupee"], [`${RUPEE}_Caption`, "A rupee in purple, worth seven."],
      [`${RUPEE}_GetCaption`, "A rupee in purple, worth seven."], [`${RUPEE}_GetMessage`, "You got a seven rupee!"]]);
  },

  "the pot is placed in Forest Village as a child, dropping the rupee": async (game, assert) => {
    await game.start();
    const p = patch(game, "patches/place-0.json");
    assert.equal(p.target, "Banc/ForestFolkForest/ForestFolkForest_Child_Dynamic.bcett.byml.zs");
    const [placed, ...others] = p.placements ?? [];
    assert.deepEqual(others, []);
    assert.equal(placed?.hash, content(game).results[2].name);
    assert.deepEqual(placed?.value.Dynamic, { Drop__DropActor: RUPEE });
    assert.deepEqual(placed?.value.Translate, [-77, 117, -4]);
  },

  "a fake RomFS without the pot's pack says the pot would not be added": async (game, assert) => {
    game.romfs.actors = ["Obj_Rupee_Blue"];
    await game.start();
    // (the game's merge says it with the mod's id first, as its log has it)
    assert.ok(content(game).problems.some((p) => p.startsWith(`local/seven-rupee: ${POT} copies Obj_Pot_A_01`)));
  },

  "the script grants the rupee by its id, once": async (game, assert) => {
    game.enterMap("test-field");
    await game.frames(2);
    assert.deepEqual(game.grants.map((g) => [g.item, g.key, g.state]), [[RUPEE, "welcome", "given"]]);
    assert.ok(game.logs.some((l) => l.text === "a seven rupee is on its way"));
    await game.frames(2);   // (granted at the frame after it is given; its Promise settles given at the frame after that)
    assert.ok(game.logs.some((l) => l.text === "the seven rupee: given"));
  },

  "the script reads the rupee's name as the game shows it, its own text included": async (game, assert) => {
    game.contentData({ texts: { USen: { "ActorMsg/PouchContent.msbt": { Obj_Rupee_Blue_Name: "Blue Rupee" } } } });
    game.enterMap("test-field");
    await game.frames(3);
    assert.ok(game.logs.some((l) => l.text === "its name in this game: Seven Rupee"));
  },
} satisfies Tests;
