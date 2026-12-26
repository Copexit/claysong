// Chest Swap: two places give other items than the game's, the smallest randomizer: a reward table (rules.rewards of
// claysong/rules), data the game applies where it sets up a placement's drop. No code of the mod runs when a chest is
// opened. The rewards are set at the mod's start, before Hero enters a map: a chest already set up keeps its item until
// its map loads again (docs/modding/rules.md#rewards). TypeScript, compiled by the game as it loads it.

import { rewards } from "claysong/rules";
import log from "claysong/log";

// The places, as items.checked names them (map/id). These two ids are made up for the example: a randomizer takes its
// own from the checks it hears (items.checked's location), never from the game's files.
const SWAPS = [
  { location: "ForestFolkForest/00a1b2c3d4e5f607", item: "Item_Bomb" },
  { location: "ForestFolkForest/0123456789abcdef", item: "Obj_Heart_Piece" },
];

for (const swap of SWAPS)
  rewards.add({ where: { location: swap.location }, give: { item: swap.item } });   // (the first takes items.rewards)
log.info(`${SWAPS.length} places swapped`);
