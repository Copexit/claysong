// Site Rules: rules at one of the game's hook sites (rules.toml), with a value the script publishes. The camera's
// vertical angle is widened by a fifth at every hit, natively; once a second the mod logs the site's hits and time in
// the last frame (hooks.sites) and the newest angle its capture rule took.

import { captures, publish, sites } from "claysong/hooks";
import { every } from "claysong/time";
import log from "claysong/log";

publish({ fov: 1.2 });

every(1, () => {
  for (const s of sites()) {
    log.info(`${s.name}: ${s.hits} hits, ${s.timeUs.toFixed(1)} us in the last frame${s.overBudget ? " (over budget)" : ""}`);
  }
  const lens = captures("lens");
  if (lens.last) log.info(`the newest angle: ${lens.last.values[0].toFixed(2)} (${lens.count} hits since the last second)`);
});
