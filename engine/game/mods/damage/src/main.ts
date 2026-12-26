// Damage taken, a system mod: how much health Hero loses from a hit. TypeScript on claysong/rules
// (docs/modding/rules.md): one last rule of rules.damageTaken scales the hit the other mods' rules made, applied by the
// game where it writes Hero's life (both of its writes), natively, with no script running then. Half rounds up, so a
// quarter-heart hit still hurts; healing is never changed; heart protection (the Cheats mod's) comes after it. Its
// parity with the native mod it replaced, on written hits, was game_core::rules' test in the commit before its crate went.
//
// It works while Enable cheats is on (the Cheats mod's debug_tools, read through mod.toml's "reads"): Normal
// otherwise, or while the Cheats mod is off. Its setting keeps the Insert menu's key, damage_taken ("store": "options")
// and its row's place. Turning the mod off takes its rule away.

import { damageTaken } from "claysong/rules";
import settings, { changed, readChanged } from "claysong/settings";
import { damageScale } from "./damage.ts";

/** The Cheats mod's Enable cheats row, read only (null while that mod does not run). */
const TOOLS = "system/cheats:debug_tools";

let rule: { remove(): boolean } | null = null;

function update() {
  // (another mod's setting: mod.toml's "reads" lists it; the types know the mod's own ids only)
  const tools = settings.get(TOOLS as never) === true;
  const scale = damageScale(Number(settings.get("damage_taken")), tools);
  rule?.remove();
  rule = scale === 1 ? null : damageTaken.add({ scale, last: true });
}

update();
changed.on("damage_taken", update);
readChanged.on(({ mod, id }) => {
  if (`${mod}:${id}` === TOOLS)
    update();
});
