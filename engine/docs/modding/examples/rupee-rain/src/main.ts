// Rupee Rain: a debug mod. While its switch is on, Hero gets 5 rupees every half second, up to what his wallet holds;
// then the rain turns its own switch off. TypeScript, compiled by the game as it loads it.
//
// It shows the writes of state.write (docs/modding/writes.md): player.set inside its range, flags.set on a switch,
// waiting out the moments the game takes no writes (anything but play), and when a write lands: after this frame's
// update, so this frame's reads still see the old count and the next frame's see the new one.

import { frame, update, state, flags } from "claysong/game";
import player from "claysong/player";
import log from "claysong/log";

// The switch, a flag the player turns on (with a debug tool, or another mod). Made up for the example: a real debug
// mod takes a name from Claysong's flag name list, or a flag of its own.
const SWITCH = "example.rupee-rain";
const STEP = 5;          // rupees a drop
const EVERY = 0.5;       // seconds between drops
// player.set refuses a count above 999 (the flag's bound); the wallet the player has may hold less, so the drop stops
// at player.state().maxRupees too
const MOST = 999;

let wait = 0;            // seconds to the next drop
let raining = false;

// `frame` counts real time; `update` reads the state and writes, once the game's state is consistent.
frame.on((e) => {
  wait -= e.dt;
});

update.on(() => {
  // Writes are taken only in play: anywhere else flags.set and player.set write nothing and return false, so the rain
  // does not try (it would only be told "not now").
  if (state().mode !== "play" || !flags.has(SWITCH))
    return;
  const on = flags.get(SWITCH) !== 0;
  if (on !== raining) {
    raining = on;
    wait = 0;
    log.info(on ? "rupee rain: on" : "rupee rain: off");
  }
  const p = player.state();
  if (!on || wait > 0 || !p || p.rupees === null)
    return;
  wait = EVERY;
  const most = p.maxRupees !== null && p.maxRupees > 0 ? Math.min(p.maxRupees, MOST) : MOST;
  const next = Math.min(p.rupees + STEP, most);
  if (next > p.rupees)
    player.set({ rupees: next });    // never past `most`: a value outside the range throws ArgumentError
  if (next >= most) {
    log.info(`rupee rain: the wallet is full (${next}), switching off`);
    flags.set(SWITCH, 0);            // a switch: 0 or 1
    raining = false;
  }
});
