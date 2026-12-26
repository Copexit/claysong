// Seven Rupee's content module: run once while the game starts, before it reads its first file (docs/modding/content.md).
// It declares a new item, a rupee worth seven in the purple rupee's colour, and a pot of its own in Forest Village that
// drops one. Nothing of the game is in this file: the actors it copies are named, and the game's own copies of them, on
// the player's PC, are what the new ones are made of.

import { actor, item, place } from "claysong/content";
import log from "claysong/log";

// A copy of the blue rupee (worth 5): the game's rupees are one model whose colour is a frame of its colour animation
// (green 0, blue 1, red 2, purple 3), and a rupee worth more than one is a bundle of green ones.
const rupee = item({
  id: "Rupee7",
  from: "Obj_Rupee_Blue",
  name: { en: "Seven Rupee", fr: "Rubis sept", de: "Siebener-Rubin" },
  description: { en: "A rupee in purple, worth seven.", fr: "Un rubis violet, qui en vaut sept.", de: "Ein violetter Rubin, sieben wert." },
  getMessage: { en: "You got a seven rupee!" },
  params: {
    PouchContent: { BundleActorNum: 7 },                 // (its worth: seven green rupees)
    ModelInfo: { "ModelVariationAnims/0/Frame": 3.0 },   // (its colour: the purple frame)
  },
  rows: {
    ActorInfo: { ModelVariationFmabFrame: 3.0 },
    GameActorInfo: { "ModelVariationAnims/0/Frame": 3.0 },
  },
  pouch: { BundleActorNum: 7 },
});

// A pot of the mod's own, a copy of the game's, that drops the new rupee where it is placed.
const pot = actor({ id: "LuckyPot", from: "Obj_Pot_A_01" });
const at = place({
  id: "LuckyPot1",
  map: "ForestFolkForest",
  age: "child",
  actor: pot,
  position: [-77, 117, -4],
  rotation: [0, 45, 0],
  params: { Drop__DropActor: rupee },
});

log.info(`content: ${rupee}, ${pot} at ${at}`);
