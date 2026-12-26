// Skip title screen, a system mod: a launch goes straight from the start into the newest save, with no title screen,
// file list or check and no presses; and Skip opening skips the new-game opening.
//
// - Skip title screen: the engine's title skip (game/crates/api/src/title_skip.rs), armed at the game's start by
//   mod.toml's system.titleSkip while this row is on. The game's title graph is served changed so that it goes from
//   the title's setup straight to the saved-game load, and the save is picked as the file list's card picks it. The launcher's slot (HOS_START_SLOT) picks the save while the row
//   is on; with the row off the title shows, whatever the slot. With no save the list can load, the row turns itself off and the title shows.
// - Skip opening: two rules.skips of the opening's events, Opening_Introduction and the loading one after it.
//
// Its settings keep the Insert menu's keys, skip_title_screen and skip_opening ("store": "options"), and their rows'
// places. The title row applies after a restart. Turning the mod off takes its skips away.

import { frame } from "claysong/game";
import log from "claysong/log";
import { skips } from "claysong/rules";
import settings, { changed } from "claysong/settings";
import { saves } from "claysong/storage";
import { KEY, OPENING_EVENTS, OPENING_KEY } from "./skip.ts";

// ---- Skip opening ----

let opening: { remove(): boolean }[] = [];

function updateOpening() {
  const on = settings.get(OPENING_KEY) === true;
  if (on === (opening.length > 0))
    return;
  for (const r of opening)
    r.remove();
  opening = on ? OPENING_EVENTS.map((event) => skips.add({ event })) : [];
}

updateOpening();
changed.on(OPENING_KEY, updateOpening);

// ---- Skip title screen ----

// (the skip itself is the engine's, armed as the game starts by mod.toml's system.titleSkip: here its end is said
// once, and the row turned off when it found no save to start in or could not pick it)
const slotChosen = saves.start().kind !== "newest";
if (settings.get(KEY) === true) {
  const told = frame.on(() => {
    const skip = saves.titleSkip();
    if (skip.state === "picked" || skip.state === "refused" || skip.state === "failed" || skip.state === "none") {
      if ((skip.state === "refused" || skip.state === "failed") && !slotChosen) {
        log.warn(`skip title: ${skip.why}: Skip title screen is turned off`);
        settings.set(KEY, false);
      }
      told.off();
    }
  });
}
