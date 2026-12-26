// Item Tracker: logs each place Hero checks and each item that reaches his inventory, with running counts, and, at the
// first frame in play, how many he holds of a short list of items.
//
// Checks and items are different events (spec 8.2): a chest opened is a check, its item is a grant, and in a multiworld
// one can come without the other. A place the game resets by itself (a pot, grass, an enemy) is counted apart and not
// logged, so the log stays far below its 100 lines a second. TypeScript, compiled by the game as it loads it.

import { has } from "claysong";
import { state, update } from "claysong/game";
import { checked, granted, held } from "claysong/items";
import log from "claysong/log";

// Items to report at the start, by the game's own actor names (docs/dev/reference/items.md).
const WATCH = ["Item_Bomb", "Item_Arrow_Normal", "Item_DekuNut", "Item_Melody_SariaSong"];

let checks = 0;      // lasting checks this session
let resetting = 0;   // checks of places the game resets by itself
let got = 0;         // items that reached the inventory

if (has("items.checked"))
  checked.on((e) => {
    if (e.resets) {
      resetting += 1;
      return;
    }
    checks += 1;
    log.info(`check ${checks}: ${e.location}`);
  });
else
  log.warn("item-tracker: this game build cannot see checks; only items are logged");

if (has("items.granted"))
  granted.on((e) => {
    got += 1;
    const from = e.mod ? `, from ${e.mod}` : "";
    log.info(`item ${got}: ${e.count} x ${e.item} (${e.reason}${from})`);
  });

if (has("items.held")) {
  let summarised = false;
  update.on(() => {
    if (summarised || state().mode !== "play")
      return;
    summarised = true;
    // held() asks the game at the call: once, here, not every frame
    log.info(`holding: ${WATCH.map((name) => `${name} ${held(name) ?? "?"}`).join(", ")}`);
  });
}

/** For the tests and other mods' curiosity: the counts so far. */
export const counts = () => ({ checks, resetting, got });
