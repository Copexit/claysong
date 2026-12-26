// Speedrun Timer: keeps a split for each stretch of the run spent in one area (map), and logs each split as the
// area changes, then the run's total and the time per area when the game goes back to the title screen.
//
// Time counts only in play: not on the title screen, while loading, paused or in a movie.

import { frame, update, state } from "claysong/game";
import log from "claysong/log";

interface Split {
  area: string;
  seconds: number;
}

/** Seconds as the splits show them. */
const fmt = (seconds: number): string => seconds.toFixed(2);

/** This run's splits, in order. */
let splits: Split[] = [];
/** Seconds in each area over the whole run, in the order first entered. */
let perArea = new Map<string, number>();
/** The area of the split being timed; null on the title screen. */
let area: string | null = null;
let seconds = 0;
/** Real seconds of the frames since the last update. */
let pending = 0;

function closeSplit(): void {
  if (area === null)
    return;
  splits.push({ area, seconds });
  perArea.set(area, (perArea.get(area) ?? 0) + seconds);
  log.info(`split ${splits.length}: ${area} ${fmt(seconds)} s`);
}

function endRun(): void {
  if (!splits.length)
    return;
  const total = splits.reduce((sum, s) => sum + s.seconds, 0);
  const areas = [...perArea].map(([name, s]) => `${name} ${fmt(s)}`).join(", ");
  log.info(`run: ${splits.length} splits, ${fmt(total)} s; ${areas}`);
  splits = [];
  perArea = new Map();
}

// `frame` comes first in a frame and carries the real time since the last one: count it here...
frame.on((e) => {
  pending += e.dt;
});

// ...and give it to an area in `update`, where the game's state is read consistently.
update.on(() => {
  const s = state();
  const dt = pending;
  pending = 0;
  if (s.map !== area) {     // a new area, or the title screen (map is null there)
    closeSplit();
    if (s.map === null)
      endRun();
    area = s.map;
    seconds = 0;
  }
  if (area !== null && s.mode === "play")
    seconds += dt;
});
