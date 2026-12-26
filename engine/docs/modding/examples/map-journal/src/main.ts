// Map Journal: the game's moments (docs/modding/game-events.md), each heard when it happens instead of found by reading
// the state every frame.
//
//  - mapLoading and mapLoaded: a line for each map entered, with the map left and how long the load took;
//  - saveWriting: a line when the game saves, naming the maps entered since the last save;
//  - flagChanged: Hero's life and rupees watched by name (the game reads only the flags some listener names, once a
//    frame), a line when he loses a heart or more at once, or gains 50 rupees or more: the flags, the change each is
//    told for and its line are data/watch.json's, a JSON module (docs/modding/scripting.md#the-script);
//  - paused: a line when the game's own pause menu (or a mod's pause) holds it, and how long it held;
//  - textShown, where the build has it (not yet: has() says false) and the player granted the optional state.write:
//    runs of spaces in the texts shown made one.
//
// TypeScript, compiled by the game as it loads it. The flags are the game's own names, as the host's source
// has them.

import { has, UnknownNameError } from "claysong";
import { flagChanged, frame, mapLoaded, mapLoading, paused, saveWriting, textShown } from "claysong/game";
import log from "claysong/log";
import permissions from "claysong/permissions";
import watch from "../data/watch.json" with { type: "json" };   // (typed from the file: tsconfig's resolveJsonModule)

let time = 0;
frame.on((f) => {
  time += f.dt;
});

/** When the load under way began (real seconds), or null. */
let loadStart: number | null = null;
/** The maps entered since the last save. */
let since: string[] = [];

mapLoading.on(() => {
  loadStart = time;
});

mapLoaded.on((e) => {
  const took = loadStart === null ? "" : ` (${(time - loadStart).toFixed(1)} s)`;
  loadStart = null;
  since.push(e.map);
  log.info(`entered ${e.map}${e.from === null ? "" : ` from ${e.from}`}${took}`);
});

if (has("game.saveWriting"))
  saveWriting.on(() => {
    const n = since.length;
    log.info(`saved: ${n} map${n === 1 ? "" : "s"} since the last save${n ? `: ${since.join(", ")}` : ""}`);
    since = [];
  });

/** When the pause under way began (real seconds), or null. */
let pauseStart: number | null = null;
if (has("game.paused"))
  paused.on((e) => {
    if (e.paused && pauseStart === null) {
      pauseStart = time;
      log.info(`paused (${e.game ? "the game's menu" : "a mod"})`);
    } else if (!e.paused && pauseStart !== null) {
      log.info(`running again after ${(time - pauseStart).toFixed(1)} s`);
      pauseStart = null;
    }
  });

// One listener a flag: what it is told of is what it names, and nothing else is read. Each of data/watch.json's flags
// is told when it goes `way` ("down" or "up") by `by` or more at once, its line `say` with {n} the change
for (const { flag, way, by, say } of watch.flags) {
  try {
    flagChanged.on((e) => {
      const n = way === "down" ? e.previous - e.value : e.value - e.previous;
      if (n >= by)
        log.info(say.replace("{n}", String(n)));
    }, { flag });
  } catch (err) {
    if (!(err instanceof UnknownNameError))
      throw err;
    log.warn(`map-journal: this build has no flag ${flag}`);   // (refused at on(): the game's list does not have it)
  }
}

if (has("game.textShown") && permissions.has("state.write"))
  textShown((draft) => {
    draft.text = draft.text.replace(/ {2,}/g, " ");
  });
