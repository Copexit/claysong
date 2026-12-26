// Site Event: a mod's own hook site (sites.toml), the unsafe tier's other half (docs/modding/unsafe.md). The game is built
// with the site (Restart to apply, after the player accepted the mod's warning); its listener hears each time a text
// pane's letters step, recorded on the game's threads and told at the next frame. Each second it logs how many steps
// there were, and how many text panes stepped. TypeScript, compiled by the game as it loads it.

import { listen, sites } from "claysong/hooks";
import { every } from "claysong/time";
import log from "claysong/log";

const [site] = sites();
if (!site || !site.built) {
  log.warn(`letterStep is not in this game: ${site ? site.why : "no site"}`);
} else {
  let steps = 0;
  const panes = new Set();
  listen("letterStep", ({ anim }) => {
    steps += 1;
    panes.add(anim);
  });
  every(1, () => {
    if (steps)
      log.info(`letters stepped ${steps} times in ${panes.size} text pane${panes.size === 1 ? "" : "s"}`);
    steps = 0;
    panes.clear();
  });
}
