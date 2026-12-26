// Red Cucco's content module: run once while the game starts (docs/modding/content.md). It declares a cucco of its own, a
// copy of the game's, whose body wears the mod's own image (docs/modding/assets.md#skins), and places one in ForestFolk
// Forest. Nothing of the game is in the mod: the texture is named, and the player's own copy of the cucco's model is
// what the red one's is made of, on their PC.

import { actor, place } from "claysong/content";
import log from "claysong/log";

const red = actor({
  id: "RedCucco",
  from: "Animal_Cucco",
  // the copied model's body texture -> the mod's image (BC7, in the game texture's colour space: "auto")
  skin: { Mt_Body_Animal_Cucco_Alb: "skins/red_body.png" },
});
const at = place({ id: "RedCucco1", map: "ForestFolkForest", age: "child", actor: red, position: [-70, 117, 4] });

log.info(`content: ${red} at ${at}`);
