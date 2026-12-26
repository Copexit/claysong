// Check Gift: each place Hero checks gives him a bomb, once for each place, as a multiworld client gives what another
// player found. The place's name is the grant's key, so a place checked again (or the same grant asked twice, as a
// client does after a reconnect) gives nothing more, in this session or a later one. TypeScript, compiled by the game as it loads it.

import { checked, grant, granted, pending } from "claysong/items";
import log from "claysong/log";

const ME = "local/check-gift";   // (this mod's id, from mod.toml: a granted event names the mod whose grant it was)

checked.on((e) => {
  if (e.resets)
    return;   // (a pot or an enemy: the game sets it back, so it is no lasting check)
  // (one: the count left out. The Promise settles when the bomb has arrived, or at once when the key was granted before)
  void grant("Item_Bomb", { key: e.location }).then((result) => {
    if (result === "known")
      log.info(`already given for ${e.location}`);
    else if (result === "given")
      log.info(`arrived for ${e.location}`);
  });
});

granted.on((e) => {
  if (e.mod === ME)
    log.info(`gave ${e.count} x ${e.item} for ${e.key} (${pending()} waiting)`);
});
