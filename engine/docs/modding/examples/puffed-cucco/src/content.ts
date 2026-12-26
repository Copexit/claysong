// Puffed Cucco's content module (docs/modding/assets.md#animations): a cucco of its own whose idle clip ("Wait", a name
// the cucco's animation state machine plays) is the mod's: its body puffing up and back each second. anims/puff.anim.bfres
// is made by `Longshot.exe mod anim anims/puff.gltf` from the mod's own glTF: a curve of one bone's scale, by the bone's name.

import { actor, place } from "claysong/content";
import log from "claysong/log";

const puffed = actor({
  id: "PuffedCucco",
  from: "Animal_Cucco",
  animations: [{ file: "anims/puff.anim.bfres", order: "first" }],   // (before the game's: its "Wait" in their place)
});
const at = place({ id: "PuffedCucco1", map: "ForestFolkForest", age: "child", actor: puffed, position: [-74, 117, 6] });

log.info(`content: ${puffed} at ${at}`);
