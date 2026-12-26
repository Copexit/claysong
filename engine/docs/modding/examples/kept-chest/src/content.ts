// Kept Chest's content module (docs/modding/content.md#saved-flags): a chest of the mod's own in Forest Village, and the
// saved flag that makes the game remember it was opened. Without the flag the chest closes again at the next load.
// `saved: true` needs the permission save.flags.

import { flag, place } from "claysong/content";
import log from "claysong/log";

place({ id: "Chest1", map: "ForestFolkForest", actor: "Obj_TreasureBox", position: [-60, 117, 10], age: "child" });

// (its key: the placement's 64-bit id, as items.checked reports it)
const opened = flag({ id: "Chest1", kind: "bool64", saved: true });
log.info(`the chest's saved flag: ${opened}`);
